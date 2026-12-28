//! WIN 68 HE Max driver against scripted in-memory boards (no hardware). Port of
//! `tests/test_magnet_driver.py`.

use aether_device::{Driver, DriverError, KeyMap, Magnet, MockLink, SocdPair};
use aether_protocol as proto;
use aether_protocol::magnet as pm;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Writes = Arc<Mutex<Vec<Vec<u8>>>>;

fn km() -> KeyMap {
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ui/layouts/aula-win68he-max.json");
    KeyMap::from_json(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn idx(code: &str) -> usize {
    km().index_of_code[code]
}

/// A WIN 68 HE Max that answers read requests the way the fork's reply parsers expect, and
/// applies 0x23 / 0x2C writes to its key table.
struct Board {
    version: Option<(u8, u8, u8)>,
    block: [u8; 36],
    /// Lighting payload `flags..colour slot`; `None` = no lighting reply.
    light: Option<[u8; 7]>,
    light_len: usize,
    props: Option<BTreeMap<u8, BTreeMap<u8, u16>>>,
    silent: bool,
}

impl Default for Board {
    fn default() -> Self {
        let row = BTreeMap::from([
            (pm::PROP_MODE, (pm::TOUCH_FIXED << 4) as u16),
            (pm::PROP_ACTUATION, 2000),
            (pm::PROP_DEAD_TOP, 40),
            (pm::PROP_DEAD_BOTTOM, 50),
        ]);
        Board {
            version: Some((1, 0, 9)),
            block: pm::block_with_palette_slot(&pm::LIGHT_BLOCK, 6, [1, 2, 3]).unwrap(),
            light: Some([0x01, 4, 21, 3, 30, 2, 5]),
            light_len: 44,
            props: Some(pm::KEY_ORDER.iter().map(|&k| (k, row.clone())).collect()),
            silent: false,
        }
    }
}

impl Board {
    fn prop(&self, key: u8, prop: u8) -> u16 {
        self.props.as_ref().unwrap()[&key].get(&prop).copied().unwrap_or(0)
    }

    fn put(&mut self, key: u8, prop: u8, value: u16) {
        self.props.as_mut().unwrap().get_mut(&key).unwrap().insert(prop, value);
    }

    fn answer(&mut self, req: &[u8]) -> Vec<Vec<u8>> {
        let f = &req[1..];
        let (cmd, body) = (f[2], f[4..4 + f[1] as usize].to_vec());
        if self.silent {
            return vec![];
        }
        let reply = |b: Vec<u8>| {
            let mut r = vec![0u8; 64];
            r[0] = 0xDC;
            r[1] = b.len() as u8;
            r[2] = cmd | 0x80;
            r[4..4 + b.len()].copy_from_slice(&b);
            r.insert(0, 0); // with the report id, as hidapi may
            vec![r]
        };
        match cmd {
            pm::CMD_SYS => match (self.version, body[0]) {
                (Some((major, minor, patch)), 0x01) => reply(vec![0, 1, (minor << 4) | patch, major]),
                (Some(_), 0x25) => reply(vec![0, 0x25, 10, 100, 0, 0x48, 0x0D]),
                (Some(_), 0x26) => reply([&[0, 0x26][..], b"WIN 68 HE MAX\0"].concat()),
                _ => vec![],
            },
            pm::CMD_GLOBAL_TRAVEL => reply(vec![0, 0, 0, 0xD0, 0x07, 0, 0, 0, 0]),
            pm::CMD_LIGHTING if body[0] == pm::OP_READ => match self.light {
                Some(l) => {
                    let mut b = [&[0][..], &self.block, &l].concat();
                    b.truncate(self.light_len);
                    reply(b)
                }
                None => vec![],
            },
            pm::CMD_KEY_CONFIG if self.props.is_some() => {
                if body[0] == pm::OP_READ {
                    let mut out = vec![0];
                    for r in body[1..].chunks_exact(4) {
                        let v = if r[0] == 0xFF { 0 } else { self.prop(r[0], r[1]) };
                        out.extend([r[0], r[1], v as u8, (v >> 8) as u8]);
                    }
                    reply(out)
                } else {
                    for r in body[1..].chunks_exact(4) {
                        self.put(r[0], r[1], u16::from_le_bytes([r[2], r[3]]));
                    }
                    vec![]
                }
            }
            pm::CMD_SOCD if self.props.is_some() => {
                for &k in &body[1..3] {
                    // the firmware marks both keys
                    let v = (self.prop(k, pm::PROP_MODE) & 0xF0) | pm::ADV_SOCD as u16;
                    self.put(k, pm::PROP_MODE, v);
                }
                vec![]
            }
            _ => vec![],
        }
    }
}

fn silent() -> (Magnet, Writes) {
    let link = MockLink::new(|_| vec![]);
    let w = link.writes.clone();
    let mut d = Magnet::new(Box::new(link), km());
    d.query_timeout = Duration::from_millis(20);
    (d, w)
}

fn drv(board: Board) -> (Magnet, Writes, Arc<Mutex<Board>>) {
    let board = Arc::new(Mutex::new(board));
    let b = board.clone();
    let link = MockLink::new(move |r| b.lock().unwrap().answer(r));
    let w = link.writes.clone();
    let mut d = Magnet::new(Box::new(link), km());
    d.query_timeout = Duration::from_millis(20);
    (d, w, board)
}

/// The driver after `connect()`, with the connect traffic forgotten.
fn connected(board: Board) -> (Magnet, Writes, Arc<Mutex<Board>>) {
    let (d, w, b) = drv(board);
    d.connect().unwrap();
    w.lock().unwrap().clear();
    (d, w, b)
}

/// Frames without the leading report id, all well formed.
fn frames(w: &Writes) -> Vec<Vec<u8>> {
    w.lock()
        .unwrap()
        .iter()
        .map(|r| {
            assert_eq!((r[0], r.len()), (pm::REPORT_ID, 65));
            assert!(pm::is_valid(&r[1..]));
            r[1..].to_vec()
        })
        .collect()
}
fn n_cmd(w: &Writes, cmd: u8) -> usize {
    frames(w).iter().filter(|f| f[2] == cmd).count()
}
fn op_writes(w: &Writes) -> Vec<Vec<u8>> {
    frames(w).into_iter().filter(|f| f[4] == pm::OP_WRITE).collect()
}

/// (key, property, value) of every 0x23 write frame.
fn records(fs: &[Vec<u8>]) -> Vec<(u8, u8, u16)> {
    fs.iter()
        .filter(|f| f[2] == pm::CMD_KEY_CONFIG && f[4] == pm::OP_WRITE)
        .flat_map(|f| f[5..4 + f[1] as usize].chunks_exact(4).map(|r| (r[0], r[1], u16::from_le_bytes([r[2], r[3]]))).collect::<Vec<_>>())
        .collect()
}

fn light(mode: i64, fg: [i64; 3], brightness: i64, speed: i64) -> proto::Light {
    proto::Light { mode, fg, brightness, speed, power_on: true, ..Default::default() }
}

fn frame(mode: i64, p: pm::LightingParams) -> Vec<u8> {
    pm::build_lighting(mode, &p).unwrap()
}

fn p(brightness: i64, speed: i64) -> pm::LightingParams {
    pm::LightingParams { brightness, speed, ..Default::default() }
}

fn mode_value(touch: i64, adv: i64) -> u16 {
    pm::mode_value(touch, adv) as u16
}

/// Device index -> vendor key id of the keys this board knows.
fn mapped(d: &Magnet) -> BTreeMap<usize, u8> {
    d.key_ids()
}

fn socd(model: i64, key1_hid: i64, key2_hid: i64) -> SocdPair {
    SocdPair { model, key1_hid, key2_hid }
}

#[test]
fn the_layout_maps_all_68_keys() {
    let (d, _) = silent();
    assert_eq!(mapped(&d).values().copied().collect::<BTreeSet<_>>(), pm::KEY_ORDER.into_iter().collect());
}

#[test]
fn only_the_travel_stream_is_behind_the_experimental_flag() {
    let (mut d, w) = silent();
    assert!(!d.experimental);
    for f in ["lighting", "per_key_rgb", "host_effects", "host_stream", "actuation", "actuation_read", "deadband", "socd", "device_info"] {
        assert!(d.supports(f), "{f}");
    }
    assert!(!d.supports("travel_stream"));
    assert!(!d.supports("actuation_readback") && !d.supports("paint_readback"), "typing mode cannot use this board");
    assert!(matches!(d.open_trigger_test(&[1]), Err(DriverError::Unsupported("travel_stream"))));
    assert!(matches!(d.poll_travel(&mut vec![]), Err(DriverError::Unsupported("travel_stream"))));
    assert!(w.lock().unwrap().is_empty(), "nothing is sent while the gate is closed");
    d.experimental = true;
    assert!(d.supports("travel_stream"));
}

#[test]
fn static_colour_is_custom_mode_with_every_key_that_colour() {
    let (d, w) = silent();
    d.set_lighting(&light(21, [10, 20, 30], 3, 2)).unwrap();
    let fs = frames(&w);
    assert_eq!(fs.len(), 1 + 68);
    assert_eq!(fs[0], frame(21, p(3, 2)));
    assert!(fs[1..].iter().all(|f| f[2] == pm::CMD_KEY_RGB && f[6..9] == [10, 20, 30]));
    assert_eq!(fs[1..].iter().map(|f| f[5]).collect::<BTreeSet<_>>(), pm::KEY_ORDER.into_iter().collect());
    assert!(d.lights_on());
}

#[test]
fn lights_off_clears_the_power_flag_whatever_the_mode() {
    let (d, w) = silent();
    d.set_lighting(&light(5, [1, 2, 3], 0, 3)).unwrap();
    d.set_lighting(&proto::Light { power_on: false, ..light(21, [255, 0, 0], 4, 3) }).unwrap();
    let fs = frames(&w);
    assert_eq!(fs.len(), 2);
    for f in &fs {
        assert_eq!(f[2], pm::CMD_LIGHTING);
        assert_eq!(f[4 + 37] & pm::LIGHT_FLAG_POWER, 0);
    }
    assert!(!d.lights_on());
}

#[test]
fn a_mode_byte_outside_the_captured_range_is_refused() {
    let (d, w) = silent();
    for mode in [22, 99, -1] {
        assert!(matches!(d.set_lighting(&light(mode, [255, 0, 0], 4, 4)), Err(DriverError::Unsupported("lighting_mode"))));
    }
    assert!(w.lock().unwrap().is_empty());
}

#[test]
fn firmware_effects_send_their_captured_mode_byte() {
    for (byte, _, _) in pm::LIGHT_EFFECTS {
        let (d, w) = silent();
        d.set_lighting(&proto::Light { direction: 1, ..light(byte.into(), [255, 0, 0], 3, 2) }).unwrap();
        // Red is palette slot 0 of the captured block: effect colour id 1, no palette edit.
        let want = pm::LightingParams { direction: true, color_slot: Some(1), ..p(3, 2) };
        assert_eq!(frames(&w), [frame(byte.into(), want)]);
    }
}

#[test]
fn effect_colour_maps_to_spectrum_or_a_stored_slot() {
    let (d, w) = silent();
    let blue = light(5, [0, 0, 255], 4, 4);
    d.set_lighting(&proto::Light { full_color: 1, ..blue.clone() }).unwrap();
    d.set_lighting(&blue).unwrap(); // blue = slot 3 -> id 4
    d.set_lighting(&proto::Light { mode: 0, ..blue.clone() }).unwrap(); // static: slot 3 as is
    d.set_lighting(&proto::Light { mode: 0, full_color: 1, ..blue }).unwrap();
    let fs = frames(&w);
    assert_eq!([fs[0][4 + 43], fs[1][4 + 43]], [pm::EFFECT_SPECTRUM as u8, 4]);
    assert_eq!([fs[2][4 + 42], fs[3][4 + 42]], [3, pm::STATIC_SPECTRUM as u8]);
    assert!(fs.iter().all(|f| f[5..41] == pm::LIGHT_BLOCK));
}

#[test]
fn a_colour_the_board_does_not_store_rewrites_palette_slot_0() {
    let (d, w) = silent();
    d.set_lighting(&light(7, [10, 20, 30], 4, 4)).unwrap();
    let f = frames(&w)[0].clone();
    assert_eq!(f[4 + 43], 1);
    assert_eq!(f[5..41], pm::block_with_palette_slot(&pm::LIGHT_BLOCK, 0, [10, 20, 30]).unwrap());
    w.lock().unwrap().clear();
    d.set_lighting(&light(7, [10, 20, 30], 4, 4)).unwrap(); // now stored: same frame again
    assert_eq!(frames(&w), [f]);
}

// ---- read-back at connect ----

#[test]
fn connect_sends_only_captured_read_requests() {
    let fix = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/magnet_win68max_tx.txt")).unwrap();
    let captured: BTreeSet<String> = fix
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| l.split_whitespace().collect::<String>().to_lowercase())
        .collect();
    let (d, w, _) = drv(Board::default());
    d.connect().unwrap();
    let fs = frames(&w);
    assert_eq!(fs[0], pm::build_hello().unwrap());
    assert_eq!(fs.len(), 6 + 4 * 5);
    assert!(fs.iter().all(|f| captured.contains(&f.iter().map(|b| format!("{b:02x}")).collect::<String>())));
    let info = d.info();
    assert_eq!(info.protocol_version.as_deref(), Some("1.0.9"));
    assert_eq!(info.name, "WIN 68 HE MAX");
    assert_eq!(info.travel_limits.unwrap().max_mm, 3.4);
    assert!(info.state_read);
    assert_eq!(d.device_info().unwrap(), Some((Some("WIN 68 HE MAX".into()), Some("1.0.9".into()))));
}

#[test]
fn lighting_write_echoes_the_boards_palette_sleep_and_slots() {
    let (d, w, board) = connected(Board::default());
    let block = board.lock().unwrap().block;
    d.set_lighting(&light(21, [10, 20, 30], 3, 2)).unwrap();
    let want = pm::LightingParams { block: Some(block), sleep_min: Some(30), static_mode: 2, color_slot: Some(5), ..p(3, 2) };
    assert_eq!(frames(&w)[0], frame(21, want));
    w.lock().unwrap().clear();
    d.set_lighting(&proto::Light { power_on: false, ..light(21, [1, 1, 1], 3, 2) }).unwrap();
    let off = frames(&w);
    assert_eq!(off.len(), 1);
    assert_eq!((&off[0][5..41], off[0][4 + 41], off[0][4 + 37] & pm::LIGHT_FLAG_POWER), (&block[..], 30, 0));
    w.lock().unwrap().clear();
    d.set_per_key_rgb(&BTreeMap::from([(idx("W") as i64, [1, 2, 3])]), 4, 4).unwrap();
    assert_eq!(frames(&w)[0][4 + 41], 30);
    w.lock().unwrap().clear();
    d.begin_host_stream().unwrap();
    assert_eq!(frames(&w)[0][5..41], block);
}

#[test]
fn no_usable_lighting_reply_falls_back_to_the_captured_frame() {
    for board in [
        Board { light: None, ..Default::default() },
        Board { light_len: 30, ..Default::default() },
        Board { version: None, light: None, props: None, ..Default::default() },
    ] {
        let (d, w, _) = connected(board);
        d.set_lighting(&light(21, [10, 20, 30], 3, 2)).unwrap();
        assert_eq!(frames(&w)[0], frame(21, p(3, 2)));
    }
}

#[test]
fn a_board_with_a_43_byte_lighting_state_gets_43_byte_writes() {
    let (d, w, _) = connected(Board { light_len: 43, ..Default::default() });
    d.set_lighting(&light(3, [255, 0, 0], 4, 4)).unwrap();
    let fs = frames(&w);
    assert_eq!(fs.len(), 1);
    assert_eq!((fs[0][1], fs[0][4 + 39], fs[0][4 + 41]), (43, 3, 30));
}

#[test]
fn effect_colour_is_remembered_for_the_next_write() {
    let (d, w, _) = connected(Board::default());
    d.set_lighting(&light(5, [0, 0, 255], 4, 4)).unwrap(); // slot 3 -> effect colour 4
    w.lock().unwrap().clear();
    d.begin_host_stream().unwrap();
    assert_eq!(frames(&w)[0][4 + 43], 4);
}

#[test]
fn per_key_paint_writes_only_the_listed_keys() {
    let (d, w) = silent();
    let colors = BTreeMap::from([(idx("W") as i64, [257i64, 2, 3]), (9999, [1, 1, 1])]);
    d.set_per_key_rgb(&colors, 9, -1).unwrap();
    assert_eq!(frames(&w), [frame(21, p(4, 0)), pm::build_key_rgb(0x1A, 1, 2, 3).unwrap()]);
    w.lock().unwrap().clear();
    assert!(d.set_per_key_rgb(&BTreeMap::from([(9999, [1, 1, 1])]), 4, 4).is_err());
    assert!(w.lock().unwrap().is_empty());
}

#[test]
fn the_effect_stream_sends_only_changed_keys_14_to_a_frame() {
    let (d, w) = silent();
    let a = idx("A") as i64;
    d.begin_host_stream().unwrap();
    d.stream_frame(&BTreeMap::from([(a, [9, 9, 9])]), false).unwrap();
    assert_eq!(w.lock().unwrap().len(), 1 + 5, "mode + 68 keys, 14 to a frame");
    let keys: Vec<u8> = frames(&w)[1..].iter().flat_map(|f| f[5..4 + f[1] as usize].iter().step_by(4).copied().collect::<Vec<_>>()).collect();
    assert_eq!(keys.len(), 68);
    assert_eq!(keys.into_iter().collect::<BTreeSet<_>>(), pm::KEY_ORDER.into_iter().collect());
    w.lock().unwrap().clear();
    d.stream_frame(&BTreeMap::from([(a, [9, 9, 9])]), false).unwrap();
    assert!(w.lock().unwrap().is_empty(), "nothing changed");
    d.stream_frame(&BTreeMap::from([(a, [0, 0, 9])]), false).unwrap();
    assert_eq!(frames(&w), [pm::build_key_rgb(0x04, 0, 0, 9).unwrap()]);
    w.lock().unwrap().clear();
    d.stream_frame(&BTreeMap::from([(a, [0, 0, 9])]), true).unwrap();
    assert_eq!(w.lock().unwrap().len(), 5);
    d.begin_host_stream().unwrap(); // forgets what was sent
    w.lock().unwrap().clear();
    d.stream_frame(&BTreeMap::new(), false).unwrap();
    assert_eq!(n_cmd(&w, pm::CMD_KEY_RGB), 5);
}

// ---- actuation / dead band / SOCD ----

#[test]
fn key_writes_refuse_without_traffic_when_the_key_table_was_never_read() {
    for board in [
        Board { props: None, ..Default::default() },
        Board { version: None, light: None, props: None, ..Default::default() },
    ] {
        let (d, w, _) = connected(board);
        let k = idx("W");
        assert!(matches!(d.set_actuation(&[k], 0, 1.5, None, None), Err(DriverError::Failed(_))));
        assert!(matches!(d.set_deadband(&BTreeMap::from([(k, (4, 5))]), 0.04, 0.05), Err(DriverError::Failed(_))));
        assert!(matches!(d.set_socd(&[socd(1, 4, 7)]), Err(DriverError::Failed(_))));
        assert!(matches!(d.set_socd(&[]), Err(DriverError::Failed(_))));
        assert!(w.lock().unwrap().is_empty());
    }
}

#[test]
fn a_silent_board_connects_quickly_and_reads_nothing() {
    let (d, w, _) = drv(Board { silent: true, ..Default::default() });
    d.connect().unwrap();
    assert_eq!(frames(&w).iter().map(|f| f[2]).collect::<Vec<_>>(), [pm::CMD_HELLO, pm::CMD_SYS]);
    assert!(!d.info().state_read);
}

#[test]
fn a_reconnect_forgets_what_was_read() {
    let (d, _, board) = connected(Board::default());
    board.lock().unwrap().silent = true;
    d.connect().unwrap();
    assert!(!d.info().state_read);
    assert!(d.set_actuation(&[idx("W")], 0, 1.5, None, None).is_err());
}

#[test]
fn actuation_write_keeps_the_advanced_key_nibble() {
    let mut b = Board::default();
    b.put(0x1A, pm::PROP_MODE, mode_value(pm::TOUCH_FIXED, pm::ADV_SOCD));
    let (d, w, board) = connected(b);
    d.set_actuation(&[idx("W"), idx("A")], 12, 0.8, Some(0.1), Some(0.2)).unwrap();
    let recs = records(&frames(&w));
    for want in [
        (0x1A, pm::PROP_MODE, mode_value(pm::TOUCH_RAPID, pm::ADV_SOCD)),
        (0x04, pm::PROP_MODE, mode_value(pm::TOUCH_RAPID, pm::ADV_NONE)),
        (0x1A, pm::PROP_ACTUATION, 800),
        (0x1A, pm::PROP_ACTUATION_2, 800),
        (0x1A, pm::PROP_RT_PRESS, 100),
        (0x1A, pm::PROP_RT_RELEASE, 200),
        (0x1A, pm::PROP_DEAD_TOP, 790),
    ] {
        assert!(recs.contains(&want), "{want:?}");
    }
    assert_eq!(board.lock().unwrap().prop(0x1A, pm::PROP_MODE) & 0x0F, pm::ADV_SOCD as u16);
}

#[test]
fn fixed_mode_leaves_the_stored_rt_pair_and_dead_band_alone() {
    let (d, w, _) = connected(Board::default());
    d.set_actuation(&[idx("W")], 0, 1.5, None, None).unwrap();
    assert_eq!(records(&frames(&w)), [
        (0x1A, pm::PROP_MODE, mode_value(pm::TOUCH_FIXED, 0)),
        (0x1A, pm::PROP_ACTUATION, 1500),
        (0x1A, pm::PROP_ACTUATION_2, 1500),
    ]);
    assert!(d.set_actuation(&[9999], 0, 1.7, None, None).is_err());
    assert!(d.set_actuation(&[idx("W")], 2, 1.7, None, None).is_err(), "unknown trigger mode");
}

#[test]
fn leaving_standard_rt_restores_the_users_dead_band() {
    let (d, _, board) = connected(Board::default());
    let w = idx("W");
    let prop = |p| board.lock().unwrap().prop(0x1A, p);
    d.set_actuation(&[w], 12, 1.0, Some(0.1), Some(0.1)).unwrap();
    assert_eq!(prop(pm::PROP_DEAD_TOP), 990);
    d.set_deadband(&BTreeMap::from([(w, (30, 60))]), 0.3, 0.6).unwrap(); // while pinned
    assert_eq!((prop(pm::PROP_DEAD_TOP), prop(pm::PROP_DEAD_BOTTOM)), (990, 600));
    d.set_actuation(&[w], 13, 1.0, Some(0.1), Some(0.1)).unwrap(); // Continuous: the user's value
    assert_eq!(prop(pm::PROP_DEAD_TOP), 300);
    d.set_actuation(&[w], 12, 1.0, Some(0.1), Some(0.1)).unwrap();
    d.set_actuation(&[w], 0, 1.0, None, None).unwrap(); // back to fixed: restored too
    assert_eq!(prop(pm::PROP_DEAD_TOP), 300);
}

#[test]
fn a_key_found_in_standard_rt_at_connect_is_unpinned_with_the_default() {
    let mut b = Board::default();
    b.put(0x1A, pm::PROP_MODE, mode_value(pm::TOUCH_RAPID, 0));
    b.put(0x1A, pm::PROP_ACTUATION, 1000);
    b.put(0x1A, pm::PROP_DEAD_TOP, 990);
    let (d, _, board) = connected(b);
    d.set_actuation(&[idx("W")], 13, 1.0, Some(0.1), Some(0.1)).unwrap();
    let b = board.lock().unwrap();
    assert_eq!(b.prop(0x1A, pm::PROP_DEAD_TOP), pm::DEAD_DEFAULT_UM as u16);
    assert_eq!(b.prop(0x1A, pm::PROP_DEAD_BOTTOM), 50, "as the board had it");
}

#[test]
fn actuation_is_clamped_to_the_travel_limits_the_board_reported() {
    // The fake reports 0.10..3.40 mm.
    let (d, _, board) = connected(Board::default());
    d.set_actuation(&[idx("W")], 0, 9.0, None, None).unwrap();
    assert_eq!(board.lock().unwrap().prop(0x1A, pm::PROP_ACTUATION), 3400);
}

#[test]
fn dead_band_write() {
    let (d, w, _) = connected(Board::default());
    d.set_deadband(&BTreeMap::from([(idx("W"), (4, 5)), (idx("A"), (0, 500))]), 0.0, 0.0).unwrap();
    assert_eq!(records(&frames(&w)), [
        (0x1A, pm::PROP_DEAD_TOP, 40), (0x1A, pm::PROP_DEAD_BOTTOM, 50),
        (0x04, pm::PROP_DEAD_TOP, 0), (0x04, pm::PROP_DEAD_BOTTOM, 1000),
    ]);
    assert!(d.set_deadband(&BTreeMap::from([(9999, (4, 5))]), 0.0, 0.0).is_err());
}

#[test]
fn read_actuation_reports_what_the_board_holds() {
    let mut b = Board::default();
    b.put(0x1A, pm::PROP_ACTUATION, 1250);
    b.put(0x04, pm::PROP_MODE, mode_value(pm::TOUCH_GLOBAL, 0)); // follows the board-wide 2.00 mm
    b.put(0x04, pm::PROP_ACTUATION, 700);
    let (d, _, board) = connected(b);
    let got = d.read_actuation(&km()).unwrap();
    assert_eq!(got.len(), 68);
    assert_eq!((got[&idx("W")], got[&idx("A")], got[&idx("Escape")]), (1.25, 2.0, 2.0));
    board.lock().unwrap().silent = true;
    assert!(matches!(d.read_actuation(&km()), Err(DriverError::Failed(_))));
}

#[test]
fn socd_writes_the_corrected_frame_for_every_model() {
    for model in 1..=4 {
        let (d, w, _) = connected(Board::default());
        d.set_socd(&[socd(model, 4, 7)]).unwrap();
        let writes = op_writes(&w);
        assert_eq!(writes, [pm::build_socd(4, 7, model, &Default::default()).unwrap()]);
        assert_eq!(writes[0][4..15], [1, 4, 7, 0, 0, 0, 0, 0, model as u8 - 1, 0, 0]);
    }
}

#[test]
fn socd_clears_the_pairs_the_board_holds_before_applying() {
    let mut b = Board::default();
    for k in [0x1A, 0x16] {
        // W/S paired by the vendor driver
        b.put(k, pm::PROP_MODE, mode_value(pm::TOUCH_RAPID, pm::ADV_SOCD));
    }
    let (d, w, board) = connected(b);
    d.set_socd(&[socd(4, 4, 7)]).unwrap();
    let writes = op_writes(&w);
    let mut cleared = records(&writes[..writes.len() - 1]);
    cleared.sort();
    let rapid = mode_value(pm::TOUCH_RAPID, 0);
    assert_eq!(cleared, [(0x16, pm::PROP_MODE, rapid), (0x1A, pm::PROP_MODE, rapid)]);
    assert_eq!(writes.last().unwrap(), &pm::build_socd(4, 7, 4, &Default::default()).unwrap());
    w.lock().unwrap().clear();
    d.set_socd(&[]).unwrap(); // an empty list only clears
    let mut keys: Vec<u8> = records(&op_writes(&w)).iter().map(|r| r.0).collect();
    keys.sort();
    assert_eq!(keys, [4, 7]);
    let b = board.lock().unwrap();
    assert!(pm::KEY_ORDER.iter().all(|&k| b.prop(k, pm::PROP_MODE) & 0x0F == 0));
}

#[test]
fn an_invalid_socd_pair_writes_nothing() {
    for bad in [socd(0, 4, 7), socd(5, 4, 7), socd(1, 4, 4), socd(1, 4, 0x3A), socd(1, 4 + 256, 7)] {
        let (d, w, _) = connected(Board::default());
        assert!(d.set_socd(&[socd(1, 0x1A, 0x16), bad]).is_err(), "{bad:?}");
        assert!(w.lock().unwrap().is_empty(), "{bad:?}");
    }
}

#[test]
fn socd_is_refused_on_a_protocol_older_than_1_0_7() {
    let (d, w, _) = connected(Board { version: Some((1, 0, 6)), ..Default::default() });
    assert!(d.set_socd(&[socd(1, 4, 7)]).is_err());
    assert!(w.lock().unwrap().is_empty());
}

// ---- live travel (experimental) ----

/// A board that answers the depth-matrix request with `depth_um[index]` micrometres.
fn matrix_board(depth: Arc<Mutex<BTreeMap<usize, u16>>>) -> (Magnet, Writes) {
    let link = MockLink::new(move |req| {
        let f = &req[1..];
        if f[2] != pm::CMD_TRAVEL_MATRIX || f[4] != 0x02 {
            return vec![];
        }
        let half = f[5] as usize;
        let mut data = vec![0u8; 192];
        data[0] = 0x5C;
        data[2] = pm::TRAVEL_REPLY_CMD;
        data[5] = 0x02;
        let d = depth.lock().unwrap();
        for i in 0..63 {
            let um = d.get(&((half - 1) * 63 + i)).copied().unwrap_or(0);
            data[6 + 2 * i] = (um & 0xFF) as u8;
            data[7 + 2 * i] = (um >> 8) as u8;
        }
        data.chunks(64).map(|c| c.to_vec()).collect()
    });
    let w = link.writes.clone();
    let mut d = Magnet::new(Box::new(link), km());
    d.experimental = true;
    (d, w)
}

#[test]
fn live_travel_emits_changes_and_explicit_releases() {
    let km = km();
    let (idx, _) = km
        .keys
        .iter()
        .find(|k| k.index < 126 && k.index >= 63 && pm::KEY_ORDER.contains(&(k.hid as u8)))
        .map(|k| (k.index, k.hid))
        .unwrap(); // lives in the SECOND half of the matrix
    let depth = Arc::new(Mutex::new(BTreeMap::new()));
    let (d, w) = matrix_board(depth.clone());
    d.open_trigger_test(&[]).unwrap();
    let mut out = Vec::new();
    assert!(d.poll_travel(&mut out).unwrap());
    assert!(out.is_empty(), "nothing is down");
    assert_eq!(n_cmd(&w, pm::CMD_TRAVEL_MATRIX), 2, "one request per half");
    depth.lock().unwrap().insert(idx, 1500);
    d.poll_travel(&mut out).unwrap();
    assert_eq!(out, vec![(idx, 1.5)]);
    out.clear();
    d.poll_travel(&mut out).unwrap();
    assert!(out.is_empty(), "an unchanged depth is not re-emitted");
    depth.lock().unwrap().insert(idx, 40); // under the 0.05 mm noise floor = released
    d.poll_travel(&mut out).unwrap();
    assert_eq!(out, vec![(idx, 0.0)]);
    out.clear();
    depth.lock().unwrap().insert(idx, 2000);
    d.poll_travel(&mut out).unwrap();
    out.clear();
    d.close_trigger_test().unwrap();
    depth.lock().unwrap().insert(idx, 1000);
    d.poll_travel(&mut out).unwrap();
    assert_eq!(out, vec![(idx, 1.0)], "closing forgets the held depth");
}

#[test]
fn live_travel_honours_the_requested_indices() {
    let km = km();
    let mut ks = km.keys.iter().filter(|k| k.index < 126).map(|k| k.index);
    let (a, b) = (ks.next().unwrap(), ks.next().unwrap());
    let depth = Arc::new(Mutex::new(BTreeMap::from([(a, 1000u16), (b, 1200u16)])));
    let (d, _) = matrix_board(depth);
    d.open_trigger_test(&[a]).unwrap();
    let mut out = Vec::new();
    d.poll_travel(&mut out).unwrap();
    assert_eq!(out, vec![(a, 1.0)]);
}

#[test]
fn a_silent_board_reads_as_nothing() {
    let (mut d, _) = silent();
    d.experimental = true;
    let mut out = Vec::new();
    assert!(!d.poll_travel(&mut out).unwrap(), "no reply within the window");
    assert!(out.is_empty());
}

#[test]
fn the_registry_effect_table_matches_the_protocol_table() {
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/board_registry.json");
    let reg: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
    let board = reg["boards"].as_array().unwrap().iter().find(|b| b["slug"] == "aula-win68he-max").unwrap();
    let modes = board["lighting"]["modes"].as_array().unwrap();
    for (byte, id, name) in pm::LIGHT_EFFECTS {
        let m = modes.iter().find(|m| m["id"] == id).unwrap_or_else(|| panic!("{id} not listed"));
        assert_eq!((m["byte"].as_u64(), m["name"].as_str()), (Some(byte.into()), Some(name)));
        assert_eq!(m["nameUnverified"], true);
    }
}
