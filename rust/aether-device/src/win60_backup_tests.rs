//! Capture and restore of the original-state backup, driven through the `Driver` trait over the stateful
//! [`FakeBoard`]. No hardware, no real timing: replies are queued synchronously and the pauses are zero except in
//! the one test that measures them.

use super::*;
use crate::fake_board::FakeBoard;
use crate::win60::LightRange;
use std::time::Instant;

const KEYS: [usize; 4] = [22, 23, 24, 57];

const LAYOUT: &str = r#"{"keys":[
    {"index":22,"name":"Q","code":"KeyQ","hidCode":"14","x":0,"y":0},
    {"index":23,"name":"W","code":"KeyW","hidCode":"1A","x":10,"y":0},
    {"index":24,"name":"E","code":"KeyE","hidCode":"08","x":20,"y":0},
    {"index":57,"name":"Space","code":"Space","hidCode":"2C","x":30,"y":0}]}"#;

/// Every table name a capture holds.
fn table_names() -> Vec<String> {
    let mut v: Vec<String> = vec!["keymap.base".into(), "keymap.fn".into()];
    v.extend((0..10).map(|s| format!("macro.{s}")));
    v.extend(["trigger", "deadband", "switch", "paint.active", "paint.slot0", "paint.slot1"].map(String::from));
    v
}

struct Rig {
    board: FakeBoard,
    d: Win60,
    km: KeyMap,
    ctx: KeymapCtx,
}

fn rig_with_pause(pause: Duration) -> Rig {
    let board = FakeBoard::new(&KEYS);
    let mut d = Win60::new(Box::new(board.link()), LightRange::default());
    d.table_read_timeout = Duration::from_millis(60);
    d.trigger_read_timeout = Duration::from_millis(3);
    d.trigger_read_grace = Duration::from_millis(5);
    d.restore_pause = pause;
    let km = KeyMap::from_json(LAYOUT).unwrap();
    let ctx = KeymapCtx::from_keymap(&km);
    Rig { board, d, km, ctx }
}

fn rig() -> Rig {
    rig_with_pause(Duration::ZERO)
}

impl Rig {
    fn capture(&self) -> DeviceState {
        self.d.capture_state(&self.km).expect("capture")
    }

    fn restore(&self, target: &DeviceState) -> Result<RestoreReport, RestoreError> {
        self.d.restore_state(&self.km, &self.ctx, target, &mut |_| Ok(()))
    }

    fn restore_ok(&self, target: &DeviceState) -> RestoreReport {
        self.restore(target).expect("restore")
    }

    /// The base layer the board holds after a restore of `t` (zero entries are composed with the defaults).
    fn composed(&self, t: &[u8]) -> Vec<u8> {
        proto::compose_base_keymap(t, &self.ctx.default_hids, &self.ctx.layer_indices, &BTreeMap::new())
    }

    /// Every table of the board equals the target (the base layer through the composition).
    fn assert_board_equals(&self, target: &DeviceState) {
        for name in table_names() {
            let want = target.table(&name).unwrap();
            let want = if name == "keymap.base" { self.composed(want) } else { want.to_vec() };
            assert_eq!(self.board.table(&name), want, "table {name}");
        }
    }
}

fn events() -> Vec<proto::MacroEvent> {
    vec![
        proto::MacroEvent { delay: 0, hid: 0x1B, down: true },
        proto::MacroEvent { delay: 20, hid: 0x1B, down: false },
    ]
}

fn other_events() -> Vec<proto::MacroEvent> {
    vec![
        proto::MacroEvent { delay: 0, hid: 0x2D, down: true },
        proto::MacroEvent { delay: 7, hid: 0x2D, down: false },
    ]
}

fn macro_image(slot: usize, ev: &[proto::MacroEvent]) -> Vec<u8> {
    proto::build_macro_table(slot as i64, ev, 2, 1).unwrap()
}

fn put_macro(board: &FakeBoard, slot: usize, ev: &[proto::MacroEvent]) {
    board.set_table(&format!("macro.{slot}"), macro_image(slot, ev));
}

/// Change one byte of a table directly (no write log, no stale snapshot).
fn bump(board: &FakeBoard, name: &str, at: usize) {
    let mut t = board.table(name);
    t[at] = t[at].wrapping_add(7);
    board.set_table(name, t);
}

/// Change every table except the macros.
fn scramble(board: &FakeBoard) {
    let mut base = board.table("keymap.base");
    base[1] = base[1].wrapping_add(7);
    base[23 * 4..23 * 4 + 4].copy_from_slice(&proto::macro_keymap_entry(1, 0x1A));
    board.set_table("keymap.base", base);
    bump(board, "keymap.fn", 1);
    bump(board, "keymap.fn", 22 * 4 + 1);
    board.set_trigger(22, (12, 40, 15, 30));
    board.set_trigger(23, (13, 50, 10, 20));
    board.set_trigger(24, (12, 40, 15, 30));
    bump(board, "deadband", 10);
    bump(board, "deadband", 100);
    bump(board, "switch", 7);
    bump(board, "paint.slot0", 0);
    bump(board, "paint.slot0", 100);
    bump(board, "paint.slot1", 5);
    board.set_table("paint.active", vec![1]);
}

fn names(v: &[String]) -> Vec<&str> {
    let mut n: Vec<&str> = v.iter().map(String::as_str).collect();
    n.sort_unstable();
    n
}

