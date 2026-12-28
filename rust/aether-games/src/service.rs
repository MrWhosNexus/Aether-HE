//! `GameService` (port of games.py `GameService` + the games methods of app_web.py):
//! owns the user's game map (settings.json `games`), the matcher, the switcher and the
//! poll thread. Every method may be called from a bridge thread or the poll thread; one
//! mutex guards the state (callbacks run outside it).
//!
//! The bridge decides nothing here: Python/this crate decides WHICH profile should be
//! active (debounced); the UI polls `games_status()`, switches the profile like the
//! profile menu does and hands the profile's actuation / RT / SOCD to
//! `apply_profile_to_board`. `games_sync` reports the active profile back.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::detectable::{Clock, DetectableIndex, DetectableStore, Game};
use crate::procs::{self, ProcessSource, Program};
use crate::switcher::{GameSwitcher, Switch};
use crate::util::{clean_name_v, exe_suffix, id_ok, norm_exe, norm_exes, profile_ok, truthy};

pub const SETTINGS_KEY: &str = "games";
pub const CUSTOM_PREFIX: &str = "custom:";
pub const POLL_S: f64 = 3.0;
pub const MAX_MAPPED: usize = 200;
pub const MAX_PROFILES: usize = 200;

/// `lambda: (load_settings() or {}).get("settings")`: the parsed settings.json or None.
pub type ReadFn = Arc<dyn Fn() -> Option<Value> + Send + Sync>;
/// `Api.save_settings` (merges the given top-level keys into settings.json).
pub type WriteFn = Arc<dyn Fn(Map<String, Value>) -> Result<(), String> + Send + Sync>;
/// `scanner(index) -> (running game ids, foreground game id)`.
pub type Scanner = Arc<dyn Fn(&DetectableIndex) -> (BTreeSet<String>, Option<String>) + Send + Sync>;
/// `programs(index) -> picker rows`.
pub type Programs = Arc<dyn Fn(&DetectableIndex) -> Vec<Program> + Send + Sync>;
/// Tray tooltip / per-game statistics callbacks (`None` = no game).
pub type NameCallback = Arc<dyn Fn(Option<&str>) + Send + Sync>;

#[derive(Default)]
pub struct ServiceOptions {
    /// `sys.platform`-style string ("win32", "linux", "darwin"); None = this build.
    pub platform: Option<String>,
    pub store: Option<Arc<DetectableStore>>,
    pub scanner: Option<Scanner>,
    pub programs: Option<Programs>,
    /// Monotonic seconds for the switcher; None = `Instant`.
    pub clock: Option<Clock>,
    /// Process list for the default scanner/programs; None = the system source.
    pub process_source: Option<Arc<dyn ProcessSource>>,
}

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    name: String,
    exes: Vec<String>,
    profile: Option<String>,
    custom: bool,
}

impl Entry {
    fn to_value(&self) -> Value {
        json!({"name": self.name, "exes": self.exes, "profile": self.profile, "custom": self.custom})
    }
}

/// settings.json `games`: `{"autoSwitch": bool|None, "map": {id: entry}}` (map order =
/// the order the settings Value yields).
struct Block {
    auto: Option<bool>,
    map: Vec<(String, Entry)>,
}

impl Block {
    fn empty() -> Block {
        Block { auto: None, map: Vec::new() }
    }

