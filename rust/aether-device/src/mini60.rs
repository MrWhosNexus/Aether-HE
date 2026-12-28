//! Aula MINI 60 HE PRO driver: port of `drivers/mini60.py` behind [`Driver`], over BOTH
//! transports (wired 0C45:80A2, 64-byte frames; 2.4 GHz dongle 0C45:FEFE, 32-byte frames).
//! The frame size comes from the board profile ([`Mini60Profile::frame_len`]); NEVER hardcode it.
//! Framing and verification labels live in `aether_protocol::mini60`.
//!
//! Rules kept from the Python driver:
//! * every table write is read-modify-write under ONE hold of the link, and a failed or partial
//!   read ABORTS before a single write frame is sent (actuation, per-key RGB mirror, dead zone,
//!   macros, key records, DKS — which reads BOTH of its tables before writing EITHER);
//! * the protocol's NEVER-SEND commands (0x4F, 0x0F, 0x64) are refused on every outgoing frame,
//!   including raw reports and the fire-and-forget stream path;
//! * host streaming (0x32/0x36) is refused when the profile declares `hostEngine: false` (the
//!   dongle accepts and silently drops it).
//!
//! The AULA F75 HE (wired and dongle) rides this driver. What nobody has run on one (dead zone,
//! macros) is refused per slug unless [`Mini60::experimental_f75`] is set.
//!
//! Not implemented, like Python (each answers `Unsupported`): whole-layer keymap, Fn layer, poll
//! rate, calibration, travel stream, gamepad mode.
//!
//! Differences from Python: the registry `frameLen` lookup is the caller's job (pass it in the
//! profile; [`Mini60::new`] validates it); the Python-only methods (`get_lighting`, `get_actuation`,
//! key remap / advanced keys, DKS) are inherent methods; `device_info` returns the VID:PID string
//! as the "firmware" slot ([`Mini60::device_identity`] has the numbers); a non-finite dead-zone
//! value means "leave unchanged".

use crate::common::{LinkCell, Tracked};
use crate::driver::{failed, DResult, Driver, DriverError, KeymapCtx, MacroSlot, SocdKeyPair,
                    SocdPair, TriggerDetail};
use crate::keymap::KeyMap;
use crate::link::Link;
use aether_protocol as proto;
use aether_protocol::mini60 as pm;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::Mutex;
use std::time::{Duration, Instant};

impl From<pm::Mini60Error> for DriverError {
    fn from(e: pm::Mini60Error) -> Self {
        DriverError::Failed(e.to_string())
    }
}

// Win60-heritage Api mode vocabulary this driver must translate.
const WIN60_MODE_STATIC: i64 = 0; // Win60 static = 0; MINI static = 1 and MINI mode 0 = lights OFF
const WIN60_MODE_CUSTOM: i64 = 10; // Win60 per-key custom slot; MINI custom = 20
const RT_MODES: [u8; 2] = [12, 13]; // Win60 trigger modes: 12 = RT single, 13 = RT separate
/// MINI brightness/speed scale is 0..5 (Win60 is 0..4).
const MAX_LEVEL: i64 = 5;
/// Slugs on which [`F75_UNVERIFIED`] features were never run (community-tested boards).
const F75_SLUGS: [&str; 2] = ["aula-f75-he", "aula-f75-he-24g"];
/// The 0x21 config write and the 0x15/0x25 macro table were never sent to an F75.
const F75_UNVERIFIED: [&str; 2] = ["deadband", "macros"];

/// 0x32 SET_GIF_LIGHT_DATA: the live per-key RGB stream (separate from the flash-backed 0x24 table).
pub const CMD_STREAM_LED: u8 = 0x32;
/// 0x36 CLEAR_LED_DATA: stops/clears the stream.
pub const CMD_CLEAR_LED: u8 = 0x36;
/// The SDK's default content size for a payload-less command.
const CLEAR_LEN: u8 = 0x18;

/// The cmd-0x32 frames streaming one full 504-byte live per-key RGB frame: `[0]=0xAA [1]=0x32
/// [2]=min(page, remaining) [3..4]=LE16 offset [6]=last-chunk flag [8..]=(keyIndex,R,G,B) quads`,
/// paged by `frame_len - 8`.
pub fn build_stream_frames(table: &[u8], frame_len: usize) -> DResult<Vec<Vec<u8>>> {
    if table.len() != pm::CUSTOM_LED_TABLE_SIZE {
        return failed(format!("stream table must be {} bytes", pm::CUSTOM_LED_TABLE_SIZE));
    }
    let page = pm::page_size(frame_len)?;
    let offsets = pm::custom_led_page_offsets(frame_len)?;
    let last = *offsets.last().unwrap();
    Ok(offsets
        .iter()
        .map(|&off| {
            let mut f = vec![0u8; frame_len];
            f[0] = pm::MAGIC;
            f[1] = CMD_STREAM_LED;
            f[2] = page.min(pm::CUSTOM_LED_TABLE_SIZE - off) as u8;
            f[3] = (off & 0xFF) as u8;
            f[4] = ((off >> 8) & 0xFF) as u8;
            f[6] = u8::from(off == last);
            let chunk = &table[off..(off + page).min(table.len())];
            f[pm::PAYLOAD_START..pm::PAYLOAD_START + chunk.len()].copy_from_slice(chunk);
            f
        })
        .collect())
}

/// The single cmd-0x36 frame (no payload): `AA 36 18 00 00 00 01 00`, rest zero.
pub fn build_stream_clear(frame_len: usize) -> Vec<u8> {
    let mut f = vec![0u8; frame_len];
    f[0] = pm::MAGIC;
    f[1] = CMD_CLEAR_LED;
    f[2] = CLEAR_LEN;
    f[6] = 0x01;
    f
}

/// One lighting mode the registry declares (`lighting.modes[]`): `color == false` marks a
/// forced-random mode (colorMode byte 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeInfo {
    pub byte: i64,
    pub color: bool,
}

/// The registry `lighting` block fields this driver reads.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LightingProfile {
    pub modes: Vec<ModeInfo>,
    /// `lighting.hostEngine`: false on the dongle (0x32 is silently dropped over 2.4 GHz).
    pub host_engine: bool,
}

