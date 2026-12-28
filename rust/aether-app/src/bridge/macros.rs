//! Macros (app_web.py "macros"): slots on the board, names in settings.json
//! `macroNames`, key bindings through the base keymap.

use super::session::Session;
use super::*;
use aether_protocol as proto;

const NAMES_KEY: &str = "macroNames";
const NAME_MAX: usize = 32;
const PLAY_MODES: [i64; 4] = [
    proto::MACRO_PLAY_ONCE, proto::MACRO_PLAY_REPEAT, proto::MACRO_PLAY_TOGGLE, proto::MACRO_PLAY_HOLD,
];

/// Python `int(x)` for the arguments these methods take: numbers, numeric
/// strings and bools; anything else is a ValueError.
fn py_int(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f.trunc() as i64)),
        Value::Bool(b) => Some(*b as i64),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

impl Bridge {
    fn macro_names(&self) -> Map<String, Value> {
        self.load_settings_value()
            .and_then(|s| s.get(NAMES_KEY).and_then(Value::as_object).cloned())
            .unwrap_or_default()
    }

    fn set_macro_name(&self, slot: usize, name: &str) -> Result<(), String> {
        let mut names = self.macro_names();
        if name.is_empty() {
            names.remove(&slot.to_string());
        } else {
            names.insert(slot.to_string(), json!(name));
        }
        let mut patch = Map::new();
        patch.insert(NAMES_KEY.into(), Value::Object(names));
        self.save_patch(patch).map_err(|e| format!("could not persist macro name: {e}"))
    }

    fn macro_drv(&self, s: &Session) -> Result<Arc<dyn Driver>, Value> {
        let d = self.need_drv(s)?;
        if s.calibrating {
            return Err(fail("Calibration in progress - finish it first"));
        }
        Ok(d)
    }

    fn macro_slot(d: &dyn Driver, slot: &Value) -> Result<usize, Value> {
        if !d.supports("macros") {
            return Err(dfail(&DriverError::Unsupported("macros")));
        }
        let n = d.macro_slots() as i64;
        match py_int(slot) {
            Some(x) if (0..n).contains(&x) => Ok(x as usize),
            Some(_) => Err(fail(format!("macro slot must be 0..{}", n - 1))),
            None => Err(fail(format!("invalid literal for int(): {slot}"))),
        }
    }

    fn macro_playback(play_mode: Option<&Value>, repeat: Option<&Value>)
        -> Result<(Option<i64>, Option<i64>), Value> {
        let pm = match play_mode.filter(|v| !v.is_null()) {
            None => None,
            Some(v) => match py_int(v) {
                Some(p) if PLAY_MODES.contains(&p) => Some(p),
                _ => return Err(fail(format!("play mode must be one of {PLAY_MODES:?}"))),
            },
        };
        let rc = match repeat.filter(|v| !v.is_null()) {
            None => None,
            Some(v) => match py_int(v) {
                Some(r) if (1..=proto::MACRO_MAX_REPEAT).contains(&r) => Some(r),
                _ => return Err(fail(format!("repeat count must be 1..{}", proto::MACRO_MAX_REPEAT))),
            },
        };
        Ok((pm, rc))
    }

    fn macro_events(events: &Value) -> Result<Vec<proto::MacroEvent>, Value> {
        let list = match events {
            Value::Null => vec![],
            Value::Array(a) => a.clone(),
            _ => return Err(fail("events must be a list")),
        };
        let mut out = Vec::new();
        for ev in &list {
            let (delay, hid, down) = match ev {
                Value::Object(m) => (m.get("delay").cloned().unwrap_or(json!(0)),
                                     m.get("hid").cloned().unwrap_or(Value::Null),
                                     m.get("down").cloned().unwrap_or(Value::Null)),
                Value::Array(t) if t.len() == 3 => (t[0].clone(), t[1].clone(), t[2].clone()),
                _ => return Err(fail(format!("macro event needs integer delay and hid: {ev}"))),
            };
            let (Some(delay), Some(hid)) = (py_int(&delay), py_int(&hid)) else {
                return Err(fail(format!("macro event needs integer delay and hid: {ev}")));
            };
            if !(0..=0xFF).contains(&hid) {
                return Err(fail(format!("macro HID usage must be 0..255, got {hid}")));
            }
            if !(0..=proto::MACRO_MAX_DELAY_MS).contains(&delay) {
                return Err(fail(format!("macro delay must be 0..{} ms, got {delay}",
                                        proto::MACRO_MAX_DELAY_MS)));
            }
            out.push(proto::MacroEvent { delay, hid, down: truthy(&down) });
        }
        if out.len() > proto::MACRO_MAX_EVENTS {
            return Err(fail(format!("macro too long: max {} events", proto::MACRO_MAX_EVENTS)));
        }
        Ok(out)
    }

