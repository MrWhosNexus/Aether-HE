//! MINI 60 HE PRO driver against a scripted in-memory board (no hardware): the board keeps its
//! tables, answers paged reads with 0x55 echoes, stores paged writes and acks them.

use aether_device::mini60::{LightingProfile, Mini60Profile, ModeInfo};
use aether_device::{Driver, DriverError, KeymapCtx, Mini60, MockLink, SocdKeyPair, SocdPair};
use aether_protocol as proto;
use aether_protocol::mini60 as pm;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
struct Board {
    cfg: Vec<u8>,
    key: Vec<u8>,
    led: Vec<u8>,
    act: Vec<u8>,
    dks: Vec<u8>,
    mac: Vec<u8>,
    light: Vec<u8>,
    /// `(cmd, from offset)`: reads of that command at/after the offset are never answered.
    silent: Vec<(u8, usize)>,
    /// `(cmd, from offset, length byte)`: those replies claim a different length byte than the
    /// request asked for (the payload bytes are still all there).
    clip: Vec<(u8, usize, u8)>,
    /// `(cmd, from offset, bytes kept)`: those reply frames are cut to that many bytes.
    trunc: Vec<(u8, usize, usize)>,
}

type Shared = Arc<Mutex<Board>>;
type Writes = Arc<Mutex<Vec<Vec<u8>>>>;

fn new_board() -> Shared {
    Arc::new(Mutex::new(Board {
        cfg: vec![0; 64],
        key: vec![0; 512],
        led: vec![0; 504],
        act: vec![0; 1008],
        dks: vec![0; 1024],
        mac: vec![0; 400],
        light: vec![0; 16],
        silent: vec![],
        clip: vec![],
        trunc: vec![],
    }))
}

fn handle(b: &Shared, req: &[u8]) -> Vec<Vec<u8>> {
    let f = &req[1..];
    if f.len() < 8 || f[0] != pm::MAGIC || f.len() < 8 + f[2] as usize {
        return vec![];
    }
    let (cmd, len, off) = (f[1], f[2] as usize, f[3] as usize | (f[4] as usize) << 8);
    let mut b = b.lock().unwrap();
    let mut rep = f.to_vec();
    rep[0] = pm::REPLY_MAGIC;
    let read_of = |t: &Vec<u8>| (0..len).map(|j| t.get(off + j).copied().unwrap_or(0)).collect::<Vec<u8>>();
    let payload = match cmd {
        0x10 => {
            let mut info = vec![0u8; 56];
            info[4..8].copy_from_slice(&[0x45, 0x0C, 0xA2, 0x80]);
            Some((0..len).map(|j| info.get(off + j).copied().unwrap_or(0)).collect())
        }
        0x11 => Some(read_of(&b.cfg)),
        0x12 => Some(read_of(&b.key)),
        0x13 => Some(read_of(&b.light)),
        0x14 => Some(read_of(&b.led)),
        0x15 => Some(read_of(&b.mac)),
        0x17 => Some(read_of(&b.act)),
        0x18 => Some(read_of(&b.dks)),
        _ => None,
    };
    if let Some(p) = payload {
        if b.silent.iter().any(|&(c, from)| c == cmd && off >= from) {
            return vec![];
        }
        rep[8..8 + len].copy_from_slice(&p);
        if let Some(&(_, _, l)) = b.clip.iter().find(|&&(c, from, _)| c == cmd && off >= from) {
            rep[2] = l;
        }
        if let Some(&(_, _, keep)) = b.trunc.iter().find(|&&(c, from, _)| c == cmd && off >= from) {
            rep.truncate(keep);
        }
        return vec![rep];
    }
    let data = f[8..8 + len].to_vec();
    let store = |t: &mut Vec<u8>| {
        if t.len() < off + len {
            t.resize(off + len, 0);
        }
        t[off..off + len].copy_from_slice(&data);
    };
    match cmd {
        0x21 => store(&mut b.cfg),
        0x22 => store(&mut b.key),
        0x23 => store(&mut b.light),
        0x24 => store(&mut b.led),
        0x25 => store(&mut b.mac),
        0x27 => store(&mut b.act),
        0x28 => store(&mut b.dks),
        _ => return vec![],
    }
    vec![rep] // the firmware acks every OUT frame
}

fn rig(profile: Mini60Profile) -> (Mini60, Shared, Writes) {
    let board = new_board();
    let sim = board.clone();
    let link = MockLink::new(move |req| handle(&sim, req));
    let writes = link.writes.clone();
    let mut d = Mini60::new(Box::new(link), profile).unwrap();
    d.reply_timeout = Duration::from_millis(80);
    d.page_pause = Duration::ZERO;
    (d, board, writes)
}

fn wired() -> (Mini60, Shared, Writes) {
    rig(Mini60Profile::default())
}

fn dongle(host_engine: bool) -> (Mini60, Shared, Writes) {
    rig(Mini60Profile {
        name: Some("MINI 60 dongle".into()),
        slug: None,
        frame_len: pm::FRAME_LEN_WIRELESS,
        lighting: Some(LightingProfile { modes: vec![], host_engine }),
    })
}