/// What the driver needs of the board profile. `Default` = the legacy wired profile (no lighting
/// block, 64-byte frames).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mini60Profile {
    pub name: Option<String>,
    /// Registry slug: selects the per-board gating.
    pub slug: Option<String>,
    pub frame_len: usize,
    pub lighting: Option<LightingProfile>,
}

impl Default for Mini60Profile {
    fn default() -> Self {
        Self { name: None, slug: None, frame_len: pm::FRAME_LEN, lighting: None }
    }
}

/// `get_lighting` result (field offsets INFERRED from the 0x23 write block).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightingState {
    pub mode: u8,
    pub rgb: [u8; 3],
    pub brightness: u8,
    pub speed: u8,
}

/// One populated actuation record slot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActuationInfo {
    pub rt: bool,
    pub travel_mm: f64,
    pub rt_press_mm: f64,
    pub rt_release_mm: f64,
    pub axis_type: u8,
}

pub struct Mini60 {
    name: String,
    frame_len: usize,
    page: usize,
    act_offsets: Vec<usize>,
    act_per_frame: usize,
    cell: LinkCell,
    /// Host-side mirror of the 504-byte custom-LED table so a partial per-key paint doesn't zero
    /// every other key (the 0x24 write is always the FULL table). Seeded at connect.
    led_state: Mutex<Vec<[u8; 3]>>,
    native_modes: BTreeSet<i64>,
    lighting: Option<LightingProfile>,
    /// How long a request waits for its 0x55 reply before the operation aborts.
    pub reply_timeout: Duration,
    /// Pause between write frames of a table.
    pub page_pause: Duration,
    slug: Option<String>,
    /// Set only for a hardware bring-up (`AETHER_EXPERIMENTAL=f75`): allows the F75's unrun
    /// writes.
    pub experimental_f75: bool,
}

impl Mini60 {
    /// Fails when the profile's frame length leaves no payload space.
    pub fn new(link: Box<dyn Link>, profile: Mini60Profile) -> DResult<Self> {
        let frame_len = profile.frame_len;
        let page = pm::page_size(frame_len)?;
        let native_modes = profile
            .lighting
            .as_ref()
            .map(|l| l.modes.iter().map(|m| m.byte).collect())
            .unwrap_or_default();
        Ok(Self {
            name: profile.name.unwrap_or_else(|| "Aula Mini 60 HE Pro (wired)".to_string()),
            frame_len,
            page,
            act_offsets: pm::act_page_offsets(frame_len)?,
            act_per_frame: pm::act_records_per_frame(frame_len)?,
            cell: LinkCell::new(link),
            led_state: Mutex::new(vec![[0; 3]; pm::CUSTOM_LED_COUNT]),
            native_modes,
            lighting: profile.lighting,
            reply_timeout: Duration::from_millis(500),
            page_pause: Duration::from_millis(5),
            slug: profile.slug,
            experimental_f75: false,
        })
    }

    /// Wired USB-C board with the legacy profile.
    pub fn wired(link: Box<dyn Link>) -> Self {
        Self::new(link, Mini60Profile::default()).expect("the wired frame length is valid")
    }

    pub fn frame_len(&self) -> usize {
        self.frame_len
    }

    /// Withheld on THIS board right now (nothing for the MINI).
    fn gated(&self, feature: &str) -> bool {
        !self.experimental_f75
            && F75_UNVERIFIED.contains(&feature)
            && self.slug.as_deref().is_some_and(|s| F75_SLUGS.contains(&s))
    }

    /// Refuse BEFORE any frame is built.
    fn require_verified(&self, feature: &'static str) -> DResult<()> {
        if self.gated(feature) {
            return Err(DriverError::Unsupported(feature));
        }
        Ok(())
    }

    // ---- frame IO ----

    /// Refuse the protocol module's NEVER-SEND commands outright. Every outgoing frame passes
    /// through here.
    fn guard(&self, frame: &[u8]) -> DResult<()> {
        if frame.len() > 1 && pm::DANGEROUS_CMDS.contains(&frame[1]) {
            return failed(format!(
                "refusing to send dangerous command 0x{:02X} (flash/factory-reset/calibration \
                 family) to {}",
                frame[1], self.name
            ));
        }
        Ok(())
    }

    /// Write one vendor frame (0x00 report-id prefixed).
    fn send(&self, link: &mut Tracked, frame: &[u8]) -> DResult<()> {
        self.guard(frame)?;
        link.write(&pm::to_report(frame, 0))?;
        Ok(())
    }

    /// Send a table's write frames with the inter-frame pause.
    fn send_paged(&self, link: &mut Tracked, frames: &[Vec<u8>]) -> DResult<()> {
        for f in frames {
            self.send(link, f)?;
            std::thread::sleep(self.page_pause);
        }
        Ok(())
    }

    /// Discard stale input reports (e.g. the echo-acks of our own writes).
    fn drain(&self, link: &mut Tracked) {
        for _ in 0..64 {
            match link.read(2) {
                Ok(Some(r)) if !r.is_empty() => continue,
                _ => return,
            }
        }
    }

