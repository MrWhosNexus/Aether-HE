//! Port of `tests/test_protocol_magnet.py`: the builders against the frames the vendor driver
//! really sent to a WIN 68 HE Max (`tests/fixtures/magnet_win68max_tx.txt`, issue #7), plus the
//! community-tested builders and reply parsers.

use aether_protocol::magnet as pm;
use std::collections::{BTreeMap, BTreeSet};

fn frames() -> Vec<Vec<u8>> {
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/magnet_win68max_tx.txt");
    std::fs::read_to_string(p)
        .unwrap()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let hex: String = l.split_whitespace().collect();
            (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
        })
        .collect()
}

fn of(cmd: u8, len: Option<u8>) -> Vec<Vec<u8>> {
    frames().into_iter().filter(|f| f[2] == cmd && len.is_none_or(|n| f[1] == n)).collect()
}

fn key_order() -> Vec<i64> {
    pm::KEY_ORDER.iter().map(|&k| i64::from(k)).collect()
}

fn light(mode: i64, p: pm::LightingParams) -> Vec<u8> {
    pm::build_lighting(mode, &p).unwrap()
}

#[test]
fn the_fixture_is_the_full_capture_and_every_checksum_matches() {
    let fs = frames();
    assert_eq!(fs.len(), 344);
    for f in &fs {
        assert_eq!(f.len(), 64);
        assert_eq!(pm::checksum(f).unwrap(), f[3]);
        assert!(pm::is_valid(f));
    }
}

#[test]
fn lighting_writes_rebuild_byte_for_byte() {
    let writes = of(pm::CMD_LIGHTING, Some(44));
    assert_eq!(writes.len(), 59);
    let (mut bri, mut spd, mut modes, mut sleeps) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    for f in &writes {
        let p = &f[4..48];
        assert_eq!(p[0], pm::OP_WRITE);
        assert_eq!(p[1..37], pm::LIGHT_BLOCK);
        assert_eq!(p[37] & !(pm::LIGHT_FLAG_POWER | pm::LIGHT_FLAG_DIRECTION), 0);
        let got = light(i64::from(p[39]), pm::LightingParams {
            brightness: i64::from(p[38]),
            speed: i64::from(p[40]),
            power: p[37] & pm::LIGHT_FLAG_POWER != 0,
            direction: p[37] & pm::LIGHT_FLAG_DIRECTION != 0,
            sleep_min: Some(i64::from(p[41])),
            static_mode: i64::from(p[42]),
            color_slot: Some(i64::from(p[43])),
            ..Default::default()
        });
        assert_eq!(&got, f);
        bri.insert(p[38]);
        spd.insert(p[40]);
        modes.insert(p[39]);
        sleeps.insert(p[41]);
    }
    assert_eq!(bri, BTreeSet::from([0, 1, 2, 3, 4]));
    assert_eq!(spd, BTreeSet::from([0, 1, 2, 3, 4]));
    assert_eq!(modes, (0..22).collect());
    assert!(sleeps.is_superset(&BTreeSet::from([1, 2, 3, 5, 10, 120])));
}

#[test]
fn key_colour_and_read_requests_rebuild() {
    let writes = of(pm::CMD_KEY_RGB, Some(5));
    assert_eq!(writes.len(), 135);
    for f in &writes {
        let got = pm::build_key_rgb(f[5].into(), f[6].into(), f[7].into(), f[8].into()).unwrap();
        assert_eq!(&got, f);
        assert!(pm::KEY_ORDER.contains(&f[5]));
    }
    let reads = of(pm::CMD_KEY_CONFIG, None);
    assert_eq!(reads.len(), 26 * 5);
    for prop in 0..26 {
        let i = prop as usize * 5;
        assert_eq!(pm::build_key_config_read(prop, &key_order()).unwrap(), reads[i..i + 5]);
    }
    assert_eq!(pm::build_key_rgb_read(&key_order()).unwrap(), of(pm::CMD_KEY_RGB, Some(57)));
    let fs = frames();
    assert!(fs.contains(&pm::build_hello().unwrap()));
    for sub in [0x01, 0x21, 0x22, 0x25, 0x26, 0x76] {
        assert!(fs.contains(&pm::build_sys_query(sub).unwrap()));
    }
    assert!(fs.contains(&pm::build_lighting_read().unwrap()));
    assert!(fs.contains(&pm::build_ambient_read().unwrap()));
    assert!(fs.contains(&pm::build_global_travel_read().unwrap()));
    for page in 0..3 {
        assert!(fs.contains(&pm::build_hid_matrix_read(page).unwrap()));
    }
}

