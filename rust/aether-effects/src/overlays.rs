//! "Status on keys" (port of the compositing half of overlays.py): CPU / RAM /
//! GPU bars, Pomodoro progress + phase pulse and `flash(color, ms)`, painted
//! over the frame the engine is about to stream. The typing mode's lights
//! ([`OverlayLayer::set_typing`]) go over all of that.
//!
//! No OS code lives here. Sensor values come from a [`SensorSource`] the host
//! implements (GetSystemTimes / GlobalMemoryStatusEx / nvidia-smi), or are
//! pushed with [`OverlayLayer::set_value`]. The layer never sees a keystroke.
//! `now` is seconds on one monotonic clock (the engine's [`crate::now_s`]).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::{json, Map, Value};

use crate::color::Rgb;
use crate::engine::{now_s, OverlayHook};

pub const IDS: [&str; 4] = ["cpu", "ram", "gpu", "pomodoro"];
pub const SENSOR_IDS: [&str; 3] = ["cpu", "ram", "gpu"];

pub fn label(oid: &str) -> &'static str {
    match oid {
        "cpu" => "CPU",
        "ram" => "RAM",
        "gpu" => "GPU",
        _ => "Pomodoro",
    }
}

pub fn row_name(oid: &str) -> &'static str {
    match oid {
        "cpu" => "number row",
        "ram" => "QWERTY row",
        "gpu" => "home row",
        _ => "shift row",
    }
}

/// Design codes of each overlay's keys, left to right.
pub fn row_codes(oid: &str) -> &'static [&'static str] {
    match oid {
        "cpu" => &["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
        "ram" => &["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P"],
        "gpu" => &["A", "S", "D", "F", "G", "H", "J", "K", "L", "Semi"],
        _ => &["LShift", "Z", "X", "C", "V", "B", "N", "M", "Comma", "Dot", "Slash", "RShift"],
    }
}

/// `{overlay id: device indices}` from the key map's code -> index table
/// (codes the board lacks are skipped, like `KeyMap.indices_for_codes`).
pub fn rows_from_codes(index_of_code: &BTreeMap<String, usize>) -> BTreeMap<String, Vec<usize>> {
    IDS.iter()
        .map(|oid| {
            (oid.to_string(), row_codes(oid).iter().filter_map(|c| index_of_code.get(*c).copied()).collect())
        })
        .collect()
}

/// Device indices for colours named by design code (the typing lights: "A".."Z",
/// "Space", "Tab", "Enter"). Keys the board lacks are skipped.
pub fn typing_keys<'a>(
    index_of_code: impl Fn(&str) -> Option<usize>,
    colors: impl IntoIterator<Item = (&'a str, Rgb)>,
) -> BTreeMap<usize, Rgb> {
    colors.into_iter().filter_map(|(code, rgb)| Some((index_of_code(code)?, rgb))).collect()
}

pub const TRACK: Rgb = [14, 14, 22];
/// The soft white every key is while the typing (writing) mode is on, at the user's full brightness.
pub const CALM_WHITE: Rgb = [180, 180, 180];
const LOAD_STOPS: [(f64, Rgb); 3] = [(0.0, [0, 210, 80]), (0.65, [255, 170, 0]), (0.9, [255, 30, 30])];
const RAM_STOPS: [(f64, Rgb); 3] = [(0.0, [0, 170, 255]), (0.75, [110, 80, 255]), (0.92, [255, 40, 120])];
pub const POMO_WORK_RGB: Rgb = [255, 80, 40];
pub const POMO_BREAK_RGB: Rgb = [0, 220, 120];
pub const PHASE_FLASH_MS: i64 = 700;
pub const PHASE_FLASH_WINDOW_S: f64 = 1.5;
pub const FLASH_MIN_MS: i64 = 50;
pub const FLASH_MAX_MS: i64 = 5000;
pub const FLASH_KEEP: usize = 8;
pub const RAINBOW: [Rgb; 6] =
    [[255, 0, 0], [255, 160, 0], [255, 255, 0], [0, 220, 0], [0, 120, 255], [160, 0, 255]];

// ---- colour + bar maths ----

/// `unit`: clamp to 0..1; `None` for NaN.
pub fn unit(v: f64) -> Option<f64> {
    if v.is_nan() {
        None
    } else {
        Some(v.clamp(0.0, 1.0))
    }
}

/// `mix` with Python's round-half-even.
pub fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    let ch = |i: usize| (a[i] as f64 + (b[i] as f64 - a[i] as f64) * t).round_ties_even() as u8;
    [ch(0), ch(1), ch(2)]
}

