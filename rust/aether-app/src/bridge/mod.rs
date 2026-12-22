//! `window.pywebview.api` in Rust: the methods the UI calls, with the same
//! names, positional arguments and JSON shapes as `app_web.Api`.
//!
//! Concurrency model (replaces Python's outer RLock + `_reader_paused`):
//! - `s: Mutex<Session>` is held for the whole of every bridge op, so ops on
//!   the board never interleave (same as the RLock).
//! - Ops hold the driver's link for each exchange; the live and calibration
//!   readers give way while an op waits, so a read-back never loses replies
//!   and the reader never has to be stopped (held keys are not forgotten).
//! - What the UI polls at frame rate (`read_live`, `get_light_frame`,
//!   `status` while busy) reads small side slots and never waits for an op.

mod advanced;
mod backup;
mod capture;
mod gamepad;
mod games;
mod keys;
mod lighting;
mod macros;
mod overlays;
mod session;
mod system;
mod typing;

use crate::boards::{Profile, Registry};
use crate::store::Settings;
use aether_device::session::{BoardSpec, SeenDevice};
use aether_device::{Driver, DriverError, KeyMap};
use aether_effects::Engine;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

pub use session::Session;
pub use typing::{TypingEvent, TypingHost, TypingMode, TypingNotice, TypingOptions, TypingTray};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Every method the page sees. The UI feature-detects by presence, so only
/// methods with a real answer are listed (the shim is generated from this).
pub const METHODS: &[&str] = &[
    // connection and board
    "connect", "disconnect", "status", "get_board", "list_boards", "select_board",
    "platform_info", "app_version", "device_status",
    // lighting and host effects
    "set_light", "set_color", "set_custom_colors", "stop_multicolor", "stop_effect",
    "get_light_frame", "start_multicolor", "start_zones",
    // actuation, travel, calibration
    "set_trigger_codes", "set_trigger_all", "verify_actuation",
    "read_live", "open_analog", "open_analog_codes", "close_analog",
    "set_poll", "set_deadband_codes", "set_switch_codes", "calibrate", "read_calibrated",
    // submit-a-board wizard
    "list_hid_devices", "open_capture", "read_capture", "stop_capture",
    "save_submission", "open_submission_url",
    // key tables
    "set_remap", "reset_remap", "set_socd", "apply_profile_to_board", "gamepad_mode", "send_raw",
    // macros
    "list_macros", "read_macro", "save_macro", "delete_macro", "bind_macro", "unbind_macro",
    // key statistics
    "get_stats", "clear_stats", "set_stats_enabled", "get_analytics", "get_tune_suggestions",
    // settings
    "load_settings", "save_settings", "settings_info", "reveal_settings",
    // tray
    "tray_sync", "get_tray_prefs", "set_start_minimized",
    // updater (aether-updater: GitHub Releases, same JSON as app_web.py)
    "get_auto_update", "set_auto_update", "check_update", "update_progress", "apply_update",
    // sent by the page once React has mounted (the macOS swap helper waits for it)
    "report_ui_ready",
];

/// METHODS plus each feature module's own list (games / autostart, gamepad,
/// the MINI 60 advanced keys, overlays / music). The shim and the IPC
/// whitelist use this. `send_raw` (the developer console: nothing in the UI
/// calls it) is listed only when `AETHER_DEBUG=1`, like devtools.
pub fn all_methods() -> Vec<&'static str> {
    methods_for(std::env::var("AETHER_DEBUG").as_deref() == Ok("1"))
}

fn methods_for(debug: bool) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = METHODS.to_vec();
    for m in [games::METHODS, gamepad::METHODS, advanced::METHODS, overlays::METHODS, typing::METHODS, backup::METHODS] {
        v.extend_from_slice(m);
    }
    v.retain(|m| debug || *m != "send_raw");
    v
}

/// Open driver, interface number and serial from the cached enumeration.
pub type BoardConnection = (Arc<dyn Driver>, i32, Option<String>);