    /// Send one request frame and return its reply, matched on the 0x55 magic + echoed command +
    /// echoed LE16 offset. A timeout is an error the caller must treat as ABORT.
    fn transact(&self, link: &mut Tracked, frame: &[u8]) -> DResult<Vec<u8>> {
        let cmd = frame[1];
        let off = usize::from(frame[3]) | (usize::from(frame[4]) << 8);
        self.send(link, frame)?;
        let deadline = Instant::now() + self.reply_timeout;
        while Instant::now() < deadline {
            let r = match link.read(50) {
                Ok(Some(r)) if !r.is_empty() => r,
                Ok(_) => continue,
                Err(e) => {
                    return Err(DriverError::Io(io::Error::new(
                        e.kind(),
                        format!("read failed waiting for 0x{cmd:02X} reply: {e}"),
                    )))
                }
            };
            let fr: &[u8] = if r[0] == pm::REPLY_MAGIC {
                &r
            } else if r.len() > 1 && r[0] == 0x00 && r[1] == pm::REPLY_MAGIC {
                // Some hidapi builds prepend the report id on read (INFERRED fallback).
                &r[1..]
            } else {
                continue;
            };
            if fr.len() >= pm::PAYLOAD_START
                && fr[1] == cmd
                && (usize::from(fr[3]) | (usize::from(fr[4]) << 8)) == off
            {
                return Ok(fr.to_vec());
            }
        }
        Err(DriverError::Io(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("{}: no reply to cmd 0x{cmd:02X} @0x{off:04X} within {:?}", self.name, self.reply_timeout),
        )))
    }

    /// The payload of `rep` (the reply to request frame `req`), but only if the reply delivered
    /// EXACTLY the bytes the request asked for: its length byte equals the asked length and the
    /// frame really holds that many payload bytes. Anything else is `InvalidData` naming the
    /// command and offset, so a short page can never be mistaken for zeros.
    fn exact_payload<'a>(&self, req: &[u8], rep: &'a [u8]) -> DResult<&'a [u8]> {
        let cmd = req[1];
        let off = usize::from(req[3]) | (usize::from(req[4]) << 8);
        let want = usize::from(req[2]);
        let bad = |why: String| {
            DriverError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: bad reply to cmd 0x{cmd:02X} @0x{off:04X}: {why}", self.name),
            ))
        };
        if usize::from(rep[2]) != want {
            return Err(bad(format!("length byte {} but {want} bytes were asked for", rep[2])));
        }
        let end = pm::PAYLOAD_START + want;
        if rep.len() < end {
            return Err(bad(format!(
                "the frame is {} bytes, a {want}-byte payload needs {end}",
                rep.len()
            )));
        }
        Ok(&rep[pm::PAYLOAD_START..end])
    }

    /// A paged read (0x11/0x12/0x14/0x17/0x18 family) reassembled. All-or-nothing: every request
    /// frame must be answered with exactly the bytes it asked for ([`Self::exact_payload`]) and
    /// the pages must cover the whole table, otherwise this is an error and nothing is returned.
    fn read_table(&self, link: &mut Tracked, frames: &[Vec<u8>], size: usize) -> DResult<Vec<u8>> {
        self.drain(link);
        let mut table = vec![0u8; size];
        let mut covered = vec![false; size];
        for f in frames {
            let rep = self.transact(link, f)?;
            let data = self.exact_payload(f, &rep)?;
            let off = usize::from(f[3]) | (usize::from(f[4]) << 8);
            for (j, &byte) in data.iter().enumerate() {
                if off + j < size {
                    table[off + j] = byte;
                    covered[off + j] = true;
                }
            }
        }
        if let Some(gap) = covered.iter().position(|&c| !c) {
            return Err(DriverError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "{}: paged read of cmd 0x{:02X} never delivered table byte 0x{gap:04X} of {size}",
                    self.name,
                    frames.first().map_or(0, |f| f[1])
                ),
            )));
        }
        Ok(table)
    }

    // ---- lifecycle / identity ----

    /// `(vid, pid)` from the paged 0x10 sweep. Over the dongle the firmware reports the WIRED
    /// identity (0x0C45:0x80A2), so this does NOT identify the transport.
    pub fn device_identity(&self) -> DResult<(u16, u16)> {
        let mut link = self.cell.lock();
        self.drain(&mut link);
        let mut ids = None;
        for f in pm::build_device_info_frames(self.frame_len)? {
            let rep = self.transact(&mut link, &f)?;
            if (usize::from(f[3]) | (usize::from(f[4]) << 8)) == 0 {
                ids = Some(pm::parse_device_info(&rep)?);
            }
        }
        ids.ok_or_else(|| {
            DriverError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: no offset-0 device-info reply", self.name),
            ))
        })
    }

    /// Battery / work mode / firmware from the 0x10 reply. Dongle only (32-byte frames): the
    /// cable's bytes at those offsets are not a battery reading, so nothing is sent and the
    /// answer is `None`. A board asleep on RF does not answer, which is an error.
    pub fn device_status(&self) -> DResult<Option<pm::DeviceStatus>> {
        if self.frame_len != pm::FRAME_LEN_WIRELESS {
            return Ok(None);
        }
        let mut link = self.cell.lock();
        self.drain(&mut link);
        let mut status = None;
        for f in pm::build_device_info_frames(self.frame_len)? {
            let rep = self.transact(&mut link, &f)?;
            if f[3] == 0 && f[4] == 0 {
                status = Some(pm::parse_device_status(&rep)?);
            }
        }
        match status {
            Some(s) => Ok(Some(s)),
            None => failed(format!("{}: no offset-0 device-info reply", self.name)),
        }
    }

    fn seed_led_state(&self, link: &mut Tracked) -> DResult<()> {
        let frames = pm::build_custom_led_read_frames(self.frame_len)?;
        let table = self.read_table(link, &frames, pm::CUSTOM_LED_TABLE_SIZE)?;
        let mut st = self.led_state.lock().unwrap_or_else(|e| e.into_inner());
        for (i, s) in st.iter_mut().enumerate() {
            let b = i * pm::CUSTOM_LED_RECORD_SIZE;
            *s = [table[b + 1], table[b + 2], table[b + 3]];
        }
        Ok(())
    }

    // ---- lighting (0x23 write / 0x13 read) ----

    /// colorMode (0x23 byte 16) for a native mode: a mode the registry marks `color: false` is
    /// forced-random (1), a colour-pickable one gets 0. Legacy fallback 1: no lighting table, a
    /// mode not in it (incl. 0 = off), and LIGHT_MODE_CUSTOM (verified with 1 on hardware).
    fn color_mode_for(&self, mode_byte: i64) -> i64 {
        if mode_byte == i64::from(pm::LIGHT_MODE_CUSTOM) {
            return 1;
        }
        if let Some(lt) = &self.lighting {
            if let Some(m) = lt.modes.iter().find(|m| m.byte == mode_byte) {
                return i64::from(!m.color);
            }
        }
        1
    }

    fn light_frame(&self, mode: i64, brightness: i64, speed: i64, rgb: [i64; 3], color_mode: i64)
        -> DResult<Vec<u8>> {
        let p = pm::LightParams {
            r: rgb[0],
            g: rgb[1],
            b: rgb[2],
            brightness: brightness.clamp(0, MAX_LEVEL),
            speed: speed.clamp(0, MAX_LEVEL),
            color_mode,
            ..Default::default()
        };
        Ok(pm::build_light(mode, &p, self.frame_len)?)
    }

    /// The current 0x23 block via 0x13 (offsets INFERRED from the write layout).
    pub fn get_lighting(&self) -> DResult<LightingState> {
        let mut link = self.cell.lock();
        self.drain(&mut link);
        let rep = self.transact(&mut link, &pm::build_light_read(self.frame_len)?)?;
        if rep.len() < 19 {
            return failed(format!("{}: short lighting reply ({} bytes)", self.name, rep.len()));
        }
        Ok(LightingState { mode: rep[8], rgb: [rep[9], rep[10], rep[11]], brightness: rep[17], speed: rep[18] })
    }

    // ---- actuation (0x17 read / 0x27 write, strict read-modify-write) ----

    /// The full 126-record table as parsed records (None = all-zero slot).
    fn read_actuation_records(&self, link: &mut Tracked) -> DResult<Vec<Option<pm::ActRecord>>> {
        let frames = pm::iter_actuation_reads(self.frame_len)?;
        let table = self.read_table(link, &frames, pm::ACT_TABLE_SIZE)?;
        let mut records = Vec::new();
        for &off in &self.act_offsets {
            let mut pseudo = vec![0u8; pm::PAYLOAD_START];
            pseudo.extend_from_slice(&table[off.min(table.len())..(off + self.page).min(table.len())]);
            records.extend(pm::parse_actuation_records(&pseudo));
        }
        Ok(records)
    }

    fn write_actuation_records(&self, link: &mut Tracked, records: &[Option<pm::ActRecord>]) -> DResult<()> {
        let last = *self.act_offsets.last().unwrap();
        for &off in &self.act_offsets {
            let start = (off / pm::ACT_RECORD_SIZE).min(records.len());
            let end = (start + self.act_per_frame).min(records.len());
            let specs: Vec<Option<pm::ActRecordSpec>> = records[start..end]
                .iter()
                .map(|r| {
                    r.map(|r| pm::ActRecordSpec {
                        rt_flags: i64::from(r.rt_flags),
                        trip_mm: r.trip_mm,
                        rt_press_mm: r.rt_press_mm,
                        rt_release_mm: r.rt_release_mm,
                        axis_type: i64::from(r.axis_type),
                    })
                })
                .collect();
            let f = pm::build_actuation_frame(off, &specs, off == last, self.frame_len)?;
            self.send(link, &f)?;
            std::thread::sleep(self.page_pause);
        }
        Ok(())
    }

    /// `{device index: record}` for every populated actuation slot.
    pub fn get_actuation(&self) -> DResult<BTreeMap<usize, ActuationInfo>> {
        let mut link = self.cell.lock();
        let recs = self.read_actuation_records(&mut link)?;
        Ok(recs
            .into_iter()
            .enumerate()
            .filter_map(|(i, r)| {
                r.map(|r| {
                    (i, ActuationInfo {
                        rt: r.rt_flags & 0x01 != 0,
                        travel_mm: r.trip_mm,
                        rt_press_mm: r.rt_press_mm,
                        rt_release_mm: r.rt_release_mm,
                        axis_type: r.axis_type,
                    })
                })
            })
            .collect())
    }

    /// `{key name: travel mm}` from one 0x17 sweep (names depend on the board's layout JSON).
    pub fn read_actuation(&self, keymap: Option<&KeyMap>) -> DResult<BTreeMap<String, f64>> {
        let mut link = self.cell.lock();
        let mut vals = BTreeMap::new();
        for (i, rec) in self.read_actuation_records(&mut link)?.into_iter().enumerate() {
            let Some(rec) = rec else { continue };
            let name = keymap.and_then(|k| k.by_index(i)).map(|k| k.name.clone());
            if let Some(n) = name.filter(|n| !n.is_empty()) {
                vals.insert(n, rec.trip_mm);
            }
        }
        Ok(vals)
    }

    // ---- key table (0x12 read / 0x22 write) ----

    fn read_key_table(&self, link: &mut Tracked) -> DResult<Vec<u8>> {
        let frames = pm::build_key_table_read_frames(self.frame_len)?;
        self.read_table(link, &frames, pm::KEY_TABLE_SIZE)
    }

    fn write_key_table(&self, link: &mut Tracked, table: &[u8]) -> DResult<()> {
        let frames = pm::build_key_table_write_frames(table, self.frame_len)?;
        self.send_paged(link, &frames)
    }

    /// Validate a key-table record index BEFORE any read, so a bad index costs zero frames.
    fn check_key_index(key_index: i64) -> DResult<usize> {
        if !(0..pm::KEY_WRITABLE_RECORDS as i64).contains(&key_index) {
            return failed(format!(
                "key index must be 0..{} (records 126..127 are readable but the vendor write \
                 path never writes them)",
                pm::KEY_WRITABLE_RECORDS - 1
            ));
        }
        Ok(key_index as usize)
    }

    /// Strict read-modify-write of ANY number of key records in ONE pass: validate every index,
    /// read all 512 bytes, patch only the listed records, write back. A failed read aborts before
    /// a write frame. One pass is what keeps the PAIRED types (SOCD, RS) from ending half-set.
    fn patch_key_records(&self, records: &BTreeMap<i64, [u8; 4]>) -> DResult<()> {
        let mut patches = BTreeMap::new();
        for (&k, rec) in records {
            patches.insert(Self::check_key_index(k)?, *rec);
        }
        if patches.is_empty() {
            return failed("no key records to write");
        }
        let mut link = self.cell.lock();
        let mut table = self.read_key_table(&mut link)?; // aborts on a partial read
        for (k, rec) in patches {
            let base = k * pm::KEY_RECORD_SIZE;
            table[base..base + pm::KEY_RECORD_SIZE].copy_from_slice(&rec);
        }
        self.write_key_table(&mut link, &table)
    }

    fn patch_key_record(&self, key_index: i64, record: [u8; 4]) -> DResult<()> {
        self.patch_key_records(&BTreeMap::from([(key_index, record)]))
    }

    /// `{record index: decoded record}` for the whole key table (undecoded types come back raw).
    pub fn read_key_records(&self) -> DResult<Vec<(usize, pm::KeyRecord)>> {
        let mut link = self.cell.lock();
        let table = self.read_key_table(&mut link)?;
        Ok(pm::parse_key_table(&table)?)
    }

    /// Bind `key_index` to a plain HID keyboard usage (pageType 2), keeping every other record.
    pub fn set_key_remap(&self, key_index: i64, hid_usage: i64, modifiers: i64) -> DResult<()> {
        self.patch_key_record(key_index, pm::key_record_remap(hid_usage, modifiers))
    }

    /// Clear one key record to UNASSIGNED (for a SOCD/RS pair, call it for both keys).
    pub fn clear_advanced_key(&self, key_index: i64) -> DResult<()> {
        self.patch_key_record(key_index, pm::key_record_unassigned())
    }

    /// Toggle (pageType 10); the captured form is parameterless.
    pub fn set_advanced_tgl(&self, key_index: i64, hid_usage: i64) -> DResult<()> {
        self.patch_key_record(key_index, pm::key_record_tgl(hid_usage))
    }

    /// Mod-Tap (pageType 9) with the RAW delay byte (unit unverified).
    pub fn set_advanced_mt(&self, key_index: i64, delay: i64, tap_hid: i64, hold_hid: i64) -> DResult<()> {
        self.patch_key_record(key_index, pm::key_record_mt(delay, tap_hid, hold_hid)?)
    }

    /// One paired-type record onto both keys in a SINGLE 0x22 sweep; the pairing rules and index
    /// checks run BEFORE the read, so a bad pair costs zero frames.
    fn patch_paired_record(&self, a: i64, b: i64, record: [u8; 4]) -> DResult<()> {
        let ia = Self::check_key_index(a)?;
        let ib = Self::check_key_index(b)?;
        let rec: Vec<i64> = record.iter().map(|&x| i64::from(x)).collect();
        pm::apply_paired_key_record(&[0u8; pm::KEY_TABLE_SIZE], ia as i64, ib as i64, &rec)?;
        self.patch_key_records(&BTreeMap::from([(a, record), (b, record)]))
    }

    /// SOCD (pageType 11) on a pair; `mode` is the raw behaviour byte (only 0x03 is captured).
    pub fn set_advanced_socd(&self, a: i64, b: i64, hid_a: i64, hid_b: i64, mode: i64) -> DResult<()> {
        self.patch_paired_record(a, b, pm::key_record_socd(hid_a, hid_b, mode)?)
    }

    /// Rapid Snap (pageType 12) on a pair.
    pub fn set_advanced_rs(&self, a: i64, b: i64, hid_a: i64, hid_b: i64) -> DResult<()> {
        self.patch_paired_record(a, b, pm::key_record_rs(hid_a, hid_b))
    }

    // ---- DKS travel table (0x18 read / 0x28 write) ----

    fn read_dks_table(&self, link: &mut Tracked) -> DResult<Vec<u8>> {
        let frames = pm::build_dks_travel_read_frames(self.frame_len)?;
        self.read_table(link, &frames, pm::DKS_TABLE_SIZE)
    }

    /// Every populated DKS slot, decoded.
    pub fn read_dks_slots(&self) -> DResult<Vec<pm::DksTravel>> {
        let mut link = self.cell.lock();
        let table = self.read_dks_table(&mut link)?;
        Ok(pm::parse_dks_table(&table)?)
    }

    /// Dynamic Keystroke (pageType 8) on `key_index` pointing at DKS `slot`, with the four travel
    /// points in mm. BOTH tables are read BEFORE EITHER is written (so a failed second read can
    /// never leave a DKS slot with no key pointing at it); then the travel table (0x28) goes first,
    /// the key record (0x22) second.
    pub fn set_advanced_dks(&self, key_index: i64, slot: i64, points_mm: &[f64], actions: &[i64],
                            trigger_masks: &[i64]) -> DResult<()> {
        let k = Self::check_key_index(key_index)?;
        if !(0..pm::DKS_USABLE_SLOTS as i64).contains(&slot) {
            return failed(format!("DKS slot must be 0..{}", pm::DKS_USABLE_SLOTS - 1));
        }
        let record = pm::dks_slot_record(points_mm, actions, trigger_masks)?;
        let key_record = pm::key_record_dks(slot)?;
        let mut link = self.cell.lock();
        let mut dks_table = self.read_dks_table(&mut link)?;
        let mut key_table = self.read_key_table(&mut link)?;
        let base = slot as usize * pm::DKS_SLOT_SIZE;
        dks_table[base..base + pm::DKS_SLOT_SIZE].copy_from_slice(&record);
        key_table[k * pm::KEY_RECORD_SIZE..(k + 1) * pm::KEY_RECORD_SIZE].copy_from_slice(&key_record);
        let frames = pm::build_dks_travel_write_frames(&dks_table, self.frame_len)?;
        self.send_paged(&mut link, &frames)?;
        self.write_key_table(&mut link, &key_table)
    }

    // ---- macros (0x15 read / 0x25 write, binds via 0x12/0x22) ----

    /// The vendor's two-step body read: 4-byte count at `offset`, then count*2 bytes.
    fn read_macro_body(&self, link: &mut Tracked, offset: usize) -> DResult<Vec<pm::MacroEvent>> {
        let req = pm::build_macro_count_read(offset, self.frame_len)?;
        let rep = self.transact(link, &req)?;
        let count = self.exact_payload(&req, &rep)?;
        let words = usize::from(count[0]) | (usize::from(count[1]) << 8);
        if words == 0 {
            return Ok(Vec::new());
        }
        let mut body = vec![(words & 0xFF) as u8, ((words >> 8) & 0xFF) as u8, 0, 0];
        for f in pm::build_macro_body_read_frames(offset, words as i64, self.frame_len)? {
            let r = self.transact(link, &f)?;
            body.extend_from_slice(self.exact_payload(&f, &r)?);
        }
        Ok(pm::decode_macro_events(&body)?)
    }

    /// All stored macros. All-or-nothing: any missing page raises (mandatory before a 0x25 write).
    fn read_macros(&self, link: &mut Tracked) -> DResult<BTreeMap<usize, Vec<pm::MacroEvent>>> {
        let frames = pm::build_macro_read_frames(self.frame_len)?;
        let header = self.read_table(link, &frames, pm::MACRO_HEADER_SIZE)?;
        self.drain(link);
        let mut out = BTreeMap::new();
        for (slot, off) in pm::parse_macro_header(&header)?.into_iter().enumerate() {
            if off != 0 {
                out.insert(slot, self.read_macro_body(link, off as usize)?);
            }
        }
        Ok(out)
    }

    fn macro_slot_from(slot: usize, events: &[pm::MacroEvent]) -> MacroSlot {
        MacroSlot {
            slot: slot as u8,
            // Playback mode/count live in the key BINDING on this board; these are the defaults.
            play_mode: 0,
            repeat_count: 1,
            events: events
                .iter()
                .map(|&(d, h, down)| proto::MacroEvent { delay: i64::from(d), hid: i64::from(h), down })
                .collect(),
        }
    }

    fn check_macro_slot(slot: usize) -> DResult<()> {
        if slot >= pm::MACRO_SLOTS {
            return failed(format!("macro slot must be 0..{}", pm::MACRO_SLOTS - 1));
        }
        Ok(())
    }

    // ---- host stream ----

    /// Refuse host streaming when the profile EXPLICITLY declares `hostEngine: false` (the dongle
    /// accepts 0x32 and silently drops it). No lighting block (legacy) and the wired board pass.
    fn require_host_stream(&self) -> DResult<()> {
        match &self.lighting {
            Some(l) if !l.host_engine => Err(DriverError::Unsupported("host_effects")),
            _ => Ok(()),
        }
    }
}

