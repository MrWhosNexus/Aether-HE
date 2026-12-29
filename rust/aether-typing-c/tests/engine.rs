//! The vendored core with the real model, word list and guard, through `Engine`.
#![cfg(any(windows, target_os = "macos"))]

use std::{sync::mpsc, thread, time::Duration};

use aether_typing::{Engine, Mode, Out, Verdict};

/// Keys are this far apart, as upstream's own tests type.
const KEY_MS: u32 = 120;
/// Longer than `KB_PAUSE_MS`.
const PAUSE_MS: u32 = 400;

fn open() -> Engine {
    aether_typing_c::open().expect("the embedded model, words and guard open")
}

/// Work until the core has nothing left to do, collecting what it types.
fn work(engine: &mut Engine, now: u32) -> Vec<Out> {
    let mut typed = Vec::new();
    for _ in 0..2000 {
        engine.work(now);
        typed.extend(std::iter::from_fn(|| engine.output()));
    }
    typed
}

/// Type `text`, working between keys. What the core typed meanwhile, and the time of the last key.
fn type_text(engine: &mut Engine, text: &str, now: &mut u32) -> Vec<Out> {
    let mut typed = Vec::new();
    for c in text.bytes() {
        *now += KEY_MS;
        assert_eq!(engine.key_char(c, *now), Verdict::Pass);
        typed.extend(work(engine, *now));
    }
    typed
}

#[test]
fn opens_in_ghost_text_with_nothing_to_say() {
    let mut engine = open();
    assert_eq!(engine.mode(), Mode::GhostText);
    assert!(engine.enabled());
    assert!(!engine.holding() && !engine.showing() && !engine.offering());
    assert_eq!(engine.light(), [0.0; 26]);
    assert!(engine.light_top().is_empty());
    assert_eq!(engine.output(), None);
}

#[test]
fn refuses_junk() {
    static JUNK: [u8; 64] = [b'x'; 64];
    let (model, words, guard) = (
        aether_typing_c::MODEL,
        aether_typing_c::WORDS,
        aether_typing_c::GUARD,
    );
    for junk in [&JUNK[..], &JUNK[..3], &[]] {
        assert!(Engine::open(junk, words, guard).is_none());
        assert!(Engine::open(model, junk, guard).is_none());
        assert!(Engine::open(model, words, junk).is_none());
    }
    // A refusal holds nothing and spoils nothing.
    open();
}

#[test]
fn one_engine_at_a_time() {
    let first = open();
    assert!(
        aether_typing_c::open().is_none(),
        "a second on the same thread would wait for itself"
    );

    let (send, receive) = mpsc::channel();
    let other = thread::spawn(move || send.send(aether_typing_c::open().is_some()).unwrap());
    assert!(
        receive.recv_timeout(Duration::from_millis(100)).is_err(),
        "another thread waits"
    );
    drop(first);
    assert!(receive.recv().unwrap());
    other.join().unwrap();
    open();
}

#[test]
fn a_new_engine_starts_over() {
    let mut now = 10_000;
    let mut engine = open();
    engine.set_mode(Mode::TabOnly);
    type_text(&mut engine, "my password is hunter22", &mut now);
    assert_eq!(engine.key_enter(now + KEY_MS), Verdict::Swallow);
    drop(engine);

    let mut engine = open();
    assert_eq!(engine.mode(), Mode::GhostText);
    assert!(!engine.holding());
    assert_eq!(engine.light(), [0.0; 26]);
    assert_eq!(engine.output(), None);
    // The message held before is gone: this Enter has nothing to hold.
    assert_eq!(engine.key_enter(now + 2 * KEY_MS), Verdict::Pass);
}

#[test]
fn a_pause_suggests_and_tab_accepts() {
    let mut engine = open();
    let mut now = 10_000;
    type_text(&mut engine, "i will see you tom", &mut now);
    let typed = work(&mut engine, now + PAUSE_MS);
    assert_eq!(typed, [Out::Text("orrow".into()), Out::SelectBack(5)]);
    assert!(engine.showing() && engine.offering());

    assert_eq!(engine.key_tab(now + PAUSE_MS + KEY_MS), Verdict::Swallow);
    assert_eq!(engine.output(), Some(Out::Right));
    assert_eq!(engine.output(), None);
    assert!(!engine.showing() && !engine.offering());
}

