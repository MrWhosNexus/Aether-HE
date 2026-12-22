//! The 21 zone generators of effects.py: `(zone, t, frame)` -> writes
//! `frame[idx]` for idx in the zone. Python's per-zone `state` dict becomes the
//! typed [`ZoneState`].

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;

use crate::color::*;
use crate::music::{self, MusicSnapshot};
use crate::renderer::{Geom, Inputs, Zone, FPS, MAX_PARTICLES};
use crate::rng::Rng;

type Frame = BTreeMap<usize, Rgb>;

// ---- "music" effect constants ----
pub const MUSIC_RELEASE_SLOW_S: f64 = 0.30;
pub const MUSIC_RELEASE_FAST_S: f64 = 0.08;
pub const MUSIC_PULSE_S: f64 = 0.15;
pub const MUSIC_PULSE_MAX: f64 = 0.45;
pub const MUSIC_IDLE_PERIOD_S: f64 = 3.0;
pub const MUSIC_IDLE_MAX: f64 = 0.15;

#[derive(Default)]
pub(crate) struct StriationState {
    init: bool,
    rows: BTreeMap<usize, Vec<usize>>,
    row_keys: Vec<usize>,
    last_spawn: f64,
    stars: Vec<(f64, usize, Rgb)>,
}

#[derive(Default)]
pub(crate) struct RainState {
    cols: Option<BTreeMap<i64, Vec<usize>>>,
    col_keys: Vec<i64>,
    drops: Vec<(f64, i64, Rgb)>,
}

#[derive(Default)]
pub(crate) struct PressureState {
    ramp: Option<Vec<Rgb>>,
    lvl: BTreeMap<usize, f64>,
    t: Option<f64>,
    pub act_t: Option<f64>,
    acts: BTreeMap<usize, f64>,
    act_default: f64,
}

#[derive(Default)]
pub(crate) struct MusicState {
    rowcol: Option<Vec<Rgb>>,
    t: Option<f64>,
    lv: [f64; music::N_BANDS],
    pulse: f64,
    seq: Option<u64>,
}

/// Per-zone effect state (what Python keeps in `Zone.state`).
#[derive(Default)]
pub(crate) struct ZoneState {
    static_cols: Option<Vec<(usize, Rgb)>>,
    twinkle: BTreeMap<usize, (f64, Rgb)>,
    striation: StriationState,
    rips: Vec<(f64, f64, f64, Rgb)>,
    auto_rips: Vec<f64>,
    auto_last_spawn: f64,
    pressed: BTreeSet<usize>,
    crosses: Vec<(f64, usize, usize, Rgb)>,
    bursts: Vec<(f64, Rgb, f64, f64)>,
    seeded: bool,
    speedres_last_t: Option<f64>,
    speedres_level: f64,
    rain: RainState,
    reactive: BTreeMap<usize, (f64, bool)>,
    reactive_t: Option<f64>,
    pub pressure: PressureState,
    music: MusicState,
}

impl ZoneState {
    /// Live particles (stars / ripples / bursts / drops / twinkles).
    pub(crate) fn particles(&self) -> usize {
        self.twinkle.len()
            + self.striation.stars.len()
            + self.rips.len()
            + self.auto_rips.len()
            + self.crosses.len()
            + self.bursts.len()
            + self.rain.drops.len()
    }
}

#[inline]
fn fr(frame: &Frame, idx: usize) -> Rgb {
    frame.get(&idx).copied().unwrap_or([0, 0, 0])
}

#[inline]
fn depth(inputs: &Inputs, idx: usize) -> f64 {
    inputs.depths.get(&idx).copied().unwrap_or(0.0)
}

/// Keep only the newest `MAX_PARTICLES` (`del v[:-96]`).
fn cap<T>(v: &mut Vec<T>) {
    if v.len() > MAX_PARTICLES {
        let n = v.len() - MAX_PARTICLES;
        v.drain(..n);
    }
}

/// `_flow`: 0..1 along the zone's direction.
fn flow_pos(g: &Geom, z: &Zone, idx: usize) -> f64 {
    let d = z.direction;
    if d == 2 || d == 3 {
        let p = g.ny[idx];
        return if d == 2 { 1.0 - p } else { p };
    }
    let p = g.nx[idx];
    if d == 1 {
        1.0 - p
    } else {
        p
    }
}

