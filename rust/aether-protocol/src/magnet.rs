//! Port of `protocol_magnet.py`: packet builders for the Aula WIN 68 HE Max (USB 1CA2:1901,
//! driver magnet.aulastar.com). Pure builders, no I/O. Golden-tested against Python
//! (`tools/golden/gen_magnet_golden.py` -> `tests/golden/magnet.json`).
//!
//! Framing (CONFIRMED-BY-CAPTURE, 344 vendor frames): 64-byte output report, report id 0x00;
//! `[0]=0x5C` magic, `[1]` payload length, `[2]` command, `[3]` checksum, `[4..4+len]` payload,
//! rest filled (0x00; 0xFF for command 0x2A). Checksum = `(53 + f[0] + f[1] + f[2] +
//! f[len+3]) & 0xFF` (seed, the three header bytes and the LAST payload byte). Payload byte 0 is
//! the operation (0 read, 1 write). Per-key config WRITES (0x23), the SOCD frame (0x2C), palette
//! edits, the batched 0x2A write and the layout of every REPLY are COMMUNITY-TESTED (nieruuu19:
//! the contributor ran them on their own board; no capture). The firmware effect NAMES and the
//! live travel matrix (0x12) are SOURCE-ONLY.
//!
//! A key is named by its vendor key id = its default HID usage (Esc 0x29, 1 0x1E, ... Fn 0x01).
//!
//! Python's default arguments become explicit parameters (`Default` on the parameter structs).
//! `round()` is half-even here too. Python `ValueError` -> [`MagnetError::Value`], `IndexError` ->
//! [`MagnetError::Index`], `KeyError` -> [`MagnetError::Key`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MagnetError {
    /// Python `ValueError`.
    Value(String),
    /// Python `IndexError` (a packet shorter than the field read).
    Index,
    /// Python `KeyError` (a key missing from a required table).
    Key(String),
}

impl MagnetError {
    /// The Python exception class name this error stands for.
    pub fn python_name(&self) -> &'static str {
        match self {
            MagnetError::Value(_) => "ValueError",
            MagnetError::Index => "IndexError",
            MagnetError::Key(_) => "KeyError",
        }
    }
}

impl fmt::Display for MagnetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MagnetError::Value(m) | MagnetError::Key(m) => write!(f, "{m}"),
            MagnetError::Index => write!(f, "packet too short"),
        }
    }
}

impl std::error::Error for MagnetError {}

pub type Result<T> = std::result::Result<T, MagnetError>;

pub const REPORT_ID: u8 = 0x00;
pub const FRAME_LEN: usize = 64;
pub const MAGIC: u8 = 0x5C;
pub const CHECKSUM_SEED: i64 = 53;

pub const OP_READ: u8 = 0x00;
pub const OP_WRITE: u8 = 0x01;

pub const CMD_SYS: u8 = 0x00;
pub const CMD_HELLO: u8 = 0x01;
pub const CMD_TRAVEL_MATRIX: u8 = 0x12;
pub const CMD_LIGHTING: u8 = 0x18;
pub const CMD_AMBIENT: u8 = 0x19;
pub const CMD_KEY_CONFIG: u8 = 0x23;
pub const CMD_GLOBAL_TRAVEL: u8 = 0x29;
pub const CMD_KEY_RGB: u8 = 0x2A;
pub const CMD_HID_MATRIX: u8 = 0x2B;
pub const CMD_SOCD: u8 = 0x2C;

/// 4-byte key records in one 57-byte payload.
pub const RECORDS_PER_FRAME: usize = 14;
pub const RECORD_PAYLOAD_LEN: usize = 1 + 4 * RECORDS_PER_FRAME;

/// The 68 vendor key ids in the order the driver walks them (CAPTURED).
pub const KEY_ORDER: [u8; 68] = [
    0x29, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E, 0x2A, 0x49, 0x2B,
    0x14, 0x1A, 0x08, 0x15, 0x17, 0x1C, 0x18, 0x0C, 0x12, 0x13, 0x2F, 0x30, 0x31, 0x4C, 0x39, 0x04,
    0x16, 0x07, 0x09, 0x0A, 0x0B, 0x0D, 0x0E, 0x0F, 0x33, 0x34, 0x28, 0x4B, 0xE1, 0x1D, 0x1B, 0x06,
    0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0xE5, 0x52, 0x4E, 0xE0, 0xE3, 0xE2, 0x2C, 0xE6, 0x01,
    0xE4, 0x50, 0x51, 0x4F,
];

