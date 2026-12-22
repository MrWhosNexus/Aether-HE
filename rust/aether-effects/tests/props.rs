//! Property tests for the generators that use randomness (golden covers their
//! maths with a scripted RNG): determinism per seed, particle cap, density
//! independent of fps, output confined to the zone.

mod common;

use std::collections::BTreeMap;

use aether_effects::{Inputs, Renderer, Rgb, Rng, ZoneSpec, MAX_PARTICLES};

fn spec(mode: &str, speed: f64) -> ZoneSpec {
    ZoneSpec {
        indices: common::keys().iter().map(|k| k.index).collect(),
        mode: mode.into(),
        palette: vec![[255, 0, 0], [0, 255, 0], [0, 0, 255]],
        bg: [3, 3, 3],
        speed,
        ..Default::default()
    }
}

fn renderer(mode: &str, speed: f64, fps: Option<f64>, rng: Rng) -> Renderer {
    let mut r = Renderer::with_rng(&common::keys(), fps, rng);
    r.set_zones(&[spec(mode, speed)], [0, 0, 0], BTreeMap::new());
    r
}

/// A key pressed and released alternately, cycling through all keys.
fn press(i: usize, idx: &[usize]) -> Inputs {
    let mut inp = Inputs::default();
    if i % 2 == 0 {
        inp.depths.insert(idx[(i / 2) % idx.len()], 3.0);
    }
    inp
}

const RANDOM_MODES: [&str; 8] = ["twinkle", "striation", "frenzy", "rain", "ripple", "cross", "fireworks", "reactive"];

#[test]
fn deterministic_for_a_fixed_seed() {
    let idx: Vec<usize> = common::keys().iter().map(|k| k.index).collect();
    for mode in RANDOM_MODES {
        let run = |seed| {
            let mut r = renderer(mode, 0.7, None, Rng::seeded(seed));
            (0..240).map(|i| r.render(i as f64 / 60.0, &press(i, &idx))).collect::<Vec<_>>()
        };
        assert_eq!(run(7), run(7), "{mode}: same seed, same frames");
    }
    // and the seed matters
    let run = |seed| {
        let mut r = renderer("twinkle", 0.7, None, Rng::seeded(seed));
        (0..240).map(|i| r.render(i as f64 / 60.0, &Inputs::default())).collect::<Vec<_>>()
    };
    assert_ne!(run(1), run(2));
}

#[test]
fn frames_cover_exactly_the_zone_and_stay_colourful() {
    let idx: Vec<usize> = common::keys().iter().map(|k| k.index).collect();
    for mode in RANDOM_MODES {
        let mut r = renderer(mode, 1.0, None, Rng::seeded(3));
        let mut lit = false;
        for i in 0..600 {
            let f = r.render(i as f64 / 60.0, &press(i, &idx));
            assert_eq!(f.keys().copied().collect::<Vec<_>>(), idx, "{mode}");
            lit |= f.values().any(|c: &Rgb| *c != [3, 3, 3] && *c != [0, 0, 0]);
        }
        assert!(lit, "{mode} never lit anything");
    }
}

#[test]
fn particle_count_is_capped() {
    let idx: Vec<usize> = common::keys().iter().map(|k| k.index).collect();
    // scripted rng: random()==0 -> every spawn roll succeeds on every step
    for mode in ["frenzy", "rain", "ripple", "cross", "fireworks"] {
        let mut r = renderer(mode, 0.0, None, Rng::scripted());
        let mut peak = 0;
        // 1 ms steps for 1.2 s: far more spawns than the cap, none expired yet
        for i in 0..1200 {
            r.render(i as f64 / 1000.0, &press(i, &idx));
            peak = peak.max(r.particle_count());
            assert!(r.particle_count() <= MAX_PARTICLES, "{mode} exceeded the cap");
        }
        assert!(peak >= 40, "{mode}: expected the spawner to be pushed hard (peak {peak})");
    }
}

/// Mean live particles over 60 simulated seconds at the given frame rate.
fn mean_particles(mode: &str, fps: f64) -> f64 {
    let mut r = renderer(mode, 0.5, Some(fps), Rng::seeded(99));
    let n = (fps * 60.0) as usize;
    let mut sum = 0usize;
    for i in 0..n {
        r.render(i as f64 / fps, &Inputs::default());
        sum += r.particle_count();
    }
    sum as f64 / n as f64
}

#[test]
fn spawn_density_is_independent_of_fps() {
    for mode in ["rain", "frenzy", "twinkle"] {
        let hi = mean_particles(mode, 60.0);
        let lo = mean_particles(mode, 28.0);
        assert!(hi > 1.0, "{mode}: nothing spawned");
        let ratio = lo / hi;
        assert!((0.85..=1.15).contains(&ratio), "{mode}: density at 28 fps is {ratio:.2}x the 60 fps density ({lo:.1} vs {hi:.1})");
    }
}

#[test]
fn unknown_zone_indices_and_empty_zones_are_dropped() {
    let mut r = Renderer::with_seed(&common::keys(), None, 1);
    let z = ZoneSpec { indices: vec![0, 9999], mode: "wave".into(), ..Default::default() };
    let empty = ZoneSpec { mode: "wave".into(), ..Default::default() };
    r.set_zones(&[z, empty], [5, 5, 5], BTreeMap::new());
    let f = r.render(0.0, &Inputs::default());
    assert_eq!(f.len(), 65);
    assert!(!f.contains_key(&9999));
}

#[test]
fn zone_spec_json_defaults() {
    let z: ZoneSpec = serde_json::from_str(r#"{"indices":[1,2],"mode":"wave","palette":[[255,128.9,0,9]]}"#).unwrap();
    assert_eq!((z.speed, z.bright, z.direction, z.orient.as_str(), z.bg), (0.5, 1.0, 0, "v", [0, 0, 0]));
    assert_eq!(z.palette, vec![[255, 128, 0]]);
    let z: ZoneSpec = serde_json::from_str("{}").unwrap();
    assert!(z.indices.is_empty());
}