/// Dispatch by the zone's mode (the engine's `_gens.get(mode, wave)`).
pub(crate) fn run_mode(g: &Geom, rng: &mut Rng, z: &mut Zone, t: f64, inp: &Inputs, frame: &mut Frame) {
    let name: &'static str = match z.mode.as_str() {
        "neon" | "breath" => "breath",
        "tide" => "slopewave", // Python maps "tide" to _g_slopewave; _g_tide is unused
        "static" => "static",
        "twinkle" => "twinkle",
        "striation" => "striation",
        "aurora" => "aurora",
        "ripple" => "ripple",
        "autorip" => "autorip",
        "speedres" => "speedres",
        "radar" => "radar",
        "cross" => "cross",
        "frenzy" => "frenzy",
        "fireworks" => "fireworks",
        "rain" => "rain",
        "comet" => "comet",
        "calibrate" => "calibrate",
        "reactive" => "reactive",
        "pressure" => "pressure",
        "music" => "music",
        _ => "wave",
    };
    run_named(g, rng, z, name, t, inp, frame)
}

/// Dispatch by generator name (the part after `_g_`); unknown -> wave.
pub(crate) fn run_named(g: &Geom, rng: &mut Rng, z: &mut Zone, name: &str, t: f64, inp: &Inputs, frame: &mut Frame) {
    match name {
        "static" => g_static(z, frame),
        "twinkle" => g_twinkle(g, rng, z, t, frame),
        "striation" => g_striation(g, rng, z, t, frame),
        "slopewave" => g_slopewave(g, z, t, frame),
        "aurora" => g_aurora(g, z, t, frame),
        "breath" | "neon" => g_breath(z, t, frame),
        "ripple" => g_ripple(g, rng, z, t, inp, frame),
        "autorip" => g_autorip(g, z, t, frame),
        "speedres" => g_speedres(g, z, t, inp, frame),
        "radar" => g_radar(g, z, t, frame),
        "cross" => g_cross(rng, z, t, inp, frame),
        "frenzy" => g_frenzy(g, rng, z, t, frame),
        "fireworks" => g_fireworks(g, rng, z, t, inp, frame),
        "rain" => g_rain(g, rng, z, t, frame),
        "comet" => g_comet(g, z, t, frame),
        "tide" => g_tide(g, z, t, frame),
        "calibrate" => g_calibrate(g, z, inp, frame),
        "reactive" => g_reactive(z, t, inp, frame),
        "pressure" => g_pressure(z, t, inp, frame),
        "music" => g_music(g, z, t, inp.music.as_ref(), frame),
        _ => g_wave(g, z, t, frame),
    }
}

fn fill_bg(z: &Zone, frame: &mut Frame) {
    let c = scale(z.bg, z.bright);
    for &idx in &z.indices {
        frame.insert(idx, c);
    }
}

fn g_static(z: &mut Zone, frame: &mut Frame) {
    if z.st.static_cols.is_none() {
        let n = z.indices.len().max(1) as f64;
        let len = z.palette.len() as f64;
        z.st.static_cols = Some(
            z.indices
                .iter()
                .enumerate()
                .map(|(i, &idx)| (idx, scale(palette_at(&z.palette, (i as f64 / n) * len), z.bright)))
                .collect(),
        );
    }
    for &(idx, c) in z.st.static_cols.as_ref().unwrap() {
        frame.insert(idx, c);
    }
}

fn g_twinkle(g: &Geom, rng: &mut Rng, z: &mut Zone, t: f64, frame: &mut Frame) {
    let life = 1.4 - z.speed;
    let p = (0.10 + z.speed * 0.35) / (z.indices.len().max(1) as f64) * 6.0 * g.spawn_norm;
    for &idx in &z.indices {
        if !z.st.twinkle.contains_key(&idx) && rng.random() < p {
            let c = rng.choice(&z.palette);
            z.st.twinkle.insert(idx, (t, c));
        }
    }
    let off = scale(z.bg, z.bright);
    for &idx in &z.indices {
        match z.st.twinkle.get(&idx).copied() {
            Some((t0, col)) => {
                let age = (t - t0) / life;
                if age >= 1.0 {
                    z.st.twinkle.remove(&idx);
                    frame.insert(idx, off);
                } else {
                    frame.insert(idx, scale(lerp(z.bg, col, (age * PI).sin()), z.bright));
                }
            }
            None => {
                frame.insert(idx, off);
            }
        }
    }
}

