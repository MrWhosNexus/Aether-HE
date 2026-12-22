//! Injectable HTTP, subprocess, and OS environment adapters for offline testing.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::PlatformKind;

/// Streaming HTTP response returned by [`HttpClient::get`].
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Box<dyn Read + Send>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// HTTPS GET abstraction so tests can serve release JSON and asset bytes offline.
pub trait HttpClient: Send + Sync {
    fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<HttpResponse, String>;
}

impl<F> HttpClient for F
where
    F: Fn(&str, &[(&str, &str)], Duration) -> Result<HttpResponse, String> + Send + Sync,
{
    fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<HttpResponse, String> {
        (self)(url, headers, timeout)
    }
}

/// Production HTTPS client backed by `ureq` 3 + `rustls`.
#[derive(Default)]
pub struct UreqClient;

impl HttpClient for UreqClient {
    fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<HttpResponse, String> {
        if !url.starts_with("https://") {
            return Err("only https URLs are fetched".into());
        }
        // `timeout` is a per-operation budget (urllib's `timeout=`): connecting and the
        // first response bytes must arrive within it. The global cap is only a backstop
        // so a slow 20 MB download is not cut off at `timeout` in total.
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(timeout))
            .timeout_recv_response(Some(timeout))
            .timeout_global(Some(timeout * 20))
            .https_only(true)
            .http_status_as_error(false)
            .build()
            .into();
        let mut req = agent.get(url);
        for &(k, v) in headers {
            req = req.header(k, v);
        }
        let resp = req.call().map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let collected_headers: Vec<(String, String)> = resp
            .headers()
            .iter()
            .map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or("").to_string()))
            .collect();
        let reader = resp.into_body().into_reader();
        Ok(HttpResponse {
            status,
            headers: collected_headers,
            // ureq has no per-read timeout; this gives each read `timeout` like urllib's.
            body: Box::new(StallReader::new(reader, timeout)),
        })
    }
}

/// Captured output of a completed subprocess.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandOutput {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Handle to a spawned child process (Windows installer or macOS swap helper).
pub trait RunningChild: Send + Sync {
    /// Returns `Ok(None)` while running, or `Ok(Some(code))` once exited.
    fn try_wait(&mut self) -> Result<Option<i32>, String>;
}

struct SystemChild(Child);

impl RunningChild for SystemChild {
    fn try_wait(&mut self) -> Result<Option<i32>, String> {
        match self.0.try_wait() {
            Ok(Some(st)) => Ok(Some(st.code().unwrap_or(-1))),
            Ok(None) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Subprocess execution abstraction so no test runs installers, `flatpak`, or `swap.sh`.
pub trait ProcessRunner: Send + Sync {
    /// Execute `argv` to completion with a wall-clock timeout and capture output.
    fn run(&self, argv: &[String], timeout: Duration) -> Result<CommandOutput, String>;

    /// Spawn a child process without waiting. When `new_session` is true, detaches
    /// stdio and starts a new process session on Unix.
    fn spawn(
        &self,
        argv: &[String],
        cwd: Option<&Path>,
        new_session: bool,
    ) -> Result<Box<dyn RunningChild>, String>;
}

/// Production subprocess runner using [`std::process::Command`].
#[derive(Default)]
pub struct SystemProcessRunner;

impl ProcessRunner for SystemProcessRunner {
    fn run(&self, argv: &[String], timeout: Duration) -> Result<CommandOutput, String> {
        let (prog, args) = argv
            .split_first()
            .ok_or_else(|| "empty command".to_string())?;
        let mut child = Command::new(prog)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;

        let mut out_pipe = child.stdout.take();
        let mut err_pipe = child.stderr.take();
        let out_handle = thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(ref mut r) = out_pipe {
                let _ = r.read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        });
        let err_handle = thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(ref mut r) = err_pipe {
                let _ = r.read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        });

        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st.code().unwrap_or(-1),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = out_handle.join();
                        let _ = err_handle.join();
                        return Err(format!("Command {:?} timed out after {} seconds", argv, timeout.as_secs()));
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_handle.join();
                    let _ = err_handle.join();
                    return Err(e.to_string());
                }
            }
        };

        let stdout = out_handle.join().unwrap_or_default();
        let stderr = err_handle.join().unwrap_or_default();
        Ok(CommandOutput {
            status,
            stdout,
            stderr,
        })
    }

    fn spawn(
        &self,
        argv: &[String],
        cwd: Option<&Path>,
        new_session: bool,
    ) -> Result<Box<dyn RunningChild>, String> {
        let (prog, args) = argv
            .split_first()
            .ok_or_else(|| "empty command".to_string())?;
        let mut cmd = Command::new(prog);
        cmd.args(args);
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        if new_session {
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                extern "C" {
                    fn setsid() -> i32;
                }
                // SAFETY: setsid() is async-signal-safe and takes no pointers or state.
                unsafe {
                    cmd.pre_exec(|| {
                        let _ = setsid();
                        Ok(())
                    });
                }
            }
        }
        let child = cmd.spawn().map_err(|e| e.to_string())?;
        Ok(Box::new(SystemChild(child)))
    }
}

