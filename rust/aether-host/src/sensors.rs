//! The OS reads behind overlays.py's sensors: CPU (GetSystemTimes), RAM
//! (GlobalMemoryStatusEx), GPU (`nvidia-smi` subprocess) and the 1 s sampler
//! thread. The compositing and the sampler's per-tick logic live in
//! `aether_effects::overlays`; this is only the I/O.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use aether_effects::overlays::{parse_gpu_output, unit, GpuInfo, OverlayLayer, Sampler, SensorSource};

pub const NVIDIA_SMI_ARGS: [&str; 2] = ["--query-gpu=utilization.gpu", "--format=csv,noheader,nounits"];
pub const GPU_TIMEOUT_S: f64 = 1.5;

// ---- pure parsers (Linux /proc, kept for parity with overlays.py) ----

/// First `cpu` line of /proc/stat -> `(idle, total)` jiffies.
pub fn parse_proc_stat(text: &str) -> Option<(u64, u64)> {
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.first() == Some(&"cpu") {
            let nums: Result<Vec<u64>, _> = parts[1..].iter().take(8).map(|x| x.parse::<u64>()).collect();
            let nums = nums.ok()?;
            if nums.len() < 4 {
                return None;
            }
            return Some((nums[3] + nums.get(4).copied().unwrap_or(0), nums.iter().sum()));
        }
    }
    None
}

/// /proc/meminfo -> used fraction 0..1.
pub fn parse_meminfo(text: &str) -> Option<f64> {
    let (mut total, mut avail) = (None, None);
    for line in text.lines() {
        if let Some((k, rest)) = line.split_once(':') {
            let v = rest.split_whitespace().next().and_then(|b| b.parse::<u64>().ok());
            match k.trim() {
                "MemTotal" => total = v,
                "MemAvailable" => avail = v,
                _ => {}
            }
        }
    }
    let (t, a) = (total?, avail?);
    if t == 0 {
        return None;
    }
    unit(1.0 - a as f64 / t as f64)
}

// ---- real reads ----

/// `(idle, total)` system CPU counters (GetSystemTimes on Windows,
/// /proc/stat on Linux), `None` elsewhere or on failure.
pub fn read_cpu_counters() -> Option<(u64, u64)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::GetSystemTimes;
        let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut idle, mut kern, mut user) = (z, z, z);
        // SAFETY: three valid out-pointers to FILETIME structs.
        if unsafe { GetSystemTimes(&mut idle, &mut kern, &mut user) } == 0 {
            return None;
        }
        let ft = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
        return Some((ft(idle), ft(kern) + ft(user))); // kernel time includes idle
    }
    #[cfg(target_os = "linux")]
    {
        return parse_proc_stat(&std::fs::read_to_string("/proc/stat").unwrap_or_default());
    }
    #[allow(unreachable_code)]
    None
}

/// Physical memory in use 0..1 (GlobalMemoryStatusEx / /proc/meminfo).
pub fn read_memory_load() -> Option<f64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // SAFETY: MEMORYSTATUSEX is plain data; dwLength is set before the call.
        let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
            return None;
        }
        return unit(m.dwMemoryLoad as f64 / 100.0);
    }
    #[cfg(target_os = "linux")]
    {
        return parse_meminfo(&std::fs::read_to_string("/proc/meminfo").unwrap_or_default());
    }
    #[allow(unreachable_code)]
    None
}

// ---- GPU ----

/// Runs `nvidia-smi` (the path) and returns its csv, or "" when it failed.
pub type GpuRunner = Box<dyn FnMut(&str) -> Result<String, String> + Send>;

/// `shutil.which`: first match of `name` on PATH (with `.exe` on Windows).
pub fn which(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    let names: Vec<String> = if cfg!(windows) { vec![format!("{name}.exe"), name.to_string()] } else { vec![name.to_string()] };
    for dir in std::env::split_paths(&path) {
        for n in &names {
            let p = dir.join(n);
            if p.is_file() {
                return Some(p.to_string_lossy().into_owned());
            }
        }
    }
    None
}

/// Where `nvidia-smi` is taken from: the driver's own places first (System32, then
/// the old NVSMI folder), and `PATH` only when neither has it, so a same-named file
/// earlier on `PATH` does not replace the real one.
pub fn find_nvidia_smi() -> Option<String> {
    pick_nvidia_smi(|k| std::env::var_os(k), |p| p.is_file(), || which("nvidia-smi"))
}

