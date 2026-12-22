//! Port of `protocol_mini60.py`: vendor HID protocol of the Aula MINI 60 HE PRO
//! (VID 0x0C45, PID 0x80A2 wired / 0xFEFE 2.4 GHz dongle). Pure builders and
//! parsers, no I/O. Golden-tested against Python
//! (`tools/golden/gen_mini60_golden.py` -> `tests/golden/mini60.json`).
//!
//! Frame envelope (no HID report id; [`to_report`] prepends the 0x00 hidapi
//! wants): `[0]=0xAA` (replies echo 0x55), `[1]` command, `[2]` chunk length,
//! `[3..4]` LE16 table offset, `[6]` last-chunk flag, `[8..]` payload. The
//! payload chunk is always `frame_len - 8` (wired 64 -> 56, dongle 32 -> 24),
//! so every builder takes a `frame_len` (default [`FRAME_LEN`] = wired 64;
//! Python's default arguments become explicit parameters here).
//!
//! DO NOT SEND, EVER: 0x4F (flash download), 0x0F (factory reset), 0x64
//! (calibration on). There are deliberately no builders for them
//! ([`DANGEROUS_CMDS`] lists them for recognition only).
//!
//! Python's "round()" is half-even: [`mm_to_raw`] uses `round_ties_even`.
//! Python `ValueError` maps to [`Mini60Error::Value`], `IndexError` (a reply
//! shorter than the field read) to [`Mini60Error::Index`].

use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mini60Error {
    /// Python `ValueError` (message kept for diagnostics only).
    Value(String),
    /// Python `IndexError`: a reply too short for the field being read.
    Index,
}

impl Mini60Error {
    /// The Python exception class name this error stands for.
    pub fn python_name(&self) -> &'static str {
        match self {
            Mini60Error::Value(_) => "ValueError",
            Mini60Error::Index => "IndexError",
        }
    }
}

impl fmt::Display for Mini60Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Mini60Error::Value(m) => write!(f, "{m}"),
            Mini60Error::Index => write!(f, "reply too short"),
        }
    }
}

impl std::error::Error for Mini60Error {}

pub type Result<T> = std::result::Result<T, Mini60Error>;

fn verr<T>(m: impl Into<String>) -> Result<T> {
    Err(Mini60Error::Value(m.into()))
}

/// `reply[i]` with Python's IndexError.
fn at(r: &[u8], i: usize) -> Result<u8> {
    r.get(i).copied().ok_or(Mini60Error::Index)
}

/// Python `round(x, nd)` (exact decimal, ties-to-even) via correctly rounded formatting.
fn round_dp(x: f64, nd: usize) -> f64 {
    format!("{x:.nd$}").parse().unwrap()
}

pub const MAGIC: u8 = 0xAA;
pub const REPLY_MAGIC: u8 = 0x55;
/// Wired USB-C (0C45:80A2) frame length, the default everywhere.
pub const FRAME_LEN: usize = 64;
/// 2.4 GHz dongle (0C45:FEFE) frame length.
pub const FRAME_LEN_WIRELESS: usize = 32;
/// Payload origin within the frame.
pub const PAYLOAD_START: usize = 8;
/// Wired paging stride 0x38 (rule: chunk = frame_len - 8).
pub const PAGE: usize = FRAME_LEN - PAYLOAD_START;
pub const TRIGGER_UNIT_MM: f64 = 0.01;

/// Payload chunk size for a frame length: `frame_len - 8` (wired 0x38, wireless 0x18).
pub fn page_size(frame_len: usize) -> Result<usize> {
    if frame_len <= PAYLOAD_START {
        return verr(format!("frame length {frame_len} leaves no payload space"));
    }
    Ok(frame_len - PAYLOAD_START)
}

pub const CMD_DEVICE_INFO: u8 = 0x10;
pub const CMD_CONFIG_READ: u8 = 0x11;
pub const CMD_KEY_TABLE_READ: u8 = 0x12;
/// Legacy alias of [`CMD_KEY_TABLE_READ`].
pub const CMD_TABLE12_READ: u8 = CMD_KEY_TABLE_READ;
pub const CMD_LIGHT_READ: u8 = 0x13;
pub const CMD_GET_CUSTOM_LED: u8 = 0x14;
/// Legacy alias of [`CMD_GET_CUSTOM_LED`].
pub const CMD_TABLE14_READ: u8 = CMD_GET_CUSTOM_LED;
pub const CMD_MACRO_READ: u8 = 0x15;
pub const CMD_ACTUATION_READ: u8 = 0x17;
pub const CMD_DKS_TRAVEL_READ: u8 = 0x18;
pub const CMD_CONFIG_WRITE: u8 = 0x21;
pub const CMD_KEY_TABLE_WRITE: u8 = 0x22;
pub const CMD_LIGHTING: u8 = 0x23;
pub const CMD_SET_CUSTOM_LED: u8 = 0x24;
pub const CMD_MACRO_WRITE: u8 = 0x25;
pub const CMD_ACTUATION: u8 = 0x27;
pub const CMD_DKS_TRAVEL_WRITE: u8 = 0x28;

/// NEVER-SEND commands (flash / factory reset / calibration-on), recognition only.
pub const DANGEROUS_CMDS: [u8; 3] = [0x0F, 0x4F, 0x64];

pub const CONFIG_TABLE_SIZE: usize = 0x40;
pub const KEY_TABLE_SIZE: usize = 0x200;
pub const TABLE12_SIZE: usize = KEY_TABLE_SIZE;
pub const KEY_RECORD_SIZE: usize = 4;
pub const KEY_RECORD_COUNT: usize = 128;
/// The vendor driver writes only records 0..125.
pub const KEY_WRITABLE_RECORDS: usize = 126;
pub const KEY_TABLE_WRITE_SIZE: usize = KEY_WRITABLE_RECORDS * KEY_RECORD_SIZE;

pub const KEY_PAGE_UNASSIGNED: u8 = 0;
pub const KEY_PAGE_MOUSE: u8 = 1;
pub const KEY_PAGE_KEYBOARD: u8 = 2;
pub const KEY_PAGE_CONSUMER: u8 = 3;
pub const KEY_PAGE_MACRO: u8 = 6;
pub const KEY_PAGE_DKS: u8 = 8;
pub const KEY_PAGE_MOD_TAP: u8 = 9;
pub const KEY_PAGE_TOGGLE: u8 = 10;
pub const KEY_PAGE_SOCD: u8 = 11;
pub const KEY_PAGE_RS: u8 = 12;
pub const KEY_PAGE_SYSTEM: u8 = 13;

pub const PAGE_TYPE_UNASSIGNED: u8 = KEY_PAGE_UNASSIGNED;
pub const PAGE_TYPE_MOUSE: u8 = KEY_PAGE_MOUSE;
pub const PAGE_TYPE_REMAP: u8 = KEY_PAGE_KEYBOARD;
pub const PAGE_TYPE_CONSUMER: u8 = KEY_PAGE_CONSUMER;
pub const PAGE_TYPE_MACRO: u8 = KEY_PAGE_MACRO;
pub const PAGE_TYPE_DKS: u8 = KEY_PAGE_DKS;
pub const PAGE_TYPE_MT: u8 = KEY_PAGE_MOD_TAP;
pub const PAGE_TYPE_TGL: u8 = KEY_PAGE_TOGGLE;
pub const PAGE_TYPE_SOCD: u8 = KEY_PAGE_SOCD;
pub const PAGE_TYPE_RS: u8 = KEY_PAGE_RS;
pub const PAGE_TYPE_SYSTEM: u8 = KEY_PAGE_SYSTEM;

/// Paired types: one record is written to BOTH key indices of the pair.
pub const PAIRED_PAGE_TYPES: [u8; 2] = [PAGE_TYPE_SOCD, PAGE_TYPE_RS];