/// Host environment probe abstraction so platform paths, permissions, and bundle
/// topology can be simulated cleanly in cross-platform unit tests.
pub trait EnvProbe: Send + Sync {
    fn platform_kind(&self) -> PlatformKind;
    fn macos_arch(&self) -> String;
    fn home_dir(&self) -> PathBuf;
    fn temp_dir(&self) -> PathBuf;
    /// Per-user data folder (`%LOCALAPPDATA%`) that Windows downloads are placed under.
    fn local_data_dir(&self) -> PathBuf {
        self.temp_dir()
    }
    fn xdg_data_home(&self) -> Option<PathBuf>;
    fn selftest_active(&self) -> bool;
    fn own_pid(&self) -> u32;
    fn macos_running_bundle(&self) -> Option<PathBuf>;
    fn volume_read_only(&self, path: &Path) -> bool;
    fn can_write(&self, path: &Path) -> bool;
    fn can_write_and_traverse(&self, path: &Path) -> bool;
    fn is_executable(&self, path: &Path) -> bool;
}

/// Production host environment probe.
#[derive(Default)]
pub struct SystemEnv;

pub fn default_macos_arch() -> String {
    match std::env::consts::ARCH {
        "aarch64" => "arm64".to_string(),
        other => other.to_lowercase(),
    }
}

pub fn system_in_flatpak() -> bool {
    std::env::var_os("FLATPAK_ID").is_some_and(|v| !v.is_empty())
        || Path::new("/.flatpak-info").exists()
}

pub fn system_home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

impl EnvProbe for SystemEnv {
    fn platform_kind(&self) -> PlatformKind {
        PlatformKind::detect()
    }

    fn macos_arch(&self) -> String {
        default_macos_arch()
    }

    fn home_dir(&self) -> PathBuf {
        system_home_dir()
    }

    fn temp_dir(&self) -> PathBuf {
        std::env::temp_dir()
    }

    fn local_data_dir(&self) -> PathBuf {
        std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| system_home_dir().join("AppData").join("Local"))
    }

    fn xdg_data_home(&self) -> Option<PathBuf> {
        std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }

    fn selftest_active(&self) -> bool {
        std::env::var_os("AETHER_SELFTEST").is_some_and(|v| !v.is_empty())
    }

    fn own_pid(&self) -> u32 {
        std::process::id()
    }

    fn macos_running_bundle(&self) -> Option<PathBuf> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let exe = std::env::current_exe().ok()?;
        crate::macos::resolve_macos_bundle(&exe, true)
    }

    fn volume_read_only(&self, path: &Path) -> bool {
        #[cfg(target_os = "macos")]
        {
            read_only_from_flags(macos_statvfs_flags(path))
        }
        #[cfg(not(target_os = "macos"))]
        {
            fs::metadata(path)
                .map(|m| m.permissions().readonly())
                .unwrap_or(true)
        }
    }

    fn can_write(&self, path: &Path) -> bool {
        unix_access(path, true, false)
    }

    fn can_write_and_traverse(&self, path: &Path) -> bool {
        unix_access(path, true, true)
    }

    fn is_executable(&self, path: &Path) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(path)
                .map(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
                .unwrap_or(false)
        }
        #[cfg(not(unix))]
        {
            fs::metadata(path).map(|m| m.is_file()).unwrap_or(false)
        }
    }
}

