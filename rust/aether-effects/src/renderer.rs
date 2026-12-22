//! The pure renderer: zones -> frames. No threads, no clock, no I/O.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Deserializer};

use crate::color::{gamma, Rgb, PRESSURE_ACT_REFRESH_S};
use crate::gens::{self, ZoneState};
use crate::music::{self, MusicLayout, MusicSnapshot};
use crate::rng::Rng;

/// Default stream rate. 120 saturated the USB pipe (see effects.py); the
/// engine is time-based so speed is unchanged. A board can only LOWER it.
pub const FPS: f64 = 60.0;
/// Effect modes that consume live key travel (a depth source).
pub const PRESS_REACTIVE: [&str; 6] = ["reactive", "ripple", "speedres", "cross", "fireworks", "pressure"];
/// Hard ceiling on live particles per zone.
pub const MAX_PARTICLES: usize = 96;

/// One key of the board, from the app's key map.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyPos {
    pub index: usize,
    /// Design code (needed by the calibrate generator).
    pub code: String,
    pub x: f64,
    pub y: f64,
}

fn lenient_rgb_of(v: &[f64]) -> Rgb {
    let c = |i: usize| v.get(i).copied().unwrap_or(0.0).clamp(0.0, 255.0) as u8;
    [c(0), c(1), c(2)]
}

fn de_rgb<'de, D: Deserializer<'de>>(d: D) -> Result<Rgb, D::Error> {
    let v = Vec::<f64>::deserialize(d)?;
    Ok(lenient_rgb_of(&v))
}

fn de_palette<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Rgb>, D::Error> {
    let v = Vec::<Vec<f64>>::deserialize(d)?;
    Ok(v.iter().map(|p| lenient_rgb_of(p)).collect())
}

fn d_bg() -> Rgb {
    [0, 0, 0]
}
fn d_speed() -> f64 {
    0.5
}
fn d_bright() -> f64 {
    1.0
}
fn d_orient() -> String {
    "v".to_string()
}

/// One zone as the app's `start_zones` accepts it (JSON keys identical).
/// Missing fields take the Python defaults; colours accept 3+ numbers per
/// entry (extra ones ignored, floats truncated, values clamped to 0..=255).
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ZoneSpec {
    #[serde(default)]
    pub indices: Vec<usize>,
    /// Unknown modes render as `wave`, like the Python dispatch default.
    #[serde(default)]
    pub mode: String,
    /// Raw (pre-gamma) colours; empty means white.
    #[serde(default, deserialize_with = "de_palette")]
    pub palette: Vec<Rgb>,
    #[serde(default = "d_bg", deserialize_with = "de_rgb")]
    pub bg: Rgb,
    #[serde(default = "d_speed")]
    pub speed: f64,
    #[serde(default = "d_bright")]
    pub bright: f64,
    #[serde(default)]
    pub direction: i64,
    /// striation: "v" | "h" | "both" (kept, unused by the generators as in Python).
    #[serde(default = "d_orient")]
    pub orient: String,
}

impl Default for ZoneSpec {
    fn default() -> Self {
        ZoneSpec {
            indices: Vec::new(),
            mode: String::new(),
            palette: Vec::new(),
            bg: d_bg(),
            speed: d_speed(),
            bright: d_bright(),
            direction: 0,
            orient: d_orient(),
        }
    }
}

/// Everything a frame may read from the outside world.
#[derive(Debug, Clone, Default)]
pub struct Inputs {
    /// Live travel in mm per device index (absent key = 0).
    pub depths: BTreeMap<usize, f64>,
    /// Per-key actuation (mm). Consulted by `pressure` only when
    /// [`Renderer::needs_actuation`] is true (every 0.5 s); `None` then means
    /// "no source" (-> the factory default). Ignored otherwise.
    pub actuation: Option<BTreeMap<usize, f64>>,
    /// Calibrated design codes (calibrate generator).
    pub calibrated: Option<BTreeSet<String>>,
    /// Music state (levels/beat). `None` = no music source attached.
    pub music: Option<MusicSnapshot>,
}

pub(crate) struct Zone {
    pub indices: Vec<usize>,
    pub mode: String,
    pub palette: Vec<Rgb>,
    pub bg: Rgb,
    pub speed: f64,
    pub bright: f64,
    pub direction: i64,
    #[allow(dead_code)]
    pub orient: String,
    pub st: ZoneState,
}

/// Board geometry shared by all generators.
pub(crate) struct Geom {
    pub nx: Vec<f64>,
    pub ny: Vec<f64>,
    pub known: Vec<bool>,
    pub index_of_code: BTreeMap<String, usize>,
    pub spawn_norm: f64,
    pub music_lay: MusicLayout,
}

pub struct Renderer {
    geom: Geom,
    indices: Vec<usize>,
    fps: f64,
    zones: Vec<Zone>,
    base_frame: BTreeMap<usize, Rgb>,
    rng: Rng,
}

impl Renderer {
    /// Time-seeded randomness. `max_fps` is the board's registry cap
    /// (`lighting.hostEngineMaxFps`); it can only lower the default 60.
    pub fn new(keys: &[KeyPos], max_fps: Option<f64>) -> Self {
        Self::with_rng(keys, max_fps, Rng::from_time())
    }

    /// Deterministic randomness for tests.
    pub fn with_seed(keys: &[KeyPos], max_fps: Option<f64>, seed: u64) -> Self {
        Self::with_rng(keys, max_fps, Rng::seeded(seed))
    }

