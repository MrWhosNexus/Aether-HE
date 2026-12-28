//! Cross-platform GitHub Releases self-updater (port of `updater.py` + `app_web.py` bridge shapes).
//!
//! Reads `https://api.github.com/repos/MrWhosNexus/Aether-HE/releases/latest`, verifies asset
//! URLs, sizes, and SHA-256 digests before atomically placing downloads, and applies updates
//! per platform (Windows Inno Setup `/SILENT /NOCANCEL`, Flatpak `flatpak-spawn --host`, macOS
//! bundle verification + detached `swap.sh` with health-marker rollback). Never publishes, tags,
//! or modifies remote state.

pub mod macos;
mod private_dir;
pub mod transport;

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

pub use macos::{
    macho_archs, macos_failmark_path, macos_health_marker_path, macos_launch_pidfile_path,
    macos_version_tag, parse_info_plist, resolve_macos_bundle, UpdateRejected, MACOS_BUNDLE_ID,
    MACOS_EXIT_TIMEOUT, MACOS_HEALTH_TIMEOUT, MACOS_OPENER, MACOS_STAGE_PREFIX, MACOS_SWAP_HELPER,
};
pub use transport::{
    default_macos_arch, NoHttp, NoProcesses, system_home_dir, system_in_flatpak, CommandOutput, EnvProbe, HttpClient,
    HttpResponse, ProcessRunner, RunningChild, SystemEnv, SystemProcessRunner, UreqClient,
};

pub const GITHUB_REPO: &str = "MrWhosNexus/Aether-HE";
pub const USER_AGENT: &str = "AetherHE-Updater";
pub const GITHUB_ACCEPT: &str = "application/vnd.github+json";
pub const AUTO_UPDATE_KEY: &str = "autoUpdate";
pub const BUSY_ERROR: &str = "update already in progress";

const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
const CHUNK_SIZE: usize = 65536;

/// Settings reader closure returning the parsed `settings.json` value, or `None` when absent/unreadable.
pub type ReadSettings = Arc<dyn Fn() -> Option<Value> + Send + Sync>;
/// Settings writer closure merging a top-level patch into `settings.json`.
pub type WriteSettings = Arc<dyn Fn(Map<String, Value>) -> Result<(), String> + Send + Sync>;
/// Callback invoked when `apply_update` launches an installer or swap helper that requires exiting.
pub type ExitSignal = Arc<dyn Fn() + Send + Sync>;
/// Sleep hook used between transient `check_update` retries (`1.5s`, `3.0s`).
pub type SleepFn = Arc<dyn Fn(Duration) + Send + Sync>;
/// Optional per-chunk progress callback `(done_bytes, total_bytes)`.
pub type ProgressCallback = Arc<dyn Fn(u64, u64) + Send + Sync>;

/// Runtime packaging/OS classification matching `updater.platform_kind()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlatformKind {
    Windows,
    MacOs,
    Flatpak,
    Linux,
}

impl PlatformKind {
    pub fn detect() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else if system_in_flatpak() {
            Self::Flatpak
        } else {
            Self::Linux
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::MacOs => "macos",
            Self::Flatpak => "flatpak",
            Self::Linux => "linux",
        }
    }
}

/// Selected GitHub release asset metadata (`updater._pick_asset_full`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickedAsset {
    pub url: Option<String>,
    pub name: Option<String>,
    pub size: Option<u64>,
    pub sha256: Option<String>,
}

/// Parse a version tag under `updater.py`'s three-integer rule:
/// strip leading `v`/`V`, drop `-` and `+` suffixes, extract digits per dot component,
/// pad missing components with `0`, and truncate to 3 components.
pub fn parse_version(v: &str) -> (u64, u64, u64) {
    let core = v
        .trim()
        .trim_start_matches(['v', 'V'])
        .split('-')
        .next()
        .unwrap_or("")
        .split('+')
        .next()
        .unwrap_or("");
    let mut out = [0u64; 3];
    for (idx, part) in core.split('.').take(3).enumerate() {
        let digits: String = part.chars().filter(|c| c.is_ascii_digit()).collect();
        out[idx] = if digits.is_empty() {
            0
        } else {
            digits.parse::<u64>().unwrap_or(u64::MAX)
        };
    }
    (out[0], out[1], out[2])
}

/// True when `latest` parses strictly greater than `current` under [`parse_version`].
pub fn is_newer(latest: &str, current: &str) -> bool {
    parse_version(latest) > parse_version(current)
}

