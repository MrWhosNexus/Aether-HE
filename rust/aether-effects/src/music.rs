//! Phase 7 music visualizer, signal-processing half (port of music.py).
//!
//! Audio capture is NOT here: the host captures mono f32 blocks and calls
//! [`MusicAnalyser::feed`]; the music generator reads the published state from
//! a shared [`MusicShared`]. Audio is processed in memory, block by block;
//! nothing is recorded or stored.

use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

pub const N_BANDS: usize = 14;
pub const F_LO: f64 = 40.0;
pub const F_HI: f64 = 16000.0;
pub const RATE: f64 = 48000.0;
pub const HOP: usize = 480;
pub const N_FFT: usize = 1024;
pub const RANGE_DB: f64 = 40.0;
pub const REF_FLOOR_DB: f64 = -45.0;
pub const REF_RELEASE_DB_S: f64 = 4.0;
pub const EPS: f64 = 1e-12;
pub const BEAT_BANDS: usize = 6;
pub const BEAT_K: f64 = 1.5;
pub const BEAT_MIN_FLUX_DB: f64 = 6.0;
pub const BEAT_MIN_INTERVAL_S: f64 = 0.25;
pub const BEAT_STATS_TAU_S: f64 = 1.0;
/// A published snapshot older than this reads as silence (bars fall).
pub const STALE_S: f64 = 0.25;

pub const ZERO_LEVELS: [f64; N_BANDS] = [0.0; N_BANDS];

/// n + 1 geometric band edges in Hz.
pub fn band_edges(n: usize, lo: f64, hi: f64) -> Vec<f64> {
    (0..=n).map(|k| lo * (hi / lo).powf(k as f64 / n as f64)).collect()
}

/// `(lo, hi, weight)` per band: rfft bins `lo..hi` (see music.py `band_bins`).
pub fn band_bins(n_fft: usize, rate: f64, edges: &[f64]) -> Vec<(usize, usize, f64)> {
    let df = rate / n_fft as f64;
    let top = (n_fft / 2) as i64;
    let mut out = Vec::new();
    for w in edges.windows(2) {
        let (f_lo, f_hi) = (w[0], w[1]);
        let mut lo = ((f_lo / df).ceil() as i64).clamp(1, top);
        let mut hi = ((f_hi / df).ceil() as i64).clamp(1, top + 1);
        if hi <= lo {
            // Python round(): half to even.
            lo = (((f_lo * f_hi).sqrt() / df).round_ties_even() as i64).clamp(1, top);
            hi = lo + 1;
        }
        out.push((lo as usize, hi as usize, (f_hi - f_lo) / (df * (hi - lo) as f64)));
    }
    out
}

/// `weight * sum(power[lo..hi])` per band.
pub fn band_powers(power: &[f64], bins: &[(usize, usize, f64)]) -> Vec<f64> {
    bins.iter().map(|&(lo, hi, w)| w * power[lo..hi].iter().sum::<f64>()).collect()
}

fn db(p: f64) -> f64 {
    if !(p > EPS) {
        return 10.0 * EPS.log10();
    }
    10.0 * p.log10()
}

/// Band powers -> (levels 0..1, beat): auto-gain in dB plus energy-flux beats.
#[derive(Debug, Clone)]
pub struct BandAnalyzer {
    pub n: usize,
    pub reference: f64,
    prev: Option<Vec<f64>>,
    pub mean: f64,
    pub dev: f64,
    pub since_beat: f64,
}

impl BandAnalyzer {
    pub fn new(n_bands: usize) -> Self {
        BandAnalyzer { n: n_bands, reference: REF_FLOOR_DB, prev: None, mean: 0.0, dev: 0.0, since_beat: 1e9 }
    }

    pub fn feed(&mut self, powers: &[f64], dt: f64) -> (Vec<f64>, bool) {
        let dbs: Vec<f64> = powers.iter().map(|&p| db(p)).collect();
        let dt = dt.max(0.0);
        let max_db = dbs.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        self.reference = REF_FLOOR_DB.max(max_db).max(self.reference - REF_RELEASE_DB_S * dt);
        let lo = self.reference - RANGE_DB;
        let levels: Vec<f64> = dbs.iter().map(|&d| ((d - lo) / RANGE_DB).max(0.0).min(1.0)).collect();
        let low: Vec<f64> = dbs.iter().take(BEAT_BANDS).map(|&d| d.max(lo)).collect();
        let prev = self.prev.replace(low.clone());
        let mut flux = 0.0;
        if let Some(prev) = prev {
            for (d, q) in low.iter().zip(prev.iter()) {
                if d > q {
                    flux += d - q;
                }
            }
        }
        self.since_beat += dt;
        let beat = flux >= BEAT_MIN_FLUX_DB
            && flux > self.mean + BEAT_K * self.dev
            && self.since_beat >= BEAT_MIN_INTERVAL_S;
        if beat {
            self.since_beat = 0.0;
        }
        let a = if dt > 0.0 { 1.0 - (-dt / BEAT_STATS_TAU_S).exp() } else { 0.0 };
        self.mean += a * (flux - self.mean);
        self.dev += a * ((flux - self.mean).abs() - self.dev);
        (levels, beat)
    }
}

