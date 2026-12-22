//! Replays tests/golden/stats.json (written by tools/golden/gen_stats_golden.py from the
//! Python reference) against the Rust port: scenarios drive a real `Telemetry` in a temp
//! folder and every recorded result (day-file text, loads, bridge replies) must match.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use aether_stats::analytics::{self, Trig};
use aether_stats::date::Date;
use aether_stats::telemetry::{rewrite_day_text, Agg, Bucket, Buckets, Options, Telemetry};
use serde_json::{json, Map, Value};

fn golden() -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/stats.json");
    serde_json::from_str(&fs::read_to_string(p).expect("golden file")).expect("golden json")
}

fn agg_from(v: &Value) -> Agg {
    let mut a = Agg::new();
    a.presses = v["presses"].as_u64().unwrap();
    a.shallow = v["shallow"].as_u64().unwrap();
    a.barely = v["barely"].as_u64().unwrap();
    a.bottom = v["bottom"].as_u64().unwrap();
    a.unrated = v["unrated"].as_u64().unwrap();
    a.ttp_ms = v["ttp_ms"].as_u64().unwrap();
    for (i, h) in v["hist"].as_array().unwrap().iter().enumerate() {
        a.hist[i] = h.as_u64().unwrap();
    }
    a
}

/// `[[idx, act|null, agg], ...]` -> buckets.
fn buckets_from(items: &Value) -> Buckets {
    let mut b = Buckets::new();
    for it in items.as_array().unwrap() {
        let act = it[1].as_u64().map(|a| a as u32);
        b.insert(Bucket { idx: it[0].as_u64().unwrap() as u32, act }, agg_from(&it[2]));
    }
    b
}

/// buckets -> `[{idx, act, agg}]` sorted by (idx, act) like the generator.
fn bl(b: &Buckets) -> Value {
    Value::Array(
        b.iter().map(|(k, a)| json!({"idx": k.idx, "act": k.act, "agg": a.to_value()})).collect(),
    )
}

fn idx_map(m: &BTreeMap<u32, Agg>) -> Value {
    Value::Object(m.iter().map(|(i, a)| (i.to_string(), a.to_value())).collect::<Map<_, _>>())
}

/// First difference between two JSON values, as a path.
fn diff(a: &Value, b: &Value, path: &str) -> Option<String> {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (k, v) in x {
                match y.get(k) {
                    None => return Some(format!("{path}/{k}: missing on the right")),
                    Some(w) => {
                        if let Some(d) = diff(v, w, &format!("{path}/{k}")) {
                            return Some(d);
                        }
                    }
                }
            }
            y.keys().find(|k| !x.contains_key(*k)).map(|k| format!("{path}/{k}: missing on the left"))
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                return Some(format!("{path}: length {} vs {}", x.len(), y.len()));
            }
            x.iter().zip(y).enumerate().find_map(|(i, (v, w))| diff(v, w, &format!("{path}[{i}]")))
        }
        _ => {
            if a == b {
                None
            } else {
                let (sa, sb) = (a.to_string(), b.to_string());
                let cut = |s: String| if s.len() > 300 { format!("{}...", &s[..300]) } else { s };
                Some(format!("{path}: {} != {}", cut(sa), cut(sb)))
            }
        }
    }
}

fn assert_same(got: &Value, want: &Value, what: &str) {
    if let Some(d) = diff(got, want, "") {
        panic!("{what}: rust (left) != python golden (right) at {d}");
    }
}

fn files_of(root: &PathBuf) -> Value {
    let mut m = Map::new();
    if let Ok(rd) = fs::read_dir(root) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            m.insert(name, json!(fs::read_to_string(e.path()).unwrap()));
        }
    }
    Value::Object(m)
}

