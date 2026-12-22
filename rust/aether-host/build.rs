//! Pins the SHA-256 of `vendor/ViGEmBus_Setup.exe` into the binary.
//!
//! The file is looked up the way `installer-rust.iss` stages it: `vendor\` at
//! the repository root (two levels above this crate). Present at build time ->
//! its digest is emitted as `AETHER_VIGEMBUS_SHA256`; absent -> nothing is
//! pinned (the build does not fail) and `install_vigembus` refuses at run time.
use sha2::{Digest, Sha256};
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let file = manifest.join("..").join("..").join("vendor").join("ViGEmBus_Setup.exe");
    println!("cargo:rerun-if-changed={}", file.display());
    println!("cargo:rerun-if-changed=build.rs");
    if let Ok(bytes) = std::fs::read(&file) {
        let hex: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
        println!("cargo:rustc-env=AETHER_VIGEMBUS_SHA256={hex}");
    }
}