    fn get(&self, id: &str) -> Option<&Entry> {
        self.map.iter().find(|(k, _)| k == id).map(|(_, e)| e)
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut Entry> {
        self.map.iter_mut().find(|(k, _)| k == id).map(|(_, e)| e)
    }
}

fn norm_entry(gid: &str, e: &Value) -> Result<Option<Entry>, ()> {
    let o = match e {
        Value::Object(o) => o,
        _ => return Ok(None),
    };
    let custom = gid.starts_with(CUSTOM_PREFIX);
    if !custom && !id_ok(gid) {
        return Ok(None);
    }
    if custom && norm_exe(&gid[CUSTOM_PREFIX.len()..]).is_none() {
        return Ok(None);
    }
    let name = clean_name_v(o.get("name"));
    let exes = norm_exes(o.get("exes"))?;
    let profile = match o.get("profile") {
        Some(Value::String(p)) if profile_ok(p) => Some(p.clone()),
        _ => None,
    };
    match name {
        Some(name) if !exes.is_empty() => Ok(Some(Entry { name, exes, profile, custom })),
        _ => Ok(None),
    }
}

/// settings.json "games" block -> normalised block; anything malformed is dropped (the
/// file is user-editable). Err mirrors a Python exception (-> an empty block).
fn norm_block(b: Option<&Value>) -> Result<Block, ()> {
    let empty = Map::new();
    let o = match b {
        Some(Value::Object(o)) => o,
        _ => &empty,
    };
    let auto = match o.get("autoSwitch") {
        Some(Value::Bool(b)) => Some(*b),
        _ => None,
    };
    let mut out = Block { auto, map: Vec::new() };
    if let Some(Value::Object(m)) = o.get("map") {
        for (gid, e) in m.iter().take(MAX_MAPPED) {
            if let Some(ne) = norm_entry(gid, e)? {
                match out.map.iter_mut().find(|(k, _)| k == gid) {
                    Some(slot) => slot.1 = ne,
                    None => out.map.push((gid.clone(), ne)),
                }
            }
        }
    }
    Ok(out)
}

struct State {
    block: Block,
    index: Arc<DetectableIndex>,
    switcher: GameSwitcher,
    profiles: Vec<(String, String)>, // (id, name) from games_sync
    active_profile: Option<String>,
    detected: Vec<String>,
    foreground: Option<String>,
    shown: Option<String>,
    fg_label: Option<String>,
}

struct Inner {
    available: bool,
    store: Arc<DetectableStore>,
    read: ReadFn,
    write: WriteFn,
    scanner: Scanner,
    programs: Programs,
    clock: Clock,
    state: Mutex<State>,
    on_detected: Mutex<Option<NameCallback>>,
    on_foreground: Mutex<Option<NameCallback>>,
    refreshing: AtomicBool,
    stop: Arc<(Mutex<bool>, Condvar)>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Clone)]
pub struct GameService {
    inner: Arc<Inner>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn fail(msg: impl Into<String>) -> Value {
    json!({"ok": false, "error": msg.into()})
}

/// `Api._GAMES_OFF`: the reply when the service could not be built.
pub fn games_off() -> Value {
    fail("game detection is unavailable")
}

/// `games_status()` when the service is missing.
pub fn games_status_off() -> Value {
    json!({"ok": true, "available": false, "autoSwitch": false, "detected": [], "foreground": null,
           "active": null, "games": [], "switch": null, "detectable": null})
}

fn rebuild_index(block: &Block, store: &DetectableStore) -> Arc<DetectableIndex> {
    let extra: Vec<Game> = block
        .map
        .iter()
        .map(|(id, e)| Game { id: id.clone(), name: e.name.clone(), exes: e.exes.clone() })
        .collect();
    Arc::new(DetectableIndex::new(&store.games(), &extra))
}

impl GameService {
    /// Reads the cached Discord list; no thread until [`start`](Self::start). `data_dir`
    /// is `<user_data_dir>`; the list cache lives in `<data_dir>/games/`. Err only where
    /// Python's constructor would raise (the app then runs without game detection).
    pub fn new(data_dir: &Path, read: ReadFn, write: WriteFn, opts: ServiceOptions) -> Result<GameService, String> {
        let platform = opts.platform.clone();
        let available = procs::processes_supported(platform.as_deref());
        let store =
            opts.store.unwrap_or_else(|| Arc::new(DetectableStore::new(data_dir.join("games"), None, None)));
        let source: Arc<dyn ProcessSource> = opts.process_source.unwrap_or_else(|| Arc::from(procs::system_source()));
        let scanner: Scanner = opts.scanner.unwrap_or_else(|| {
            let s = source.clone();
            Arc::new(move |ix: &DetectableIndex| procs::scan(ix, s.as_ref()))
        });
        let programs: Programs = opts.programs.unwrap_or_else(|| {
            let s = source.clone();
            Arc::new(move |ix: &DetectableIndex| {
                let root = std::env::var("SystemRoot").ok();
                procs::running_programs(ix, s.as_ref(), 200, std::process::id(), root.as_deref())
            })
        });
        let clock: Clock = opts.clock.unwrap_or_else(|| {
            let t0 = Instant::now();
            Arc::new(move || t0.elapsed().as_secs_f64())
        });
        let block = match read() {
            Some(Value::Object(o)) => norm_block(o.get(SETTINGS_KEY)).unwrap_or_else(|_| Block::empty()),
            _ => Block::empty(),
        };
        store.load()?;
        let index = rebuild_index(&block, &store);
        Ok(GameService {
            inner: Arc::new(Inner {
                available,
                store,
                read,
                write,
                scanner,
                programs,
                clock,
                state: Mutex::new(State {
                    block,
                    index,
                    switcher: GameSwitcher::default(),
                    profiles: Vec::new(),
                    active_profile: None,
                    detected: Vec::new(),
                    foreground: None,
                    shown: None,
                    fg_label: None,
                }),
                on_detected: Mutex::new(None),
                on_foreground: Mutex::new(None),
                refreshing: AtomicBool::new(false),
                stop: Arc::new((Mutex::new(false), Condvar::new())),
                thread: Mutex::new(None),
            }),
        })
    }