/// Only 0x03 ("Key 1 Priority") has been captured.
pub const SOCD_MODE_KEY1_PRIORITY: u8 = 0x03;
pub const SOCD_MODES_UNVERIFIED: [u8; 3] = [0x01, 0x02, 0x04];
/// The SDK's four selectable SOCD values (sorted).
pub const SOCD_MODES_KNOWN: [u8; 4] = [0x01, 0x02, 0x03, 0x04];

pub const MT_DELAY_CAPTURED_DEFAULT: u8 = 0x28;
/// SOURCE-ONLY / UNVERIFIED unit of the mod-tap delay byte.
pub const MT_DELAY_UNIT_MS: i64 = 10;

pub const DKS_TABLE_SIZE: usize = 0x400;
pub const DKS_SLOT_SIZE: usize = 16;
pub const DKS_SLOT_COUNT: usize = DKS_TABLE_SIZE / DKS_SLOT_SIZE;
pub const DKS_USABLE_SLOTS: usize = 63;
pub const DKS_TRAVEL_POINTS: usize = 4;
/// DKS travel unit is 0.1 mm, NOT the actuation table's 0.01 mm.
pub const DKS_TRAVEL_UNIT_MM: f64 = 0.1;
pub const DKS_ACTION_SLOTS: usize = 4;
pub const DKS_ACTION_OFFSETS: [usize; 4] = [5, 7, 9, 11];
pub const DKS_TRIGGER_MASK_OFFSET: usize = 12;

pub const MACRO_SLOTS: usize = 100;
pub const MACRO_HEADER_SIZE: usize = MACRO_SLOTS * 4;
pub const MACRO_EVENT_SIZE: usize = 4;
pub const MACRO_EVENT_DOWN: u8 = 0xB0;
pub const MACRO_EVENT_UP: u8 = 0x30;
pub const MACRO_PLAY_ONCE: i64 = 0;
pub const MACRO_PLAY_REPEAT: i64 = 1;
/// "Press again to end": NOT CAPTURED.
pub const MACRO_PLAY_UNTIL_PRESSED: i64 = 2;
pub const ACT_TABLE_SIZE: usize = 0x3F0;
pub const ACT_RECORD_SIZE: usize = 8;

/// Whole 8-byte records per frame: `(frame_len - 8) // 8` (wired 7, wireless 3).
pub fn act_records_per_frame(frame_len: usize) -> Result<usize> {
    Ok(page_size(frame_len)? / ACT_RECORD_SIZE)
}

/// Actuation-table page offsets: wired 18 pages of 0x38, wireless 42 of 0x18.
pub fn act_page_offsets(frame_len: usize) -> Result<Vec<usize>> {
    Ok((0..ACT_TABLE_SIZE).step_by(page_size(frame_len)?).collect())
}

pub const ACT_RECORDS_PER_FRAME: usize = (FRAME_LEN - PAYLOAD_START) / ACT_RECORD_SIZE;
/// Wired actuation page offsets, 0x0000..0x03B8.
pub const ACT_PAGE_OFFSETS: [usize; 18] = {
    let mut a = [0usize; 18];
    let mut i = 0;
    while i < 18 {
        a[i] = i * PAGE;
        i += 1;
    }
    a
};

pub const CUSTOM_LED_COUNT: usize = 126;
pub const CUSTOM_LED_RECORD_SIZE: usize = 4;
pub const CUSTOM_LED_TABLE_SIZE: usize = CUSTOM_LED_COUNT * CUSTOM_LED_RECORD_SIZE;
pub const TABLE14_SIZE: usize = CUSTOM_LED_TABLE_SIZE;

/// Per-key RGB page offsets: wired 9 pages of 0x38, wireless 21 of 0x18.
pub fn custom_led_page_offsets(frame_len: usize) -> Result<Vec<usize>> {
    Ok((0..CUSTOM_LED_TABLE_SIZE).step_by(page_size(frame_len)?).collect())
}

/// Wired per-key RGB page offsets, 0x0000..0x01C0.
pub const CUSTOM_LED_PAGE_OFFSETS: [usize; 9] = {
    let mut a = [0usize; 9];
    let mut i = 0;
    while i < 9 {
        a[i] = i * PAGE;
        i += 1;
    }
    a
};

/// Dead-zone byte offset inside the FULL 56-byte page payload (55-byte legacy slices use 7).
pub const CONFIG_DEADZONE_OFFSET: usize = 8;

pub const LIGHT_MODE_STATIC: u8 = 0x01;
pub const LIGHT_MODE_SINGLE_POINT: u8 = 0x02;
pub const LIGHT_MODE_SINGLE_EXTINGUISH: u8 = 0x03;
pub const LIGHT_MODE_TWINKLING_STARS: u8 = 0x04;
pub const LIGHT_MODE_SNOWFLAKES: u8 = 0x05;
pub const LIGHT_MODE_RIOT_OF_FLOWERS: u8 = 0x06;
pub const LIGHT_MODE_DYNAMIC_BREATHING: u8 = 0x07;
pub const LIGHT_MODE_SPECTRAL_CYCLING: u8 = 0x08;
pub const LIGHT_MODE_COLORFUL_SPRINGS: u8 = 0x09;
pub const LIGHT_MODE_COLORFUL_DIVERSE: u8 = 0x0A;
pub const LIGHT_MODE_GO_WITH_THE_FLOW: u8 = 0x0B;
pub const LIGHT_MODE_TWIST_OF_FATE: u8 = 0x0C;
pub const LIGHT_MODE_VERGE_OF_EXPLODING: u8 = 0x0D;
pub const LIGHT_MODE_KILL_TWO_BIRDS: u8 = 0x0E;
pub const LIGHT_MODE_RIPPLE_SPREAD: u8 = 0x0F;
pub const LIGHT_MODE_FLOWING: u8 = 0x10;
pub const LIGHT_MODE_MOUNTAINS: u8 = 0x11;
pub const LIGHT_MODE_SLANTING_WIND: u8 = 0x12;
pub const LIGHT_MODE_SHUTTLING: u8 = 0x13;
/// 20: per-key RGB from the 0x24 table (HARDWARE-VERIFIED).
pub const LIGHT_MODE_CUSTOM: u8 = 0x14;

/// Mode byte -> menu label, in menu order.
pub const LIGHT_MODE_NAMES: [(u8, &str); 20] = [
    (LIGHT_MODE_STATIC, "Static constant brightness"),
    (LIGHT_MODE_SINGLE_POINT, "Single-point lighting"),
    (LIGHT_MODE_SINGLE_EXTINGUISH, "Single extinguish"),
    (LIGHT_MODE_TWINKLING_STARS, "twinkling stars"),
    (LIGHT_MODE_SNOWFLAKES, "Snowflakes flying everywhere"),
    (LIGHT_MODE_RIOT_OF_FLOWERS, "A riot of flowers"),
    (LIGHT_MODE_DYNAMIC_BREATHING, "Dynamic breathing"),
    (LIGHT_MODE_SPECTRAL_CYCLING, "Spectral Cycling"),
    (LIGHT_MODE_COLORFUL_SPRINGS, "Colorful springs gushing forth"),
    (LIGHT_MODE_COLORFUL_DIVERSE, "Colorful and diverse"),
    (LIGHT_MODE_GO_WITH_THE_FLOW, "Go with the flow"),
    (LIGHT_MODE_TWIST_OF_FATE, "A Twist of Fate"),
    (LIGHT_MODE_VERGE_OF_EXPLODING, "On the verge of exploding"),
    (LIGHT_MODE_KILL_TWO_BIRDS, "Kill two birds with one stone"),
    (LIGHT_MODE_RIPPLE_SPREAD, "Ripple spread"),
    (LIGHT_MODE_FLOWING, "Flowing continuously"),
    (LIGHT_MODE_MOUNTAINS, "Layer upon layer of mountains"),
    (LIGHT_MODE_SLANTING_WIND, "Slanting wind and drizzle"),
    (LIGHT_MODE_SHUTTLING, "shuttling back and forth"),
    (LIGHT_MODE_CUSTOM, "Custom (per-key RGB)"),
];