/// Select the installable release asset for `kind` (`macos_arch` is used only when `kind == PlatformKind::MacOs`).
pub fn pick_asset_full(
    assets: &[Value],
    kind: PlatformKind,
    macos_arch: &str,
) -> Option<PickedAsset> {
    let find = |needles: &[&str], exclude: &[&str]| -> Option<PickedAsset> {
        for a in assets {
            let Some(obj) = a.as_object() else {
                continue;
            };
            let name_orig = obj.get("name").and_then(Value::as_str);
            let name = name_orig.unwrap_or("").to_lowercase();
            match obj.get("state") {
                None | Some(Value::Null) => {}
                Some(Value::String(s)) if s == "uploaded" => {}
                _ => continue,
            }
            if exclude.iter().any(|x| name.contains(x)) {
                continue;
            }
            if needles.iter().all(|n| name.contains(n)) {
                let digest = obj.get("digest").and_then(Value::as_str).unwrap_or("");
                let sha = digest
                    .split_once("sha256:")
                    .map(|(_, rest)| rest.trim().to_string())
                    .filter(|s| !s.is_empty());
                return Some(PickedAsset {
                    url: obj
                        .get("browser_download_url")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    name: name_orig.map(str::to_string),
                    size: obj.get("size").and_then(Value::as_u64),
                    sha256: sha,
                });
            }
        }
        None
    };

    match kind {
        PlatformKind::Windows => find(&["setup", ".exe"], &[]).or_else(|| find(&[".exe"], &[])),
        PlatformKind::Flatpak | PlatformKind::Linux => find(&[".flatpak"], &[]),
        PlatformKind::MacOs => {
            let arch = macos_arch.to_lowercase();
            if let Some(hit) = find(&["macos", &arch, ".zip"], &[]) {
                return Some(hit);
            }
            let aliases = macos::macos_arch_aliases(&arch);
            let foreign: Vec<&str> = macos::MACOS_ARCH_TAGS
                .iter()
                .copied()
                .filter(|&tag| tag != "universal2" && !aliases.contains(tag))
                .collect();
            find(&["macos", ".zip"], &foreign)
        }
    }
}

/// Backwards-compatible `(url, name)` asset picker matching `updater._pick_asset`.
pub fn pick_asset(
    assets: &[Value],
    kind: PlatformKind,
    macos_arch: &str,
) -> (Option<String>, Option<String>) {
    match pick_asset_full(assets, kind, macos_arch) {
        Some(a) => (a.url, a.name),
        None => (None, None),
    }
}

/// Validate that `url` is an HTTPS GitHub release asset download belonging to `repo`
/// with no traversal, query, fragment, backslash, or userinfo components.
pub fn trusted_asset_url(url: &str, repo: &str) -> bool {
    let prefix = format!("https://github.com/{repo}/releases/download/");
    let Some(rest) = url.strip_prefix(&prefix) else {
        return false;
    };
    !rest.is_empty()
        && !rest.contains("..")
        && !rest.contains('\\')
        && !rest.contains('?')
        && !rest.contains('#')
        && !url.contains('@')
}

/// Read the `autoUpdate` preference via `read_settings`, returning `app_web.py`'s shape:
/// `{"ok": true, "autoUpdate": true | false | null}`.
pub fn get_auto_update(read_settings: impl FnOnce() -> Option<Value>) -> Value {
    let pref = read_settings()
        .and_then(|v| v.as_object().and_then(|o| o.get(AUTO_UPDATE_KEY)).cloned())
        .and_then(|v| v.as_bool());
    json!({
        "ok": true,
        "autoUpdate": pref,
    })
}

/// Persist the `autoUpdate` preference via `write_settings`, returning `app_web.py`'s shape:
/// `{"ok": true, "autoUpdate": bool}` or `{"ok": false, "error": "..."}`.
pub fn set_auto_update(
    on: bool,
    write_settings: impl FnOnce(Map<String, Value>) -> Result<(), String>,
) -> Value {
    let mut patch = Map::new();
    patch.insert(AUTO_UPDATE_KEY.to_string(), Value::Bool(on));
    match write_settings(patch) {
        Ok(()) => json!({
            "ok": true,
            "autoUpdate": on,
        }),
        Err(e) => json!({
            "ok": false,
            "error": e,
        }),
    }
}

/// Build `(ReadSettings, WriteSettings)` closures backed directly by a `settings.json` path,
/// implementing `updater.py` lines 152-177 (missing/corrupt/non-object file reads as `None`
/// and merges cleanly as an empty object while preserving sibling keys).
pub fn settings_closures_for_path(path: impl Into<PathBuf>) -> (ReadSettings, WriteSettings) {
    let path = path.into();
    let file_lock = Arc::new(Mutex::new(()));

    let read_path = path.clone();
    let r_lock = file_lock.clone();
    let read: ReadSettings = Arc::new(move || {
        let _g = lock(&r_lock);
        let text = fs::read_to_string(&read_path).ok()?;
        serde_json::from_str::<Value>(&text).ok()
    });

    let write_path = path;
    let w_lock = file_lock;
    let write: WriteSettings = Arc::new(move |patch| {
        let _g = lock(&w_lock);
        if let Some(parent) = write_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        let mut obj = fs::read_to_string(&write_path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| match v {
                Value::Object(m) => Some(m),
                _ => None,
            })
            .unwrap_or_default();
        for (k, v) in patch {
            obj.insert(k, v);
        }
        let encoded = serde_json::to_string_pretty(&Value::Object(obj)).map_err(|e| e.to_string())?;
        let tmp = part_path_with_pid(&write_path);
        fs::write(&tmp, encoded).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &write_path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            e.to_string()
        })
    });

    (read, write)
}

