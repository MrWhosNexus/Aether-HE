//! Connection, board selection, link liveness, the shared live reader and
//! calibration (app_web.py "connection", "link liveness", "shared-reader
//! lifecycle", "polling", "calibration").

use super::*;
use aether_device::session::BoardSpec;
use aether_device::{CalibrationReader, LiveReader, LightRange};
use aether_effects::overlays::LightSrc;
use aether_effects::KeyPos;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// A reply this recent proves the link (no probe).
const LINK_QUIET: Duration = Duration::from_secs(4);
/// Never probe more often than this.
const PROBE_MIN_INTERVAL: Duration = Duration::from_secs(4);
const PROBE_TIMEOUT: Duration = Duration::from_millis(500);
/// How long `status` waits for a busy session before trusting the handle.
const PROBE_LOCK_WAIT: Duration = Duration::from_millis(250);
/// The poll-rate write restarts the keyboard (measured: drops ~1.05 s after
/// the write, back ~0.35 s later).
const POLL_RESTART_TIMEOUT: Duration = Duration::from_secs(8);
const POLL_DROP_WAIT: Duration = Duration::from_secs(3);
const POLL_STEP: Duration = Duration::from_millis(100);
const POLL_CODES: [i64; 4] = [1, 2, 4, 8];

/// What `set_light` / `set_custom_colors` last asked for (the overlay
/// carrier reproduces it and gives it back to the firmware).
#[derive(Clone)]
pub enum LastLight {
    Light(aether_protocol::Light),
    Custom { colors: BTreeMap<i64, [i64; 3]>, brightness: i64, speed: i64 },
}

impl LastLight {
    pub fn carrier_src(&self) -> LightSrc {
        match self {
            LastLight::Light(l) => LightSrc::Light {
                fg: rgb8(l.fg),
                bg: rgb8(l.bg),
                brightness: l.brightness as f64,
                power_on: l.power_on,
                full_color: l.full_color != 0,
            },
            LastLight::Custom { colors, brightness, .. } => LightSrc::Custom {
                colors: colors.iter().map(|(&i, &c)| (i as usize, rgb8(c))).collect(),
                brightness: *brightness as f64,
            },
        }
    }
}

pub struct Session {
    pub board: Profile,
    pub km: Option<Arc<KeyMap>>,
    pub drv: Option<Arc<dyn Driver>>,
    pub iface: Option<i32>,
    pub serial: Option<String>,
    /// The attached keyboard reported one of this board's own USB product strings at connect (not just its ids).
    pub own_product: bool,
    pub reader: Option<LiveReader>,
    /// Who needs the shared live reader ("analog", "reactive", "telemetry", "gamepad").
    pub users: BTreeSet<&'static str>,
    pub calib: Option<CalibrationReader>,
    pub calibrating: bool,
    pub calib_aborted: Option<String>,
    pub fn_layer: Option<Vec<u8>>,
    pub remaps: BTreeMap<i64, i64>,
    pub deadband: BTreeMap<usize, (i64, i64)>,
    /// idx -> actuation mm (read-back and successful writes); the pressure effect reads it.
    pub act_mm: Arc<Mutex<BTreeMap<usize, f64>>>,
    /// idx -> (mode, rt press, rt release) from read-back / writes; cleared on connect.
    pub trig_mode: BTreeMap<usize, (i64, Option<f64>, Option<f64>)>,
    pub socd_last: Option<Vec<(i64, String, String)>>,
    pub pending_board: Option<Value>,
    pub last_probe: Option<Instant>,
    pub light_src: Option<LastLight>,
    pub carrier_on: bool,
    pub resume_gamepad: bool,
    /// The typing mode has the board's actuation (and lights) while it is on: `writing.restore` holds the user's.
    pub typing_on: bool,
    /// Per-key colours were painted while the typing mode was on: the board's saved paint (snapshot) is older.
    pub typing_paint_dirty: bool,
    /// Takes the original-state backup before the first write (None: board not guarded).
    pub backup: Option<Arc<crate::backups::OriginalGate>>,
}

