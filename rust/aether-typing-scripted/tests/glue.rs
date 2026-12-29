//! What only the PC has, end to end with the scripted model: the glue of `firmware/qmk/ms_qmk.c` ported in
//! `aether-typing`. Fake key events in (nothing is hooked or injected), a fake computer for the modifiers and Caps
//! Lock, a text field that every event the port sends lands in, in order, and a fake board that the light plans reach.
//!
//! Each test says in its comment which line of `ms_qmk.c` (or which PC difference) it stands for; the table in
//! `docs/typing-assist-behaviour.md` has the same names.
#![cfg(any(windows, target_os = "macos"))]

mod common;

use std::collections::BTreeMap;

use aether_typing::host::Update;
use aether_typing::{
    KeyEvent, KeyId, LightPlan, Mode, Origin, Reaction, Typist, Verdict, STATS_KEY, TOGGLE_KEY,
};
use common::*;

fn typed(id: KeyId, down: bool) -> KeyEvent {
    KeyEvent { id, vk: 0, down }
}

fn typed_tap(id: KeyId) -> Vec<KeyEvent> {
    vec![typed(id, true), typed(id, false)]
}

/// What the user sees, by event: the events the port made itself (`vk == 0`), in order.
fn made_by_the_port(field: &Field) -> Vec<KeyEvent> {
    field.log().into_iter().filter(|e| e.vk == 0).collect()
}

/// A key held down by the user that the port is not told of: as if pressed before it was started.
fn held_unseen(desk: &Desk, ids: &[KeyId]) {
    for &id in ids {
        desk.pc.hold(id, true);
        desk.field.apply(physical(id, true));
    }
}

const RIGHT_ALT: KeyId = KeyId::new(0x38, true);
const RIGHT_CTRL: KeyId = KeyId::new(0x1D, true);
const RIGHT_GUI: KeyId = KeyId::new(0x5C, true);
const RIGHT_SHIFT_EXT: KeyId = KeyId::new(0x36, true);
const NUMPAD_7: KeyId = KeyId::new(0x47, false);

/// `desk` has typed "say hel" and shows "lo" selected (ghost text).
fn showing_say_hel(via: Via) -> Desk {
    let mut desk = Desk::new(via);
    desk.write("say hel", true);
    desk.settle(1000);
    assert_eq!(desk.text(), "say hello");
    assert_eq!(desk.selection(), 2);
    desk
}

// ---- modifiers cleared and restored around typed output (ms_qmk.c drain, 54-79) ---------------------------------

/// `drain` 57-58, 76-77: every output is typed with `clear_mods()` before and `set_mods(mods)` after, for all eight
/// modifier keys, and it wraps each output on its own.
#[test]
fn every_modifier_held_is_let_go_before_each_output_and_pressed_again_after() {
    let mut desk = Desk::new(Via::Typist);
    desk.write("say teh", true);
    desk.now += KEY_MS;
    desk.tap(SPACE);
    let all = [
        LEFT_CTRL,
        LEFT_SHIFT,
        LEFT_ALT,
        LEFT_GUI,
        RIGHT_CTRL,
        RIGHT_SHIFT,
        RIGHT_ALT,
        RIGHT_GUI,
    ];
    held_unseen(&desk, &all);
    let before = desk.field.log_len();
    desk.settle(0);
    // The fix landed whole although every modifier was down on the computer.
    assert_eq!(desk.text(), "say the ");
    assert!(
        desk.field.shortcuts().is_empty(),
        "a typed key met a held modifier"
    );
    assert_eq!(desk.field.held().len(), 8, "the user still holds all eight");
    let sent: Vec<KeyEvent> = desk.field.log()[before..].to_vec();
    assert!(sent.iter().all(|e| e.vk == 0));
    // Two outputs (Backspace over the word, then the word): each is wrapped by its own release and press.
    let released = |at: usize| sent[at..at + 8].iter().all(|e| !e.down);
    let pressed = |at: usize| sent[at..at + 8].iter().all(|e| e.down);
    assert!(
        released(0),
        "the first output starts with all eight released"
    );
    assert!(
        pressed(sent.len() - 8),
        "the last ends with all eight pressed"
    );
    let groups = sent
        .windows(8)
        .enumerate()
        .filter(|&(at, _)| released(at) && (at == 0 || sent[at - 1].down))
        .count();
    assert_eq!(groups, 2, "one release group for each of the two outputs");
    // In the order of a HID report.
    let order: Vec<KeyId> = sent[..8].iter().map(|e| e.id).collect();
    assert_eq!(order, all);
}

/// `drain` 64-68: Shift+Left to select, with the user's own Shift out of the way and back after (the right Shift,
/// realistic: the user keeps Shift down at the pause).
#[test]
fn a_held_right_shift_is_let_go_while_the_suggestion_is_selected_and_pressed_again() {
    let mut desk = Desk::new(Via::Typist);
    desk.write("say hel", true);
    // The user holds the right Shift for a capital that is still to come; the pause makes the suggestion.
    desk.now += KEY_MS;
    desk.press(RIGHT_SHIFT);
    desk.settle(1000);
    assert_eq!(desk.text(), "say hello");
    assert_eq!(desk.selection(), 2);
    assert_eq!(desk.field.held(), vec![RIGHT_SHIFT]);
    let sent = made_by_the_port(&desk.field);
    // The first thing sent for the suggestion is the right Shift going up, the last is it going down again.
    let first_text = sent.iter().position(|e| e.down && e.id == KEY_L).unwrap();
    assert_eq!(sent[first_text - 1], typed(RIGHT_SHIFT, false));
    assert_eq!(*sent.last().unwrap(), typed(RIGHT_SHIFT, true));
}

/// `drain` 62: `send_string` on a US layout types a capital with Shift, and what Shift does not change without it.
#[test]
fn a_capital_in_the_output_is_typed_with_the_shift_it_needs() {
    // After "teh" the fix types "the"; with a capital "Teh" the field must show "The".
    let mut desk = Desk::new(Via::Typist);
    desk.write("Teh ", true);
    assert_eq!(desk.text(), "The ");
    // and nothing is left held on the field's side
    assert!(desk.field.held().is_empty());
}