/// Lighting write payload (44 bytes): `[0]=1`, `[1:37]=LIGHT_BLOCK`, `[37]=flags`,
/// `[38]=brightness 0-4`, `[39]=mode 0-21`, `[40]=speed 0-4`, `[41]=sleep minutes`,
/// `[42]=static colour (0-6 palette slot, 7 spectrum)`, `[43]=effect colour (0 spectrum, 1-7
/// palette slot 0-6)`. The block is byte-identical in all 59 captured writes: 4 zero bytes,
/// 7 palette slots of (B, G, R, 0xFF), 4 zero bytes.
pub const LIGHT_BLOCK: [u8; 36] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0xFF, 0x00, 0xFF, 0x00, 0x7F, 0x7F, 0xFF,
    0xFF, 0x00, 0x00, 0xFF, 0x7F, 0x00, 0x7F, 0xFF, 0x7F, 0x7F, 0x00, 0xFF, 0x7F, 0x7F, 0x7F, 0xFF,
    0x00, 0x00, 0x00, 0x00,
];
/// 0 = lights off (CAPTURED).
pub const LIGHT_FLAG_POWER: u8 = 0x01;
pub const LIGHT_FLAG_DIRECTION: u8 = 0x02;
/// SOURCE-ONLY (fork).
pub const LIGHT_FLAG_SUPER_RESPONSE: u8 = 0x10;
pub const LIGHT_MODE_STATIC: u8 = 0;
/// Per-key colours.
pub const LIGHT_MODE_CUSTOM: u8 = 21;
pub const LIGHT_MODE_MAX: i64 = 21;
pub const LIGHT_LEVEL_MAX: i64 = 4;
/// CAPTURED lighting / ambient read payload (43 bytes): 5 x 0x00, 28 x 0xFF, 10 x 0x00.
pub const LIGHT_READ_PAYLOAD: [u8; 43] = {
    let mut p = [0u8; 43];
    let mut i = 5;
    while i < 33 {
        p[i] = 0xFF;
        i += 1;
    }
    p
};

pub const LIGHT_BLOCK_LEN: usize = 36;
/// What the frame carries when the board's sleep timer is unknown (CAPTURED).
pub const LIGHT_SLEEP_CAPTURED: i64 = 2;
pub const PALETTE_SLOTS: usize = 7;
/// First slot inside the block.
pub const PALETTE_OFFSET: usize = 4;
/// Payload byte 42 (CAPTURED value, meaning from the fork).
pub const STATIC_SPECTRUM: i64 = 7;
/// Payload byte 43 (CAPTURED value, meaning from the fork).
pub const EFFECT_SPECTRUM: i64 = 0;

/// Firmware effects `(mode byte, registry id, name)`. The bytes are CONFIRMED-BY-CAPTURE, the
/// names SOURCE-ONLY (nobody has matched a name to what a board shows).
pub const LIGHT_EFFECTS: [(u8, &str, &str); 20] = [
    (1, "fw-rippling-water", "Rippling Water"),
    (2, "fw-tide-flux", "Tide Flux"),
    (3, "fw-soft-ripples", "Soft Ripples"),
    (4, "fw-spinning-storm", "Spinning Storm"),
    (5, "fw-lucky-rainbow", "Lucky Rainbow"),
    (6, "fw-glowing-rainbow", "Glowing Rainbow"),
    (7, "fw-radiant-glow", "Radiant Glow"),
    (8, "fw-shifting-panes", "Shifting Panes"),
    (9, "fw-wave-shift", "Wave Shift"),
    (10, "fw-shape-shift", "Shape Shift"),
    (11, "fw-sine-wave", "Sine Wave"),
    (12, "fw-smooth-flow", "Smooth Flow"),
    (13, "fw-blooming-flowers", "Blooming Flowers"),
    (14, "fw-colorful-pattern", "Colorful Pattern"),
    (15, "fw-heavy-rain", "Heavy Rain"),
    (16, "fw-eternal-pulse", "Eternal Pulse"),
    (17, "fw-traceless-steps", "Traceless Steps"),
    (18, "fw-snow-blossoms", "Snow Blossoms"),
    (19, "fw-laser-beam", "Laser Beam"),
    (20, "fw-water-ripples", "Water Ripples"),
];
pub const LIGHT_EFFECT_MIN: i64 = 1;
pub const LIGHT_EFFECT_MAX: i64 = 20;

/// `pkt[i]` with Python's IndexError.
fn at(r: &[u8], i: usize) -> Result<i64> {
    r.get(i).map(|&b| i64::from(b)).ok_or(MagnetError::Index)
}

