//! Port of gamepad.py's Windows path: the key -> gamepad mapping model, the
//! depth -> pad-state maths, the ~120 Hz capture loop and the JSON status
//! shapes app_web.py builds around it. The virtual pad itself sits behind
//! [`Pad`]/[`PadBackend`]; only [`VigemBackend`] touches ViGEmBus.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::Platform;

/// A comfortable hard press only reaches ~3.4 mm; rest noise is below ~0.15 mm.
pub const MAX_TRAVEL_MM: f64 = 3.4;
pub const TRAVEL_FLOOR_MM: f64 = 0.15;

pub const MACOS_UNSUPPORTED_REASON: &str = "macOS has no virtual-gamepad path available to this app. The system API (CoreHID HIDVirtualDevice, macOS 15+) requires Apple's restricted com.apple.developer.hid.virtual.device entitlement, which is granted only by individual request to Apple and requires a paid Developer Program membership plus notarized signing. Without it the API refuses; claiming it without a provisioning profile gets the process killed. Nothing to install.";

/// Backend name reported to the UI (the Python backend id, kept for the UI).
pub const BACKEND_NAME: &str = "vgamepad";

pub const STICK_AXES: [&str; 4] = ["LX", "LY", "RX", "RY"];
pub const TRIG_AXES: [&str; 2] = ["LT", "RT"];
pub const BTN_AXES: [&str; 6] = ["BTN_A", "BTN_B", "BTN_X", "BTN_Y", "BTN_LB", "BTN_RB"];
pub const KNOWN_AXES: [&str; 12] =
    ["LX", "LY", "RX", "RY", "LT", "RT", "BTN_A", "BTN_B", "BTN_X", "BTN_Y", "BTN_LB", "BTN_RB"];

/// XUSB button bits.
fn button_bit(axis: &str) -> u16 {
    match axis {
        "BTN_A" => 0x1000,
        "BTN_B" => 0x2000,
        "BTN_X" => 0x4000,
        "BTN_Y" => 0x8000,
        "BTN_LB" => 0x0100,
        _ => 0x0200, // BTN_RB
    }
}

/// One physical key's depth onto one gamepad control.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyMap {
    /// Design code ("A", "Space", ...).
    pub key: String,
    pub axis: String,
    /// +1/-1, meaningful for stick axes.
    pub direction: i64,
    /// Depth past which a digital button counts as pressed.
    pub threshold_mm: f64,
}

impl KeyMap {
    pub fn new(key: &str, axis: &str, direction: i64, threshold_mm: f64) -> Self {
        KeyMap { key: key.into(), axis: axis.into(), direction, threshold_mm }
    }
}

pub fn default_driving_map() -> Vec<KeyMap> {
    vec![
        KeyMap::new("A", "LX", -1, 1.5),
        KeyMap::new("D", "LX", 1, 1.5),
        KeyMap::new("W", "RT", 1, 1.5),
        KeyMap::new("S", "LT", 1, 1.5),
        KeyMap::new("Space", "BTN_A", 1, 1.0),
    ]
}

/// The pad as vgamepad's float API sees it (already clamped).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PadState {
    pub lx: f64,
    pub ly: f64,
    pub rx: f64,
    pub ry: f64,
    pub lt: f64,
    pub rt: f64,
    pub buttons: u16,
}

/// What goes to the driver (vgamepad's `*_float` -> integer conversion).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PadFrame {
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub thumb_lx: i16,
    pub thumb_ly: i16,
    pub thumb_rx: i16,
    pub thumb_ry: i16,
}

impl PadState {
    /// Sticks `int(v * 32767)`, triggers `int(v * 255)` (truncating).
    pub fn to_frame(&self) -> PadFrame {
        PadFrame {
            buttons: self.buttons,
            left_trigger: (self.lt * 255.0) as u8,
            right_trigger: (self.rt * 255.0) as u8,
            thumb_lx: (self.lx * 32767.0) as i16,
            thumb_ly: (self.ly * 32767.0) as i16,
            thumb_rx: (self.rx * 32767.0) as i16,
            thumb_ry: (self.ry * 32767.0) as i16,
        }
    }
}

