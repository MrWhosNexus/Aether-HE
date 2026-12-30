//! Port of music.py's `MusicSource`: the capture thread. WASAPI loopback of
//! the default render device (macOS: a Core Audio tap, `music_mac`) -> 480-frame mono f32 blocks -> `MusicAnalyser::feed`.
//! The DSP and shared state live in `aether_effects::music`; the OS capture
//! sits behind [`CaptureBackend`] so the state machine is tested with a fake.
//! Audio is processed in memory only, block by block; nothing is recorded.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use aether_effects::music::{MusicAnalyser, MusicShared, HOP, RATE};
use aether_effects::MusicPowerHook;
use serde_json::{json, Value};

pub const MSG_NO_DEVICE: &str = "No audio output device found.";
pub const MSG_NOT_WINDOWS: &str = "Music visualizer needs Windows (WASAPI loopback capture).";
pub const MSG_MACOS_TOO_OLD: &str = "Music visualizer needs macOS 14.2 or newer.";
pub const DEVICE_CHECK_S: f64 = 1.0;
pub const RETRY_S: f64 = 2.0;

/// One open loopback stream. All calls happen on the capture thread.
pub trait CaptureStream {
    /// The next block of mono samples (about `HOP` frames); an empty vector
    /// means "nothing captured yet" (the loop then waits 5 ms). Err = the
    /// stream died (device unplugged...): the loop retries after `RETRY_S`.
    fn read(&mut self) -> Result<Vec<f32>, String>;
    fn close(&mut self);
}

/// The OS audio API. Created INSIDE the capture thread by the factory, so it
/// need not be `Send` (COM objects are thread-bound).
pub trait CaptureBackend {
    /// Per-thread init (COM). Err = capture unavailable (`state` "error").
    fn enter(&mut self) -> Result<(), String>;
    fn leave(&mut self);
    /// `(device id, friendly name)` of the default output, `None` if none.
    fn default_device(&mut self) -> Option<(String, String)>;
    fn open(&mut self, dev_id: &str, rate: u32, frames: usize) -> Result<Box<dyn CaptureStream>, String>;
}

pub type BackendFactory = Arc<dyn Fn() -> Box<dyn CaptureBackend> + Send + Sync>;

/// `(available, reason)`: Windows can always try (no numpy/soundcard to be
/// missing); macOS needs process taps (14.2); other platforms report Python's text.
pub fn availability() -> (bool, Option<String>) {
    #[cfg(target_os = "macos")]
    return if crate::music_mac::supported() { (true, None) } else { (false, Some(MSG_MACOS_TOO_OLD.to_string())) };
    #[cfg(not(target_os = "macos"))]
    if cfg!(windows) {
        (true, None)
    } else {
        (false, Some(MSG_NOT_WINDOWS.to_string()))
    }
}

/// `music_status()` when no source exists yet (never opens a device).
pub fn idle_status() -> Value {
    let (ok, reason) = availability();
    json!({"ok": true, "available": ok, "reason": reason,
           "state": if ok { "off" } else { "unavailable" }, "device": null})
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Off,
    Starting,
    Listening,
    NoDevice,
    Error,
    Unavailable,
}

impl State {
    pub fn as_str(&self) -> &'static str {
        match self {
            State::Off => "off",
            State::Starting => "starting",
            State::Listening => "listening",
            State::NoDevice => "no_device",
            State::Error => "error",
            State::Unavailable => "unavailable",
        }
    }
}

/// A one-shot, waitable stop flag (Python `threading.Event`).
pub struct StopEvent {
    set: Mutex<bool>,
    cv: Condvar,
}

