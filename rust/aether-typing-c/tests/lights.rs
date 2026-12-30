//! `ms_qmk_light` through `Typist::lights`, with the real model.
#![cfg(any(windows, target_os = "macos"))]

use std::collections::BTreeMap;

use aether_typing::{Engine, Led, LightPlan, Mode, Typist, Verdict};

const KEY_MS: u32 = 120;
/// Longer than `KB_PAUSE_MS`.
const PAUSE_MS: u32 = 400;
const START: u32 = 10_000;

const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const RED: [u8; 3] = [255, 0, 0];
const TAB: [u8; 3] = [0, 200, 255];

fn typist() -> Typist {
    Typist::new(Some(
        aether_typing_c::open().expect("the embedded model, words and guard open"),
    ))
}

fn engine(typist: &mut Typist) -> &mut Engine {
    typist.engine_mut().expect("ready")
}

fn work(typist: &mut Typist, now: u32) {
    let engine = engine(typist);
    for _ in 0..2000 {
        engine.work(now);
        while engine.output().is_some() {}
    }
}

/// Type `text` through the engine, working between keys. The time of the last key.
fn type_text(typist: &mut Typist, text: &str) -> u32 {
    let mut now = START;
    for c in text.bytes() {
        now += KEY_MS;
        assert_eq!(engine(typist).key_char(c, now), Verdict::Pass);
        work(typist, now);
    }
    now
}

fn letter(c: u8) -> Led {
    Led::Letter(c - b'a')
}

/// The 26 letters and Space in one colour, nothing else.
fn flash(colour: [u8; 3]) -> LightPlan {
    let mut keys: BTreeMap<Led, [u8; 3]> = (0..26).map(|i| (Led::Letter(i), colour)).collect();
    keys.insert(Led::Space, colour);
    LightPlan(keys)
}

/// The letters of a plan that are lit, with their brightness.
fn lit(plan: &LightPlan) -> BTreeMap<Led, u8> {
    plan.0
        .iter()
        .filter(|(led, rgb)| matches!(led, Led::Letter(_)) && **rgb != [0; 3])
        .map(|(&led, &rgb)| {
            assert_eq!(rgb, [rgb[0]; 3], "white");
            (led, rgb[0])
        })
        .collect()
}

fn letters(plan: &LightPlan) -> usize {
    plan.0
        .keys()
        .filter(|k| matches!(k, Led::Letter(_)))
        .count()
}

#[test]
fn a_fresh_keyboard_colours_nothing() {
    assert_eq!(typist().lights(START), LightPlan::default());
}

#[test]
fn not_ready_colours_nothing_but_flashes_red() {
    let mut typist = Typist::new(None);
    assert_eq!(typist.lights(START), LightPlan::default());
    typist.start_flash(START);
    assert_eq!(typist.lights(START), flash(RED));
    assert_eq!(typist.lights(START + 599), flash(RED));
    assert_eq!(typist.lights(START + 600), LightPlan::default());
}

#[test]
fn the_flash_shows_the_mode_on_the_letters_and_space_for_600_ms() {
    let mut typist = typist();
    for (mode, colour) in [
        (Mode::GhostText, GREEN),
        (Mode::TabOnly, BLUE),
        (Mode::Off, RED),
    ] {
        engine(&mut typist).set_mode(mode);
        while engine(&mut typist).output().is_some() {}
        typist.start_flash(START);
        assert_eq!(typist.lights(START), flash(colour));
        assert_eq!(typist.lights(START + 599), flash(colour));
        assert_eq!(typist.lights(START + 600), LightPlan::default());
    }
}

#[test]
fn a_finished_flash_does_not_come_back() {
    let mut typist = typist();
    typist.start_flash(START);
    assert_eq!(typist.lights(START + 600), LightPlan::default());
    // `toggled` is cleared, so not even a clock back inside the window shows it.
    assert_eq!(typist.lights(START + 1), LightPlan::default());
}

#[test]
fn the_flash_is_timed_across_the_clock_wrapping() {
    let mut typist = typist();
    let at = u32::MAX - 100;
    typist.start_flash(at);
    assert_eq!(typist.lights(at.wrapping_add(599)), flash(GREEN));
    assert_eq!(typist.lights(at.wrapping_add(600)), LightPlan::default());
}

