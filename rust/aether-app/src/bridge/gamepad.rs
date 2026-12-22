//! Virtual gamepad (Windows ViGEmBus via `aether-host`; app_web.py
//! `set_gamepad_capture` / `set_gamepad_map` / `gamepad_status` /
//! `install_vigembus`).
//!
//! The service's own reader hooks are no-ops on purpose: the bridge claims the
//! shared live reader (owner "gamepad") itself, around the service call, with
//! the session lock it already holds. A hook that re-entered the bridge would
//! have to take `sess()` while the caller holds it (self-deadlock).

use super::*;
use aether_host::gamepad::{GamepadHooks, GamepadService, PadBackend};
use aether_host::Platform;

pub(crate) const METHODS: &[&str] =
    &["gamepad_status", "set_gamepad_capture", "set_gamepad_map", "install_vigembus"];

/// The reader owner name in `Session::users`.
const OWNER: &str = "gamepad";

/// The gamepad service plus the key map its capture loop names keys with.
pub(crate) struct PadHost {
    pub(crate) svc: GamepadService,
    km: Arc<RwLock<Option<Arc<KeyMap>>>>,
}

impl PadHost {
    /// The real service (ViGEmBus on Windows); unit tests get an inert
    /// backend so nothing in `cargo test` can touch the driver.
    pub(crate) fn new(depth: Arc<RwLock<Option<DepthFn>>>) -> Self {
        #[cfg(not(test))]
        let backend: Option<Arc<dyn PadBackend>> = {
            #[cfg(windows)]
            {
                Some(Arc::new(aether_host::gamepad::VigemBackend))
            }
            #[cfg(not(windows))]
            {
                None
            }
        };
        #[cfg(test)]
        let backend: Option<Arc<dyn PadBackend>> = Some(Arc::new(InertBackend));
        Self::with_backend(Platform::current(), backend, depth)
    }

    pub(crate) fn with_backend(platform: Platform, backend: Option<Arc<dyn PadBackend>>,
                               depth: Arc<RwLock<Option<DepthFn>>>) -> Self {
        let km: Arc<RwLock<Option<Arc<KeyMap>>>> = Arc::new(RwLock::new(None));
        let km2 = km.clone();
        let hooks = GamepadHooks {
            acquire_reader: Box::new(|| Ok(())),
            release_reader: Box::new(|| {}),
            depths: Arc::new(move || {
                depth.read().unwrap_or_else(|e| e.into_inner()).as_ref().map(|f| f()).unwrap_or_default()
            }),
            code_of: Arc::new(move |i| {
                km2.read().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|k| k.code_of(i)).map(str::to_string)
            }),
        };
        Self { svc: GamepadService::with_backend(platform, backend, hooks), km }
    }

    fn capturing(&self) -> bool {
        self.svc.status()["capturing"] == true
    }
}

/// Test default: never plugs anything in and reports no driver.
#[cfg(test)]
struct InertBackend;
#[cfg(test)]
impl PadBackend for InertBackend {
    fn create(&self) -> Result<Box<dyn aether_host::gamepad::Pad>, String> {
        Err("no virtual pad in tests".into())
    }
    fn probe(&self) -> bool {
        false
    }
}

impl Bridge {
    pub(crate) fn call_gamepad(&self, method: &str, a: &[Value]) -> Option<Value> {
        Some(match method {
            "gamepad_status" => self.pad.svc.status(),
            "set_gamepad_capture" => self.set_gamepad_capture(boolean(a, 0, false)),
            "set_gamepad_map" => self.set_gamepad_map(arg(a, 0)),
            "install_vigembus" => self.pad.svc.install_vigembus(),
            _ => return None,
        })
    }

    /// `set_gamepad_capture(on)`.
    pub(crate) fn set_gamepad_capture(&self, on: bool) -> Value {
        let mut s = self.sess();
        self.set_gamepad_capture_locked(&mut s, on)
    }

