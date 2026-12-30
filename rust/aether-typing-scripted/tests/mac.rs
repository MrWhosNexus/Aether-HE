//! What only a Mac has: key codes and flags, the tap's sending (`mac_send`) and the judging of a focused element. No
//! tap is installed, no key posted and no app asked anything: made-up events, a made-up window server (`common`).
#![cfg(target_os = "macos")]

mod common;

use std::cell::{Cell, RefCell};
use std::time::Duration;

use aether_typing::host::{Core, Update};
use aether_typing::mac_focus::{self, Answer, Seen};
use aether_typing::mac_keys::{self, code_of, event, flags_changed, flags_of, key_of, mods_of, CAPS, CAPS_LOCK};
use aether_typing::mac_secret::names_a_password;
use aether_typing::mac_send::{
    age, bell_came, can_move_focus, tapped, wait, Bell, BellStep, Held, Kind, Out, Stroke, Tapped, Wait, BELL_MS, LATE,
};
use aether_typing::{FieldId, FieldKind, Focus, KeyId, Mods, Origin, Typist, STATS_KEY, TOGGLE_KEY};
use common::*;

// ---- keys --------------------------------------------------------------------------------------------------------

#[test]
fn every_key_code_is_one_key_and_back() {
    let mut seen = std::collections::BTreeSet::new();
    for code in 0..=0x1FF {
        let key = key_of(code);
        assert_eq!(code_of(key), Some(code), "{code:#x}");
        assert!(seen.insert(key), "{code:#x} shares {key:?}");
        assert_ne!(event(code, true).vk, 0, "0 is for the typist's own");
    }
    assert_eq!(code_of(KeyId::new(0x7F, true)), None);
}

/// The key codes of Carbon's Events.h (`kVK_*`), written out here for the keys the typist reads or makes.
#[test]
fn the_keys_that_matter_are_where_events_h_has_them() {
    let typed = "asdfhgzxcv";
    for (code, c) in typed.chars().enumerate() {
        assert_eq!(key_of(code as u16), key_for(c).0, "{c}");
    }
    for (code, c) in [
        (0x0B, 'b'), (0x0C, 'q'), (0x0D, 'w'), (0x0E, 'e'), (0x0F, 'r'), (0x10, 'y'), (0x11, 't'), (0x12, '1'),
        (0x13, '2'), (0x14, '3'), (0x15, '4'), (0x16, '6'), (0x17, '5'), (0x18, '='), (0x19, '9'), (0x1A, '7'),
        (0x1B, '-'), (0x1C, '8'), (0x1D, '0'), (0x1E, ']'), (0x1F, 'o'), (0x20, 'u'), (0x21, '['), (0x22, 'i'),
        (0x23, 'p'), (0x25, 'l'), (0x26, 'j'), (0x27, '\''), (0x28, 'k'), (0x29, ';'), (0x2A, '\\'), (0x2B, ','),
        (0x2C, '/'), (0x2D, 'n'), (0x2E, 'm'), (0x2F, '.'), (0x31, ' '), (0x32, '`'),
    ] {
        assert_eq!(key_of(code), key_for(c).0, "{c}");
    }
    for (code, key) in [
        (0x24, ENTER), (0x4C, NUMPAD_ENTER), (0x30, TAB), (0x33, BACKSPACE), (0x35, ESCAPE), (0x7B, LEFT),
        (0x7C, RIGHT), (0x38, LEFT_SHIFT), (0x3C, RIGHT_SHIFT), (0x3B, LEFT_CTRL), (0x3A, LEFT_ALT), (0x37, LEFT_GUI),
        (0x39, common::CAPS_LOCK), (0x69, TOGGLE_KEY), (0x6B, STATS_KEY),
    ] {
        assert_eq!(key_of(code), key, "{code:#x}");
    }
}

#[test]
fn only_a_us_text_key_reads_as_text() {
    let text: Vec<u16> = (0..=0x1FF).filter(|&code| Typist::typed_char(key_of(code), false).is_some()).collect();
    assert_eq!(text.len(), 48, "{text:x?}");
}