/// CAPTURED checksum: seed + magic + length + command + last payload byte.
pub fn checksum(pkt: &[u8]) -> Result<u8> {
    let n = at(pkt, 1)?;
    let mut t = CHECKSUM_SEED + at(pkt, 0)? + n + at(pkt, 2)?;
    if 0 < n && n <= FRAME_LEN as i64 - 4 {
        t += at(pkt, (n + 3) as usize)?;
    }
    Ok((t & 0xFF) as u8)
}

/// One 64-byte frame (no report id). Payload bytes and `fill` are masked to a byte; a payload
/// over 60 bytes is a `ValueError`.
pub fn frame(cmd: i64, payload: &[i64], fill: i64) -> Result<Vec<u8>> {
    if payload.len() > FRAME_LEN - 4 {
        return Err(MagnetError::Value(format!("payload too long: {} > {}", payload.len(), FRAME_LEN - 4)));
    }
    let mut pkt = vec![(fill & 0xFF) as u8; FRAME_LEN];
    pkt[0] = MAGIC;
    pkt[1] = payload.len() as u8;
    pkt[2] = (cmd & 0xFF) as u8;
    for (i, &b) in payload.iter().enumerate() {
        pkt[4 + i] = (b & 0xFF) as u8;
    }
    pkt[3] = checksum(&pkt)?;
    Ok(pkt)
}

/// Prefix the report id for hidapi's `write()`.
pub fn to_report(pkt: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(pkt.len() + 1);
    v.push(REPORT_ID);
    v.extend_from_slice(pkt);
    v
}

/// True for a well-formed 64-byte frame with a correct checksum.
pub fn is_valid(pkt: &[u8]) -> bool {
    pkt.len() == FRAME_LEN
        && pkt[0] == MAGIC
        && usize::from(pkt[1]) <= FRAME_LEN - 4
        && checksum(pkt).is_ok_and(|c| pkt[3] == c)
}

fn clamp(v: i64, lo: i64, hi: i64) -> i64 {
    lo.max(hi.min(v))
}

fn wide(b: &[u8]) -> Vec<i64> {
    b.iter().map(|&x| i64::from(x)).collect()
}

/// Parameters of [`build_lighting`] besides `mode`. `Default` = Python's defaults
/// (brightness 4, speed 3, power on, no direction, the captured sleep time, static colour 0,
/// effect colour 0, the captured palette). Levels are clamped (brightness/speed 0..4,
/// sleep/static/slot 0..255).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightingParams {
    pub brightness: i64,
    pub speed: i64,
    pub power: bool,
    pub direction: bool,
    /// `None` sends [`LIGHT_SLEEP_CAPTURED`].
    pub sleep_min: Option<i64>,
    pub static_mode: i64,
    /// `None` leaves payload byte 43 out (a board whose reply is 43 bytes long has no such field).
    pub color_slot: Option<i64>,
    pub super_response: bool,
    /// `None` sends [`LIGHT_BLOCK`].
    pub block: Option<[u8; LIGHT_BLOCK_LEN]>,
}

impl Default for LightingParams {
    fn default() -> Self {
        LightingParams {
            brightness: 4,
            speed: 3,
            power: true,
            direction: false,
            sleep_min: None,
            static_mode: 0,
            color_slot: Some(0),
            super_response: false,
            block: None,
        }
    }
}

/// CAPTURED lighting write (mode clamped to 0..21). A caller that has read the board's state
/// passes its block / sleep / colour fields back so a write does not reset them.
pub fn build_lighting(mode: i64, p: &LightingParams) -> Result<Vec<u8>> {
    let flags = (if p.power { LIGHT_FLAG_POWER } else { 0 })
        | (if p.direction { LIGHT_FLAG_DIRECTION } else { 0 })
        | (if p.super_response { LIGHT_FLAG_SUPER_RESPONSE } else { 0 });
    let mut payload = vec![i64::from(OP_WRITE)];
    payload.extend(wide(&p.block.unwrap_or(LIGHT_BLOCK)));
    payload.extend([
        i64::from(flags),
        clamp(p.brightness, 0, LIGHT_LEVEL_MAX),
        clamp(mode, 0, LIGHT_MODE_MAX),
        clamp(p.speed, 0, LIGHT_LEVEL_MAX),
        clamp(p.sleep_min.unwrap_or(LIGHT_SLEEP_CAPTURED), 0, 255),
        clamp(p.static_mode, 0, 255),
    ]);
    if let Some(slot) = p.color_slot {
        payload.push(clamp(slot, 0, 255));
    }
    frame(i64::from(CMD_LIGHTING), &payload, 0)
}