/// True when running inside an installed macOS `.app` bundle and `AETHER_SELFTEST` is unset.
pub fn macos_health_wanted() -> bool {
    macos::macos_health_wanted_with(&SystemEnv)
}

/// Record `launching-<version>` PID marker early on macOS startup (`updater.macos_note_launch`).
pub fn macos_note_launch(version: &str) -> bool {
    macos::macos_note_launch_with(version, &SystemEnv)
}

/// Record `healthy-<version>` marker and prune older markers once the UI is up (`updater.macos_note_healthy`).
pub fn macos_note_healthy(version: &str) -> bool {
    macos::macos_note_healthy_with(version, &SystemEnv)
}

/// `app_web.py`'s exit: a thread that waits 0.6 s (so the bridge reply gets out) and then
/// exits. Meant to be the body of the `on_exit` callback main.rs supplies.
pub fn spawn_delayed_exit() {
    thread::spawn(|| {
        thread::sleep(Duration::from_millis(600));
        std::process::exit(0);
    });
}

/// Construction options for [`Updater`]. A missing `http` / `runner` is INERT (every call
/// fails; nothing is fetched or run), a missing `env` is the real host probe. Use
/// [`UpdaterOptions::production`] for the real HTTPS client and process runner.
pub struct UpdaterOptions {
    pub current_version: String,
    pub repo: String,
    pub http: Option<Arc<dyn HttpClient>>,
    pub runner: Option<Arc<dyn ProcessRunner>>,
    pub env: Option<Arc<dyn EnvProbe>>,
    pub on_exit: Option<ExitSignal>,
    pub on_progress: Option<ProgressCallback>,
    pub sleep: Option<SleepFn>,
    pub macos_opener: Option<String>,
}

impl UpdaterOptions {
    /// The real thing: `ureq` HTTPS, `std::process`, the host environment.
    pub fn production(current_version: impl Into<String>) -> Self {
        Self {
            current_version: current_version.into(),
            http: Some(Arc::new(UreqClient)),
            runner: Some(Arc::new(SystemProcessRunner)),
            env: Some(Arc::new(SystemEnv)),
            ..Self::default()
        }
    }
}

impl Default for UpdaterOptions {
    fn default() -> Self {
        Self {
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            repo: GITHUB_REPO.to_string(),
            http: None,
            runner: None,
            env: None,
            on_exit: None,
            on_progress: None,
            sleep: None,
            macos_opener: None,
        }
    }
}

#[derive(Clone, Debug)]
struct ProgressState {
    phase: String,
    done: u64,
    total: u64,
    pct: u64,
}

impl Default for ProgressState {
    fn default() -> Self {
        Self {
            phase: "idle".to_string(),
            done: 0,
            total: 0,
            pct: 0,
        }
    }
}

#[derive(Default)]
struct PendingState {
    installer_proc: Option<Box<dyn RunningChild>>,
    /// Keeps the launched installer unwritable for as long as it may still be read.
    installer_guard: Option<File>,
    macos_swap_started: bool,
    macos_last_helper: Option<Box<dyn RunningChild>>,
}

#[derive(Debug)]
enum DownloadError {
    Integrity(String),
    Transport(String),
}

/// Stateful self-updater instance owning download progress, single-flight lock,
/// and spawned installer/helper child tracking.
pub struct Updater {
    current_version: String,
    repo: String,
    http: Arc<dyn HttpClient>,
    runner: Arc<dyn ProcessRunner>,
    env: Arc<dyn EnvProbe>,
    on_exit: Option<ExitSignal>,
    on_progress: Option<ProgressCallback>,
    sleep: SleepFn,
    macos_opener: String,
    apply_lock: Mutex<()>,
    progress: Mutex<ProgressState>,
    pending: Mutex<PendingState>,
}

