//! Test doubles: a scripted in-memory WIN60 behind the `Hardware` trait.
//! Nothing here opens a real device.

use super::*;
use aether_device::MockLink;
use std::path::Path;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

pub type Writes = Arc<Mutex<Vec<Vec<u8>>>>;
pub type Reply = Arc<dyn Fn(&[u8]) -> Vec<Vec<u8>> + Send + Sync>;

pub struct MockHardware {
    driver: Option<Arc<dyn Driver>>,
    pub serial: Option<String>,
    pub writes: Writes,
    pub reply: Reply,
    pub opens: Arc<AtomicUsize>,
    pub present: Arc<Mutex<Option<bool>>>,
    pub fail_open: Arc<AtomicBool>,
    /// Set to "unplug" the board: every later write fails with an I/O error.
    pub gone: Arc<AtomicBool>,
    /// The Run key autostart writes to (never the real registry).
    pub run_key: Arc<super::games::MemRunKey>,
    pub seen: Vec<SeenDevice>,
    /// The updater's fake GitHub, process runner and host (never the network).
    pub upd: Arc<MockUpdates>,
    /// Take the original-state backup before the first write (off: the scripted boards of the older tests
    /// answer nothing a snapshot could read).
    pub backup: bool,
}

/// The mock link behind an unplug switch.
struct Pluggable {
    inner: MockLink,
    gone: Arc<AtomicBool>,
}

impl aether_device::Link for Pluggable {
    fn write(&mut self, report: &[u8]) -> std::io::Result<()> {
        if self.gone.load(Ordering::SeqCst) {
            return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "mock: unplugged"));
        }
        self.inner.write(report)
    }
    fn read(&mut self, timeout_ms: i32) -> std::io::Result<Option<Vec<u8>>> {
        self.inner.read(timeout_ms)
    }
}

impl MockHardware {
    /// A board that answers the heartbeat (so it looks alive) and nothing else.
    pub fn alive() -> Self {
        Self::with_reply(Arc::new(|req: &[u8]| {
            if req.get(1) == Some(&aether_protocol::build_heartbeat()[1]) {
                // The heartbeat's init-info reply (body[0] = cmd 1, body[4] = 0x11).
                let mut r = vec![0u8; 64];
                r[0] = 1;
                r[1] = 1;
                r[5] = 0x11;
                vec![r]
            } else {
                vec![]
            }
        }))
    }

    /// A board that never answers anything.
    pub fn silent() -> Self {
        Self::with_reply(Arc::new(|_: &[u8]| vec![]))
    }

    pub fn with_reply(reply: Reply) -> Self {
        Self {
            driver: None,
            serial: None,
            writes: Default::default(),
            reply,
            opens: Default::default(),
            present: Arc::new(Mutex::new(Some(true))),
            fail_open: Default::default(),
            gone: Default::default(),
            run_key: Default::default(),
            seen: vec![],
            upd: Arc::new(MockUpdates::new()),
            backup: false,
        }
    }

    pub fn with_backups(mut self) -> Self {
        self.backup = true;
        self
    }

    pub fn with_driver(driver: Arc<dyn Driver>) -> Self {
        Self { driver: Some(driver), ..Self::silent() }
    }
}