fn cmds(w: &Writes) -> Vec<u8> {
    w.lock().unwrap().iter().map(|r| r[2]).collect()
}
fn count(w: &Writes, cmd: u8) -> usize {
    cmds(w).iter().filter(|&&c| c == cmd).count()
}
fn clear(w: &Writes) {
    w.lock().unwrap().clear();
}

fn act_rec(b: &Shared, i: usize) -> [u8; 8] {
    b.lock().unwrap().act[i * 8..i * 8 + 8].try_into().unwrap()
}
fn key_rec(b: &Shared, i: usize) -> [u8; 4] {
    b.lock().unwrap().key[i * 4..i * 4 + 4].try_into().unwrap()
}

#[test]
fn reports_are_zero_prefixed_frames_of_the_profile_size() {
    let (d, _, w) = wired();
    d.send_raw(&[0, 0xAA, 0x10, 0x38]).unwrap();
    assert_eq!(w.lock().unwrap()[0], vec![0, 0xAA, 0x10, 0x38]);
    let (d, _, w) = dongle(true);
    d.end_host_stream().unwrap();
    assert_eq!(w.lock().unwrap()[0].len(), 33, "32-byte frames + report id");
}

#[test]
fn invalid_frame_length_is_refused_up_front() {
    let link = MockLink::new(|_| vec![]);
    let p = Mini60Profile { frame_len: 8, ..Default::default() };
    assert!(Mini60::new(Box::new(link), p).is_err());
}

#[test]
fn never_send_commands_are_refused_everywhere() {
    let (d, _, w) = wired();
    for cmd in pm::DANGEROUS_CMDS {
        assert!(d.send_raw(&[0, 0xAA, cmd, 0]).is_err());
    }
    assert!(w.lock().unwrap().is_empty());
    assert!(d.send_raw(&[0, 0xAA, 0x10, 0]).is_ok());
}

#[test]
fn device_identity_comes_from_the_offset_zero_reply() {
    let (d, _, _) = wired();
    assert_eq!(d.device_identity().unwrap(), (0x0C45, 0x80A2));
    assert_eq!(d.device_info().unwrap().unwrap().0.as_deref(), Some("0C45:80A2"));
    let (d, _, w) = dongle(true);
    assert_eq!(d.device_identity().unwrap(), (0x0C45, 0x80A2));
    assert_eq!(count(&w, 0x10), 3, "the dongle pages the 56-byte info blob 0x18+0x18+0x08");
}

#[test]
fn lighting_translates_win60_bytes_only_when_not_native() {
    let (d, _, w) = wired();
    let light = |mode, power_on| proto::Light { mode, brightness: 9, speed: -2, fg: [1, 2, 300], power_on, ..Default::default() };
    d.set_lighting(&light(0, true)).unwrap(); // Win60 static -> MINI static 1
    d.set_lighting(&light(10, true)).unwrap(); // Win60 custom -> 20
    d.set_lighting(&light(5, false)).unwrap(); // off -> mode 0
    let ws = w.lock().unwrap().clone();
    assert_eq!(ws[0][1 + 8], 1);
    assert_eq!(ws[1][1 + 8], 20);
    assert_eq!(ws[2][1 + 8], 0);
    assert_eq!((ws[0][1 + 17], ws[0][1 + 18]), (5, 0), "levels clamp to 0..5");
    assert_eq!(&ws[0][1 + 9..1 + 12], &[1, 2, 44]);
    drop(ws);
    assert!(d.set_lighting(&light(21, true)).is_err(), "above custom is out of range");
    assert!(d.set_lighting(&light(-1, true)).is_err());
}

#[test]
fn a_native_mode_byte_reaches_the_wire_untouched_with_its_color_mode() {
    let (d, _, w) = rig(Mini60Profile {
        lighting: Some(LightingProfile {
            modes: vec![ModeInfo { byte: 10, color: false }, ModeInfo { byte: 7, color: true }],
            host_engine: true,
        }),
        ..Default::default()
    });
    let mk = |mode| proto::Light { mode, brightness: 4, speed: 4, fg: [9, 9, 9], power_on: true, ..Default::default() };
    d.set_lighting(&mk(10)).unwrap(); // native: NOT turned into 20; random-colour => colorMode 1
    d.set_lighting(&mk(7)).unwrap(); // colour-pickable => colorMode 0
    d.set_lighting(&mk(0)).unwrap(); // not native: Win60 static -> 1; unknown to the table => 1
    let ws = w.lock().unwrap().clone();
    assert_eq!((ws[0][1 + 8], ws[0][1 + 16]), (10, 1));
    assert_eq!((ws[1][1 + 8], ws[1][1 + 16]), (7, 0));
    assert_eq!((ws[2][1 + 8], ws[2][1 + 16]), (1, 1));
}

#[test]
fn get_lighting_reads_the_0x13_block() {
    let (d, b, _) = wired();
    b.lock().unwrap().light = vec![7, 10, 20, 30, 0, 0, 0, 0, 0, 3, 2, 0, 0, 0, 0, 0];
    let st = d.get_lighting().unwrap();
    assert_eq!((st.mode, st.rgb, st.brightness, st.speed), (7, [10, 20, 30], 3, 2));
}