// ---- held keys and auto-repeat (ms_qmk.c repeated 113-115, ms_qmk_key 120-128) -----------------------------------

/// `repeated`/`ms_qmk_key` 121-123: a text key down for over `HELD_MS` makes the computer repeat it, which puts text
/// on screen the keyboard never sees; at its release the line is forgotten.
#[test]
fn a_letter_held_over_300_ms_forgets_the_line() {
    let mut desk = Desk::new(Via::Typist);
    desk.write("say he", true);
    desk.now += KEY_MS;
    assert!(desk.press(KEY_L));
    // The computer repeats it from 500 ms on (macOS waits 375, Windows 500 by default).
    for step in 0..4 {
        desk.now += 120 + step;
        assert!(desk.press(KEY_L), "a repeat of a passed key passes");
    }
    desk.release(KEY_L);
    desk.settle(1000);
    assert!(!desk.showing(), "the line is unknown after a held key");
    assert!(desk.text().starts_with("say hell"));
    assert!(!desk.text().contains("hello"));
    // A word typed after the next space is read again.
    desk.write(" say hel", true);
    desk.settle(1000);
    assert!(desk.showing());
}

/// `repeated` 114: Backspace puts (or takes) text on screen when the computer repeats it, as a letter does. Held over
/// 300 ms, the line is forgotten at its release.
#[test]
fn a_backspace_held_over_300_ms_forgets_the_line() {
    let mut desk = Desk::new(Via::Typist);
    desk.write("say hel", true);
    desk.now += KEY_MS;
    assert!(desk.press(BACKSPACE));
    for _ in 0..3 {
        desk.now += 200;
        assert!(desk.press(BACKSPACE));
    }
    desk.release(BACKSPACE);
    assert_eq!(desk.text(), "say", "the computer repeated Backspace");
    desk.write("hel", true);
    desk.settle(1000);
    assert!(!desk.showing(), "the line is unknown");
    desk.write(" say hel", true);
    desk.settle(1000);
    assert!(desk.showing(), "and read again after the next space");
}

/// The control: a Backspace tapped once keeps the line.
#[test]
fn a_backspace_tapped_keeps_the_line() {
    let mut desk = Desk::new(Via::Typist);
    desk.write("say hel", true);
    desk.key(Named::Backspace);
    desk.write("l", true);
    desk.settle(1000);
    assert_eq!(desk.text(), "say hello");
}

/// `repeated` 114: only a text key or Backspace can have put repeated text on screen, so holding anything else
/// (here Shift) for long leaves the line as it was.
#[test]
fn holding_a_key_that_types_nothing_does_not_forget_the_line() {
    let mut desk = Desk::new(Via::Typist);
    desk.write("say he", true);
    desk.now += KEY_MS;
    desk.press(LEFT_SHIFT);
    desk.now += 3_000;
    desk.release(LEFT_SHIFT);
    desk.write("l", true);
    desk.settle(1000);
    assert_eq!(desk.text(), "say hello");
}

/// `ms_qmk_key` 154-156: a key the table has no character for (Caps Lock, Escape, F5, an arrow, a numpad key, Delete)
/// is `kb_key_other`: the shown suggestion goes first, then the key reaches the computer.
#[test]
fn keys_that_are_not_text_remove_the_suggestion_and_then_pass() {
    let f5 = KeyId::new(0x3F, false);
    let delete = KeyId::new(0x53, true);
    for key in [CAPS_LOCK, ESCAPE, f5, LEFT, NUMPAD_7, delete] {
        let mut desk = showing_say_hel(Via::Typist);
        desk.now += KEY_MS;
        assert!(desk.press(key), "{key:?} passes");
        assert_eq!(
            desk.last,
            Reaction {
                swallow: true,
                send: vec![
                    typed(BACKSPACE, true),
                    typed(BACKSPACE, false),
                    physical(key, true)
                ]
            },
            "{key:?}"
        );
        assert_eq!(desk.text(), "say hel", "{key:?}");
        assert!(!desk.showing());
    }
}

/// The same line tapped quickly, as the control: the suggestion comes.
#[test]
fn the_same_letter_tapped_keeps_the_line() {
    let mut desk = Desk::new(Via::Typist);
    desk.write("say he", true);
    desk.write("l", true);
    desk.settle(1000);
    assert!(desk.showing());
    assert_eq!(desk.text(), "say hello");
}

/// `repeated` 114: the keyboard cannot know the computer repeated: a text key down over 300 ms is taken to have been
/// repeated, with no repeat seen; 300 ms exactly is not over. (Here the computer sends no repeat, as with a key whose
/// repeats the hook never saw.)
#[test]
fn a_letter_down_longer_than_300_ms_is_taken_to_have_repeated() {
    for (held, forgets) in [(300, false), (301, true), (150, false)] {
        let mut desk = Desk::new(Via::Typist);
        desk.write("say he", true);
        desk.now += KEY_MS;
        desk.press(KEY_L);
        desk.now += held;
        desk.release(KEY_L);
        desk.settle(1000);
        assert_eq!(desk.showing(), !forgets, "held {held} ms");
    }
}

/// PC difference 3 (`typist.rs host_repeated`): a computer set to repeat sooner than 300 ms still put text on screen.
#[test]
fn a_repeat_sooner_than_300_ms_still_forgets_the_line() {
    let mut desk = Desk::new(Via::Typist);
    desk.write("say he", true);
    desk.now += KEY_MS;
    desk.press(KEY_L);
    desk.now += 100; // a computer that repeats after 100 ms
    assert!(desk.press(KEY_L), "the repeat passes");
    desk.now += 30;
    desk.release(KEY_L);
    desk.settle(1000);
    assert!(!desk.showing());
}

/// PC difference 2 (`keys_in.rs` 71-88): a repeat is not a press, so the core does not hear it. Held Backspace after
/// the suggestion went does not tell the core of more Backspaces than the first (a press is one `kb_key_backspace`).
#[test]
fn a_repeat_is_not_a_press_the_core_does_not_hear_it() {
    let mut desk = Desk::new(Via::Typist);
    desk.write("say hel", true);
    desk.now += KEY_MS;
    desk.press(BACKSPACE);
    assert!(desk.field.text().starts_with("say he"));
    // Two repeats within 300 ms: passed, and the core is not told.
    for _ in 0..2 {
        desk.now += 33;
        assert!(desk.press(BACKSPACE), "a repeat passes with its press");
        assert_eq!(desk.last, Reaction::default());
    }
    assert_eq!(desk.text(), "say ");
}

