//! MINI 60 family advanced keys (app_web.py `read_key_records`,
//! `set_key_remap`, `set_advanced_*`, `clear_advanced_key`).
//!
//! The driver does the strict read-modify-write; this layer resolves design
//! codes to firmware key indices through the active board's keymap (never a
//! guessed slot) and shapes results like `Api._adv`: `{"ok": true, "result": …}`,
//! `{"ok": false, "error": …}` and, for a board without the feature,
//! `{"ok": false, "error": …, "unsupported": true, "feature": …}`.

use super::*;
use aether_protocol::mini60::KeyRecord;

pub(crate) const METHODS: &[&str] = &[
    "read_key_records",
    "set_key_remap",
    "set_advanced_socd",
    "set_advanced_rs",
    "set_advanced_mt",
    "set_advanced_tgl",
    "clear_advanced_key",
];

/// Python `int(v)` for a JSON argument, with CPython's error text.
fn py_int(v: &Value) -> Result<i64, String> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f.trunc() as i64))
            .ok_or_else(|| "cannot convert float NaN or infinity to integer".to_string()),
        Value::Bool(b) => Ok(*b as i64),
        Value::String(s) => s
            .trim()
            .parse()
            .map_err(|_| format!("invalid literal for int() with base 10: {}", py_repr(v))),
        Value::Null => Err("int() argument must be a string, a bytes-like object or a real number, not 'NoneType'".into()),
        _ => Err(format!(
            "int() argument must be a string, a bytes-like object or a real number, not '{}'",
            if v.is_array() { "list" } else { "dict" }
        )),
    }
}

/// Python `repr` of a JSON value (enough for the error strings).
fn py_repr(v: &Value) -> String {
    match v {
        Value::String(s) => {
            if s.contains('\'') && !s.contains('"') {
                format!("\"{s}\"")
            } else {
                format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
            }
        }
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        other => other.to_string(),
    }
}

/// A decoded record as `protocol_mini60.parse_key_record` returns it.
fn record_json(r: &KeyRecord) -> Value {
    match r {
        KeyRecord::Unassigned => json!({"type": "unassigned"}),
        KeyRecord::Keyboard { modifiers, hid_usage } => {
            json!({"type": "keyboard", "modifiers": modifiers, "hid_usage": hid_usage})
        }
        KeyRecord::Macro { macro_index, play_mode, loop_count } => {
            json!({"type": "macro", "macro_index": macro_index, "play_mode": play_mode, "loop_count": loop_count})
        }
        KeyRecord::Dks { page_type, slot } => json!({"type": "dks", "page_type": page_type, "slot": slot}),
        KeyRecord::Mt { page_type, tap_hid, hold_hid, delay } => json!({
            "type": "mt", "page_type": page_type, "tap_hid": tap_hid, "hold_hid": hold_hid, "delay": delay
        }),
        KeyRecord::Tgl { page_type, hid_usage } => {
            json!({"type": "tgl", "page_type": page_type, "hid_usage": hid_usage})
        }
        KeyRecord::Socd { page_type, mode, hid_a, hid_b, mode_confirmed } => json!({
            "type": "socd", "page_type": page_type, "mode": mode, "hid_a": hid_a, "hid_b": hid_b,
            "paired": true, "mode_confirmed": mode_confirmed
        }),
        KeyRecord::Rs { page_type, hid_a, hid_b } => json!({
            "type": "rs", "page_type": page_type, "hid_a": hid_a, "hid_b": hid_b, "paired": true
        }),
        KeyRecord::Raw { page_type, bytes } => json!({"type": "raw", "page_type": page_type, "bytes": bytes}),
    }
}

impl Bridge {
    /// `Api._key_indices`: design codes -> firmware key indices via the active board's keymap.
    fn key_indices(&self, s: &Session, codes: &[&Value]) -> Result<Vec<usize>, String> {
        let km = s.km.as_ref().ok_or("no keymap loaded for the active board")?;
        let idxs: Vec<usize> =
            codes.iter().filter_map(|c| c.as_str().and_then(|c| km.index_of_code.get(c).copied())).collect();
        if idxs.is_empty() || idxs.len() != codes.len() {
            let list: Vec<String> = codes.iter().map(|c| py_repr(c)).collect();
            return Err(format!("could not resolve every key: [{}]", list.join(", ")));
        }
        Ok(idxs)
    }