impl Driver for Mini60 {
    fn read_key_records(&self) -> DResult<Vec<(usize, pm::KeyRecord)>> {
        Mini60::read_key_records(self)
    }
    fn set_key_remap(&self, key_index: i64, hid_usage: i64, modifiers: i64) -> DResult<()> {
        Mini60::set_key_remap(self, key_index, hid_usage, modifiers)
    }
    fn set_advanced_socd(&self, a: i64, b: i64, hid_a: i64, hid_b: i64, mode: i64) -> DResult<()> {
        Mini60::set_advanced_socd(self, a, b, hid_a, hid_b, mode)
    }
    fn set_advanced_rs(&self, a: i64, b: i64, hid_a: i64, hid_b: i64) -> DResult<()> {
        Mini60::set_advanced_rs(self, a, b, hid_a, hid_b)
    }
    fn set_advanced_mt(&self, key_index: i64, delay: i64, tap_hid: i64, hold_hid: i64) -> DResult<()> {
        Mini60::set_advanced_mt(self, key_index, delay, tap_hid, hold_hid)
    }
    fn set_advanced_tgl(&self, key_index: i64, hid_usage: i64) -> DResult<()> {
        Mini60::set_advanced_tgl(self, key_index, hid_usage)
    }
    fn clear_advanced_key(&self, key_index: i64) -> DResult<()> {
        Mini60::clear_advanced_key(self, key_index)
    }

