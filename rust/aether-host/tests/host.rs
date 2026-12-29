//! aether-host tests. Every OS touch point is a fake: no audio device, no
//! process, no ViGEmBus, no pad. Shapes are compared with host.json
//! (tools/golden/gen_host_golden.py, from the Python reference).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use aether_effects::music::{MusicShared, RATE};
use aether_effects::overlays::{OverlayLayer, Pomodoro};
use aether_host::gamepad::*;
use aether_host::music_capture::*;
use aether_host::sensors::*;
use aether_host::Platform;
use serde_json::{json, Value};

fn golden() -> Value {
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/host.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn until(what: &str, f: impl Fn() -> bool) {
    let t0 = Instant::now();
    while !f() {
        assert!(t0.elapsed() < Duration::from_secs(3), "timed out waiting for {what}");
        sleep(Duration::from_millis(2));
    }
}

// ======================= music_capture =======================

#[derive(Default)]
struct Script {
    device: Option<(String, String)>,
    enter_err: Option<String>,
    enter_gate: bool, // true = enter() blocks until cleared
    open_fail: bool,
    read_err_after: Option<usize>, // blocks before the stream dies
    opens: usize,
    leaves: usize,
    closes: usize,
    silent: bool,
}

type Sc = Arc<Mutex<Script>>;

struct FakeBackend(Sc);
struct FakeStream {
    sc: Sc,
    n: usize,
    phase: usize,
}

impl CaptureBackend for FakeBackend {
    fn enter(&mut self) -> Result<(), String> {
        while self.0.lock().unwrap().enter_gate {
            sleep(Duration::from_millis(2));
        }
        match self.0.lock().unwrap().enter_err.clone() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
    fn leave(&mut self) {
        self.0.lock().unwrap().leaves += 1;
    }
    fn default_device(&mut self) -> Option<(String, String)> {
        self.0.lock().unwrap().device.clone()
    }
    fn open(&mut self, _id: &str, rate: u32, frames: usize) -> Result<Box<dyn CaptureStream>, String> {
        let mut s = self.0.lock().unwrap();
        s.opens += 1;
        assert_eq!((rate, frames), (48000, 480));
        if s.open_fail {
            return Err("busy".into());
        }
        Ok(Box::new(FakeStream { sc: self.0.clone(), n: 0, phase: 0 }))
    }
}

impl CaptureStream for FakeStream {
    fn read(&mut self) -> Result<Vec<f32>, String> {
        sleep(Duration::from_millis(5));
        let (after, silent) = {
            let s = self.sc.lock().unwrap();
            (s.read_err_after, s.silent)
        };
        if let Some(a) = after {
            if self.n >= a {
                return Err("device gone".into());
            }
        }
        self.n += 1;
        if silent {
            return Ok(Vec::new());
        }
        let b: Vec<f32> = (0..480)
            .map(|i| (0.5 * (2.0 * std::f64::consts::PI * 1000.0 * (self.phase + i) as f64 / RATE).sin()) as f32)
            .collect();
        self.phase += 480;
        Ok(b)
    }
    fn close(&mut self) {
        self.sc.lock().unwrap().closes += 1;
    }
}

fn src(sc: &Sc, avail: (bool, Option<String>)) -> MusicSource {
    let sc2 = sc.clone();
    MusicSource::with_timing(
        MusicShared::new(),
        Arc::new(move || Box::new(FakeBackend(sc2.clone()))),
        avail,
        Duration::from_millis(20),
        Duration::from_millis(20),
    )
}

fn dev(id: &str) -> Option<(String, String)> {
    Some((id.into(), "Fake Speakers".into()))
}

#[test]
fn music_state_machine_and_levels() {
    let sc: Sc = Arc::new(Mutex::new(Script { device: dev("d1"), ..Default::default() }));
    let s = src(&sc, (true, None));
    assert_eq!(s.state(), State::Off);
    assert!(!s.running());
    s.start();
    s.start(); // idempotent
    until("listening", || s.state() == State::Listening);
    until("levels", || s.shared().snapshot().levels.iter().any(|&l| l > 0.5));
    assert!(s.shared().snapshot().live);
    assert_eq!(s.status()["device"], "Fake Speakers");
    s.stop();
    s.stop();
    assert_eq!(s.state(), State::Off);
    assert!(!s.running());
    assert!(!s.shared().snapshot().live);
    assert_eq!(sc.lock().unwrap().leaves, 1);
    assert_eq!(sc.lock().unwrap().closes, 1);
    // restart works
    s.start();
    until("listening again", || s.state() == State::Listening);
    s.stop();
    assert_eq!(sc.lock().unwrap().leaves, 2);
}

#[test]
fn music_no_device_error_and_retry_paths() {
    // no device
    let sc: Sc = Arc::new(Mutex::new(Script::default()));
    let s = src(&sc, (true, None));
    s.start();
    until("no_device", || s.state() == State::NoDevice);
    // the device appears -> the loop picks it up after the retry wait
    sc.lock().unwrap().device = dev("d1");
    until("listening", || s.state() == State::Listening);
    // default device changes -> re-acquire (a second open)
    sc.lock().unwrap().device = dev("d2");
    until("reopen", || sc.lock().unwrap().opens >= 2);
    // the stream dies -> no_device, then retried
    sc.lock().unwrap().read_err_after = Some(0);
    until("no_device after read error", || s.state() == State::NoDevice);
    sc.lock().unwrap().read_err_after = None;
    until("recovered", || s.state() == State::Listening);
    s.stop();

    // open failure -> no_device
    let sc: Sc = Arc::new(Mutex::new(Script { device: dev("d1"), open_fail: true, ..Default::default() }));
    let s = src(&sc, (true, None));
    s.start();
    until("open fail", || s.state() == State::NoDevice && sc.lock().unwrap().opens >= 2);
    let why = s.status()["reason"].as_str().unwrap_or_default().to_string();
    assert!(why.starts_with("Audio capture failed: "), "the device is there, so the real reason is shown: {why}");
    s.stop();

    // enter() fails -> error, thread ends
    let sc: Sc = Arc::new(Mutex::new(Script { enter_err: Some("boom".into()), ..Default::default() }));
    let s = src(&sc, (true, None));
    s.start();
    until("error", || s.state() == State::Error);
    until("thread ended", || !s.running());
    s.stop();
}

#[test]
fn music_unavailable_and_power_hook() {
    let sc: Sc = Arc::new(Mutex::new(Script { device: dev("d1"), ..Default::default() }));
    let s = src(&sc, (false, Some(MSG_NOT_WINDOWS.into())));
    s.start();
    assert_eq!(s.state(), State::Unavailable);
    assert!(!s.running());
    assert_eq!(sc.lock().unwrap().opens, 0);

    let s = src(&sc, (true, None));
    let mut hook = s.power_hook();
    hook(true);
    until("listening via hook", || s.state() == State::Listening);
    hook(false);
    assert_eq!(s.state(), State::Off);
}

#[test]
fn music_status_matches_python_shapes() {
    let g = golden();
    let entries = g["music_status"].as_array().unwrap();
    let find = |avail_ok: bool, state: &str, error: Option<&str>| -> Value {
        entries
            .iter()
            .find(|e| e["avail"][0] == avail_ok && e["state"] == state && e["error"].as_str() == error)
            .unwrap_or_else(|| panic!("no golden for {avail_ok} {state}"))["status"]
            .clone()
    };
    // idle (never started) and every reachable state, available
    let sc: Sc = Arc::new(Mutex::new(Script::default()));
    let s = src(&sc, (true, None));
    assert_eq!(s.status(), find(true, "off", None));
    // starting: enter() blocks
    sc.lock().unwrap().enter_gate = true;
    s.start();
    assert_eq!(s.status(), find(true, "starting", None));
    sc.lock().unwrap().enter_gate = false;
    until("no_device", || s.state() == State::NoDevice);
    assert_eq!(s.status(), find(true, "no_device", None));
    sc.lock().unwrap().device = dev("d1");
    until("listening", || s.state() == State::Listening);
    assert_eq!(s.status(), find(true, "listening", None));
    s.stop();
    assert_eq!(s.status(), find(true, "off", None));
    let sc: Sc = Arc::new(Mutex::new(Script { enter_err: Some("boom".into()), ..Default::default() }));
    let s = src(&sc, (true, None));
    s.start();
    until("error", || s.state() == State::Error);
    assert_eq!(s.status(), find(true, "error", Some("boom")));
    s.stop();
    // unavailable: the state is reported as "unavailable" whatever it was
    let s = src(&sc, (false, Some(MSG_NOT_WINDOWS.into())));
    assert_eq!(s.status(), find(false, "off", None));
    s.start();
    assert_eq!(s.status(), find(false, "off", None));
    // never opens a device and has the same keys as Python's source-less answer
    let keys: Vec<String> = idle_status().as_object().unwrap().keys().cloned().collect();
    let mut want: Vec<String> = g["music_idle_keys"].as_array().unwrap().iter().map(|k| k.as_str().unwrap().to_string()).collect();
    want.sort();
    let mut keys = keys;
    keys.sort();
    assert_eq!(keys, want);
    let (ok, reason) = availability();
    assert_eq!(ok, reason.is_none());
    if cfg!(target_os = "macos") {
        assert!(ok || reason.as_deref() == Some(MSG_MACOS_TOO_OLD));
    } else {
        assert_eq!(ok, cfg!(windows));
    }
}

// ======================= sensors =======================

#[test]
fn proc_parsers_match_python() {
    let g = golden();
    for r in g["sensors"]["proc_stat"].as_array().unwrap() {
        let want = r[1].as_array().map(|a| (a[0].as_u64().unwrap(), a[1].as_u64().unwrap()));
        assert_eq!(parse_proc_stat(r[0].as_str().unwrap()), want, "{r}");
    }
    for r in g["sensors"]["meminfo"].as_array().unwrap() {
        assert_eq!(parse_meminfo(r[0].as_str().unwrap()), r[1].as_f64(), "{r}");
    }
}

#[test]
fn gpu_probe_matches_python() {
    let g = golden();
    for c in g["gpu"].as_array().unwrap() {
        let seq: Vec<String> = c["seq"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect();
        let it = Arc::new(Mutex::new(seq.into_iter()));
        let mut p = GpuProbe::new(
            c["exe"].as_str().map(|s| s.to_string()),
            Box::new(move |_| match it.lock().unwrap().next().unwrap().as_str() {
                "RAISE" => Err("x".into()),
                v => Ok(v.to_string()),
            }),
        );
        for step in c["out"].as_array().unwrap() {
            let r = p.read();
            assert_eq!(r, step[0].as_f64());
            assert_eq!(p.available(), step[1].as_bool().unwrap());
            assert_eq!(p.reason().as_deref(), step[2].as_str());
        }
    }
    let n = &g["gpu_none"];
    let mut p = GpuProbe::new(None, Box::new(|_| Ok(String::new())));
    assert_eq!((p.available(), p.reason().unwrap(), p.read()), (false, n[1].as_str().unwrap().to_string(), None));
    assert!(!p.info().available);
}

#[test]
fn sensors_and_sampler_thread_with_fakes() {
    let reads = Arc::new(AtomicUsize::new(0));
    let r2 = reads.clone();
    let mut tick = 0u64;
    let sensors = SystemSensors::with_fns(
        Box::new(move || {
            r2.fetch_add(1, Ordering::SeqCst);
            tick += 1;
            Some((tick * 50, tick * 100)) // always 50% busy
        }),
        Box::new(|| Some(0.4)),
        None,
    );
    let layer = Arc::new(OverlayLayer::new(BTreeMap::new(), vec![], Pomodoro::default(), true));
    let gate_open = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let g2 = gate_open.clone();
    let sampler = SamplerThread::new(layer.clone(), Box::new(sensors), Some(Box::new(move || g2.load(Ordering::SeqCst))), Duration::from_millis(10));
    layer.set_enabled("cpu", true);
    layer.set_enabled("ram", true);
    sampler.start();
    sampler.start(); // idempotent
    assert!(sampler.running());
    sleep(Duration::from_millis(60));
    assert_eq!(reads.load(Ordering::SeqCst), 0, "a closed gate reads nothing");
    gate_open.store(true, Ordering::SeqCst);
    until("values", || layer.value("cpu").is_some() && layer.value("ram").is_some());
    assert_eq!(layer.value("cpu"), Some(0.5));
    assert_eq!(layer.value("ram"), Some(0.4));
    sampler.stop();
    sampler.stop();
    assert!(!sampler.running());
    let n = reads.load(Ordering::SeqCst);
    sleep(Duration::from_millis(40));
    assert_eq!(reads.load(Ordering::SeqCst), n, "no reads after stop");
    sampler.start();
    assert!(sampler.running());
}

#[test]
fn system_sensors_probe_and_gpu_info() {
    let mut s = SystemSensors::with_fns(Box::new(|| None), Box::new(|| Some(0.1)), None);
    assert_eq!(s.probe_ok(), (false, true));
    assert!(!s.gpu_info().available);
    let p = GpuProbe::new(Some("x".into()), Box::new(|_| Ok("50".into())));
    let mut s = SystemSensors::with_fns(Box::new(|| Some((1, 2))), Box::new(|| Some(0.1)), Some(p));
    use aether_effects::overlays::SensorSource;
    assert_eq!(s.gpu_load(), Some(0.5));
    assert!(s.gpu_info().available);
}

#[cfg(windows)]
#[test]
#[ignore = "reads this PC's real CPU/memory counters; run by hand with --ignored"]
fn real_os_reads_are_sane() {
    // plain system-counter reads; no device, no process
    let a = read_cpu_counters().expect("GetSystemTimes");
    sleep(Duration::from_millis(30));
    let b = read_cpu_counters().unwrap();
    assert!(b.1 > a.1 && b.0 >= a.0);
    let m = read_memory_load().expect("GlobalMemoryStatusEx");
    assert!((0.0..=1.0).contains(&m) && m > 0.0);
}

#[test]
#[ignore = "scans this PC's real PATH folders; run by hand with --ignored"]
fn which_finds_nothing_for_nonsense() {
    assert!(which("definitely-not-a-real-binary-name-xyz").is_none());
}

// ======================= gamepad =======================

#[derive(Default)]
struct PadLog {
    frames: Vec<PadFrame>,
    created: usize,
    dropped: usize,
    probes: usize,
}

struct FakePadBackend {
    log: Arc<Mutex<PadLog>>,
    create_err: Option<String>,
    probe: bool,
    fail_updates_after: Option<usize>,
}

struct FakePad(Arc<Mutex<PadLog>>, Option<usize>);

impl Pad for FakePad {
    fn update(&mut self, f: &PadFrame) -> Result<(), String> {
        let mut l = self.0.lock().unwrap();
        if let Some(n) = self.1 {
            if l.frames.len() >= n {
                return Err("gone".into());
            }
        }
        l.frames.push(*f);
        Ok(())
    }
}
impl Drop for FakePad {
    fn drop(&mut self) {
        self.0.lock().unwrap().dropped += 1;
    }
}

impl PadBackend for FakePadBackend {
    fn create(&self) -> Result<Box<dyn Pad>, String> {
        if let Some(e) = &self.create_err {
            return Err(e.clone());
        }
        self.log.lock().unwrap().created += 1;
        Ok(Box::new(FakePad(self.log.clone(), self.fail_updates_after)))
    }
    fn probe(&self) -> bool {
        self.log.lock().unwrap().probes += 1;
        self.probe
    }
}

struct Env {
    svc: GamepadService,
    log: Arc<Mutex<PadLog>>,
    depths: Arc<Mutex<BTreeMap<usize, f64>>>,
    acquired: Arc<AtomicUsize>,
    released: Arc<AtomicUsize>,
}

fn env(platform: Platform, loaded: bool, create_err: Option<&str>, probe: bool) -> Env {
    let log = Arc::new(Mutex::new(PadLog::default()));
    let depths: Arc<Mutex<BTreeMap<usize, f64>>> = Arc::new(Mutex::new(BTreeMap::new()));
    let (acq, rel) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (a2, r2, d2) = (acq.clone(), rel.clone(), depths.clone());
    let hooks = GamepadHooks {
        acquire_reader: Box::new(move || {
            a2.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }),
        release_reader: Box::new(move || {
            r2.fetch_add(1, Ordering::SeqCst);
        }),
        depths: Arc::new(move || d2.lock().unwrap().clone()),
        code_of: Arc::new(|i| match i {
            10 => Some("A".into()),
            11 => Some("D".into()),
            12 => Some("W".into()),
            13 => Some("Space".into()),
            _ => None,
        }),
    };
    let backend: Option<Arc<dyn PadBackend>> = if loaded {
        Some(Arc::new(FakePadBackend { log: log.clone(), create_err: create_err.map(|s| s.to_string()), probe, fail_updates_after: None }))
    } else {
        None
    };
    let svc = GamepadService::with_backend(platform, backend, hooks).with_tick(Duration::from_millis(2));
    Env { svc, log, depths, acquired: acq, released: rel }
}

fn plat(name: &str) -> Platform {
    match name {
        "win32" => Platform::Windows,
        "linux" => Platform::Linux,
        _ => Platform::MacOs,
    }
}

#[test]
fn status_shapes_match_python() {
    for c in golden()["gamepad_combos"].as_array().unwrap() {
        let p = plat(c["platform"].as_str().unwrap());
        let loaded = !c["backend"].is_null();
        let e = env(p, loaded, None, true);
        assert_eq!(backend_status(p, loaded), c["backend_status"], "{c}");
        assert_eq!(platform_capable(p, loaded), c["platform_capable"].as_bool().unwrap());
        assert_eq!(e.svc.platform_info(), c["platform_info"], "platform_info {}", c["platform"]);
        assert_eq!(e.svc.status(), c["gamepad_status"], "gamepad_status {} {}", c["platform"], c["backend"]);
        assert_eq!(e.log.lock().unwrap().created, 0, "status must never plug in a pad");
    }
}

#[test]
fn vigembus_probe_is_cached_and_never_on_platform_info() {
    let e = env(Platform::Windows, true, None, false);
    e.svc.platform_info();
    assert_eq!(e.log.lock().unwrap().probes, 0);
    assert_eq!(e.svc.status()["vigembus"], false);
    e.svc.status();
    assert_eq!(e.log.lock().unwrap().probes, 1);
}

#[test]
fn set_map_matches_python() {
    for c in golden()["set_map"].as_array().unwrap() {
        let e = env(Platform::Windows, true, None, true);
        let res = e.svc.set_map(&c["payload"]);
        assert_eq!(res, c["result"], "{}", c["payload"]);
    }
}

#[test]
fn compute_state_matches_python() {
    let g = golden();
    let load = |name: &str| -> Vec<KeyMap> {
        g["maps"][name].as_array().unwrap().iter().map(|m| KeyMap::new(m[0].as_str().unwrap(), m[1].as_str().unwrap(), m[2].as_i64().unwrap(), m[3].as_f64().unwrap())).collect()
    };
    assert_eq!(load("default"), default_driving_map());
    for u in g["updates"].as_array().unwrap() {
        let maps = load(u["map"].as_str().unwrap());
        let depths: BTreeMap<String, f64> = u["depths"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_f64().unwrap())).collect();
        let s = compute_state(&maps, &|k| depths.get(k).copied().unwrap_or(0.0), MAX_TRAVEL_MM);
        let f2 = |v: &Value| (v[0].as_f64().unwrap(), v[1].as_f64().unwrap());
        for (got, want, n) in [((s.lx, s.ly), f2(&u["l"]), "left"), ((s.rx, s.ry), f2(&u["r"]), "right")] {
            assert!((got.0 - want.0).abs() < 1e-12 && (got.1 - want.1).abs() < 1e-12, "{n} {u}: {got:?} vs {want:?}");
        }
        assert!((s.lt - u["lt"].as_f64().unwrap()).abs() < 1e-12, "{u}");
        assert!((s.rt - u["rt"].as_f64().unwrap()).abs() < 1e-12, "{u}");
        assert_eq!(s.buttons as u64, u["buttons"].as_u64().unwrap(), "{u}");
    }
}

#[test]
fn frame_integer_conversion() {
    let f = PadState { lx: -1.0, ly: 0.5, rx: 0.0, ry: 1.0, lt: 1.0, rt: 0.5, buttons: 0x1000 }.to_frame();
    assert_eq!((f.thumb_lx, f.thumb_ly, f.thumb_rx, f.thumb_ry), (-32767, 16383, 0, 32767));
    assert_eq!((f.left_trigger, f.right_trigger, f.buttons), (255, 127, 0x1000));
}

#[test]
fn capture_loop_drives_the_fake_pad() {
    let e = env(Platform::Windows, true, None, true);
    assert_eq!(e.svc.set_capture(true), json!({"ok": true}));
    assert_eq!(e.acquired.load(Ordering::SeqCst), 1);
    assert_eq!(e.svc.status()["capturing"], true);
    // idle board: the open() zero frame plus the loop's first push (like
    // Python, the first update after open always writes), then nothing
    until("first push", || e.log.lock().unwrap().frames.len() >= 2);
    sleep(Duration::from_millis(60));
    assert_eq!(e.log.lock().unwrap().frames.len(), 2);
    // W half-way down, A all the way, an unmapped key ignored
    *e.depths.lock().unwrap() = [(12usize, 1.775), (10, 3.4), (99, 3.0)].into_iter().collect();
    until("frame", || e.log.lock().unwrap().frames.len() >= 3);
    let f = *e.log.lock().unwrap().frames.last().unwrap();
    assert_eq!(f.thumb_lx, -32767);
    assert_eq!(f.right_trigger, 127);
    let n = e.log.lock().unwrap().frames.len();
    sleep(Duration::from_millis(50));
    assert_eq!(e.log.lock().unwrap().frames.len(), n, "unchanged depths are not re-sent");
    // Space past its 1.0 mm threshold presses A
    e.depths.lock().unwrap().insert(13, 1.2);
    until("button", || e.log.lock().unwrap().frames.last().unwrap().buttons == 0x1000);
    // off: zero frame, pad dropped (unplugged), reader released
    assert_eq!(e.svc.set_capture(false), json!({"ok": true}));
    assert_eq!(e.svc.status()["capturing"], false);
    let l = e.log.lock().unwrap();
    assert_eq!(*l.frames.last().unwrap(), PadFrame::default());
    assert_eq!((l.created, l.dropped), (1, 1));
    assert_eq!(e.released.load(Ordering::SeqCst), 1);
}

#[test]
fn enable_failure_paths_match_python() {
    // ViGEmBus missing -> hint for the UI; reader never acquired, claim released
    let e = env(Platform::Windows, true, Some("NotFound"), true);
    let r = e.svc.set_capture(true);
    assert_eq!(r["ok"], false);
    assert_eq!(r["needs_vigembus"], true);
    assert!(r["error"].as_str().unwrap().starts_with("vgamepad failed to create a virtual pad. Make sure ViGEmBus is installed (https://github.com/nefarius/ViGEmBus). ["));
    assert_eq!((e.acquired.load(Ordering::SeqCst), e.released.load(Ordering::SeqCst)), (0, 1));
    assert_eq!(e.svc.status()["capturing"], false);
    // no backend at all: Python's RuntimeError text, no install hint
    let e = env(Platform::MacOs, false, None, false);
    let r = e.svc.set_capture(true);
    assert_eq!(r["error"], format!("No virtual-gamepad backend available: {MACOS_UNSUPPORTED_REASON}"));
    assert_eq!(r["needs_vigembus"], false);
    let e = env(Platform::Other, false, None, false);
    assert!(e.svc.set_capture(true)["error"].as_str().unwrap().ends_with("only."));
    // a stream failure after the pad is open stops the loop
    let log = Arc::new(Mutex::new(PadLog::default()));
    let backend: Arc<dyn PadBackend> = Arc::new(FakePadBackend { log: log.clone(), create_err: None, probe: true, fail_updates_after: Some(1) });
    let depths = Arc::new(Mutex::new(BTreeMap::new()));
    let d2 = depths.clone();
    let hooks = GamepadHooks {
        acquire_reader: Box::new(|| Ok(())),
        release_reader: Box::new(|| {}),
        depths: Arc::new(move || d2.lock().unwrap().clone()),
        code_of: Arc::new(|_| Some("A".into())),
    };
    let svc = GamepadService::with_backend(Platform::Windows, Some(backend), hooks).with_tick(Duration::from_millis(2));
    svc.set_capture(true);
    depths.lock().unwrap().insert(1, 2.0);
    until("loop ended", || svc.status()["capturing"] == false);
}

#[test]
fn set_map_applies_live_and_reopens() {
    let e = env(Platform::Windows, true, None, true);
    e.svc.set_capture(true);
    let r = e.svc.set_map(&json!([{"key": "A", "axis": "BTN_X", "threshold_mm": 1.0}]));
    assert_eq!(r, json!({"ok": true}));
    assert_eq!(e.svc.status()["capturing"], true);
    assert_eq!(e.log.lock().unwrap().created, 2, "pad re-created for the new capabilities");
    *e.depths.lock().unwrap() = [(10usize, 2.0)].into_iter().collect();
    until("X pressed", || e.log.lock().unwrap().frames.last().unwrap().buttons == 0x4000);
    // capture off + new map: just stored
    e.svc.set_capture(false);
    assert_eq!(e.svc.set_map(&json!([{"key": "A", "axis": "LX"}])), json!({"ok": true, "count": 1}));
}

#[test]
fn virtual_gamepad_validates_like_python() {
    let log = Arc::new(Mutex::new(PadLog::default()));
    let b: Arc<dyn PadBackend> = Arc::new(FakePadBackend { log, create_err: None, probe: true, fail_updates_after: None });
    let bad = [KeyMap::new("A", "ZZ", 1, 1.0), KeyMap::new("B", "AA", 1, 1.0), KeyMap::new("C", "ZZ", 1, 1.0)];
    assert_eq!(VirtualGamepad::new(Some(&bad), Some(&b), Platform::Windows).err().unwrap(), "unknown gamepad control(s): AA, ZZ");
    let vp = VirtualGamepad::new(Some(&[]), Some(&b), Platform::Windows).unwrap();
    assert_eq!(vp.mappings(), default_driving_map().as_slice());
}

#[test]
fn install_vigembus_is_not_ported_python_error_shapes() {
    let e = env(Platform::Windows, true, None, true);
    assert_eq!(e.svc.install_vigembus(), json!({"ok": false, "error": "ViGEmBus_Setup.exe not bundled with this build"}));
    let e = env(Platform::Linux, false, None, true);
    assert_eq!(e.svc.install_vigembus(), json!({"ok": false, "error": "ViGEmBus is Windows-only"}));
}

mod installer_pin {
    use super::*;
    use aether_host::gamepad::open_verified;
    use sha2::{Digest, Sha256};
    use std::path::{Path, PathBuf};

    fn hex(bytes: &[u8]) -> String {
        Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// A fake "installer" in a fresh temp dir (never a real executable).
    fn fake_file(tag: &str, bytes: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aether-pin-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("ViGEmBus_Setup.exe");
        std::fs::write(&p, bytes).unwrap();
        p
    }

    fn cleanup(p: &Path) {
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    /// Records launches and what the file's lock looked like at that moment.
    struct Launcher {
        path: PathBuf,
        calls: AtomicUsize,
        exit: u32,
        probed: AtomicUsize,
        locked_during_launch: Mutex<Option<bool>>,
    }
    impl Launcher {
        fn new(path: &Path, exit: u32) -> Arc<Self> {
            Arc::new(Self { path: path.to_path_buf(), calls: AtomicUsize::new(0), exit, probed: AtomicUsize::new(0),
                            locked_during_launch: Mutex::new(None) })
        }
    }
    struct Backend(Arc<Launcher>);
    impl PadBackend for Backend {
        fn create(&self) -> Result<Box<dyn Pad>, String> {
            panic!("installer test must not create a pad");
        }
        fn probe(&self) -> bool {
            self.0.probed.load(Ordering::SeqCst) >= 2
        }
        fn installer_path(&self) -> Option<PathBuf> {
            Some(self.0.path.clone())
        }
        fn run_installer(&self, path: &Path) -> Result<u32, String> {
            assert_eq!(path, self.0.path);
            self.0.calls.fetch_add(1, Ordering::SeqCst);
            *self.0.locked_during_launch.lock().unwrap() = Some(write_and_delete_refused(path));
            if self.0.exit == 0 {
                self.0.probed.store(2, Ordering::SeqCst);
            }
            Ok(self.0.exit)
        }
    }

    /// Windows: the verified handle must deny a write-open and a delete.
    /// Elsewhere there is no share-mode lock, so report "refused" as true.
    fn write_and_delete_refused(path: &Path) -> bool {
        if !cfg!(windows) {
            return true;
        }
        let write = std::fs::OpenOptions::new().write(true).open(path).is_err();
        let delete = std::fs::remove_file(path).is_err();
        write && delete
    }

    fn svc(l: &Arc<Launcher>, pin: Option<&str>) -> GamepadService {
        GamepadService::with_backend(
            Platform::Windows, Some(Arc::new(Backend(l.clone()))),
            GamepadHooks {
                acquire_reader: Box::new(|| panic!("installer test must not start a reader")),
                release_reader: Box::new(|| {}),
                depths: Arc::new(BTreeMap::new),
                code_of: Arc::new(|_| None),
            },
        )
        .with_installer_pin(pin)
    }

    #[test]
    fn matching_hash_launches_once_while_the_file_is_locked() {
        let p = fake_file("ok", b"pretend installer bytes");
        let l = Launcher::new(&p, 0);
        let s = svc(&l, Some(&hex(b"pretend installer bytes")));
        assert_eq!(s.status()["can_install_vigembus"], true);
        assert_eq!(s.install_vigembus(), json!({"ok": true, "exit_code": 0, "error": ""}));
        assert_eq!(l.calls.load(Ordering::SeqCst), 1);
        assert_eq!(*l.locked_during_launch.lock().unwrap(), Some(true), "file was write/delete-locked at launch");
        assert_eq!(s.status()["vigembus"], true, "driver probe refreshed after a clean install");
        // the lock is released afterwards
        assert!(std::fs::OpenOptions::new().write(true).open(&p).is_ok());
        cleanup(&p);
    }

    #[test]
    fn nonzero_exit_is_still_reported() {
        let p = fake_file("exit", b"x");
        let l = Launcher::new(&p, 1603);
        let s = svc(&l, Some(&hex(b"x")));
        assert_eq!(s.install_vigembus(), json!({"ok": false, "exit_code": 1603, "error": "installer exited 1603"}));
        cleanup(&p);
    }

    #[test]
    fn mismatched_hash_is_refused_and_nothing_is_launched() {
        let p = fake_file("bad", b"tampered bytes");
        let l = Launcher::new(&p, 0);
        let s = svc(&l, Some(&hex(b"the genuine installer")));
        let r = s.install_vigembus();
        assert_eq!(r["ok"], false);
        assert!(r["error"].as_str().unwrap().contains("does not match"), "{r}");
        assert_eq!(l.calls.load(Ordering::SeqCst), 0);
        cleanup(&p);
    }

    #[test]
    fn no_pin_refuses_and_hides_the_install_button() {
        let p = fake_file("nopin", b"anything");
        let l = Launcher::new(&p, 0);
        let s = svc(&l, None);
        assert_eq!(s.status()["can_install_vigembus"], false);
        let r = s.install_vigembus();
        assert_eq!(r["ok"], false);
        assert!(r["error"].as_str().unwrap().contains("pins no installer hash"), "{r}");
        assert_eq!(l.calls.load(Ordering::SeqCst), 0);
        cleanup(&p);
    }

    #[test]
    fn a_missing_file_is_refused_cleanly() {
        let p = std::env::temp_dir().join("aether-pin-missing-nothing-here.exe");
        let e = open_verified(&p, Some(&hex(b""))).err().unwrap();
        assert!(e.contains("could not open"), "{e}");
    }

    #[test]
    fn hash_compare_ignores_case_and_the_handle_denies_write_and_delete() {
        let p = fake_file("lock", b"locked bytes");
        let upper = hex(b"locked bytes").to_uppercase();
        let g = open_verified(&p, Some(&upper)).unwrap();
        assert!(write_and_delete_refused(&p), "write/delete must fail while the verified handle is held");
        assert_eq!(std::fs::read(&p).unwrap(), b"locked bytes", "reading stays possible (the launcher needs it)");
        drop(g);
        assert!(std::fs::OpenOptions::new().write(true).open(&p).is_ok());
        cleanup(&p);
    }

    #[test]
    fn the_build_pin_is_a_sha256_or_absent() {
        if let Some(h) = aether_host::gamepad::PINNED_INSTALLER_SHA256 {
            assert_eq!(h.len(), 64);
            assert!(h.bytes().all(|c| c.is_ascii_hexdigit()));
        }
    }
}