fn g_wave(g: &Geom, z: &Zone, t: f64, frame: &mut Frame) {
    let flow = 0.15 + z.speed * 1.1;
    let span = z.palette.len().max(1) as f64;
    for &idx in &z.indices {
        frame.insert(idx, scale(palette_at(&z.palette, flow_pos(g, z, idx) * span + t * flow), z.bright));
    }
}

fn g_striation(g: &Geom, rng: &mut Rng, z: &mut Zone, t: f64, frame: &mut Frame) {
    let st = &mut z.st.striation;
    if !st.init {
        st.init = true;
        for &idx in &z.indices {
            let r = idx / 22;
            if !st.rows.contains_key(&r) {
                st.row_keys.push(r);
            }
            st.rows.entry(r).or_default().push(idx);
        }
        st.last_spawn = t;
    }
    let spawn_int = (0.45 - z.speed * 0.36).max(0.07);
    if t - st.last_spawn >= spawn_int {
        st.last_spawn = t;
        let r = rng.choice(&st.row_keys);
        let c = rng.choice(&z.palette);
        st.stars.push((t, r, c));
        cap(&mut st.stars);
    }
    for &idx in &z.indices {
        frame.insert(idx, scale(z.bg, z.bright));
    }
    let vx = 0.7 + z.speed * 2.2;
    let trail = 0.30;
    let rtl = z.direction == 1;
    let stars = std::mem::take(&mut st.stars);
    let mut alive = Vec::with_capacity(stars.len());
    for star in stars {
        let (t0, r, col) = star;
        let head = (t - t0) * vx;
        if head - trail > 1.1 {
            continue;
        }
        alive.push(star);
        for &idx in &st.rows[&r] {
            let x = g.nx[idx];
            let d = if rtl { head - (1.0 - x) } else { head - x };
            if 0.0 <= d && d < trail {
                let gg = 1.0 - d / trail;
                frame.insert(idx, scale(lerp(fr(frame, idx), col, gg * gg), z.bright));
            }
        }
    }
    st.stars = alive;
}

fn g_slopewave(g: &Geom, z: &Zone, t: f64, frame: &mut Frame) {
    let slope = match z.mode.as_str() {
        "striation" => 0.55,
        "tide" => 0.30,
        "autorip" => 0.95,
        _ => 0.5,
    };
    let span = z.palette.len().max(1) as f64;
    let flow = 0.35 + z.speed * 1.9;
    let d = z.direction;
    if d == 2 || d == 3 {
        let sign = if d == 2 { -1.0 } else { 1.0 };
        for &idx in &z.indices {
            let pos = (g.ny[idx] + slope * g.nx[idx]) * span;
            frame.insert(idx, scale(palette_at(&z.palette, pos + sign * t * flow), z.bright));
        }
    } else {
        let sign = if d == 1 { -1.0 } else { 1.0 };
        for &idx in &z.indices {
            let pos = (g.nx[idx] + slope * g.ny[idx]) * span;
            frame.insert(idx, scale(palette_at(&z.palette, pos + sign * t * flow), z.bright));
        }
    }
}

fn g_aurora(g: &Geom, z: &Zone, t: f64, frame: &mut Frame) {
    let flow = 0.05 + z.speed * 0.4;
    let span = z.palette.len().max(1) as f64;
    for &idx in &z.indices {
        let pos = (g.nx[idx] * 0.6 + g.ny[idx] * 0.4) * span + t * flow;
        let wob = 0.45 + 0.55 * ((t * 0.7 + g.ny[idx] * 3.0).sin() * 0.5 + 0.5);
        let col = palette_at(&z.palette, pos);
        frame.insert(idx, scale(lerp(z.bg, col, wob), z.bright));
    }
}