impl Session {
    pub fn new(board: Profile) -> Self {
        Self {
            board,
            km: None,
            drv: None,
            iface: None,
            serial: None,
            own_product: false,
            reader: None,
            users: BTreeSet::new(),
            calib: None,
            calibrating: false,
            calib_aborted: None,
            fn_layer: None,
            remaps: BTreeMap::new(),
            deadband: BTreeMap::new(),
            act_mm: Arc::new(Mutex::new(BTreeMap::new())),
            trig_mode: BTreeMap::new(),
            socd_last: None,
            pending_board: None,
            last_probe: None,
            light_src: None,
            carrier_on: false,
            resume_gamepad: false,
            typing_on: false,
            typing_paint_dirty: false,
            backup: None,
        }
    }

    pub fn light_range(&self) -> LightRange {
        LightRange {
            brightness: (self.board.lighting_i64("brightnessMin", 0), self.board.lighting_i64("brightnessMax", 4)),
            speed: (self.board.lighting_i64("speedMin", 0), self.board.lighting_i64("speedMax", 4)),
        }
    }

    pub fn clamp(&self, key: &str, mm: f64) -> f64 {
        match self.board.range(key) {
            Some((lo, hi)) => mm.clamp(lo, hi),
            None => mm,
        }
    }

    pub fn note_actuation(&self, mm: impl IntoIterator<Item = (usize, f64)>) {
        let mut cur = self.act_mm.lock().unwrap();
        for (i, v) in mm {
            if v.is_finite() && v > 0.0 && v < 100.0 {
                cur.insert(i, v);
            }
        }
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round_ties_even() / 100.0
}

impl Bridge {
    /// (Re)bind per-board objects after the board changed: key map, effect
    /// engine, the side views. Called with the session locked.
    pub(crate) fn bind_board(&self, s: &mut Session) {
        s.km = std::fs::read_to_string(&s.board.keymap)
            .ok()
            .and_then(|t| KeyMap::from_json(&t).map_err(|e| eprintln!("aether-he: keymap: {e}")).ok())
            .map(Arc::new);
        *self.km_view.write().unwrap() = s.km.clone();
        *self.board_view.write().unwrap_or_else(|e| e.into_inner()) = s.board.clone();
        let engine = s.km.as_ref().map(|km| {
            let keys: Vec<KeyPos> = km
                .keys
                .iter()
                .map(|k| KeyPos { index: k.index, code: k.code.clone(), x: k.x, y: k.y })
                .collect();
            let link = self.link.clone();
            let io_dead = self.io_dead.clone();
            let send: aether_effects::SendFn = Box::new(move |frame| {
                // `_send_frame`: failures are swallowed (the engine keeps
                // running); an I/O failure is flagged for the next `status`.
                let d = link.read().unwrap().clone();
                if let Some(d) = d {
                    let colors: BTreeMap<i64, [i64; 3]> = frame
                        .iter()
                        .map(|(&i, c)| (i as i64, [c[0] as i64, c[1] as i64, c[2] as i64]))
                        .collect();
                    if let Err(DriverError::Io(_)) = d.stream_frame(&colors, false) {
                        io_dead.store(true, Ordering::SeqCst);
                    }
                }
                Ok(())
            });
            Engine::new(&keys, s.board.host_engine_max_fps(), send)
        });
        {
            let mut fx = self.fx_lock();
            if let Some(old) = fx.as_mut() {
                old.stop();
            }
            *fx = engine;
        }
        self.ov_attach(s);
    }

    fn board_spec(&self, s: &Session) -> BoardSpec {
        BoardSpec {
            name: s.board.name.clone(),
            vid: s.board.vid,
            pid: s.board.pid,
            usage_page: s.board.usage_page,
            product_strings: s.board.product_strings.clone(),
            sibling_strings: self.reg.sibling_strings(&s.board),
            fallback: self.reg.by_ids(s.board.vid, s.board.pid, None).is_some_and(|p| p.slug == s.board.slug),
            protocol: s.board.protocol.clone(),
            range: s.light_range(),
            experimental: experimental_flags(),
            mini60: mini60_profile(&s.board),
            lighting_only: s.board.cap("actuation") == "wip",
            keymap_json: std::fs::read_to_string(&s.board.keymap).ok(),
        }
    }

    fn set_driver(&self, s: &mut Session, d: Option<Arc<dyn Driver>>) {
        self.connected.store(d.is_some(), Ordering::SeqCst);
        self.io_dead.store(false, Ordering::SeqCst);
        *self.link.write().unwrap() = d.clone();
        s.drv = d;
        if s.drv.is_none() {
            s.iface = None;
            s.serial = None;
            s.own_product = false;
        }
    }