fn run_scenario(sc: &Value, g: &Value) {
    let name = sc["name"].as_str().unwrap();
    let dir = std::env::temp_dir().join(format!("aether-stats-golden-{}-{}", std::process::id(), name));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let root = dir.join("stats");

    let date = Arc::new(Mutex::new(sc["start"].as_str().unwrap().to_string()));
    let d2 = date.clone();
    let tel = Telemetry::with_options(
        root.clone(),
        Options {
            enabled: true,
            board: None,
            today: Some(Arc::new(move || d2.lock().unwrap().clone())),
            flush_interval_s: 0.0,
            keep_days: 90,
        },
    );
    let code_map: HashMap<u32, String> = g["code_of_index"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(i, c)| (i.parse().unwrap(), c.as_str().unwrap().to_string()))
        .collect();
    let code_of = |i: u32| code_map.get(&i).cloned();
    let ioc: HashMap<String, u32> =
        g["index_of_code"].as_object().unwrap().iter().map(|(c, i)| (c.clone(), i.as_u64().unwrap() as u32)).collect();

    let mut t = 100.0f64;
    let mut expect = sc["expect"].as_array().unwrap().iter();
    let mut next = |what: &str| -> &Value {
        expect.next().unwrap_or_else(|| panic!("{name}: no expectation left for {what}"))
    };

    for (n, op) in sc["ops"].as_array().unwrap().iter().enumerate() {
        let k = op["op"].as_str().unwrap();
        let what = format!("{name} op#{n} ({k})");
        match k {
            "board" => tel.set_board(op["slug"].as_str()),
            "enabled" => tel.set_enabled(op["on"].as_bool().unwrap()),
            "date" => *date.lock().unwrap() = op["value"].as_str().unwrap().to_string(),
            "game" => tel.set_game(op["name"].as_str()),
            "act" => tel.set_actuation(
                op["map"].as_object().unwrap().iter().map(|(i, mm)| (i.parse().unwrap(), mm.as_f64().unwrap())),
            ),
            "forget" => tel.forget_actuation(op["idxs"].as_array().unwrap().iter().map(|i| i.as_u64().unwrap() as u32)),
            "abort" => tel.abort_open(),
            "feed" => tel.feed(
                op["idx"].as_u64().unwrap() as u32,
                op["mm"].as_f64().unwrap(),
                op["t"].as_f64().unwrap(),
            ),
            "press" => {
                let idx = op["idx"].as_u64().unwrap() as u32;
                let peak = op["peak_mm"].as_f64().unwrap();
                let rise = op["rise_ms"].as_f64().unwrap();
                for _ in 0..op["n"].as_u64().unwrap() {
                    let t0 = t;
                    tel.feed(idx, peak / 2.0, t0);
                    tel.feed(idx, peak, t0 + rise / 1000.0);
                    tel.feed(idx, 0.0, t0 + rise / 1000.0 + 0.05);
                    t += 1.0;
                }
            }
            "write_file" => {
                fs::create_dir_all(&root).unwrap();
                fs::write(root.join(op["name"].as_str().unwrap()), op["text"].as_str().unwrap()).unwrap();
            }
            "flush" => {
                let ok = tel.flush();
                let got = json!({"ok": ok, "files": files_of(&root)});
                assert_same(&got, next(&what), &what);
            }
            "clear" => {
                let deleted = tel.clear();
                let got = json!({"deleted": deleted, "files": files_of(&root)});
                assert_same(&got, next(&what), &what);
            }
            "snapshot" => {
                let days = op["days"].as_i64().unwrap();
                let game = op.get("game").and_then(|g| g.as_str());
                let today = Date::parse(&date.lock().unwrap()).unwrap();
                let dates: Vec<String> = (0..days.max(1)).map(|k| today.minus_days(k).iso()).collect();
                let mut load_day = Map::new();
                let mut ldb = Map::new();
                for d in &dates {
                    load_day.insert(d.clone(), idx_map(&tel.load_day(d)));
                    ldb.insert(d.clone(), bl(&tel.load_day_buckets(d, game)));
                }
                let recent: Vec<Value> = tel
                    .recent_buckets(days, game)
                    .iter()
                    .map(|(d, b)| json!({"date": d, "buckets": bl(b)}))
                    .collect();
                let seen: Vec<Value> =
                    tel.games_seen(days).into_iter().map(|(n, p)| json!({"name": n, "presses": p})).collect();
                let got = json!({
                    "load_day": load_day, "load_day_buckets": ldb,
                    "aggregate": idx_map(&tel.aggregate(days)),
                    "recent_buckets": recent, "games_seen": seen,
                });
                assert_same(&got, next(&what), &what);
            }
            "stats" => {
                let got = tel.get_stats(&op["days"], op["supported"].as_bool().unwrap(), &code_of);
                assert_same(&got, next(&what), &what);
            }
            "analytics" => {
                let game = op.get("game").and_then(|g| g.as_str());
                let got = analytics::get_analytics(&tel, &op["days"], game, op["supported"].as_bool().unwrap(), &code_of);
                assert_same(&got, next(&what), &what);
            }
            "tune" => {
                let trig = trig_map(&op["trig"]);
                let got = analytics::get_tune_suggestions(&tel, op["supported"].as_bool().unwrap(), &trig, Some(&ioc));
                assert_same(&got, next(&what), &what);
            }
            other => panic!("unknown op {other}"),
        }
    }
    assert!(expect.next().is_none(), "{name}: unused expectations");
    let _ = fs::remove_dir_all(&dir);
}