/// `_VgamepadPad.update` maths: accumulate analog values over the mappings,
/// press/release buttons in mapping order, clamp. `depth(key)` is mm.
pub fn compute_state(mappings: &[KeyMap], depth: &dyn Fn(&str) -> f64, max_travel: f64) -> PadState {
    let mut s = PadState::default();
    for m in mappings {
        let d = depth(&m.key).max(0.0).min(max_travel);
        let span = (max_travel - TRAVEL_FLOOR_MM).max(0.001);
        let frac = ((d - TRAVEL_FLOOR_MM) / span).max(0.0).min(1.0);
        let a = m.axis.as_str();
        if STICK_AXES.contains(&a) {
            let v = m.direction as f64 * frac;
            match a {
                "LX" => s.lx += v,
                "LY" => s.ly += v,
                "RX" => s.rx += v,
                _ => s.ry += v,
            }
        } else if TRIG_AXES.contains(&a) {
            if a == "LT" {
                s.lt += frac;
            } else {
                s.rt += frac;
            }
        } else if BTN_AXES.contains(&a) {
            let bit = button_bit(a);
            if d >= m.threshold_mm {
                s.buttons |= bit;
            } else {
                s.buttons &= !bit;
            }
        }
    }
    let c = |x: f64| x.max(-1.0).min(1.0);
    s.lx = c(s.lx);
    s.ly = c(s.ly);
    s.rx = c(s.rx);
    s.ry = c(s.ry);
    s.lt = s.lt.max(0.0).min(1.0);
    s.rt = s.rt.max(0.0).min(1.0);
    s
}

// ---- the pad behind a trait ----

/// One plugged-in virtual pad. Dropping it unplugs it.
pub trait Pad: Send {
    fn update(&mut self, frame: &PadFrame) -> Result<(), String>;
}

pub trait PadBackend: Send + Sync {
    /// Plug in a new virtual Xbox 360 pad.
    fn create(&self) -> Result<Box<dyn Pad>, String>;
    /// Is the driver installed and accepting clients? Must NOT plug a pad in.
    fn probe(&self) -> bool;
    fn installer_path(&self) -> Option<std::path::PathBuf> {
        None
    }
    fn run_installer(&self, _path: &std::path::Path) -> Result<u32, String> {
        Err("ViGEmBus_Setup.exe not bundled with this build".into())
    }
}

#[cfg(windows)]
pub use real::VigemBackend;