    pub(crate) fn need_drv(&self, s: &Session) -> Result<Arc<dyn Driver>, Value> {
        s.drv.clone().ok_or_else(|| fail("not connected"))
    }

    /// A failed driver op. An I/O error means the handle is gone: tear the
    /// session down so `status` says offline and the UI's watchdog reconnects.
    pub(crate) fn op_fail(&self, s: &mut Session, e: DriverError) -> Value {
        if matches!(e, DriverError::Io(_)) {
            self.link_lost(s, &format!("HID I/O failed: {e}"));
        }
        dfail(&e)
    }

    // ---- connect / disconnect / status ----

    pub(crate) fn connect(&self) -> Value {
        if self.restarting.load(Ordering::SeqCst) {
            return json!({"ok": false, "restarting": true, "error": "the keyboard is restarting"});
        }
        let mut s = self.sess();
        self.connect_locked(&mut s, true, false)
    }

    /// `_connect`. `verify`: prove the fresh handle answers before anything
    /// else (set_poll uses it while the board comes back).
    pub(crate) fn connect_locked(&self, s: &mut Session, resume: bool, verify: bool) -> Value {
        // Like Python (driver.connect() reuses an open handle), a redundant
        // connect still runs the rest: caches reset, Fn snapshot, resume,
        // stats reader, pending game profile.
        let held = s.drv.clone().zip(s.iface);
        let reused = held.is_some();
        let (drv, iface, serial) = match held {
            Some((drv, iface)) => (drv, iface, s.serial.clone()),
            None => match self.hw.open(&self.board_spec(s)) {
                Ok(x) => x,
                Err(e) => return fail(e),
            },
        };
        s.trig_mode.clear();
        s.socd_last = None;
        if verify && drv.probe_link(PROBE_TIMEOUT) == Some(false) {
            return fail("the keyboard is not answering yet");
        }
        // The first write of any kind, from any path, takes the original-state backup first.
        let drv = if reused { drv } else { self.backup_guard(s, drv, serial.as_deref()) };
        if !reused {
            s.iface = Some(iface);
            s.serial = serial;
            let (vid, pid, own) = (s.board.vid, s.board.pid, &s.board.product_strings);
            s.own_product = self.hw.seen().iter().any(|d| {
                d.vid == vid && d.pid == pid && aether_device::session::product_matches(d.product.as_deref(), own)
            });
            self.set_driver(s, Some(drv.clone()));
            s.last_probe = None;
        }
        // Snapshot the Fn layer so base-layer writes can replay it; a partial
        // read is "no snapshot" (remaps are then refused, never half-written).
        s.fn_layer = match drv.read_keymap_layer(true) {
            Ok(t) => t,
            Err(DriverError::Unsupported(_)) => None,
            Err(e) => {
                eprintln!("aether-he: Fn-layer snapshot failed (will skip Fn write): {e}");
                None
            }
        };
        let mut typing_warning = None;
        if !s.typing_on {
            match self.typing_recover(s) {
                Ok(warning) => typing_warning = warning,
                Err(error) => {
                    if s.drv.is_some() {
                        self.link_lost(s, "typing settings still need to be restored");
                    }
                    return error;
                }
            }
        }
        if resume {
            self.resume_session(s);
        }
        self.start_stats_reader(s);
        self.apply_pending_board(s);
        // The Fn keys (owed record, or the patch while the feature is on), then the typing mode itself.
        self.typing_on_connect(s);
        let mut response = json!({"ok": true, "iface": iface});
        if let Some(reason) = typing_warning {
            response["reason"] = json!(reason);
        }
        response
    }

    /// After a (re)connect, bring back what a lost link tore down: the shared
    /// reader for its remaining owners, and gamepad capture if it was on.
    fn resume_session(&self, s: &mut Session) {
        self.restore_shared_reader(s);
        self.gamepad_resume(s);
    }

    pub(crate) fn disconnect(&self) -> Value {
        let mut s = self.sess();
        let restore = self.typing_leave_locked(&mut s);
        if s.carrier_on {
            // Put the firmware lighting back while the handle is still open.
            self.carrier_stop(&mut s);
        }
        self.stop_engine(&mut s);
        self.set_gamepad_capture_locked(&mut s, false);
        s.resume_gamepad = false; // the user's choice: restore nothing
        if s.calibrating {
            if let Some(d) = &s.drv {
                let _ = d.set_calibration(false, false);
            }
            s.calibrating = false;
        }
        if let Some(t) = &self.tel {
            t.abort_open();
            t.flush();
        }
        self.stop_readers(&mut s);
        self.set_driver(&mut s, None);
        self.typing_link_gone();
        restore.map_or_else(|error| error, |()| ok())
    }

