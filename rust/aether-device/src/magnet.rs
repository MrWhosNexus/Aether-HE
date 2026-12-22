//! Aula WIN 68 HE Max driver (1CA2:1901, magnet.aulastar.com protocol): port of
//! `drivers/magnet.py` behind [`Driver`]. Frames come from `aether_protocol::magnet`.
//!
//! What is sent, by the evidence behind it (see `drivers/magnet.py`):
//! * CONFIRMED-BY-CAPTURE: lighting (static colour = custom mode 21 + every key that colour, per-key
//!   paint, lights off, the firmware's effects 1..20 whose NAMES are unverified) and the read
//!   requests sent at connect;
//! * COMMUNITY-TESTED (nieruuu19): the layout of every reply (so everything read back at connect),
//!   lighting state preservation, palette slot 0 edits, actuation / dead band (0x23, keeping each
//!   key's advanced-key nibble), SOCD (0x2C) and the batched 0x2A host-effect frames;
//! * SOURCE-ONLY, off unless [`Magnet::experimental`] (the app sets it from
//!   `AETHER_EXPERIMENTAL=magnet`): the live travel stream (0x12 depth matrix).
//!
//! The 0x23 writes carry state the driver cannot invent (a key's advanced-key nibble), so they
//! refuse, with no traffic, when the board's key modes were not read.
//!
//! Keys are addressed by vendor key id = the layout's HID code; device indices map to it through the
//! board's [`KeyMap`]. Live travel: [`Driver::poll_travel`] requests both halves of the 6x21 depth
//! matrix, applies Python's reader rules (depth under 0.05 mm is a release = an explicit 0, a sample
//! is emitted only when a key's depth changed) and returns every changed `(index, mm)`;
//! [`Driver::open_trigger_test`] narrows it to the given indices (none = every mapped key).

use crate::common::{LinkCell, Tracked};
use crate::driver::{failed, DResult, Driver, DriverError, SocdPair};
use crate::keymap::KeyMap;
use crate::link::Link;
use aether_protocol as proto;
use aether_protocol::magnet as pm;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

impl From<pm::MagnetError> for DriverError {
    fn from(e: pm::MagnetError) -> Self {
        DriverError::Failed(e.to_string())
    }
}

/// Features that always work.
const FEATURES: [&str; 8] = ["lighting", "per_key_rgb", "host_effects", "actuation", "actuation_read", "deadband",
                             "socd", "device_info"];
/// Features behind [`Magnet::experimental`].
const EXPERIMENTAL_FEATURES: [&str; 1] = ["travel_stream"];
/// How long one read request waits for its reply.
const QUERY_TIMEOUT: Duration = Duration::from_millis(200);

/// Everything read from the board. A new connect forgets it (it may be a different board, or the
/// same one changed by the vendor driver).
#[derive(Default)]
struct Board {
    version: Option<(u8, u8, u8)>,
    limits: Option<pm::TravelLimits>,
    device_name: Option<String>,
    global_travel_um: Option<u16>,
    light: Option<pm::LightState>,
    /// Palette block to send (`None` = the capture's).
    block: Option<[u8; pm::LIGHT_BLOCK_LEN]>,
    /// key id -> (touch mode, advanced-key type). Empty = never read.
    modes: BTreeMap<i64, (i64, i64)>,
    /// key id -> actuation, micrometres.
    act_um: BTreeMap<i64, i64>,
    /// key id -> the user's dead band (top um, bottom um).
    dead: BTreeMap<i64, (i64, i64)>,
    /// Key ids in Standard RT (press dead band pinned).
    standard: BTreeSet<i64>,
}

impl Board {
    /// The fields a lighting write must send back unchanged; the captured ones when unknown.
    fn light_params(&self, p: pm::LightingParams) -> pm::LightingParams {
        match self.light {
            Some(st) => pm::LightingParams {
                block: self.block,
                sleep_min: Some(st.sleep_min.into()),
                static_mode: st.static_mode.into(),
                color_slot: st.color_slot.map(i64::from),
                ..p
            },
            None => pm::LightingParams { block: self.block, ..p },
        }
    }