impl StopEvent {
    fn new() -> Arc<Self> {
        Arc::new(StopEvent { set: Mutex::new(false), cv: Condvar::new() })
    }
    fn set(&self) {
        *self.set.lock().unwrap() = true;
        self.cv.notify_all();
    }
    pub fn is_set(&self) -> bool {
        *self.set.lock().unwrap()
    }
    /// Wait up to `d`; returns whether the event is set.
    pub fn wait(&self, d: Duration) -> bool {
        let g = self.set.lock().unwrap();
        let (g, _) = self.cv.wait_timeout_while(g, d, |s| !*s).unwrap();
        *g
    }
}

struct Life {
    state: State,
    device: Option<String>,
    error: Option<String>,
    ev: Arc<StopEvent>,
    thread: Option<JoinHandle<()>>,
}

struct Inner {
    life: Mutex<Life>,
    factory: BackendFactory,
    avail: (bool, Option<String>),
    shared: MusicShared,
    retry: Duration,
    check: Duration,
}

/// Owns the capture thread. Cheap to clone (shared). `start()`/`stop()` are
/// idempotent and thread-safe; the thread runs only between them.
#[derive(Clone)]
pub struct MusicSource {
    inner: Arc<Inner>,
}

impl MusicSource {
    /// The real source: WASAPI loopback on Windows, a process tap on macOS, unavailable elsewhere.
    pub fn new(shared: MusicShared) -> Self {
        #[cfg(windows)]
        let factory: BackendFactory = Arc::new(|| Box::new(wasapi_backend::WasapiBackend::new()));
        #[cfg(target_os = "macos")]
        let factory: BackendFactory = Arc::new(|| Box::new(crate::music_mac::MacBackend));
        #[cfg(not(any(windows, target_os = "macos")))]
        let factory: BackendFactory = Arc::new(|| Box::new(NoBackend));
        Self::with_backend(shared, factory, availability())
    }

    /// Injected backend and availability (tests; never touches a device).
    pub fn with_backend(shared: MusicShared, factory: BackendFactory, avail: (bool, Option<String>)) -> Self {
        Self::with_timing(shared, factory, avail, Duration::from_secs_f64(RETRY_S), Duration::from_secs_f64(DEVICE_CHECK_S))
    }

    pub fn with_timing(shared: MusicShared, factory: BackendFactory, avail: (bool, Option<String>), retry: Duration, check: Duration) -> Self {
        let ev = StopEvent::new();
        ev.set();
        MusicSource {
            inner: Arc::new(Inner {
                life: Mutex::new(Life { state: State::Off, device: None, error: None, ev, thread: None }),
                factory,
                avail,
                shared,
                retry,
                check,
            }),
        }
    }

    pub fn shared(&self) -> &MusicShared {
        &self.inner.shared
    }

    pub fn availability(&self) -> (bool, Option<String>) {
        self.inner.avail.clone()
    }

    pub fn running(&self) -> bool {
        let l = self.inner.life.lock().unwrap();
        l.thread.as_ref().map(|t| !t.is_finished()).unwrap_or(false)
    }

    pub fn state(&self) -> State {
        self.inner.life.lock().unwrap().state
    }

    /// Idempotent. Unavailable platforms just record `unavailable`.
    pub fn start(&self) {
        let mut l = self.inner.life.lock().unwrap();
        let running = l.thread.as_ref().map(|t| !t.is_finished()).unwrap_or(false);
        if running && !l.ev.is_set() {
            return;
        }
        if !self.inner.avail.0 {
            l.state = State::Unavailable;
            return;
        }
        let ev = StopEvent::new();
        l.ev = ev.clone();
        l.state = State::Starting;
        l.device = None;
        l.error = None;
        let inner = self.inner.clone();
        l.thread = Some(
            thread::Builder::new().name("aether-music".into()).spawn(move || capture_thread(inner, ev)).expect("spawn music thread"),
        );
    }