/// PC difference 4 and `ms_qmk_key` 125: a swallowed press is swallowed again as it repeats and when it is
/// released, because the computer never saw it go down.
#[test]
fn the_repeats_and_release_of_a_swallowed_press_are_swallowed() {
    let mut desk = showing_say_hel(Via::Typist);
    desk.now += KEY_MS;
    assert!(!desk.press(TAB), "Tab accepts: kept from the computer");
    assert_eq!(desk.text(), "say hello");
    for _ in 0..3 {
        desk.now += 33;
        assert!(!desk.press(TAB), "its repeats are kept too");
        assert!(desk.last.swallow && desk.last.send.is_empty());
    }
    assert!(!desk.event(TAB, false), "and its release");
    assert!(desk.last.swallow);
    assert_eq!(desk.text(), "say hello", "no Tab reached the computer");
    // The next press of the key is a press again.
    desk.now += 400;
    assert!(desk.press(TAB));
    assert_eq!(desk.text(), "say hello\t");
}

/// A key of the user's that did pass is released as it passed.
#[test]
fn the_release_of_a_passed_key_passes() {
    let mut desk = Desk::new(Via::Typist);
    desk.now += KEY_MS;
    assert!(desk.press(KEY_A));
    assert!(desk.event(KEY_A, false));
    assert_eq!(desk.last, Reaction::default());
}

/// A release the hook never saw (the fix of a0d3e72): only the last key pressed is repeated by Windows, so a second
/// down for another key is a press, as is one long after the first.
#[test]
fn a_second_down_for_a_key_that_is_not_being_repeated_is_a_press() {
    let mut desk = Desk::new(Via::Typist);
    desk.now += KEY_MS;
    desk.press(KEY_L); // never released
    desk.now += 40;
    desk.press(KEY_P); // never released
    desk.now += 40;
    desk.press(KEY_L); // not the last key pressed: a press
    assert_eq!(desk.text(), "lpl");
    // and after a long time the same key again is a press, not a repeat
    desk.now += 5_000;
    desk.press(KEY_L);
    assert_eq!(desk.text(), "lpll");
    desk.release(KEY_L);
    desk.release(KEY_P);
    // The engine heard those presses: the line is "lpll", and it is not showing anything.
    desk.settle(1000);
    assert!(!desk.showing());
}

// ---- Caps Lock (ms_qmk.c 148) --------------------------------------------------------------------------------------

/// `ms_qmk_key` 148-149: with Caps Lock on, the keyboard cannot follow the text, so letters are keys it does not
/// read: nothing is suggested and the line is unknown.
#[test]
fn with_caps_lock_on_the_line_is_not_followed() {
    let mut desk = Desk::new(Via::Typist);
    desk.pc.caps.set(true);
    desk.write("say hel", true);
    desk.settle(1000);
    assert!(!desk.showing());
    assert_eq!(desk.text(), "say hel");
}

/// `ms_qmk_key` 146-147: Enter is judged before Caps Lock, so a held message is still guarded with it on.
#[test]
fn enter_is_still_guarded_with_caps_lock_on() {
    let mut desk = Desk::new(Via::Typist);
    desk.write("my pin is 4821", true);
    desk.pc.caps.set(true);
    assert_eq!(desk.key(Named::Enter), Verdict::Swallow);
    assert!(desk.holding());
}

/// `ms_qmk_key` 148-153: Tab with Caps Lock on is `kb_key_other`, not an accept; the shown suggestion is removed
/// first and Tab reaches the computer after it.
#[test]
fn tab_with_caps_lock_on_is_not_an_accept() {
    let mut desk = showing_say_hel(Via::Typist);
    desk.pc.caps.set(true);
    desk.now += KEY_MS;
    assert!(desk.press(TAB));
    assert_eq!(
        desk.last,
        Reaction {
            swallow: true,
            send: vec![
                typed(BACKSPACE, true),
                typed(BACKSPACE, false),
                physical(TAB, true)
            ]
        }
    );
    assert_eq!(desk.text(), "say hel\t");
}

// ---- shortcuts and modifiers (ms_qmk.c 143-157) --------------------------------------------------------------------

/// `ms_qmk_key` 143: Shift is part of typing: pressing it neither removes a suggestion nor tells the core.
#[test]
fn pressing_shift_alone_changes_nothing() {
    for shift in [LEFT_SHIFT, RIGHT_SHIFT, RIGHT_SHIFT_EXT] {
        let mut desk = showing_say_hel(Via::Typist);
        desk.now += KEY_MS;
        assert!(desk.press(shift));
        assert_eq!(desk.last, Reaction::default());
        assert_eq!(desk.text(), "say hello", "{shift:?}");
        assert!(desk.showing());
    }
}

/// `ms_qmk_key` 148-149, 158: pressing Ctrl is a key the core does not read (`kb_key_other`): the shown suggestion goes
/// before Ctrl does, in the same batch, and the keys of the shortcut then pass unseen.
#[test]
fn ctrl_c_removes_the_suggestion_first_and_then_passes() {
    let mut desk = showing_say_hel(Via::Typist);
    desk.now += KEY_MS;
    assert!(desk.press(LEFT_CTRL));
    assert_eq!(
        desk.last,
        Reaction {
            swallow: true,
            send: vec![
                typed(BACKSPACE, true),
                typed(BACKSPACE, false),
                physical(LEFT_CTRL, true)
            ]
        },
        "Backspace first, then the Ctrl the user pressed"
    );
    assert_eq!(desk.text(), "say hel");
    desk.now += 60;
    assert!(desk.press(KEY_C));
    assert_eq!(desk.last, Reaction::default(), "nothing to say, it passes");
    assert_eq!(desk.field.shortcuts(), vec![KEY_C]);
    desk.release(KEY_C);
    desk.release(LEFT_CTRL);
    assert_eq!(desk.text(), "say hel", "the shortcut typed no text");
    assert!(!desk.showing());
}

