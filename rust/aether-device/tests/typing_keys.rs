//! The typing assist's Fn-layer keys against a scripted in-memory Win60 (no hardware): exact packets, only the two
//! entries change, the restore is byte-exact, and every refusal writes nothing.

use aether_device::fn_patch::{NEAREST_TOGGLE_CODE, UPSTREAM_TOGGLE_CODE};
use aether_device::{Driver, FnPatchError, FnPatchRecord, KeyMap, KeymapCtx, LightRange, Link, MockLink,
                    TypingKeys, Win60};
use aether_protocol as proto;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The cmd-14 payload the WIN 60 HE answered in the capture (`docs/context/hed-aulacn-raw`, the first `0e` reply):
/// the firmware owns, among others, Space (116) but not Y (50) or B (94).
const CAPTURED_FN_STATE: [u8; 22] = [
    0x02, 0x22, 0x0e, 0x0a, 0x02, 0x02, 0x22, 0x12, 0x1e, 0x3e, 0x0e, 0x2e, 0x3e, 0x20, 0x20, 0x20, 0, 0, 0, 0, 0, 0,
];

const SPACE: usize = 116;
const Y: usize = 50;
const B: usize = 94;

fn km() -> KeyMap {
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ui/keymap.json");
    KeyMap::from_json(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn ctx() -> KeymapCtx {
    KeymapCtx::from_keymap(&km())
}

fn upstream() -> TypingKeys {
    TypingKeys::on(&km(), UPSTREAM_TOGGLE_CODE).unwrap()
}

fn nearest() -> TypingKeys {
    TypingKeys::on(&km(), NEAREST_TOGGLE_CODE).unwrap()
}

/// What the scripted board holds and how it misbehaves.
#[derive(Clone)]
struct Board {
    base: Vec<u8>,
    fn_layer: Vec<u8>,
    fn_state: Option<[u8; 22]>,
    /// Pages of a layer read to leave out: (fn layer?, page).
    drop_page: Option<(bool, usize)>,
    /// The firmware takes the Fn-layer write but keeps its old table.
    ignore_fn_writes: bool,
}

impl Board {
    fn factory() -> Self {
        Self {
            base: vec![0; proto::KEYMAP_TABLE_BYTES],
            fn_layer: vec![0; proto::KEYMAP_TABLE_BYTES],
            fn_state: Some(CAPTURED_FN_STATE),
            drop_page: None,
            ignore_fn_writes: false,
        }
    }
}

fn reply(board: &mut Board, req: &[u8]) -> Vec<Vec<u8>> {
    let report = |body: Vec<u8>| {
        let mut r = vec![1u8];
        r.extend(body);
        r.resize(64, 0);
        r
    };
    match (req[1], req[2]) {
        (14, _) => match board.fn_state {
            Some(mask) => {
                let mut body = vec![14, 0, 0, 0, 22];
                body.extend(mask);
                vec![report(body)]
            }
            None => vec![],
        },
        (24, sub @ (128 | 130)) => {
            let fn_layer = sub == 130;
            let table = if fn_layer { &board.fn_layer } else { &board.base };
            table
                .chunks(56)
                .enumerate()
                .filter(|(page, _)| board.drop_page != Some((fn_layer, *page)))
                .map(|(page, data)| {
                    let mut body = vec![24, sub, 0, page as u8, data.len() as u8];
                    body.extend_from_slice(data);
                    report(body)
                })
                .collect()
        }
        (24, layer @ (0 | 2)) => {
            let page = ((req[3] as usize) << 8) | req[4] as usize;
            let len = req[5] as usize;
            let data = &req[6..6 + len];
            if layer == 2 && board.ignore_fn_writes {
                return vec![];
            }
            let table = if layer == 2 { &mut board.fn_layer } else { &mut board.base };
            table[page * 56..page * 56 + len].copy_from_slice(data);
            vec![]
        }
        _ => vec![],
    }
}

type Shared = Arc<Mutex<Board>>;
type Writes = Arc<Mutex<Vec<Vec<u8>>>>;

fn win60(board: &Board) -> (Win60, Shared, Writes) {
    let shared = Arc::new(Mutex::new(board.clone()));
    let state = shared.clone();
    let link = MockLink::new(move |req| reply(&mut state.lock().unwrap(), req));
    let writes = link.writes.clone();
    let mut d = Win60::new(Box::new(link), LightRange::default());
    d.table_read_timeout = Duration::from_millis(60);
    (d, shared, writes)
}

/// Keymap WRITES (cmd 24 layer 0 or 2), in order.
fn keymap_writes(writes: &Writes) -> Vec<Vec<u8>> {
    writes.lock().unwrap().iter().filter(|r| r[1] == 24 && (r[2] == 0 || r[2] == 2)).cloned().collect()
}

fn with_entry(table: &[u8], index: usize, entry: [u8; 4]) -> Vec<u8> {
    let mut t = table.to_vec();
    t[index * 4..index * 4 + 4].copy_from_slice(&entry);
    t
}

fn changed_entries(a: &[u8], b: &[u8]) -> Vec<usize> {
    (0..a.len() / 4).filter(|i| a[i * 4..i * 4 + 4] != b[i * 4..i * 4 + 4]).collect()
}

fn no_persist() -> impl FnMut(&FnPatchRecord) -> Result<(), String> {
    |_| panic!("nothing may be persisted here")
}

#[test]
fn the_captured_firmware_owns_fn_space_and_nothing_is_written() {
    let (d, _, writes) = win60(&Board::factory());
    assert!(d.supports("typing_keys"));
    let err = d.apply_typing_keys(&upstream(), None, &ctx(), &mut no_persist()).unwrap_err();
    assert!(matches!(err, FnPatchError::FirmwareOwned { index: SPACE }), "{err}");
    assert!(!err.wrote());
    assert!(keymap_writes(&writes).is_empty());
}

#[test]
fn the_nearest_keys_write_exactly_two_entries_with_the_vendor_packets() {
    // Other Fn entries (a macro on Fn + M, a plain remap on Fn + Q) must come through untouched.
    let mut board = Board::factory();
    board.fn_layer = with_entry(&board.fn_layer, 96, [0x10, 0x10, 0x01, 0]);
    board.fn_layer = with_entry(&board.fn_layer, 45, [0, 0x29, 0, 0]);
    let before = board.clone();
    let (d, shared, writes) = win60(&board);

    let ctx = ctx();
    let mut persisted = Vec::new();
    let w = writes.clone();
    let mut persist = |r: &FnPatchRecord| {
        assert!(keymap_writes(&w).is_empty(), "the record is saved before the first write");
        persisted.push(r.clone());
        Ok(())
    };
    let (record, now) = d.apply_typing_keys(&nearest(), None, &ctx, &mut persist).unwrap();
    assert_eq!(persisted, [record.clone()]);

    let expect_fn = with_entry(&with_entry(&before.fn_layer, B, [0, 0x68, 0, 0]), Y, [0, 0x69, 0, 0]);
    assert_eq!(now, expect_fn);
    assert_eq!(changed_entries(&before.fn_layer, &now), [Y, B]);

    // Exactly the vendor's Apply: the base layer as every Aether remap composes it, then the Fn layer.
    let base = proto::compose_base_keymap(&before.base, &ctx.default_hids, &ctx.layer_indices, &ctx.overrides);
    let mut expect = proto::build_base_keymap_raw(&base);
    expect.extend(proto::build_fn_keymap_table(&expect_fn));
    assert_eq!(keymap_writes(&writes), expect);
    assert_eq!(shared.lock().unwrap().fn_layer, expect_fn);

    assert_eq!(record.entries.len(), 2);
    for e in &record.entries {
        assert_eq!(e.original, [0; 4]);
        assert!(!e.assumed);
    }
    assert_eq!(record.entries[0].patched, [0, 0x68, 0, 0]);
    assert_eq!(record.entries[1].patched, [0, 0x69, 0, 0]);
}

#[test]
fn a_firmware_that_frees_space_gets_the_upstream_keys() {
    let mut board = Board::factory();
    let mut mask = CAPTURED_FN_STATE;
    mask[SPACE % 22] &= !(1 << (SPACE / 22));
    board.fn_state = Some(mask);
    let (d, shared, _) = win60(&board);
    let (record, _) = d.apply_typing_keys(&upstream(), None, &ctx(), &mut |_| Ok(())).unwrap();
    assert_eq!(record.indices(), [SPACE, Y]);
    assert_eq!(changed_entries(&board.fn_layer, &shared.lock().unwrap().fn_layer), [Y, SPACE]);
}

#[test]
fn restore_is_byte_exact() {
    let mut board = Board::factory();
    board.fn_layer = with_entry(&board.fn_layer, 96, [0x10, 0x10, 0x01, 0]);
    let before = board.fn_layer.clone();
    let (d, shared, writes) = win60(&board);
    let ctx = ctx();
    let (record, _) = d.apply_typing_keys(&nearest(), None, &ctx, &mut |_| Ok(())).unwrap();

    // Through the disk format.
    let record: FnPatchRecord = serde_json::from_str(&serde_json::to_string(&record).unwrap()).unwrap();
    writes.lock().unwrap().clear();
    let base_now = shared.lock().unwrap().base.clone();
    let now = d.restore_typing_keys(&record, &ctx).unwrap();
    assert_eq!(now, before);
    assert_eq!(shared.lock().unwrap().fn_layer, before);

    let base = proto::compose_base_keymap(&base_now, &ctx.default_hids, &ctx.layer_indices, &ctx.overrides);
    let mut expect = proto::build_base_keymap_raw(&base);
    expect.extend(proto::build_fn_keymap_table(&before));
    assert_eq!(keymap_writes(&writes), expect);

    // Again: nothing left to undo, nothing written.
    writes.lock().unwrap().clear();
    assert_eq!(d.restore_typing_keys(&record, &ctx).unwrap(), before);
    assert!(keymap_writes(&writes).is_empty());
}

#[test]
fn a_user_binding_on_the_fn_layer_is_never_overwritten() {
    let mut board = Board::factory();
    board.fn_layer = with_entry(&board.fn_layer, Y, [0, 0x3a, 0, 0]);
    let (d, shared, writes) = win60(&board);
    let err = d.apply_typing_keys(&nearest(), None, &ctx(), &mut no_persist()).unwrap_err();
    assert!(matches!(err, FnPatchError::UserBound { index: Y, entry: [0, 0x3a, 0, 0] }), "{err}");
    assert!(keymap_writes(&writes).is_empty());
    assert_eq!(shared.lock().unwrap().fn_layer, board.fn_layer);
}

#[test]
fn nothing_is_written_when_a_table_cannot_be_read() {
    let mut silent_state = Board::factory();
    silent_state.fn_state = None;
    let mut fn_page = Board::factory();
    fn_page.drop_page = Some((true, 3));
    let mut base_page = Board::factory();
    base_page.drop_page = Some((false, 9));
    for board in [silent_state, fn_page, base_page] {
        let (d, _, writes) = win60(&board);
        let err = d.apply_typing_keys(&nearest(), None, &ctx(), &mut no_persist()).unwrap_err();
        assert!(matches!(err, FnPatchError::Unreadable(_)), "{err}");
        assert!(keymap_writes(&writes).is_empty());
    }
}

#[test]
fn a_record_that_cannot_be_saved_stops_the_write() {
    let (d, _, writes) = win60(&Board::factory());
    let err = d.apply_typing_keys(&nearest(), None, &ctx(), &mut |_| Err("disk full".into())).unwrap_err();
    assert!(matches!(err, FnPatchError::NotPersisted(_)), "{err}");
    assert!(keymap_writes(&writes).is_empty());
}

#[test]
fn restore_refuses_an_entry_changed_since_and_an_unreadable_layer() {
    let (d, shared, writes) = win60(&Board::factory());
    let ctx = ctx();
    let (record, _) = d.apply_typing_keys(&nearest(), None, &ctx, &mut |_| Ok(())).unwrap();
    writes.lock().unwrap().clear();

    // The user put something else on Fn + B meanwhile.
    {
        let mut b = shared.lock().unwrap();
        b.fn_layer = with_entry(&b.fn_layer, B, [0, 0x3b, 0, 0]);
    }
    let err = d.restore_typing_keys(&record, &ctx).unwrap_err();
    assert!(matches!(err, FnPatchError::Changed { index: B, .. }), "{err}");
    assert!(keymap_writes(&writes).is_empty());

    shared.lock().unwrap().drop_page = Some((true, 0));
    let err = d.restore_typing_keys(&record, &ctx).unwrap_err();
    assert!(matches!(err, FnPatchError::Unreadable(_)), "{err}");
    assert!(keymap_writes(&writes).is_empty());
}

#[test]
fn a_bad_record_drives_no_write() {
    let (d, _, writes) = win60(&Board::factory());
    let ctx = ctx();
    let (good, _) = d.apply_typing_keys(&nearest(), None, &ctx, &mut |_| Ok(())).unwrap();
    writes.lock().unwrap().clear();
    let mut bad = [good.clone(), good.clone(), good.clone(), good.clone()];
    bad[0].version = 2;
    bad[1].entries.clear();
    bad[2].entries[1].index = 500;
    bad[3].entries[0].original = bad[3].entries[0].patched;
    for record in bad {
        assert!(matches!(d.restore_typing_keys(&record, &ctx), Err(FnPatchError::Invalid(_))));
    }
    assert!(writes.lock().unwrap().is_empty(), "not even a read");
}

#[test]
fn applying_again_keeps_the_originals() {
    let (d, _, writes) = win60(&Board::factory());
    let ctx = ctx();
    let (first, _) = d.apply_typing_keys(&nearest(), None, &ctx, &mut |_| Ok(())).unwrap();
    writes.lock().unwrap().clear();

    let (again, _) = d.apply_typing_keys(&nearest(), Some(&first), &ctx, &mut |_| Ok(())).unwrap();
    assert_eq!(again, first);
    assert!(keymap_writes(&writes).is_empty(), "already in place");

    // A lost record: the patch is recognised and the original is the firmware default, marked assumed.
    let (lost, _) = d.apply_typing_keys(&nearest(), None, &ctx, &mut |_| Ok(())).unwrap();
    assert!(lost.entries.iter().all(|e| e.assumed && e.original == [0; 4]));
    assert!(keymap_writes(&writes).is_empty());
}

#[test]
fn a_fn_layer_that_does_not_read_back_as_written_is_reported() {
    let mut board = Board::factory();
    board.ignore_fn_writes = true;
    let (d, _, writes) = win60(&board);
    let err = d.apply_typing_keys(&nearest(), None, &ctx(), &mut |_| Ok(())).unwrap_err();
    assert!(matches!(err, FnPatchError::Unverified(_)), "{err}");
    assert!(err.wrote());
    assert_eq!(keymap_writes(&writes).len(), 20, "both layers went out");
}

/// A link whose Fn-layer writes fail.
struct FailFnWrites(MockLink);

impl Link for FailFnWrites {
    fn write(&mut self, report: &[u8]) -> io::Result<()> {
        if report[1] == 24 && report[2] == 2 {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "unplugged"));
        }
        self.0.write(report)
    }
    fn read(&mut self, timeout_ms: i32) -> io::Result<Option<Vec<u8>>> {
        self.0.read(timeout_ms)
    }
}

