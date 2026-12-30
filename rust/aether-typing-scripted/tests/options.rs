//! Aether's switches (`TypingOptions`): the light parts and the Enter guard. Every default is upstream, so the
//! rest of the suite (`keyboard.rs`, `glue.rs`) runs unchanged on them; here each switch is turned off alone and
//! must remove exactly what it names. Nothing is hooked or injected: fake key events into a text field, as in
//! `common`.
#![cfg(any(windows, target_os = "macos"))]

mod common;

use std::sync::mpsc;
use std::time::Duration;

use aether_typing::{host::Update, TypingThread};
use aether_typing::{Engine, Led, LightPlan, Mode, Typist, TypingOptions, Verdict};
use common::*;

const PASS: Verdict = Verdict::Pass;
const SWALLOW: Verdict = Verdict::Swallow;

const ALL_ON: TypingOptions = TypingOptions {
    light_suggestions: true,
    light_guard: true,
    light_flash: true,
    guard: true,
};

fn desk_via(via: Via) -> Desk {
    Desk::new(via)
}

fn set(desk: &mut Desk, options: TypingOptions) {
    desk.with_typist(|t| t.set_options(options));
}

fn lights(desk: &mut Desk) -> LightPlan {
    let now = desk.now;
    desk.with_typist(|t| t.lights(now))
}

/// The plan without the keys `drop` names.
fn without(plan: &LightPlan, drop: impl Fn(Led) -> bool) -> LightPlan {
    LightPlan(
        plan.0
            .iter()
            .filter(|(led, _)| !drop(**led))
            .map(|(led, rgb)| (*led, *rgb))
            .collect(),
    )
}

fn is_letter(led: Led) -> bool {
    matches!(led, Led::Letter(_))
}

fn both(f: impl Fn(Via)) {
    f(Via::Typist);
    f(Via::Core);
}

// ---- the default is upstream ---------------------------------------------------------------------------------------

#[test]
fn the_default_options_are_all_on() {
    assert_eq!(TypingOptions::default(), ALL_ON);
    let typist = Typist::new(None);
    assert_eq!(typist.options(), ALL_ON);
}

#[test]
fn the_default_lights_hold_letters_and_tab() {
    both(|via| {
        let mut desk = desk_via(via);
        desk.write("say hel", true);
        desk.settle(1000);
        let plan = lights(&mut desk);
        assert_eq!(plan.0.keys().filter(|l| is_letter(**l)).count(), 26);
        assert!(plan.0.contains_key(&Led::Tab));
    });
}

#[test]
fn the_default_lights_hold_the_red_enter_while_held() {
    both(|via| {
        let mut desk = desk_via(via);
        desk.write("my pin is 4821", true);
        assert_eq!(desk.key(Named::Enter), SWALLOW);
        assert_eq!(lights(&mut desk).0.get(&Led::Enter), Some(&[255, 0, 0]));
    });
}

// ---- the light switches, one at a time -----------------------------------------------------------------------------

#[test]
fn suggestion_lights_off_removes_every_letter_and_tab_and_nothing_else() {
    both(|via| {
        let mut desk = desk_via(via);
        desk.write("say t", true);
        desk.settle(1000);
        assert!(desk.showing());
        let full = lights(&mut desk);
        assert!(full.0.contains_key(&Led::Tab));
        assert_eq!(full.0.keys().filter(|l| is_letter(**l)).count(), 26);
        set(&mut desk, TypingOptions { light_suggestions: false, ..ALL_ON });
        let off = lights(&mut desk);
        assert_eq!(off, without(&full, |l| is_letter(l) || l == Led::Tab));
        assert!(off.0.is_empty(), "nothing else was lit: {off:?}");
        // Back on: the very same plan.
        set(&mut desk, ALL_ON);
        assert_eq!(lights(&mut desk), full);
    });
}

#[test]
fn suggestion_lights_off_keeps_the_red_enter_light() {
    both(|via| {
        let mut desk = desk_via(via);
        set(&mut desk, TypingOptions { light_suggestions: false, ..ALL_ON });
        desk.write("my pin is 4821", true);
        assert_eq!(desk.key(Named::Enter), SWALLOW);
        let plan = lights(&mut desk);
        assert_eq!(plan.0.len(), 1);
        assert_eq!(plan.0.get(&Led::Enter), Some(&[255, 0, 0]));
    });
}

