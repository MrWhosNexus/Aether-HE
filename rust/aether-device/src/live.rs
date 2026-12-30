//! Live travel (port of `device_state.LiveReader`) and calibration
//! (`device_state.CalibrationReader`) readers.
//!
//! The per-key bookkeeping is a pure state machine ([`LiveState`]) fed with
//! `(index, depth, now)` samples, so the release/stale/tap rules are tested
//! without threads or hardware. [`LiveReader`] runs it on a thread over
//! [`Driver::poll_travel`].

use crate::driver::{CalibFrame, Driver};
use crate::keymap::KeyMap;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Below this a fresh report clears the key.
pub const NOISE_MM: f64 = 0.05;
// The board reports a key only while it moves: every few ms in a fast move, every 0.21 s in a slow one, and not at all
// while it is held still. A release ends with a 0.00 frame, but now and then (keys released together) that frame never
// comes and the last depth would stand for ever. So silence alone is no release; the computer's own word on the key is.
/// A silent key that was pressed and that the OS now says is up is cleared after this long.
pub const RELEASE_SILENCE_S: f64 = 0.5;
/// A silent key the OS never saw pressed is cleared after this long: a partial press held still, or a lost 0.00.
pub const STALE_S: f64 = 5.0;
/// Less than this is no press anybody holds: what is left when a light touch's 0.00 was lost.
pub const RESIDUE_MM: f64 = 0.30;
/// A release whose 0.00 was lost was last seen above this (0.5 to 1.1 mm in a recording).
pub const LOST_MM: f64 = 1.20;
/// How often the OS is asked about the keys that are down.
const PROBE_EVERY_S: f64 = 0.01;
/// Presses shorter than this stay visible at their peak until this long after release.
pub const TAP_HOLD_S: f64 = 0.12;

pub type SampleHook = Box<dyn FnMut(usize, f64, f64) + Send>;
pub type KeyDownProbe = Box<dyn Fn(usize) -> Option<bool> + Send>;

/// Per-key depth bookkeeping. Times are seconds on a monotonic clock.
pub struct LiveState {
    code_of: HashMap<usize, String>,
    depths: BTreeMap<String, f64>,
    depths_idx: BTreeMap<usize, f64>,
    /// Keys whose last report moved up.
    lifting: HashSet<usize>,
    seen: HashMap<usize, (f64, String)>,
    pressed: HashMap<usize, (f64, f64)>,
    /// Keys the OS has seen down during this press.
    was_down: HashSet<usize>,
    flash: HashMap<usize, (String, f64, f64)>,
    last_probe: f64,
    pub on_sample: Option<SampleHook>,
    pub is_key_down: Option<KeyDownProbe>,
}

impl LiveState {
    pub fn new(km: &KeyMap) -> Self {
        Self {
            code_of: km.code_of_index.iter().map(|(&i, c)| (i, c.clone())).collect(),
            depths: BTreeMap::new(),
            depths_idx: BTreeMap::new(),
            lifting: HashSet::new(),
            seen: HashMap::new(),
            pressed: HashMap::new(),
            was_down: HashSet::new(),
            flash: HashMap::new(),
            last_probe: 0.0,
            on_sample: None,
            is_key_down: None,
        }
    }

    fn emit(&mut self, idx: usize, mm: f64, t: f64) {
        if let Some(h) = self.on_sample.as_mut() {
            h(idx, mm, t);
        }
    }

    fn cleared(&mut self, idx: usize, code: &str, t: f64) {
        let first = self.pressed.remove(&idx);
        self.seen.remove(&idx);
        self.was_down.remove(&idx);
        if let Some((t0, peak)) = first {
            if t - t0 < TAP_HOLD_S {
                self.flash.insert(idx, (code.to_string(), peak, t + TAP_HOLD_S));
            }
        }
    }

    /// One travel report.
    pub fn sample(&mut self, idx: usize, depth: f64, now: f64) {
        let Some(code) = self.code_of.get(&idx).cloned() else { return };
        if depth < NOISE_MM {
            self.depths.remove(&code);
            self.depths_idx.remove(&idx);
            self.lifting.remove(&idx);
            self.cleared(idx, &code, now);
        } else {
            self.seen.insert(idx, (now, code.clone()));
            match self.pressed.get(&idx).copied() {
                None => {
                    self.pressed.insert(idx, (now, depth));
                }
                Some((t0, peak)) if depth > peak => {
                    self.pressed.insert(idx, (t0, depth));
                }
                _ => {}
            }
            match self.depths_idx.get(&idx) {
                Some(&prev) if depth < prev => {
                    self.lifting.insert(idx);
                }
                _ => {
                    self.lifting.remove(&idx);
                }
            }
            self.depths.insert(code, depth);
            self.depths_idx.insert(idx, depth);
        }
        self.emit(idx, depth, now);
    }