#[test]
fn actuation_is_read_modify_write_and_keeps_other_records() {
    let (d, b, w) = wired();
    {
        // key 5: axis 3, rampage bit (0x02) set, 1.70 mm; key 9 untouched
        let mut g = b.lock().unwrap();
        g.act[5 * 8..5 * 8 + 8].copy_from_slice(&[3, 0x02, 170, 0, 125, 0, 75, 0]);
        g.act[9 * 8..9 * 8 + 8].copy_from_slice(&[0, 0, 100, 0, 0, 0, 0, 0]);
    }
    d.set_actuation(&[5, 7], 12, 0.8, Some(0.2), Some(0.0)).unwrap();
    assert_eq!(act_rec(&b, 5), [3, 0x03, 80, 0, 20, 0, 20, 0], "axis + rampage kept, RT on, release := press");
    assert_eq!(act_rec(&b, 7), [0, 0x01, 80, 0, 20, 0, 20, 0]);
    assert_eq!(act_rec(&b, 9), [0, 0, 100, 0, 0, 0, 0, 0], "another key is untouched");
    assert_eq!(count(&w, 0x17), 18);
    assert_eq!(count(&w, 0x27), 18);
    // fixed mode keeps the stored RT sensitivities and clears the flag bit only
    d.set_actuation(&[5], 0, 1.0, None, None).unwrap();
    assert_eq!(act_rec(&b, 5), [3, 0x02, 100, 0, 20, 0, 20, 0]);
}

#[test]
fn actuation_with_a_partial_read_aborts_before_any_write() {
    let (d, b, w) = wired();
    b.lock().unwrap().silent.push((0x17, 0x70));
    assert!(matches!(d.set_actuation(&[5], 0, 1.0, None, None), Err(DriverError::Io(_))));
    assert_eq!(count(&w, 0x27), 0, "never blind-write a partial table");
    assert!(d.set_actuation(&[500], 0, 1.0, None, None).is_err());
}

#[test]
fn actuation_over_the_dongle_pages_by_24_bytes() {
    let (d, b, w) = dongle(true);
    d.set_actuation(&[3], 13, 1.2, Some(0.3), Some(0.4)).unwrap();
    assert_eq!(count(&w, 0x17), 42);
    assert_eq!(count(&w, 0x27), 42);
    assert_eq!(act_rec(&b, 3), [0, 1, 120, 0, 30, 0, 40, 0]);
    let det = d.get_actuation().unwrap();
    assert!(det[&3].rt && (det[&3].rt_release_mm - 0.4).abs() < 1e-9);
}

#[test]
fn read_trigger_detail_reports_rt_as_mode_12() {
    let (d, b, _) = wired();
    b.lock().unwrap().act[2 * 8..2 * 8 + 8].copy_from_slice(&[0, 1, 150, 0, 25, 0, 30, 0]);
    let km = test_keymap();
    let m = d.read_trigger_detail(&km).unwrap();
    assert_eq!(m[&2].mode, 12);
    assert!((m[&2].travel_mm - 1.5).abs() < 1e-9);
}

fn test_keymap() -> aether_device::KeyMap {
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ui/keymap.json");
    aether_device::KeyMap::from_json(&std::fs::read_to_string(p).unwrap()).unwrap()
}

#[test]
fn per_key_rgb_keeps_the_mirror_seeded_at_connect() {
    let (d, b, w) = wired();
    b.lock().unwrap().led[4 * 3..4 * 3 + 4].copy_from_slice(&[3, 11, 12, 13]); // record 3 -> colour
    d.connect().unwrap();
    clear(&w);
    let mut colors = BTreeMap::new();
    colors.insert(10, [1i64, 2, 3]);
    d.set_per_key_rgb(&colors, 3, 9).unwrap();
    let g = b.lock().unwrap();
    assert_eq!(&g.led[3 * 4..3 * 4 + 4], &[3, 11, 12, 13], "an unlisted key keeps its colour");
    assert_eq!(&g.led[10 * 4..10 * 4 + 4], &[10, 1, 2, 3]);
    drop(g);
    assert_eq!(count(&w, 0x23), 1);
    assert_eq!(count(&w, 0x24), 9);
    let first = w.lock().unwrap()[0].clone();
    assert_eq!((first[1 + 8], first[1 + 17], first[1 + 18]), (20, 3, 5));
    assert!(d.set_per_key_rgb(&BTreeMap::from([(999, [1, 1, 1])]), 4, 4).is_err());
}

