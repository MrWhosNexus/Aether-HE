//! Game detection and profile auto-switch (`games.py` via `aether-games`) and
//! Windows autostart (app_web.py "games" / `get_autostart` / `set_autostart`).
//!
//! The service is built by [`Bridge::start_games`] (Python builds it in `Api.__init__`
//! and starts it from main()); until then, and wherever it cannot be built, the off
//! shapes answer. Its settings access goes through the bridge's own `Settings` (one
//! lock): the read/write closures hold a `Weak<Bridge>`, and only the `games` key is
//! ever written. Nothing here holds the session lock while calling the service, and
//! the service's callbacks (`tel.set_game`, the tray tooltip) never take it.

use super::*;
use aether_games::autostart::Autostart;
#[cfg(any(test, not(windows)))]
use aether_games::autostart::RunKeyStore;
use aether_games::service::{games_off, games_status_off, GameService, NameCallback, ReadFn, ServiceOptions,
                            WriteFn};
use std::sync::Weak;

pub(crate) const METHODS: &[&str] = &[
    "games_status", "list_running_games", "set_game_profile", "add_custom_game", "refresh_detectable",
    "set_games_auto_switch", "games_sync", "get_autostart", "set_autostart",
];

/// The Bridge's game-detection state: the service (once built) and the Run-key
/// handler (the real one unless a test injected another).
#[derive(Default)]
pub(crate) struct GamesState {
    service: Mutex<Option<GameService>>,
    autostart: Mutex<Option<Arc<Autostart>>>,
}

/// Off Windows there is no Run key: `Autostart` answers "unsupported" before touching it.
#[cfg(any(test, not(windows)))]
struct NoRunKey;
#[cfg(any(test, not(windows)))]
impl RunKeyStore for NoRunKey {
    fn get(&self, _name: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn set(&self, _name: &str, _value: &str) -> Result<(), String> {
        Err("not supported on this platform".into())
    }
    fn delete(&self, _name: &str) -> Result<(), String> {
        Ok(())
    }
}

/// An in-memory Run key (tests: nothing reaches the registry).
#[cfg(test)]
#[derive(Default)]
pub(crate) struct MemRunKey(pub(crate) Mutex<BTreeMap<String, String>>);
#[cfg(test)]
impl RunKeyStore for MemRunKey {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        Ok(lock(&self.0).get(name).cloned())
    }
    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        lock(&self.0).insert(name.to_string(), value.to_string());
        Ok(())
    }
    fn delete(&self, name: &str) -> Result<(), String> {
        lock(&self.0).remove(name);
        Ok(())
    }
}