fn g_breath(z: &Zone, t: f64, frame: &mut Frame) {
    let base = palette_at(&z.palette, t * (0.1 + z.speed * 0.7));
    let env = 0.06 + 0.94 * ((t * (0.6 + z.speed * 3.0)).sin() * 0.5 + 0.5);
    let col = scale(lerp(z.bg, base, env), z.bright);
    for &idx in &z.indices {
        frame.insert(idx, col);
    }
}

fn g_ripple(g: &Geom, rng: &mut Rng, z: &mut Zone, t: f64, inp: &Inputs, frame: &mut Frame) {
    for &idx in &z.indices {
        let mm = depth(inp, idx);
        if mm > 0.6 && !z.st.pressed.contains(&idx) {
            z.st.pressed.insert(idx);
            let c = rng.choice(&z.palette);
            z.st.rips.push((t, g.nx[idx], g.ny[idx], c));
        } else if mm < 0.3 && z.st.pressed.contains(&idx) {
            z.st.pressed.remove(&idx);
        }
    }
    cap(&mut z.st.rips);
    fill_bg(z, frame);
    let flow = 0.4 + z.speed * 2.5;
    let rips = std::mem::take(&mut z.st.rips);
    let mut alive = Vec::with_capacity(rips.len());
    for rip in rips {
        let (t0, bx, by, col) = rip;
        let radius = (t - t0) * flow * 0.35;
        if radius > 1.4 {
            continue;
        }
        alive.push(rip);
        for &idx in &z.indices {
            let d = (g.nx[idx] - bx).hypot(g.ny[idx] - by);
            if (d - radius).abs() < 0.12 {
                let gg = (1.0 - radius / 1.4).max(0.0);
                frame.insert(idx, scale(lerp(fr(frame, idx), col, gg), z.bright));
            }
        }
    }
    z.st.rips = alive;
}

fn g_autorip(g: &Geom, z: &mut Zone, t: f64, frame: &mut Frame) {
    let gap = (1.8 - z.speed * 1.0).max(0.7);
    if t - z.st.auto_last_spawn >= gap {
        z.st.auto_last_spawn = t;
        z.st.auto_rips.push(t);
        cap(&mut z.st.auto_rips);
    }
    fill_bg(z, frame);
    let flow = 0.14 + z.speed * 0.7;
    let band = 0.21;
    let vertical = z.direction == 2 || z.direction == 3;
    let inward = z.direction == 1 || z.direction == 3;
    let n = z.palette.len().max(1) as f64;
    let rips = std::mem::take(&mut z.st.auto_rips);
    let mut alive = Vec::with_capacity(rips.len());
    for t0 in rips {
        let r = (t - t0) * flow;
        if r > 0.62 {
            continue;
        }
        alive.push(t0);
        let rr = if inward { 0.5 - r } else { r };
        let g0 = (1.0 - r / 0.58).max(0.0);
        for &idx in &z.indices {
            let p = if vertical { g.ny[idx] } else { g.nx[idx] };
            let off_a = p - (0.5 + rr);
            let off_b = p - (0.5 - rr);
            let d = off_a.abs().min(off_b.abs());
            if d < band {
                let off = if off_a.abs() <= off_b.abs() { off_a } else { off_b };
                let pos = ((off / band) * 0.5 + 0.5) * n;
                let col = palette_at(&z.palette, pos);
                frame.insert(idx, scale(lerp(fr(frame, idx), col, g0 * (1.0 - d / band)), z.bright));
            }
        }
    }
    z.st.auto_rips = alive;
}