/// The 7 stored colours of a palette block as `[r, g, b]` (layout from the fork).
pub fn palette_from_block(block: &[u8; LIGHT_BLOCK_LEN]) -> [[u8; 3]; PALETTE_SLOTS] {
    std::array::from_fn(|i| {
        let o = PALETTE_OFFSET + 4 * i;
        [block[o + 2], block[o + 1], block[o]]
    })
}

/// COMMUNITY-TESTED (nieruuu19): `block` with one palette slot replaced, every other byte kept.
pub fn block_with_palette_slot(block: &[u8; LIGHT_BLOCK_LEN], slot: i64, rgb: [i64; 3])
    -> Result<[u8; LIGHT_BLOCK_LEN]> {
    let slot = usize::try_from(slot).ok().filter(|&s| s < PALETTE_SLOTS).ok_or_else(|| {
        MagnetError::Value(format!("palette slot must be 0..{}", PALETTE_SLOTS - 1))
    })?;
    let [r, g, b] = rgb.map(|v| (v & 0xFF) as u8);
    let mut out = *block;
    let o = PALETTE_OFFSET + 4 * slot;
    out[o..o + 4].copy_from_slice(&[b, g, r, 0xFF]);
    Ok(out)
}

/// CAPTURED read request for the lighting settings.
pub fn build_lighting_read() -> Result<Vec<u8>> {
    frame(i64::from(CMD_LIGHTING), &wide(&LIGHT_READ_PAYLOAD), 0)
}

/// CAPTURED read request for the ambient (side) light settings.
pub fn build_ambient_read() -> Result<Vec<u8>> {
    frame(i64::from(CMD_AMBIENT), &wide(&LIGHT_READ_PAYLOAD), 0)
}

/// CAPTURED single-key colour write: `[0x01, key id, r, g, b]`, 0xFF fill.
pub fn build_key_rgb(key_id: i64, r: i64, g: i64, b: i64) -> Result<Vec<u8>> {
    frame(i64::from(CMD_KEY_RGB), &[i64::from(OP_WRITE), key_id, r, g, b], 0xFF)
}

/// COMMUNITY-TESTED (nieruuu19): several keys per frame, `[0x01]` + `(key id, r, g, b)` records,
/// up to 14 per frame, the payload exactly as long as its records, 0xFF fill.
pub fn build_key_rgb_batch(records: &[(i64, [i64; 3])]) -> Result<Vec<Vec<u8>>> {
    records
        .chunks(RECORDS_PER_FRAME)
        .map(|chunk| {
            let mut payload = vec![i64::from(OP_WRITE)];
            for &(k, rgb) in chunk {
                payload.push(k & 0xFF);
                payload.extend(rgb.map(|v| v & 0xFF));
            }
            frame(i64::from(CMD_KEY_RGB), &payload, 0xFF)
        })
        .collect()
}

/// CAPTURED per-key colour read requests: `[0x00]` + `(key, 0, 0, 0)` records, 14 per frame,
/// unused records `(0xFF, 0, 0, 0)`, 0xFF fill. Pass [`KEY_ORDER`] for the vendor walk.
pub fn build_key_rgb_read(key_ids: &[i64]) -> Result<Vec<Vec<u8>>> {
    let recs: Vec<[i64; 4]> = key_ids.iter().map(|&k| [k, 0, 0, 0]).collect();
    record_frames(CMD_KEY_RGB, &recs, [0xFF, 0, 0, 0], 0xFF)
}

/// CAPTURED read requests for one property of every key: `[0x00]` + `(key, prop, 0, 0)`
/// records, 14 per frame, unused records `(FF, FF, FF, 00)`.
pub fn build_key_config_read(prop: i64, key_ids: &[i64]) -> Result<Vec<Vec<u8>>> {
    let recs: Vec<[i64; 4]> = key_ids.iter().map(|&k| [k, prop, 0, 0]).collect();
    record_frames(CMD_KEY_CONFIG, &recs, [0xFF, 0xFF, 0xFF, 0x00], 0x00)
}

