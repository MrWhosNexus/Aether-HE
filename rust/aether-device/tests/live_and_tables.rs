//! Live-travel bookkeeping, calibration frames and the WIN60 table
//! read-modify-writes, against scripted in-memory boards (no hardware).

use aether_device::{CalibFrame, CalibStatus, Driver, KeyMap, LightRange, LiveState, MockLink,
                    SocdPair, Win60};
use aether_protocol as proto;
use std::collections::BTreeMap;
use std::time::Duration;

fn km() -> KeyMap {
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ui/keymap.json");
    KeyMap::from_json(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn some_key(km: &KeyMap) -> (usize, String) {
    let (i, c) = km.code_of_index.iter().next().unwrap();
    (*i, c.clone())
}

#[test]
fn a_held_key_stays_and_a_released_one_clears_after_upward_silence() {
    let km = km();
    let (idx, code) = some_key(&km);
    let mut s = LiveState::new(&km);
    s.sample(idx, 1.0, 0.0);
    s.sample(idx, 2.0, 0.05);
    s.tick(5.0);
    assert_eq!(s.snapshot().get(&code), Some(&2.0), "held flat: no decay");
    s.sample(idx, 1.2, 5.1); // moving up
    s.tick(5.2);
    assert!(s.snapshot().contains_key(&code));
    s.tick(5.4); // a slow move reports every 0.21 s
    assert!(s.snapshot().contains_key(&code));
    s.tick(5.7); // > 0.5 s of silence after an upward report, and no OS to ask
    assert!(!s.snapshot().contains_key(&code));
}

#[test]
fn a_quick_tap_stays_visible_at_its_peak_briefly() {
    let km = km();
    let (idx, code) = some_key(&km);
    let mut s = LiveState::new(&km);
    s.sample(idx, 1.8, 0.0);
    s.sample(idx, 0.0, 0.03);
    assert_eq!(s.snapshot().get(&code), Some(&1.8));
    s.tick(0.2);
    assert!(!s.snapshot().contains_key(&code));
}

#[test]
fn a_silent_key_the_os_reports_up_is_cleared() {
    let km = km();
    let (idx, code) = some_key(&km);
    let mut s = LiveState::new(&km);
    s.is_key_down = Some(Box::new(|_| Some(false)));
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = seen.clone();
    s.on_sample = Some(Box::new(move |i, mm, _| sink.lock().unwrap().push((i, mm))));
    s.sample(idx, 1.0, 0.0);
    s.tick(4.9);
    assert!(s.snapshot().contains_key(&code), "never pressed for the OS: perhaps a partial press held still");
    s.tick(5.1);
    assert!(!s.snapshot().contains_key(&code));
    assert_eq!(*seen.lock().unwrap(), vec![(idx, 1.0), (idx, 0.0)]);
}

/// A finger that settles a little at the bottom is no release: the OS still has the key down.
#[test]
fn a_held_key_stays_after_a_small_move_up_until_the_os_reports_it_up() {
    let km = km();
    let (idx, code) = some_key(&km);
    let mut s = LiveState::new(&km);
    let down = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let os = down.clone();
    s.is_key_down = Some(Box::new(move |_| Some(os.load(std::sync::atomic::Ordering::SeqCst))));
    s.sample(idx, 3.40, 0.0);
    s.sample(idx, 3.35, 0.1);
    for i in 0..3000 {
        s.tick(0.1 + f64::from(i) * 0.01);
    }
    assert_eq!(s.snapshot().get(&code), Some(&3.35), "held for 30 s");
    // Released, and the board's last word was partway up.
    s.sample(idx, 1.10, 30.2);
    down.store(false, std::sync::atomic::Ordering::SeqCst);
    s.tick(30.5);
    assert!(s.snapshot().contains_key(&code));
    s.tick(30.8);
    assert!(!s.snapshot().contains_key(&code));
}

/// A remapped key, or one held just above a deep actuation point: the OS never says it is down.
#[test]
fn a_deep_hold_the_os_does_not_know_of_stays() {
    let km = km();
    let (idx, code) = some_key(&km);
    let mut s = LiveState::new(&km);
    s.is_key_down = Some(Box::new(|_| Some(false)));
    s.sample(idx, 1.9, 0.0);
    s.sample(idx, 1.8, 0.1);
    s.tick(60.0);
    assert_eq!(s.snapshot().get(&code), Some(&1.8));
}

#[test]
fn what_is_left_of_a_light_touch_is_cleared() {
    let km = km();
    let (idx, _) = some_key(&km);
    let mut s = LiveState::new(&km);
    s.is_key_down = Some(Box::new(|_| Some(false)));
    s.sample(idx, 0.07, 0.0);
    s.tick(0.6);
    assert!(s.snapshot().is_empty());
}

/// Real presses on a WIN 60 HE, frame by frame through the driver: every depth of the slow ones is shown (their frames
/// have another length byte), a held key stays, and a released one is gone.
#[test]
fn recorded_presses_show_every_depth_hold_and_release() {
    use std::sync::{Arc, Mutex};
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/win60_travel.txt")).unwrap();
    let km = km();
    let next: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
    let frames = next.clone();
    let board = Win60::new(Box::new(MockLink::new(move |_| std::mem::take(&mut *frames.lock().unwrap()))), LightRange::default());
    let os: Arc<Mutex<std::collections::BTreeSet<usize>>> = Arc::default();
    let probe = os.clone();
    let mut s = LiveState::new(&km);
    s.is_key_down = Some(Box::new(move |i| Some(probe.lock().unwrap().contains(&i))));
    let (mut now, mut last, mut slow) = (19.0, BTreeMap::new(), 0);
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let w: Vec<&str> = line.split(' ').collect();
        let at: f64 = w[0].parse().unwrap();
        // The time between frames, as the reader's thread passes it.
        while now + 0.01 < at {
            now += 0.01;
            s.tick(now);
            for (code, mm) in &last {
                if *mm >= 0.30 {
                    assert_eq!(s.snapshot().get(code), Some(mm), "{code} at {now:.2}");
                }
            }
        }
        now = at;
        let n: Vec<u16> = w[2..].iter().map(|v| v.parse().unwrap()).collect();
        if w[1] == "o" {
            let i = n[0] as usize * proto::ROW_STRIDE + n[1] as usize;
            if n[2] == 1 { os.lock().unwrap().insert(i); } else { os.lock().unwrap().remove(&i); }
            continue;
        }
        let mut r = vec![0u8; 64];
        (r[0], r[1], r[5], r[6], r[7], r[8]) = (1, 33, n[0] as u8, 1, n[1] as u8, n[2] as u8);
        r[9..11].copy_from_slice(&n[3].to_le_bytes());
        next.lock().unwrap().push(r);
        board.open_trigger_test(&[]).unwrap(); // any write hands the scripted frame over
        let mut out = vec![];
        board.poll_travel(&mut out).unwrap();
        let (i, mm) = (n[1] as usize * proto::ROW_STRIDE + n[2] as usize, f64::from(n[3]) / 100.0);
        assert_eq!(out, vec![(i, mm)], "{line}");
        s.sample(i, mm, at);
        last.insert(km.code_of(i).unwrap().to_string(), mm);
        slow += usize::from(n[0] == 3 && mm > 0.0);
    }
    assert!(slow >= 15, "the recording has slow presses");
    s.tick(now + 0.6);
    assert!(s.snapshot().is_empty(), "nothing is left pressed");
}

#[test]
fn the_replies_that_are_no_travel_frames_are_told_apart() {
    let frame = |len: u8, sub: u8| {
        let mut r = vec![0u8; 64];
        (r[0], r[1], r[5], r[6]) = (1, 33, len, sub);
        r
    };
    assert!(proto::is_travel_frame(&frame(5, 1)) && proto::is_travel_frame(&frame(3, 1)));
    assert!(!proto::is_travel_frame(&frame(1, 0)), "the answer to arming the stream");
    for sub in [4, 5, 8, 9, 15, 17] {
        assert!(!proto::is_travel_frame(&frame(12, sub)), "{sub}");
    }
    assert!(!proto::is_travel_frame(&frame(5, 1)[..10]));
}

#[test]
fn calibration_status_ignores_a_late_failure_after_done() {
    let km = km();
    let (idx, code) = some_key(&km);
    let mut st = CalibStatus::default();
    assert!(st.apply(&CalibFrame::Progress(vec![idx]), &km));
    assert!(st.codes.contains(&code));
    st.apply(&CalibFrame::Done, &km);
    st.apply(&CalibFrame::Failed(2), &km);
    assert!(st.done && !st.failed);
}

fn chunk(cmd: u8, sub: u8, page: usize, data: &[u8]) -> Vec<u8> {
    let mut r = vec![1, cmd, sub, (page >> 8) as u8, page as u8, data.len() as u8];
    r.extend_from_slice(data);
    r.resize(64, 0);
    r
}

#[test]
fn deadband_write_patches_only_the_given_keys() {
    let table: Vec<u8> = (0..264).map(|i| (i % 7) as u8).collect();
    let t = table.clone();
    let link = MockLink::new(move |req| {
        if req[1] == 38 && req[2] == 0 {
            (0..5).map(|p| chunk(38, 0, p, &t[p * 58..(p * 58 + 58).min(264)])).collect()
        } else {
            vec![]
        }
    });
    let writes = link.writes.clone();
    let d = Win60::new(Box::new(link), LightRange::default());
    let mut patch = BTreeMap::new();
    patch.insert(3usize, (20i64, 30i64));
    d.set_deadband(&patch, 0.2, 0.3).unwrap();
    let mut want = table.clone();
    want[6] = 20;
    want[7] = 30;
    let mut wp: BTreeMap<i64, (i64, i64)> = BTreeMap::new();
    wp.insert(3, (20, 30));
    let expect = proto::build_deadband_table(&wp, 4, 5, 132, Some(&table)).unwrap();
    let w = writes.lock().unwrap();
    let sent: Vec<_> = w.iter().filter(|r| r[1] == 38 && r[2] == 1).cloned().collect();
    assert_eq!(sent, expect);
    assert_eq!(&sent[0][6..8], &[want[0], want[1]]);
}

#[test]
fn a_failed_table_read_aborts_the_write() {
    let link = MockLink::new(|_| vec![]);
    let writes = link.writes.clone();
    let mut d = Win60::new(Box::new(link), LightRange::default());
    d.table_read_timeout = Duration::from_millis(30);
    let mut patch = BTreeMap::new();
    patch.insert(3usize, 5i64);
    assert!(d.set_switch(&patch).is_err());
    assert!(writes.lock().unwrap().iter().all(|r| !(r[1] == 37 && r[2] == 1)));
}

#[test]
fn socd_sends_model_number_minus_one_and_refuses_bad_models_first() {
    let link = MockLink::new(|_| vec![]);
    let writes = link.writes.clone();
    let d = Win60::new(Box::new(link), LightRange::default());
    d.set_socd(&[SocdPair { model: 2, key1_hid: 4, key2_hid: 7 }]).unwrap();
    let expect = proto::build_prcs(&[proto::PrcsPair { model: 1, key1_hid: 4, key2_hid: 7 }]).unwrap();
    let w = writes.lock().unwrap().clone();
    assert_eq!(w[0], proto::build_prcs_power(true));
    assert_eq!(&w[1..], &expect[..]);
    let link = MockLink::new(|_| vec![]);
    let writes = link.writes.clone();
    let d = Win60::new(Box::new(link), LightRange::default());
    assert!(d.set_socd(&[SocdPair { model: 5, key1_hid: 4, key2_hid: 7 }]).is_err());
    assert!(writes.lock().unwrap().is_empty());
}

#[test]
fn remap_without_any_fn_layer_aborts_before_writing() {
    let link = MockLink::new(|_| vec![]);
    let writes = link.writes.clone();
    let mut d = Win60::new(Box::new(link), LightRange::default());
    d.table_read_timeout = Duration::from_millis(20);
    let ctx = aether_device::KeymapCtx::from_keymap(&km());
    assert!(d.write_keymap(&ctx, &[]).is_err());
    assert!(writes.lock().unwrap().iter().all(|r| !(r[1] == 24 && r[2] == 0)));
}

#[test]
fn calibration_frames_are_decoded() {
    let link = MockLink::new(|req| {
        if req[1] == 33 && req[6] == 8 {
            let mut prog = vec![0u8; 64];
            prog[0] = 1;
            prog[1] = 33;
            prog[6] = 8;
            prog[7] = 1;
            prog[8 + 2] = 0b10; // column 2, row 1 -> index 24
            let mut done = prog.clone();
            done[7] = 0;
            vec![prog, done]
        } else {
            vec![]
        }
    });
    let d = Win60::new(Box::new(link), LightRange::default());
    d.set_calibration(true, false).unwrap();
    let mut frames = Vec::new();
    for _ in 0..10 {
        d.poll_calibration(&mut frames).unwrap();
    }
    assert!(frames.contains(&CalibFrame::Progress(vec![24])), "{frames:?}");
    assert!(frames.contains(&CalibFrame::Done));
}