    pub fn available(&self) -> bool {
        self.inner.available
    }

    pub fn store(&self) -> &Arc<DetectableStore> {
        &self.inner.store
    }

    /// Tray tooltip callback: the shown game's name, or None.
    pub fn set_on_detected(&self, cb: Option<NameCallback>) {
        *lock(&self.inner.on_detected) = cb;
    }

    /// Per-game key statistics callback: the foreground game's name, or None.
    pub fn set_on_foreground(&self, cb: Option<NameCallback>) {
        *lock(&self.inner.on_foreground) = cb;
    }

    // ---- map + persistence ----
    fn save(&self, st: &State) -> Result<(), String> {
        let map: Map<String, Value> = st.block.map.iter().map(|(k, e)| (k.clone(), e.to_value())).collect();
        let mut m = Map::new();
        m.insert(SETTINGS_KEY.into(), json!({"autoSwitch": st.block.auto, "map": map}));
        (self.inner.write)(m).map_err(|e| if e.is_empty() { "settings not saved".to_string() } else { e })
    }

    fn rebuild(&self, st: &mut State) {
        st.index = rebuild_index(&st.block, &self.inner.store);
    }

    fn auto_of(st: &State) -> bool {
        match st.block.auto {
            Some(a) => a,
            None => st.block.map.iter().any(|(_, e)| e.profile.is_some()),
        }
    }

    /// Effective auto-switch flag (stored bool, else "any game is mapped").
    pub fn auto_switch(&self) -> bool {
        Self::auto_of(&lock(&self.inner.state))
    }

    fn mapping(st: &State) -> HashMap<String, String> {
        st.block.map.iter().filter_map(|(k, e)| e.profile.clone().map(|p| (k.clone(), p))).collect()
    }

    fn check_profile(st: &State, profile_id: &Value) -> Result<String, String> {
        let p = match profile_id {
            Value::String(s) if profile_ok(s) => s.clone(),
            _ => return Err("invalid profile id".into()),
        };
        if !st.profiles.is_empty() && !st.profiles.iter().any(|(id, _)| *id == p) {
            return Err(format!("unknown profile '{}'", p.replace('\n', "\\n")));
        }
        Ok(p)
    }