    pub fn with_rng(keys: &[KeyPos], max_fps: Option<f64>, rng: Rng) -> Self {
        let cap = max_fps.filter(|c| c.is_finite() && *c > 0.0).unwrap_or(0.0);
        let fps = if cap > 0.0 { FPS.min(cap) } else { FPS };
        let mut sorted: Vec<&KeyPos> = keys.iter().collect();
        sorted.sort_by_key(|k| k.index);
        sorted.dedup_by_key(|k| k.index);
        let indices: Vec<usize> = sorted.iter().map(|k| k.index).collect();
        let max_idx = indices.iter().copied().max().unwrap_or(0);
        let (mut nx, mut ny, mut known) =
            (vec![f64::NAN; max_idx + 1], vec![f64::NAN; max_idx + 1], vec![false; max_idx + 1]);
        let minx = sorted.iter().map(|k| k.x).fold(f64::INFINITY, f64::min);
        let maxx = sorted.iter().map(|k| k.x).fold(f64::NEG_INFINITY, f64::max);
        let miny = sorted.iter().map(|k| k.y).fold(f64::INFINITY, f64::min);
        let maxy = sorted.iter().map(|k| k.y).fold(f64::NEG_INFINITY, f64::max);
        // Python `max - min or 1`: a zero span becomes 1.
        let w = if maxx - minx != 0.0 { maxx - minx } else { 1.0 };
        let h = if maxy - miny != 0.0 { maxy - miny } else { 1.0 };
        let mut index_of_code = BTreeMap::new();
        let mut pos = BTreeMap::new();
        for k in &sorted {
            nx[k.index] = (k.x - minx) / w;
            ny[k.index] = (k.y - miny) / h;
            known[k.index] = true;
            pos.insert(k.index, (k.x, k.y));
            if !k.code.is_empty() {
                index_of_code.insert(k.code.clone(), k.index);
            }
        }
        let music_lay = music::grid_layout(&pos, music::N_BANDS);
        Renderer {
            geom: Geom { nx, ny, known, index_of_code, spawn_norm: 30.0 / fps, music_lay },
            indices,
            fps,
            zones: Vec::new(),
            base_frame: BTreeMap::new(),
            rng,
        }
    }

    /// Effective frame rate (default 60, lowered by the board's cap).
    pub fn fps(&self) -> f64 {
        self.fps
    }

    /// All device indices, ascending.
    pub fn indices(&self) -> &[usize] {
        &self.indices
    }

    /// Replace the zones (fresh per-zone state). Zones without indices are
    /// dropped; indices the key map does not know are dropped too (Python
    /// would raise KeyError in the frame thread there).
    pub fn set_zones(&mut self, zones: &[ZoneSpec], global_bg: Rgb, base: BTreeMap<usize, Rgb>) {
        self.zones = zones
            .iter()
            .map(|z| Zone {
                indices: z.indices.iter().copied().filter(|&i| self.geom.known.get(i) == Some(&true)).collect(),
                mode: z.mode.clone(),
                palette: if z.palette.is_empty() {
                    vec![gamma([255, 255, 255])]
                } else {
                    z.palette.iter().map(|&p| gamma(p)).collect()
                },
                bg: z.bg,
                speed: if z.speed.is_nan() { 0.0 } else { z.speed.clamp(0.0, 1.0) },
                bright: if z.bright.is_nan() { 0.0 } else { z.bright.clamp(0.0, 1.0) },
                direction: z.direction,
                orient: z.orient.clone(),
                st: ZoneState::default(),
            })
            .zip(zones.iter())
            .filter(|(_, spec)| !spec.indices.is_empty())
            .map(|(z, _)| z)
            .collect();
        self.base_frame = self.indices.iter().map(|&i| (i, global_bg)).collect();
        self.base_frame.extend(base);
    }

    pub fn has_music_zone(&self) -> bool {
        self.zones.iter().any(|z| z.mode == "music")
    }

    pub fn has_press_reactive_zone(&self) -> bool {
        self.zones.iter().any(|z| PRESS_REACTIVE.contains(&z.mode.as_str()))
    }

    pub fn has_calibrate_zone(&self) -> bool {
        self.zones.iter().any(|z| z.mode == "calibrate")
    }

    /// True when a `pressure` zone wants a fresh actuation map at time `t`.
    pub fn needs_actuation(&self, t: f64) -> bool {
        self.zones.iter().any(|z| {
            z.mode == "pressure" && t - z.st.pressure.act_t.unwrap_or(-1e9) >= PRESSURE_ACT_REFRESH_S
        })
    }

    /// One frame at animation time `t` (seconds since the run began).
    pub fn render(&mut self, t: f64, inputs: &Inputs) -> BTreeMap<usize, Rgb> {
        let mut frame = self.base_frame.clone();
        let Renderer { geom, rng, zones, .. } = self;
        for z in zones.iter_mut() {
            gens::run_mode(geom, rng, z, t, inputs, &mut frame);
        }
        frame
    }

    /// Largest live-particle count over the zones (the cap is `MAX_PARTICLES`
    /// per list; twinkles are bounded by the key count).
    #[doc(hidden)]
    pub fn particle_count(&self) -> usize {
        self.zones.iter().map(|z| z.st.particles()).max().unwrap_or(0)
    }

    /// Test hook: run one named generator (`"tide"`, `"wave"`, ...) on zone
    /// `zone` regardless of its mode, like `eng._g_tide(zone, t, frame)`.
    #[doc(hidden)]
    pub fn call_generator(&mut self, name: &str, zone: usize, t: f64, inputs: &Inputs) -> BTreeMap<usize, Rgb> {
        let mut frame = self.base_frame.clone();
        let Renderer { geom, rng, zones, .. } = self;
        gens::run_named(geom, rng, &mut zones[zone], name, t, inputs, &mut frame);
        frame
    }
}
