//! Where the original-state backups live, and the gate that takes the first one.
//!
//! Layout, under the user data folder (never anywhere else, never sent anywhere):
//! `backups/<board slug>[-<8 hex of sha256(serial)>]/original.json` and `safety-<unix ms>.json`.
//! A file is written to a temp name, synced, then hard-linked into place, so an existing file is never replaced
//! (the original is never overwritten, a safety copy never clobbers another) and a crash never leaves a
//! half-written file under a real name. Each file stores the SHA-256 of its state, checked on every load.
//!
//! Backups can hold macro events (typed text) and key bindings. Nothing here logs contents; errors name paths,
//! tables and counts only.

use aether_device::backup::{DeviceState, STATE_VERSION};
use aether_device::guarded::WriteGate;
use aether_device::{DResult, Driver, DriverError, KeyMap};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub const ORIGINAL_FILE: &str = "original.json";
const FILE_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Original,
    Safety,
}

/// One file on disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stored {
    pub file_version: u32,
    pub kind: Kind,
    /// Board registry slug.
    pub board: String,
    pub created_unix_ms: u64,
    pub app_version: String,
    /// Plain-words remarks (a pending undo record existed when this was taken, ...). No contents.
    pub notes: Vec<String>,
    /// Hex SHA-256 of `state` (see [`DeviceState::hash`]).
    pub sha256: String,
    pub state: DeviceState,
}

impl Stored {
    pub fn new(kind: Kind, board: &str, notes: Vec<String>, state: DeviceState) -> Self {
        Self {
            file_version: FILE_VERSION,
            kind,
            board: board.to_string(),
            created_unix_ms: now_ms(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            notes,
            sha256: state.hash(),
            state,
        }
    }
}

#[derive(Debug)]
pub enum StoreError {
    /// The file exists but cannot be trusted (unparseable, wrong version, hash mismatch).
    Damaged { path: PathBuf, why: String },
    /// The target file already exists; nothing was written.
    Exists(PathBuf),
    Io(PathBuf, std::io::Error),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Damaged { path, why } => write!(f, "{} is damaged ({why})", path.display()),
            Self::Exists(p) => write!(f, "{} already exists", p.display()),
            Self::Io(p, e) => write!(f, "{}: {e}", p.display()),
        }
    }
}

impl std::error::Error for StoreError {}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// A summary of a stored file for the UI (no contents).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub file: String,
    pub created: u64,
    pub hash: String,
    pub tables: usize,
    pub macros: usize,
    pub notes: Vec<String>,
}

impl Summary {
    pub fn of(file: &str, s: &Stored) -> Self {
        let macros = s
            .state
            .tables
            .iter()
            .filter(|(name, t)| {
                name.starts_with("macro.") && !t.0.iter().all(|&b| b == 0xFF) && !t.0.iter().all(|&b| b == 0)
            })
            .count();
        Self {
            file: file.to_string(),
            created: s.created_unix_ms,
            hash: s.sha256.chars().take(12).collect(),
            tables: s.state.tables.len(),
            macros,
            notes: s.notes.clone(),
        }
    }
}

pub struct BackupStore {
    root: PathBuf,
}

impl BackupStore {
    pub fn new(user_data_dir: &Path) -> Self {
        Self { root: user_data_dir.join("backups") }
    }

    /// The folder of one board. The serial (when the board has one) only enters as a short hash, so two boards
    /// of one model keep separate originals and the serial itself is not written to a path.
    pub fn board_dir(&self, slug: &str, serial: Option<&str>) -> PathBuf {
        let safe: String = slug
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        let name = match serial.filter(|s| !s.is_empty()) {
            Some(s) => {
                let h = Sha256::digest(s.as_bytes());
                format!("{safe}-{:02x}{:02x}{:02x}{:02x}", h[0], h[1], h[2], h[3])
            }
            None => safe,
        };
        self.root.join(name)
    }

