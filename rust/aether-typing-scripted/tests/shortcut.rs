//! The shortcut (the toggle key, F13, from the Fn layer): the typing thread turns each press into one
//! `Update::Toggle` for the app, whether the key arrives through the hook or, with the hook out, through the hotkey.
//!
//! Nothing here installs a hook, registers a hotkey, injects a key or opens a device: the thread's decisions
//! (`win_host::Core`, `HotkeyPlan`) are driven with made-up events.
#![cfg(any(windows, target_os = "macos"))]

mod common;

use std::cell::Cell;

use aether_typing::host::{HotkeyPlan, HotkeyStep, Update};
use aether_typing::{Computer, Mods, TOGGLE_KEY};
use common::*;

fn toggles(desk: &mut Desk) -> usize {
    let now = desk.now;
    desk.core().borrow_mut().updates(now).iter().filter(|u| **u == Update::Toggle).count()
}

fn armed_desk() -> Desk {
    let desk = Desk::new(Via::Core);
    desk.core().borrow_mut().set_shortcut(true);
    desk
}

#[test]
fn one_press_is_one_toggle_and_the_computer_never_sees_the_key() {
    let mut desk = armed_desk();
    desk.now += 1000;
    assert!(!desk.press(TOGGLE_KEY), "kept from the computer");
    assert_eq!(toggles(&mut desk), 1);
    desk.release(TOGGLE_KEY);
    assert_eq!(toggles(&mut desk), 0, "the release is not a press");
    assert_eq!(desk.field.log_len(), 0, "nothing reached the field");
    assert_eq!(desk.text(), "");
}

#[test]
fn the_repeats_of_a_held_key_are_not_new_presses() {
    let mut desk = armed_desk();
    desk.now += 1000;
    desk.press(TOGGLE_KEY);
    for _ in 0..10 {
        desk.now += 400;
        desk.press(TOGGLE_KEY);
    }
    desk.release(TOGGLE_KEY);
    assert_eq!(toggles(&mut desk), 1);
    // A second press after the release is a second toggle.
    desk.now += 300;
    desk.press(TOGGLE_KEY);
    desk.release(TOGGLE_KEY);
    assert_eq!(toggles(&mut desk), 1);
}

#[test]
fn a_press_long_after_the_last_one_counts_even_if_its_release_was_never_seen() {
    let mut desk = armed_desk();
    desk.now += 1000;
    desk.press(TOGGLE_KEY);
    assert_eq!(toggles(&mut desk), 1);
    // No release (a locked screen swallowed it); much later the key is pressed again.
    desk.now += 60_000;
    desk.press(TOGGLE_KEY);
    assert_eq!(toggles(&mut desk), 1);
}

#[test]
fn a_disarmed_shortcut_keeps_the_key_from_the_computer_and_does_nothing() {
    let mut desk = Desk::new(Via::Core);
    desk.now += 1000;
    assert!(!desk.press(TOGGLE_KEY));
    desk.release(TOGGLE_KEY);
    assert_eq!(toggles(&mut desk), 0);
    assert_eq!(desk.field.log_len(), 0);
    // Disarming drops a press that was counted but not yet heard.
    desk.core().borrow_mut().set_shortcut(true);
    desk.core().borrow_mut().hotkey();
    desk.core().borrow_mut().set_shortcut(false);
    assert_eq!(toggles(&mut desk), 0);
}

#[test]
fn the_hotkey_counts_a_press_only_while_armed_and_each_one_is_a_toggle() {
    let mut desk = Desk::new(Via::Core);
    desk.core().borrow_mut().hotkey();
    assert_eq!(toggles(&mut desk), 0, "not armed: nothing");
    desk.core().borrow_mut().set_shortcut(true);
    desk.core().borrow_mut().hotkey();
    desk.core().borrow_mut().hotkey();
    assert_eq!(toggles(&mut desk), 2);
    assert_eq!(toggles(&mut desk), 0, "heard once");
}

#[test]
fn typing_is_unaffected_and_a_toggle_never_changes_the_suggestion_mode_or_the_line() {
    let mut desk = armed_desk();
    desk.write("say t", true);
    let before = desk.text();
    desk.now += 1000;
    desk.press(TOGGLE_KEY);
    desk.release(TOGGLE_KEY);
    assert_eq!(toggles(&mut desk), 1);
    assert_eq!(desk.text(), before);
    // The mode reported by the thread is whatever the typist has; F13 did not cycle it.
    let now = desk.now;
    let modes: Vec<_> = desk
        .core()
        .borrow_mut()
        .updates(now)
        .into_iter()
        .filter(|u| matches!(u, Update::Mode(_)))
        .collect();
    assert!(modes.is_empty(), "{modes:?}");
}

/// A computer whose toggle key can be held, to test the hook going in while the key is down.
struct Held(Cell<bool>);
impl Computer for Held {
    fn mods(&self) -> Mods {
        Mods::default()
    }
    fn caps_lock(&self) -> bool {
        false
    }
    fn toggle_down(&self) -> bool {
        self.0.get()
    }
}