#[test]
fn flags_tell_left_from_right_and_back() {
    let one = |set: fn(&mut Mods)| {
        let mut mods = Mods::default();
        set(&mut mods);
        mods
    };
    // CGEventFlags and the NX_DEVICE masks of IOLLEvent.h.
    for (mods, flags) in [
        (one(|m| m.left_shift = true), 0x2_0002),
        (one(|m| m.right_shift = true), 0x2_0004),
        (one(|m| m.left_ctrl = true), 0x4_0001),
        (one(|m| m.right_ctrl = true), 0x4_2000),
        (one(|m| m.left_alt = true), 0x8_0020),
        (one(|m| m.right_alt = true), 0x8_0040),
        (one(|m| m.left_gui = true), 0x10_0008),
        (one(|m| m.right_gui = true), 0x10_0010),
        (one(|m| (m.left_shift, m.right_shift, m.left_gui) = (true, true, true)), 0x12_000E),
        (Mods::default(), 0),
    ] {
        assert_eq!(mods_of(flags), mods, "{flags:#x}");
        assert_eq!(flags_of(mods, KEY_A), flags | 0x100);
        assert_eq!(flags_of(mods, LEFT), flags | 0xA0_0100, "an arrow is a numeric pad and Fn key");
    }
    // Without a side it is the left one; a side without the modifier is nothing.
    assert_eq!(mods_of(0x2_0000), one(|m| m.left_shift = true));
    assert_eq!(mods_of(0x0002), Mods::default());
}

#[test]
fn a_change_of_flags_is_the_key_going_down_or_up() {
    assert_eq!(flags_changed(0x38, 0x2_0002), [event(0x38, true)]);
    assert_eq!(flags_changed(0x38, 0x100), [event(0x38, false)]);
    // The left Shift let go while the right one is held.
    assert_eq!(flags_changed(0x38, 0x2_0004), [event(0x38, false)]);
    assert_eq!(flags_changed(0x3C, 0x2_0006), [event(0x3C, true)]);
    // Caps Lock comes once per change of its light, on or off: a whole tap.
    for flags in [CAPS, 0] {
        assert_eq!(flags_changed(CAPS_LOCK, flags), [event(CAPS_LOCK, true), event(CAPS_LOCK, false)]);
    }
    // Fn is part of typing.
    assert_eq!(flags_changed(0x3F, mac_keys::FN), []);
}

// ---- sending -----------------------------------------------------------------------------------------------------

/// A suggestion waiting to go out, its bell on its way.
fn waiting() -> Desk {
    let mut desk = Desk::new(Via::Tap);
    desk.write("say hel", true);
    desk.bells_wait(true);
    desk.now += 1000;
    while desk.bells() == 0 {
        desk.work(1);
    }
    assert_eq!(desk.text(), "say hel", "nothing goes out before the bell");
    desk
}

#[test]
fn a_batch_goes_out_when_the_bell_comes_by() {
    let mut desk = waiting();
    desk.work(50);
    assert_eq!(desk.bells(), 1, "one bell at a time");
    desk.bells_come();
    assert_eq!((desk.text().as_str(), desk.selected().as_str()), ("say hello", "lo"));
}

#[test]
fn a_key_that_comes_before_the_bell_goes_after_the_batch_and_the_late_bell_does_nothing() {
    let mut desk = waiting();
    assert!(desk.press(key_for('p').0), "the key itself passes: it is not held back");
    desk.release(key_for('p').0);
    assert_eq!((desk.text().as_str(), desk.selection()), ("say help", 0));
    let log = desk.field.log_len();
    desk.bells_come();
    assert_eq!(desk.field.log_len(), log);
}

#[test]
fn a_shift_pressed_before_the_bell_does_not_change_the_batch() {
    let mut desk = waiting();
    desk.press(RIGHT_SHIFT);
    assert_eq!((desk.text().as_str(), desk.selected().as_str()), ("say hello", "lo"));
    assert_eq!(desk.field.held(), [RIGHT_SHIFT]);
    desk.release(RIGHT_SHIFT);
    assert_eq!(desk.field.held(), []);
}

#[test]
fn a_lost_bell_costs_the_suggestion_and_no_key() {
    let mut desk = waiting();
    desk.now += BELL_MS;
    desk.work(1);
    assert!(!desk.showing());
    desk.bells_come();
    assert_eq!(desk.text(), "say hel", "stale: it never goes out");
    desk.bells_wait(false);
    desk.write(" ok", true);
    assert_eq!(desk.text(), "say hel ok");
}

#[test]
fn a_focus_that_moved_before_the_bell_gets_nothing() {
    let desk = waiting();
    desk.pc.focus.set(Focus { field: FieldId { moved: 1, ..FieldId::default() }, kind: FieldKind::Text });
    desk.bells_come();
    assert_eq!(desk.text(), "say hel");
}

#[test]
fn the_bell_rings_once_until_it_is_heard_or_lost() {
    let bell = Bell::default();
    assert_eq!(bell.step(false, 0), BellStep::Nothing);
    assert_eq!(bell.step(true, 10), BellStep::Ring);
    assert_eq!(bell.step(true, 10 + BELL_MS - 1), BellStep::Nothing);
    assert_eq!(bell.step(true, 10 + BELL_MS), BellStep::Lost);
    // Sent meanwhile: the next batch has a bell of its own, and its own time.
    assert_eq!(bell.step(true, 500), BellStep::Ring);
    assert_eq!(bell.step(false, 510), BellStep::Nothing);
    assert_eq!(bell.step(true, 900), BellStep::Ring);
}

