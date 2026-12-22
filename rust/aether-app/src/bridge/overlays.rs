//! Status on keys (`overlays.py`: CPU / RAM / GPU bars, Pomodoro, flash) and
//! the music visualizer's capture (app_web.py `_ov_attach`, `_ov_follow`,
//! `get_overlays`, `set_overlay`, `flash`, `_overlay_sync`, `_music_attach`,
//! `music_status`).
//!
//! The layer is composited by the effect engine onto whatever it streams.
//! Over firmware lighting the engine runs as a "carrier" (lighting.rs) that
//! reproduces it, and the firmware lighting is re-sent once the last overlay
//! goes off. Only the Aether-owned `overlays` settings key is ever written.

use super::session::{LastLight, Session};
use super::*;
use aether_effects::overlays::{self as ov, GpuInfo, OverlayManager, SensorSource};
use aether_host::sensors::{GpuProbe, SamplerThread, SystemSensors};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

pub(crate) const METHODS: &[&str] = &["get_overlays", "set_overlay", "flash", "music_status"];

const SAMPLE_EVERY: Duration = Duration::from_secs(1);

/// The OS sensors the overlay manager starts with.
pub struct HostSensors {
    pub src: Box<dyn SensorSource + Send>,
    pub cpu_ok: bool,
    pub ram_ok: bool,
    pub gpu: GpuInfo,
}

impl HostSensors {
    /// CPU / RAM from the OS, GPU from nvidia-smi when it is on PATH.
    pub fn system() -> Self {
        let mut s = SystemSensors::new(Some(GpuProbe::detect()));
        let (cpu_ok, ram_ok) = s.probe_ok();
        let gpu = s.gpu_info();
        Self { src: Box::new(s), cpu_ok, ram_ok, gpu }
    }
}

/// One board's overlay manager and its sampler thread (runs only while a
/// sensor overlay is on and the keyboard is open).
pub(crate) struct OvState {
    pub mgr: OverlayManager,
    pub sampler: SamplerThread,
    /// The GPU probe's state as the sampler thread last saw it (`GpuWatch`).
    pub(crate) gpu_live: Arc<StdMutex<GpuInfo>>,
}

/// Wraps the sampler's sensor source and mirrors the GPU probe's availability: Python's
/// `OverlayManager.availability` reads `GpuProbe.available` live, while the Rust manager holds a
/// copy. `GpuProbe` switches itself off after `MAX_FAILS` empty reads in a row; this applies
/// the same rule to what `gpu_load` returns, so the manager can be refreshed from `gpu_live`.
struct GpuWatch {
    inner: Box<dyn SensorSource + Send>,
    live: Arc<StdMutex<GpuInfo>>,
    fails: u32,
}

impl SensorSource for GpuWatch {
    fn cpu_counters(&mut self) -> Option<(u64, u64)> {
        self.inner.cpu_counters()
    }
    fn memory_load(&mut self) -> Option<f64> {
        self.inner.memory_load()
    }
    fn gpu_load(&mut self) -> Option<f64> {
        let v = self.inner.gpu_load();
        let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
        if live.available {
            self.fails = if v.is_some() { 0 } else { self.fails + 1 };
            if self.fails >= GpuProbe::MAX_FAILS {
                *live = GpuInfo { available: false, reason: Some("nvidia-smi is not answering".into()) };
            }
        }
        v
    }
}

impl OvState {
    /// Pull the probe's current state into the manager (before it answers).
    fn refresh_gpu(&mut self) {
        let live = self.gpu_live.lock().unwrap_or_else(|e| e.into_inner()).clone();
        self.mgr.set_gpu(live);
    }

    fn follow_sampler(&self) {
        if self.mgr.layer.any_sensor_enabled() {
            self.sampler.start();
        } else {
            self.sampler.stop();
        }
    }
}

impl Drop for OvState {
    fn drop(&mut self) {
        self.sampler.stop();
    }
}

fn valid_pid(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .filter(|p| !p.is_empty() && p.chars().count() <= ov::MAX_PROFILE_ID)
        .map(str::to_string)
}

