//! Original-state backup for the Win60 family: read every table the board can read back, and put a saved copy
//! back. A child module of `win60` (it uses the driver's private link discipline).
//!
//! Both operations hold the link for their whole run, so the live reader, the host effect engine and every other
//! driver call give way and no reply is lost or reordered. The restore holds `last_frame` before the link (the
//! lock order the engine's `stream_frame` uses) and clears it, so a streamed frame cannot be diffed against
//! pages the restore has since rewritten.
//!
//! What the Win60 cannot read back (lighting mode, SOCD pairs, poll rate) is listed in [`NOT_READABLE`] and never
//! touched. Contents (key bindings, macro events) never appear in an error or a note: only table names, slot
//! numbers and key indices.

use super::{failed, Tracked, Win60, PAGE_PAUSE};
use crate::backup::{CaptureError, DeviceState, RestoreError, RestoreReport, TableFailure};
use crate::driver::{DResult, Driver, DriverError, KeymapCtx, Paint};
use crate::keymap::KeyMap;
use aether_protocol as proto;
use std::collections::BTreeMap;
use std::io;
use std::time::Duration;

/// Sweeps over the keys that did not answer before the capture is called incomplete.
pub const TRIGGER_CAPTURE_SWEEPS: usize = 3;
/// Default pause between two tables of a restore.
pub const RESTORE_PAUSE: Duration = Duration::from_millis(60);

/// One trigger record in the `trigger` table: `[index, mode, travel lo, hi, interval1 lo, hi, interval2 lo, hi]`.
const TRIGGER_RECORD: usize = 8;

pub const NOT_READABLE: [&str; 3] = [
    "lighting mode, colours, brightness and speed (the keyboard has no read-back for them)",
    "SOCD pairs (the keyboard has no read-back for them)",
    "polling rate (the keyboard has no read-back for it)",
];

type Trigger = (u8, u16, u16, u16);

fn encode_triggers(cfgs: &BTreeMap<usize, Trigger>) -> Vec<u8> {
    let mut out = Vec::with_capacity(cfgs.len() * TRIGGER_RECORD);
    for (&idx, &(mode, travel, i1, i2)) in cfgs {
        out.push(idx as u8);
        out.push(mode);
        out.extend_from_slice(&travel.to_le_bytes());
        out.extend_from_slice(&i1.to_le_bytes());
        out.extend_from_slice(&i2.to_le_bytes());
    }
    out
}

fn decode_triggers(bytes: &[u8]) -> Option<BTreeMap<usize, Trigger>> {
    if bytes.len() % TRIGGER_RECORD != 0 {
        return None;
    }
    let mut out = BTreeMap::new();
    for r in bytes.chunks_exact(TRIGGER_RECORD) {
        let idx = r[0] as usize;
        let u16_at = |o: usize| u16::from_le_bytes([r[o], r[o + 1]]);
        if idx >= 132 || out.insert(idx, (r[1], u16_at(2), u16_at(4), u16_at(6))).is_some() {
            return None;
        }
    }
    Some(out)
}

/// Two macro images are the same when they are byte-equal or both decode to "no macro" (all 0xFF = never
/// written, all 0x00 = unused).
fn macro_same(a: &[u8], b: &[u8]) -> bool {
    a == b || (proto::parse_macro_table(a).is_none() && proto::parse_macro_table(b).is_none())
}

fn table_error(what: &str, e: io::Error) -> CaptureError {
    CaptureError::Failed(format!("{what}: {e}"))
}

fn incomplete(what: &str) -> CaptureError {
    CaptureError::Incomplete { what: what.to_string() }
}

fn driver_to_capture(what: &str, e: DriverError) -> CaptureError {
    match e {
        DriverError::Io(e) => table_error(what, e),
        _ => incomplete(what),
    }
}