/// A person typing at random for a while: what was on screen after each key, and how many keys overtook a bell.
fn typing_at_random(via: Via, seed: u64) -> (Vec<(bool, String, usize)>, u32) {
    let mut random = seed;
    let mut dice = move |sides: u64| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        random % sides
    };
    let words = ["say hel", "teh ", "say hello ", "Teh ", "ok. ", "wrold "];
    let mut desk = Desk::new(via);
    desk.bells_wait(true);
    let (mut screens, mut pressed, mut overtaken) = (Vec::new(), Vec::new(), 0);
    for _ in 0..4 {
        for c in words[dice(words.len() as u64) as usize].chars() {
            let (id, shift) = key_for(c);
            let key = if dice(12) == 0 { [TAB, BACKSPACE, LEFT][dice(3) as usize] } else { id };
            desk.now += if dice(6) == 0 { 1000 } else { KEY_MS };
            // Up to the first batch, so that the next key meets it on its way.
            let before = desk.field.log_len();
            for _ in 0..SETTLE_CALLS {
                desk.work(1);
                if desk.bells() > 0 || desk.field.log_len() > before {
                    break;
                }
            }
            if dice(3) == 0 {
                desk.bells_come();
            }
            overtaken += desk.bells();
            let stroke: &[(KeyId, bool)] = if shift && key == id {
                &[(LEFT_SHIFT, true), (key, true), (key, false), (LEFT_SHIFT, false)]
            } else {
                &[(key, true), (key, false)]
            };
            for &(key, down) in stroke {
                let passed = desk.event(key, down);
                if passed {
                    pressed.push(physical(key, down));
                }
                screens.push((passed, desk.text(), desk.selection()));
            }
            desk.bells_come();
        }
    }
    let users: Vec<_> = desk.field.log().into_iter().filter(|ev| ev.vk != 0).collect();
    assert_eq!(users, pressed, "each key of the user's once, in order");
    assert_eq!(desk.field.held(), []);
    (screens, overtaken)
}

/// Whatever the bells do, the user's keys arrive once each and in order, and the screen is what it is when every batch
/// goes out at once (as on Windows).
#[test]
fn no_key_is_lost_doubled_or_out_of_order_however_late_the_bells_are() {
    let mut overtaken = 0;
    for seed in 1..=300u64 {
        let seed = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let (late, n) = typing_at_random(Via::Tap, seed);
        let (prompt, _) = typing_at_random(Via::Core, seed);
        assert_eq!(late, prompt, "seed {seed}");
        overtaken += n;
    }
    assert!(overtaken > 100, "keys did overtake bells: {overtaken}");
}

/// The tap with nothing around it.
struct Rig {
    core: RefCell<Core>,
    held: Held,
    pc: Pc,
    posted: RefCell<Vec<Stroke>>,
    /// What the next questions whether macOS still waits are answered (the last one from then on).
    waits: RefCell<Vec<Wait>>,
    /// Keys passed that can move the focus.
    moves: Cell<u32>,
}

impl Rig {
    fn new() -> Rig {
        let mut core = Core::new(Typist::new(Some(open_engine(hostile_guard()))));
        core.set_active(true, 0, &Pc::default());
        Rig { core: RefCell::new(core), held: Held::default(), pc: Pc::default(), posted: RefCell::default(), waits: RefCell::new(vec![Wait::Waiting]), moves: Cell::new(0) }
    }
    fn key(&self, code: u16, down: bool, repeat: bool, now: u32) -> bool {
        self.got(Tapped { kind: if down { Kind::Down } else { Kind::Up }, code, flags: 0x100, repeat, origin: Origin::Physical }, now)
    }
    fn got(&self, got: Tapped, now: u32) -> bool {
        self.with_out(|out| tapped(&self.core, &self.held, &got, now, &self.pc, out))
    }
    fn bell(&self, now: u32) {
        self.with_out(|out| bell_came(&self.core, now, &self.pc, out));
    }
    fn with_out<R>(&self, f: impl FnOnce(&Out) -> R) -> R {
        f(&Out {
            wait: &|| {
                let mut waits = self.waits.borrow_mut();
                if waits.len() > 1 { waits.remove(0) } else { waits[0] }
            },
            post: &|stroke| self.posted.borrow_mut().push(stroke),
            moves: &|| self.moves.set(self.moves.get() + 1),
        })
    }
    fn go_to(&self, moved: u64, kind: FieldKind) {
        self.pc.focus.set(Focus { field: FieldId { moved, ..FieldId::default() }, kind });
    }
    /// Type `text` and leave a suggestion queued behind it, its bell not here yet. The time then.
    fn suggest(&self, text: &str) -> u32 {
        let mut now = 1000;
        for c in text.chars() {
            now += KEY_MS;
            let code = code_of(key_for(c).0).unwrap();
            assert!(self.key(code, true, false, now) && self.key(code, false, false, now));
        }
        now += 1000;
        for _ in 0..SETTLE_CALLS {
            if self.core.borrow().has_output() {
                return now;
            }
            self.core.borrow_mut().work(now, &self.pc);
        }
        panic!("no suggestion");
    }
    fn toggles(&self) -> usize {
        self.core.borrow_mut().updates(0).iter().filter(|u| **u == Update::Toggle).count()
    }
}

