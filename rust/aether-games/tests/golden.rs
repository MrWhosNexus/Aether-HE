//! Replays tests/golden/games.json (tools/golden/gen_games_golden.py, run against the
//! Python reference) on the Rust port. No network, no real registry, no real process
//! list: fetchers, clocks, scanners, process lists and the Run-key store are fakes.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use aether_games::autostart::{self, Autostart, RunKeyStore};
use aether_games::detectable::{
    parse_cache, parse_detectable, CacheError, Clock, DetectableIndex, DetectableStore, Fetcher, Game,
};
use aether_games::procs::{running_programs, scan, ProcessSource, Program};
use aether_games::service::{GameService, ServiceOptions};
use aether_games::switcher::GameSwitcher;
use aether_games::util;
use serde_json::{json, Map, Value};

fn golden() -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/games.json");
    serde_json::from_str(&fs::read_to_string(p).expect("golden file")).expect("golden json")
}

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
                let cut = |s: String| if s.len() > 300 { format!("{}...", &s[..300]) } else { s };
                Some(format!("{path}: {} != {}", cut(a.to_string()), cut(b.to_string())))
            }
        }
    }
}

fn assert_same(got: &Value, want: &Value, what: &str) {
    if let Some(d) = diff(got, want, "") {
        panic!("{what}: rust (left) != python golden (right) at {d}");
    }
}

fn games_of(v: &Value) -> Vec<Game> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|g| Game {
            id: g["id"].as_str().unwrap().to_string(),
            name: g["name"].as_str().unwrap().to_string(),
            exes: g["exes"].as_array().unwrap().iter().map(|e| e.as_str().unwrap().to_string()).collect(),
        })
        .collect()
}

fn games_value(g: &[Game]) -> Value {
    Value::Array(g.iter().map(|g| json!({"id": g.id, "name": g.name, "exes": g.exes})).collect())
}

#[test]
fn normalisers_match_python() {
    let g = golden();
    let cases = g["norm"].as_array().unwrap();
    for (i, c) in cases.iter().enumerate() {
        let what = format!("norm #{i} {} {}", c["fn"], c["in"]);
        let inp = &c["in"];
        let got = match c["fn"].as_str().unwrap() {
            "norm_exe" => json!(inp.as_str().and_then(util::norm_exe)),
            "exe_suffix" => json!(inp[0].as_str().and_then(|s| util::exe_suffix(s, inp[1].as_u64().unwrap() as usize))),
            "clean_name" => json!(inp.as_str().and_then(util::clean_name)),
            "id_ok" => json!(util::id_ok(inp.as_str().unwrap())),
            "profile_ok" => json!(util::profile_ok(inp.as_str().unwrap())),
            other => panic!("{other}"),
        };
        assert_same(&got, &c["out"], &what);
    }
    eprintln!("{} normaliser cases", cases.len());
}

#[test]
fn detectable_parsing_matches_python() {
    let g = golden();
    for (i, c) in g["parse_detectable"].as_array().unwrap().iter().enumerate() {
        let what = format!("parse_detectable #{i}");
        let r = parse_detectable(c["in"].as_str().unwrap().as_bytes());
        let out = &c["out"];
        match (&r, out.get("ok")) {
            (Ok(games), Some(want)) => assert_same(&games_value(games), want, &what),
            (Err(msg), None) => {
                assert_eq!(out["kind"], "value", "{what}");
                if out["json"] == false {
                    assert_eq!(msg, out["error"].as_str().unwrap(), "{what}");
                }
            }
            _ => panic!("{what}: rust {r:?} vs python {out}"),
        }
    }
    for (i, c) in g["parse_cache"].as_array().unwrap().iter().enumerate() {
        let what = format!("parse_cache #{i}");
        let r = parse_cache(&c["in"]);
        let out = &c["out"];
        match (&r, out.get("ok")) {
            (Ok((games, fetched)), Some(want)) => {
                assert_same(&json!({"games": games_value(games), "fetched": fetched}), want, &what)
            }
            (Err(CacheError::Invalid(m)), None) => {
                assert_eq!((out["kind"].as_str().unwrap(), out["error"].as_str().unwrap()), ("value", m.as_str()), "{what}")
            }
            (Err(CacheError::Type), None) => assert_eq!(out["kind"], "type", "{what}"),
            _ => panic!("{what}: rust {r:?} vs python {out}"),
        }
    }
}

