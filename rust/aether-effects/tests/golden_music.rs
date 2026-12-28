//! Replays tests/golden/music.json (tools/golden/gen_music_golden.py).
//! numpy is not installed where the golden was made, so the Python spectrum is
//! a plain-Python DFT following NumpySpectrum; the band maths, BandAnalyzer and
//! grid_layout are music.py's own code. Powers are compared with a relative
//! tolerance (FFT vs naive DFT rounding); levels/beats follow from them.

use std::collections::BTreeMap;

use aether_effects::music::*;
use serde_json::Value;

fn golden() -> Value {
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/music.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn f64s(v: &Value) -> Vec<f64> {
    v.as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect()
}

fn bins_of(v: &Value) -> Vec<(usize, usize, f64)> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|b| (b[0].as_u64().unwrap() as usize, b[1].as_u64().unwrap() as usize, b[2].as_f64().unwrap()))
        .collect()
}

#[test]
fn edges_and_bins_match() {
    let g = golden();
    let e = band_edges(N_BANDS, F_LO, F_HI);
    for (a, b) in e.iter().zip(f64s(&g["edges"])) {
        assert!((a - b).abs() < 1e-9 * b, "edge {a} {b}");
    }
    for (key, n, rate) in [("bins", 1024, 48000.0), ("bins_44100", 1024, 44100.0), ("bins_narrow", 256, 8000.0)] {
        let got = band_bins(n, rate, &band_edges(N_BANDS, F_LO, F_HI));
        let want = bins_of(&g[key]);
        assert_eq!(got.len(), want.len());
        for (a, b) in got.iter().zip(want.iter()) {
            assert_eq!((a.0, a.1), (b.0, b.1), "{key}");
            assert!((a.2 - b.2).abs() < 1e-9 * b.2, "{key} weight");
        }
    }
}

#[test]
fn analyzer_alone_matches_python() {
    let g = golden();
    let mut an = BandAnalyzer::new(N_BANDS);
    let mut beats = 0;
    for (i, s) in g["analyzer"].as_array().unwrap().iter().enumerate() {
        let (lv, beat) = an.feed(&f64s(&s["powers"]), s["dt"].as_f64().unwrap());
        for (a, b) in lv.iter().zip(f64s(&s["levels"])) {
            assert!((a - b).abs() < 1e-9, "step {i}: {a} vs {b}");
        }
        assert_eq!(beat, s["beat"].as_bool().unwrap(), "beat at step {i}");
        beats += beat as usize;
    }
    assert!(beats > 0, "golden should contain beats");
}

#[test]
fn spectrum_and_analyser_match_python_scenarios() {
    let g = golden();
    for sc in g["scenarios"].as_array().unwrap() {
        let name = sc["name"].as_str().unwrap();
        let mut a = MusicAnalyser::new(RATE);
        let mut spec = Spectrum::new(N_FFT, band_bins(N_FFT, RATE, &band_edges(N_BANDS, F_LO, F_HI)));
        for (i, b) in sc["blocks"].as_array().unwrap().iter().enumerate() {
            let block: Vec<f32> = f64s(&b["samples"]).iter().map(|&x| x as f32).collect();
            let p = spec.process(&block);
            for (x, y) in p.iter().zip(f64s(&b["powers"])) {
                assert!((x - y).abs() <= 1e-7 * y.abs() + 1e-13, "{name}[{i}] power {x} vs {y}");
            }
            let (lv, beat) = a.process(&block);
            for (x, y) in lv.iter().zip(f64s(&b["levels"])) {
                assert!((x - y).abs() < 1e-4, "{name}[{i}] level {x} vs {y}");
            }
            assert_eq!(beat, b["beat"].as_bool().unwrap(), "{name}[{i}] beat");
        }
    }
}

fn layout_of(v: &Value) -> BTreeMap<usize, (Vec<usize>, usize, usize)> {
    v.as_object()
        .unwrap()
        .iter()
        .map(|(k, e)| {
            (
                k.parse().unwrap(),
                (
                    e[0].as_array().unwrap().iter().map(|b| b.as_u64().unwrap() as usize).collect(),
                    e[1].as_u64().unwrap() as usize,
                    e[2].as_u64().unwrap() as usize,
                ),
            )
        })
        .collect()
}

fn pos_of(v: &Value) -> BTreeMap<usize, (f64, f64)> {
    v.as_object().unwrap().iter().map(|(k, p)| (k.parse().unwrap(), (p[0].as_f64().unwrap(), p[1].as_f64().unwrap()))).collect()
}

#[test]
fn grid_layout_matches() {
    let g = golden();
    assert_eq!(grid_layout(&pos_of(&g["keys"]), N_BANDS), layout_of(&g["layout"]));
    assert_eq!(grid_layout(&pos_of(&g["toy_pos"]), N_BANDS), layout_of(&g["layout_toy"]));
    assert!(grid_layout(&BTreeMap::new(), N_BANDS).is_empty());
}

#[test]
fn shared_state_staleness_and_beats() {
    use std::time::{Duration, Instant};
    let s = MusicShared::new();
    let t0 = Instant::now();
    assert!(!s.snapshot_at(t0).live);
    s.set_listening(true);
    s.publish_at(&[0.5; N_BANDS], true, t0);
    let sn = s.snapshot_at(t0 + Duration::from_millis(100));
    assert!(sn.live && sn.levels[0] == 0.5 && sn.beat_seq == 1);
    let stale = s.snapshot_at(t0 + Duration::from_millis(400));
    assert!(stale.live && stale.levels == ZERO_LEVELS);
    s.reset();
    let r = s.snapshot_at(t0);
    assert!(!r.live && r.levels == ZERO_LEVELS && r.beat_seq == 1);
}

#[test]
fn analyser_feed_publishes() {
    let s = MusicShared::new();
    s.set_listening(true);
    let mut a = MusicAnalyser::new(RATE);
    a.feed(&s, &[]); // ignored
    let block: Vec<f32> = (0..480).map(|i| (0.5 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / RATE).sin()) as f32).collect();
    a.feed(&s, &block);
    assert!(s.snapshot().levels.iter().any(|&l| l > 0.5));
}
