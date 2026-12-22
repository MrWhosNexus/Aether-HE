//! Win60 driver against a scripted in-memory board (no hardware).
//! The read-back cases mirror the Python tests in the fix/actuation-readback
//! snapshot (tests/test_actuation_readback.py in the patch).

use aether_device::{Driver, LightRange, MockLink, Win60};
use aether_device::driver::{DriverError, Paint};
use aether_protocol as proto;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn paint_fixture(active: u8) -> Paint {
    Paint {
        active,
        slot0: (0..396).map(|i| (i % 251) as u8).collect(),
        slot1: (0..396).map(|i| (250 - i % 251) as u8).collect(),
    }
}

fn paint_read_board(active: u8, missing_page: bool) -> Win60 {
    let paint = paint_fixture(active);
    let link = MockLink::new(move |request| match request.get(1..3) {
        Some([9, 0x20]) => vec![vec![1, 9, paint.active, 0, 0, 0]],
        Some([9, command @ (0x80 | 0x81)]) => {
            let table = if *command == 0x80 { &paint.slot0 } else { &paint.slot1 };
            table.chunks(54).enumerate()
                .filter(|(page, _)| !missing_page || *command != 0x81 || *page != 2)
                .map(|(page, data)| {
                    let mut reply = vec![1, 9, *command, 0, page as u8, data.len() as u8];
                    reply.extend_from_slice(data);
                    reply
                })
                .collect()
        }
        _ => vec![],
    });
    let mut board = Win60::new(Box::new(link), LightRange::default());
    board.table_read_timeout = Duration::from_millis(50);
    board
}

#[test]
fn read_paint_returns_both_slots_and_the_active_one() {
    for active in [0, 1] {
        let board = paint_read_board(active, false);
        assert!(board.supports("paint_readback"));
        assert_eq!(board.read_paint().unwrap(), paint_fixture(active));
    }
}

#[test]
fn read_paint_with_a_missing_page_is_an_error() {
    assert!(matches!(paint_read_board(1, true).read_paint(), Err(DriverError::Failed(_))));
}

fn assert_paint_writes(reports: &[Vec<u8>], expected: &[&[u8]]) {
    assert_eq!(reports.len(), expected.len() * 8);
    for (slot, (reports, table)) in reports.chunks_exact(8).zip(expected).enumerate() {
        let mut written = Vec::new();
        for (page, report) in reports.iter().enumerate() {
            let length = if page == 7 { 18 } else { 54 };
            assert_eq!(report[..6], [1, 9, slot as u8, 0, page as u8, length as u8]);
            written.extend_from_slice(&report[6..6 + length]);
        }
        assert_eq!(written, *table);
    }
}

#[test]
fn write_paint_writes_slot0_then_slot1_when_slot1_was_active() {
    let link = MockLink::new(|_| vec![]);
    let writes = link.writes.clone();
    let board = Win60::new(Box::new(link), LightRange::default());
    let paint = paint_fixture(1);
    board.write_paint(&paint).unwrap();
    assert_paint_writes(&writes.lock().unwrap(), &[&paint.slot0, &paint.slot1]);
}

#[test]
fn write_paint_leaves_slot1_alone_when_slot0_was_active() {
    let link = MockLink::new(|_| vec![]);
    let writes = link.writes.clone();
    let board = Win60::new(Box::new(link), LightRange::default());
    let paint = paint_fixture(0);
    board.write_paint(&paint).unwrap();
    assert_paint_writes(&writes.lock().unwrap(), &[&paint.slot0]);
}

/// Stored trigger config per index: (mode, travel, i1, i2).
type Cfg = Arc<Mutex<BTreeMap<usize, (u8, u16, u16, u16)>>>;

fn reply_for(cfg: &Cfg, req: &[u8]) -> Vec<Vec<u8>> {
    // request: [1, 33, 0, 0, 0, 24, 5, row, col, ...]
    if req.len() < 9 || req[1] != 33 || req[5] != 24 || req[6] != 5 {
        return vec![];
    }
    let idx = req[7] as usize * 22 + req[8] as usize;
    let Some(&(mode, t, i1, i2)) = cfg.lock().unwrap().get(&idx) else { return vec![] };
    let mut b = vec![0u8; 63];
    b[0] = 33;
    b[4] = 0x0c;
    b[5] = 5;
    b[6] = mode;
    b[7] = (t & 0xFF) as u8;
    b[8] = (t & 0xFF) as u8;
    b[9] = (i1 & 0xFF) as u8;
    b[10] = (i2 & 0xFF) as u8;
    b[11] = (t >> 8) as u8;
    b[12] = (t >> 8) as u8;
    b[13] = (i1 >> 8) as u8;
    b[14] = (i2 >> 8) as u8;
    b[15] = req[7];
    b[16] = req[8];
    let mut r = vec![1u8];
    r.extend(b);
    vec![r]
}