#[test]
fn index_matching_matches_python() {
    let g = golden();
    for (n, c) in g["index"].as_array().unwrap().iter().enumerate() {
        let ix = DetectableIndex::new(&games_of(&c["games"]), &games_of(&c["extra"]));
        let paths = c["paths"].as_array().unwrap();
        let got: Vec<Value> = paths.iter().map(|p| json!(ix.matches(p.as_str().unwrap()))).collect();
        assert_same(&Value::Array(got), &c["match"], &format!("index #{n} match"));
        for (b, want) in c["could"].as_object().unwrap() {
            assert_eq!(ix.could_match(b), want.as_bool().unwrap(), "index #{n} could_match {b}");
        }
        assert_same(&json!(ix.basenames_sorted()), &c["basenames"], "basenames");
        assert_eq!(ix.max_segments() as u64, c["max_segments"].as_u64().unwrap());
        assert_eq!(ix.len() as u64, c["len"].as_u64().unwrap());
        for (id, want) in c["names"].as_object().unwrap() {
            assert_same(&json!(ix.name_of(id)), want, &format!("name_of {id}"));
        }
        for (id, want) in c["exes"].as_object().unwrap() {
            assert_same(&json!(ix.exes_of(id)), want, &format!("exes_of {id}"));
        }
    }
}

struct FakeProcs {
    procs: Vec<(u32, String)>,
    paths: HashMap<u32, Option<String>>,
    fg: Option<u32>,
}

impl ProcessSource for FakeProcs {
    fn list_processes(&self) -> Vec<(u32, String)> {
        self.procs.clone()
    }
    fn process_path(&self, pid: u32) -> Option<String> {
        self.paths.get(&pid).cloned().flatten()
    }
    fn foreground_pid(&self) -> Option<u32> {
        self.fg
    }
}

fn fake_procs(c: &Value) -> FakeProcs {
    FakeProcs {
        procs: c["procs"].as_array().unwrap().iter().map(|p| (p[0].as_u64().unwrap() as u32, p[1].as_str().unwrap().to_string())).collect(),
        paths: c["paths"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.parse().unwrap(), v.as_str().map(str::to_string)))
            .collect(),
        fg: c.get("fg").and_then(|f| f.as_u64()).map(|f| f as u32),
    }
}

fn base_games(g: &Value) -> Vec<Game> {
    games_of(&g["index"][0]["games"])
}

#[test]
fn scan_and_picker_match_python() {
    let g = golden();
    for (n, c) in g["scan"].as_array().unwrap().iter().enumerate() {
        let ix = DetectableIndex::new(&base_games(&g), &games_of(&c["extra"]));
        let (running, fg) = scan(&ix, &fake_procs(c));
        assert_same(&json!(running.into_iter().collect::<Vec<_>>()), &c["running"], &format!("scan #{n}"));
        assert_same(&json!(fg), &c["fg_game"], &format!("scan #{n} fg"));
    }
    for (n, c) in g["programs"].as_array().unwrap().iter().enumerate() {
        let ix = DetectableIndex::new(&base_games(&g), &games_of(&c["extra"]));
        let rows = running_programs(
            &ix,
            &fake_procs(c),
            c["limit"].as_u64().unwrap() as usize,
            c["own"].as_u64().unwrap() as u32,
            c["system_root"].as_str(),
        );
        let got = Value::Array(rows.iter().map(Program::to_value).collect());
        assert_same(&got, &c["rows"], &format!("programs #{n}"));
    }
}

fn switch_state(sw: &GameSwitcher) -> Value {
    json!({"current": sw.current, "current_profile": sw.current_profile, "session": sw.session,
           "prev_profile": sw.prev_profile, "overridden": sw.overridden, "seq": sw.seq,
           "last": sw.last.as_ref().map(|s| s.to_value())})
}