// Property ids. The capture READS properties 0..25 of every key but never writes one; ids,
// meanings and the write frame are COMMUNITY-TESTED (nieruuu19).
pub const PROP_REMAP: u8 = 0x00;
/// Micrometres.
pub const PROP_ACTUATION: u8 = 0x04;
/// The fork writes the same value here too.
pub const PROP_ACTUATION_2: u8 = 0x05;
/// `(touch mode << 4) | advanced-key type`.
pub const PROP_MODE: u8 = 0x08;
/// Micrometres.
pub const PROP_RT_PRESS: u8 = 0x14;
/// Micrometres.
pub const PROP_RT_RELEASE: u8 = 0x15;
/// Press dead band, micrometres.
pub const PROP_DEAD_TOP: u8 = 0x16;
/// Release dead band, micrometres.
pub const PROP_DEAD_BOTTOM: u8 = 0x17;
/// The key follows the board-wide table.
pub const TOUCH_GLOBAL: i64 = 0;
pub const TOUCH_FIXED: i64 = 1;
pub const TOUCH_RAPID: i64 = 2;
pub const ADV_NONE: i64 = 0;
/// Advanced-key nibble of a key in a SOCD pair.
pub const ADV_SOCD: i64 = 8;
pub const TRAVEL_MIN_MM: f64 = 0.10;
pub const TRAVEL_MAX_MM: f64 = 3.40;
pub const DEAD_MAX_UM: i64 = 1000;
/// The fork's value for a key whose own dead band is unknown.
pub const DEAD_DEFAULT_UM: i64 = 200;
/// Standard RT: press dead band = actuation - 0.01 mm.
pub const STANDARD_RT_DEAD_GAP_UM: i64 = 10;
pub const STANDARD_RT_DEAD_MIN_UM: i64 = 50;
pub const STANDARD_RT_DEAD_MAX_UM: i64 = 3390;
/// The app's trigger modes.
pub const MODE_FIXED: i64 = 0;
pub const MODE_RT_STANDARD: i64 = 12;
pub const MODE_RT_CONTINUOUS: i64 = 13;

/// COMMUNITY-TESTED (nieruuu19): `[0x01]` + `(key, prop, lo, hi)` records, 14 per frame, each payload exactly as
/// long as its records. Key/prop are masked to a byte, the value to 16 bits.
pub fn build_key_config_write(records: &[(i64, i64, i64)]) -> Result<Vec<Vec<u8>>> {
    let recs: Vec<(i64, i64, i64)> = records.iter().map(|&(k, p, v)| (k & 0xFF, p & 0xFF, v & 0xFFFF)).collect();
    recs.chunks(RECORDS_PER_FRAME)
        .map(|chunk| {
            let mut payload = vec![i64::from(OP_WRITE)];
            for &(k, p, v) in chunk {
                payload.extend([k, p, v & 0xFF, v >> 8]);
            }
            frame(i64::from(CMD_KEY_CONFIG), &payload, 0)
        })
        .collect()
}

/// Travel in mm -> micrometres, clamped to `lo_mm..hi_mm` (ties to even).
pub fn mm_to_um(mm: f64, lo_mm: f64, hi_mm: f64) -> i64 {
    (lo_mm.max(hi_mm.min(mm)) * 1000.0).round_ties_even() as i64
}

/// Property 0x08: touch mode in the high nibble, advanced-key type in the low.
pub fn mode_value(touch: i64, adv: i64) -> i64 {
    ((touch & 0x0F) << 4) | (adv & 0x0F)
}

/// `(touch mode, advanced-key type)` of a property 0x08 value.
pub fn split_mode(value: i64) -> (i64, i64) {
    ((value >> 4) & 0x0F, value & 0x0F)
}

/// Standard RT pins the press dead band 0.01 mm above the actuation point.
pub fn standard_rt_dead_um(travel_um: i64) -> i64 {
    clamp(travel_um - STANDARD_RT_DEAD_GAP_UM, STANDARD_RT_DEAD_MIN_UM, STANDARD_RT_DEAD_MAX_UM)
}

pub fn dead_um(um: i64) -> i64 {
    clamp(um, 0, DEAD_MAX_UM)
}

/// Parameters of [`actuation_records`]. `Default` = Python's: fixed mode, stored rapid-trigger
/// pair left alone, 0.10..3.40 mm.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActuationParams {
    /// 0 fixed, 12 Standard rapid trigger, 13 Continuous rapid trigger.
    pub mode: i64,
    pub press_mm: Option<f64>,
    pub release_mm: Option<f64>,
    pub lo_mm: f64,
    pub hi_mm: f64,
}

impl Default for ActuationParams {
    fn default() -> Self {
        ActuationParams { mode: MODE_FIXED, press_mm: None, release_mm: None, lo_mm: TRAVEL_MIN_MM, hi_mm: TRAVEL_MAX_MM }
    }
}

