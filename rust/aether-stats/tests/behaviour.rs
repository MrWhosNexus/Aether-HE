//! Behaviour the Python golden cannot show: failed writes keep the delta, the
//! background flusher, concurrent feeding + reading. Files only under temp_dir().

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aether_stats::telemetry::{Options, Telemetry};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("aether-stats-beh-{}-{}", std::process::id(), name));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn opts(interval: f64) -> Options {
    Options {
        board: Some("win60".into()),
        today: Some(Arc::new(|| "2026-12-13".into())),
        flush_interval_s: interval,
        ..Options::default()
    }
}

fn press(t: &Telemetry, idx: u32, peak: f64, n: usize) {
    for k in 0..n {
        let t0 = k as f64;
        t.feed(idx, peak / 2.0, t0);
        t.feed(idx, peak, t0 + 0.05);
        t.feed(idx, 0.0, t0 + 0.1);
    }
}

#[test]
fn failed_flush_keeps_the_delta() {
    let d = tmp("fail");
    // the stats "folder" is a plain file: create_dir_all fails
    let root = d.join("stats");
    fs::write(&root, "not a folder").unwrap();
    let t = Telemetry::with_options(root.clone(), opts(0.0));
    press(&t, 5, 2.0, 3);
    assert!(!t.flush());
    assert_eq!(t.aggregate(1)[&5].presses, 3, "pending survives a failed flush");
    fs::remove_file(&root).unwrap();
    assert!(t.flush());
    assert_eq!(t.aggregate(1)[&5].presses, 3);
    assert!(root.join("2026-12-13.json").is_file());
    assert!(!root.join("2026-12-13.json.tmp").exists());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn background_flusher_writes_and_close_stops_it() {
    let d = tmp("flusher");
    let root = d.join("stats");
    let t = Telemetry::with_options(root.clone(), opts(0.05));
    press(&t, 5, 2.0, 2);
    let end = Instant::now() + Duration::from_secs(5);
    while !root.join("2026-12-13.json").is_file() {
        assert!(Instant::now() < end, "flusher never wrote");
        std::thread::sleep(Duration::from_millis(20));
    }
    press(&t, 5, 2.0, 1);
    t.close();
    let text = fs::read_to_string(root.join("2026-12-13.json")).unwrap();
    assert!(text.contains("\"presses\":3") || text.contains("\"presses\":2"));
    let t2 = Telemetry::with_options(root.clone(), opts(0.0));
    assert_eq!(t2.aggregate(1)[&5].presses, 3);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn concurrent_feed_flush_and_read() {
    let d = tmp("conc");
    let root = d.join("stats");
    let t = Telemetry::with_options(root.clone(), opts(0.0));
    let feeder = {
        let t = t.clone();
        std::thread::spawn(move || press(&t, 7, 2.0, 500))
    };
    let reader = {
        let t = t.clone();
        std::thread::spawn(move || {
            for _ in 0..50 {
                t.flush();
                let _ = t.aggregate(1);
                let _ = t.games_seen(1);
            }
        })
    };
    feeder.join().unwrap();
    reader.join().unwrap();
    t.flush();
    assert_eq!(t.aggregate(1)[&7].presses, 500, "nothing lost or double-counted");
    let _ = fs::remove_dir_all(&d);
}