#[test]
fn guard_light_off_removes_only_the_red_enter_light() {
    both(|via| {
        let mut desk = desk_via(via);
        desk.write("my pin is 4821", true);
        assert_eq!(desk.key(Named::Enter), SWALLOW);
        let full = lights(&mut desk);
        assert_eq!(full.0.get(&Led::Enter), Some(&[255, 0, 0]));
        set(&mut desk, TypingOptions { light_guard: false, ..ALL_ON });
        let off = lights(&mut desk);
        assert_eq!(off, without(&full, |l| l == Led::Enter));
        assert!(!off.0.contains_key(&Led::Enter));
        // The hold itself is the core's and stays: only the light went.
        assert!(desk.holding());
    });
}

#[test]
fn guard_light_off_keeps_the_suggestion_lights() {
    both(|via| {
        let mut desk = desk_via(via);
        set(&mut desk, TypingOptions { light_guard: false, ..ALL_ON });
        desk.write("say t", true);
        desk.settle(1000);
        let plan = lights(&mut desk);
        assert!(plan.0.contains_key(&Led::Tab));
        assert_eq!(plan.0.keys().filter(|l| is_letter(**l)).count(), 26);
    });
}

/// The plan right after `Mode::TabOnly` was chosen with "say t" on the line, and 700 ms later (the flash is over).
fn plans_around_a_mode_change(via: Via, options: TypingOptions) -> (LightPlan, LightPlan) {
    let mut desk = desk_via(via);
    set(&mut desk, options);
    desk.write("say t", true);
    desk.settle(1000);
    desk.now += 1000;
    let (now, pc) = (desk.now, desk.pc.clone());
    let _ = desk.with_typist(|t| t.choose_mode(Mode::TabOnly, now, &*pc));
    let right_after = lights(&mut desk);
    desk.now += 700;
    (right_after, lights(&mut desk))
}

#[test]
fn flash_on_shows_the_mode_colour_on_the_letters_and_space() {
    both(|via| {
        let (flash, _) = plans_around_a_mode_change(via, ALL_ON);
        assert_eq!(flash.0.len(), 27);
        assert!(flash.0.values().all(|&c| c == [0, 0, 255]));
    });
}

#[test]
fn flash_off_shows_the_normal_lights_at_once() {
    both(|via| {
        let (right_after, later) =
            plans_around_a_mode_change(via, TypingOptions { light_flash: false, ..ALL_ON });
        assert_eq!(right_after, later, "no flash: the normal plan from the first moment");
        assert!(!right_after.0.contains_key(&Led::Space), "Space is lit only by the flash");
    });
}

#[test]
fn a_flash_dropped_by_the_option_does_not_come_back_when_it_is_turned_on() {
    both(|via| {
        let mut desk = desk_via(via);
        set(&mut desk, TypingOptions { light_flash: false, ..ALL_ON });
        desk.now += 1000;
        let (now, pc) = (desk.now, desk.pc.clone());
        let _ = desk.with_typist(|t| t.choose_mode(Mode::Off, now, &*pc));
        assert!(lights(&mut desk).0.is_empty());
        set(&mut desk, ALL_ON);
        assert!(lights(&mut desk).0.is_empty());
    });
}

#[test]
fn flash_off_changes_nothing_but_the_flash() {
    both(|via| {
        // Off in the flash is red on 27 keys; with the flash off the plan is empty (Off lights nothing).
        for flash in [true, false] {
            let mut desk = desk_via(via);
            set(&mut desk, TypingOptions { light_flash: flash, ..ALL_ON });
            // (The toggle key no longer cycles the modes in the thread: it is the app's switch. The typist's own mode
            // choice, which the upstream port still has, is what flashes.)
            desk.now += 1000;
            let (now, pc) = (desk.now, desk.pc.clone());
            let _ = desk.with_typist(|t| t.choose_mode(Mode::Off, now, &*pc));
            let plan = lights(&mut desk);
            assert_eq!(plan.0.len(), if flash { 27 } else { 0 }, "flash {flash}");
        }
    });
}

// ---- the Enter guard -----------------------------------------------------------------------------------------------

fn guard_off() -> TypingOptions {
    TypingOptions { guard: false, ..ALL_ON }
}