#[test]
fn f13_toggles_once_however_late_its_repeats_start() {
    let rig = Rig::new();
    rig.core.borrow_mut().set_shortcut(true);
    assert!(!rig.key(0x69, true, false, 1000));
    // A Mac can wait longer than 1.5 s before the first repeat.
    assert!(!rig.key(0x69, true, true, 3000));
    assert!(!rig.key(0x69, true, true, 3080));
    assert!(!rig.key(0x69, false, false, 3100));
    assert_eq!(rig.toggles(), 1);
    // Held since before the tap was in (the hotkey had the press): its repeats are no press.
    rig.held.hotkey_took_the_press();
    assert!(!rig.key(0x69, true, true, 9000));
    assert_eq!(rig.toggles(), 0);
    assert!(!rig.key(0x69, false, false, 9010));
    assert!(!rig.key(0x69, true, false, 9100));
    assert_eq!(rig.toggles(), 1);
}

#[test]
fn an_enter_held_down_is_not_the_second_enter_that_sends_the_message() {
    let rig = Rig::new();
    let mut now = 1000;
    for c in "you are bad".chars() {
        now += KEY_MS;
        let code = code_of(key_for(c).0).unwrap();
        for down in [true, false] {
            assert!(rig.key(code, down, false, now));
        }
    }
    now += KEY_MS;
    assert!(!rig.key(0x24, true, false, now), "held by the guard");
    for wait in [1900, 80, 80] {
        now += wait;
        assert!(!rig.key(0x24, true, true, now));
    }
    assert!(!rig.key(0x24, false, false, now));
    assert_eq!(*rig.posted.borrow(), []);
}

#[test]
fn what_other_software_and_we_send_passes_and_does_not_count_as_held() {
    let rig = Rig::new();
    for origin in [Origin::Injected, Origin::Ours] {
        assert!(rig.got(Tapped { kind: Kind::Flags, code: 0x37, flags: 0x10_0008, repeat: false, origin }, 10));
        assert!(rig.got(Tapped { kind: Kind::Down, code: 0, flags: 0x10_0008, repeat: false, origin }, 11));
    }
    assert_eq!(rig.held.mods(), Mods::default());
    // F13 from other software is not our key.
    rig.core.borrow_mut().set_shortcut(true);
    assert!(rig.got(Tapped { kind: Kind::Down, code: 0x69, flags: 0, repeat: false, origin: Origin::Injected }, 12));
    assert_eq!(rig.toggles(), 0);
}

#[test]
fn a_modifier_counts_as_held_only_after_its_own_event_and_caps_lock_follows_its_light() {
    let mut desk = Desk::new(Via::Tap);
    desk.write("say hel", true);
    desk.settle(1000);
    assert!(desk.showing());
    // Caps Lock: another key. The suggestion goes first, then the key itself passes.
    desk.pc.caps.set(true);
    assert!(desk.press(common::CAPS_LOCK));
    assert_eq!((desk.text().as_str(), desk.showing()), ("say hel", false));
    desk.write("teh ", true);
    assert_eq!(desk.text(), "say helteh ", "with Caps Lock on the line is not followed");
}

#[test]
fn control_c_over_a_suggestion_removes_it_with_a_plain_backspace() {
    let mut desk = Desk::new(Via::Tap);
    desk.write("say hel", true);
    desk.settle(1000);
    // `TapSide::post` fails the test on any key of the typist's with Control in its flags.
    assert!(desk.press(LEFT_CTRL));
    assert_eq!(desk.text(), "say hel");
    assert!(desk.press(KEY_C));
    assert_eq!(desk.field.shortcuts(), [KEY_C]);
}

#[test]
fn after_unseen_keys_the_line_is_forgotten_and_nothing_is_typed() {
    let mut desk = Desk::new(Via::Tap);
    desk.write("say hel", true);
    desk.settle(1000);
    assert!(desk.showing());
    let log = desk.field.log_len();
    desk.core().borrow_mut().lost_track(desk.now, &*desk.pc);
    desk.work(SETTLE_CALLS);
    assert!(!desk.showing());
    assert_eq!(desk.field.log_len(), log);
}