fn adv0() -> BTreeMap<i64, i64> {
    BTreeMap::from([(0x04, 0), (0x07, 0), (0x1A, 0)])
}

fn records(keys: &[i64], mm: f64, adv: &BTreeMap<i64, i64>, p: pm::ActuationParams) -> Vec<(i64, i64, i64)> {
    pm::actuation_records(keys, mm, adv, &BTreeMap::new(), &p).unwrap()
}

fn prop(p: u8) -> i64 {
    i64::from(p)
}

#[test]
fn key_config_write_frames() {
    let recs = records(&[0x04, 0x07], 1.5, &adv0(), Default::default());
    let fs = pm::build_key_config_write(&recs).unwrap();
    assert_eq!(fs.len(), 1);
    assert!(pm::is_valid(&fs[0]));
    let p = &fs[0][4..4 + fs[0][1] as usize];
    assert_eq!((p[0], p.len()), (pm::OP_WRITE, 1 + 4 * 6));
    assert_eq!(p[1..5], [0x04, pm::PROP_MODE, (pm::TOUCH_FIXED << 4) as u8, 0]);
    assert_eq!(p[5..9], [0x04, pm::PROP_ACTUATION, (1500 & 0xFF) as u8, (1500 >> 8) as u8]);
    let many = pm::build_key_config_write(&[(1, 4, 100); 30]).unwrap();
    assert_eq!(many.iter().map(|f| f[1]).collect::<Vec<_>>(), [57, 57, 9]);
}

#[test]
fn actuation_is_clamped_and_keeps_the_advanced_key_nibble() {
    let (lo, hi) = (pm::TRAVEL_MIN_MM, pm::TRAVEL_MAX_MM);
    assert_eq!((pm::mm_to_um(0.01, lo, hi), pm::mm_to_um(9.0, lo, hi), pm::mm_to_um(9.0, 0.1, 3.3)), (100, 3400, 3300));
    let adv = BTreeMap::from([(0x04, pm::ADV_SOCD), (0x07, 6)]);
    let recs = records(&[0x04, 0x07], 1.5, &adv, Default::default());
    assert!(recs.contains(&(0x04, prop(pm::PROP_MODE), (pm::TOUCH_FIXED << 4) | 8)));
    assert!(recs.contains(&(0x07, prop(pm::PROP_MODE), (pm::TOUCH_FIXED << 4) | 6)));
    let none = BTreeMap::new();
    let missing = pm::actuation_records(&[0x04], 1.5, &none, &BTreeMap::new(), &Default::default());
    assert!(matches!(missing, Err(pm::MagnetError::Key(_))));
    let bad = pm::ActuationParams { mode: 2, ..Default::default() };
    assert!(matches!(pm::actuation_records(&[0x04], 1.5, &adv0(), &BTreeMap::new(), &bad), Err(pm::MagnetError::Value(_))));
}

#[test]
fn rapid_trigger_and_dead_band_records() {
    let p = pm::ActuationParams { mode: pm::MODE_RT_STANDARD, press_mm: Some(0.1), release_mm: Some(0.2), ..Default::default() };
    let recs = records(&[0x1A], 0.8, &adv0(), p);
    assert!(recs.contains(&(0x1A, prop(pm::PROP_MODE), pm::TOUCH_RAPID << 4)));
    assert!(recs.contains(&(0x1A, prop(pm::PROP_RT_PRESS), 100)));
    assert!(recs.contains(&(0x1A, prop(pm::PROP_RT_RELEASE), 200)));
    assert!(recs.contains(&(0x1A, prop(pm::PROP_DEAD_TOP), 790)), "Standard RT pins the press dead band");
    assert!(!recs.iter().any(|r| r.1 == prop(pm::PROP_DEAD_BOTTOM)));
    assert_eq!((pm::standard_rt_dead_um(100), pm::standard_rt_dead_um(50), pm::standard_rt_dead_um(3400)), (90, 50, 3390));
    let dead = BTreeMap::from([(0x1A, (150, 2000))]);
    for mode in [pm::MODE_RT_CONTINUOUS, pm::MODE_FIXED] {
        let p = pm::ActuationParams { mode, ..Default::default() };
        let recs = pm::actuation_records(&[0x1A], 0.8, &adv0(), &dead, &p).unwrap();
        assert!(recs.contains(&(0x1A, prop(pm::PROP_DEAD_TOP), 150)));
        assert!(recs.contains(&(0x1A, prop(pm::PROP_DEAD_BOTTOM), 1000)));
    }
    let used: BTreeSet<i64> = records(&[0x1A], 0.8, &adv0(), Default::default()).iter().map(|r| r.1).collect();
    assert_eq!(used, BTreeSet::from([prop(pm::PROP_MODE), prop(pm::PROP_ACTUATION), prop(pm::PROP_ACTUATION_2)]));
    let got = pm::deadband_records(&[(0x04, (40, 50)), (0x07, (40, 50))], &BTreeSet::from([0x07]));
    assert_eq!(got, [(0x04, prop(pm::PROP_DEAD_TOP), 40), (0x04, prop(pm::PROP_DEAD_BOTTOM), 50), (0x07, prop(pm::PROP_DEAD_BOTTOM), 50)]);
}