fn g_speedres(g: &Geom, z: &mut Zone, t: f64, inp: &Inputs, frame: &mut Frame) {
    let last_t = z.st.speedres_last_t.unwrap_or(t);
    let dt = (t - last_t).max(0.0);
    z.st.speedres_last_t = Some(t);
    let mut new_hits = 0u32;
    for &idx in &z.indices {
        let mm = depth(inp, idx);
        if mm > 0.35 && !z.st.pressed.contains(&idx) {
            z.st.pressed.insert(idx);
            new_hits += 1;
        } else if mm < 0.2 && z.st.pressed.contains(&idx) {
            z.st.pressed.remove(&idx);
        }
    }
    let mut level = z.st.speedres_level;
    level += new_hits as f64 * (0.22 + z.speed * 0.10);
    level -= dt * (0.34 + (1.0 - z.speed) * 0.30);
    level = level.max(0.0).min(1.0);
    z.st.speedres_level = level;
    let col = palette_at(&z.palette, t * (0.3 + z.speed));
    for &idx in &z.indices {
        let p = flow_pos(g, z, idx);
        if p <= level {
            let edge = 1.0 - (level - p).max(0.0) * 4.0;
            let glow = 0.55 + 0.45 * edge.max(0.0).min(1.0);
            frame.insert(idx, scale(lerp(z.bg, col, glow), z.bright));
        } else {
            frame.insert(idx, scale(z.bg, z.bright));
        }
    }
}

fn g_radar(g: &Geom, z: &Zone, t: f64, frame: &mut Frame) {
    let spin = (0.3 + z.speed * 2.2) * if z.direction == 1 { -1.0 } else { 1.0 };
    let n = z.palette.len().max(1) as f64;
    for &idx in &z.indices {
        let ang = (g.ny[idx] - 0.5).atan2(g.nx[idx] - 0.5) / (2.0 * PI) + 0.5;
        let col = palette_at(&z.palette, ang * n);
        let sweep = pymod(ang - pymod(t * spin, 1.0), 1.0);
        let k = (1.0 - sweep * 3.0).max(0.12).min(1.0);
        frame.insert(idx, scale(lerp(z.bg, col, k), z.bright));
    }
}

fn g_cross(rng: &mut Rng, z: &mut Zone, t: f64, inp: &Inputs, frame: &mut Frame) {
    for &idx in &z.indices {
        let mm = depth(inp, idx);
        if mm > 0.5 && !z.st.pressed.contains(&idx) {
            z.st.pressed.insert(idx);
            let c = rng.choice(&z.palette);
            z.st.crosses.push((t, idx / 22, idx % 22, c));
        } else if mm < 0.25 && z.st.pressed.contains(&idx) {
            z.st.pressed.remove(&idx);
        }
    }
    cap(&mut z.st.crosses);
    fill_bg(z, frame);
    let life = 0.45 + (1.0 - z.speed) * 0.7;
    let crosses = std::mem::take(&mut z.st.crosses);
    let mut alive = Vec::with_capacity(crosses.len());
    for c in crosses {
        let (t0, prow, pcol, col) = c;
        let age = (t - t0) / life;
        if age >= 1.0 {
            continue;
        }
        alive.push(c);
        let gg = 1.0 - age;
        for &idx in &z.indices {
            if idx / 22 == prow || idx % 22 == pcol {
                frame.insert(idx, scale(lerp(fr(frame, idx), col, gg), z.bright));
            }
        }
    }
    z.st.crosses = alive;
}

fn g_frenzy(g: &Geom, rng: &mut Rng, z: &mut Zone, t: f64, frame: &mut Frame) {
    fill_bg(z, frame);
    if z.st.bursts.is_empty() && !z.st.seeded {
        z.st.seeded = true;
        let c = rng.choice(&z.palette);
        let bx = rng.random();
        let by = rng.random();
        z.st.bursts.push((t, c, bx, by));
    }
    if rng.random() < (0.22 + z.speed * 0.35) * g.spawn_norm {
        let c = rng.choice(&z.palette);
        let bx = rng.random();
        let by = rng.random();
        z.st.bursts.push((t, c, bx, by));
        cap(&mut z.st.bursts);
    }
    let bursts = std::mem::take(&mut z.st.bursts);
    let mut alive = Vec::with_capacity(bursts.len());
    for b in bursts {
        let (t0, col, bx, by) = b;
        let age = (t - t0) / (0.7 + (1.0 - z.speed) * 0.8);
        if age >= 1.0 {
            continue;
        }
        alive.push(b);
        let radius = age * 0.5;
        for &idx in &z.indices {
            let d = (g.nx[idx] - bx).hypot(g.ny[idx] - by);
            if (d - radius).abs() < 0.09 {
                frame.insert(idx, scale(lerp(fr(frame, idx), col, 1.0 - age), 1.0));
            }
        }
    }
    z.st.bursts = alive;
}