/// `ms_qmk_key` 148: Alt and the Windows key are shortcuts too, whatever the key.
#[test]
fn alt_and_windows_key_make_every_key_a_shortcut() {
    for (modifier, name) in [(LEFT_ALT, "Alt"), (LEFT_GUI, "Win"), (RIGHT_ALT, "AltGr")] {
        let mut desk = Desk::new(Via::Typist);
        desk.write("say hel", true);
        desk.now += KEY_MS;
        desk.press(modifier);
        desk.settle(1000);
        assert!(
            !desk.showing(),
            "{name}: a line that went by is not read on"
        );
        desk.now += 60;
        desk.press(KEY_C);
        assert_eq!(desk.last, Reaction::default(), "{name}");
        desk.release(KEY_C);
        desk.release(modifier);
        assert_eq!(desk.text(), "say hel", "{name}");
    }
}

/// `ms_qmk_key` 152-153: Shift+Tab is the computer's (back through fields), never an accept. The suggestion is removed
/// first; the Tab then passes with the user's Shift still down.
#[test]
fn shift_tab_is_never_an_accept() {
    let mut desk = showing_say_hel(Via::Typist);
    desk.now += KEY_MS;
    desk.press(LEFT_SHIFT);
    desk.now += 40;
    assert!(desk.press(TAB));
    assert_eq!(
        desk.last.send,
        vec![
            typed(LEFT_SHIFT, false),
            typed(BACKSPACE, true),
            typed(BACKSPACE, false),
            typed(LEFT_SHIFT, true),
            physical(TAB, true)
        ],
        "the removal is typed without the user's Shift, which is back before Tab"
    );
    assert_eq!(desk.text(), "say hel");
    assert_eq!(desk.field.shift_tabs(), 1, "the computer got Shift+Tab");
    desk.release(TAB);
    desk.release(LEFT_SHIFT);
}

/// `typed_char` 33-51: the characters Shift gives are what the core reads: a capital is a capital, and `!` is not `1`.
#[test]
fn shifted_characters_are_read_as_what_they_type() {
    // "Say hel" with a capital from the left Shift, then the right Shift (either extended flag).
    for shift in [LEFT_SHIFT, RIGHT_SHIFT, RIGHT_SHIFT_EXT] {
        let mut desk = Desk::new(Via::Typist);
        desk.now += KEY_MS;
        desk.press(shift);
        desk.tap(key_for('s').0);
        desk.release(shift);
        desk.write("ay hel", true);
        desk.settle(1000);
        assert_eq!(desk.text(), "Say hello", "{shift:?}");
    }
}

/// `typed_char` 33-51: every key of a US keyboard types the character the table says, with and without Shift, by position;
/// the keys beside them (numpad, the extended key sharing a scan code, F-keys, arrows) are not text.
#[test]
fn typed_char_is_the_us_layout_by_position() {
    for (id, plain, shifted) in printable_keys() {
        assert_eq!(Typist::typed_char(id, false), Some(plain as u8), "{id:?}");
        assert_eq!(Typist::typed_char(id, true), Some(shifted as u8), "{id:?}");
        let extended = KeyId::new(id.scan, true);
        assert_eq!(Typist::typed_char(extended, false), None, "{extended:?}");
    }
    for id in [
        NUMPAD_7,
        NUMPAD_ENTER,
        LEFT,
        RIGHT,
        ESCAPE,
        BACKSPACE,
        TAB,
        ENTER,
        CAPS_LOCK,
        LEFT_SHIFT,
        KeyId::new(0x3B, false),
    ] {
        assert_eq!(Typist::typed_char(id, false), None, "{id:?}");
    }
}

/// `ms_qmk_key` 146-147: only Ctrl, Alt and the Windows key make Enter "modified" (`mods & ~MOD_MASK_SHIFT`); Shift+Enter is
/// a plain Enter to the keyboard (and starts a new line), though some programs read it as a line break, not a send.
#[test]
fn shift_enter_is_a_plain_enter() {
    let mut desk = Desk::new(Via::Typist);
    desk.write("my pin is 4821", true);
    desk.now += KEY_MS;
    desk.press(LEFT_SHIFT);
    assert_eq!(desk.tap(ENTER), Verdict::Swallow, "guarded");
    desk.now += KEY_MS;
    assert_eq!(desk.tap(ENTER), Verdict::Pass, "sent anyway");
    desk.release(LEFT_SHIFT);
    // A plain Enter starts a known line: "hel" is read from its start.
    desk.write("say hel", true);
    desk.settle(1000);
    assert!(desk.showing());
}

/// `typed_char`, `ms_qmk_key` 146: the numpad is not the main block. Numpad Enter is `KC_PENT`, not `KC_ENT`, so it is
/// a key the core does not read: it does not guard, and it leaves the message as it was.
#[test]
fn numpad_enter_and_numpad_keys_are_other_keys() {
    let mut desk = Desk::new(Via::Typist);
    desk.write("my pin is 4821", true);
    desk.now += KEY_MS;
    assert!(desk.press(NUMPAD_ENTER), "not guarded");
    desk.release(NUMPAD_ENTER);
    assert!(!desk.holding());
    desk.now += KEY_MS;
    assert!(desk.press(NUMPAD_7));
    desk.release(NUMPAD_7);
    // The message was kept, so the main Enter still holds.
    assert_eq!(desk.key(Named::Enter), Verdict::Swallow);
}

/// PC difference 1 (`keys_in.rs` 50-53): input injected by other software, and our own, never went through the
/// keyboard: it is passed unseen and does not tell the core anything.
#[test]
fn injected_keys_are_not_seen() {
    for origin in [Origin::Injected, Origin::Ours] {
        let mut desk = showing_say_hel(Via::Typist);
        desk.now += KEY_MS;
        assert!(desk.deliver(physical(KEY_A, true), origin));
        assert_eq!(desk.last, Reaction::default());
        assert!(desk.showing(), "the suggestion is still there ({origin:?})");
        assert!(desk.deliver(physical(ENTER, true), origin));
        assert!(desk.showing());
    }
}