#[test]
fn host_stream_is_the_full_0x32_frame_and_clears_with_0x36() {
    let (d, _, w) = wired();
    d.begin_host_stream().unwrap();
    d.stream_frame(&BTreeMap::from([(2, [255i64, 0, 0])]), false).unwrap();
    d.end_host_stream().unwrap();
    assert_eq!(cmds(&w).iter().filter(|&&c| c == 0x32).count(), 9);
    let ws = w.lock().unwrap().clone();
    let frames: Vec<&Vec<u8>> = ws.iter().filter(|r| r[2] == 0x32).collect();
    assert_eq!(frames[0][1 + 6], 0);
    assert_eq!(frames[8][1 + 6], 1, "final flag on the last page only");
    assert_eq!(&frames[0][1 + 8 + 8..1 + 8 + 12], &[2, 255, 0, 0], "record 2 carries the colour");
    assert_eq!(ws.last().unwrap()[1..9], [0xAA, 0x36, 0x18, 0, 0, 0, 1, 0]);
}

#[test]
fn the_dongle_refuses_host_streaming_and_writes_nothing() {
    let (d, _, w) = dongle(false);
    assert!(matches!(d.begin_host_stream(), Err(DriverError::Unsupported("host_effects"))));
    assert!(matches!(d.stream_frame(&BTreeMap::new(), false), Err(DriverError::Unsupported(_))));
    assert!(w.lock().unwrap().is_empty());
}

#[test]
fn stream_frames_match_the_protocol_geometry() {
    use aether_device::mini60::{build_stream_clear, build_stream_frames};
    let table = pm::build_custom_led_table(&vec![[1, 2, 3]; 126]).unwrap();
    let fr = build_stream_frames(&table, 64).unwrap();
    assert_eq!(fr.len(), 9);
    assert_eq!(fr[8][2], 56, "9 x 0x38 = 504");
    assert_eq!(fr[8][3] as usize | (fr[8][4] as usize) << 8, 0x1C0);
    assert_eq!(build_stream_frames(&table, 32).unwrap().len(), 21);
    assert!(build_stream_frames(&table[..503], 64).is_err());
    assert_eq!(build_stream_clear(32).len(), 32);
}

#[test]
fn deadband_is_global_and_read_modify_write() {
    let (d, b, w) = wired();
    assert_eq!(d.deadband_scope(), "global");
    b.lock().unwrap().cfg = (0..64).map(|i| i as u8).collect();
    d.set_deadband(&BTreeMap::new(), 0.42, 0.1).unwrap();
    let cfg = b.lock().unwrap().cfg.clone();
    assert_eq!(cfg[8], 42);
    assert_eq!(cfg[9], 10);
    assert_eq!(cfg[10], 10, "every other setting is replayed verbatim");
    assert_eq!(&cfg[56..], &[0; 8], "bytes 56..63 are written as zero");
    // "leave unchanged" for the top zone
    d.set_deadband(&BTreeMap::new(), f64::NAN, 0.2).unwrap();
    let cfg = b.lock().unwrap().cfg.clone();
    assert_eq!((cfg[8], cfg[9]), (42, 20));
    assert!(d.set_deadband(&BTreeMap::new(), f64::NAN, f64::NAN).is_err());
    // an unanswered read aborts
    b.lock().unwrap().silent.push((0x11, 0));
    clear(&w);
    assert!(d.set_deadband(&BTreeMap::new(), 0.1, 0.1).is_err());
    assert_eq!(count(&w, 0x21), 0);
}

#[test]
fn remap_and_advanced_keys_touch_only_their_records() {
    let (d, b, w) = wired();
    b.lock().unwrap().key[7 * 4..7 * 4 + 4].copy_from_slice(&[2, 0, 0x45, 0]);
    d.set_key_remap(40, 0x48, 0x40).unwrap();
    assert_eq!(key_rec(&b, 40), [2, 0x40, 0x48, 0]);
    assert_eq!(key_rec(&b, 7), [2, 0, 0x45, 0]);
    assert_eq!(count(&w, 0x22), 9, "the vendor write is 504 bytes in 9 pages");
    d.set_advanced_mt(41, 0x28, 0, 0).unwrap();
    assert_eq!(key_rec(&b, 41), [9, 0, 0, 0x28]);
    d.set_advanced_tgl(42, 0).unwrap();
    assert_eq!(key_rec(&b, 42), [10, 0, 0, 0]);
    d.clear_advanced_key(40).unwrap();
    assert_eq!(key_rec(&b, 40), [0, 0, 0, 0]);
    // records 126..127 cannot be written: zero frames on the wire
    clear(&w);
    assert!(d.set_key_remap(126, 4, 0).is_err());
    assert!(d.set_key_remap(-1, 4, 0).is_err());
    assert!(w.lock().unwrap().is_empty());
}

#[test]
fn paired_types_land_on_both_keys_in_one_sweep() {
    let (d, b, w) = wired();
    d.set_advanced_socd(49, 51, 0x04, 0x07, 3).unwrap();
    assert_eq!(key_rec(&b, 49), [0x0B, 3, 4, 7]);
    assert_eq!(key_rec(&b, 51), [0x0B, 3, 4, 7]);
    assert_eq!(count(&w, 0x22), 9, "ONE write sweep for both keys");
    d.set_advanced_rs(33, 35, 0x14, 0x08).unwrap();
    assert_eq!(key_rec(&b, 33), [0x0C, 0, 0x14, 8]);
    assert_eq!(key_rec(&b, 35), [0x0C, 0, 0x14, 8]);
    clear(&w);
    assert!(d.set_advanced_socd(49, 49, 4, 7, 3).is_err(), "distinct keys required");
    assert!(d.set_advanced_socd(49, 51, 4, 7, 9).is_err(), "unknown mode");
    assert!(d.set_advanced_socd(49, 200, 4, 7, 3).is_err());
    assert!(w.lock().unwrap().is_empty(), "a bad pair costs zero frames");
}

