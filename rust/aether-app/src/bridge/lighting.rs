//! Firmware lighting and the host-driven per-key effect engine (app_web.py
//! "lighting", "host-driven multi-color effects", the overlay carrier).

use super::session::{LastLight, Session};
use super::*;
use aether_effects::{Rgb, ZoneSpec, PRESS_REACTIVE};

fn palette(v: &Value) -> Vec<Rgb> {
    v.as_array()
        .map(|a| a.iter().filter(|p| truthy(p)).filter_map(rgb_of).map(rgb8).collect())
        .unwrap_or_default()
}

fn bg_of(v: &Value) -> Rgb {
    rgb_of(v).map(rgb8).unwrap_or([0, 0, 0])
}

impl Bridge {
    /// set_light(mode, r, g, b, brightness=4, speed=4, bg_r=0, bg_g=0, bg_b=0,
    ///           direction=0, power_on=True, full_color=0)
    pub(crate) fn set_light(&self, a: &[Value]) -> Value {
        let light = aether_protocol::Light {
            mode: int(a, 0, 0),
            fg: [int(a, 1, 0), int(a, 2, 0), int(a, 3, 0)],
            brightness: int(a, 4, 4),
            speed: int(a, 5, 4),
            bg: [int(a, 6, 0), int(a, 7, 0), int(a, 8, 0)],
            direction: int(a, 9, 0),
            power_on: boolean(a, 10, true),
            full_color: int(a, 11, 0),
            side: false,
        };
        let mut s = self.sess();
        s.light_src = Some(LastLight::Light(light.clone()));
        self.typing_calm_refresh(&s);
        if self.overlay_active(&s) {
            let started = self.carrier_start(&mut s);
            // Again: the carrier has replaced an effect that was running, which had counted as lighting being on.
            self.typing_calm_refresh(&s);
            return match started {
                Ok(()) => ok(),
                Err(e) => e,
            };
        }
        let d = match self.need_drv(&s) { Ok(d) => d, Err(e) => return e };
        match d.set_lighting(&light) {
            Ok(()) => ok(),
            Err(e) => self.op_fail(&mut s, e),
        }
    }

    /// set_custom_colors({design_code: [r, g, b]}, brightness=4, speed=4)
    pub(crate) fn set_custom_colors(&self, a: &[Value]) -> Value {
        let mut s = self.sess();
        let Some(km) = s.km.clone() else { return fail("no keymap") };
        let mut colors = BTreeMap::new();
        if let Some(m) = arg(a, 0).as_object() {
            for (code, rgb) in m {
                if let (Some(&idx), Some(c)) = (km.index_of_code.get(code), rgb_of(rgb)) {
                    colors.insert(idx as i64, c);
                }
            }
        }
        if colors.is_empty() {
            return fail("no colors");
        }
        let (b, sp) = (int(a, 1, 4), int(a, 2, 4));
        let n = colors.len();
        s.light_src = Some(LastLight::Custom { colors: colors.clone(), brightness: b, speed: sp });
        if s.typing_on {
            s.typing_paint_dirty = true;
        }
        self.typing_calm_refresh(&s);
        if self.overlay_active(&s) {
            return match self.carrier_start(&mut s) {
                Ok(()) => json!({"ok": true, "keys": n}),
                Err(e) => e,
            };
        }
        let d = match self.need_drv(&s) { Ok(d) => d, Err(e) => return e };
        match d.set_per_key_rgb(&colors, b, sp) {
            Ok(()) => json!({"ok": true, "keys": n}),
            Err(e) => self.op_fail(&mut s, e),
        }
    }

    /// Press-reactive effects need live travel: claim the reader and give the
    /// engine a depth source that follows whichever reader is current.
    fn ensure_reactive(&self, s: &mut Session, modes: &[&str]) {
        let reactive = modes.iter().any(|m| PRESS_REACTIVE.contains(m));
        let fx = self.fx_lock();
        let Some(engine) = fx.as_ref() else { return };
        if reactive {
            drop(fx);
            self.acquire_reader(s, "reactive");
            let fx = self.fx_lock();
            let Some(engine) = fx.as_ref() else { return };
            let slot = self.depth.clone();
            engine.set_depth_source(Some(Box::new(move || {
                slot.read().unwrap().as_ref().map(|f| f()).unwrap_or_default()
            })));
            let act = s.act_mm.clone();
            engine.set_actuation_source(Some(Box::new(move || act.lock().unwrap().clone())));
        } else {
            engine.set_depth_source(None);
            engine.set_actuation_source(None);
            drop(fx);
            self.release_reader(s, "reactive");
        }
    }