    /// The palette slot holding `rgb`. A colour the board does not store is written into slot 0
    /// (it goes out with the lighting write that uses it).
    fn palette_slot(&mut self, rgb: [u8; 3]) -> DResult<i64> {
        let block = self.block.unwrap_or(pm::LIGHT_BLOCK);
        if let Some(i) = pm::palette_from_block(&block).iter().position(|&c| c == rgb) {
            return Ok(i as i64);
        }
        self.block = Some(pm::block_with_palette_slot(&block, 0, rgb.map(i64::from))?);
        Ok(0)
    }

    fn travel_range(&self) -> (f64, f64) {
        self.limits.map_or((pm::TRAVEL_MIN_MM, pm::TRAVEL_MAX_MM), |l| (l.min_mm, l.max_mm))
    }
}

/// What connect() read back. Values are `None` when the board did not answer.
#[derive(Debug, Clone, PartialEq)]
pub struct MagnetInfo {
    pub name: String,
    pub protocol_version: Option<String>,
    pub travel_limits: Option<pm::TravelLimits>,
    pub state_read: bool,
}

/// Reader rules from `MagnetLiveReader`.
const REPLY_TIMEOUT: Duration = Duration::from_millis(30);
const NOISE_MM: f64 = 0.05;

#[derive(Default)]
struct Travel {
    /// Indices the consumer wants; `None` = every key the layout maps.
    wanted: Option<BTreeSet<usize>>,
    /// Last emitted depth per device index (a released key is absent).
    depths: BTreeMap<usize, f64>,
}

pub struct Magnet {
    name: String,
    cell: LinkCell,
    keymap: KeyMap,
    /// `(device index, vendor key id)` in layout order, for the keys the board knows.
    key_ids: Vec<(usize, u8)>,
    /// Last colour streamed per key id.
    sent: Mutex<BTreeMap<u8, [u8; 3]>>,
    lights_on: AtomicBool,
    travel: Mutex<Travel>,
    /// Locked after the link, never before it.
    board: Mutex<Board>,
    /// Enable the SOURCE-ONLY features. Default `false`.
    pub experimental: bool,
    /// Per read request. Tests shorten it.
    pub query_timeout: Duration,
}

fn rgb(c: [i64; 3]) -> [u8; 3] {
    [(c[0] & 0xFF) as u8, (c[1] & 0xFF) as u8, (c[2] & 0xFF) as u8]
}

impl Magnet {
    pub fn new(link: Box<dyn Link>, keymap: KeyMap) -> Self {
        Self::named("Aula WIN 68 HE Max", link, keymap)
    }

    pub fn named(name: &str, link: Box<dyn Link>, keymap: KeyMap) -> Self {
        let key_ids = keymap
            .keys
            .iter()
            .filter(|k| u8::try_from(k.hid).is_ok_and(|h| pm::KEY_ORDER.contains(&h)))
            .map(|k| (k.index, k.hid as u8))
            .collect();
        Self {
            name: name.to_string(),
            cell: LinkCell::new(link),
            keymap,
            key_ids,
            sent: Mutex::new(BTreeMap::new()),
            lights_on: AtomicBool::new(true),
            travel: Mutex::new(Travel::default()),
            board: Mutex::new(Board::default()),
            experimental: false,
            query_timeout: QUERY_TIMEOUT,
        }
    }

    /// `{device index: vendor key id}` from the board's layout.
    pub fn key_ids(&self) -> BTreeMap<usize, u8> {
        self.key_ids.iter().copied().collect()
    }

    /// Whether the last lighting call left the lights on.
    pub fn lights_on(&self) -> bool {
        self.lights_on.load(Ordering::SeqCst)
    }

    fn id_of(&self, index: i64) -> Option<u8> {
        let i = usize::try_from(index).ok()?;
        self.key_ids.iter().find(|(idx, _)| *idx == i).map(|(_, k)| *k)
    }

    fn board(&self) -> MutexGuard<'_, Board> {
        self.board.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn sent(&self) -> MutexGuard<'_, BTreeMap<u8, [u8; 3]>> {
        self.sent.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn info(&self) -> MagnetInfo {
        let b = self.board();
        MagnetInfo {
            name: b.device_name.clone().unwrap_or_else(|| self.name.clone()),
            protocol_version: b.version.map(|(a, b, c)| format!("{a}.{b}.{c}")),
            travel_limits: b.limits,
            state_read: !b.modes.is_empty(),
        }
    }