    /// The time-based rules, run after every drain pass.
    pub fn tick(&mut self, now: f64) {
        if !self.seen.is_empty() && now - self.last_probe >= PROBE_EVERY_S {
            self.last_probe = now;
            let mut gone = Vec::new();
            for (&idx, (t, code)) in &self.seen {
                let down = self.is_key_down.as_ref().and_then(|probe| probe(idx));
                if down == Some(true) {
                    self.was_down.insert(idx);
                    continue;
                }
                let mm = self.depths_idx.get(&idx).copied().unwrap_or(0.0);
                let limit = match down {
                    Some(_) if mm < RESIDUE_MM || self.was_down.contains(&idx) => RELEASE_SILENCE_S,
                    // Deeper than that it is held, whatever the OS says: it does not know every key by its usual name
                    // (remapped ones), nor one held just above a deep actuation point.
                    Some(_) if mm < LOST_MM => STALE_S,
                    // Nobody to ask (Fn, Linux): a key last seen going up.
                    None if self.lifting.contains(&idx) => RELEASE_SILENCE_S,
                    _ => continue,
                };
                if now - t > limit {
                    gone.push((idx, code.clone()));
                }
            }
            for (idx, code) in gone {
                self.depths.remove(&code);
                self.depths_idx.remove(&idx);
                self.lifting.remove(&idx);
                self.cleared(idx, &code, now);
                self.emit(idx, 0.0, now);
            }
        }
        let depths_idx = &self.depths_idx;
        self.flash.retain(|idx, (_, _, until)| now <= *until && !depths_idx.contains_key(idx));
    }

    /// Last-reported depth per design code, plus tap flashes.
    pub fn snapshot(&self) -> BTreeMap<String, f64> {
        let mut out = self.depths.clone();
        for (code, mm, _) in self.flash.values() {
            out.entry(code.clone()).or_insert(*mm);
        }
        out
    }

    /// The same keyed by device index (the effect engine's key).
    pub fn snapshot_by_index(&self) -> BTreeMap<usize, f64> {
        let mut out = self.depths_idx.clone();
        for (&idx, (_, mm, _)) in &self.flash {
            out.entry(idx).or_insert(*mm);
        }
        out
    }

    pub fn clear(&mut self) {
        self.depths.clear();
        self.depths_idx.clear();
        self.flash.clear();
        self.lifting.clear();
        self.seen.clear();
        self.pressed.clear();
        self.was_down.clear();
    }
}