    fn device_status(&self) -> DResult<Option<pm::DeviceStatus>> {
        Mini60::device_status(self)
    }

    fn name(&self) -> &str {
        &self.name
    }

    /// Python `FEATURES`, plus the names the Rust bridge asks for (`host_stream`,
    /// `actuation_readback`, `raw`).
    fn supports(&self, feature: &str) -> bool {
        !self.gated(feature) && matches!(
            feature,
            "lighting" | "lighting_read" | "actuation" | "actuation_read" | "actuation_readback"
                | "per_key_rgb" | "device_info" | "deadband" | "macros" | "host_effects"
                | "host_stream" | "key_remap" | "advanced_keys" | "socd" | "raw"
        )
    }

    /// The vendor's init handshake (the full 0x10 sweep; errors ignored), then seed the per-key
    /// LED mirror from the board's 0x14 table (starts from black if that fails).
    fn connect(&self) -> DResult<()> {
        let mut link = self.cell.lock();
        if let Ok(frames) = pm::build_device_info_frames(self.frame_len) {
            for f in frames {
                if self.send(&mut link, &f).is_err() {
                    break;
                }
            }
        }
        let _ = self.seed_led_state(&mut link);
        Ok(())
    }

    fn rx_age(&self) -> Option<Duration> {
        self.cell.rx_age()
    }