    /// Send one read request and return the body of its reply, or `None`. Reports that are not the
    /// reply (another command, or one `accept` rejects) are skipped.
    fn query(&self, link: &mut Tracked, pkt: &[u8], accept: impl Fn(&[u8]) -> bool) -> DResult<Option<Vec<u8>>> {
        Self::send(link, pkt)?;
        let deadline = Instant::now() + self.query_timeout;
        while Instant::now() < deadline {
            match link.read(10) {
                Err(_) => return Ok(None),
                Ok(None) => std::thread::sleep(Duration::from_millis(1)),
                Ok(Some(raw)) => {
                    if let Some(body) = pm::reply_body(&raw, pkt[2]).filter(|b| accept(b)) {
                        return Ok(Some(body));
                    }
                }
            }
        }
        Ok(None)
    }

    fn sys(&self, link: &mut Tracked, sub: u8) -> DResult<Option<Vec<u8>>> {
        let pkt = pm::build_sys_query(sub.into())?;
        self.query(link, &pkt, |b| b.len() >= 2 && b[1] == sub)
    }

    /// `{key id: value}` of one property for all 68 keys, or `None` unless every key answered
    /// (a partial table is never used).
    fn read_prop(&self, link: &mut Tracked, prop: u8) -> DResult<Option<BTreeMap<i64, i64>>> {
        let ids = pm::KEY_ORDER.map(i64::from);
        let mut out = BTreeMap::new();
        for (n, f) in pm::build_key_config_read(prop.into(), &ids)?.iter().enumerate() {
            let first = pm::KEY_ORDER[n * pm::RECORDS_PER_FRAME];
            let body = self.query(link, f, |body| {
                let recs = pm::parse_key_config_reply(body);
                recs.first().is_some_and(|r| r.0 == first) && recs.iter().all(|r| r.1 == prop)
            })?;
            let Some(body) = body else { return Ok(None) };
            out.extend(pm::parse_key_config_reply(&body).iter().map(|r| (i64::from(r.0), i64::from(r.2))));
        }
        Ok(ids.iter().all(|k| out.contains_key(k)).then_some(out))
    }

    fn split_modes(modes: BTreeMap<i64, i64>) -> BTreeMap<i64, (i64, i64)> {
        modes.into_iter().map(|(k, v)| (k, pm::split_mode(v))).collect()
    }

    fn read_board_state(&self, link: &mut Tracked) -> DResult<()> {
        Self::send(link, &pm::build_hello()?)?;
        let Some(body) = self.sys(link, 0x01)? else {
            eprintln!("aether-he: {}: no reply to the version query; nothing read back", self.name);
            return Ok(());
        };
        self.board().version = pm::parse_version(&body);
        let limits = self.sys(link, 0x25)?.and_then(|b| pm::parse_travel_limits(&b));
        self.board().limits = limits;
        let name = self.sys(link, 0x26)?.and_then(|b| pm::parse_device_name(&b));
        self.board().device_name = name;
        if let Some(b) = self.query(link, &pm::build_global_travel_read()?, |_| true)? {
            if b.len() >= 5 {
                self.board().global_travel_um = Some(u16::from_le_bytes([b[3], b[4]])).filter(|&v| v != 0);
            }
        }
        let light = self.query(link, &pm::build_lighting_read()?, |_| true)?.and_then(|b| pm::parse_lighting_reply(&b));
        if let Some(st) = light {
            let mut board = self.board();
            board.light = Some(st);
            board.block = Some(st.block);
        }
        self.read_key_state(link)
    }