fn pick_nvidia_smi(
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
    is_file: impl Fn(&Path) -> bool,
    on_path: impl FnOnce() -> Option<String>,
) -> Option<String> {
    let installed: [(&str, &[&str]); 3] = [
        ("SystemRoot", &["System32"]),
        ("ProgramW6432", &["NVIDIA Corporation", "NVSMI"]),
        ("ProgramFiles", &["NVIDIA Corporation", "NVSMI"]),
    ];
    let found = installed.iter().filter(|_| cfg!(windows)).find_map(|(var, sub)| {
        let root = PathBuf::from(env(var)?);
        // An empty or relative variable would search the current folder.
        if !root.is_absolute() {
            return None;
        }
        let exe = sub.iter().fold(root, |p, c| p.join(c)).join("nvidia-smi.exe");
        is_file(&exe).then(|| exe.to_string_lossy().into_owned())
    });
    found.or_else(on_path)
}

/// The real runner: spawn, 1.5 s timeout, no console window, stdout on exit 0.
pub fn run_nvidia_smi(exe: &str) -> Result<String, String> {
    let mut cmd = Command::new(exe);
    cmd.args(NVIDIA_SMI_ARGS).stdout(Stdio::piped()).stderr(Stdio::null()).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs_f64(GPU_TIMEOUT_S);
    loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(st) => {
                let mut out = String::new();
                if let Some(mut s) = child.stdout.take() {
                    let _ = s.read_to_string(&mut out);
                }
                return Ok(if st.success() { out } else { String::new() });
            }
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("nvidia-smi timed out".into());
            }
            None => thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// nvidia-smi, located ONCE; the runner is injectable (tests never start a
/// process). Three failed reads in a row switch it off for the session.
pub struct GpuProbe {
    exe: Option<String>,
    runner: GpuRunner,
    fails: u32,
}

impl GpuProbe {
    pub const MAX_FAILS: u32 = 3;

    /// The real probe ([`find_nvidia_smi`] + subprocess runner).
    pub fn detect() -> Self {
        Self::new(find_nvidia_smi(), Box::new(|exe| run_nvidia_smi(exe)))
    }

    pub fn new(exe: Option<String>, runner: GpuRunner) -> Self {
        GpuProbe { exe, runner, fails: 0 }
    }

    pub fn available(&self) -> bool {
        self.exe.is_some() && self.fails < Self::MAX_FAILS
    }

    pub fn reason(&self) -> Option<String> {
        if self.exe.is_none() {
            Some("nvidia-smi not found (NVIDIA GPU only)".into())
        } else if self.fails >= Self::MAX_FAILS {
            Some("nvidia-smi is not answering".into())
        } else {
            None
        }
    }

    /// For `OverlayManager::new` / `set_gpu`.
    pub fn info(&self) -> GpuInfo {
        GpuInfo { available: self.available(), reason: self.reason() }
    }

    /// Busiest GPU 0..1, `None` on any failure.
    pub fn read(&mut self) -> Option<f64> {
        if !self.available() {
            return None;
        }
        let exe = self.exe.clone().unwrap();
        let v = (self.runner)(&exe).ok().and_then(|t| parse_gpu_output(&t));
        self.fails = if v.is_some() { 0 } else { self.fails + 1 };
        v
    }
}

// ---- the SensorSource ----

type CpuFn = Box<dyn FnMut() -> Option<(u64, u64)> + Send>;
type MemFn = Box<dyn FnMut() -> Option<f64> + Send>;

/// CPU + RAM from the OS and GPU from an optional [`GpuProbe`].
pub struct SystemSensors {
    cpu: CpuFn,
    mem: MemFn,
    gpu: Option<GpuProbe>,
}

impl SystemSensors {
    /// Real OS reads.
    pub fn new(gpu: Option<GpuProbe>) -> Self {
        Self::with_fns(Box::new(read_cpu_counters), Box::new(read_memory_load), gpu)
    }

    pub fn with_fns(cpu: CpuFn, mem: MemFn, gpu: Option<GpuProbe>) -> Self {
        SystemSensors { cpu, mem, gpu }
    }

    /// `(cpu_ok, ram_ok)`: did one read succeed (for `OverlayManager::new`).
    pub fn probe_ok(&mut self) -> (bool, bool) {
        ((self.cpu)().is_some(), (self.mem)().is_some())
    }

    pub fn gpu_info(&self) -> GpuInfo {
        self.gpu.as_ref().map(|g| g.info()).unwrap_or(GpuInfo { available: false, reason: Some("nvidia-smi not found (NVIDIA GPU only)".into()) })
    }
}