impl Hardware for MockHardware {
    fn seen(&self) -> Vec<SeenDevice> {
        self.seen.clone()
    }
    fn present(&self, _vid: u16, _pid: u16) -> Option<bool> {
        *self.present.lock().unwrap()
    }
    fn open(&self, spec: &BoardSpec) -> Result<BoardConnection, String> {
        if self.fail_open.load(Ordering::SeqCst) {
            return Err("keyboard not found (mock)".into());
        }
        self.opens.fetch_add(1, Ordering::SeqCst);
        if let Some(driver) = &self.driver {
            driver.connect().map_err(|e| e.to_string())?;
            return Ok((driver.clone(), 2, self.serial.clone()));
        }
        let reply = self.reply.clone();
        let mut link = MockLink::new(move |r| reply(r));
        link.writes = self.writes.clone();
        let link = Pluggable { inner: link, gone: self.gone.clone() };
        // The same driver table the real open uses (`aether_device::session::build_driver`).
        let d = aether_device::session::build_driver(spec, Box::new(link))?;
        d.connect().map_err(|e| e.to_string())?;
        Ok((d, 2, self.serial.clone()))
    }
    fn original_backup(&self) -> bool {
        self.backup
    }
    fn hid_rows(&self) -> Vec<aether_device::session::HidRow> {
        vec![]
    }
    fn open_read_only(&self, _path: &str) -> Result<Box<dyn aether_device::Link>, String> {
        // An "unknown board": a link nobody writes to, so it never has data.
        Ok(Box::new(MockLink::new(|_| vec![])))
    }
    fn sensors(&self) -> super::overlays::HostSensors {
        // Fixed fake readings; no OS call, no nvidia-smi process.
        let mut t = 0u64;
        let cpu = Box::new(move || {
            t += 100;
            Some((t / 2, t))
        });
        let gpu = aether_host::sensors::GpuProbe::new(None, Box::new(|_| Err("no gpu in tests".into())));
        let mut s = aether_host::sensors::SystemSensors::with_fns(cpu, Box::new(|| Some(0.5)), Some(gpu));
        let (cpu_ok, ram_ok) = s.probe_ok();
        let gpu = s.gpu_info();
        super::overlays::HostSensors { src: Box::new(s), cpu_ok, ram_ok, gpu }
    }
    fn autostart(&self) -> Arc<aether_games::autostart::Autostart> {
        Arc::new(aether_games::autostart::Autostart::new(
            self.run_key.clone(), "win32", "\"aether-test.exe\" --autostart"))
    }
    fn updater_io(&self) -> UpdaterIo {
        UpdaterIo {
            http: Arc::new(UpdHttp(self.upd.clone())),
            runner: Arc::new(UpdRunner(self.upd.clone())),
            env: Arc::new(UpdEnv(self.upd.clone())),
            sleep: Some(Arc::new(|_| {})),
        }
    }
    fn music(&self) -> aether_host::music_capture::MusicSource {
        // Unavailable capture: start() only records the state, no device is opened.
        let factory: aether_host::music_capture::BackendFactory =
            Arc::new(|| -> Box<dyn aether_host::music_capture::CaptureBackend> {
                panic!("tests never open an audio device")
            });
        aether_host::music_capture::MusicSource::with_backend(
            aether_effects::MusicShared::new(), factory, (false, Some("no audio in tests".into())))
    }
}

pub fn root() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

pub fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("aether-bridge-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub fn bridge_with(name: &str, hw: MockHardware) -> Bridge {
    let reg = Registry::load(&root()).unwrap();
    let d = tmp(name);
    Bridge::new(reg, Settings::new(d.clone()), d, Box::new(hw), None)
}

/// Writes whose command byte (report[1]) is `cmd`.
pub fn sent(w: &Writes, cmd: u8) -> Vec<Vec<u8>> {
    w.lock().unwrap().iter().filter(|r| r.get(1) == Some(&cmd)).cloned().collect()
}

pub fn keymap() -> KeyMap {
    KeyMap::from_json(&std::fs::read_to_string(Path::new(&root()).join("ui/keymap.json")).unwrap()).unwrap()
}

// ---- the updater's doubles ----

/// A fake GitHub (url -> status + body), a recording process runner and a Windows host
/// with a private temp dir. Nothing here reaches the network or runs a process.
pub struct MockUpdates {
    pub routes: Mutex<std::collections::HashMap<String, (u16, Vec<u8>)>>,
    pub gets: Mutex<Vec<String>>,
    pub runs: Mutex<Vec<Vec<String>>>,
    pub spawns: Mutex<Vec<Vec<String>>>,
    pub temp: PathBuf,
}