    fn read_key_state(&self, link: &mut Tracked) -> DResult<()> {
        let Some(modes) = self.read_prop(link, pm::PROP_MODE)? else {
            eprintln!("aether-he: {}: key modes not read; actuation / dead band / SOCD writes will refuse", self.name);
            return Ok(());
        };
        let modes = Self::split_modes(modes);
        self.board().modes = modes.clone();
        let act = self.read_prop(link, pm::PROP_ACTUATION)?;
        let top = self.read_prop(link, pm::PROP_DEAD_TOP)?;
        let bottom = self.read_prop(link, pm::PROP_DEAD_BOTTOM)?;
        let mut board = self.board();
        if let Some(act) = &act {
            board.act_um = act.clone();
        }
        if let (Some(act), Some(top), Some(bottom)) = (act, top, bottom) {
            for k in pm::KEY_ORDER.map(i64::from) {
                // Standard RT is not a mode on the wire: it is rapid trigger with the press dead
                // band pinned just above the actuation point. Such a key's own value is not there.
                if modes[&k].0 == pm::TOUCH_RAPID && top[&k] == pm::standard_rt_dead_um(act[&k]) {
                    board.standard.insert(k);
                    board.dead.insert(k, (pm::DEAD_DEFAULT_UM, pm::dead_um(bottom[&k])));
                } else {
                    board.dead.insert(k, (pm::dead_um(top[&k]), pm::dead_um(bottom[&k])));
                }
            }
        }
        Ok(())
    }

    /// The key-mode table, or an error with no traffic when the board never gave one (a 0x23 mode
    /// write without it would drop advanced-key bindings).
    fn require_key_modes(&self) -> DResult<BTreeMap<i64, (i64, i64)>> {
        let modes = self.board().modes.clone();
        if modes.is_empty() {
            return failed(format!(
                "{}: the keys' current modes were not read at connect, so nothing was written \
                 (a blind write would drop SOCD / macro bindings)",
                self.name
            ));
        }
        Ok(modes)
    }

    /// The vendor key ids of `indices` (empty = every key), de-duplicated.
    fn keys_for(&self, indices: &[usize]) -> DResult<Vec<i64>> {
        let ids: Vec<Option<u8>> = if indices.is_empty() {
            self.key_ids.iter().map(|&(_, k)| Some(k)).collect()
        } else {
            indices.iter().map(|&i| self.id_of(i as i64)).collect()
        };
        let mut keys: Vec<i64> = Vec::new();
        for k in ids.into_iter().flatten().map(i64::from) {
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
        if keys.is_empty() {
            return failed("no valid key indices for this board");
        }
        Ok(keys)
    }

    fn require_experimental(&self, feature: &'static str) -> DResult<()> {
        if self.experimental {
            Ok(())
        } else {
            Err(DriverError::Unsupported(feature))
        }
    }

    fn send(link: &mut Tracked, pkt: &[u8]) -> DResult<()> {
        link.write(&pm::to_report(pkt))?;
        Ok(())
    }

    fn send_all(link: &mut Tracked, frames: &[Vec<u8>]) -> DResult<()> {
        for f in frames {
            Self::send(link, f)?;
        }
        Ok(())
    }

    fn level(v: i64) -> i64 {
        v.clamp(0, pm::LIGHT_LEVEL_MAX)
    }

    /// One request + the reassembled reply -> `{device index: mm}`, or `None` when it did not arrive
    /// in time. A 65-byte report with report id 0 is stripped; only a valid head starts a reply.
    fn poll_half(&self, link: &mut Tracked, half: i64) -> DResult<Option<Vec<(i64, f64)>>> {
        link.write(&pm::to_report(&pm::build_travel_request(half)?))?;
        let mut data: Vec<u8> = Vec::new();
        let deadline = Instant::now() + REPLY_TIMEOUT;
        while Instant::now() < deadline && data.len() < pm::TRAVEL_REPLY_LEN {
            let Some(mut r) = link.read(5)? else { continue };
            if r.len() == 65 && r[0] == pm::REPORT_ID {
                r.remove(0);
            }
            if r.is_empty() {
                continue;
            }
            if data.is_empty() {
                if pm::is_travel_reply_head(&r) {
                    data = r;
                }
            } else {
                data.extend_from_slice(&r);
            }
        }
        if data.len() < pm::TRAVEL_REPLY_LEN {
            return Ok(None);
        }
        Ok(Some(pm::parse_travel_reply(&data, half)?))
    }
}

impl Driver for Magnet {
    fn name(&self) -> &str {
        &self.name
    }

