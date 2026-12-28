//! A decorator for any [`Driver`] that asks a [`WriteGate`] for permission before every method that can change
//! the keyboard. The gate sees the method name and the inner driver, so it can read the board's original state
//! (the backup) before the very first write goes out; if it refuses, the inner driver is never called. Reads and
//! the passive travel/calibration streams pass straight through without asking.

use crate::driver::{
    CalibFrame, DResult, Driver, KeymapCtx, MacroSlot, Paint, SocdKeyPair, SocdPair, TriggerDetail,
};
use crate::keymap::KeyMap;
use aether_protocol as proto;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

/// Asked before every method that can change the keyboard.
pub trait WriteGate: Send + Sync {
    /// `what` is the Driver method name. Return Err to refuse the write (the inner driver is then not called).
    fn before_write(&self, what: &'static str, inner: &dyn Driver) -> DResult<()>;
}

pub struct Guarded {
    inner: Arc<dyn Driver>,
    gate: Arc<dyn WriteGate>,
}

impl Guarded {
    pub fn new(inner: Arc<dyn Driver>, gate: Arc<dyn WriteGate>) -> Self {
        Self { inner, gate }
    }

    pub fn inner(&self) -> &Arc<dyn Driver> {
        &self.inner
    }
}

impl Driver for Guarded {
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn supports(&self, feature: &str) -> bool {
        self.inner.supports(feature)
    }
    fn connect(&self) -> DResult<()> {
        self.inner.connect()
    }
    fn rx_age(&self) -> Option<Duration> {
        self.inner.rx_age()
    }
    fn probe_link(&self, timeout: Duration) -> Option<bool> {
        self.inner.probe_link(timeout)
    }
    fn ping_link(&self) -> Option<bool> {
        self.inner.ping_link()
    }
    fn device_info(&self) -> DResult<Option<(Option<String>, Option<String>)>> {
        self.inner.device_info()
    }

    // ---- lighting ----
    fn read_paint(&self) -> DResult<Paint> {
        self.inner.read_paint()
    }
    fn write_paint(&self, paint: &Paint) -> DResult<()> {
        self.gate.before_write("write_paint", self.inner.as_ref())?;
        self.inner.write_paint(paint)
    }
    fn set_lighting(&self, light: &proto::Light) -> DResult<()> {
        self.gate.before_write("set_lighting", self.inner.as_ref())?;
        self.inner.set_lighting(light)
    }
    fn set_per_key_rgb(&self, colors: &BTreeMap<i64, [i64; 3]>, brightness: i64, speed: i64) -> DResult<()> {
        self.gate.before_write("set_per_key_rgb", self.inner.as_ref())?;
        self.inner.set_per_key_rgb(colors, brightness, speed)
    }
    fn begin_host_stream(&self) -> DResult<()> {
        self.gate.before_write("begin_host_stream", self.inner.as_ref())?;
        self.inner.begin_host_stream()
    }
    fn stream_frame(&self, colors: &BTreeMap<i64, [i64; 3]>, force: bool) -> DResult<()> {
        self.gate.before_write("stream_frame", self.inner.as_ref())?;
        self.inner.stream_frame(colors, force)
    }
    fn end_host_stream(&self) -> DResult<()> {
        self.inner.end_host_stream()
    }