#[test]
fn keyed_socd_needs_matrix_positions_and_writes_every_pair_in_one_pass() {
    let (d, b, w) = wired();
    let pair = |a, bk| SocdKeyPair { model: None, key1_hid: 4, key2_hid: 7, key1_index: Some(a), key2_index: Some(bk) };
    d.set_socd_keyed(&[pair(49, 51), pair(60, 62)]).unwrap();
    assert_eq!(key_rec(&b, 49), [0x0B, 3, 4, 7]);
    assert_eq!(key_rec(&b, 62), [0x0B, 3, 4, 7]);
    assert_eq!(count(&w, 0x22), 9, "both pairs in ONE sweep");
    clear(&w);
    let missing = SocdKeyPair { model: Some(3), key1_hid: 4, key2_hid: 7, key1_index: None, key2_index: Some(3) };
    assert!(d.set_socd_keyed(&[missing]).is_err());
    assert!(d.set_socd_keyed(&[]).is_err());
    assert!(d.set_socd(&[SocdPair { model: 1, key1_hid: 4, key2_hid: 7 }]).is_err());
    assert!(w.lock().unwrap().is_empty());
}

#[test]
fn dks_reads_both_tables_before_writing_either() {
    let (d, b, w) = wired();
    // key table unreadable: nothing may be written, not even the DKS table
    b.lock().unwrap().silent.push((0x12, 0));
    assert!(d.set_advanced_dks(34, 1, &[1.6, 3.0, 3.0, 1.6], &[0x1A], &[1, 1, 1, 1]).is_err());
    assert_eq!(count(&w, 0x28) + count(&w, 0x22), 0);
    b.lock().unwrap().silent.clear();
    clear(&w);
    d.set_advanced_dks(34, 1, &[1.6, 3.0, 3.0, 1.6], &[0x1A], &[1, 1, 1, 1]).unwrap();
    let order: Vec<u8> = cmds(&w).into_iter().filter(|c| matches!(c, 0x28 | 0x22)).collect();
    assert_eq!(order.first(), Some(&0x28), "travel table first, key record second");
    assert_eq!(order.last(), Some(&0x22));
    assert_eq!(key_rec(&b, 34), [8, 1, 0, 0]);
    assert_eq!(&b.lock().unwrap().dks[16..32], &[16, 30, 30, 16, 0, 0x1A, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1]);
    let slots = d.read_dks_slots().unwrap();
    assert_eq!(slots.len(), 1);
    assert_eq!(slots[0].slot, 1);
    assert!(d.set_advanced_dks(34, 63, &[1.6, 3.0, 3.0, 1.6], &[], &[0; 4]).is_err(), "slot 63 is reserved");
    assert!(d.set_advanced_dks(34, 1, &[1.6], &[], &[0; 4]).is_err());
}

#[test]
fn macros_round_trip_and_rewrite_the_whole_table() {
    let (d, _, w) = wired();
    let ev = |delay, hid, down| proto::MacroEvent { delay, hid, down };
    let m1 = [ev(0, 0xE1, true), ev(300, 4, true), ev(770, 4, false), ev(10, 0xE1, false)];
    d.write_macro(0, &m1, 0, 1).unwrap();
    d.write_macro(3, &[ev(0, 5, true), ev(65535, 5, false)], 0, 1).unwrap();
    assert_eq!(d.list_macros().unwrap().keys().copied().collect::<Vec<_>>(), vec![0, 3]);
    assert_eq!(d.read_macro(0).unwrap().unwrap().events, m1.to_vec());
    assert_eq!(d.read_macro(1).unwrap(), None);
    assert_eq!(d.macro_slots(), 100);
    // overwrite keeps the others, delete drops one
    d.write_macro(0, &[ev(5, 6, true), ev(5, 6, false)], 0, 1).unwrap();
    assert_eq!(d.read_macro(3).unwrap().unwrap().events.len(), 2);
    d.write_macro(3, &[], 0, 1).unwrap();
    assert_eq!(d.list_macros().unwrap().len(), 1);
    // validation
    clear(&w);
    assert!(d.write_macro(100, &m1, 0, 1).is_err());
    assert!(d.write_macro(1, &[ev(70000, 4, true)], 0, 1).is_err());
    assert!(d.write_macro(1, &[ev(0, 300, true)], 0, 1).is_err());
    assert_eq!(count(&w, 0x25), 0);
}

#[test]
fn macro_write_with_an_unreadable_table_aborts_untouched() {
    let (d, b, w) = wired();
    b.lock().unwrap().silent.push((0x15, 0));
    let e = [proto::MacroEvent { delay: 0, hid: 4, down: true }];
    assert!(d.write_macro(0, &e, 0, 1).is_err());
    assert_eq!(count(&w, 0x25), 0);
}

