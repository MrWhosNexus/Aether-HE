//! Discord's "detectable applications" list: validation, the trailing-path-segment
//! matcher and the on-disk cache (`<dir>/detectable.json`). Nothing is uploaded.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::util::{
    clean_name_v, id_ok, norm_exe, norm_exe_v, norm_exes, py_json_str, MAX_EXES_PER_GAME, MAX_SEGMENTS,
};

pub const DETECTABLE_URL: &str = "https://discord.com/api/v9/applications/detectable";
pub const MAX_DETECTABLE_BYTES: usize = 5 * 1024 * 1024; // cap on the bytes received
pub const MAX_DECOMPRESSED_BYTES: usize = 32 * 1024 * 1024; // cap after gunzip
pub const FETCH_TIMEOUT_S: u64 = 20;
pub const REFRESH_AFTER_S: f64 = 7.0 * 24.0 * 3600.0; // weekly
pub const RETRY_AFTER_S: f64 = 6.0 * 3600.0; // after a failed automatic fetch
pub const CACHE_VERSION: i64 = 1;
pub const MAX_GAMES: usize = 100_000;

/// Single-file-name patterns too generic to mean "a game is running". Only applied to
/// Discord's list; a program the user adds is always honoured.
pub const GENERIC_EXES: [&str; 25] = [
    "java.exe", "javaw.exe", "python.exe", "pythonw.exe", "node.exe", "electron.exe", "cmd.exe",
    "powershell.exe", "pwsh.exe", "explorer.exe", "dotnet.exe", "rundll32.exe", "svchost.exe",
    "conhost.exe", "dllhost.exe", "msedge.exe", "chrome.exe", "firefox.exe", "steam.exe",
    "steamwebhelper.exe", "launcher.exe", "game.exe", "start.exe", "setup.exe", "unins000.exe",
];

fn generic(exe: &str) -> bool {
    GENERIC_EXES.contains(&exe) || exe == "aetherhe.exe"
}

/// One game: Discord id (digits) or `custom:<suffix>`, display name, exe patterns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub id: String,
    pub name: String,
    pub exes: Vec<String>,
}

/// Discord `executables` -> normalised win32, non-launcher patterns.
fn game_exes(xs: Option<&Value>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let xs = match xs {
        Some(Value::Array(a)) => a,
        _ => return out,
    };
    for x in xs {
        let o = match x {
            Value::Object(o) => o,
            _ => continue,
        };
        if o.get("os") != Some(&Value::String("win32".into())) || o.get("is_launcher") == Some(&Value::Bool(true)) {
            continue;
        }
        if let Some(n) = norm_exe_v(o.get("name")) {
            if n.matches('/').count() < MAX_SEGMENTS && !out.contains(&n) {
                out.push(n);
            }
        }
        if out.len() >= MAX_EXES_PER_GAME {
            break;
        }
    }
    out
}

/// Validate Discord's detectable list (bytes) and reduce it to games with Windows
/// executables. Err(message) when the shape is wrong or no game survives.
pub fn parse_detectable(raw: &[u8]) -> Result<Vec<Game>, String> {
    let text = std::str::from_utf8(raw).map_err(|e| format!("invalid utf-8: {e}"))?;
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    parse_detectable_value(&v)
}

pub fn parse_detectable_value(raw: &Value) -> Result<Vec<Game>, String> {
    let list = match raw {
        Value::Array(a) => a,
        _ => return Err("detectable list must be a JSON array".into()),
    };
    if list.len() > MAX_GAMES {
        return Err("detectable list has too many entries".into());
    }
    let mut out: Vec<Game> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for e in list {
        let o = match e {
            Value::Object(o) => o,
            _ => continue,
        };
        let gid = match o.get("id") {
            Some(Value::Number(n)) if n.is_i64() || n.is_u64() => n.to_string(),
            Some(Value::String(s)) => s.clone(),
            _ => continue,
        };
        if !id_ok(&gid) || seen.contains(&gid) {
            continue;
        }
        let name = clean_name_v(o.get("name"));
        let exes = game_exes(o.get("executables"));
        let name = match name {
            Some(n) if !exes.is_empty() => n,
            _ => continue,
        };
        seen.insert(gid.clone());
        out.push(Game { id: gid, name, exes });
    }
    if out.is_empty() {
        return Err("detectable list has no Windows games".into());
    }
    Ok(out)
}