#[cfg(windows)]
mod real {
    use super::{Pad, PadBackend, PadFrame};
    use std::os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    };
    use std::path::{Path, PathBuf};
    use vigem_client::{Client, TargetId, XButtons, XGamepad, Xbox360Wired};
    use windows_sys::Win32::{
        Foundation::{ERROR_CANCELLED, WAIT_OBJECT_0},
        System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE},
        UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
    };

    /// ViGEmBus through `vigem-client`. The only code that creates a real pad.
    pub struct VigemBackend;

    struct VigemPad {
        target: Xbox360Wired<Client>,
    }

    impl Pad for VigemPad {
        fn update(&mut self, f: &PadFrame) -> Result<(), String> {
            let g = XGamepad {
                buttons: XButtons(f.buttons),
                left_trigger: f.left_trigger,
                right_trigger: f.right_trigger,
                thumb_lx: f.thumb_lx,
                thumb_ly: f.thumb_ly,
                thumb_rx: f.thumb_rx,
                thumb_ry: f.thumb_ry,
            };
            self.target.update(&g).map_err(|e| format!("{e:?}"))
        }
    }

    impl PadBackend for VigemBackend {
        fn create(&self) -> Result<Box<dyn Pad>, String> {
            let client = Client::connect().map_err(|e| format!("{e:?}"))?;
            let mut target = Xbox360Wired::new(client, TargetId::XBOX360_WIRED);
            target.plugin().map_err(|e| format!("{e:?}"))?;
            target.wait_ready().map_err(|e| format!("{e:?}"))?;
            Ok(Box::new(VigemPad { target }))
        }

        fn probe(&self) -> bool {
            Client::connect().is_ok()
        }

        fn installer_path(&self) -> Option<PathBuf> {
            let exe = std::env::current_exe().ok()?;
            let path = crate::gamepad::VIGEM_INSTALLER_REL.iter().fold(exe.parent()?.to_path_buf(), |p, c| p.join(c));
            path.is_file().then_some(path)
        }

        fn run_installer(&self, path: &Path) -> Result<u32, String> {
            let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            let verb: Vec<u16> = "runas".encode_utf16().chain([0]).collect();
            let args: Vec<u16> = "/quiet /norestart".encode_utf16().chain([0]).collect();
            // All unused fields are null or zero. The buffers live through the call.
            let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
            info.cbSize = std::mem::size_of_val(&info) as u32;
            info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
            info.lpVerb = verb.as_ptr();
            info.lpFile = path.as_ptr();
            info.lpParameters = args.as_ptr();
            info.nShow = 1; // SW_SHOWNORMAL
            if unsafe { ShellExecuteExW(&mut info) } == 0 {
                let error = std::io::Error::last_os_error();
                let detail = match error.raw_os_error() {
                    Some(code) if code as u32 == ERROR_CANCELLED => "cancelled at the UAC prompt".into(),
                    Some(code) => format!("code {code}"),
                    None => error.to_string(),
                };
                return Err(format!("installer launch failed ({detail})"));
            }
            if info.hProcess.is_null() {
                return Err("installer launched but no process handle returned".into());
            }
            // SEE_MASK_NOCLOSEPROCESS transfers ownership of this handle to us.
            let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
            let mut code = 0;
            if unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0
                || unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } == 0
            {
                return Err(format!("could not get installer exit code: {}", std::io::Error::last_os_error()));
            }
            Ok(code)
        }
    }
}

// ---- installer integrity ----

/// Where the exe looks for the bundled driver installer, relative to its own folder
/// (`installer-rust.iss` installs it to `{app}endor`; the installer test reads this).
pub const VIGEM_INSTALLER_REL: [&str; 2] = ["vendor", "ViGEmBus_Setup.exe"];

/// SHA-256 (lowercase hex) of `vendor/ViGEmBus_Setup.exe` as seen by `build.rs`;
/// `None` when the file was absent at build time (nothing is pinned).
pub const PINNED_INSTALLER_SHA256: Option<&str> = option_env!("AETHER_VIGEMBUS_SHA256");

/// The installer, opened so nobody else can write to or delete it, and checked
/// against the pinned digest through that same handle. Hold it until the
/// launch has returned.
pub struct VerifiedInstaller {
    _file: std::fs::File,
}

/// Open `path` denying write and delete to everyone else (Windows: share mode
/// `FILE_SHARE_READ` only), hash it through that handle and compare with
/// `expected` (hex, case-insensitive). `None` means nothing was pinned: refuse.
pub fn open_verified(path: &std::path::Path, expected: Option<&str>) -> Result<VerifiedInstaller, String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let Some(expected) = expected else {
        return Err("ViGEmBus_Setup.exe is not verified: this build pins no installer hash".into());
    };
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(1); // FILE_SHARE_READ: no FILE_SHARE_WRITE, no FILE_SHARE_DELETE
    }
    let mut file = opts.open(path).map_err(|e| format!("could not open the ViGEmBus installer: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) => return Err(format!("could not read the ViGEmBus installer: {e}")),
        }
    }
    let actual: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if !actual.eq_ignore_ascii_case(expected.trim()) {
        return Err("ViGEmBus_Setup.exe does not match the hash pinned in this build; refusing to run it".into());
    }
    Ok(VerifiedInstaller { _file: file })
}

// ---- backend / platform reports ----