fn g_fireworks(g: &Geom, rng: &mut Rng, z: &mut Zone, t: f64, inp: &Inputs, frame: &mut Frame) {
    for &idx in &z.indices {
        let mm = depth(inp, idx);
        if mm > 0.5 && !z.st.pressed.contains(&idx) {
            z.st.pressed.insert(idx);
            let c = rng.choice(&z.palette);
            z.st.bursts.push((t, c, g.nx[idx], g.ny[idx]));
        } else if mm < 0.25 && z.st.pressed.contains(&idx) {
            z.st.pressed.remove(&idx);
        }
    }
    cap(&mut z.st.bursts);
    fill_bg(z, frame);
    let life = 0.6 + (1.0 - z.speed) * 0.6;
    let bursts = std::mem::take(&mut z.st.bursts);
    let mut alive = Vec::with_capacity(bursts.len());
    for b in bursts {
        let (t0, col, bx, by) = b;
        let age = (t - t0) / life;
        if age >= 1.0 {
            continue;
        }
        alive.push(b);
        let radius = age * 0.6;
        let fade = 1.0 - age;
        for &idx in &z.indices {
            let d = (g.nx[idx] - bx).hypot(g.ny[idx] - by);
            if d <= radius + 0.06 {
                let edge = 1.0 - (d - radius).abs() * 4.0;
                let gg = (0.15 * fade).max(edge.max(0.0) * fade);
                frame.insert(idx, scale(lerp(fr(frame, idx), col, gg), z.bright));
            }
        }
    }
    z.st.bursts = alive;
}

fn g_rain(g: &Geom, rng: &mut Rng, z: &mut Zone, t: f64, frame: &mut Frame) {
    fill_bg(z, frame);
    if z.st.rain.cols.is_none() {
        let mut cols: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
        let mut keys: Vec<i64> = Vec::new();
        for &idx in &z.indices {
            let k = (g.nx[idx] * 21.0).round_ties_even() as i64;
            if !cols.contains_key(&k) {
                keys.push(k);
            }
            cols.entry(k).or_default().push(idx);
        }
        for v in cols.values_mut() {
            v.sort_by(|a, b| g.ny[*a].partial_cmp(&g.ny[*b]).unwrap_or(std::cmp::Ordering::Equal));
        }
        z.st.rain.cols = Some(cols);
        z.st.rain.col_keys = keys;
    }
    let fall = 2.6 + z.speed * 7.0;
    const TRAIL: f64 = 5.0;
    if rng.random() < (0.55 + z.speed * 0.9) * g.spawn_norm {
        let ck = rng.choice(&z.st.rain.col_keys);
        let c = rng.choice(&z.palette);
        z.st.rain.drops.push((t, ck, c));
        cap(&mut z.st.rain.drops);
    }
    let up = z.direction == 2;
    let drops = std::mem::take(&mut z.st.rain.drops);
    let cols = z.st.rain.cols.as_ref().unwrap();
    let mut alive = Vec::with_capacity(drops.len());
    for d in drops {
        let (t0, ck, col) = d;
        let col_keys = &cols[&ck];
        let head = (t - t0) * fall;
        if head - TRAIL > col_keys.len() as f64 {
            continue;
        }
        alive.push(d);
        for (pos, &idx) in col_keys.iter().enumerate() {
            let p = if !up { pos } else { col_keys.len() - 1 - pos };
            let dist = head - p as f64;
            if 0.0 <= dist && dist < TRAIL {
                if dist < 0.7 {
                    let c = lerp(col, [255, 255, 255], 0.6);
                    frame.insert(idx, scale(c, z.bright));
                } else {
                    let gg = (1.0 - dist / TRAIL).powf(1.6);
                    frame.insert(idx, scale(lerp(fr(frame, idx), col, gg), z.bright));
                }
            }
        }
    }
    z.st.rain.drops = alive;
}

