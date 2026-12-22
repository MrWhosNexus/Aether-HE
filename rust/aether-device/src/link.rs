//! The byte pipe to a board, and vendor-interface selection.
//! Port of `aula_device.py` (`find_vendor_interface`, `AulaDevice`).

use std::io;

pub const AULA_VID: u16 = 0x2E3C;
pub const WIN60_PID: u16 = 0xC365;
pub const VENDOR_USAGE_PAGE: u16 = 0xFF1B;

/// One HID report pipe. Implemented by the hidapi device and by `MockLink`.
pub trait Link: Send {
    /// Write one output report (report id first, 64 bytes on the Win60).
    fn write(&mut self, report: &[u8]) -> io::Result<()>;
    /// One input report, waiting up to `timeout_ms` (0 = just poll).
    /// `Ok(None)` when nothing arrived in time.
    fn read(&mut self, timeout_ms: i32) -> io::Result<Option<Vec<u8>>>;
}

/// What enumeration reports about one HID collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceInfo {
    pub path: String,
    pub usage_page: u16,
    pub usage: u16,
    pub interface_number: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickError {
    /// The board is present but no deterministic choice exists.
    Unresolved(String),
}

fn is_vendor_page(m: &InterfaceInfo) -> bool {
    (0xFF00..=0xFFFF).contains(&m.usage_page)
}

/// The one vendor-defined collection the usage pages single out
/// (`_sole_vendor_collection`). `strict` is the macOS rule.
fn sole_vendor_collection(matches: &[InterfaceInfo], strict: bool) -> Option<&InterfaceInfo> {
    let vend: Vec<&InterfaceInfo> = matches.iter().filter(|m| is_vendor_page(m)).collect();
    if vend.is_empty() {
        return None;
    }
    let distinct = |it: &mut dyn Iterator<Item = &str>| {
        it.collect::<std::collections::BTreeSet<_>>().len()
    };
    if strict {
        let pages: std::collections::BTreeSet<u16> = vend.iter().map(|m| m.usage_page).collect();
        if pages.len() != 1 || distinct(&mut vend.iter().map(|m| m.path.as_str())) != 1 {
            return None;
        }
        return Some(vend[0]);
    }
    let top = vend.iter().map(|m| m.usage_page).max().unwrap();
    let best: Vec<&InterfaceInfo> = vend.into_iter().filter(|m| m.usage_page == top).collect();
    if distinct(&mut best.iter().map(|m| m.path.as_str())) > 1 {
        return None;
    }
    Some(best[0])
}

/// Pick the vendor-config collection among `matches` (already filtered to the
/// board's VID/PID). `Ok(None)` when the board is not present. Same rules as
/// the Python reference: usage-page match first; otherwise the highest
/// interface number, preferring a vendor-defined page; refuse to guess when the
/// numbers are uninformative.
pub fn find_vendor_interface(
    matches: &[InterfaceInfo],
    usage_page: u16,
    strict: bool,
) -> Result<Option<InterfaceInfo>, PickError> {
    if matches.is_empty() {
        return Ok(None);
    }
    if let Some(v) = matches.iter().find(|m| m.usage_page == usage_page) {
        return Ok(Some(v.clone()));
    }
    let numbers: std::collections::BTreeSet<i32> =
        matches.iter().map(|m| m.interface_number).collect();
    if numbers.len() <= 1 {
        if matches.len() == 1 && matches[0].usage_page == 0 {
            return Ok(Some(matches[0].clone()));
        }
        if let Some(p) = sole_vendor_collection(matches, strict) {
            return Ok(Some(p.clone()));
        }
        return Err(PickError::Unresolved(format!(
            "connected but exposes no 0x{usage_page:04X} usage page, and its interface \
             numbers are uninformative ({numbers:?}) - refusing to guess"
        )));
    }
    // max() keeps the LAST maximal element, like Python's max() keeps the first;
    // rank ties cannot happen between different (number, page) pairs that matter,
    // but mirror Python exactly by scanning for the first maximum.
    let rank = |m: &InterfaceInfo| (m.interface_number, is_vendor_page(m), m.usage_page);
    let mut best = &matches[0];
    for m in &matches[1..] {
        if rank(m) > rank(best) {
            best = m;
        }
    }
    Ok(Some(best.clone()))
}

/// In-memory link for tests: scripted replies, recorded writes, optional delay.
/// Never touches hardware.
pub struct MockLink {
    pub writes: std::sync::Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
    reply: Box<dyn FnMut(&[u8]) -> Vec<Vec<u8>> + Send>,
    delay: std::time::Duration,
    due: std::collections::VecDeque<(std::time::Instant, Vec<u8>)>,
    pub fail_writes: bool,
}