#[test]
fn a_selection_is_made_with_shift_and_arrow_flags() {
    let rig = Rig::new();
    let mut now = 1000;
    for c in "say hel".chars() {
        now += KEY_MS;
        let code = code_of(key_for(c).0).unwrap();
        rig.key(code, true, false, now);
        rig.key(code, false, false, now);
    }
    now += 1000;
    for _ in 0..SETTLE_CALLS {
        rig.core.borrow_mut().work(now, &rig.pc);
        rig.bell(now);
    }
    let posted = rig.posted.borrow();
    let (left, text): (Vec<Stroke>, Vec<Stroke>) = posted.iter().partition(|s| s.code == 0x7B);
    assert_eq!(text.iter().map(|s| (s.code, s.flags)).collect::<Vec<_>>(), [(0x25, 0x100), (0x25, 0x100), (0x1F, 0x100), (0x1F, 0x100)]);
    assert_eq!(left.len(), 4);
    assert!(left.iter().all(|s| s.flags == 0xA2_0102), "{left:x?}");
}

// ---- a release goes where its press went ------------------------------------------------------------------------

const F13: u16 = 0x69;
const F14: u16 = 0x6B;

#[test]
fn the_release_of_a_key_whose_press_passed_passes() {
    // F14 pressed in a field not known yet, let go in one that is.
    let rig = Rig::new();
    rig.go_to(1, FieldKind::Unknown);
    assert!(rig.key(F14, true, false, 1000));
    rig.go_to(2, FieldKind::Text);
    assert!(rig.key(F14, true, true, 1500), "a repeat is no press: no report");
    assert!(rig.key(F14, false, false, 1600));
    assert_eq!(*rig.posted.borrow(), []);
    drop(rig); // one engine at a time
    // Both pressed before the tap was in.
    let rig = Rig::new();
    rig.core.borrow_mut().set_shortcut(true);
    for code in [F13, F14] {
        assert!(rig.key(code, true, true, 1000), "{code:#x}");
        assert!(rig.key(code, false, false, 1100), "{code:#x}");
    }
    assert_eq!(rig.toggles(), 0);
}

#[test]
fn the_release_of_a_kept_press_is_kept_whatever_field_it_comes_in() {
    for code in [F13, F14] {
        for kind in [FieldKind::Text, FieldKind::Unknown, FieldKind::Password] {
            let rig = Rig::new();
            assert!(!rig.key(code, true, false, 1000));
            rig.go_to(1, kind);
            assert!(!rig.key(code, true, true, 1500), "{code:#x} {kind:?}");
            assert!(!rig.key(code, false, false, 1600), "{code:#x} {kind:?}");
            // Once.
            assert!(rig.key(code, false, false, 1700), "{code:#x} {kind:?}");
        }
    }
    // The Tab that took a suggestion.
    let rig = Rig::new();
    let now = rig.suggest("say hel");
    rig.bell(now);
    assert!(!rig.key(0x30, true, false, now + 10));
    rig.go_to(1, FieldKind::Unknown);
    assert!(!rig.key(0x30, false, false, now + 90));
}

#[test]
fn after_keys_went_by_unseen_no_release_is_kept() {
    let rig = Rig::new();
    assert!(!rig.key(F14, true, false, 1000));
    rig.held.forget_kept();
    assert!(rig.key(F14, false, false, 1100), "it may be the release of a press that passed");
}

// ---- too late ----------------------------------------------------------------------------------------------------

#[test]
fn a_key_is_late_by_its_age_and_gone_when_the_tap_is_off() {
    let ms = |ms| Some(Duration::from_millis(ms));
    assert_eq!(wait(true, ms(3)), Wait::Waiting);
    assert_eq!(wait(true, Some(LATE - Duration::from_nanos(1))), Wait::Waiting);
    assert_eq!(wait(true, Some(LATE)), Wait::Late);
    assert_eq!(wait(true, None), Wait::Waiting);
    for age in [None, ms(3), ms(5000)] {
        assert_eq!(wait(false, age), Wait::Gone);
    }
}

#[test]
fn the_age_of_a_key_is_right_in_nanoseconds_and_in_ticks() {
    // An hour up, on Apple Silicon (125/3 ns a tick) and on Intel (1).
    let ns = 3_600_000_000_000u64;
    for ticks in [ns * 3 / 125, ns] {
        assert_eq!(age(0, ns, ticks), None);
        assert_eq!(age(ns, ns, ticks), Some(Duration::ZERO));
        assert_eq!(age(ns - 7_000_000, ns, ticks), Some(Duration::from_millis(7)));
        assert_eq!(age(ns + 5, ns, ticks), Some(Duration::ZERO), "made after we asked");
        let second = ticks / 3600;
        assert_eq!(age(ticks - second, ns, ticks), Some(Duration::from_secs(1)));
    }
}