    // ---- actuation ----
    fn set_actuation(
        &self,
        indices: &[usize],
        mode: u8,
        travel_mm: f64,
        rt_press_mm: Option<f64>,
        rt_release_mm: Option<f64>,
    ) -> DResult<()> {
        self.gate.before_write("set_actuation", self.inner.as_ref())?;
        self.inner.set_actuation(indices, mode, travel_mm, rt_press_mm, rt_release_mm)
    }
    fn read_trigger_detail(&self, km: &KeyMap) -> DResult<BTreeMap<usize, TriggerDetail>> {
        self.inner.read_trigger_detail(km)
    }
    fn read_actuation(&self, km: &KeyMap) -> DResult<BTreeMap<usize, f64>> {
        self.inner.read_actuation(km)
    }
    fn device_status(&self) -> DResult<Option<aether_protocol::mini60::DeviceStatus>> {
        self.inner.device_status()
    }
    fn deadband_scope(&self) -> &'static str {
        self.inner.deadband_scope()
    }
    fn set_deadband(
        &self,
        raw_by_index: &BTreeMap<usize, (i64, i64)>,
        top_mm: f64,
        bottom_mm: f64,
    ) -> DResult<()> {
        self.gate.before_write("set_deadband", self.inner.as_ref())?;
        self.inner.set_deadband(raw_by_index, top_mm, bottom_mm)
    }
    fn set_switch(&self, switch_by_index: &BTreeMap<usize, i64>) -> DResult<()> {
        self.gate.before_write("set_switch", self.inner.as_ref())?;
        self.inner.set_switch(switch_by_index)
    }
    fn set_poll_rate(&self, code: i64) -> DResult<()> {
        self.gate.before_write("set_poll_rate", self.inner.as_ref())?;
        self.inner.set_poll_rate(code)
    }

    // ---- keymap ----
    fn read_keymap_layer(&self, fn_layer: bool) -> DResult<Option<Vec<u8>>> {
        self.inner.read_keymap_layer(fn_layer)
    }
    fn write_keymap(&self, ctx: &KeymapCtx, restore_indices: &[i64]) -> DResult<()> {
        self.gate.before_write("write_keymap", self.inner.as_ref())?;
        self.inner.write_keymap(ctx, restore_indices)
    }
    fn set_socd(&self, pairs: &[SocdPair]) -> DResult<()> {
        self.gate.before_write("set_socd", self.inner.as_ref())?;
        self.inner.set_socd(pairs)
    }
    fn set_socd_keyed(&self, pairs: &[SocdKeyPair]) -> DResult<()> {
        self.gate.before_write("set_socd_keyed", self.inner.as_ref())?;
        self.inner.set_socd_keyed(pairs)
    }

    // ---- key remap + advanced keys ----
    fn read_key_records(&self) -> DResult<Vec<(usize, aether_protocol::mini60::KeyRecord)>> {
        self.inner.read_key_records()
    }
    fn set_key_remap(&self, key_index: i64, hid_usage: i64, modifiers: i64) -> DResult<()> {
        self.gate.before_write("set_key_remap", self.inner.as_ref())?;
        self.inner.set_key_remap(key_index, hid_usage, modifiers)
    }
    fn set_advanced_socd(&self, a: i64, b: i64, hid_a: i64, hid_b: i64, mode: i64) -> DResult<()> {
        self.gate.before_write("set_advanced_socd", self.inner.as_ref())?;
        self.inner.set_advanced_socd(a, b, hid_a, hid_b, mode)
    }
    fn set_advanced_rs(&self, a: i64, b: i64, hid_a: i64, hid_b: i64) -> DResult<()> {
        self.gate.before_write("set_advanced_rs", self.inner.as_ref())?;
        self.inner.set_advanced_rs(a, b, hid_a, hid_b)
    }
    fn set_advanced_mt(&self, key_index: i64, delay: i64, tap_hid: i64, hold_hid: i64) -> DResult<()> {
        self.gate.before_write("set_advanced_mt", self.inner.as_ref())?;
        self.inner.set_advanced_mt(key_index, delay, tap_hid, hold_hid)
    }
    fn set_advanced_tgl(&self, key_index: i64, hid_usage: i64) -> DResult<()> {
        self.gate.before_write("set_advanced_tgl", self.inner.as_ref())?;
        self.inner.set_advanced_tgl(key_index, hid_usage)
    }
    fn clear_advanced_key(&self, key_index: i64) -> DResult<()> {
        self.gate.before_write("clear_advanced_key", self.inner.as_ref())?;
        self.inner.clear_advanced_key(key_index)
    }

