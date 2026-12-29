//! Compile the vendored core (third_party/makes_sense), unmodified, into a static library. Windows and macOS.
//! keyboard.c and model.c are compiled through shim/*_scrub.c, which include them and add the erasing of forgotten
//! text. The packed files are checked against packed/assets.sha256 first: a mismatch fails the build.

use std::path::{Path, PathBuf};

mod verify;

const SOURCES: [&str; 3] = [
    "keyboard/words.c",
    "keyboard/guard.c",
    "keyboard/secrets.c",
];

/// The files `src/lib.rs` embeds.
const PACKED: [&str; 3] = ["model.bin", "words.bin", "guard.bin"];

fn verify_packed(packed: &Path) {
    println!("cargo:rerun-if-changed={}", packed.display());
    let read = |name: &str| {
        let path = packed.join(name);
        std::fs::read(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
    };
    let pins = String::from_utf8_lossy(&read("assets.sha256")).into_owned();
    for name in PACKED {
        if let Err(problem) = verify::check(&pins, name, &read(name)) {
            panic!("packed file check failed: {problem}");
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=verify.rs");
    if !matches!(std::env::var("CARGO_CFG_TARGET_OS").as_deref(), Ok("windows" | "macos")) {
        return;
    }
    let here = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    let core = here.join("../../third_party/makes_sense");
    verify_packed(&core.join("packed"));
    let shim = here.join("shim/msvc_compat.h");
    let scrub = ["shim/keyboard_scrub.c", "shim/model_scrub.c"].map(|file| here.join(file));
    scrub
        .iter()
        .for_each(|file| println!("cargo:rerun-if-changed={}", file.display()));
    println!("cargo:rerun-if-changed={}", shim.display());
    println!("cargo:rerun-if-changed={}", core.join("engine").display());
    println!("cargo:rerun-if-changed={}", core.join("keyboard").display());

    let mut build = cc::Build::new();
    build
        .std("c11")
        .include(core.join("engine"))
        .include(core.join("keyboard"));
    if build.get_compiler().is_like_msvc() {
        build.flag("/utf-8").flag(format!("/FI{}", shim.display()));
        // The two warnings cl /W4 has for keyboard.c, neither a fault. C4996: its strncpy is bounded and terminated on
        // the next line. C4459: the locals and parameters called `chance` and `word` shadow file statics, on purpose.
        build
            .define("_CRT_SECURE_NO_WARNINGS", None)
            .flag("/wd4459");
    } else {
        build.flag("-include").flag(&shim);
    }
    build
        .files(SOURCES.map(|file| core.join(file)))
        .files(scrub)
        .compile("makes_sense");
}
