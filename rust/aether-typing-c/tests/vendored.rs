//! What is built is what is pinned: the packed files against packed/assets.sha256, and the C against the hashes in
//! third_party/makes_sense/UPSTREAM.md.
#![cfg(any(windows, target_os = "macos"))]

use std::path::Path;

use sha2::{Digest, Sha256};

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn the_embedded_files_match_their_hashes() {
    let listed: Vec<(&str, &str)> =
        include_str!("../../../third_party/makes_sense/packed/assets.sha256")
            .lines()
            .map(|line| line.split_once("  ").expect("`<sha256>  <name>`"))
            .map(|(hash, name)| (name, hash))
            .collect();
    let built = [
        ("model.bin", hex(aether_typing_c::MODEL)),
        ("words.bin", hex(aether_typing_c::WORDS)),
        ("guard.bin", hex(aether_typing_c::GUARD)),
    ];
    let built: Vec<(&str, &str)> = built
        .iter()
        .map(|(name, hash)| (*name, hash.as_str()))
        .collect();
    assert_eq!(listed, built);
}

#[test]
fn the_c_is_unmodified() {
    let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/makes_sense");
    let pins: Vec<(&str, &str)> = include_str!("../../../third_party/makes_sense/UPSTREAM.md")
        .lines()
        .filter_map(|line| {
            // | `engine/model.c` | `<sha256>` |
            let mut cells = line.split('|').map(|cell| cell.trim().trim_matches('`'));
            let (file, hash) = (cells.nth(1)?, cells.next()?);
            let source = file.ends_with(".c") || file.ends_with(".h");
            (source && hash.len() == 64).then_some((file, hash))
        })
        .collect();
    let mut sources: Vec<String> = ["engine", "keyboard"]
        .iter()
        .flat_map(|dir| {
            std::fs::read_dir(core.join(dir))
                .unwrap()
                .map(move |entry| format!("{dir}/{}", entry.unwrap().file_name().to_string_lossy()))
        })
        .collect();
    sources.sort();
    let mut pinned: Vec<&str> = pins.iter().map(|&(file, _)| file).collect();
    pinned.sort_unstable();
    assert_eq!(sources, pinned, "every source file is pinned");
    for (file, hash) in pins {
        // Upstream's bytes have LF line ends; a Windows checkout may not.
        let text = std::fs::read_to_string(core.join(file))
            .unwrap()
            .replace("\r\n", "\n");
        assert_eq!(hex(text.as_bytes()), hash, "{file}");
    }
}