#[test]
fn macro_binds_are_key_records() {
    let (d, b, _) = wired();
    let ctx = KeymapCtx::default();
    d.bind_macro(20, 0, Some(1), Some(7), &ctx).unwrap();
    d.bind_macro(21, 1, None, None, &ctx).unwrap();
    assert_eq!(key_rec(&b, 20), [6, 0, 1, 7]);
    assert_eq!(key_rec(&b, 21), [6, 1, 0, 1]);
    assert_eq!(d.read_macro_bindings().unwrap(), BTreeMap::from([(20, 0u8), (21, 1u8)]));
    d.unbind_key(20, &ctx).unwrap();
    assert_eq!(key_rec(&b, 20), [0, 0, 0, 0]);
    assert!(d.bind_macro(20, 100, None, None, &ctx).is_err());
    assert!(d.bind_macro(20, 0, Some(3), None, &ctx).is_err());
    assert_eq!(d.read_key_records().unwrap().len(), 128);
}

#[test]
fn features_and_unwired_operations() {
    let (d, _, _) = wired();
    for f in ["lighting", "lighting_read", "actuation", "actuation_read", "per_key_rgb", "device_info",
              "deadband", "macros", "host_effects", "key_remap", "advanced_keys", "socd"] {
        assert!(d.supports(f), "{f}");
    }
    for f in ["calibration", "travel_stream", "poll_rate", "gamepad_mode", "remap"] {
        assert!(!d.supports(f), "{f}");
    }
    assert!(matches!(d.set_poll_rate(1), Err(DriverError::Unsupported(_))));
    assert!(matches!(d.set_calibration(true, false), Err(DriverError::Unsupported(_))));
    assert!(matches!(d.open_trigger_test(&[1]), Err(DriverError::Unsupported(_))));
    assert!(matches!(d.write_keymap(&KeymapCtx::default(), &[]), Err(DriverError::Unsupported(_))));
}

// ---- short / clipped replies must never become zeros in a read-modify-write ----

/// A recognisable non-zero image, so a zero filled by a short read cannot hide.
fn pattern(n: usize, seed: u8) -> Vec<u8> {
    (0..n).map(|i| ((i * 7 + usize::from(seed)) % 250 + 1) as u8).collect()
}

fn seeded(d_board: &Shared) {
    let mut g = d_board.lock().unwrap();
    g.cfg = pattern(64, 1);
    g.key = pattern(512, 2);
    g.key[pm::KEY_TABLE_WRITE_SIZE..].fill(0); // bytes 504..511 are never written, so keep them 0
    g.led = pattern(504, 3);
    g.act = pattern(1008, 4);
    g.dks = pattern(1024, 5);
}

type Tables = (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>);
fn tables(b: &Shared) -> Tables {
    let g = b.lock().unwrap();
    (g.cfg.clone(), g.key.clone(), g.led.clone(), g.act.clone(), g.dks.clone())
}

/// The read must fail as InvalidData naming the command and the offset.
fn assert_invalid_data(r: Result<impl std::fmt::Debug, DriverError>, cmd: &str, off: &str) {
    match r {
        Err(DriverError::Io(e)) => {
            assert_eq!(e.kind(), std::io::ErrorKind::InvalidData, "{e}");
            let m = e.to_string();
            assert!(m.contains(cmd) && m.contains(off), "message must name {cmd} @{off}: {m}");
        }
        other => panic!("expected InvalidData from the short read, got {other:?}"),
    }
}

#[test]
fn actuation_with_a_clipped_length_byte_aborts_before_any_write() {
    let (d, b, w) = wired();
    seeded(&b);
    let before = tables(&b);
    b.lock().unwrap().clip.push((0x17, 0x70, 20)); // asked 56, claims 20
    assert_invalid_data(d.set_actuation(&[5], 0, 1.0, None, None), "0x17", "0x0070");
    assert_eq!(count(&w, 0x27), 0, "a short page must never be written back as zeros");
    assert_eq!(tables(&b), before, "the board's tables are unchanged");
    assert!(d.get_actuation().is_err(), "a plain read refuses it too");
}

#[test]
fn actuation_with_a_truncated_frame_aborts_before_any_write() {
    let (d, b, w) = wired();
    seeded(&b);
    let before = tables(&b);
    b.lock().unwrap().trunc.push((0x17, 0x70, 18)); // length byte says 56, only 10 bytes present
    assert_invalid_data(d.set_actuation(&[5], 0, 1.0, None, None), "0x17", "0x0070");
    assert_eq!(count(&w, 0x27), 0);
    assert_eq!(tables(&b), before);
}

#[test]
fn a_length_byte_larger_than_asked_is_not_a_valid_page_either() {
    let (d, b, w) = wired();
    seeded(&b);
    b.lock().unwrap().clip.push((0x17, 0x70, 60));
    assert_invalid_data(d.set_actuation(&[5], 0, 1.0, None, None), "0x17", "0x0070");
    assert_eq!(count(&w, 0x27), 0);
}