    /// `Api._adv`: run a driver op and shape the result (takes the session itself).
    fn adv<T>(
        &self,
        f: impl FnOnce(&dyn Driver) -> Result<T, DriverError>,
        wrap: impl FnOnce(T) -> Value,
    ) -> Value {
        let mut s = self.sess();
        self.adv_locked(&mut s, f, wrap)
    }

    /// `_adv` with the session already held (one op = one lock hold).
    fn adv_locked<T>(
        &self,
        s: &mut Session,
        f: impl FnOnce(&dyn Driver) -> Result<T, DriverError>,
        wrap: impl FnOnce(T) -> Value,
    ) -> Value {
        let d = match self.need_drv(s) {
            Ok(d) => d,
            Err(e) => return e,
        };
        // The read-modify-write and the read-back share the link with the calibration reader.
        if s.calibrating && d.supports("key_remap") {
            return fail("Calibration in progress - finish it first");
        }
        match f(d.as_ref()) {
            Ok(v) => json!({"ok": true, "result": wrap(v)}),
            Err(e) => self.op_fail(s, e),
        }
    }

    /// Positional arguments: `required` must be present (Python's TypeError text otherwise).
    fn need_args(method: &str, a: &[Value], required: &[&str]) -> Result<(), Value> {
        let missing: Vec<&&str> = required.iter().skip(a.len()).collect();
        if missing.is_empty() {
            return Ok(());
        }
        let names: Vec<String> = missing.iter().map(|n| format!("'{n}'")).collect();
        let (n, list) = (missing.len(), names.join(", "));
        let list = match names.len() {
            1 => list,
            _ => format!("{} and {}", names[..names.len() - 1].join(", "), names[names.len() - 1]),
        };
        Err(fail(format!(
            "Api.{method}() missing {n} required positional argument{}: {list}",
            if n == 1 { "" } else { "s" }
        )))
    }

    /// Optional integer argument `i` (default when absent).
    fn opt_int(a: &[Value], i: usize, default: i64) -> Result<i64, String> {
        a.get(i).map_or(Ok(default), py_int)
    }

    pub(crate) fn call_advanced(&self, method: &str, a: &[Value]) -> Option<Value> {
        let r = match method {
            "read_key_records" => self.adv(
                |d| d.read_key_records(),
                |recs| {
                    let m: Map<String, Value> = recs.iter().map(|(i, r)| (i.to_string(), record_json(r))).collect();
                    Value::Object(m)
                },
            ),
            "set_key_remap" => self.advanced_one(method, a, &["code", "hid_usage"], |idx, a| {
                let (hid, mods) = (py_int(&a[1])?, Self::opt_int(a, 2, 0)?);
                Ok(Box::new(move |d: &dyn Driver| d.set_key_remap(idx as i64, hid, mods)))
            }),
            "set_advanced_mt" => self.advanced_one(method, a, &["code", "delay"], |idx, a| {
                let (delay, tap, hold) = (py_int(&a[1])?, Self::opt_int(a, 2, 0)?, Self::opt_int(a, 3, 0)?);
                Ok(Box::new(move |d: &dyn Driver| d.set_advanced_mt(idx as i64, delay, tap, hold)))
            }),
            "set_advanced_tgl" => self.advanced_one(method, a, &["code"], |idx, a| {
                let hid = Self::opt_int(a, 1, 0)?;
                Ok(Box::new(move |d: &dyn Driver| d.set_advanced_tgl(idx as i64, hid)))
            }),
            "clear_advanced_key" => self.advanced_one(method, a, &["code"], |idx, _| {
                Ok(Box::new(move |d: &dyn Driver| d.clear_advanced_key(idx as i64)))
            }),
            "set_advanced_socd" => self.advanced_pair(method, a, &["code_a", "code_b", "hid_a", "hid_b"], |ia, ib, a| {
                let (ha, hb, mode) = (py_int(&a[2])?, py_int(&a[3])?, Self::opt_int(a, 4, 3)?);
                Ok(Box::new(move |d: &dyn Driver| d.set_advanced_socd(ia as i64, ib as i64, ha, hb, mode)))
            }),
            "set_advanced_rs" => self.advanced_pair(method, a, &["code_a", "code_b", "hid_a", "hid_b"], |ia, ib, a| {
                let (ha, hb) = (py_int(&a[2])?, py_int(&a[3])?);
                Ok(Box::new(move |d: &dyn Driver| d.set_advanced_rs(ia as i64, ib as i64, ha, hb)))
            }),
            _ => return None,
        };
        Some(r)
    }