impl SensorSource for SystemSensors {
    fn cpu_counters(&mut self) -> Option<(u64, u64)> {
        (self.cpu)()
    }
    fn memory_load(&mut self) -> Option<f64> {
        (self.mem)()
    }
    fn gpu_load(&mut self) -> Option<f64> {
        self.gpu.as_mut().and_then(|g| g.read())
    }
}

// ---- the sampler thread ----

type Gate = Box<dyn Fn() -> bool + Send + Sync>;

struct SamplerShared {
    layer: Arc<OverlayLayer>,
    src: Mutex<Box<dyn SensorSource + Send>>,
    sampler: Mutex<Sampler>,
    gate: Option<Gate>,
    interval: Duration,
}

impl SamplerShared {
    fn sample_once(&self) {
        // The gate (e.g. "the keyboard is open") skips the tick entirely, so
        // nothing is read and no process starts while there is nothing to draw on.
        if let Some(g) = &self.gate {
            if !g() {
                return;
            }
        }
        let mut src = self.src.lock().unwrap();
        self.sampler.lock().unwrap().sample_once(&self.layer, &mut **src);
    }
}

struct Stop {
    flag: AtomicBool,
    m: Mutex<()>,
    cv: Condvar,
}

/// One-second sampling of the ENABLED sensors into the layer; idempotent
/// `start`/`stop`, runs only between them.
pub struct SamplerThread {
    sh: Arc<SamplerShared>,
    run: Mutex<Option<(Arc<Stop>, JoinHandle<()>)>>,
}

impl SamplerThread {
    pub fn new(layer: Arc<OverlayLayer>, src: Box<dyn SensorSource + Send>, gate: Option<Gate>, interval: Duration) -> Self {
        SamplerThread {
            sh: Arc::new(SamplerShared { layer, src: Mutex::new(src), sampler: Mutex::new(Sampler::new()), gate, interval }),
            run: Mutex::new(None),
        }
    }

    /// One tick on the calling thread (what the loop does).
    pub fn sample_once(&self) {
        self.sh.sample_once();
    }

    pub fn running(&self) -> bool {
        let r = self.run.lock().unwrap();
        r.as_ref().map(|(s, h)| !h.is_finished() && !s.flag.load(Ordering::SeqCst)).unwrap_or(false)
    }

    pub fn start(&self) {
        let mut r = self.run.lock().unwrap();
        if let Some((s, h)) = r.as_ref() {
            if !h.is_finished() && !s.flag.load(Ordering::SeqCst) {
                return;
            }
        }
        let stop = Arc::new(Stop { flag: AtomicBool::new(false), m: Mutex::new(()), cv: Condvar::new() });
        let (sh, st) = (self.sh.clone(), stop.clone());
        let h = thread::Builder::new()
            .name("aether-sampler".into())
            .spawn(move || {
                while !st.flag.load(Ordering::SeqCst) {
                    let t0 = Instant::now();
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sh.sample_once()));
                    let wait = sh.interval.saturating_sub(t0.elapsed()).max(Duration::from_millis(10));
                    let g = st.m.lock().unwrap();
                    let _ = st.cv.wait_timeout_while(g, wait, |_| !st.flag.load(Ordering::SeqCst));
                }
            })
            .expect("spawn sampler");
        *r = Some((stop, h));
    }

    pub fn stop(&self) {
        let taken = self.run.lock().unwrap().take();
        if let Some((s, h)) = taken {
            s.flag.store(true, Ordering::SeqCst);
            s.cv.notify_all();
            let deadline = Instant::now() + Duration::from_secs(2);
            while !h.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            if h.is_finished() {
                let _ = h.join();
            }
        }
    }
}

impl Drop for SamplerThread {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn nvidia_smi_comes_from_the_driver_folders_before_path() {
        let env = |k: &str| match k {
            "SystemRoot" => Some(r"C:\Windows".into()),
            "ProgramFiles" => Some(r"C:\Program Files".into()),
            _ => None,
        };
        let planted = || Some(r"C:\tools\nvidia-smi.exe".to_string());
        let system = r"C:\Windows\System32\nvidia-smi.exe";
        let nvsmi = r"C:\Program Files\NVIDIA Corporation\NVSMI\nvidia-smi.exe";
        assert_eq!(pick_nvidia_smi(env, |_| true, planted).as_deref(), Some(system));
        assert_eq!(pick_nvidia_smi(env, |p| p == Path::new(nvsmi), planted).as_deref(), Some(nvsmi));
        assert_eq!(pick_nvidia_smi(env, |_| false, planted), planted());
        assert_eq!(pick_nvidia_smi(|_| Some("".into()), |_| true, || None), None);
    }
}