impl MockLink {
    pub fn new(reply: impl FnMut(&[u8]) -> Vec<Vec<u8>> + Send + 'static) -> Self {
        Self {
            writes: Default::default(),
            reply: Box::new(reply),
            delay: std::time::Duration::ZERO,
            due: Default::default(),
            fail_writes: false,
        }
    }
    /// Every reply becomes readable `delay` after the request was written.
    pub fn with_delay(mut self, delay: std::time::Duration) -> Self {
        self.delay = delay;
        self
    }
}

impl Link for MockLink {
    fn write(&mut self, report: &[u8]) -> io::Result<()> {
        if self.fail_writes {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "mock: write failed"));
        }
        self.writes.lock().unwrap().push(report.to_vec());
        let at = std::time::Instant::now() + self.delay;
        for r in (self.reply)(report) {
            self.due.push_back((at, r));
        }
        Ok(())
    }

    fn read(&mut self, timeout_ms: i32) -> io::Result<Option<Vec<u8>>> {
        let deadline = std::time::Instant::now()
            + std::time::Duration::from_millis(timeout_ms.max(0) as u64);
        loop {
            if let Some((at, _)) = self.due.front() {
                if *at <= std::time::Instant::now() {
                    return Ok(self.due.pop_front().map(|(_, r)| r));
                }
            }
            if std::time::Instant::now() >= deadline {
                return Ok(None);
            }
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
    }
}

#[cfg(feature = "hid")]
pub mod hid {
    //! The real transport: hidapi. Only `crate::session` opens devices, and only
    //! when the app asks to connect; no test calls into this module.
    use super::*;
    use std::ffi::CString;

    pub struct HidLink {
        dev: hidapi::HidDevice,
    }

    // hidapi::HidDevice is Send on every backend hidapi 2.x builds.
    impl Link for HidLink {
        fn write(&mut self, report: &[u8]) -> io::Result<()> {
            self.dev.write(report).map(|_| ()).map_err(to_io)
        }
        fn read(&mut self, timeout_ms: i32) -> io::Result<Option<Vec<u8>>> {
            let mut buf = [0u8; 64];
            let n = self.dev.read_timeout(&mut buf, timeout_ms).map_err(to_io)?;
            Ok((n > 0).then(|| buf[..n].to_vec()))
        }
    }

    fn to_io(e: hidapi::HidError) -> io::Error {
        io::Error::other(e.to_string())
    }

    /// Enumerate the board's collections.
    pub fn enumerate(api: &mut hidapi::HidApi, vid: u16, pid: u16) -> Vec<InterfaceInfo> {
        let _ = api.refresh_devices();
        api.device_list()
            .filter(|d| d.vendor_id() == vid && d.product_id() == pid)
            .map(|d| InterfaceInfo {
                path: d.path().to_string_lossy().into_owned(),
                usage_page: d.usage_page(),
                usage: d.usage(),
                interface_number: d.interface_number(),
            })
            .collect()
    }

    pub fn open(api: &hidapi::HidApi, info: &InterfaceInfo) -> io::Result<HidLink> {
        let path = CString::new(info.path.clone())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in device path"))?;
        let dev = api.open_path(&path).map_err(|e| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("could not open the keyboard's vendor interface ({e}); another \
                         program (the vendor driver, or a second Aether) may hold it"),
            )
        })?;
        Ok(HidLink { dev })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn i(path: &str, page: u16, num: i32) -> InterfaceInfo {
        InterfaceInfo { path: path.into(), usage_page: page, usage: 0, interface_number: num }
    }

    #[test]
    fn usage_page_match_wins() {
        let m = [i("kbd", 0x0001, 0), i("vendor", 0xFF1B, 2), i("cons", 0x000C, 1)];
        assert_eq!(find_vendor_interface(&m, VENDOR_USAGE_PAGE, false).unwrap().unwrap().path,
                   "vendor");
    }

    #[test]
    fn linux_zero_pages_fall_back_to_highest_interface() {
        let m = [i("a", 0, 0), i("c", 0, 2), i("b", 0, 1)];
        assert_eq!(find_vendor_interface(&m, VENDOR_USAGE_PAGE, false).unwrap().unwrap().path, "c");
    }

    #[test]
    fn uninformative_numbers_without_a_vendor_page_refuse_to_guess() {
        let m = [i("a", 0x0001, -1), i("b", 0x000C, -1)];
        assert!(find_vendor_interface(&m, VENDOR_USAGE_PAGE, true).is_err());
    }

    #[test]
    fn absent_board_is_none() {
        assert_eq!(find_vendor_interface(&[], VENDOR_USAGE_PAGE, false), Ok(None));
    }
}