/// COMMUNITY-TESTED (nieruuu19) records `(key, prop, value)` for one trigger write. Standard and
/// Continuous RT are the same touch mode on the wire; the press dead band tells them apart.
///
/// `adv_by_key` `{key id: advanced-key nibble}` must hold every key: the mode property carries the
/// key's advanced binding in its low nibble, so a missing key is an error, never a zero.
/// `dead_by_key` `{key id: (top um, bottom um)}` is written for fixed and Continuous keys that
/// have an entry.
pub fn actuation_records(
    key_ids: &[i64],
    travel_mm: f64,
    adv_by_key: &BTreeMap<i64, i64>,
    dead_by_key: &BTreeMap<i64, (i64, i64)>,
    p: &ActuationParams,
) -> Result<Vec<(i64, i64, i64)>> {
    if ![MODE_FIXED, MODE_RT_STANDARD, MODE_RT_CONTINUOUS].contains(&p.mode) {
        return Err(MagnetError::Value(format!("unknown trigger mode {}", p.mode)));
    }
    let act = mm_to_um(travel_mm, p.lo_mm, p.hi_mm);
    let rapid = p.mode != MODE_FIXED;
    let touch = if rapid { TOUCH_RAPID } else { TOUCH_FIXED };
    let interval = |mm: f64| (0.01f64.max(mm) * 1000.0).round_ties_even() as i64;
    let mut recs = Vec::new();
    for &k in key_ids {
        let adv = *adv_by_key.get(&k).ok_or_else(|| MagnetError::Key(format!("no key mode for key {k}")))?;
        recs.push((k, i64::from(PROP_MODE), mode_value(touch, adv)));
        recs.push((k, i64::from(PROP_ACTUATION), act));
        recs.push((k, i64::from(PROP_ACTUATION_2), act));
        if p.mode == MODE_RT_STANDARD {
            recs.push((k, i64::from(PROP_DEAD_TOP), standard_rt_dead_um(act)));
        } else if let Some(&(top, bottom)) = dead_by_key.get(&k) {
            recs.push((k, i64::from(PROP_DEAD_TOP), dead_um(top)));
            recs.push((k, i64::from(PROP_DEAD_BOTTOM), dead_um(bottom)));
        }
        if let (true, Some(press), Some(release)) = (rapid, p.press_mm, p.release_mm) {
            recs.push((k, i64::from(PROP_RT_PRESS), interval(press)));
            recs.push((k, i64::from(PROP_RT_RELEASE), interval(release)));
        }
    }
    Ok(recs)
}

/// COMMUNITY-TESTED (nieruuu19): `(key, 0x16, top um)`, `(key, 0x17, bottom um)` per key,
/// 0..1000 um, in the given order. Keys in `skip_top` (Standard RT) get only the bottom record.
pub fn deadband_records(dead_by_key: &[(i64, (i64, i64))], skip_top: &BTreeSet<i64>) -> Vec<(i64, i64, i64)> {
    let mut recs = Vec::new();
    for &(k, (top, bottom)) in dead_by_key {
        if !skip_top.contains(&k) {
            recs.push((k, i64::from(PROP_DEAD_TOP), dead_um(top)));
        }
        recs.push((k, i64::from(PROP_DEAD_BOTTOM), dead_um(bottom)));
    }
    recs
}

fn record_frames(cmd: u8, records: &[[i64; 4]], pad: [i64; 4], fill: i64) -> Result<Vec<Vec<u8>>> {
    records
        .chunks(RECORDS_PER_FRAME)
        .map(|c| {
            let mut chunk = c.to_vec();
            chunk.resize(RECORDS_PER_FRAME, pad);
            let mut payload = vec![i64::from(OP_READ)];
            for rec in chunk {
                payload.extend(rec);
            }
            frame(i64::from(cmd), &payload, fill)
        })
        .collect()
}

/// CAPTURED first frame the driver sends.
pub fn build_hello() -> Result<Vec<u8>> {
    frame(i64::from(CMD_HELLO), &[0x01, 0x02, 0x03, 0x04, 0xFF, 0xFF], 0)
}

/// CAPTURED system query `[sub, 0xFF, 0xFF]` (subs 0x01 0x21 0x22 0x25 0x26 0x76 seen).
pub fn build_sys_query(sub: i64) -> Result<Vec<u8>> {
    frame(i64::from(CMD_SYS), &[sub, 0xFF, 0xFF], 0)
}

/// CAPTURED read of the global actuation / dead zones.
pub fn build_global_travel_read() -> Result<Vec<u8>> {
    frame(i64::from(CMD_GLOBAL_TRAVEL), &[0; 15], 0)
}

/// CAPTURED HID-matrix read, two layer pages per frame (`[0, 2p, 2p+1]`).
pub fn build_hid_matrix_read(page: i64) -> Result<Vec<u8>> {
    frame(i64::from(CMD_HID_MATRIX), &[0x00, 2 * page, 2 * page + 1], 0)
}

