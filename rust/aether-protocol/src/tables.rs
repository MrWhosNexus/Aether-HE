//! WIN60 HE paged tables: switch profiles (cmd 37), dead bands (cmd 38),
//! macros (cmd 25) and the base keymap composition (cmd 24). Port of the
//! matching part of `protocol.py`; facts and capture references are in the
//! Python docstrings.

use super::{lo, paged_keymap_packets, pkt, table_528, wrap, ProtocolError, Report, Result,
            KEYMAP_TABLE_BYTES};
use std::collections::{BTreeMap, BTreeSet};

/// One chunk of a paged read-back: `{page, data}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableChunk {
    pub page: usize,
    pub data: Vec<u8>,
}

fn value_err(m: impl Into<String>) -> ProtocolError {
    ProtocolError::Value(m.into())
}

/// `[cmd, 1, page_hi, page_lo, len, payload...]` in 58-byte pages.
fn paged_table_packets(cmd: u8, values: &[i64]) -> Vec<Report> {
    values
        .chunks(58)
        .enumerate()
        .map(|(page, part)| {
            let mut d = pkt(cmd);
            d[1] = 1;
            d[2] = ((page >> 8) & 0xFF) as u8;
            d[3] = (page & 0xFF) as u8;
            d[4] = part.len() as u8;
            for (i, v) in part.iter().enumerate() {
                d[5 + i] = lo(*v);
            }
            wrap(d)
        })
        .collect()
}

/// `body = [cmd, sub, page_hi, page_lo, len, payload...]`.
fn parse_chunk(body: &[u8], cmd: u8, sub: u8) -> Option<TableChunk> {
    if body.len() < 6 || body[0] != cmd || body[1] != sub {
        return None;
    }
    let page = ((body[2] as usize) << 8) | body[3] as usize;
    let length = body[4] as usize;
    if length == 0 || 5 + length > body.len() {
        return None;
    }
    Some(TableChunk { page, data: body[5..5 + length].to_vec() })
}

/// The flat table, only when every page (58-byte stride) arrived.
fn assemble(chunks: &[Option<TableChunk>], size: usize) -> Option<Vec<u8>> {
    let mut table = vec![0u8; size];
    let mut seen = BTreeSet::new();
    for ch in chunks.iter().flatten() {
        let start = ch.page * 58;
        let room = size.saturating_sub(start);
        let data = &ch.data[..ch.data.len().min(room)];
        if data.is_empty() {
            continue;
        }
        table[start..start + data.len()].copy_from_slice(data);
        seen.insert(ch.page);
    }
    (seen.len() >= size.div_ceil(58)).then_some(table)
}

// ---- switch profiles (cmd 37) ----

pub const SWITCH_TABLE_BYTES: usize = 132;

/// Per-key switch profile ids. `base_table` = the board's current table
/// (read-modify-write); without it every other key gets `default_switch`.
pub fn build_switch_table(
    switch_by_index: &BTreeMap<i64, i64>,
    default_switch: i64,
    key_count: usize,
    base_table: Option<&[u8]>,
) -> Result<Vec<Report>> {
    let mut values: Vec<i64> = match base_table {
        Some(b) => {
            let mut v: Vec<i64> = b.iter().take(key_count).map(|&x| x as i64).collect();
            v.resize(key_count, 0);
            v
        }
        None => vec![default_switch; key_count],
    };
    for (&idx, &sid) in switch_by_index {
        if !(0..=0xFF).contains(&sid) {
            return Err(value_err(format!("switch id {sid} is not a byte")));
        }
        if idx >= 0 && (idx as usize) < values.len() {
            values[idx as usize] = sid;
        }
    }
    Ok(paged_table_packets(37, &values))
}

pub fn build_read_switch_list() -> Report {
    wrap(pkt(37))
}

/// Switch ids the board offers (cmd 37 sub 0 reply BODY).
pub fn parse_switch_list(body: &[u8]) -> Option<Vec<u8>> {
    if body.len() < 7 || body[0] != 37 || body[1] != 0 {
        return None;
    }
    let length = body[4] as usize;
    if length < 2 || 5 + length > body.len() {
        return None;
    }
    let payload = &body[5..5 + length];
    let count = ((payload[0] as usize) << 8) | payload[1] as usize;
    let ids: Vec<u8> = payload[2..].iter().take(count).copied().collect();
    (ids.len() == count).then_some(ids)
}

pub fn build_read_switch_table() -> Report {
    let mut d = pkt(37);
    d[1] = 2;
    wrap(d)
}

pub fn parse_switch_chunk(body: &[u8]) -> Option<TableChunk> {
    parse_chunk(body, 37, 2)
}

pub fn assemble_switch_table(chunks: &[Option<TableChunk>]) -> Option<Vec<u8>> {
    assemble(chunks, SWITCH_TABLE_BYTES)
}