/// `ms_qmk_key` 142: in Off, every key passes unseen.
#[test]
fn in_off_every_key_passes_untouched() {
    let mut desk = Desk::new(Via::Typist);
    desk.engine(|e| e.set_mode(Mode::Off));
    desk.write("my pin is 4821", true);
    desk.settle(1000);
    assert_eq!(desk.text(), "my pin is 4821");
    assert_eq!(desk.key(Named::Enter), Verdict::Pass);
    assert_eq!(desk.last, Reaction::default());
    // and `ms_qmk_work` 163 does nothing
    desk.work(10);
    assert_eq!(desk.text(), "my pin is 4821\n");
}

/// `ms_qmk_key` 142 and `ms_qmk_work` 163: without a model that opened, the keyboard is a plain keyboard.
#[test]
fn without_a_ready_core_every_key_passes() {
    let mut typist = aether_typing::Typist::new(None);
    let pc = Pc::default();
    for (id, down) in [(KEY_A, true), (KEY_A, false), (ENTER, true), (TAB, true)] {
        let r = typist.key(physical(id, down), Origin::Physical, 1_000, &pc);
        assert_eq!(r, Reaction::default());
    }
    assert!(typist.work(2_000, &pc).is_empty());
    assert!(typist.lights(2_000).0.is_empty());
}

// ---- strict ordering: typed output before the key that triggered it (ms_qmk.c 158) -------------------------------

/// `ms_qmk_key` 158: Enter must not land before the suggestion it removes. The batch is Backspace, then the original
/// Enter, as one `SendInput`; the key that triggered the output is the last event.
#[test]
fn enter_goes_after_the_backspace_that_removes_the_suggestion() {
    let mut desk = showing_say_hel(Via::Typist);
    desk.now += KEY_MS;
    assert!(desk.press(ENTER));
    assert_eq!(
        desk.last,
        Reaction {
            swallow: true,
            send: vec![
                typed(BACKSPACE, true),
                typed(BACKSPACE, false),
                physical(ENTER, true)
            ]
        }
    );
    assert_eq!(desk.text(), "say hel\n");
    // Its release is then the computer's: it saw the press.
    assert!(desk.event(ENTER, false));
}

/// `drain` 69-71 and `ms_qmk_key` 150-151: Tab accepts with one Right arrow (an extended key, not numpad 6) and the
/// Tab itself is kept from the computer.
#[test]
fn tab_accepts_with_one_right_arrow_and_is_kept() {
    let mut desk = showing_say_hel(Via::Typist);
    desk.now += KEY_MS;
    assert!(!desk.press(TAB));
    assert_eq!(
        desk.last,
        Reaction {
            swallow: true,
            send: typed_tap(RIGHT)
        }
    );
    assert_eq!(desk.selection(), 0);
}

/// `ms_qmk_key` 158-159 and `drain`: a typed letter replaces the selected suggestion on its own, the key reaches the
/// computer untouched (nothing to type before it), so the letter lands over the selection.
#[test]
fn a_letter_over_a_suggestion_passes_untouched() {
    let mut desk = showing_say_hel(Via::Typist);
    desk.now += KEY_MS;
    assert!(desk.press(KEY_P));
    assert_eq!(desk.last, Reaction::default());
    assert_eq!(desk.text(), "say help");
}

/// `ms_qmk_work` 164-165 with the user's keys: the Space of a slip passes at once and the fix, made after, lands after
/// it: Backspace over the word and its space, then the word and the space.
#[test]
fn the_fix_lands_after_the_space_that_ended_the_word() {
    let mut desk = Desk::new(Via::Typist);
    desk.write("say teh", true);
    desk.now += KEY_MS;
    assert!(desk.tap(SPACE) == Verdict::Pass);
    let user_space = desk.field.log().iter().rposition(|e| e.vk != 0).unwrap();
    desk.settle(0);
    assert_eq!(desk.text(), "say the ");
    let log = desk.field.log();
    assert!(
        log[user_space + 1..].iter().all(|e| e.vk == 0),
        "everything after the user's space is the fix"
    );
    // Backspace x4 (the word and the space) first, then "the ".
    let backspaces = log[user_space + 1..]
        .iter()
        .filter(|e| e.id == BACKSPACE && e.down)
        .count();
    assert_eq!(backspaces, 4);
}

// ---- mode cycling and the flash (ms_qmk.c 129-137, 172-179) ----------------------------------------------------------

fn mode(desk: &mut Desk) -> Mode {
    desk.engine(|e| e.mode())
}

/// `MS_TOGG` 129-137: the key goes ghost text -> Tab-only -> off -> ghost text, is never typed (F13 does not reach
/// the computer), and neither are its repeats and release.
#[test]
fn the_toggle_key_cycles_the_modes_and_is_never_typed() {
    let mut desk = Desk::new(Via::Typist);
    assert_eq!(mode(&mut desk), Mode::GhostText);
    let mut seen = Vec::new();
    for _ in 0..4 {
        desk.now += 700;
        assert!(!desk.press(TOGGLE_KEY));
        // A repeat of the held key is not another press.
        desk.now += 33;
        assert!(!desk.press(TOGGLE_KEY));
        assert!(!desk.event(TOGGLE_KEY, false));
        seen.push(mode(&mut desk));
    }
    assert_eq!(
        seen,
        [Mode::TabOnly, Mode::Off, Mode::GhostText, Mode::TabOnly]
    );
    assert!(desk.field.log().is_empty(), "nothing reached the computer");
}

/// `MS_TOGG` 133: a suggestion shown in the mode before is removed (drained in the same batch), and in Tab-only it
/// waits for Tab instead.
#[test]
fn toggling_removes_the_shown_suggestion() {
    let mut desk = showing_say_hel(Via::Typist);
    desk.now += 500;
    assert!(!desk.press(TOGGLE_KEY));
    assert_eq!(
        desk.last,
        Reaction {
            swallow: true,
            send: typed_tap(BACKSPACE)
        }
    );
    assert_eq!(desk.text(), "say hel");
    assert_eq!(mode(&mut desk), Mode::TabOnly);
    desk.release(TOGGLE_KEY);
    desk.settle(1000);
    assert!(desk.offering() && !desk.showing(), "it waits for Tab");
}