// ---- replies (layouts: COMMUNITY-TESTED, nieruuu19; the capture holds only what was sent) ----
pub const REPLY_MAGICS: [u8; 2] = [MAGIC, MAGIC | 0x80];
/// First protocol version with the 11-byte SOCD frame.
pub const PROTOCOL_SOCD_V4: (u8, u8, u8) = (1, 0, 7);

/// A read may or may not carry the report id (0x00) in front.
pub fn strip_report_id(report: &[u8]) -> &[u8] {
    match report {
        [REPORT_ID, rest @ ..] if rest.len() == FRAME_LEN => rest,
        r => r,
    }
}

/// The payload of a reply to `cmd`, or `None` when `report` is not one.
pub fn reply_body(report: &[u8], cmd: u8) -> Option<Vec<u8>> {
    let r = strip_report_id(report);
    if r.len() < 5 || !REPLY_MAGICS.contains(&r[0]) || (r[2] & 0x7F) != (cmd & 0x7F) {
        return None;
    }
    let n = usize::from(r[1]);
    if n < 1 || n > FRAME_LEN - 4 || r.len() < 4 + n {
        return None;
    }
    Some(r[4..4 + n].to_vec())
}

/// `[(key id, property, value)]` from a 0x23 reply body; padding records are skipped.
pub fn parse_key_config_reply(body: &[u8]) -> Vec<(u8, u8, u16)> {
    body.get(1..)
        .unwrap_or_default()
        .chunks_exact(4)
        .filter(|r| r[0] != 0x00 && r[0] != 0xFF && r[1] != 0xFF)
        .map(|r| (r[0], r[1], u16::from_le_bytes([r[2], r[3]])))
        .collect()
}

/// `(major, minor, patch)` from a CMD_SYS sub 1 reply body.
pub fn parse_version(body: &[u8]) -> Option<(u8, u8, u8)> {
    if body.len() < 4 || body[1] != 0x01 {
        return None;
    }
    Some((body[3] & 0x0F, (body[2] >> 4) & 0x0F, body[2] & 0x0F))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TravelLimits {
    pub precision_mm: f64,
    pub min_mm: f64,
    pub max_mm: f64,
}

/// From a CMD_SYS sub 0x25 reply body; `None` also for an empty range.
pub fn parse_travel_limits(body: &[u8]) -> Option<TravelLimits> {
    if body.len() < 7 || body[1] != 0x25 {
        return None;
    }
    let mm = |i: usize| f64::from(u16::from_le_bytes([body[i], body[i + 1]])) / 1000.0;
    let (lo, hi) = (mm(3), mm(5));
    (0.0 < lo && lo < hi).then(|| TravelLimits { precision_mm: f64::from(body[2]) / 1000.0, min_mm: lo, max_mm: hi })
}

/// The device name from a CMD_SYS sub 0x26 reply body.
pub fn parse_device_name(body: &[u8]) -> Option<String> {
    if body.len() < 3 || body[1] != 0x26 {
        return None;
    }
    let raw = &body[2..body.len().min(34)];
    let raw = raw.split(|&b| b == 0).next().unwrap_or_default();
    let name = String::from_utf8_lossy(raw).replace('\u{FFFD}', "");
    Some(name.trim().to_string()).filter(|n| !n.is_empty())
}

/// The board's lighting state. `block`, `sleep_min`, `static_mode` and `color_slot` are what a
/// write must send back to leave them unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightState {
    pub block: [u8; LIGHT_BLOCK_LEN],
    pub power: bool,
    pub direction: bool,
    pub super_response: bool,
    pub brightness: u8,
    pub mode: u8,
    pub speed: u8,
    pub sleep_min: u8,
    pub static_mode: u8,
    /// `None` on a 43-byte reply.
    pub color_slot: Option<u8>,
}

/// From a 0x18 reply body; `None` when it is too short to hold the state (< 43 bytes).
pub fn parse_lighting_reply(body: &[u8]) -> Option<LightState> {
    if body.len() < 43 {
        return None;
    }
    let flags = body[37];
    Some(LightState {
        block: body[1..37].try_into().ok()?,
        power: flags & LIGHT_FLAG_POWER != 0,
        direction: flags & LIGHT_FLAG_DIRECTION != 0,
        super_response: flags & LIGHT_FLAG_SUPER_RESPONSE != 0,
        brightness: body[38],
        mode: body[39],
        speed: body[40],
        sleep_min: body[41],
        static_mode: body[42],
        color_slot: body.get(43).copied(),
    })
}