/// Why a cache file could not be used: `Invalid` is Python's ValueError (the file is
/// ignored); `Type` is a TypeError that Python lets escape the constructor.
#[derive(Debug)]
pub enum CacheError {
    Invalid(String),
    Type,
}

fn num_is_one(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Number(n)) => n.as_f64() == Some(1.0),
        Some(Value::Bool(b)) => *b, // True == 1
        _ => false,
    }
}

/// Our own cache file -> (games, fetched_epoch). Re-validates every entry.
pub fn parse_cache(obj: &Value) -> Result<(Vec<Game>, f64), CacheError> {
    let o = match obj {
        Value::Object(o) if num_is_one(o.get("version")) => o,
        _ => return Err(CacheError::Invalid("unknown cache format".into())),
    };
    let fetched = match o.get("fetched") {
        Some(Value::Number(n)) => n.as_f64().filter(|f| *f >= 0.0),
        _ => None,
    };
    let fetched = fetched.ok_or_else(|| CacheError::Invalid("cache has no valid fetch time".into()))?;
    let games = match o.get("games") {
        Some(Value::Array(a)) if a.len() <= MAX_GAMES => a,
        _ => return Err(CacheError::Invalid("cache has no game list".into())),
    };
    let mut out: Vec<Game> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for g in games {
        let go = match g {
            Value::Object(go) => go,
            _ => continue,
        };
        let gid = match go.get("id") {
            Some(Value::String(s)) => s.clone(),
            _ => continue,
        };
        let name = clean_name_v(go.get("name"));
        if !id_ok(&gid) || seen.contains(&gid) || name.is_none() {
            continue;
        }
        let exes = norm_exes(go.get("exes")).map_err(|_| CacheError::Type)?;
        if !exes.is_empty() {
            seen.insert(gid.clone());
            out.push(Game { id: gid, name: name.unwrap(), exes });
        }
    }
    Ok((out, fetched))
}

/// Trailing-path-segment matcher over thousands of patterns.
///
/// `by_suffix` maps every normalised pattern (`foo/bin/foo.exe`, `foo.exe`) to a game
/// id. A process path is looked up from its longest candidate suffix (`max_segments`,
/// the deepest pattern) down to its file name, so the most specific pattern wins.
/// `basenames` lets the scanner skip opening any process whose file name cannot match.
/// Discord duplicates: the first entry wins. `extra` (the user's mapped and added
/// games) overrides Discord patterns.
#[derive(Default)]
pub struct DetectableIndex {
    by_suffix: HashMap<String, String>,
    names: HashMap<String, String>,
    exes: HashMap<String, Vec<String>>,
    basenames: HashSet<String>,
    max_segments: usize,
}

impl DetectableIndex {
    pub fn new(games: &[Game], extra: &[Game]) -> DetectableIndex {
        let mut ix = DetectableIndex { max_segments: 1, ..Default::default() };
        for g in games {
            ix.add(g, true);
        }
        for g in extra {
            ix.add(g, false);
        }
        ix
    }