/// Travel in mm -> firmware units (0.01 mm), clamped non-negative; ties to even.
pub fn mm_to_raw(mm: f64) -> i64 {
    ((mm / TRIGGER_UNIT_MM).round_ties_even() as i64).max(0)
}

/// Firmware units (0.01 mm) -> travel in mm (rounded to 2 decimals).
pub fn raw_to_mm(raw: i64) -> f64 {
    round_dp(raw as f64 * TRIGGER_UNIT_MM, 2)
}

/// Prepend the Report ID byte hidapi.write() expects (these frames have none).
pub fn to_report(frame: &[u8], report_id: i64) -> Vec<u8> {
    let mut v = Vec::with_capacity(frame.len() + 1);
    v.push((report_id & 0xFF) as u8);
    v.extend_from_slice(frame);
    v
}

/// One empty `frame_len`-byte vendor frame. Refuses a chunk that cannot fit the
/// payload space and an offset beyond the 16-bit field.
fn frame(cmd: u8, length: usize, offset: usize, final_: bool, frame_len: usize) -> Result<Vec<u8>> {
    if length > page_size(frame_len)? {
        return verr(format!("chunk length {length:#04x} exceeds the frame's payload space"));
    }
    if offset > 0xFFFF {
        return verr(format!("table offset {offset:#06x} exceeds the 16-bit frame offset field"));
    }
    let mut f = vec![0u8; frame_len];
    f[0] = MAGIC;
    f[1] = cmd;
    f[2] = (length & 0xFF) as u8;
    f[3] = (offset & 0xFF) as u8;
    f[4] = ((offset >> 8) & 0xFF) as u8;
    f[6] = u8::from(final_);
    Ok(f)
}

// ---------------- device info (cmd 0x10) ----------------
/// The info blob is 56 bytes: wired reads it as ONE 0x38 chunk, the dongle pages it.
pub const DEVICE_INFO_SIZE: usize = 0x38;

/// The cmd-0x10 device-info read as a paged read of the 56-byte blob.
pub fn build_device_info_frames(frame_len: usize) -> Result<Vec<Vec<u8>>> {
    iter_paged_read_frames(CMD_DEVICE_INFO, DEVICE_INFO_SIZE, frame_len)
}

/// First frame of the 0x10 read (the whole read on the wired board).
pub fn build_device_info(frame_len: usize) -> Result<Vec<u8>> {
    build_device_info_frames(frame_len)?.into_iter().next().ok_or(Mini60Error::Index)
}

/// `(vid, pid)` from the offset-0 0x10 reply: LE16 at `reply[12..13]` / `reply[14..15]`.
pub fn parse_device_info(reply: &[u8]) -> Result<(u16, u16)> {
    let vid = u16::from(at(reply, 12)?) | (u16::from(at(reply, 13)?) << 8);
    let pid = u16::from(at(reply, 14)?) | (u16::from(at(reply, 15)?) << 8);
    Ok((vid, pid))
}

/// Shortest offset-0 0x10 reply that still carries the status bytes.
pub const DEVICE_STATUS_MIN_LEN: usize = PAYLOAD_START + 19;
/// Work-mode byte seen on the 2.4 GHz link in both dongle captures.
pub const WORK_MODE_WIRELESS: u8 = 0x02;

/// Firmware, work mode, battery and charge flag from the offset-0 0x10 reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceStatus {
    pub firmware: u16,
    /// `"1.55"` for the wire bytes `55 01`.
    pub version: String,
    pub work_mode: u8,
    /// `None` for a byte above 100.
    pub battery: Option<u8>,
    pub charging: bool,
}

/// The status bytes of the offset-0 0x10 reply (bare, or with a leading 0x00 report id).
///
/// CONFIRMED-BY-CAPTURE over the 2.4 GHz dongle only (the charging values 1/2 are SOURCE-ONLY).
/// The wired reply carries other values at these offsets, so a caller must present this over the
/// dongle only.
pub fn parse_device_status(reply: &[u8]) -> Result<DeviceStatus> {
    let r = match reply {
        [0, REPLY_MAGIC, ..] => &reply[1..],
        _ => reply,
    };
    if r.len() < DEVICE_STATUS_MIN_LEN {
        return verr(format!("0x10 reply too short for the status fields ({} bytes)", r.len()));
    }
    if r[0] != REPLY_MAGIC || r[1] != CMD_DEVICE_INFO {
        return verr("not a 0x10 device-info reply");
    }
    if r[3] != 0 || r[4] != 0 {
        return verr("status fields ride in the offset-0 chunk only");
    }
    let (lo, hi) = (r[16], r[17]);
    Ok(DeviceStatus {
        firmware: u16::from_le_bytes([lo, hi]),
        version: format!("{hi}.{:02}", u16::from(lo >> 4) * 10 + u16::from(lo & 0x0F)),
        work_mode: r[24],
        battery: Some(r[25]).filter(|&b| b <= 100),
        charging: matches!(r[26], 1 | 2),
    })
}

// ---------------- generic paged table reads ----------------
/// One empty paged-read request frame (`length` defaults to the full payload chunk: pass
/// `None`). Header only: magic, cmd, length, LE offset, last-chunk flag.
pub fn build_table_read(
    cmd: u8,
    offset: usize,
    length: Option<usize>,
    final_: bool,
    frame_len: usize,
) -> Result<Vec<u8>> {
    let length = match length {
        Some(l) => l,
        None => page_size(frame_len)?,
    };
    frame(cmd, length, offset, final_, frame_len)
}

/// The single 0x13 lighting-config read (length 0x10, final).
pub fn build_light_read(frame_len: usize) -> Result<Vec<u8>> {
    frame(CMD_LIGHT_READ, 0x10, 0, true, frame_len)
}

/// The cmd-0x17 read frames covering the whole 0x3F0-byte actuation table.
pub fn iter_actuation_reads(frame_len: usize) -> Result<Vec<Vec<u8>>> {
    let offsets = act_page_offsets(frame_len)?;
    let last = *offsets.last().unwrap();
    offsets
        .iter()
        .map(|&off| {
            build_table_read(CMD_ACTUATION_READ, off, Some(page_size(frame_len)?), off == last, frame_len)
        })
        .collect()
}

/// The cmd-0x11 frames reading the 0x40-byte game-mode table.
pub fn build_config_read_frames(frame_len: usize) -> Result<Vec<Vec<u8>>> {
    iter_paged_read_frames(CMD_CONFIG_READ, CONFIG_TABLE_SIZE, frame_len)
}

// ---------------- global config write / dead zone (cmd 0x21) ----------------
/// Copy of the game-mode page-0 payload with the TOP dead zone patched in (0.01 mm units).
/// Accepts the 56-byte full page (patches offset 8) or the 55-byte legacy slice (offset 7).
/// Values above 2.55 mm are rejected.
pub fn set_deadzone(config_payload: &[u8], mm: f64) -> Result<Vec<u8>> {
    let raw = mm_to_raw(mm);
    if raw > 0xFF {
        return verr("dead zone > 2.55 mm: field is a single byte");
    }
    let mut payload = config_payload.to_vec();
    if payload.len() == PAGE {
        payload[CONFIG_DEADZONE_OFFSET] = raw as u8;
    } else if payload.len() == PAGE - 1 {
        payload[CONFIG_DEADZONE_OFFSET - 1] = raw as u8;
    } else {
        return verr(format!("config payload must be {} or {} bytes", PAGE - 1, PAGE));
    }
    Ok(payload)
}

