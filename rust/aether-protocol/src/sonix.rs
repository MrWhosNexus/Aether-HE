//! Port of `protocol_sonix.py`: vendor HID protocol of the SONiX-based Aula boards (VID 0x0C45,
//! e.g. MINI60HE Max 0C45:80A1), reverse-engineered from a USBPcap capture. Pure builders, no
//! I/O. Golden-tested against Python (`tools/golden/gen_sonix_golden.py` ->
//! `tests/golden/sonix.json`).
//!
//! Frames are 64 bytes on an interrupt OUT endpoint with no Report ID:
//! `[0]=0xAA [1]=command [2]=length [3..4]=LE16 offset ...payload`. Vendor collection is at usage
//! page 0xFF68. [`to_report`] prepends the 0x00 report id hidapi's `write()` expects.
//! Python's default arguments become [`LightParams`] (`Default`). `round()` is half-even.

pub const MAGIC: u8 = 0xAA;
pub const FRAME_LEN: usize = 64;
pub const TRIGGER_UNIT_MM: f64 = 0.01;

pub const CMD_LIGHTING: u8 = 0x23;
pub const CMD_ACTUATION: u8 = 0x27;

/// Lighting effect mode byte seen in the capture (byte 8).
pub const LIGHT_MODE_STATIC: u8 = 0x02;

/// Actuation record mode byte: fixed actuation point (press == release).
pub const ACT_MODE_FIXED: u8 = 0xAA;
/// Actuation record mode byte: rapid trigger (separate press / release).
pub const ACT_MODE_RT: u8 = 0x43;

/// Travel in mm -> firmware units (0.01 mm), clamped non-negative; ties to even.
pub fn mm_to_raw(mm: f64) -> i64 {
    ((mm / TRIGGER_UNIT_MM).round_ties_even() as i64).max(0)
}

fn frame(cmd: u8, length: u8) -> Vec<u8> {
    let mut f = vec![0u8; FRAME_LEN];
    f[0] = MAGIC;
    f[1] = cmd;
    f[2] = length;
    f
}

/// Prepend the Report ID byte hidapi.write() expects (these frames have none).
pub fn to_report(frame: &[u8], report_id: i64) -> Vec<u8> {
    let mut v = Vec::with_capacity(frame.len() + 1);
    v.push((report_id & 0xFF) as u8);
    v.extend_from_slice(frame);
    v
}

/// Parameters of [`build_light`] besides `mode`. `Default` reproduces the captured colour
/// (0x90 0xEE 0x90), brightness 5, speed 4, flag 0, alpha 0xFF. Fields are masked to a byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightParams {
    pub r: i64,
    pub g: i64,
    pub b: i64,
    pub brightness: i64,
    pub speed: i64,
    pub flag: i64,
    pub alpha: i64,
}

impl Default for LightParams {
    fn default() -> Self {
        LightParams { r: 0x90, g: 0xEE, b: 0x90, brightness: 0x05, speed: 0x04, flag: 0, alpha: 0xFF }
    }
}

/// A 0x23 lighting frame: `[6]=1 [8]=mode [9..12]=R,G,B,alpha [16]=flag [17]=brightness
/// [18]=speed [22..23]=0xAA,0x55` (template marker).
pub fn build_light(mode: i64, p: &LightParams) -> Vec<u8> {
    let mut f = frame(CMD_LIGHTING, 0x10);
    f[6] = 0x01;
    f[8] = (mode & 0xFF) as u8;
    f[9] = (p.r & 0xFF) as u8;
    f[10] = (p.g & 0xFF) as u8;
    f[11] = (p.b & 0xFF) as u8;
    f[12] = (p.alpha & 0xFF) as u8;
    f[16] = (p.flag & 0xFF) as u8;
    f[17] = (p.brightness & 0xFF) as u8;
    f[18] = (p.speed & 0xFF) as u8;
    f[22] = 0xAA;
    f[23] = 0x55;
    f
}

/// One per-key actuation record input: `(enabled, mode, press_mm, release_mm)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActRecordSpec {
    pub enabled: bool,
    pub mode: i64,
    pub press_mm: f64,
    pub release_mm: f64,
}

/// 8-byte record `[enable][mode][press BE16][release BE16][0][0]`, 0.01 mm big-endian
/// (capture: 2.00 mm -> 00 C8; 0.50 mm -> 00 32).
fn act_record(s: &ActRecordSpec) -> [u8; 8] {
    let p = mm_to_raw(s.press_mm);
    let rel = mm_to_raw(s.release_mm);
    [
        u8::from(s.enabled),
        (s.mode & 0xFF) as u8,
        ((p >> 8) & 0xFF) as u8,
        (p & 0xFF) as u8,
        ((rel >> 8) & 0xFF) as u8,
        (rel & 0xFF) as u8,
        0,
        0,
    ]
}

/// One 0x27 frame writing `records` at table byte `offset` (LE16 at `[3..4]`). Records pack from
/// byte 9 and are truncated at the 64-byte frame edge (the last record is cut, matching the
/// capture). The multi-frame table paging across keys is PROVISIONAL.
pub fn build_actuation_frame(offset: i64, records: &[ActRecordSpec]) -> Vec<u8> {
    let mut f = frame(CMD_ACTUATION, 0x38);
    f[3] = (offset & 0xFF) as u8;
    f[4] = ((offset >> 8) & 0xFF) as u8;
    let body: Vec<u8> = records.iter().flat_map(act_record).collect();
    for (i, v) in body.into_iter().enumerate() {
        if 9 + i >= FRAME_LEN {
            break;
        }
        f[9 + i] = v;
    }
    f
}