    fn read(&self, path: &Path) -> Result<Option<Stored>, StoreError> {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(StoreError::Io(path.to_path_buf(), e)),
        };
        let damaged = |why: String| StoreError::Damaged { path: path.to_path_buf(), why };
        let stored: Stored = serde_json::from_str(&text).map_err(|e| damaged(format!("not readable: {e}")))?;
        if stored.file_version != FILE_VERSION || stored.state.version != STATE_VERSION {
            return Err(damaged("unknown file version".into()));
        }
        if stored.sha256 != stored.state.hash() {
            return Err(damaged("its checksum does not match".into()));
        }
        Ok(Some(stored))
    }

    /// `Ok(None)`: there is no original yet. `Err(Damaged)`: there is one and it cannot be trusted.
    pub fn load_original(&self, dir: &Path) -> Result<Option<Stored>, StoreError> {
        self.read(&dir.join(ORIGINAL_FILE))
    }

    /// Write `stored` as `file` in `dir`, never replacing an existing file.
    fn write_new(&self, dir: &Path, file: &str, stored: &Stored) -> Result<(), StoreError> {
        let target = dir.join(file);
        let io = |p: &Path, e| StoreError::Io(p.to_path_buf(), e);
        fs::create_dir_all(dir).map_err(|e| io(dir, e))?;
        if target.exists() {
            return Err(StoreError::Exists(target));
        }
        let text = serde_json::to_vec_pretty(stored).map_err(|e| io(&target, std::io::Error::other(e)))?;
        let tmp = dir.join(format!(".{file}.{}.tmp", std::process::id()));
        let write = || -> std::io::Result<()> {
            let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).open(&tmp)?;
            f.write_all(&text)?;
            f.sync_all()
        };
        if let Err(e) = write() {
            let _ = fs::remove_file(&tmp);
            return Err(io(&tmp, e));
        }
        // A hard link fails when the target exists (it never replaces).
        let linked = fs::hard_link(&tmp, &target);
        let result = match linked {
            Ok(()) => Ok(()),
            Err(_) if target.exists() => Err(StoreError::Exists(target.clone())),
            // No hard links (FAT / exFAT): create the target exclusively, so it still can never replace a file.
            Err(_) => self.write_exclusive(&target, &text),
        };
        let _ = fs::remove_file(&tmp);
        result?;
        // Read it back: what is on disk must be what we meant to store.
        match self.read(&target)? {
            Some(back) if &back == stored => Ok(()),
            _ => Err(StoreError::Damaged { path: target, why: "it did not read back as written".into() }),
        }
    }

    fn write_exclusive(&self, target: &Path, text: &[u8]) -> Result<(), StoreError> {
        let mut f = match fs::OpenOptions::new().write(true).create_new(true).open(target) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(StoreError::Exists(target.to_path_buf())),
            Err(e) => return Err(StoreError::Io(target.to_path_buf(), e)),
        };
        if let Err(e) = f.write_all(text).and_then(|()| f.sync_all()) {
            drop(f);
            let _ = fs::remove_file(target); // we created it a moment ago: a partial file must not stay
            return Err(StoreError::Io(target.to_path_buf(), e));
        }
        Ok(())
    }

    pub fn save_original(&self, dir: &Path, stored: &Stored) -> Result<(), StoreError> {
        self.write_new(dir, ORIGINAL_FILE, stored)
    }

    /// A safety copy, named by its time; the name is bumped when two land in the same millisecond.
    pub fn save_safety(&self, dir: &Path, stored: &Stored) -> Result<String, StoreError> {
        let mut ms = stored.created_unix_ms;
        loop {
            let file = format!("safety-{ms}.json");
            match self.write_new(dir, &file, stored) {
                Err(StoreError::Exists(_)) => ms += 1,
                other => return other.map(|()| file),
            }
        }
    }

    /// Safety copies, newest first. A damaged one is skipped.
    pub fn list_safety(&self, dir: &Path) -> Vec<(String, Stored)> {
        let mut out: Vec<(String, Stored)> = Vec::new();
        let Ok(rd) = fs::read_dir(dir) else { return out };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("safety-") && name.ends_with(".json") {
                if let Ok(Some(s)) = self.read(&e.path()) {
                    out.push((name, s));
                }
            }
        }
        out.sort_by(|a, b| b.1.created_unix_ms.cmp(&a.1.created_unix_ms).then(b.0.cmp(&a.0)));
        out
    }
}