/// `gamepad.backend_status()`; `loaded` = a pad backend is compiled in.
pub fn backend_status(platform: Platform, loaded: bool) -> Value {
    if loaded {
        return json!({"backend": BACKEND_NAME, "supported": true, "reason": "", "installable": false});
    }
    match platform {
        Platform::MacOs => json!({"backend": null, "supported": false, "reason": MACOS_UNSUPPORTED_REASON, "installable": false}),
        Platform::Windows => json!({"backend": null, "supported": false,
            "reason": "vgamepad is not installed. Install it plus the ViGEmBus driver to enable the virtual gamepad.",
            "installable": true}),
        _ => json!({"backend": null, "supported": false,
            "reason": "python-evdev is not available, or /dev/uinput is not writable (see 99-uinput.rules; join the 'input' group).",
            "installable": true}),
    }
}

/// `gamepad.platform_capable()`: false only where nothing the user does helps (macOS).
pub fn platform_capable(platform: Platform, loaded: bool) -> bool {
    loaded || platform != Platform::MacOs
}

// ---- the virtual gamepad (VirtualGamepad façade) ----

pub struct VirtualGamepad {
    mappings: Vec<KeyMap>,
    max_travel: f64,
    keys: Vec<String>,
    last_sig: Option<Vec<f64>>,
    pad: Option<Box<dyn Pad>>,
    backend: Arc<dyn PadBackend>,
}

impl VirtualGamepad {
    /// `None`/empty mappings -> the default driving map. Errors are the
    /// Python messages.
    pub fn new(mappings: Option<&[KeyMap]>, backend: Option<&Arc<dyn PadBackend>>, platform: Platform) -> Result<Self, String> {
        let Some(backend) = backend else {
            let hint = match platform {
                Platform::MacOs => return Err(format!("No virtual-gamepad backend available: {MACOS_UNSUPPORTED_REASON}")),
                Platform::Windows => "the ViGEm client is not available in this build, and ViGEmBus must be installed",
                Platform::Linux => "the Linux uinput gamepad is not part of this build",
                Platform::Other => "virtual gamepads are supported on Linux (uinput) and Windows (ViGEmBus) only",
            };
            return Err(format!("No virtual-gamepad backend available: {hint}."));
        };
        let maps: Vec<KeyMap> = match mappings {
            Some(m) if !m.is_empty() => m.to_vec(),
            _ => default_driving_map(),
        };
        let mut bad: Vec<&str> = maps.iter().map(|m| m.axis.as_str()).filter(|a| !KNOWN_AXES.contains(a)).collect();
        bad.sort();
        bad.dedup();
        if !bad.is_empty() {
            return Err(format!("unknown gamepad control(s): {}", bad.join(", ")));
        }
        let mut keys: Vec<String> = maps.iter().map(|m| m.key.clone()).collect();
        keys.sort();
        keys.dedup();
        Ok(VirtualGamepad { mappings: maps, max_travel: MAX_TRAVEL_MM, keys, last_sig: None, pad: None, backend: backend.clone() })
    }

    pub fn mappings(&self) -> &[KeyMap] {
        &self.mappings
    }

    pub fn open(&mut self) -> Result<(), String> {
        let fail = |ex: String| {
            format!("vgamepad failed to create a virtual pad. Make sure ViGEmBus is installed (https://github.com/nefarius/ViGEmBus). [{ex}]")
        };
        let mut pad = self.backend.create().map_err(fail)?;
        pad.update(&PadFrame::default()).map_err(fail)?;
        self.pad = Some(pad);
        self.last_sig = None;
        Ok(())
    }

    pub fn is_open(&self) -> bool {
        self.pad.is_some()
    }

    /// Push the mapped keys' depths (mm, keyed by design code). Nothing is
    /// written when no mapped key moved since the last frame.
    pub fn update(&mut self, depths: &BTreeMap<String, f64>) -> Result<(), String> {
        let Some(pad) = self.pad.as_mut() else { return Ok(()) };
        let sig: Vec<f64> = self.keys.iter().map(|k| depths.get(k).copied().unwrap_or(0.0)).collect();
        if self.last_sig.as_ref() == Some(&sig) {
            return Ok(());
        }
        self.last_sig = Some(sig);
        let st = compute_state(&self.mappings, &|k| depths.get(k).copied().unwrap_or(0.0), self.max_travel);
        pad.update(&st.to_frame())
    }