    /// Python's `FEATURES` (plus the alias `host_stream`); travel_stream only with
    /// [`Magnet::experimental`].
    fn supports(&self, feature: &str) -> bool {
        FEATURES.contains(&feature)
            || feature == "host_stream"
            || (self.experimental && EXPERIMENTAL_FEATURES.contains(&feature))
    }

    fn rx_age(&self) -> Option<Duration> {
        self.cell.rx_age()
    }

    /// Read what the board holds (only captured read requests). A board that does not answer
    /// still connects: lighting falls back to the captured frame and the 0x23 writes refuse.
    fn connect(&self) -> DResult<()> {
        let mut link = self.cell.lock();
        *self.board() = Board::default();
        self.sent().clear();
        if let Err(e) = self.read_board_state(&mut link) {
            eprintln!("aether-he: {}: read-back failed ({e}); lighting uses the captured frame, actuation / dead \
                       band / SOCD writes will refuse", self.name);
        }
        Ok(())
    }

    fn device_info(&self) -> DResult<Option<(Option<String>, Option<String>)>> {
        let info = self.info();
        Ok(Some((Some(info.name), info.protocol_version)))
    }

    /// Mode 21 = custom (static colour: every key that colour; a per-key paint sent next
    /// overrides the keys it lists), 0 = the firmware's static palette colour, 1..20 = its
    /// effects. Lights off (`power_on == false` or brightness 0) clears the power flag.
    fn set_lighting(&self, light: &proto::Light) -> DResult<()> {
        let bri = Self::level(light.brightness);
        let spd = Self::level(light.speed);
        let custom = i64::from(pm::LIGHT_MODE_CUSTOM);
        let mode = light.mode;
        let mut link = self.cell.lock();
        let mut board = self.board();
        if !light.power_on || bri == 0 {
            self.lights_on.store(false, Ordering::SeqCst);
            let p = board.light_params(pm::LightingParams { brightness: 0, speed: spd, power: false, ..Default::default() });
            return Self::send(&mut link, &pm::build_lighting(custom, &p)?);
        }
        if !(0..=pm::LIGHT_MODE_MAX).contains(&mode) {
            return Err(DriverError::Unsupported("lighting_mode"));
        }
        let c = rgb(light.fg);
        let base = pm::LightingParams { brightness: bri, speed: spd, direction: light.direction != 0, ..Default::default() };
        if mode != custom {
            // The two colour fields do not share an index (static: slot 0..6, 7 = spectrum;
            // effect: 0 = spectrum, 1..7 = slot 0..6).
            let p = if mode == i64::from(pm::LIGHT_MODE_STATIC) {
                let colour = if light.full_color != 0 { pm::STATIC_SPECTRUM } else { board.palette_slot(c)? };
                pm::LightingParams { static_mode: colour, ..board.light_params(base) }
            } else {
                let slot = if board.light.is_some_and(|st| st.color_slot.is_none()) {
                    None
                } else if light.full_color != 0 {
                    Some(pm::EFFECT_SPECTRUM)
                } else {
                    Some(board.palette_slot(c)? + 1)
                };
                pm::LightingParams { color_slot: slot, ..board.light_params(base) }
            };
            self.lights_on.store(true, Ordering::SeqCst);
            Self::send(&mut link, &pm::build_lighting(mode, &p)?)?;
            if let Some(st) = board.light.as_mut() {
                st.static_mode = p.static_mode as u8;
                st.color_slot = p.color_slot.map(|v| v as u8);
            }
            self.sent().clear();
            return Ok(());
        }
        self.lights_on.store(true, Ordering::SeqCst);
        Self::send(&mut link, &pm::build_lighting(custom, &board.light_params(base))?)?;
        for &(_, k) in &self.key_ids {
            Self::send(&mut link, &pm::build_key_rgb(k.into(), c[0].into(), c[1].into(), c[2].into())?)?;
        }
        *self.sent() = self.key_ids.iter().map(|&(_, k)| (k, c)).collect();
        Ok(())
    }