impl Updater {
    ///
    /// On Windows this also removes the download folders earlier runs left behind, so build
    /// it only once the process is known to be the single running instance.
    pub fn new(opts: UpdaterOptions) -> Self {
        let env = opts.env.unwrap_or_else(|| Arc::new(SystemEnv));
        if env.platform_kind() == PlatformKind::Windows {
            private_dir::clean(&env.local_data_dir());
        }
        Self {
            current_version: opts.current_version,
            repo: opts.repo,
            http: opts.http.unwrap_or_else(|| Arc::new(NoHttp)),
            runner: opts.runner.unwrap_or_else(|| Arc::new(NoProcesses)),
            env,
            on_exit: opts.on_exit,
            on_progress: opts.on_progress,
            sleep: opts.sleep.unwrap_or_else(|| Arc::new(thread::sleep)),
            macos_opener: opts
                .macos_opener
                .unwrap_or_else(|| MACOS_OPENER.to_string()),
            apply_lock: Mutex::new(()),
            progress: Mutex::new(ProgressState::default()),
            pending: Mutex::new(PendingState::default()),
        }
    }

    /// Real HTTPS + real processes + real host (what the app uses).
    pub fn production(current_version: impl Into<String>) -> Self {
        Self::new(UpdaterOptions::production(current_version))
    }

    /// Read `autoUpdate` preference (`app_web.Api.get_auto_update`).
    pub fn get_auto_update(&self, read_settings: impl FnOnce() -> Option<Value>) -> Value {
        get_auto_update(read_settings)
    }

    /// Persist `autoUpdate` preference (`app_web.Api.set_auto_update`).
    pub fn set_auto_update(
        &self,
        on: bool,
        write_settings: impl FnOnce(Map<String, Value>) -> Result<(), String>,
    ) -> Value {
        set_auto_update(on, write_settings)
    }

    /// Current download/install progress (`app_web.Api.update_progress`):
    /// `{"ok": true, "phase": "...", "done": N, "total": N, "pct": N}`.
    pub fn update_progress(&self) -> Value {
        let p = lock(&self.progress).clone();
        json!({
            "ok": true,
            "phase": p.phase,
            "done": p.done,
            "total": p.total,
            "pct": p.pct,
        })
    }

    /// Query GitHub `releases/latest` with up to 3 attempts (`app_web.Api.check_update`).
    pub fn check_update(&self) -> Value {
        let kind = self.env.platform_kind();
        let macos_arch = self.env.macos_arch();
        let api_url = format!("https://api.github.com/repos/{}/releases/latest", self.repo);
        let headers = [("User-Agent", USER_AGENT), ("Accept", GITHUB_ACCEPT)];

        let mut rel: Option<Value> = None;
        let mut last_err: Option<String> = None;

        for attempt in 0..3 {
            match self.http.get(&api_url, &headers, CHECK_TIMEOUT) {
                Ok(mut resp) => {
                    if resp.status == 404 {
                        return json!({
                            "ok": true,
                            "update": false,
                            "current": self.current_version,
                            "latest": Value::Null,
                            "notes": "",
                            "reason": "no releases yet",
                        });
                    }
                    if resp.status == 403 || resp.status == 429 {
                        let remaining = resp.header("X-RateLimit-Remaining");
                        if remaining == Some("0") || resp.status == 429 {
                            return json!({
                                "ok": false,
                                "error": "GitHub rate limit reached — try again in an hour",
                                "current": self.current_version,
                            });
                        }
                        return json!({
                            "ok": false,
                            "error": format!("HTTP {} (forbidden)", resp.status),
                            "current": self.current_version,
                        });
                    }
                    if !(200..300).contains(&resp.status) {
                        last_err = Some(format!("HTTP {}", resp.status));
                    } else {
                        let mut body = Vec::new();
                        match resp
                            .body
                            .read_to_end(&mut body)
                            .map_err(|e| e.to_string())
                            .and_then(|_| {
                                serde_json::from_slice::<Value>(&body).map_err(|e| e.to_string())
                            }) {
                            Ok(v) if v.is_object() => {
                                rel = Some(v);
                                break;
                            }
                            Ok(_) => {
                                last_err = Some("invalid release payload".to_string());
                            }
                            Err(e) => {
                                last_err = Some(e);
                            }
                        }
                    }
                }
                Err(e) => {
                    last_err = Some(e);
                }
            }
            if attempt < 2 {
                let wait = Duration::from_millis(1500 * (attempt as u64 + 1));
                (self.sleep)(wait);
            }
        }

        let Some(rel) = rel else {
            let err = last_err
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "could not reach GitHub".to_string());
            return json!({
                "ok": false,
                "error": err,
                "current": self.current_version,
            });
        };

