//! The submit-a-board wizard (app_web.py "board submission"): HID listing,
//! input capture, the validated submission file and the issue-form link.
//!
//! A recognised, connected board is captured through the app's own driver
//! (Travel Test armed, raw reports polled, disarmed on stop). Anything else
//! gets a fresh handle that is only ever READ: unknown hardware is never
//! written to.

use super::*;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Max reports kept per capture, and per key on a recognised board.
pub const CAP_MAX_REPORTS: usize = 512;
pub const CAP_MAX_PER_KEY: usize = 6;
pub const SCHEMA_ID: &str = "aether-board-submission/1";
const SIZES: [&str; 4] = ["60", "65", "75", "tkl"];
const GITHUB_REPO: &str = "MrWhosNexus/Aether-HE";

pub struct Capture {
    pub buf: Arc<Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// Captured on the app's driver (armed): disarm on stop, never close.
    shared: Option<Arc<dyn Driver>>,
}

impl Capture {
    fn halt(&mut self) -> Option<Arc<dyn Driver>> {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let deadline = Instant::now() + Duration::from_millis(300);
            while !t.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            if t.is_finished() {
                let _ = t.join();
            }
        }
        self.shared.take()
    }
}

/// `list_hid_devices` grouping: one row per (vid, pid, interface), every
/// usage page of that interface listed.
pub fn group_devices(rows: &[aether_device::session::HidRow]) -> Value {
    let mut order: Vec<(u16, u16, i32)> = Vec::new();
    let mut groups: BTreeMap<(u16, u16, i32), Value> = BTreeMap::new();
    for d in rows {
        let key = (d.vid, d.pid, d.interface_number);
        let up = format!("0x{:04x}", d.usage_page);
        match groups.get_mut(&key) {
            None => {
                order.push(key);
                groups.insert(key, json!({
                    "path": d.path, "vid": format!("0x{:04x}", d.vid), "pid": format!("0x{:04x}", d.pid),
                    "manufacturer": d.manufacturer, "product": d.product,
                    "usage_page": up, "usage_pages": [up], "interface_number": d.interface_number,
                }));
            }
            Some(g) => {
                let pages = g["usage_pages"].as_array_mut().unwrap();
                if !pages.iter().any(|p| p == &json!(up)) {
                    pages.push(json!(up));
                }
            }
        }
    }
    json!({"ok": true, "devices": order.iter().map(|k| groups[k].clone()).collect::<Vec<_>>()})
}

/// `board_submission.validate_submission`: human-readable errors, `[]` = valid.
pub fn validate_submission(obj: &Value) -> Vec<String> {
    let mut e = Vec::new();
    let Some(o) = obj.as_object() else { return vec!["top-level value must be a JSON object".into()] };
    if o.get("schema") != Some(&json!(SCHEMA_ID)) {
        e.push(format!("schema must be \"{SCHEMA_ID}\""));
    }
    let nonempty = |v: Option<&Value>| v.and_then(Value::as_str).is_some_and(|s| !s.is_empty());
    match o.get("device").and_then(Value::as_object) {
        None => e.push("\"device\" must be an object".into()),
        Some(d) => {
            for f in ["vid", "pid"] {
                if !nonempty(d.get(f)) {
                    e.push(format!("device.{f} is required (non-empty string)"));
                }
            }
        }
    }
    match o.get("meta").and_then(Value::as_object) {
        None => e.push("\"meta\" must be an object".into()),
        Some(m) => {
            for f in ["brand", "model"] {
                if !nonempty(m.get(f)) {
                    e.push(format!("meta.{f} is required"));
                }
            }
            if !m.get("size").and_then(Value::as_str).is_some_and(|s| SIZES.contains(&s)) {
                e.push("meta.size must be one of ['60', '65', '75', 'tkl']".into());
            }
        }
    }
    match o.get("input_capture").and_then(Value::as_object) {
        None => e.push("\"input_capture\" must be an object".into()),
        Some(c) => match c.get("reports").and_then(Value::as_array) {
            None => e.push("input_capture.reports must be an array".into()),
            Some(reps) => {
                for (i, r) in reps.iter().enumerate() {
                    let hex = r.as_object().map(|m| match m.get("hex") {
                        None => "x".to_string(),
                        Some(Value::String(s)) => s.clone(),
                        Some(Value::Null) => "None".into(),
                        Some(v) => v.to_string(),
                    });
                    if !hex.is_some_and(|h| h.chars().all(|c| c.is_ascii_hexdigit())) {
                        e.push(format!("input_capture.reports[{i}].hex must be hex"));
                        break;
                    }
                }
            }
        },
    }
    e
}