/// The cmd-0x21 frames writing the 0x40-byte game-mode table back (56- or 55-byte payload,
/// zero tail 56..63). Read-modify-write is mandatory: a partial write zeroes other settings.
pub fn build_config_write_frames(config_payload: &[u8], frame_len: usize) -> Result<Vec<Vec<u8>>> {
    let mut payload = config_payload.to_vec();
    if payload.len() == PAGE - 1 {
        payload.insert(0, 0);
    } else if payload.len() != PAGE {
        return verr(format!("config payload must be {} or {} bytes", PAGE - 1, PAGE));
    }
    payload.resize(CONFIG_TABLE_SIZE, 0);
    iter_paged_write_frames(CMD_CONFIG_WRITE, &payload, 0, frame_len)
}

// ---------------- lighting (cmd 0x23) ----------------
/// Colour / brightness / speed parameters of [`build_light`]. `Default` is Python's
/// defaults (0x90 0xEE 0x90, brightness 5, speed 4, alpha 0xFF, colorMode 1).
/// Every field is masked to a byte like Python's `& 0xFF`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightParams {
    pub r: i64,
    pub g: i64,
    pub b: i64,
    pub brightness: i64,
    pub speed: i64,
    pub alpha: i64,
    /// SDK `randomColor ? 1 : 0`: fixed-colour modes send 0, multicolour modes 1.
    pub color_mode: i64,
}

impl Default for LightParams {
    fn default() -> Self {
        LightParams { r: 0x90, g: 0xEE, b: 0x90, brightness: 0x05, speed: 0x04, alpha: 0xFF, color_mode: 1 }
    }
}

/// A 0x23 lighting frame: `[6]=1 [8]=mode [9..12]=R,G,B,alpha [16]=colorMode [17]=brightness
/// [18]=speed [22..23]=0xAA,0x55`. Use mode [`LIGHT_MODE_CUSTOM`] for per-key RGB.
pub fn build_light(mode: i64, p: &LightParams, frame_len: usize) -> Result<Vec<u8>> {
    let mut f = frame(CMD_LIGHTING, 0x10, 0, true, frame_len)?;
    f[8] = (mode & 0xFF) as u8;
    f[9] = (p.r & 0xFF) as u8;
    f[10] = (p.g & 0xFF) as u8;
    f[11] = (p.b & 0xFF) as u8;
    f[12] = (p.alpha & 0xFF) as u8;
    f[16] = (p.color_mode & 0xFF) as u8;
    f[17] = (p.brightness & 0xFF) as u8;
    f[18] = (p.speed & 0xFF) as u8;
    f[22] = 0xAA;
    f[23] = 0x55;
    Ok(f)
}

// ---------------- per-key RGB (0x14 read, 0x24 write) ----------------
/// The 504-byte custom-LED table from 126 `[r, g, b]` triples: record i = `[i, r, g, b]` at i*4.
pub fn build_custom_led_table(colors: &[[i64; 3]]) -> Result<Vec<u8>> {
    if colors.len() != CUSTOM_LED_COUNT {
        return verr(format!("need exactly {CUSTOM_LED_COUNT} (r, g, b) triples"));
    }
    let mut table = vec![0u8; CUSTOM_LED_TABLE_SIZE];
    for (i, c) in colors.iter().enumerate() {
        let base = i * CUSTOM_LED_RECORD_SIZE;
        table[base] = i as u8;
        table[base + 1] = (c[0] & 0xFF) as u8;
        table[base + 2] = (c[1] & 0xFF) as u8;
        table[base + 3] = (c[2] & 0xFF) as u8;
    }
    Ok(table)
}

/// The cmd-0x14 read frames covering the whole 504-byte per-key RGB table.
pub fn build_custom_led_read_frames(frame_len: usize) -> Result<Vec<Vec<u8>>> {
    iter_paged_read_frames(CMD_GET_CUSTOM_LED, CUSTOM_LED_TABLE_SIZE, frame_len)
}

/// The cmd-0x24 frames writing a full 504-byte per-key RGB table (HARDWARE-VERIFIED wired).
pub fn build_custom_led_write_frames(table: &[u8], frame_len: usize) -> Result<Vec<Vec<u8>>> {
    if table.len() != CUSTOM_LED_TABLE_SIZE {
        return verr(format!("custom LED table must be {CUSTOM_LED_TABLE_SIZE} bytes"));
    }
    iter_paged_write_frames(CMD_SET_CUSTOM_LED, table, 0, frame_len)
}

/// Reassemble 0x14 read replies into the 504-byte table, decoded to 126 `[ledId, r, g, b]`.
pub fn parse_custom_led_replies(replies: &[Vec<u8>]) -> Result<Vec<[u8; 4]>> {
    let mut table = vec![0u8; CUSTOM_LED_TABLE_SIZE];
    for reply in replies {
        if at(reply, 0)? != REPLY_MAGIC || at(reply, 1)? != CMD_GET_CUSTOM_LED {
            return verr("not a 0x14 custom-LED read reply");
        }
        let length = at(reply, 2)? as usize;
        let off = at(reply, 3)? as usize | ((at(reply, 4)? as usize) << 8);
        for j in 0..length {
            if off + j < CUSTOM_LED_TABLE_SIZE && PAYLOAD_START + j < reply.len() {
                table[off + j] = reply[PAYLOAD_START + j];
            }
        }
    }
    Ok((0..CUSTOM_LED_COUNT)
        .map(|i| {
            let b = i * CUSTOM_LED_RECORD_SIZE;
            [table[b], table[b + 1], table[b + 2], table[b + 3]]
        })
        .collect())
}

// ---------------- actuation / rapid trigger (cmd 0x27) ----------------
/// Input of one per-key actuation record: `(rt_flags, trip_mm[, rt_press_mm[, rt_release_mm
/// [, axis_type]]])`; omitted trailing fields are 0. `rt_flags` bit0 = rapid trigger.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ActRecordSpec {
    pub rt_flags: i64,
    pub trip_mm: f64,
    pub rt_press_mm: f64,
    pub rt_release_mm: f64,
    pub axis_type: i64,
}

/// Decoded actuation record (all-zero slots decode to `None`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActRecord {
    pub rt_flags: u8,
    pub trip_mm: f64,
    pub rt_press_mm: f64,
    pub rt_release_mm: f64,
    pub axis_type: u8,
}

/// 8-byte record: `[axisType][flags][trip LE16][RT press LE16][RT release LE16]`, 0.01 mm.
fn act_record(s: &ActRecordSpec) -> [u8; 8] {
    let t = mm_to_raw(s.trip_mm);
    let p = mm_to_raw(s.rt_press_mm);
    let rel = mm_to_raw(s.rt_release_mm);
    [
        (s.axis_type & 0xFF) as u8,
        (s.rt_flags & 0xFF) as u8,
        (t & 0xFF) as u8,
        ((t >> 8) & 0xFF) as u8,
        (p & 0xFF) as u8,
        ((p >> 8) & 0xFF) as u8,
        (rel & 0xFF) as u8,
        ((rel >> 8) & 0xFF) as u8,
    ]
}

/// One 0x27 frame writing `records` (`None` = leave the slot zero; at most
/// [`act_records_per_frame`]) at actuation-table byte `offset`; records pack from frame byte 8.
pub fn build_actuation_frame(
    offset: usize,
    records: &[Option<ActRecordSpec>],
    final_: bool,
    frame_len: usize,
) -> Result<Vec<u8>> {
    let per_frame = act_records_per_frame(frame_len)?;
    if records.len() > per_frame {
        return verr(format!("at most {per_frame} records per {frame_len}-byte frame"));
    }
    let mut f = frame(CMD_ACTUATION, page_size(frame_len)?, offset, final_, frame_len)?;
    for (slot, rec) in records.iter().enumerate() {
        if let Some(rec) = rec {
            let base = PAYLOAD_START + slot * ACT_RECORD_SIZE;
            f[base..base + ACT_RECORD_SIZE].copy_from_slice(&act_record(rec));
        }
    }
    Ok(f)
}