        let latest_raw = rel
            .get("tag_name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                rel.get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("");
        let newer = is_newer(latest_raw, &self.current_version);
        let empty_assets = Vec::new();
        let assets = rel
            .get("assets")
            .and_then(Value::as_array)
            .unwrap_or(&empty_assets);
        let asset = pick_asset_full(assets, kind, &macos_arch);
        let notes: String = rel
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .take(4000)
            .collect();
        let html_url = rel.get("html_url").and_then(Value::as_str).unwrap_or("");
        let latest_clean = latest_raw.trim_start_matches(['v', 'V']);

        json!({
            "ok": true,
            "update": newer && asset.is_some(),
            "newer": newer,
            "current": self.current_version,
            "latest": latest_clean,
            "notes": notes,
            "url": html_url,
            "asset_url": asset.as_ref().and_then(|a| a.url.clone()),
            "asset_name": asset.as_ref().and_then(|a| a.name.clone()),
            "asset_size": asset.as_ref().and_then(|a| a.size),
            "asset_sha256": asset.as_ref().and_then(|a| a.sha256.clone()),
            "kind": kind.as_str(),
        })
    }

    /// Re-verify, download, integrity-check, and install the latest release (`app_web.Api.apply_update`).
    ///
    /// Bridge-supplied `asset_name`, `asset_size`, and `asset_sha256` are untrusted in `updater.py`
    /// and always re-fetched from GitHub; if `asset_url` is non-empty and differs from the re-fetched
    /// release asset URL, the install is refused.
    pub fn apply_update(&self, asset_url: Option<&str>, manual: bool) -> Value {
        let Ok(_guard) = self.apply_lock.try_lock() else {
            return json!({"ok": false, "error": BUSY_ERROR});
        };
        self.apply_update_locked(asset_url, manual)
    }

