//! Actuation / rapid trigger, read-back, dead band, switch profile, key
//! remap, SOCD, the game-profile board apply, gamepad mode and the raw
//! developer console (app_web.py "actuation / trigger" .. "SOCD / PRCS").

use super::session::Session;
use super::*;
use aether_device::{DriverError, KeyMap, KeymapCtx, SocdPair};

/// Trigger MODE bytes the decoded protocols accept (0 fixed, 12/13 rapid trigger).
const TRIGGER_MODES: [i64; 3] = [0, 12, 13];
const UNIT_MM: f64 = 0.01;

/// `_mm_to_raw`: 0.01 mm units, half-even like Python `round`.
pub(crate) fn mm_to_raw(mm: f64) -> i64 {
    ((mm / UNIT_MM).round_ties_even() as i64).max(0)
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round_ties_even() / 100.0
}

/// A validated `apply_profile_to_board` spec (`_board_spec`).
#[derive(Debug, Clone, PartialEq)]
pub struct BoardSpecIn {
    pub actuation: Option<f64>,
    pub mode: i64,
    pub rt_press: Option<f64>,
    pub rt_release: Option<f64>,
    pub socd: Option<Vec<(i64, String, String)>>,
}

impl Bridge {
    pub(crate) fn keymap_ctx(&self, s: &Session) -> Option<KeymapCtx> {
        let km = s.km.as_ref()?;
        let mut ctx = KeymapCtx::from_keymap(km);
        ctx.overrides = s.remaps.clone();
        ctx.fn_layer_raw = s.fn_layer.clone();
        Some(ctx)
    }

    // ---- actuation ----

    pub(crate) fn set_trigger_codes(&self, codes: &[String], travel: f64, press: f64, release: f64,
                                    mode: i64) -> Value {
        let mut s = self.sess();
        if let Err(error) = self.typing_leave_locked(&mut s) { return error; }
        let Some(km) = s.km.clone() else { return fail("no keymap") };
        let idxs = if codes.is_empty() { vec![] } else { km.indices_for_codes(codes) };
        if idxs.is_empty() {
            return fail("no keys");
        }
        if !TRIGGER_MODES.contains(&mode) {
            return fail(format!("invalid trigger mode {mode}"));
        }
        let travel = s.clamp("travelRange", travel);
        let (press, release) = if mode != 0 {
            (s.clamp("rtRange", press), s.clamp("rtRange", release))
        } else {
            (press, release)
        };
        match self.write_trigger(&mut s, &idxs, mode, travel, press, release) {
            Ok(()) => {
                let mut sorted = idxs.clone();
                sorted.sort_unstable();
                json!({"ok": true, "keys": idxs.len(), "idxs": sorted})
            }
            Err(e) => e,
        }
    }

    /// Whole board. Like Python, the mm values are NOT clamped here (the
    /// callers pass clamped values), and with no key map `key_count` keys are used.
    pub(crate) fn set_trigger_all(&self, travel: f64, press: f64, release: f64, key_count: i64,
                                  mode: i64) -> Value {
        let mut s = self.sess();
        if let Err(error) = self.typing_leave_locked(&mut s) { return error; }
        self.trigger_all_locked(&mut s, travel, press, release, key_count, mode)
    }

    fn trigger_all_locked(&self, s: &mut Session, travel: f64, press: f64, release: f64,
                          key_count: i64, mode: i64) -> Value {
        if !TRIGGER_MODES.contains(&mode) {
            return fail(format!("invalid trigger mode {mode}"));
        }
        let idxs = match &s.km {
            Some(km) => km.indices(),
            None => (0..key_count.max(0) as usize).collect(),
        };
        match self.write_trigger(s, &idxs, mode, travel, press, release) {
            Ok(()) => json!({"ok": true, "keys": idxs.len()}),
            Err(e) => e,
        }
    }

    /// One trigger write. Fixed mode passes no RT pair: the driver keeps each
    /// key's stored pair (read-modify-write), as the vendor driver does.
    fn write_trigger(&self, s: &mut Session, idxs: &[usize], mode: i64, travel: f64, press: f64,
                     release: f64) -> Result<(), Value> {
        let d = self.need_drv(s)?;
        if mode == 0 && s.calibrating {
            // Mode 0 reads each key's stored RT pair back first; the
            // calibration reader would eat those replies (Python `_reader_paused`).
            return Err(fail("Calibration in progress - finish it first"));
        }
        let (p, r) = if mode == 0 { (None, None) } else { (Some(press), Some(release)) };
        if let Err(e) = d.set_actuation(idxs, mode as u8, travel, p, r) {
            return Err(self.op_fail(s, e));
        }
        self.note_trigger_write(s, idxs, mode, travel, press, release);
        Ok(())
    }