    /// A single-key op: resolve `a[0]`, then build the driver call from the integer arguments
    /// (a bad integer is reported inside `_adv`, so after the key lookup and the connection
    /// check, like Python's lambda). The session is held for the whole op, so a concurrent
    /// `select_board` / `disconnect` can neither change the keymap the indices came from nor
    /// the driver they are written to.
    fn advanced_one(
        &self,
        method: &str,
        a: &[Value],
        required: &[&str],
        build: impl FnOnce(usize, &[Value]) -> Result<DriverOp, String>,
    ) -> Value {
        if let Err(e) = Self::need_args(method, a, required) {
            return e;
        }
        let mut s = self.sess();
        let idx = match self.key_indices(&s, &[&a[0]]) {
            Ok(v) => v[0],
            Err(e) => return fail(e),
        };
        self.run_advanced(&mut s, || build(idx, a))
    }

    fn advanced_pair(
        &self,
        method: &str,
        a: &[Value],
        required: &[&str],
        build: impl FnOnce(usize, usize, &[Value]) -> Result<DriverOp, String>,
    ) -> Value {
        if let Err(e) = Self::need_args(method, a, required) {
            return e;
        }
        let mut s = self.sess();
        let (ia, ib) = match self.key_indices(&s, &[&a[0], &a[1]]) {
            Ok(v) => (v[0], v[1]),
            Err(e) => return fail(e),
        };
        self.run_advanced(&mut s, || build(ia, ib, a))
    }

    /// `_adv` around a late-built op: not connected wins over a bad integer argument.
    fn run_advanced(&self, s: &mut Session, build: impl FnOnce() -> Result<DriverOp, String>) -> Value {
        if s.drv.is_none() {
            return fail("not connected");
        }
        match build() {
            Ok(op) => self.adv_locked(s, |d| op(d), |()| Value::Null),
            Err(e) => fail(e),
        }
    }
}

type DriverOp = Box<dyn FnOnce(&dyn Driver) -> Result<(), DriverError>>;

#[cfg(test)]
mod tests {
    use super::super::testkit::*;
    use super::*;
    use aether_protocol::mini60 as pm;

    /// A scripted MINI 60: paged reads of its tables echo with 0x55, paged writes are stored
    /// and acked. `req` is the report (report id first), the frame starts at byte 1.
    fn mini60_reply(key: Arc<Mutex<Vec<u8>>>) -> Reply {
        let tables: Arc<Mutex<std::collections::HashMap<u8, Vec<u8>>>> = Default::default();
        Arc::new(move |req: &[u8]| {
            let f = &req[1..];
            if f.len() < 8 || f[0] != pm::MAGIC || f.len() < 8 + f[2] as usize {
                return vec![];
            }
            let (cmd, len, off) = (f[1], f[2] as usize, f[3] as usize | (f[4] as usize) << 8);
            let mut rep = f.to_vec();
            rep[0] = pm::REPLY_MAGIC;
            let mut t = tables.lock().unwrap();
            if (0x10..=0x18).contains(&cmd) {
                let mut tab: Vec<u8> = if cmd == 0x12 { key.lock().unwrap().clone() } else { t.get(&(cmd + 0x10)).cloned().unwrap_or_default() };
                if cmd == 0x10 {
                    tab = vec![0u8; 56];
                    tab[4..8].copy_from_slice(&[0x45, 0x0C, 0xA2, 0x80]);
                }
                for j in 0..len {
                    rep[8 + j] = tab.get(off + j).copied().unwrap_or(0);
                }
                return vec![rep];
            }
            let data = f[8..8 + len].to_vec();
            let tab = if cmd == 0x22 { None } else { Some(t.entry(cmd).or_default()) };
            let target: &mut Vec<u8> = match tab {
                Some(v) => v,
                None => {
                    // the key table lives outside `tables` so tests can look at it
                    let mut k = key.lock().unwrap();
                    if k.len() < off + len {
                        k.resize(off + len, 0);
                    }
                    k[off..off + len].copy_from_slice(&data);
                    return vec![rep];
                }
            };
            if target.len() < off + len {
                target.resize(off + len, 0);
            }
            target[off..off + len].copy_from_slice(&data);
            vec![rep]
        })
    }