    /// Convenience bridge adapter accepting positional JS arguments
    /// `(asset_url, asset_name, asset_size, asset_sha256, manual)` directly.
    pub fn apply_update_args(&self, args: &[Value]) -> Value {
        let caller_url = match args.first() {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.as_str()),
            Some(_) => {
                return json!({
                    "ok": false,
                    "error": "the update changed since it was checked - check for updates again",
                })
            }
        };
        let manual = args.get(4).is_some_and(js_truthy);
        self.apply_update(caller_url, manual)
    }

    /// The packaging this process is (`updater.platform_kind()`): `app_version`'s `kind`.
    pub fn platform_kind(&self) -> PlatformKind {
        self.env.platform_kind()
    }

    /// Instance-scoped macOS health-check gate using the configured [`EnvProbe`].
    pub fn macos_health_wanted(&self) -> bool {
        macos::macos_health_wanted_with(self.env.as_ref())
    }

    /// Instance-scoped `launching-<ver>` writer using the configured [`EnvProbe`].
    pub fn macos_note_launch(&self) -> bool {
        macos::macos_note_launch_with(&self.current_version, self.env.as_ref())
    }

    /// Instance-scoped `healthy-<ver>` writer using the configured [`EnvProbe`].
    pub fn macos_note_healthy(&self) -> bool {
        macos::macos_note_healthy_with(&self.current_version, self.env.as_ref())
    }

    fn apply_update_locked(&self, caller_asset_url: Option<&str>, manual: bool) -> Value {
        let kind = self.env.platform_kind();
        if self.installer_pending() {
            return json!({"ok": false, "error": BUSY_ERROR});
        }

        let chk = self.check_update();
        if chk.get("ok") != Some(&Value::Bool(true)) {
            self.reset_progress();
            let why = chk
                .get("error")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("no reply from GitHub");
            return json!({
                "ok": false,
                "error": format!("could not verify the update ({why}) - refusing to install"),
            });
        }

        let latest = chk
            .get("latest")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .trim_start_matches(['v', 'V'])
            .to_string();
        if latest.is_empty() || !is_newer(&latest, &self.current_version) {
            self.reset_progress();
            let latest_disp = if latest.is_empty() {
                "unknown"
            } else {
                latest.as_str()
            };
            return json!({
                "ok": false,
                "error": format!(
                    "no newer version to install (running {}, latest release is {latest_disp})",
                    self.current_version
                ),
            });
        }

        let Some(url) = chk
            .get("asset_url")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            return json!({"ok": false, "error": "no installable asset for this platform"});
        };

        if let Some(caller) = caller_asset_url.filter(|s| !s.is_empty()) {
            if caller != url {
                return json!({
                    "ok": false,
                    "error": "the update changed since it was checked - check for updates again",
                });
            }
        }

        if !trusted_asset_url(url, &self.repo) {
            return json!({
                "ok": false,
                "error": "update refused: unexpected download location",
            });
        }

        let asset_size = chk.get("asset_size").and_then(Value::as_u64);
        let asset_sha256 = chk
            .get("asset_sha256")
            .and_then(Value::as_str)
            .filter(|s| is_sha256_hex(s))
            .map(str::to_string);

        let raw_name = chk.get("asset_name").and_then(Value::as_str).unwrap_or("");
        let name_from_asset = safe_basename(raw_name);
        let name = if !name_from_asset.is_empty() {
            name_from_asset.to_string()
        } else {
            let url_no_query = url.split('?').next().unwrap_or("");
            safe_basename(url_no_query).to_string()
        };
        if name.is_empty() {
            return json!({"ok": false, "error": "asset has no usable filename"});
        }

        let Some(asset_sha256) = asset_sha256 else {
            self.reset_progress();
            return json!({
                "ok": false,
                "error": "could not verify the update (no SHA-256 checksum published) — refusing to install an unverified download",
            });
        };

        let mut mac_app: Option<PathBuf> = None;
        let mut mac_blocker: Option<String> = None;
        let mut ddir: Option<PathBuf> = None;
        let mut mac_clear_failed = false;

        if kind == PlatformKind::MacOs {
            if self.macos_swap_pending() {
                return json!({"ok": false, "error": BUSY_ERROR});
            }
            mac_app = self.env.macos_running_bundle();
            mac_blocker = macos::macos_install_blocker(mac_app.as_deref(), self.env.as_ref());
            if mac_blocker.is_none() {
                match macos::ensure_macos_cache_dir(&self.env.home_dir()) {
                    Ok(cache) => ddir = Some(cache),
                    Err(e) => {
                        mac_blocker = Some(format!("the update cache could not be created ({e})"));
                    }
                }
            }
            if mac_blocker.is_none() {
                if let Some(ref cache_dir) = ddir {
                    if let Some(failed) = macos::read_failed_version(cache_dir) {
                        if is_newer(&latest, &failed) {
                            mac_clear_failed = true;
                        } else if parse_version(&failed) == parse_version(&latest) && !manual {
                            let why = format!(
                                "The last automatic install of {latest} did not complete (details in ~/Library/Caches/AetherHE/updates/update.log)"
                            );
                            self.reset_progress();
                            let rel_url = chk.get("url").and_then(Value::as_str).unwrap_or("");
                            return json!({
                                "ok": true,
                                "action": "skipped",
                                "manual": true,
                                "reason": why,
                                "url": rel_url,
                                "message": format!(
                                    "{why}. It will not be retried automatically: use Check for updates in Settings to try again, or download it from the release page."
                                ),
                            });
                        }
                    }
                }
            }
        }

        let download_dir = match ddir {
            Some(d) => d,
            None => match self.download_dir(kind) {
                Ok(d) => d,
                Err(e) => {
                    self.reset_progress();
                    return json!({"ok": false, "error": format!("download failed: {e}")});
                }
            },
        };

        let dest = download_dir.join(&name);
        if let Err(err) = self.download_verified(url, &dest, asset_size, &asset_sha256) {
            self.reset_progress();
            if kind == PlatformKind::Windows {
                let _ = fs::remove_dir(&download_dir);
            }
            return match err {
                DownloadError::Integrity(msg) => json!({
                    "ok": false,
                    "error": format!("integrity check failed — update refused ({msg})"),
                }),
                DownloadError::Transport(msg) => json!({
                    "ok": false,
                    "error": format!("download failed: {msg}"),
                }),
            };
        }

        self.set_progress_phase("installing");

        match kind {
            PlatformKind::Windows => {
                let guard = match private_dir::open_verified(&dest, &asset_sha256) {
                    Ok(guard) => guard,
                    Err(msg) => {
                        let _ = fs::remove_file(&dest);
                        let _ = fs::remove_dir(&download_dir);
                        self.reset_progress();
                        return json!({
                            "ok": false,
                            "error": format!("integrity check failed — update refused ({msg})"),
                        });
                    }
                };
                let argv = vec![
                    dest.display().to_string(),
                    "/SILENT".to_string(),
                    "/NOCANCEL".to_string(),
                ];
                match self.runner.spawn(&argv, None, false) {
                    Ok(child) => {
                        {
                            let mut p = lock(&self.pending);
                            p.installer_proc = Some(child);
                            p.installer_guard = Some(guard);
                        }
                        self.signal_exit();
                        json!({"ok": true, "action": "installer_launched", "quit": true})
                    }
                    Err(e) => json!({"ok": false, "error": e}),
                }
            }
            PlatformKind::Flatpak => {
                let argv = vec![
                    "flatpak-spawn".to_string(),
                    "--host".to_string(),
                    format!("--directory={}", download_dir.display()),
                    "flatpak".to_string(),
                    "install".to_string(),
                    "--user".to_string(),
                    "--reinstall".to_string(),
                    "--noninteractive".to_string(),
                    "-y".to_string(),
                    dest.display().to_string(),
                ];
                match self.runner.run(&argv, Duration::from_secs(300)) {
                    Ok(cp) => {
                        if cp.status != 0 {
                            let err = if !cp.stderr.trim().is_empty() {
                                cp.stderr.trim()
                            } else if !cp.stdout.trim().is_empty() {
                                cp.stdout.trim()
                            } else {
                                "install failed"
                            };
                            return json!({"ok": false, "error": err});
                        }
                        let _ = fs::remove_file(&dest);
                        json!({"ok": true, "action": "installed", "restart": true})
                    }
                    Err(e) => json!({"ok": false, "error": e}),
                }
            }
            PlatformKind::MacOs => {
                if let Some(blocker) = mac_blocker {
                    self.macos_reveal(&dest);
                    self.reset_progress();
                    let hint = "Move AetherHE.app into /Applications and open it from there to update automatically.";
                    let dest_str = dest.display().to_string();
                    return json!({
                        "ok": true,
                        "action": "downloaded",
                        "path": dest_str,
                        "manual": true,
                        "reason": blocker,
                        "message": format!("{blocker}. {hint} This update was downloaded to {dest_str}."),
                    });
                }
                if mac_clear_failed {
                    macos::clear_failed_version(&download_dir);
                }
                let Some(ref app_bundle) = mac_app else {
                    self.reset_progress();
                    return json!({"ok": false, "error": "running bundle missing"});
                };
                let res = self.macos_install(&dest, app_bundle, &latest, &download_dir);
                if res.get("ok") == Some(&Value::Bool(true))
                    && res.get("quit") == Some(&Value::Bool(true))
                {
                    self.signal_exit();
                }
                res
            }
            PlatformKind::Linux => {
                json!({
                    "ok": true,
                    "action": "downloaded",
                    "path": dest.display().to_string(),
                })
            }
        }
    }

    fn download_dir(&self, kind: PlatformKind) -> Result<PathBuf, String> {
        match kind {
            PlatformKind::Flatpak => {
                let d = self
                    .env
                    .xdg_data_home()
                    .unwrap_or_else(|| self.env.home_dir().join(".local").join("share"));
                fs::create_dir_all(&d).map_err(|e| e.to_string())?;
                Ok(d)
            }
            PlatformKind::MacOs => {
                let downloads = self.env.home_dir().join("Downloads");
                if downloads.is_dir() {
                    return Ok(downloads);
                }
                let tmp = self.env.temp_dir();
                fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
                Ok(tmp)
            }
            PlatformKind::Windows => {
                private_dir::create(&self.env.local_data_dir()).map_err(|e| e.to_string())
            }
            PlatformKind::Linux => {
                let tmp = self.env.temp_dir();
                fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
                Ok(tmp)
            }
        }
    }

    fn download_verified(
        &self,
        url: &str,
        dest: &Path,
        expect_size: Option<u64>,
        expect_sha256: &str,
    ) -> Result<(), DownloadError> {
        let part = part_path(dest);
        let headers = [("User-Agent", USER_AGENT), ("Accept", GITHUB_ACCEPT)];

        let result = (|| -> Result<(), DownloadError> {
            let mut resp = self
                .http
                .get(url, &headers, DOWNLOAD_TIMEOUT)
                .map_err(DownloadError::Transport)?;
            if !(200..300).contains(&resp.status) {
                return Err(DownloadError::Transport(format!("HTTP {}", resp.status)));
            }

            let content_len = resp
                .header("Content-Length")
                .and_then(|v| v.trim().parse::<u64>().ok())
                .unwrap_or(0);
            let total = expect_size.filter(|&s| s > 0).unwrap_or(content_len);

            let mut file = File::create(&part)
                .map_err(|e| DownloadError::Transport(e.to_string()))?;
            self.set_progress("downloading", 0, total);

            let mut hasher = Sha256::new();
            let mut got = 0u64;
            let mut buf = vec![0u8; CHUNK_SIZE];
            loop {
                let n = resp
                    .body
                    .read(&mut buf)
                    .map_err(|e| DownloadError::Transport(e.to_string()))?;
                if n == 0 {
                    break;
                }
                file.write_all(&buf[..n])
                    .map_err(|e| DownloadError::Transport(e.to_string()))?;
                hasher.update(&buf[..n]);
                got += n as u64;
                self.set_progress("downloading", got, total);
                if let Some(ref cb) = self.on_progress {
                    cb(got, total);
                }
            }
            file.flush()
                .map_err(|e| DownloadError::Transport(e.to_string()))?;
            drop(file);

            if let Some(expected) = expect_size {
                if got != expected {
                    return Err(DownloadError::Integrity(format!(
                        "size mismatch: got {got} bytes, expected {expected}"
                    )));
                }
            }

            let actual = hex_lower(&hasher.finalize());
            if !actual.eq_ignore_ascii_case(expect_sha256) {
                return Err(DownloadError::Integrity(format!(
                    "sha256 mismatch: got {actual}, expected {expect_sha256}"
                )));
            }

            self.set_progress_verified(got);
            fs::rename(&part, dest).map_err(|e| DownloadError::Transport(e.to_string()))?;
            Ok(())
        })();

        if result.is_err() {
            let _ = fs::remove_file(&part);
            self.reset_progress();
        }
        result
    }

    fn macos_reveal(&self, path: &Path) {
        if self.macos_opener.is_empty() {
            return;
        }
        let argv = vec![
            self.macos_opener.clone(),
            "-R".to_string(),
            path.display().to_string(),
        ];
        let _ = self.runner.spawn(&argv, None, true);
    }

    fn macos_install(
        &self,
        zip_path: &Path,
        app: &Path,
        expect_version: &str,
        cache_dir: &Path,
    ) -> Value {
        {
            let mut p = lock(&self.pending);
            p.macos_swap_started = true;
        }

        let outcome = (|| -> Result<(PathBuf, Box<dyn RunningChild>), Result<UpdateRejected, String>> {
            let (stage, staged) = macos::macos_stage(zip_path, app, self.runner.as_ref())?;
            if let Err(rej) = macos::macos_verify_staged(
                &staged,
                expect_version,
                self.runner.as_ref(),
                self.env.as_ref(),
            ) {
                let _ = fs::remove_dir_all(&stage);
                return Err(Ok(rej));
            }
            match macos::macos_launch_swap(
                app,
                &staged,
                &stage,
                expect_version,
                cache_dir,
                &self.macos_opener,
                self.env.own_pid(),
                self.runner.as_ref(),
            ) {
                Ok(child) => Ok((stage, child)),
                Err(e) => {
                    let _ = fs::remove_dir_all(&stage);
                    Err(Err(e))
                }
            }
        })();

        let _ = fs::remove_file(zip_path);

        match outcome {
            Ok((_stage, child)) => {
                let mut p = lock(&self.pending);
                p.macos_last_helper = Some(child);
                p.macos_swap_started = true;
                json!({"ok": true, "action": "installer_launched", "quit": true})
            }
            Err(Ok(rej)) => {
                lock(&self.pending).macos_swap_started = false;
                self.reset_progress();
                json!({"ok": false, "error": format!("update refused: {rej}")})
            }
            Err(Err(err)) => {
                lock(&self.pending).macos_swap_started = false;
                self.reset_progress();
                json!({"ok": false, "error": format!("could not install the update: {err}")})
            }
        }
    }

    fn installer_pending(&self) -> bool {
        let mut p = lock(&self.pending);
        let Some(ref mut child) = p.installer_proc else {
            return false;
        };
        let gone = matches!(child.try_wait(), Ok(Some(_)));
        if gone {
            p.installer_proc = None;
            p.installer_guard = None;
            return false;
        }
        true
    }

    fn macos_swap_pending(&self) -> bool {
        let mut p = lock(&self.pending);
        if !p.macos_swap_started {
            return false;
        }
        if let Some(ref mut helper) = p.macos_last_helper {
            if matches!(helper.try_wait(), Ok(Some(_))) {
                p.macos_swap_started = false;
                p.macos_last_helper = None;
                return false;
            }
        }
        true
    }

    fn signal_exit(&self) {
        if let Some(ref cb) = self.on_exit {
            cb();
        }
    }

    fn reset_progress(&self) {
        let mut p = lock(&self.progress);
        p.phase = "idle".to_string();
        p.done = 0;
        p.total = 0;
        p.pct = 0;
    }

    fn set_progress(&self, phase: &str, done: u64, total: u64) {
        let mut p = lock(&self.progress);
        p.phase = phase.to_string();
        p.done = done;
        p.total = total;
        p.pct = if total > 0 {
            ((done as u128 * 100) / (total as u128)) as u64
        } else {
            0
        };
    }

    fn set_progress_verified(&self, done: u64) {
        let mut p = lock(&self.progress);
        p.phase = "verified".to_string();
        p.done = done;
        if p.total > 0 {
            p.pct = ((done as u128 * 100) / (p.total as u128)) as u64;
        }
    }

    fn set_progress_phase(&self, phase: &str) {
        let mut p = lock(&self.progress);
        p.phase = phase.to_string();
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn part_path(dest: &Path) -> PathBuf {
    let mut os: OsString = dest.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

fn part_path_with_pid(dest: &Path) -> PathBuf {
    let mut os: OsString = dest.as_os_str().to_os_string();
    os.push(format!(".{}.part", std::process::id()));
    PathBuf::from(os)
}

fn safe_basename(s: &str) -> &str {
    let base = s.rsplit(['/', '\\']).next().unwrap_or("");
    if base.is_empty() || base == "." || base == ".." {
        ""
    } else {
        base
    }
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

fn js_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}