    // ---- calibration and travel stream ----
    fn set_calibration(&self, start: bool, any_key: bool) -> DResult<()> {
        self.gate.before_write("set_calibration", self.inner.as_ref())?;
        self.inner.set_calibration(start, any_key)
    }
    fn open_trigger_test(&self, indices: &[usize]) -> DResult<()> {
        self.inner.open_trigger_test(indices)
    }
    fn close_trigger_test(&self) -> DResult<()> {
        self.inner.close_trigger_test()
    }
    fn poll_travel(&self, out: &mut Vec<(usize, f64)>) -> DResult<bool> {
        self.inner.poll_travel(out)
    }
    fn poll_raw(&self, out: &mut Vec<Vec<u8>>) -> DResult<bool> {
        self.inner.poll_raw(out)
    }
    fn poll_calibration(&self, out: &mut Vec<CalibFrame>) -> DResult<bool> {
        self.inner.poll_calibration(out)
    }
    fn set_gamepad_mode(&self, on: bool) -> DResult<()> {
        self.gate.before_write("set_gamepad_mode", self.inner.as_ref())?;
        self.inner.set_gamepad_mode(on)
    }
    fn send_raw(&self, report: &[u8]) -> DResult<()> {
        self.gate.before_write("send_raw", self.inner.as_ref())?;
        self.inner.send_raw(report)
    }

    // ---- macros ----
    fn macro_slots(&self) -> usize {
        self.inner.macro_slots()
    }
    fn list_macros(&self) -> DResult<BTreeMap<usize, MacroSlot>> {
        self.inner.list_macros()
    }
    fn read_macro(&self, slot: usize) -> DResult<Option<MacroSlot>> {
        self.inner.read_macro(slot)
    }
    fn write_macro(
        &self,
        slot: usize,
        events: &[proto::MacroEvent],
        play_mode: i64,
        repeat_count: i64,
    ) -> DResult<()> {
        self.gate.before_write("write_macro", self.inner.as_ref())?;
        self.inner.write_macro(slot, events, play_mode, repeat_count)
    }
    fn read_macro_bindings(&self) -> DResult<BTreeMap<usize, u8>> {
        self.inner.read_macro_bindings()
    }
    fn bind_macro(
        &self,
        key_index: usize,
        slot: usize,
        play_mode: Option<i64>,
        repeat_count: Option<i64>,
        ctx: &KeymapCtx,
    ) -> DResult<()> {
        self.gate.before_write("bind_macro", self.inner.as_ref())?;
        self.inner.bind_macro(key_index, slot, play_mode, repeat_count, ctx)
    }
    fn unbind_key(&self, key_index: usize, ctx: &KeymapCtx) -> DResult<()> {
        self.gate.before_write("unbind_key", self.inner.as_ref())?;
        self.inner.unbind_key(key_index, ctx)
    }

    // ---- typing keys ----
    fn apply_typing_keys(
        &self,
        keys: &crate::fn_patch::TypingKeys,
        previous: Option<&crate::fn_patch::FnPatchRecord>,
        ctx: &KeymapCtx,
        persist: &mut dyn FnMut(&crate::fn_patch::FnPatchRecord) -> Result<(), String>,
    ) -> Result<(crate::fn_patch::FnPatchRecord, Vec<u8>), crate::fn_patch::FnPatchError> {
        self.gate
            .before_write("apply_typing_keys", self.inner.as_ref())
            .map_err(|e| crate::fn_patch::FnPatchError::NotPersisted(e.to_string()))?;
        self.inner.apply_typing_keys(keys, previous, ctx, persist)
    }
    fn restore_typing_keys(
        &self,
        record: &crate::fn_patch::FnPatchRecord,
        ctx: &KeymapCtx,
    ) -> Result<Vec<u8>, crate::fn_patch::FnPatchError> {
        self.gate
            .before_write("restore_typing_keys", self.inner.as_ref())
            .map_err(|e| crate::fn_patch::FnPatchError::NotPersisted(e.to_string()))?;
        self.inner.restore_typing_keys(record, ctx)
    }