    /// Read-back of the stored trigger config: `{design_code: mm}` plus each
    /// key's mode and RT pair. A silent keyboard is `no_reply`, never an
    /// empty success.
    pub(crate) fn verify_actuation(&self, wanted: &[String]) -> Value {
        let mut s = self.sess();
        let (Some(km), Some(d)) = (s.km.clone(), s.drv.clone()) else { return fail("not connected") };
        if s.calibrating {
            return fail("Calibration in progress - finish it first");
        }
        let saved = if s.typing_on {
            self.typing_saved_keys()
        } else {
            BTreeMap::new()
        };
        let from_board = saved.is_empty();
        let detail = if from_board {
            match d.read_trigger_detail(&km) {
                // Python's fallback for a driver without trigger detail: travel only.
                Err(DriverError::Unsupported(_)) if d.supports("actuation_read") => {
                    return match d.read_actuation(&km) {
                        Ok(read) => self.travel_read_back(&mut s, &km, &read, wanted),
                        Err(e) => self.op_fail(&mut s, e),
                    };
                }
                Ok(detail) => detail,
                Err(e) => return self.op_fail(&mut s, e),
            }
        } else {
            saved
        };
        if detail.is_empty() {
            return json!({"ok": false, "no_reply": true,
                          "error": "the keyboard did not answer the read-back"});
        }
        if from_board {
            self.note_read_back(&mut s, &detail);
        }
        let want = |c: &str| wanted.is_empty() || wanted.iter().any(|w| w == c);
        let (mut act, mut trig) = (Map::new(), Map::new());
        for (idx, t) in &detail {
            let Some(code) = km.code_of(*idx) else { continue };
            if !want(code) {
                continue;
            }
            act.insert(code.to_string(), json!(t.travel_mm));
            trig.insert(code.to_string(), json!({
                "mode": t.mode, "travel_mm": t.travel_mm,
                "rt_press_mm": t.rt_press_mm, "rt_release_mm": t.rt_release_mm,
            }));
        }
        json!({"ok": true, "actuation_mm": act, "trigger": trig})
    }

    /// Record a travel-only read-back and answer `{design_code: mm}` (no `trigger` block).
    fn travel_read_back(&self, s: &mut Session, km: &KeyMap, read: &BTreeMap<usize, f64>, wanted: &[String])
        -> Value {
        s.note_actuation(read.iter().map(|(&i, &mm)| (i, mm)));
        if let Some(t) = &self.tel {
            if Self::stats_supported_for(true, &s.board, s.drv.as_deref()) && !read.is_empty() {
                t.set_actuation(read.iter().map(|(&i, &mm)| (i as u32, mm)));
            }
        }
        let act: Map<String, Value> = read
            .iter()
            .filter_map(|(&i, &mm)| Some((km.code_of(i)?, mm)))
            .filter(|(c, _)| wanted.is_empty() || wanted.iter().any(|w| w == c))
            .map(|(c, mm)| (c.to_string(), json!(mm)))
            .collect();
        json!({"ok": true, "actuation_mm": act})
    }

    // ---- dead band / switch ----

    pub(crate) fn set_deadband_codes(&self, codes: &[String], top_mm: f64, bottom_mm: f64) -> Value {
        let mut s = self.sess();
        let Some(km) = s.km.clone() else { return fail("no keymap") };
        let idxs = if codes.is_empty() { vec![] } else { km.indices_for_codes(codes) };
        let d = s.drv.clone();
        // Python asks the driver object, which exists offline too: without a
        // handle, answer from the board's protocol (the MINI 60 dead zone is global).
        let scope = match &d {
            Some(d) => d.deadband_scope(),
            None if s.board.protocol.as_deref() == Some("protocol_mini60") => "global",
            None => "per-key",
        };
        if idxs.is_empty() && scope != "global" {
            return fail("no keys");
        }
        let top_mm = s.clamp("deadzoneRange", top_mm);
        let bottom_mm = s.clamp("deadzoneRange", bottom_mm);
        let (top, bottom) = (mm_to_raw(top_mm), mm_to_raw(bottom_mm));
        for &i in &idxs {
            s.deadband.insert(i, (top, bottom));
        }
        let Some(d) = d else { return fail("not connected") };
        if s.calibrating {
            return fail("Calibration in progress - finish it first");
        }
        let table = s.deadband.clone();
        if let Err(e) = d.set_deadband(&table, top_mm, bottom_mm) {
            return self.op_fail(&mut s, e);
        }
        let mut written = idxs.len();
        if scope == "global" && written == 0 {
            written = km.indices().len();
        }
        json!({"ok": true, "keys": written, "scope": scope})
    }