    /// start_multicolor(pattern, colors, bg=(0,0,0), brightness=80, speed=60,
    ///                  direction=0, orient="v")
    pub(crate) fn start_multicolor(&self, a: &[Value]) -> Value {
        let mut s = self.sess();
        if self.fx_lock().is_none() {
            return fail("no keymap");
        }
        let d = match self.need_drv(&s) { Ok(d) => d, Err(e) => return e };
        let pattern = match arg(a, 0) {
            Value::String(p) => p.clone(),
            v => v.to_string(),
        };
        let mut pal = palette(arg(a, 1));
        if pal.is_empty() {
            pal.push([255, 255, 255]);
        }
        let bg = bg_of(arg(a, 2));
        if let Err(e) = d.begin_host_stream() {
            return self.op_fail(&mut s, e);
        }
        self.ensure_reactive(&mut s, &[pattern.as_str()]);
        let orient = a.get(6).and_then(Value::as_str).unwrap_or("v").to_string();
        let (speed, bright, dir) = (float(a, 4, 60.0) / 100.0, float(a, 3, 80.0) / 100.0, int(a, 5, 0));
        if self.engine_op(|e| e.start(&pattern, &pal, bg, speed, bright, dir, &orient)).is_none() {
            return fail("no keymap");
        }
        s.carrier_on = false;
        self.typing_calm_refresh(&s);
        let keys = s.km.as_ref().map(|k| k.keys.len()).unwrap_or(0);
        json!({"ok": true, "keys": keys})
    }

    /// start_zones([{codes, mode, colors, bg, brightness, speed, direction, orient}])
    pub(crate) fn start_zones(&self, zones: &Value) -> Value {
        let mut s = self.sess();
        let Some(km) = s.km.clone() else { return fail("no keymap") };
        let mut norm = Vec::new();
        for z in zones.as_array().into_iter().flatten() {
            let idxs: Vec<usize> = codes(z.get("codes").unwrap_or(&Value::Null))
                .iter()
                .filter_map(|c| km.index_of_code.get(c).copied())
                .collect();
            if idxs.is_empty() {
                continue;
            }
            let get = |k: &str| z.get(k).unwrap_or(&Value::Null);
            let mut pal = palette(get("colors"));
            if pal.is_empty() {
                pal.push([255, 255, 255]);
            }
            norm.push(ZoneSpec {
                indices: idxs,
                mode: match get("mode") {
                    Value::Null => "wave".into(),
                    Value::String(m) => m.clone(),
                    v => v.to_string(),
                },
                palette: pal,
                bg: bg_of(get("bg")),
                speed: float_v(get("speed"), 60.0) / 100.0,
                bright: float_v(get("brightness"), 80.0) / 100.0,
                direction: int_v(get("direction"), 0),
                orient: get("orient").as_str().unwrap_or("v").to_string(),
            });
        }
        if norm.is_empty() {
            return fail("no zones");
        }
        let d = match self.need_drv(&s) { Ok(d) => d, Err(e) => return e };
        if let Err(e) = d.begin_host_stream() {
            return self.op_fail(&mut s, e);
        }
        let modes: Vec<String> = norm.iter().map(|z| z.mode.clone()).collect();
        let mrefs: Vec<&str> = modes.iter().map(String::as_str).collect();
        self.ensure_reactive(&mut s, &mrefs);
        let gbg = norm[0].bg;
        let n = norm.len();
        if self.engine_op(|e| e.start_zones(&norm, gbg, BTreeMap::new())).is_none() {
            return fail("no keymap");
        }
        s.carrier_on = false;
        self.typing_calm_refresh(&s);
        json!({"ok": true, "zones": n})
    }

