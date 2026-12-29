//! Aula WIN60 HE vendor HID protocol: a byte-exact port of `protocol.py`.
//!
//! Every command is an Output report on Report ID 1 with a 63-byte body whose
//! first byte is the command. hidapi's `write()` wants the report id first, so
//! every `build_*` returns a 64-byte `Vec<u8>`: `[1] + 63 body bytes`.
//! Parsers take a BODY (report id stripped) unless their doc says otherwise.
//!
//! Wire provenance and the reasoning behind each layout are documented in the
//! Python reference (`protocol.py`); the golden tests in `tests/golden.rs`
//! replay vectors generated from it (`tools/golden/gen_protocol_golden.py`).
//!
//! Switch-profile and dead-band tables (cmd 37/38), macros (cmd 25) and the
//! base-keymap composition live in [`tables`] (re-exported here).

/// Other boards (untried in Rust, as in Python): one module per Python protocol file.
mod tables;
pub use tables::*;

pub mod magnet;
pub mod mini60;
pub mod sayo;
pub mod sonix;

use std::collections::BTreeMap;
use std::fmt;

pub const REPORT_ID: u8 = 1;
pub const BODY: usize = 63;
pub const REPORT_LEN: usize = BODY + 1;
/// Travel/interval values are in 0.01 mm steps on the WIN 60 HE.
pub const TRIGGER_UNIT_MM: f64 = 0.01;
pub const CUSTOM_LIGHT_TABLE_BYTES: usize = 396;
pub const CUSTOM_LIGHT_CHUNK: usize = 54;
pub const CUSTOM_LIGHT_SLOTS: i64 = 2;
/// The RT interval pair a factory-fresh board stores, in trigger units.
pub const TRIGGER_DEFAULT_INTERVAL_RAW: u16 = 1;
/// Highest PRCS (SOCD) wire model byte; the UI's "Model N" is N-1 on the wire.
pub const PRCS_MODEL_MAX: i64 = 3;
pub const KEYMAP_TABLE_BYTES: usize = 528;
/// Keys per row in the device's index space (index = row * 22 + col).
pub const ROW_STRIDE: usize = 22;

/// Trigger modes (cmd 33).
pub const TRIGGER_MODE_FIXED: u8 = 0;
pub const TRIGGER_MODE_RT: u8 = 12;
pub const TRIGGER_MODE_RT_SEPARATE: u8 = 13;

