//! The per-board driver contract (port of `drivers/base.py`): every packet
//! the app emits goes through one of these. A feature a board lacks answers
//! [`DriverError::Unsupported`], which the bridge turns into
//! `{ok:false, unsupported:true, feature}` so the UI can gate it.

use crate::keymap::KeyMap;
use aether_protocol as proto;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::time::Duration;

#[derive(Debug)]
pub enum DriverError {
    /// The board has no such feature (or it is not wired yet).
    Unsupported(&'static str),
    Io(io::Error),
    /// A refused or failed operation, with the reason for the UI.
    Failed(String),
}

impl fmt::Display for DriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(feat) => write!(f, "this keyboard does not support {feat}"),
            Self::Io(e) => write!(f, "keyboard I/O failed: {e}"),
            Self::Failed(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for DriverError {}

impl From<io::Error> for DriverError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<proto::ProtocolError> for DriverError {
    fn from(e: proto::ProtocolError) -> Self {
        Self::Failed(e.to_string())
    }
}

pub type DResult<T> = Result<T, DriverError>;

pub fn failed<T>(m: impl Into<String>) -> DResult<T> {
    Err(DriverError::Failed(m.into()))
}

/// The same config in millimetres, rounded like the Python reference.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TriggerDetail {
    pub mode: u8,
    pub travel_mm: f64,
    pub rt_press_mm: f64,
    pub rt_release_mm: f64,
}

/// One SOCD pair as the bridge hands it over: the vendor's model NUMBER
/// (1..4) and the two keys' HID usages. Each driver converts to its wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SocdPair {
    pub model: i64,
    pub key1_hid: i64,
    pub key2_hid: i64,
}

/// One SOCD pair for boards that store SOCD per key record (MINI 60 HE PRO):
/// besides the HID usages they need the keys' matrix positions. `model` is the
/// board's raw behaviour byte; `None` = the board's default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SocdKeyPair {
    pub model: Option<i64>,
    pub key1_hid: i64,
    pub key2_hid: i64,
    pub key1_index: Option<i64>,
    pub key2_index: Option<i64>,
}

/// The app's keymap context for base-layer writes (Api._keymap_context).
#[derive(Debug, Clone, Default)]
pub struct KeymapCtx {
    pub default_hids: BTreeMap<i64, i64>,
    pub layer_indices: BTreeSet<i64>,
    /// Aether's own plain remaps `{index: hid}`.
    pub overrides: BTreeMap<i64, i64>,
    /// The connect-time Fn-layer snapshot.
    pub fn_layer_raw: Option<Vec<u8>>,
}

impl KeymapCtx {
    pub fn from_keymap(km: &KeyMap) -> Self {
        Self {
            default_hids: km.keys.iter().map(|k| (k.index as i64, k.hid as i64)).collect(),
            layer_indices: km.layer_indices.iter().map(|&i| i as i64).collect(),
            ..Default::default()
        }
    }
}

/// A calibration-stream event (cmd 33 sub 8/15).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CalibFrame {
    /// Device indices the firmware reports calibrated so far.
    Progress(Vec<usize>),
    Done,
    /// The firmware failed the session (code 2 or 4).
    Failed(u8),
}

/// Stored macro slot, Aether convention (delay BEFORE each event).
pub type MacroSlot = proto::MacroSlot;

/// Active custom-light slot and the two stored 396-byte RGB tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paint {
    pub active: u8,
    pub slot0: Vec<u8>,
    pub slot1: Vec<u8>,
}

/// Board driver. Defaults answer `Unsupported`, like `BoardDriver`.
#[allow(unused_variables)]
pub trait Driver: Send + Sync {
    fn name(&self) -> &str;
    /// Feature names as in Python's `FEATURES` (e.g. "travel_stream").
    fn supports(&self, feature: &str) -> bool;
    /// Open handshake. Returns the HID interface number it talks to.
    fn connect(&self) -> DResult<()> {
        Ok(())
    }
    /// Time since the board last sent anything (liveness for `status`).
    fn rx_age(&self) -> Option<Duration> {
        None
    }
    /// Prove the link with a request/reply. `None` = this board has no probe.
    fn probe_link(&self, timeout: Duration) -> Option<bool> {
        None
    }
    /// Send only the probe request (a running reader receives the reply).
    fn ping_link(&self) -> Option<bool> {
        None
    }
    fn device_info(&self) -> DResult<Option<(Option<String>, Option<String>)>> {
        Err(DriverError::Unsupported("device_info"))
    }