/// Seconds since a fixed process-wide origin (monotonic).
pub fn mono_now() -> f64 {
    static ORIGIN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Background travel-test reader: arms the stream, re-arms it every 0.8 s
/// (actuation writes can stop it), drains it and keeps [`LiveState`].
pub struct LiveReader {
    state: Arc<Mutex<LiveState>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    driver: Arc<dyn Driver>,
    indices: Vec<usize>,
}

impl LiveReader {
    pub fn new(driver: Arc<dyn Driver>, km: &KeyMap, indices: Option<Vec<usize>>) -> Self {
        Self {
            state: Arc::new(Mutex::new(LiveState::new(km))),
            stop: Arc::new(AtomicBool::new(true)),
            thread: None,
            driver,
            indices: indices.unwrap_or_else(|| km.indices()),
        }
    }

    pub fn indices(&self) -> &[usize] {
        &self.indices
    }

    /// Set the hooks before `start` (they run on the reader thread).
    pub fn set_hooks(&self, on_sample: Option<SampleHook>, is_key_down: Option<KeyDownProbe>) {
        let mut s = self.state.lock().unwrap();
        s.on_sample = on_sample;
        s.is_key_down = is_key_down;
    }

    pub fn start(&mut self) -> bool {
        if self.alive() {
            return true;
        }
        if self.driver.open_trigger_test(&self.indices).is_err() {
            return false;
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = stop.clone();
        let state = self.state.clone();
        let driver = self.driver.clone();
        let indices = self.indices.clone();
        self.thread = Some(std::thread::spawn(move || {
            let mut last_open = Instant::now();
            let mut dead = 0u32;
            let mut buf = Vec::with_capacity(256);
            while !stop.load(Ordering::SeqCst) {
                if last_open.elapsed() > Duration::from_millis(800) {
                    last_open = Instant::now();
                    let _ = driver.open_trigger_test(&indices);
                }
                buf.clear();
                match driver.poll_travel(&mut buf) {
                    Ok(_) => dead = 0,
                    Err(_) => {
                        dead += 1;
                        if dead > 50 {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                }
                let now = mono_now();
                {
                    let mut s = state.lock().unwrap();
                    for &(idx, depth) in &buf {
                        s.sample(idx, depth, now);
                    }
                    s.tick(now);
                }
                if buf.is_empty() {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }));
        true
    }

    /// The drain thread ran and exited on its own (a dead handle), not by `stop`.
    pub fn died(&self) -> bool {
        !self.stop.load(Ordering::SeqCst) && self.thread.as_ref().is_some_and(|t| t.is_finished())
    }

    /// True while the drain thread runs (it self-exits on a dead handle).
    pub fn alive(&self) -> bool {
        !self.stop.load(Ordering::SeqCst) && self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    pub fn snapshot(&self) -> BTreeMap<String, f64> {
        self.state.lock().unwrap().snapshot()
    }

    pub fn snapshot_by_index(&self) -> BTreeMap<usize, f64> {
        self.state.lock().unwrap().snapshot_by_index()
    }

    /// A cheap handle the effect engine can poll for depths.
    pub fn depth_source(&self) -> impl Fn() -> BTreeMap<usize, f64> + Send + Sync + 'static {
        let state = self.state.clone();
        move || state.lock().map(|s| s.snapshot_by_index()).unwrap_or_default()
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let deadline = Instant::now() + Duration::from_millis(500);
            while !t.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            if t.is_finished() {
                let _ = t.join();
            }
        }
        self.state.lock().unwrap().clear();
        let _ = self.driver.close_trigger_test();
    }
}

impl Drop for LiveReader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// What the calibration session has reported so far.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CalibStatus {
    pub codes: BTreeSet<String>,
    pub done: bool,
    /// Ended without a normal finish: reads kept failing or the firmware said so.
    pub failed: bool,
    /// The firmware's failure code (2/4), else None.
    pub fail_code: Option<u8>,
}

impl CalibStatus {
    /// Apply one frame; returns true when the calibrated set grew.
    pub fn apply(&mut self, frame: &CalibFrame, km: &KeyMap) -> bool {
        match frame {
            CalibFrame::Progress(idxs) => {
                let before = self.codes.len();
                for &i in idxs {
                    if let Some(c) = km.code_of(i) {
                        self.codes.insert(c.to_string());
                    }
                }
                self.codes.len() != before
            }
            CalibFrame::Done => {
                self.done = true;
                false
            }
            CalibFrame::Failed(code) => {
                // A late 2/4 after `done` must not turn success into "aborted".
                if !self.done {
                    self.failed = true;
                    self.fail_code = Some(*code);
                }
                false
            }
        }
    }
}

pub type CalibHook = Box<dyn FnMut(&BTreeSet<String>) + Send>;

/// Reads the calibration stream; `on_change` repaints the board when the set grows.
pub struct CalibrationReader {
    status: Arc<Mutex<CalibStatus>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl CalibrationReader {
    pub fn start(driver: Arc<dyn Driver>, km: KeyMap, mut on_change: Option<CalibHook>) -> Self {
        let status = Arc::new(Mutex::new(CalibStatus::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp) = (status.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            if let Some(h) = on_change.as_mut() {
                h(&BTreeSet::new()); // initial dim frame
            }
            let mut dead = 0u32;
            let mut frames = Vec::new();
            while !sp.load(Ordering::SeqCst) {
                frames.clear();
                if driver.poll_calibration(&mut frames).is_err() {
                    dead += 1;
                    if dead > 50 {
                        st.lock().unwrap().failed = true;
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                dead = 0;
                for f in &frames {
                    let (grew, codes, failed) = {
                        let mut s = st.lock().unwrap();
                        let grew = s.apply(f, &km);
                        (grew, s.codes.clone(), s.fail_code.is_some())
                    };
                    if grew {
                        if let Some(h) = on_change.as_mut() {
                            h(&codes);
                        }
                    }
                    if failed {
                        return;
                    }
                }
            }
        });
        Self { status, stop, thread: Some(thread) }
    }

    pub fn status(&self) -> CalibStatus {
        self.status.lock().unwrap().clone()
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let deadline = Instant::now() + Duration::from_millis(500);
            while !t.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            if t.is_finished() {
                let _ = t.join();
            }
        }
    }
}

impl Drop for CalibrationReader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// HID usage -> Windows virtual-key for the keys a 60/65/68 % board has
/// (device_state._HID_TO_VK), for the stale-key rule's OS probe.
pub fn hid_to_vk(hid: u32) -> Option<u32> {
    Some(match hid {
        0x04..=0x1D => 0x41 + (hid - 0x04),
        0x1E..=0x26 => 0x31 + (hid - 0x1E),
        0x27 => 0x30,
        0x28 => 0x0D, 0x29 => 0x1B, 0x2A => 0x08, 0x2B => 0x09, 0x2C => 0x20,
        0x2D => 0xBD, 0x2E => 0xBB, 0x2F => 0xDB, 0x30 => 0xDD, 0x31 => 0xDC,
        0x33 => 0xBA, 0x34 => 0xDE, 0x35 => 0xC0, 0x36 => 0xBC, 0x37 => 0xBE,
        0x38 => 0xBF, 0x39 => 0x14,
        0x3A..=0x45 => 0x70 + (hid - 0x3A),
        0x49 => 0x2D, 0x4A => 0x24, 0x4B => 0x21, 0x4C => 0x2E, 0x4D => 0x23, 0x4E => 0x22,
        0x4F => 0x27, 0x50 => 0x25, 0x51 => 0x28, 0x52 => 0x26,
        0xE0 => 0xA2, 0xE1 => 0xA0, 0xE2 => 0xA4, 0xE3 => 0x5B,
        0xE4 => 0xA3, 0xE5 => 0xA1, 0xE6 => 0xA5, 0xE7 => 0x5C,
        _ => return None,
    })
}

/// HID usage -> macOS virtual key code (`kVK_*` in Carbon's Events.h), for the same probe. Caps Lock is left out:
/// macOS reports its light, not whether it is pressed.
pub fn hid_to_mac(hid: u32) -> Option<u16> {
    Some(match hid {
        0x04 => 0x00, 0x05 => 0x0B, 0x06 => 0x08, 0x07 => 0x02, 0x08 => 0x0E, 0x09 => 0x03,
        0x0A => 0x05, 0x0B => 0x04, 0x0C => 0x22, 0x0D => 0x26, 0x0E => 0x28, 0x0F => 0x25,
        0x10 => 0x2E, 0x11 => 0x2D, 0x12 => 0x1F, 0x13 => 0x23, 0x14 => 0x0C, 0x15 => 0x0F,
        0x16 => 0x01, 0x17 => 0x11, 0x18 => 0x20, 0x19 => 0x09, 0x1A => 0x0D, 0x1B => 0x07,
        0x1C => 0x10, 0x1D => 0x06, 0x1E => 0x12, 0x1F => 0x13, 0x20 => 0x14, 0x21 => 0x15,
        0x22 => 0x17, 0x23 => 0x16, 0x24 => 0x1A, 0x25 => 0x1C, 0x26 => 0x19, 0x27 => 0x1D,
        0x28 => 0x24, 0x29 => 0x35, 0x2A => 0x33, 0x2B => 0x30, 0x2C => 0x31, 0x2D => 0x1B,
        0x2E => 0x18, 0x2F => 0x21, 0x30 => 0x1E, 0x31 => 0x2A, 0x33 => 0x29, 0x34 => 0x27,
        0x35 => 0x32, 0x36 => 0x2B, 0x37 => 0x2F, 0x38 => 0x2C, 0x3A => 0x7A, 0x3B => 0x78,
        0x3C => 0x63, 0x3D => 0x76, 0x3E => 0x60, 0x3F => 0x61, 0x40 => 0x62, 0x41 => 0x64,
        0x42 => 0x65, 0x43 => 0x6D, 0x44 => 0x67, 0x45 => 0x6F, 0x49 => 0x72, 0x4A => 0x73,
        0x4B => 0x74, 0x4C => 0x75, 0x4D => 0x77, 0x4E => 0x79, 0x4F => 0x7C, 0x50 => 0x7B,
        0x51 => 0x7D, 0x52 => 0x7E, 0x65 => 0x6E, 0xE0 => 0x3B, 0xE1 => 0x38, 0xE2 => 0x3A,
        0xE3 => 0x37, 0xE4 => 0x3E, 0xE5 => 0x3C, 0xE6 => 0x3D, 0xE7 => 0x36,
        _ => return None,
    })
}