/// Decode the record slots of a 0x27 write or 0x17 read-reply frame; slot count is
/// `(len - 8) // 8`; all-zero slots are `None`.
pub fn parse_actuation_records(frame: &[u8]) -> Vec<Option<ActRecord>> {
    let slots = frame.len().saturating_sub(PAYLOAD_START) / ACT_RECORD_SIZE;
    (0..slots)
        .map(|slot| {
            let base = PAYLOAD_START + slot * ACT_RECORD_SIZE;
            let raw = &frame[base..base + ACT_RECORD_SIZE];
            if raw.iter().all(|&b| b == 0) {
                return None;
            }
            let le = |i: usize| i64::from(raw[i]) | (i64::from(raw[i + 1]) << 8);
            Some(ActRecord {
                rt_flags: raw[1],
                trip_mm: raw_to_mm(le(2)),
                rt_press_mm: raw_to_mm(le(4)),
                rt_release_mm: raw_to_mm(le(6)),
                axis_type: raw[0],
            })
        })
        .collect()
}

// ---------------- generic paging ----------------
/// Header-only read frames covering `size` table bytes in `frame_len - 8` chunks,
/// final flag on the last chunk.
fn iter_paged_read_frames(cmd: u8, size: usize, frame_len: usize) -> Result<Vec<Vec<u8>>> {
    let page = page_size(frame_len)?;
    let mut out = Vec::new();
    let mut off = 0;
    while off < size {
        let ln = page.min(size - off);
        out.push(build_table_read(cmd, off, Some(ln), off + ln >= size, frame_len)?);
        off += page;
    }
    Ok(out)
}

/// Write frames carrying `data` in `frame_len - 8` chunks starting at table byte `base`.
fn iter_paged_write_frames(cmd: u8, data: &[u8], base: usize, frame_len: usize) -> Result<Vec<Vec<u8>>> {
    let page = page_size(frame_len)?;
    let size = data.len();
    let mut out = Vec::new();
    let mut off = 0;
    while off < size {
        let ln = page.min(size - off);
        let mut f = frame(cmd, ln, base + off, off + ln >= size, frame_len)?;
        f[PAYLOAD_START..PAYLOAD_START + ln].copy_from_slice(&data[off..off + ln]);
        out.push(f);
        off += page;
    }
    Ok(out)
}

// ---------------- key table (0x12 read / 0x22 write) ----------------
/// Pagetype-2 keyboard remap record `[02][modifier bitmask][HID usage][00]`.
pub fn key_record_remap(hid_usage: i64, modifiers: i64) -> [u8; 4] {
    [KEY_PAGE_KEYBOARD, (modifiers & 0xFF) as u8, (hid_usage & 0xFF) as u8, 0]
}

/// Pagetype-6 macro-bind record `[06][macroIdx][playMode][loopCount]`.
pub fn key_record_macro(macro_index: i64, play_mode: i64, loop_count: i64) -> Result<[u8; 4]> {
    if !(0..MACRO_SLOTS as i64).contains(&macro_index) {
        return verr(format!("macro index must be 0..{}", MACRO_SLOTS - 1));
    }
    if ![MACRO_PLAY_ONCE, MACRO_PLAY_REPEAT, MACRO_PLAY_UNTIL_PRESSED].contains(&play_mode) {
        return verr("play mode must be 0 (once), 1 (repeat) or 2 (toggle)");
    }
    if !(0..=0xFF).contains(&loop_count) {
        return verr("loop count is a single byte (0..255)");
    }
    Ok([KEY_PAGE_MACRO, macro_index as u8, play_mode as u8, loop_count as u8])
}

/// The UNASSIGNED record `00 00 00 00`.
pub fn key_record_unassigned() -> [u8; 4] {
    [0, 0, 0, 0]
}

/// Pagetype-11 SOCD record `[0B][mode][hidA][hidB]` (PAIRED: write to both keys; only mode
/// 0x03 is captured, 1/2/4 are accepted but unverified).
pub fn key_record_socd(hid_a: i64, hid_b: i64, mode: i64) -> Result<[u8; 4]> {
    if !SOCD_MODES_KNOWN.iter().any(|&m| i64::from(m) == mode) {
        return verr("SOCD behaviour mode must be one of the SDK's four values [1, 2, 3, 4]");
    }
    Ok([PAGE_TYPE_SOCD, mode as u8, (hid_a & 0xFF) as u8, (hid_b & 0xFF) as u8])
}

/// Pagetype-12 RS (rapid snap) record `[0C][00][hidA][hidB]` (PAIRED like SOCD).
pub fn key_record_rs(hid_a: i64, hid_b: i64) -> [u8; 4] {
    [PAGE_TYPE_RS, 0, (hid_a & 0xFF) as u8, (hid_b & 0xFF) as u8]
}

/// Pagetype-9 mod-tap record `[09][tapHid][holdHid][delay]`; `delay` is the RAW byte (unit
/// unverified).
pub fn key_record_mt(delay: i64, tap_hid: i64, hold_hid: i64) -> Result<[u8; 4]> {
    if !(0..=0xFF).contains(&delay) {
        return verr("MT delay is a single byte (0..255)");
    }
    Ok([PAGE_TYPE_MT, (tap_hid & 0xFF) as u8, (hold_hid & 0xFF) as u8, delay as u8])
}

/// Pagetype-10 toggle record `[0A][hidUsage][00][00]`.
pub fn key_record_tgl(hid_usage: i64) -> [u8; 4] {
    [PAGE_TYPE_TGL, (hid_usage & 0xFF) as u8, 0, 0]
}

/// Pagetype-8 DKS record `[08][slot][00][00]`: a pointer into the DKS travel table.
pub fn key_record_dks(slot: i64) -> Result<[u8; 4]> {
    if !(0..DKS_SLOT_COUNT as i64).contains(&slot) {
        return verr(format!("DKS slot must be 0..{}", DKS_SLOT_COUNT - 1));
    }
    Ok([PAGE_TYPE_DKS, slot as u8, 0, 0])
}

// ---------------- key-table patching ----------------
/// Copy of a 504/512-byte key table with `record` patched in at key `index` (byte index*4).
pub fn apply_key_record(table: &[u8], index: i64, record: &[i64]) -> Result<Vec<u8>> {
    let mut table = table.to_vec();
    if table.len() != KEY_TABLE_SIZE && table.len() != KEY_TABLE_WRITE_SIZE {
        return verr(format!("key table must be {KEY_TABLE_WRITE_SIZE} or {KEY_TABLE_SIZE} bytes"));
    }
    let base = index.wrapping_mul(KEY_RECORD_SIZE as i64);
    if !(0..=(table.len() - KEY_RECORD_SIZE) as i64).contains(&base) {
        return verr(format!("key index {index} outside the table"));
    }
    if record.len() != KEY_RECORD_SIZE {
        return verr(format!("a key record is {KEY_RECORD_SIZE} bytes"));
    }
    let base = base as usize;
    for (k, v) in record.iter().enumerate() {
        table[base + k] = (v & 0xFF) as u8;
    }
    Ok(table)
}

/// Patch ONE paired-type (SOCD / RS) record onto BOTH keys of a pair.
pub fn apply_paired_key_record(table: &[u8], index_a: i64, index_b: i64, record: &[i64]) -> Result<Vec<u8>> {
    if record.len() != KEY_RECORD_SIZE {
        return verr(format!("a key record is {KEY_RECORD_SIZE} bytes"));
    }
    let pt = (record[0] & 0xFF) as u8;
    if !PAIRED_PAGE_TYPES.contains(&pt) {
        return verr(format!("pageType {} is not a paired type [11, 12] - do not mirror it", record[0]));
    }
    if index_a == index_b {
        return verr("a paired binding needs two distinct key indices");
    }
    let t = apply_key_record(table, index_a, record)?;
    apply_key_record(&t, index_b, record)
}

