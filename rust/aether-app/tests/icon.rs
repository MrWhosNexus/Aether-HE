//! The Windows exe carries the app icon (0.7.0 and 0.7.1 shipped without one).

#[path = "../icon_res.rs"]
mod icon_res;

const LOGO: &[u8] = include_bytes!("../../../ui/assets/logo.ico");

/// (type, id, data) of every resource in a `.res` file.
fn entries(res: &[u8]) -> Vec<(u16, u16, Vec<u8>)> {
    let half = |at: usize| u16::from_le_bytes(res[at..at + 2].try_into().unwrap());
    let mut out = Vec::new();
    let mut at = 0;
    while at < res.len() {
        let size = u32::from_le_bytes(res[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!(res[at + 4..at + 8], 32u32.to_le_bytes());
        out.push((half(at + 10), half(at + 14), res[at + 32..at + 32 + size].to_vec()));
        at += (32 + size).next_multiple_of(4);
    }
    out
}

#[test]
fn every_size_of_the_logo_is_in_the_resource() {
    let all = entries(&icon_res::from_ico(LOGO).expect("logo.ico is an icon file"));
    let count = usize::from(u16::from_le_bytes([LOGO[4], LOGO[5]]));
    assert_eq!(all.len(), count + 2, "the empty first entry, the images, the group");
    assert_eq!(all[0], (0, 0, Vec::new()));
    let group = &all[count + 1];
    assert_eq!((group.0, group.1), (14, icon_res::APP_ICON_ID));
    assert_eq!(group.2.len(), 6 + 14 * count);
    for i in 0..count {
        let (kind, id, data) = &all[i + 1];
        let row = &group.2[6 + 14 * i..6 + 14 * (i + 1)];
        assert_eq!((*kind, *id), (3, i as u16 + 1));
        assert_eq!(row[8..12], (data.len() as u32).to_le_bytes());
        assert_eq!(row[12..14], id.to_le_bytes());
        assert!(data.starts_with(b"\x89PNG") || data.starts_with(&40u32.to_le_bytes()), "image {i}");
    }
}

#[test]
fn a_broken_icon_file_is_refused() {
    assert!(icon_res::from_ico(&[]).is_none());
    assert!(icon_res::from_ico(b"not an icon file").is_none());
    assert!(icon_res::from_ico(&LOGO[..LOGO.len() - 1]).is_none());
}

/// What Explorer, shortcuts and the taskbar do: ask Windows for the icon in the built exe.
#[cfg(windows)]
#[test]
fn windows_finds_the_icon_in_the_built_exe() {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ExtractIconExW, WindowsAndMessaging::DestroyIcon};
    let exe: Vec<u16> = std::ffi::OsStr::new(env!("CARGO_BIN_EXE_aether-he")).encode_wide().chain([0]).collect();
    let (mut big, mut small) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: `exe` ends in a zero, and one icon of each size is asked for, into one slot each.
    let got = unsafe { ExtractIconExW(exe.as_ptr(), 0, &mut big, &mut small, 1) };
    assert!(got > 0 && got != u32::MAX, "no icon in the exe ({got})");
    assert!(!big.is_null() && !small.is_null());
    // SAFETY: both handles were just made for us.
    unsafe {
        DestroyIcon(big);
        DestroyIcon(small);
    }
}