impl Win60 {
    /// Read a paged table, mapping every miss (dropped page, short reply, silence) to "incomplete".
    fn capture_paged(
        &self,
        link: &mut Tracked,
        what: &str,
        request: &[u8],
        parse: impl Fn(&[u8]) -> Option<proto::TableChunk>,
        total: usize,
        stride: usize,
    ) -> Result<Vec<u8>, CaptureError> {
        match Self::read_paged(link, request, parse, total, stride, self.table_read_timeout) {
            Ok(Some(t)) => Ok(t),
            Ok(None) => Err(incomplete(what)),
            Err(e) => Err(table_error(what, e)),
        }
    }

    fn capture_macro_locked(&self, link: &mut Tracked, slot: usize) -> Result<Vec<u8>, CaptureError> {
        let what = format!("macro slot {slot}");
        let s = slot as i64;
        let request = proto::build_read_macro(s).map_err(|e| CaptureError::Failed(e.to_string()))?;
        self.capture_paged(link, &what, &request, |b| proto::parse_macro_chunk(b, s), proto::MACRO_SLOT_BYTES, 58)
    }

    fn capture_deadband_locked(&self, link: &mut Tracked) -> Result<Vec<u8>, CaptureError> {
        self.capture_paged(link, "the dead-band table", &proto::build_read_deadband(),
                           proto::parse_deadband_chunk, proto::DEADBAND_TABLE_BYTES, 58)
    }

    fn capture_switch_locked(&self, link: &mut Tracked) -> Result<Vec<u8>, CaptureError> {
        self.capture_paged(link, "the switch table", &proto::build_read_switch_table(),
                           proto::parse_switch_chunk, proto::SWITCH_TABLE_BYTES, 58)
    }

    /// The trigger records of every key in `indices`, or the keys that never answered after
    /// [`TRIGGER_CAPTURE_SWEEPS`] sweeps (only the silent ones are asked again).
    fn capture_triggers_locked(&self, link: &mut Tracked, indices: &[usize])
        -> Result<BTreeMap<usize, Trigger>, CaptureError> {
        let mut got: BTreeMap<usize, Trigger> = BTreeMap::new();
        let mut want: Vec<usize> = indices.to_vec();
        for _ in 0..TRIGGER_CAPTURE_SWEEPS {
            for (i, c) in self.sweep(link, &want, None) {
                got.insert(i, (c.mode, c.travel, c.interval1, c.interval2));
            }
            want.retain(|i| !got.contains_key(i));
            if want.is_empty() {
                return Ok(got);
            }
        }
        let first = want[0];
        Err(incomplete(&format!("the trigger settings of {} key(s), first key index {first}", want.len())))
    }

    /// Everything readable, under the caller's hold of the link. Writes nothing.
    pub(super) fn capture_locked(
        &self,
        link: &mut Tracked,
        indices: &[usize],
        info: (Option<String>, Option<String>),
    ) -> Result<DeviceState, CaptureError> {
        let mut st = DeviceState::new(&self.name);
        st.firmware = info.0;
        st.build = info.1;
        for (name, what, fn_layer) in [("keymap.base", "the base key layer", false), ("keymap.fn", "the Fn key layer", true)] {
            match self.read_keymap_locked(link, fn_layer) {
                Ok(Some(t)) => st.put(name, t),
                Ok(None) => return Err(incomplete(what)),
                Err(e) => return Err(table_error(what, e)),
            }
        }
        for slot in 0..proto::MACRO_SLOTS as usize {
            let t = self.capture_macro_locked(link, slot)?;
            st.put(format!("macro.{slot}"), t);
        }
        let t = self.capture_deadband_locked(link)?;
        st.put("deadband", t);
        let t = self.capture_switch_locked(link)?;
        st.put("switch", t);
        let cfgs = self.capture_triggers_locked(link, indices)?;
        st.put("trigger", encode_triggers(&cfgs));
        let paint = self
            .read_paint_locked(link)
            .map_err(|e| driver_to_capture("the per-key colour tables", e))?;
        st.put("paint.active", vec![paint.active]);
        st.put("paint.slot0", paint.slot0);
        st.put("paint.slot1", paint.slot1);
        st.not_readable = NOT_READABLE.iter().map(|s| s.to_string()).collect();
        Ok(st)
    }