impl MockUpdates {
    pub fn new() -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let temp = tmp(&format!("updates-{}", SEQ.fetch_add(1, Ordering::SeqCst)));
        Self { routes: Default::default(), gets: Default::default(), runs: Default::default(),
               spawns: Default::default(), temp }
    }
    pub fn route(&self, url: &str, status: u16, body: impl Into<Vec<u8>>) {
        self.routes.lock().unwrap().insert(url.to_string(), (status, body.into()));
    }
    pub fn spawned(&self) -> Vec<Vec<String>> {
        self.spawns.lock().unwrap().clone()
    }
    pub fn ran(&self) -> Vec<Vec<String>> {
        self.runs.lock().unwrap().clone()
    }
}

pub const LATEST_URL: &str = "https://api.github.com/repos/MrWhosNexus/Aether-HE/releases/latest";

pub struct UpdHttp(pub Arc<MockUpdates>);

impl aether_updater::HttpClient for UpdHttp {
    fn get(&self, url: &str, _headers: &[(&str, &str)], _timeout: Duration)
        -> Result<aether_updater::HttpResponse, String> {
        self.0.gets.lock().unwrap().push(url.to_string());
        let hit = self.0.routes.lock().unwrap().get(url).cloned();
        let Some((status, body)) = hit else { return Err(format!("mock: no route for {url}")) };
        Ok(aether_updater::HttpResponse {
            status,
            headers: vec![("Content-Length".into(), body.len().to_string())],
            body: Box::new(std::io::Cursor::new(body)),
        })
    }
}

struct NeverExits;
impl aether_updater::RunningChild for NeverExits {
    fn try_wait(&mut self) -> Result<Option<i32>, String> {
        Ok(None)
    }
}

pub struct UpdRunner(pub Arc<MockUpdates>);

impl aether_updater::ProcessRunner for UpdRunner {
    fn run(&self, argv: &[String], _t: Duration) -> Result<aether_updater::CommandOutput, String> {
        self.0.runs.lock().unwrap().push(argv.to_vec());
        Ok(aether_updater::CommandOutput { status: 0, stdout: String::new(), stderr: String::new() })
    }
    fn spawn(&self, argv: &[String], _cwd: Option<&Path>, _new_session: bool)
        -> Result<Box<dyn aether_updater::RunningChild>, String> {
        self.0.spawns.lock().unwrap().push(argv.to_vec());
        Ok(Box::new(NeverExits))
    }
}

pub struct UpdEnv(pub Arc<MockUpdates>);

impl aether_updater::EnvProbe for UpdEnv {
    fn platform_kind(&self) -> aether_updater::PlatformKind { aether_updater::PlatformKind::Windows }
    fn macos_arch(&self) -> String { "arm64".into() }
    fn home_dir(&self) -> PathBuf { self.0.temp.join("home") }
    fn temp_dir(&self) -> PathBuf { self.0.temp.join("dl") }
    fn xdg_data_home(&self) -> Option<PathBuf> { None }
    fn selftest_active(&self) -> bool { false }
    fn own_pid(&self) -> u32 { 4242 }
    fn macos_running_bundle(&self) -> Option<PathBuf> { None }
    fn volume_read_only(&self, _: &Path) -> bool { false }
    fn can_write(&self, _: &Path) -> bool { true }
    fn can_write_and_traverse(&self, _: &Path) -> bool { true }
    fn is_executable(&self, _: &Path) -> bool { true }
}

/// A GitHub release JSON with one Windows Setup.exe asset.
pub fn release_json(tag: &str, asset_url: &str, body: &[u8], digest_hex: Option<&str>) -> Vec<u8> {
    let mut asset = json!({
        "name": "AetherHE-Setup.exe", "state": "uploaded", "size": body.len(),
        "browser_download_url": asset_url,
    });
    if let Some(d) = digest_hex {
        asset["digest"] = json!(format!("sha256:{d}"));
    }
    json!({"tag_name": tag, "html_url": "https://github.com/MrWhosNexus/Aether-HE/releases/tag/x",
           "body": "notes", "assets": [asset]}).to_string().into_bytes()
}