fn board(delay_ms: u64, cfg: &Cfg) -> (Win60, Arc<Mutex<Vec<Vec<u8>>>>) {
    let c = cfg.clone();
    let link = MockLink::new(move |req| reply_for(&c, req)).with_delay(Duration::from_millis(delay_ms));
    let writes = link.writes.clone();
    let mut d = Win60::new(Box::new(link), LightRange::default());
    d.trigger_read_timeout = Duration::from_millis(10);
    (d, writes)
}

fn idxs() -> Vec<usize> {
    vec![22, 23, 24, 25, 26, 27, 28, 29]
}

#[test]
fn replies_later_than_the_per_key_wait_are_still_read() {
    let cfg: Cfg = Default::default();
    for (n, i) in idxs().into_iter().enumerate() {
        cfg.lock().unwrap().insert(i, (0, 100 + n as u16, 1, 1));
    }
    let (d, _) = board(25, &cfg);
    let got = d.read_trigger_config(&idxs(), None);
    let travel: BTreeMap<usize, u16> = got.iter().map(|(i, c)| (*i, c.travel)).collect();
    let want: BTreeMap<usize, u16> =
        idxs().into_iter().enumerate().map(|(n, i)| (i, 100 + n as u16)).collect();
    assert_eq!(travel, want);
}

#[test]
fn early_give_up_does_not_abandon_a_board_that_is_only_slow() {
    let cfg: Cfg = Default::default();
    for i in idxs() {
        cfg.lock().unwrap().insert(i, (0, 170, 1, 1));
    }
    let (d, _) = board(60, &cfg);
    let got = d.read_trigger_config(&idxs(), Some(3));
    assert_eq!(got.keys().copied().collect::<Vec<_>>(), idxs());
}

#[test]
fn fixed_write_on_a_slow_board_keeps_the_stored_rt_pair() {
    let cfg: Cfg = Default::default();
    cfg.lock().unwrap().insert(57, (0, 170, 120, 120));
    let (d, writes) = board(25, &cfg);
    d.set_actuation(&[57], 0, 1.0, None, None).unwrap();
    let w = writes.lock().unwrap();
    let write = w.iter().filter(|w| w[1] == 33 && w[6] == 0).last().expect("a mode-0 write");
    assert_eq!((write[31], write[32]), (120, 120));
    assert_eq!((write[29], write[30]), (100, 100), "travel 1.00 mm = 100 units");
}

#[test]
fn unreadable_keys_fall_back_to_the_factory_pair() {
    let cfg: Cfg = Default::default();
    let (mut d, writes) = board(0, &cfg);
    d.trigger_read_grace = Duration::from_millis(20);
    d.set_actuation(&[57, 58], 0, 1.5, None, None).unwrap();
    let w = writes.lock().unwrap();
    let write = w.iter().filter(|w| w[1] == 33 && w[6] == 0).last().unwrap();
    assert_eq!((write[31], write[32]), (1, 1));
}

#[test]
fn silent_board_reads_as_nothing_not_as_values() {
    let cfg: Cfg = Default::default(); // answers nothing
    let (mut d, _) = board(0, &cfg);
    d.trigger_read_timeout = Duration::from_millis(1);
    d.trigger_read_grace = Duration::from_millis(20);
    assert!(d.read_trigger_config(&idxs(), None).is_empty());
}

#[test]
fn a_reply_for_a_key_not_asked_is_never_booked() {
    // The board answers every query with key 30's config.
    let link = MockLink::new(|req| {
        if req.len() > 8 && req[1] == 33 && req[6] == 5 {
            let mut fake = req.to_vec();
            fake[7] = 1;
            fake[8] = 8; // index 30
            let cfg: Cfg = Default::default();
            cfg.lock().unwrap().insert(30, (0, 200, 1, 1));
            reply_for(&cfg, &fake)
        } else {
            vec![]
        }
    });
    let mut d = Win60::new(Box::new(link), LightRange::default());
    d.trigger_read_timeout = Duration::from_millis(5);
    d.trigger_read_grace = Duration::from_millis(20);
    assert!(d.read_trigger_config(&[22, 23], None).is_empty());
}

#[test]
fn rt_modes_send_the_given_intervals() {
    let cfg: Cfg = Default::default();
    let (d, writes) = board(0, &cfg);
    d.set_actuation(&[22], 12, 0.4, Some(0.15), Some(0.3)).unwrap();
    let w = writes.lock().unwrap();
    assert_eq!(w.len(), 1, "no read-back sweep for RT modes");
    assert_eq!(w[0], proto::build_trigger(12, &[22], 0.4, 0.15, 0.3).unwrap());
}

