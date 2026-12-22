//! The threaded wrapper around [`Renderer`]: pacing, per-run stop flag,
//! sources, overlay hook, music power hook (port of `PerKeyEffectEngine`'s
//! lifecycle and `_run`).

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::color::Rgb;
use crate::music::MusicShared;
use crate::renderer::{Inputs, KeyPos, Renderer, ZoneSpec};

/// Pushes one frame (`device index -> colour`) to the board.
pub type SendFn = Box<dyn FnMut(&BTreeMap<usize, Rgb>) -> io::Result<()> + Send>;
/// Composites the status-on-keys layer onto each frame. The `f64` is seconds
/// on the engine's monotonic clock ([`now_s`]), the same clock as Python's
/// `time.monotonic` hand-off to `overlay.apply`.
pub type OverlayHook = Box<dyn FnMut(&mut BTreeMap<usize, Rgb>, f64) + Send>;
/// Live travel in mm per device index.
pub type DepthSource = Box<dyn Fn() -> BTreeMap<usize, f64> + Send + Sync>;
/// Per-key actuation in mm.
pub type ActuationSource = Box<dyn Fn() -> BTreeMap<usize, f64> + Send + Sync>;
/// Calibrated design codes.
pub type CalibratedSource = Box<dyn Fn() -> BTreeSet<String> + Send + Sync>;
/// Called with `true` when a music zone starts running, `false` when the
/// stream stops (so the host can start/stop its audio capture).
pub type MusicPowerHook = Box<dyn FnMut(bool) + Send>;

/// Seconds on the engine's monotonic clock (process-wide epoch).
pub fn now_s() -> f64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_secs_f64()
}

type Slot<T> = Mutex<Option<Arc<T>>>;

struct Shared {
    renderer: Mutex<Renderer>,
    send: Mutex<SendFn>,
    depth: Slot<dyn Fn() -> BTreeMap<usize, f64> + Send + Sync>,
    actuation: Slot<dyn Fn() -> BTreeMap<usize, f64> + Send + Sync>,
    calibrated: Slot<dyn Fn() -> BTreeSet<String> + Send + Sync>,
    overlay: Mutex<Option<OverlayHook>>,
    music: Mutex<Option<MusicShared>>,
    music_power: Mutex<Option<MusicPowerHook>>,
    last_frame: Mutex<BTreeMap<usize, Rgb>>,
    /// The stop flag of the CURRENT run (a stale thread compares against it).
    current_stop: Mutex<Arc<AtomicBool>>,
    interval: Duration,
}

impl Shared {
    fn music_power(&self, on: bool) {
        if let Some(h) = self.music_power.lock().unwrap().as_mut() {
            // audio trouble must never break the lighting
            let _ = catch_unwind(AssertUnwindSafe(|| h(on)));
        }
    }
}

pub struct Engine {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    fps: f64,
    indices: Vec<usize>,
}

impl Engine {
    /// `max_fps`: the board's `lighting.hostEngineMaxFps` (can only lower 60).
    pub fn new(keys: &[KeyPos], max_fps: Option<f64>, send: SendFn) -> Self {
        Self::with_renderer(Renderer::new(keys, max_fps), send)
    }

    pub fn with_renderer(renderer: Renderer, send: SendFn) -> Self {
        let fps = renderer.fps();
        let indices = renderer.indices().to_vec();
        let stop = Arc::new(AtomicBool::new(true));
        let shared = Arc::new(Shared {
            renderer: Mutex::new(renderer),
            send: Mutex::new(send),
            depth: Mutex::new(None),
            actuation: Mutex::new(None),
            calibrated: Mutex::new(None),
            overlay: Mutex::new(None),
            music: Mutex::new(None),
            music_power: Mutex::new(None),
            last_frame: Mutex::new(BTreeMap::new()),
            current_stop: Mutex::new(stop.clone()),
            interval: Duration::from_secs_f64(1.0 / fps),
        });
        Engine { shared, thread: None, stop, fps, indices }
    }

    /// Effective frame rate.
    pub fn fps(&self) -> f64 {
        self.fps
    }

    pub fn set_depth_source(&self, src: Option<DepthSource>) {
        *self.shared.depth.lock().unwrap() = src.map(|b| Arc::from(b) as Arc<_>);
    }

    pub fn set_actuation_source(&self, src: Option<ActuationSource>) {
        *self.shared.actuation.lock().unwrap() = src.map(|b| Arc::from(b) as Arc<_>);
    }

    pub fn set_calibrated_source(&self, src: Option<CalibratedSource>) {
        *self.shared.calibrated.lock().unwrap() = src.map(|b| Arc::from(b) as Arc<_>);
    }

    /// Applied after the zones, on every frame, before it is sent. A panic in
    /// the hook is swallowed (a broken overlay must never stop the stream).
    pub fn set_overlay(&self, hook: Option<OverlayHook>) {
        *self.shared.overlay.lock().unwrap() = hook;
    }