    /// The same with the session already held (connect / link-loss paths).
    pub(crate) fn set_gamepad_capture_locked(&self, s: &mut Session, on: bool) -> Value {
        if !on {
            let r = self.pad.svc.set_capture(false);
            // Release our claim on the shared reader; it stops only if the
            // analog tab / reactive effects don't still need it.
            self.release_reader(s, OWNER);
            return r;
        }
        // Refuse BEFORE any pad exists when there is nothing to read: Python
        // reaches the same refusal from `make_live_reader` (not connected /
        // `travel_stream` unsupported), after a pad it then closes again.
        let refuse = match (s.drv.clone(), s.km.clone().or_else(|| self.km())) {
            (Some(d), Some(_)) if d.supports("travel_stream") => None,
            (Some(d), Some(_)) if !d.supports("travel_stream") => {
                Some(dfail(&aether_device::driver::DriverError::Unsupported("travel_stream")))
            }
            _ => Some(fail("not connected")),
        };
        if let Some(mut r) = refuse {
            self.release_reader(s, OWNER);
            r["needs_vigembus"] = json!(false);
            return r;
        }
        // The pad opens FIRST (the thing most likely to fail); the reader is
        // claimed only once it is up, and a failure leaves no claim behind.
        *self.pad.km.write().unwrap_or_else(|e| e.into_inner()) = s.km.clone().or_else(|| self.km());
        let r = self.pad.svc.set_capture(true);
        if r["ok"] == true {
            self.acquire_reader(s, OWNER);
        } else {
            self.release_reader(s, OWNER);
        }
        r
    }

    /// `set_gamepad_map(mappings)`: applies live by re-opening the pad.
    pub(crate) fn set_gamepad_map(&self, mappings: &Value) -> Value {
        let mut s = self.sess();
        let r = self.pad.svc.set_map(mappings);
        // The service re-opens the pad itself; if that left capture off (the
        // re-open failed, or the loop had already died), give the reader back
        // like Python's `set_gamepad_capture(False)` does.
        if s.users.contains(OWNER) && !self.pad.capturing() {
            self.release_reader(&mut s, OWNER);
        }
        r
    }

    /// `_on_link_lost`: remember that capture was on, then stop it.
    pub(crate) fn gamepad_link_lost(&self, s: &mut Session) {
        if self.pad.capturing() {
            s.resume_gamepad = true;
        }
        self.set_gamepad_capture_locked(s, false);
    }

