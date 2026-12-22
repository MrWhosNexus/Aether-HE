//! Replays tests/golden/overlays.json (tools/golden/gen_overlays_golden.py):
//! overlays.py with an injected clock and injected sensor values. Everything
//! here is integer / exact-float maths, so frames must match EXACTLY.

use std::collections::BTreeMap;

use aether_effects::overlays::*;
use aether_effects::Rgb;
use serde_json::Value;

fn golden() -> Value {
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/overlays.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn rgb(v: &Value) -> Rgb {
    let a = v.as_array().unwrap();
    [a[0].as_u64().unwrap() as u8, a[1].as_u64().unwrap() as u8, a[2].as_u64().unwrap() as u8]
}

fn frame_of(v: &Value) -> BTreeMap<usize, Rgb> {
    v.as_object().unwrap().iter().map(|(k, c)| (k.parse().unwrap(), rgb(c))).collect()
}

fn idx_list(v: &Value) -> Vec<usize> {
    v.as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as usize).collect()
}

fn base_frame(all: &[usize]) -> BTreeMap<usize, Rgb> {
    all.iter().map(|&i| (i, [((i * 7) % 256) as u8, ((i * 13 + 40) % 256) as u8, ((i * 29 + 5) % 256) as u8])).collect()
}

#[test]
fn layer_frames_match_python() {
    let g = golden();
    let all = idx_list(&g["all"]);
    for c in g["layers"].as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        let rows: BTreeMap<String, Vec<usize>> =
            c["rows"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), idx_list(v))).collect();
        let lay = OverlayLayer::new(
            rows,
            all.clone(),
            Pomodoro::new(c["work"].as_f64().unwrap(), c["brk"].as_f64().unwrap()),
            c["blank"].as_bool().unwrap(),
        );
        let mut oi = 0;
        for op in c["ops"].as_array().unwrap() {
            let now = op["now"].as_f64();
            match op["op"].as_str().unwrap() {
                "enable" => lay.set_enabled_at(op["id"].as_str().unwrap(), op["on"].as_bool().unwrap(), now.unwrap()),
                "value" => {
                    let v = if op["v"].is_string() { Some(f64::NAN) } else { op["v"].as_f64() };
                    lay.set_value(op["id"].as_str().unwrap(), v)
                }
                "flash" => lay.flash_at(rgb(&op["rgb"]), op["ms"].as_i64().unwrap(), now.unwrap()),
                "apply" => {
                    let mut fr = base_frame(&all);
                    lay.apply(&mut fr, now.unwrap());
                    assert_eq!(fr, frame_of(&c["out"][oi]), "{name} out[{oi}] now={now:?}");
                    oi += 1;
                }
                "pomo" => {
                    let st = lay.pomodoro_state(now.unwrap());
                    match (&c["out"][oi], st) {
                        (Value::Null, None) => {}
                        (w, Some(s)) => {
                            let w = w.as_array().unwrap();
                            assert_eq!(w[0].as_str().unwrap(), s.phase.as_str(), "{name} phase");
                            assert_eq!(w[1].as_f64().unwrap(), s.remaining_s);
                            assert_eq!(w[2].as_f64().unwrap(), s.progress);
                            assert_eq!(w[3].as_f64().unwrap(), s.elapsed_s);
                        }
                        (w, s) => panic!("{name}: pomodoro state {w} vs {s:?}"),
                    }
                    oi += 1;
                }
                o => panic!("op {o}"),
            }
        }
        assert_eq!(oi, c["out"].as_array().unwrap().len());
    }
}

#[test]
fn helpers_match_python() {
    let h = &golden()["helpers"];
    for r in h["mix"].as_array().unwrap() {
        assert_eq!(mix(rgb(&r[0]), rgb(&r[1]), r[2].as_f64().unwrap()), rgb(&r[3]), "mix {r}");
    }
    for r in h["color_for"].as_array().unwrap() {
        assert_eq!(color_for(r[0].as_str().unwrap(), r[1].as_f64()), rgb(&r[2]), "color_for {r}");
    }
    for r in h["bar_levels"].as_array().unwrap() {
        let got = bar_levels(r[0].as_f64(), r[1].as_u64().unwrap() as usize);
        let want: Vec<f64> = r[2].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        assert_eq!(got, want, "bar_levels {r}");
    }
    for r in h["cpu_load"].as_array().unwrap() {
        let t = |v: &Value| v.as_array().map(|a| (a[0].as_u64().unwrap(), a[1].as_u64().unwrap()));
        assert_eq!(cpu_load(t(&r[0]), t(&r[1])), r[2].as_f64(), "cpu_load {r}");
    }
    for r in h["gpu_output"].as_array().unwrap() {
        assert_eq!(parse_gpu_output(r[0].as_str().unwrap()), r[1].as_f64(), "gpu {r}");
    }
}