    pub(super) fn capture_state_impl(&self, km: &KeyMap) -> Result<DeviceState, CaptureError> {
        let mut indices = km.indices();
        indices.sort_unstable();
        indices.dedup();
        // The firmware strings come first, under their own short hold of the link (informational only).
        let info = self.device_info().ok().flatten().unwrap_or((None, None));
        let mut link = self.link();
        self.capture_locked(&mut link, &indices, info)
    }

    /// `read_paint` under the caller's hold of the link.
    pub(super) fn read_paint_locked(&self, link: &mut Tracked) -> DResult<Paint> {
        let mut active = None;
        Self::exchange(
            link,
            &proto::build_read_custom_number(),
            self.table_read_timeout,
            |body| {
                active = proto::parse_custom_number(body);
                active.is_some()
            },
        )?;
        let Some(active) = active else {
            return failed("paint read failed (cmd 9, active slot)");
        };

        let mut read_slot = |slot| -> DResult<Vec<u8>> {
            let table = Self::read_paged(
                link,
                &proto::build_read_custom_light(slot)?,
                |body| {
                    let chunk = proto::parse_custom_light_chunk(body, slot)?;
                    let start = chunk.page * proto::CUSTOM_LIGHT_CHUNK;
                    let expected = proto::CUSTOM_LIGHT_TABLE_BYTES
                        .saturating_sub(start)
                        .min(proto::CUSTOM_LIGHT_CHUNK);
                    (chunk.data.len() == expected).then_some(proto::TableChunk {
                        page: chunk.page,
                        data: chunk.data,
                    })
                },
                proto::CUSTOM_LIGHT_TABLE_BYTES,
                proto::CUSTOM_LIGHT_CHUNK,
                self.table_read_timeout,
            )?;
            table.ok_or_else(|| DriverError::Failed(format!("paint read failed (cmd 9, slot {slot})")))
        };
        Ok(Paint { active, slot0: read_slot(0)?, slot1: read_slot(1)? })
    }

    // ---- restore ----

    fn check_target(&self, target: &DeviceState) -> Result<(), RestoreError> {
        let bad = |m: String| Err(RestoreError::Invalid(m));
        if target.version != crate::backup::STATE_VERSION {
            return bad(format!("unknown backup version {}", target.version));
        }
        if target.driver != self.name {
            return bad(format!("it is from \"{}\", this keyboard is \"{}\"", target.driver, self.name));
        }
        let mut sized: Vec<(String, usize)> = vec![
            ("keymap.base".into(), proto::KEYMAP_TABLE_BYTES),
            ("keymap.fn".into(), proto::KEYMAP_TABLE_BYTES),
            ("deadband".into(), proto::DEADBAND_TABLE_BYTES),
            ("switch".into(), proto::SWITCH_TABLE_BYTES),
            ("paint.active".into(), 1),
            ("paint.slot0".into(), proto::CUSTOM_LIGHT_TABLE_BYTES),
            ("paint.slot1".into(), proto::CUSTOM_LIGHT_TABLE_BYTES),
        ];
        sized.extend((0..proto::MACRO_SLOTS).map(|s| (format!("macro.{s}"), proto::MACRO_SLOT_BYTES)));
        for (name, len) in sized {
            match target.table(&name) {
                Some(t) if t.len() == len => {}
                Some(t) => return bad(format!("table {name} has {} bytes, expected {len}", t.len())),
                None => return bad(format!("table {name} is missing")),
            }
        }
        if target.table("paint.active").is_some_and(|t| t[0] > 1) {
            return bad("the active colour slot is not 0 or 1".into());
        }
        match target.table("trigger").and_then(decode_triggers) {
            Some(t) if !t.is_empty() => Ok(()),
            _ => bad("the trigger table is missing or damaged".into()),
        }
    }

