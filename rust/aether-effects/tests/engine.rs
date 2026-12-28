mod common;

use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use aether_effects::{Engine, Rgb, ZoneSpec};

type Frames = Arc<Mutex<Vec<BTreeMap<usize, Rgb>>>>;

fn recording(keys: &[aether_effects::KeyPos], max_fps: Option<f64>) -> (Engine, Frames) {
    let frames: Frames = Arc::new(Mutex::new(Vec::new()));
    let f2 = frames.clone();
    let e = Engine::new(keys, max_fps, Box::new(move |f| {
        f2.lock().unwrap().push(f.clone());
        Ok(())
    }));
    (e, frames)
}

fn ms(n: u64) {
    sleep(Duration::from_millis(n));
}

#[test]
fn frames_arrive_and_stop_works() {
    let keys = common::keys();
    let (mut e, frames) = recording(&keys, None);
    assert!(!e.is_running());
    e.start("wave", &[[255, 0, 0], [0, 0, 255]], [0, 0, 0], 0.5, 1.0, 0, "v");
    assert!(e.is_running());
    ms(250);
    assert!(frames.lock().unwrap().len() >= 5);
    assert_eq!(e.last_frame().len(), keys.len());
    e.stop();
    assert!(!e.is_running());
    assert!(e.last_frame().is_empty());
    let n = frames.lock().unwrap().len();
    ms(100);
    assert_eq!(frames.lock().unwrap().len(), n, "no frames after stop");
    // a restart works again and animates (frames differ over time)
    e.start("wave", &[[255, 0, 0], [0, 0, 255]], [0, 0, 0], 1.0, 1.0, 0, "v");
    ms(300);
    e.stop();
    let f = frames.lock().unwrap();
    assert!(f[n] != *f.last().unwrap());
}

#[test]
fn restart_replaces_the_run() {
    let keys = common::keys();
    let (mut e, frames) = recording(&keys, None);
    e.start("static", &[[10, 20, 30]], [0, 0, 0], 0.5, 1.0, 0, "v");
    ms(60);
    e.start("static", &[[200, 0, 0]], [0, 0, 0], 0.5, 1.0, 0, "v");
    ms(100);
    let n = frames.lock().unwrap().len();
    e.stop();
    let f = frames.lock().unwrap();
    assert!(n > 2);
    // after the restart, no frame of the old colour may appear any more
    let first_new = f.iter().position(|fr| fr[&0] == aether_effects::color::gamma([200, 0, 0])).expect("new run frames");
    assert!(f[first_new..].iter().all(|fr| fr[&0] == aether_effects::color::gamma([200, 0, 0])));
}

#[test]
fn failing_send_ends_the_run_and_releases_music() {
    let keys = common::keys();
    let calls = Arc::new(AtomicUsize::new(0));
    let c2 = calls.clone();
    let mut e = Engine::new(&keys, None, Box::new(move |_| {
        if c2.fetch_add(1, Ordering::SeqCst) >= 2 {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "gone"))
        } else {
            Ok(())
        }
    }));
    let power = Arc::new(Mutex::new(Vec::new()));
    let p2 = power.clone();
    e.set_music_power_hook(Some(Box::new(move |on| p2.lock().unwrap().push(on))));
    e.start("music", &[[255, 0, 0]], [0, 0, 0], 0.5, 1.0, 0, "v");
    let t0 = Instant::now();
    while e.is_running() && t0.elapsed() < Duration::from_secs(2) {
        ms(5);
    }
    assert!(!e.is_running(), "run must end after a failed send");
    assert_eq!(calls.load(Ordering::SeqCst), 3, "no sends after the failure");
    assert_eq!(*power.lock().unwrap(), vec![true, false], "capture released when the stream dies");
}

#[test]
fn fps_cap_paces_the_stream() {
    let keys = common::keys();
    let (e, _) = recording(&keys, Some(20.0));
    assert_eq!(e.fps(), 20.0);
    assert_eq!(recording(&keys, Some(120.0)).0.fps(), 60.0, "a cap only lowers the rate");
    assert_eq!(recording(&keys, None).0.fps(), 60.0);
    assert_eq!(recording(&keys, Some(0.0)).0.fps(), 60.0);
    drop(e);
    let (mut e, frames) = recording(&keys, Some(20.0));
    e.start("wave", &[[255, 0, 0]], [0, 0, 0], 0.5, 1.0, 0, "v");
    ms(1000);
    e.stop();
    let n = frames.lock().unwrap().len();
    assert!((14..=22).contains(&n), "20 fps over 1 s gave {n} frames");
    let (mut e, frames) = recording(&keys, None);
    e.start("wave", &[[255, 0, 0]], [0, 0, 0], 0.5, 1.0, 0, "v");
    ms(1000);
    e.stop();
    let n = frames.lock().unwrap().len();
    assert!((35..=66).contains(&n), "60 fps over 1 s gave {n} frames");
}

#[test]
fn music_power_hook_follows_the_zones() {
    let keys = common::keys();
    let (mut e, _) = recording(&keys, None);
    let power = Arc::new(Mutex::new(Vec::new()));
    let p2 = power.clone();
    e.set_music_power_hook(Some(Box::new(move |on| p2.lock().unwrap().push(on))));
    let idx: Vec<usize> = keys.iter().map(|k| k.index).collect();
    let zone = |mode: &str| ZoneSpec { indices: idx.clone(), mode: mode.into(), palette: vec![[255, 255, 255]], ..Default::default() };
    e.start_zones(&[zone("music")], [0, 0, 0], BTreeMap::new());
    e.start_zones(&[zone("music")], [0, 0, 0], BTreeMap::new()); // palette edit: still on
    e.start_zones(&[zone("wave")], [0, 0, 0], BTreeMap::new());
    e.start_zones(&[zone("wave"), zone("music")], [0, 0, 0], BTreeMap::new());
    e.stop();
    assert_eq!(*power.lock().unwrap(), vec![true, true, false, true, false]);
}

#[test]
fn sources_overlay_and_music_state_reach_the_frame() {
    let keys = common::keys();
    let (mut e, frames) = recording(&keys, None);
    e.set_depth_source(Some(Box::new(|| [(0usize, 3.0)].into_iter().collect())));
    // overlay that panics must not stop the stream
    e.set_overlay(Some(Box::new(|f, _| {
        f.insert(1, [1, 2, 3]);
        panic!("broken overlay");
    })));
    e.start("reactive", &[[255, 0, 0]], [0, 0, 0], 0.5, 1.0, 0, "v");
    // Wait for the frames rather than a fixed time: each frame unwinds a
    // panic, which is slow when the whole workspace runs tests in parallel.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while frames.lock().unwrap().len() <= 3 && std::time::Instant::now() < deadline {
        ms(10);
    }
    e.stop();
    let f = frames.lock().unwrap();
    assert!(f.len() > 3, "stream survived the panicking overlay");
    assert_eq!(f[1][&0], aether_effects::color::gamma([255, 0, 0]), "pressed key snaps to full colour");
    assert_eq!(f[1][&1], [1, 2, 3], "overlay applied (before the panic)");
}