/// Takes the original backup before the first write of a session (and of every later one until it exists).
pub struct OriginalGate {
    store: Arc<BackupStore>,
    dir: PathBuf,
    board: String,
    km: Option<Arc<KeyMap>>,
    /// Remarks for the snapshot: undo records that were on disk when it was taken (D4).
    notes: Box<dyn Fn() -> Vec<String> + Send + Sync>,
    have: AtomicBool,
    taking: Mutex<()>,
    /// Why the last first write was refused (for `backup_status`).
    refused: Mutex<Option<String>>,
}

impl OriginalGate {
    pub fn new(
        store: Arc<BackupStore>,
        dir: PathBuf,
        board: &str,
        km: Option<Arc<KeyMap>>,
        notes: Box<dyn Fn() -> Vec<String> + Send + Sync>,
    ) -> Self {
        Self {
            store,
            dir,
            board: board.to_string(),
            km,
            notes,
            have: AtomicBool::new(false),
            taking: Mutex::new(()),
            refused: Mutex::new(None),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn refusal(&self) -> Option<String> {
        self.refused.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn refuse(&self, why: String) -> DriverError {
        *self.refused.lock().unwrap_or_else(|e| e.into_inner()) = Some(why.clone());
        DriverError::Failed(why)
    }

    /// Make sure the original exists (taking it if not). Called before every write.
    pub fn ensure_original(&self, inner: &dyn Driver) -> DResult<()> {
        if self.have.load(Ordering::SeqCst) {
            return Ok(());
        }
        let _taking = self.taking.lock().unwrap_or_else(|e| e.into_inner());
        if self.have.load(Ordering::SeqCst) {
            return Ok(());
        }
        match self.store.load_original(&self.dir) {
            Ok(Some(_)) => return self.mark_have(),
            Ok(None) => {}
            Err(e) => {
                return Err(self.refuse(format!(
                    "Nothing was written to the keyboard: the saved original settings are damaged ({e}). \
                     Move that file away to let Aether save a new one."
                )))
            }
        }
        let Some(km) = self.km.as_ref() else {
            return Err(self.refuse(
                "Nothing was written to the keyboard: its original settings could not be saved because this board has no key map loaded."
                    .into(),
            ));
        };
        let state = inner.capture_state(km).map_err(|e| {
            self.refuse(format!(
                "Nothing was written to the keyboard: its original settings could not be saved first ({e}). Try again; if it keeps failing, unplug and replug the keyboard."
            ))
        })?;
        let stored = Stored::new(Kind::Original, &self.board, (self.notes)(), state);
        match self.store.save_original(&self.dir, &stored) {
            Ok(()) => {}
            // Someone else saved one between our check and now: theirs is the original.
            Err(StoreError::Exists(_)) => {}
            Err(e) => {
                return Err(self.refuse(format!(
                    "Nothing was written to the keyboard: its original settings could not be saved ({e})."
                )))
            }
        }
        self.mark_have()
    }

    fn mark_have(&self) -> DResult<()> {
        self.have.store(true, Ordering::SeqCst);
        *self.refused.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(())
    }
}

impl WriteGate for OriginalGate {
    fn before_write(&self, _what: &'static str, inner: &dyn Driver) -> DResult<()> {
        // A board with no capture (MINI 60, magnet, inert) is not guarded (D3).
        if !inner.supports("original_backup") {
            return Ok(());
        }
        self.ensure_original(inner)
    }
}