/// `_is_submission_url`: only this repo's new-issue form over https.
pub fn is_submission_url(url: &str) -> bool {
    if url.len() > 8192 || url.chars().any(|c| (c as u32) <= 32 || c as u32 == 127) {
        return false;
    }
    let Some(rest) = url.strip_prefix("https://github.com/") else { return false };
    let path = rest.split('?').next().unwrap_or("");
    !url.contains('#') && path == format!("{GITHUB_REPO}/issues/new")
}

/// `board-<slug>-<YYYYmmdd-HHMMSS>.json`, slug from meta.model.
pub fn submission_file_name(obj: &Value, stamp: &str) -> String {
    let model = obj.get("meta").and_then(|m| m.get("model")).and_then(Value::as_str).unwrap_or("board");
    let slug: String = model.to_lowercase().chars().filter(|c| c.is_alphanumeric() || *c == '-').collect();
    let slug = if slug.is_empty() { "board".into() } else { slug };
    format!("board-{slug}-{stamp}.json")
}

/// Local time `YYYYmmdd-HHMMSS` (`time.strftime`).
fn local_stamp() -> String {
    let (y, mo, d, h, mi, s) = local_now();
    format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}")
}

#[cfg(windows)]
fn local_now() -> (u16, u16, u16, u16, u16, u16) {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: GetLocalTime fills one SYSTEMTIME.
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    (t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

#[cfg(not(windows))]
fn local_now() -> (u16, u16, u16, u16, u16, u16) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    // civil-from-days (UTC; good enough for a file name off Windows)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y as u16, m as u16, d as u16, (rem / 3600) as u16, (rem % 3600 / 60) as u16, (rem % 60) as u16)
}

fn hex(r: &[u8]) -> String {
    r.iter().map(|b| format!("{b:02x}")).collect()
}

impl Bridge {
    pub(crate) fn list_hid_devices(&self) -> Value {
        group_devices(&self.hw.hid_rows())
    }

    fn parse_id(v: &Value) -> Option<u16> {
        let s = match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => return None,
        };
        let t = s.trim();
        u16::from_str_radix(t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t), 16).ok()
    }

    /// open_capture(path, vid=None, pid=None)
    pub(crate) fn open_capture(&self, a: &[Value]) -> Value {
        let mut s = self.sess();
        self.stop_capture_locked(&mut s);
        let path = arg(a, 0).as_str().unwrap_or("").to_string();
        let buf = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let t0 = Instant::now();
        // Recognised + connected + speaks the travel stream -> shared, armed.
        let ids = (Self::parse_id(arg(a, 1)), Self::parse_id(arg(a, 2)));
        let recognised = ids == (Some(s.board.vid), Some(s.board.pid));
        let shared = match (&s.drv, &s.km) {
            (Some(d), Some(km)) if recognised && d.supports("travel_stream") => Some((d.clone(), km.indices())),
            _ => None,
        };
        let (b, sp) = (buf.clone(), stop.clone());
        let thread = if let Some((d, idxs)) = shared.clone() {
            // The live reader pauses (owners kept) so the two loops never share the stream.
            if let Some(mut r) = s.reader.take() {
                r.stop();
            }
            *self.depth.write().unwrap() = None;
            let _ = d.open_trigger_test(&idxs);
            std::thread::spawn(move || {
                let mut last_arm = Instant::now();
                let mut kept = 0usize;
                let mut per_key: BTreeMap<Vec<u8>, usize> = BTreeMap::new();
                let mut got = Vec::new();
                while !sp.load(Ordering::SeqCst) && kept < CAP_MAX_REPORTS {
                    if last_arm.elapsed() > Duration::from_millis(800) {
                        last_arm = Instant::now();
                        let _ = d.open_trigger_test(&idxs);
                    }
                    got.clear();
                    if d.poll_raw(&mut got).is_err() {
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                    let mut any = false;
                    for r in &got {
                        // A travel frame is one key (row/col); others are keyed by the frame.
                        let kid = if r.len() >= 11 && r[1] == 33 && r[5] == 5 { vec![r[7], r[8]] } else { r.clone() };
                        let n = per_key.entry(kid).or_insert(0);
                        if *n >= CAP_MAX_PER_KEY {
                            continue;
                        }
                        *n += 1;
                        b.lock().unwrap().push(json!({"t": t0.elapsed().as_millis() as u64, "hex": hex(r)}));
                        kept += 1;
                        any = true;
                        if kept >= CAP_MAX_REPORTS {
                            break;
                        }
                    }
                    if !any {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
            })
        } else {
            let mut dev = match self.hw.open_read_only(&path) {
                Ok(l) => l,
                Err(e) => return fail(e),
            };
            std::thread::spawn(move || {
                let mut last: Option<Vec<u8>> = None;
                let mut kept = 0usize;
                while !sp.load(Ordering::SeqCst) && kept < CAP_MAX_REPORTS {
                    match dev.read(50) {
                        Err(_) => break,
                        Ok(Some(r)) => {
                            if last.as_ref() == Some(&r) {
                                continue; // consecutive duplicate telemetry frame
                            }
                            b.lock().unwrap().push(json!({"t": t0.elapsed().as_millis() as u64, "hex": hex(&r)}));
                            last = Some(r);
                            kept += 1;
                        }
                        Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                    }
                }
                // `dev` (read-only, never written) closes when the thread ends.
            })
        };
        // Installed while `s` is still held (lock order: `s`, then `capture`): a concurrent
        // disconnect / select_board / stop_capture either ran before this call or sees the capture.
        *self.capture.lock().unwrap() = Some(Capture {
            buf, stop, thread: Some(thread), shared: shared.map(|(d, _)| d),
        });
        drop(s);
        ok()
    }

    pub(crate) fn read_capture(&self) -> Value {
        let cap = self.capture.lock().unwrap();
        let Some(c) = cap.as_ref() else { return json!({"ok": true, "reports": [], "count": 0}) };
        let out: Vec<Value> = std::mem::take(&mut *c.buf.lock().unwrap());
        let n = out.len();
        json!({"ok": true, "reports": out, "count": n})
    }

    pub(crate) fn stop_capture(&self) -> Value {
        let mut s = self.sess();
        self.stop_capture_locked(&mut s);
        ok()
    }

    /// Lock order: session, then the capture slot.
    pub(crate) fn stop_capture_locked(&self, s: &mut super::session::Session) {
        let taken = self.capture.lock().unwrap().take();
        if let Some(mut c) = taken {
            if let Some(d) = c.halt() {
                // The app's handle: disarm what we armed, never close it, and
                // bring the paused live reader back for its owners.
                let _ = d.close_trigger_test();
                self.restore_shared_reader(s);
            }
        }
    }

    pub(crate) fn capture_running(&self) -> bool {
        self.capture.lock().unwrap().as_ref().is_some_and(|c| c.thread.as_ref().is_some_and(|t| !t.is_finished()))
    }

    pub(crate) fn save_submission(&self, obj: &Value) -> Value {
        let mut obj = obj.clone();
        if let Some(meta) = obj.get_mut("meta").and_then(Value::as_object_mut) {
            for k in ["brand", "model", "form_factor"] {
                if let Some(Value::String(s)) = meta.get_mut(k) {
                    *s = s.trim().to_string();
                }
            }
        }
        let errors = validate_submission(&obj);
        if !errors.is_empty() {
            return json!({"ok": false, "errors": errors});
        }
        let dir = self.settings.path().parent().map(|p| p.join("submissions")).unwrap_or_else(|| self.udd.join("submissions"));
        let path = dir.join(submission_file_name(&obj, &local_stamp()));
        let r = std::fs::create_dir_all(&dir)
            .and_then(|_| std::fs::write(&path, serde_json::to_string_pretty(&obj).unwrap_or_default()));
        match r {
            Ok(()) => json!({"ok": true, "path": path.display().to_string()}),
            Err(e) => json!({"ok": false, "errors": [e.to_string()]}),
        }
    }

    pub(crate) fn open_submission_url(&self, url: &Value) -> Value {
        match url.as_str().filter(|u| is_submission_url(u)) {
            Some(u) => {
                crate::single::open_in_browser(u);
                ok()
            }
            None => fail("refused: not the Aether issue form"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aether_device::session::HidRow;

    fn row(path: &str, iface: i32, page: u16) -> HidRow {
        HidRow { path: path.into(), vid: 0x2E3C, pid: 0xC365, manufacturer: "Aula".into(),
                 product: "WIN 60 HE".into(), usage_page: page, interface_number: iface }
    }

    #[test]
    fn devices_group_by_interface_with_every_usage_page() {
        let g = group_devices(&[row("a", 2, 0xFF1B), row("b", 2, 0x0001), row("c", 0, 0x0001), row("d", 2, 0xFF1B)]);
        let d = g["devices"].as_array().unwrap();
        assert_eq!(d.len(), 2);
        assert_eq!(d[0]["path"], "a");
        assert_eq!(d[0]["usage_pages"], json!(["0xff1b", "0x0001"]));
        assert_eq!(d[0]["vid"], "0x2e3c");
    }

    #[test]
    fn submission_validation_matches_python() {
        assert_eq!(validate_submission(&json!([])), vec!["top-level value must be a JSON object"]);
        let ok = json!({"schema": SCHEMA_ID, "device": {"vid": "0x1", "pid": "0x2"},
                        "meta": {"brand": "A", "model": "B", "size": "60"},
                        "input_capture": {"reports": [{"hex": "01ff"}]}});
        assert!(validate_submission(&ok).is_empty());
        let mut bad = ok.clone();
        bad["meta"]["size"] = json!("40");
        bad["input_capture"]["reports"] = json!([{"hex": "zz"}, {"hex": "qq"}]);
        assert_eq!(validate_submission(&bad), vec![
            "meta.size must be one of ['60', '65', '75', 'tkl']", "input_capture.reports[0].hex must be hex"]);
        assert_eq!(submission_file_name(&ok, "20261214-101500"), "board-b-20261214-101500.json");
        assert_eq!(submission_file_name(&json!({"meta": {"model": "Win 60/HE"}}), "x"), "board-win60he-x.json");
    }

    /// open_capture racing select_board (which stops a capture): whichever order they run in,
    /// a capture armed on the app's driver is never left behind a session that no longer owns
    /// that driver. (Python's disconnect does not stop a capture either, so it is not used.)
    #[test]
    fn a_board_switch_right_after_open_never_leaves_a_stale_capture() {
        use super::super::testkit::*;
        for round in 0..40 {
            let b = Arc::new(bridge_with(&format!("cap-race-{round}"), MockHardware::alive()));
            assert_eq!(b.call("connect", &[])["ok"], true);
            let open = {
                let b = b.clone();
                std::thread::spawn(move || b.call("open_capture", &[json!("p"), json!("0x2e3c"), json!("0xc365")]))
            };
            let switch = {
                let b = b.clone();
                std::thread::spawn(move || b.call("select_board", &[json!("aula-mini60he-pro")]))
            };
            assert_eq!(open.join().unwrap()["ok"], true);
            assert_eq!(switch.join().unwrap()["ok"], true);
            let s = b.sess();
            let slot = b.capture.lock().unwrap();
            if let Some(shared) = slot.as_ref().and_then(|c| c.shared.as_ref()) {
                let cur = s.drv.as_ref().expect("a shared capture needs the session's driver");
                assert!(Arc::ptr_eq(shared, cur), "round {round}: capture armed on a driver the session dropped");
            }
        }
    }

    #[test]
    fn stop_right_after_open_always_sees_and_stops_the_capture() {
        use super::super::testkit::*;
        for round in 0..20 {
            let b = Arc::new(bridge_with(&format!("cap-visible-{round}"), MockHardware::alive()));
            assert_eq!(b.call("connect", &[])["ok"], true);
            b.call("open_analog_codes", &[json!([])]);
            let stopper = {
                let b = b.clone();
                std::thread::spawn(move || {
                    // Starts only once open_capture has returned: it must find the capture.
                    b.call("stop_capture", &[])
                })
            };
            assert_eq!(b.call("open_capture", &[json!("p"), json!("0x2e3c"), json!("0xc365")])["ok"], true);
            // Whatever the interleaving, the capture slot is consistent with the reader:
            // armed capture <=> the live reader is paused.
            stopper.join().unwrap();
            let armed = b.capture.lock().unwrap().is_some();
            assert_eq!(b.sess().reader.is_none(), armed, "round {round}");
            assert_eq!(b.call("stop_capture", &[])["ok"], true);
            assert!(b.capture.lock().unwrap().is_none());
            assert!(!b.capture_running());
            assert!(b.sess().reader.is_some(), "stop gives the reader back");
        }
    }

    #[test]
    fn only_the_issue_form_url_is_opened() {
        assert!(is_submission_url("https://github.com/MrWhosNexus/Aether-HE/issues/new?title=x&body=y"));
        assert!(!is_submission_url("https://github.com/MrWhosNexus/Aether-HE/issues/new#x"));
        assert!(!is_submission_url("https://evil.com/MrWhosNexus/Aether-HE/issues/new"));
        assert!(!is_submission_url("http://github.com/MrWhosNexus/Aether-HE/issues/new"));
        assert!(!is_submission_url("https://github.com/MrWhosNexus/Aether-HE/issues/new?a=b c"));
        assert!(!is_submission_url("file:///C:/Windows/system32/calc.exe"));
    }
}