fn failed_names(rep: &RestoreReport) -> Vec<&str> {
    rep.failed.iter().map(|f| f.table.as_str()).collect()
}

fn longest_hex_run(s: &str) -> usize {
    let (mut best, mut cur) = (0, 0);
    for c in s.chars() {
        if c.is_ascii_hexdigit() {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

fn kinds(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

// ---------------------------------------------------------------- capture

#[test]
fn capture_reads_every_table_the_restore_needs_and_writes_nothing() {
    let r = rig();
    // A key the keymap does not list must not end up in the trigger table.
    r.board.set_trigger(30, (12, 40, 15, 30));
    put_macro(&r.board, 3, &events());
    let st = r.capture();
    let mut got: Vec<String> = st.tables.keys().cloned().collect();
    got.sort();
    let mut want = table_names();
    want.sort();
    assert_eq!(got, want);
    for name in table_names().iter().filter(|n| *n != "trigger") {
        assert_eq!(st.table(name).unwrap(), r.board.table(name), "table {name}");
    }
    let trigger = st.table("trigger").unwrap();
    assert_eq!(trigger.len(), 8 * KEYS.len(), "8 bytes per key of the keymap, no more");
    let board_trigger = r.board.table("trigger");
    let keys: Vec<u8> = trigger.chunks(8).map(|c| c[0]).collect();
    assert_eq!(keys, [22, 23, 24, 57]);
    for rec in trigger.chunks(8) {
        assert!(board_trigger.chunks(8).any(|b| b == rec), "record of key {}", rec[0]);
    }
    assert_eq!(st.driver, "Aula WIN60 HE");
    assert_eq!(st.version, crate::backup::STATE_VERSION);
    assert_eq!(st.firmware.as_deref(), Some("AULA-WIN60HE-FAKE"));
    assert_eq!(st.build.as_deref(), Some("2026-01-01"));
    assert_eq!(st.not_readable.len(), 3);
    assert_eq!(st.not_readable, NOT_READABLE.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert!(r.board.write_log().is_empty(), "a capture never writes");
}

#[test]
fn capture_is_deterministic() {
    let r = rig();
    put_macro(&r.board, 1, &events());
    let (a, b) = (r.capture(), r.capture());
    assert_eq!(a, b);
    assert_eq!(a.hash(), b.hash());
    assert_eq!(a.hash().len(), 64);
    r.board.set_trigger(23, (12, 40, 15, 30));
    assert_ne!(r.capture().hash(), a.hash(), "a changed table changes the hash");
}

#[test]
fn capture_fails_on_a_dropped_keymap_page_and_does_not_retry() {
    // A dropped page that never comes back: incomplete, every time.
    let r = rig();
    r.board.drop_read_page("keymap.base", 3, usize::MAX);
    for _ in 0..2 {
        match r.d.capture_state(&r.km) {
            Err(CaptureError::Incomplete { what }) => assert_eq!(what, "the base key layer"),
            other => panic!("expected Incomplete, got {other:?}"),
        }
    }
    assert!(r.board.write_log().is_empty());

    // A drop that happens once is not retried inside the capture: the first call fails, the next succeeds.
    let r = rig();
    r.board.drop_read_page("keymap.base", 3, 1);
    assert!(matches!(r.d.capture_state(&r.km), Err(CaptureError::Incomplete { .. })));
    assert_eq!(r.board.read_count("keymap.base"), 1, "the base layer was read once, not retried");
    let st = r.d.capture_state(&r.km).expect("the second call succeeds");
    assert_eq!(r.board.read_count("keymap.base"), 2);
    assert_eq!(st.table("keymap.base").unwrap(), r.board.table("keymap.base"));
}

#[test]
fn capture_names_other_dropped_tables_in_plain_words() {
    let cases: [(&str, usize, &str); 4] = [
        ("keymap.fn", 2, "the Fn key layer"),
        ("deadband", 1, "the dead-band table"),
        ("switch", 0, "the switch table"),
        ("paint.slot0", 4, "the per-key colour tables"),
    ];
    for (table, page, what) in cases {
        let r = rig();
        r.board.drop_read_page(table, page, usize::MAX);
        match r.d.capture_state(&r.km) {
            Err(CaptureError::Incomplete { what: w }) => assert_eq!(w, what, "table {table}"),
            other => panic!("table {table}: expected Incomplete, got {other:?}"),
        }
    }
    let r = rig();
    r.board.drop_read_page("paint.active", 0, usize::MAX);
    assert!(matches!(r.d.capture_state(&r.km), Err(CaptureError::Incomplete { .. })));
}

#[test]
fn capture_reports_a_short_macro_page_naming_the_slot() {
    let r = rig();
    r.board.short_reply("macro.4", 2, 1);
    match r.d.capture_state(&r.km) {
        Err(CaptureError::Incomplete { what }) => {
            assert_eq!(what, "macro slot 4");
            assert!(CaptureError::Incomplete { what }.to_string().contains("macro slot 4"));
        }
        other => panic!("expected Incomplete, got {other:?}"),
    }
    assert!(r.board.write_log().is_empty());
    // The cut was a single use: the next capture is whole.
    assert!(r.d.capture_state(&r.km).is_ok());
}

#[test]
fn capture_names_a_key_that_never_answers_after_three_sweeps() {
    let r = rig();
    r.board.silence_key(23, usize::MAX);
    match r.d.capture_state(&r.km) {
        Err(CaptureError::Incomplete { what }) => {
            assert_eq!(what, "the trigger settings of 1 key(s), first key index 23");
        }
        other => panic!("expected Incomplete, got {other:?}"),
    }
    // First sweep asks the 4 keys, the other two sweeps only the silent one.
    assert_eq!(r.board.read_count("trigger"), KEYS.len() + (TRIGGER_CAPTURE_SWEEPS - 1));
    assert!(r.board.write_log().is_empty());

    let r = rig();
    r.board.silence_key(57, usize::MAX);
    r.board.silence_key(22, usize::MAX);
    match r.d.capture_state(&r.km) {
        Err(CaptureError::Incomplete { what }) => {
            assert_eq!(what, "the trigger settings of 2 key(s), first key index 22");
        }
        other => panic!("expected Incomplete, got {other:?}"),
    }
}

#[test]
fn capture_recovers_a_key_silent_only_in_early_sweeps() {
    // The fault counts read requests of that key: `times` silent asks, then it answers.
    for (times, asks) in [(1usize, 5usize), (2, 6)] {
        let r = rig();
        r.board.silence_key(24, times);
        let st = r.d.capture_state(&r.km).expect("a later sweep captures the key");
        assert_eq!(st.table("trigger").unwrap(), r.board.table("trigger"), "silent {times} time(s)");
        assert_eq!(r.board.read_count("trigger"), asks, "silent {times} time(s)");
    }
    let r = rig();
    r.board.silence_key(24, TRIGGER_CAPTURE_SWEEPS);
    assert!(
        matches!(r.d.capture_state(&r.km), Err(CaptureError::Incomplete { .. })),
        "silent in every sweep: incomplete"
    );
}

#[test]
fn capture_ignores_stale_reads_when_nothing_was_written() {
    let r = rig();
    put_macro(&r.board, 6, &events());
    let plain = r.capture();
    for name in table_names() {
        r.board.stale_reads(&name, usize::MAX);
    }
    assert_eq!(r.capture(), plain, "no write happened, so there is no earlier state to be stale about");
}

// ---------------------------------------------------------------- restore: round trip and no-ops

#[test]
fn restore_round_trip_puts_every_table_back() {
    let r = rig();
    put_macro(&r.board, 1, &events());
    put_macro(&r.board, 2, &events());
    let target = r.capture();

    // Change everything: macro content (changed and removed), keymap (with a macro binding written through the
    // driver), Fn layer, triggers, dead band, switch, paint slots and the active slot.
    r.d.write_macro(1, &other_events(), 0, 3).unwrap();
    r.d.write_macro(2, &[], 0, 0).unwrap();
    scramble(&r.board);
    r.d.bind_macro(24, 2, None, None, &r.ctx).unwrap();
    assert_ne!(r.capture().hash(), target.hash());
    r.board.clear_log();

    let rep = r.restore_ok(&target);
    assert!(rep.complete(), "{rep:?}");
    assert_eq!(
        names(&rep.restored),
        ["deadband", "keymap.base", "keymap.fn", "macro.1", "macro.2", "paint", "switch", "trigger"]
    );
    assert_eq!(
        names(&rep.unchanged),
        ["macro.0", "macro.3", "macro.4", "macro.5", "macro.6", "macro.7", "macro.8", "macro.9"]
    );
    assert!(rep.notes.is_empty(), "{:?}", rep.notes);
    assert_eq!(rep.not_restorable, target.not_readable);
    r.assert_board_equals(&target);
    assert_eq!(r.board.trigger(22), Some((0, 170, 1, 1)));

    // The board now matches the backup (the base layer only differs by the composed zero entries).
    let after = r.capture();
    let diff = target.differing(&after);
    assert!(diff.iter().all(|n| n == "keymap.base"), "{diff:?}");
    // And restoring again is a no-op.
    r.board.clear_log();
    let again = r.restore_ok(&target);
    assert!(again.restored.is_empty() && again.complete());
    assert!(r.board.write_log().is_empty());
}

#[test]
fn restore_of_an_unchanged_board_writes_nothing() {
    let r = rig();
    put_macro(&r.board, 5, &events());
    let target = r.capture();
    r.board.clear_log();
    let mut seen: Vec<DeviceState> = Vec::new();
    let rep = r
        .d
        .restore_state(&r.km, &r.ctx, &target, &mut |s| {
            seen.push(s.clone());
            Ok(())
        })
        .unwrap();
    assert!(r.board.write_log().is_empty(), "{:?}", r.board.write_log());
    assert!(rep.restored.is_empty());
    assert!(rep.complete() && !rep.wrote());
    assert!(rep.notes.is_empty());
    assert_eq!(rep.unchanged.len(), 10 + 6, "ten macro slots, keymap.base, keymap.fn, trigger, deadband, switch, paint");
    for n in ["keymap.base", "keymap.fn", "trigger", "deadband", "switch", "paint", "macro.0", "macro.5", "macro.9"] {
        assert!(rep.unchanged.iter().any(|u| u == n), "{n} unchanged");
    }
    assert_eq!(seen.len(), 1, "the safety callback runs once even when nothing differs");
    assert_eq!(seen[0], target, "and gets the present state");
}

#[test]
fn restore_notes_a_firmware_difference() {
    let r = rig();
    let mut target = r.capture();
    target.firmware = Some("SOME-OTHER-FIRMWARE".into());
    let rep = r.restore_ok(&target);
    assert_eq!(rep.notes.len(), 1);
    assert!(rep.notes[0].contains("firmware"));
    assert!(!rep.notes[0].contains("SOME-OTHER-FIRMWARE"), "the note does not repeat the strings");
    assert!(rep.complete());

    let mut unknown = r.capture();
    unknown.firmware = None;
    assert!(r.restore_ok(&unknown).notes.is_empty(), "a backup without a firmware string has nothing to compare");
}

// ---------------------------------------------------------------- restore: safety copy and refusal

#[test]
fn restore_hands_the_safety_copy_over_before_the_first_write() {
    let r = rig();
    put_macro(&r.board, 1, &events());
    let target = r.capture();
    r.d.write_macro(1, &other_events(), 0, 3).unwrap();
    scramble(&r.board);
    let before = r.capture();
    r.board.clear_log();

    let board = r.board.clone();
    let mut seen: Vec<(DeviceState, usize)> = Vec::new();
    let rep = r
        .d
        .restore_state(&r.km, &r.ctx, &target, &mut |s| {
            seen.push((s.clone(), board.write_log().len()));
            Ok(())
        })
        .unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, before, "the safety copy is the state just before the restore");
    assert_eq!(seen[0].0.hash(), before.hash());
    assert_eq!(seen[0].1, 0, "nothing had been written when the copy was handed over");
    assert!(rep.complete() && rep.wrote());
    assert!(!r.board.write_log().is_empty());
}

#[test]
fn restore_aborts_when_the_safety_copy_cannot_be_saved() {
    let r = rig();
    let target = r.capture();
    scramble(&r.board);
    put_macro(&r.board, 4, &events());
    let before = r.capture();
    r.board.clear_log();
    let res = r.d.restore_state(&r.km, &r.ctx, &target, &mut |_| Err("disk full".to_string()));
    match res {
        Err(RestoreError::NotPersisted(m)) => assert_eq!(m, "disk full"),
        other => panic!("expected NotPersisted, got {other:?}"),
    }
    assert!(r.board.write_log().is_empty(), "no write at all");
    assert_eq!(r.capture(), before, "the board is untouched");
}

#[test]
fn restore_aborts_when_the_safety_capture_is_incomplete() {
    type Fault = fn(&FakeBoard);
    let faults: [(&str, Fault); 5] = [
        ("dropped Fn layer page", |b| b.drop_read_page("keymap.fn", 4, usize::MAX)),
        ("short macro page", |b| b.short_reply("macro.9", 1, usize::MAX)),
        ("silent key", |b| b.silence_key(22, usize::MAX)),
        ("dropped colour page", |b| b.drop_read_page("paint.slot1", 3, usize::MAX)),
        ("dropped dead-band page", |b| b.drop_read_page("deadband", 2, usize::MAX)),
    ];
    for (label, fault) in faults {
        let r = rig();
        let target = r.capture();
        scramble(&r.board);
        fault(&r.board);
        r.board.clear_log();
        let mut called = false;
        let res = r.d.restore_state(&r.km, &r.ctx, &target, &mut |_| {
            called = true;
            Ok(())
        });
        assert!(matches!(res, Err(RestoreError::Capture(CaptureError::Incomplete { .. }))), "{label}: {res:?}");
        assert!(!called, "{label}: no safety copy, no callback");
        assert!(r.board.write_log().is_empty(), "{label}: nothing written");
        let msg = res.unwrap_err().to_string();
        assert!(msg.contains("nothing was written"), "{label}: {msg}");
    }
}

/// Run a restore of a (damaged) target and assert it is refused as invalid, with no callback and no write.
fn assert_invalid(r: &Rig, target: &DeviceState, label: &str) -> String {
    r.board.clear_log();
    let mut called = false;
    let res = r.d.restore_state(&r.km, &r.ctx, target, &mut |_| {
        called = true;
        Ok(())
    });
    let msg = match res {
        Err(RestoreError::Invalid(m)) => m,
        other => panic!("{label}: expected Invalid, got {other:?}"),
    };
    assert!(!called, "{label}: the safety callback is not reached");
    assert!(r.board.write_log().is_empty(), "{label}: nothing written");
    msg
}

#[test]
fn restore_rejects_a_backup_from_another_board_or_version() {
    let r = rig();
    let good = r.capture();
    scramble(&r.board); // a restore that went ahead would have plenty to write
    let mut other = good.clone();
    other.driver = "Aula MINI 60 HE".into();
    let msg = assert_invalid(&r, &other, "other driver");
    assert!(msg.contains("Aula MINI 60 HE") && msg.contains("Aula WIN60 HE"), "{msg}");
    let mut future = good.clone();
    future.version = crate::backup::STATE_VERSION + 1;
    assert_invalid(&r, &future, "other version");
    let mut bad_slot = good;
    bad_slot.put("paint.active", vec![2]);
    assert_invalid(&r, &bad_slot, "active slot 2");
}

#[test]
fn restore_rejects_a_backup_with_a_missing_table() {
    let r = rig();
    let good = r.capture();
    scramble(&r.board);
    for name in table_names() {
        let mut t = good.clone();
        t.tables.remove(&name);
        let msg = assert_invalid(&r, &t, &format!("missing {name}"));
        if name != "trigger" {
            assert!(msg.contains(&name) && msg.contains("missing"), "{msg}");
        }
    }
}

#[test]
fn restore_rejects_a_backup_with_a_wrong_size_table() {
    let r = rig();
    let good = r.capture();
    scramble(&r.board);
    for name in table_names().iter().filter(|n| *n != "trigger") {
        let len = good.table(name).unwrap().len();
        for new_len in [len - 1, len + 1, 0] {
            let mut t = good.clone();
            let mut bytes = good.table(name).unwrap().to_vec();
            bytes.resize(new_len, 0);
            t.put(name.as_str(), bytes);
            let msg = assert_invalid(&r, &t, &format!("{name} with {new_len} bytes"));
            assert!(msg.contains(name.as_str()), "{msg}");
        }
    }
}

#[test]
fn restore_rejects_a_damaged_trigger_table() {
    let r = rig();
    let good = r.capture();
    scramble(&r.board);
    let t0 = good.table("trigger").unwrap().to_vec();
    let mut cases: Vec<(&str, Vec<u8>)> = Vec::new();
    cases.push(("empty", vec![]));
    cases.push(("odd length", [t0.clone(), vec![1]].concat()));
    cases.push(("duplicate key", [t0.clone(), t0[..8].to_vec()].concat()));
    let mut high = t0.clone();
    high[0] = 200;
    cases.push(("key index outside the board", high));
    for (label, bytes) in cases {
        let mut t = good.clone();
        t.put("trigger", bytes);
        let msg = assert_invalid(&r, &t, label);
        assert!(msg.contains("trigger"), "{label}: {msg}");
    }
}

// ---------------------------------------------------------------- restore: macros

#[test]
fn restore_writes_a_never_written_macro_slot_as_unused() {
    let r = rig();
    let target = r.capture();
    assert_eq!(target.table("macro.2").unwrap(), vec![0xFF; 256], "a never-written slot reads all 0xFF");
    r.d.write_macro(2, &events(), 1, 4).unwrap();
    assert_ne!(r.board.table("macro.2"), vec![0xFF; 256]);
    r.board.clear_log();

    let rep = r.restore_ok(&target);
    assert!(rep.complete(), "{rep:?}");
    assert_eq!(rep.restored, ["macro.2"]);
    assert_eq!(r.board.table("macro.2"), vec![0u8; 256], "the unused image");
    assert_eq!(rep.notes.len(), 1);
    assert!(rep.notes[0].contains("macro slot 2"), "{:?}", rep.notes);
    assert!(rep.unchanged.iter().all(|n| n != "macro.2"));
    assert!(r.board.write_log().iter().all(|e| e.kind == "macro.2"), "only that slot was written");

    // Zeros and 0xFF are the same "no macro": a second restore has nothing to do.
    r.board.clear_log();
    let again = r.restore_ok(&target);
    assert!(again.restored.is_empty() && again.complete());
    assert!(again.unchanged.iter().any(|n| n == "macro.2"));
    assert!(again.notes.is_empty());
    assert!(r.board.write_log().is_empty());
}

#[test]
fn restore_of_an_unused_zero_image_writes_it_back_without_a_note() {
    let r = rig();
    r.board.set_table("macro.7", vec![0u8; 256]);
    let target = r.capture();
    put_macro(&r.board, 7, &events());
    let rep = r.restore_ok(&target);
    assert_eq!(rep.restored, ["macro.7"]);
    assert!(rep.notes.is_empty(), "{:?}", rep.notes);
    assert_eq!(r.board.table("macro.7"), vec![0u8; 256]);
    // A zero slot on the board against a never-written backup is unchanged.
    let mut never = target.clone();
    never.put("macro.7", vec![0xFF; 256]);
    r.board.clear_log();
    let rep = r.restore_ok(&never);
    assert!(rep.restored.is_empty() && r.board.write_log().is_empty());
}

// ---------------------------------------------------------------- restore: order

#[test]
fn restore_writes_the_groups_in_the_documented_order() {
    let r = rig();
    for slot in [0, 4, 9] {
        put_macro(&r.board, slot, &events());
    }
    let target = r.capture();
    for slot in [0, 4, 9] {
        put_macro(&r.board, slot, &other_events());
    }
    scramble(&r.board);
    r.board.clear_log();
    let rep = r.restore_ok(&target);
    assert!(rep.complete(), "{rep:?}");
    assert_eq!(
        r.board.write_kinds(),
        kinds(&[
            "macro.0", "macro.4", "macro.9", "keymap.base", "keymap.fn", "trigger", "deadband", "switch",
            "paint.slot1", "paint.slot0",
        ]),
        "macros, base layer, Fn layer, triggers, dead band, switch, then the non-active paint slot and the wanted active one last"
    );
    r.assert_board_equals(&target);
}

#[test]
fn restore_paints_the_wanted_active_slot_last() {
    // (target active, what differs on the board, expected paint writes)
    #[derive(Clone, Copy)]
    enum Diff {
        Slot0,
        Slot1,
        Active,
        Both,
    }
    let cases: [(u8, Diff, &[&str]); 7] = [
        (0, Diff::Slot1, &["paint.slot1", "paint.slot0"]),
        (1, Diff::Slot0, &["paint.slot0", "paint.slot1"]),
        (0, Diff::Active, &["paint.slot0"]),
        (1, Diff::Active, &["paint.slot1"]),
        (0, Diff::Slot0, &["paint.slot0"]),
        (1, Diff::Slot1, &["paint.slot1"]),
        (0, Diff::Both, &["paint.slot1", "paint.slot0"]),
    ];
    for (i, (active, diff, want_kinds)) in cases.into_iter().enumerate() {
        let r = rig();
        r.board.set_table("paint.active", vec![active]);
        let target = r.capture();
        match diff {
            Diff::Slot0 => bump(&r.board, "paint.slot0", 30),
            Diff::Slot1 => bump(&r.board, "paint.slot1", 30),
            Diff::Active => r.board.set_table("paint.active", vec![1 - active]),
            Diff::Both => {
                bump(&r.board, "paint.slot0", 30);
                bump(&r.board, "paint.slot1", 30);
            }
        }
        r.board.clear_log();
        let rep = r.restore_ok(&target);
        let label = format!("case {i}: active {active}");
        assert!(rep.complete(), "{label}: {rep:?}");
        assert_eq!(rep.restored, ["paint"], "{label}");
        assert_eq!(r.board.write_kinds(), kinds(want_kinds), "{label}");
        assert_eq!(r.board.table("paint.active"), vec![active], "{label}");
        assert_eq!(r.board.table("paint.slot0"), target.table("paint.slot0").unwrap(), "{label}");
        assert_eq!(r.board.table("paint.slot1"), target.table("paint.slot1").unwrap(), "{label}");
        let again = r.restore_ok(&target);
        assert!(again.unchanged.iter().any(|n| n == "paint"), "{label}");
    }
}

// ---------------------------------------------------------------- restore: faults

/// A board whose base layer, Fn layer, one trigger and the dead band differ from the backup (no macros, so the
/// restore's first write is the first page of the base layer).
fn keymap_scenario() -> (Rig, DeviceState) {
    let r = rig();
    let target = r.capture();
    let mut base = r.board.table("keymap.base");
    base[1] = base[1].wrapping_add(7);
    base[400] = 0x33;
    base[527] = 0x44;
    r.board.set_table("keymap.base", base);
    bump(&r.board, "keymap.fn", 1);
    r.board.set_trigger(22, (12, 40, 15, 30));
    bump(&r.board, "deadband", 10);
    r.board.clear_log();
    (r, target)
}

#[test]
fn restore_keeps_going_after_a_write_fails_in_the_middle_of_the_base_layer() {
    let (r, target) = keymap_scenario();
    r.board.fail_write_after(3);
    let rep = r.restore_ok(&target);
    assert!(!rep.complete());
    assert_eq!(failed_names(&rep), ["keymap.base"], "{rep:?}");
    assert!(rep.failed[0].reason.starts_with("write failed"), "{}", rep.failed[0].reason);
    assert_eq!(names(&rep.restored), ["deadband", "keymap.fn", "trigger"], "the other tables still went back");
    assert!(rep.wrote());
    assert!(!rep.restored.iter().any(|n| n == "keymap.base"));
    let log = r.board.write_log();
    assert_eq!(
        log.iter().take(4).map(|e| (e.kind.as_str(), e.page, e.applied)).collect::<Vec<_>>(),
        [("keymap.base", Some(0), true), ("keymap.base", Some(1), true), ("keymap.base", Some(2), true),
         ("keymap.base", Some(3), false)]
    );
    assert!(log.iter().any(|e| e.kind == "keymap.fn" && e.applied), "keymap.fn still attempted after the base layer");
    assert!(!log.iter().skip(4).any(|e| e.kind == "keymap.base"), "the failed layer is not retried");
    assert_ne!(r.board.table("keymap.base"), r.composed(target.table("keymap.base").unwrap()));

    // A second restore without faults finishes the job.
    let again = r.restore_ok(&target);
    assert!(again.complete(), "{again:?}");
    assert!(again.restored.iter().any(|n| n == "keymap.base"));
    r.assert_board_equals(&target);
}

#[test]
fn restore_writes_the_fn_layer_even_when_the_base_layer_fails_at_once() {
    let (r, target) = keymap_scenario();
    r.board.fail_write_on("keymap.base", 1);
    let rep = r.restore_ok(&target);
    assert_eq!(failed_names(&rep), ["keymap.base"], "{rep:?}");
    assert!(rep.restored.iter().any(|n| n == "keymap.fn"), "{rep:?}");
    assert!(rep.restored.iter().any(|n| n == "trigger") && rep.restored.iter().any(|n| n == "deadband"));
    let log = r.board.write_log();
    let first_fn = log.iter().position(|e| e.kind == "keymap.fn").expect("the Fn layer was written");
    let last_base = log.iter().rposition(|e| e.kind == "keymap.base").unwrap();
    assert!(last_base < first_fn, "base layer first, Fn layer after it");
    assert_eq!(log.iter().filter(|e| e.kind == "keymap.base").count(), 1, "the base layer stopped at its first page");
    assert_eq!(r.board.table("keymap.fn"), target.table("keymap.fn").unwrap());

    let again = r.restore_ok(&target);
    assert!(again.complete());
    r.assert_board_equals(&target);
}

#[test]
fn restore_retries_the_fn_layer_once() {
    let (r, target) = keymap_scenario();
    r.board.fail_write_on("keymap.fn", 1);
    let rep = r.restore_ok(&target);
    assert!(rep.complete(), "{rep:?}");
    let fn_events: Vec<_> = r.board.write_log().into_iter().filter(|e| e.kind == "keymap.fn").collect();
    assert_eq!(fn_events.len(), 1 + 10, "one failed first page, then the whole layer again");
    assert!(!fn_events[0].applied && fn_events[1..].iter().all(|e| e.applied));
    r.assert_board_equals(&target);
}

#[test]
fn restore_reports_the_fn_layer_failed_when_both_attempts_fail() {
    let (r, target) = keymap_scenario();
    r.board.fail_write_after(10); // the 11th write: the first page of the Fn layer
    r.board.fail_write_on("keymap.fn", 2); // and its retry
    let rep = r.restore_ok(&target);
    assert_eq!(failed_names(&rep), ["keymap.fn"], "{rep:?}");
    assert!(rep.failed[0].reason.starts_with("write failed"));
    assert!(rep.restored.iter().any(|n| n == "keymap.base"), "the base layer went back and read back fine");
    assert!(rep.restored.iter().any(|n| n == "trigger"));
    assert!(!rep.complete());
    let again = r.restore_ok(&target);
    assert!(again.complete(), "{again:?}");
    r.assert_board_equals(&target);
}

#[test]
fn restore_reports_a_table_that_does_not_stick() {
    let r = rig();
    let target = r.capture();
    bump(&r.board, "deadband", 10);
    bump(&r.board, "switch", 7);
    r.board.set_trigger(23, (12, 40, 15, 30));
    r.board.ignore_writes("deadband", true);
    r.board.clear_log();
    let rep = r.restore_ok(&target);
    assert!(!rep.complete());
    assert_eq!(failed_names(&rep), ["deadband"], "{rep:?}");
    assert_eq!(rep.failed[0].reason, "read back differently from the backup");
    assert_eq!(names(&rep.restored), ["switch", "trigger"]);
    let deadband: Vec<_> = r.board.write_log().into_iter().filter(|e| e.kind == "deadband").collect();
    assert_eq!(deadband.len(), 5);
    assert!(deadband.iter().all(|e| !e.applied));
    assert_ne!(r.board.table("deadband"), target.table("deadband").unwrap());
    assert_eq!(r.board.table("switch"), target.table("switch").unwrap());
}

#[test]
fn restore_does_not_claim_success_on_a_stale_read_back() {
    // (table the stale reads are set on, read requests to skip then one stale, name in the report)
    let scenarios: [(&str, usize, &str); 7] = [
        ("macro.2", 2, "macro.2"),
        ("keymap.base", 2, "keymap.base"),
        ("keymap.fn", 2, "keymap.fn"),
        ("deadband", 2, "deadband"),
        ("switch", 2, "switch"),
        ("trigger", KEYS.len() + 1, "trigger"),
        ("paint.active", 2, "paint"),
    ];
    for (table, uses, failed_name) in scenarios {
        let r = rig();
        if table == "macro.2" {
            put_macro(&r.board, 2, &events());
        }
        let target = r.capture();
        match table {
            "macro.2" => put_macro(&r.board, 2, &other_events()),
            "trigger" => r.board.set_trigger(23, (12, 40, 15, 30)),
            "paint.active" => r.board.set_table("paint.active", vec![1]),
            other => bump(&r.board, other, 9),
        }
        // The safety capture is the first read (or the first four for the trigger table); the read-back after the
        // write is the next, and the board answers it with the table as it was before that write.
        r.board.stale_reads(table, uses);
        r.board.clear_log();
        let rep = r.restore_ok(&target);
        assert!(!rep.complete(), "{table}: {rep:?}");
        assert_eq!(failed_names(&rep), [failed_name], "{table}: {rep:?}");
        assert!(!rep.restored.iter().any(|n| n == failed_name), "{table}: claimed success");
        assert!(rep.wrote(), "{table}");
        if table == "trigger" {
            assert!(rep.failed[0].reason.contains("did not read back"), "{}", rep.failed[0].reason);
        } else {
            assert_eq!(rep.failed[0].reason, "read back differently from the backup", "{table}");
        }
    }
}

// ---------------------------------------------------------------- restore: triggers

#[test]
fn restore_writes_keys_with_identical_config_in_one_packet() {
    let r = rig();
    r.board.set_trigger(22, (12, 40, 15, 30));
    r.board.set_trigger(23, (12, 40, 15, 30));
    r.board.set_trigger(24, (13, 50, 10, 20));
    let target = r.capture();
    for k in [22, 23, 24, 57] {
        r.board.set_trigger(k, (0, 100, 2, 2));
    }
    r.board.clear_log();
    let rep = r.restore_ok(&target);
    assert!(rep.complete(), "{rep:?}");
    assert_eq!(rep.restored, ["trigger"]);
    let packets: Vec<_> = r.board.write_log().into_iter().filter(|e| e.kind == "trigger").collect();
    assert_eq!(packets.len(), 3, "{{22,23}}, {{24}} and {{57}}: one packet per distinct config");
    assert!(packets.iter().all(|e| e.applied));
    assert_eq!(r.board.table("trigger"), target.table("trigger").unwrap());

    // Only the keys that differ are written.
    r.board.set_trigger(22, (0, 100, 2, 2));
    r.board.set_trigger(23, (0, 100, 2, 2));
    r.board.clear_log();
    let rep = r.restore_ok(&target);
    assert_eq!(rep.restored, ["trigger"]);
    let packets: Vec<_> = r.board.write_log().into_iter().filter(|e| e.kind == "trigger").collect();
    assert_eq!(packets.len(), 1, "keys 22 and 23 share one config");
    assert_eq!(r.board.table("trigger"), target.table("trigger").unwrap());
}

#[test]
fn restore_reports_a_key_that_does_not_read_back_after_writing() {
    let r = rig();
    let target = r.capture();
    r.board.set_trigger(22, (12, 40, 15, 30));
    r.board.set_trigger(23, (13, 50, 10, 20));
    bump(&r.board, "switch", 7);
    r.board.clear_log();
    // The key answers the safety capture, then goes quiet.
    let board = r.board.clone();
    let rep = r
        .d
        .restore_state(&r.km, &r.ctx, &target, &mut |_| {
            board.silence_key(23, usize::MAX);
            Ok(())
        })
        .unwrap();
    assert!(!rep.complete());
    assert_eq!(failed_names(&rep), ["trigger"], "{rep:?}");
    assert_eq!(rep.failed[0].reason, "1 key(s) did not read back as in the backup, first key index 23");
    assert!(!rep.restored.iter().any(|n| n == "trigger"));
    assert_eq!(rep.restored, ["switch"]);
    assert_eq!(r.board.trigger(22), Some((0, 170, 1, 1)), "the answering key did go back");
}

// ---------------------------------------------------------------- restore: report contents

#[test]
fn restore_reports_never_include_table_content() {
    let r = rig();
    put_macro(&r.board, 1, &events());
    put_macro(&r.board, 3, &other_events());
    let target = r.capture();
    let hex_of_macro = crate::backup::to_hex(target.table("macro.1").unwrap());
    assert!(longest_hex_run(&hex_of_macro) > 16, "the checker would notice a leaked table");

    let mut texts: Vec<String> = Vec::new();
    let mut gather = |rep: &RestoreReport| {
        texts.extend(rep.failed.iter().flat_map(|f| [f.table.clone(), f.reason.clone()]));
        texts.extend(rep.notes.iter().cloned());
        texts.extend(rep.not_restorable.iter().cloned());
    };

    // A never-written slot restored as unused, a changed macro, a table that does not stick, a failed write.
    put_macro(&r.board, 5, &other_events());
    put_macro(&r.board, 1, &other_events());
    scramble(&r.board);
    r.board.ignore_writes("switch", true);
    r.board.fail_write_after(2);
    gather(&r.restore_ok(&target));
    r.board.ignore_writes("switch", false);
    // Stale read-backs and a silent key.
    scramble(&r.board);
    r.board.stale_reads("macro.3", 2);
    put_macro(&r.board, 3, &events());
    let board = r.board.clone();
    gather(
        &r.d.restore_state(&r.km, &r.ctx, &target, &mut |_| {
            board.silence_key(24, usize::MAX);
            Ok(())
        })
        .unwrap(),
    );

    // The refusals.
    let mut damaged = target.clone();
    damaged.put("macro.1", vec![1; 3]);
    texts.push(r.restore(&damaged).unwrap_err().to_string());
    let mut damaged = target.clone();
    damaged.put("trigger", vec![1; 3]);
    texts.push(r.restore(&damaged).unwrap_err().to_string());
    texts.push(
        r.d.restore_state(&r.km, &r.ctx, &target, &mut |s| Err(format!("cannot save {} tables", s.tables.len())))
            .unwrap_err()
            .to_string(),
    );
    r.board.drop_read_page("macro.1", 0, usize::MAX);
    texts.push(r.restore(&target).unwrap_err().to_string());
    texts.push(r.d.capture_state(&r.km).unwrap_err().to_string());

    assert!(texts.len() > 8, "the scenarios produced reasons and notes: {texts:?}");
    for t in &texts {
        assert!(longest_hex_run(t) <= 16, "a long hex run in {t:?}");
        assert!(!t.contains(&hex_of_macro[..16]), "table content in {t:?}");
    }
}

// ---------------------------------------------------------------- restore: engine interplay and pacing

#[test]
fn restore_clears_the_streamed_frame_cache() {
    let r = rig();
    let target = r.capture();
    let colors: BTreeMap<i64, [i64; 3]> = [(22, [255, 0, 0]), (23, [0, 255, 0]), (57, [0, 0, 255])].into_iter().collect();
    let pages = proto::build_custom_light(&colors, 0).len();
    assert!(pages > 1);

    r.d.stream_frame(&colors, false).unwrap();
    assert_eq!(r.board.write_log().len(), pages, "the first frame sends every page");
    r.board.clear_log();
    r.d.stream_frame(&colors, false).unwrap();
    assert!(r.board.write_log().is_empty(), "the same frame again is diffed away");

    // The streamed frame changed slot 0; the restore has to rewrite it.
    let rep = r.restore_ok(&target);
    assert!(rep.complete() && rep.restored == ["paint"], "{rep:?}");
    r.board.clear_log();
    r.d.stream_frame(&colors, false).unwrap();
    let log = r.board.write_log();
    assert_eq!(log.len(), pages, "after a restore the same colours are sent again, in full");
    assert!(log.iter().all(|e| e.kind == "paint.slot0" && e.applied));
}

#[test]
fn restore_honours_the_pause_between_tables() {
    let pause = Duration::from_millis(30);
    let r = rig_with_pause(pause);
    let target = r.capture();
    put_macro(&r.board, 1, &events());
    scramble(&r.board);
    let t = Instant::now();
    let rep = r.restore_ok(&target);
    let took = t.elapsed();
    assert!(rep.complete(), "{rep:?}");
    assert!(took >= pause * 3, "a multi-table restore waited only {took:?}");
}