    fn macro_json(slot: usize, m: &proto::MacroSlot, names: &Map<String, Value>) -> Value {
        let events: Vec<Value> = m.events.iter()
            .map(|e| json!({"delay": e.delay, "hid": e.hid, "down": e.down}))
            .collect();
        json!({
            "slot": slot,
            "name": names.get(&slot.to_string()).cloned().unwrap_or(json!("")),
            "events": events,
            "play_mode": m.play_mode,
            "repeat_count": m.repeat_count,
        })
    }

    fn key_index(s: &Session, code: &Value) -> Result<usize, Value> {
        let km = s.km.as_ref().ok_or_else(|| fail("no keymap loaded for the active board"))?;
        let c = code.as_str().map(str::to_string).unwrap_or_else(|| code.to_string());
        km.index_of_code.get(&c).copied()
            .ok_or_else(|| fail(format!("could not resolve every key: ['{c}']")))
    }

    pub(crate) fn list_macros(&self) -> Value {
        let mut s = self.sess();
        let d = match self.macro_drv(&s) { Ok(d) => d, Err(e) => return e };
        let names = self.macro_names();
        let stored = match d.list_macros() {
            Ok(m) => m,
            Err(e) => return self.op_fail(&mut s, e),
        };
        let macros: Vec<Value> = stored.iter().map(|(&slot, m)| Self::macro_json(slot, m, &names)).collect();
        let mut out = json!({
            "ok": true, "macros": macros, "slots": d.macro_slots(),
            "max_events": proto::MACRO_MAX_EVENTS, "max_delay_ms": proto::MACRO_MAX_DELAY_MS,
            "max_repeat": proto::MACRO_MAX_REPEAT, "play_modes": PLAY_MODES,
        });
        match d.read_macro_bindings() {
            Ok(b) => {
                let km = s.km.clone();
                let mut m = Map::new();
                for (idx, slot) in b {
                    let code = km.as_ref().and_then(|k| k.code_of(idx)).map(str::to_string)
                        .unwrap_or_else(|| format!("idx{idx}"));
                    m.insert(code, json!(slot));
                }
                out["bindings"] = Value::Object(m);
            }
            Err(DriverError::Unsupported(_)) => out["bindings"] = Value::Null,
            Err(e) => {
                out["bindings"] = Value::Null;
                out["bindings_error"] = json!(e.to_string());
            }
        }
        out
    }

    pub(crate) fn read_macro(&self, slot: &Value) -> Value {
        let mut s = self.sess();
        let d = match self.macro_drv(&s) { Ok(d) => d, Err(e) => return e };
        let slot = match Self::macro_slot(d.as_ref(), slot) { Ok(x) => x, Err(e) => return e };
        match d.read_macro(slot) {
            Ok(m) => json!({"ok": true,
                            "macro": m.map(|m| Self::macro_json(slot, &m, &self.macro_names()))}),
            Err(e) => self.op_fail(&mut s, e),
        }
    }