fn trig_of(v: &Value) -> Trig {
    Trig { mode: v[0].as_i64().unwrap(), rt_press_mm: v[1].as_f64(), rt_release_mm: v[2].as_f64() }
}

fn trig_map(v: &Value) -> HashMap<u32, Trig> {
    v.as_object().unwrap().iter().map(|(i, t)| (i.parse().unwrap(), trig_of(t))).collect()
}

fn u32_map(v: &Value) -> HashMap<u32, u32> {
    v.as_object().unwrap().iter().map(|(i, a)| (i.parse().unwrap(), a.as_u64().unwrap() as u32)).collect()
}

fn hist_of(v: &Value) -> Vec<u64> {
    v.as_array().unwrap().iter().map(|h| h.as_u64().unwrap()).collect()
}

fn run_case(c: &Value, i: usize) {
    let fnname = c["fn"].as_str().unwrap();
    let inp = &c["in"];
    let want = &c["out"];
    let what = format!("analytics case #{i} {fnname} {}", inp["name"].as_str().unwrap_or(""));
    let got: Value = match fnname {
        "peak_percentile" => json!(aether_stats::telemetry::peak_percentile(&hist_of(&inp["hist"]), inp["q"].as_f64().unwrap())),
        "avg_peak_mm" => json!(analytics::avg_peak_mm(&hist_of(&inp["hist"]))),
        "key_summary" => Value::Object(analytics::key_summary(&agg_from(&inp["agg"]))),
        "key_label" => json!(analytics::key_label(inp["code"].as_str().unwrap())),
        "trig_norm" => {
            let t = inp["t"].as_array().filter(|a| !a.is_empty()).map(|_| trig_of(&inp["t"]));
            match analytics::trig_norm(t.as_ref()) {
                Some(n) => json!([n.mode, n.rt_press_mm, n.rt_release_mm]),
                None => Value::Null,
            }
        }
        "evaluate" => {
            let v = analytics::evaluate(
                &agg_from(&inp["agg"]),
                inp["act_raw"].as_i64().unwrap(),
                inp["deeper_ok"].as_bool().unwrap(),
            );
            v.map(|v| v.to_value()).unwrap_or(Value::Null)
        }
        "merge_days" => {
            let days: Vec<Buckets> = inp["days"].as_array().unwrap().iter().map(buckets_from).collect();
            idx_map(&analytics::merge_days(days.iter()))
        }
        "rated_at" => {
            let days: Vec<Buckets> = inp["days"].as_array().unwrap().iter().map(buckets_from).collect();
            idx_map(&analytics::rated_at(days.iter(), &u32_map(&inp["act"])))
        }
        "summarize" => {
            let db: Vec<(String, Buckets)> = inp["day_buckets"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| (e[0].as_str().unwrap().to_string(), buckets_from(&e[1])))
                .collect();
            let codes: HashMap<u32, String> = inp["code_of"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(i, c)| (i.parse().unwrap(), c.as_str().unwrap().to_string()))
                .collect();
            analytics::summarize(&db, &|i| codes.get(&i).cloned(), inp["days"].as_u64().unwrap() as usize)
        }
        "suggest" => {
            let rated: BTreeMap<u32, Agg> =
                inp["rated"].as_object().unwrap().iter().map(|(i, a)| (i.parse().unwrap(), agg_from(a))).collect();
            let ioc: HashMap<String, u32> = inp["index_of_code"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(c, i)| (c.clone(), i.as_u64().unwrap() as u32))
                .collect();
            analytics::suggest(&rated, &u32_map(&inp["act"]), &trig_map(&inp["trig"]), &ioc)
        }
        other => panic!("unknown fn {other}"),
    };
    assert_same(&got, want, &what);
}

