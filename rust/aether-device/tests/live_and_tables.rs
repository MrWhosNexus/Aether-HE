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
    s.tick(5.3); // > 0.15 s of silence after an upward report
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
    s.tick(1.5);
    assert!(!s.snapshot().contains_key(&code));
    assert_eq!(*seen.lock().unwrap(), vec![(idx, 1.0), (idx, 0.0)]);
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