#[test]
fn with_the_guard_on_a_secret_is_held_as_before() {
    both(|via| {
        let mut desk = desk_via(via);
        set(&mut desk, ALL_ON);
        desk.write("my pin is 4821", true);
        assert_eq!(desk.key(Named::Enter), SWALLOW);
        assert!(desk.holding());
        assert_eq!(desk.key(Named::Enter), PASS);
    });
}

#[test]
fn with_the_guard_off_the_first_enter_sends_a_secret() {
    both(|via| {
        let mut desk = desk_via(via);
        set(&mut desk, guard_off());
        desk.write("my pin is 4821", true);
        assert_eq!(desk.key(Named::Enter), PASS);
        assert!(desk.text().ends_with("4821\n"));
        assert!(!desk.holding());
        assert!(!lights(&mut desk).0.contains_key(&Led::Enter), "no hold light");
        // The state is a sent message: a fresh known line with a fresh message, so a suggestion comes and an
        // innocent message is sent by the next Enter as upstream does.
        desk.write("say hel", true);
        desk.settle(1000);
        assert_eq!(desk.text(), "my pin is 4821\nsay hello");
        assert!(desk.showing());
        assert_eq!(desk.key(Named::Tab), SWALLOW);
        assert_eq!(desk.key(Named::Enter), PASS);
        assert!(desk.text().ends_with("say hello\n"));
        assert!(!desk.holding());
    });
}

#[test]
fn with_the_guard_off_the_secret_is_forgotten_with_the_message() {
    both(|via| {
        let mut desk = desk_via(via);
        set(&mut desk, guard_off());
        desk.write("my pin is 4821", true);
        assert_eq!(desk.key(Named::Enter), PASS);
        // Back on: a clean message is not held, the old secret is not remembered.
        set(&mut desk, ALL_ON);
        desk.write("see you soon", true);
        assert_eq!(desk.key(Named::Enter), PASS);
        assert!(!desk.holding());
    });
}

#[test]
fn with_the_guard_off_an_abusive_score_does_not_hold_either() {
    both(|via| {
        let mut desk = Desk::hostile(via);
        set(&mut desk, guard_off());
        desk.write("see you soon", true);
        assert_eq!(desk.key(Named::Enter), PASS);
        assert!(!desk.holding());
    });
}

#[test]
fn with_the_guard_on_an_abusive_score_is_held_as_before() {
    both(|via| {
        let mut desk = Desk::hostile(via);
        desk.write("see you soon", true);
        assert_eq!(desk.key(Named::Enter), SWALLOW);
    });
}

#[test]
fn with_the_guard_off_a_message_that_needs_no_hold_behaves_exactly_as_before() {
    both(|via| {
        let script = |desk: &mut Desk| {
            desk.write("see you soon", true);
            let first = desk.key(Named::Enter);
            desk.write("say hel", true);
            desk.settle(1000);
            let shown = desk.showing();
            let second = desk.key(Named::Enter);
            desk.write("say hel", true);
            desk.settle(1000);
            let third = desk.key(Named::Tab);
            (first, shown, second, third, desk.text(), desk.selection(), desk.field.log())
        };
        let on = script(&mut desk_via(via));
        let mut off = desk_via(via);
        set(&mut off, guard_off());
        assert_eq!(on, script(&mut off));
    });
}

#[test]
fn with_the_guard_off_a_shown_suggestion_is_still_removed_before_the_enter() {
    both(|via| {
        let mut desk = desk_via(via);
        set(&mut desk, guard_off());
        desk.write("my pin is 4821 say hel", true);
        desk.settle(1000);
        assert!(desk.showing());
        assert_eq!(desk.key(Named::Enter), PASS);
        assert_eq!(desk.text(), "my pin is 4821 say hel\n");
        assert!(!desk.showing());
    });
}

#[test]
fn with_the_guard_on_a_modified_enter_is_held_as_before() {
    both(|via| {
        let mut desk = desk_via(via);
        desk.write("my pin is 4821", true);
        assert_eq!(desk.key(Named::EnterModified), SWALLOW);
        assert!(desk.holding());
        // The Ctrl press of a second one is a key in between (keyboard.rs), so it is held again.
        assert_eq!(desk.key(Named::EnterModified), SWALLOW);
    });
}