fn ramp(stops: &[(f64, Rgb)], v: Option<f64>) -> Rgb {
    let v = v.and_then(unit).unwrap_or(0.0);
    if v <= stops[0].0 {
        return stops[0].1;
    }
    for w in stops.windows(2) {
        let ((p0, c0), (p1, c1)) = (w[0], w[1]);
        if v <= p1 {
            return mix(c0, c1, (v - p0) / (p1 - p0));
        }
    }
    stops[stops.len() - 1].1
}

pub fn color_for(oid: &str, value: Option<f64>) -> Rgb {
    ramp(if oid == "ram" { &RAM_STOPS } else { &LOAD_STOPS }, value)
}

/// Per-key fill 0..1 of an n-key bar.
pub fn bar_levels(value: Option<f64>, n: usize) -> Vec<f64> {
    match value.and_then(unit) {
        None => vec![0.0; n],
        Some(v) => (0..n).map(|i| (v * n as f64 - i as f64).clamp(0.0, 1.0)).collect(),
    }
}

pub fn paint_bar(frame: &mut BTreeMap<usize, Rgb>, indices: &[usize], value: Option<f64>, color: Rgb) {
    for (&idx, lv) in indices.iter().zip(bar_levels(value, indices.len())) {
        frame.insert(idx, mix(TRACK, color, lv));
    }
}

/// CPU load 0..1 between two `(idle, total)` counter samples.
pub fn cpu_load(prev: Option<(u64, u64)>, cur: Option<(u64, u64)>) -> Option<f64> {
    let (p, c) = (prev?, cur?);
    let dt = c.1 as f64 - p.1 as f64;
    if dt <= 0.0 {
        return None;
    }
    unit(1.0 - (c.0 as f64 - p.0 as f64) / dt)
}

/// nvidia-smi csv (one utilization % per GPU) -> busiest GPU 0..1.
pub fn parse_gpu_output(text: &str) -> Option<f64> {
    let m = text.lines().filter_map(|l| l.trim().parse::<f64>().ok()).fold(None, |a: Option<f64>, v| {
        Some(a.map_or(v, |x| x.max(v)))
    })?;
    unit(m / 100.0)
}

// ---- Pomodoro ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Work,
    Brk,
}