fn g_comet(g: &Geom, z: &Zone, t: f64, frame: &mut Frame) {
    fill_bg(z, frame);
    let speed = 0.12 + z.speed * 0.55;
    let head = pymod(t * speed, 1.0);
    let col = palette_at(&z.palette, t * (0.2 + z.speed * 0.8));
    let tail = 0.28;
    for &idx in &z.indices {
        let p = flow_pos(g, z, idx);
        let d = pymod(head - p, 1.0);
        if d < tail {
            let gg = 1.0 - d / tail;
            frame.insert(idx, scale(lerp(fr(frame, idx), col, gg * gg), z.bright));
        }
    }
}

/// Unused by the Python dispatch ("tide" maps to `_g_slopewave`); ported for
/// completeness and reachable through `Renderer::call_generator`.
fn g_tide(g: &Geom, z: &Zone, t: f64, frame: &mut Frame) {
    let level = (t * (0.2 + z.speed * 1.0)).sin() * 0.5 + 0.5;
    let col = palette_at(&z.palette, t * (0.15 + z.speed * 0.5));
    let up = z.direction != 2;
    for &idx in &z.indices {
        let p = g.ny[idx];
        let height = if up { 1.0 - p } else { p };
        if height <= level {
            frame.insert(idx, scale(col, z.bright));
        } else if height - level < 0.10 {
            let gg = 1.0 - (height - level) / 0.10;
            frame.insert(idx, scale(lerp(z.bg, col, gg), z.bright));
        } else {
            frame.insert(idx, scale(z.bg, z.bright));
        }
    }
}

fn g_calibrate(g: &Geom, z: &Zone, inp: &Inputs, frame: &mut Frame) {
    let green: Rgb = [0, 255, 0];
    let dim: Rgb = [6, 10, 8];
    let mut lit: BTreeSet<usize> = BTreeSet::new();
    if let Some(codes) = &inp.calibrated {
        for c in codes {
            if let Some(&idx) = g.index_of_code.get(c) {
                lit.insert(idx);
            }
        }
    }
    for &idx in &z.indices {
        frame.insert(idx, if lit.contains(&idx) { green } else { dim });
    }
}

fn g_reactive(z: &mut Zone, t: f64, inp: &Inputs, frame: &mut Frame) {
    let n = z.palette.len().max(1);
    let (press_mm, release_mm) = (0.5, 0.25);
    let dt = match z.st.reactive_t {
        None => 0.0,
        Some(l) => (t - l).max(0.0),
    };
    z.st.reactive_t = Some(t);
    let decay = (0.015 + z.speed * 0.04) * FPS * dt;
    for (i, &idx) in z.indices.iter().enumerate() {
        let mm = depth(inp, idx);
        let s = z.st.reactive.entry(idx).or_insert((0.0, false));
        if !s.1 && mm >= press_mm {
            s.1 = true;
            s.0 = 1.0;
        } else if s.1 && mm < release_mm {
            s.1 = false;
        }
        if !s.1 && s.0 > 0.0 {
            s.0 = (s.0 - decay).max(0.0);
        }
        let col = if n > 1 { z.palette[i % n] } else { z.palette[0] };
        frame.insert(idx, scale(lerp(z.bg, col, s.0), z.bright));
    }
}

