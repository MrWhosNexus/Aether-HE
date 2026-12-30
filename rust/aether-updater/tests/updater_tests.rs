use std::collections::VecDeque;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aether_updater::{
    get_auto_update, is_newer, macho_archs, macos_failmark_path, macos_health_marker_path,
    macos_launch_pidfile_path, parse_info_plist, parse_version, pick_asset, pick_asset_full,
    resolve_macos_bundle, set_auto_update, settings_closures_for_path, trusted_asset_url,
    CommandOutput, EnvProbe, HttpClient, HttpResponse, PickedAsset, PlatformKind, ProcessRunner,
    RunningChild, Updater, UpdaterOptions, GITHUB_REPO, MACOS_BUNDLE_ID, MACOS_SWAP_HELPER,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(1);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "aether-updater-test-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Clone)]
struct FakeEnv {
    kind: PlatformKind,
    arch: String,
    home: PathBuf,
    temp: PathBuf,
    xdg_data: Option<PathBuf>,
    selftest: bool,
    pid: u32,
    bundle: Option<PathBuf>,
    read_only: bool,
    writable: bool,
    executable: bool,
}

impl FakeEnv {
    fn new(root: &Path, kind: PlatformKind) -> Self {
        let home = root.join("home");
        let temp = root.join("tmp");
        let _ = fs::create_dir_all(&home);
        let _ = fs::create_dir_all(&temp);
        Self {
            kind,
            arch: "arm64".to_string(),
            home,
            temp,
            xdg_data: None,
            selftest: false,
            pid: 4242,
            bundle: None,
            read_only: false,
            writable: true,
            executable: true,
        }
    }
}

impl EnvProbe for FakeEnv {
    fn platform_kind(&self) -> PlatformKind {
        self.kind
    }
    fn macos_arch(&self) -> String {
        self.arch.clone()
    }
    fn home_dir(&self) -> PathBuf {
        self.home.clone()
    }
    fn temp_dir(&self) -> PathBuf {
        self.temp.clone()
    }
    fn local_data_dir(&self) -> PathBuf {
        self.home.join("AppData").join("Local")
    }
    fn xdg_data_home(&self) -> Option<PathBuf> {
        self.xdg_data.clone()
    }
    fn selftest_active(&self) -> bool {
        self.selftest
    }
    fn own_pid(&self) -> u32 {
        self.pid
    }
    fn macos_running_bundle(&self) -> Option<PathBuf> {
        self.bundle.clone()
    }
    fn volume_read_only(&self, _path: &Path) -> bool {
        self.read_only
    }
    fn can_write(&self, _path: &Path) -> bool {
        self.writable
    }
    fn can_write_and_traverse(&self, _path: &Path) -> bool {
        self.writable
    }
    fn is_executable(&self, _path: &Path) -> bool {
        self.executable
    }
}

/// Where Windows downloads go for this fake host.
fn updates_dir(env: &FakeEnv) -> PathBuf {
    env.local_data_dir().join("AetherHE").join("updates")
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    match fs::read_dir(dir) {
        Ok(rd) => rd.map(|e| e.expect("dir entry").path()).collect(),
        Err(_) => Vec::new(),
    }
}

/// True for the file name `name` inside a fresh `u-<32 hex>` folder of `env`'s updates folder.
fn is_private_download(env: &FakeEnv, path: &Path, name: &str) -> bool {
    let folder = path.parent().expect("parent");
    let tag = folder.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let same_base = fs::canonicalize(folder.parent().expect("base")).expect("base")
        == fs::canonicalize(updates_dir(env)).expect("updates");
    same_base
        && path.file_name().and_then(|n| n.to_str()) == Some(name)
        && tag.len() == 34
        && tag.starts_with("u-")
        && tag[2..].chars().all(|c| c.is_ascii_hexdigit())
}

struct FakeChildHandle {
    exit_code: Arc<AtomicI32>, // i32::MIN means still running
}

impl RunningChild for FakeChildHandle {
    fn try_wait(&mut self) -> Result<Option<i32>, String> {
        let c = self.exit_code.load(Ordering::SeqCst);
        if c == i32::MIN {
            Ok(None)
        } else {
            Ok(Some(c))
        }
    }
}

#[derive(Clone, Debug)]
struct SpawnCall {
    argv: Vec<String>,
    cwd: Option<PathBuf>,
    new_session: bool,
}

type SpawnHook = Box<dyn Fn(&[String]) + Send + Sync>;

type RunHook = Arc<dyn Fn(&[String]) -> Result<CommandOutput, String> + Send + Sync>;

struct FakeRunner {
    runs: Mutex<Vec<Vec<String>>>,
    spawns: Mutex<Vec<SpawnCall>>,
    run_hook: Option<RunHook>,
    spawn_exit_state: Arc<AtomicI32>,
    fail_spawn: Option<String>,
    spawn_hook: Option<SpawnHook>,
}

impl FakeRunner {
    fn new() -> Self {
        Self {
            runs: Mutex::new(Vec::new()),
            spawns: Mutex::new(Vec::new()),
            run_hook: None,
            spawn_exit_state: Arc::new(AtomicI32::new(i32::MIN)),
            fail_spawn: None,
            spawn_hook: None,
        }
    }

    fn with_run_hook(hook: RunHook) -> Self {
        let mut s = Self::new();
        s.run_hook = Some(hook);
        s
    }

    fn spawned(&self) -> Vec<SpawnCall> {
        self.spawns.lock().unwrap().clone()
    }

    fn ran(&self) -> Vec<Vec<String>> {
        self.runs.lock().unwrap().clone()
    }
}

impl ProcessRunner for FakeRunner {
    fn run(&self, argv: &[String], _timeout: Duration) -> Result<CommandOutput, String> {
        self.runs.lock().unwrap().push(argv.to_vec());
        if let Some(ref hook) = self.run_hook {
            return hook(argv);
        }
        Ok(CommandOutput {
            status: 0,
            stdout: String::new(),
            stderr: String::new(),
        })
    }

    fn spawn(
        &self,
        argv: &[String],
        cwd: Option<&Path>,
        new_session: bool,
    ) -> Result<Box<dyn RunningChild>, String> {
        self.spawns.lock().unwrap().push(SpawnCall {
            argv: argv.to_vec(),
            cwd: cwd.map(Path::to_path_buf),
            new_session,
        });
        if let Some(ref hook) = self.spawn_hook {
            hook(argv);
        }
        if let Some(ref err) = self.fail_spawn {
            return Err(err.clone());
        }
        Ok(Box::new(FakeChildHandle {
            exit_code: self.spawn_exit_state.clone(),
        }))
    }
}

enum FakeHttpReply {
    Response {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    Error(String),
}

struct ScriptedHttp {
    calls: Mutex<Vec<String>>,
    api_replies: Mutex<VecDeque<FakeHttpReply>>,
    asset_url: String,
    asset_reply: Mutex<Option<FakeHttpReply>>,
}

impl ScriptedHttp {
    fn single_release(release_json: Value, asset_url: &str, asset_bytes: Vec<u8>) -> Self {
        let len = asset_bytes.len();
        Self {
            calls: Mutex::new(Vec::new()),
            api_replies: Mutex::new(VecDeque::from([
                FakeHttpReply::Response {
                    status: 200,
                    headers: Vec::new(),
                    body: serde_json::to_vec(&release_json).unwrap(),
                },
                FakeHttpReply::Response {
                    status: 200,
                    headers: Vec::new(),
                    body: serde_json::to_vec(&release_json).unwrap(),
                },
            ])),
            asset_url: asset_url.to_string(),
            asset_reply: Mutex::new(Some(FakeHttpReply::Response {
                status: 200,
                headers: vec![("Content-Length".into(), len.to_string())],
                body: asset_bytes,
            })),
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl HttpClient for ScriptedHttp {
    fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        _timeout: Duration,
    ) -> Result<HttpResponse, String> {
        assert!(
            headers.contains(&("User-Agent", "AetherHE-Updater")),
            "User-Agent header missing"
        );
        assert!(
            headers.contains(&("Accept", "application/vnd.github+json")),
            "Accept header missing"
        );
        self.calls.lock().unwrap().push(url.to_string());
        if !self.asset_url.is_empty() && url == self.asset_url {
            let reply = self
                .asset_reply
                .lock()
                .unwrap()
                .take()
                .ok_or_else(|| "asset fetched more than once".to_string())?;
            return match reply {
                FakeHttpReply::Response {
                    status,
                    headers,
                    body,
                } => Ok(HttpResponse {
                    status,
                    headers,
                    body: Box::new(Cursor::new(body)),
                }),
                FakeHttpReply::Error(e) => Err(e),
            };
        }
        let reply = self
            .api_replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| FakeHttpReply::Error("exhausted scripted replies".into()));
        match reply {
            FakeHttpReply::Response {
                status,
                headers,
                body,
            } => Ok(HttpResponse {
                status,
                headers,
                body: Box::new(Cursor::new(body)),
            }),
            FakeHttpReply::Error(e) => Err(e),
        }
    }
}

fn asset_json(name: &str, url: &str, size: Option<u64>, sha256: Option<&str>, state: &str) -> Value {
    let mut m = serde_json::Map::new();
    m.insert("name".into(), json!(name));
    m.insert("browser_download_url".into(), json!(url));
    if let Some(s) = size {
        m.insert("size".into(), json!(s));
    }
    if let Some(h) = sha256 {
        m.insert("digest".into(), json!(format!("sha256:{h}")));
    }
    if !state.is_empty() {
        m.insert("state".into(), json!(state));
    }
    Value::Object(m)
}

// ---------------------------------------------------------------------------
// 1. Version parsing and comparison (three-integer rule + prerelease handling)
// ---------------------------------------------------------------------------

#[test]
fn version_parse_and_compare_including_prerelease() {
    assert_eq!(parse_version("v1.2.3"), (1, 2, 3));
    assert_eq!(parse_version("  V0.7.0 "), (0, 7, 0));
    assert_eq!(parse_version("1.2"), (1, 2, 0));
    assert_eq!(parse_version("4"), (4, 0, 0));
    assert_eq!(parse_version(""), (0, 0, 0));
    assert_eq!(parse_version("1.2.3.99"), (1, 2, 3));
    assert_eq!(parse_version("1.2a.3"), (1, 2, 3));

    // Prerelease and build metadata suffixes drop completely in updater.py:
    // v0.7.0-rc.1 compares equal to v0.7.0.
    assert_eq!(parse_version("0.7.0-rc.1"), (0, 7, 0));
    assert_eq!(parse_version("v0.7.0-beta+build.42"), (0, 7, 0));
    assert_eq!(parse_version("0.7.0+20261214"), (0, 7, 0));
    assert!(!is_newer("0.7.0", "0.7.0-rc.1"));
    assert!(!is_newer("0.7.0-rc.1", "0.7.0"));
    assert!(is_newer("0.7.0-rc.1", "0.6.5"));
    assert!(is_newer("0.7.0", "0.6.90"));
    // A PC on the 0.7.0 pre-release is offered 0.7.1, and never the same 0.7.0 again.
    assert!(is_newer("v0.7.1", "0.7.0"));
    assert!(!is_newer("v0.7.0", "0.7.0"));
    assert!(is_newer("v0.7.2", "0.7.1"));
    assert!(!is_newer("0.6.5", "0.6.5"));
    assert!(!is_newer("0.6.4", "0.6.5"));
}

// ---------------------------------------------------------------------------
// 2. Asset picking per platform
// ---------------------------------------------------------------------------

#[test]
fn asset_picking_windows_prefers_setup_exe_then_first_exe() {
    let assets = vec![
        asset_json("AetherHE-windows.zip", "https://x/w.zip", Some(10), Some("aa"), "uploaded"),
        asset_json("AetherHE-Portable.exe", "https://x/p.exe", Some(20), Some("bb"), "uploaded"),
        asset_json("AetherHE-Setup.exe", "https://x/s.exe", Some(30), Some("cc"), "uploaded"),
    ];
    let picked = pick_asset_full(&assets, PlatformKind::Windows, "").unwrap();
    assert_eq!(
        picked,
        PickedAsset {
            url: Some("https://x/s.exe".into()),
            name: Some("AetherHE-Setup.exe".into()),
            size: Some(30),
            sha256: Some("cc".into()),
        }
    );
    assert_eq!(
        pick_asset(&assets, PlatformKind::Windows, ""),
        (Some("https://x/s.exe".into()), Some("AetherHE-Setup.exe".into()))
    );

    // Fallback to first .exe when no setup*.exe exists.
    let no_setup = vec![
        asset_json("AetherHE-windows.zip", "https://x/w.zip", Some(10), None, "uploaded"),
        asset_json("AetherHE-Installer.EXE", "https://x/i.exe", Some(25), None, "uploaded"),
    ];
    let fallback = pick_asset_full(&no_setup, PlatformKind::Windows, "").unwrap();
    assert_eq!(fallback.name.as_deref(), Some("AetherHE-Installer.EXE"));
    assert_eq!(fallback.sha256, None);

    // Unfinished uploads (`state != "uploaded"` and not null) are skipped.
    let uploading = vec![
        asset_json("AetherHE-Setup.exe", "https://x/bad.exe", Some(1), Some("11"), "starter"),
        asset_json("Aether-Setup.exe", "https://x/good.exe", Some(2), None, ""),
    ];
    let good = pick_asset_full(&uploading, PlatformKind::Windows, "").unwrap();
    assert_eq!(good.url.as_deref(), Some("https://x/good.exe"));
}

#[test]
fn asset_picking_flatpak_and_linux_select_flatpak_bundle() {
    let assets = vec![
        asset_json("AetherHE-Setup.exe", "https://x/s.exe", Some(10), Some("aa"), "uploaded"),
        asset_json("AetherHE.flatpak", "https://x/a.flatpak", Some(40), Some("dd"), "uploaded"),
        asset_json("AetherHE-macos-arm64.zip", "https://x/m.zip", Some(50), Some("ee"), "uploaded"),
    ];
    for kind in [PlatformKind::Flatpak, PlatformKind::Linux] {
        let got = pick_asset_full(&assets, kind, "").unwrap();
        assert_eq!(got.name.as_deref(), Some("AetherHE.flatpak"));
        assert_eq!(got.sha256.as_deref(), Some("dd"));
    }
}

#[test]
fn asset_picking_macos_arch_aliases_universal_and_foreign_rejection() {
    let all = vec![
        asset_json("AetherHE-Setup.exe", "https://x/s.exe", Some(10), Some("aa"), "uploaded"),
        asset_json("AetherHE.flatpak", "https://x/a.flatpak", Some(20), Some("bb"), "uploaded"),
        asset_json("AetherHE-macos-arm64.dmg", "https://x/a.dmg", Some(30), Some("cc"), "uploaded"),
        asset_json("AetherHE-macos-arm64.zip", "https://x/arm.zip", Some(40), Some("dd"), "uploaded"),
        asset_json("AetherHE-macos-x86_64.zip", "https://x/x64.zip", Some(50), Some("ee"), "uploaded"),
    ];
    assert_eq!(
        pick_asset_full(&all, PlatformKind::MacOs, "arm64").unwrap().name.as_deref(),
        Some("AetherHE-macos-arm64.zip")
    );
    assert_eq!(
        pick_asset_full(&all, PlatformKind::MacOs, "x86_64").unwrap().name.as_deref(),
        Some("AetherHE-macos-x86_64.zip")
    );

    // .dmg alone is never chosen.
    let dmg_only = vec![all[2].clone()];
    assert!(pick_asset_full(&dmg_only, PlatformKind::MacOs, "arm64").is_none());

    // Foreign arch alone is refused rather than offering an unrunnable binary.
    let x64_only = vec![all[4].clone()];
    assert!(pick_asset_full(&x64_only, PlatformKind::MacOs, "arm64").is_none());
    let arm_only = vec![all[3].clone()];
    assert!(pick_asset_full(&arm_only, PlatformKind::MacOs, "x86_64").is_none());

    // Generic untagged zip and universal2 zip match both arm64 and x86_64.
    let generic = vec![asset_json(
        "AetherHE-macos.zip",
        "https://x/g.zip",
        Some(40),
        Some("ff"),
        "uploaded",
    )];
    let universal = vec![asset_json(
        "AetherHE-macos-universal2.zip",
        "https://x/u.zip",
        Some(80),
        Some("ff"),
        "uploaded",
    )];
    for arch in ["arm64", "x86_64"] {
        assert!(pick_asset_full(&generic, PlatformKind::MacOs, arch).is_some());
        assert!(pick_asset_full(&universal, PlatformKind::MacOs, arch).is_some());
    }

    // Alias matching: aarch64 matches arm64; amd64/intel match x86_64.
    let aarch64_zip = vec![asset_json(
        "AetherHE-macos-aarch64.zip",
        "https://x/aa.zip",
        Some(40),
        Some("ff"),
        "uploaded",
    )];
    assert!(pick_asset_full(&aarch64_zip, PlatformKind::MacOs, "arm64").is_some());

    let intel_zip = vec![asset_json(
        "AetherHE-macos-intel.zip",
        "https://x/in.zip",
        Some(40),
        Some("ff"),
        "uploaded",
    )];
    assert!(pick_asset_full(&intel_zip, PlatformKind::MacOs, "x86_64").is_some());
}

// ---------------------------------------------------------------------------
// 3 & 4 & 5. Digest/size match, mismatch, fallback, progress shape, Windows apply
// ---------------------------------------------------------------------------

#[test]
fn windows_apply_verifies_tracks_progress_and_spawns_exact_silent_args() {
    let dir = TempDir::new("win-apply");
    let env = Arc::new(FakeEnv::new(dir.path(), PlatformKind::Windows));
    let runner = Arc::new(FakeRunner::new());

    // > 2 chunks (150 KiB) so mid-flight progress transitions are exercised.
    let payload: Vec<u8> = (0..153_600).map(|i| (i % 251) as u8).collect();
    let sha = sha256_hex(&payload).to_uppercase(); // case-insensitive hex check
    let dl_url =
        "https://github.com/MrWhosNexus/Aether-HE/releases/download/v0.7.0/AetherHE-Setup.exe";
    let release = json!({
        "tag_name": "v0.7.0",
        "body": "Rust release notes",
        "html_url": "https://github.com/MrWhosNexus/Aether-HE/releases/tag/v0.7.0",
        "assets": [
            asset_json("AetherHE-Setup.exe", dl_url, Some(payload.len() as u64), Some(&sha), "uploaded")
        ]
    });
    let http = Arc::new(ScriptedHttp::single_release(
        release,
        dl_url,
        payload.clone(),
    ));

    let exit_called = Arc::new(AtomicUsize::new(0));
    let exit_flag = exit_called.clone();

    let base = updates_dir(&env);
    let midflight_snapshots: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let snaps_ref = midflight_snapshots.clone();
    let base_for_cb = base.clone();

    // Hold a Weak<Updater> so the progress callback can poll updater.update_progress() live.
    let updater_slot: Arc<Mutex<Option<Arc<Updater>>>> = Arc::new(Mutex::new(None));
    let slot_for_cb = updater_slot.clone();

    let updater = Arc::new(Updater::new(UpdaterOptions {
        current_version: "0.6.5".into(),
        repo: GITHUB_REPO.into(),
        http: Some(http.clone()),
        runner: Some(runner.clone()),
        env: Some(env.clone()),
        on_exit: Some(Arc::new(move || {
            exit_flag.fetch_add(1, Ordering::SeqCst);
        })),
        on_progress: Some(Arc::new(move |_done, _total| {
            let folders = entries(&base_for_cb);
            assert_eq!(folders.len(), 1, "one private folder per download");
            assert!(
                !folders[0].join("AetherHE-Setup.exe").exists(),
                "final destination must not exist before verification completes"
            );
            assert!(
                folders[0].join("AetherHE-Setup.exe.part").exists(),
                ".part file must hold in-flight bytes"
            );
            if let Some(ref u) = *slot_for_cb.lock().unwrap() {
                snaps_ref.lock().unwrap().push(u.update_progress());
            }
        })),
        sleep: Some(Arc::new(|_| {})),
        macos_opener: Some(String::new()),
    }));
    *updater_slot.lock().unwrap() = Some(updater.clone());

    // Initial idle progress shape.
    assert_eq!(
        updater.update_progress(),
        json!({"ok": true, "phase": "idle", "done": 0, "total": 0, "pct": 0})
    );

    let chk = updater.check_update();
    assert_eq!(
        chk,
        json!({
            "ok": true,
            "update": true,
            "newer": true,
            "current": "0.6.5",
            "latest": "0.7.0",
            "notes": "Rust release notes",
            "url": "https://github.com/MrWhosNexus/Aether-HE/releases/tag/v0.7.0",
            "asset_url": dl_url,
            "asset_name": "AetherHE-Setup.exe",
            "asset_size": payload.len() as u64,
            "asset_sha256": sha,
            "kind": "windows",
        })
    );

    let res = updater.apply_update(Some(dl_url), true);
    assert_eq!(
        res,
        json!({"ok": true, "action": "installer_launched", "quit": true})
    );
    assert_eq!(exit_called.load(Ordering::SeqCst), 1);

    // Verified bytes landed atomically in a new private folder, .part is gone.
    let dest = PathBuf::from(&runner.spawned()[0].argv[0]);
    assert!(is_private_download(&env, &dest, "AetherHE-Setup.exe"), "{}", dest.display());
    assert_eq!(fs::read(&dest).unwrap(), payload);
    assert_eq!(entries(dest.parent().unwrap()), vec![dest.clone()]);
    assert!(entries(&env.temp_dir()).is_empty(), "nothing goes to %TEMP%");

    // Mid-flight progress snapshots have the exact UI-polled shape.
    let snaps = midflight_snapshots.lock().unwrap();
    assert!(snaps.len() >= 3);
    assert_eq!(snaps[0]["ok"], json!(true));
    assert_eq!(snaps[0]["phase"], json!("downloading"));
    assert_eq!(snaps[0]["total"], json!(payload.len() as u64));
    assert!(snaps[0]["done"].as_u64().unwrap() > 0);
    assert!(snaps[0]["pct"].as_u64().unwrap() < 100);
    assert_eq!(snaps.last().unwrap()["pct"], json!(100));

    // Final progress phase after spawning installer is "installing".
    assert_eq!(
        updater.update_progress(),
        json!({
            "ok": true,
            "phase": "installing",
            "done": payload.len() as u64,
            "total": payload.len() as u64,
            "pct": 100,
        })
    );

    // Runner received exact Inno Setup arguments: [Setup.exe, "/SILENT", "/NOCANCEL"].
    let spawns = runner.spawned();
    assert_eq!(spawns.len(), 1);
    assert_eq!(
        spawns[0].argv,
        vec![
            dest.display().to_string(),
            "/SILENT".to_string(),
            "/NOCANCEL".to_string(),
        ]
    );
    assert_eq!(spawns[0].cwd, None);
    assert!(!spawns[0].new_session);

    // While the spawned installer is still running, a second apply_update is refused as busy.
    let second = updater.apply_update(Some(dl_url), true);
    assert_eq!(
        second,
        json!({"ok": false, "error": "update already in progress"})
    );
    assert_eq!(runner.spawned().len(), 1);
}

#[test]
fn digest_and_size_mismatches_and_fallbacks() {
    let dl_url =
        "https://github.com/MrWhosNexus/Aether-HE/releases/download/v0.7.0/AetherHE-Setup.exe";
    let good_bytes = b"AETHER-VERIFIED-INSTALLER-BINARY".repeat(64);
    let good_sha = sha256_hex(&good_bytes);

    // Case A: SHA-256 mismatch (same length, tampered bytes) -> refuses, deletes .part, runs nothing.
    {
        let dir = TempDir::new("sha-mismatch");
        let env = Arc::new(FakeEnv::new(dir.path(), PlatformKind::Windows));
        let runner = Arc::new(FakeRunner::new());
        let mut tampered = good_bytes.clone();
        tampered[0] ^= 0xFF;

        let rel = json!({
            "tag_name": "v0.7.0",
            "assets": [asset_json("AetherHE-Setup.exe", dl_url, Some(good_bytes.len() as u64), Some(&good_sha), "uploaded")]
        });
        let http = Arc::new(ScriptedHttp::single_release(rel, dl_url, tampered));
        let exited = Arc::new(AtomicBool::new(false));
        let ex = exited.clone();
        let u = Updater::new(UpdaterOptions {
            current_version: "0.6.5".into(),
            http: Some(http),
            runner: Some(runner.clone()),
            env: Some(env.clone()),
            on_exit: Some(Arc::new(move || ex.store(true, Ordering::SeqCst))),
            sleep: Some(Arc::new(|_| {})),
            ..UpdaterOptions::default()
        });
        let res = u.apply_update(Some(dl_url), false);
        assert_eq!(res["ok"], json!(false));
        assert!(res["error"].as_str().unwrap().contains("integrity check failed"));
        assert!(res["error"].as_str().unwrap().contains("sha256 mismatch"));
        assert!(entries(&updates_dir(&env)).is_empty(), "nothing may be left behind");
        assert!(runner.spawned().is_empty());
        assert!(!exited.load(Ordering::SeqCst));
        assert_eq!(
            u.update_progress(),
            json!({"ok": true, "phase": "idle", "done": 0, "total": 0, "pct": 0})
        );
    }

    // Case B: Size mismatch (truncated body) -> refuses, deletes .part, runs nothing.
    {
        let dir = TempDir::new("size-mismatch");
        let env = Arc::new(FakeEnv::new(dir.path(), PlatformKind::Windows));
        let runner = Arc::new(FakeRunner::new());
        let truncated = good_bytes[..good_bytes.len() / 2].to_vec();

        let rel = json!({
            "tag_name": "v0.7.0",
            "assets": [asset_json("AetherHE-Setup.exe", dl_url, Some(good_bytes.len() as u64), Some(&good_sha), "uploaded")]
        });
        let http = Arc::new(ScriptedHttp::single_release(rel, dl_url, truncated));
        let u = Updater::new(UpdaterOptions {
            current_version: "0.6.5".into(),
            http: Some(http),
            runner: Some(runner.clone()),
            env: Some(env.clone()),
            sleep: Some(Arc::new(|_| {})),
            ..UpdaterOptions::default()
        });
        let res = u.apply_update(Some(dl_url), false);
        assert_eq!(res["ok"], json!(false));
        assert!(res["error"].as_str().unwrap().contains("size mismatch"));
        assert!(entries(&updates_dir(&env)).is_empty(), "nothing may be left behind");
        assert!(runner.spawned().is_empty());
    }

    // Case C: no usable SHA-256 -> refused before downloading, whatever the size says.
    let size = Some(good_bytes.len() as u64);
    let non_hex = "g".repeat(64);
    let short = &good_sha[..63];
    let long = format!("{good_sha}0");
    for (size, digest) in [
        (size, None),
        (size, Some("")),
        (size, Some(short)),
        (size, Some(long.as_str())),
        (size, Some(non_hex.as_str())),
        (None, None),
    ] {
        for kind in [PlatformKind::Windows, PlatformKind::Linux] {
            let dir = TempDir::new("no-digest");
            let env = Arc::new(FakeEnv::new(dir.path(), kind));
            let runner = Arc::new(FakeRunner::new());
            let name = if kind == PlatformKind::Windows { "AetherHE-Setup.exe" } else { "AetherHE.flatpak" };
            let url = dl_url.replace("AetherHE-Setup.exe", name);
            let rel = json!({
                "tag_name": "v0.7.0",
                "assets": [asset_json(name, &url, size, digest, "uploaded")]
            });
            let http = Arc::new(ScriptedHttp::single_release(rel, &url, good_bytes.clone()));
            let u = Updater::new(UpdaterOptions {
                current_version: "0.6.5".into(),
                http: Some(http.clone()),
                runner: Some(runner.clone()),
                env: Some(env),
                sleep: Some(Arc::new(|_| {})),
                ..UpdaterOptions::default()
            });
            let res = u.apply_update(Some(&url), false);
            assert_eq!(res["ok"], json!(false), "{digest:?}");
            assert!(res["error"].as_str().unwrap().contains("unverified"), "{res}");
            assert_eq!(http.calls().len(), 1, "must never download the asset");
            assert!(runner.spawned().is_empty());
        }
    }

    // Case D: a digest without a published size is still enough.
    {
        let dir = TempDir::new("digest-only");
        let env = Arc::new(FakeEnv::new(dir.path(), PlatformKind::Windows));
        let runner = Arc::new(FakeRunner::new());
        let rel = json!({
            "tag_name": "v0.7.0",
            "assets": [asset_json("AetherHE-Setup.exe", dl_url, None, Some(&good_sha), "uploaded")]
        });
        let http = Arc::new(ScriptedHttp::single_release(rel, dl_url, good_bytes.clone()));
        let u = Updater::new(UpdaterOptions {
            current_version: "0.6.5".into(),
            http: Some(http),
            runner: Some(runner.clone()),
            env: Some(env),
            sleep: Some(Arc::new(|_| {})),
            ..UpdaterOptions::default()
        });
        assert_eq!(u.apply_update(Some(dl_url), false)["ok"], json!(true));
        assert_eq!(runner.spawned().len(), 1);
    }
}

// ---------------------------------------------------------------------------
// 5b. The Windows installer: private folder, verified from disk, locked while launched
// ---------------------------------------------------------------------------

fn windows_release(dl_url: &str, payload: &[u8]) -> Value {
    json!({
        "tag_name": "v0.7.0",
        "assets": [asset_json("AetherHE-Setup.exe", dl_url, Some(payload.len() as u64), Some(&sha256_hex(payload)), "uploaded")]
    })
}

const SETUP: &str =
    "https://github.com/MrWhosNexus/Aether-HE/releases/download/v0.7.0/AetherHE-Setup.exe";

fn windows_updater(env: &Arc<FakeEnv>, runner: &Arc<FakeRunner>, payload: &[u8]) -> Updater {
    Updater::new(UpdaterOptions {
        current_version: "0.6.5".into(),
        http: Some(Arc::new(ScriptedHttp::single_release(
            windows_release(SETUP, payload),
            SETUP,
            payload.to_vec(),
        ))),
        runner: Some(runner.clone()),
        env: Some(env.clone()),
        sleep: Some(Arc::new(|_| {})),
        ..UpdaterOptions::default()
    })
}

#[test]
fn every_windows_download_gets_a_new_folder() {
    let dir = TempDir::new("fresh-folder");
    let env = Arc::new(FakeEnv::new(dir.path(), PlatformKind::Windows));
    let runner = Arc::new(FakeRunner::new());
    let payload = b"installer".to_vec();
    let mut seen = Vec::new();
    let mut updaters = Vec::new();
    for _ in 0..2 {
        let u = windows_updater(&env, &runner, &payload);
        assert_eq!(u.apply_update(None, true)["ok"], json!(true));
        updaters.push(u);
        let path = PathBuf::from(&runner.spawned().last().unwrap().argv[0]);
        assert!(is_private_download(&env, &path, "AetherHE-Setup.exe"), "{}", path.display());
        seen.push(path.parent().unwrap().to_path_buf());
    }
    assert_ne!(seen[0], seen[1]);
}

/// The bytes on disk are what runs, so they are what must be checked: a file changed
/// after the stream was hashed is refused.
#[test]
fn a_file_changed_on_disk_after_download_is_not_run() {
    let dir = TempDir::new("swapped");
    let env = Arc::new(FakeEnv::new(dir.path(), PlatformKind::Windows));
    let runner = Arc::new(FakeRunner::new());
    let payload = b"the-real-installer".to_vec();
    let base = updates_dir(&env);
    let u = Updater::new(UpdaterOptions {
        current_version: "0.6.5".into(),
        http: Some(Arc::new(ScriptedHttp::single_release(
            windows_release(SETUP, &payload),
            SETUP,
            payload.clone(),
        ))),
        runner: Some(runner.clone()),
        env: Some(env),
        on_progress: Some(Arc::new(move |done, total| {
            if done == total {
                use std::io::Write;
                for folder in entries(&base) {
                    let mut f = fs::OpenOptions::new()
                        .write(true)
                        .open(folder.join("AetherHE-Setup.exe.part"))
                        .expect("open part");
                    f.write_all(b"EVIL").expect("overwrite");
                }
            }
        })),
        sleep: Some(Arc::new(|_| {})),
        ..UpdaterOptions::default()
    });
    let res = u.apply_update(None, true);
    assert_eq!(res["ok"], json!(false), "{res}");
    assert!(res["error"].as_str().unwrap().contains("integrity check failed"), "{res}");
    assert!(runner.spawned().is_empty());
}

#[cfg(windows)]
#[test]
fn installer_cannot_be_replaced_while_it_is_launched() {
    let dir = TempDir::new("locked");
    let env = Arc::new(FakeEnv::new(dir.path(), PlatformKind::Windows));
    let checked = Arc::new(AtomicBool::new(false));
    let seen = checked.clone();
    let mut runner = FakeRunner::new();
    let locked = |p: &Path| {
        assert!(fs::OpenOptions::new().write(true).open(p).is_err(), "writable");
        assert!(fs::remove_file(p).is_err(), "deletable");
        assert!(fs::rename(p, p.with_extension("old")).is_err(), "renamable");
        assert!(fs::File::open(p).is_ok(), "the loader must still be able to read it");
    };
    runner.spawn_hook = Some(Box::new(move |argv| {
        locked(Path::new(&argv[0]));
        seen.store(true, Ordering::SeqCst);
    }));
    let runner = Arc::new(runner);
    let u = windows_updater(&env, &runner, b"installer");
    assert_eq!(u.apply_update(None, true)["ok"], json!(true));
    assert!(checked.load(Ordering::SeqCst));
    // Still held afterwards: the app has not exited yet.
    locked(Path::new(&runner.spawned()[0].argv[0]));
}

#[test]
fn next_start_removes_old_download_folders_only() {
    let dir = TempDir::new("cleanup");
    let env = Arc::new(FakeEnv::new(dir.path(), PlatformKind::Windows));
    let base = updates_dir(&env);
    let old = base.join(format!("u-{}", "0a".repeat(16)));
    let other = base.join("keep-me");
    for d in [&old, &other] {
        fs::create_dir_all(d).unwrap();
        fs::write(d.join("file"), b"x").unwrap();
    }
    let _u = Updater::new(UpdaterOptions {
        env: Some(env),
        ..UpdaterOptions::default()
    });
    assert!(!old.exists(), "old download folder must be removed");
    assert!(other.join("file").exists(), "anything else is left alone");
}

// ---------------------------------------------------------------------------
// 6. Nothing runs when check, version, or URL verification fails
// ---------------------------------------------------------------------------

#[test]
fn nothing_runs_when_check_or_url_verification_fails() {
    let dl_url =
        "https://github.com/MrWhosNexus/Aether-HE/releases/download/v0.7.0/AetherHE-Setup.exe";

    // 1. Offline / HTTP 500 retries 3 times with 1.5s and 3.0s backoffs, then refuses.
    {
        let dir = TempDir::new("offline");
        let env = Arc::new(FakeEnv::new(dir.path(), PlatformKind::Windows));
        let runner = Arc::new(FakeRunner::new());
        let sleeps = Arc::new(Mutex::new(Vec::new()));
        let sleeps_cb = sleeps.clone();
        let http = Arc::new(ScriptedHttp {
            calls: Mutex::new(Vec::new()),
            api_replies: Mutex::new(VecDeque::from([
                FakeHttpReply::Error("dns failure".into()),
                FakeHttpReply::Response {
                    status: 502,
                    headers: Vec::new(),
                    body: Vec::new(),
                },
                FakeHttpReply::Error("connection reset".into()),
            ])),
            asset_url: String::new(),
            asset_reply: Mutex::new(None),
        });
        let u = Updater::new(UpdaterOptions {
            current_version: "0.6.5".into(),
            http: Some(http.clone()),
            runner: Some(runner.clone()),
            env: Some(env),
            sleep: Some(Arc::new(move |d| sleeps_cb.lock().unwrap().push(d))),
            ..UpdaterOptions::default()
        });
        let res = u.apply_update(Some(dl_url), true);
        assert_eq!(res["ok"], json!(false));
        assert!(res["error"].as_str().unwrap().contains("connection reset"));
        assert_eq!(http.calls().len(), 3);
        assert_eq!(
            *sleeps.lock().unwrap(),
            vec![Duration::from_millis(1500), Duration::from_millis(3000)]
        );
        assert!(runner.spawned().is_empty());
        assert!(runner.ran().is_empty());
    }

    // 2. HTTP 404 (no releases) and HTTP 403/429 (rate limit) do not retry and run nothing.
    {
        let dir = TempDir::new("http-codes");
        let env = Arc::new(FakeEnv::new(dir.path(), PlatformKind::Windows));
        let http = Arc::new(ScriptedHttp {
            calls: Mutex::new(Vec::new()),
            api_replies: Mutex::new(VecDeque::from([
                FakeHttpReply::Response {
                    status: 404,
                    headers: Vec::new(),
                    body: Vec::new(),
                },
                FakeHttpReply::Response {
                    status: 403,
                    headers: vec![("X-RateLimit-Remaining".into(), "0".into())],
                    body: Vec::new(),
                },
                FakeHttpReply::Response {
                    status: 403,
                    headers: Vec::new(),
                    body: Vec::new(),
                },
            ])),
            asset_url: String::new(),
            asset_reply: Mutex::new(None),
        });
        let u = Updater::new(UpdaterOptions {
            current_version: "0.6.5".into(),
            http: Some(http.clone()),
            env: Some(env),
            sleep: Some(Arc::new(|_| panic!("404/403 must not retry"))),
            ..UpdaterOptions::default()
        });
        assert_eq!(
            u.check_update(),
            json!({
                "ok": true,
                "update": false,
                "current": "0.6.5",
                "latest": null,
                "notes": "",
                "reason": "no releases yet",
            })
        );
        let rate = u.check_update();
        assert_eq!(rate["ok"], json!(false));
        assert!(rate["error"].as_str().unwrap().contains("rate limit"));
        let forb = u.check_update();
        assert_eq!(
            forb,
            json!({"ok": false, "error": "HTTP 403 (forbidden)", "current": "0.6.5"})
        );
    }

    // 3. Same or older release version, forged caller URL, and untrusted GitHub asset URL.
    {
        assert!(trusted_asset_url(dl_url, GITHUB_REPO));
        for bad in [
            "http://github.com/MrWhosNexus/Aether-HE/releases/download/v1/a.exe",
            "https://github.com/MrWhosNexus/Aether-HE/releases/download/",
            "https://github.com/MrWhosNexus/Aether-HE/releases/download/../../x/a.exe",
            "https://github.com/MrWhosNexus/Aether-HE/releases/download/v1/a.exe?x=1",
            "https://github.com/MrWhosNexus/Aether-HE/releases/download/v1/a.exe#frag",
            "https://github.com/MrWhosNexus/Aether-HE/releases/download/v1\\a.exe",
            "https://user@github.com/MrWhosNexus/Aether-HE/releases/download/v1/a.exe",
            "https://github.com.evil/MrWhosNexus/Aether-HE/releases/download/v1/a.exe",
            "https://github.com/someone-else/Aether-HE/releases/download/v1/a.exe",
        ] {
            assert!(!trusted_asset_url(bad, GITHUB_REPO), "accepted bad url {bad}");
        }

        let dir = TempDir::new("guards");
        let env = Arc::new(FakeEnv::new(dir.path(), PlatformKind::Windows));
        let runner = Arc::new(FakeRunner::new());

        // Forged caller URL differs from latest release URL.
        let rel = json!({
            "tag_name": "v0.7.0",
            "assets": [asset_json("AetherHE-Setup.exe", dl_url, Some(10), Some("aa"), "uploaded")]
        });
        let http = Arc::new(ScriptedHttp::single_release(rel, dl_url, vec![0; 10]));
        let u = Updater::new(UpdaterOptions {
            current_version: "0.6.5".into(),
            http: Some(http.clone()),
            runner: Some(runner.clone()),
            env: Some(env.clone()),
            sleep: Some(Arc::new(|_| {})),
            ..UpdaterOptions::default()
        });
        let forged = u.apply_update(Some("https://evil.example/AetherHE-Setup.exe"), true);
        assert_eq!(forged["ok"], json!(false));
        assert!(forged["error"].as_str().unwrap().contains("changed since it was checked"));
        assert_eq!(http.calls().len(), 1);
        assert!(runner.spawned().is_empty());

        // Downgrade / reinstall refused.
        let same_rel = json!({
            "tag_name": "v0.6.5",
            "assets": [asset_json("AetherHE-Setup.exe", dl_url, Some(10), Some("aa"), "uploaded")]
        });
        let http_same = Arc::new(ScriptedHttp::single_release(same_rel, dl_url, vec![0; 10]));
        let u_same = Updater::new(UpdaterOptions {
            current_version: "0.6.5".into(),
            http: Some(http_same.clone()),
            runner: Some(runner.clone()),
            env: Some(env),
            sleep: Some(Arc::new(|_| {})),
            ..UpdaterOptions::default()
        });
        let downgrade = u_same.apply_update(None, true);
        assert_eq!(downgrade["ok"], json!(false));
        assert!(downgrade["error"].as_str().unwrap().contains("no newer version"));
        assert_eq!(http_same.calls().len(), 1);
        assert!(runner.spawned().is_empty());
    }
}

// ---------------------------------------------------------------------------
// 7. autoUpdate preference semantics and JSON shapes
// ---------------------------------------------------------------------------

#[test]
fn auto_update_preference_semantics_and_merge() {
    let dir = TempDir::new("prefs");
    let settings_path = dir.path().join("settings.json");
    let (read, write) = settings_closures_for_path(&settings_path);

    // First run (missing file) -> null.
    assert_eq!(
        get_auto_update(|| read()),
        json!({"ok": true, "autoUpdate": null})
    );

    // Absent key -> null; non-bool value -> null.
    fs::write(&settings_path, r#"{"theme": "dark", "poll": 1000}"#).unwrap();
    assert_eq!(
        get_auto_update(|| read()),
        json!({"ok": true, "autoUpdate": null})
    );
    fs::write(&settings_path, r#"{"autoUpdate": 1, "theme": "dark"}"#).unwrap();
    assert_eq!(
        get_auto_update(|| read()),
        json!({"ok": true, "autoUpdate": null})
    );

    // Merge true / false without clobbering sibling keys.
    fs::write(&settings_path, r#"{"theme": "dark", "poll": 1000}"#).unwrap();
    assert_eq!(
        set_auto_update(true, |p| write(p)),
        json!({"ok": true, "autoUpdate": true})
    );
    assert_eq!(
        get_auto_update(|| read()),
        json!({"ok": true, "autoUpdate": true})
    );
    let saved: Value = serde_json::from_str(&fs::read_to_string(&settings_path).unwrap()).unwrap();
    assert_eq!(saved["theme"], json!("dark"));
    assert_eq!(saved["poll"], json!(1000));
    assert_eq!(saved["autoUpdate"], json!(true));

    assert_eq!(
        set_auto_update(false, |p| write(p)),
        json!({"ok": true, "autoUpdate": false})
    );
    assert_eq!(
        get_auto_update(|| read()),
        json!({"ok": true, "autoUpdate": false})
    );

    // Corrupt file and non-object JSON read as null and recover cleanly on write.
    fs::write(&settings_path, "{corrupt json").unwrap();
    assert_eq!(
        get_auto_update(|| read()),
        json!({"ok": true, "autoUpdate": null})
    );
    assert_eq!(
        set_auto_update(true, |p| write(p)),
        json!({"ok": true, "autoUpdate": true})
    );
    assert_eq!(
        get_auto_update(|| read()),
        json!({"ok": true, "autoUpdate": true})
    );

    fs::write(&settings_path, "[1, 2, 3]").unwrap();
    assert_eq!(
        get_auto_update(|| read()),
        json!({"ok": true, "autoUpdate": null})
    );

    // Write failure returns {ok: false, error}.
    let err_res = set_auto_update(true, |_| Err("disk full".into()));
    assert_eq!(err_res, json!({"ok": false, "error": "disk full"}));
}

// ---------------------------------------------------------------------------
// 8. Flatpak and bare Linux apply flows
// ---------------------------------------------------------------------------

#[test]
fn flatpak_and_bare_linux_apply_flows() {
    let payload = b"FLATPAK-BUNDLE-DATA".to_vec();
    let sha = sha256_hex(&payload);
    let dl_url =
        "https://github.com/MrWhosNexus/Aether-HE/releases/download/v0.7.0/AetherHE.flatpak";
    let rel = json!({
        "tag_name": "v0.7.0",
        "assets": [asset_json("AetherHE.flatpak", dl_url, Some(payload.len() as u64), Some(&sha), "uploaded")]
    });

    // Flatpak: installs on host via flatpak-spawn and removes downloaded bundle afterwards.
    let dir = TempDir::new("flatpak");
    let mut env_cfg = FakeEnv::new(dir.path(), PlatformKind::Flatpak);
    let xdg = dir.path().join("xdg-data");
    env_cfg.xdg_data = Some(xdg.clone());
    let env = Arc::new(env_cfg);
    let runner = Arc::new(FakeRunner::new());
    let http = Arc::new(ScriptedHttp::single_release(
        rel.clone(),
        dl_url,
        payload.clone(),
    ));
    let u = Updater::new(UpdaterOptions {
        current_version: "0.6.5".into(),
        http: Some(http),
        runner: Some(runner.clone()),
        env: Some(env),
        sleep: Some(Arc::new(|_| {})),
        ..UpdaterOptions::default()
    });
    let res = u.apply_update(Some(dl_url), true);
    assert_eq!(res, json!({"ok": true, "action": "installed", "restart": true}));
    let expected_bundle = xdg.join("AetherHE.flatpak");
    assert!(
        !expected_bundle.exists(),
        "flatpak bundle must be cleaned up after host install"
    );
    let ran = runner.ran();
    assert_eq!(ran.len(), 1);
    assert_eq!(
        ran[0],
        vec![
            "flatpak-spawn".to_string(),
            "--host".to_string(),
            format!("--directory={}", xdg.display()),
            "flatpak".to_string(),
            "install".to_string(),
            "--user".to_string(),
            "--reinstall".to_string(),
            "--noninteractive".to_string(),
            "-y".to_string(),
            expected_bundle.display().to_string(),
        ]
    );

    // Bare Linux: downloads to temp dir and runs nothing.
    let dir_lin = TempDir::new("linux");
    let env_lin = Arc::new(FakeEnv::new(dir_lin.path(), PlatformKind::Linux));
    let runner_lin = Arc::new(FakeRunner::new());
    let http_lin = Arc::new(ScriptedHttp::single_release(rel, dl_url, payload.clone()));
    let u_lin = Updater::new(UpdaterOptions {
        current_version: "0.6.5".into(),
        http: Some(http_lin),
        runner: Some(runner_lin.clone()),
        env: Some(env_lin.clone()),
        sleep: Some(Arc::new(|_| {})),
        ..UpdaterOptions::default()
    });
    let res_lin = u_lin.apply_update(Some(dl_url), true);
    let expected_lin_dest = env_lin.temp_dir().join("AetherHE.flatpak");
    assert_eq!(
        res_lin,
        json!({
            "ok": true,
            "action": "downloaded",
            "path": expected_lin_dest.display().to_string(),
        })
    );
    assert_eq!(fs::read(&expected_lin_dest).unwrap(), payload);
    assert!(runner_lin.ran().is_empty());
    assert!(runner_lin.spawned().is_empty());
}

// ---------------------------------------------------------------------------
// 9. macOS verbatim swap script, Mach-O/plist parsers, swap flow, failed-version, AETHER_SELFTEST
// ---------------------------------------------------------------------------

#[test]
fn macos_swap_helper_matches_python_verbatim() {
    assert!(
        !MACOS_SWAP_HELPER.contains('\r'),
        "swap.sh must use pure LF line endings"
    );
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let py_path = manifest_dir.join("..").join("..").join("updater.py");
    let py_src = fs::read_to_string(&py_path)
        .expect("read updater.py")
        .replace("\r\n", "\n");
    let marker = "_MACOS_SWAP_HELPER = r'''";
    let start = py_src.find(marker).expect("find _MACOS_SWAP_HELPER") + marker.len();
    let end = py_src[start..].find("'''").expect("find closing '''") + start;
    let py_script = &py_src[start..end];
    assert_eq!(MACOS_SWAP_HELPER, py_script);
}

#[test]
fn macho_and_plist_parsers_handle_thin_fat_xml_and_binary() {
    let dir = TempDir::new("macho-plist");

    // Thin 64-bit little-endian arm64 Mach-O (`0xCFFAEDFE` -> bytes `cf fa ed fe`, cpu `0x0100000C` LE).
    let arm_bin = dir.path().join("thin-arm64");
    let mut arm_bytes = vec![0xcf, 0xfa, 0xed, 0xfe];
    arm_bytes.extend_from_slice(&0x0100_000Cu32.to_le_bytes());
    fs::write(&arm_bin, &arm_bytes).unwrap();
    assert_eq!(
        macho_archs(&arm_bin),
        ["arm64".to_string()].into_iter().collect()
    );

    // Universal fat Mach-O (`0xCAFEBABE`, count=2 BE, 20-byte entries for arm64 + x86_64).
    let fat_bin = dir.path().join("fat");
    let mut fat_bytes = vec![0xca, 0xfe, 0xba, 0xbe];
    fat_bytes.extend_from_slice(&2u32.to_be_bytes());
    let mut entry1 = [0u8; 20];
    entry1[..4].copy_from_slice(&0x0100_000Cu32.to_be_bytes());
    let mut entry2 = [0u8; 20];
    entry2[..4].copy_from_slice(&0x0100_0007u32.to_be_bytes());
    fat_bytes.extend_from_slice(&entry1);
    fat_bytes.extend_from_slice(&entry2);
    fs::write(&fat_bin, &fat_bytes).unwrap();
    assert_eq!(
        macho_archs(&fat_bin),
        ["arm64".to_string(), "x86_64".to_string()]
            .into_iter()
            .collect()
    );

    // Java class file (`0xCAFEBABE` followed by minor/major version > 16) is rejected.
    let java_cls = dir.path().join("Main.class");
    fs::write(&java_cls, [0xca, 0xfe, 0xba, 0xbe, 0x00, 0x00, 0x00, 0x3d]).unwrap();
    assert!(macho_archs(&java_cls).is_empty());

    // XML Info.plist with nested array/dict and entity escaping.
    let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>io.github.mrwhosnexus.AetherHE</string>
    <key>CFBundleNested</key>
    <array><dict><key>CFBundleIdentifier</key><string>ignored.inner</string></dict></array>
    <key>CFBundleShortVersionString</key>
    <string>0.7.0</string>
    <key>CFBundleExecutable</key>
    <string>AetherHE</string>
</dict>
</plist>"#;
    let parsed = parse_info_plist(xml).unwrap();
    assert_eq!(parsed.get("CFBundleIdentifier").map(String::as_str), Some(MACOS_BUNDLE_ID));
    assert_eq!(parsed.get("CFBundleShortVersionString").map(String::as_str), Some("0.7.0"));
    assert_eq!(parsed.get("CFBundleExecutable").map(String::as_str), Some("AetherHE"));

    // Bundle resolution helper.
    let exe_in_app = dir
        .path()
        .join("Applications")
        .join("AetherHE.app")
        .join("Contents")
        .join("MacOS")
        .join("AetherHE");
    fs::create_dir_all(exe_in_app.parent().unwrap()).unwrap();
    fs::write(&exe_in_app, b"").unwrap();
    assert!(resolve_macos_bundle(&exe_in_app, false).is_none());
    // The resolver returns a canonical path; the temp dir may not be one (`RUNNER~1` on
    // Windows CI, `/var` -> `/private/var` on macOS), so compare both sides canonicalized.
    let bundle = resolve_macos_bundle(&exe_in_app, true).expect("bundle");
    assert_eq!(
        fs::canonicalize(bundle).unwrap(),
        fs::canonicalize(dir.path().join("Applications").join("AetherHE.app")).unwrap()
    );
}

#[test]
fn macos_in_place_swap_failed_version_and_selftest_markers() {
    let dir = TempDir::new("macos-swap");
    let apps_dir = dir.path().join("Applications");
    let installed_app = apps_dir.join("AetherHE.app");
    fs::create_dir_all(installed_app.join("Contents").join("MacOS")).unwrap();

    let mut env_cfg = FakeEnv::new(dir.path(), PlatformKind::MacOs);
    env_cfg.arch = "arm64".into();
    env_cfg.bundle = Some(installed_app.clone());
    let cache_dir = env_cfg
        .home
        .join("Library")
        .join("Caches")
        .join("AetherHE")
        .join("updates");
    fs::create_dir_all(&cache_dir).unwrap();

    // 1. AETHER_SELFTEST skips launch and healthy markers; normal bundle writes them & prunes old markers.
    {
        let mut selftest_env = env_cfg.clone();
        selftest_env.selftest = true;
        let u_self = Updater::new(UpdaterOptions {
            current_version: "0.7.0".into(),
            env: Some(Arc::new(selftest_env)),
            ..UpdaterOptions::default()
        });
        assert!(!u_self.macos_health_wanted());
        assert!(!u_self.macos_note_launch());
        assert!(!u_self.macos_note_healthy());
        assert!(!macos_health_marker_path(&cache_dir, "0.7.0").exists());

        // Seed stale markers from an earlier version; macos_note_healthy prunes them.
        let old_health = macos_health_marker_path(&cache_dir, "0.6.5");
        let old_launch = macos_launch_pidfile_path(&cache_dir, "0.6.5");
        fs::write(&old_health, "111\n").unwrap();
        fs::write(&old_launch, "111\n").unwrap();

        let u_live = Updater::new(UpdaterOptions {
            current_version: "0.7.0".into(),
            env: Some(Arc::new(env_cfg.clone())),
            ..UpdaterOptions::default()
        });
        assert!(u_live.macos_health_wanted());
        assert!(u_live.macos_note_launch());
        assert_eq!(
            fs::read_to_string(macos_launch_pidfile_path(&cache_dir, "0.7.0")).unwrap(),
            "4242\n"
        );
        assert!(u_live.macos_note_healthy());
        assert_eq!(
            fs::read_to_string(macos_health_marker_path(&cache_dir, "0.7.0")).unwrap(),
            "4242\n"
        );
        assert!(!old_health.exists());
        assert!(!old_launch.exists());
    }

    // 2. failed-version record skips automatic install without downloading, but retries on manual=true.
    let zip_bytes = b"FAKE-DITTO-ZIP-PAYLOAD".to_vec();
    let zip_sha = sha256_hex(&zip_bytes);
    let dl_url = "https://github.com/MrWhosNexus/Aether-HE/releases/download/v0.7.0/AetherHE-macos-arm64.zip";
    let rel = json!({
        "tag_name": "v0.7.0",
        "html_url": "https://github.com/MrWhosNexus/Aether-HE/releases/tag/v0.7.0",
        "assets": [asset_json("AetherHE-macos-arm64.zip", dl_url, Some(zip_bytes.len() as u64), Some(&zip_sha), "uploaded")]
    });
    fs::write(macos_failmark_path(&cache_dir), "0.7.0\n").unwrap();

    // Fake runner: when `/usr/bin/ditto -x -k <zip> <payload>` runs, create a valid arm64 staged bundle!
    let runner = Arc::new(FakeRunner::with_run_hook(Arc::new(|argv| {
        if argv.first().map(String::as_str) == Some("/usr/bin/ditto") {
            let payload_dir = PathBuf::from(&argv[4]);
            let staged_app = payload_dir.join("AetherHE.app");
            let macos_dir = staged_app.join("Contents").join("MacOS");
            fs::create_dir_all(&macos_dir).unwrap();
            let mut macho = vec![0xcf, 0xfa, 0xed, 0xfe];
            macho.extend_from_slice(&0x0100_000Cu32.to_le_bytes());
            fs::write(macos_dir.join("AetherHE"), macho).unwrap();
            let plist = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>{MACOS_BUNDLE_ID}</string>
  <key>CFBundleShortVersionString</key><string>0.7.0</string>
  <key>CFBundleExecutable</key><string>AetherHE</string>
</dict></plist>"#
            );
            fs::write(staged_app.join("Contents").join("Info.plist"), plist).unwrap();
        }
        Ok(CommandOutput {
            status: 0,
            stdout: String::new(),
            stderr: String::new(),
        })
    })));

    let http = Arc::new(ScriptedHttp {
        calls: Mutex::new(Vec::new()),
        api_replies: Mutex::new(VecDeque::from([
            FakeHttpReply::Response {
                status: 200,
                headers: Vec::new(),
                body: serde_json::to_vec(&rel).unwrap(),
            },
            FakeHttpReply::Response {
                status: 200,
                headers: Vec::new(),
                body: serde_json::to_vec(&rel).unwrap(),
            },
        ])),
        asset_url: dl_url.into(),
        asset_reply: Mutex::new(Some(FakeHttpReply::Response {
            status: 200,
            headers: vec![("Content-Length".into(), zip_bytes.len().to_string())],
            body: zip_bytes.clone(),
        })),
    });

    let exited = Arc::new(AtomicUsize::new(0));
    let ex_cb = exited.clone();
    let u = Updater::new(UpdaterOptions {
        current_version: "0.6.5".into(),
        http: Some(http.clone()),
        runner: Some(runner.clone()),
        env: Some(Arc::new(env_cfg)),
        on_exit: Some(Arc::new(move || {
            ex_cb.fetch_add(1, Ordering::SeqCst);
        })),
        sleep: Some(Arc::new(|_| {})),
        macos_opener: Some("/tmp/fake-open".into()),
        ..UpdaterOptions::default()
    });

    // Unattended (manual = false) skips without downloading.
    let skipped = u.apply_update(Some(dl_url), false);
    assert_eq!(skipped["ok"], json!(true));
    assert_eq!(skipped["action"], json!("skipped"));
    assert_eq!(skipped["manual"], json!(true));
    assert_eq!(http.calls().len(), 1, "must not download when skipped");
    assert!(runner.spawned().is_empty());
    assert_eq!(exited.load(Ordering::SeqCst), 0);

    // Manual click (manual = true) retries in place and launches detached swap.sh!
    let installed = u.apply_update(Some(dl_url), true);
    assert_eq!(
        installed,
        json!({"ok": true, "action": "installer_launched", "quit": true})
    );
    assert_eq!(exited.load(Ordering::SeqCst), 1);
    assert!(
        !cache_dir.join("AetherHE-macos-arm64.zip").exists(),
        "downloaded zip must be deleted once staged"
    );

    let spawns = runner.spawned();
    assert_eq!(spawns.len(), 1);
    assert_eq!(spawns[0].argv[0], "/bin/sh");
    assert!(spawns[0].argv[1].ends_with("swap.sh"));
    assert_eq!(
        fs::read_to_string(&spawns[0].argv[1]).unwrap(),
        MACOS_SWAP_HELPER
    );
    assert_eq!(spawns[0].argv[2], "4242"); // PID
    assert_eq!(spawns[0].argv[3], installed_app.display().to_string()); // APP
    assert_eq!(spawns[0].argv[6], "60"); // EXIT TIMEOUT
    assert_eq!(spawns[0].argv[8], "/tmp/fake-open"); // OPENER
    assert_eq!(spawns[0].argv[11], "0.7.0"); // VERSION
    assert_eq!(
        spawns[0].argv[12],
        macos_health_marker_path(&cache_dir, "0.7.0").display().to_string()
    );
    assert_eq!(spawns[0].argv[13], "90"); // HEALTHWAIT
    assert_eq!(
        spawns[0].argv[14],
        macos_launch_pidfile_path(&cache_dir, "0.7.0").display().to_string()
    );
    assert_eq!(spawns[0].cwd, Some(PathBuf::from("/")));
    assert!(spawns[0].new_session);
}
