//! OS side of the bridge. Nothing here runs at import time and no test opens a
//! device: every OS touch point sits behind a trait with a fake in the tests.

pub mod gamepad;
pub mod music_capture;
#[cfg(target_os = "macos")]
mod music_mac;
pub mod sensors;

/// Python's `sys.platform` values the UI branches on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Linux,
    MacOs,
    Other,
}

impl Platform {
    pub fn current() -> Platform {
        if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "linux") {
            Platform::Linux
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Other
        }
    }

    /// `sys.platform`.
    pub fn py_name(&self) -> &'static str {
        match self {
            Platform::Windows => "win32",
            Platform::Linux => "linux",
            Platform::MacOs => "darwin",
            Platform::Other => "other",
        }
    }
}