    /// Idempotent; joins the thread (bounded 0.5 s).
    pub fn stop(&self) {
        let th = {
            let mut l = self.inner.life.lock().unwrap();
            l.ev.set();
            let th = l.thread.take();
            l.state = State::Off;
            l.device = None;
            self.inner.shared.reset();
            th
        };
        if let Some(th) = th {
            let deadline = Instant::now() + Duration::from_millis(500);
            while !th.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            if th.is_finished() {
                let _ = th.join();
            }
        }
    }

    /// `music_status()`: `{ok, available, reason, state, device}`.
    pub fn status(&self) -> Value {
        let (ok, reason) = self.inner.avail.clone();
        let l = self.inner.life.lock().unwrap();
        let state = if ok { l.state } else { State::Unavailable };
        let reason = match state {
            State::NoDevice if l.error.is_none() => Some(MSG_NO_DEVICE.to_string()),
            State::NoDevice | State::Error => Some(format!("Audio capture failed: {}", l.error.clone().unwrap_or_else(|| "unknown error".into()))),
            _ => reason,
        };
        let device = if state == State::Listening { l.device.clone() } else { None };
        json!({"ok": true, "available": ok, "reason": reason, "state": state.as_str(), "device": device})
    }

    /// Plug into `Engine::set_music_power_hook`: `true` starts, `false` stops.
    pub fn power_hook(&self) -> MusicPowerHook {
        let me = self.clone();
        Box::new(move |on| if on { me.start() } else { me.stop() })
    }
}

fn set_state(inner: &Inner, ev: &Arc<StopEvent>, state: State, device: Option<String>, error: Option<String>) {
    let mut l = inner.life.lock().unwrap();
    if Arc::ptr_eq(&l.ev, ev) && !ev.is_set() {
        l.state = state;
        l.device = device;
        l.error = error;
        inner.shared.set_listening(state == State::Listening);
    }
}

fn capture_thread(inner: Arc<Inner>, ev: Arc<StopEvent>) {
    let mut backend = (inner.factory)();
    if let Err(e) = backend.enter() {
        set_state(&inner, &ev, State::Error, None, Some(e));
        return;
    }
    while !ev.is_set() {
        let Some(dev) = backend.default_device() else {
            set_state(&inner, &ev, State::NoDevice, None, None);
            ev.wait(inner.retry);
            continue;
        };
        let mut stream = match backend.open(&dev.0, RATE as u32, HOP) {
            Ok(s) => s,
            // There is a device (it was just found), so say why it did not open.
            Err(e) => {
                set_state(&inner, &ev, State::NoDevice, None, Some(e));
                ev.wait(inner.retry);
                continue;
            }
        };
        let r = capture(&inner, &ev, &mut *backend, &mut *stream, &dev);
        stream.close();
        if r.is_err() {
            set_state(&inner, &ev, State::NoDevice, None, None);
            ev.wait(inner.retry);
        }
    }
    backend.leave();
}

/// `Ok(())` = the default device changed (re-acquire); `Err` = stream died.
fn capture(inner: &Inner, ev: &Arc<StopEvent>, backend: &mut dyn CaptureBackend, stream: &mut dyn CaptureStream, dev: &(String, String)) -> Result<(), String> {
    let mut analyser = MusicAnalyser::new(RATE);
    set_state(inner, ev, State::Listening, Some(dev.1.clone()), None);
    let mut next_check = Instant::now() + inner.check;
    while !ev.is_set() {
        let block = stream.read()?;
        if !block.is_empty() {
            if !ev.is_set() {
                analyser.feed(&inner.shared, &block);
            }
        } else {
            ev.wait(Duration::from_millis(5));
        }
        let now = Instant::now();
        if now >= next_check {
            next_check = now + inner.check;
            match backend.default_device() {
                Some(cur) if cur.0 == dev.0 => {}
                _ => return Ok(()),
            }
        }
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "macos")))]
struct NoBackend;
#[cfg(not(any(windows, target_os = "macos")))]
impl CaptureBackend for NoBackend {
    fn enter(&mut self) -> Result<(), String> {
        Err(MSG_NOT_WINDOWS.into())
    }
    fn leave(&mut self) {}
    fn default_device(&mut self) -> Option<(String, String)> {
        None
    }
    fn open(&mut self, _: &str, _: u32, _: usize) -> Result<Box<dyn CaptureStream>, String> {
        Err(MSG_NOT_WINDOWS.into())
    }
}

