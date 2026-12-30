//! The same C core as `aether-typing-c`, with upstream's `keyboard/fake_model.c` (vendored unmodified as
//! `third_party/makes_sense/test/fake_model.c`) where `engine/model.c` was. Windows and macOS. Dev only.

use std::path::PathBuf;

/// `engine/model.c` is not here: the scripted model takes its place.
const SOURCES: [&str; 5] = [
    "test/fake_model.c",
    "keyboard/keyboard.c",
    "keyboard/words.c",
    "keyboard/guard.c",
    "keyboard/secrets.c",
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if !matches!(std::env::var("CARGO_CFG_TARGET_OS").as_deref(), Ok("windows" | "macos")) {
        return;
    }
    let here = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    let core = here.join("../../third_party/makes_sense");
    // The same shim as the real build: it is what MSVC needs of the unmodified C.
    let shim = here.join("../aether-typing-c/shim/msvc_compat.h");
    println!("cargo:rerun-if-changed={}", shim.display());
    for dir in ["engine", "keyboard", "test"] {
        println!("cargo:rerun-if-changed={}", core.join(dir).display());
    }

    let mut build = cc::Build::new();
    // fake_model.c includes model.h and symbols.h: engine/ and keyboard/ are on the path, as upstream's host.py has.
    build
        .std("c11")
        .include(core.join("engine"))
        .include(core.join("keyboard"));
    if build.get_compiler().is_like_msvc() {
        build.flag("/utf-8").flag(format!("/FI{}", shim.display()));
        build
            .define("_CRT_SECURE_NO_WARNINGS", None)
            .flag("/wd4459");
    } else {
        build.flag("-include").flag(&shim);
    }
    build
        .files(SOURCES.map(|file| core.join(file)))
        .compile("makes_sense_scripted");
}