    pub fn set_profile(&self, game_id: &Value, profile_id: &Value) -> Result<Value, String> {
        let mut st = lock(&self.inner.state);
        let gid = match game_id {
            Value::String(s) if !s.is_empty() => s.clone(),
            _ => return Err("invalid game id".into()),
        };
        if profile_id.is_null() {
            st.block.map.retain(|(k, _)| *k != gid);
        } else {
            let prof = Self::check_profile(&st, profile_id)?;
            if let Some(e) = st.block.get_mut(&gid) {
                e.profile = Some(prof);
            } else {
                if st.block.map.len() >= MAX_MAPPED {
                    return Err("too many games".into());
                }
                let exes = st.index.exes_of(&gid);
                let name = st.index.name_of(&gid);
                match name {
                    Some(name) if !gid.starts_with(CUSTOM_PREFIX) && !exes.is_empty() => {
                        st.block.map.push((gid.clone(), Entry { name, exes, profile: Some(prof), custom: false }));
                    }
                    _ => return Err("unknown game".into()),
                }
            }
        }
        self.save(&st)?;
        self.rebuild(&mut st);
        Ok(json!({"ok": true, "autoSwitch": Self::auto_of(&st)}))
    }

    pub fn add_custom(&self, exe_path: &Value, name: &Value) -> Result<Value, String> {
        let mut st = lock(&self.inner.state);
        let suffix = match exe_path {
            Value::String(s) => exe_suffix(s, 2),
            _ => None,
        };
        let suffix = match suffix {
            Some(s) if s.ends_with(".exe") => s,
            _ => return Err("pick a program (.exe)".into()),
        };
        let gid = format!("{CUSTOM_PREFIX}{suffix}");
        let label = clean_name_v(Some(name)).unwrap_or_else(|| suffix.rsplit('/').next().unwrap_or(&suffix).to_string());
        if let Some(e) = st.block.get_mut(&gid) {
            e.name = label.clone();
        } else {
            if st.block.map.len() >= MAX_MAPPED {
                return Err("too many games".into());
            }
            st.block.map.push((
                gid.clone(),
                Entry { name: label.clone(), exes: vec![suffix.clone()], profile: None, custom: true },
            ));
        }
        self.save(&st)?;
        self.rebuild(&mut st);
        Ok(json!({"ok": true, "id": gid, "name": label}))
    }

    pub fn set_auto(&self, on: bool) -> Result<Value, String> {
        let mut st = lock(&self.inner.state);
        st.block.auto = Some(on);
        self.save(&st)?;
        st.switcher.reset();
        Ok(json!({"ok": true, "autoSwitch": Self::auto_of(&st)}))
    }

    /// `games_sync` from app.jsx (games half): profile list, active profile, newest
    /// switch handled.
    pub fn sync(&self, state: &Value) -> Result<Value, String> {
        let o = match state {
            Value::Object(o) => o,
            _ => return Err("state must be an object".into()),
        };
        let mut profs: Vec<(String, String)> = Vec::new();
        match o.get("profiles") {
            Some(Value::Array(a)) => {
                for p in a.iter().take(MAX_PROFILES) {
                    if let Value::Object(po) = p {
                        if let Some(Value::String(id)) = po.get("id") {
                            if profile_ok(id) {
                                profs.push((id.clone(), clean_name_v(po.get("name")).unwrap_or_else(|| id.clone())));
                            }
                        }
                    }
                }
            }
            Some(Value::String(_)) => {}
            Some(Value::Object(o)) if !o.is_empty() => return Err("slice(None, 200, None)".into()),
            Some(Value::Number(n)) if truthy(&Value::Number(n.clone())) => {
                let t = if n.is_f64() { "float" } else { "int" };
                return Err(format!("'{t}' object is not subscriptable"));
            }
            Some(Value::Bool(true)) => return Err("'bool' object is not subscriptable".into()),
            _ => {}
        }
        let active = match o.get("activeProfile") {
            Some(Value::String(s)) if profile_ok(s) => Some(s.clone()),
            _ => None,
        };
        let seq = match o.get("handledSeq") {
            Some(Value::Number(n)) if n.is_i64() => n.as_i64().unwrap(),
            Some(Value::Number(n)) if n.is_u64() => i64::MAX,
            _ => -1,
        };
        let mut st = lock(&self.inner.state);
        if !profs.is_empty() {
            st.profiles = profs;
        }
        if let Some(a) = active {
            st.active_profile = Some(a.clone());
            st.switcher.note_active(Some(&a), seq);
        }
        Ok(json!({"ok": true}))
    }