    pub(super) fn restore_state_impl(
        &self,
        km: &KeyMap,
        ctx: &KeymapCtx,
        target: &DeviceState,
        persist_safety: &mut dyn FnMut(&DeviceState) -> Result<(), String>,
    ) -> Result<RestoreReport, RestoreError> {
        self.check_target(target)?;
        let mut indices = km.indices();
        indices.sort_unstable();
        indices.dedup();
        let info = self.device_info().ok().flatten().unwrap_or((None, None));
        // Lock order last_frame -> link, as in `stream_frame` / `write_paint`.
        let mut last = self.last_frame.lock().unwrap_or_else(|e| e.into_inner());
        *last = None;
        let mut link = self.link();

        let current = self.capture_locked(&mut link, &indices, info).map_err(RestoreError::Capture)?;
        persist_safety(&current).map_err(RestoreError::NotPersisted)?;

        let mut rep = RestoreReport { not_restorable: target.not_readable.clone(), ..Default::default() };
        if target.firmware.is_some() && current.firmware.is_some() && target.firmware != current.firmware {
            rep.notes.push("the keyboard's firmware is not the one the backup was taken on".into());
        }
        let pause = || std::thread::sleep(self.restore_pause);

        self.restore_macros(&mut link, target, &current, &mut rep);
        pause();
        self.restore_keymaps(&mut link, ctx, target, &current, &mut rep);
        pause();
        self.restore_triggers(&mut link, target, &current, &mut rep);
        pause();
        for (name, total) in [("deadband", proto::DEADBAND_TABLE_BYTES), ("switch", proto::SWITCH_TABLE_BYTES)] {
            self.restore_flat_table(&mut link, name, total, target, &current, &mut rep);
            pause();
        }
        self.restore_paint(&mut link, target, &current, &mut rep);
        drop(link);
        drop(last);
        Ok(rep)
    }

    fn fail(rep: &mut RestoreReport, table: &str, reason: impl Into<String>) {
        rep.failed.push(TableFailure { table: table.to_string(), reason: reason.into() });
    }

    fn restore_macros(&self, link: &mut Tracked, target: &DeviceState, current: &DeviceState, rep: &mut RestoreReport) {
        for slot in 0..proto::MACRO_SLOTS as usize {
            let name = format!("macro.{slot}");
            let (want, have) = (target.table(&name).unwrap_or(&[]), current.table(&name).unwrap_or(&[]));
            if macro_same(have, want) {
                rep.unchanged.push(name);
                continue;
            }
            let unused = want.iter().all(|&b| b == 0xFF);
            let image: Vec<u8> = if unused { vec![0; proto::MACRO_SLOT_BYTES] } else { want.to_vec() };
            if unused {
                rep.notes.push(format!("macro slot {slot} was never written; restored as unused"));
            }
            let result = (|| -> Result<(), String> {
                let pkts = proto::build_macro_raw(slot as i64, &image).map_err(|e| e.to_string())?;
                Self::write_paged(link, &pkts).map_err(|e| format!("write failed: {e}"))?;
                match self.capture_macro_locked(link, slot) {
                    Ok(back) if macro_same(&back, want) => Ok(()),
                    Ok(_) => Err("read back differently from the backup".into()),
                    Err(e) => Err(format!("could not be read back: {e}")),
                }
            })();
            match result {
                Ok(()) => rep.restored.push(name),
                Err(reason) => Self::fail(rep, &name, reason),
            }
            std::thread::sleep(PAGE_PAUSE);
        }
    }

