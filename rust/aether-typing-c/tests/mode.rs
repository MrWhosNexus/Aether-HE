//! `MS_TOGG` (`Typist::toggle`, `choose_mode`) and the two key codes, with the real core.
#![cfg(any(windows, target_os = "macos"))]

use aether_typing::{Computer, KeyId, Mode, Mods, Typist, STATS_KEY, TOGGLE_KEY};

const KEY_MS: u32 = 120;
const PAUSE_MS: u32 = 400;

struct Idle;

impl Computer for Idle {
    fn mods(&self) -> Mods {
        Mods::default()
    }
    fn caps_lock(&self) -> bool {
        false
    }
}

fn ready() -> Typist {
    Typist::new(Some(aether_typing_c::open().expect("the embedded core opens")))
}

fn mode(t: &Typist) -> Mode {
    t.engine().unwrap().mode()
}

/// Type `text` straight into the core and let it work, dropping what it types: the core is then showing or
/// offering a suggestion, as it would be after the user typed it.
fn suggest(t: &mut Typist, text: &str, now: &mut u32) {
    let engine = t.engine_mut().unwrap();
    for c in text.bytes() {
        *now += KEY_MS;
        engine.key_char(c, *now);
    }
    *now += PAUSE_MS;
    for _ in 0..2000 {
        engine.work(*now);
    }
}

#[test]
fn the_keys_are_f13_and_f14() {
    // F13 / F14 by scan code, as Windows maps HID usages 0x68 / 0x69 (what the patched Fn layer sends).
    assert_eq!(TOGGLE_KEY, KeyId::new(0x64, false));
    assert_eq!(STATS_KEY, KeyId::new(0x65, false));
}

#[test]
fn toggle_cycles_ghost_text_tab_only_off() {
    let mut t = ready();
    assert_eq!(mode(&t), Mode::GhostText, "the keyboard starts in ghost text");
    let mut seen = Vec::new();
    for now in [1_000, 2_000, 3_000, 4_000] {
        assert!(t.toggle(now, &Idle).is_empty(), "nothing was shown");
        assert_eq!(t.toggled_at(), Some(now));
        seen.push(mode(&t));
    }
    assert_eq!(seen, [Mode::TabOnly, Mode::Off, Mode::GhostText, Mode::TabOnly]);
}

#[test]
fn a_suggestion_shown_before_is_removed_by_the_toggle() {
    let mut t = ready();
    let mut now = 10_000;
    suggest(&mut t, "i will see you tom", &mut now);
    // The ghost text the core typed is on screen (we dropped its keys, which is fine here: only the removal
    // matters).
    while t.engine_mut().unwrap().output().is_some() {}
    assert!(t.engine().unwrap().showing());

    let batch = t.toggle(now + KEY_MS, &Idle);
    assert!(!batch.is_empty(), "the removal is typed in the same batch");
    assert_eq!(mode(&t), Mode::TabOnly);
    assert!(!t.engine().unwrap().showing());
    assert_eq!(t.engine_mut().unwrap().output(), None, "drained: nothing left for later");
}

#[test]
fn not_ready_only_flashes() {
    let mut t = Typist::new(None);
    assert!(t.toggle(500, &Idle).is_empty());
    assert_eq!(t.toggled_at(), Some(500));
    assert!(t.choose_mode(Mode::TabOnly, 700, &Idle).is_empty());
    assert_eq!(t.toggled_at(), Some(700));
    assert!(t.engine().is_none());
}

#[test]
fn choose_mode_sets_drains_and_flashes() {
    let mut t = ready();
    assert_eq!(t.toggled_at(), None);
    let mut now = 10_000;
    suggest(&mut t, "i will see you tom", &mut now);
    while t.engine_mut().unwrap().output().is_some() {}
    assert!(t.engine().unwrap().showing());

    let batch = t.choose_mode(Mode::Off, now, &Idle);
    assert!(!batch.is_empty());
    assert_eq!(mode(&t), Mode::Off);
    assert_eq!(t.toggled_at(), Some(now));
    assert_eq!(t.engine_mut().unwrap().output(), None);

    // The same mode again still flashes, and has nothing to remove.
    assert!(t.choose_mode(Mode::Off, now + 50, &Idle).is_empty());
    assert_eq!(t.toggled_at(), Some(now + 50));
    // And the next toggle from Off is ghost text.
    t.toggle(now + 100, &Idle);
    assert_eq!(mode(&t), Mode::GhostText);
}