    /// VID:PID as the first slot (see the module docs).
    fn device_info(&self) -> DResult<Option<(Option<String>, Option<String>)>> {
        let (vid, pid) = self.device_identity()?;
        Ok(Some((Some(format!("{vid:04X}:{pid:04X}")), None)))
    }

    /// A MINI mode byte; Win60-vocabulary bytes (0 static, 10 custom) are translated ONLY when
    /// the board does not declare them natively. `power_on = false` sends mode 0 (lights off).
    /// `bg`, `direction` and `full_color` are not wired (the builder has no such fields).
    fn set_lighting(&self, light: &proto::Light) -> DResult<()> {
        let mut m = light.mode;
        if !self.native_modes.contains(&m) {
            if m == WIN60_MODE_STATIC {
                m = i64::from(pm::LIGHT_MODE_STATIC);
            } else if m == WIN60_MODE_CUSTOM {
                m = i64::from(pm::LIGHT_MODE_CUSTOM);
            }
        }
        if !light.power_on {
            m = 0;
        }
        if !(0..=i64::from(pm::LIGHT_MODE_CUSTOM)).contains(&m) {
            return failed(format!("lighting mode {} out of range for {}", light.mode, self.name));
        }
        let f = self.light_frame(m, light.brightness, light.speed, light.fg, self.color_mode_for(m))?;
        let mut link = self.cell.lock();
        self.send(&mut link, &f)
    }

    /// Update the host-side table mirror, switch to effect mode 20, then write the FULL 504-byte
    /// 0x24 table. Cumulative: keys not in this call keep their last colour.
    fn set_per_key_rgb(&self, colors: &BTreeMap<i64, [i64; 3]>, brightness: i64, speed: i64)
        -> DResult<()> {
        let table = {
            let mut st = self.led_state.lock().unwrap_or_else(|e| e.into_inner());
            let mut changed = false;
            for (&idx, rgb) in colors {
                if (0..pm::CUSTOM_LED_COUNT as i64).contains(&idx) {
                    st[idx as usize] = [(rgb[0] & 0xFF) as u8, (rgb[1] & 0xFF) as u8, (rgb[2] & 0xFF) as u8];
                    changed = true;
                }
            }
            if !changed {
                return failed("no valid key indices for this board");
            }
            let triples: Vec<[i64; 3]> =
                st.iter().map(|c| [i64::from(c[0]), i64::from(c[1]), i64::from(c[2])]).collect();
            pm::build_custom_led_table(&triples)?
        };
        // colorMode stays the default 1 on this mode-20 frame: the verified round trip used it.
        let light = self.light_frame(i64::from(pm::LIGHT_MODE_CUSTOM), brightness, speed, [0x90, 0xEE, 0x90], 1)?;
        let frames = pm::build_custom_led_write_frames(&table, self.frame_len)?;
        let mut link = self.cell.lock();
        self.send(&mut link, &light)?;
        self.send_paged(&mut link, &frames)
    }