// ---- dead bands (cmd 38) ----

pub const DEADBAND_TABLE_BYTES: usize = 264;

/// Per-key `[top, bottom]` dead bands in 0.01 mm. `base_table` = the board's
/// current table (read-modify-write, what the driver does).
pub fn build_deadband_table(
    deadband_by_index: &BTreeMap<i64, (i64, i64)>,
    default_top: i64,
    default_bottom: i64,
    key_count: usize,
    base_table: Option<&[u8]>,
) -> Result<Vec<Report>> {
    let mut values: Vec<i64> = match base_table {
        Some(b) => {
            let mut v: Vec<i64> = b.iter().take(key_count * 2).map(|&x| x as i64).collect();
            v.resize(key_count * 2, 0);
            v
        }
        None => (0..key_count).flat_map(|_| [default_top, default_bottom]).collect(),
    };
    for (&idx, &(top, bottom)) in deadband_by_index {
        if idx >= 0 && (idx as usize) < key_count {
            if !((0..=0xFF).contains(&top) && (0..=0xFF).contains(&bottom)) {
                return Err(value_err(format!(
                    "dead band {top}/{bottom} for key {idx} outside 0..255 (0.01 mm units)"
                )));
            }
            values[idx as usize * 2] = top;
            values[idx as usize * 2 + 1] = bottom;
        }
    }
    Ok(paged_table_packets(38, &values))
}

pub fn build_read_deadband() -> Report {
    wrap(pkt(38))
}

pub fn parse_deadband_chunk(body: &[u8]) -> Option<TableChunk> {
    parse_chunk(body, 38, 0)
}

pub fn assemble_deadband_table(chunks: &[Option<TableChunk>]) -> Option<Vec<u8>> {
    assemble(chunks, DEADBAND_TABLE_BYTES)
}

// ---- macros (cmd 25) ----

pub const MACRO_SLOTS: i64 = 10;
pub const MACRO_SLOT_BYTES: usize = 256;
pub const MACRO_EVENT_DOWN: u8 = 0x10;
pub const MACRO_EVENT_UP: u8 = 0x00;
pub const MACRO_MAX_EVENTS: usize = (MACRO_SLOT_BYTES - 8) / 4;
pub const MACRO_MAX_DELAY_MS: i64 = 0xFFFF;
pub const MACRO_MAX_REPEAT: i64 = 0xFFFF;
pub const MACRO_PLAY_ONCE: i64 = 0;
pub const MACRO_PLAY_REPEAT: i64 = 1;
/// Source-only, not verified on hardware.
pub const MACRO_PLAY_TOGGLE: i64 = 2;
/// Source-only, not verified on hardware.
pub const MACRO_PLAY_HOLD: i64 = 3;
pub const KEYMAP_TYPE_MACRO: u8 = 0x10;

/// `(delay_before_ms, hid, is_down)`: the Aether/base-driver convention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacroEvent {
    pub delay: i64,
    pub hid: i64,
    pub down: bool,
}

pub fn validate_macro_events(events: &[MacroEvent]) -> Result<Vec<MacroEvent>> {
    for ev in events {
        if !(0..=0xFF).contains(&ev.hid) {
            return Err(value_err(format!("macro HID usage must be 0..255, got {}", ev.hid)));
        }
        if !(0..=MACRO_MAX_DELAY_MS).contains(&ev.delay) {
            return Err(value_err(format!(
                "macro delay must be 0..{MACRO_MAX_DELAY_MS} ms, got {}", ev.delay
            )));
        }
    }
    if events.len() > MACRO_MAX_EVENTS {
        return Err(value_err(format!("macro too long: max {MACRO_MAX_EVENTS} events")));
    }
    Ok(events.to_vec())
}

fn check_slot(slot: i64) -> Result<()> {
    if (0..MACRO_SLOTS).contains(&slot) {
        Ok(())
    } else {
        Err(value_err("macro slot out of range 0..9"))
    }
}

