//! `MS_STAT` with the real model: what it types, in what order, and what the keyboard knows afterwards.
#![cfg(any(windows, target_os = "macos"))]

use std::collections::BTreeSet;

use aether_typing::{Batch, Computer, Mods, Out, Typist, Verdict};

const KEY_MS: u32 = 120;
/// Longer than `KB_PAUSE_MS`.
const PAUSE_MS: u32 = 400;
const BEFORE_TIME: &str = "makes-sense: 64 model steps in ";

struct Pc(Mods);

impl Computer for Pc {
    fn mods(&self) -> Mods {
        self.0
    }
    fn caps_lock(&self) -> bool {
        false
    }
}

const NOTHING_HELD: Pc = Pc(Mods {
    left_shift: false,
    right_shift: false,
    left_ctrl: false,
    right_ctrl: false,
    left_alt: false,
    right_alt: false,
    left_gui: false,
    right_gui: false,
});

fn typist() -> Typist {
    Typist::new(Some(
        aether_typing_c::open().expect("the embedded model, words and guard open"),
    ))
}

/// What a US-layout text field reads from `batch`, with `\u{8}` for Backspace, when the user holds `pc`'s Shift.
fn read(batch: &Batch, pc: &Pc) -> String {
    let mut shift = BTreeSet::new();
    if pc.0.left_shift {
        shift.insert(0x2A);
    }
    if pc.0.right_shift {
        shift.insert(0x36);
    }
    let mut keys_down = BTreeSet::new();
    let mut text = String::new();
    for event in batch {
        assert_eq!(event.vk, 0, "sent by scan code: {event:?}");
        assert!(!event.id.extended, "no key of the report is extended");
        let scan = event.id.scan;
        if matches!(scan, 0x2A | 0x36) {
            if event.down {
                shift.insert(scan);
            } else {
                shift.remove(&scan);
            }
            continue;
        }
        if !event.down {
            assert!(keys_down.remove(&scan), "up without down: {event:?}");
            continue;
        }
        assert!(keys_down.insert(scan), "down twice: {event:?}");
        let (plain, shifted) = match scan {
            0x02..=0x0B => {
                let i = usize::from(scan - 0x02);
                (b"1234567890"[i], b"!@#$%^&*()"[i])
            }
            0x0C => (b'-', b'_'),
            0x0E => {
                assert!(shift.is_empty(), "drain releases the user's modifiers");
                (8, 8)
            }
            0x10..=0x19 => {
                let c = b"qwertyuiop"[usize::from(scan - 0x10)];
                (c, c.to_ascii_uppercase())
            }
            0x1C => (b'\n', b'\n'),
            0x1E..=0x26 => {
                let c = b"asdfghjkl"[usize::from(scan - 0x1E)];
                (c, c.to_ascii_uppercase())
            }
            0x27 => (b';', b':'),
            0x2C..=0x32 => {
                let c = b"zxcvbnm"[usize::from(scan - 0x2C)];
                (c, c.to_ascii_uppercase())
            }
            0x39 => (b' ', b' '),
            _ => panic!("unexpected key {event:?}"),
        };
        text.push(char::from(if shift.is_empty() { plain } else { shifted }));
    }
    assert!(keys_down.is_empty(), "keys left down: {keys_down:?}");
    text
}

/// The milliseconds in a report that starts with `before`.
fn took(report: &str, before: &str) -> u16 {
    let digits = report
        .strip_prefix(before)
        .and_then(|rest| rest.strip_suffix(" ms\n"))
        .unwrap_or_else(|| panic!("not a report: {report:?}"));
    assert_eq!(digits.len(), 5, "{report:?}");
    digits.parse().expect("digits")
}

/// Type `text`, working between keys. What the core typed meanwhile.
fn type_text(typist: &mut Typist, text: &str, now: &mut u32) -> Vec<Out> {
    let engine = typist.engine_mut().expect("ready");
    let mut typed = Vec::new();
    for c in text.bytes() {
        *now += KEY_MS;
        assert_eq!(engine.key_char(c, *now), Verdict::Pass);
        for _ in 0..2000 {
            engine.work(*now);
            typed.extend(std::iter::from_fn(|| engine.output()));
        }
    }
    typed
}

/// Type, then pause until a suggestion is on screen.
fn show_a_suggestion(typist: &mut Typist) {
    let mut now = 10_000;
    type_text(typist, "i will see you tom", &mut now);
    let engine = typist.engine_mut().expect("ready");
    for _ in 0..2000 {
        engine.work(now + PAUSE_MS);
        while engine.output().is_some() {}
    }
    assert!(engine.showing());
}

#[test]
fn the_report_is_typed() {
    let mut typist = typist();
    let batch = typist.type_stats(&NOTHING_HELD);
    took(&read(&batch, &NOTHING_HELD), BEFORE_TIME);
}

#[test]
fn a_suggestion_on_screen_is_removed_before_the_report() {
    let mut typist = typist();
    show_a_suggestion(&mut typist);
    let batch = typist.type_stats(&NOTHING_HELD);
    took(
        &read(&batch, &NOTHING_HELD),
        &format!("\u{8}{BEFORE_TIME}"),
    );
    assert!(!typist.engine().expect("ready").showing());
}

#[test]
fn the_report_does_not_release_a_held_shift() {
    let pc = Pc(Mods {
        left_shift: true,
        ..NOTHING_HELD.0
    });
    let mut typist = typist();
    show_a_suggestion(&mut typist);
    let batch = typist.type_stats(&pc);
    // Backspace goes out with Shift released (`drain`); the report starts with it held again. The colon's own Shift
    // release then lets it go, as `send_string` does on the keyboard.
    took(
        &read(&batch, &pc),
        "\u{8}MAKES_SENSE: 64 model steps in ",
    );
}

#[test]
fn the_report_starts_a_new_line_and_message() {
    let mut typist = typist();
    let mut now = 10_000;
    type_text(&mut typist, "my password is hunter22", &mut now);
    typist.type_stats(&NOTHING_HELD);
    let engine = typist.engine_mut().expect("ready");
    assert_eq!(engine.output(), None);
    // The keyboard typed Enter itself: what was typed before is not held at the next one.
    now += KEY_MS;
    assert_eq!(engine.key_enter(now), Verdict::Pass);
    // The line is known and the model is as the keyboard expects it.
    typist.type_stats(&NOTHING_HELD);
    let typed = type_text(&mut typist, "i will recieve ", &mut now);
    assert_eq!(typed, [Out::Backspace(8), Out::Text("receive ".into())]);
}

#[test]
fn the_report_is_typed_with_the_keyboard_off() {
    let mut typist = typist();
    typist
        .engine_mut()
        .expect("ready")
        .set_mode(aether_typing::Mode::Off);
    let batch = typist.type_stats(&NOTHING_HELD);
    took(&read(&batch, &NOTHING_HELD), BEFORE_TIME);
}

#[test]
fn nothing_is_typed_without_the_model() {
    assert_eq!(Typist::new(None).type_stats(&NOTHING_HELD), Batch::new());
}