    fn active_profile(&self, st: &State) -> Option<String> {
        if let Some(a) = &st.active_profile {
            return Some(a.clone());
        }
        match (self.inner.read)() {
            Some(Value::Object(o)) => match o.get("activeProfile") {
                Some(Value::String(s)) if profile_ok(s) => Some(s.clone()),
                _ => None,
            },
            _ => None,
        }
    }

    // ---- detection ----

    /// One poll: scan, decide, notify. Returns the switch or None.
    pub fn tick(&self) -> Option<Switch> {
        if !self.inner.available {
            return None;
        }
        let index = lock(&self.inner.state).index.clone();
        let (running, fg) = (self.inner.scanner)(&index);
        let (sw, changed, label, fg_changed, fg_label) = {
            let mut st = lock(&self.inner.state);
            st.detected = running.iter().cloned().collect();
            st.foreground = fg.filter(|f| running.contains(f));
            let names: HashMap<String, Option<String>> =
                running.iter().map(|g| (g.clone(), st.index.name_of(g))).collect();
            let now = (self.inner.clock)();
            let mapping = Self::mapping(&st);
            let auto = Self::auto_of(&st);
            let active = self.active_profile(&st);
            let foreground = st.foreground.clone();
            let sw = st.switcher.step(now, &running, foreground.as_deref(), &mapping, auto, active.as_deref(), &names);
            let shown = if foreground.is_some() {
                foreground.clone()
            } else if st.shown.as_ref().is_some_and(|s| running.contains(s)) {
                st.shown.clone()
            } else {
                running
                    .iter()
                    .min_by(|a, b| {
                        let ka = (names.get(*a).cloned().flatten().unwrap_or_default(), (*a).clone());
                        let kb = (names.get(*b).cloned().flatten().unwrap_or_default(), (*b).clone());
                        ka.cmp(&kb)
                    })
                    .cloned()
            };
            let changed = shown != st.shown;
            st.shown = shown.clone();
            let label = shown.as_ref().and_then(|s| st.index.name_of(s));
            let fg_label = foreground.as_ref().map(|f| st.index.name_of(f).unwrap_or_else(|| f.clone()));
            let fg_changed = fg_label != st.fg_label;
            st.fg_label = fg_label.clone();
            (sw, changed, label, fg_changed, fg_label)
        };
        if let Some(s) = &sw {
            // No game name here: logs would become a play history.
            eprintln!("[aether-games] game profile switch: -> {} ({})", s.profile_id, s.reason);
        }
        if changed {
            if let Some(cb) = lock(&self.inner.on_detected).clone() {
                cb(label.as_deref());
            }
        }
        if fg_changed {
            if let Some(cb) = lock(&self.inner.on_foreground).clone() {
                cb(fg_label.as_deref());
            }
        }
        sw
    }

    pub fn running(&self) -> Vec<Program> {
        if !self.inner.available {
            return Vec::new();
        }
        let index = lock(&self.inner.state).index.clone();
        (self.inner.programs)(&index)
    }

    pub fn refresh_detectable_raw(&self) -> Value {
        let r = self.inner.store.refresh();
        if r.get("ok") == Some(&Value::Bool(true)) {
            let mut st = lock(&self.inner.state);
            self.rebuild(&mut st);
        }
        r
    }

    fn maybe_refresh(&self) {
        if self.inner.refreshing.load(Ordering::SeqCst) || !self.inner.store.should_refresh() {
            return;
        }
        if self.inner.refreshing.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        let spawned = std::thread::Builder::new().name("aether-games-list".into()).spawn(move || {
            me.refresh_detectable_raw();
            me.inner.refreshing.store(false, Ordering::SeqCst);
        });
        if spawned.is_err() {
            self.inner.refreshing.store(false, Ordering::SeqCst);
        }
    }