#[test]
fn lighting_is_clamped_to_the_board_range() {
    let link = MockLink::new(|_| vec![]);
    let writes = link.writes.clone();
    let d = Win60::new(Box::new(link), LightRange::default());
    d.set_lighting(&proto::Light { mode: 2, brightness: 9, speed: -3, fg: [1, 2, 3], ..Default::default() })
        .unwrap();
    let w = writes.lock().unwrap();
    assert_eq!((w[0][7], w[0][8]), (4, 0));
}

#[test]
fn stream_frame_resends_only_changed_pages() {
    let link = MockLink::new(|_| vec![]);
    let writes = link.writes.clone();
    let d = Win60::new(Box::new(link), LightRange::default());
    let mut colors = BTreeMap::new();
    colors.insert(0i64, [255i64, 0, 0]);
    d.stream_frame(&colors, false).unwrap();
    assert_eq!(writes.lock().unwrap().len(), 8);
    colors.insert(1, [0, 255, 0]); // page 0 only
    d.stream_frame(&colors, false).unwrap();
    assert_eq!(writes.lock().unwrap().len(), 9);
}

#[test]
fn per_key_paint_and_engine_frames_do_not_deadlock() {
    // set_per_key_rgb (UI thread) and stream_frame (engine thread) take the
    // same two locks; in opposite orders they deadlocked.
    let link = MockLink::new(|_| vec![]);
    let d = Arc::new(Win60::new(Box::new(link), LightRange::default()));
    let (tx, rx) = std::sync::mpsc::channel();
    for t in 0..2 {
        let d = d.clone();
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut colors = BTreeMap::new();
            for i in 0..100i64 {
                colors.insert(i % 61, [i % 256, 0, 0]);
                if t == 0 {
                    d.set_per_key_rgb(&colors, 80, 3).unwrap();
                } else {
                    d.stream_frame(&colors, false).unwrap();
                }
            }
            tx.send(()).unwrap();
        });
    }
    for _ in 0..2 {
        rx.recv_timeout(Duration::from_secs(20)).expect("deadlock between paint and stream");
    }
}

#[test]
fn raw_reports_refuse_the_never_send_frames() {
    let link = MockLink::new(|_| vec![]);
    let d = Win60::new(Box::new(link), LightRange::default());
    assert!(d.send_raw(&proto::build_reset_trigger()).is_err());
    assert!(d.send_raw(&proto::build_reset_keyboard()).is_err());
    assert!(d.send_raw(&proto::build_heartbeat()).is_ok());
    assert!(d.send_raw(&[1, 2, 3]).is_err());
}

// ---- a short page must never become zeros in a read-modify-write ----

/// A dead-band board (cmd 38): answers the read with 58-byte pages; `short = (page, bytes)` serves
/// that page with only `bytes` bytes (its length byte matches what it carries). Returns the board
/// and the number of cmd-38 sub-1 WRITE reports seen.
fn deadband_board(short: Option<(usize, usize)>) -> (Win60, Arc<Mutex<Vec<Vec<u8>>>>) {
    let table: Vec<u8> = (0..proto::DEADBAND_TABLE_BYTES).map(|i| (i % 200 + 1) as u8).collect();
    let link = MockLink::new(move |req| {
        if req.get(1..3) != Some(&[38, 0]) {
            return vec![];
        }
        table
            .chunks(58)
            .enumerate()
            .map(|(page, data)| {
                let data = match short {
                    Some((p, n)) if p == page => &data[..n],
                    _ => data,
                };
                let mut r = vec![1, 38, 0, 0, page as u8, data.len() as u8];
                r.extend_from_slice(data);
                r
            })
            .collect()
    });
    let writes = link.writes.clone();
    let mut d = Win60::new(Box::new(link), LightRange::default());
    d.table_read_timeout = Duration::from_millis(50);
    (d, writes)
}

fn table_writes(w: &Arc<Mutex<Vec<Vec<u8>>>>) -> usize {
    w.lock().unwrap().iter().filter(|r| r.get(1..3) == Some(&[38, 1])).count()
}

#[test]
fn a_short_dead_band_page_aborts_before_any_write() {
    for (page, bytes) in [(2usize, 20usize), (4, 5)] {
        // page 4 is the legitimately short last page (32 bytes), cut shorter still
        let (d, w) = deadband_board(Some((page, bytes)));
        let r = d.set_deadband(&BTreeMap::from([(3usize, (10i64, 20i64))]), 0.0, 0.0);
        assert!(matches!(r, Err(DriverError::Failed(_))), "page {page}: {r:?}");
        assert_eq!(table_writes(&w), 0, "page {page}: never write a partly-zero table");
    }
}

#[test]
fn a_complete_dead_band_read_still_writes_the_patched_table() {
    let (d, w) = deadband_board(None);
    d.set_deadband(&BTreeMap::from([(3usize, (10i64, 20i64))]), 0.0, 0.0).unwrap();
    assert_eq!(table_writes(&w), 5, "264 bytes in five 58-byte pages");
}