    /// The shared state the music generator reads (see `music::MusicAnalyser`).
    pub fn set_music_source(&self, src: Option<MusicShared>) {
        *self.shared.music.lock().unwrap() = src;
    }

    /// Hook for "a music zone is running" on/off (start/stop the capture).
    pub fn set_music_power_hook(&self, hook: Option<MusicPowerHook>) {
        *self.shared.music_power.lock().unwrap() = hook;
    }

    /// Single full-board effect (one zone over every key).
    pub fn start(&mut self, mode: &str, palette: &[Rgb], bg: Rgb, speed: f64, bright: f64, direction: i64, orient: &str) {
        let zone = ZoneSpec {
            indices: self.indices.clone(),
            mode: mode.to_string(),
            palette: palette.to_vec(),
            bg,
            speed,
            bright,
            direction,
            orient: orient.to_string(),
        };
        self.start_zones(&[zone], bg, BTreeMap::new());
    }

    pub fn start_zones(&mut self, zones: &[ZoneSpec], global_bg: Rgb, base: BTreeMap<usize, Rgb>) {
        self.halt();
        let music_zone = {
            let mut r = self.shared.renderer.lock().unwrap();
            r.set_zones(zones, global_bg, base);
            r.has_music_zone()
        };
        // Audio capture follows the zones: kept across a restart that still
        // has a music zone, stopped otherwise.
        self.shared.music_power(music_zone);
        let stop = Arc::new(AtomicBool::new(false));
        *self.shared.current_stop.lock().unwrap() = stop.clone();
        self.stop = stop.clone();
        let sh = self.shared.clone();
        self.thread = Some(
            thread::Builder::new()
                .name("aether-effects".into())
                .spawn(move || run(sh, stop))
                .expect("spawn effects thread"),
        );
    }

    pub fn is_running(&self) -> bool {
        self.thread.as_ref().map(|t| !t.is_finished()).unwrap_or(false)
    }

    pub fn stop(&mut self) {
        self.halt();
        self.shared.music_power(false);
    }

    /// The most recent frame (empty when stopped), for the keyboard mirror.
    pub fn last_frame(&self) -> BTreeMap<usize, Rgb> {
        self.shared.last_frame.lock().unwrap().clone()
    }

    fn halt(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(th) = self.thread.take() {
            // bounded join (0.5 s): a thread wedged in a write is left behind;
            // it keeps seeing ITS stop flag set and exits at its next check.
            let deadline = Instant::now() + Duration::from_millis(500);
            while !th.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            if th.is_finished() {
                let _ = th.join();
            }
        }
        self.shared.last_frame.lock().unwrap().clear();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.halt();
        self.shared.music_power(false);
    }
}

fn run(sh: Arc<Shared>, stop: Arc<AtomicBool>) {
    let t0 = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        let t_start = Instant::now();
        let t = (t_start - t0).as_secs_f64();
        let mut inputs = Inputs::default();
        let (need_depth, need_cal, need_music) = {
            let r = sh.renderer.lock().unwrap();
            (r.has_press_reactive_zone(), r.has_calibrate_zone(), r.has_music_zone())
        };
        if need_depth {
            let src = sh.depth.lock().unwrap().clone();
            if let Some(f) = src {
                inputs.depths = f();
            }
        }
        if sh.renderer.lock().unwrap().needs_actuation(t) {
            let src = sh.actuation.lock().unwrap().clone();
            inputs.actuation = src.map(|f| f());
        }
        if need_cal {
            let src = sh.calibrated.lock().unwrap().clone();
            inputs.calibrated = src.map(|f| f());
        }
        if need_music {
            inputs.music = sh.music.lock().unwrap().as_ref().map(|m| m.snapshot());
        }
        // A fresh map per frame: last_frame is read concurrently by the UI
        // mirror and the driver's diff cache keeps what it was given.
        let mut frame = sh.renderer.lock().unwrap().render(t, &inputs);
        if let Some(ov) = sh.overlay.lock().unwrap().as_mut() {
            let now = now_s();
            let _ = catch_unwind(AssertUnwindSafe(|| ov(&mut frame, now)));
        }
        *sh.last_frame.lock().unwrap() = frame.clone();
        let sent = (sh.send.lock().unwrap())(&frame);
        if sent.is_err() {
            if Arc::ptr_eq(&sh.current_stop.lock().unwrap(), &stop) {
                sh.music_power(false); // the stream died: release the audio too
            }
            break;
        }
        // Subtract the time the frame actually took so generator cost does not
        // accumulate as drift; pace to the board's interval, not a fixed 1/60.
        let elapsed = t_start.elapsed();
        if elapsed < sh.interval {
            thread::sleep(sh.interval - elapsed);
        }
    }
}