/// The app's autostart handler: HKCU Run on Windows, unsupported elsewhere.
/// Under `cfg(test)` an in-memory Run key, so no test can write the registry.
pub(crate) fn system_autostart() -> Arc<Autostart> {
    #[cfg(test)]
    {
        Arc::new(Autostart::new(Arc::new(MemRunKey::default()), "win32", "\"aether-test.exe\" --autostart"))
    }
    #[cfg(all(windows, not(test)))]
    {
        let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
        Arc::new(Autostart::system(&exe))
    }
    #[cfg(all(not(windows), not(test)))]
    {
        let platform = if cfg!(target_os = "macos") { "darwin" } else { "linux" };
        Arc::new(Autostart::new(Arc::new(NoRunKey), platform, ""))
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Bridge {
    /// Build the service (idempotent). `opts` lets tests inject the store, scanner,
    /// process source and clock; production passes the defaults.
    pub(crate) fn install_games(self: &Arc<Self>, opts: ServiceOptions) -> Option<GameService> {
        let mut slot = lock(&self.games.service);
        if let Some(g) = slot.as_ref() {
            return Some(g.clone());
        }
        let (r, w) = (Arc::downgrade(self), Arc::downgrade(self));
        let read: ReadFn = Arc::new(move || Weak::upgrade(&r)?.load_settings_value());
        let write: WriteFn = Arc::new(move |patch| match Weak::upgrade(&w) {
            Some(b) => b.save_patch(patch),
            None => Err("settings unavailable".into()),
        });
        match GameService::new(&self.udd, read, write, opts) {
            Ok(g) => {
                *slot = Some(g.clone());
                Some(g)
            }
            Err(e) => {
                eprintln!("[aether] game detection unavailable: {e}");
                None
            }
        }
    }

    /// Python builds the service in `Api.__init__`, before the webview exists: call this
    /// before the page can send its first `games_sync` / `games_status`. Idempotent.
    pub fn init_games(self: &Arc<Self>) -> bool {
        self.install_games(ServiceOptions::default()).is_some()
    }

    /// `_start_games`: build the service if needed and start polling (Windows only).
    /// `on_detected(name|None)` feeds the tray tooltip; the foreground game feeds the
    /// per-game key statistics. Returns whether a poll thread runs.
    pub fn start_games(self: &Arc<Self>, on_detected: Option<NameCallback>) -> bool {
        let Some(g) = self.install_games(ServiceOptions::default()) else { return false };
        self.start_service(&g, on_detected)
    }

    pub(crate) fn start_service(self: &Arc<Self>, g: &GameService, on_detected: Option<NameCallback>) -> bool {
        g.set_on_detected(on_detected);
        let me = Arc::downgrade(self);
        g.set_on_foreground(Some(Arc::new(move |name| {
            if let Some(b) = me.upgrade() {
                b.stats_game(name);
            }
        })));
        g.start()
    }

    /// `_stats_game`: the foreground game for the per-game key statistics.
    fn stats_game(&self, name: Option<&str>) {
        if let Some(t) = &self.tel {
            t.set_game(name);
        }
    }

    /// `_stop_games`.
    pub fn stop_games(&self) {
        let g = lock(&self.games.service).clone();
        if let Some(g) = g {
            g.stop();
        }
        self.stats_game(None);
    }

    pub(crate) fn game_service(&self) -> Option<GameService> {
        lock(&self.games.service).clone()
    }

    fn autostart(&self) -> Arc<Autostart> {
        let mut slot = lock(&self.games.autostart);
        slot.get_or_insert_with(|| self.hw.autostart()).clone()
    }

    pub(crate) fn call_games(&self, method: &str, a: &[Value]) -> Option<Value> {
        // The service is cloned out of its slot: no bridge lock is held across a call
        // (refresh_detectable blocks on the network).
        Some(match method {
            "games_status" => self.game_service().map_or_else(games_status_off, |g| g.games_status()),
            "list_running_games" => self.game_service().map_or_else(games_off, |g| g.list_running_games()),
            "set_game_profile" => {
                self.game_service().map_or_else(games_off, |g| g.set_game_profile(arg(a, 0), arg(a, 1)))
            }
            "add_custom_game" => {
                self.game_service().map_or_else(games_off, |g| g.add_custom_game(arg(a, 0), arg(a, 1)))
            }
            "refresh_detectable" => self.game_service().map_or_else(games_off, |g| g.refresh_detectable()),
            "set_games_auto_switch" => {
                self.game_service().map_or_else(games_off, |g| g.set_games_auto_switch(arg(a, 0)))
            }
            "games_sync" => {
                // Overlays are per profile; Python runs this first and it never fails.
                self.ov_follow(arg(a, 0));
                // Python: `_games` is None -> `{"ok": True}` (never the "unavailable" error).
                self.game_service().map_or_else(ok, |g| g.games_sync(arg(a, 0)))
            }
            "get_autostart" => self.autostart().get_autostart(),
            "set_autostart" => self.autostart().set_autostart(arg(a, 0)),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::testkit::*;
    use super::*;
    use aether_games::detectable::{Clock, DetectableStore, Fetcher};
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    const LIST: &str = r#"[{"id":"101","name":"Test Game","executables":[{"os":"win32","name":"testgame.exe"}]}]"#;

    /// Fake Discord list: no network; counts the calls.
    fn fake_store(dir: &std::path::Path, calls: Arc<AtomicUsize>) -> Arc<DetectableStore> {
        let f: Fetcher = Arc::new(move |_url, _cap| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(LIST.as_bytes().to_vec())
        });
        let clock: Clock = Arc::new(|| 1_000_000.0);
        Arc::new(DetectableStore::new(dir.join("games"), Some(f), Some(clock)))
    }

    fn bridge(name: &str) -> (Arc<Bridge>, Arc<AtomicUsize>) {
        let b = Arc::new(bridge_with(name, MockHardware::alive()));
        (b, Arc::new(AtomicUsize::new(0)))
    }

    /// A service on "win32" (so it is available anywhere) whose scanner reports game 101
    /// as running and foreground; nothing touches real processes or the network.
    fn install(b: &Arc<Bridge>, calls: Arc<AtomicUsize>) -> GameService {
        let scanner: aether_games::service::Scanner = Arc::new(|_ix| {
            (BTreeSet::from(["101".to_string()]), Some("101".to_string()))
        });
        let programs: aether_games::service::Programs = Arc::new(|_ix| {
            vec![aether_games::procs::Program { exe: "testgame.exe".into(), name: "Test Game".into(),
                                                game_id: Some("101".into()) }]
        });
        let opts = ServiceOptions {
            platform: Some("win32".into()),
            store: Some(fake_store(&b.udd, calls)),
            scanner: Some(scanner),
            programs: Some(programs),
            ..Default::default()
        };
        b.install_games(opts).expect("service")
    }

    #[test]
    fn off_shapes_before_the_service_exists() {
        let (b, _) = bridge("games-off");
        let s = b.call("games_status", &[]);
        assert_eq!(s["ok"], true);
        assert_eq!(s["available"], false);
        assert_eq!(s["games"], json!([]));
        for m in ["list_running_games", "set_game_profile", "add_custom_game", "refresh_detectable",
                  "set_games_auto_switch"] {
            assert_eq!(b.call(m, &[]), games_off(), "{m}");
        }
        assert_eq!(games_off()["error"], "game detection is unavailable");
    }

    #[test]
    fn init_games_builds_the_service_before_the_page_asks() {
        let (b, _) = bridge("games-init");
        assert!(b.game_service().is_none());
        assert!(b.init_games());
        assert!(b.game_service().is_some(), "built, not started: no poll thread yet");
        assert!(b.init_games(), "idempotent");
        assert_eq!(b.call("games_status", &[])["ok"], true);
        assert_eq!(b.call("games_sync", &[json!({})])["ok"], true);
    }

    #[test]
    fn every_games_method_is_dispatched() {
        let (b, _) = bridge("games-dispatch");
        for m in METHODS {
            assert!(b.call_games(m, &[]).is_some(), "{m}");
        }
        assert!(b.call_games("nope", &[]).is_none());
    }

    #[test]
    fn refresh_detectable_uses_the_injected_fetcher_and_feeds_the_matcher() {
        let (b, calls) = bridge("games-refresh");
        install(&b, calls.clone());
        let r = b.call("refresh_detectable", &[]);
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let progs = b.call("list_running_games", &[]);
        assert_eq!(progs["ok"], true);
        assert_eq!(progs["programs"][0]["exe"], "testgame.exe");
        assert_eq!(progs["programs"][0]["gameId"], "101");
    }

    #[test]
    fn profile_mapping_writes_only_the_games_key() {
        let (b, calls) = bridge("games-settings");
        std::fs::write(b.udd.join("settings.json"),
                       r#"{"autoUpdate": false, "profiles": [1], "future": 7}"#).unwrap();
        install(&b, calls);
        assert_eq!(b.call("refresh_detectable", &[])["ok"], true);
        let r = b.call("set_game_profile", &[json!("101"), json!("p1")]);
        assert_eq!(r["ok"], true, "{r}");
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(b.udd.join("settings.json")).unwrap()).unwrap();
        assert_eq!(saved["autoUpdate"], false);
        assert_eq!(saved["profiles"], json!([1]));
        assert_eq!(saved["future"], 7);
        assert_eq!(saved["games"]["map"]["101"]["profile"], "p1");
        // Unmapping (profile_id omitted = None) removes it again.
        let r = b.call("set_game_profile", &[json!("101")]);
        assert_eq!(r["ok"], true, "{r}");
        let s = b.call("games_status", &[]);
        assert_eq!(s["available"], true);
    }

    #[test]
    fn bad_arguments_answer_python_error_strings() {
        let (b, calls) = bridge("games-errors");
        install(&b, calls);
        assert_eq!(b.call("set_game_profile", &[json!(""), json!("p1")]),
                   json!({"ok": false, "error": "invalid game id"}));
        assert_eq!(b.call("set_game_profile", &[json!("101"), json!("bad id!")]),
                   json!({"ok": false, "error": "invalid profile id"}));
    }

    #[test]
    fn games_sync_never_fails_without_the_service_and_answers_with_it() {
        let (b, calls) = bridge("games-sync");
        // No service: the overlay follow still ran and the reply is the off shape.
        assert_eq!(b.call("games_sync", &[json!({"activeProfile": "p1"})]), json!({"ok": true}));
        install(&b, calls);
        let r = b.call("games_sync", &[json!({"activeProfile": "p1", "profiles": [{"id": "p1"}], "handledSeq": 0})]);
        assert_eq!(r["ok"], true, "{r}");
    }

    #[test]
    fn auto_switch_toggle_round_trips_through_status() {
        let (b, calls) = bridge("games-auto");
        install(&b, calls);
        assert_eq!(b.call("set_games_auto_switch", &[json!(true)])["ok"], true);
        assert_eq!(b.call("games_status", &[])["autoSwitch"], true);
        assert_eq!(b.call("set_games_auto_switch", &[json!(false)])["ok"], true);
        assert_eq!(b.call("games_status", &[])["autoSwitch"], false);
    }

    #[test]
    fn foreground_game_reaches_the_key_statistics_and_the_tooltip() {
        let (b, calls) = bridge("games-fg");
        // Seed the list so the scanner's game has a name.
        let g = install(&b, calls);
        b.call("refresh_detectable", &[]);
        let names: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = names.clone();
        let on_detected: NameCallback = Arc::new(move |n| sink.lock().unwrap().push(n.map(str::to_string)));
        assert!(b.start_service(&g, Some(on_detected)), "poll thread must start");
        let deadline = Instant::now() + Duration::from_secs(5);
        while b.tel.as_ref().and_then(|t| t.game()).is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(b.tel.as_ref().and_then(|t| t.game()).as_deref(), Some("Test Game"));
        assert_eq!(names.lock().unwrap().first(), Some(&Some("Test Game".to_string())));
        b.stop_games();
        assert_eq!(b.tel.as_ref().and_then(|t| t.game()), None, "stop clears the foreground game");
    }

    #[test]
    fn stop_without_a_service_still_clears_the_game() {
        let (b, _) = bridge("games-stop");
        b.stats_game(Some("X"));
        assert_eq!(b.tel.as_ref().and_then(|t| t.game()).as_deref(), Some("X"));
        b.stop_games();
        assert_eq!(b.tel.as_ref().and_then(|t| t.game()), None);
    }

    /// An in-memory Run key: the registry is never touched.
    struct FakeRun(Mutex<Option<String>>);
    impl RunKeyStore for FakeRun {
        fn get(&self, _n: &str) -> Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn set(&self, _n: &str, v: &str) -> Result<(), String> {
            *self.0.lock().unwrap() = Some(v.to_string());
            Ok(())
        }
        fn delete(&self, _n: &str) -> Result<(), String> {
            *self.0.lock().unwrap() = None;
            Ok(())
        }
    }

    #[test]
    fn autostart_goes_through_the_injected_run_key() {
        let (b, _) = bridge("games-autostart");
        let store = Arc::new(FakeRun(Mutex::new(None)));
        *lock(&b.games.autostart) = Some(Arc::new(Autostart::new(store.clone(), "win32", "\"x.exe\" --autostart")));
        assert_eq!(b.call("get_autostart", &[]), json!({"ok": true, "supported": true, "enabled": false}));
        assert_eq!(b.call("set_autostart", &[json!(true)]), json!({"ok": true, "enabled": true}));
        assert_eq!(store.0.lock().unwrap().as_deref(), Some("\"x.exe\" --autostart"));
        let r = b.call("get_autostart", &[]);
        assert_eq!(r["enabled"], true);
        assert_eq!(r["command"], "\"x.exe\" --autostart");
        assert_eq!(b.call("set_autostart", &[json!(false)]), json!({"ok": true, "enabled": false}));
        assert_eq!(store.0.lock().unwrap().as_deref(), None);
    }

    #[test]
    fn autostart_unsupported_platform_shapes() {
        let (b, _) = bridge("games-autostart-linux");
        *lock(&b.games.autostart) = Some(Arc::new(Autostart::new(Arc::new(NoRunKey), "linux", "")));
        assert_eq!(b.call("get_autostart", &[]), json!({"ok": true, "enabled": false, "supported": false}));
        assert_eq!(b.call("set_autostart", &[json!(true)]),
                   json!({"ok": false, "error": "autostart is Windows and macOS only"}));
    }
}