/// `ms_qmk_light` 173-179: after the key, the letters and Space show the new mode's colour for 600 ms: ghost text
/// green, Tab-only blue, off red, and nothing else is coloured.
#[test]
fn the_flash_shows_the_mode_for_600_ms_and_then_ends() {
    for (presses, colour, want) in [
        (1, [0, 0, 255], Mode::TabOnly),
        (2, [255, 0, 0], Mode::Off),
        (3, [0, 255, 0], Mode::GhostText),
    ] {
        let mut desk = Desk::new(Via::Typist);
        for _ in 0..presses {
            desk.now += 1000;
            desk.press(TOGGLE_KEY);
            desk.release(TOGGLE_KEY);
        }
        assert_eq!(mode(&mut desk), want);
        let at = desk.now;
        for offset in [0, 1, 599] {
            let plan = desk.with_typist(|t| t.lights(at + offset));
            assert_eq!(plan.0.len(), 27, "26 letters and Space at +{offset} ms");
            assert!(plan.0.values().all(|&c| c == colour), "{want:?} +{offset}");
            assert_eq!(plan.0.get(&aether_typing::Led::Space), Some(&colour));
            assert!(!plan.0.contains_key(&aether_typing::Led::Tab));
            assert!(!plan.0.contains_key(&aether_typing::Led::Enter));
        }
        // 600 ms: the flash is over; in Off nothing is coloured, otherwise the model has nothing to say yet.
        let plan = desk.with_typist(|t| t.lights(at + 600));
        assert!(plan.0.is_empty(), "{want:?}: {plan:?}");
    }
}

/// `MS_TOGG` 135 and `ms_qmk_light` 174: not ready, the key still flashes, red (the keyboard says it is off).
#[test]
fn without_a_ready_core_the_toggle_flashes_red() {
    let mut typist = aether_typing::Typist::new(None);
    let pc = Pc::default();
    let r = typist.key(physical(TOGGLE_KEY, true), Origin::Physical, 5_000, &pc);
    assert_eq!(
        r,
        Reaction {
            swallow: true,
            send: vec![]
        }
    );
    let plan = typist.lights(5_100);
    assert_eq!(plan.0.len(), 27);
    assert!(plan.0.values().all(|&c| c == [255, 0, 0]));
    assert!(typist.lights(5_600).0.is_empty());
}

/// `MS_TOGG` 129-137 from the tray or settings (`choose_mode`): the same removal and flash.
#[test]
fn choosing_a_mode_from_the_app_removes_the_suggestion_and_flashes() {
    let mut desk = showing_say_hel(Via::Typist);
    desk.now += 500;
    let now = desk.now;
    let pc = desk.pc.clone();
    let batch = desk.with_typist(|t| t.choose_mode(Mode::Off, now, &*pc));
    assert_eq!(batch, typed_tap(BACKSPACE));
    assert_eq!(mode(&mut desk), Mode::Off);
    let plan = desk.with_typist(|t| t.lights(now + 10));
    assert!(plan.0.values().all(|&c| c == [255, 0, 0]));
}

/// In Off the next Fn+Space brings ghost text back, and typing is read again from the line after.
#[test]
fn after_a_full_cycle_ghost_text_suggests_again() {
    let mut desk = Desk::new(Via::Typist);
    for _ in 0..3 {
        desk.now += 1000;
        desk.press(TOGGLE_KEY);
        desk.release(TOGGLE_KEY);
    }
    assert_eq!(mode(&mut desk), Mode::GhostText);
    desk.write("say hel", true);
    desk.settle(1000);
    assert_eq!(desk.text(), "say hello");
}

// ---- lights reaching a fake board (ms_qmk.c ms_qmk_light 172-195) -----------------------------------------------------

/// The keys of a fake board, by design code, with the user's lighting under whatever the plan colours.
struct Board {
    base: [u8; 3],
    over: BTreeMap<&'static str, [u8; 3]>,
    mode: Option<Mode>,
    updates: usize,
}

impl Board {
    fn new() -> Self {
        Board {
            base: [10, 20, 30],
            over: BTreeMap::new(),
            mode: None,
            updates: 0,
        }
    }
    fn hear(&mut self, updates: Vec<Update>) {
        for update in updates {
            self.updates += 1;
            match update {
                Update::Mode(mode) => self.mode = Some(mode),
                // The shortcut is the app's business (writing mode on and off); the tests of it are in shortcut.rs.
                Update::Toggle | Update::HookLost => {}
                Update::Lights(LightPlan(plan)) => {
                    self.over = plan
                        .into_iter()
                        .map(|(led, rgb)| (led.design_code(), rgb))
                        .collect();
                }
            }
        }
    }
    fn colour(&self, key: &str) -> [u8; 3] {
        self.over.get(key).copied().unwrap_or(self.base)
    }
}

fn hear(desk: &Desk, board: &mut Board) {
    let now = desk.now;
    board.hear(desk.core().borrow_mut().updates(now));
}

/// `ms_qmk_light` 182-192: the three likeliest letters, brightest first, at `48 + 207 * sqrt(chance)`, and every other
/// letter dark so they stand out; every key that is not a letter keeps the user's lighting.
#[test]
fn the_likeliest_letters_are_lit_and_the_rest_are_dark() {
    let mut desk = Desk::new(Via::Core);
    let mut board = Board::new();
    desk.write("say t", true);
    desk.settle(1000);
    hear(&desk, &mut board);
    let top = desk.engine(|e| e.light_top());
    assert_eq!(top.len(), 3);
    for (letter, chance) in &top {
        let name = char::from(b'A' + letter).to_string();
        let want = 48.0 + 207.0 * f64::from(*chance).sqrt();
        let got = f64::from(board.colour(&name)[0]);
        assert!((want - got).abs() <= 1.0, "{name}: {got} for {want}");
        assert_eq!(board.colour(&name), [board.colour(&name)[0]; 3]);
    }
    assert!(board.colour("H")[0] > 240, "the sure letter is bright");
    let lit: Vec<&str> = top
        .iter()
        .map(|(l, _)| &"ABCDEFGHIJKLMNOPQRSTUVWXYZ"[usize::from(*l)..usize::from(*l) + 1])
        .collect();
    for letter in "ABCDEFGHIJKLMNOPQRSTUVWXYZ".chars() {
        let name = letter.to_string();
        if !lit.contains(&name.as_str()) {
            assert_eq!(board.colour(&name), [0, 0, 0], "{name} is dark");
        }
    }
    // "he" is shown after "say t", so Tab would accept it: lit. Space and Enter keep the user's lighting.
    assert!(desk.engine(|e| e.showing()));
    assert_eq!(board.colour("Tab"), [0, 200, 255]);
    for key in ["Space", "Enter"] {
        assert_eq!(
            board.colour(key),
            board.base,
            "{key} keeps the user's lighting"
        );
    }
    assert_eq!(board.mode, Some(Mode::GhostText), "the mode is heard first");
}

