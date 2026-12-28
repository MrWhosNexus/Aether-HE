//! Replays tests/golden/effects.json (made by tools/golden/gen_effects_golden.py
//! from the Python effects.py) against the Rust renderer.
//!
//! Tolerance: colours must match exactly except for +-1 per channel, which is
//! allowed only because Python and Rust call different libm builds for
//! sin/cos/atan2/hypot/pow/exp, and a 1-ulp difference can flip an int()
//! truncation. The helper tables (gamma LUT, scale, lerp, palette_at, ...) are
//! pure integer/exact-float maths and must match EXACTLY.

use std::collections::{BTreeMap, BTreeSet};

use aether_effects::color::{gamma_table, gradient, lerp, palette_at, pressure_level, scale, PRESSURE_MAX_MM};
use aether_effects::music::{MusicSnapshot, N_BANDS};
use aether_effects::{Inputs, KeyPos, Renderer, Rgb, Rng, ZoneSpec};
use serde_json::Value;

fn golden() -> Value {
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/effects.json");
    serde_json::from_str(&std::fs::read_to_string(p).expect("golden file")).expect("golden json")
}

fn rgb(v: &Value) -> Rgb {
    let a = v.as_array().unwrap();
    [a[0].as_u64().unwrap() as u8, a[1].as_u64().unwrap() as u8, a[2].as_u64().unwrap() as u8]
}

fn pal(v: &Value) -> Vec<Rgb> {
    v.as_array().unwrap().iter().map(rgb).collect()
}

fn keys(g: &Value) -> Vec<KeyPos> {
    g["keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| KeyPos {
            index: k["index"].as_u64().unwrap() as usize,
            code: k["code"].as_str().unwrap().to_string(),
            x: k["x"].as_f64().unwrap(),
            y: k["y"].as_f64().unwrap(),
        })
        .collect()
}

#[test]
fn helper_tables_match_python_exactly() {
    let g = golden();
    let h = &g["helpers"];
    let lut = gamma_table();
    for (i, v) in h["gamma_lut"].as_array().unwrap().iter().enumerate() {
        assert_eq!(lut[i] as u64, v.as_u64().unwrap(), "gamma lut[{i}]");
    }
    for r in h["scale"].as_array().unwrap() {
        assert_eq!(scale(rgb(&r[0]), r[1].as_f64().unwrap()), rgb(&r[2]), "scale {r}");
    }
    for r in h["lerp"].as_array().unwrap() {
        assert_eq!(lerp(rgb(&r[0]), rgb(&r[1]), r[2].as_f64().unwrap()), rgb(&r[3]), "lerp {r}");
    }
    for r in h["palette_at"].as_array().unwrap() {
        assert_eq!(palette_at(&pal(&r[0]), r[1].as_f64().unwrap()), rgb(&r[2]), "palette_at {r}");
    }
    for r in h["gradient"].as_array().unwrap() {
        assert_eq!(gradient(&pal(&r[0]), r[1].as_f64().unwrap()), rgb(&r[2]), "gradient {r}");
    }
    for r in h["pressure_level"].as_array().unwrap() {
        let got = pressure_level(r[0].as_f64().unwrap(), r[1].as_f64().unwrap(), PRESSURE_MAX_MM);
        // 1e-12, not exact: one probe (mm 3.39, act clamped to 3.3) lands 1 ulp
        // apart between Python and Rust float evaluation.
        assert!((got - r[2].as_f64().unwrap()).abs() < 1e-12, "pressure_level {r}: {got}");
    }
}

fn inputs_of(step: Option<&Value>) -> Inputs {
    let mut inp = Inputs::default();
    let Some(s) = step else { return inp };
    if let Some(d) = s.get("depths").and_then(|d| d.as_object()) {
        for (k, v) in d {
            inp.depths.insert(k.parse().unwrap(), v.as_f64().unwrap());
        }
    }
    if let Some(a) = s.get("actuation").and_then(|d| d.as_object()) {
        let m: BTreeMap<usize, f64> = a.iter().map(|(k, v)| (k.parse().unwrap(), v.as_f64().unwrap())).collect();
        inp.actuation = Some(m);
    }
    if let Some(c) = s.get("calibrated").and_then(|d| d.as_array()) {
        inp.calibrated = Some(c.iter().map(|v| v.as_str().unwrap().to_string()).collect::<BTreeSet<_>>());
    }
    if let Some(m) = s.get("music").filter(|m| !m.is_null()) {
        let lv: Vec<f64> = m["levels"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        let mut levels = [0.0; N_BANDS];
        levels.copy_from_slice(&lv);
        inp.music = Some(MusicSnapshot { levels, beat_seq: m["beat_seq"].as_u64().unwrap(), live: m["live"].as_bool().unwrap() });
    }
    inp
}

#[test]
fn every_generator_matches_python_frames() {
    let g = golden();
    let keys = keys(&g);
    let mut total_px = 0usize;
    let mut off_by_one = 0usize;
    let mut worst: Vec<String> = Vec::new();
    let cases = g["cases"].as_array().unwrap();
    for c in cases {
        let name = c["name"].as_str().unwrap();
        let sp = &c["spec"];
        let spec = ZoneSpec {
            indices: sp["indices"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as usize).collect(),
            mode: sp["mode"].as_str().unwrap().to_string(),
            palette: pal(&sp["palette"]),
            bg: rgb(&sp["bg"]),
            speed: sp["speed"].as_f64().unwrap(),
            bright: sp["bright"].as_f64().unwrap(),
            direction: sp["direction"].as_i64().unwrap(),
            orient: sp["orient"].as_str().unwrap().to_string(),
        };
        let rng = if c["scripted"].as_bool().unwrap() { Rng::scripted() } else { Rng::seeded(1) };
        let mut r = Renderer::with_rng(&keys, None, rng);
        r.set_zones(&[spec], rgb(&c["global_bg"]), BTreeMap::new());
        let gen = c["gen"].as_str();
        let steps = c["steps"].as_array().unwrap();
        for (i, t) in c["times"].as_array().unwrap().iter().enumerate() {
            let t = t.as_f64().unwrap();
            let inp = inputs_of(steps.get(i));
            let got = match gen {
                Some(n) => r.call_generator(n, 0, t, &inp),
                None => r.render(t, &inp),
            };
            let want = c["frames"][i].as_object().unwrap();
            assert_eq!(got.len(), want.len(), "{name} t={t}: key count");
            for (k, w) in want {
                let w = rgb(w);
                let gt = got[&k.parse::<usize>().unwrap()];
                for ch in 0..3 {
                    total_px += 1;
                    let d = (gt[ch] as i32 - w[ch] as i32).abs();
                    if d != 0 {
                        off_by_one += 1;
                        worst.push(format!("{name} t={t} key {k} ch{ch}: rust {} python {}", gt[ch], w[ch]));
                    }
                    assert!(d <= 1, "{name} t={t} key {k} ch{ch}: rust {gt:?} python {w:?}");
                }
            }
        }
    }
    eprintln!("{} cases, {} channel values, {} differ by 1", cases.len(), total_px, off_by_one);
    for w in worst.iter().take(20) {
        eprintln!("  {w}");
    }
}