/// Opening boards. The real one is hidapi; tests inject a mock so no test
/// ever touches a real device.
pub trait Hardware: Send + Sync {
    /// Every attached HID collection (board detection). Empty when HID is unavailable.
    fn seen(&self) -> Vec<SeenDevice>;
    /// Is a device with these ids attached? `None` = cannot tell.
    fn present(&self, vid: u16, pid: u16) -> Option<bool>;
    /// Open the board and run its handshake.
    fn open(&self, spec: &BoardSpec) -> Result<BoardConnection, String>;
    /// Every HID collection (the submit-a-board picker).
    fn hid_rows(&self) -> Vec<aether_device::session::HidRow>;
    /// A fresh handle on `path` that the caller only ever reads.
    fn open_read_only(&self, path: &str) -> Result<Box<dyn aether_device::Link>, String>;
    /// CPU / RAM / GPU readers for the status overlays (real OS reads by default).
    fn sensors(&self) -> overlays::HostSensors {
        overlays::HostSensors::system()
    }
    /// The Windows autostart Run-key handler. Real HKCU Run value in the app;
    /// unit tests never reach the registry (the mock overrides this, and the
    /// default itself is an in-memory store under `cfg(test)`).
    fn autostart(&self) -> Arc<aether_games::autostart::Autostart> {
        games::system_autostart()
    }
    /// The self-updater's network + process access (see [`UpdaterIo`]).
    fn updater_io(&self) -> UpdaterIo {
        system_updater_io()
    }
    /// Whether the first write to a board takes the original-state backup (always, except in tests that
    /// script a board with a hand-written reply and no stateful fake).
    fn original_backup(&self) -> bool {
        true
    }
    /// The music visualizer's audio capture (WASAPI loopback on Windows).
    fn music(&self) -> aether_host::music_capture::MusicSource {
        aether_host::music_capture::MusicSource::new(aether_effects::MusicShared::new())
    }
}

/// What the updater talks to: the GitHub fetch, the process runner and the host probe.
/// Real in the app; tests get in-memory fakes (never the network, a process or an installer).
pub struct UpdaterIo {
    pub http: Arc<dyn aether_updater::HttpClient>,
    pub runner: Arc<dyn aether_updater::ProcessRunner>,
    pub env: Arc<dyn aether_updater::EnvProbe>,
    /// The pause between check retries (`None` = really sleep).
    pub sleep: Option<aether_updater::SleepFn>,
}

/// The app's updater I/O: ureq + std::process + the host. Under `cfg(test)` it is
/// inert (every fetch and every spawn fails), so a test that forgets to inject
/// cannot reach the network or run anything.
pub(crate) fn system_updater_io() -> UpdaterIo {
    #[cfg(test)]
    {
        UpdaterIo {
            http: Arc::new(aether_updater::NoHttp),
            runner: Arc::new(aether_updater::NoProcesses),
            env: Arc::new(aether_updater::SystemEnv),
            sleep: Some(Arc::new(|_| {})),
        }
    }
    #[cfg(not(test))]
    {
        UpdaterIo {
            http: Arc::new(aether_updater::UreqClient),
            runner: Arc::new(aether_updater::SystemProcessRunner),
            env: Arc::new(aether_updater::SystemEnv),
            sleep: None,
        }
    }
}

/// hidapi, created on first use.
pub struct RealHardware {
    api: Mutex<Option<hidapi::HidApi>>,
}

impl RealHardware {
    pub fn new() -> Self {
        Self { api: Mutex::new(None) }
    }

    fn with<T>(&self, f: impl FnOnce(&mut hidapi::HidApi) -> T) -> Result<T, String> {
        let mut g = self.api.lock().unwrap_or_else(|e| e.into_inner());
        if g.is_none() {
            *g = Some(hidapi::HidApi::new().map_err(|e| format!("HID is unavailable: {e}"))?);
        }
        Ok(f(g.as_mut().unwrap()))
    }
}