#[test]
fn with_the_guard_off_a_modified_enter_is_not_held_either() {
    both(|via| {
        let mut desk = desk_via(via);
        set(&mut desk, guard_off());
        desk.write("my pin is 4821", true);
        assert_eq!(desk.key(Named::EnterModified), PASS);
        assert!(!desk.holding());
        assert!(!lights(&mut desk).0.contains_key(&Led::Enter));
        // As upstream's modified Enter: the keyboard cannot tell it sent, so the message stays and the line is
        // unknown; a plain Enter is passed all the same with the guard off.
        assert_eq!(desk.key(Named::Enter), PASS);
        assert!(!desk.holding());
    });
}

// ---- options meet the rest of the session --------------------------------------------------------------------------

#[test]
fn options_set_mid_session_apply_to_the_next_key_and_survive_a_mode_change() {
    both(|via| {
        let mut desk = desk_via(via);
        desk.write("my pin is 4821", true);
        assert_eq!(desk.key(Named::Enter), SWALLOW);
        assert!(desk.holding());
        // Mid-session: the guard goes off. The hold in progress is the core's; the next Enter sends it.
        let options = TypingOptions { guard: false, light_guard: false, ..ALL_ON };
        set(&mut desk, options);
        assert_eq!(desk.with_typist(|t| t.options()), options);
        assert!(!lights(&mut desk).0.contains_key(&Led::Enter));
        assert_eq!(desk.key(Named::Enter), PASS);
        // A mode round trip and the line forgotten: the options stay.
        for mode in [Mode::TabOnly, Mode::Off, Mode::GhostText] {
            desk.now += 1000;
            let (now, pc) = (desk.now, desk.pc.clone());
            let _ = desk.with_typist(|t| t.choose_mode(mode, now, &*pc));
            assert_eq!(desk.with_typist(|t| t.options()), options);
        }
        let now = desk.now;
        desk.with_typist(|t| t.reset_keys(now));
        assert_eq!(desk.with_typist(|t| t.options()), options);
        desk.now += 1000;
        desk.write("my pin is 4821", true);
        assert_eq!(desk.key(Named::Enter), PASS);
        assert!(!desk.holding());
    });
}

#[test]
fn the_core_announces_the_lights_an_option_changes() {
    let mut desk = Desk::new(Via::Core);
    desk.write("say t", true);
    desk.settle(1000);
    let now = desk.now;
    let first = desk.core().borrow_mut().updates(now);
    assert!(first.iter().any(|u| matches!(u, Update::Lights(p) if p.0.contains_key(&Led::Tab))));
    // Nothing changed, nothing announced.
    assert!(desk.core().borrow_mut().updates(now).is_empty());
    desk.core()
        .borrow_mut()
        .set_options(TypingOptions { light_suggestions: false, ..ALL_ON }, now);
    let updates = desk.core().borrow_mut().updates(now);
    assert_eq!(updates, vec![Update::Lights(LightPlan::default())]);
    desk.core().borrow_mut().set_options(ALL_ON, now);
    let updates = desk.core().borrow_mut().updates(now);
    assert!(matches!(&updates[..], [Update::Lights(p)] if p.0.contains_key(&Led::Tab)));
}

// ---- the thread (never a hook: it starts inactive and stays so) ----------------------------------------------------

fn open_scripted() -> Option<Engine> {
    aether_typing_scripted::open(WORDS, quiet_guard())
}

#[test]
fn the_typing_thread_takes_options_between_its_commands() {
    let (tx, rx) = mpsc::channel();
    let thread = TypingThread::start(
        open_scripted,
        Box::new(move |update| {
            let _ = tx.send(update);
        }),
    )
    .expect("the thread starts");
    assert!(!thread.is_active(), "no hook: the thread starts inactive");
    thread.set_options(TypingOptions { light_flash: false, guard: false, ..ALL_ON });
    thread.set_mode(Mode::Off);
    // The mode reaches the app, after the options command, so the thread took both without stopping.
    let mut heard_off = false;
    while let Ok(update) = rx.recv_timeout(Duration::from_secs(5)) {
        if update == Update::Mode(Mode::Off) {
            heard_off = true;
            break;
        }
    }
    assert!(heard_off);
    assert!(!thread.is_active());
    drop(thread);
}