    fn mini60_bridge(name: &str, slug: &str) -> (Bridge, Writes, Arc<Mutex<Vec<u8>>>) {
        let key = Arc::new(Mutex::new(vec![0u8; 512]));
        let hw = MockHardware::with_reply(mini60_reply(key.clone()));
        let w = hw.writes.clone();
        let b = bridge_with(name, hw);
        assert_eq!(b.call("select_board", &[json!(slug)])["ok"], true);
        assert_eq!(b.call("connect", &[])["ok"], true);
        (b, w, key)
    }

    fn index(b: &Bridge, code: &str) -> usize {
        b.sess().km.as_ref().unwrap().index_of_code[code]
    }

    /// Writes whose command byte (frame byte 1, report byte 2) is `cmd`.
    fn frames(w: &Writes, cmd: u8) -> Vec<Vec<u8>> {
        w.lock().unwrap().iter().filter(|r| r.get(2) == Some(&cmd)).cloned().collect()
    }

    #[test]
    fn the_methods_are_listed_and_answered() {
        let b = bridge_with("adv-list", MockHardware::alive());
        for m in METHODS {
            assert!(b.call_advanced(m, &[json!("A"), json!(1), json!(2), json!(3)]).is_some(), "{m}");
        }
        assert!(b.call_advanced("nope", &[]).is_none());
    }

    #[test]
    fn offline_the_key_lookup_comes_first_then_not_connected() {
        let b = bridge_with("adv-off", MockHardware::alive());
        assert_eq!(b.call("set_key_remap", &[json!("A"), json!(4)]), json!({"ok": false, "error": "not connected"}));
        assert_eq!(b.call("read_key_records", &[]), json!({"ok": false, "error": "not connected"}));
        assert_eq!(
            b.call("set_key_remap", &[json!("NOPE"), json!(4)]),
            json!({"ok": false, "error": "could not resolve every key: ['NOPE']"})
        );
        assert_eq!(
            b.call("set_advanced_rs", &[json!("A"), json!("NOPE"), json!(4), json!(5)])["error"],
            "could not resolve every key: ['A', 'NOPE']"
        );
        assert_eq!(
            b.call("set_key_remap", &[json!("A")])["error"],
            "Api.set_key_remap() missing 1 required positional argument: 'hid_usage'"
        );
        // Bad integers are reported inside `_adv`, so "not connected" wins offline.
        assert_eq!(b.call("set_key_remap", &[json!("A"), json!("x")])["error"], "not connected");
    }

    #[test]
    fn a_win60_answers_unsupported_and_writes_nothing() {
        let hw = MockHardware::alive();
        let w = hw.writes.clone();
        let b = bridge_with("adv-win60", hw);
        assert_eq!(b.call("connect", &[])["ok"], true);
        let before = w.lock().unwrap().len();
        let r = b.call("set_key_remap", &[json!("A"), json!(4)]);
        assert_eq!(r["unsupported"], true);
        assert_eq!(r["feature"], "key_remap");
        assert_eq!(b.call("clear_advanced_key", &[json!("A")])["feature"], "advanced_keys");
        assert_eq!(w.lock().unwrap().len(), before);
    }