    /// save_macro(slot, name, events, play_mode=0, repeat_count=1)
    pub(crate) fn save_macro(&self, a: &[Value]) -> Value {
        let mut s = self.sess();
        // A pure write (no read-back), so like Python it is allowed while
        // calibration owns the stream.
        let d = match self.need_drv(&s) { Ok(d) => d, Err(e) => return e };
        let slot = match Self::macro_slot(d.as_ref(), arg(a, 0)) { Ok(x) => x, Err(e) => return e };
        let evs = match Self::macro_events(arg(a, 2)) { Ok(x) => x, Err(e) => return e };
        if evs.is_empty() {
            return fail("a macro needs at least one event");
        }
        let pm = a.get(3).filter(|v| !v.is_null()).cloned().unwrap_or(json!(0));
        let rc = a.get(4).filter(|v| !v.is_null()).cloned().unwrap_or(json!(1));
        let (pm, rc) = match Self::macro_playback(Some(&pm), Some(&rc)) { Ok(x) => x, Err(e) => return e };
        let name: String = match arg(a, 1) {
            Value::Null => String::new(),
            Value::String(t) => t.trim().chars().take(NAME_MAX).collect(),
            v => v.to_string().trim().chars().take(NAME_MAX).collect(),
        };
        if let Err(e) = d.write_macro(slot, &evs, pm.unwrap_or(0), rc.unwrap_or(1)) {
            return self.op_fail(&mut s, e);
        }
        if let Err(e) = self.set_macro_name(slot, &name) {
            return fail(e);
        }
        json!({"ok": true, "slot": slot, "events": evs.len()})
    }

    /// Erase a slot and restore every key that pointed at it.
    pub(crate) fn delete_macro(&self, slot: &Value) -> Value {
        let mut s = self.sess();
        let d = match self.macro_drv(&s) { Ok(d) => d, Err(e) => return e };
        let slot = match Self::macro_slot(d.as_ref(), slot) { Ok(x) => x, Err(e) => return e };
        let binds = match d.read_macro_bindings() {
            Ok(b) => b,
            Err(DriverError::Unsupported(_)) => BTreeMap::new(),
            Err(e) => return self.op_fail(&mut s, e),
        };
        let Some(ctx) = self.keymap_ctx(&s) else { return fail("no keymap") };
        let mut released = Vec::new();
        for (idx, sl) in binds {
            if sl as usize == slot {
                if let Err(e) = d.unbind_key(idx, &ctx) {
                    return self.op_fail(&mut s, e);
                }
                released.push(s.km.as_ref().and_then(|k| k.code_of(idx)).map(|c| json!(c))
                    .unwrap_or(json!(idx)));
            }
        }
        if let Err(e) = d.write_macro(slot, &[], 0, 1) {
            return self.op_fail(&mut s, e);
        }
        if let Err(e) = self.set_macro_name(slot, "") {
            return fail(e);
        }
        json!({"ok": true, "slot": slot, "released": released})
    }

    /// bind_macro(code, slot, play_mode=None, repeat_count=None)
    pub(crate) fn bind_macro(&self, a: &[Value]) -> Value {
        let mut s = self.sess();
        let d = match self.macro_drv(&s) { Ok(d) => d, Err(e) => return e };
        let idx = match Self::key_index(&s, arg(a, 0)) { Ok(i) => i, Err(e) => return e };
        let slot = match Self::macro_slot(d.as_ref(), arg(a, 1)) { Ok(x) => x, Err(e) => return e };
        let (pm, rc) = match Self::macro_playback(a.get(2), a.get(3)) { Ok(x) => x, Err(e) => return e };
        let Some(ctx) = self.keymap_ctx(&s) else { return fail("no keymap") };
        match d.bind_macro(idx, slot, pm, rc, &ctx) {
            Ok(()) => json!({"ok": true, "code": arg(a, 0), "index": idx, "slot": slot}),
            Err(e) => self.op_fail(&mut s, e),
        }
    }

    pub(crate) fn unbind_macro(&self, code: &Value) -> Value {
        let mut s = self.sess();
        let d = match self.macro_drv(&s) { Ok(d) => d, Err(e) => return e };
        let idx = match Self::key_index(&s, code) { Ok(i) => i, Err(e) => return e };
        let Some(ctx) = self.keymap_ctx(&s) else { return fail("no keymap") };
        match d.unbind_key(idx, &ctx) {
            Ok(()) => json!({"ok": true, "code": code, "index": idx}),
            Err(e) => self.op_fail(&mut s, e),
        }
    }
}