impl Hardware for RealHardware {
    fn seen(&self) -> Vec<SeenDevice> {
        self.with(aether_device::session::enumerate_all).unwrap_or_default()
    }
    fn present(&self, vid: u16, pid: u16) -> Option<bool> {
        self.with(|api| aether_device::session::present(api, vid, pid)).ok()
    }
    fn open(&self, spec: &BoardSpec) -> Result<BoardConnection, String> {
        self.with(|api| aether_device::session::open_board(api, spec))?
            .map(|o| (o.driver, o.iface.interface_number, o.serial))
    }
    fn hid_rows(&self) -> Vec<aether_device::session::HidRow> {
        self.with(aether_device::session::hid_rows).unwrap_or_default()
    }
    fn open_read_only(&self, path: &str) -> Result<Box<dyn aether_device::Link>, String> {
        self.with(|api| aether_device::session::open_path_read_only(api, path))?
    }
}

pub type DepthFn = Arc<dyn Fn() -> BTreeMap<usize, f64> + Send + Sync>;

pub struct Bridge {
    pub(crate) reg: Registry,
    pub(crate) settings: Settings,
    pub(crate) udd: PathBuf,
    pub(crate) hw: Box<dyn Hardware>,
    pub(crate) s: Mutex<Session>,
    /// The host effect engine (own lock so `get_light_frame` never waits for an op).
    /// Lock order: `s` before `fx`.
    pub(crate) fx: Mutex<Option<Engine>>,
    /// The open driver as the engine's frame sender sees it.
    pub(crate) link: Arc<RwLock<Option<Arc<dyn Driver>>>>,
    /// The running live reader's depths (`read_live`, the press-reactive effects).
    pub(crate) depth: Arc<RwLock<Option<DepthFn>>>,
    /// The active board's key map, readable without the session lock.
    pub(crate) km_view: RwLock<Option<Arc<KeyMap>>>,
    /// The active board's profile, readable without the session lock (so
    /// get_board / list_boards never wait behind a long op).
    pub(crate) board_view: RwLock<Profile>,
    pub(crate) connected: Arc<AtomicBool>,
    /// Status on keys for the current board (rebuilt with the engine).
    /// Lock order: `s` before `ov` before `fx`.
    pub(crate) ov: Mutex<Option<overlays::OvState>>,
    /// The profile the overlays follow (`_ov_profile`, set by games_sync).
    pub(crate) ov_profile: Mutex<Option<String>>,
    /// The app's one audio capture; every engine gets it (`_music_attach`).
    pub(crate) music: aether_host::music_capture::MusicSource,
    /// An engine frame hit an I/O error (Python `dead_events`): the next
    /// `status` reports the link lost once.
    pub(crate) io_dead: Arc<AtomicBool>,
    pub(crate) restarting: AtomicBool,
    pub(crate) tel: Option<aether_stats::telemetry::Telemetry>,
    /// What the tray panel shows (`Api._tray_state`, fed by `tray_sync`).
    pub tray_state: Mutex<Map<String, Value>>,
    /// Set by main() once the tray icon exists (drives the Settings toggle).
    pub tray_supported: AtomicBool,
    /// A running board-submission capture. Lock order: `s` before `capture`.
    pub(crate) capture: Mutex<Option<capture::Capture>>,
    /// The virtual gamepad (`aether-host`); its reader claim is the bridge's.
    pub(crate) pad: gamepad::PadHost,
    /// Game detection + autostart (built by `start_games`).
    pub(crate) games: games::GamesState,
    /// The self-updater (GitHub Releases). It leaves the app only through `exit_handler`.
    pub(crate) updater: aether_updater::Updater,
    /// What main.rs wants run when an update needs the app gone (installer started).
    pub(crate) exit_handler: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
    /// The typing assist: its hook thread (behind a trait), mode and restore state. Lock order: `s` before `typing`;
    /// `typing` is only ever held for a field read or write.
    pub(crate) typing: typing::TypingRt,
}

// ---- argument helpers (Python's int()/float()/bool() on positional args) ----

