//! Where the Windows installer is downloaded, and how it is held until it has started.
//!
//! Each download gets a new randomly named folder under `%LOCALAPPDATA%\AetherHE\updates`.
//! The finished file is hashed again through a handle that denies write and delete, and that
//! handle stays open across the launch (`open_verified` in `aether-host/src/gamepad.rs`).
//! This narrows the swap window but does not close it: the handle goes when the app exits,
//! while the installer may still be waiting at the UAC prompt and read its file again by
//! path. Closing that needs a signed installer.

use std::collections::hash_map::RandomState;
use std::fs::{self, File};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use sha2::{Digest, Sha256};

const PREFIX: &str = "u-";
const TAG_LEN: usize = 32;

fn updates_dir(local_data_dir: &Path) -> PathBuf {
    local_data_dir.join("AetherHE").join("updates")
}

/// 64 bits of SipHash under a key the standard library seeds from the OS.
fn random_u64() -> u64 {
    RandomState::new().build_hasher().finish()
}

/// Create and return a new, empty, randomly named download folder.
pub(crate) fn create(local_data_dir: &Path) -> io::Result<PathBuf> {
    let base = updates_dir(local_data_dir);
    fs::create_dir_all(&base)?;
    // Resolve junctions now: the path that is verified and launched must not run through
    // a link that can be pointed somewhere else afterwards.
    let base = plain_path(fs::canonicalize(&base)?);
    loop {
        let dir = base.join(format!("{PREFIX}{:016x}{:016x}", random_u64(), random_u64()));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
}

/// `canonicalize` answers `\\?\C:\...` on Windows; installers expect `C:\...`.
fn plain_path(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

/// Remove the folders earlier runs left behind. Best effort: only names this module makes,
/// never links, and a file still in use is left for the next start.
pub(crate) fn clean(local_data_dir: &Path) {
    let Ok(entries) = fs::read_dir(updates_dir(local_data_dir)) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let ours = name
            .to_str()
            .and_then(|n| n.strip_prefix(PREFIX))
            .is_some_and(|t| t.len() == TAG_LEN && t.bytes().all(|b| b.is_ascii_hexdigit()));
        if ours && entry.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Open `path` denying write and delete to everyone else (Windows: share mode
/// `FILE_SHARE_READ` only) and check its SHA-256 through that handle. Hold the returned
/// handle until the launch has returned.
pub(crate) fn open_verified(path: &Path, expected_sha256: &str) -> Result<File, String> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(1); // FILE_SHARE_READ: no FILE_SHARE_WRITE, no FILE_SHARE_DELETE
    }
    // A virus scanner can have a just-written executable open for a moment.
    let mut attempt = 0;
    let mut file = loop {
        match opts.open(path) {
            Ok(f) => break f,
            Err(_) if attempt < 10 => {
                attempt += 1;
                thread::sleep(Duration::from_millis(200));
            }
            Err(e) => return Err(format!("could not open the downloaded installer: {e}")),
        }
    };
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) => return Err(format!("could not read the downloaded installer: {e}")),
        }
    }
    if !crate::hex_lower(&hasher.finalize()).eq_ignore_ascii_case(expected_sha256) {
        return Err("the downloaded installer changed on disk".into());
    }
    Ok(file)
}