    #[test]
    fn a_mini60_remaps_and_reads_back_decoded_records() {
        let (b, w, key) = mini60_bridge("adv-mini60", "aula-mini60he-pro");
        let (ia, id) = (index(&b, "A"), index(&b, "D"));
        assert_eq!(b.call("set_key_remap", &[json!("A"), json!(0x05), json!(0x02)]), json!({"ok": true, "result": null}));
        assert!(!frames(&w, 0x22).is_empty(), "the key table was written");
        assert_eq!(key.lock().unwrap()[ia * 4..ia * 4 + 4], [pm::PAGE_TYPE_REMAP, 0x02, 0x05, 0]);
        assert_eq!(b.call("set_advanced_socd", &[json!("A"), json!("D"), json!(4), json!(7)])["ok"], true);
        let k = key.lock().unwrap().clone();
        assert_eq!(k[ia * 4..ia * 4 + 4], k[id * 4..id * 4 + 4], "SOCD lands on both keys");
        let recs = b.call("read_key_records", &[]);
        assert_eq!(recs["ok"], true);
        let rec = &recs["result"][ia.to_string()];
        assert_eq!((rec["type"].clone(), rec["mode"].clone(), rec["mode_confirmed"].clone()), (json!("socd"), json!(3), json!(true)));
        assert_eq!(rec["paired"], true);
        assert_eq!(recs["result"].as_object().unwrap().len(), 128);
        assert_eq!(b.call("set_advanced_tgl", &[json!("A")])["ok"], true);
        assert_eq!(b.call("read_key_records", &[])["result"][ia.to_string()]["type"], "tgl");
        assert_eq!(b.call("set_advanced_mt", &[json!("A"), json!(40), json!(4), json!(5)])["ok"], true);
        let mt = b.call("read_key_records", &[]);
        assert_eq!(mt["result"][ia.to_string()], json!({"type": "mt", "page_type": 9, "tap_hid": 4, "hold_hid": 5, "delay": 40}));
        assert_eq!(b.call("set_advanced_rs", &[json!("A"), json!("D"), json!(4), json!(7)])["ok"], true);
        assert_eq!(b.call("read_key_records", &[])["result"][id.to_string()]["type"], "rs");
        assert_eq!(b.call("clear_advanced_key", &[json!("A")])["ok"], true);
        assert_eq!(b.call("read_key_records", &[])["result"][ia.to_string()], json!({"type": "unassigned"}));
    }

    #[test]
    fn a_mini60_refuses_bad_indices_and_integers() {
        let (b, _w, _key) = mini60_bridge("adv-mini60-bad", "aula-mini60he-pro");
        assert_eq!(
            b.call("set_key_remap", &[json!("A"), json!("x")])["error"],
            "invalid literal for int() with base 10: 'x'"
        );
        assert_eq!(b.call("set_advanced_tgl", &[json!("A"), Value::Null])["ok"], false);
    }

    #[test]
    fn the_f75_layout_resolves_every_key_by_name() {
        let b = bridge_with("f75-keys", MockHardware::alive());
        assert_eq!(b.call("select_board", &[json!("aula-f75-he")])["ok"], true);
        let km = b.km().unwrap();
        assert_eq!((km.keys.len(), km.code_of_index.len()), (80, 80), "no positional fallback");
        for (code, idx) in [("Escape", 0), ("F1", 1), ("F12", 12), ("Grave", 16), ("Backspace", 92),
                            ("Del", 106), ("W", 34), ("Bsl", 60), ("PgUp", 105), ("PgDn", 108),
                            ("End", 107), ("Enter", 76), ("Fn", 85), ("Left", 88), ("Down", 89),
                            ("Up", 90), ("Right", 91)] {
            assert_eq!(km.index_of_code[code], idx, "{code}");
        }
        assert_eq!(b.call("get_board", &[])["active"]["uiLayout"], "75");
    }

    #[test]
    fn an_f75_writes_actuation_colours_socd_and_remap_at_the_layouts_indices() {
        for (slug, name, frame_len) in [("aula-f75-he", "f75-w", 64), ("aula-f75-he-24g", "f75-d", 32)] {
            let (b, w, key) = mini60_bridge(name, slug);
            w.lock().unwrap().clear();
            let r = b.call("set_trigger_codes", &[json!(["PgDn"]), json!(1.5), json!(0.0), json!(0.0), json!(0)]);
            assert_eq!(r["idxs"], json!([108]), "{slug}: {r}");
            assert_eq!(b.call("verify_actuation", &[json!(["PgDn"])])["actuation_mm"]["PgDn"], json!(1.5));
            assert_eq!(b.call("set_custom_colors", &[json!({"End": [1, 2, 3]})])["keys"], 1);
            assert!(!frames(&w, 0x24).is_empty());
            assert!(frames(&w, 0x24).iter().all(|f| f.len() == 1 + frame_len), "{slug}");
            assert_eq!(b.call("set_key_remap", &[json!("Del"), json!(4)])["ok"], true);
            assert_eq!(key.lock().unwrap()[106 * 4..107 * 4], [pm::PAGE_TYPE_REMAP, 0, 4, 0]);
            assert_eq!(b.call("set_advanced_socd", &[json!("Left"), json!("Right"), json!(0x50), json!(0x4F)])["ok"], true);
            let k = key.lock().unwrap().clone();
            assert_eq!(k[88 * 4..89 * 4], k[91 * 4..92 * 4], "{slug}: SOCD lands on both keys");
            assert_eq!(k[88 * 4], 11);
            // Never run on an F75: refused, nothing sent.
            let before = w.lock().unwrap().len();
            assert_eq!(b.call("set_deadband_codes", &[json!([]), json!(0.1), json!(0.1)])["ok"], false);
            assert_eq!(b.call("list_macros", &[])["ok"], false);
            assert_eq!(w.lock().unwrap().len(), before, "{slug}");
        }
    }