#[test]
fn nothing_is_posted_for_a_key_that_came_too_late() {
    for late in [Wait::Late, Wait::Gone] {
        let rig = Rig::new();
        let now = rig.suggest("say hel");
        *rig.waits.borrow_mut() = vec![late];
        assert!(rig.key(0x23, true, false, now), "the key itself passes");
        assert_eq!(*rig.posted.borrow(), []);
        // The line is forgotten: nothing comes later either.
        *rig.waits.borrow_mut() = vec![Wait::Waiting];
        assert!(!rig.core.borrow().has_output());
        rig.bell(now);
        assert!(rig.key(0x23, false, false, now + 50));
        assert_eq!(*rig.posted.borrow(), []);
    }
}

#[test]
fn nothing_is_posted_when_the_time_ran_out_while_the_batch_was_made() {
    // F14 passes instead of being swapped for its report.
    let rig = Rig::new();
    *rig.waits.borrow_mut() = vec![Wait::Waiting, Wait::Gone, Wait::Waiting];
    assert!(rig.key(F14, true, false, 1000));
    assert_eq!(*rig.posted.borrow(), []);
    assert!(rig.key(F14, false, false, 1100));
}

#[test]
fn a_late_bell_sends_nothing() {
    for waits in [vec![Wait::Late], vec![Wait::Gone], vec![Wait::Waiting, Wait::Gone]] {
        let rig = Rig::new();
        let now = rig.suggest("say hel");
        *rig.waits.borrow_mut() = waits;
        rig.bell(now);
        assert_eq!(*rig.posted.borrow(), []);
        assert!(!rig.core.borrow().has_output());
    }
}

#[test]
fn a_late_release_still_goes_where_its_press_went() {
    let rig = Rig::new();
    assert!(!rig.key(F14, true, false, 1000));
    *rig.waits.borrow_mut() = vec![Wait::Late];
    assert!(!rig.key(F14, false, false, 1700));
    // With the tap off macOS has delivered it, and maybe more: nothing is known to be held.
    *rig.waits.borrow_mut() = vec![Wait::Waiting];
    assert!(!rig.key(F14, true, false, 2000));
    *rig.waits.borrow_mut() = vec![Wait::Gone];
    assert!(rig.key(F14, false, false, 3700));
}

#[test]
fn a_date_other_software_put_on_its_key_does_not_count() {
    let rig = Rig::new();
    let now = rig.suggest("say hel");
    *rig.waits.borrow_mut() = vec![Wait::Late];
    assert!(rig.got(Tapped { kind: Kind::Down, code: 0x23, flags: 0x100, repeat: false, origin: Origin::Injected }, now));
    assert_ne!(*rig.posted.borrow(), [], "the suggestion goes ahead of it, as ever");
}

// ---- keys that move the focus ------------------------------------------------------------------------------------

#[test]
fn tab_enter_escape_and_most_shortcuts_can_move_the_focus() {
    let down = |code, flags| Tapped { kind: Kind::Down, code, flags, repeat: false, origin: Origin::Physical };
    let (shift, ctrl, alt, cmd) = (0x2_0002, 0x4_0001, 0x8_0020, 0x10_0008);
    for code in [0x30, 0x24, 0x4C, 0x35] {
        for flags in [0, shift, ctrl, alt, cmd] {
            assert!(can_move_focus(&down(code, flags)), "{code:#x} {flags:#x}");
            assert!(!can_move_focus(&Tapped { kind: Kind::Up, ..down(code, flags) }));
        }
    }
    // Command + L, K, W, 1, `, Z (W on a French keyboard), Shift + A; Control + A, Right (another space); a copy with
    // Option.
    for (code, flags) in [
        (0x25, cmd), (0x28, cmd), (0x0D, cmd), (0x12, cmd), (0x32, cmd), (0x06, cmd), (0x00, cmd | shift),
        (0x00, ctrl), (0x7C, ctrl), (0x7C, ctrl | cmd), (0x08, cmd | alt),
    ] {
        assert!(can_move_focus(&down(code, flags)), "{code:#x} {flags:#x}");
    }
    // Typing, moving about in the text, and Command + A, X, C, V, Left, Shift + Right, Backspace.
    for (code, flags) in [
        (0x00, 0), (0x00, shift), (0x0E, alt), (0x31, 0), (0x33, 0), (0x7B, 0), (0x00, cmd), (0x07, cmd), (0x08, cmd),
        (0x09, cmd), (0x7B, cmd), (0x7C, cmd | shift), (0x33, cmd),
    ] {
        assert!(!can_move_focus(&down(code, flags)), "{code:#x} {flags:#x}");
    }
}