#[test]
fn switcher_matches_python() {
    let g = golden();
    let mut total = 0;
    for (n, sc) in g["switcher"].as_array().unwrap().iter().enumerate() {
        let mut sw = GameSwitcher::new(sc["debounce"].as_f64().unwrap());
        for (i, (op, want)) in sc["ops"].as_array().unwrap().iter().zip(sc["out"].as_array().unwrap()).enumerate() {
            let what = format!("switcher #{n} op {i} ({})", op["op"]);
            let r = match op["op"].as_str().unwrap() {
                "step" => {
                    let running: BTreeSet<String> =
                        op["running"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect();
                    // a mapping value of null/"" means "unmapped": the service never passes those
                    let mapping: HashMap<String, String> = op["mapping"]
                        .as_object()
                        .unwrap()
                        .iter()
                        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                        .collect();
                    let names: HashMap<String, Option<String>> = op["names"]
                        .as_object()
                        .unwrap()
                        .iter()
                        .map(|(k, v)| (k.clone(), v.as_str().map(str::to_string)))
                        .collect();
                    sw.step(
                        op["now"].as_f64().unwrap(),
                        &running,
                        op["fg"].as_str(),
                        &mapping,
                        op["auto"].as_bool().unwrap(),
                        op["active"].as_str(),
                        &names,
                    )
                    .map(|s| s.to_value())
                    .unwrap_or(Value::Null)
                }
                "note" => {
                    sw.note_active(op["active"].as_str(), op["seq"].as_i64().unwrap());
                    Value::Null
                }
                "reset" => {
                    sw.reset();
                    Value::Null
                }
                other => panic!("{other}"),
            };
            assert_same(&r, &want["r"], &format!("{what} result"));
            assert_same(&switch_state(&sw), &want["state"], &format!("{what} state"));
            total += 1;
        }
    }
    eprintln!("replayed {total} switcher ops");
}

// ------------------------------------------------------------------ service

struct Shared {
    epoch: f64,
    mono: f64,
    scan: (Vec<String>, Option<String>),
    programs: Vec<Program>,
    plan: Vec<Value>,
    fetch_calls: u64,
    settings: Map<String, Value>,
    fail: Option<String>,
    log: Vec<Value>,
}

fn run_service(sc: &Value, g: &Value) {
    let name = sc["name"].as_str().unwrap();
    let spec = &sc["spec"];
    let dir = std::env::temp_dir().join(format!("aether-games-golden-{}-{}", std::process::id(), name));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("games")).unwrap();
    if let Some(t) = spec["cache_text"].as_str() {
        fs::write(dir.join("games").join("detectable.json"), t).unwrap();
    }
    let sh = Arc::new(Mutex::new(Shared {
        epoch: spec["epoch"].as_f64().unwrap_or(1700000000.0),
        mono: 0.0,
        scan: (vec![], None),
        programs: vec![],
        plan: vec![],
        fetch_calls: 0,
        settings: spec["settings"].as_object().cloned().unwrap_or_default(),
        fail: None,
        log: vec![],
    }));
    let s1 = sh.clone();
    let fetcher: Fetcher = Arc::new(move |url, max| {
        assert_eq!((url, max), (aether_games::detectable::DETECTABLE_URL, 5 * 1024 * 1024));
        let mut s = s1.lock().unwrap();
        s.fetch_calls += 1;
        if s.plan.is_empty() {
            return Err("pop from empty list".into());
        }
        let item = s.plan.remove(0);
        match item.get("err") {
            Some(e) => Err(e.as_str().unwrap().to_string()),
            None => Ok(item["ok"].as_str().unwrap().as_bytes().to_vec()),
        }
    });
    let s2 = sh.clone();
    let epoch: Clock = Arc::new(move || s2.lock().unwrap().epoch);
    let store = Arc::new(DetectableStore::new(dir.join("games"), Some(fetcher), Some(epoch)));
    let (s3, s4, s5, s6, s7) = (sh.clone(), sh.clone(), sh.clone(), sh.clone(), sh.clone());
    let read: aether_games::service::ReadFn = Arc::new(move || Some(Value::Object(s3.lock().unwrap().settings.clone())));
    let write: aether_games::service::WriteFn = Arc::new(move |partial| {
        let mut s = s4.lock().unwrap();
        if let Some(f) = &s.fail {
            return Err(f.clone());
        }
        for (k, v) in partial {
            s.settings.insert(k, v);
        }
        Ok(())
    });
    let opts = ServiceOptions {
        platform: Some(spec["platform"].as_str().unwrap_or("win32").to_string()),
        store: Some(store.clone()),
        scanner: Some(Arc::new(move |_ix| {
            let s = s5.lock().unwrap();
            (s.scan.0.iter().cloned().collect(), s.scan.1.clone())
        })),
        programs: Some(Arc::new(move |_ix| s6.lock().unwrap().programs.clone())),
        clock: Some(Arc::new(move || s7.lock().unwrap().mono)),
        process_source: None,
    };
    let svc = match GameService::new(&dir, read, write, opts) {
        Ok(s) => {
            assert!(sc.get("constructor_error").is_none(), "{name}: python failed to construct");
            s
        }
        Err(_) => {
            assert!(sc.get("constructor_error").is_some(), "{name}: rust failed to construct");
            return;
        }
    };
    let (l1, l2) = (sh.clone(), sh.clone());
    svc.set_on_detected(Some(Arc::new(move |n| l1.lock().unwrap().log.push(json!(["detected", n])))));
    svc.set_on_foreground(Some(Arc::new(move |n| l2.lock().unwrap().log.push(json!(["foreground", n])))));
    let _ = g;

    for (i, (op, want)) in spec["ops"].as_array().unwrap().iter().zip(sc["out"].as_array().unwrap()).enumerate() {
        let k = op["op"].as_str().unwrap();
        let what = format!("service {name} op#{i} ({k})");
        let null = Value::Null;
        let res: Result<Value, String> = match k {
            "set_profile" => svc.set_profile(&op["game"], op.get("profile").unwrap_or(&null)),
            "add_custom" => svc.add_custom(&op["exe"], op.get("name").unwrap_or(&null)),
            "set_auto" => svc.set_auto(util::truthy(&op["on"])),
            "sync" => svc.sync(&op["state"]),
            "scan" => {
                let mut s = sh.lock().unwrap();
                s.scan = (
                    op["running"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect(),
                    op["fg"].as_str().map(str::to_string),
                );
                Ok(Value::Null)
            }
            "programs" => {
                sh.lock().unwrap().programs = op["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|r| Program {
                        exe: r["exe"].as_str().unwrap().into(),
                        name: r["name"].as_str().unwrap().into(),
                        game_id: r["gameId"].as_str().map(str::to_string),
                    })
                    .collect();
                Ok(Value::Null)
            }
            "epoch" => {
                sh.lock().unwrap().epoch = op["value"].as_f64().unwrap();
                Ok(Value::Null)
            }
            "settings_fail" => {
                sh.lock().unwrap().fail = op["msg"].as_str().map(str::to_string);
                Ok(Value::Null)
            }
            "fetch_plan" => {
                sh.lock().unwrap().plan = op["plan"].as_array().unwrap().clone();
                Ok(Value::Null)
            }
            "tick" => {
                sh.lock().unwrap().mono = op["now"].as_f64().unwrap();
                Ok(svc.tick().map(|s| s.to_value()).unwrap_or(Value::Null))
            }
            "refresh" => Ok(svc.refresh_detectable()),
            "running" => Ok(Value::Array(svc.running().iter().map(Program::to_value).collect())),
            "status" => Ok(Value::Null),
            "should_refresh" => Ok(json!({"stale": store.is_stale(), "should": store.should_refresh()})),
            other => panic!("{other}"),
        };
        match res {
            Ok(v) => {
                if want.get("error").is_some() {
                    panic!("{what}: python raised {}, rust returned {v}", want["error"]);
                }
                assert_same(&v, &want["r"], &format!("{what} result"));
            }
            Err(e) => assert_same(&json!(e), &want["error"], &format!("{what} error")),
        }
        let (mut got_status, mut want_status) = (svc.status(), want["status"].clone());
        if name == "cache_load_bad" {
            // the JSON parser's own message differs (documented); only the prefix is common
            for st in [&mut got_status, &mut want_status] {
                let e = st["detectable"]["error"].as_str().unwrap().to_string();
                assert!(e.starts_with("cached game list unusable: "), "{e}");
                st["detectable"]["error"] = json!("cached game list unusable: <json error>");
            }
        }
        assert_same(&got_status, &want_status, &format!("{what} status"));
        let (log, games_block, fetch_calls) = {
            let mut s = sh.lock().unwrap();
            let log = std::mem::take(&mut s.log);
            (log, s.settings.get("games").cloned().unwrap_or(Value::Null), s.fetch_calls)
        };
        assert_same(&Value::Array(log), &want["log"], &format!("{what} callbacks"));
        assert_same(&games_block, &want["settings_games"], &format!("{what} settings.games"));
        assert_eq!(fetch_calls, want["fetch_calls"].as_u64().unwrap(), "{what} fetch calls");
        let cache = fs::read_to_string(dir.join("games").join("detectable.json")).ok();
        assert_same(&json!(cache), &want["cache"], &format!("{what} cache file"));
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn service_scenarios_match_python() {
    let g = golden();
    let scs = g["services"].as_array().unwrap();
    let mut ops = 0;
    for sc in scs {
        ops += sc.get("out").map(|o| o.as_array().unwrap().len()).unwrap_or(0);
        run_service(sc, &g);
    }
    eprintln!("replayed {} service scenarios, {ops} ops", scs.len());
}

// ------------------------------------------------------------------ autostart

#[derive(Default)]
struct FakeRunKey {
    st: Mutex<FakeState>,
}

struct FakeState {
    key_exists: bool,
    values: HashMap<String, String>,
    open_error: Option<String>,
    set_error: Option<String>,
}

impl Default for FakeState {
    fn default() -> Self {
        FakeState { key_exists: true, values: HashMap::new(), open_error: None, set_error: None }
    }
}

const WINERR2: &str = "[WinError 2] The system cannot find the file specified";

impl RunKeyStore for FakeRunKey {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        let s = self.st.lock().unwrap();
        if let Some(e) = &s.open_error {
            return Err(e.clone());
        }
        if !s.key_exists {
            return Ok(None);
        }
        Ok(s.values.get(name).cloned())
    }
    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        let mut s = self.st.lock().unwrap();
        if let Some(e) = &s.open_error {
            return Err(e.clone());
        }
        if !s.key_exists {
            return Err(WINERR2.into());
        }
        if let Some(e) = &s.set_error {
            return Err(e.clone());
        }
        s.values.insert(name.into(), value.into());
        Ok(())
    }
    fn delete(&self, name: &str) -> Result<(), String> {
        let mut s = self.st.lock().unwrap();
        if let Some(e) = &s.open_error {
            return Err(e.clone());
        }
        if !s.key_exists {
            return Err(WINERR2.into());
        }
        s.values.remove(name);
        Ok(())
    }
}