/// `ST_RDONLY` from `<sys/statvfs.h>` (the same bit Python's `os.ST_RDONLY` tests).
pub const ST_RDONLY: u64 = 1;

/// `updater._volume_read_only`: a volume is read-only when `statvfs` says `ST_RDONLY`, and
/// when it cannot be asked at all (`None`) it counts as read-only (fail closed: refusing an
/// in-place install only costs a manual one).
pub fn read_only_from_flags(f_flag: Option<u64>) -> bool {
    match f_flag {
        Some(flags) => flags & ST_RDONLY != 0,
        None => true,
    }
}

/// macOS `struct statvfs` (`<sys/statvfs.h>`). macOS is always LP64, so `unsigned long` is
/// `u64`; `fsblkcnt_t` / `fsfilcnt_t` are 32-bit there.
#[repr(C)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct StatVfs {
    f_bsize: u64,
    f_frsize: u64,
    f_blocks: u32,
    f_bfree: u32,
    f_bavail: u32,
    f_files: u32,
    f_ffree: u32,
    f_favail: u32,
    f_fsid: u64,
    f_flag: u64,
    f_namemax: u64,
}

/// `statvfs(path).f_flag`, or `None` when the call fails (or the path has a NUL).
#[cfg(target_os = "macos")]
fn macos_statvfs_flags(path: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    extern "C" {
        fn statvfs(path: *const std::ffi::c_char, buf: *mut StatVfs) -> std::ffi::c_int;
    }
    let cpath = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st = std::mem::MaybeUninit::<StatVfs>::zeroed();
    // SAFETY: `cpath` is NUL-terminated; `st` is a zeroed, correctly sized `struct statvfs`
    // that the call fills in; `f_flag` is only read when the call returned 0.
    unsafe {
        if statvfs(cpath.as_ptr(), st.as_mut_ptr()) != 0 {
            return None;
        }
        Some(st.assume_init().f_flag as u64)
    }
}

fn unix_access(path: &Path, write: bool, exec: bool) -> bool {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        const X_OK: i32 = 1;
        const W_OK: i32 = 2;
        extern "C" {
            fn access(path: *const std::ffi::c_char, amode: i32) -> i32;
        }
        let Ok(cpath) = CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        let mut mode = 0;
        if write {
            mode |= W_OK;
        }
        if exec {
            mode |= X_OK;
        }
        // SAFETY: cpath is a valid NUL-terminated byte string.
        unsafe { access(cpath.as_ptr(), mode) == 0 }
    }
    #[cfg(not(unix))]
    {
        let _ = exec;
        match fs::metadata(path) {
            Ok(m) => !write || !m.permissions().readonly(),
            Err(_) => false,
        }
    }
}

/// Network stand-in used when no [`HttpClient`] is injected: every request fails, so
/// nothing can reach the network by accident (tests build `Updater`s without one).
pub struct NoHttp;

impl HttpClient for NoHttp {
    fn get(&self, _: &str, _: &[(&str, &str)], _: Duration) -> Result<HttpResponse, String> {
        Err("no HTTP client configured".into())
    }
}

/// Process stand-in used when no [`ProcessRunner`] is injected: nothing is ever run.
pub struct NoProcesses;

impl ProcessRunner for NoProcesses {
    fn run(&self, _: &[String], _: Duration) -> Result<CommandOutput, String> {
        Err("no process runner configured".into())
    }
    fn spawn(&self, _: &[String], _: Option<&Path>, _: bool) -> Result<Box<dyn RunningChild>, String> {
        Err("no process runner configured".into())
    }
}

/// Wraps a blocking reader so that no single read waits longer than `stall`
/// (Python's `urlopen(timeout=...)` is a per-read socket timeout; ureq only has a total
/// body timeout). The inner reader runs on a helper thread that sends chunks through a
/// one-slot channel; a read that does not arrive in time fails with `TimedOut`. A thread
/// stuck in a dead socket is abandoned (ureq's global backstop ends it eventually).
pub struct StallReader {
    rx: std::sync::mpsc::Receiver<io::Result<Vec<u8>>>,
    stall: Duration,
    cur: Vec<u8>,
    pos: usize,
    done: bool,
}