#[test]
fn a_clipped_page_over_the_dongle_aborts_too() {
    let (d, b, w) = dongle(true);
    seeded(&b);
    let before = tables(&b);
    b.lock().unwrap().clip.push((0x17, 120, 10)); // 5th 24-byte page
    assert_invalid_data(d.set_actuation(&[3], 13, 1.2, Some(0.3), Some(0.4)), "0x17", "0x0078");
    assert_eq!(count(&w, 0x27), 0);
    assert_eq!(tables(&b), before);
}

#[test]
fn key_table_with_a_clipped_or_truncated_page_writes_nothing() {
    for fault in 0..3 {
        let (d, b, w) = wired();
        seeded(&b);
        let before = tables(&b);
        {
            let mut g = b.lock().unwrap();
            match fault {
                0 => g.clip.push((0x12, 0x70, 20)),
                1 => g.trunc.push((0x12, 0x70, 18)),
                _ => g.clip.push((0x12, 504, 4)), // the legitimately short LAST page, cut shorter
            }
        }
        let off = if fault == 2 { "0x01F8" } else { "0x0070" };
        assert_invalid_data(d.set_key_remap(40, 0x48, 0x40), "0x12", off);
        assert_eq!(count(&w, 0x22), 0, "fault {fault}");
        assert_eq!(tables(&b), before, "fault {fault}");
        assert!(d.read_key_records().is_err(), "fault {fault}");
    }
}

#[test]
fn dks_with_a_short_page_writes_nothing() {
    let (d, b, w) = wired();
    seeded(&b);
    let before = tables(&b);
    b.lock().unwrap().clip.push((0x18, 0x70, 20));
    assert_invalid_data(
        d.set_advanced_dks(34, 1, &[1.6, 3.0, 3.0, 1.6], &[0x1A], &[1, 1, 1, 1]),
        "0x18",
        "0x0070",
    );
    assert_eq!(count(&w, 0x28) + count(&w, 0x22), 0);
    assert_eq!(tables(&b), before);
    assert!(d.read_dks_slots().is_err());
}

#[test]
fn config_with_a_short_page_writes_nothing() {
    for (from, len) in [(0usize, 20u8), (56, 4)] {
        let (d, b, w) = wired();
        seeded(&b);
        let before = tables(&b);
        b.lock().unwrap().clip.push((0x11, from, len));
        assert!(d.set_deadband(&BTreeMap::new(), 0.42, 0.1).is_err(), "page @{from}");
        assert_eq!(count(&w, 0x21), 0, "page @{from}");
        assert_eq!(tables(&b), before);
    }
}

#[test]
fn macro_writes_abort_on_a_short_header_or_body_read() {
    let (d, b, w) = wired();
    let ev = |delay, hid, down| proto::MacroEvent { delay, hid, down };
    d.write_macro(0, &[ev(0, 4, true), ev(5, 4, false)], 0, 1).unwrap();
    let before = b.lock().unwrap().mac.clone();
    // header page, body count, body page: each clipped in turn
    for (from, len) in [(0x70usize, 20u8), (400, 2), (404, 3)] {
        clear(&w);
        b.lock().unwrap().clip = vec![(0x15, from, len)];
        assert!(d.write_macro(1, &[ev(0, 5, true)], 0, 1).is_err(), "clip @{from}");
        assert_eq!(count(&w, 0x25), 0, "clip @{from}: nothing written");
        assert_eq!(b.lock().unwrap().mac, before);
    }
    b.lock().unwrap().clip.clear();
    b.lock().unwrap().trunc = vec![(0x15, 404, 10)];
    clear(&w);
    assert!(d.write_macro(1, &[ev(0, 5, true)], 0, 1).is_err(), "truncated body frame");
    assert_eq!(count(&w, 0x25), 0);
}

#[test]
fn fully_correct_reads_still_succeed_on_both_transports() {
    // wired: 56-byte pages with a short last page (key 8, dks 16, config 8); dongle: 24-byte pages
    for (d, b, w) in [wired(), dongle(true)] {
        seeded(&b);
        let key = b.lock().unwrap().key.clone();
        let dks = b.lock().unwrap().dks.clone();
        assert_eq!(d.read_key_records().unwrap(), pm::parse_key_table(&key).unwrap());
        assert_eq!(d.read_dks_slots().unwrap(), pm::parse_dks_table(&dks).unwrap());
        assert_eq!(d.get_actuation().unwrap().len(), 126);
        d.set_deadband(&BTreeMap::new(), 0.42, 0.1).unwrap();
        assert!(count(&w, 0x21) > 0);
        d.set_key_remap(40, 0x48, 0x40).unwrap();
        let g = b.lock().unwrap();
        assert_eq!(&g.key[..160], &key[..160], "records before the patch are replayed verbatim");
        assert_eq!(&g.key[164..504], &key[164..504], "and so are the ones after it, up to the last written page");
        assert_eq!(&g.key[160..164], &[2, 0x40, 0x48, 0]);
    }
}

// ---- AULA F75 HE: per-slug gating and the dongle's status bytes ----