    /// Static per-key colours: custom mode, then one write per listed key (keys not listed keep
    /// their colour).
    fn set_per_key_rgb(&self, colors: &BTreeMap<i64, [i64; 3]>, brightness: i64, speed: i64)
        -> DResult<()> {
        let mut link = self.cell.lock();
        let mut writes = Vec::new();
        for (&idx, &c) in colors {
            if let Some(k) = self.id_of(idx) {
                let c = rgb(c);
                writes.push(pm::build_key_rgb(k.into(), c[0].into(), c[1].into(), c[2].into())?);
                self.sent().insert(k, c);
            }
        }
        if writes.is_empty() {
            return failed("no valid key indices for this board");
        }
        let p = self.board().light_params(pm::LightingParams {
            brightness: Self::level(brightness),
            speed: Self::level(speed),
            ..Default::default()
        });
        Self::send(&mut link, &pm::build_lighting(pm::LIGHT_MODE_CUSTOM.into(), &p)?)?;
        Self::send_all(&mut link, &writes)
    }

    /// Custom mode at full brightness (the engine bakes brightness into its colours); forgets what
    /// was sent so the first frame paints every key.
    fn begin_host_stream(&self) -> DResult<()> {
        let mut link = self.cell.lock();
        self.sent().clear();
        let p = self.board().light_params(pm::LightingParams {
            brightness: pm::LIGHT_LEVEL_MAX,
            speed: pm::LIGHT_LEVEL_MAX,
            ..Default::default()
        });
        Self::send(&mut link, &pm::build_lighting(pm::LIGHT_MODE_CUSTOM.into(), &p)?)
    }

    /// One engine frame (unlisted keys dark). Only the keys whose colour changed are sent, 14 to a
    /// frame; `force` resends all of them.
    fn stream_frame(&self, colors: &BTreeMap<i64, [i64; 3]>, force: bool) -> DResult<()> {
        // every known key dark, in layout order, de-duplicated by key id
        let mut order: Vec<u8> = Vec::new();
        let mut want: BTreeMap<u8, [u8; 3]> = BTreeMap::new();
        for &(_, k) in &self.key_ids {
            if want.insert(k, [0, 0, 0]).is_none() {
                order.push(k);
            }
        }
        for (&idx, &c) in colors {
            if let Some(k) = self.id_of(idx) {
                want.insert(k, rgb(c));
            }
        }
        let changed: Vec<(i64, [i64; 3])> = {
            let sent = self.sent();
            order
                .iter()
                .filter(|k| force || sent.get(k) != want.get(k))
                .map(|k| (i64::from(*k), want[k].map(i64::from)))
                .collect()
        };
        if !changed.is_empty() {
            Self::send_all(&mut self.cell.lock(), &pm::build_key_rgb_batch(&changed)?)?;
            self.sent().extend(want);
        }
        Ok(())
    }

    // ---- actuation / dead band / SOCD (COMMUNITY-TESTED 0x23 and 0x2C writes) ----

    /// The app's trigger modes: 0 fixed, 12 Standard rapid trigger, 13 Continuous. Fixed mode
    /// leaves the stored rapid-trigger pair alone. Each key keeps its advanced-key binding.
    /// No indices = every key.
    fn set_actuation(&self, indices: &[usize], mode: u8, travel_mm: f64, rt_press_mm: Option<f64>,
                     rt_release_mm: Option<f64>) -> DResult<()> {
        let keys = self.keys_for(indices)?;
        let mut link = self.cell.lock();
        let modes = self.require_key_modes()?;
        let mode = i64::from(mode);
        let rapid = mode != pm::MODE_FIXED;
        let set = |v: Option<f64>| v.filter(|x| *x != 0.0);
        let press = rapid.then(|| set(rt_press_mm).unwrap_or(0.05));
        let release = rapid.then(|| set(rt_release_mm).or(set(rt_press_mm)).unwrap_or(0.05));
        let (lo, hi, dead) = {
            let b = self.board();
            let (lo, hi) = b.travel_range();
            // A key leaving Standard RT gets its own dead band back; the pin must not stay.
            let dead: BTreeMap<i64, (i64, i64)> = keys
                .iter()
                .filter(|k| b.standard.contains(k))
                .map(|&k| (k, b.dead.get(&k).copied().unwrap_or((pm::DEAD_DEFAULT_UM, pm::DEAD_DEFAULT_UM))))
                .collect();
            (lo, hi, dead)
        };
        let adv = modes.iter().map(|(&k, &(_, adv))| (k, adv)).collect();
        let p = pm::ActuationParams { mode, press_mm: press, release_mm: release, lo_mm: lo, hi_mm: hi };
        let recs = pm::actuation_records(&keys, travel_mm, &adv, &dead, &p)?;
        Self::send_all(&mut link, &pm::build_key_config_write(&recs)?)?;
        let touch = if rapid { pm::TOUCH_RAPID } else { pm::TOUCH_FIXED };
        let act = pm::mm_to_um(travel_mm, lo, hi);
        let mut b = self.board();
        for k in keys {
            b.modes.insert(k, (touch, modes[&k].1));
            b.act_um.insert(k, act);
            if mode == pm::MODE_RT_STANDARD {
                b.standard.insert(k);
            } else {
                b.standard.remove(&k);
            }
        }
        Ok(())
    }