    // ---- original-state backup ----
    fn capture_state(&self, km: &KeyMap) -> Result<crate::backup::DeviceState, crate::backup::CaptureError> {
        self.inner.capture_state(km)
    }
    fn restore_state(
        &self,
        km: &KeyMap,
        ctx: &KeymapCtx,
        target: &crate::backup::DeviceState,
        persist_safety: &mut dyn FnMut(&crate::backup::DeviceState) -> Result<(), String>,
    ) -> Result<crate::backup::RestoreReport, crate::backup::RestoreError> {
        self.gate
            .before_write("restore_state", self.inner.as_ref())
            .map_err(|e| crate::backup::RestoreError::NotPersisted(e.to_string()))?;
        self.inner.restore_state(km, ctx, target, persist_safety)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::{DriverError, Inert};
    use std::collections::{BTreeSet, HashMap};
    use std::sync::Mutex;

    struct CountGate {
        calls: Mutex<Vec<&'static str>>,
        refuse: bool,
    }

    impl CountGate {
        fn new(refuse: bool) -> Arc<Self> {
            Arc::new(Self { calls: Mutex::new(Vec::new()), refuse })
        }
        fn calls(&self) -> Vec<&'static str> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl WriteGate for CountGate {
        fn before_write(&self, what: &'static str, _inner: &dyn Driver) -> DResult<()> {
            self.calls.lock().unwrap().push(what);
            if self.refuse {
                Err(DriverError::Failed("refused".into()))
            } else {
                Ok(())
            }
        }
    }

    fn guarded(gate: &Arc<CountGate>) -> Guarded {
        let inner: Arc<dyn Driver> =
            Arc::new(Inert::new("t", Box::new(crate::link::MockLink::new(|_| vec![]))));
        Guarded::new(inner, gate.clone())
    }

    fn is_refused<T>(r: DResult<T>) -> bool {
        matches!(r, Err(DriverError::Failed(m)) if m == "refused")
    }

    fn method_names(src: &str) -> Vec<String> {
        src.lines()
            .filter_map(|l| l.strip_prefix("    fn "))
            .filter(|rest| !rest.starts_with(' '))
            .map(|rest| rest.split(|c| c == '(' || c == '<').next().unwrap_or("").to_string())
            .collect()
    }

    #[test]
    fn every_trait_method_is_forwarded() {
        let driver_src = include_str!("driver.rs");
        let start = driver_src.find("pub trait Driver").expect("trait Driver in driver.rs");
        let end = driver_src
            .find("/// A registered board with no decoded protocol")
            .expect("end marker in driver.rs");
        let names = method_names(&driver_src[start..end]);
        assert!(names.len() > 40, "parser found only {} methods: {names:?}", names.len());

        let own = include_str!("guarded.rs");
        let istart = own.find("impl Driver for Guarded").expect("impl in guarded.rs");
        let iend = istart + own[istart..].find("#[cfg(test)]").expect("test module marker");
        let imp = &own[istart..iend];
        let missing: Vec<&String> = names.iter().filter(|n| !imp.contains(&format!("fn {n}("))).collect();
        assert!(missing.is_empty(), "Guarded does not forward: {missing:?}");
    }

    #[test]
    fn gate_is_asked_before_writes_only() {
        let gate = CountGate::new(true);
        let g = guarded(&gate);
        let err = g.set_lighting(&proto::Light::default()).unwrap_err();
        assert_eq!(err.to_string(), "refused");
        assert_eq!(gate.calls(), vec!["set_lighting"]);

        let gate = CountGate::new(false);
        let g = guarded(&gate);
        let err = g.set_lighting(&proto::Light::default()).unwrap_err();
        assert!(matches!(err, DriverError::Unsupported(_)), "inner not reached: {err}");
        assert_eq!(gate.calls(), vec!["set_lighting"]);

        let gate = CountGate::new(true);
        let g = guarded(&gate);
        assert!(matches!(g.read_paint(), Err(DriverError::Unsupported(_))));
        assert!(matches!(g.list_macros(), Err(DriverError::Unsupported(_))));
        assert!(matches!(g.device_info(), Err(DriverError::Unsupported(_))));
        assert!(g.end_host_stream().is_ok());
        assert!(gate.calls().is_empty());
    }

    #[test]
    fn gated_list_matches_the_task() {
        let gate = CountGate::new(true);
        let g = guarded(&gate);
        let ctx = KeymapCtx::default();
        let map_rgb: BTreeMap<i64, [i64; 3]> = BTreeMap::new();
        let map_db: BTreeMap<usize, (i64, i64)> = BTreeMap::new();
        let map_sw: BTreeMap<usize, i64> = BTreeMap::new();
        let paint = Paint { active: 0, slot0: vec![], slot1: vec![] };

        assert!(is_refused(g.set_lighting(&proto::Light::default())));
        assert!(is_refused(g.set_per_key_rgb(&map_rgb, 0, 0)));
        assert!(is_refused(g.begin_host_stream()));
        assert!(is_refused(g.stream_frame(&map_rgb, false)));
        assert!(is_refused(g.set_actuation(&[], 0, 1.0, None, None)));
        assert!(is_refused(g.set_deadband(&map_db, 0.0, 0.0)));
        assert!(is_refused(g.set_switch(&map_sw)));
        assert!(is_refused(g.set_poll_rate(0)));
        assert!(is_refused(g.write_keymap(&ctx, &[])));
        assert!(is_refused(g.set_socd(&[])));
        assert!(is_refused(g.set_socd_keyed(&[])));
        assert!(is_refused(g.set_key_remap(0, 0, 0)));
        assert!(is_refused(g.set_advanced_socd(0, 0, 0, 0, 0)));
        assert!(is_refused(g.set_advanced_rs(0, 0, 0, 0)));
        assert!(is_refused(g.set_advanced_mt(0, 0, 0, 0)));
        assert!(is_refused(g.set_advanced_tgl(0, 0)));
        assert!(is_refused(g.clear_advanced_key(0)));
        assert!(is_refused(g.set_calibration(true, false)));
        assert!(is_refused(g.set_gamepad_mode(true)));
        assert!(is_refused(g.send_raw(&[])));
        assert!(is_refused(g.write_macro(0, &[], 0, 0)));
        assert!(is_refused(g.bind_macro(0, 0, None, None, &ctx)));
        assert!(is_refused(g.unbind_key(0, &ctx)));
        assert!(is_refused(g.write_paint(&paint)));

        let keys = crate::fn_patch::TypingKeys {
            toggle: crate::fn_patch::FnBinding { index: 1, hid: 4 },
            stats: crate::fn_patch::FnBinding { index: 2, hid: 5 },
        };
        let mut persisted = false;
        let r = g.apply_typing_keys(&keys, None, &ctx, &mut |_| {
            persisted = true;
            Ok(())
        });
        assert!(r.is_err());
        assert!(!persisted);

        let record = crate::fn_patch::FnPatchRecord { version: 1, entries: vec![] };
        assert!(g.restore_typing_keys(&record, &ctx).is_err());

        let km = KeyMap {
            keys: vec![],
            layer_indices: BTreeSet::new(),
            code_of_index: BTreeMap::new(),
            index_of_code: HashMap::new(),
        };
        let target = crate::backup::DeviceState::new("t");
        assert!(g.restore_state(&km, &ctx, &target, &mut |_| Ok(())).is_err());

        assert_eq!(
            gate.calls(),
            vec![
                "set_lighting",
                "set_per_key_rgb",
                "begin_host_stream",
                "stream_frame",
                "set_actuation",
                "set_deadband",
                "set_switch",
                "set_poll_rate",
                "write_keymap",
                "set_socd",
                "set_socd_keyed",
                "set_key_remap",
                "set_advanced_socd",
                "set_advanced_rs",
                "set_advanced_mt",
                "set_advanced_tgl",
                "clear_advanced_key",
                "set_calibration",
                "set_gamepad_mode",
                "send_raw",
                "write_macro",
                "bind_macro",
                "unbind_key",
                "write_paint",
                "apply_typing_keys",
                "restore_typing_keys",
                "restore_state",
            ]
        );
        assert_eq!(gate.calls().len(), 27);

        let before = gate.calls().len();
        let _ = g.capture_state(&km);
        assert_eq!(gate.calls().len(), before, "capture_state must not ask the gate");
    }
}