const F75: [&str; 2] = ["aula-f75-he", "aula-f75-he-24g"];

/// A board as the app builds it (`session::build_driver`), with the given `AETHER_EXPERIMENTAL`.
fn built(slug: &str, experimental: &[&str]) -> (Arc<dyn Driver>, Writes) {
    let board = new_board();
    let link = MockLink::new(move |req| handle(&board, req));
    let writes = link.writes.clone();
    let frame_len = if slug.ends_with("24g") { 32 } else { 64 };
    let spec = aether_device::session::BoardSpec {
        name: "F75".into(),
        vid: 0x38A6,
        pid: 0x2729,
        usage_page: Some(0xFF68),
        protocol: Some("protocol_mini60".into()),
        range: aether_device::win60::LightRange::default(),
        experimental: experimental.iter().map(|s| s.to_string()).collect(),
        mini60: Mini60Profile { slug: Some(slug.into()), frame_len, ..Default::default() },
        lighting_only: false,
        product_strings: Vec::new(),
        sibling_strings: Vec::new(),
        fallback: true,
        keymap_json: None,
    };
    (aether_device::session::build_driver(&spec, Box::new(link)).unwrap(), writes)
}

fn ev(down: bool) -> proto::MacroEvent {
    proto::MacroEvent { delay: 10, hid: 4, down }
}

#[test]
fn f75_unrun_writes_are_refused_with_nothing_on_the_wire() {
    let km = KeymapCtx::default();
    for slug in F75 {
        let (d, w) = built(slug, &["magnet"]);
        assert!(!d.supports("deadband") && !d.supports("macros"), "{slug}");
        for feat in ["lighting", "actuation", "per_key_rgb", "key_remap", "advanced_keys", "socd"] {
            assert!(d.supports(feat), "{slug} {feat}");
        }
        let refused = [
            d.set_deadband(&BTreeMap::new(), 0.2, f64::NAN).err(),
            d.write_macro(0, &[ev(true), ev(false)], 0, 1).err(),
            d.write_macro(0, &[], 0, 1).err(),
            d.bind_macro(34, 0, None, None, &km).err(),
            d.list_macros().err(),
            d.read_macro(0).err(),
            d.send_raw(&[0, 0xAA, 0x21, 0]).err(),
            d.send_raw(&[0, 0xAA, 0x25, 0]).err(),
        ];
        for e in refused {
            assert!(matches!(e, Some(DriverError::Unsupported("deadband" | "macros"))), "{slug}: {e:?}");
        }
        assert!(w.lock().unwrap().is_empty(), "{slug}: a refused write costs zero frames");
    }
}

#[test]
fn f75_flag_turns_the_unrun_writes_on() {
    for slug in F75 {
        let (d, w) = built(slug, &["magnet", "f75"]);
        assert!(d.supports("deadband") && d.supports("macros"), "{slug}");
        d.set_deadband(&BTreeMap::new(), 0.2, f64::NAN).unwrap();
        d.write_macro(0, &[ev(true), ev(false)], 0, 1).unwrap();
        assert!(count(&w, 0x21) > 0 && count(&w, 0x25) > 0, "{slug}");
    }
}

#[test]
fn the_f75_gate_never_applies_to_the_mini() {
    for slug in ["aula-mini60he-pro", "aula-mini60he-pro-24g"] {
        let (d, _) = built(slug, &[]);
        assert!(d.supports("macros") && d.supports("deadband"), "{slug}");
    }
}

/// The offset-0 bytes of the contributor's F75 HE dongle read (tests/fixtures/f75).
fn info_rig(frame_len: usize) -> (Mini60, Writes) {
    let link = MockLink::new(move |req: &[u8]| {
        let f = &req[1..];
        if f.len() < 8 || f[1] != 0x10 {
            return vec![];
        }
        let mut info = vec![0u8; 56];
        info[4..8].copy_from_slice(&[0xA6, 0x38, 0x29, 0x27]);
        info[8..10].copy_from_slice(&[0x55, 0x01]);
        info[16..19].copy_from_slice(&[0x02, 0x64, 0x00]);
        let (len, off) = (f[2] as usize, f[3] as usize);
        let mut rep = f.to_vec();
        rep[0] = pm::REPLY_MAGIC;
        rep[8..8 + len].copy_from_slice(&info[off..off + len]);
        vec![rep]
    });
    let writes = link.writes.clone();
    let mut d = Mini60::new(Box::new(link), Mini60Profile { frame_len, ..Default::default() }).unwrap();
    d.reply_timeout = Duration::from_millis(80);
    (d, writes)
}

#[test]
fn battery_is_read_over_the_dongle_only() {
    let (d, _) = info_rig(pm::FRAME_LEN_WIRELESS);
    let s = d.device_status().unwrap().unwrap();
    assert_eq!((s.battery, s.charging, s.work_mode, s.version.as_str()), (Some(100), false, 2, "1.55"));
    let (d, w) = info_rig(pm::FRAME_LEN);
    assert!(d.device_status().unwrap().is_none());
    assert!(w.lock().unwrap().is_empty(), "wired: not even asked");
}