fn median(vals: &[f64]) -> f64 {
    let mut v = vals.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

fn g_pressure(z: &mut Zone, t: f64, inp: &Inputs, frame: &mut Frame) {
    // act refresh (at most every PRESSURE_ACT_REFRESH_S)
    if t - z.st.pressure.act_t.unwrap_or(-1e9) >= PRESSURE_ACT_REFRESH_S {
        let ps = &mut z.st.pressure;
        ps.act_t = Some(t);
        let mut acts = BTreeMap::new();
        if let Some(raw) = &inp.actuation {
            for (&i, &v) in raw {
                if v == v && 0.0 < v && v < 100.0 {
                    acts.insert(i, v);
                }
            }
        }
        ps.act_default = if acts.is_empty() {
            PRESSURE_DEFAULT_ACT_MM
        } else {
            median(&acts.values().copied().collect::<Vec<_>>())
        };
        ps.acts = acts;
    }
    if z.st.pressure.ramp.is_none() {
        let pal = &z.palette;
        let n = pal.len();
        let steps = PRESSURE_RAMP_STEPS;
        let mut ramp = Vec::with_capacity(steps + 1);
        for k in 0..=steps {
            let u = k as f64 / steps as f64;
            let gc = if n == 1 {
                pal[0]
            } else {
                let p = u * (n - 1) as f64;
                let i = (p as usize).min(n - 2);
                lerp(pal[i], pal[i + 1], p - i as f64)
            };
            ramp.push(scale(lerp(z.bg, gc, u), z.bright));
        }
        z.st.pressure.ramp = Some(ramp);
    }
    let ps = &mut z.st.pressure;
    let fall = match ps.t {
        None => 0.0,
        Some(l) => (t - l).max(0.0) / PRESSURE_DECAY_S,
    };
    ps.t = Some(t);
    let ramp = ps.ramp.as_ref().unwrap();
    let top = ramp.len() - 1;
    for &idx in &z.indices {
        let act = ps.acts.get(&idx).copied().unwrap_or(ps.act_default);
        let target = pressure_level(depth(inp, idx), act, PRESSURE_MAX_MM);
        let cur = ps.lvl.get(&idx).copied().unwrap_or(0.0);
        let cur = if target >= cur { target } else { target.max(cur - fall) };
        ps.lvl.insert(idx, cur);
        frame.insert(idx, ramp[(cur * top as f64 + 0.5) as usize]);
    }
}

fn g_music(g: &Geom, z: &mut Zone, t: f64, snap: Option<&MusicSnapshot>, frame: &mut Frame) {
    let lay = &g.music_lay;
    let n_rows = lay.values().map(|m| m.2).max().unwrap_or(1);
    let ms = &mut z.st.music;
    if ms.rowcol.is_none() {
        ms.rowcol = Some(
            (0..n_rows)
                .map(|r| gradient(&z.palette, if n_rows > 1 { r as f64 / (n_rows - 1) as f64 } else { 0.0 }))
                .collect(),
        );
    }
    let live = snap.map(|s| s.live).unwrap_or(false);
    let dt = match ms.t {
        None => 0.0,
        Some(l) => (t - l).max(0.0),
    };
    ms.t = Some(t);
    let rel_s = MUSIC_RELEASE_SLOW_S - (MUSIC_RELEASE_SLOW_S - MUSIC_RELEASE_FAST_S) * z.speed;
    let k_rel = if dt > 0.0 { 1.0 - (-dt / rel_s).exp() } else { 0.0 };
    let tg: [f64; music::N_BANDS] = match snap {
        Some(s) if live => s.levels,
        _ => music::ZERO_LEVELS,
    };
    for b in 0..music::N_BANDS {
        let v = tg[b];
        let mut cur = ms.lv[b];
        cur = if v >= cur { v } else { cur + (v - cur) * k_rel };
        ms.lv[b] = if cur >= 0.004 { cur } else { 0.0 };
    }
    let mut pulse = ms.pulse * if dt > 0.0 { (-dt / MUSIC_PULSE_S).exp() } else { 1.0 };
    if let Some(s) = snap {
        if let Some(seq) = ms.seq {
            if s.beat_seq != seq {
                pulse = 1.0;
            }
        }
        ms.seq = Some(s.beat_seq);
    }
    ms.pulse = pulse;
    let bgc = if pulse > 0.004 { lerp(z.bg, z.palette[0], MUSIC_PULSE_MAX * pulse) } else { z.bg };
    let idle = if live {
        0.0
    } else {
        MUSIC_IDLE_MAX * (0.5 - 0.5 * (2.0 * PI * t / MUSIC_IDLE_PERIOD_S).cos())
    };
    let rowcol = ms.rowcol.as_ref().unwrap();
    for &idx in &z.indices {
        match lay.get(&idx) {
            None => {
                frame.insert(idx, scale(bgc, z.bright));
            }
            Some((bands, row, rows)) => {
                let f = if live {
                    let v = bands.iter().map(|&b| ms.lv[b]).sum::<f64>() / bands.len() as f64;
                    (v * *rows as f64 - *row as f64).max(0.0).min(1.0)
                } else if *row == 0 {
                    idle
                } else {
                    0.0
                };
                frame.insert(idx, scale(lerp(bgc, rowcol[(*row).min(n_rows - 1)], f), z.bright));
            }
        }
    }
}