    /// Stop the engine and hand the LEDs back (`end_host_stream`).
    pub(crate) fn stop_engine(&self, s: &mut Session) {
        s.carrier_on = false;
        let stopped = self.engine_op(|e| {
            let was = e.is_running();
            if was {
                e.stop();
            }
            was
        });
        if stopped == Some(true) {
            if let Some(d) = &s.drv {
                let _ = d.end_host_stream();
            }
        }
    }

    /// Run `f` on the engine WITHOUT holding `fx`: the engine's start / stop join its thread
    /// (up to 0.5 s), and `get_light_frame` polls `fx` at UI frame rate. The engine is taken
    /// out for the call, so `get_light_frame` answers `{}` meanwhile; every caller holds the
    /// session lock, so nothing else starts or stops the engine in that window. `None` = no
    /// engine.
    pub(crate) fn engine_op<R>(&self, f: impl FnOnce(&mut aether_effects::engine::Engine) -> R) -> Option<R> {
        let mut e = self.fx_lock().take()?;
        let r = f(&mut e);
        *self.fx_lock() = Some(e);
        Some(r)
    }

    pub(crate) fn stop_multicolor(&self) -> Value {
        let mut s = self.sess();
        self.stop_engine(&mut s);
        self.typing_calm_refresh(&s);
        ok()
    }

    /// The current per-key effect frame by design code (the in-app keyboard
    /// mirrors it). `{}` when no host effect is running.
    pub(crate) fn get_light_frame(&self) -> Value {
        let frame = {
            let fx = self.fx_lock();
            match fx.as_ref().filter(|e| e.is_running()) {
                Some(e) => e.last_frame(),
                None => return json!({}),
            }
        };
        let Some(km) = self.km() else { return json!({}) };
        let mut out = Map::new();
        for (idx, rgb) in frame {
            if let Some(c) = km.code_of(idx) {
                out.insert(c.to_string(), json!(rgb));
            }
        }
        Value::Object(out)
    }

    /// Stream a host rendering of the last firmware lighting (black when none)
    /// so the overlay layer has something to sit on.
    ///
    /// Like Python's `_carrier_start`, a driver failure reaches the caller: `not connected` with
    /// no driver, `op_fail` (drops a dead link) when `begin_host_stream` fails.
    pub(crate) fn carrier_start(&self, s: &mut Session) -> Result<(), Value> {
        let Some(d) = s.drv.clone() else { return Err(fail("not connected")) };
        let src = s.light_src.as_ref().map(LastLight::carrier_src);
        let bmax = s.board.lighting_i64("brightnessMax", 4).max(1) as f64;
        if self.fx_lock().is_none() {
            return Err(fail("no keymap"));
        }
        let plan = aether_effects::overlays::carrier_plan(src.as_ref(),
            &s.km.as_ref().map(|k| k.indices()).unwrap_or_default(), bmax);
        // HID I/O before the engine is touched, and without `fx`.
        if let Err(e) = d.begin_host_stream() {
            return Err(self.op_fail(s, e));
        }
        let zones: Vec<ZoneSpec> = plan.zones.iter().map(|z| ZoneSpec {
            indices: z.indices.clone(),
            mode: z.mode.clone(),
            palette: z.palette.clone(),
            bg: z.bg,
            speed: z.speed,
            bright: z.bright,
            direction: z.direction,
            orient: "v".into(),
        }).collect();
        if self.engine_op(|e| e.start_zones(&zones, plan.bg, plan.base)).is_none() {
            return Err(fail("no keymap"));
        }
        s.carrier_on = true;
        Ok(())
    }

    /// Stop the carrier and re-send the firmware lighting the UI last asked for.
    pub(crate) fn carrier_stop(&self, s: &mut Session) {
        s.carrier_on = false;
        let _ = self.engine_op(|e| e.stop());
        let Some(d) = s.drv.clone() else { return };
        let _ = d.end_host_stream();
        let r = match s.light_src.clone() {
            Some(LastLight::Light(l)) => d.set_lighting(&l),
            Some(LastLight::Custom { colors, brightness, speed }) => d.set_per_key_rgb(&colors, brightness, speed),
            None => Ok(()),
        };
        if let Err(e) = r {
            eprintln!("aether-he: carrier release failed: {e}");
        }
    }
}