/// The 256-byte slot image; empty `events` = the all-zero "unused" image.
pub fn build_macro_table(
    slot: i64,
    events: &[MacroEvent],
    repeat_count: i64,
    play_mode: i64,
) -> Result<Vec<u8>> {
    check_slot(slot)?;
    let events = validate_macro_events(events)?;
    if !(0..=3).contains(&play_mode) {
        return Err(value_err(format!("macro play mode must be 0..3, got {play_mode}")));
    }
    if !(0..=MACRO_MAX_REPEAT).contains(&repeat_count) {
        return Err(value_err(format!("macro repeat count must be 0..{MACRO_MAX_REPEAT}")));
    }
    let mut t = vec![0u8; MACRO_SLOT_BYTES];
    if events.is_empty() {
        return Ok(t);
    }
    let n = events.len() * 4;
    t[0] = slot as u8;
    t[1] = play_mode as u8;
    t[2] = (n >> 8) as u8;
    t[3] = n as u8;
    t[4] = (repeat_count >> 8) as u8;
    t[5] = repeat_count as u8;
    for (i, ev) in events.iter().enumerate() {
        // wire delay = the NEXT event's wait-before; the last gets 0
        let after = events.get(i + 1).map_or(0, |e| e.delay);
        let off = 8 + i * 4;
        t[off] = ev.hid as u8;
        t[off + 1] = if ev.down { MACRO_EVENT_DOWN } else { MACRO_EVENT_UP };
        t[off + 2] = (after >> 8) as u8;
        t[off + 3] = after as u8;
    }
    Ok(t)
}

/// The 5 cmd-25 write packets of a slot (58-byte pages).
pub fn build_macro_packets(
    slot: i64,
    events: &[MacroEvent],
    repeat_count: i64,
    play_mode: i64,
) -> Result<Vec<Report>> {
    let table = build_macro_table(slot, events, repeat_count, play_mode)?;
    Ok(table
        .chunks(58)
        .enumerate()
        .map(|(page, part)| {
            let mut d = pkt(25);
            d[1] = lo(slot);
            d[2] = (page >> 8) as u8;
            d[3] = page as u8;
            d[4] = part.len() as u8;
            d[5..5 + part.len()].copy_from_slice(part);
            wrap(d)
        })
        .collect())
}

/// The 5 cmd-25 write packets of a slot image given as raw bytes (the original-state backup writes back
/// exactly what it read). `table` must be the whole 256-byte image.
pub fn build_macro_raw(slot: i64, table: &[u8]) -> Result<Vec<Report>> {
    check_slot(slot)?;
    if table.len() != MACRO_SLOT_BYTES {
        return Err(value_err(format!("macro image must be {MACRO_SLOT_BYTES} bytes, got {}", table.len())));
    }
    Ok(table
        .chunks(58)
        .enumerate()
        .map(|(page, part)| {
            let mut d = pkt(25);
            d[1] = lo(slot);
            d[2] = (page >> 8) as u8;
            d[3] = page as u8;
            d[4] = part.len() as u8;
            d[5..5 + part.len()].copy_from_slice(part);
            wrap(d)
        })
        .collect())
}

pub fn build_read_macro(slot: i64) -> Result<Report> {
    check_slot(slot)?;
    let mut d = pkt(25);
    d[1] = 0x80 | slot as u8;
    Ok(wrap(d))
}

pub fn parse_macro_chunk(body: &[u8], slot: i64) -> Option<TableChunk> {
    parse_chunk(body, 25, 0x80 | (slot as u8 & 0x0F))
}