    /// Reset the pad (zero frame) and unplug it.
    pub fn close(&mut self) {
        if let Some(mut pad) = self.pad.take() {
            let _ = pad.update(&PadFrame::default());
        }
    }
}

// ---- Python-flavoured value coercion for set_gamepad_map ----

fn py_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        other => other.to_string(),
    }
}

fn py_int(v: &Value) -> Result<i64, String> {
    match v {
        Value::Bool(b) => Ok(*b as i64),
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).ok_or_else(|| "cannot convert float to integer".to_string()),
        Value::String(s) => s.trim().replace('_', "").parse::<i64>().map_err(|_| format!("invalid literal for int() with base 10: '{s}'")),
        other => Err(format!("int() argument must be a string, a bytes-like object or a real number, not '{}'", py_type(other))),
    }
}

fn py_float(v: &Value) -> Result<f64, String> {
    match v {
        Value::Bool(b) => Ok(*b as i64 as f64),
        Value::Number(n) => n.as_f64().ok_or_else(|| "float too large".to_string()),
        Value::String(s) => s.trim().parse::<f64>().map_err(|_| format!("could not convert string to float: '{s}'")),
        other => Err(format!("float() argument must be a string or a real number, not '{}'", py_type(other))),
    }
}

/// Parse the bridge's `set_gamepad_map` payload (entries `{key, axis,
/// direction, threshold_mm}`; entries without key or axis are skipped).
pub fn parse_map(mappings: &Value) -> Result<Vec<KeyMap>, String> {
    let items: Vec<Value> = match mappings {
        Value::Null => vec![],
        Value::Array(a) => a.clone(),
        Value::Object(o) => o.keys().map(|k| Value::String(k.clone())).collect(),
        Value::String(s) => s.chars().map(|c| Value::String(c.to_string())).collect(),
        Value::Bool(false) => vec![],
        other => return Err(format!("'{}' object is not iterable", py_type(other))),
    };
    let mut out = Vec::new();
    for m in &items {
        let Some(o) = m.as_object() else { return Err(format!("'{}' object has no attribute 'get'", py_type(m))) };
        if truthy(o.get("key")) && truthy(o.get("axis")) {
            let key = o.get("key").map(py_str).unwrap_or_default();
            let axis = o.get("axis").map(py_str).unwrap_or_else(|| "LX".into());
            let direction = py_int(o.get("direction").unwrap_or(&json!(1)))?;
            let thr = py_float(o.get("threshold_mm").unwrap_or(&json!(1.5)))?;
            out.push(KeyMap { key, axis, direction, threshold_mm: thr });
        }
    }
    Ok(out)
}

// ---- the service (Api.set_gamepad_capture / set_gamepad_map / status) ----

/// What the service needs from the app.
pub struct GamepadHooks {
    /// Claim the shared live reader ("gamepad"); Err aborts the enable.
    pub acquire_reader: Box<dyn Fn() -> Result<(), String> + Send + Sync>,
    /// Release the claim.
    pub release_reader: Box<dyn Fn() + Send + Sync>,
    /// Live travel in mm per device index.
    pub depths: Arc<dyn Fn() -> BTreeMap<usize, f64> + Send + Sync>,
    /// Device index -> design code.
    pub code_of: Arc<dyn Fn(usize) -> Option<String> + Send + Sync>,
}

struct Run {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

pub struct GamepadService {
    platform: Platform,
    backend: Option<Arc<dyn PadBackend>>,
    hooks: GamepadHooks,
    map: Mutex<Option<Vec<KeyMap>>>,
    pad: Arc<Mutex<Option<VirtualGamepad>>>,
    run: Mutex<Option<Run>>,
    vigem_cache: Mutex<Option<bool>>,
    installer_pin: Option<String>,
    tick: Duration,
}

impl GamepadService {
    /// The real service: ViGEmBus on Windows, no backend elsewhere.
    pub fn new(hooks: GamepadHooks) -> Self {
        #[cfg(windows)]
        let backend: Option<Arc<dyn PadBackend>> = Some(Arc::new(VigemBackend));
        #[cfg(not(windows))]
        let backend: Option<Arc<dyn PadBackend>> = None;
        Self::with_backend(Platform::current(), backend, hooks)
    }