    /// `_resume_session`: re-enable capture if the lost link had it on.
    pub(crate) fn gamepad_resume(&self, s: &mut Session) {
        if !s.resume_gamepad {
            return;
        }
        s.resume_gamepad = false;
        let r = self.set_gamepad_capture_locked(s, true);
        if r["ok"] != true {
            eprintln!("aether-he: gamepad capture not resumed: {}", r["error"]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testkit::*;
    use super::*;
    use aether_host::gamepad::{Pad, PadFrame};
    use std::time::{Duration, Instant};

    #[derive(Default)]
    struct Log {
        frames: Vec<PadFrame>,
        created: usize,
        dropped: usize,
        probes: usize,
    }

    struct Fake {
        log: Arc<Mutex<Log>>,
        fail: Arc<Mutex<Option<String>>>,
    }
    struct FakePad(Arc<Mutex<Log>>);
    impl Pad for FakePad {
        fn update(&mut self, f: &PadFrame) -> Result<(), String> {
            self.0.lock().unwrap().frames.push(*f);
            Ok(())
        }
    }
    impl Drop for FakePad {
        fn drop(&mut self) {
            self.0.lock().unwrap().dropped += 1;
        }
    }
    impl PadBackend for Fake {
        fn create(&self) -> Result<Box<dyn Pad>, String> {
            if let Some(e) = self.fail.lock().unwrap().clone() {
                return Err(e);
            }
            self.log.lock().unwrap().created += 1;
            Ok(Box::new(FakePad(self.log.clone())))
        }
        fn probe(&self) -> bool {
            self.log.lock().unwrap().probes += 1;
            true
        }
    }
    struct Rig {
        b: Bridge,
        log: Arc<Mutex<Log>>,
        fail: Arc<Mutex<Option<String>>>,
    }

    fn rig(name: &str) -> Rig {
        let mut b = bridge_with(name, MockHardware::alive());
        let log = Arc::new(Mutex::new(Log::default()));
        let fail = Arc::new(Mutex::new(None));
        let backend: Arc<dyn PadBackend> = Arc::new(Fake { log: log.clone(), fail: fail.clone() });
        b.pad = PadHost::with_backend(Platform::Windows, Some(backend), b.depth.clone());
        Rig { b, log, fail }
    }

    fn until(what: &str, f: impl Fn() -> bool) {
        let t0 = Instant::now();
        while !f() {
            assert!(t0.elapsed() < Duration::from_secs(5), "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Run `f` on a thread and fail instead of hanging if it never returns.
    fn within<T: Send + 'static>(secs: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(Duration::from_secs(secs)).expect("bridge call hung (deadlock?)")
    }

    #[test]
    fn methods_are_listed_and_dispatched() {
        for m in ["gamepad_status", "set_gamepad_capture", "set_gamepad_map", "install_vigembus"] {
            assert!(METHODS.contains(&m));
        }
        assert!(!METHODS.contains(&"gamepad_mode"), "gamepad_mode stays in keys.rs");
        let b = bridge_with("gp-unknown", MockHardware::alive());
        assert!(b.call_gamepad("nope", &[]).is_none());
    }

    #[test]
    fn toggling_capture_never_deadlocks_and_claims_the_reader() {
        let r = rig("gp-toggle");
        let b = Arc::new(r.b);
        assert_eq!(b.call("connect", &[])["ok"], true);
        let b2 = b.clone();
        let results = within(10, move || {
            let mut out = Vec::new();
            for _ in 0..3 {
                out.push(b2.call("set_gamepad_capture", &[json!(true)]));
                out.push(b2.call("gamepad_status", &[]));
                out.push(b2.call("set_gamepad_capture", &[json!(false)]));
                out.push(b2.call("gamepad_status", &[]));
            }
            out
        });
        assert!(results.chunks(4).all(|c| c[0] == json!({"ok": true}) && c[1]["capturing"] == true
            && c[2] == json!({"ok": true}) && c[3]["capturing"] == false));
        let l = r.log.lock().unwrap();
        assert_eq!((l.created, l.dropped), (3, 3), "each enable plugs one pad, each disable unplugs it");
        drop(l);
        assert!(!b.sess().users.contains(OWNER));
        // while on: the shared reader runs for the owner "gamepad"
        b.call("set_gamepad_capture", &[json!(true)]);
        assert!(b.sess().users.contains(OWNER) && b.sess().reader.is_some());
        // another owner keeps the reader when gamepad leaves
        b.call("open_analog_codes", &[json!(["W"])]);
        b.call("set_gamepad_capture", &[json!(false)]);
        assert!(b.sess().reader.is_some() && b.sess().users.contains("analog"));
    }

    #[test]
    fn offline_capture_is_refused_before_any_pad_is_created() {
        let r = rig("gp-offline");
        let out = r.b.call("set_gamepad_capture", &[json!(true)]);
        assert_eq!(out, json!({"ok": false, "error": "not connected", "needs_vigembus": false}));
        assert_eq!(r.log.lock().unwrap().created, 0, "no pad while disconnected");
        assert_eq!(r.b.call("gamepad_status", &[])["capturing"], false);
        assert!(!r.b.sess().users.contains(OWNER));
        // after a disconnect too
        r.b.call("connect", &[]);
        r.b.call("disconnect", &[]);
        assert_eq!(r.b.call("set_gamepad_capture", &[json!(true)])["error"], "not connected");
        assert_eq!(r.log.lock().unwrap().created, 0);
    }

    #[test]
    fn a_board_without_travel_stream_is_refused_before_any_pad_is_created() {
        for (slug, name) in [("aula-win68he-max", "gp-magnet"), ("aula-mini60he-max", "gp-sonix")] {
            let r = rig(name);
            assert_eq!(r.b.call("select_board", &[json!(slug)])["ok"], true, "{slug}");
            assert_eq!(r.b.call("connect", &[])["ok"], true, "{slug}");
            assert!(!r.b.sess().drv.clone().unwrap().supports("travel_stream"), "{slug}");
            let out = r.b.call("set_gamepad_capture", &[json!(true)]);
            assert_eq!((out["ok"].clone(), out["unsupported"].clone(), out["feature"].clone(), out["needs_vigembus"].clone()),
                       (json!(false), json!(true), json!("travel_stream"), json!(false)), "{slug}: {out}");
            assert_eq!(r.log.lock().unwrap().created, 0, "{slug}: no pad");
            assert!(!r.b.sess().users.contains(OWNER), "{slug}");
            assert_eq!(r.b.call("gamepad_status", &[])["capturing"], false, "{slug}");
        }
    }

    #[test]
    fn key_depth_reaches_the_pad_by_design_code() {
        let r = rig("gp-depth");
        let b = &r.b;
        b.call("connect", &[]);
        b.call("set_gamepad_capture", &[json!(true)]);
        let km = b.km().unwrap();
        let (w, a, sp) = (km.index_of_code["W"], km.index_of_code["A"], km.index_of_code["Space"]);
        *b.depth.write().unwrap() = Some(Arc::new(move || [(w, 1.775), (a, 3.4), (sp, 1.2)].into_iter().collect()));
        until("frame", || r.log.lock().unwrap().frames.last().is_some_and(|f| f.thumb_lx == -32767));
        let f = *r.log.lock().unwrap().frames.last().unwrap();
        assert_eq!((f.right_trigger, f.buttons), (127, 0x1000));
        b.call("set_gamepad_capture", &[json!(false)]);
        assert_eq!(*r.log.lock().unwrap().frames.last().unwrap(), PadFrame::default());
    }

    #[test]
    fn a_failed_enable_leaves_no_claim_and_hints_the_driver() {
        let r = rig("gp-fail");
        *r.fail.lock().unwrap() = Some("driver NotFound".into());
        r.b.call("connect", &[]);
        let out = within(10, {
            let b = Arc::new(r.b);
            move || {
                let res = b.call("set_gamepad_capture", &[json!(true)]);
                let owned = b.sess().users.contains(OWNER);
                (res, owned)
            }
        });
        assert_eq!(out.0["ok"], false);
        assert_eq!(out.0["needs_vigembus"], true);
        assert!(out.0["error"].as_str().unwrap().contains("ViGEmBus"));
        assert!(!out.1, "no reader claim after a failed enable");
        assert_eq!(r.log.lock().unwrap().created, 0);
    }

    #[test]
    fn link_loss_resumes_capture_on_reconnect_and_disconnect_forgets_it() {
        let r = rig("gp-resume");
        let b = &r.b;
        b.call("connect", &[]);
        b.call("set_gamepad_capture", &[json!(true)]);
        {
            let mut s = b.sess();
            b.link_lost(&mut s, "test");
            assert!(s.resume_gamepad, "capture was on");
        }
        assert_eq!(b.call("gamepad_status", &[])["capturing"], false);
        assert_eq!(b.call("connect", &[])["ok"], true);
        assert!(!b.sess().resume_gamepad);
        assert_eq!(b.call("gamepad_status", &[])["capturing"], true, "capture came back");
        assert!(b.sess().users.contains(OWNER) && b.sess().reader.is_some());
        // a manual disconnect restores nothing
        b.call("disconnect", &[]);
        assert_eq!(b.call("gamepad_status", &[])["capturing"], false);
        assert!(!b.sess().resume_gamepad);
        b.call("connect", &[]);
        assert_eq!(b.call("gamepad_status", &[])["capturing"], false);
        // a link lost while capture was OFF resumes nothing
        {
            let mut s = b.sess();
            b.link_lost(&mut s, "test");
            assert!(!s.resume_gamepad);
        }
    }

    #[test]
    fn select_board_stops_capture() {
        let r = rig("gp-select");
        r.b.call("connect", &[]);
        r.b.call("set_gamepad_capture", &[json!(true)]);
        assert_eq!(r.b.call("select_board", &[json!("aula-mini60he-pro")])["ok"], true);
        assert_eq!(r.b.call("gamepad_status", &[])["capturing"], false);
        assert!(r.b.sess().users.is_empty());
        assert_eq!(r.log.lock().unwrap().dropped, 1);
    }

    #[test]
    fn set_gamepad_map_validates_and_applies_live() {
        let r = rig("gp-map");
        let b = &r.b;
        assert_eq!(b.call("set_gamepad_map", &[json!([{"key": "A", "axis": "NOPE"}])]),
                   json!({"ok": false, "error": "unknown gamepad control(s): NOPE"}));
        assert_eq!(b.call("set_gamepad_map", &[json!([{"key": "A", "axis": "LX", "direction": "x"}])])["error"],
                   "invalid literal for int() with base 10: 'x'");
        assert_eq!(b.call("set_gamepad_map", &[json!([{"key": "A", "axis": "LX"}, {"key": "", "axis": "LY"}])]),
                   json!({"ok": true, "count": 1}));
        b.call("connect", &[]);
        b.call("set_gamepad_capture", &[json!(true)]);
        let live = within(10, {
            let b = Arc::new(r.b);
            let log = r.log.clone();
            move || {
                let res = b.call("set_gamepad_map", &[json!([{"key": "A", "axis": "BTN_X", "threshold_mm": 1.0}])]);
                (res, log.lock().unwrap().created, b.sess().users.contains(OWNER))
            }
        });
        assert_eq!(live.0, json!({"ok": true}));
        assert_eq!(live.1, 2, "the pad was re-created for the new capabilities");
        assert!(live.2, "capture (and its reader claim) carried on");
    }

    #[test]
    fn a_map_change_that_cannot_reopen_gives_the_reader_back() {
        let r = rig("gp-map-fail");
        r.b.call("connect", &[]);
        r.b.call("set_gamepad_capture", &[json!(true)]);
        *r.fail.lock().unwrap() = Some("ViGEmBus vanished".into());
        let res = r.b.call("set_gamepad_map", &[json!([{"key": "A", "axis": "LX"}])]);
        assert_eq!(res["ok"], false);
        assert!(!r.b.sess().users.contains(OWNER));
        assert_eq!(r.b.call("gamepad_status", &[])["capturing"], false);
    }

    #[test]
    fn platform_info_and_status_never_plug_a_pad_in() {
        let r = rig("gp-platform");
        let info = r.b.call("platform_info", &[]);
        assert_eq!(info["ok"], true);
        for k in ["platform", "gamepad_platform", "gamepad_supported", "gamepad_installable", "gamepad_reason"] {
            assert!(info.get(k).is_some(), "{k}");
        }
        assert_eq!(r.log.lock().unwrap().probes, 0, "platform_info never probes the driver");
        let st = r.b.call("gamepad_status", &[]);
        assert_eq!(st["backend"], "vgamepad");
        assert_eq!(st["vigembus"], true);
        assert_eq!(r.log.lock().unwrap().created, 0);
        assert_eq!(r.b.call("install_vigembus", &[]),
                   json!({"ok": false, "error": "ViGEmBus_Setup.exe not bundled with this build"}));
    }
}