/// A decoded 4-byte key-table record (Python's dict with a `type` key).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyRecord {
    Unassigned,
    Keyboard { modifiers: u8, hid_usage: u8 },
    Macro { macro_index: u8, play_mode: u8, loop_count: u8 },
    Dks { page_type: u8, slot: u8 },
    /// `delay` is the raw byte (unit unverified).
    Mt { page_type: u8, tap_hid: u8, hold_hid: u8, delay: u8 },
    Tgl { page_type: u8, hid_usage: u8 },
    /// Always paired; `mode_confirmed` = `mode == 0x03`.
    Socd { page_type: u8, mode: u8, hid_a: u8, hid_b: u8, mode_confirmed: bool },
    /// Always paired.
    Rs { page_type: u8, hid_a: u8, hid_b: u8 },
    /// Recognised-but-undecoded type (mouse 1, consumer 3, system 13, ...).
    Raw { page_type: u8, bytes: [u8; 4] },
}

fn decode_key_record(r: [u8; 4]) -> KeyRecord {
    let [b0, b1, b2, b3] = r;
    if b0 == PAGE_TYPE_UNASSIGNED && b1 == 0 && b2 == 0 && b3 == 0 {
        return KeyRecord::Unassigned;
    }
    match b0 {
        PAGE_TYPE_REMAP => KeyRecord::Keyboard { modifiers: b1, hid_usage: b2 },
        PAGE_TYPE_MACRO => KeyRecord::Macro { macro_index: b1, play_mode: b2, loop_count: b3 },
        PAGE_TYPE_DKS => KeyRecord::Dks { page_type: b0, slot: b1 },
        PAGE_TYPE_MT => KeyRecord::Mt { page_type: b0, tap_hid: b1, hold_hid: b2, delay: b3 },
        PAGE_TYPE_TGL => KeyRecord::Tgl { page_type: b0, hid_usage: b1 },
        PAGE_TYPE_SOCD => KeyRecord::Socd {
            page_type: b0,
            mode: b1,
            hid_a: b2,
            hid_b: b3,
            mode_confirmed: b1 == SOCD_MODE_KEY1_PRIORITY,
        },
        PAGE_TYPE_RS => KeyRecord::Rs { page_type: b0, hid_a: b2, hid_b: b3 },
        _ => KeyRecord::Raw { page_type: b0, bytes: [b0, b1, b2, b3] },
    }
}

/// Decode one key-table record (first 4 elements, each masked to a byte). Fewer than 4
/// elements is a `ValueError`, like Python's tuple unpacking.
pub fn parse_key_record(record: &[i64]) -> Result<KeyRecord> {
    if record.len() < KEY_RECORD_SIZE {
        return verr("not enough values to unpack");
    }
    let m = |i: usize| (record[i] & 0xFF) as u8;
    Ok(decode_key_record([m(0), m(1), m(2), m(3)]))
}

/// Group a key table's PAIRED-type records by literal bytes, in first-seen order:
/// `[(record, [key index, ...])]`.
pub fn find_paired_key_records(table: &[u8]) -> Vec<([u8; 4], Vec<usize>)> {
    let mut groups: Vec<([u8; 4], Vec<usize>)> = Vec::new();
    for i in 0..table.len() / KEY_RECORD_SIZE {
        let b = i * KEY_RECORD_SIZE;
        let rec = [table[b], table[b + 1], table[b + 2], table[b + 3]];
        if PAIRED_PAGE_TYPES.contains(&rec[0]) {
            match groups.iter_mut().find(|(r, _)| *r == rec) {
                Some((_, v)) => v.push(i),
                None => groups.push((rec, vec![i])),
            }
        }
    }
    groups
}

/// Split a 512- (or 504-) byte key table into `(record index, decoded record)`.
pub fn parse_key_table(table: &[u8]) -> Result<Vec<(usize, KeyRecord)>> {
    if table.len() != KEY_TABLE_SIZE && table.len() != KEY_TABLE_WRITE_SIZE {
        return verr(format!("key table must be {KEY_TABLE_WRITE_SIZE} or {KEY_TABLE_SIZE} bytes"));
    }
    Ok((0..table.len() / KEY_RECORD_SIZE)
        .map(|i| {
            let b = i * KEY_RECORD_SIZE;
            (i, decode_key_record([table[b], table[b + 1], table[b + 2], table[b + 3]]))
        })
        .collect())
}

/// The cmd-0x12 read frames covering the full 512-byte key table.
pub fn build_key_table_read_frames(frame_len: usize) -> Result<Vec<Vec<u8>>> {
    iter_paged_read_frames(CMD_KEY_TABLE_READ, KEY_TABLE_SIZE, frame_len)
}

/// The cmd-0x22 frames writing the key table back (records 0..125 only). A 512-byte table
/// with nonzero bytes 504..511 is refused rather than silently truncated.
pub fn build_key_table_write_frames(table: &[u8], frame_len: usize) -> Result<Vec<Vec<u8>>> {
    let table = if table.len() == KEY_TABLE_SIZE {
        if table[KEY_TABLE_WRITE_SIZE..].iter().any(|&b| b != 0) {
            return verr("key-table bytes 504..511 are nonzero but the vendor write path never writes them");
        }
        &table[..KEY_TABLE_WRITE_SIZE]
    } else if table.len() != KEY_TABLE_WRITE_SIZE {
        return verr(format!("key table must be {KEY_TABLE_WRITE_SIZE} or {KEY_TABLE_SIZE} bytes"));
    } else {
        table
    };
    iter_paged_write_frames(CMD_KEY_TABLE_WRITE, table, 0, frame_len)
}

/// Shared reply reassembly: validate `[0]=0x55`, `[1]=cmd`, return `(length, offset)` with
/// the length clamped to the reply's own payload space (can be negative for a tiny reply).
fn reply_header(reply: &[u8], cmd: u8, what: &str) -> Result<(i64, usize)> {
    if at(reply, 0)? != REPLY_MAGIC || at(reply, 1)? != cmd {
        return verr(format!("not a {what} read reply"));
    }
    let length = i64::from(at(reply, 2)?).min(reply.len() as i64 - PAYLOAD_START as i64);
    let off = at(reply, 3)? as usize | ((at(reply, 4)? as usize) << 8);
    Ok((length, off))
}

/// Reassemble 0x12 read replies into the raw 512-byte table.
pub fn parse_key_table_replies(replies: &[Vec<u8>]) -> Result<Vec<u8>> {
    let mut table = vec![0u8; KEY_TABLE_SIZE];
    for reply in replies {
        let (length, off) = reply_header(reply, CMD_KEY_TABLE_READ, "0x12 key-table")?;
        for j in 0..length.max(0) as usize {
            if off + j < KEY_TABLE_SIZE {
                table[off + j] = reply[PAYLOAD_START + j];
            }
        }
    }
    Ok(table)
}

// ---------------- DKS travel table (0x18 read / 0x28 write) ----------------
/// DKS travel mm -> firmware units (0.1 mm), clamped non-negative; > 25.5 mm is an error.
pub fn dks_mm_to_raw(mm: f64) -> Result<i64> {
    let raw = ((mm / DKS_TRAVEL_UNIT_MM).round_ties_even() as i64).max(0);
    if raw > 0xFF {
        return verr("DKS travel point > 25.5 mm: the field is one byte");
    }
    Ok(raw)
}

/// Firmware DKS units (0.1 mm) -> mm (rounded to 1 decimal).
pub fn dks_raw_to_mm(raw: i64) -> f64 {
    round_dp(raw as f64 * DKS_TRAVEL_UNIT_MM, 1)
}