#[test]
fn only_a_key_the_computer_gets_moves_the_focus() {
    // The Tab that takes a suggestion.
    let rig = Rig::new();
    let now = rig.suggest("say hel");
    rig.bell(now);
    assert!(!rig.key(0x30, true, false, now + 10));
    assert!(!rig.key(0x30, false, false, now + 60));
    assert_eq!(rig.moves.get(), 0);
    // The next one has nothing to take.
    assert!(rig.key(0x30, true, false, now + 200));
    assert_eq!(rig.moves.get(), 1);
    drop(rig); // one engine at a time
    // An Enter the guard holds, and the second one that sends the message.
    let rig = Rig::new();
    let mut now = 1000;
    for c in "you are bad".chars() {
        now += KEY_MS;
        let code = code_of(key_for(c).0).unwrap();
        assert!(rig.key(code, true, false, now) && rig.key(code, false, false, now));
    }
    assert!(!rig.key(0x24, true, false, now + 100));
    assert!(!rig.key(0x24, false, false, now + 150));
    assert_eq!(rig.moves.get(), 0);
    assert!(rig.key(0x24, true, false, now + 400));
    assert_eq!(rig.moves.get(), 1);

    // One that came too late is on the computer too, and so is other software's.
    *rig.waits.borrow_mut() = vec![Wait::Gone];
    assert!(rig.key(0x30, true, false, now + 900));
    *rig.waits.borrow_mut() = vec![Wait::Waiting];
    assert!(rig.got(Tapped { kind: Kind::Down, code: 0x30, flags: 0, repeat: false, origin: Origin::Injected }, now + 950));
    assert_eq!(rig.moves.get(), 3);
}

#[test]
fn a_field_is_looked_up_only_once_the_key_has_had_time_to_arrive() {
    assert_eq!(mac_focus::key_settling(1000, 1000), Some(Duration::from_millis(150)));
    assert_eq!(mac_focus::key_settling(1000, 1149), Some(Duration::from_millis(1)));
    assert_eq!(mac_focus::key_settling(1000, 1150), None);
    assert_eq!(mac_focus::key_settling(u32::MAX, 9), Some(Duration::from_millis(140)), "the clock wraps");
}

/// What a passed Enter costs in a field that keeps the focus: until the first space nothing is followed, then the
/// typist reads on.
#[test]
fn after_a_passed_enter_the_line_is_followed_again_from_its_first_space() {
    let mut desk = Desk::new(Via::Tap);
    desk.write("say hello", true);
    assert!(desk.press(ENTER));
    desk.release(ENTER);
    desk.pc.focus.set(Focus { field: FieldId { moved: 1, ..FieldId::default() }, kind: FieldKind::Text });
    desk.write("say hel", true);
    desk.settle(1000);
    assert_eq!(desk.selected(), "lo");
}

#[test]
fn the_hotkey_handler_knows_its_own_hotkey() {
    let aeth = u32::from_be_bytes(*b"AETH");
    assert!(aether_typing::is_our_hotkey(0, aeth, 1));
    assert!(!aether_typing::is_our_hotkey(0, aeth, 2));
    assert!(!aether_typing::is_our_hotkey(0, u32::from_be_bytes(*b"tray"), 1));
    // Not told which one it is.
    assert!(!aether_typing::is_our_hotkey(-9870, aeth, 1));
}

// ---- judging -----------------------------------------------------------------------------------------------------

fn text_field() -> Seen {
    Seen {
        role: Answer::Is("AXTextField".into()),
        subrole: Answer::None,
        protected: Answer::None,
        value_settable: Answer::Is(true),
        selection_settable: Answer::Is(true),
        classes: Answer::None,
        named_secret: false,
    }
}

#[test]
fn a_text_field_that_can_be_typed_into_is_text() {
    for role in ["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField"] {
        assert_eq!(mac_focus::judge(&Seen { role: Answer::Is(role.into()), ..text_field() }), FieldKind::Text);
    }
    let search = Seen { subrole: Answer::Is("AXSearchField".into()), ..text_field() };
    assert_eq!(mac_focus::judge(&search), FieldKind::Text);
    // Either sign that it can be typed into is enough.
    for (value, selection) in [(true, false), (false, true)] {
        let seen = Seen { value_settable: Answer::Is(value), selection_settable: Answer::Is(selection), ..text_field() };
        assert_eq!(mac_focus::judge(&seen), FieldKind::Text);
    }
}