#[test]
fn batched_key_colour_frames() {
    let recs: Vec<(i64, [i64; 3])> = pm::KEY_ORDER.iter().enumerate().map(|(i, &k)| (k.into(), [i as i64, 2, 3])).collect();
    let fs = pm::build_key_rgb_batch(&recs).unwrap();
    assert_eq!(fs.iter().map(|f| f[1]).collect::<Vec<_>>(), [57, 57, 57, 57, 1 + 4 * 12]);
    assert!(fs.iter().all(|f| pm::is_valid(f) && f[2] == pm::CMD_KEY_RGB && f[4] == pm::OP_WRITE));
    assert_eq!(fs[0][5..9], [pm::KEY_ORDER[0], 0, 2, 3]);
    assert!(fs[4][4 + 49..].iter().all(|&b| b == 0xFF));
    assert_eq!(pm::build_key_rgb_batch(&[(0x04, [9, 8, 7])]).unwrap(), [pm::build_key_rgb(0x04, 9, 8, 7).unwrap()]);
}

#[test]
fn palette_and_lighting_state() {
    assert_eq!(pm::palette_from_block(&pm::LIGHT_BLOCK),
               [[255, 0, 0], [0, 255, 0], [127, 127, 0], [0, 0, 255], [127, 0, 127], [0, 127, 127], [127, 127, 127]]);
    let blk = pm::block_with_palette_slot(&pm::LIGHT_BLOCK, 3, [1, 2, 3]).unwrap();
    assert_eq!(pm::palette_from_block(&blk)[3], [1, 2, 3]);
    assert_eq!(blk[16..20], [3, 2, 1, 0xFF]);
    assert_eq!((&blk[..16], &blk[20..]), (&pm::LIGHT_BLOCK[..16], &pm::LIGHT_BLOCK[20..]));
    assert!(pm::block_with_palette_slot(&pm::LIGHT_BLOCK, 7, [1, 2, 3]).is_err());
    let f = light(21, Default::default());
    assert_eq!((f[4 + 41], &f[5..41]), (2, &pm::LIGHT_BLOCK[..]));
    let f = light(7, pm::LightingParams { block: Some(blk), sleep_min: Some(30), static_mode: 3, color_slot: Some(5), ..Default::default() });
    assert_eq!((&f[5..41], f[4 + 39], &f[4 + 41..4 + 44]), (&blk[..], 7, &[30, 3, 5][..]));
    assert_eq!(light(7, pm::LightingParams { color_slot: None, ..Default::default() })[1], 43);
}

#[test]
fn every_firmware_effect_builds_with_its_captured_mode_byte() {
    let captured: BTreeSet<u8> = of(pm::CMD_LIGHTING, Some(44)).iter().map(|f| f[4 + 39]).collect();
    assert_eq!(pm::LIGHT_EFFECTS.map(|e| e.0).to_vec(), (1..21).collect::<Vec<u8>>());
    assert_eq!(pm::LIGHT_EFFECTS.iter().map(|e| e.1).collect::<BTreeSet<_>>().len(), 20);
    for (byte, _, _) in pm::LIGHT_EFFECTS {
        assert!(captured.contains(&byte));
        assert_eq!(light(byte.into(), Default::default())[4 + 39], byte);
    }
}

fn reply(cmd: u8, body: &[u8], magic: u8) -> Vec<u8> {
    let mut r = vec![0u8; 64];
    r[0] = magic;
    r[1] = body.len() as u8;
    r[2] = cmd | 0x80;
    r[4..4 + body.len()].copy_from_slice(body);
    r
}