    #[test]
    fn device_status_is_a_dongle_only_read() {
        let (b, _, _) = mini60_bridge("status-wired", "aula-f75-he");
        assert_eq!(b.call("device_status", &[]), json!({"ok": true, "status": null}));
        // The mock's info blob is all zeros past the ids: 0 % and firmware 0.00.
        let (b, _, _) = mini60_bridge("status-dongle", "aula-f75-he-24g");
        assert_eq!(b.call("device_status", &[]), json!({"ok": true, "status": {
            "battery": 0, "charging": false, "workMode": 0, "wireless": false, "firmware": "0.00"}}));
        assert_eq!(b.call("disconnect", &[])["ok"], true);
        assert_eq!(b.call("device_status", &[])["error"], "not connected");
    }

    #[test]
    fn one_op_holds_the_session_from_key_lookup_to_the_write() {
        // The index lookup, the connection check, the late argument build and the driver
        // write all run under ONE hold of `s`: a select_board / disconnect can never slip
        // in between and aim the indices at another board's driver.
        let (b, _w, _key) = mini60_bridge("adv-atomic", "aula-mini60he-pro");
        let b = Arc::new(b);
        fn held(b: &Bridge) -> bool {
            matches!(b.s.try_lock(), Err(std::sync::TryLockError::WouldBlock))
        }
        let (built, wrote) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (b2, built2, wrote2) = (b.clone(), built.clone(), wrote.clone());
        let r = b.advanced_one("set_key_remap", &[json!("A"), json!(4)], &["code", "hid_usage"], move |idx, _| {
            assert!(held(&b2), "the session must be held while the call is built");
            assert_eq!(idx, index_unlocked_check(&b2));
            built2.store(true, Ordering::SeqCst);
            let b3 = b2.clone();
            Ok(Box::new(move |_d: &dyn Driver| {
                assert!(held(&b3), "the session must be held during the driver write");
                wrote2.store(true, Ordering::SeqCst);
                Ok(())
            }))
        });
        assert_eq!(r, json!({"ok": true, "result": null}));
        assert!(built.load(Ordering::SeqCst) && wrote.load(Ordering::SeqCst));
        let (b2, b3) = (b.clone(), b.clone());
        let r = b.advanced_pair("set_advanced_rs", &[json!("A"), json!("D"), json!(4), json!(7)],
                                &["code_a", "code_b", "hid_a", "hid_b"], move |_, _, _| {
            assert!(held(&b2));
            Ok(Box::new(move |_d: &dyn Driver| {
                assert!(held(&b3));
                Ok(())
            }))
        });
        assert_eq!(r["ok"], true);
        assert!(!held(&b), "released afterwards");
    }

    /// `index` without leaving the session held by the caller of the build closure.
    fn index_unlocked_check(b: &Bridge) -> usize {
        // The caller holds `s`; read the keymap through the board view instead.
        b.km().unwrap().index_of_code["A"]
    }

    #[test]
    fn calibration_blocks_the_read_back() {
        let (b, w, _key) = mini60_bridge("adv-calib", "aula-mini60he-pro");
        b.sess().calibrating = true;
        let before = w.lock().unwrap().len();
        let r = b.call("read_key_records", &[]);
        assert_eq!(r["error"], "Calibration in progress - finish it first");
        assert_eq!(w.lock().unwrap().len(), before);
    }

    // ---- select_board -> connect -> one write, per newly wired protocol ----

    #[test]
    fn the_wired_mini60_writes_64_byte_frames() {
        let (b, w, _k) = mini60_bridge("wire-wired", "aula-mini60he-pro");
        w.lock().unwrap().clear();
        assert_eq!(b.call("set_light", &[json!(1), json!(255), json!(0), json!(0), json!(4), json!(4)])["ok"], true);
        let f = frames(&w, 0x23);
        assert_eq!(f.len(), 1, "one 0x23 lighting write");
        assert_eq!(f[0].len(), 1 + 64, "report id + the registry's 64-byte frame");
        assert_eq!(f[0][1], pm::MAGIC);
    }