impl StallReader {
    pub fn new<R: Read + Send + 'static>(mut inner: R, stall: Duration) -> Self {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        thread::spawn(move || {
            let mut buf = vec![0u8; 65536];
            loop {
                let msg = match inner.read(&mut buf) {
                    Ok(0) => Ok(Vec::new()),
                    Ok(n) => Ok(buf[..n].to_vec()),
                    Err(e) => Err(e),
                };
                let end = !matches!(&msg, Ok(v) if !v.is_empty());
                if tx.send(msg).is_err() || end {
                    return;
                }
            }
        });
        Self { rx, stall, cur: Vec::new(), pos: 0, done: false }
    }
}

impl Read for StallReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        while self.pos >= self.cur.len() {
            if self.done {
                return Ok(0);
            }
            match self.rx.recv_timeout(self.stall) {
                Ok(Ok(chunk)) if chunk.is_empty() => {
                    self.done = true;
                    return Ok(0);
                }
                Ok(Ok(chunk)) => {
                    self.cur = chunk;
                    self.pos = 0;
                }
                Ok(Err(e)) => {
                    self.done = true;
                    return Err(e);
                }
                Err(_) => {
                    self.done = true;
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("the download stalled (no data for {} s)", self.stall.as_secs().max(1)),
                    ));
                }
            }
        }
        let n = out.len().min(self.cur.len() - self.pos);
        out[..n].copy_from_slice(&self.cur[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_follows_st_rdonly_and_fails_closed() {
        assert!(read_only_from_flags(Some(ST_RDONLY)));
        assert!(read_only_from_flags(Some(ST_RDONLY | 0x4000)));
        assert!(!read_only_from_flags(Some(0)));
        assert!(!read_only_from_flags(Some(0x4000)));
        assert!(read_only_from_flags(None));
    }

    #[test]
    fn statvfs_layout_matches_the_macos_header() {
        // 2 x c_ulong, 6 x u32, then fsid / flag / namemax as c_ulong: 64 bytes, f_flag at 48.
        assert_eq!(std::mem::size_of::<StatVfs>(), 64);
        let s = StatVfs { f_bsize: 0, f_frsize: 0, f_blocks: 0, f_bfree: 0, f_bavail: 0, f_files: 0,
                          f_ffree: 0, f_favail: 0, f_fsid: 0, f_flag: 0, f_namemax: 0 };
        let base = &s as *const StatVfs as usize;
        assert_eq!(&s.f_flag as *const _ as usize - base, 48);
    }

    struct Hang;
    impl Read for Hang {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            thread::sleep(Duration::from_secs(5));
            Ok(0)
        }
    }

    struct Then(Vec<u8>, bool);
    impl Read for Then {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            if !self.0.is_empty() {
                let n = out.len().min(self.0.len());
                out[..n].copy_from_slice(&self.0[..n]);
                self.0.drain(..n);
                return Ok(n);
            }
            if self.1 {
                thread::sleep(Duration::from_secs(5)); // then stalls
            }
            Ok(0)
        }
    }

    #[test]
    fn a_stalled_read_fails_within_the_bound() {
        let mut r = StallReader::new(Hang, Duration::from_millis(150));
        let t = Instant::now();
        let e = r.read(&mut [0u8; 8]).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn data_passes_through_then_a_later_stall_fails() {
        let mut r = StallReader::new(Then(b"hello world".to_vec(), true), Duration::from_millis(200));
        let mut got = [0u8; 5];
        r.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"hello");
        let mut rest = [0u8; 6];
        r.read_exact(&mut rest).unwrap();
        assert_eq!(&rest, b" world");
        assert_eq!(r.read(&mut [0u8; 4]).unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn a_clean_end_of_stream_is_eof() {
        let mut r = StallReader::new(Then(b"abc".to_vec(), false), Duration::from_secs(2));
        let mut s = Vec::new();
        r.read_to_end(&mut s).unwrap();
        assert_eq!(s, b"abc");
    }
}