/// Reassemble a macro slot from its read-back chunks (5 pages); None on a
/// partial read.
pub fn assemble_macro_table(chunks: &[Option<TableChunk>]) -> Option<Vec<u8>> {
    assemble(chunks, MACRO_SLOT_BYTES)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroSlot {
    pub slot: u8,
    pub play_mode: u8,
    pub repeat_count: u16,
    pub events: Vec<MacroEvent>,
}

/// Decode a slot image; None for a never-written (all 0xFF) or unused slot.
pub fn parse_macro_table(table: &[u8]) -> Option<MacroSlot> {
    if table.len() < 8 || table.iter().all(|&b| b == 0xFF) {
        return None;
    }
    let n = ((((table[2] as usize) << 8) | table[3] as usize) & !3).min(MACRO_SLOT_BYTES - 8);
    if n == 0 {
        return None;
    }
    let mut events = Vec::new();
    let mut prev_after = 0i64;
    let mut off = 8;
    while off < 8 + n {
        if off + 3 >= table.len() {
            break; // Python would IndexError on a short table; stop cleanly
        }
        let hid = table[off] as i64;
        let down = (table[off + 1] >> 4) & 1 == 1;
        let after = ((table[off + 2] as i64) << 8) | table[off + 3] as i64;
        events.push(MacroEvent { delay: prev_after, hid, down });
        prev_after = after;
        off += 4;
    }
    Some(MacroSlot {
        slot: table[0] & 0x7F,
        play_mode: table[1],
        repeat_count: ((table[4] as u16) << 8) | table[5] as u16,
        events,
    })
}

/// `[0x10, original hid, slot, 0]`: the keymap entry that fires a macro.
pub fn macro_keymap_entry(macro_slot: i64, hid_code: i64) -> [u8; 4] {
    [KEYMAP_TYPE_MACRO, lo(hid_code), lo(macro_slot), 0]
}

/// `{key index: macro slot}` for every macro entry of a keymap layer image.
pub fn parse_macro_bindings(table: &[u8]) -> BTreeMap<usize, u8> {
    (0..(table.len() / 4).min(132))
        .filter(|i| table[i * 4] == KEYMAP_TYPE_MACRO)
        .map(|i| (i, table[i * 4 + 2]))
        .collect()
}

// ---- base keymap (cmd 24) ----

/// Merge a base-layer read-back with the board defaults: a zero entry means
/// "firmware default" and is filled; a non-zero entry is board truth and kept;
/// `overrides` = Aether's own plain remaps `[0, hid, 0, 0]`.
pub fn compose_base_keymap(
    read_back: &[u8],
    default_hids: &BTreeMap<i64, i64>,
    layer_indices: &BTreeSet<i64>,
    overrides: &BTreeMap<i64, i64>,
) -> Vec<u8> {
    let mut t = table_528(read_back);
    for (&idx, &hid) in default_hids {
        if idx < 0 {
            continue;
        }
        let off = idx as usize * 4;
        if off + 4 > t.len() {
            continue;
        }
        if t[off..off + 4].iter().all(|&b| b == 0) {
            t[off] = layer_indices.contains(&idx) as u8;
            t[off + 1] = lo(hid);
        }
    }
    for (&idx, &hid) in overrides {
        if idx < 0 {
            continue;
        }
        let off = idx as usize * 4;
        if off + 4 <= t.len() {
            t[off..off + 4].copy_from_slice(&[0, lo(hid), 0, 0]);
        }
    }
    t
}

/// Whole-table base layer from the layout (write-only stubs; the driver
/// composes over the read-back instead, see [`compose_base_keymap`]).
pub fn build_base_keymap_table(
    default_hids: &BTreeMap<i64, i64>,
    overrides: &BTreeMap<i64, i64>,
    layer_indices: &BTreeSet<i64>,
) -> Vec<Report> {
    let mut t = vec![0u8; KEYMAP_TABLE_BYTES];
    for (&idx, &hid) in default_hids {
        let (h, code1) = match overrides.get(&idx) {
            Some(&o) => (o, 0),
            None => (hid, layer_indices.contains(&idx) as u8),
        };
        if idx >= 0 && (idx as usize) * 4 + 1 < t.len() {
            t[idx as usize * 4] = code1;
            t[idx as usize * 4 + 1] = lo(h);
        }
    }
    for (&idx, &hid) in overrides {
        if !default_hids.contains_key(&idx) && idx >= 0 && (idx as usize) * 4 + 1 < t.len() {
            t[idx as usize * 4 + 1] = lo(hid);
        }
    }
    paged_keymap_packets(&t, 0)
}

/// Keymap read-back chunk (cmd 24, `[1]` = 128 base / 130 Fn).
pub fn parse_keymap_chunk(body: &[u8], fn_layer: bool) -> Option<TableChunk> {
    let sub = if fn_layer { 130 } else { 128 };
    if body.len() < 6 || body[0] != 24 || body[1] != sub {
        return None;
    }
    let page = ((body[2] as usize) << 8) | body[3] as usize;
    let length = body[4] as usize;
    if length == 0 || 5 + length > body.len() {
        return None;
    }
    Some(TableChunk { page, data: body[5..5 + length].to_vec() })
}

/// Reassemble a 528-byte keymap layer (56-byte pages); None on a partial read.
pub fn assemble_keymap_table(chunks: &[Option<TableChunk>]) -> Option<Vec<u8>> {
    let mut t = vec![0u8; KEYMAP_TABLE_BYTES];
    let mut seen = BTreeSet::new();
    for ch in chunks.iter().flatten() {
        let start = ch.page * 56;
        let room = KEYMAP_TABLE_BYTES.saturating_sub(start).min(56);
        let data = &ch.data[..ch.data.len().min(room)];
        if data.is_empty() {
            continue;
        }
        t[start..start + data.len()].copy_from_slice(data);
        seen.insert(ch.page);
    }
    (seen.len() >= KEYMAP_TABLE_BYTES.div_ceil(56)).then_some(t)
}

#[cfg(test)]
mod macro_raw_tests {
    use super::*;

    #[test]
    fn raw_pages_equal_the_event_builder_for_the_same_image() {
        let events = [MacroEvent { delay: 0, hid: 4, down: true }, MacroEvent { delay: 20, hid: 4, down: false }];
        let image = build_macro_table(3, &events, 1, 0).unwrap();
        assert_eq!(build_macro_raw(3, &image).unwrap(), build_macro_packets(3, &events, 1, 0).unwrap());
    }

    #[test]
    fn raw_image_must_be_whole_and_the_slot_valid() {
        assert!(build_macro_raw(0, &[0u8; 255]).is_err());
        assert!(build_macro_raw(10, &[0u8; 256]).is_err());
    }
}
