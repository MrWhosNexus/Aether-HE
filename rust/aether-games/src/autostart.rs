//! Launch-on-startup (app_web.py `get_autostart` / `set_autostart`, Windows half) and
//! the `--autostart` / `--minimized` start-hidden rules of tray.py.
//!
//! The Run-key store is a trait ([`RunKeyStore`]); [`WinRegStore`] (Windows only) talks
//! to `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, tests use a fake. Nothing in
//! this crate's tests touches the real registry.
//!
//! How the pieces interplay (as in Python): the Run entry's command always carries
//! `--autostart`. That flag only marks "this is the sign-in launch". Whether that launch
//! shows a window is the Settings toggle `startMinimized` (settings.json), read at
//! start-up by [`start_hidden`]: `--minimized` always hides, the toggle hides only a
//! `--autostart` launch, and a launch from a shortcut always shows the window. Flipping
//! the toggle therefore never rewrites the registry.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Map, Value};

use crate::util::truthy;

pub const AUTOSTART_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const AUTOSTART_NAME: &str = "AetherHE";
pub const AUTOSTART_FLAG: &str = "--autostart";
pub const MINIMIZED_FLAG: &str = "--minimized";
pub const PREF_KEY: &str = "startMinimized";

/// The command Windows should invoke at login: the exe plus `--autostart`.
pub fn autostart_target(exe_path: &str) -> String {
    format!("\"{exe_path}\" {AUTOSTART_FLAG}")
}

/// The Run key's value store. `Ok(None)` = the key or the value does not exist (Python's
/// FileNotFoundError).
pub trait RunKeyStore: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<String>, String>;
    fn set(&self, name: &str, value: &str) -> Result<(), String>;
    /// Deleting a missing value is not an error.
    fn delete(&self, name: &str) -> Result<(), String>;
}

#[cfg(windows)]
pub use win::WinRegStore;

#[cfg(windows)]
mod win {
    use super::{RunKeyStore, AUTOSTART_KEY};
    use std::io::ErrorKind;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};
    use winreg::RegKey;

    /// `HKCU\<subkey>` (default: the Run key). The key must exist, as in Python (it is
    /// never created).
    pub struct WinRegStore {
        subkey: String,
    }

    impl WinRegStore {
        pub fn new() -> WinRegStore {
            WinRegStore { subkey: AUTOSTART_KEY.to_string() }
        }

        pub fn with_subkey(subkey: &str) -> WinRegStore {
            WinRegStore { subkey: subkey.to_string() }
        }
    }

    impl Default for WinRegStore {
        fn default() -> Self {
            WinRegStore::new()
        }
    }

    impl RunKeyStore for WinRegStore {
        fn get(&self, name: &str) -> Result<Option<String>, String> {
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);
            let key = match hkcu.open_subkey_with_flags(&self.subkey, KEY_READ) {
                Ok(k) => k,
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.to_string()),
            };
            match key.get_value::<String, _>(name) {
                Ok(v) => Ok(Some(v)),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.to_string()),
            }
        }

        fn set(&self, name: &str, value: &str) -> Result<(), String> {
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);
            let key = hkcu.open_subkey_with_flags(&self.subkey, KEY_SET_VALUE).map_err(|e| e.to_string())?;
            key.set_value(name, &value).map_err(|e| e.to_string())
        }

        fn delete(&self, name: &str) -> Result<(), String> {
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);
            let key = hkcu.open_subkey_with_flags(&self.subkey, KEY_SET_VALUE).map_err(|e| e.to_string())?;
            match key.delete_value(name) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e.to_string()),
            }
        }
    }
}

/// `get_autostart` / `set_autostart`. `platform` is a `sys.platform` string ("win32",
/// "linux", "darwin"); `command` is what the Run value is set to ([`autostart_target`]).
pub struct Autostart {
    store: Arc<dyn RunKeyStore>,
    platform: String,
    command: String,
}

impl Autostart {
    pub fn new(store: Arc<dyn RunKeyStore>, platform: &str, command: &str) -> Autostart {
        Autostart { store, platform: platform.to_string(), command: command.to_string() }
    }

    /// The build's platform string and, on Windows, the real Run key.
    #[cfg(windows)]
    pub fn system(exe_path: &str) -> Autostart {
        Autostart::new(Arc::new(WinRegStore::new()), "win32", &autostart_target(exe_path))
    }