pub type Report = Vec<u8>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    /// A key index outside the 22 x 8 key mask.
    KeyIndexOutOfRange(i64),
    /// A trigger travel/interval value that does not fit 16 bits.
    TriggerValueOutOfRange,
    CustomSlotOutOfRange(i64),
    TooManyPrcsPairs(usize),
    PrcsModelOutOfRange(i64),
    /// A table value (switch id, dead band, macro field) outside its range.
    /// Python raises ValueError with this message.
    Value(String),
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::KeyIndexOutOfRange(i) => write!(f, "key index {i} outside the 22x8 key mask"),
            Self::TriggerValueOutOfRange => write!(f, "trigger values must fit 16 bits"),
            Self::CustomSlotOutOfRange(_) => {
                write!(f, "custom light slot out of range 0..{}", CUSTOM_LIGHT_SLOTS - 1)
            }
            Self::TooManyPrcsPairs(n) => write!(f, "at most 20 SOCD/PRCS pairs (got {n})"),
            Self::PrcsModelOutOfRange(m) => write!(
                f,
                "SOCD model {m} out of range 0..{PRCS_MODEL_MAX} (the UI's 'Model N' is \
                 1-based; the wire value is N-1)"
            ),
            Self::Value(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for ProtocolError {}

pub type Result<T> = std::result::Result<T, ProtocolError>;

/// Python's `x & 0xFF` for any integer, negative ones included.
#[inline]
fn lo(x: i64) -> u8 {
    (x & 0xFF) as u8
}

fn pkt(cmd: u8) -> [u8; BODY] {
    let mut d = [0u8; BODY];
    d[0] = cmd;
    d
}

fn wrap(d: [u8; BODY]) -> Report {
    let mut r = Vec::with_capacity(REPORT_LEN);
    r.push(REPORT_ID);
    r.extend_from_slice(&d);
    r
}

/// `max(0, round(mm / 0.01))` with Python's round-half-to-even on the double.
pub fn mm_to_raw(mm: f64) -> u32 {
    let r = (mm / TRIGGER_UNIT_MM).round_ties_even();
    if r <= 0.0 {
        0
    } else {
        r as u32
    }
}

/// 22-byte key-select bitmask: `byte[i % 22] |= 1 << (i / 22)`.
pub fn keymask(indices: &[i64]) -> Result<[u8; 22]> {
    let mut mask = [0u8; 22];
    for &i in indices {
        if !(0..(22 * 8)).contains(&i) {
            return Err(ProtocolError::KeyIndexOutOfRange(i));
        }
        mask[(i % 22) as usize] |= 1 << (i / 22);
    }
    Ok(mask)
}

// ------------------------------------------------------------ lighting (cmd 7)

pub fn build_read_light_list() -> Report {
    wrap(pkt(10))
}

pub fn build_read_side_light_list() -> Report {
    wrap(pkt(2))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightList {
    pub modes: Vec<u8>,
    pub max_speed: u8,
    pub max_brightness: u8,
}

/// Decode a light-list response. `report` is a RAW read (report id at [0]).
pub fn parse_light_list(report: &[u8]) -> Option<LightList> {
    if report.len() < 6 || !(report[1] == 10 || report[1] == 2) {
        return None;
    }
    let length = report[5] as usize;
    if 6 + length > report.len() {
        return None;
    }
    let payload = &report[6..6 + length];
    if payload.len() < 4 {
        return None;
    }
    Some(LightList {
        modes: payload[..length - 4].to_vec(),
        max_speed: payload[length - 2],
        max_brightness: payload[length - 1],
    })
}

/// Lighting mode bytes (vendor-correct table, see CLAUDE.md).
pub mod light_mode {
    pub const STATIC: u8 = 0;
    pub const BREATH: u8 = 1;
    pub const WAVE: u8 = 2;
    pub const NEON: u8 = 3;
    pub const RADAR: u8 = 4;
    pub const REACTIVE: u8 = 6;
    pub const AURORA: u8 = 7;
    pub const RIPPLE: u8 = 8;
    pub const TWINKLE: u8 = 9;
    pub const CUSTOM: u8 = 10;
    pub const CROSS: u8 = 11;
    pub const SPEEDRES: u8 = 12;
    pub const AUTORIPPLE: u8 = 14;
    pub const STRIATION: u8 = 15;
    pub const FIREWORKS: u8 = 16;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Light {
    pub mode: i64,
    pub brightness: i64,
    pub speed: i64,
    pub fg: [i64; 3],
    pub bg: [i64; 3],
    pub direction: i64,
    pub full_color: i64,
    pub power_on: bool,
    /// Side-light channel (cmd 8) instead of the main board (cmd 7).
    pub side: bool,
}

impl Default for Light {
    fn default() -> Self {
        Self {
            mode: 0,
            brightness: 0,
            speed: 0,
            fg: [0; 3],
            bg: [0; 3],
            direction: 0,
            full_color: 0,
            power_on: true,
            side: false,
        }
    }
}

pub fn build_light(l: &Light) -> Report {
    let mut d = pkt(if l.side { 8 } else { 7 });
    d[4] = 14;
    d[5] = lo(l.mode);
    d[6] = lo(l.brightness);
    d[7] = lo(l.speed);
    for c in 0..3 {
        d[8 + c] = lo(l.fg[c]);
        d[11 + c] = lo(l.bg[c]);
    }
    d[14] = lo(l.direction);
    d[15] = lo(l.full_color);
    d[16] = if l.power_on { 0 } else { 1 };
    wrap(d)
}

/// cmd-9 per-key RGB table (396 bytes) paged into 54-byte chunks. Keys whose
/// RGB would not fit the table are skipped, as in Python.
pub fn build_custom_light(colors_by_index: &BTreeMap<i64, [i64; 3]>, slot: i64) -> Vec<Report> {
    let total = CUSTOM_LIGHT_TABLE_BYTES;
    let mut table = vec![0u8; total];
    for (&idx, rgb) in colors_by_index {
        let off = idx * 3;
        if off < 0 || off as usize + 2 >= total {
            continue;
        }
        let off = off as usize;
        for c in 0..3 {
            table[off + c] = lo(rgb[c]);
        }
    }
    table
        .chunks(CUSTOM_LIGHT_CHUNK)
        .enumerate()
        .map(|(page, part)| {
            let mut d = pkt(9);
            d[1] = lo(slot);
            d[2] = ((page >> 8) & 0xFF) as u8;
            d[3] = (page & 0xFF) as u8;
            d[4] = part.len() as u8;
            d[5..5 + part.len()].copy_from_slice(part);
            wrap(d)
        })
        .collect()
}

pub fn build_read_custom_light(slot: i64) -> Result<Report> {
    if !(0..CUSTOM_LIGHT_SLOTS).contains(&slot) {
        return Err(ProtocolError::CustomSlotOutOfRange(slot));
    }
    let mut d = pkt(9);
    d[1] = 0x80 | slot as u8;
    Ok(wrap(d))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub page: usize,
    pub data: Vec<u8>,
}

pub fn parse_custom_light_chunk(body: &[u8], slot: i64) -> Option<Chunk> {
    if body.len() < 6 || body[0] != 9 || body[1] != (0x80 | (slot & 1) as u8) {
        return None;
    }
    let page = ((body[2] as usize) << 8) | body[3] as usize;
    let length = body[4] as usize;
    if length == 0 || 5 + length > body.len() {
        return None;
    }
    Some(Chunk { page, data: body[5..5 + length].to_vec() })
}

/// The flat 396-byte table, only when every page (0..7) arrived.
pub fn assemble_custom_light_table(chunks: &[Option<Chunk>]) -> Option<Vec<u8>> {
    let mut table = vec![0u8; CUSTOM_LIGHT_TABLE_BYTES];
    let mut seen = std::collections::BTreeSet::new();
    for ch in chunks.iter().flatten() {
        let start = ch.page * CUSTOM_LIGHT_CHUNK;
        let room = CUSTOM_LIGHT_TABLE_BYTES.saturating_sub(start);
        let data = &ch.data[..ch.data.len().min(room)];
        if data.is_empty() {
            continue;
        }
        table[start..start + data.len()].copy_from_slice(data);
        seen.insert(ch.page);
    }
    let n_pages = CUSTOM_LIGHT_TABLE_BYTES.div_ceil(CUSTOM_LIGHT_CHUNK);
    (seen.len() >= n_pages).then_some(table)
}

/// `{device index: (r, g, b)}` for every slot of a custom-light table.
pub fn custom_light_colors(table: &[u8]) -> BTreeMap<i64, [u8; 3]> {
    (0..table.len() / 3)
        .map(|i| (i as i64, [table[3 * i], table[3 * i + 1], table[3 * i + 2]]))
        .collect()
}

pub fn build_read_custom_number() -> Report {
    let mut d = pkt(9);
    d[1] = 0x20;
    wrap(d)
}

pub fn parse_custom_number(body: &[u8]) -> Option<u8> {
    if body.len() < 5 || body[0] != 9 || body[1] > 1 || body[4] != 0 {
        return None;
    }
    Some(body[1])
}

// ------------------------------------------------- actuation / trigger (cmd 33)

/// `build_trigger` in raw trigger units, for re-sending read-back values.
pub fn build_trigger_raw(
    mode: i64,
    key_indices: &[i64],
    travel_raw: i64,
    i1_raw: i64,
    i2_raw: i64,
) -> Result<Report> {
    // The same command and byte also reset every trigger and arm calibration: nothing but the trigger modes.
    if !matches!(mode, 0 | 12 | 13) {
        return Err(ProtocolError::Value(format!("trigger mode {mode} is not one of 0, 12, 13")));
    }
    let fits = |v: i64| (0..=0xFFFF).contains(&v);
    if !(fits(travel_raw) && fits(i1_raw) && fits(i2_raw)) {
        return Err(ProtocolError::TriggerValueOutOfRange);
    }
    let mask = keymask(key_indices)?;
    let (t, i1, i2) = (travel_raw, i1_raw, i2_raw);
    let mut d = pkt(33);
    d[4] = 24;
    d[5] = lo(mode);
    d[6..28].copy_from_slice(&mask);
    d[28] = lo(t);
    d[29] = lo(t);
    d[30] = lo(i1);
    d[31] = lo(i2);
    d[32] = lo(t >> 8);
    d[33] = lo(t >> 8);
    d[34] = lo(i1 >> 8);
    d[35] = lo(i2 >> 8);
    Ok(wrap(d))
}

/// Actuation (and Rapid Trigger) for the given device key indices.
/// interval1 = RT press sensitivity, interval2 = RT release.
pub fn build_trigger(
    mode: i64,
    key_indices: &[i64],
    travel_mm: f64,
    rt_press_mm: f64,
    rt_release_mm: f64,
) -> Result<Report> {
    build_trigger_raw(
        mode,
        key_indices,
        mm_to_raw(travel_mm) as i64,
        mm_to_raw(rt_press_mm) as i64,
        mm_to_raw(rt_release_mm) as i64,
    )
}

/// Enable the live analog travel stream for the given keys (cmd 33, sub 2).
pub fn build_open_trigger_test(key_indices: &[i64]) -> Result<Report> {
    let mask = keymask(key_indices)?;
    let mut d = pkt(33);
    d[4] = 24;
    d[5] = 2;
    d[6..28].copy_from_slice(&mask);
    Ok(wrap(d))
}

fn trigger_sub(sub: u8) -> Report {
    let mut d = pkt(33);
    d[4] = 24;
    d[5] = sub;
    wrap(d)
}

pub fn build_close_trigger_test() -> Report {
    trigger_sub(3)
}

/// Wipes every key's actuation. Refused by [`dangerous_command_reason`].
pub fn build_reset_trigger() -> Report {
    trigger_sub(6)
}

pub fn build_read_max_trigger_travel() -> Report {
    trigger_sub(4)
}

pub fn build_poll_rate(rate: i64) -> Report {
    let mut d = pkt(33);
    d[5] = 9;
    d[6] = 1;
    d[7] = lo(rate);
    wrap(d)
}

pub fn build_remap(index: i64) -> Report {
    let mut d = pkt(33);
    d[4] = 24;
    d[5] = 7;
    d[6] = lo(index.div_euclid(22));
    d[7] = lo(index.rem_euclid(22));
    wrap(d)
}

fn paged_keymap_packets(table: &[u8], layer_byte: u8) -> Vec<Report> {
    table
        .chunks(56)
        .enumerate()
        .map(|(page, part)| {
            let mut d = pkt(24);
            d[1] = layer_byte;
            d[2] = ((page >> 8) & 0xFF) as u8;
            d[3] = (page & 0xFF) as u8;
            d[4] = part.len() as u8;
            d[5..5 + part.len()].copy_from_slice(part);
            wrap(d)
        })
        .collect()
}

fn table_528(raw: &[u8]) -> Vec<u8> {
    let mut t = vec![0u8; KEYMAP_TABLE_BYTES];
    let n = raw.len().min(KEYMAP_TABLE_BYTES);
    t[..n].copy_from_slice(&raw[..n]);
    t
}

/// Fn-layer key table (cmd 24, layer 2), sent verbatim.
pub fn build_fn_keymap_table(raw_528: &[u8]) -> Vec<Report> {
    paged_keymap_packets(&table_528(raw_528), 2)
}

/// Base-layer key table (cmd 24, layer 0), sent verbatim.
pub fn build_base_keymap_raw(table: &[u8]) -> Vec<Report> {
    paged_keymap_packets(&table_528(table), 0)
}

pub fn build_read_keymap_init(fn_layer: bool) -> Report {
    let mut d = pkt(24);
    d[1] = if fn_layer { 130 } else { 128 };
    wrap(d)
}

// ---- Fn-layer entries and the firmware's own Fn keys (cmd 14) ----

/// HID usages of F13 and F14: keys no ordinary keyboard has, offered by the vendor's own key picker as plain
/// keys `{code1: 0, hidCode: 0x68 / 0x69, code3: 0, code4: 0}` (`config__keys.json` L98-99).
pub const HID_F13: u8 = 0x68;
pub const HID_F14: u8 = 0x69;

/// A keymap entry that sends one plain key: `[0, hid, 0, 0]`, the shape the vendor writes for a plain key on
/// either layer (`setFnKeyValue`, deobfuscated.js L1111-1170; capture: base remap Z -> B is `00 05 00 00`).
pub fn plain_keymap_entry(hid: u8) -> [u8; 4] {
    [0, hid, 0, 0]
}

/// The 4-byte entry of key `index` in a 528-byte layer image; None past its end.
pub fn keymap_entry(table: &[u8], index: usize) -> Option<[u8; 4]> {
    let off = index.checked_mul(4)?;
    table.get(off..off + 4).map(|e| [e[0], e[1], e[2], e[3]])
}

/// The Fn-key state request (cmd 14, `initFnKeyState`, deobfuscated.js L1177-1185). Read-only: the vendor
/// sends it at every connect (capture: `0e 00 ..` answered by `0e 00 00 00 16 ..`).
pub fn build_read_fn_key_state() -> Report {
    wrap(pkt(14))
}

/// The keys whose Fn function is the firmware's own: bit `r` of payload byte `c` is key `r * 22 + c`, six rows
/// (deobfuscated.js L267-285). The vendor shows these as "not remappable" on the Fn layer and never lets its
/// user change them (decoded wmIndex L5967 and L6621). None if `body` is not a cmd-14 reply.
pub fn parse_fn_key_state(body: &[u8]) -> Option<std::collections::BTreeSet<usize>> {
    if body.len() < 5 || body[0] != 14 {
        return None;
    }
    let length = body[4] as usize;
    // The vendor takes the mask only when `length > 0 && body.len() > length + 5`.
    if length == 0 || body.len() <= length + 5 {
        return None;
    }
    let mut keys = std::collections::BTreeSet::new();
    for (col, &byte) in body[5..5 + length].iter().enumerate() {
        for row in 0..6 {
            if (byte >> row) & 1 == 1 {
                keys.insert(row * ROW_STRIDE + col);
            }
        }
    }
    Some(keys)
}

pub fn build_revise(a: i64, b: i64) -> Report {
    let mut d = pkt(33);
    d[4] = 24;
    d[5] = lo(a);
    d[6] = lo(b);
    wrap(d)
}

/// Calibration: all-key 8/0 start, 8/1 stop; any-key 15/0 start, 16/0 stop.
pub fn build_calibration(start: bool, any_key: bool) -> Report {
    if any_key {
        build_revise(if start { 15 } else { 16 }, 0)
    } else {
        build_revise(8, if start { 0 } else { 1 })
    }
}

/// One key's stored trigger config (readTriggerData, cmd 33 sub 5).
pub fn build_read_trigger_config(index: i64) -> Report {
    let mut d = pkt(33);
    d[4] = 24;
    d[5] = 5;
    d[6] = lo(index.div_euclid(22));
    d[7] = lo(index.rem_euclid(22));
    wrap(d)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TriggerConfig {
    pub mode: u8,
    pub travel: u16,
    pub interval1: u16,
    pub interval2: u16,
    pub row: u8,
    pub col: u8,
    pub index: usize,
}

/// Decode the cmd-33 sub-5 readTriggerData reply BODY.
pub fn parse_trigger_config(body: &[u8]) -> Option<TriggerConfig> {
    if body.len() < 17 || body[0] != 33 || body[5] != 5 {
        return None;
    }
    let (row, col) = (body[15], body[16]);
    Some(TriggerConfig {
        mode: body[6],
        travel: ((body[11] as u16) << 8) | body[7] as u16,
        interval1: ((body[13] as u16) << 8) | body[9] as u16,
        interval2: ((body[14] as u16) << 8) | body[10] as u16,
        row,
        col,
        index: row as usize * ROW_STRIDE + col as usize,
    })
}

/// Whether a raw input report (report id first) is a live travel frame: `r[7]`/`r[8]` row and column, `r[9]`/`r[10]`
/// depth. Told by the sub-command alone, as the vendor's page does (`body[5] == 1`). Not by the length byte `r[5]`: the
/// board says 5 in the frames of a fast move and 3 in those of a slow one and in the final 0.00 of a release.
pub fn is_travel_frame(r: &[u8]) -> bool {
    r.len() >= 11 && r[1] == 33 && r[6] == 1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TravelSample {
    pub row: u8,
    pub col: u8,
    /// 0.01 mm units.
    pub travel: u16,
}

/// Decode a LIVE travel-test stream frame body (`body[5] == 1`). Like the
/// Python reference this does not check the frame type; callers do.
/// Panics on a body shorter than 10 bytes, as Python raises IndexError.
pub fn parse_trigger_read(body: &[u8]) -> TravelSample {
    TravelSample {
        row: body[6],
        col: body[7],
        travel: body[8] as u16 | ((body[9] as u16) << 8),
    }
}

// ------------------------------------------------------- SOCD / PRCS (cmd 36)

pub fn build_prcs_power(on: bool) -> Report {
    let mut d = pkt(36);
    d[1] = 3;
    d[4] = 1;
    d[5] = on as u8;
    wrap(d)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrcsPair {
    /// ZERO-based wire model (0..=3).
    pub model: i64,
    pub key1_hid: i64,
    pub key2_hid: i64,
}

/// Up to 20 pairs in two pages of 10.
pub fn build_prcs(pairs: &[PrcsPair]) -> Result<Vec<Report>> {
    if pairs.len() > 20 {
        return Err(ProtocolError::TooManyPrcsPairs(pairs.len()));
    }
    if let Some(p) = pairs.iter().find(|p| !(0..=PRCS_MODEL_MAX).contains(&p.model)) {
        return Err(ProtocolError::PrcsModelOutOfRange(p.model));
    }
    Ok((0..2usize)
        .map(|page| {
            let mut d = pkt(36);
            d[2] = ((page >> 8) & 0xFF) as u8;
            d[3] = (page & 0xFF) as u8;
            d[4] = 40;
            for j in 0..10 {
                if let Some(p) = pairs.get(page * 10 + j) {
                    d[j * 4 + 5] = 1;
                    d[j * 4 + 6] = lo(p.model);
                    d[j * 4 + 7] = lo(p.key1_hid);
                    d[j * 4 + 8] = lo(p.key2_hid);
                }
            }
            wrap(d)
        })
        .collect())
}

// --------------------------------------------------------------- misc (cmd 20)

pub fn build_gamepad_mode(mode: i64) -> Report {
    let mut d = pkt(20);
    d[1] = 3;
    d[4] = 1;
    d[5] = lo(mode);
    wrap(d)
}

pub fn build_win_lock(
    disable_win: bool,
    disable_shift_tab: bool,
    disable_alt_tab: bool,
    disable_alt_f4: bool,
    win_lock_on: bool,
) -> Report {
    let mut d = pkt(20);
    d[4] = 1;
    d[12] = disable_win as u8;
    d[13] = disable_shift_tab as u8;
    d[14] = disable_alt_tab as u8;
    d[15] = disable_alt_f4 as u8;
    d[18] = win_lock_on as u8;
    wrap(d)
}

/// Factory reset. Refused by [`dangerous_command_reason`].
pub fn build_reset_keyboard() -> Report {
    let mut d = pkt(20);
    d[4] = 1;
    d[5] = 1;
    wrap(d)
}

/// Why a raw body must NOT be sent blind, or `None`.
pub fn dangerous_command_reason(body: &[u8]) -> Option<String> {
    let b = body;
    if b.len() < 7 {
        return None;
    }
    if b[0] == 20 && b[1] == 0 && b[5] == 1 {
        return Some("cmd 20 [5]=1 is resetKeyboard (factory reset)".into());
    }
    if b[0] == 33 && b[4] == 24 {
        if b[5] == 6 {
            return Some("cmd 33 sub 6 is resetTrigger (wipes every key's actuation)".into());
        }
        if (b[5] == 8 || b[5] == 15) && b[6] == 0 {
            return Some(format!(
                "cmd 33 sub {}/0 arms calibration (wipes stored calibration; \
                 use the Calibration tab, which disarms on abort)",
                b[5]
            ));
        }
    }
    None
}

pub fn build_heartbeat() -> Report {
    wrap(pkt(1))
}

pub fn build_music_rhythm(on: bool) -> Report {
    let mut d = pkt(23);
    d[4] = 2;
    d[5] = on as u8;
    d[6] = on as u8;
    wrap(d)
}

// ------------------------------------------------------- device info (cmd 13)

pub fn build_device_info_query() -> Report {
    wrap(pkt(13))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// 0 = model/firmware string, 1 = build date.
    pub index: u8,
    pub text: String,
}

pub fn parse_device_info(body: &[u8]) -> Option<DeviceInfo> {
    if body.len() < 6 || body[0] != 13 {
        return None;
    }
    let length = body[4] as usize;
    let end = (5 + length).min(body.len());
    let mut raw = &body[5..end];
    if let Some(nul) = raw.iter().position(|&c| c == 0) {
        raw = &raw[..nul];
    }
    // ASCII with errors="replace": one U+FFFD per non-ASCII byte.
    let text = raw
        .iter()
        .map(|&c| if c < 0x80 { c as char } else { '\u{FFFD}' })
        .collect();
    Some(DeviceInfo { index: body[3], text })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InitInfo {
    pub charging: bool,
    pub battery: u8,
    pub tri_mode: u8,
    pub is_prcs: bool,
    pub is_any_key_calibration: bool,
    pub is_custom_light: bool,
    pub is_more_switch: bool,
    pub is_poll_rate: bool,
    pub is_dead_band: bool,
    pub is_music_rhythm: bool,
    pub is_all_and_6key_switch: bool,
    pub is_high_precision: bool,
    pub is_gamepad: bool,
    pub is_rs: bool,
    pub is_rkrt: bool,
    pub is_music_rhythm_on: bool,
    pub is_6key_mode: bool,
}

/// Decode the cmd-1 initInfo/heartbeat reply BODY.
pub fn parse_init_info(body: &[u8]) -> Option<InitInfo> {
    if body.len() < 23 || body[0] != 1 || body[4] != 0x11 {
        return None;
    }
    let (f1, f2) = (body[17], body[18]);
    Some(InitInfo {
        charging: body[8] != 0,
        battery: body[9],
        tri_mode: body[10],
        is_prcs: body[14] == 1,
        is_any_key_calibration: f1 & 0x01 != 0,
        is_custom_light: f1 & 0x02 != 0,
        is_more_switch: f1 & 0x04 != 0,
        is_poll_rate: f1 & 0x08 != 0,
        is_dead_band: f1 & 0x10 != 0,
        is_music_rhythm: f1 & 0x20 != 0,
        is_all_and_6key_switch: f1 & 0x80 != 0,
        is_high_precision: f2 & 0x01 != 0,
        is_gamepad: f2 & 0x04 != 0,
        is_rs: f2 & 0x08 != 0,
        is_rkrt: f2 & 0x10 != 0,
        is_music_rhythm_on: body[21] != 0,
        is_6key_mode: body[22] & 0x01 != 0,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaxTriggerTravel {
    pub unit_numerator: u8,
    pub divisor: u32,
    pub unit_mm: f64,
    pub max_travel_raw: u16,
    pub min_travel_raw: u8,
    pub max_travel_mm: f64,
    pub min_travel_mm: f64,
}

pub fn parse_max_trigger_travel(body: &[u8], high_precision: bool) -> Option<MaxTriggerTravel> {
    if body.len() < 11 || body[0] != 33 || body[5] != 4 {
        return None;
    }
    let numer = if body[7] != 0 { body[7] } else { 10 };
    let divisor: u32 = if high_precision { 1000 } else { 100 };
    let unit_mm = numer as f64 / divisor as f64;
    let max_raw = ((body[9] as u16) << 8) | body[6] as u16;
    let min_raw = body[10];
    Some(MaxTriggerTravel {
        unit_numerator: numer,
        divisor,
        unit_mm,
        max_travel_raw: max_raw,
        min_travel_raw: min_raw,
        max_travel_mm: max_raw as f64 * unit_mm,
        min_travel_mm: min_raw as f64 * unit_mm,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_report_is_64_bytes_with_report_id() {
        for r in [build_heartbeat(), build_close_trigger_test(), build_read_trigger_config(131)] {
            assert_eq!(r.len(), REPORT_LEN);
            assert_eq!(r[0], REPORT_ID);
        }
    }

    #[test]
    fn dangerous_frames_are_flagged_by_their_own_builders() {
        assert!(dangerous_command_reason(&build_reset_trigger()[1..]).is_some());
        assert!(dangerous_command_reason(&build_reset_keyboard()[1..]).is_some());
        assert!(dangerous_command_reason(&build_calibration(true, false)[1..]).is_some());
        assert!(dangerous_command_reason(&build_calibration(false, false)[1..]).is_none());
    }
}