    /// Injected platform and backend (tests use a fake pad).
    pub fn with_backend(platform: Platform, backend: Option<Arc<dyn PadBackend>>, hooks: GamepadHooks) -> Self {
        GamepadService {
            platform,
            backend,
            hooks,
            map: Mutex::new(None),
            pad: Arc::new(Mutex::new(None)),
            run: Mutex::new(None),
            vigem_cache: Mutex::new(None),
            installer_pin: PINNED_INSTALLER_SHA256.map(str::to_string),
            tick: Duration::from_secs_f64(1.0 / 120.0),
        }
    }

    /// Test knob: the capture loop period.
    pub fn with_tick(mut self, tick: Duration) -> Self {
        self.tick = tick;
        self
    }

    fn loaded(&self) -> bool {
        self.backend.is_some()
    }

    fn capturing(&self) -> bool {
        self.run.lock().unwrap().as_ref().map(|r| !r.handle.is_finished()).unwrap_or(false)
    }

    fn stop_thread(&self) {
        if let Some(r) = self.run.lock().unwrap().take() {
            r.stop.store(true, Ordering::SeqCst);
            r.handle.thread().unpark();
            let deadline = Instant::now() + Duration::from_millis(700);
            while !r.handle.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            if r.handle.is_finished() {
                let _ = r.handle.join();
            }
        }
    }

    /// `set_gamepad_capture(on)`.
    pub fn set_capture(&self, on: bool) -> Value {
        if !on {
            self.stop_thread();
            if let Some(mut p) = self.pad.lock().unwrap().take() {
                p.close();
            }
            (self.hooks.release_reader)();
            return json!({"ok": true});
        }
        // Open the pad FIRST: it is the thing most likely to fail, and a
        // failure must not leave the analog stream armed on our behalf.
        let r: Result<(), String> = (|| {
            if self.pad.lock().unwrap().is_none() {
                let map = self.map.lock().unwrap().clone();
                let mut vp = VirtualGamepad::new(map.as_deref(), self.backend.as_ref(), self.platform)?;
                vp.open()?;
                *self.pad.lock().unwrap() = Some(vp);
            }
            (self.hooks.acquire_reader)()?;
            if !self.capturing() {
                let stop = Arc::new(AtomicBool::new(false));
                let (pad, depths, code_of, tick, st) =
                    (self.pad.clone(), self.hooks.depths.clone(), self.hooks.code_of.clone(), self.tick, stop.clone());
                let handle = thread::Builder::new()
                    .name("aether-gamepad".into())
                    .spawn(move || gamepad_loop(pad, depths, code_of, tick, st))
                    .map_err(|e| e.to_string())?;
                *self.run.lock().unwrap() = Some(Run { stop, handle });
            }
            Ok(())
        })();
        match r {
            Ok(()) => json!({"ok": true}),
            Err(msg) => {
                if let Some(mut p) = self.pad.lock().unwrap().take() {
                    p.close();
                }
                (self.hooks.release_reader)();
                let need = self.platform == Platform::Windows && self.loaded() && msg.contains("ViGEmBus");
                json!({"ok": false, "error": msg, "needs_vigembus": need})
            }
        }
    }

    /// `set_gamepad_map(mappings)`.
    pub fn set_map(&self, mappings: &Value) -> Value {
        let kms = match parse_map(mappings) {
            Ok(k) => k,
            Err(e) => return json!({"ok": false, "error": e}),
        };
        let mut bad: Vec<&str> = kms.iter().map(|k| k.axis.as_str()).filter(|a| !KNOWN_AXES.contains(a)).collect();
        bad.sort();
        bad.dedup();
        if !bad.is_empty() {
            return json!({"ok": false, "error": format!("unknown gamepad control(s): {}", bad.join(", "))});
        }
        let n = kms.len();
        *self.map.lock().unwrap() = if kms.is_empty() { None } else { Some(kms) };
        if self.pad.lock().unwrap().is_some() {
            // live: reopen with the new capabilities
            let was_on = self.capturing();
            self.set_capture(false);
            if was_on {
                return self.set_capture(true);
            }
        }
        json!({"ok": true, "count": n})
    }