#[test]
fn autostart_matches_python() {
    let g = golden();
    let a = &g["autostart"];
    let exe = "C:\\Program Files\\Aether\\AetherHE.exe";
    let store = Arc::new(FakeRunKey::default());
    let win = Autostart::new(store.clone(), "win32", &autostart::autostart_target(exe));
    let lin = Autostart::new(store.clone(), "linux", &autostart::autostart_target(exe));
    for (i, op) in a["ops"].as_array().unwrap().iter().enumerate() {
        let k = op["op"].as_str().unwrap();
        let what = format!("autostart #{i} ({k})");
        let arg = &op["arg"];
        let got = match k {
            "get" => Some(win.get_autostart()),
            "set" => Some(win.set_autostart(arg)),
            "set_off_missing" => {
                store.st.lock().unwrap().values.clear();
                Some(win.set_autostart(&json!(false)))
            }
            "key_missing" => {
                store.st.lock().unwrap().key_exists = false;
                None
            }
            "key_present" => {
                store.st.lock().unwrap().key_exists = true;
                None
            }
            "open_error" => {
                store.st.lock().unwrap().open_error = arg.as_str().map(str::to_string);
                None
            }
            "set_error" => {
                store.st.lock().unwrap().set_error = arg.as_str().map(str::to_string);
                None
            }
            "preset" => {
                store.st.lock().unwrap().values.insert("AetherHE".into(), arg.as_str().unwrap().into());
                None
            }
            "get@linux" => Some(lin.get_autostart()),
            "set@linux" => Some(lin.set_autostart(arg)),
            other => panic!("{other}"),
        };
        if let Some(v) = got {
            assert_same(&v, &op["r"], &what);
        }
        if !k.ends_with("@linux") {
            let s = store.st.lock().unwrap();
            let vals: Map<String, Value> = s.values.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
            assert_same(&Value::Object(vals), &op["values"], &format!("{what} values"));
            assert_eq!(s.key_exists, op["key_exists"].as_bool().unwrap(), "{what} key_exists");
        }
    }
    for t in a["targets"].as_array().unwrap() {
        assert_eq!(autostart::autostart_target(t["exe"].as_str().unwrap()), t["target"].as_str().unwrap());
    }
}