/// Key -> (bands, row, n_rows). Rows count from the BOTTOM (0 = space-bar row).
pub type MusicLayout = BTreeMap<usize, (Vec<usize>, usize, usize)>;

/// `grid_layout`: `{idx: (x_left, y)}` -> `{idx: (bands, row, n_rows)}`.
pub fn grid_layout(pos: &BTreeMap<usize, (f64, f64)>, n_bands: usize) -> MusicLayout {
    let mut out = MusicLayout::new();
    if pos.is_empty() {
        return out;
    }
    let mut ys: Vec<f64> = pos.values().map(|p| p.1).collect();
    ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
    ys.dedup();
    let n_rows = ys.len();
    let mut rows: Vec<Vec<(f64, usize)>> = Vec::with_capacity(n_rows);
    for &y in &ys {
        let mut r: Vec<(f64, usize)> =
            pos.iter().filter(|(_, p)| p.1 == y).map(|(&i, p)| (p.0, i)).collect();
        r.sort_by(|a, b| a.partial_cmp(b).unwrap());
        rows.push(r);
    }
    let mut gaps: Vec<f64> = Vec::new();
    for r in &rows {
        for w in r.windows(2) {
            if w[1].0 > w[0].0 {
                gaps.push(w[1].0 - w[0].0);
            }
        }
    }
    gaps.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pitch = if gaps.is_empty() { 1.0 } else { gaps[gaps.len() / 2] };
    let x0 = pos.values().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let x1 = pos.values().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max) + pitch;
    let col_w = (x1 - x0) / n_bands as f64;
    let centres: Vec<f64> = (0..n_bands).map(|b| x0 + (b as f64 + 0.5) * col_w).collect();
    for (rank, keys) in rows.iter().enumerate() {
        let row = n_rows - 1 - rank;
        for (k, &(x, idx)) in keys.iter().enumerate() {
            let end = if k + 1 < keys.len() { keys[k + 1].0 } else { x1 };
            let mut bands: Vec<usize> =
                centres.iter().enumerate().filter(|(_, &c)| x <= c && c < end).map(|(b, _)| b).collect();
            if bands.is_empty() {
                let mid = (x + end) / 2.0;
                let b = (((mid - x0) / col_w) as i64).clamp(0, n_bands as i64 - 1) as usize;
                bands = vec![b];
            }
            out.insert(idx, (bands, row, n_rows));
        }
    }
    out
}

/// What the music generator reads once per frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MusicSnapshot {
    pub levels: [f64; N_BANDS],
    pub beat_seq: u64,
    pub live: bool,
}

#[derive(Debug)]
struct Pub {
    levels: [f64; N_BANDS],
    at: Option<Instant>,
}

#[derive(Debug)]
struct Inner {
    listening: bool,
    beats: u64,
    published: Pub,
}

/// State shared between the capture thread (writer) and the engine (reader).
#[derive(Debug, Clone)]
pub struct MusicShared {
    inner: Arc<Mutex<Inner>>,
}

impl Default for MusicShared {
    fn default() -> Self {
        Self::new()
    }
}

impl MusicShared {
    pub fn new() -> Self {
        MusicShared {
            inner: Arc::new(Mutex::new(Inner {
                listening: false,
                beats: 0,
                published: Pub { levels: ZERO_LEVELS, at: None },
            })),
        }
    }

    /// The capture reached the "listening" state (or left it).
    pub fn set_listening(&self, on: bool) {
        let mut g = self.inner.lock().unwrap();
        g.listening = on;
        if !on {
            g.published = Pub { levels: ZERO_LEVELS, at: None };
        }
    }

    /// Capture stopped: not listening, levels cleared. The beat counter keeps
    /// counting so a restart never repeats a sequence number.
    pub fn reset(&self) {
        self.set_listening(false);
    }

    pub fn publish(&self, levels: &[f64], beat: bool) {
        self.publish_at(levels, beat, Instant::now());
    }

