//! Minimal proleptic-Gregorian civil date (years 1..=9999), enough for the day-file
//! names and the retention rule. Local "today" comes from the OS (no date crate).

use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct Date {
    pub y: i32,
    pub m: u32,
    pub d: u32,
}

fn is_leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if is_leap(y) {
                29
            } else {
                28
            }
        }
    }
}

impl Date {
    /// Strict `YYYY-MM-DD` (what `datetime.date.fromisoformat` accepts for that shape).
    pub fn parse(s: &str) -> Option<Date> {
        let b = s.as_bytes();
        if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
            return None;
        }
        let digits = |r: std::ops::Range<usize>| -> Option<u32> {
            let mut v = 0u32;
            for &c in &b[r] {
                if !c.is_ascii_digit() {
                    return None;
                }
                v = v * 10 + (c - b'0') as u32;
            }
            Some(v)
        };
        let y = digits(0..4)? as i32;
        let m = digits(5..7)?;
        let d = digits(8..10)?;
        if y < 1 || !(1..=12).contains(&m) || d < 1 || d > days_in_month(y, m) {
            return None;
        }
        Some(Date { y, m, d })
    }

    /// Days since 1970-01-01 (Hinnant's days_from_civil).
    pub fn days(&self) -> i64 {
        let y = self.y as i64 - if self.m <= 2 { 1 } else { 0 };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let m = self.m as i64;
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + self.d as i64 - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146097 + doe - 719468
    }

    pub fn from_days(z: i64) -> Date {
        let z = z + 719468;
        let era = z.div_euclid(146097);
        let doe = z - era * 146097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        Date { y: (y + if m <= 2 { 1 } else { 0 }) as i32, m, d }
    }

    pub fn minus_days(&self, k: i64) -> Date {
        Date::from_days(self.days() - k)
    }

    pub fn iso(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.y, self.m, self.d)
    }
}

/// The machine's local calendar date (what `datetime.date.today()` returns).
pub fn local_today() -> Date {
    local_today_impl().unwrap_or_else(|| {
        // Local time unavailable: fall back to the UTC date rather than failing.
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        Date::from_days(secs.div_euclid(86400))
    })
}

#[cfg(windows)]
fn local_today_impl() -> Option<Date> {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTime {
        year: u16,
        month: u16,
        dow: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        ms: u16,
    }
    extern "system" {
        fn GetLocalTime(st: *mut SystemTime);
    }
    let mut st = SystemTime::default();
    // SAFETY: GetLocalTime writes one SYSTEMTIME into the valid pointer we pass.
    unsafe { GetLocalTime(&mut st) };
    if st.year == 0 {
        return None;
    }
    Some(Date { y: st.year as i32, m: st.month as u32, d: st.day as u32 })
}

#[cfg(unix)]
fn local_today_impl() -> Option<Date> {
    use std::os::raw::{c_char, c_int, c_long};
    #[repr(C)]
    struct Tm {
        tm_sec: c_int,
        tm_min: c_int,
        tm_hour: c_int,
        tm_mday: c_int,
        tm_mon: c_int,
        tm_year: c_int,
        tm_wday: c_int,
        tm_yday: c_int,
        tm_isdst: c_int,
        tm_gmtoff: c_long,
        tm_zone: *const c_char,
    }
    extern "C" {
        fn time(t: *mut i64) -> i64;
        fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    }
    // SAFETY: plain libc calls; `tm` is a correctly laid out out-parameter.
    unsafe {
        let t = time(std::ptr::null_mut());
        let mut tm: Tm = std::mem::zeroed();
        if localtime_r(&t, &mut tm).is_null() {
            return None;
        }
        Some(Date { y: tm.tm_year + 1900, m: (tm.tm_mon + 1) as u32, d: tm.tm_mday as u32 })
    }
}

#[cfg(not(any(windows, unix)))]
fn local_today_impl() -> Option<Date> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_validation() {
        for s in ["1970-01-01", "2024-02-29", "2026-12-13", "0001-01-01", "9999-12-31"] {
            let d = Date::parse(s).unwrap();
            assert_eq!(d.iso(), s);
            assert_eq!(Date::from_days(d.days()), d);
        }
        assert_eq!(Date::parse("1970-01-01").unwrap().days(), 0);
        assert_eq!(Date::parse("2026-12-13").unwrap().days(), 20800);
        for s in ["2026-13-01", "2026-02-29", "0000-01-01", "2026-1-01", "2026-12-1x", "2026/12/13", ""] {
            assert!(Date::parse(s).is_none(), "{s}");
        }
        assert_eq!(Date::parse("2026-12-13").unwrap().minus_days(90).iso(), "2026-09-14");
        assert_eq!(Date::parse("2024-03-01").unwrap().minus_days(1).iso(), "2024-02-29");
    }

    #[test]
    fn local_today_is_plausible() {
        let d = local_today();
        assert!(d.y >= 2024 && d.y < 3000);
    }
}