    fn is_windows(&self) -> bool {
        self.platform.starts_with("win")
    }

    pub fn get_autostart(&self) -> Value {
        if !self.is_windows() {
            // darwin: the LaunchAgent path of Python is not ported (see lib docs).
            return json!({"ok": true, "enabled": false, "supported": false});
        }
        match self.store.get(AUTOSTART_NAME) {
            Ok(Some(cmd)) => json!({"ok": true, "supported": true, "enabled": true, "command": cmd}),
            Ok(None) => json!({"ok": true, "supported": true, "enabled": false}),
            Err(e) => json!({"ok": false, "error": e}),
        }
    }

    /// `on` is the bridge argument (Python truthiness).
    pub fn set_autostart(&self, on: &Value) -> Value {
        if !self.is_windows() {
            return json!({"ok": false, "error": "autostart is Windows and macOS only"});
        }
        let on = truthy(on);
        let r = if on { self.store.set(AUTOSTART_NAME, &self.command) } else { self.store.delete(AUTOSTART_NAME) };
        match r {
            Ok(()) => json!({"ok": true, "enabled": on}),
            Err(e) => json!({"ok": false, "error": e}),
        }
    }
}

// ---------------------------------------------------------------- tray.py rules

/// `--minimized` on the command line: a CLI override on top of the persisted preference.
pub fn wants_minimized(argv: &[String]) -> bool {
    argv.iter().any(|a| a == MINIMIZED_FLAG)
}

/// The Windows sign-in autostart launch (`--autostart`).
pub fn launched_at_login(argv: &[String]) -> bool {
    argv.iter().any(|a| a == AUTOSTART_FLAG)
}

/// Should this launch begin hidden in the tray? `--minimized` always; the Settings
/// toggle only for the sign-in autostart launch. `pref` = [`start_minimized_pref`].
pub fn start_hidden_with(argv: &[String], pref: bool) -> bool {
    wants_minimized(argv) || (launched_at_login(argv) && pref)
}

/// `tray.start_hidden(argv, settings_path)`.
pub fn start_hidden(argv: &[String], settings_path: &Path) -> bool {
    start_hidden_with(argv, start_minimized_pref(settings_path))
}

/// The Settings-tab "Start minimized" toggle, read from settings.json. A missing or
/// corrupt file -> false (a normal, visible launch).
pub fn start_minimized_pref(settings_path: &Path) -> bool {
    let text = match fs::read(settings_path).ok().and_then(|b| String::from_utf8(b).ok()) {
        Some(t) => t,
        None => return false,
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(o)) => o.get(PREF_KEY).map(truthy).unwrap_or(false),
        _ => false,
    }
}

/// Python's `json.dump(data, f, indent=2)`: pretty, ASCII only.
fn dump_pretty_ascii(v: &Value) -> String {
    let pretty = serde_json::to_string_pretty(v).unwrap_or_else(|_| "{}".into());
    let mut out = String::with_capacity(pretty.len());
    for ch in pretty.chars() {
        if ch.is_ascii() {
            out.push(ch);
        } else {
            let mut buf = [0u16; 2];
            for u in ch.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{:04x}", u));
            }
        }
    }
    out
}

/// Merge the preference into settings.json without touching other keys.
pub fn set_start_minimized_pref(settings_path: &Path, on: bool) -> std::io::Result<bool> {
    let mut data: Map<String, Value> = Map::new();
    if let Some(Value::Object(o)) = fs::read(settings_path)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    {
        data = o;
    }
    data.insert(PREF_KEY.into(), Value::Bool(on));
    if let Some(dir) = settings_path.parent() {
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(dir)?;
        }
    }
    fs::write(settings_path, dump_pretty_ascii(&Value::Object(data)))?;
    Ok(on)
}

/// `Api.get_tray_prefs`. `tray_supported` = `tray.backend_supported()` (the Rust tray).
pub fn get_tray_prefs(tray_supported: bool, settings_path: &Path) -> Value {
    json!({"ok": true, "supported": tray_supported, "startMinimized": start_minimized_pref(settings_path)})
}

/// `Api.set_start_minimized`.
pub fn set_start_minimized(settings_path: &Path, on: &Value) -> Value {
    match set_start_minimized_pref(settings_path, truthy(on)) {
        Ok(v) => json!({"ok": true, "startMinimized": v}),
        Err(e) => json!({"ok": false, "error": e.to_string()}),
    }
}