    #[test]
    fn the_dongle_uses_the_registry_frame_length_and_refuses_host_streaming() {
        let (b, w, _k) = mini60_bridge("wire-dongle", "aula-mini60he-pro-24g");
        w.lock().unwrap().clear();
        assert_eq!(b.call("set_light", &[json!(1), json!(0), json!(255), json!(0), json!(4), json!(4)])["ok"], true);
        let f = frames(&w, 0x23);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].len(), 1 + 32, "frameLen 32 from the registry");
        // lighting.hostEngine is false on the dongle: the driver says so.
        let d = b.sess().drv.clone().unwrap();
        assert!(d.begin_host_stream().is_err());
        assert_eq!(frames(&w, 0x32).len(), 0);
    }

    #[test]
    fn the_magnet_connects_and_writes_lighting_without_the_experimental_flag() {
        let hw = MockHardware::silent();
        let w = hw.writes.clone();
        let b = bridge_with("wire-magnet", hw);
        assert_eq!(b.call("select_board", &[json!("aula-win68he-max")])["ok"], true);
        assert_eq!(b.call("connect", &[])["ok"], true);
        w.lock().unwrap().clear();
        let r = b.call("set_light", &[json!(21), json!(255), json!(0), json!(0), json!(4), json!(4)]);
        assert_eq!(r["ok"], true, "{r}");
        assert!(!w.lock().unwrap().is_empty(), "a lighting frame went out");
        // Only the travel stream needs AETHER_EXPERIMENTAL=magnet (the mock spec carries no flags).
        let d = b.sess().drv.clone().unwrap();
        assert!(!d.supports("travel_stream"));
        for f in ["actuation", "deadband", "socd", "per_key_rgb"] {
            assert!(d.supports(f), "{f}");
        }
        // A silent board gave no key table: every key write refuses without traffic.
        w.lock().unwrap().clear();
        for (method, args) in [
            ("set_trigger_codes", vec![json!(["W"]), json!(1.5)]),
            ("set_deadband_codes", vec![json!(["W"]), json!(0.1), json!(0.1)]),
            ("set_socd", vec![json!([{"model": 1, "key1": "A", "key2": "D"}])]),
        ] {
            let r = b.call(method, &args);
            assert_eq!(r["ok"], false, "{method}: {r}");
        }
        assert!(w.lock().unwrap().is_empty());
        // A firmware effect of the registry (fw-tide-flux, byte 2) is one lighting frame with that
        // mode byte, never a host-engine stream.
        let r = b.call("set_light", &[json!(2), json!(255), json!(0), json!(0), json!(4), json!(4)]);
        assert_eq!(r["ok"], true, "{r}");
        let sent = w.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        assert_eq!((sent[0][3], sent[0][1 + 4 + 39]), (aether_protocol::magnet::CMD_LIGHTING, 2));
    }

    #[test]
    fn the_magnet_actuation_read_back_and_write_go_through_the_bridge() {
        use aether_protocol::magnet as pm;
        // Version 1.0.9 and every key: fixed mode, 1.25 mm, dead band 0.04 mm.
        let hw = MockHardware::with_reply(std::sync::Arc::new(|req: &[u8]| {
            let f = &req[1..];
            let body = &f[4..4 + f[1] as usize];
            let out = match f[2] {
                pm::CMD_SYS if body[0] == 1 => vec![0, 1, 0x09, 1],
                pm::CMD_KEY_CONFIG if body[0] == pm::OP_READ => {
                    let mut out = vec![0];
                    for r in body[1..].chunks_exact(4) {
                        let v: u16 = match r[1] {
                            pm::PROP_MODE => 0x10,
                            pm::PROP_ACTUATION => 1250,
                            _ => 40,
                        };
                        out.extend([r[0], r[1], v as u8, (v >> 8) as u8]);
                    }
                    out
                }
                _ => return vec![],
            };
            let mut r = vec![0u8; 64];
            (r[0], r[1], r[2]) = (0xDC, out.len() as u8, f[2] | 0x80);
            r[4..4 + out.len()].copy_from_slice(&out);
            vec![r]
        }));
        let w = hw.writes.clone();
        let b = bridge_with("wire-magnet-rb", hw);
        assert_eq!(b.call("select_board", &[json!("aula-win68he-max")])["ok"], true);
        assert_eq!(b.call("connect", &[])["ok"], true);
        let r = b.call("verify_actuation", &[json!(["W"])]);
        assert_eq!(r, json!({"ok": true, "actuation_mm": {"W": 1.25}}), "no trigger block, like Python");
        w.lock().unwrap().clear();
        let r = b.call("set_trigger_codes", &[json!(["W"]), json!(0.8), json!(0.1), json!(0.2), json!(12)]);
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(w.lock().unwrap().len(), 1, "one 0x23 frame");
    }

    #[test]
    fn the_sayo_board_opens_inert() {
        for (slug, name) in [("aula-win60he-pro", "wire-sayo")] {
            let hw = MockHardware::alive();
            let w = hw.writes.clone();
            let b = bridge_with(name, hw);
            assert_eq!(b.call("select_board", &[json!(slug)])["ok"], true, "{slug}");
            assert_eq!(b.call("connect", &[])["ok"], true, "{slug}");
            w.lock().unwrap().clear();
            let r = b.call("set_light", &[json!(0), json!(1), json!(2), json!(3)]);
            assert_eq!((r["ok"].clone(), r["unsupported"].clone()), (json!(false), json!(true)), "{slug}");
            assert!(w.lock().unwrap().is_empty(), "{slug}: an undriven board is never written to");
        }
    }

    #[test]
    fn the_mini60_max_gets_lighting_and_refuses_every_other_write() {
        let hw = MockHardware::alive();
        let w = hw.writes.clone();
        let b = bridge_with("wire-max", hw);
        assert_eq!(b.call("select_board", &[json!("aula-mini60he-max")])["ok"], true);
        assert_eq!(b.call("connect", &[])["ok"], true);
        w.lock().unwrap().clear();
        // mode 2, the colour, brightness 5, speed 4: the frame of the issue-#4 capture
        let r = b.call("set_light", &[json!(2), json!(0x90), json!(0xee), json!(0x90), json!(5), json!(4)]);
        assert_eq!(r["ok"], true, "{r}");
        let mut want = vec![0u8; 65];
        want[1..25].copy_from_slice(&[0xaa, 0x23, 0x10, 0, 0, 0, 1, 0, 2, 0x90, 0xee, 0x90, 0xff, 0, 0, 0,
                                      0, 5, 4, 0, 0, 0, 0xaa, 0x55]);
        assert_eq!(*w.lock().unwrap(), vec![want]);
        w.lock().unwrap().clear();
        let d = b.sess().drv.clone().unwrap();
        for f in ["actuation", "per_key_rgb", "host_effects", "host_stream", "deadband", "macros", "socd",
                  "key_remap", "advanced_keys", "travel_stream", "raw", "original_backup"] {
            assert!(!d.supports(f), "{f}");
        }
        for (method, args) in [
            ("set_trigger_codes", vec![json!(["W"]), json!(1.5)]),
            ("set_trigger_all", vec![json!(1.5)]),
            ("set_custom_colors", vec![json!({"W": [1, 2, 3]})]),
            ("set_deadband_codes", vec![json!(["W"]), json!(0.1), json!(0.1)]),
            ("set_socd", vec![json!([["A", "D", 1]])]),
            ("set_remap", vec![json!(["W"]), json!(4)]),
            ("set_poll", vec![json!(1)]),
        ] {
            let r = b.call(method, &args);
            assert_eq!(r["ok"], false, "{method}: {r}");
        }
        assert!(w.lock().unwrap().is_empty(), "{:?}", w.lock().unwrap());
    }

    #[test]
    fn offline_stats_follow_each_protocols_travel_stream() {
        use crate::boards::Registry;
        let reg = Registry::load(&root()).unwrap();
        let stats = |slug: &str| {
            let p = reg.by_slug(slug).unwrap().clone();
            Bridge::stats_supported_for(true, &p, None)
        };
        assert!(stats("aula-win60-he"));
        assert!(!stats("aula-mini60he-pro"));
        assert!(!stats("aula-mini60he-pro-24g"));
        assert!(!stats("aula-mini60he-max"));
        assert!(!stats("aula-win60he-pro"));
        // The magnet's travel stream is SOURCE-ONLY: only with AETHER_EXPERIMENTAL=magnet.
        assert_eq!(stats("aula-win68he-max"), super::super::session::experimental_flags().iter().any(|f| f == "magnet"));
    }
}