impl Bridge {
    pub(crate) fn call_overlays(&self, method: &str, a: &[Value]) -> Option<Value> {
        Some(match method {
            "get_overlays" => self.get_overlays(),
            "set_overlay" => {
                let id = match arg(a, 0) {
                    Value::String(t) => t.clone(),
                    v => v.to_string(),
                };
                self.set_overlay(&id, truthy(arg(a, 1)))
            }
            "flash" => self.flash(arg(a, 0), a.get(1)),
            "music_status" => self.music.status(),
            _ => return None,
        })
    }

    fn ov_lock(&self) -> MutexGuard<'_, Option<OvState>> {
        self.ov.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `_ov_attach` + `_music_attach`: (re)build the overlay manager for the
    /// board's key map and engine, and hand the engine the music source.
    /// Called from `bind_board` with the session locked, after the engine.
    pub(crate) fn ov_attach(&self, s: &mut Session) {
        let old = self.ov_lock().take();
        let typing = if s.typing_on {
            old.as_ref().and_then(|st| st.mgr.layer.typing())
        } else {
            None
        };
        let calm = old.as_ref().map(|st| st.mgr.layer.calm_level());
        drop(old); // stops its sampler
        s.carrier_on = false;
        let Some(km) = s.km.clone() else { return };
        if self.fx_lock().is_none() {
            return;
        }
        // The slow part (PATH scan for nvidia-smi, OS probes, settings I/O, the sampler's
        // thread) runs without `fx`, which `get_light_frame` polls; the engine is touched
        // only for the hooks below.
        let codes: BTreeMap<String, usize> = km.index_of_code.iter().map(|(c, &i)| (c.clone(), i)).collect();
        let sensors = self.hw.sensors();
        let gpu_live = Arc::new(StdMutex::new(sensors.gpu.clone()));
        let src = GpuWatch { inner: sensors.src, live: gpu_live.clone(), fails: 0 };
        let mut mgr = OverlayManager::new(
            ov::rows_from_codes(&codes),
            km.indices(),
            self.load_settings_value().unwrap_or_else(|| json!({})),
            sensors.cpu_ok,
            sensors.ram_ok,
            sensors.gpu,
        );
        let open = self.connected.clone();
        let sampler = SamplerThread::new(mgr.layer.clone(), Box::new(src),
                                         Some(Box::new(move || open.load(Ordering::SeqCst))), SAMPLE_EVERY);
        mgr.follow_profile(&self.ov_profile_id(), aether_effects::now_s());
        mgr.layer.set_typing(typing);
        mgr.layer.set_calm_level(calm.unwrap_or(1.0));
        let st = OvState { mgr, sampler, gpu_live };
        st.follow_sampler();
        {
            let fx = self.fx_lock();
            let Some(engine) = fx.as_ref() else { return };
            engine.set_music_source(Some(self.music.shared().clone()));
            engine.set_music_power_hook(Some(self.music.power_hook()));
            engine.set_overlay(Some(st.mgr.layer.hook()));
        }
        *self.ov_lock() = Some(st);
    }

    fn ov_profile_id(&self) -> String {
        if let Some(p) = self.ov_profile.lock().unwrap().clone() {
            return p;
        }
        valid_pid(self.load_settings_value().as_ref().and_then(|v| v.get("activeProfile")))
            .unwrap_or_else(|| "p1".into())
    }

    /// `_ov_follow`: overlays are per profile; `games_sync` calls this first
    /// with the UI's `{activeProfile, profiles, handledSeq}`. Never fails.
    pub(crate) fn ov_follow(&self, state: &Value) {
        let Some(pid) = valid_pid(state.get("activeProfile")) else { return };
        {
            let mut cur = self.ov_profile.lock().unwrap();
            if cur.as_deref() == Some(pid.as_str()) {
                return;
            }
            *cur = Some(pid.clone());
        }
        let mut s = self.sess();
        {
            let mut g = self.ov_lock();
            let Some(st) = g.as_mut() else { return };
            st.mgr.follow_profile(&pid, aether_effects::now_s());
            st.follow_sampler();
        }
        self.overlay_sync(&mut s);
    }

