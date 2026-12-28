//! Process enumeration behind a trait (Toolhelp32 on Windows; tests inject a fake list)
//! and the two things built on it: `scan` (which known games run, which one owns the
//! foreground window) and `running_programs` (the "add a running program" picker).
//! Everything is transient: callers must not keep a process list.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::detectable::DetectableIndex;
use crate::util::norm_exe;

/// Where processes come from. `Send + Sync` so the poll thread can own one.
pub trait ProcessSource: Send + Sync {
    /// `[(pid, file name)]` of every process; empty on failure.
    fn list_processes(&self) -> Vec<(u32, String)>;
    /// Full image path of `pid`, or None (gone / access denied).
    fn process_path(&self, pid: u32) -> Option<String>;
    /// PID owning the foreground window, or None.
    fn foreground_pid(&self) -> Option<u32>;
}

/// Process enumeration exists on Windows only (`sys.platform.startswith("win")`).
pub fn processes_supported(platform: Option<&str>) -> bool {
    match platform {
        Some(p) => p.starts_with("win"),
        None => cfg!(windows),
    }
}

/// The real source for this build: Toolhelp32 on Windows, an empty one elsewhere.
pub fn system_source() -> Box<dyn ProcessSource> {
    #[cfg(windows)]
    {
        Box::new(win::WindowsProcesses)
    }
    #[cfg(not(windows))]
    {
        Box::new(NoProcesses)
    }
}

/// A source with no processes (non-Windows builds).
pub struct NoProcesses;

impl ProcessSource for NoProcesses {
    fn list_processes(&self) -> Vec<(u32, String)> {
        Vec::new()
    }
    fn process_path(&self, _pid: u32) -> Option<String> {
        None
    }
    fn foreground_pid(&self) -> Option<u32> {
        None
    }
}

#[cfg(windows)]
pub mod win {
    use super::ProcessSource;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    /// Toolhelp32 + QueryFullProcessImageNameW + GetForegroundWindow.
    pub struct WindowsProcesses;

    fn utf16_to_string(buf: &[u16]) -> String {
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..n])
    }

    impl ProcessSource for WindowsProcesses {
        fn list_processes(&self) -> Vec<(u32, String)> {
            let mut out = Vec::new();
            // SAFETY: documented Toolhelp32 enumeration; `entry` is a valid out-struct
            // with dwSize set, and the snapshot handle is closed on every path.
            unsafe {
                let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
                if snap.is_null() || snap == INVALID_HANDLE_VALUE {
                    return out;
                }
                let mut entry: PROCESSENTRY32W = std::mem::zeroed();
                entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
                let mut ok = Process32FirstW(snap, &mut entry);
                while ok != 0 {
                    out.push((entry.th32ProcessID, utf16_to_string(&entry.szExeFile)));
                    ok = Process32NextW(snap, &mut entry);
                }
                CloseHandle(snap);
            }
            out
        }

        fn process_path(&self, pid: u32) -> Option<String> {
            // SAFETY: OpenProcess/QueryFullProcessImageNameW with a local buffer whose
            // length is passed in `size`; the handle is closed before returning.
            unsafe {
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if h.is_null() {
                    return None;
                }
                let mut buf = [0u16; 1024];
                let mut size: u32 = 1024;
                let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut size);
                CloseHandle(h);
                if ok != 0 {
                    Some(String::from_utf16_lossy(&buf[..size as usize]))
                } else {
                    None
                }
            }
        }

        fn foreground_pid(&self) -> Option<u32> {
            // SAFETY: both calls only read window state; `pid` is a valid out-pointer.
            unsafe {
                let hwnd = GetForegroundWindow();
                if hwnd.is_null() {
                    return None;
                }
                let mut pid: u32 = 0;
                GetWindowThreadProcessId(hwnd, &mut pid);
                if pid == 0 {
                    None
                } else {
                    Some(pid)
                }
            }
        }
    }
}

/// One detection pass -> (set of running game ids, id of the game that owns the
/// foreground window or None). Only processes whose file name ends some pattern are
/// opened; nothing about any other process is kept.
pub fn scan(index: &DetectableIndex, src: &dyn ProcessSource) -> (BTreeSet<String>, Option<String>) {
    let fg_pid = src.foreground_pid();
    let mut running = BTreeSet::new();
    let mut fg_game = None;
    for (pid, base) in src.list_processes() {
        if !index.could_match(&base) {
            continue;
        }
        let path = src.process_path(pid).filter(|p| !p.is_empty()).unwrap_or_else(|| base.clone());
        let gid = match index.matches(&path) {
            Some(g) => g,
            None => continue,
        };
        running.insert(gid.clone());
        if Some(pid) == fg_pid {
            fg_game = Some(gid);
        }
    }
    (running, fg_game)
}

/// One row of the "add a running program" picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub exe: String,
    pub name: String,
    pub game_id: Option<String>,
}

impl Program {
    pub fn to_value(&self) -> Value {
        json!({"exe": self.exe, "name": self.name, "gameId": self.game_id})
    }
}

/// For the Settings picker, built on demand and never stored: user programs (the
/// Windows folder and Aether itself skipped), one row per exe, known games first, then
/// by name. `system_root` is `%SystemRoot%` (None -> `C:\Windows`).
pub fn running_programs(
    index: &DetectableIndex,
    src: &dyn ProcessSource,
    limit: usize,
    own_pid: u32,
    system_root: Option<&str>,
) -> Vec<Program> {
    let windir = system_root
        .filter(|s| !s.is_empty())
        .and_then(norm_exe)
        .or_else(|| norm_exe("C:\\Windows"))
        .unwrap_or_else(|| "windows".into());
    let mut rows: Vec<Program> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for (pid, _base) in src.list_processes() {
        if pid == own_pid {
            continue;
        }
        let path = src.process_path(pid).unwrap_or_default();
        let n = match norm_exe(&path) {
            Some(n) => n,
            None => continue,
        };
        if !n.ends_with(".exe") || n.starts_with(&format!("{windir}/")) {
            continue;
        }
        let parts: Vec<&str> = n.split('/').collect();
        let suffix = parts[parts.len().saturating_sub(2)..].join("/");
        if !seen.insert(suffix.clone()) {
            continue;
        }
        let gid = index.matches(&n);
        let name = gid
            .as_ref()
            .and_then(|g| index.name_of(g))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| n.rsplit('/').next().unwrap_or(&n).to_string());
        rows.push(Program { exe: suffix, name, game_id: gid });
    }
    rows.sort_by(|a, b| {
        (a.game_id.is_none(), a.name.to_lowercase()).cmp(&(b.game_id.is_none(), b.name.to_lowercase()))
    });
    rows.truncate(limit);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    #[ignore = "enumerates this PC's real processes; run by hand with --ignored"]
    fn real_listing_sees_this_process() {
        let src = win::WindowsProcesses;
        let me = std::process::id();
        let procs = src.list_processes();
        assert!(procs.iter().any(|(p, _)| *p == me), "own pid missing from {} processes", procs.len());
        let path = src.process_path(me).expect("own image path");
        assert!(path.to_lowercase().ends_with(".exe"), "{path}");
    }
}
