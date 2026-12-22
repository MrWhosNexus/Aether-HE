//! The typing mode's lights on the overlay layer, alone and over a carrier: the whole board is the calm white, the
//! named keys on top.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use aether_effects::overlays::*;
use aether_effects::{Engine, KeyPos, Rgb};

type Frame = BTreeMap<usize, Rgb>;

const USER: Rgb = [11, 12, 13];
const TAB: Rgb = [0, 200, 255];
const CALM: Rgb = CALM_WHITE;

fn layer() -> OverlayLayer {
    OverlayLayer::new(BTreeMap::from([("cpu".into(), vec![1, 2])]), vec![1, 2, 3, 4],
                      Pomodoro::new(10.0, 5.0), true)
}

fn user_frame() -> Frame {
    (1..=4).map(|i| (i, USER)).collect()
}

fn applied(layer: &OverlayLayer, now: f64) -> Frame {
    let mut frame = user_frame();
    layer.apply(&mut frame, now);
    frame
}

#[test]
fn the_named_keys_are_on_top_of_a_calm_board_and_no_other_key_keeps_the_users_lighting() {
    let layer = layer();
    layer.set_typing(Some(BTreeMap::from([(2, TAB), (4, [0; 3])])));
    assert_eq!(applied(&layer, 0.0), BTreeMap::from([(1, CALM), (2, TAB), (3, CALM), (4, [0; 3])]));
}

#[test]
fn on_with_no_key_stays_enabled_and_is_the_calm_board() {
    let layer = layer();
    assert!(!layer.any_enabled());
    layer.set_typing(Some(Frame::new()));
    assert!(layer.any_enabled(), "the carrier stays up between suggestions");
    assert_eq!(applied(&layer, 0.0), (1..=4).map(|i| (i, CALM)).collect::<Frame>());
    layer.set_typing(None);
    assert!(!layer.any_enabled());
    assert_eq!(layer.typing(), None);
    // Off again: the user's lighting is what the frame holds.
    assert_eq!(applied(&layer, 0.0), user_frame());
}

#[test]
fn no_effect_colour_is_left_on_any_key_including_keys_outside_the_plan_and_the_board() {
    let layer = layer();
    layer.set_typing(Some(BTreeMap::from([(1, TAB)])));
    // An effect frame with a different colour on every key, and one on a key the board does not have.
    let mut frame: Frame = (1..=4).map(|i| (i, [i as u8 * 40, 7, 9])).collect();
    frame.insert(99, [250, 1, 2]);
    layer.apply(&mut frame, 0.0);
    assert_eq!(frame, BTreeMap::from([(1, TAB), (2, CALM), (3, CALM), (4, CALM)]));
}

#[test]
fn status_bars_and_flashes_do_not_show_through_while_typing_is_on_and_come_back_after() {
    let layer = layer();
    layer.set_enabled_at("cpu", true, 0.0);
    layer.set_value("cpu", Some(1.0));
    layer.flash_at([200, 100, 0], 600, 0.0);
    layer.set_typing(Some(BTreeMap::from([(1, TAB)])));
    assert_eq!(applied(&layer, 0.0), BTreeMap::from([(1, TAB), (2, CALM), (3, CALM), (4, CALM)]));
    layer.set_typing(None);
    let frame = applied(&layer, 0.0);
    assert_eq!(frame[&2], [200, 100, 0], "the flash is the user's again");
    assert_eq!(frame[&3], [200, 100, 0]);
}

#[test]
fn the_calm_white_follows_the_users_brightness_and_lighting_switched_off_stays_dark() {
    let layer = layer();
    layer.set_typing(Some(BTreeMap::from([(2, TAB)])));
    layer.set_calm_level(0.5);
    let half = mix([0; 3], CALM, 0.5);
    assert_eq!(applied(&layer, 0.0), BTreeMap::from([(1, half), (2, TAB), (3, half), (4, half)]));
    layer.set_calm_level(0.0);
    assert_eq!(applied(&layer, 0.0), BTreeMap::from([(1, [0; 3]), (2, TAB), (3, [0; 3]), (4, [0; 3])]));
    // Out-of-range and NaN levels are kept in 0..1 (NaN is dark).
    layer.set_calm_level(7.0);
    assert_eq!(layer.calm_level(), 1.0);
    layer.set_calm_level(f64::NAN);
    assert_eq!(layer.calm_level(), 0.0);
}

#[test]
fn colours_named_by_design_code_land_on_the_boards_indices() {
    let board = BTreeMap::from([("A".to_string(), 45), ("Enter".to_string(), 57)]);
    let keys = typing_keys(
        |code| board.get(code).copied(),
        [("A", [255; 3]), ("Enter", [255, 0, 0]), ("Space", TAB)],
    );
    assert_eq!(keys, BTreeMap::from([(45, [255; 3]), (57, [255, 0, 0])]));
}

/// The frames an engine sends when it runs the carrier for `src` with this layer on top.
fn carried(layer: Arc<OverlayLayer>, src: &LightSrc, want: &Frame) {
    let keys: Vec<KeyPos> = (1..=4)
        .map(|i| KeyPos { index: i, code: format!("K{i}"), x: i as f64, y: 0.0 })
        .collect();
    let sent = Arc::new(Mutex::new(Frame::new()));
    let out = sent.clone();
    let mut engine = Engine::new(&keys, None, Box::new(move |f| {
        *out.lock().unwrap() = f.clone();
        Ok(())
    }));
    engine.set_overlay(Some(layer.hook()));
    let plan = carrier_plan(Some(src), &[1, 2, 3, 4], 4.0);
    assert!(plan.zones.is_empty());
    engine.start_zones(&[], plan.bg, plan.base);
    let deadline = Instant::now() + Duration::from_secs(2);
    while *sent.lock().unwrap() != *want {
        assert!(Instant::now() < deadline, "sent {:?}", sent.lock().unwrap());
        sleep(Duration::from_millis(5));
    }
    engine.stop();
}

#[test]
fn over_a_static_colour_or_per_key_paint_the_other_keys_are_calm_all_the_same() {
    let layer = Arc::new(layer());
    layer.set_typing(Some(BTreeMap::from([(2, TAB)])));

    let fixed = LightSrc::Light {
        fg: [100, 50, 20], bg: [0; 3], brightness: 4.0, power_on: true, full_color: false,
    };
    let calm = BTreeMap::from([(1, CALM), (2, TAB), (3, CALM), (4, CALM)]);
    carried(layer.clone(), &fixed, &calm);

    let painted = LightSrc::Custom {
        colors: BTreeMap::from([(1, [200, 0, 0]), (2, [0, 200, 0])]), brightness: 2.0,
    };
    carried(layer.clone(), &painted, &calm);

    let off = LightSrc::Light {
        fg: [100, 50, 20], bg: [0; 3], brightness: 4.0, power_on: false, full_color: false,
    };
    carried(layer.clone(), &off, &calm);

    // The bridge says how bright the user's lighting is: off is dark, and the plan's colours still show.
    layer.set_calm_level(0.0);
    carried(layer, &off, &BTreeMap::from([(1, [0; 3]), (2, TAB), (3, [0; 3]), (4, [0; 3])]));
}