    // ---- lighting ----
    fn read_paint(&self) -> DResult<Paint> {
        Err(DriverError::Unsupported("paint_readback"))
    }
    fn write_paint(&self, paint: &Paint) -> DResult<()> {
        Err(DriverError::Unsupported("paint_readback"))
    }
    fn set_lighting(&self, light: &proto::Light) -> DResult<()> {
        Err(DriverError::Unsupported("lighting"))
    }
    fn set_per_key_rgb(&self, colors: &BTreeMap<i64, [i64; 3]>, brightness: i64, speed: i64)
        -> DResult<()> {
        Err(DriverError::Unsupported("per_key_rgb"))
    }
    fn begin_host_stream(&self) -> DResult<()> {
        Err(DriverError::Unsupported("host_stream"))
    }
    fn stream_frame(&self, colors: &BTreeMap<i64, [i64; 3]>, force: bool) -> DResult<()> {
        Err(DriverError::Unsupported("host_stream"))
    }
    fn end_host_stream(&self) -> DResult<()> {
        Ok(())
    }

    // ---- actuation ----
    fn set_actuation(&self, indices: &[usize], mode: u8, travel_mm: f64,
                     rt_press_mm: Option<f64>, rt_release_mm: Option<f64>) -> DResult<()> {
        Err(DriverError::Unsupported("actuation"))
    }
    /// Per-key stored trigger config (only keys that answered).
    fn read_trigger_detail(&self, km: &KeyMap) -> DResult<BTreeMap<usize, TriggerDetail>> {
        Err(DriverError::Unsupported("actuation_readback"))
    }
    /// Travel only, `{index: mm}` (Python `read_actuation`), for boards whose read-back has no
    /// trigger mode or rapid-trigger pair.
    fn read_actuation(&self, km: &KeyMap) -> DResult<BTreeMap<usize, f64>> {
        Err(DriverError::Unsupported("actuation_read"))
    }
    /// Battery / work mode / firmware, where a board reports them (read-only).
    fn device_status(&self) -> DResult<Option<aether_protocol::mini60::DeviceStatus>> {
        Ok(None)
    }
    /// `"per-key"` or `"global"` (registry deadzoneScope).
    fn deadband_scope(&self) -> &'static str {
        "per-key"
    }
    /// `raw_by_index` in 0.01 mm `(top, bottom)`; global boards use top/bottom.
    fn set_deadband(&self, raw_by_index: &BTreeMap<usize, (i64, i64)>, top_mm: f64,
                    bottom_mm: f64) -> DResult<()> {
        Err(DriverError::Unsupported("deadband"))
    }
    fn set_switch(&self, switch_by_index: &BTreeMap<usize, i64>) -> DResult<()> {
        Err(DriverError::Unsupported("switch"))
    }
    fn set_poll_rate(&self, code: i64) -> DResult<()> {
        Err(DriverError::Unsupported("poll_rate"))
    }

    // ---- keymap ----
    fn read_keymap_layer(&self, fn_layer: bool) -> DResult<Option<Vec<u8>>> {
        Err(DriverError::Unsupported("remap"))
    }
    fn write_keymap(&self, ctx: &KeymapCtx, restore_indices: &[i64]) -> DResult<()> {
        Err(DriverError::Unsupported("remap"))
    }
    fn set_socd(&self, pairs: &[SocdPair]) -> DResult<()> {
        Err(DriverError::Unsupported("socd"))
    }
    /// SOCD for boards that need the keys' matrix positions too (the bridge's
    /// `key1_index`/`key2_index`). Default: drop the indices and use
    /// [`Driver::set_socd`] (model defaults to 1), so existing drivers are unchanged.
    fn set_socd_keyed(&self, pairs: &[SocdKeyPair]) -> DResult<()> {
        let plain: Vec<SocdPair> = pairs
            .iter()
            .map(|p| SocdPair { model: p.model.unwrap_or(1), key1_hid: p.key1_hid, key2_hid: p.key2_hid })
            .collect();
        self.set_socd(&plain)
    }

    // ---- key remap + advanced keys (MINI 60 family; base.py `key_remap` / `advanced_keys`) ----

    /// `{record index: decoded record}` for the whole key table.
    fn read_key_records(&self) -> DResult<Vec<(usize, aether_protocol::mini60::KeyRecord)>> {
        Err(DriverError::Unsupported("key_remap"))
    }
    fn set_key_remap(&self, _key_index: i64, _hid_usage: i64, _modifiers: i64) -> DResult<()> {
        Err(DriverError::Unsupported("key_remap"))
    }
    fn set_advanced_socd(&self, _a: i64, _b: i64, _hid_a: i64, _hid_b: i64, _mode: i64) -> DResult<()> {
        Err(DriverError::Unsupported("advanced_keys"))
    }
    fn set_advanced_rs(&self, _a: i64, _b: i64, _hid_a: i64, _hid_b: i64) -> DResult<()> {
        Err(DriverError::Unsupported("advanced_keys"))
    }
    fn set_advanced_mt(&self, _key_index: i64, _delay: i64, _tap_hid: i64, _hold_hid: i64) -> DResult<()> {
        Err(DriverError::Unsupported("advanced_keys"))
    }
    fn set_advanced_tgl(&self, _key_index: i64, _hid_usage: i64) -> DResult<()> {
        Err(DriverError::Unsupported("advanced_keys"))
    }
    fn clear_advanced_key(&self, _key_index: i64) -> DResult<()> {
        Err(DriverError::Unsupported("advanced_keys"))
    }

    // ---- calibration and travel stream ----
    fn set_calibration(&self, start: bool, any_key: bool) -> DResult<()> {
        Err(DriverError::Unsupported("calibration"))
    }
    fn open_trigger_test(&self, indices: &[usize]) -> DResult<()> {
        Err(DriverError::Unsupported("travel_stream"))
    }
    fn close_trigger_test(&self) -> DResult<()> {
        Err(DriverError::Unsupported("travel_stream"))
    }
    /// One reader pass: drain pending reports, append `(index, depth mm)`
    /// travel samples. Returns whether anything at all arrived. Must not
    /// starve other operations (it gives way to a waiting writer).
    fn poll_travel(&self, out: &mut Vec<(usize, f64)>) -> DResult<bool> {
        Err(DriverError::Unsupported("travel_stream"))
    }
    /// Raw input reports for a board-submission capture on the app's own
    /// handle (up to 256 queued, non-blocking). Gives way like `poll_travel`.
    fn poll_raw(&self, out: &mut Vec<Vec<u8>>) -> DResult<bool> {
        Err(DriverError::Unsupported("capture"))
    }
    /// One calibration-reader pass (short blocking read).
    fn poll_calibration(&self, out: &mut Vec<CalibFrame>) -> DResult<bool> {
        Err(DriverError::Unsupported("calibration"))
    }
    fn set_gamepad_mode(&self, on: bool) -> DResult<()> {
        Err(DriverError::Unsupported("gamepad_mode"))
    }
    fn send_raw(&self, report: &[u8]) -> DResult<()> {
        Err(DriverError::Unsupported("raw"))
    }

    // ---- macros ----
    fn macro_slots(&self) -> usize {
        0
    }
    fn list_macros(&self) -> DResult<BTreeMap<usize, MacroSlot>> {
        Err(DriverError::Unsupported("macros"))
    }
    fn read_macro(&self, slot: usize) -> DResult<Option<MacroSlot>> {
        Err(DriverError::Unsupported("macros"))
    }
    fn write_macro(&self, slot: usize, events: &[proto::MacroEvent], play_mode: i64,
                   repeat_count: i64) -> DResult<()> {
        Err(DriverError::Unsupported("macros"))
    }
    fn read_macro_bindings(&self) -> DResult<BTreeMap<usize, u8>> {
        Err(DriverError::Unsupported("macros"))
    }
    fn bind_macro(&self, key_index: usize, slot: usize, play_mode: Option<i64>,
                  repeat_count: Option<i64>, ctx: &KeymapCtx) -> DResult<()> {
        Err(DriverError::Unsupported("macros"))
    }
    fn unbind_key(&self, key_index: usize, ctx: &KeymapCtx) -> DResult<()> {
        Err(DriverError::Unsupported("macros"))
    }

    // ---- typing keys (feature "typing_keys"; see crate::fn_patch) ----

    /// Make Fn + `keys.toggle` / `keys.stats` send their usages. `persist` receives the undo record after every
    /// read and check and before the first write; an error from it aborts with nothing written. `previous` is a
    /// record still on disk. Returns the record and the Fn layer now on the board.
    fn apply_typing_keys(
        &self,
        keys: &crate::fn_patch::TypingKeys,
        previous: Option<&crate::fn_patch::FnPatchRecord>,
        ctx: &KeymapCtx,
        persist: &mut dyn FnMut(&crate::fn_patch::FnPatchRecord) -> Result<(), String>,
    ) -> Result<(crate::fn_patch::FnPatchRecord, Vec<u8>), crate::fn_patch::FnPatchError> {
        let _ = (keys, previous, ctx, persist);
        Err(crate::fn_patch::FnPatchError::Unsupported)
    }

    /// Undo [`Driver::apply_typing_keys`] from its record. Returns the Fn layer now on the board.
    fn restore_typing_keys(
        &self,
        record: &crate::fn_patch::FnPatchRecord,
        ctx: &KeymapCtx,
    ) -> Result<Vec<u8>, crate::fn_patch::FnPatchError> {
        let _ = (record, ctx);
        Err(crate::fn_patch::FnPatchError::Unsupported)
    }

    // ---- original-state backup (feature "original_backup"; see crate::backup) ----

    /// Everything this board can read back, under ONE hold of the link. Writes nothing. A table that cannot
    /// be read whole is an error, never a partial state.
    fn capture_state(&self, km: &KeyMap) -> Result<crate::backup::DeviceState, crate::backup::CaptureError> {
        let _ = km;
        Err(crate::backup::CaptureError::Unsupported)
    }

    /// Put `target` back. Under one hold of the link: read the present state, hand it to `persist_safety`
    /// (an error aborts with nothing written), then write only the tables that differ, paced, reading each
    /// back. The report says exactly what is back and what is not.
    fn restore_state(
        &self,
        km: &KeyMap,
        ctx: &KeymapCtx,
        target: &crate::backup::DeviceState,
        persist_safety: &mut dyn FnMut(&crate::backup::DeviceState) -> Result<(), String>,
    ) -> Result<crate::backup::RestoreReport, crate::backup::RestoreError> {
        let _ = (km, ctx, target, persist_safety);
        Err(crate::backup::RestoreError::Unsupported)
    }
}