    /// `{connected}` only (no `ok`), like Python. A recent reply proves the
    /// link; otherwise one heartbeat probe, only when the link is idle.
    pub(crate) fn status(&self) -> Value {
        if self.restarting.load(Ordering::SeqCst) {
            return json!({"connected": false, "restarting": true});
        }
        let deadline = Instant::now() + PROBE_LOCK_WAIT;
        let mut s = loop {
            match self.s.try_lock() {
                Ok(g) => break g,
                Err(std::sync::TryLockError::Poisoned(p)) => break p.into_inner(),
                Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                // A long op holds the board: no verdict, trust the handle.
                Err(_) => return json!({"connected": self.is_connected()}),
            }
        };
        let Some(d) = s.drv.clone() else { return json!({"connected": false}) };
        // A frame write or the reader's drain hit a dead handle: report it once.
        if self.io_dead.swap(false, Ordering::SeqCst) || s.reader.as_ref().is_some_and(|r| r.died()) {
            self.link_lost(&mut s, "HID I/O failed");
            return json!({"connected": false});
        }
        if s.calibrating || s.calib.is_some() || self.capture_running() {
            return json!({"connected": true});
        }
        if d.rx_age().is_none_or(|a| a < LINK_QUIET) {
            return json!({"connected": true});
        }
        if s.last_probe.is_some_and(|t| t.elapsed() < PROBE_MIN_INTERVAL) {
            return json!({"connected": true});
        }
        s.last_probe = Some(Instant::now());
        if Self::probe(s.reader.as_ref().is_some_and(|r| r.alive()), d.as_ref()) == Some(false) {
            self.link_lost(&mut s, "no reply to the heartbeat probe");
            return json!({"connected": false});
        }
        json!({"connected": true})
    }

    /// Battery / work mode / firmware (`status` null where the board or link reports none).
    /// A failed read does not drop the link: a wireless board asleep just does not answer.
    pub(crate) fn device_status(&self) -> Value {
        let s = self.sess();
        let d = match self.need_drv(&s) { Ok(d) => d, Err(e) => return e };
        if s.calibrating {
            return fail("Calibration in progress - finish it first");
        }
        match d.device_status() {
            Ok(st) => json!({"ok": true, "status": st.map(|st| json!({
                "battery": st.battery,
                "charging": st.charging,
                "workMode": st.work_mode,
                "wireless": st.work_mode == aether_protocol::mini60::WORK_MODE_WIRELESS,
                "firmware": st.version,
            }))}),
            Err(e) => dfail(&e),
        }
    }