    /// Custom mode (effect 20) at full brightness: the engine bakes brightness into its colours.
    fn begin_host_stream(&self) -> DResult<()> {
        self.require_host_stream()?;
        let f = self.light_frame(i64::from(pm::LIGHT_MODE_CUSTOM), MAX_LEVEL, MAX_LEVEL, [0x90, 0xEE, 0x90], 1)?;
        let mut link = self.cell.lock();
        self.send(&mut link, &f)
    }

    /// One live per-key frame (unlisted keys go dark): always the full 9-chunk 0x32 frame (no
    /// diff cache; `force` is accepted for parity). Fire-and-forget: no replies are read. The link
    /// is held for the whole frame so a light write cannot slip between chunks.
    fn stream_frame(&self, colors: &BTreeMap<i64, [i64; 3]>, _force: bool) -> DResult<()> {
        self.require_host_stream()?;
        let mut triples = vec![[0i64; 3]; pm::CUSTOM_LED_COUNT];
        for (&idx, rgb) in colors {
            if (0..pm::CUSTOM_LED_COUNT as i64).contains(&idx) {
                triples[idx as usize] = *rgb;
            }
        }
        let frames = build_stream_frames(&pm::build_custom_led_table(&triples)?, self.frame_len)?;
        let mut link = self.cell.lock();
        for f in &frames {
            self.send(&mut link, f)?;
        }
        Ok(())
    }

    /// Stop/clear the live stream (0x36), handing the LEDs back to the firmware effect.
    fn end_host_stream(&self) -> DResult<()> {
        let mut link = self.cell.lock();
        self.send(&mut link, &build_stream_clear(self.frame_len))
    }

    /// 0x17 sweep -> patch ONLY the selected slots (keeping axisType, the rampage bit and every
    /// other key's record) -> full 0x27 sweep. A failed read aborts before any write. Modes 12/13
    /// set the RT flag; for mode 12 a zero release falls back to the press value (INFERRED).
    fn set_actuation(&self, indices: &[usize], mode: u8, travel_mm: f64, rt_press_mm: Option<f64>,
                     rt_release_mm: Option<f64>) -> DResult<()> {
        let idxs: BTreeSet<usize> =
            indices.iter().copied().filter(|&i| i < pm::ACT_TABLE_SIZE / pm::ACT_RECORD_SIZE).collect();
        if idxs.is_empty() {
            return failed("no valid key indices for this board");
        }
        let rt = RT_MODES.contains(&mode);
        let press = rt_press_mm.unwrap_or(0.0);
        let mut release = rt_release_mm.unwrap_or(0.0);
        if rt && release <= 0.0 {
            release = press;
        }
        let mut link = self.cell.lock(); // atomic across read -> patch -> write
        let mut records = self.read_actuation_records(&mut link)?; // raises on partial read
        for i in idxs {
            let Some(slot) = records.get_mut(i) else {
                return failed(format!("actuation record {i} missing from the read-back"));
            };
            let old = *slot;
            let axis = old.map_or(0, |o| o.axis_type);
            let flags = (old.map_or(0, |o| o.rt_flags) & !0x01) | u8::from(rt);
            *slot = Some(if rt {
                pm::ActRecord { rt_flags: flags, trip_mm: travel_mm, rt_press_mm: press, rt_release_mm: release, axis_type: axis }
            } else {
                pm::ActRecord {
                    rt_flags: flags,
                    trip_mm: travel_mm,
                    rt_press_mm: old.map_or(0.0, |o| o.rt_press_mm),
                    rt_release_mm: old.map_or(0.0, |o| o.rt_release_mm),
                    axis_type: axis,
                }
            });
        }
        self.write_actuation_records(&mut link, &records)
    }

    fn read_trigger_detail(&self, _km: &KeyMap) -> DResult<BTreeMap<usize, TriggerDetail>> {
        Ok(self
            .get_actuation()?
            .into_iter()
            .map(|(i, a)| {
                (i, TriggerDetail {
                    mode: if a.rt { 12 } else { 0 },
                    travel_mm: a.travel_mm,
                    rt_press_mm: a.rt_press_mm,
                    rt_release_mm: a.rt_release_mm,
                })
            })
            .collect())
    }