    /// Travel per device index, read from the board now. A key in the board-wide touch mode
    /// reports the board-wide travel.
    fn read_actuation(&self, keymap: &KeyMap) -> DResult<BTreeMap<usize, f64>> {
        let mut link = self.cell.lock();
        let act = self.read_prop(&mut link, pm::PROP_ACTUATION)?;
        let modes = self.read_prop(&mut link, pm::PROP_MODE)?;
        let (Some(act), Some(modes)) = (act, modes) else {
            return failed(format!("{}: no reply to the actuation read", self.name));
        };
        let mut b = self.board();
        b.act_um = act.clone();
        b.modes = Self::split_modes(modes);
        let mut out = BTreeMap::new();
        for key in &keymap.keys {
            let Some(k) = self.id_of(key.index as i64).map(i64::from) else { continue };
            let um = match b.global_travel_um {
                Some(g) if b.modes[&k].0 == pm::TOUCH_GLOBAL => i64::from(g),
                _ => act[&k],
            };
            // Python `round(um / 1000, 2)`: correctly rounded, unlike scaling by 100.
            out.insert(key.index, format!("{:.2}", um as f64 / 1000.0).parse().unwrap_or(0.0));
        }
        Ok(out)
    }

    /// Per-key dead band `{index: (top, bottom)}` in 0.01 mm. A key in Standard RT keeps its
    /// pinned press dead band on the board; the value is remembered and written when it leaves.
    fn set_deadband(&self, raw_by_index: &BTreeMap<usize, (i64, i64)>, _top_mm: f64, _bottom_mm: f64)
        -> DResult<()> {
        let dead: Vec<(i64, (i64, i64))> = raw_by_index
            .iter()
            .filter_map(|(&i, &(top, bottom))| {
                let k = self.id_of(i as i64)?;
                Some((i64::from(k), (pm::dead_um(top.saturating_mul(10)), pm::dead_um(bottom.saturating_mul(10)))))
            })
            .collect();
        if dead.is_empty() {
            return failed("no valid key indices for this board");
        }
        let mut link = self.cell.lock();
        self.require_key_modes()?;
        let recs = pm::deadband_records(&dead, &self.board().standard);
        Self::send_all(&mut link, &pm::build_key_config_write(&recs)?)?;
        self.board().dead.extend(dead);
        Ok(())
    }

