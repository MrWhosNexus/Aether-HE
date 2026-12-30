//! Aula WIN60 HE driver: port of `drivers/win60.py` behind [`Driver`]
//! (also drives the WIN 68 HE and KP-TE153, which speak the same protocol).
//! Includes the actuation read-back fix (late replies count; a silent board
//! reads as "no reply", never as an empty success).
//!
//! Link discipline: every operation takes the link for its whole
//! request/reply exchange (Python's `transaction()`), so a read-back can never
//! lose its replies to another consumer. The live/calibration readers poll
//! through [`Driver::poll_travel`] / [`Driver::poll_calibration`], which give
//! way to any operation waiting for the link, so writes are never starved.

use crate::driver::{failed, CalibFrame, DResult, Driver, DriverError, KeymapCtx, MacroSlot,
                    Paint, SocdPair, TriggerDetail};
use crate::fn_patch::{self, FnPatchError, FnPatchRecord, TypingKeys};
use crate::keymap::KeyMap;
use crate::link::Link;
use aether_protocol as proto;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Firmware slider scales (registry `lighting.brightnessMin..Max` etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightRange {
    pub brightness: (i64, i64),
    pub speed: (i64, i64),
}

impl Default for LightRange {
    fn default() -> Self {
        Self { brightness: (0, 4), speed: (0, 4) }
    }
}

/// One key's stored trigger config, in board units (0.01 mm).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TriggerCfg {
    pub mode: u8,
    pub travel: u16,
    pub interval1: u16,
    pub interval2: u16,
}

/// Consecutive unanswered queries after which the mode-0 read-back gives up.
pub const TRIGGER_READ_MAX_MISSES: usize = 3;
/// SOCD model numbers this board accepts (wire byte = number - 1).
pub const SOCD_MODEL_NUMBERS: std::ops::RangeInclusive<i64> = 1..=(proto::PRCS_MODEL_MAX + 1);

const PAGE_PAUSE: Duration = Duration::from_millis(5);

#[path = "win60_backup.rs"]
mod backup_impl;
pub use backup_impl::{NOT_READABLE as BACKUP_NOT_READABLE, RESTORE_PAUSE, TRIGGER_CAPTURE_SWEEPS};

fn mm(raw: u16) -> f64 {
    // == Python round(raw * 0.01, 2) for every integer raw.
    raw as f64 / 100.0
}

/// The link plus "the board answered" bookkeeping for `status`.
struct Tracked {
    inner: Box<dyn Link>,
    last_rx: Option<Instant>,
}

impl Tracked {
    fn write(&mut self, r: &[u8]) -> io::Result<()> {
        self.inner.write(r)
    }
    fn read(&mut self, timeout_ms: i32) -> io::Result<Option<Vec<u8>>> {
        let r = self.inner.read(timeout_ms)?;
        if r.is_some() {
            self.last_rx = Some(Instant::now());
        }
        Ok(r)
    }
    fn drain(&mut self) {
        for _ in 0..512 {
            match self.read(0) {
                Ok(Some(_)) => continue,
                _ => break,
            }
        }
    }
}

pub struct Win60 {
    name: String,
    link: Mutex<Tracked>,
    /// Operations waiting for the link (readers give way while > 0).
    waiting: AtomicUsize,
    pub range: LightRange,
    last_frame: Mutex<Option<Vec<proto::Report>>>,
    /// Per-key wait for the readTriggerData reply before asking the next key.
    pub trigger_read_timeout: Duration,
    /// How long the sweep keeps listening for outstanding replies once the
    /// board goes quiet. A late reply is kept, not dropped.
    pub trigger_read_grace: Duration,
    /// Wait for a paged table read (switch, dead band, keymap, macro).
    pub table_read_timeout: Duration,
    /// Pause between two tables of a restore to the original state.
    pub restore_pause: Duration,
}

impl Win60 {
    pub fn new(link: Box<dyn Link>, range: LightRange) -> Self {
        Self::named("Aula WIN60 HE", link, range)
    }

    pub fn named(name: &str, link: Box<dyn Link>, range: LightRange) -> Self {
        Self {
            name: name.to_string(),
            link: Mutex::new(Tracked { inner: link, last_rx: None }),
            waiting: AtomicUsize::new(0),
            range,
            last_frame: Mutex::new(None),
            trigger_read_timeout: Duration::from_millis(40),
            trigger_read_grace: Duration::from_millis(300),
            table_read_timeout: Duration::from_millis(1500),
            restore_pause: RESTORE_PAUSE,
        }
    }