impl Phase {
    pub fn as_str(&self) -> &'static str {
        match self {
            Phase::Work => "work",
            Phase::Brk => "break",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PomoState {
    pub phase: Phase,
    pub remaining_s: f64,
    pub progress: f64,
    pub elapsed_s: f64,
}

#[derive(Debug, Clone)]
pub struct Pomodoro {
    work_s: f64,
    break_s: f64,
    start: Option<f64>,
}

impl Default for Pomodoro {
    fn default() -> Self {
        Pomodoro::new(1500.0, 300.0)
    }
}

impl Pomodoro {
    pub fn new(work_s: f64, break_s: f64) -> Self {
        Pomodoro { work_s: work_s.max(1.0), break_s: break_s.max(1.0), start: None }
    }
    pub fn running(&self) -> bool {
        self.start.is_some()
    }
    pub fn start(&mut self, now: f64) {
        self.start = Some(now);
    }
    pub fn stop(&mut self) {
        self.start = None;
    }
    pub fn state(&self, now: f64) -> Option<PomoState> {
        let s = self.start?;
        let cycle = self.work_s + self.break_s;
        let pos = crate::color::pymod((now - s).max(0.0), cycle);
        Some(if pos < self.work_s {
            PomoState { phase: Phase::Work, remaining_s: self.work_s - pos, progress: pos / self.work_s, elapsed_s: pos }
        } else {
            let el = pos - self.work_s;
            PomoState { phase: Phase::Brk, remaining_s: self.break_s - el, progress: el / self.break_s, elapsed_s: el }
        })
    }
}

pub fn phase_color(p: Phase) -> Rgb {
    if p == Phase::Brk {
        POMO_BREAK_RGB
    } else {
        POMO_WORK_RGB
    }
}

// ---- the layer ----

struct LayerState {
    on: BTreeMap<String, bool>,
    val: BTreeMap<String, Option<f64>>,
    flashes: Vec<(Rgb, f64, i64)>,
    last_phase: Option<Phase>,
    pomodoro: Pomodoro,
    typing: Option<BTreeMap<usize, Rgb>>,
    /// How much of [`CALM_WHITE`] the typing mode shows: the user's brightness, 0 where their lighting is off.
    calm_level: f64,
}

impl LayerState {
    fn add_flash(&mut self, rgb: Rgb, now: f64, ms: i64) {
        self.flashes.push((rgb, now, ms));
        if self.flashes.len() > FLASH_KEEP {
            let n = self.flashes.len() - FLASH_KEEP;
            self.flashes.drain(..n);
        }
    }
}

/// Shared between the host's threads (values, toggles, flash) and the engine
/// thread (`apply`); all state sits behind one lock.
pub struct OverlayLayer {
    rows: BTreeMap<String, Vec<usize>>,
    all: Vec<usize>,
    blank_base: bool,
    st: Mutex<LayerState>,
}

impl OverlayLayer {
    /// `blank_base`: with any overlay on, the lighting underneath goes dark
    /// (Python default `True`).
    pub fn new(rows: BTreeMap<String, Vec<usize>>, all_indices: Vec<usize>, pomodoro: Pomodoro, blank_base: bool) -> Self {
        OverlayLayer {
            rows,
            all: all_indices,
            blank_base,
            st: Mutex::new(LayerState {
                on: IDS.iter().map(|k| (k.to_string(), false)).collect(),
                val: SENSOR_IDS.iter().map(|k| (k.to_string(), None)).collect(),
                flashes: Vec::new(),
                last_phase: None,
                pomodoro,
                typing: None,
                calm_level: 1.0,
            }),
        }
    }

    pub fn rows(&self) -> &BTreeMap<String, Vec<usize>> {
        &self.rows
    }

    pub fn set_enabled(&self, oid: &str, on: bool) {
        self.set_enabled_at(oid, on, now_s());
    }

    pub fn set_enabled_at(&self, oid: &str, on: bool, now: f64) {
        let mut s = self.st.lock().unwrap();
        let Some(was) = s.on.get(oid).copied() else { return };
        s.on.insert(oid.to_string(), on);
        if oid == "pomodoro" {
            if on && !was {
                s.pomodoro.start(now);
            }
            if !on {
                s.pomodoro.stop();
            }
            if on != was {
                s.last_phase = None;
            }
        } else if !on {
            s.val.insert(oid.to_string(), None);
        }
    }

    pub fn enabled(&self, oid: &str) -> bool {
        self.st.lock().unwrap().on.get(oid).copied().unwrap_or(false)
    }

    pub fn any_enabled(&self) -> bool {
        let s = self.st.lock().unwrap();
        s.typing.is_some() || s.on.values().any(|v| *v)
    }

    /// The typing mode's lights. While this is `Some` the layer owns the whole board: every key is the calm white
    /// ([`CALM_WHITE`] at [`Self::set_calm_level`]), whatever effect, status bar or flash is running underneath, and
    /// then these keys take these colours on top. `Some`, even with no key, keeps the layer on
    /// ([`Self::any_enabled`]), so a carrier stays up between suggestions; `None` is typing lights off, and the
    /// user's lighting shows again.
    pub fn set_typing(&self, keys: Option<BTreeMap<usize, Rgb>>) {
        self.st.lock().unwrap().typing = keys;
    }

    /// How much of the calm white shows, 0 to 1: the user's brightness. 0 is a dark board: their lighting is
    /// switched off, or only the likely letters are to be seen.
    pub fn set_calm_level(&self, level: f64) {
        self.st.lock().unwrap().calm_level = if level.is_nan() { 0.0 } else { level.clamp(0.0, 1.0) };
    }

    pub fn calm_level(&self) -> f64 {
        self.st.lock().unwrap().calm_level
    }

    pub fn typing(&self) -> Option<BTreeMap<usize, Rgb>> {
        self.st.lock().unwrap().typing.clone()
    }

    /// True while a sensor overlay is on (the host should run its 1 s sampler).
    pub fn any_sensor_enabled(&self) -> bool {
        let s = self.st.lock().unwrap();
        SENSOR_IDS.iter().any(|k| s.on[*k])
    }

    pub fn set_value(&self, oid: &str, value: Option<f64>) {
        let mut s = self.st.lock().unwrap();
        if s.val.contains_key(oid) {
            s.val.insert(oid.to_string(), value.and_then(unit));
        }
    }

    pub fn value(&self, oid: &str) -> Option<f64> {
        self.st.lock().unwrap().val.get(oid).copied().flatten()
    }

    pub fn flash(&self, rgb: Rgb, ms: i64) {
        self.flash_at(rgb, ms, now_s());
    }

    pub fn flash_at(&self, rgb: Rgb, ms: i64, now: f64) {
        self.st.lock().unwrap().add_flash(rgb, now, ms.clamp(FLASH_MIN_MS, FLASH_MAX_MS));
    }

    pub fn pomodoro_state(&self, now: f64) -> Option<PomoState> {
        let s = self.st.lock().unwrap();
        if !s.on["pomodoro"] {
            return None;
        }
        s.pomodoro.state(now)
    }

    /// Paint the enabled overlays, live flashes and the typing lights onto `frame`.
    pub fn apply(&self, frame: &mut BTreeMap<usize, Rgb>, now: f64) {
        let (on, vals, st, flashes, typing, calm_level) = {
            let mut s = self.st.lock().unwrap();
            let on = s.on.clone();
            let vals = s.val.clone();
            let st = if on["pomodoro"] { s.pomodoro.state(now) } else { None };
            if let Some(p) = st {
                if let Some(last) = s.last_phase {
                    if p.phase != last && p.elapsed_s < PHASE_FLASH_WINDOW_S {
                        s.add_flash(phase_color(p.phase), now, PHASE_FLASH_MS);
                    }
                }
                s.last_phase = Some(p.phase);
            }
            s.flashes.retain(|f| now - f.1 < f.2 as f64 / 1000.0);
            (on, vals, st, s.flashes.clone(), s.typing.clone(), s.calm_level)
        };
        // The typing mode owns the board: no effect, status bar or flash shows through, even on a key it names no
        // colour for. (The state above went on advancing, so they pick up where they would be.)
        if let Some(keys) = typing {
            frame.clear();
            let calm = mix([0, 0, 0], CALM_WHITE, calm_level);
            for &idx in &self.all {
                frame.insert(idx, calm);
            }
            frame.extend(keys);
            return;
        }
        if self.blank_base && on.values().any(|v| *v) {
            for &idx in &self.all {
                frame.insert(idx, [0, 0, 0]);
            }
        }
        for oid in SENSOR_IDS {
            if on[oid] {
                if let Some(row) = self.rows.get(oid).filter(|r| !r.is_empty()) {
                    let v = vals[oid];
                    paint_bar(frame, row, v, color_for(oid, v));
                }
            }
        }
        if let Some(p) = st {
            if let Some(row) = self.rows.get("pomodoro").filter(|r| !r.is_empty()) {
                paint_bar(frame, row, Some(p.progress), phase_color(p.phase));
            }
        }
        for (rgb, t0, ms) in flashes {
            let a = 1.0 - (now - t0) / (ms as f64 / 1000.0);
            for &idx in &self.all {
                let cur = frame.get(&idx).copied().unwrap_or([0, 0, 0]);
                frame.insert(idx, mix(cur, rgb, a));
            }
        }
    }

    /// The hook to give `Engine::set_overlay` (shares this layer).
    pub fn hook(self: &Arc<Self>) -> OverlayHook {
        let me = self.clone();
        Box::new(move |frame, now| me.apply(frame, now))
    }
}

/// What the host reads from the OS once per sampler tick. Every method may
/// return `None` ("not available / failed this tick").
pub trait SensorSource {
    /// System CPU counters `(idle, total)`; the sampler differences them.
    fn cpu_counters(&mut self) -> Option<(u64, u64)>;
    /// Physical memory in use, 0..1.
    fn memory_load(&mut self) -> Option<f64>;
    /// Busiest GPU, 0..1 (`None` when there is no probe).
    fn gpu_load(&mut self) -> Option<f64>;
}

/// The `Sampler.sample_once` logic without a thread: the host calls
/// `sample_once` every second while [`OverlayLayer::any_sensor_enabled`].
#[derive(Default)]
pub struct Sampler {
    prev_cpu: Option<(u64, u64)>,
}

impl Sampler {
    pub fn new() -> Self {
        Sampler::default()
    }

    pub fn sample_once(&mut self, layer: &OverlayLayer, src: &mut dyn SensorSource) {
        if layer.enabled("cpu") {
            let cur = src.cpu_counters();
            layer.set_value("cpu", cpu_load(self.prev_cpu, cur));
            self.prev_cpu = cur;
        } else {
            self.prev_cpu = None;
        }
        if layer.enabled("ram") {
            layer.set_value("ram", src.memory_load());
        }
        if layer.enabled("gpu") {
            layer.set_value("gpu", src.gpu_load());
        }
    }
}

// ---- carrier ----

/// What `Api.set_light` / `set_custom_colors` last saw.
#[derive(Debug, Clone)]
pub enum LightSrc {
    Light {
        fg: Rgb,
        bg: Rgb,
        brightness: f64,
        power_on: bool,
        full_color: bool,
    },
    Custom {
        colors: BTreeMap<usize, Rgb>,
        brightness: f64,
    },
}

/// A zone the carrier asks the engine to run (rainbow wave).
#[derive(Debug, Clone, PartialEq)]
pub struct CarrierZone {
    pub indices: Vec<usize>,
    pub mode: String,
    pub palette: Vec<Rgb>,
    pub bg: Rgb,
    pub speed: f64,
    pub bright: f64,
    pub direction: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CarrierPlan {
    pub zones: Vec<CarrierZone>,
    pub bg: Rgb,
    pub base: BTreeMap<usize, Rgb>,
}

/// Host rendering of the firmware lighting the overlays sit on.
pub fn carrier_plan(src: Option<&LightSrc>, indices: &[usize], bright_max: f64) -> CarrierPlan {
    let black = CarrierPlan { zones: vec![], bg: [0, 0, 0], base: BTreeMap::new() };
    let Some(src) = src else { return black };
    let bm = if bright_max == 0.0 { 1.0 } else { bright_max };
    let scale = |v: f64| (v / bm).clamp(0.0, 1.0);
    match src {
        LightSrc::Custom { colors, brightness } => {
            let s = scale(*brightness);
            CarrierPlan {
                zones: vec![],
                bg: [0, 0, 0],
                base: colors.iter().map(|(&i, &c)| (i, mix([0, 0, 0], c, s))).collect(),
            }
        }
        LightSrc::Light { fg, bg, brightness, power_on, full_color } => {
            if !power_on {
                return black;
            }
            let s = scale(*brightness);
            if *full_color {
                let zone = CarrierZone {
                    indices: indices.to_vec(),
                    mode: "wave".into(),
                    palette: RAINBOW.to_vec(),
                    bg: [0, 0, 0],
                    speed: 0.5,
                    bright: s,
                    direction: 0,
                };
                return CarrierPlan { zones: vec![zone], bg: [0, 0, 0], base: BTreeMap::new() };
            }
            let f = mix([0, 0, 0], *fg, s);
            CarrierPlan { zones: vec![], bg: mix([0, 0, 0], *bg, s), base: indices.iter().map(|&i| (i, f)).collect() }
        }
    }
}

// ---- per-profile preferences (settings.json top-level "overlays") ----

pub const PREFS_KEY: &str = "overlays";
pub const MAX_PROFILE_ID: usize = 64;

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Prefs {
    pub profiles: BTreeMap<String, BTreeMap<String, bool>>,
    /// `workMin` / `breakMin` when present and numeric.
    pub pomodoro: BTreeMap<String, f64>,
}

impl Prefs {
    /// From the whole settings.json value; anything malformed is dropped.
    pub fn from_settings(settings: &Value) -> Prefs {
        let mut out = Prefs::default();
        let Some(raw) = settings.get(PREFS_KEY).and_then(|v| v.as_object()) else { return out };
        if let Some(profs) = raw.get("profiles").and_then(|v| v.as_object()) {
            for (pid, tog) in profs {
                if let Some(tog) = tog.as_object() {
                    if !pid.is_empty() && pid.chars().count() <= MAX_PROFILE_ID {
                        out.profiles.insert(
                            pid.clone(),
                            IDS.iter().map(|k| (k.to_string(), truthy(tog.get(*k)))).collect(),
                        );
                    }
                }
            }
        }
        if let Some(p) = raw.get("pomodoro").and_then(|v| v.as_object()) {
            for k in ["workMin", "breakMin"] {
                if let Some(n) = p.get(k).filter(|v| v.is_number()).and_then(|v| v.as_f64()) {
                    out.pomodoro.insert(k.to_string(), n);
                }
            }
        }
        out
    }

    /// All four toggles for a profile (missing = off).
    pub fn toggles_for(&self, pid: &str) -> BTreeMap<String, bool> {
        let mut t: BTreeMap<String, bool> = IDS.iter().map(|k| (k.to_string(), false)).collect();
        if let Some(p) = self.profiles.get(pid) {
            t.extend(p.clone());
        }
        t
    }

    /// `(work_s, break_s)`: workMin 1..180 / breakMin 1..60, default 25 / 5.
    pub fn pomodoro_seconds(&self) -> (f64, f64) {
        let w = self.pomodoro.get("workMin").copied().unwrap_or(25.0).clamp(1.0, 180.0);
        let b = self.pomodoro.get("breakMin").copied().unwrap_or(5.0).clamp(1.0, 60.0);
        (w * 60.0, b * 60.0)
    }
}

/// `save_toggle` on an in-memory settings value: read-modify-write ONE toggle
/// of one profile, every other key kept. The host persists the value.
pub fn save_toggle(settings: &mut Value, pid: &str, oid: &str, on: bool) {
    if !settings.is_object() {
        *settings = Value::Object(Map::new());
    }
    let root = settings.as_object_mut().unwrap();
    let block = root.entry(PREFS_KEY).or_insert_with(|| json!({}));
    if !block.is_object() {
        *block = json!({});
    }
    let block = block.as_object_mut().unwrap();
    let profs = block.entry("profiles").or_insert_with(|| json!({}));
    if !profs.is_object() {
        *profs = json!({});
    }
    let profs = profs.as_object_mut().unwrap();
    let tog = profs.entry(pid.to_string()).or_insert_with(|| json!({}));
    if !tog.is_object() {
        *tog = json!({});
    }
    tog.as_object_mut().unwrap().insert(oid.to_string(), Value::Bool(on));
}

// ---- manager ----

/// Whether the GPU probe works (host-supplied; Python `GpuProbe`).
#[derive(Debug, Clone, Default)]
pub struct GpuInfo {
    pub available: bool,
    pub reason: Option<String>,
}

/// Toggles (per profile), availability and the `get_overlays` payload.
/// Persistence is the host's: after `set` it writes `settings()` out.
pub struct OverlayManager {
    pub layer: Arc<OverlayLayer>,
    settings: Value,
    pid: Option<String>,
    pref: BTreeMap<String, bool>,
    sensor_ok: BTreeMap<String, bool>,
    gpu: GpuInfo,
}

impl OverlayManager {
    /// `settings`: the whole settings.json value. `cpu_ok` / `ram_ok`: did a
    /// probe read succeed at startup. `all_indices`: every key of the board.
    pub fn new(
        rows: BTreeMap<String, Vec<usize>>,
        all_indices: Vec<usize>,
        settings: Value,
        cpu_ok: bool,
        ram_ok: bool,
        gpu: GpuInfo,
    ) -> Self {
        let (w, b) = Prefs::from_settings(&settings).pomodoro_seconds();
        OverlayManager {
            layer: Arc::new(OverlayLayer::new(rows, all_indices, Pomodoro::new(w, b), true)),
            settings,
            pid: None,
            pref: IDS.iter().map(|k| (k.to_string(), false)).collect(),
            sensor_ok: [("cpu".to_string(), cpu_ok), ("ram".to_string(), ram_ok)].into_iter().collect(),
            gpu,
        }
    }

    pub fn set_gpu(&mut self, gpu: GpuInfo) {
        self.gpu = gpu;
    }

    pub fn settings(&self) -> &Value {
        &self.settings
    }

    pub fn availability(&self, oid: &str) -> (bool, Option<String>) {
        let have = self.layer.rows().get(oid).map(|r| r.len()).unwrap_or(0);
        if have != row_codes(oid).len() {
            return (false, Some(format!("This keyboard has no complete {}", row_name(oid))));
        }
        if self.sensor_ok.get(oid) == Some(&false) {
            return (false, Some(format!("{} load is not available on this system", label(oid))));
        }
        if oid == "gpu" && !self.gpu.available {
            return (false, self.gpu.reason.clone());
        }
        (true, None)
    }

    fn apply(&self, now: f64) {
        for oid in IDS {
            self.layer.set_enabled_at(oid, self.pref[oid] && self.availability(oid).0, now);
        }
    }

    pub fn follow_profile(&mut self, pid: &str, now: f64) {
        self.pid = Some(pid.to_string());
        self.pref = Prefs::from_settings(&self.settings).toggles_for(pid);
        self.apply(now);
    }

    /// `set_overlay` bridge: `{"ok": .., "error"|"id"/"on": ..}`.
    pub fn set(&mut self, oid: &str, on: bool, now: f64) -> Value {
        if !IDS.contains(&oid) {
            return json!({"ok": false, "error": format!("unknown overlay '{}'", oid)});
        }
        let (ok, reason) = self.availability(oid);
        if on && !ok {
            return json!({"ok": false, "error": reason});
        }
        self.pref.insert(oid.to_string(), on);
        let pid = self.pid.clone().unwrap_or_else(|| "p1".into());
        save_toggle(&mut self.settings, &pid, oid, on);
        self.apply(now);
        json!({"ok": true, "id": oid, "on": self.layer.enabled(oid)})
    }

    pub fn any_on(&self) -> bool {
        self.layer.any_enabled()
    }

    /// `get_overlays` payload.
    pub fn status(&self, now: f64) -> Value {
        self.apply(now);
        let st = self.layer.pomodoro_state(now);
        let mut rows = Vec::new();
        for oid in IDS {
            let (ok, reason) = self.availability(oid);
            let value = if SENSOR_IDS.contains(&oid) { self.layer.value(oid) } else { st.map(|s| s.progress) };
            let mut e = json!({"id": oid, "label": label(oid), "row": row_name(oid),
                "on": self.layer.enabled(oid), "available": ok, "reason": reason, "value": value});
            if oid == "pomodoro" {
                if let Some(s) = st {
                    e["phase"] = json!(s.phase.as_str());
                    e["remaining_s"] = json!(s.remaining_s.ceil() as i64);
                }
            }
            rows.push(e);
        }
        json!({"overlays": rows, "pomodoro": {
            "phase": st.map(|s| s.phase.as_str()),
            "remaining_s": st.map(|s| s.remaining_s.ceil() as i64)}})
    }
}