#[test]
fn reply_parsers() {
    let r = reply(pm::CMD_LIGHTING, &[0, 1, 2], 0xDC);
    assert_eq!(pm::reply_body(&r, pm::CMD_LIGHTING), Some(vec![0, 1, 2]));
    let mut with_id = vec![0];
    with_id.extend(&r);
    assert_eq!(pm::reply_body(&with_id, pm::CMD_LIGHTING), Some(vec![0, 1, 2]));
    assert_eq!(pm::reply_body(&reply(pm::CMD_LIGHTING, &[0, 1], 0x5C), pm::CMD_LIGHTING), Some(vec![0, 1]));
    assert_eq!(pm::reply_body(&r, pm::CMD_KEY_CONFIG), None);
    assert_eq!(pm::reply_body(&reply(pm::CMD_LIGHTING, &[0], 0xAA), pm::CMD_LIGHTING), None);
    assert_eq!(pm::reply_body(&[], pm::CMD_LIGHTING), None);
    let mut bad = r.clone();
    bad[1] = 61;
    assert_eq!(pm::reply_body(&bad, pm::CMD_LIGHTING), None);

    let body = [0, 0x04, 8, 0x28, 0, 0x07, 8, 0x10, 0, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0];
    assert_eq!(pm::parse_key_config_reply(&body), [(0x04, 8, 0x28), (0x07, 8, 0x10)]);
    assert_eq!(pm::split_mode(0x28), (pm::TOUCH_RAPID, pm::ADV_SOCD));
    assert_eq!(pm::mode_value(pm::TOUCH_RAPID, pm::ADV_SOCD), 0x28);

    assert_eq!(pm::parse_version(&[0, 1, 0x09, 0x01]), Some((1, 0, 9)));
    assert_eq!(pm::parse_version(&[0, 2, 0x09, 0x01]), None);
    let lim = pm::parse_travel_limits(&[0, 0x25, 10, 100, 0, 0x48, 0x0D]).unwrap();
    assert_eq!((lim.precision_mm, lim.min_mm, lim.max_mm), (0.01, 0.1, 3.4));
    assert_eq!(pm::parse_travel_limits(&[0, 0x25, 10, 0, 0, 0, 0]), None);
    let mut name = vec![0, 0x26];
    name.extend(b"WIN 68 HE MAX\0\0");
    assert_eq!(pm::parse_device_name(&name).as_deref(), Some("WIN 68 HE MAX"));

    let blk = pm::block_with_palette_slot(&pm::LIGHT_BLOCK, 2, [5, 6, 7]).unwrap();
    let mut body = vec![0];
    body.extend(blk);
    body.extend([0x03, 4, 9, 2, 30, 3, 5]);
    let st = pm::parse_lighting_reply(&body).unwrap();
    assert!(st.block == blk && st.power && st.direction);
    assert_eq!((st.brightness, st.mode, st.speed), (4, 9, 2));
    assert_eq!((st.sleep_min, st.static_mode, st.color_slot), (30, 3, Some(5)));
    assert_eq!(pm::parse_lighting_reply(&body[..43]).unwrap().color_slot, None);
    assert_eq!(pm::parse_lighting_reply(&body[..42]), None);
}

#[test]
fn socd_frames() {
    let socd = |m, o: pm::SocdOptions| pm::build_socd(0x04, 0x07, m, &o).map(|f| f[4..15].to_vec());
    for m in 1..=4 {
        assert_eq!(socd(m, Default::default()).unwrap(), [1, 4, 7, 0, 0, 0, 0, 0, m as u8 - 1, 0, 0]);
    }
    let v = pm::SocdOptions { bind: 1, delay_ms: 10, ..Default::default() };
    assert_eq!(socd(1, v).unwrap(), [1, 4, 7, 4, 0, 7, 0, 1, 0, 10, 0]);
    let v = pm::SocdOptions { bind: 1, delay_ms: 999, value1: Some(0x50), value2: Some(0x4F) };
    assert_eq!(socd(2, v).unwrap(), [1, 4, 7, 0x50, 0, 0x4F, 0, 1, 1, 50, 0]);
    for m in [0, 5, -1, 255] {
        assert!(matches!(socd(m, Default::default()), Err(pm::MagnetError::Value(_))));
    }
}
