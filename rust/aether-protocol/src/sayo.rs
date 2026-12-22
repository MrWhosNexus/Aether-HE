//! Port of `protocol_sayo.py`: vendor HID protocol of the SayoDevice-based Aula boards
//! (VID 0x8089, WIN 60 HE Pro 8089:0009). Pure builders, no I/O. Golden-tested against Python
//! (`tools/golden/gen_sayo_golden.py` -> `tests/golden/sayo.json`).
//!
//! "HID v2" packets: `[0]=Report ID [1]=echo [2..3]=checksum (LE16) [4..]=TLV commands`. A TLV
//! command is `[0..1]=length LE16 (incl. this 4-byte header) [2]=cmd [3]=index [4..]=data`,
//! zero-padded to a 4-byte multiple. Checksum = sum of all 16-bit LE words of the packet with
//! the checksum field zeroed, masked to 0xFFFF. Two vendor interfaces: usage page 0xFF12
//! (report id 0x22, 1024-byte packets, used by the official app) and 0xFF11 (0x21, 64 bytes).
//!
//! [`build_packet`] returns the full wire packet INCLUDING the Report ID byte. The lighting blob
//! (0x26) and the per-key analog payload (0x1C) are replayed verbatim from captures; their
//! internal fields are unverified. Python's default arguments become explicit parameters
//! ([`DEFAULT_ECHO`], [`REPORT_ID_FF12`], [`PACKET_SIZE_FF12`]).
//!
//! Difference from Python: a TLV command whose data exceeds 65531 bytes raises `struct.error` in
//! Python; here it is [`SayoError::Value`] (not golden-tested).

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SayoError {
    /// Python `ValueError`.
    Value(String),
}

impl SayoError {
    /// The Python exception class name this error stands for.
    pub fn python_name(&self) -> &'static str {
        "ValueError"
    }
}

impl fmt::Display for SayoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let SayoError::Value(m) = self;
        write!(f, "{m}")
    }
}

impl std::error::Error for SayoError {}

pub type Result<T> = std::result::Result<T, SayoError>;

pub const PACKET_SIZE_FF12: usize = 1024;
pub const PACKET_SIZE_FF11: usize = 64;
pub const REPORT_ID_FF12: u8 = 0x22;
pub const REPORT_ID_FF11: u8 = 0x21;
pub const USAGE_PAGE_FF12: u16 = 0xFF12;
pub const USAGE_PAGE_FF11: u16 = 0xFF11;

/// Echo byte the official app used in both captures.
pub const DEFAULT_ECHO: i64 = 0x12;

/// Read/write config block (reference script only).
pub const CMD_CONFIG: u8 = 0x03;
/// Persist to flash, data = [`SAVE_MAGIC`].
pub const CMD_SAVE: u8 = 0x0D;
/// Reboot, data = magic + `01 FE` (script only, not captured).
pub const CMD_REBOOT: u8 = 0x0E;
/// Poll the selected key (actuation screen live read).
pub const CMD_KEY_POLL: u8 = 0x15;
/// Per-key analog config write, index = key id.
pub const CMD_KEY_ANALOG: u8 = 0x1C;
/// Lighting config blob.
pub const CMD_LIGHTING: u8 = 0x26;

/// 16-bit LE magic in save/reboot commands.
pub const SAVE_MAGIC: u16 = 0x7296;

/// Lighting effect-mode bytes seen in the capture (`data[3]` of the 0x26 blob).
pub const LIGHT_MODE_0: u8 = 0x00;
pub const LIGHT_MODE_1: u8 = 0x01;

/// The 48-byte cmd-0x26 payload captured in rgb.pcapng frame 19 with `data[3]` (mode) zeroed.
/// Everything but the mode byte is replayed verbatim (field meanings unverified).
pub const LIGHT_TEMPLATE: [u8; 48] = [
    0x00, 0x40, 0xFF, 0x00, 0x00, 0x00, 0x27, 0x64, 0x00, 0x00, 0x00, 0xFF, 0x00, 0x00, 0x00, 0xFF,
    0x00, 0x00, 0x00, 0xFF, 0x00, 0x00, 0x00, 0x00, 0xFF, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00,
    0xFF, 0xFF, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0xAE, 0xFF, 0xFF, 0x96, 0x72, 0x96, 0x72,
];