#[test]
fn carrier_plans_match_python() {
    let g = golden();
    let all = idx_list(&g["all"]);
    for c in g["carrier"].as_array().unwrap() {
        let src = if c["src"].is_null() {
            None
        } else {
            let s = &c["src"];
            let d = &s["data"];
            Some(if s["kind"] == "light" {
                LightSrc::Light {
                    fg: rgb(&d["fg"]),
                    bg: d.get("bg").map(rgb).unwrap_or([0, 0, 0]),
                    brightness: d.get("brightness").and_then(|v| v.as_f64()).unwrap_or(4.0),
                    power_on: d.get("power_on").and_then(|v| v.as_bool()).unwrap_or(true),
                    full_color: d.get("full_color").and_then(|v| v.as_bool()).unwrap_or(false),
                }
            } else {
                LightSrc::Custom { colors: frame_of(d), brightness: s["brightness"].as_f64().unwrap() }
            })
        };
        let plan = carrier_plan(src.as_ref(), &all, 4.0);
        let w = &c["plan"];
        assert_eq!(plan.bg, rgb(&w["bg"]));
        assert_eq!(plan.base, frame_of(&w["base"]));
        assert_eq!(plan.zones.len(), w["zones"].as_array().unwrap().len());
        for (z, wz) in plan.zones.iter().zip(w["zones"].as_array().unwrap()) {
            assert_eq!(z.mode, wz["mode"].as_str().unwrap());
            assert_eq!(z.indices, idx_list(&wz["indices"]));
            assert_eq!(z.palette, wz["palette"].as_array().unwrap().iter().map(rgb).collect::<Vec<_>>());
            assert_eq!((z.speed, z.bright, z.direction), (wz["speed"].as_f64().unwrap(), wz["bright"].as_f64().unwrap(), wz["direction"].as_i64().unwrap()));
        }
    }
}

#[test]
fn prefs_and_save_toggle_match_python() {
    let g = golden();
    for p in g["prefs"].as_array().unwrap() {
        let pr = Prefs::from_settings(&p["settings"]);
        let want_profiles: BTreeMap<String, BTreeMap<String, bool>> = p["profiles"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_object().unwrap().iter().map(|(a, b)| (a.clone(), b.as_bool().unwrap())).collect()))
            .collect();
        assert_eq!(pr.profiles, want_profiles, "{}", p["settings"]);
        let want_pomo: BTreeMap<String, f64> = p["pomodoro"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_f64().unwrap())).collect();
        assert_eq!(pr.pomodoro, want_pomo);
        for (key, pid) in [("toggles_p1", "p1"), ("toggles_zz", "zz")] {
            let want: BTreeMap<String, bool> = p[key].as_object().unwrap().iter().map(|(a, b)| (a.clone(), b.as_bool().unwrap())).collect();
            assert_eq!(pr.toggles_for(pid), want);
        }
        let s = p["seconds"].as_array().unwrap();
        assert_eq!(pr.pomodoro_seconds(), (s[0].as_f64().unwrap(), s[1].as_f64().unwrap()));
    }
    let mut doc = g["saves_start"].clone();
    for s in g["saves"].as_array().unwrap() {
        if s.get("from_junk").is_some() {
            doc = serde_json::json!({"overlays": "junk"});
        }
        save_toggle(&mut doc, s["pid"].as_str().unwrap(), s["oid"].as_str().unwrap(), s["on"].as_bool().unwrap());
        assert_eq!(doc, s["after"]);
    }
}