#[cfg(windows)]
mod wasapi_backend {
    use super::{CaptureBackend, CaptureStream};
    use std::collections::VecDeque;
    use wasapi::{
        deinitialize, get_default_device, initialize_mta, AudioCaptureClient, AudioClient, Direction, Handle,
        SampleType, StreamMode, WaveFormat,
    };

    pub struct WasapiBackend {
        com: bool,
    }

    impl WasapiBackend {
        pub fn new() -> Self {
            WasapiBackend { com: false }
        }
    }

    impl CaptureBackend for WasapiBackend {
        fn enter(&mut self) -> Result<(), String> {
            // S_OK / S_FALSE both need balancing (like the Python CoInitializeEx check).
            self.com = initialize_mta().is_ok();
            Ok(())
        }

        fn leave(&mut self) {
            if self.com {
                deinitialize();
                self.com = false;
            }
        }

        fn default_device(&mut self) -> Option<(String, String)> {
            let d = get_default_device(&Direction::Render).ok()?;
            Some((d.get_id().ok()?, d.get_friendlyname().unwrap_or_default()))
        }

        fn open(&mut self, _dev_id: &str, rate: u32, frames: usize) -> Result<Box<dyn CaptureStream>, String> {
            // Loopback = a Capture-direction client on the Render device.
            let device = get_default_device(&Direction::Render).map_err(|e| e.to_string())?;
            let mut client = device.get_iaudioclient().map_err(|e| e.to_string())?;
            let fmt = WaveFormat::new(32, 32, &SampleType::Float, rate as usize, 2, None);
            let (def, _min) = client.get_device_period().map_err(|e| e.to_string())?;
            let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: def };
            client.initialize_client(&fmt, &Direction::Capture, &mode).map_err(|e| e.to_string())?;
            let event = client.set_get_eventhandle().map_err(|e| e.to_string())?;
            let cap = client.get_audiocaptureclient().map_err(|e| e.to_string())?;
            client.start_stream().map_err(|e| e.to_string())?;
            Ok(Box::new(WasapiStream { client, cap, event, hop: frames, raw: VecDeque::new(), mono: VecDeque::new() }))
        }
    }

    struct WasapiStream {
        client: AudioClient,
        cap: AudioCaptureClient,
        event: Handle,
        hop: usize,
        raw: VecDeque<u8>,
        mono: VecDeque<f32>,
    }

    impl WasapiStream {
        fn drain(&mut self) {
            // 2 channels x f32 = 8 bytes per frame; mono = the mean.
            while self.raw.len() >= 8 {
                let mut b = [0u8; 8];
                for x in b.iter_mut() {
                    *x = self.raw.pop_front().unwrap();
                }
                let l = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                let r = f32::from_le_bytes([b[4], b[5], b[6], b[7]]);
                self.mono.push_back((l + r) * 0.5);
            }
        }
    }

    impl CaptureStream for WasapiStream {
        fn read(&mut self) -> Result<Vec<f32>, String> {
            if self.mono.len() < self.hop {
                // Loopback delivers nothing while nothing plays: a timeout is
                // "no data", not an error.
                if self.event.wait_for_event(200).is_ok() {
                    self.cap.read_from_device_to_deque(&mut self.raw).map_err(|e| e.to_string())?;
                    self.drain();
                }
            }
            if self.mono.len() >= self.hop {
                Ok(self.mono.drain(..self.hop).collect())
            } else {
                Ok(Vec::new())
            }
        }

        fn close(&mut self) {
            let _ = self.client.stop_stream();
        }
    }
}