#[test]
fn a_clear_slip_is_fixed() {
    let mut engine = open();
    let mut now = 10_000;
    let typed = type_text(&mut engine, "i will recieve ", &mut now);
    assert_eq!(typed, [Out::Backspace(8), Out::Text("receive ".into())]);
}

#[test]
fn the_likeliest_letters_are_lit() {
    let mut engine = open();
    let mut now = 10_000;
    type_text(&mut engine, "how are y", &mut now);
    let top = engine.light_top();
    assert_eq!(top.len(), 3);
    assert_eq!(top[0].0, b'o' - b'a');
    assert!(top[0].1 > 0.9 && top[0].1 >= top[1].1 && top[1].1 >= top[2].1);
    assert_eq!(engine.light()[usize::from(top[0].0)], top[0].1);
}

#[test]
fn a_secret_holds_enter_once() {
    let mut engine = open();
    let mut now = 10_000;
    type_text(&mut engine, "my password is hunter22", &mut now);
    now += KEY_MS;
    assert_eq!(engine.key_enter(now), Verdict::Swallow);
    assert!(engine.holding());
    now += KEY_MS;
    assert_eq!(engine.key_enter(now), Verdict::Pass);
    assert!(!engine.holding());

    // Sent, so forgotten.
    type_text(&mut engine, "see you", &mut now);
    now += KEY_MS;
    assert_eq!(engine.key_enter(now), Verdict::Pass);
}

#[test]
fn tab_only_types_nothing_until_tab_and_backspace_takes_it_back() {
    let mut engine = open();
    engine.set_mode(Mode::TabOnly);
    assert_eq!(engine.mode(), Mode::TabOnly);
    let mut now = 10_000;
    type_text(&mut engine, "how are y", &mut now);
    assert_eq!(work(&mut engine, now + PAUSE_MS), []);
    assert!(engine.offering() && !engine.showing());

    now += PAUSE_MS + KEY_MS;
    assert_eq!(engine.key_tab(now), Verdict::Swallow);
    assert_eq!(engine.output(), Some(Out::Text("ou ".into())));
    assert_eq!(engine.key_backspace(now + KEY_MS), Verdict::Swallow);
    assert_eq!(engine.output(), Some(Out::Backspace(3)));
}

#[test]
fn leaving_ghost_text_removes_the_suggestion_and_off_passes_everything() {
    let mut engine = open();
    let mut now = 10_000;
    type_text(&mut engine, "how are y", &mut now);
    work(&mut engine, now + PAUSE_MS);
    assert!(engine.showing());

    engine.set_mode(Mode::Off);
    assert_eq!(engine.output(), Some(Out::Backspace(1)));
    assert_eq!(engine.mode(), Mode::Off);
    assert!(!engine.enabled() && !engine.showing());
    assert_eq!(engine.light(), [0.0; 26]);

    now += PAUSE_MS;
    assert_eq!(
        type_text(&mut engine, "teh my password is hunter22", &mut now),
        []
    );
    for verdict in [
        engine.key_tab(now),
        engine.key_backspace(now),
        engine.key_enter(now),
        engine.key_enter_modified(now),
        engine.key_other(now),
    ] {
        assert_eq!(verdict, Verdict::Pass);
    }
    assert_eq!(work(&mut engine, now + PAUSE_MS), []);

    engine.set_mode(Mode::GhostText);
    assert_eq!(engine.mode(), Mode::GhostText);
}

#[test]
fn the_model_can_be_stepped_for_the_stats_line() {
    let mut engine = open();
    let mut now = 10_000;
    engine.key_other(now);
    engine.model_truncate(0);
    // 64 fill the context; more, or a symbol the model does not have, are ignored.
    for i in 0..70 {
        engine.model_step(17 + i % 26);
    }
    engine.model_step(200);
    engine.model_truncate(0);
    engine.new_line();
    assert_eq!(type_text(&mut engine, "i will recieve ", &mut now).len(), 2);
}