    /// `[{model, key1_hid, key2_hid}]` (HID usage = this board's key id; `model` = the app's
    /// Model 1..4). The firmware accumulates pairs, so every key the board reports as SOCD-bound
    /// is unbound first; an empty list only clears. Nothing is written unless every pair is valid
    /// and the key table was read.
    fn set_socd(&self, pairs: &[SocdPair]) -> DResult<()> {
        let known = |hid: i64| pm::KEY_ORDER.iter().any(|&k| i64::from(k) == hid);
        for p in pairs {
            if !pm::SOCD_MODELS.contains(&p.model) {
                return failed(format!("SOCD model must be 1..4, got {}", p.model));
            }
            if !known(p.key1_hid) || !known(p.key2_hid) || p.key1_hid == p.key2_hid {
                return failed(format!("not a key pair on this board: {}, {}", p.key1_hid, p.key2_hid));
            }
        }
        if let Some(v) = self.board().version.filter(|&v| v < pm::PROTOCOL_SOCD_V4) {
            return failed(format!(
                "{}: SOCD needs protocol 1.0.7 or later, the board reports {}.{}.{}",
                self.name, v.0, v.1, v.2
            ));
        }
        let mut link = self.cell.lock();
        let mut modes = self.require_key_modes()?;
        // The board is the source of truth (pairs made by the vendor driver too); keep the old
        // table if the fresh read fails.
        if let Some(fresh) = self.read_prop(&mut link, pm::PROP_MODE)? {
            modes = Self::split_modes(fresh);
            self.board().modes = modes.clone();
        }
        let clear: Vec<(i64, i64, i64)> = pm::KEY_ORDER
            .iter()
            .map(|&k| i64::from(k))
            .filter_map(|k| {
                let (touch, adv) = *modes.get(&k)?;
                (adv == pm::ADV_SOCD).then(|| (k, i64::from(pm::PROP_MODE), pm::mode_value(touch, pm::ADV_NONE)))
            })
            .collect();
        let mut frames = pm::build_key_config_write(&clear)?;
        for p in pairs {
            frames.push(pm::build_socd(p.key1_hid, p.key2_hid, p.model, &Default::default())?);
        }
        Self::send_all(&mut link, &frames)?;
        let mut b = self.board();
        for &(k, _, _) in &clear {
            b.modes.insert(k, (modes[&k].0, pm::ADV_NONE));
        }
        for k in pairs.iter().flat_map(|p| [p.key1_hid, p.key2_hid]) {
            if let Some(m) = b.modes.get_mut(&k) {
                m.1 = pm::ADV_SOCD;
            }
        }
        Ok(())
    }

    // ---- experimental (SOURCE-ONLY) ----

    /// Arm the live travel poll for `indices` (empty = every key the layout maps).
    fn open_trigger_test(&self, indices: &[usize]) -> DResult<()> {
        self.require_experimental("travel_stream")?;
        let mut t = self.travel.lock().unwrap_or_else(|e| e.into_inner());
        t.wanted = (!indices.is_empty()).then(|| indices.iter().copied().collect());
        t.depths.clear();
        Ok(())
    }

    fn close_trigger_test(&self) -> DResult<()> {
        self.require_experimental("travel_stream")?;
        let mut t = self.travel.lock().unwrap_or_else(|e| e.into_inner());
        t.wanted = None;
        t.depths.clear();
        Ok(())
    }

    /// One reader pass: poll both halves of the depth matrix and append every key whose depth
    /// changed (a release is an explicit 0.0). Gives way to a waiting writer (`Ok(false)`).
    fn poll_travel(&self, out: &mut Vec<(usize, f64)>) -> DResult<bool> {
        self.require_experimental("travel_stream")?;
        let Some(mut link) = self.cell.reader() else { return Ok(false) };
        let mut got: BTreeMap<i64, f64> = BTreeMap::new();
        for half in [1, 2] {
            if let Some(part) = self.poll_half(&mut link, half)? {
                got.extend(part);
            }
        }
        if got.is_empty() {
            return Ok(false);
        }
        let mut t = self.travel.lock().unwrap_or_else(|e| e.into_inner());
        for (idx, mut mm) in got {
            let Ok(idx) = usize::try_from(idx) else { continue };
            let wanted = match &t.wanted {
                Some(w) => w.contains(&idx),
                None => self.keymap.by_index(idx).is_some(),
            };
            if !wanted || self.keymap.code_of(idx).is_none_or(str::is_empty) {
                continue;
            }
            let prev = t.depths.get(&idx).copied().unwrap_or(0.0);
            if mm < NOISE_MM {
                mm = 0.0;
                t.depths.remove(&idx);
            } else {
                t.depths.insert(idx, mm);
            }
            if mm != prev {
                out.push((idx, mm));
            }
        }
        Ok(true)
    }
}