/// `ms_qmk_light` 193: Tab is lit (0, 200, 255) while Tab would type or accept a suggestion, in both modes.
#[test]
fn tab_is_lit_while_a_suggestion_can_be_accepted() {
    for tab_only in [false, true] {
        let mut desk = Desk::new(Via::Core);
        if tab_only {
            desk.engine(|e| e.set_mode(Mode::TabOnly));
        }
        let mut board = Board::new();
        desk.write("say hel", true);
        hear(&desk, &mut board);
        assert_eq!(board.colour("Tab"), board.base, "nothing yet");
        desk.settle(1000);
        hear(&desk, &mut board);
        assert_eq!(board.colour("Tab"), [0, 200, 255], "tab_only {tab_only}");
        desk.key(Named::Tab);
        hear(&desk, &mut board);
        assert_eq!(
            board.colour("Tab"),
            board.base,
            "accepted: Tab is dark again"
        );
    }
}

/// `ms_qmk_light` 194: Enter is red while a message is held.
#[test]
fn enter_is_red_while_a_message_is_held() {
    let mut desk = Desk::new(Via::Core);
    let mut board = Board::new();
    desk.write("my pin is 4821", true);
    assert_eq!(desk.key(Named::Enter), Verdict::Swallow);
    hear(&desk, &mut board);
    assert_eq!(board.colour("Enter"), [255, 0, 0]);
    assert_eq!(desk.key(Named::Enter), Verdict::Pass);
    hear(&desk, &mut board);
    assert_eq!(board.colour("Enter"), board.base);
}

/// `ms_qmk_light` 173-180 and the thread (`win_host`): the flash reaches the board with the key, and its end reaches it
/// with no key pressed (the app asks again once the time has passed).
#[test]
fn the_flash_reaches_the_board_and_leaves_it_again() {
    let mut desk = Desk::new(Via::Core);
    let mut board = Board::new();
    hear(&desk, &mut board);
    assert_eq!(board.mode, Some(Mode::GhostText));
    assert_eq!(board.colour("A"), board.base);
    desk.now += 5_000;
    desk.core().borrow_mut().cycle_mode(desk.now, &*desk.pc);
    hear(&desk, &mut board);
    assert_eq!(board.mode, Some(Mode::TabOnly));
    assert_eq!(board.colour("Q"), [0, 0, 255]);
    assert_eq!(board.colour("Space"), [0, 0, 255]);
    assert_eq!(board.colour("Tab"), board.base);
    // Only the changes are sent.
    let sent = board.updates;
    hear(&desk, &mut board);
    assert_eq!(board.updates, sent, "nothing changed, nothing sent");
    desk.now += 599;
    hear(&desk, &mut board);
    assert_eq!(board.colour("Q"), [0, 0, 255], "599 ms: still showing");
    desk.now += 1;
    hear(&desk, &mut board);
    assert_eq!(
        board.colour("Q"),
        board.base,
        "600 ms: the user's lighting is back"
    );
    assert_eq!(board.colour("Space"), board.base);
}

/// `ms_qmk_light` 181: in Off the keyboard colours nothing but the flash.
#[test]
fn in_off_nothing_is_lit_but_the_flash() {
    let mut desk = Desk::new(Via::Core);
    let mut board = Board::new();
    desk.write("say t", true);
    desk.settle(1000);
    hear(&desk, &mut board);
    assert!(board.colour("H") != board.base);
    desk.now += 1_000;
    desk.core()
        .borrow_mut()
        .set_mode(Mode::Off, desk.now, &*desk.pc);
    hear(&desk, &mut board);
    assert_eq!(board.colour("H"), [255, 0, 0], "the flash");
    desk.now += 700;
    hear(&desk, &mut board);
    assert_eq!(board.colour("H"), board.base);
    assert_eq!(board.mode, Some(Mode::Off));
}

/// A deactivated typist (hook out, or a game running) lights nothing.
#[test]
fn a_typist_with_its_hook_out_lights_nothing() {
    let mut desk = Desk::new(Via::Core);
    let mut board = Board::new();
    desk.write("say t", true);
    desk.settle(1000);
    hear(&desk, &mut board);
    assert!(board.colour("H") != board.base);
    desk.now += 10;
    desk.core()
        .borrow_mut()
        .set_active(false, desk.now, &*desk.pc);
    hear(&desk, &mut board);
    assert_eq!(board.colour("H"), board.base);
}

// ---- the stats line (ms_qmk.c type_stats 97-111) ---------------------------------------------------------------------

