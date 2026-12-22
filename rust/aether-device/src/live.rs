//! Live travel (port of `device_state.LiveReader`) and calibration
//! (`device_state.CalibrationReader`) readers.
//!
//! The per-key bookkeeping is a pure state machine ([`LiveState`]) fed with
//! `(index, depth, now)` samples, so the release/stale/tap rules are tested
//! without threads or hardware. [`LiveReader`] runs it on a thread over
//! [`Driver::poll_travel`].

use crate::driver::{CalibFrame, Driver};
use crate::keymap::KeyMap;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Below this a fresh report clears the key.
pub const NOISE_MM: f64 = 0.05;
/// A key whose last report moved UP is cleared after this much silence.
pub const RELEASE_SILENCE_S: f64 = 0.15;
/// A silent key the OS says is up is cleared after this long.
pub const STALE_S: f64 = 1.0;
/// Presses shorter than this stay visible at their peak until this long after release.
pub const TAP_HOLD_S: f64 = 0.12;

pub type SampleHook = Box<dyn FnMut(usize, f64, f64) + Send>;
pub type KeyDownProbe = Box<dyn Fn(usize) -> Option<bool> + Send>;

/// Per-key depth bookkeeping. Times are seconds on a monotonic clock.
pub struct LiveState {
    code_of: HashMap<usize, String>,
    depths: BTreeMap<String, f64>,
    depths_idx: BTreeMap<usize, f64>,
    lifting: HashMap<usize, (f64, String)>,
    seen: HashMap<usize, (f64, String)>,
    pressed: HashMap<usize, (f64, f64)>,
    flash: HashMap<usize, (String, f64, f64)>,
    last_stale: f64,
    pub on_sample: Option<SampleHook>,
    pub is_key_down: Option<KeyDownProbe>,
}

impl LiveState {
    pub fn new(km: &KeyMap) -> Self {
        Self {
            code_of: km.code_of_index.iter().map(|(&i, c)| (i, c.clone())).collect(),
            depths: BTreeMap::new(),
            depths_idx: BTreeMap::new(),
            lifting: HashMap::new(),
            seen: HashMap::new(),
            pressed: HashMap::new(),
            flash: HashMap::new(),
            last_stale: 0.0,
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
                    self.lifting.insert(idx, (now, code.clone()));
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
        let expired: Vec<(usize, String)> = self
            .lifting
            .iter()
            .filter(|(_, (t, _))| now - t > RELEASE_SILENCE_S)
            .map(|(&i, (_, c))| (i, c.clone()))
            .collect();
        for (idx, code) in expired {
            self.depths.remove(&code);
            self.depths_idx.remove(&idx);
            self.lifting.remove(&idx);
            self.cleared(idx, &code, now);
            self.emit(idx, 0.0, now);
        }
        if !self.seen.is_empty() && self.is_key_down.is_some() && now - self.last_stale > 0.25 {
            self.last_stale = now;
            let silent: Vec<(usize, String)> = self
                .seen
                .iter()
                .filter(|(_, (t, _))| now - t > STALE_S)
                .map(|(&i, (_, c))| (i, c.clone()))
                .collect();
            for (idx, code) in silent {
                let down = (self.is_key_down.as_ref().unwrap())(idx);
                if down == Some(false) {
                    self.depths.remove(&code);
                    self.depths_idx.remove(&idx);
                    self.lifting.remove(&idx);
                    self.pressed.remove(&idx);
                    self.seen.remove(&idx);
                    self.emit(idx, 0.0, now);
                } else {
                    self.seen.insert(idx, (now, code)); // re-check in STALE_S
                }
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