    fn add(&mut self, g: &Game, discord: bool) {
        let mut kept: Vec<&String> = Vec::new();
        for exe in &g.exes {
            if discord && !exe.contains('/') && generic(exe) {
                continue;
            }
            if discord && self.by_suffix.contains_key(exe) {
                continue;
            }
            self.by_suffix.insert(exe.clone(), g.id.clone());
            self.basenames.insert(exe.rsplit('/').next().unwrap_or(exe).to_string());
            self.max_segments = self.max_segments.max(exe.matches('/').count() + 1);
            kept.push(exe);
        }
        if !kept.is_empty() || !discord {
            if !discord || !self.names.contains_key(&g.id) {
                self.names.insert(g.id.clone(), g.name.clone());
            }
            let list = self.exes.entry(g.id.clone()).or_default();
            for exe in kept {
                if !list.contains(exe) {
                    list.push(exe.clone());
                }
            }
        }
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub fn max_segments(&self) -> usize {
        self.max_segments
    }

    pub fn basenames_sorted(&self) -> Vec<String> {
        let mut v: Vec<String> = self.basenames.iter().cloned().collect();
        v.sort();
        v
    }

    pub fn could_match(&self, basename: &str) -> bool {
        self.basenames.contains(&basename.to_lowercase())
    }

    /// Game id for a process path (or bare file name), else None.
    pub fn matches(&self, path: &str) -> Option<String> {
        let n = norm_exe(path)?;
        let segs: Vec<&str> = n.split('/').collect();
        for k in (1..=self.max_segments.min(segs.len())).rev() {
            if let Some(gid) = self.by_suffix.get(&segs[segs.len() - k..].join("/")) {
                return Some(gid.clone());
            }
        }
        None
    }

    pub fn name_of(&self, gid: &str) -> Option<String> {
        self.names.get(gid).cloned()
    }

    pub fn exes_of(&self, gid: &str) -> Vec<String> {
        self.exes.get(gid).cloned().unwrap_or_default()
    }
}

// ---------------------------------------------------------------- fetch

fn gunzip_capped(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let mut d = flate2::read::GzDecoder::new(data).take(limit as u64 + 1);
    let mut out = Vec::new();
    d.read_to_end(&mut out).map_err(|_| "detectable list download was truncated".to_string())?;
    if out.len() > limit {
        return Err("detectable list is too large once decompressed".into());
    }
    Ok(out)
}

/// Unpack a response body per its Content-Encoding (the wire cap was applied already).
pub fn decode_body(buf: Vec<u8>, content_encoding: &str) -> Result<Vec<u8>, String> {
    let enc = content_encoding.trim().to_lowercase();
    if enc == "gzip" {
        return gunzip_capped(&buf, MAX_DECOMPRESSED_BYTES);
    }
    if enc.is_empty() || enc == "identity" {
        return Ok(buf);
    }
    Err(format!("unsupported content encoding '{enc}'"))
}

/// GET `url` over verified HTTPS and return the body, refusing more than `max_bytes`
/// on the wire (checked while streaming). gzip is accepted and unpacked with its own
/// cap. Errors are plain messages.
pub fn fetch_url(url: &str, max_bytes: usize, timeout: Duration) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") {
        return Err("only https URLs are fetched".into());
    }
    let too_big = || format!("detectable list is larger than {} MB", max_bytes / 1_048_576);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .https_only(true)
        .build()
        .into();
    let mut resp = agent
        .get(url)
        .header("User-Agent", "AetherHE-Games")
        .header("Accept", "application/json")
        .header("Accept-Encoding", "gzip")
        .call()
        .map_err(|e| e.to_string())?;
    if let Some(len) = resp.headers().get("content-length").and_then(|v| v.to_str().ok()) {
        if let Ok(n) = len.trim().parse::<u64>() {
            if n > max_bytes as u64 {
                return Err(too_big());
            }
        }
    }
    let enc = resp
        .headers()
        .get("content-encoding")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let mut buf = Vec::new();
    let mut reader = resp.body_mut().as_reader();
    let mut chunk = [0u8; 65536];
    loop {
        let n = reader.read(&mut chunk).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > max_bytes {
            return Err(too_big());
        }
    }
    decode_body(buf, &enc)
}

// ---------------------------------------------------------------- store

pub type Fetcher = Arc<dyn Fn(&str, usize) -> Result<Vec<u8>, String> + Send + Sync>;
pub type Clock = Arc<dyn Fn() -> f64 + Send + Sync>;

/// The production fetcher (`fetch_url` with the 20 s timeout).
pub fn default_fetcher() -> Fetcher {
    Arc::new(|url, max| fetch_url(url, max, Duration::from_secs(FETCH_TIMEOUT_S)))
}

/// Seconds since the Unix epoch (the default store clock).
pub fn epoch_clock() -> Clock {
    Arc::new(|| SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0))
}

#[derive(Default)]
struct StoreState {
    games: Vec<Game>,
    fetched: Option<f64>,
    last_error: Option<String>,
    last_attempt: Option<f64>,
}

