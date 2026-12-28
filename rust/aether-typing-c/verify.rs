//! A packed file against its line in `packed/assets.sha256`. Used by `build.rs`; tested in `tests/asset_hashes.rs`.

use sha2::{Digest, Sha256};

/// `pins` holds `<sha256>  <name>` lines. An `Err` says what is wrong.
pub fn check(pins: &str, name: &str, bytes: &[u8]) -> Result<(), String> {
    let pinned = pins
        .lines()
        .filter_map(|line| line.trim().split_once("  "))
        .find(|&(_, listed)| listed == name)
        .map(|(hash, _)| hash)
        .ok_or_else(|| format!("{name} has no line in assets.sha256"))?;
    let found: String = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if found == pinned {
        Ok(())
    } else {
        Err(format!("{name} has SHA-256 {found}, assets.sha256 pins {pinned}"))
    }
}