    /// `_ov_supported`: a manager, an engine, a driver that streams per-key
    /// frames, and a board whose registry does not forbid the host engine.
    /// Offline, Python still has the driver object (a `NullDriver` for the boards
    /// without one); here the board's protocol stands in for it: only the protocols
    /// whose driver streams host frames count (the `hostEngine: false` rule below
    /// still applies, e.g. to the MINI 60 dongle).
    pub(crate) fn ov_supported(&self, s: &Session, have_mgr: bool) -> bool {
        if !have_mgr || self.fx_lock().is_none() {
            return false;
        }
        let streams = match &s.drv {
            Some(d) => d.supports("host_effects"),
            None => matches!(
                s.board.protocol.as_deref(),
                Some("protocol" | "protocol_mini60" | "protocol_magnet")
            ),
        };
        let allowed = s.board.lighting.as_ref()
            .and_then(|l| l.get("hostEngine"))
            .map_or(true, |v| v != &Value::Bool(false));
        streams && allowed
    }

    /// `_overlay_active`: overlays on and drawable.
    pub(crate) fn overlay_active(&self, s: &Session) -> bool {
        let on = self.ov_lock().as_ref().is_some_and(|st| st.mgr.any_on());
        on && self.ov_supported(s, true)
    }

    /// `_overlay_sync`: overlays on and nothing streaming -> start the
    /// carrier; every overlay off while the carrier runs -> stop it and give
    /// the firmware lighting back. A host effect the UI started is untouched.
    pub(crate) fn overlay_sync(&self, s: &mut Session) {
        if self.ov_lock().is_none() {
            return;
        }
        if self.overlay_active(s) {
            let running = self.fx_lock().as_ref().is_some_and(|e| e.is_running());
            if !running && s.drv.is_some() {
                if let Err(e) = self.carrier_start(s) {
                    eprintln!("aether-he: overlay carrier sync failed: {}", e["error"]);
                }
            }
        } else if s.carrier_on {
            self.carrier_stop(s);
        }
    }

    /// The typing mode's colours as the overlay layer holds them (`None` = off).
    pub(crate) fn typing_layer(&self) -> Option<BTreeMap<usize, aether_effects::Rgb>> {
        self.ov_lock().as_ref().and_then(|st| st.mgr.layer.typing())
    }

    pub(crate) fn set_typing_layer(&self, keys: Option<BTreeMap<usize, aether_effects::Rgb>>) {
        if let Some(st) = self.ov_lock().as_ref() {
            st.mgr.layer.set_typing(keys);
        }
    }

    /// How much of the typing mode's calm white shows (0 to 1: the user's brightness).
    pub(crate) fn set_typing_calm(&self, level: f64) {
        if let Some(st) = self.ov_lock().as_ref() {
            st.mgr.layer.set_calm_level(level);
        }
    }

    /// Join the typing carrier before restoring paint so no later frame can
    /// overwrite the restored table. Other overlays can resume after restore.
    pub(crate) fn park_typing_carrier(&self, s: &mut Session, restoring_paint: bool) -> bool {
        self.set_typing_layer(None);
        let stop = s.carrier_on && (restoring_paint || !self.overlay_active(s));
        if stop {
            self.stop_engine(s);
        }
        stop
    }

    pub(crate) fn sync_after_typing(&self, s: &mut Session, restore_light: bool,
                                     restored_paint: bool) -> Result<(), Value> {
        let running = self.fx_lock().as_ref().is_some_and(|e| e.is_running());
        let overlays = self.overlay_active(s);
        if restore_light && !running && !overlays {
            let driver = self.need_drv(s)?;
            let result = match s.light_src.clone() {
                Some(LastLight::Light(light)) => driver.set_lighting(&light),
                Some(LastLight::Custom { brightness, speed, .. }) if restored_paint => {
                    // Cmd 9 already restored both the table and its slot selection.
                    driver.set_lighting(&aether_protocol::Light {
                        mode: aether_protocol::light_mode::CUSTOM.into(),
                        fg: [255; 3], brightness, speed, ..Default::default()
                    })
                }
                Some(LastLight::Custom { colors, brightness, speed }) => {
                    driver.set_per_key_rgb(&colors, brightness, speed)
                }
                None => Ok(()),
            };
            result.map_err(|e| self.op_fail(s, e))?;
        }
        if overlays && !running {
            self.carrier_start(s)?;
        }
        self.overlay_sync(s);
        Ok(())
    }