    /// Base layer (composed over the backup exactly as every Aether write composes it) then the Fn layer, as one
    /// Apply; both read back.
    fn restore_keymaps(&self, link: &mut Tracked, ctx: &KeymapCtx, target: &DeviceState, current: &DeviceState,
                       rep: &mut RestoreReport) {
        let (want_base, want_fn) = (target.table("keymap.base").unwrap_or(&[]), target.table("keymap.fn").unwrap_or(&[]));
        let none = BTreeMap::new();
        let compose = |t: &[u8]| proto::compose_base_keymap(t, &ctx.default_hids, &ctx.layer_indices, &none);
        let want_base = compose(want_base);
        let have_base = compose(current.table("keymap.base").unwrap_or(&[]));
        let have_fn = current.table("keymap.fn").unwrap_or(&[]);
        if have_base == want_base && have_fn == want_fn {
            rep.unchanged.extend(["keymap.base".to_string(), "keymap.fn".to_string()]);
            return;
        }
        if let Err(e) = Self::write_paged(link, &proto::build_base_keymap_raw(&want_base)) {
            Self::fail(rep, "keymap.base", format!("write failed: {e}"));
        }
        // The base layer alone leaves the board stuck in Fn mode: the Fn layer is written whatever happened to
        // the base layer, with a second try.
        let pkts = proto::build_fn_keymap_table(want_fn);
        let fn_written = Self::write_paged(link, &pkts).or_else(|_| Self::write_paged(link, &pkts));
        if let Err(e) = &fn_written {
            Self::fail(rep, "keymap.fn", format!("write failed: {e}"));
        }
        for (name, fn_layer, want, written) in [
            ("keymap.base", false, &want_base[..], !rep.failed.iter().any(|f| f.table == "keymap.base")),
            ("keymap.fn", true, want_fn, fn_written.is_ok()),
        ] {
            if !written {
                continue;
            }
            match self.read_keymap_locked(link, fn_layer) {
                Ok(Some(back)) if back == want => rep.restored.push(name.to_string()),
                Ok(Some(_)) => Self::fail(rep, name, "read back differently from the backup"),
                Ok(None) => Self::fail(rep, name, "could not be read back whole"),
                Err(e) => Self::fail(rep, name, format!("could not be read back: {e}")),
            }
        }
    }

    fn restore_triggers(&self, link: &mut Tracked, target: &DeviceState, current: &DeviceState,
                        rep: &mut RestoreReport) {
        let want = target.table("trigger").and_then(decode_triggers).unwrap_or_default();
        let have = current.table("trigger").and_then(decode_triggers).unwrap_or_default();
        let todo: Vec<usize> = want.iter().filter(|(i, c)| have.get(i) != Some(c)).map(|(&i, _)| i).collect();
        if todo.is_empty() {
            rep.unchanged.push("trigger".into());
            return;
        }
        let mut groups: Vec<(Trigger, Vec<i64>)> = Vec::new();
        for &i in &todo {
            let cfg = want[&i];
            match groups.iter_mut().find(|(c, _)| *c == cfg) {
                Some((_, keys)) => keys.push(i as i64),
                None => groups.push((cfg, vec![i as i64])),
            }
        }
        let mut errors: Vec<String> = Vec::new();
        for ((mode, travel, i1, i2), keys) in groups {
            let sent = proto::build_trigger_raw(mode as i64, &keys, travel as i64, i1 as i64, i2 as i64)
                .map_err(|e| e.to_string())
                .and_then(|p| link.write(&p).map_err(|e| e.to_string()));
            if let Err(e) = sent {
                errors.push(format!("write failed for {} key(s): {e}", keys.len()));
            }
            std::thread::sleep(PAGE_PAUSE);
        }
        // Read every key of the board back (the keys asked for, over a few sweeps).
        let mut back: BTreeMap<usize, Trigger> = BTreeMap::new();
        let mut ask: Vec<usize> = todo.clone();
        for _ in 0..TRIGGER_CAPTURE_SWEEPS {
            for (i, c) in self.sweep(link, &ask, None) {
                back.insert(i, (c.mode, c.travel, c.interval1, c.interval2));
            }
            ask.retain(|i| !back.contains_key(i));
            if ask.is_empty() {
                break;
            }
        }
        let wrong: Vec<usize> = todo.iter().copied().filter(|i| back.get(i) != want.get(i)).collect();
        if errors.is_empty() && wrong.is_empty() {
            rep.restored.push("trigger".into());
        } else {
            let mut reason = errors.join("; ");
            if !wrong.is_empty() {
                if !reason.is_empty() {
                    reason.push_str("; ");
                }
                reason.push_str(&format!("{} key(s) did not read back as in the backup, first key index {}",
                                         wrong.len(), wrong[0]));
            }
            Self::fail(rep, "trigger", reason);
        }
    }