#[test]
fn scenarios_match_python() {
    let g = golden();
    let scs = g["scenarios"].as_array().unwrap();
    assert!(scs.len() >= 13);
    let mut expectations = 0;
    for sc in scs {
        expectations += sc["expect"].as_array().unwrap().len();
        run_scenario(sc, &g);
    }
    eprintln!("replayed {} scenarios, {} expectations", scs.len(), expectations);
}

#[test]
fn analytics_functions_match_python() {
    let g = golden();
    let cases = g["analytics_cases"].as_array().unwrap();
    assert!(cases.len() >= 100);
    for (i, c) in cases.iter().enumerate() {
        run_case(c, i);
    }
    eprintln!("replayed {} analytics cases", cases.len());
}

/// Every day file Python wrote must survive a Rust read + write byte for byte.
#[test]
fn python_written_day_files_roundtrip() {
    let g = golden();
    let mut n = 0;
    for sc in g["scenarios"].as_array().unwrap() {
        // hand-seeded files (odd, legacy, corrupt) are not what the recorder writes
        let seeded: Vec<&str> = sc["ops"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|o| o["op"] == "write_file")
            .map(|o| o["text"].as_str().unwrap())
            .collect();
        for e in sc["expect"].as_array().unwrap() {
            if let Some(files) = e.get("files").and_then(|f| f.as_object()) {
                for (name, text) in files {
                    if let Some(date) = name.strip_suffix(".json") {
                        // only files Python wrote through its recorder are canonical
                        if Date::parse(date).is_some() && !seeded.contains(&text.as_str().unwrap()) {
                            let text = text.as_str().unwrap();
                            assert_eq!(rewrite_day_text(text, date), text, "{} {}", sc["name"], name);
                            n += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(n >= 20, "only {n} canonical files seen");
    eprintln!("round-tripped {n} python-written day files");
}

/// Rust reads a Python-written folder, adds presses, writes it back: the untouched
/// day stays byte-identical, the touched one is what Python would write.
#[test]
fn rust_extends_a_python_written_folder() {
    let g = golden();
    let sc = g["scenarios"].as_array().unwrap().iter().find(|s| s["name"] == "multiday").unwrap();
    let files = sc["expect"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find_map(|e| e.get("files"))
        .unwrap()
        .as_object()
        .unwrap();
    let dir = std::env::temp_dir().join(format!("aether-stats-roundtrip-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for (n, t) in files {
        fs::write(dir.join(n), t.as_str().unwrap()).unwrap();
    }
    let tel = Telemetry::with_options(
        dir.clone(),
        Options { board: Some("win60".into()), today: Some(Arc::new(|| "2026-12-13".into())), flush_interval_s: 0.0, ..Options::default() },
    );
    let before = tel.aggregate(5);
    assert!(!before.is_empty());
    tel.set_actuation([(14u32, 1.5)]);
    for k in 0..3 {
        tel.feed(14, 1.0, k as f64);
        tel.feed(14, 2.0, k as f64 + 0.1);
        tel.feed(14, 0.0, k as f64 + 0.2);
    }
    assert!(tel.flush());
    for (n, t) in files {
        if n != "2026-12-13.json" {
            assert_eq!(&fs::read_to_string(dir.join(n)).unwrap(), t.as_str().unwrap(), "{n} changed");
        }
    }
    let after = tel.aggregate(5);
    assert_eq!(after[&14].presses, before[&14].presses + 3);
    let _ = fs::remove_dir_all(&dir);
}