    /// `platform_info()`: side-effect free (never probes the driver).
    pub fn platform_info(&self) -> Value {
        let b = backend_status(self.platform, self.loaded());
        json!({"ok": true, "platform": self.platform.py_name(),
               "gamepad_platform": platform_capable(self.platform, self.loaded()),
               "gamepad_supported": b["supported"], "gamepad_installable": b["installable"], "gamepad_reason": b["reason"]})
    }

    /// Override the pinned installer digest (tests; the build pin is the default).
    pub fn with_installer_pin(mut self, pin: Option<&str>) -> Self {
        self.installer_pin = pin.map(str::to_string);
        self
    }

    fn vigembus_present(&self) -> bool {
        let Some(b) = &self.backend else { return false };
        let mut c = self.vigem_cache.lock().unwrap();
        *c.get_or_insert_with(|| b.probe())
    }

    /// `gamepad_status()`.
    pub fn status(&self) -> Value {
        let b = backend_status(self.platform, self.loaded());
        let win = self.platform == Platform::Windows;
        json!({"ok": true, "capturing": self.capturing(), "evdev": self.loaded(),
               "platform": self.platform.py_name(),
               "supported": b["supported"], "reason": b["reason"], "installable": b["installable"], "backend": b["backend"],
               "vigembus": if win { json!(self.vigembus_present()) } else { Value::Null },
               "can_install_vigembus": win && self.installer_pin.is_some()
                   && self.backend.as_ref().and_then(|b| b.installer_path()).is_some()})
    }

    /// Run the bundled Windows installer and report its exit status.
    pub fn install_vigembus(&self) -> Value {
        if self.platform != Platform::Windows {
            return json!({"ok": false, "error": "ViGEmBus is Windows-only"});
        }
        let Some((backend, path)) = self.backend.as_ref().and_then(|b| b.installer_path().map(|p| (b, p))) else {
            return json!({"ok": false, "error": "ViGEmBus_Setup.exe not bundled with this build"});
        };
        // Verify through a handle that denies write/delete, and keep it open
        // until the launch has returned, so the checked bytes are the run bytes.
        let guard = match open_verified(&path, self.installer_pin.as_deref()) {
            Ok(g) => g,
            Err(error) => return json!({"ok": false, "error": error}),
        };
        let launched = backend.run_installer(&path);
        drop(guard);
        match launched {
            Ok(0) => {
                *self.vigem_cache.lock().unwrap() = None;
                json!({"ok": true, "exit_code": 0, "error": ""})
            }
            Ok(code) => json!({"ok": false, "exit_code": code, "error": format!("installer exited {code}")}),
            Err(error) => json!({"ok": false, "error": error}),
        }
    }
}

impl Drop for GamepadService {
    fn drop(&mut self) {
        self.stop_thread();
        if let Some(mut p) = self.pad.lock().unwrap().take() {
            p.close();
        }
    }
}

fn gamepad_loop(
    pad: Arc<Mutex<Option<VirtualGamepad>>>,
    depths: Arc<dyn Fn() -> BTreeMap<usize, f64> + Send + Sync>,
    code_of: Arc<dyn Fn(usize) -> Option<String> + Send + Sync>,
    tick: Duration,
    stop: Arc<AtomicBool>,
) {
    while !stop.load(Ordering::SeqCst) {
        thread::park_timeout(tick);
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let by_code: BTreeMap<String, f64> = depths().into_iter().filter_map(|(i, mm)| code_of(i).map(|c| (c, mm))).collect();
        let mut g = pad.lock().unwrap();
        if let Some(p) = g.as_mut() {
            if p.update(&by_code).is_err() {
                break; // "gamepad capture stopped"
            }
        }
    }
}