    /// Dead zones are board-global (0x11 read / 0x21 write config table).
    fn deadband_scope(&self) -> &'static str {
        "global"
    }

    /// `raw_by_index` is ignored (global board). A non-finite `top_mm`/`bottom_mm` means "leave
    /// unchanged". Strict read-modify-write of the 64-byte game-mode table; the top zone (offset
    /// 8) is capture-confirmed, the bottom (offset 9) SOURCE-ONLY.
    fn set_deadband(&self, _raw_by_index: &BTreeMap<usize, (i64, i64)>, top_mm: f64, bottom_mm: f64)
        -> DResult<()> {
        self.require_verified("deadband")?;
        let top = top_mm.is_finite().then_some(top_mm);
        let bottom = bottom_mm.is_finite().then_some(bottom_mm);
        if top.is_none() && bottom.is_none() {
            return failed("no dead-zone values given");
        }
        let mut link = self.cell.lock();
        let frames = pm::build_config_read_frames(self.frame_len)?;
        let tbl = self.read_table(&mut link, &frames, pm::CONFIG_TABLE_SIZE)?;
        let mut payload = tbl[..pm::PAGE].to_vec();
        if let Some(t) = top {
            payload = pm::set_deadzone(&payload, t)?;
        }
        if let Some(b) = bottom {
            let raw = pm::mm_to_raw(b);
            if raw > 0xFF {
                return failed("dead zone > 2.55 mm: field is a single byte");
            }
            payload[pm::CONFIG_DEADZONE_OFFSET + 1] = raw as u8;
        }
        let out = pm::build_config_write_frames(&payload, self.frame_len)?;
        self.send_paged(&mut link, &out)
    }

    /// Without the keys' matrix positions SOCD cannot be placed on this board: refuse loudly
    /// (see [`Driver::set_socd_keyed`]).
    fn set_socd(&self, pairs: &[SocdPair]) -> DResult<()> {
        if pairs.is_empty() {
            return failed(format!(
                "{}: no SOCD pairs given (this board stores SOCD per key record; clear a pair \
                 with clear_advanced_key on both of its keys)", self.name));
        }
        failed(format!(
            "{}: an SOCD pair needs key1_index/key2_index (this board's key-table matrix positions) \
             as well as key1_hid/key2_hid", self.name))
    }

    /// EVERY pair lands in ONE read-modify-write pass. `model` is the raw behaviour byte
    /// (default 0x03, the only captured value).
    fn set_socd_keyed(&self, pairs: &[SocdKeyPair]) -> DResult<()> {
        if pairs.is_empty() {
            return self.set_socd(&[]);
        }
        let mut patches = BTreeMap::new();
        for e in pairs {
            let (Some(ia), Some(ib)) = (e.key1_index, e.key2_index) else {
                return failed(format!(
                    "{}: an SOCD pair needs key1_index/key2_index (this board's key-table matrix \
                     positions) as well as key1_hid/key2_hid - got {e:?}", self.name));
            };
            let a = Self::check_key_index(ia)?;
            let b = Self::check_key_index(ib)?;
            let rec = pm::key_record_socd(e.key1_hid, e.key2_hid, e.model.unwrap_or(i64::from(pm::SOCD_MODE_KEY1_PRIORITY)))?;
            let wide: Vec<i64> = rec.iter().map(|&x| i64::from(x)).collect();
            pm::apply_paired_key_record(&[0u8; pm::KEY_TABLE_SIZE], a as i64, b as i64, &wide)?;
            patches.insert(ia, rec);
            patches.insert(ib, rec);
        }
        self.patch_key_records(&patches)
    }

    /// Developer-console raw report (report id at `[0]`); the vendor frame behind it goes through
    /// the same NEVER-SEND guard.
    fn send_raw(&self, report: &[u8]) -> DResult<()> {
        self.guard(report.get(1..).unwrap_or(&[]))?;
        // The typed-bytes path honours the same gates as the named writes.
        match report.get(2) {
            Some(0x21) => self.require_verified("deadband")?,
            Some(0x25) => self.require_verified("macros")?,
            _ => {}
        }
        self.cell.lock().write(report)?;
        Ok(())
    }

    fn macro_slots(&self) -> usize {
        pm::MACRO_SLOTS
    }

    fn list_macros(&self) -> DResult<BTreeMap<usize, MacroSlot>> {
        self.require_verified("macros")?;
        let mut link = self.cell.lock();
        Ok(self
            .read_macros(&mut link)?
            .iter()
            .map(|(&s, ev)| (s, Self::macro_slot_from(s, ev)))
            .collect())
    }

    fn read_macro(&self, slot: usize) -> DResult<Option<MacroSlot>> {
        self.require_verified("macros")?;
        Self::check_macro_slot(slot)?;
        let mut link = self.cell.lock();
        Ok(self.read_macros(&mut link)?.get(&slot).map(|ev| Self::macro_slot_from(slot, ev)))
    }

    /// Store `events` in macro `slot` (empty = delete). Playback mode/count live in the key
    /// binding, so they are ignored here. Strict read-modify-write of the WHOLE macro table (the
    /// vendor rewrites the 400-byte header and every body on each save); a failed read aborts.
    fn write_macro(&self, slot: usize, events: &[proto::MacroEvent], _play_mode: i64,
                   _repeat_count: i64) -> DResult<()> {
        self.require_verified("macros")?;
        Self::check_macro_slot(slot)?;
        let mut link = self.cell.lock();
        let mut macros = self.read_macros(&mut link)?; // raises on partial read
        if events.is_empty() {
            macros.remove(&slot);
        } else {
            // validate on the ORIGINAL ints (range errors, never silent wraps)
            let raw: Vec<(i64, i64, bool)> = events.iter().map(|e| (e.delay, e.hid, e.down)).collect();
            pm::encode_macro_events(&raw)?;
            macros.insert(slot, events.iter().map(|e| (e.delay as u16, e.hid as u8, e.down)).collect());
        }
        let by_slot: BTreeMap<i64, Vec<(i64, i64, bool)>> = macros
            .into_iter()
            .map(|(s, ev)| {
                (s as i64, ev.into_iter().map(|(d, h, down)| (i64::from(d), i64::from(h), down)).collect())
            })
            .collect();
        let table = pm::build_macro_table(&by_slot)?;
        let frames = pm::build_macro_write_frames(&table, self.frame_len)?;
        self.send_paged(&mut link, &frames)
    }

    fn read_macro_bindings(&self) -> DResult<BTreeMap<usize, u8>> {
        Ok(self
            .read_key_records()?
            .into_iter()
            .filter_map(|(i, r)| match r {
                pm::KeyRecord::Macro { macro_index, .. } => Some((i, macro_index)),
                _ => None,
            })
            .collect())
    }

    /// Bind macro `slot` to key record `key_index` (pageType 6), preserving every other record.
    /// Python defaults: play mode 0 (once), loop count 1.
    fn bind_macro(&self, key_index: usize, slot: usize, play_mode: Option<i64>,
                  repeat_count: Option<i64>, _ctx: &KeymapCtx) -> DResult<()> {
        self.require_verified("macros")?;
        let rec = pm::key_record_macro(slot as i64, play_mode.unwrap_or(0), repeat_count.unwrap_or(1))?;
        self.patch_key_record(key_index as i64, rec)
    }

    /// Clear a key record back to UNASSIGNED.
    fn unbind_key(&self, key_index: usize, _ctx: &KeymapCtx) -> DResult<()> {
        self.patch_key_record(key_index as i64, pm::key_record_unassigned())
    }
}