#[test]
fn a_write_that_fails_part_way_says_so() {
    let state = Arc::new(Mutex::new(Board::factory()));
    let s = state.clone();
    let mock = MockLink::new(move |req| reply(&mut s.lock().unwrap(), req));
    let mut d = Win60::new(Box::new(FailFnWrites(mock)), LightRange::default());
    d.table_read_timeout = Duration::from_millis(60);
    let err = d.apply_typing_keys(&nearest(), None, &ctx(), &mut |_| Ok(())).unwrap_err();
    assert!(matches!(err, FnPatchError::Write(_)), "{err}");
    assert!(err.wrote());
}

#[test]
fn bad_keys_are_refused_before_any_read() {
    let (d, _, writes) = win60(&Board::factory());
    let mut same = nearest();
    same.stats.index = same.toggle.index;
    let mut off_board = nearest();
    off_board.toggle.index = 131;
    for keys in [same, off_board] {
        let err = d.apply_typing_keys(&keys, None, &ctx(), &mut no_persist()).unwrap_err();
        assert!(matches!(err, FnPatchError::Invalid(_)), "{err}");
    }
    assert!(writes.lock().unwrap().is_empty(), "not even a read");
}

#[test]
fn the_candidates_are_space_then_b_and_both_send_f13() {
    let c = TypingKeys::candidates(&km());
    assert_eq!(c.iter().map(|k| k.toggle.index).collect::<Vec<_>>(), [SPACE, B]);
    assert!(c.iter().all(|k| k.toggle.hid == 0x68 && k.stats.index == Y && k.stats.hid == 0x69));
}

#[test]
fn the_fn_key_state_reply_decodes_like_the_vendor() {
    let mut body = vec![14, 0, 0, 0, 22];
    body.extend(CAPTURED_FN_STATE);
    body.resize(63, 0);
    let owned = proto::parse_fn_key_state(&body).unwrap();
    assert!(owned.contains(&SPACE) && owned.contains(&122) && !owned.contains(&Y) && !owned.contains(&B));
    assert!(proto::parse_fn_key_state(&[24, 0, 0, 0, 22]).is_none());
    assert!(proto::parse_fn_key_state(&{
        let mut short = vec![14, 0, 0, 0, 22];
        short.extend([0; 22]);
        short
    })
    .is_none(), "the vendor wants more than length + 5 bytes");
    assert_eq!(proto::build_read_fn_key_state()[..3], [1, 14, 0]);
}

#[test]
fn other_boards_have_no_typing_keys() {
    let d = aether_device::Inert::new("x", Box::new(MockLink::new(|_| vec![])));
    assert!(matches!(
        d.restore_typing_keys(&FnPatchRecord { version: 1, entries: vec![] }, &ctx()),
        Err(FnPatchError::Unsupported)
    ));
}