#[test]
fn start_hidden_rules_match_python() {
    let g = golden();
    let t = &g["tray"];
    let argvs: Vec<Vec<String>> = t["argvs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_array().map(|v| v.iter().map(|s| s.as_str().unwrap().to_string()).collect()).unwrap_or_default())
        .collect();
    let dir = std::env::temp_dir().join(format!("aether-games-tray-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("settings.json");
    for (i, c) in t["pref_cases"].as_array().unwrap().iter().enumerate() {
        let what = format!("tray pref #{i} {}", c["text"]);
        match c["text"].as_str() {
            Some(text) => fs::write(&path, text).unwrap(),
            None => {
                let _ = fs::remove_file(&path);
            }
        }
        let pref = autostart::start_minimized_pref(&path);
        assert_eq!(pref, c["pref"].as_bool().unwrap(), "{what}");
        let hidden: Vec<Value> = argvs.iter().map(|a| json!(autostart::start_hidden(a, &path))).collect();
        assert_same(&Value::Array(hidden), &c["hidden"], &what);
        let wants: Vec<Value> = argvs.iter().map(|a| json!(autostart::wants_minimized(a))).collect();
        assert_same(&Value::Array(wants), &c["wants"], &what);
        let login: Vec<Value> = argvs.iter().map(|a| json!(autostart::launched_at_login(a))).collect();
        assert_same(&Value::Array(login), &c["login"], &what);
    }
    for (i, c) in t["set_cases"].as_array().unwrap().iter().enumerate() {
        let what = format!("tray set #{i} {} on={}", c["text"], c["on"]);
        match c["text"].as_str() {
            Some(text) => fs::write(&path, text).unwrap(),
            None => {
                let _ = fs::remove_file(&path);
            }
        }
        let r = autostart::set_start_minimized_pref(&path, c["on"].as_bool().unwrap()).unwrap();
        assert_eq!(r, c["r"].as_bool().unwrap(), "{what}");
        let after = fs::read_to_string(&path).unwrap();
        let (got, want): (Value, Value) =
            (serde_json::from_str(&after).unwrap(), serde_json::from_str(c["after"].as_str().unwrap()).unwrap());
        assert_same(&got, &want, &what);
        if c["sorted"].as_bool().unwrap() {
            assert_eq!(after, c["after"].as_str().unwrap(), "{what} bytes");
        }
    }
    let _ = fs::remove_dir_all(&dir);
}