#[test]
fn manager_matches_python() {
    let g = golden();
    let all = idx_list(&g["all"]);
    let codes: BTreeMap<String, usize> = g["keys"].as_array().unwrap().iter().map(|k| (k["code"].as_str().unwrap().to_string(), k["index"].as_u64().unwrap() as usize)).collect();
    for m in g["managers"].as_array().unwrap() {
        let name = m["name"].as_str().unwrap();
        let mut rows = rows_from_codes(&codes);
        if m["partial_rows"].as_bool().unwrap() {
            let r = rows.get_mut("gpu").unwrap();
            r.truncate(3);
        }
        let gpu = if m["gpu_ok"].as_bool().unwrap() {
            GpuInfo { available: true, reason: None }
        } else {
            GpuInfo { available: false, reason: Some("nvidia-smi not found (NVIDIA GPU only)".into()) }
        };
        let mut mgr = OverlayManager::new(rows, all.clone(), m["settings"].clone(), m["cpu_ok"].as_bool().unwrap(), m["mem_ok"].as_bool().unwrap(), gpu);
        for (i, s) in m["steps"].as_array().unwrap().iter().enumerate() {
            let op = s["op"].as_array().unwrap();
            let now = s["now"].as_f64().unwrap();
            match op[0].as_str().unwrap() {
                "follow" => mgr.follow_profile(op[1].as_str().unwrap(), now),
                _ => {
                    let res = mgr.set(op[1].as_str().unwrap(), op[2].as_bool().unwrap(), now);
                    assert_eq!(res, s["res"], "{name} step {i} result");
                }
            }
            assert_eq!(mgr.status(now), s["status"], "{name} step {i} status");
            assert_eq!(mgr.settings(), &s["settings"], "{name} step {i} settings");
        }
    }
}

struct Fake {
    cpu: Vec<Option<(u64, u64)>>,
}
impl SensorSource for Fake {
    fn cpu_counters(&mut self) -> Option<(u64, u64)> {
        self.cpu.remove(0)
    }
    fn memory_load(&mut self) -> Option<f64> {
        Some(0.4)
    }
    fn gpu_load(&mut self) -> Option<f64> {
        None
    }
}

#[test]
fn sampler_fills_enabled_sensors_only() {
    let lay = OverlayLayer::new(BTreeMap::new(), vec![], Pomodoro::default(), true);
    let mut s = Sampler::new();
    let mut f = Fake { cpu: vec![Some((0, 0)), Some((50, 100))] };
    s.sample_once(&lay, &mut f);
    assert_eq!(f.cpu.len(), 2, "disabled cpu is not read");
    lay.set_enabled("cpu", true);
    lay.set_enabled("ram", true);
    s.sample_once(&lay, &mut f);
    assert_eq!(lay.value("cpu"), None);
    assert_eq!(lay.value("ram"), Some(0.4));
    s.sample_once(&lay, &mut f);
    assert_eq!(lay.value("cpu"), Some(0.5));
    assert!(lay.any_sensor_enabled());
}

#[test]
fn hook_plugs_into_engine() {
    use aether_effects::{Engine, KeyPos};
    use std::sync::{Arc, Mutex};
    let keys: Vec<KeyPos> = (0..12).map(|i| KeyPos { index: i, code: String::new(), x: i as f64 * 10.0, y: 0.0 }).collect();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    let mut e = Engine::new(&keys, Some(60.0), Box::new(move |f| { s2.lock().unwrap().push(f.clone()); Ok(()) }));
    let rows: BTreeMap<String, Vec<usize>> = [("cpu".to_string(), (0..10).collect())].into_iter().collect();
    let lay = Arc::new(OverlayLayer::new(rows, (0..12).collect(), Pomodoro::default(), true));
    lay.set_enabled("cpu", true);
    lay.set_value("cpu", Some(1.0));
    e.set_overlay(Some(lay.hook()));
    e.start("static", &[[255, 255, 255]], [0, 0, 0], 0.5, 1.0, 0, "v");
    std::thread::sleep(std::time::Duration::from_millis(200));
    e.stop();
    let f = seen.lock().unwrap();
    assert!(!f.is_empty());
    assert_eq!(f[0][&0], color_for("cpu", Some(1.0)));
    assert_eq!(f[0][&11], [0, 0, 0], "base blanked");
}