/// Discord's list cached at `<dir>/detectable.json` in a compact, re-validated form
/// (`{"version","fetched","source","games"}`). Works offline: a missing/corrupt cache
/// just means no Discord games. The fetcher and clock are injectable; tests never touch
/// the network. All methods take `&self`; a download never blocks readers.
pub struct DetectableStore {
    path: PathBuf,
    fetch: Fetcher,
    clock: Clock,
    st: Mutex<StoreState>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl DetectableStore {
    pub fn new(cache_dir: impl Into<PathBuf>, fetcher: Option<Fetcher>, clock: Option<Clock>) -> DetectableStore {
        DetectableStore {
            path: cache_dir.into().join("detectable.json"),
            fetch: fetcher.unwrap_or_else(default_fetcher),
            clock: clock.unwrap_or_else(epoch_clock),
            st: Mutex::new(StoreState::default()),
        }
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn games(&self) -> Vec<Game> {
        lock(&self.st).games.clone()
    }

    pub fn fetched(&self) -> Option<f64> {
        lock(&self.st).fetched
    }

    pub fn last_error(&self) -> Option<String> {
        lock(&self.st).last_error.clone()
    }

    /// Read the cache; the number of games (0 when absent/bad). Err only for the one
    /// case where Python lets a TypeError escape (an `exes` that is not iterable).
    pub fn load(&self) -> Result<usize, String> {
        let text = match fs::read(&self.path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Ok(self.unusable(&e.to_string())),
        };
        let parsed = std::str::from_utf8(&text)
            .map_err(|e| e.to_string())
            .and_then(|t| serde_json::from_str::<Value>(t).map_err(|e| e.to_string()));
        let obj = match parsed {
            Ok(o) => o,
            Err(e) => return Ok(self.unusable(&e)),
        };
        match parse_cache(&obj) {
            Ok((games, fetched)) => {
                let n = games.len();
                let mut st = lock(&self.st);
                st.games = games;
                st.fetched = Some(fetched);
                Ok(n)
            }
            Err(CacheError::Invalid(m)) => Ok(self.unusable(&m)),
            Err(CacheError::Type) => Err("'int' object is not iterable".into()),
        }
    }

    fn unusable(&self, why: &str) -> usize {
        let msg = format!("cached game list unusable: {why}");
        eprintln!("[aether-games] {msg}");
        lock(&self.st).last_error = Some(msg);
        0
    }

    pub fn is_stale(&self) -> bool {
        match lock(&self.st).fetched {
            None => true,
            Some(f) => (self.clock)() - f >= REFRESH_AFTER_S,
        }
    }

    /// Stale, and no automatic attempt in the last RETRY_AFTER_S.
    pub fn should_refresh(&self) -> bool {
        if !self.is_stale() {
            return false;
        }
        match lock(&self.st).last_attempt {
            None => true,
            Some(a) => (self.clock)() - a >= RETRY_AFTER_S,
        }
    }

    /// Download, validate, cache. `{"ok", "count"}` or `{"ok": false, "error"}`; a
    /// failure keeps whatever list was loaded before.
    pub fn refresh(&self) -> Value {
        lock(&self.st).last_attempt = Some((self.clock)());
        let fetched = (self.fetch)(DETECTABLE_URL, MAX_DETECTABLE_BYTES).and_then(|b| parse_detectable(&b));
        let games = match fetched {
            Ok(g) => g,
            Err(e) => {
                let msg = format!("game list not updated: {e}");
                eprintln!("[aether-games] {msg}");
                lock(&self.st).last_error = Some(msg.clone());
                return json!({"ok": false, "error": msg});
            }
        };
        let now = (self.clock)();
        if let Err(e) = self.write_cache(now, &games) {
            eprintln!("[aether-games] game list cache not written: {e}");
        }
        let n = games.len();
        let mut st = lock(&self.st);
        st.games = games;
        st.fetched = Some(now);
        st.last_error = None;
        json!({"ok": true, "count": n})
    }

    fn write_cache(&self, fetched: f64, games: &[Game]) -> std::io::Result<()> {
        // Python: json.dump(obj, separators=(",", ":")), insertion order, ensure_ascii.
        let mut s = String::from("{\"version\":1,\"fetched\":");
        s.push_str(&Value::from(fetched).to_string());
        s.push_str(",\"source\":");
        py_json_str(DETECTABLE_URL, &mut s);
        s.push_str(",\"games\":[");
        for (i, g) in games.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str("{\"id\":");
            py_json_str(&g.id, &mut s);
            s.push_str(",\"name\":");
            py_json_str(&g.name, &mut s);
            s.push_str(",\"exes\":[");
            for (j, e) in g.exes.iter().enumerate() {
                if j > 0 {
                    s.push(',');
                }
                py_json_str(e, &mut s);
            }
            s.push_str("]}");
        }
        s.push_str("]}");
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = PathBuf::from(format!("{}.tmp", self.path.display()));
        fs::write(&tmp, s.as_bytes())?;
        fs::rename(&tmp, &self.path)
    }

    pub fn info(&self) -> Value {
        let n = lock(&self.st).games.len();
        let (fetched, err) = {
            let st = lock(&self.st);
            (st.fetched, st.last_error.clone())
        };
        json!({"count": n, "fetched": fetched, "stale": self.is_stale(), "error": err})
    }
}