/// One 16-byte DKS slot: four travel points (mm, wire order press/bottom-out/release/reset ->
/// bytes 0..3), up to four action HID usages (bytes 5, 7, 9, 11), four trigger masks (12..15).
pub fn dks_slot_record(points: &[f64], actions: &[i64], trigger_masks: &[i64]) -> Result<Vec<u8>> {
    if points.len() != DKS_TRAVEL_POINTS {
        return verr(format!("DKS needs exactly {DKS_TRAVEL_POINTS} travel points (mm)"));
    }
    let mut slot = vec![0u8; DKS_SLOT_SIZE];
    for (i, &mm) in points.iter().enumerate() {
        slot[i] = dks_mm_to_raw(mm)? as u8;
    }
    if actions.len() > DKS_ACTION_SLOTS {
        return verr(format!("at most {DKS_ACTION_SLOTS} DKS actions"));
    }
    for (i, &u) in actions.iter().enumerate() {
        slot[DKS_ACTION_OFFSETS[i]] = (u & 0xFF) as u8;
    }
    if trigger_masks.len() != DKS_TRAVEL_POINTS {
        return verr(format!("DKS needs {DKS_TRAVEL_POINTS} trigger-point masks"));
    }
    for (i, &m) in trigger_masks.iter().enumerate() {
        slot[DKS_TRIGGER_MASK_OFFSET + i] = (m & 0xFF) as u8;
    }
    Ok(slot)
}

/// The full 1024-byte DKS table from `{slot index: 16-byte record}`; unlisted slots stay zero.
pub fn build_dks_table(slots_by_index: &BTreeMap<i64, Vec<i64>>) -> Result<Vec<u8>> {
    let mut table = vec![0u8; DKS_TABLE_SIZE];
    for (&idx, rec) in slots_by_index {
        if !(0..DKS_SLOT_COUNT as i64).contains(&idx) {
            return verr(format!("DKS slot must be 0..{}", DKS_SLOT_COUNT - 1));
        }
        if rec.len() != DKS_SLOT_SIZE {
            return verr(format!("a DKS slot record is {DKS_SLOT_SIZE} bytes"));
        }
        let b = idx as usize * DKS_SLOT_SIZE;
        for (k, v) in rec.iter().enumerate() {
            table[b + k] = (v & 0xFF) as u8;
        }
    }
    Ok(table)
}

/// The cmd-0x18 read frames covering the whole 1024-byte DKS table.
pub fn build_dks_travel_read_frames(frame_len: usize) -> Result<Vec<Vec<u8>>> {
    iter_paged_read_frames(CMD_DKS_TRAVEL_READ, DKS_TABLE_SIZE, frame_len)
}

/// The cmd-0x28 frames writing a full 1024-byte DKS table back.
pub fn build_dks_travel_write_frames(table: &[u8], frame_len: usize) -> Result<Vec<Vec<u8>>> {
    if table.len() != DKS_TABLE_SIZE {
        return verr(format!("DKS table must be {DKS_TABLE_SIZE} bytes"));
    }
    iter_paged_write_frames(CMD_DKS_TRAVEL_WRITE, table, 0, frame_len)
}

/// The complete 0x28 pass for a table holding just `slot` (every other slot zeroed).
pub fn build_dks_travel_frames(
    points: &[f64],
    slot: i64,
    actions: &[i64],
    trigger_masks: &[i64],
    frame_len: usize,
) -> Result<Vec<Vec<u8>>> {
    let rec = dks_slot_record(points, actions, trigger_masks)?;
    let mut m = BTreeMap::new();
    m.insert(slot, rec.iter().map(|&b| i64::from(b)).collect());
    build_dks_travel_write_frames(&build_dks_table(&m)?, frame_len)
}

/// A decoded DKS slot (Python's `{'slot','points_raw','points_mm','actions','trigger_masks'}`).
#[derive(Debug, Clone, PartialEq)]
pub struct DksTravel {
    pub slot: i64,
    pub points_raw: Vec<u8>,
    pub points_mm: Vec<f64>,
    pub actions: Vec<u8>,
    pub trigger_masks: Vec<u8>,
}

/// Decode a DKS slot from a bare 16-byte record or the full 1024-byte table (then `slot`
/// selects the record).
pub fn parse_dks_travel(payload: &[i64], slot: i64) -> Result<DksTravel> {
    let data: Vec<u8> = payload.iter().map(|v| (v & 0xFF) as u8).collect();
    let (rec, idx): (&[u8], i64) = if data.len() == DKS_SLOT_SIZE {
        (&data, slot)
    } else if data.len() == DKS_TABLE_SIZE {
        if !(0..DKS_SLOT_COUNT as i64).contains(&slot) {
            return verr(format!("DKS slot must be 0..{}", DKS_SLOT_COUNT - 1));
        }
        let b = slot as usize * DKS_SLOT_SIZE;
        (&data[b..b + DKS_SLOT_SIZE], slot)
    } else {
        return verr(format!(
            "DKS payload must be {DKS_SLOT_SIZE} (one slot) or {DKS_TABLE_SIZE} (whole table) bytes"
        ));
    };
    let raw = &rec[..DKS_TRAVEL_POINTS];
    Ok(DksTravel {
        slot: idx,
        points_raw: raw.to_vec(),
        points_mm: raw.iter().map(|&v| dks_raw_to_mm(i64::from(v))).collect(),
        actions: DKS_ACTION_OFFSETS.iter().map(|&o| rec[o]).collect(),
        trigger_masks: rec[DKS_TRIGGER_MASK_OFFSET..DKS_TRIGGER_MASK_OFFSET + DKS_TRAVEL_POINTS].to_vec(),
    })
}

/// [`parse_dks_travel`] for every NON-ZERO slot of a 1024-byte DKS table (ascending).
pub fn parse_dks_table(table: &[u8]) -> Result<Vec<DksTravel>> {
    if table.len() != DKS_TABLE_SIZE {
        return verr(format!("DKS table must be {DKS_TABLE_SIZE} bytes"));
    }
    let wide: Vec<i64> = table.iter().map(|&b| i64::from(b)).collect();
    (0..DKS_SLOT_COUNT)
        .filter(|&i| table[i * DKS_SLOT_SIZE..(i + 1) * DKS_SLOT_SIZE].iter().any(|&b| b != 0))
        .map(|i| parse_dks_travel(&wide, i as i64))
        .collect()
}

/// Reassemble cmd-0x18 read replies into the raw 1024-byte DKS table.
pub fn parse_dks_travel_replies(replies: &[Vec<u8>]) -> Result<Vec<u8>> {
    let mut table = vec![0u8; DKS_TABLE_SIZE];
    for reply in replies {
        let (length, off) = reply_header(reply, CMD_DKS_TRAVEL_READ, "0x18 DKS-table")?;
        for j in 0..length.max(0) as usize {
            if off + j < DKS_TABLE_SIZE {
                table[off + j] = reply[PAYLOAD_START + j];
            }
        }
    }
    Ok(table)
}

// ---------------- macros (0x15 read / 0x25 write) ----------------
/// One macro event: `(delay_ms, hid_usage, is_down)` (delay BEFORE the event).
pub type MacroEvent = (u16, u8, bool);

/// Encode a macro body from `(delay_ms, hid_usage, is_down)`: u16 LE count in WORDS
/// (`len * 2`), u16 padding, then 4-byte events `[delay LE16][usage][0xB0 down | 0x30 up]`.
pub fn encode_macro_events(events: &[(i64, i64, bool)]) -> Result<Vec<u8>> {
    if events.is_empty() {
        return verr("a macro needs at least one event");
    }
    let words = events.len() * 2;
    if words > 0xFFFF {
        return verr("macro too long: the count field is u16");
    }
    let mut body = vec![(words & 0xFF) as u8, ((words >> 8) & 0xFF) as u8, 0, 0];
    for &(d, u, down) in events {
        if !(0..=0xFFFF).contains(&d) {
            return verr("event delay must fit u16 milliseconds");
        }
        if !(0..=0xFF).contains(&u) {
            return verr("event HID usage is a single byte");
        }
        body.extend_from_slice(&[
            (d & 0xFF) as u8,
            ((d >> 8) & 0xFF) as u8,
            u as u8,
            if down { MACRO_EVENT_DOWN } else { MACRO_EVENT_UP },
        ]);
    }
    Ok(body)
}

