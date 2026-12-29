//! Forgotten text does not stay in the core's memory, and erasing it types nothing. No hook, no injected key.
#![cfg(any(windows, target_os = "macos"))]

use aether_typing::{Computer, Engine, KeyEvent, KeyId, Mode, Mods, Origin, Typist};
use aether_typing_c::{model_cache_is_clear, residue};

const KEY_MS: u32 = 120;
const ENTER: KeyId = KeyId::new(0x1C, false);

struct Pc;

impl Computer for Pc {
    fn mods(&self) -> Mods {
        Mods::default()
    }
    fn caps_lock(&self) -> bool {
        false
    }
}

fn open() -> Engine {
    aether_typing_c::open().expect("the embedded model, words and guard open")
}

fn work(engine: &mut Engine, now: u32) {
    for _ in 0..2000 {
        engine.work(now);
    }
}

fn type_text(engine: &mut Engine, text: &str, now: &mut u32) {
    for c in text.bytes() {
        *now += KEY_MS;
        engine.key_char(c, *now);
        work(engine, *now);
    }
}

fn discard(engine: &mut Engine) {
    while engine.output().is_some() {}
}

fn press(typist: &mut Typist, id: KeyId, now: &mut u32) {
    for down in [true, false] {
        *now += KEY_MS / 2;
        typist.key(KeyEvent { id, vk: 0, down }, Origin::Physical, *now, &Pc);
        for _ in 0..50 {
            typist.work(*now, &Pc);
        }
    }
}

/// The position that types the lower-case letter, digit or space `c`.
fn key_of(c: u8) -> KeyId {
    (0..0x40)
        .map(|scan| KeyId::new(scan, false))
        .find(|&id| Typist::typed_char(id, false) == Some(c))
        .expect("a key types it")
}

#[test]
fn the_probe_sees_text_that_is_still_live() {
    let mut engine = open();
    let mut now = 10_000;
    type_text(&mut engine, "my zqxjvk", &mut now);
    assert!(residue(b"zqxjvk"));
    assert!(!model_cache_is_clear());
}

#[test]
fn reset_keys_erases_the_text_and_types_nothing() {
    let mut typist = Typist::new(Some(open()));
    let mut now = 10_000;
    for c in b"4111 zqxjvk qqpassword99 " {
        press(&mut typist, key_of(*c), &mut now);
    }
    assert!(residue(b"qqpassword99"));
    typist.reset_keys(now);
    assert!(typist.drain(&Pc).is_empty());
    for needle in [&b"4111"[..], b"zqxjvk", b"qqpassword99", b"qqpa", b"zqx"] {
        assert!(!residue(needle), "{needle:?} stayed");
    }
    assert!(model_cache_is_clear());
}

#[test]
fn switching_off_erases_a_shown_suggestion_and_the_text() {
    for mode in [Mode::GhostText, Mode::TabOnly] {
        let mut engine = open();
        engine.set_mode(mode);
        discard(&mut engine);
        let mut now = 10_000;
        type_text(&mut engine, "thank you very muc", &mut now);
        work(&mut engine, now + 400);
        discard(&mut engine);
        engine.set_mode(Mode::Off);
        discard(&mut engine);
        assert!(!residue(b"thank"));
        assert!(!residue(b"very"));
        assert!(model_cache_is_clear());
        // Nothing comes later either.
        work(&mut engine, now + 5_000);
        assert_eq!(engine.output(), None);
    }
}

#[test]
fn a_sent_message_is_erased_at_once() {
    let mut typist = Typist::new(Some(open()));
    let mut now = 10_000;
    for c in b"see zqxjvk" {
        press(&mut typist, key_of(*c), &mut now);
    }
    press(&mut typist, ENTER, &mut now);
    assert!(!residue(b"zqxjvk"));
    assert!(!residue(b"see"));
}

#[test]
fn a_character_taken_back_is_erased() {
    let mut engine = open();
    let mut now = 10_000;
    type_text(&mut engine, "ab zqxj", &mut now);
    for _ in 0..4 {
        now += KEY_MS;
        engine.key_backspace(now);
    }
    assert!(!residue(b"zqxj"));
    assert!(!residue(b"z"));
    assert!(residue(b"ab "));
}

#[test]
fn a_misspelled_word_the_fixer_read_is_erased() {
    let mut engine = open();
    let mut now = 10_000;
    type_text(&mut engine, "I will recieve ", &mut now);
    discard(&mut engine);
    now += KEY_MS;
    engine.key_enter(now);
    assert!(!residue(b"recieve"));
    assert!(!residue(b"receive"));
}

#[test]
fn a_dropped_engine_leaves_nothing() {
    let mut engine = open();
    let mut now = 10_000;
    type_text(&mut engine, "zqxjvk", &mut now);
    drop(engine);
    assert!(!residue(b"zqxjvk"));
    assert!(model_cache_is_clear());
}