/// The single captured cmd-0x1C payload (actuation.pcapng frame 128, key 0x2F); field meanings
/// unverified, so only verbatim replay is supported.
pub const CAPTURED_ANALOG_PAYLOAD: [u8; 24] = [
    0xA2, 0x78, 0x03, 0x00, 0xA2, 0x78, 0x74, 0x28, 0x50, 0x02, 0x00, 0x00, 0xD0, 0x07, 0x2C, 0x01,
    0xE7, 0x00, 0x0A, 0x0F, 0x82, 0x00, 0x82, 0x00,
];

/// 16-bit word-sum checksum over the whole packet with `[2..3]` zeroed (a trailing odd byte is
/// ignored). A packet shorter than 4 bytes behaves like Python's slice assignment.
pub fn checksum(packet: &[u8]) -> u16 {
    let mut p = packet.to_vec();
    let (a, b) = (2.min(p.len()), 4.min(p.len()));
    p.splice(a..b, [0u8, 0u8]);
    let sum: u32 = p.chunks_exact(2).map(|w| u32::from(w[0]) | (u32::from(w[1]) << 8)).sum();
    (sum & 0xFFFF) as u16
}

/// A full wire packet (Report ID included) from TLV commands `(cmd, index, data)`; the packet
/// is zero-padded to `packet_size`, too-large packets are a `ValueError`.
pub fn build_packet(cmds: &[(i64, i64, &[u8])], echo: i64, report_id: i64, packet_size: usize) -> Result<Vec<u8>> {
    let mut body: Vec<u8> = Vec::new();
    for &(cmd, index, data) in cmds {
        let length = data.len() + 4;
        if length > 0xFFFF {
            return Err(SayoError::Value("TLV command too long".into()));
        }
        body.extend_from_slice(&(length as u16).to_le_bytes());
        body.push((cmd & 0xFF) as u8);
        body.push((index & 0xFF) as u8);
        body.extend_from_slice(data);
        while body.len() % 4 != 0 {
            body.push(0);
        }
    }
    let mut packet = vec![(report_id & 0xFF) as u8, (echo & 0xFF) as u8, 0, 0];
    packet.extend_from_slice(&body);
    if packet.len() > packet_size {
        return Err(SayoError::Value(format!("packet too large: {} > {}", packet.len(), packet_size)));
    }
    packet.resize(packet_size, 0);
    let c = checksum(&packet).to_le_bytes();
    packet[2] = c[0];
    packet[3] = c[1];
    Ok(packet)
}

fn single(cmd: u8, index: i64, data: &[u8], echo: i64) -> Result<Vec<u8>> {
    build_packet(&[(i64::from(cmd), index, data)], echo, i64::from(REPORT_ID_FF12), PACKET_SIZE_FF12)
}

/// The cmd-0x26 lighting packet (FF12, 1024 bytes) with effect mode `mode` at `data[3]`;
/// `build_lighting(1)` / `(0)` reproduce rgb.pcapng frames 19 / 23.
pub fn build_lighting(mode: i64, echo: i64) -> Result<Vec<u8>> {
    let mut data = LIGHT_TEMPLATE;
    data[3] = (mode & 0xFF) as u8;
    single(CMD_LIGHTING, 0, &data, echo)
}

/// A cmd-0x1C per-key analog write (TLV index = key id); the payload must be exactly 24 bytes.
pub fn build_key_analog_raw(key_index: i64, payload: &[u8], echo: i64) -> Result<Vec<u8>> {
    if payload.len() != CAPTURED_ANALOG_PAYLOAD.len() {
        return Err(SayoError::Value(format!("analog payload must be {} bytes", CAPTURED_ANALOG_PAYLOAD.len())));
    }
    single(CMD_KEY_ANALOG, key_index, payload, echo)
}

/// The cmd-0x15 selected-key poll (index 1, data `[key id]`).
pub fn build_key_poll(key_index: i64, echo: i64) -> Result<Vec<u8>> {
    single(CMD_KEY_POLL, 0x01, &[(key_index & 0xFF) as u8], echo)
}

/// Persist the current config (cmd 0x0D, data = magic 0x7296 LE).
pub fn build_save(echo: i64) -> Result<Vec<u8>> {
    single(CMD_SAVE, 0x00, &SAVE_MAGIC.to_le_bytes(), echo)
}