/// `type_stats`: Fn+Y types the report and is not itself typed; the suggestion that was shown goes first; the report
/// is five digits of milliseconds; the line after it is known (`kb_new_line`).
#[test]
fn the_stats_key_types_the_report_after_removing_the_suggestion() {
    let mut desk = showing_say_hel(Via::Typist);
    desk.now += 500;
    assert!(!desk.press(STATS_KEY));
    let report = desk.text();
    let (kept, line) = report.split_at("say hel".len());
    assert_eq!(kept, "say hel", "the suggestion went before the report");
    let digits = line
        .strip_prefix("makes-sense: 64 model steps in ")
        .and_then(|rest| rest.strip_suffix(" ms\n"))
        .unwrap_or_else(|| panic!("{line:?}"));
    assert_eq!(digits.len(), 5, "{digits:?}");
    assert!(digits.bytes().all(|b| b.is_ascii_digit()));
    assert_eq!(desk.selection(), 0);
    // Order: the Backspace that removes the suggestion is the first thing sent.
    assert_eq!(
        &desk.last.send[..2],
        &typed_tap(BACKSPACE)[..],
        "{:?}",
        &desk.last.send[..2]
    );
    // The release is swallowed, F14 never reaches the computer.
    assert!(!desk.event(STATS_KEY, false));
    assert!(desk.field.log().iter().all(|e| e.id != STATS_KEY));
    // The line after the report is a known line: typing goes on being read.
    desk.write("say hel", true);
    desk.settle(1000);
    assert!(desk.text().ends_with("say hello"));
}

/// `MS_STAT` 138-141 runs whenever the core is ready, in Off too (`kb_key_other` and `kb_new_line` do nothing there).
#[test]
fn the_stats_key_works_in_off_too() {
    let mut desk = Desk::new(Via::Typist);
    desk.engine(|e| e.set_mode(Mode::Off));
    desk.now += 500;
    assert!(!desk.press(STATS_KEY));
    assert!(desk.text().starts_with("makes-sense: 64 model steps in "));
    assert!(desk.text().ends_with(" ms\n"));
}

/// `type_stats` 99-100 with the report's own Enter: the typed `\n` is an Enter the core did not hear, which is why
/// `kb_new_line` follows it. The report types no characters the layout lacks, and its Shift is its own (the colon).
#[test]
fn the_report_is_typed_with_shift_only_for_the_colon() {
    let mut desk = Desk::new(Via::Typist);
    desk.now += 500;
    desk.press(STATS_KEY);
    assert!(desk
        .field
        .text()
        .starts_with("makes-sense: 64 model steps in "));
    let shifts = made_by_the_port(&desk.field)
        .iter()
        .filter(|e| e.id == LEFT_SHIFT && e.down)
        .count();
    assert_eq!(shifts, 1, "one colon");
}

/// `MS_STAT` 138-141: not ready, the key is kept and types nothing.
#[test]
fn without_a_ready_core_the_stats_key_types_nothing() {
    let mut typist = aether_typing::Typist::new(None);
    let pc = Pc::default();
    let r = typist.key(physical(STATS_KEY, true), Origin::Physical, 5_000, &pc);
    assert_eq!(
        r,
        Reaction {
            swallow: true,
            send: vec![]
        }
    );
}

// ---- the thread's ordering and the hook coming out (win_host.rs) -------------------------------------------------------

/// `win_host::Core::on_key` (PC): a key the user presses while a fix is being sent is kept and sent after it, so it
/// cannot land in the middle of it. The user types `x` as the first event of the fix reaches the computer (`SendInput`
/// calls the hook before it returns).
#[test]
fn a_key_pressed_while_a_fix_is_being_sent_lands_after_it() {
    use aether_typing::host::{flush, hook_key, Core};
    use aether_typing::Typist;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    let (pc, field) = (Rc::new(Pc::default()), Rc::new(Field::default()));
    let mut core = Core::new(Typist::new(Some(open_engine(quiet_guard()))));
    core.set_active(true, 0, &*pc);
    let core = RefCell::new(core);
    let typed_x = Cell::new(false);
    let now = Cell::new(0u32);

    let send = |batch: &[KeyEvent]| {
        for &ev in batch {
            // The first thing a fix sends: the user presses and releases x meanwhile.
            if ev.vk == 0 && !typed_x.replace(true) {
                for down in [true, false] {
                    let kept = hook_key(
                        &core,
                        physical(key_for('x').0, down),
                        Origin::Physical,
                        now.get(),
                        &*pc,
                        &|_| panic!("a nested flush must not send"),
                    );
                    assert!(kept, "a key that comes during a send is kept and queued");
                }
            }
            field.apply(ev);
        }
    };
    let press = |id: KeyId, down: bool| {
        let ev = physical(id, down);
        if !hook_key(&core, ev, Origin::Physical, now.get(), &*pc, &send) {
            field.apply(ev);
        }
    };
    for c in "say teh ".chars() {
        now.set(now.get() + KEY_MS);
        let (id, shift) = key_for(c);
        assert!(!shift);
        press(id, true);
        press(id, false);
        core.borrow_mut().work(now.get(), &*pc);
        flush(&core, now.get(), &*pc, &send);
    }
    for _ in 0..2_000 {
        core.borrow_mut().work(now.get(), &*pc);
        flush(&core, now.get(), &*pc, &send);
    }
    now.set(now.get() + 1_000);
    for _ in 0..2_000 {
        core.borrow_mut().work(now.get(), &*pc);
        flush(&core, now.get(), &*pc, &send);
    }
    assert!(typed_x.get(), "the fix was made");
    assert_eq!(field.text(), "say the x");
    // Every event of the fix came before the user's x.
    let log = field.log();
    let first_x = log.iter().position(|e| e.id == key_for('x').0).unwrap();
    assert!(
        log[..first_x]
            .iter()
            .rev()
            .take_while(|e| e.vk == 0)
            .count()
            >= 1,
        "the fix is on the computer before x"
    );
    assert!(
        log[first_x..].iter().all(|e| e.vk != 0),
        "and nothing of it after: x is last"
    );
}

/// `Core::set_active(false)` (PC): the hook comes out while a suggestion shows: nothing is typed (the line is
/// forgotten, the suggestion stays as the computer has it) and later keys are not the typist's business.
#[test]
fn taking_the_hook_out_types_nothing_and_forgets_the_line() {
    let mut desk = showing_say_hel(Via::Core);
    let before = desk.field.log_len();
    desk.now += 10;
    let now = desk.now;
    desk.core().borrow_mut().set_active(false, now, &*desk.pc);
    desk.settle(1000);
    assert_eq!(desk.field.log_len(), before, "nothing was typed");
    assert_eq!(desk.text(), "say hello");
    assert!(!desk.showing(), "the core forgot the line");
}