    pub(crate) fn get_overlays(&self) -> Value {
        let s = self.sess();
        let mut g = self.ov_lock();
        match g.as_mut() {
            Some(st) if self.ov_supported(&s, true) => {
                st.refresh_gpu();
                let mut v = st.mgr.status(aether_effects::now_s());
                v["ok"] = json!(true);
                v["supported"] = json!(true);
                v
            }
            _ => json!({"ok": true, "supported": false, "overlays": [],
                        "pomodoro": {"phase": null, "remaining_s": null}}),
        }
    }

    pub(crate) fn set_overlay(&self, id: &str, on: bool) -> Value {
        let mut s = self.sess();
        let res = {
            let mut g = self.ov_lock();
            let have = g.is_some();
            if !self.ov_supported(&s, have) {
                return fail("status on keys needs a board with host effects");
            }
            let st = g.as_mut().unwrap();
            st.refresh_gpu();
            let res = st.mgr.set(id, on, aether_effects::now_s());
            if res["ok"] != true {
                return res;
            }
            st.follow_sampler();
            // Persist only the overlays block (the UI never writes it).
            if let Some(block) = st.mgr.settings().get(ov::PREFS_KEY) {
                let mut patch = Map::new();
                patch.insert(ov::PREFS_KEY.into(), block.clone());
                if let Err(e) = self.save_patch(patch) {
                    eprintln!("aether-he: could not save the overlays: {e}");
                }
            }
            res
        };
        self.overlay_sync(&mut s);
        json!({"ok": true, "id": res["id"], "on": res["on"]})
    }

    /// flash([r, g, b], ms=600): needs the host engine to be streaming.
    pub(crate) fn flash(&self, color: &Value, ms: Option<&Value>) -> Value {
        let Some(c) = color.as_array().filter(|c| c.len() >= 3) else {
            return fail("color must be [r, g, b]");
        };
        let mut rgb = [0u8; 3];
        for (i, v) in c.iter().take(3).enumerate() {
            match v.as_f64() {
                Some(x) => rgb[i] = x.trunc().clamp(0.0, 255.0) as u8,
                None => return fail(format!("bad flash arguments: invalid color component {v}")),
            }
        }
        let ms = match ms.filter(|v| !v.is_null()) {
            None => 600,
            Some(v) => match v.as_f64() {
                Some(x) => x.trunc() as i64,
                None => return fail(format!("bad flash arguments: invalid ms {v}")),
            },
        };
        let s = self.sess();
        let g = self.ov_lock();
        let running = self.fx_lock().as_ref().is_some_and(|e| e.is_running());
        match g.as_ref() {
            Some(st) if running && self.ov_supported(&s, true) => {
                st.mgr.layer.flash(rgb, ms);
                ok()
            }
            _ => fail("flash needs a host effect or a status overlay running"),
        }
    }

    /// main(): stop the sampler and the audio capture on the way out.
    pub fn stop_overlays(&self) {
        drop(self.ov_lock().take());
        self.music.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(Vec<Option<f64>>);
    impl SensorSource for Fake {
        fn cpu_counters(&mut self) -> Option<(u64, u64)> {
            None
        }
        fn memory_load(&mut self) -> Option<f64> {
            None
        }
        fn gpu_load(&mut self) -> Option<f64> {
            if self.0.is_empty() { None } else { self.0.remove(0) }
        }
    }

    #[test]
    fn the_gpu_watch_switches_off_after_three_empty_reads_in_a_row_like_the_probe() {
        let live = Arc::new(StdMutex::new(GpuInfo { available: true, reason: None }));
        let mut w = GpuWatch {
            inner: Box::new(Fake(vec![None, None, Some(0.5), None, None, None, Some(0.9)])),
            live: live.clone(),
            fails: 0,
        };
        let on = || live.lock().unwrap().available;
        w.gpu_load();
        w.gpu_load();
        assert!(on(), "two failures are tolerated");
        assert_eq!(w.gpu_load(), Some(0.5));
        w.gpu_load();
        w.gpu_load();
        assert!(on(), "a success reset the count");
        w.gpu_load();
        let l = live.lock().unwrap().clone();
        assert_eq!((l.available, l.reason.as_deref()), (false, Some("nvidia-smi is not answering")));
        // Like the probe, it stays off for the session.
        w.gpu_load();
        assert!(!live.lock().unwrap().available);
    }
}