// ---- live travel matrix (0x12), SOURCE-ONLY ----
pub const TRAVEL_COLS: usize = 21;
/// 3 rows x 21 columns per half.
pub const TRAVEL_HALF_KEYS: usize = 63;
pub const TRAVEL_REPLY_CMD: u8 = CMD_TRAVEL_MATRIX | 0x80;
/// 6-byte header + 63 x u16.
pub const TRAVEL_REPLY_LEN: usize = 132;
pub const TRAVEL_UM_MIN: i64 = 30;
pub const TRAVEL_UM_MAX: i64 = 4500;

/// SOURCE-ONLY: ask for one half (1 = rows 0-2, 2 = rows 3-5) of the 6x21 depth matrix.
pub fn build_travel_request(half: i64) -> Result<Vec<u8>> {
    if half != 1 && half != 2 {
        return Err(MagnetError::Value("half must be 1 or 2".into()));
    }
    frame(i64::from(CMD_TRAVEL_MATRIX), &[0x02, half, 0xFF, 0xFF], 0)
}

/// SOURCE-ONLY: first report of a 0x12 reply (magic 0x5C or 0xDC, command 0x92, sub-command
/// 0x02 at `[5]`).
pub fn is_travel_reply_head(report: &[u8]) -> bool {
    report.len() >= 6
        && (report[0] == MAGIC || report[0] == (MAGIC | 0x80))
        && report[2] == TRAVEL_REPLY_CMD
        && report[5] == 0x02
}

/// SOURCE-ONLY: `[(device index, mm)]` from a reassembled reply (>= 132 bytes). Values outside
/// 30..4500 um read as 0.0 (a key at rest). Indices start at `(half - 1) * 63`.
pub fn parse_travel_reply(data: &[u8], half: i64) -> Result<Vec<(i64, f64)>> {
    if data.len() < TRAVEL_REPLY_LEN {
        return Err(MagnetError::Value("short travel reply".into()));
    }
    let base = (half - 1) * TRAVEL_HALF_KEYS as i64;
    Ok((0..TRAVEL_HALF_KEYS)
        .map(|i| {
            let um = i64::from(data[6 + 2 * i]) | (i64::from(data[7 + 2 * i]) << 8);
            let mm = if (TRAVEL_UM_MIN..=TRAVEL_UM_MAX).contains(&um) { um as f64 / 1000.0 } else { 0.0 };
            (base + i as i64, mm)
        })
        .collect())
}

// ---- SOCD (0x2C), COMMUNITY-TESTED (nieruuu19) ----
/// The app's "Model N": last input, key 1, key 2, neutral.
pub const SOCD_MODELS: [i64; 4] = [1, 2, 3, 4];
pub const SOCD_DELAY_MAX_MS: i64 = 50;
/// Pair the two physical keys.
pub const SOCD_BIND_POSITION: i64 = 0;
/// Pair two key values.
pub const SOCD_BIND_VALUES: i64 = 1;

/// Optional fields of [`build_socd`]; `Default` = position binding, no delay.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SocdOptions {
    pub bind: i64,
    pub delay_ms: i64,
    /// Value binding only; `None` = the key id.
    pub value1: Option<i64>,
    pub value2: Option<i64>,
}

/// Protocol 1.0.7 and later: `[1, key1, key2, value1 u16, value2 u16, bind, mode, delay u16]`.
/// The wire mode is `model - 1`; a model outside 1..4 is a `ValueError`. Position binding sends
/// zero in both value slots.
pub fn build_socd(key1_id: i64, key2_id: i64, model: i64, o: &SocdOptions) -> Result<Vec<u8>> {
    if !SOCD_MODELS.contains(&model) {
        return Err(MagnetError::Value(format!("SOCD model must be 1..4, got {model}")));
    }
    let (k1, k2) = (key1_id & 0xFF, key2_id & 0xFF);
    let bind = if o.bind != 0 { SOCD_BIND_VALUES } else { SOCD_BIND_POSITION };
    let (v1, v2) = if bind == SOCD_BIND_POSITION {
        (0, 0)
    } else {
        (o.value1.unwrap_or(k1) & 0xFFFF, o.value2.unwrap_or(k2) & 0xFFFF)
    };
    let delay = clamp(o.delay_ms, 0, SOCD_DELAY_MAX_MS);
    let payload = [i64::from(OP_WRITE), k1, k2, v1 & 0xFF, v1 >> 8, v2 & 0xFF, v2 >> 8, bind, model - 1,
                   delay & 0xFF, delay >> 8];
    frame(i64::from(CMD_SOCD), &payload, 0)
}