/// Inverse of [`encode_macro_events`]; errors on a truncated body, an odd word count, or an
/// event-type byte that is neither 0xB0 nor 0x30.
pub fn decode_macro_events(body: &[u8]) -> Result<Vec<MacroEvent>> {
    if body.len() < 4 {
        return verr("macro body shorter than its 4-byte count header");
    }
    let words = usize::from(body[0]) | (usize::from(body[1]) << 8);
    if words % 2 != 0 {
        return verr(format!("macro word count {words} is odd (events are 2 words)"));
    }
    let n = words / 2;
    let need = 4 + n * MACRO_EVENT_SIZE;
    if body.len() < need {
        return verr(format!("macro body truncated: need {need}, got {}", body.len()));
    }
    (0..n)
        .map(|k| {
            let b = 4 + k * MACRO_EVENT_SIZE;
            let delay = u16::from(body[b]) | (u16::from(body[b + 1]) << 8);
            let is_down = match body[b + 3] {
                MACRO_EVENT_DOWN => true,
                MACRO_EVENT_UP => false,
                kind => return verr(format!("unknown macro event type byte 0x{kind:02X}")),
            };
            Ok((delay, body[b + 2], is_down))
        })
        .collect()
}

/// Body byte size for a stored word count: 4-byte header + words*2.
pub fn macro_body_size(words: i64) -> i64 {
    4 + words * 2
}

/// The full macro table from `{slot: events}`: the 400-byte u32 LE offset header (empty slots 0)
/// then the bodies packed in slot order from byte 400.
pub fn build_macro_table(macros_by_slot: &BTreeMap<i64, Vec<(i64, i64, bool)>>) -> Result<Vec<u8>> {
    let mut header = vec![0u8; MACRO_HEADER_SIZE];
    let mut bodies: Vec<u8> = Vec::new();
    let mut off = MACRO_HEADER_SIZE;
    for (&slot, events) in macros_by_slot {
        if !(0..MACRO_SLOTS as i64).contains(&slot) {
            return verr(format!("macro slot must be 0..{}", MACRO_SLOTS - 1));
        }
        let body = encode_macro_events(events)?;
        let base = slot as usize * 4;
        header[base..base + 4].copy_from_slice(&(off as u32).to_le_bytes());
        off += body.len();
        bodies.extend_from_slice(&body);
    }
    header.extend_from_slice(&bodies);
    Ok(header)
}

/// The 100 u32 LE body offsets from a macro table (0 = empty slot).
pub fn parse_macro_header(table: &[u8]) -> Result<Vec<u32>> {
    if table.len() < MACRO_HEADER_SIZE {
        return verr(format!("macro header needs {MACRO_HEADER_SIZE} bytes"));
    }
    Ok((0..MACRO_SLOTS)
        .map(|i| u32::from_le_bytes([table[i * 4], table[i * 4 + 1], table[i * 4 + 2], table[i * 4 + 3]]))
        .collect())
}

/// `(slot, offset, words)` of every populated slot, validating the offsets.
fn macro_slots(table: &[u8]) -> Result<Vec<(usize, usize, usize)>> {
    let mut out = Vec::new();
    for (slot, off) in parse_macro_header(table)?.into_iter().enumerate() {
        if off == 0 {
            continue;
        }
        let off = off as usize;
        if off + 4 > table.len() {
            return verr(format!("macro slot {slot} offset {off} out of range"));
        }
        out.push((slot, off, usize::from(table[off]) | (usize::from(table[off + 1]) << 8)));
    }
    Ok(out)
}

/// Full macro table -> `[(slot, events)]` for every populated slot (ascending). Inverse of
/// [`build_macro_table`].
pub fn parse_macro_table(table: &[u8]) -> Result<Vec<(usize, Vec<MacroEvent>)>> {
    macro_slots(table)?
        .into_iter()
        .map(|(slot, off, words)| {
            let end = (off + 4 + words * 2).min(table.len());
            Ok((slot, decode_macro_events(&table[off..end])?))
        })
        .collect()
}

/// The cmd-0x15 frames reading the 400-byte macro OFFSET HEADER.
pub fn build_macro_read_frames(frame_len: usize) -> Result<Vec<Vec<u8>>> {
    iter_paged_read_frames(CMD_MACRO_READ, MACRO_HEADER_SIZE, frame_len)
}

/// Step 1 of the two-step body read: the 4-byte count read at the macro's header offset.
pub fn build_macro_count_read(offset: usize, frame_len: usize) -> Result<Vec<u8>> {
    build_table_read(CMD_MACRO_READ, offset, Some(4), true, frame_len)
}

/// Step 2: read `words * 2` event bytes starting at `offset + 4`, paged by `frame_len - 8`.
pub fn build_macro_body_read_frames(offset: usize, words: i64, frame_len: usize) -> Result<Vec<Vec<u8>>> {
    let page = page_size(frame_len)?;
    let nbytes = words * 2;
    let mut frames = Vec::new();
    let mut off = 0usize;
    while (off as i64) < nbytes {
        let ln = page.min((nbytes - off as i64) as usize);
        frames.push(build_table_read(
            CMD_MACRO_READ,
            offset + 4 + off,
            Some(ln),
            (off + ln) as i64 >= nbytes,
            frame_len,
        )?);
        off += page;
    }
    Ok(frames)
}

/// The cmd-0x25 write sequence for a full macro table: the 400-byte header paged, then each
/// stored body at its header offset in slot order (final flag on each body's last chunk).
pub fn build_macro_write_frames(table: &[u8], frame_len: usize) -> Result<Vec<Vec<u8>>> {
    if table.len() < MACRO_HEADER_SIZE {
        return verr(format!("macro table needs at least {MACRO_HEADER_SIZE} bytes"));
    }
    let mut frames = iter_paged_write_frames(CMD_MACRO_WRITE, &table[..MACRO_HEADER_SIZE], 0, frame_len)?;
    for (slot, off, words) in macro_slots(table)? {
        let size = 4 + words * 2;
        let end = (off + size).min(table.len());
        let body = &table[off..end];
        if body.len() != size {
            return verr(format!("macro slot {slot} body truncated"));
        }
        frames.extend(iter_paged_write_frames(CMD_MACRO_WRITE, body, off, frame_len)?);
    }
    Ok(frames)
}

/// Reassemble cmd-0x15 read replies (header sweep and/or body chunks) into a table image long
/// enough for the highest byte seen (at least the 400-byte header).
pub fn parse_macro_replies(replies: &[Vec<u8>]) -> Result<Vec<u8>> {
    let mut chunks: Vec<(usize, Vec<u8>)> = Vec::new();
    let mut top = MACRO_HEADER_SIZE as i64;
    for reply in replies {
        let (length, off) = reply_header(reply, CMD_MACRO_READ, "0x15 macro")?;
        let data: Vec<u8> = if length > 0 {
            reply[PAYLOAD_START..PAYLOAD_START + length as usize].to_vec()
        } else {
            Vec::new()
        };
        match chunks.iter_mut().find(|(o, _)| *o == off) {
            Some(c) => c.1 = data,
            None => chunks.push((off, data)),
        }
        top = top.max(off as i64 + length);
    }
    let mut table = vec![0u8; top as usize];
    for (off, data) in chunks {
        if !data.is_empty() {
            table[off..off + data.len()].copy_from_slice(&data);
        }
    }
    Ok(table)
}