    /// The dead-band and switch tables: written whole from the backup, read back whole.
    fn restore_flat_table(&self, link: &mut Tracked, name: &str, total: usize, target: &DeviceState,
                          current: &DeviceState, rep: &mut RestoreReport) {
        let want = target.table(name).unwrap_or(&[]);
        if current.table(name) == Some(want) {
            rep.unchanged.push(name.to_string());
            return;
        }
        let deadband = name == "deadband";
        let built = if deadband {
            proto::build_deadband_table(&BTreeMap::new(), 0, 0, 132, Some(want))
        } else {
            proto::build_switch_table(&BTreeMap::new(), 0, 132, Some(want))
        };
        let result = (|| -> Result<(), String> {
            let pkts = built.map_err(|e| e.to_string())?;
            Self::write_paged(link, &pkts).map_err(|e| format!("write failed: {e}"))?;
            let back = if deadband { self.capture_deadband_locked(link) } else { self.capture_switch_locked(link) };
            match back {
                Ok(b) if b.len() == total && b == want => Ok(()),
                Ok(_) => Err("read back differently from the backup".into()),
                Err(e) => Err(format!("could not be read back: {e}")),
            }
        })();
        match result {
            Ok(()) => rep.restored.push(name.to_string()),
            Err(reason) => Self::fail(rep, name, reason),
        }
    }

    fn restore_paint(&self, link: &mut Tracked, target: &DeviceState, current: &DeviceState, rep: &mut RestoreReport) {
        let get = |s: &DeviceState| Paint {
            active: s.table("paint.active").map_or(0, |t| t[0]),
            slot0: s.table("paint.slot0").unwrap_or(&[]).to_vec(),
            slot1: s.table("paint.slot1").unwrap_or(&[]).to_vec(),
        };
        let (want, have) = (get(target), get(current));
        if want == have {
            rep.unchanged.push("paint".into());
            return;
        }
        // The slot written last becomes the active one: write the other slot first (only if it differs), then the
        // wanted active slot (whenever anything differs, so the active slot ends right).
        let (first, last) = if want.active == 0 { (1usize, 0usize) } else { (0, 1) };
        let table = |p: &Paint, s: usize| if s == 0 { p.slot0.clone() } else { p.slot1.clone() };
        let order: Vec<usize> = [first, last]
            .into_iter()
            .filter(|&s| s == last || table(&want, s) != table(&have, s))
            .collect();
        let result = (|| -> Result<(), String> {
            for slot in order {
                let colors = proto::custom_light_colors(&table(&want, slot))
                    .into_iter()
                    .map(|(i, rgb)| (i, rgb.map(i64::from)))
                    .collect();
                Self::write_paged(link, &proto::build_custom_light(&colors, slot as i64))
                    .map_err(|e| format!("write failed: {e}"))?;
            }
            match self.read_paint_locked(link) {
                Ok(back) if back == want => Ok(()),
                Ok(_) => Err("read back differently from the backup".into()),
                Err(e) => Err(format!("could not be read back: {e}")),
            }
        })();
        match result {
            Ok(()) => rep.restored.push("paint".into()),
            Err(reason) => Self::fail(rep, "paint", reason),
        }
    }
}

#[cfg(test)]
#[path = "win60_backup_tests.rs"]
mod tests;