/// A registered board with no decoded protocol (`drivers.InertDriver`): the
/// handle is held open, every feature answers `Unsupported`, and no frame of
/// another board's protocol is ever sent to it.
pub struct Inert {
    name: String,
    _link: std::sync::Mutex<Box<dyn crate::link::Link>>,
}

impl Inert {
    pub fn new(name: &str, link: Box<dyn crate::link::Link>) -> Self {
        Self { name: name.to_string(), _link: std::sync::Mutex::new(link) }
    }
}

impl Driver for Inert {
    fn name(&self) -> &str {
        &self.name
    }
    fn supports(&self, _feature: &str) -> bool {
        false
    }
}

#[cfg(test)]
mod inert_tests {
    use super::*;

    #[test]
    fn inert_board_refuses_everything_without_writing() {
        let writes = std::sync::Arc::new(std::sync::Mutex::new(0usize));
        let w = writes.clone();
        let link = crate::link::MockLink::new(move |_| {
            *w.lock().unwrap() += 1;
            vec![]
        });
        let d = Inert::new("planned board", Box::new(link));
        assert!(!d.supports("lighting"));
        assert!(matches!(d.set_poll_rate(1), Err(DriverError::Unsupported(_))));
        assert!(matches!(d.set_socd(&[]), Err(DriverError::Unsupported("socd"))));
        assert_eq!(*writes.lock().unwrap(), 0);
    }
}