    pub fn status(&self) -> Value {
        let st = lock(&self.inner.state);
        let m = &st.block;
        let sw = &st.switcher;
        let detected: Vec<Value> = st
            .detected
            .iter()
            .map(|g| {
                let prof = m.get(g).and_then(|e| e.profile.clone());
                json!({"id": g, "name": st.index.name_of(g).unwrap_or_else(|| g.clone()),
                       "mapped": prof.is_some(), "profileId": prof})
            })
            .collect();
        let mut games: Vec<(String, Value)> = m
            .map
            .iter()
            .map(|(id, e)| (e.name.to_lowercase(), json!({"id": id, "name": e.name, "profileId": e.profile, "custom": e.custom})))
            .collect();
        games.sort_by(|a, b| a.0.cmp(&b.0));
        let games: Vec<Value> = games.into_iter().map(|(_, v)| v).collect();
        let active = match (&sw.current, sw.session) {
            (Some(c), true) => json!({"id": c, "name": st.index.name_of(c).unwrap_or_else(|| c.clone()),
                                      "profileId": sw.current_profile}),
            _ => Value::Null,
        };
        json!({
            "ok": true, "available": self.inner.available, "autoSwitch": Self::auto_of(&st),
            "detected": detected, "foreground": st.foreground, "active": active, "games": games,
            "switch": sw.last.as_ref().map(Switch::to_value), "detectable": self.inner.store.info(),
        })
    }

    // ---- thread ----

    /// Start polling (Windows only). Returns whether a thread runs.
    pub fn start(&self) -> bool {
        if !self.inner.available {
            return false;
        }
        let mut t = lock(&self.inner.thread);
        if t.as_ref().is_some_and(|h| !h.is_finished()) {
            return true;
        }
        *lock(&self.inner.stop.0) = false;
        let me = self.clone();
        match std::thread::Builder::new().name("aether-games".into()).spawn(move || me.poll_loop()) {
            Ok(h) => {
                *t = Some(h);
                true
            }
            Err(_) => false,
        }
    }

    pub fn stop(&self) {
        {
            let (m, cv) = &*self.inner.stop;
            *lock(m) = true;
            cv.notify_all();
        }
        let h = lock(&self.inner.thread).take();
        if let Some(h) = h {
            if h.thread().id() != std::thread::current().id() {
                let _ = h.join();
            }
        }
    }

    fn poll_loop(&self) {
        loop {
            self.maybe_refresh();
            self.tick();
            let (m, cv) = &*self.inner.stop;
            let g = lock(m);
            let (g, _) = cv
                .wait_timeout_while(g, Duration::from_secs_f64(POLL_S), |s| !*s)
                .unwrap_or_else(|e| e.into_inner());
            if *g {
                return;
            }
        }
    }

    // ---- bridge methods (app_web.py shapes; errors become {"ok": false, "error"}) ----

    pub fn games_status(&self) -> Value {
        self.status()
    }

    pub fn list_running_games(&self) -> Value {
        let rows: Vec<Value> = self.running().iter().map(Program::to_value).collect();
        json!({"ok": true, "programs": rows})
    }

    pub fn set_game_profile(&self, game_id: &Value, profile_id: &Value) -> Value {
        self.set_profile(game_id, profile_id).unwrap_or_else(fail)
    }

    pub fn add_custom_game(&self, exe_path: &Value, name: &Value) -> Value {
        self.add_custom(exe_path, name).unwrap_or_else(fail)
    }

    pub fn refresh_detectable(&self) -> Value {
        self.refresh_detectable_raw()
    }

    pub fn set_games_auto_switch(&self, on: &Value) -> Value {
        self.set_auto(truthy(on)).unwrap_or_else(fail)
    }

    /// The games half of `games_sync`. The bridge must also feed the same state to the
    /// overlays (`_ov_follow`, the overlay profile switch) BEFORE calling this.
    pub fn games_sync(&self, state: &Value) -> Value {
        self.sync(state).unwrap_or_else(fail)
    }
}