#[test]
fn the_three_likeliest_letters_are_white_and_the_rest_black() {
    let mut typist = typist();
    let now = type_text(&mut typist, "how are y");
    let top = engine(&mut typist).light_top();
    assert_eq!(top.len(), 3);

    let plan = typist.lights(now);
    assert_eq!(letters(&plan), 26);
    // No Space, Tab or Enter: nothing is offered before the pause and nothing is held.
    assert_eq!(plan.0.len(), 26);
    let expected: BTreeMap<Led, u8> = top
        .iter()
        .map(|&(l, chance)| (Led::Letter(l), (48.0 + 207.0 * chance.sqrt()) as u8))
        .collect();
    assert_eq!(lit(&plan), expected);
    assert!(plan.0[&letter(b'o')][0] > 240);
}

#[test]
fn brightness_is_truncated_not_rounded() {
    let mut typist = typist();
    let mut now = START;
    let mut told_apart = 0;
    for c in b"the weather is very nice today so we should go out for a walk" {
        now += KEY_MS;
        engine(&mut typist).key_char(*c, now);
        work(&mut typist, now);
        let top = engine(&mut typist).light_top();
        let plan = typist.lights(now);
        for (l, chance) in top {
            let exact = 48.0_f32 + 207.0 * chance.sqrt();
            assert_eq!(plan.0[&Led::Letter(l)], [exact.trunc() as u8; 3]);
            told_apart += u32::from(exact.trunc() != exact.round());
        }
    }
    assert!(told_apart > 0, "no chance here tells the two apart");
}

#[test]
fn tab_lights_while_a_suggestion_is_offered() {
    for mode in [Mode::GhostText, Mode::TabOnly] {
        let mut typist = typist();
        engine(&mut typist).set_mode(mode);
        let mut now = type_text(&mut typist, "i will see you tom");
        assert!(!typist.lights(now).0.contains_key(&Led::Tab));

        now += PAUSE_MS;
        work(&mut typist, now);
        assert_eq!(typist.lights(now).0.get(&Led::Tab), Some(&TAB), "{mode:?}");

        now += KEY_MS;
        assert_eq!(engine(&mut typist).key_tab(now), Verdict::Swallow);
        assert!(!typist.lights(now).0.contains_key(&Led::Tab), "{mode:?}");
    }
}

#[test]
fn enter_is_red_while_a_message_is_held() {
    let mut typist = typist();
    let mut now = type_text(&mut typist, "my password is hunter22");
    assert!(!typist.lights(now).0.contains_key(&Led::Enter));

    now += KEY_MS;
    assert_eq!(engine(&mut typist).key_enter(now), Verdict::Swallow);
    assert_eq!(typist.lights(now).0.get(&Led::Enter), Some(&RED));

    now += KEY_MS;
    assert_eq!(engine(&mut typist).key_enter(now), Verdict::Pass);
    assert!(!typist.lights(now).0.contains_key(&Led::Enter));
}

#[test]
fn off_colours_nothing_once_the_flash_is_over() {
    let mut typist = typist();
    let now = type_text(&mut typist, "how are y");
    engine(&mut typist).set_mode(Mode::Off);
    assert_eq!(typist.lights(now), LightPlan::default());
}

#[test]
fn the_flash_covers_the_letters_tab_and_enter_lights() {
    let mut typist = typist();
    let mut now = type_text(&mut typist, "how are y");
    now += PAUSE_MS;
    work(&mut typist, now);
    typist.start_flash(now);
    assert_eq!(typist.lights(now), flash(GREEN));
    let after = typist.lights(now + 600);
    assert_eq!(after.0.get(&Led::Tab), Some(&TAB));
    assert_eq!(lit(&after).len(), 3);
}

#[test]
fn keys_are_named_as_the_apps_key_map_names_them() {
    let names: Vec<&str> = (0..26)
        .map(Led::Letter)
        .chain([Led::Space, Led::Tab, Led::Enter])
        .map(Led::design_code)
        .collect();
    assert_eq!(names[..26].concat(), "ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    assert_eq!(names[26..], ["Space", "Tab", "Enter"]);
}