pub(crate) fn ok() -> Value {
    json!({"ok": true})
}
pub(crate) fn fail(e: impl std::fmt::Display) -> Value {
    json!({"ok": false, "error": e.to_string()})
}
/// `Api._fail`: `Unsupported` also carries `unsupported` / `feature`.
pub(crate) fn dfail(e: &DriverError) -> Value {
    match e {
        DriverError::Unsupported(f) => json!({
            "ok": false, "error": e.to_string(), "unsupported": true, "feature": f,
        }),
        _ => fail(e),
    }
}
pub(crate) fn arg(a: &[Value], i: usize) -> &Value {
    a.get(i).unwrap_or(&Value::Null)
}
pub(crate) fn int_v(v: &Value, default: i64) -> i64 {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(default),
        Value::Bool(b) => *b as i64,
        Value::String(s) => s.trim().parse().unwrap_or(default),
        _ => default,
    }
}
pub(crate) fn int(a: &[Value], i: usize, default: i64) -> i64 {
    int_v(arg(a, i), default)
}
pub(crate) fn float_v(v: &Value, default: f64) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(default),
        Value::Bool(b) => *b as i64 as f64,
        Value::String(s) => s.trim().parse().unwrap_or(default),
        _ => default,
    }
}
pub(crate) fn float(a: &[Value], i: usize, default: f64) -> f64 {
    float_v(arg(a, i), default)
}
/// Python truthiness.
pub(crate) fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}
pub(crate) fn boolean(a: &[Value], i: usize, default: bool) -> bool {
    match arg(a, i) {
        Value::Null => default,
        v => truthy(v),
    }
}
pub(crate) fn codes(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(|c| c.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}
/// `[r, g, b]` -> ints (Python `int(c)` on the first three).
pub(crate) fn rgb_of(v: &Value) -> Option<[i64; 3]> {
    let a = v.as_array()?;
    if a.len() < 3 {
        return None;
    }
    Some([int_v(&a[0], 0), int_v(&a[1], 0), int_v(&a[2], 0)])
}
pub(crate) fn rgb8(c: [i64; 3]) -> [u8; 3] {
    c.map(|x| x.clamp(0, 255) as u8)
}

impl Bridge {
    /// `initial`: the board to drive at start (the app ranks attached boards;
    /// `None` = the registry default).
    pub fn new(reg: Registry, settings: Settings, udd: PathBuf, hw: Box<dyn Hardware>,
               initial: Option<String>) -> Self {
        let board = initial.and_then(|s| reg.by_slug(&s).cloned()).unwrap_or_else(|| reg.default().clone());
        let tel = Self::make_telemetry(&settings, &udd, &board);
        let music = hw.music();
        let exit_handler: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>> = Arc::new(Mutex::new(None));
        let updater = {
            let io = hw.updater_io();
            let slot = exit_handler.clone();
            aether_updater::Updater::new(aether_updater::UpdaterOptions {
                current_version: env!("CARGO_PKG_VERSION").to_string(),
                http: Some(io.http),
                runner: Some(io.runner),
                env: Some(io.env),
                sleep: io.sleep,
                on_exit: Some(Arc::new(move || {
                    let cb = slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    if let Some(cb) = cb {
                        cb();
                    }
                })),
                ..aether_updater::UpdaterOptions::default()
            })
        };
        let depth: Arc<RwLock<Option<DepthFn>>> = Arc::new(RwLock::new(None));
        let b = Self {
            board_view: RwLock::new(board.clone()),
            s: Mutex::new(Session::new(board)),
            reg,
            settings,
            udd,
            hw,
            fx: Mutex::new(None),
            link: Arc::new(RwLock::new(None)),
            pad: gamepad::PadHost::new(depth.clone()),
            depth,
            km_view: RwLock::new(None),
            connected: Arc::new(AtomicBool::new(false)),
            ov: Mutex::new(None),
            ov_profile: Mutex::new(None),
            music,
            io_dead: Arc::new(AtomicBool::new(false)),
            restarting: AtomicBool::new(false),
            tel,
            tray_state: Mutex::new(Map::new()),
            tray_supported: AtomicBool::new(false),
            capture: Mutex::new(None),
            games: games::GamesState::default(),
            updater,
            exit_handler,
            typing: typing::TypingRt::default(),
        };
        {
            let mut s = b.sess();
            b.bind_board(&mut s);
        }
        b
    }

    fn make_telemetry(settings: &Settings, udd: &std::path::Path, board: &Profile)
        -> Option<aether_stats::telemetry::Telemetry> {
        use aether_stats::telemetry::{default_enabled, Options, Telemetry};
        let s = settings.load().ok().flatten();
        let setting = s.as_ref().and_then(|v| v.get(system::STATS_SETTING));
        let platform = if cfg!(windows) { "win32" } else { std::env::consts::OS };
        Some(Telemetry::with_options(udd.join("stats"), Options {
            enabled: default_enabled(setting, platform),
            board: Some(board.slug.clone()),
            ..Default::default()
        }))
    }

    /// What to run when an update needs the app to quit (Windows installer / macOS swap
    /// helper started). It must return quickly and defer the exit so the bridge reply
    /// gets out (`aether_updater::spawn_delayed_exit`); tests pass a recorder.
    pub fn set_exit_handler(&self, f: Arc<dyn Fn() + Send + Sync>) {
        *self.exit_handler.lock().unwrap_or_else(|e| e.into_inner()) = Some(f);
    }

    /// The updater (main.rs writes the macOS launch / healthy markers through it).
    pub fn updater(&self) -> &aether_updater::Updater {
        &self.updater
    }

    /// Detect the board to drive at start: attached registered boards, drivable first.
    pub fn detect_initial(reg: &Registry, hw: &dyn Hardware) -> Option<String> {
        let seen: Vec<crate::boards::Seen> = hw
            .seen()
            .into_iter()
            .map(|d| crate::boards::Seen { vid: d.vid, pid: d.pid, product: d.product })
            .collect();
        reg.connected(&seen).first().map(|p| p.slug.clone())
    }

    pub(crate) fn sess(&self) -> MutexGuard<'_, Session> {
        self.s.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn fx_lock(&self) -> MutexGuard<'_, Option<Engine>> {
        self.fx.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn board(&self) -> Profile {
        self.board_view.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(crate) fn km(&self) -> Option<Arc<KeyMap>> {
        self.km_view.read().unwrap().clone()
    }

    pub(crate) fn load_settings_value(&self) -> Option<Value> {
        self.settings.load().ok().flatten()
    }

    pub(crate) fn save_patch(&self, patch: Map<String, Value>) -> Result<(), String> {
        self.settings.merge(&patch).map(|_| ()).map_err(|e| e.to_string())
    }

    pub fn call(&self, method: &str, a: &[Value]) -> Value {
        let answer = self.dispatch(method, a);
        // A call that put the board back from the typing mode (a trigger write, a profile, calibration) is
        // followed by the mode again.
        self.typing_after_call();
        answer
    }

    fn dispatch(&self, method: &str, a: &[Value]) -> Value {
        match method {
            "connect" => self.connect(),
            "disconnect" => self.disconnect(),
            "status" => self.status(),
            "get_board" => self.get_board(),
            "list_boards" => self.list_boards(),
            "select_board" => self.select_board(&match arg(a, 0) {
                Value::String(s) => s.clone(),
                v => v.to_string(),
            }),
            "platform_info" => self.platform_info(),
            "app_version" => json!({"ok": true, "version": VERSION, "kind": self.updater.platform_kind().as_str()}),

            "set_light" => self.set_light(a),
            // back-compat: set_color(r, g, b, brightness=4, mode=0, speed=4)
            "set_color" => self.set_light(&[
                json!(int(a, 4, 0)), arg(a, 0).clone(), arg(a, 1).clone(), arg(a, 2).clone(),
                json!(int(a, 3, 4)), json!(int(a, 5, 4)),
            ]),
            "set_custom_colors" => self.set_custom_colors(a),
            "stop_multicolor" | "stop_effect" => self.stop_multicolor(),
            "get_light_frame" => self.get_light_frame(),
            "start_multicolor" => self.start_multicolor(a),
            "start_zones" => self.start_zones(arg(a, 0)),

            "set_trigger_codes" => self.set_trigger_codes(
                &codes(arg(a, 0)), float(a, 1, 1.7), float(a, 2, 0.0), float(a, 3, 0.0), int(a, 4, 0)),
            "set_trigger_all" => self.set_trigger_all(
                float(a, 0, 1.7), float(a, 1, 0.0), float(a, 2, 0.0), int(a, 3, 64), int(a, 4, 0)),
            "verify_actuation" => self.verify_actuation(&codes(arg(a, 0))),
            "read_live" => self.read_live(),
            "open_analog" => self.open_analog_codes(&[]),
            "open_analog_codes" => self.open_analog_codes(&codes(arg(a, 0))),
            "close_analog" => self.close_analog(),
            "device_status" => self.device_status(),
            "set_poll" => self.set_poll(arg(a, 0)),
            "set_deadband_codes" => self.set_deadband_codes(
                &codes(arg(a, 0)), float(a, 1, 0.04), float(a, 2, 0.05)),
            "set_switch_codes" => self.set_switch_codes(
                &codes(arg(a, 0)), a.get(1).cloned().unwrap_or(json!(1))),
            "calibrate" => self.calibrate(boolean(a, 0, false), boolean(a, 1, false)),
            "read_calibrated" => self.read_calibrated(),

            "list_hid_devices" => self.list_hid_devices(),
            "open_capture" => self.open_capture(a),
            "read_capture" => self.read_capture(),
            "stop_capture" => self.stop_capture(),
            "save_submission" => self.save_submission(arg(a, 0)),
            "open_submission_url" => self.open_submission_url(arg(a, 0)),

            "set_remap" => self.set_remap(&codes(arg(a, 0)), int(a, 1, 0)),
            "reset_remap" => self.reset_remap(&codes(arg(a, 0))),
            "set_socd" => self.set_socd(arg(a, 0)),
            "apply_profile_to_board" => self.apply_profile_to_board(arg(a, 0)),
            "gamepad_mode" => self.gamepad_mode(boolean(a, 0, false)),
            "send_raw" => self.send_raw(arg(a, 0).as_str().unwrap_or("")),

            "list_macros" => self.list_macros(),
            "read_macro" => self.read_macro(arg(a, 0)),
            "save_macro" => self.save_macro(a),
            "delete_macro" => self.delete_macro(arg(a, 0)),
            "bind_macro" => self.bind_macro(a),
            "unbind_macro" => self.unbind_macro(arg(a, 0)),

            "get_stats" => self.get_stats(a.first().cloned().unwrap_or(json!(1))),
            "clear_stats" => self.clear_stats(),
            "set_stats_enabled" => self.set_stats_enabled(boolean(a, 0, false)),
            "get_analytics" => self.get_analytics(a.first().cloned().unwrap_or(json!(14)), arg(a, 1)),
            "get_tune_suggestions" => self.get_tune_suggestions(),

            "load_settings" => self.load_settings(),
            "save_settings" => {
                let mut settings = arg(a, 0).clone();
                if let Some(patch) = settings.as_object_mut() {
                    // The restore records and the typing switch are the app's, never the page's.
                    patch.remove("writing");
                    patch.remove("typing");
                }
                self.save_settings(&settings)
            }
            "settings_info" => {
                let p = self.settings.path();
                json!({"ok": true, "path": p.display().to_string(), "exists": p.exists()})
            }
            "reveal_settings" => self.reveal_settings(),

            "get_auto_update" => self.get_auto_update(),
            "set_auto_update" => self.set_auto_update(boolean(a, 0, false)),
            "check_update" => self.updater.check_update(),
            "update_progress" => self.updater.update_progress(),
            "apply_update" => self.updater.apply_update_args(a),
            // app_web._report_update_health: only an installed macOS build writes the marker.
            "report_ui_ready" => json!({"ok": true, "healthy": self.updater.macos_note_healthy()}),

            "tray_sync" => crate::tray::merge_tray_state(&mut self.tray_state.lock().unwrap(), arg(a, 0)),
            "get_tray_prefs" => json!({
                "ok": true, "supported": self.tray_supported.load(Ordering::SeqCst),
                "startMinimized": crate::tray::start_minimized_pref(self.load_settings_value().as_ref()),
            }),
            "set_start_minimized" => {
                let on = boolean(a, 0, false);
                let mut m = Map::new();
                m.insert(crate::tray::PREF_KEY.into(), json!(on));
                match self.save_patch(m) {
                    Ok(()) => json!({"ok": true, "startMinimized": on}),
                    Err(e) => fail(e),
                }
            }

            other => self.call_games(other, a)
                .or_else(|| self.call_gamepad(other, a))
                .or_else(|| self.call_advanced(other, a))
                .or_else(|| self.call_overlays(other, a))
                .or_else(|| self.call_typing(other, a))
                .or_else(|| self.call_backup(other, a))
                .unwrap_or_else(|| fail(format!("unknown bridge method {other}"))),
        }
    }

    pub(crate) fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }
}

/// The page-side shim: `window.pywebview.api.<method>(...args)` -> Promise,
/// carried over wry IPC, then `pywebviewready` once the DOM exists.
pub fn shim_script() -> String {
    format!("{}
{UI_READY_PROBE_JS}", shim_for(&all_methods()))
}

/// `app_web._ui_is_up` + `_report_update_health`: once React has mounted into #root and the
/// bridge exists (checked every second, 30 times), tell the host the UI is up. The host
/// writes the macOS healthy marker only then, so a blank window gets rolled back.
const UI_READY_PROBE_JS: &str = r#"(() => {
  let tries = 0;
  const t = setInterval(() => {
    const root = document.getElementById('root');
    if (window.React && window.pywebview && window.pywebview.api && root && root.children.length > 0) {
      clearInterval(t);
      window.pywebview.api.report_ui_ready();
    } else if (++tries >= 30) {
      clearInterval(t);
    }
  }, 1000);
})();"#;