#[test]
fn any_sign_of_a_password_wins() {
    let secure = || Answer::Is("AXSecureTextField".to_string());
    for seen in [
        Seen { subrole: secure(), ..text_field() },
        Seen { subrole: secure(), ..Seen::default() },
        Seen { role: secure(), ..text_field() },
        Seen { protected: Answer::Is(true), ..text_field() },
        Seen { named_secret: true, ..text_field() },
    ] {
        assert_eq!(mac_focus::judge(&seen), FieldKind::Password, "{seen:?}");
    }
}

#[test]
fn anything_else_is_unknown() {
    let classes = Answer::Is(vec!["xterm-helper-textarea".to_string()]);
    for seen in [
        Seen::default(),
        Seen { role: Answer::Is("AXWebArea".into()), ..text_field() },
        Seen { role: Answer::Is("AXStaticText".into()), ..text_field() },
        Seen { role: Answer::Failed, ..text_field() },
        Seen { role: Answer::None, ..text_field() },
        // Read only.
        Seen { value_settable: Answer::Is(false), selection_settable: Answer::None, ..text_field() },
        // The app did not say whether it is a password field, or a terminal.
        Seen { subrole: Answer::Failed, ..text_field() },
        Seen { protected: Answer::Failed, ..text_field() },
        Seen { classes: Answer::Failed, ..text_field() },
        Seen { classes, ..text_field() },
    ] {
        assert_eq!(mac_focus::judge(&seen), FieldKind::Unknown, "{seen:?}");
    }
}

#[test]
fn terminals_and_chromium_browsers_are_known_by_their_ids() {
    for id in ["com.apple.Terminal", "com.googlecode.iterm2", "dev.warp.Warp-Stable", "com.mitchellh.ghostty"] {
        assert!(mac_focus::is_terminal(id), "{id}");
    }
    for id in ["com.apple.TextEdit", "com.apple.TerminalX", "dev.warp"] {
        assert!(!mac_focus::is_terminal(id), "{id}");
    }
    assert!(mac_focus::is_chromium("com.google.Chrome") && mac_focus::is_chromium("com.google.Chrome.canary"));
    assert!(!mac_focus::is_chromium("com.apple.Safari") && !mac_focus::is_chromium("com.tinyspeck.slackmacgap"));
}

#[test]
fn a_field_that_names_a_password_is_known_by_its_words() {
    for text in [
        "Password", "password", "New password (8 characters or more)", "loginpassword", "currentPassword", "user_pass",
        "new-password-2", "PASSWORD", "txtPwd", "Passcode", "Recovery passphrase", "PIN", "Enter your PIN.", "PINCode",
        "pin-input", "cardCvv", "CVV2", "CVC", "One-time code", "oneTimeCode", "one-time-code", "OTP", "2FA code",
        "Verification code", "Security code",
        "Passwort", "Passwortfeld", "Kennwort", "Bestätigungscode", "Mot de passe", "motdepasse", "Contraseña",
        "Contrasen\u{303}a", "Clave", "Senha", "Palavra-passe", "Codice di sicurezza", "Wachtwoord", "Lösenord",
        "Adgangskode", "Passord", "Salasana", "Hasło", "Heslo", "Jelszó", "Parolă", "Şifre", "Пароль", "Κωδικός πρόσβασης",
        "Συνθηματικό",
    ] {
        assert!(names_a_password(text), "{text}");
    }
    for text in [
        "", "Message", "Search", "text field", "Email or phone", "pinboard", "Opinion", "Your opinion", "isPinned",
        "Spinner", "shipping-address", "compass", "Passenger name", "passport number", "bypass", "encompassing",
        "Compose a post", "postal code", "otpauthor", "Code editor", "desenhar", "Show results if relevant", "cvvv",
    ] {
        assert!(!names_a_password(text), "{text}");
    }
}

// ---- macOS objects -----------------------------------------------------------------------------------------------

/// Releasing null ends the program. An app that has no answer for a question gives null, so this happened as soon as
/// the writing mode was on.
#[test]
fn null_is_no_object_and_is_never_released() {
    // SAFETY: null is allowed.
    assert!(unsafe { aether_typing::mac_sys::Owned::new(std::ptr::null()) }.is_none());
}

/// Live: asks the app in front what has the focus, as the writing mode does. Which app that is, and whether this may
/// ask, is up to the computer: it must only come back. `cargo test -p aether-typing-scripted --test mac -- --ignored`
#[test]
#[ignore = "asks the real app in front"]
fn the_real_app_in_front_can_be_asked() {
    println!("allowed to ask: {}", aether_typing::mac_sys::trusted());
    for _ in 0..20 {
        println!("{:?}", mac_focus::look_once());
        std::thread::sleep(Duration::from_millis(200));
    }
}