    /// `_resolve_switch_code`: the registry `id` ("hm1") or a raw code, checked
    /// against the active board's declared switches.
    pub(crate) fn resolve_switch_code(&self, s: &Session, switch_id: &Value) -> Result<i64, String> {
        let table = s.board.actuation.as_ref().and_then(|a| a.get("switches")).and_then(Value::as_array);
        let mut by_id = BTreeMap::new();
        let mut known = std::collections::BTreeSet::new();
        for sw in table.into_iter().flatten() {
            let Some(c) = sw.get("code").filter(|c| !c.is_null()) else { continue };
            let c = int_v(c, 0);
            known.insert(c);
            if let Some(id) = sw.get("id").filter(|i| !i.is_null()) {
                by_id.insert(id.as_str().map(str::to_string).unwrap_or_else(|| id.to_string()), c);
            }
        }
        let name = &s.board.name;
        let code = match switch_id {
            Value::String(t) => {
                if let Some(&c) = by_id.get(t.trim()) {
                    return Ok(c);
                }
                t.trim().parse::<i64>().map_err(|_| format!("unknown switch '{t}' for {name}"))?
            }
            Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64))
                .ok_or_else(|| format!("invalid switch id {n}"))?,
            Value::Bool(b) => *b as i64,
            v => return Err(format!("invalid switch id {v}")),
        };
        if !known.is_empty() && !known.contains(&code) {
            return Err(format!("switch code {code} is not declared by {name}"));
        }
        Ok(code)
    }

    pub(crate) fn set_switch_codes(&self, codes: &[String], switch_id: Value) -> Value {
        let mut s = self.sess();
        let Some(km) = s.km.clone() else { return fail("no keymap") };
        let idxs = if codes.is_empty() { km.indices() } else { km.indices_for_codes(codes) };
        if idxs.is_empty() {
            return fail("no keys");
        }
        let code = match self.resolve_switch_code(&s, &switch_id) {
            Ok(c) => c,
            Err(e) => return fail(e),
        };
        let d = match self.need_drv(&s) { Ok(d) => d, Err(e) => return e };
        if s.calibrating {
            return fail("Calibration in progress - finish it first");
        }
        let table: BTreeMap<usize, i64> = idxs.iter().map(|&i| (i, code)).collect();
        if let Err(e) = d.set_switch(&table) {
            return self.op_fail(&mut s, e);
        }
        json!({"ok": true, "keys": idxs.len(), "code": code})
    }

    // ---- remap ----

    fn flush_remaps(&self, s: &mut Session, restore: &[i64]) -> Result<(), Value> {
        let d = self.need_drv(s)?;
        if s.calibrating {
            return Err(fail("Calibration in progress - finish it first"));
        }
        let ctx = self.keymap_ctx(s).ok_or_else(|| fail("no keymap"))?;
        d.write_keymap(&ctx, restore).map_err(|e| self.op_fail(s, e))
    }

    pub(crate) fn set_remap(&self, codes: &[String], target_hid: i64) -> Value {
        let mut s = self.sess();
        let Some(km) = s.km.clone() else { return fail("no keymap") };
        let idxs = if codes.is_empty() { vec![] } else { km.indices_for_codes(codes) };
        if idxs.is_empty() {
            return fail("no keys selected");
        }
        let before = s.remaps.clone();
        for &i in &idxs {
            s.remaps.insert(i as i64, target_hid & 0xFF);
        }
        match self.flush_remaps(&mut s, &[]) {
            Ok(()) => json!({"ok": true, "keys": idxs.len()}),
            // A failed write must not ride along with the next one.
            Err(e) => {
                s.remaps = before;
                e
            }
        }
    }

    pub(crate) fn reset_remap(&self, codes: &[String]) -> Value {
        let mut s = self.sess();
        let Some(km) = s.km.clone() else { return fail("no keymap") };
        let before = s.remaps.clone();
        let restore: Vec<i64> = if codes.is_empty() {
            let r = s.remaps.keys().copied().collect();
            s.remaps.clear();
            r
        } else {
            let r: Vec<i64> = km.indices_for_codes(codes).into_iter().map(|i| i as i64).collect();
            for i in &r {
                s.remaps.remove(i);
            }
            r
        };
        match self.flush_remaps(&mut s, &restore) {
            Ok(()) => ok(),
            Err(e) => {
                s.remaps = before;
                e
            }
        }
    }

    // ---- SOCD ----

    /// `set_socd(pairs)`: `[{model, key1, key2}]` with design codes; `model` is
    /// the vendor's Model NUMBER (1..4), the driver maps it to its wire byte.
    pub(crate) fn set_socd(&self, pairs: &Value) -> Value {
        let mut s = self.sess();
        self.socd_locked(&mut s, pairs)
    }

    fn socd_locked(&self, s: &mut Session, pairs: &Value) -> Value {
        let Some(km) = s.km.clone() else { return fail("no keymap") };
        let Some(list) = pairs.as_array() else { return fail("pairs must be a list") };
        let mut plist = Vec::new();
        let mut key = Vec::new();
        for p in list {
            let (k1, k2) = (p.get("key1"), p.get("key2"));
            let (Some(k1), Some(k2)) = (k1, k2) else {
                return fail(format!("unknown SOCD key: {p}"));
            };
            let k1s = k1.as_str().map(str::to_string).unwrap_or_else(|| k1.to_string());
            let k2s = k2.as_str().map(str::to_string).unwrap_or_else(|| k2.to_string());
            let (h1, h2) = (km.hid_for_code(&k1s), km.hid_for_code(&k2s));
            if h1 == 0 || h2 == 0 {
                return fail(format!("unknown SOCD key: {p}"));
            }
            let model = int_v(p.get("model").unwrap_or(&Value::Null), 0);
            plist.push(SocdPair { model, key1_hid: h1 as i64, key2_hid: h2 as i64 });
            key.push((model, k1s, k2s));
        }
        let d = match self.need_drv(s) { Ok(d) => d, Err(e) => return e };
        if let Err(e) = d.set_socd(&plist) {
            return self.op_fail(s, e);
        }
        s.socd_last = Some(key);
        ok()
    }

    // ---- game-profile board apply ----

    pub(crate) fn board_spec_in(&self, s: &Session, spec: &Value) -> Result<BoardSpecIn, String> {
        let m = spec.as_object().ok_or("profile spec must be an object")?;
        let mut out = BoardSpecIn { actuation: None, mode: 0, rt_press: None, rt_release: None, socd: None };
        if let Some(a) = m.get("actuation").filter(|v| !v.is_null()) {
            let a = float_v(a, f64::NAN);
            if !(a.is_finite() && a > 0.0 && a <= 10.0) {
                return Err("invalid actuation".into());
            }
            out.actuation = Some(round2(s.clamp("travelRange", a)));
            if m.get("rtEnabled").is_some_and(truthy) {
                out.mode = 13;
                let f = |k: &str| float_v(m.get(k).unwrap_or(&json!(0.05)), 0.05);
                out.rt_press = Some(round2(s.clamp("rtRange", f("rtPress"))));
                out.rt_release = Some(round2(s.clamp("rtRange", f("rtRelease"))));
            }
        }
        if let Some(p) = m.get("socd").filter(|v| !v.is_null()) {
            let list = p.as_array().filter(|l| l.len() <= 16).ok_or("invalid SOCD list")?;
            let mut norm = Vec::new();
            for q in list {
                let q = q.as_object().ok_or("invalid SOCD pair")?;
                let k1 = q.get("key1").and_then(Value::as_str);
                let k2 = q.get("key2").and_then(Value::as_str);
                let model = int_v(q.get("model").unwrap_or(&json!(1)), 1);
                match (k1, k2) {
                    (Some(a), Some(b)) if !a.is_empty() && a.len() <= 32 && !b.is_empty()
                        && b.len() <= 32 && (0..=255).contains(&model) =>
                        norm.push((model, a.to_string(), b.to_string())),
                    _ => return Err("invalid SOCD pair".into()),
                }
            }
            out.socd = Some(norm);
        }
        Ok(out)
    }

    /// Does the last read-back/write say EVERY key already holds this?
    fn board_has_actuation(&self, s: &Session, spec: &BoardSpecIn) -> bool {
        let (Some(km), Some(want)) = (&s.km, spec.actuation) else { return false };
        let idxs = km.indices();
        if idxs.is_empty() {
            return false;
        }
        let act = s.act_mm.lock().unwrap();
        idxs.iter().all(|i| {
            let (Some(&mm), Some(&(mode, p, r))) = (act.get(i), s.trig_mode.get(i)) else { return false };
            if mode != spec.mode || (mm - want).abs() > 0.005 {
                return false;
            }
            spec.mode == 0
                || matches!((p, r, spec.rt_press, spec.rt_release),
                    (Some(p), Some(r), Some(wp), Some(wr)) if (p - wp).abs() <= 0.005 && (r - wr).abs() <= 0.005)
        })
    }

    fn apply_board_spec(&self, s: &mut Session, spec: &BoardSpecIn) -> Value {
        let mut out = json!({"ok": true, "deferred": false, "actuation": "skipped", "socd": "skipped"});
        if let Some(a) = spec.actuation {
            if self.board_has_actuation(s, spec) {
                out["actuation"] = json!("unchanged");
            } else {
                let r = self.trigger_all_locked(s, a, spec.rt_press.unwrap_or(0.0),
                                                spec.rt_release.unwrap_or(0.0), 64, spec.mode);
                if r["ok"] != true {
                    let mut r = r;
                    r["step"] = json!("actuation");
                    return r;
                }
                out["actuation"] = json!("written");
            }
        }
        if let Some(pairs) = &spec.socd {
            if s.socd_last.as_ref() == Some(pairs) {
                out["socd"] = json!("unchanged");
            } else {
                let v: Vec<Value> = pairs.iter()
                    .map(|(m, a, b)| json!({"model": m, "key1": a, "key2": b}))
                    .collect();
                let r = self.socd_locked(s, &Value::Array(v));
                if r["ok"] != true {
                    let mut r = r;
                    r["step"] = json!("socd");
                    r["actuation"] = out["actuation"].clone();
                    return r;
                }
                out["socd"] = json!("written");
            }
        }
        out
    }

    pub(crate) fn apply_profile_to_board(&self, spec: &Value) -> Value {
        let mut s = self.sess();
        if let Err(error) = self.typing_leave_locked(&mut s) { return error; }
        let norm = match self.board_spec_in(&s, spec) {
            Ok(n) => n,
            Err(e) => return fail(e),
        };
        if s.drv.is_none() {
            s.pending_board = Some(spec.clone());
            return json!({"ok": true, "deferred": true});
        }
        s.pending_board = None;
        self.apply_board_spec(&mut s, &norm)
    }

    /// connect(): a game profile that arrived while offline.
    pub(crate) fn apply_pending_board(&self, s: &mut Session) {
        let Some(spec) = s.pending_board.take() else { return };
        // Re-validated against the (possibly reselected) board's ranges.
        match self.board_spec_in(s, &spec) {
            Ok(n) => {
                let r = self.apply_board_spec(s, &n);
                if r["ok"] != true {
                    eprintln!("aether-he: game profile not applied after connect: {}", r["error"]);
                }
            }
            Err(e) => eprintln!("aether-he: game profile not applied after connect: {e}"),
        }
    }

    // ---- gamepad mode / raw console ----

    pub(crate) fn gamepad_mode(&self, on: bool) -> Value {
        let mut s = self.sess();
        let d = match self.need_drv(&s) { Ok(d) => d, Err(e) => return e };
        match d.set_gamepad_mode(on) {
            Ok(()) => ok(),
            Err(e) => self.op_fail(&mut s, e),
        }
    }

    /// Developer console: the FULL report as hex (report id first), padded
    /// to 64 bytes, through the driver's never-send guard.
    pub(crate) fn send_raw(&self, hex: &str) -> Value {
        let tokens: Vec<String> = hex.replace(',', " ").split_whitespace().map(str::to_string).collect();
        if tokens.is_empty() {
            return fail("empty report");
        }
        let mut payload = Vec::with_capacity(64);
        for t in &tokens {
            let digits = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
            let valid = (1..=2).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_hexdigit());
            if !valid {
                return fail(format!("invalid hex byte '{t}' (expected 00..ff)"));
            }
            payload.push(u8::from_str_radix(digits, 16).unwrap());
        }
        if payload.len() > 64 {
            return fail(format!("report too long: {} bytes (max 64)", payload.len()));
        }
        payload.resize(64, 0);
        let mut s = self.sess();
        let d = match self.need_drv(&s) { Ok(d) => d, Err(e) => return e };
        match d.send_raw(&payload) {
            Ok(()) => ok(),
            Err(e) => self.op_fail(&mut s, e),
        }
    }
}