    /// `_run_probe`. With the live reader running it drains every report (the
    /// heartbeat reply included) and records the rx itself, so only the
    /// request is written and the reader keeps going (a restart would forget
    /// held keys). Otherwise the driver sends the heartbeat and reads the reply.
    pub(crate) fn probe(reader_alive: bool, d: &dyn Driver) -> Option<bool> {
        if !reader_alive {
            return d.probe_link(PROBE_TIMEOUT);
        }
        let before = d.rx_age()?;
        let sent_at = Instant::now();
        for _ in 0..2 {
            match d.ping_link() {
                None => return None,
                Some(false) => return Some(false),
                Some(true) => {}
            }
            let deadline = Instant::now() + PROBE_TIMEOUT;
            while Instant::now() < deadline {
                // A reply after the ping makes the age smaller than the time since it.
                if d.rx_age().is_some_and(|a| a < before && a <= sent_at.elapsed()) {
                    return Some(true);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        Some(false)
    }

    /// The board stopped answering: stop everything streaming into the dead
    /// handle and drop it. Reader owners are kept so a reconnect restores them.
    pub(crate) fn link_lost(&self, s: &mut Session, why: &str) {
        s.typing_on = false;
        self.typing_link_gone();
        eprintln!("aether-he: keyboard link lost ({why}); closing the handle");
        self.stop_capture_locked(s);
        self.stop_engine(s);
        self.gamepad_link_lost(s);
        if s.calibrating {
            if let Some(d) = &s.drv {
                let _ = d.set_calibration(false, false);
            }
            s.calibrating = false;
            s.calib_aborted = Some("the keyboard connection was lost".into());
        }
        self.park_readers(s, true);
        self.set_driver(s, None);
    }

    // ---- boards ----

    pub(crate) fn ui_layout(&self) -> &'static str {
        const UI68: [&str; 8] = ["Ins", "Del", "PgUp", "PgDn", "Up", "Left", "Down", "Right"];
        if let Some(l) = self.board().ui_layout {
            return l;
        }
        let Some(km) = self.km() else { return "60" };
        let has = |c: &str| km.index_of_code.contains_key(c);
        if UI68.iter().all(|c| has(c)) && !has("Menu") { "68" } else { "60" }
    }

    pub(crate) fn get_board(&self) -> Value {
        let board = self.board();
        self.reg.get_board(Some(&board), self.ui_layout())
    }

    fn attached_slugs(&self) -> Vec<String> {
        let seen: Vec<crate::boards::Seen> = self
            .hw
            .seen()
            .into_iter()
            .map(|d| crate::boards::Seen { vid: d.vid, pid: d.pid, product: d.product })
            .collect();
        self.reg.connected(&seen).into_iter().map(|p| p.slug.clone()).collect()
    }

    pub(crate) fn list_boards(&self) -> Value {
        let attached = self.attached_slugs();
        let att: Vec<&str> = attached.iter().map(String::as_str).collect();
        let active = self.board().slug;
        self.reg.list_boards(Some(&active), &att)
    }

    pub(crate) fn select_board(&self, slug: &str) -> Value {
        let Some(p) = self.reg.by_slug(slug).cloned() else {
            return fail(format!("unknown board: {slug}"));
        };
        let mut s = self.sess();
        if let Err(error) = self.typing_leave_locked(&mut s) { return error; }
        self.stop_capture_locked(&mut s);
        self.stop_engine(&mut s);
        self.set_gamepad_capture_locked(&mut s, false);
        if s.calibrating {
            if let Some(d) = &s.drv {
                let _ = d.set_calibration(false, false);
            }
            s.calibrating = false;
        }
        self.stop_readers(&mut s);
        self.set_driver(&mut s, None);
        if let Some(t) = &self.tel {
            t.set_board(Some(&p.slug));
        }
        let act_mm = s.act_mm.clone();
        *s = Session::new(p.clone());
        act_mm.lock().unwrap().clear();
        s.act_mm = act_mm;
        self.bind_board(&mut s);
        json!({"ok": true, "active": p.active_json(None)})
    }

    // ---- shared live reader ----

    fn stats_supported(&self, s: &Session) -> bool {
        Self::stats_supported_for(self.tel.is_some(), &s.board, s.drv.as_deref())
    }

    // Python asks the board's driver object, which exists offline too:
    // without an open handle, answer from the protocol this build drives.
    pub(crate) fn stats_supported_for(tel: bool, board: &Profile, drv: Option<&dyn Driver>) -> bool {
        tel && board.cap_on("keyStats")
            && match drv {
                Some(d) => d.supports("travel_stream"),
                // Offline: what `supports("travel_stream")` would answer once connected.
                None => match board.protocol.as_deref() {
                    Some("protocol") => true,
                    Some("protocol_magnet") => experimental_flags().iter().any(|f| f == "magnet"),
                    _ => false,
                },
            }
    }

    /// The only place live readers are built: telemetry hook + OS key probe.
    fn make_live_reader(&self, s: &Session, indices: Option<Vec<usize>>) -> Option<LiveReader> {
        let (drv, km) = (s.drv.clone()?, s.km.clone()?);
        let r = LiveReader::new(drv, &km, indices);
        let on_sample: Option<aether_device::live::SampleHook> = match &self.tel {
            Some(t) if self.stats_supported(s) => {
                t.abort_open();
                let t = t.clone();
                Some(Box::new(move |idx, mm, now| t.feed(idx as u32, mm, now)))
            }
            _ => None,
        };
        r.set_hooks(on_sample, os_key_probe(&km));
        Some(r)
    }

    fn publish_depth(&self, s: &Session) {
        *self.depth.write().unwrap() = s.reader.as_ref().map(|r| Arc::new(r.depth_source()) as DepthFn);
    }

    fn start_reader(&self, s: &mut Session, indices: Option<Vec<usize>>) -> bool {
        let Some(mut r) = self.make_live_reader(s, indices) else { return false };
        let started = r.start();
        s.reader = Some(r);
        self.publish_depth(s);
        started
    }

    fn take_reader(&self, s: &mut Session) {
        if let Some(mut r) = s.reader.take() {
            r.stop();
        }
        self.publish_depth(s);
    }

    pub(crate) fn acquire_reader(&self, s: &mut Session, who: &'static str) {
        s.users.insert(who);
        if s.calibrating {
            return; // the calibration reader is the only drain; restored after
        }
        if s.reader.as_ref().is_some_and(|r| !r.alive()) {
            self.take_reader(s);
        }
        if s.reader.is_none() {
            self.start_reader(s, None);
        }
    }

    pub(crate) fn release_reader(&self, s: &mut Session, who: &str) {
        s.users.remove(who);
        if s.users.is_empty() {
            self.take_reader(s);
        }
    }

    pub(crate) fn restore_shared_reader(&self, s: &mut Session) {
        if s.calibrating || s.users.is_empty() || s.reader.is_some() || s.drv.is_none() {
            return;
        }
        self.start_reader(s, None);
    }

    /// Stop the readers but keep their owners (a reconnect brings them back).
    pub(crate) fn park_readers(&self, s: &mut Session, calib_too: bool) {
        self.take_reader(s);
        if calib_too {
            if let Some(mut c) = s.calib.take() {
                c.stop();
            }
        }
    }

    pub(crate) fn stop_readers(&self, s: &mut Session) {
        s.users.clear();
        self.park_readers(s, true);
    }

    fn start_stats_reader(&self, s: &mut Session) {
        let Some(t) = &self.tel else { return };
        if !t.enabled() || !self.stats_supported(s) || s.km.is_none() || s.drv.is_none() {
            return;
        }
        if s.calibrating {
            s.users.insert("telemetry");
            return;
        }
        self.acquire_reader(s, "telemetry");
    }

    pub(crate) fn read_live(&self) -> Value {
        let (Some(src), Some(km)) = (self.depth.read().unwrap().clone(), self.km()) else {
            return json!({});
        };
        let mut out = Map::new();
        for (idx, mm) in src() {
            if let Some(c) = km.code_of(idx) {
                out.insert(c.to_string(), json!(mm));
            }
        }
        Value::Object(out)
    }

    pub(crate) fn open_analog_codes(&self, codes: &[String]) -> Value {
        let mut s = self.sess();
        let Some(km) = s.km.clone() else {
            return match s.drv.clone() {
                Some(d) => match d.open_trigger_test(&(0..64).collect::<Vec<_>>()) {
                    Ok(()) => json!({"ok": true, "keys": 64}),
                    Err(e) => self.op_fail(&mut s, e),
                },
                None => fail("not connected"),
            };
        };
        let mut idxs = if codes.is_empty() { vec![] } else { km.indices_for_codes(codes) };
        if idxs.is_empty() {
            idxs = km.indices();
        }
        let others = s.users.iter().any(|u| *u != "analog");
        s.users.insert("analog");
        if s.calibrating {
            return json!({"ok": true, "keys": 0, "deferred": "calibrating"});
        }
        if others && idxs.len() < km.indices().len() {
            idxs = km.indices(); // a shared reader must cover the whole board
        }
        if s.drv.is_none() {
            return fail("not connected");
        }
        self.take_reader(&mut s);
        let n = idxs.len();
        if !self.start_reader(&mut s, Some(idxs)) {
            return fail("the travel test could not be started");
        }
        json!({"ok": true, "keys": n})
    }

    pub(crate) fn close_analog(&self) -> Value {
        let mut s = self.sess();
        if s.users.contains("analog") || s.reader.is_some() {
            self.release_reader(&mut s, "analog");
        } else if let Some(d) = s.drv.clone() {
            if let Err(e) = d.close_trigger_test() {
                return self.op_fail(&mut s, e);
            }
        }
        ok()
    }

    // ---- calibration ----

    pub(crate) fn calibrate(&self, start: bool, any_key: bool) -> Value {
        let mut s = self.sess();
        if let Err(error) = self.typing_leave_locked(&mut s) { return error; }
        s.calib_aborted = None;
        let d = match self.need_drv(&s) { Ok(d) => d, Err(e) => return e };
        if start {
            let Some(km) = s.km.clone() else { return fail("no keymap") };
            s.calibrating = true;
            self.park_readers(&mut s, false);
            if let Err(e) = d.set_calibration(true, any_key) {
                s.calibrating = false;
                self.restore_shared_reader(&mut s);
                return self.op_fail(&mut s, e);
            }
            if let Some(mut old) = s.calib.take() {
                old.stop();
            }
            s.calib = Some(CalibrationReader::start(d, (*km).clone(), None));
        } else {
            if let Some(mut c) = s.calib.take() {
                c.stop();
            }
            let r = d.set_calibration(false, any_key);
            s.calibrating = false;
            self.restore_shared_reader(&mut s);
            // The typing mode stood aside for the calibration: it takes the board again once this call is done.
            self.typing_after_calibration();
            if let Err(e) = r {
                return self.op_fail(&mut s, e);
            }
        }
        ok()
    }

    pub(crate) fn read_calibrated(&self) -> Value {
        let s = self.sess();
        let mut aborted = s.calib_aborted.clone();
        let st = s.calib.as_ref().map(|c| c.status());
        let mut out = match &st {
            None => json!({"ok": true, "codes": [], "done": false}),
            Some(st) => json!({"ok": true, "codes": st.codes.iter().collect::<Vec<_>>(), "done": st.done}),
        };
        if let Some(st) = &st {
            if st.failed && aborted.is_none() {
                aborted = Some(match st.fail_code {
                    Some(c) => format!(
                        "the keyboard reported that calibration failed (code {c}); \
                         press every key fully to the bottom"),
                    None => "the keyboard stopped answering".into(),
                });
            }
            if let Some(c) = st.fail_code {
                out["fail_code"] = json!(c);
            }
        }
        if let Some(a) = aborted {
            out["aborted"] = json!(a);
        }
        out
    }

    // ---- polling rate (restarts the keyboard) ----

    pub(crate) fn set_poll(&self, rate: &Value) -> Value {
        let code = match rate {
            Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
            Value::String(t) => t.trim().parse().ok(),
            Value::Bool(b) => Some(*b as i64),
            _ => None,
        };
        let Some(code) = code.filter(|c| POLL_CODES.contains(c)) else {
            let shown = match rate {
                Value::String(t) => t.clone(),
                Value::Null => "None".into(),
                v => v.to_string(),
            };
            return fail(format!("invalid poll-rate code {shown} (expected one of [1, 2, 4, 8])"));
        };
        if self.restarting.swap(true, Ordering::SeqCst) {
            return json!({"ok": false, "restarting": true,
                          "error": "the keyboard is already restarting"});
        }
        let out = (|| {
            let mut s = self.sess();
            let d = match self.need_drv(&s) { Ok(d) => d, Err(e) => return e };
            if let Err(e) = d.set_poll_rate(code) {
                return self.op_fail(&mut s, e);
            }
            let back = self.follow_restart(&mut s);
            json!({"ok": true, "restarted": true, "reconnected": back})
        })();
        self.restarting.store(false, Ordering::SeqCst);
        out
    }

    /// Tear down now, wait (bounded) for the board to drop off USB and come
    /// back, reopen + verify it, then resume the session.
    fn follow_restart(&self, s: &mut Session) -> bool {
        self.link_lost(s, "the poll-rate change restarts the keyboard");
        let (vid, pid) = (s.board.vid, s.board.pid);
        let t0 = Instant::now();
        let drop_by = t0 + POLL_DROP_WAIT;
        while Instant::now() < drop_by && self.hw.present(vid, pid) == Some(true) {
            std::thread::sleep(POLL_STEP);
        }
        while t0.elapsed() < POLL_RESTART_TIMEOUT {
            if self.hw.present(vid, pid) != Some(false) {
                let r = self.connect_locked(s, false, true);
                if r["ok"] == true {
                    self.resume_session(s);
                    return true;
                }
            }
            std::thread::sleep(POLL_STEP);
        }
        eprintln!("aether-he: keyboard not back {}s after the poll-rate restart",
                  POLL_RESTART_TIMEOUT.as_secs());
        false
    }

    /// Record a successful trigger write (`_note_actuation` + `_note_trigger_modes`).
    pub(crate) fn note_trigger_write(&self, s: &mut Session, idxs: &[usize], mode: i64, travel: f64,
                                     press: f64, release: f64) {
        s.note_actuation(idxs.iter().map(|&i| (i, travel)));
        let rt = if mode == 0 { (None, None) } else { (Some(round2(press)), Some(round2(release))) };
        for &i in idxs {
            s.trig_mode.insert(i, (mode, rt.0, rt.1));
        }
        if let Some(t) = &self.tel {
            if self.stats_supported(s) {
                t.forget_actuation(idxs.iter().map(|&i| i as u32));
            }
        }
    }

    pub(crate) fn note_read_back(&self, s: &mut Session, detail: &BTreeMap<usize, aether_device::TriggerDetail>) {
        s.note_actuation(detail.iter().map(|(&i, d)| (i, d.travel_mm)));
        for (&i, d) in detail {
            s.trig_mode.insert(i, (d.mode as i64, Some(round2(d.rt_press_mm)), Some(round2(d.rt_release_mm))));
        }
        if let Some(t) = &self.tel {
            if self.stats_supported(s) && !detail.is_empty() {
                t.set_actuation(detail.iter().map(|(&i, d)| (i as u32, d.travel_mm)));
            }
        }
    }

    /// Lock-free view (board + link side slots): the stats calls never wait
    /// behind a long op.
    pub(crate) fn stats_supported_now(&self) -> bool {
        let drv = self.link.read().unwrap_or_else(|e| e.into_inner()).clone();
        Self::stats_supported_for(self.tel.is_some(), &self.board(), drv.as_deref())
    }

    pub(crate) fn start_stats_reader_now(&self) {
        let mut s = self.sess();
        self.start_stats_reader(&mut s);
    }

    pub(crate) fn release_stats_reader_now(&self) {
        let mut s = self.sess();
        self.release_reader(&mut s, "telemetry");
    }
}

/// `device_state.make_os_key_probe`: the OS up/down state of a key's default
/// usage (Windows, macOS); `None` elsewhere.
fn os_key_probe(km: &KeyMap) -> Option<aether_device::live::KeyDownProbe> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        let vk_of: BTreeMap<usize, i32> = km
            .keys
            .iter()
            .filter_map(|k| aether_device::live::hid_to_vk(k.hid).map(|vk| (k.index, vk as i32)))
            .collect();
        Some(Box::new(move |idx| {
            let vk = *vk_of.get(&idx)?;
            // SAFETY: GetAsyncKeyState only reads the current key state.
            Some(unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000 != 0)
        }))
    }
    #[cfg(target_os = "macos")]
    {
        #[link(name = "ApplicationServices", kind = "framework")]
        extern "C" {
            fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
        }
        /// The keys as the hardware has them, before any program (writing mode included) changes what they do.
        const HID_SYSTEM_STATE: i32 = 1;
        let code_of: BTreeMap<usize, u16> = km
            .keys
            .iter()
            .filter_map(|k| aether_device::live::hid_to_mac(k.hid).map(|code| (k.index, code)))
            .collect();
        Some(Box::new(move |idx| {
            let code = *code_of.get(&idx)?;
            // SAFETY: plain values; it only reads the current key state.
            Some(unsafe { CGEventSourceKeyState(HID_SYSTEM_STATE, code) })
        }))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = km;
        None
    }
}

/// `AETHER_EXPERIMENTAL` as `app_web._apply_experimental_flags` reads it (comma list, trimmed,
/// lower-cased).
pub(crate) fn experimental_flags() -> Vec<String> {
    std::env::var("AETHER_EXPERIMENTAL")
        .map(|v| v.split(',').map(|x| x.trim().to_lowercase()).collect())
        .unwrap_or_default()
}

/// What `drivers.mini60.Mini60Driver` reads off the registry profile: `frameLen` (default 64)
/// and the `lighting` block's mode table and `hostEngine`.
pub(crate) fn mini60_profile(board: &Profile) -> aether_device::mini60::Mini60Profile {
    use aether_device::mini60::{LightingProfile, Mini60Profile, ModeInfo};
    let lighting = board.lighting.as_ref().map(|l| LightingProfile {
        modes: l
            .get("modes")
            .and_then(Value::as_array)
            .map(|ms| {
                ms.iter()
                    .filter_map(|m| {
                        Some(ModeInfo { byte: m.get("byte")?.as_i64()?, color: m.get("color") != Some(&Value::Bool(false)) })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        host_engine: l.get("hostEngine") != Some(&Value::Bool(false)),
    });
    let d = Mini60Profile::default();
    Mini60Profile { name: Some(board.name.clone()), slug: Some(board.slug.clone()), frame_len: board.frame_len.unwrap_or(d.frame_len), lighting }
}
