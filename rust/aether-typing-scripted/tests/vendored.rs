//! What the scripted build is made of is what is pinned: upstream's `fake_model.c` byte for byte (UPSTREAM.md), and the
//! word list the tests pack.
#![cfg(any(windows, target_os = "macos"))]

mod common;

use sha2::{Digest, Sha256};

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn fake_model_is_upstreams_unmodified() {
    let pinned: String = include_str!("../../../third_party/makes_sense/UPSTREAM.md")
        .lines()
        .find(|line| line.contains("`test/fake_model.c`") && !line.contains('|'))
        .and_then(|line| line.split('`').nth(3))
        .expect("UPSTREAM.md pins test/fake_model.c")
        .to_string();
    // Upstream's bytes have LF line ends; a Windows checkout may not.
    let text = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/makes_sense/test/fake_model.c"),
    )
    .unwrap()
    .replace("\r\n", "\n");
    assert_eq!(hex(text.as_bytes()), pinned);
}

/// `tests/fixtures/make_words.py` writes these bytes; this is what it wrote.
#[test]
fn the_test_word_list_is_the_one_the_packer_wrote() {
    assert_eq!(
        hex(common::WORDS),
        "91313795e5816ab73917655a2496ea9331a404305da2ef9ee9625763080d68da"
    );
    // and the core reads it, with both guards
    drop(common::open_engine(common::quiet_guard()));
    drop(common::open_engine(common::hostile_guard()));
}
