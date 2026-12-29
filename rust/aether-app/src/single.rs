//! One Aether at a time, shared with the Python build: the same named mutex
//! (`Local\AetherHE.Instance`) and "show" event (`Local\AetherHE.Show`) as
//! `single_instance.py`. A second launch of either build pokes the running
//! one instead of opening the keyboard and the settings a second time.

pub enum Instance {
    /// We are the only one; keep the guard alive for the process lifetime.
    First(Guard),
    /// Another copy runs. `poked`: it was asked to show its window.
    Running { poked: bool },
}

pub struct Guard {
    #[cfg(windows)]
    _mutex: isize,
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE,
        INFINITE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

    pub const MUTEX_NAME: &str = "Local\\AetherHE.Instance";
    pub const EVENT_NAME: &str = "Local\\AetherHE.Show";

    pub fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn acquire() -> super::Instance {
        let name = wide(MUTEX_NAME);
        // SAFETY: valid NUL-terminated name; null security attributes.
        let h = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if h.is_null() {
            // Cannot tell; run rather than refuse.
            return super::Instance::First(super::Guard { _mutex: 0 });
        }
        if existed {
            unsafe { CloseHandle(h) };
            return super::Instance::Running { poked: poke() };
        }
        super::Instance::First(super::Guard { _mutex: h as isize })
    }

    fn poke() -> bool {
        let name = wide(EVENT_NAME);
        // SAFETY: plain Win32 calls on a handle we own and close.
        unsafe {
            let h = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
            if h.is_null() {
                return false;
            }
            let ok = SetEvent(h) != 0;
            CloseHandle(h);
            ok
        }
    }

    pub fn listen_for_show(on_show: impl Fn() + Send + 'static) {
        let name = wide(EVENT_NAME);
        // auto-reset: one SetEvent wakes us once
        let h = unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) };
        if h.is_null() {
            return;
        }
        let h = h as isize;
        std::thread::spawn(move || loop {
            if unsafe { WaitForSingleObject(h as _, INFINITE) } != 0 {
                return;
            }
            on_show();
        });
    }

    /// An http(s) link in the system browser, never inside the app's webview.
    pub fn open_in_browser(url: &str) {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let (verb, u) = (wide("open"), wide(url));
        unsafe {
            ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), u.as_ptr(), std::ptr::null(),
                          std::ptr::null(), SW_SHOWNORMAL)
        };
    }

    /// Open a folder in Explorer (`os.startfile`).
    pub fn reveal_folder(dir: &std::path::Path) -> Result<(), String> {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let d = wide(&dir.display().to_string());
        let verb = wide("open");
        let r = unsafe {
            ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), d.as_ptr(), std::ptr::null(),
                          std::ptr::null(), SW_SHOWNORMAL)
        };
        // ShellExecuteW reports success with a value above 32.
        if r as isize > 32 { Ok(()) } else { Err(format!("could not open {}", dir.display())) }
    }

    pub fn message_box(title: &str, text: &str) {
        let (t, m) = (wide(title), wide(text));
        unsafe { MessageBoxW(std::ptr::null_mut(), m.as_ptr(), t.as_ptr(), MB_OK | MB_ICONERROR) };
    }
}

#[cfg(windows)]
pub use win::{acquire, listen_for_show, message_box, open_in_browser, reveal_folder};

#[cfg(not(windows))]
pub fn acquire() -> Instance {
    Instance::First(Guard {})
}
#[cfg(not(windows))]
pub fn listen_for_show(_on_show: impl Fn() + Send + 'static) {}
#[cfg(not(any(windows, target_os = "macos")))]
pub fn open_in_browser(_url: &str) {}
#[cfg(not(any(windows, target_os = "macos")))]
pub fn message_box(_title: &str, _text: &str) {}

/// An http(s) link in the system browser. Nothing else goes to `open`: it would start files and apps too.
#[cfg(target_os = "macos")]
pub fn open_in_browser(url: &str) {
    if !is_web_url(url) {
        return;
    }
    let url = url.to_string();
    // Waited for on its own thread, so no dead process is left behind.
    std::thread::spawn(move || {
        if let Err(e) = std::process::Command::new("/usr/bin/open").arg(url).status() {
            eprintln!("aether-he: could not open the link: {e}");
        }
    });
}

#[cfg(any(target_os = "macos", test))]
fn is_web_url(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

#[cfg(target_os = "macos")]
pub fn message_box(title: &str, text: &str) {
    use objc2_app_kit::{NSAlert, NSAlertStyle, NSApplication, NSApplicationActivationPolicy};
    use objc2_foundation::NSString;
    let Some(mtm) = objc2::MainThreadMarker::new() else { return };
    // A bare binary is not a regular app yet: without this the alert opens behind everything.
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    #[allow(deprecated)] // `activate` needs macOS 14
    app.activateIgnoringOtherApps(true);
    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(NSAlertStyle::Critical);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(text));
    alert.runModal();
}
#[cfg(not(windows))]
pub fn reveal_folder(dir: &std::path::Path) -> Result<(), String> {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    std::process::Command::new(opener).arg(dir).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::is_web_url;

    #[test]
    fn only_web_links_reach_the_system_opener() {
        assert!(is_web_url("https://example.com/a?b=1") && is_web_url("http://example.com"));
        for no in ["file:///etc/passwd", "/Applications/X.app", "-a Calculator", "javascript:1", "mailto:a@b.c", ""] {
            assert!(!is_web_url(no), "{no}");
        }
    }
}