/// The shim for any method list (the main page, the tray mini panel).
pub fn shim_for(methods: &[&str]) -> String {
    let methods = serde_json::to_string(methods).unwrap();
    format!(
        r#"(() => {{
  if (window.pywebview && window.pywebview.__aether) return;
  const pending = new Map();
  let seq = 0;
  window.__aetherReply = (id, payload) => {{
    const p = pending.get(id);
    if (!p) return;
    pending.delete(id);
    p(payload);
  }};
  const call = (name) => (...args) => new Promise((resolve) => {{
    const id = ++seq;
    pending.set(id, resolve);
    window.ipc.postMessage(JSON.stringify({{ id, method: name, args }}));
  }});
  const api = {{}};
  for (const m of {methods}) api[m] = call(m);
  window.pywebview = {{ api, __aether: true }};
  const ready = () => window.dispatchEvent(new Event('pywebviewready'));
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', ready);
  else ready();
}})();"#
    )
}

/// Keys go to the board, not to the page, except in text fields (app_web.py
/// NATIVE_JS): the page must not scroll or trigger shortcuts while you type
/// on the keyboard you are configuring.
pub const KEY_SUPPRESSION_JS: &str = r#"(() => {
  function isEditable(el) {
    return !!el && !!el.closest && !!el.closest('input, textarea, select, [contenteditable="true"]');
  }
  ['keydown', 'keyup', 'keypress'].forEach(type => {
    window.addEventListener(type, e => {
      if (!isEditable(e.target)) { e.preventDefault(); e.stopImmediatePropagation(); }
    }, true);
  });
})();"#;

#[cfg(test)]
pub(crate) mod testkit;
#[cfg(test)]
mod tests;
