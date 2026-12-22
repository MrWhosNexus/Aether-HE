//! settings.json and the user data folder, compatible with the Python build
//! (`boot.user_data_dir`, `Api.load_settings` / `save_settings`).

use serde_json::{Map, Value};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;

/// `%LOCALAPPDATA%\AetherHE` / `~/Library/Application Support/AetherHE` /
/// `$XDG_CONFIG_HOME/AetherHE`, exactly like `boot.user_data_dir()`.
/// `AETHER_DATA_DIR` overrides it for a developer's copy only (testing on a
/// machine with a real install; see `resources::developer_exe`).
pub fn user_data_dir() -> PathBuf {
    let developer = std::env::current_exe()
        .is_ok_and(|exe| crate::resources::developer_exe(&exe, cfg!(debug_assertions)));
    if let Some(d) = std::env::var_os("AETHER_DATA_DIR").filter(|_| developer) {
        return PathBuf::from(d);
    }
    let home = || std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let root = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(home)
    } else if cfg!(target_os = "macos") {
        home().join("Library").join("Application Support")
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
            .unwrap_or_else(|| home().join(".config"))
    };
    root.join("AetherHE")
}

pub struct Settings {
    dir: PathBuf,
    lock: Mutex<()>,
}

impl Settings {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, lock: Mutex::new(()) }
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join("settings.json")
    }

    /// `Ok(None)` when there is no file yet (Python returns `settings: null`).
    pub fn load(&self) -> io::Result<Option<Value>> {
        match fs::read_to_string(self.path()) {
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Shallow top-level merge, like Python: keys the caller does not send
    /// survive. A missing file (or an empty one) counts as empty; a file that
    /// cannot be read, is not valid JSON, or is not an object is an error and
    /// is left untouched (writing over it would drop what it holds, such as
    /// the typing assist's undo records). Written atomically (temp file +
    /// rename). The first write of a run keeps a one-time backup of the
    /// Python-era file next to it (`settings.json.pre-rust`).
    pub fn merge(&self, patch: &Map<String, Value>) -> io::Result<PathBuf> {
        let _g = self.lock.lock().unwrap();
        fs::create_dir_all(&self.dir)?;
        let path = self.path();
        let existing = match fs::read_to_string(&path) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let mut merged = match existing.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            None => Map::new(),
            Some(text) => match serde_json::from_str::<Value>(text) {
                Ok(Value::Object(m)) => m,
                Ok(_) => {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "settings.json is not a JSON object; not overwritten"))
                }
                Err(e) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("settings.json is not valid JSON ({e}); not overwritten"),
                    ))
                }
            },
        };
        if let Some(text) = &existing {
            let backup = self.dir.join("settings.json.pre-rust");
            if !backup.exists() {
                fs::write(&backup, text)?;
            }
        }
        for (k, v) in patch {
            merged.insert(k.clone(), v.clone());
        }
        let text = serde_json::to_string_pretty(&Value::Object(merged))
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let tmp = self.dir.join(format!("settings.json.{}.tmp", std::process::id()));
        fs::write(&tmp, text)?;
        fs::rename(&tmp, &path)?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("aether-store-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn merge_preserves_unowned_keys_and_their_order() {
        let d = tmpdir("merge");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("settings.json"),
                  r#"{"autoUpdate": false, "profiles": [1], "games": {"x": 1}, "future": 7}"#).unwrap();
        let s = Settings::new(d.clone());
        let patch = json!({"profiles": [2], "globals": {"autoConnect": true}});
        s.merge(patch.as_object().unwrap()).unwrap();
        let out = s.load().unwrap().unwrap();
        let keys: Vec<&String> = out.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["autoUpdate", "profiles", "games", "future", "globals"]);
        assert_eq!(out["profiles"], json!([2]));
        assert_eq!(out["future"], json!(7));
        assert!(d.join("settings.json.pre-rust").exists(), "one-time backup");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_corrupt_or_unreadable_file_is_never_overwritten() {
        let d = tmpdir("corrupt");
        fs::create_dir_all(&d).unwrap();
        let s = Settings::new(d.clone());
        for text in ["{not json", "[1, 2]", "null"] {
            fs::write(d.join("settings.json"), text).unwrap();
            let err = s.merge(json!({"a": 1}).as_object().unwrap()).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{text}");
            assert_eq!(fs::read_to_string(d.join("settings.json")).unwrap(), text, "left as it was");
        }
        // Not readable as a file at all (a folder of that name): an error as well, nothing replaced.
        fs::remove_file(d.join("settings.json")).unwrap();
        fs::create_dir(d.join("settings.json")).unwrap();
        assert!(s.merge(json!({"a": 1}).as_object().unwrap()).is_err());
        assert!(d.join("settings.json").is_dir());
        // An empty file holds nothing to lose.
        fs::remove_dir(d.join("settings.json")).unwrap();
        fs::write(d.join("settings.json"), "  \n").unwrap();
        s.merge(json!({"a": 1}).as_object().unwrap()).unwrap();
        assert_eq!(s.load().unwrap().unwrap(), json!({"a": 1}));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn missing_file_loads_as_none() {
        let s = Settings::new(tmpdir("missing"));
        assert!(s.load().unwrap().is_none());
    }
}
