//! Puts the app icon (`ui/assets/logo.ico`) into the Windows exe.
use std::path::PathBuf;

mod icon_res;

fn main() {
    let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ico = dir.join("..").join("..").join("ui").join("assets").join("logo.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    println!("cargo:rerun-if-changed=icon_res.rs");
    println!("cargo:rerun-if-changed=build.rs");
    let var = |name| std::env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") != "windows" || var("CARGO_CFG_TARGET_ENV") != "msvc" {
        return;
    }
    let bytes = std::fs::read(&ico).unwrap_or_else(|e| panic!("{}: {e}", ico.display()));
    let res = icon_res::from_ico(&bytes).unwrap_or_else(|| panic!("{}: not an icon file", ico.display()));
    let out = PathBuf::from(var("OUT_DIR")).join("icon.res");
    std::fs::write(&out, res).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