#[test]
fn the_press_that_switched_it_on_through_the_hotkey_cannot_toggle_again_by_its_repeats() {
    let mut desk = armed_desk();
    // The hotkey took the press (the hook was out) and the app turned writing mode on; the hook goes in with F13
    // still held, and Windows now repeats it to the hook.
    let held = Held(Cell::new(true));
    {
        let mut core = desk.core().borrow_mut();
        core.set_active(false, 0, &held);
        core.set_active(true, 1000, &held);
    }
    desk.now = 1400;
    desk.press(TOGGLE_KEY);
    desk.now = 1800;
    desk.press(TOGGLE_KEY);
    assert_eq!(toggles(&mut desk), 0, "repeats of the press that switched it on");
    desk.release(TOGGLE_KEY);
    desk.now += 300;
    desk.press(TOGGLE_KEY);
    assert_eq!(toggles(&mut desk), 1, "a new press after the release is a toggle");
}

#[test]
fn a_key_still_held_when_the_hook_comes_out_counts_as_held_until_its_repeats_can_be_seen() {
    let mut desk = armed_desk();
    // The hook kept F13 from the computer, so the computer says the key is up although it is held.
    let blind = Held(Cell::new(false));
    desk.now += 1000;
    let pressed = desk.now;
    desk.press(TOGGLE_KEY);
    desk.core().borrow_mut().set_active(false, pressed + 20, &blind);
    let core = desk.core().borrow();
    assert!(core.toggle_held(pressed + 40, &blind), "the hotkey must not be registered yet");
    assert!(core.toggle_held(pressed + 1000, &blind), "the longest repeat delay");
    assert!(!core.toggle_held(pressed + 1200, &blind), "by then a held key has repeated to the computer");
    assert!(core.toggle_held(pressed + 1200, &Held(Cell::new(true))));
}

#[test]
fn a_key_let_go_before_the_hook_comes_out_is_not_waited_for() {
    let mut desk = armed_desk();
    let blind = Held(Cell::new(false));
    desk.now += 1000;
    desk.press(TOGGLE_KEY);
    desk.release(TOGGLE_KEY);
    let now = desk.now;
    desk.core().borrow_mut().set_active(false, now, &blind);
    assert!(!desk.core().borrow().toggle_held(now, &blind));
}

#[test]
fn switching_off_forgets_the_message_typed_so_far() {
    // A guard that holds any message at all: if what was typed before survived, the Enter after would be held.
    let mut desk = Desk::hostile(Via::Core);
    desk.write("my secret", true);
    let blind = Held(Cell::new(false));
    let now = desk.now;
    desk.core().borrow_mut().set_active(false, now, &blind);
    desk.core().borrow_mut().set_active(true, now + 1000, &blind);
    desk.now = now + 2000;
    desk.press(aether_typing::KeyId::new(0x1C, false));
    assert!(!desk.holding(), "the earlier message is still in memory");
}

#[test]
fn the_hotkey_is_registered_only_when_armed_the_hook_is_out_and_the_key_is_up() {
    let mut plan = HotkeyPlan::default();
    // Not armed, or the hook is in: nothing.
    assert_eq!(plan.step(false, false, false), HotkeyStep::Nothing);
    assert_eq!(plan.step(true, true, false), HotkeyStep::Nothing);
    // Armed, hook out, key held: wait (the thread looks again soon).
    assert_eq!(plan.step(true, false, true), HotkeyStep::Nothing);
    assert!(plan.waiting(true, false));
    assert_eq!(plan.step(true, false, false), HotkeyStep::Register);
    assert!(plan.is_registered());
    assert!(!plan.waiting(true, false));
    // Steady while nothing changes, even if the key is held.
    assert_eq!(plan.step(true, false, true), HotkeyStep::Nothing);
    // The hook going in takes it out first; so does disarming.
    assert_eq!(plan.step(true, true, false), HotkeyStep::Unregister);
    assert!(!plan.is_registered());
    assert_eq!(plan.step(true, false, false), HotkeyStep::Register);
    assert_eq!(plan.step(false, false, false), HotkeyStep::Unregister);
}

#[test]
fn a_refused_registration_is_not_retried_until_the_situation_changes() {
    let mut plan = HotkeyPlan::default();
    assert_eq!(plan.step(true, false, false), HotkeyStep::Register);
    plan.refused();
    assert!(!plan.is_registered());
    assert!(!plan.waiting(true, false), "no spinning on a key another program owns");
    assert_eq!(plan.step(true, false, false), HotkeyStep::Nothing);
    // The hook going in (or the shortcut being disarmed) is a change: the next time out it tries again.
    assert_eq!(plan.step(true, true, false), HotkeyStep::Nothing);
    assert_eq!(plan.step(true, false, false), HotkeyStep::Register);
}