    /// Take the link for one operation (readers step aside meanwhile).
    fn link(&self) -> MutexGuard<'_, Tracked> {
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let g = self.link.lock().unwrap_or_else(|e| e.into_inner());
        self.waiting.fetch_sub(1, Ordering::SeqCst);
        g
    }

    /// The link for a reader pass, unless an operation wants it.
    fn reader_link(&self) -> Option<MutexGuard<'_, Tracked>> {
        if self.waiting.load(Ordering::SeqCst) > 0 {
            return None;
        }
        match self.link.try_lock() {
            Ok(g) => Some(g),
            Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }

    fn write(&self, r: &[u8]) -> io::Result<()> {
        self.link().write(r)
    }

    fn write_paged(link: &mut Tracked, pkts: &[proto::Report]) -> io::Result<()> {
        for p in pkts {
            link.write(p)?;
            std::thread::sleep(PAGE_PAUSE);
        }
        Ok(())
    }

    fn clamp_light(&self, brightness: i64, speed: i64) -> (i64, i64) {
        let (bl, bh) = self.range.brightness;
        let (sl, sh) = self.range.speed;
        (brightness.clamp(bl, bh), speed.clamp(sl, sh))
    }

    // ---- read-back ----

    /// `{device index: stored trigger config}` for the keys that answered.
    pub fn read_trigger_config(
        &self,
        indices: &[usize],
        stop_after_misses: Option<usize>,
    ) -> BTreeMap<usize, TriggerCfg> {
        let mut link = self.link();
        self.sweep(&mut link, indices, stop_after_misses)
    }

    /// The readTriggerData sweep (cmd 33 sub 5). Replies are booked under the
    /// key they echo, and only for keys this sweep asked for, so a reply never
    /// lands on the wrong key and one that arrives after the per-key wait still
    /// counts. `stop_after_misses` ends the sweep after that many consecutive
    /// silent waits, once the grace period has also passed in silence.
    fn sweep(
        &self,
        link: &mut Tracked,
        indices: &[usize],
        stop_after_misses: Option<usize>,
    ) -> BTreeMap<usize, TriggerCfg> {
        let mut out = BTreeMap::new();
        let mut asked = BTreeSet::new();
        let grace = self.trigger_read_grace;
        let res: io::Result<()> = (|| {
            let mut misses = 0usize;
            for &idx in indices {
                if link.write(&proto::build_read_trigger_config(idx as i64)).is_err() {
                    break;
                }
                asked.insert(idx);
                let got = listen(link, &asked, &mut out, self.trigger_read_timeout, Some(idx))?;
                misses = if got { 0 } else { misses + 1 };
                if let Some(limit) = stop_after_misses {
                    if misses >= limit {
                        if !collect_stragglers(link, &asked, &mut out, grace)? {
                            return Ok(());
                        }
                        misses = 0;
                    }
                }
            }
            collect_stragglers(link, &asked, &mut out, grace)?;
            Ok(())
        })();
        let _ = res; // a dropped link mid-sweep returns what arrived so far
        out
    }

    fn set_fixed_preserving_intervals(&self, idxs: &[usize], travel_mm: f64) -> DResult<()> {
        let travel_raw = proto::mm_to_raw(travel_mm) as i64;
        let default = (proto::TRIGGER_DEFAULT_INTERVAL_RAW, proto::TRIGGER_DEFAULT_INTERVAL_RAW);
        let mut link = self.link(); // atomic across read -> write
        let stored = self.sweep(&mut link, idxs, Some(TRIGGER_READ_MAX_MISSES));
        // (i1, i2) -> keys, in first-seen order like the Python dict.
        let mut groups: Vec<((u16, u16), Vec<i64>)> = Vec::new();
        for &i in idxs {
            let pair = stored.get(&i).map(|c| (c.interval1, c.interval2)).unwrap_or(default);
            match groups.iter_mut().find(|(p, _)| *p == pair) {
                Some((_, keys)) => keys.push(i as i64),
                None => groups.push((pair, vec![i as i64])),
            }
        }
        let n = groups.len();
        for ((i1, i2), keys) in groups {
            let pkt = proto::build_trigger_raw(0, &keys, travel_raw, i1 as i64, i2 as i64)?;
            link.write(&pkt)?;
            if n > 1 {
                std::thread::sleep(PAGE_PAUSE);
            }
        }
        Ok(())
    }

    /// Send `request` (after draining stale input) and feed candidate reply
    /// BODIES to `sink` until it says done or `timeout` passes. Bodies are
    /// tried report-id-prefixed and bare, like the Python offset scan.
    fn exchange(
        link: &mut Tracked,
        request: &[u8],
        timeout: Duration,
        mut sink: impl FnMut(&[u8]) -> bool,
    ) -> io::Result<bool> {
        link.drain();
        link.write(request)?;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let Some(r) = link.read(5)? else { continue };
            for off in [1usize, 0] {
                if r.len() > off && sink(&r[off..]) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Reassemble a paged read reply (`stride`-byte pages) into `total`
    /// bytes; None unless every page arrived COMPLETE (a page shorter than its slot is refused).
    fn read_paged(
        link: &mut Tracked,
        request: &[u8],
        parse: impl Fn(&[u8]) -> Option<proto::TableChunk>,
        total: usize,
        stride: usize,
        timeout: Duration,
    ) -> io::Result<Option<Vec<u8>>> {
        let mut table = vec![0u8; total];
        let mut seen = BTreeSet::new();
        let n_pages = total.div_ceil(stride);
        let done = Self::exchange(link, request, timeout, |body| {
            let Some(ch) = parse(body) else { return false };
            let start = ch.page * stride;
            let room = total.saturating_sub(start).min(stride);
            if ch.data.len() < room {
                // A short page would leave zeros in the table a caller then writes back: it
                // never counts as received (the read ends as "not every page arrived").
                return false;
            }
            let data = &ch.data[..room];
            if !data.is_empty() {
                table[start..start + data.len()].copy_from_slice(data);
                seen.insert(ch.page);
            }
            seen.len() >= n_pages
        })?;
        Ok(done.then_some(table))
    }

    fn read_keymap_locked(&self, link: &mut Tracked, fn_layer: bool) -> io::Result<Option<Vec<u8>>> {
        Self::read_paged(
            link,
            &proto::build_read_keymap_init(fn_layer),
            |b| proto::parse_keymap_chunk(b, fn_layer),
            proto::KEYMAP_TABLE_BYTES,
            56,
            self.table_read_timeout,
        )
    }

    fn read_macro_locked(&self, link: &mut Tracked, slot: usize) -> DResult<Option<MacroSlot>> {
        let s = slot as i64;
        let raw = Self::read_paged(
            link,
            &proto::build_read_macro(s)?,
            |b| proto::parse_macro_chunk(b, s),
            proto::MACRO_SLOT_BYTES,
            58,
            self.table_read_timeout,
        )?;
        match raw {
            Some(t) => Ok(proto::parse_macro_table(&t)),
            None => failed(format!("macro read failed (cmd 25, slot {slot})")),
        }
    }

    fn write_macro_locked(link: &mut Tracked, slot: usize, events: &[proto::MacroEvent],
                          play_mode: i64, repeat: i64) -> DResult<()> {
        let pkts = proto::build_macro_packets(slot as i64, events, repeat, play_mode)?;
        Self::write_paged(link, &pkts)?;
        Ok(())
    }

    /// Read the base layer, compose it with the defaults, apply `patch`, write
    /// it back and replay the Fn layer. Aborts before any write when either
    /// layer cannot be had (the base alone leaves the board stuck in Fn mode).
    fn rmw_base_layer(
        &self,
        link: &mut Tracked,
        ctx: &KeymapCtx,
        patch: impl FnOnce(&mut Vec<u8>),
    ) -> DResult<Vec<u8>> {
        let Some(base) = self.read_keymap_locked(link, false)? else {
            return failed("keymap read failed; aborting write (refusing to rewrite the base \
                           layer from assumed defaults)");
        };
        let fn_layer = match self.read_keymap_locked(link, true)? {
            Some(t) => t,
            None => match &ctx.fn_layer_raw {
                Some(t) => t.clone(),
                None => {
                    return failed("Fn-layer read failed and no connect-time snapshot exists; \
                                   aborting before any write (the base layer alone would \
                                   leave the board stuck in Fn mode)")
                }
            },
        };
        let mut table =
            proto::compose_base_keymap(&base, &ctx.default_hids, &ctx.layer_indices, &ctx.overrides);
        patch(&mut table);
        Self::write_paged(link, &proto::build_base_keymap_raw(&table))?;
        Self::write_paged(link, &proto::build_fn_keymap_table(&fn_layer))?;
        Ok(table)
    }

    fn check_macro_slot(slot: usize) -> DResult<()> {
        if (slot as i64) < proto::MACRO_SLOTS {
            Ok(())
        } else {
            failed(format!("macro slot must be 0..{}, got {slot}", proto::MACRO_SLOTS - 1))
        }
    }

    fn check_key(key_index: usize) -> DResult<()> {
        if key_index < 132 {
            Ok(())
        } else {
            failed(format!("key index must be 0..131, got {key_index}"))
        }
    }

    /// cmd-1 heartbeat reply (capability bits). `Ok(None)` on no reply.
    pub fn read_init_info(&self, timeout: Duration) -> io::Result<Option<proto::InitInfo>> {
        let mut got = None;
        Self::exchange(&mut self.link(), &proto::build_heartbeat(), timeout, |b| {
            got = proto::parse_init_info(b);
            got.is_some()
        })?;
        Ok(got)
    }

    // ---- typing keys (Fn layer) ----

    /// The keys whose Fn function the firmware owns (cmd 14). `Ok(None)` on no reply.
    fn read_firmware_fn_keys_locked(&self, link: &mut Tracked) -> io::Result<Option<BTreeSet<usize>>> {
        let mut got = None;
        Self::exchange(link, &proto::build_read_fn_key_state(), self.table_read_timeout, |b| {
            got = proto::parse_fn_key_state(b);
            got.is_some()
        })?;
        Ok(got)
    }

    /// Both layers, whole, or the reason there is nothing to write from.
    fn read_both_layers_locked(&self, link: &mut Tracked) -> Result<(Vec<u8>, Vec<u8>), FnPatchError> {
        let read = |link: &mut Tracked, fn_layer: bool, name: &str| match self.read_keymap_locked(link, fn_layer) {
            Ok(Some(t)) => Ok(t),
            Ok(None) => Err(FnPatchError::Unreadable(format!("the {name} layer (cmd 24)"))),
            Err(e) => Err(FnPatchError::Unreadable(format!("the {name} layer (cmd 24): {e}"))),
        };
        let base = read(link, false, "base")?;
        let fn_layer = read(link, true, "Fn")?;
        Ok((base, fn_layer))
    }

    /// The vendor's Apply: the base layer (composed over its read-back exactly as every Aether remap writes it),
    /// then the Fn layer; then the Fn layer is read back and must match what was written.
    fn write_layers_verified(
        &self,
        link: &mut Tracked,
        base: &[u8],
        ctx: &KeymapCtx,
        fn_layer: &[u8],
    ) -> Result<(), FnPatchError> {
        let table = proto::compose_base_keymap(base, &ctx.default_hids, &ctx.layer_indices, &ctx.overrides);
        Self::write_paged(link, &proto::build_base_keymap_raw(&table)).map_err(|e| FnPatchError::Write(e.into()))?;
        // The base layer alone leaves the board stuck in Fn mode, so the Fn layer gets a second try.
        let pkts = proto::build_fn_keymap_table(fn_layer);
        Self::write_paged(link, &pkts)
            .or_else(|_| Self::write_paged(link, &pkts))
            .map_err(|e| FnPatchError::Write(e.into()))?;
        match self.read_keymap_locked(link, true) {
            Ok(Some(back)) if back == fn_layer => Ok(()),
            Ok(Some(back)) => {
                let first = (0..back.len() / 4).find(|i| back[i * 4..i * 4 + 4] != fn_layer[i * 4..i * 4 + 4]);
                Err(FnPatchError::Unverified(format!("key {first:?} differs")))
            }
            Ok(None) => Err(FnPatchError::Unverified("no whole read-back".into())),
            Err(e) => Err(FnPatchError::Unverified(format!("read-back failed: {e}"))),
        }
    }

    /// Put the typing keys on the Fn layer. Under one hold of the link: read the firmware's own Fn keys, both
    /// layers, check, hand the record to `persist`, and only then write (base, then Fn) and read the Fn layer back.
    /// Every refusal comes before the first write. Returns the record and the Fn layer now on the board (the
    /// app's connect-time Fn snapshot must become this table).
    fn patch_typing_keys(
        &self,
        keys: &TypingKeys,
        previous: Option<&FnPatchRecord>,
        ctx: &KeymapCtx,
        persist: &mut dyn FnMut(&FnPatchRecord) -> Result<(), String>,
    ) -> Result<(FnPatchRecord, Vec<u8>), FnPatchError> {
        let known = |i: usize| ctx.default_hids.contains_key(&(i as i64));
        fn_patch::check_keys(keys, &known)?;
        let mut link = self.link();
        let owned = match self.read_firmware_fn_keys_locked(&mut link) {
            Ok(Some(owned)) => owned,
            Ok(None) => return Err(FnPatchError::Unreadable("the firmware's own Fn keys (cmd 14)".into())),
            Err(e) => return Err(FnPatchError::Unreadable(format!("the firmware's own Fn keys (cmd 14): {e}"))),
        };
        let (base, fn_layer) = self.read_both_layers_locked(&mut link)?;
        let record = fn_patch::plan(keys, &known, &owned, &fn_layer, previous)?;
        persist(&record).map_err(FnPatchError::NotPersisted)?;
        let patched = fn_patch::patched_layer(&fn_layer, &record, |e| e.patched);
        if patched == fn_layer {
            return Ok((record, fn_layer)); // already in place
        }
        self.write_layers_verified(&mut link, &base, ctx, &patched)?;
        Ok((record, patched))
    }

    /// Undo [`Self::patch_typing_keys`] from its record: each entry that still holds the patch gets its
    /// original back; one that holds neither refuses the whole restore before any write. Returns the Fn layer now
    /// on the board. Nothing is written when every entry already holds its original.
    fn unpatch_typing_keys(&self, record: &FnPatchRecord, ctx: &KeymapCtx)
        -> Result<Vec<u8>, FnPatchError> {
        record.check()?;
        let mut link = self.link();
        let (base, fn_layer) = self.read_both_layers_locked(&mut link)?;
        for e in &record.entries {
            let entry = proto::keymap_entry(&fn_layer, e.index)
                .ok_or_else(|| FnPatchError::Unreadable("the Fn layer (short table)".into()))?;
            if entry != e.original && entry != e.patched {
                return Err(FnPatchError::Changed { index: e.index, entry });
            }
        }
        let restored = fn_patch::patched_layer(&fn_layer, record, |e| e.original);
        if restored == fn_layer {
            return Ok(fn_layer);
        }
        self.write_layers_verified(&mut link, &base, ctx, &restored)?;
        Ok(restored)
    }

    /// Switch ids the firmware offers (WIN 60 HE: [1, 2, 3, 5]).
    pub fn read_switch_list(&self) -> DResult<Vec<u8>> {
        let mut ids = None;
        let ok = Self::exchange(&mut self.link(), &proto::build_read_switch_list(),
                                Duration::from_secs(1), |b| {
            ids = proto::parse_switch_list(b);
            ids.is_some()
        })?;
        match (ok, ids) {
            (true, Some(ids)) => Ok(ids),
            _ => failed("switch-list read failed (cmd 37 sub 0)"),
        }
    }
}

impl Driver for Win60 {
    fn name(&self) -> &str {
        &self.name
    }

    fn supports(&self, feature: &str) -> bool {
        matches!(
            feature,
            "lighting" | "per_key_rgb" | "host_stream" | "host_effects" | "actuation" | "actuation_readback"
                | "deadband" | "switch" | "poll_rate" | "remap" | "socd" | "calibration"
                | "travel_stream" | "gamepad_mode" | "raw" | "macros" | "device_info"
                | "paint_readback" | "typing_keys" | "original_backup"
        )
    }

    /// The device-info heartbeat handshake sent right after opening.
    fn connect(&self) -> DResult<()> {
        let _ = self.write(&proto::build_heartbeat());
        Ok(())
    }

    fn rx_age(&self) -> Option<Duration> {
        let g = self.link.lock().unwrap_or_else(|e| e.into_inner());
        Some(g.last_rx.map_or(Duration::MAX, |t| t.elapsed()))
    }

    /// Two heartbeat attempts; a stale handle takes the write and never answers.
    fn probe_link(&self, timeout: Duration) -> Option<bool> {
        for _ in 0..2 {
            match self.read_init_info(timeout) {
                Ok(Some(_)) => return Some(true),
                Ok(None) => continue,
                Err(_) => return Some(false),
            }
        }
        Some(false)
    }

    fn ping_link(&self) -> Option<bool> {
        Some(self.write(&proto::build_heartbeat()).is_ok())
    }

    /// Firmware string + build date (cmd 13).
    fn device_info(&self) -> DResult<Option<(Option<String>, Option<String>)>> {
        let mut found: BTreeMap<u8, String> = BTreeMap::new();
        let mut link = self.link();
        for _ in 0..2 {
            let done = Self::exchange(&mut link, &proto::build_device_info_query(),
                                      Duration::from_secs(1), |b| {
                if let Some(d) = proto::parse_device_info(b) {
                    found.insert(d.index, d.text);
                }
                found.contains_key(&0) && found.contains_key(&1)
            })?;
            if done {
                break;
            }
        }
        if found.is_empty() {
            return Ok(None);
        }
        Ok(Some((found.remove(&0), found.remove(&1))))
    }

    fn read_paint(&self) -> DResult<Paint> {
        self.read_paint_locked(&mut self.link())
    }

    fn write_paint(&self, paint: &Paint) -> DResult<()> {
        if paint.active > 1
            || paint.slot0.len() != proto::CUSTOM_LIGHT_TABLE_BYTES
            || paint.slot1.len() != proto::CUSTOM_LIGHT_TABLE_BYTES
        {
            return failed("invalid paint snapshot");
        }
        let mut last = self.last_frame.lock().unwrap();
        *last = None;
        let mut link = self.link();
        // The last written slot becomes active. Host streaming only overwrites slot 0.
        for (slot, table) in [&paint.slot0, &paint.slot1]
            .into_iter()
            .enumerate()
            .take(usize::from(paint.active) + 1)
        {
            let colors = proto::custom_light_colors(table)
                .into_iter()
                .map(|(index, rgb)| (index, rgb.map(i64::from)))
                .collect();
            Self::write_paged(&mut link, &proto::build_custom_light(&colors, slot as i64))?;
        }
        Ok(())
    }

    /// Firmware lighting (cmd 7). Brightness/speed are clamped to the board range.
    fn set_lighting(&self, light: &proto::Light) -> DResult<()> {
        let (b, s) = self.clamp_light(light.brightness, light.speed);
        self.write(&proto::build_light(&proto::Light { brightness: b, speed: s, side: false, ..*light }))?;
        Ok(())
    }

    /// Custom mode 10 + the stored cmd-9 table, absolute (keys not given go dark).
    fn set_per_key_rgb(&self, colors: &BTreeMap<i64, [i64; 3]>, brightness: i64, speed: i64)
        -> DResult<()> {
        let (b, s) = self.clamp_light(brightness, speed);
        // Lock order is last_frame -> link (as in stream_frame): taking them
        // the other way round here deadlocked against the engine thread.
        let mut last = self.last_frame.lock().unwrap();
        *last = None;
        let mut link = self.link();
        link.write(&proto::build_light(&proto::Light {
            mode: proto::light_mode::CUSTOM as i64,
            brightness: b,
            speed: s,
            fg: [255, 255, 255],
            ..Default::default()
        }))?;
        Self::write_paged(&mut link, &proto::build_custom_light(colors, 0))?;
        drop(link);
        drop(last);
        Ok(())
    }

    /// Custom mode at full brightness, for the host effect engine.
    fn begin_host_stream(&self) -> DResult<()> {
        let (b, s) = (self.range.brightness.1, self.range.speed.1);
        *self.last_frame.lock().unwrap() = None;
        self.write(&proto::build_light(&proto::Light {
            mode: proto::light_mode::CUSTOM as i64,
            brightness: b,
            speed: s,
            fg: [255, 255, 255],
            ..Default::default()
        }))?;
        Ok(())
    }

    /// One per-key frame; only changed 54-byte pages are re-sent unless `force`.
    fn stream_frame(&self, colors: &BTreeMap<i64, [i64; 3]>, force: bool) -> DResult<()> {
        let pkts = proto::build_custom_light(colors, 0);
        let mut last = self.last_frame.lock().unwrap();
        let prev = if force { None } else { last.take() };
        let res = (|| {
            let mut link = self.link();
            for (i, p) in pkts.iter().enumerate() {
                if prev.as_ref().and_then(|l| l.get(i)) != Some(p) {
                    link.write(p)?;
                }
            }
            Ok::<(), io::Error>(())
        })();
        *last = if res.is_ok() { Some(pkts) } else { None };
        Ok(res?)
    }

    fn end_host_stream(&self) -> DResult<()> {
        *self.last_frame.lock().unwrap() = None;
        Ok(())
    }

    /// Trigger write (cmd 33). Mode 0 without explicit intervals PRESERVES each
    /// key's stored RT pair (read-modify-write, as the vendor does); keys whose
    /// pair cannot be read back get the factory pair 1/1.
    fn set_actuation(&self, indices: &[usize], mode: u8, travel_mm: f64,
                     rt_press_mm: Option<f64>, rt_release_mm: Option<f64>) -> DResult<()> {
        if mode == proto::TRIGGER_MODE_FIXED && (rt_press_mm.is_none() || rt_release_mm.is_none()) {
            return self.set_fixed_preserving_intervals(indices, travel_mm);
        }
        let idxs: Vec<i64> = indices.iter().map(|&i| i as i64).collect();
        let pkt = proto::build_trigger(mode as i64, &idxs, travel_mm,
                                       rt_press_mm.unwrap_or(0.0), rt_release_mm.unwrap_or(0.0))?;
        self.write(&pkt)?;
        Ok(())
    }

    /// `{device index: detail in mm}` for every key of `keymap` that answered.
    fn read_trigger_detail(&self, keymap: &KeyMap) -> DResult<BTreeMap<usize, TriggerDetail>> {
        Ok(self
            .read_trigger_config(&keymap.indices(), None)
            .into_iter()
            .map(|(i, c)| {
                (i, TriggerDetail {
                    mode: c.mode,
                    travel_mm: mm(c.travel),
                    rt_press_mm: mm(c.interval1),
                    rt_release_mm: mm(c.interval2),
                })
            })
            .collect())
    }

    /// Per-key dead band, READ-MODIFY-WRITE; a failed read aborts the write.
    fn set_deadband(&self, raw_by_index: &BTreeMap<usize, (i64, i64)>, _top_mm: f64,
                    _bottom_mm: f64) -> DResult<()> {
        let patch: BTreeMap<i64, (i64, i64)> =
            raw_by_index.iter().map(|(&i, &p)| (i as i64, p)).collect();
        let mut link = self.link();
        let base = Self::read_paged(&mut link, &proto::build_read_deadband(),
                                    proto::parse_deadband_chunk, proto::DEADBAND_TABLE_BYTES,
                                    58, self.table_read_timeout)?;
        let Some(base) = base else {
            return failed("dead-band read failed; aborting write (refusing to overwrite the \
                           other keys' dead bands with assumed defaults)");
        };
        let pkts = proto::build_deadband_table(&patch, 4, 5, 132, Some(&base))?;
        Self::write_paged(&mut link, &pkts)?;
        Ok(())
    }

    /// Per-key switch profile, READ-MODIFY-WRITE; a failed read aborts.
    fn set_switch(&self, switch_by_index: &BTreeMap<usize, i64>) -> DResult<()> {
        let patch: BTreeMap<i64, i64> = switch_by_index.iter().map(|(&i, &s)| (i as i64, s)).collect();
        let mut link = self.link();
        let base = Self::read_paged(&mut link, &proto::build_read_switch_table(),
                                    proto::parse_switch_chunk, proto::SWITCH_TABLE_BYTES, 58,
                                    self.table_read_timeout)?;
        let Some(base) = base else {
            return failed("switch-table read failed; aborting write (refusing to overwrite the \
                           other keys' switch profiles with a default)");
        };
        let pkts = proto::build_switch_table(&patch, 1, 132, Some(&base))?;
        Self::write_paged(&mut link, &pkts)?;
        Ok(())
    }

    /// The write RESTARTS the keyboard (the bridge follows it through).
    fn set_poll_rate(&self, code: i64) -> DResult<()> {
        self.write(&proto::build_poll_rate(code))?;
        Ok(())
    }

    fn read_keymap_layer(&self, fn_layer: bool) -> DResult<Option<Vec<u8>>> {
        Ok(self.read_keymap_locked(&mut self.link(), fn_layer)?)
    }

    /// Base-layer remap over the board's current table, then the Fn layer.
    fn write_keymap(&self, ctx: &KeymapCtx, restore_indices: &[i64]) -> DResult<()> {
        let restore: Vec<i64> = restore_indices
            .iter()
            .copied()
            .filter(|i| ctx.default_hids.contains_key(i) && !ctx.overrides.contains_key(i))
            .collect();
        let mut link = self.link();
        let fn_ok = ctx.fn_layer_raw.is_some() || self.read_keymap_locked(&mut link, true)?.is_some();
        if !fn_ok {
            return failed("Fn-layer read failed and no connect-time snapshot exists; aborting \
                           remap before any write (the base layer alone would leave the board \
                           stuck in Fn mode)");
        }
        self.rmw_base_layer(&mut link, ctx, |t| {
            for idx in restore {
                let off = idx as usize * 4;
                if off + 4 <= t.len() {
                    let code1 = ctx.layer_indices.contains(&idx) as u8;
                    t[off..off + 4].copy_from_slice(&[code1, (ctx.default_hids[&idx] & 0xFF) as u8, 0, 0]);
                }
            }
        })?;
        Ok(())
    }

    /// PRCS (cmd 36): model NUMBER 1..4 -> wire byte number - 1; a bad list
    /// is refused before any frame is written.
    fn set_socd(&self, pairs: &[SocdPair]) -> DResult<()> {
        let mut wire = Vec::with_capacity(pairs.len());
        for p in pairs {
            if !SOCD_MODEL_NUMBERS.contains(&p.model) {
                return failed(format!(
                    "SOCD model {} out of range 1..4 (Model 1..4; the Win60 wire byte is the \
                     model number minus one)", p.model));
            }
            wire.push(proto::PrcsPair { model: p.model - 1, key1_hid: p.key1_hid, key2_hid: p.key2_hid });
        }
        let pkts = proto::build_prcs(&wire)?;
        let mut link = self.link();
        link.write(&proto::build_prcs_power(true))?;
        for p in &pkts {
            link.write(p)?;
        }
        Ok(())
    }

    fn set_calibration(&self, start: bool, any_key: bool) -> DResult<()> {
        self.write(&proto::build_calibration(start, any_key))?;
        Ok(())
    }

    fn open_trigger_test(&self, indices: &[usize]) -> DResult<()> {
        let idxs: Vec<i64> = indices.iter().map(|&i| i as i64).collect();
        self.write(&proto::build_open_trigger_test(&idxs)?)?;
        Ok(())
    }

    fn close_trigger_test(&self) -> DResult<()> {
        self.write(&proto::build_close_trigger_test())?;
        Ok(())
    }

    /// Drain up to 256 reports; travel frames ([`proto::is_travel_frame`])
    /// have the report id at r[0], index `r[7]*22 + r[8]`, depth `(r[9]|r[10]<<8)/100`.
    fn poll_travel(&self, out: &mut Vec<(usize, f64)>) -> DResult<bool> {
        let Some(mut link) = self.reader_link() else { return Ok(false) };
        let mut heard = false;
        for _ in 0..256 {
            let Some(r) = link.read(0)? else { break };
            heard = true;
            if r.len() < 11 {
                break;
            }
            if proto::is_travel_frame(&r) {
                let idx = r[7] as usize * proto::ROW_STRIDE + r[8] as usize;
                let depth = (r[9] as u16 | (r[10] as u16) << 8) as f64 / 100.0;
                out.push((idx, depth));
            }
        }
        Ok(heard)
    }

    fn poll_raw(&self, out: &mut Vec<Vec<u8>>) -> DResult<bool> {
        let Some(mut link) = self.reader_link() else { return Ok(false) };
        let mut heard = false;
        for _ in 0..256 {
            let Some(r) = link.read(0)? else { break };
            heard = true;
            out.push(r);
        }
        Ok(heard)
    }

    /// Calibration frames: `r[1]==33, r[6] in {8,15}`; `r[7]` 1 = progress
    /// (bitmask r[8..30], bit b of byte c = index b*22+c), 0 = done, 2/4 = failed.
    fn poll_calibration(&self, out: &mut Vec<CalibFrame>) -> DResult<bool> {
        let r = {
            let Some(mut link) = self.reader_link() else {
                std::thread::sleep(Duration::from_millis(2));
                return Ok(false);
            };
            link.read(0)?
        };
        let Some(r) = r else {
            std::thread::sleep(Duration::from_millis(5));
            return Ok(false);
        };
        if r.len() >= 30 && r[1] == 33 && (r[6] == 8 || r[6] == 15) {
            match r[7] {
                1 => {
                    let mut idxs = Vec::new();
                    for (col, byte) in r[8..30].iter().enumerate() {
                        for bit in 0..6 {
                            if (byte >> bit) & 1 == 1 {
                                idxs.push(bit * proto::ROW_STRIDE + col);
                            }
                        }
                    }
                    out.push(CalibFrame::Progress(idxs));
                }
                0 => out.push(CalibFrame::Done),
                2 | 4 => out.push(CalibFrame::Failed(r[7])),
                _ => {}
            }
        }
        Ok(true)
    }

    fn set_gamepad_mode(&self, on: bool) -> DResult<()> {
        self.write(&proto::build_gamepad_mode(on as i64))?;
        Ok(())
    }

    /// Developer raw report: shape-checked, and the never-send frames refused.
    fn send_raw(&self, report: &[u8]) -> DResult<()> {
        if report.len() != proto::REPORT_LEN {
            return failed(format!("raw report must be {} bytes (report id + {})",
                                  proto::REPORT_LEN, proto::BODY));
        }
        if report[0] != proto::REPORT_ID {
            return failed(format!("output reports use report id {}, got {}", proto::REPORT_ID,
                                  report[0]));
        }
        if let Some(why) = proto::dangerous_command_reason(&report[1..]) {
            return failed(format!("refusing to send raw frame: {why}"));
        }
        self.write(report)?;
        Ok(())
    }

    fn macro_slots(&self) -> usize {
        proto::MACRO_SLOTS as usize
    }

    /// Every non-empty slot; all-or-nothing (a silent slot raises).
    fn list_macros(&self) -> DResult<BTreeMap<usize, MacroSlot>> {
        let mut link = self.link();
        let mut out = BTreeMap::new();
        for slot in 0..proto::MACRO_SLOTS as usize {
            if let Some(m) = self.read_macro_locked(&mut link, slot)? {
                out.insert(slot, m);
            }
        }
        Ok(out)
    }

    fn read_macro(&self, slot: usize) -> DResult<Option<MacroSlot>> {
        Self::check_macro_slot(slot)?;
        self.read_macro_locked(&mut self.link(), slot)
    }

    /// Empty `events` writes the all-zero image (deletes the slot).
    fn write_macro(&self, slot: usize, events: &[proto::MacroEvent], play_mode: i64,
                   repeat_count: i64) -> DResult<()> {
        Self::check_macro_slot(slot)?;
        Self::write_macro_locked(&mut self.link(), slot, events, play_mode, repeat_count)
    }

    fn read_macro_bindings(&self) -> DResult<BTreeMap<usize, u8>> {
        match self.read_keymap_locked(&mut self.link(), false)? {
            Some(t) => Ok(proto::parse_macro_bindings(&t)),
            None => failed("keymap read failed (cmd 24, layer base)"),
        }
    }

    /// Point a key at a macro slot `[0x10, default hid, slot, 0]`; play mode
    /// and repeat count live in the slot header, so they rewrite the slot.
    fn bind_macro(&self, key_index: usize, slot: usize, play_mode: Option<i64>,
                  repeat_count: Option<i64>, ctx: &KeymapCtx) -> DResult<()> {
        Self::check_macro_slot(slot)?;
        Self::check_key(key_index)?;
        let mut link = self.link();
        if play_mode.is_some() || repeat_count.is_some() {
            let Some(cur) = self.read_macro_locked(&mut link, slot)? else {
                return failed(format!(
                    "macro slot {slot} is empty; save the macro before binding it with a play mode"));
            };
            Self::write_macro_locked(
                &mut link, slot, &cur.events,
                play_mode.unwrap_or(cur.play_mode as i64),
                repeat_count.unwrap_or(cur.repeat_count as i64),
            )?;
        }
        let default = ctx.default_hids.get(&(key_index as i64)).copied();
        self.rmw_base_layer(&mut link, ctx, |t| {
            let off = key_index * 4;
            let hid = default.unwrap_or_else(|| {
                if t[off] == 0 || t[off] == proto::KEYMAP_TYPE_MACRO { t[off + 1] as i64 } else { 0 }
            });
            t[off..off + 4].copy_from_slice(&proto::macro_keymap_entry(slot as i64, hid));
        })?;
        Ok(())
    }

    /// Restore a key to its plain default entry `[code1, default hid, 0, 0]`.
    fn unbind_key(&self, key_index: usize, ctx: &KeymapCtx) -> DResult<()> {
        Self::check_key(key_index)?;
        let mut link = self.link();
        let default = ctx.default_hids.get(&(key_index as i64)).copied();
        let code1 = ctx.layer_indices.contains(&(key_index as i64)) as u8;
        self.rmw_base_layer(&mut link, ctx, |t| {
            let off = key_index * 4;
            let hid = default.unwrap_or(t[off + 1] as i64);
            t[off..off + 4].copy_from_slice(&[code1, (hid & 0xFF) as u8, 0, 0]);
        })?;
        Ok(())
    }

    fn apply_typing_keys(
        &self,
        keys: &TypingKeys,
        previous: Option<&FnPatchRecord>,
        ctx: &KeymapCtx,
        persist: &mut dyn FnMut(&FnPatchRecord) -> Result<(), String>,
    ) -> Result<(FnPatchRecord, Vec<u8>), FnPatchError> {
        self.patch_typing_keys(keys, previous, ctx, persist)
    }

    fn restore_typing_keys(&self, record: &FnPatchRecord, ctx: &KeymapCtx) -> Result<Vec<u8>, FnPatchError> {
        self.unpatch_typing_keys(record, ctx)
    }

    fn capture_state(&self, km: &KeyMap) -> Result<crate::backup::DeviceState, crate::backup::CaptureError> {
        self.capture_state_impl(km)
    }

    fn restore_state(
        &self,
        km: &KeyMap,
        ctx: &KeymapCtx,
        target: &crate::backup::DeviceState,
        persist_safety: &mut dyn FnMut(&crate::backup::DeviceState) -> Result<(), String>,
    ) -> Result<crate::backup::RestoreReport, crate::backup::RestoreError> {
        self.restore_state_impl(km, ctx, target, persist_safety)
    }
}

/// Book replies for up to `window`. Returns once key `until` has answered,
/// or, when `until` is None, on the first new reply. True if any new key was
/// booked.
fn listen(
    link: &mut Tracked,
    asked: &BTreeSet<usize>,
    out: &mut BTreeMap<usize, TriggerCfg>,
    window: Duration,
    until: Option<usize>,
) -> io::Result<bool> {
    let deadline = Instant::now() + window;
    let mut new = false;
    while Instant::now() < deadline {
        let left = deadline.saturating_duration_since(Instant::now());
        let Some(r) = link.read(left.as_millis().min(1) as i32)? else { continue };
        let mut parsed = None;
        for off in [1usize, 0] {
            if r.len() > off {
                parsed = proto::parse_trigger_config(&r[off..]);
                if parsed.is_some() {
                    break;
                }
            }
        }
        let Some(p) = parsed else { continue };
        if !asked.contains(&p.index) {
            continue;
        }
        new = new || !out.contains_key(&p.index);
        out.insert(p.index, TriggerCfg {
            mode: p.mode,
            travel: p.travel,
            interval1: p.interval1,
            interval2: p.interval2,
        });
        if Some(p.index) == until || (until.is_none() && new) {
            break;
        }
    }
    Ok(new)
}

/// Listen until nothing is outstanding or the board stays quiet for `grace`.
fn collect_stragglers(
    link: &mut Tracked,
    asked: &BTreeSet<usize>,
    out: &mut BTreeMap<usize, TriggerCfg>,
    grace: Duration,
) -> io::Result<bool> {
    let mut arrived = false;
    while asked.iter().any(|i| !out.contains_key(i)) && listen(link, asked, out, grace, None)? {
        arrived = true;
    }
    Ok(arrived)
}

impl From<DriverError> for io::Error {
    fn from(e: DriverError) -> Self {
        match e {
            DriverError::Io(e) => e,
            other => io::Error::other(other.to_string()),
        }
    }
}