    pub fn publish_at(&self, levels: &[f64], beat: bool, at: Instant) {
        let mut g = self.inner.lock().unwrap();
        if beat {
            g.beats += 1;
        }
        let mut l = ZERO_LEVELS;
        for (d, s) in l.iter_mut().zip(levels.iter()) {
            *d = *s;
        }
        g.published = Pub { levels: l, at: Some(at) };
    }

    pub fn snapshot(&self) -> MusicSnapshot {
        self.snapshot_at(Instant::now())
    }

    /// Like Python `MusicSource.snapshot`: silence unless listening and fresh.
    pub fn snapshot_at(&self, now: Instant) -> MusicSnapshot {
        let g = self.inner.lock().unwrap();
        let fresh = g
            .published
            .at
            .map(|at| now.saturating_duration_since(at) <= Duration::from_secs_f64(STALE_S))
            .unwrap_or(false);
        let levels = if g.listening && fresh { g.published.levels } else { ZERO_LEVELS };
        MusicSnapshot { levels, beat_seq: g.beats, live: g.listening }
    }
}

/// Block -> band powers (port of `NumpySpectrum`): newest `n_fft` samples,
/// symmetric Hann window (numpy.hanning), rfft, |X|^2 scaled so a full-scale
/// sine's peak bin is 1 (0 dBFS), summed per band.
pub struct Spectrum {
    n: usize,
    win: Vec<f64>,
    k: f64,
    buf: Vec<f64>,
    bins: Vec<(usize, usize, f64)>,
    plan: Arc<dyn RealToComplex<f64>>,
    scratch_in: Vec<f64>,
    scratch_out: Vec<Complex<f64>>,
}

impl Spectrum {
    pub fn new(n_fft: usize, bins: Vec<(usize, usize, f64)>) -> Self {
        let win: Vec<f64> = (0..n_fft)
            .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / (n_fft - 1) as f64).cos())
            .collect();
        let sum: f64 = win.iter().sum();
        let k = (2.0 / sum).powi(2);
        let plan = RealFftPlanner::<f64>::new().plan_fft_forward(n_fft);
        let scratch_out = plan.make_output_vec();
        Spectrum { n: n_fft, win, k, buf: vec![0.0; n_fft], bins, plan, scratch_in: vec![0.0; n_fft], scratch_out }
    }

    /// Push `block` (mono) and return the 14 band powers.
    pub fn process(&mut self, block: &[f32]) -> Vec<f64> {
        let k = block.len();
        if k >= self.n {
            for (d, s) in self.buf.iter_mut().zip(block[k - self.n..].iter()) {
                *d = *s as f64;
            }
        } else if k > 0 {
            self.buf.copy_within(k.., 0);
            let n = self.n;
            for (d, s) in self.buf[n - k..].iter_mut().zip(block.iter()) {
                *d = *s as f64;
            }
        }
        for ((o, b), w) in self.scratch_in.iter_mut().zip(self.buf.iter()).zip(self.win.iter()) {
            *o = b * w;
        }
        self.plan.process(&mut self.scratch_in, &mut self.scratch_out).expect("fft size");
        let power: Vec<f64> =
            self.scratch_out.iter().map(|c| (c.re * c.re + c.im * c.im) * self.k).collect();
        band_powers(&power, &self.bins)
    }
}

/// Spectrum + auto-gain + beat detection for one stream of mono blocks.
pub struct MusicAnalyser {
    rate: f64,
    spectrum: Spectrum,
    analyzer: BandAnalyzer,
}

impl MusicAnalyser {
    /// `sample_rate` in Hz (the Python capture uses 48000).
    pub fn new(sample_rate: f64) -> Self {
        let bins = band_bins(N_FFT, sample_rate, &band_edges(N_BANDS, F_LO, F_HI));
        MusicAnalyser {
            rate: sample_rate,
            analyzer: BandAnalyzer::new(bins.len()),
            spectrum: Spectrum::new(N_FFT, bins),
        }
    }

    pub fn sample_rate(&self) -> f64 {
        self.rate
    }

    /// Pure step: returns (levels, beat) for one block, no shared state.
    pub fn process(&mut self, block: &[f32]) -> (Vec<f64>, bool) {
        let powers = self.spectrum.process(block);
        self.analyzer.feed(&powers, block.len() as f64 / self.rate)
    }

    /// The capture-thread entry point: analyse `block` (mono, at the
    /// analyser's sample rate) and publish the result. Empty blocks are
    /// ignored, as in the Python loop.
    pub fn feed(&mut self, shared: &MusicShared, block: &[f32]) {
        if block.is_empty() {
            return;
        }
        let (levels, beat) = self.process(block);
        shared.publish(&levels, beat);
    }
}
