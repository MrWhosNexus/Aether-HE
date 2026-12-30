//! Turns an `.ico` file into a compiled Windows resource (`.res`), which the MSVC linker takes
//! as it is. Used by `build.rs`, and by `tests/icon.rs` through `#[path]`.

/// The id of the icon group. It is the only one, so Explorer, shortcuts and the taskbar use it.
pub const APP_ICON_ID: u16 = 1;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn push(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes()); // header size
    for v in [0xFFFF, kind, 0xFFFF, id] {
        out.extend(v.to_le_bytes());
    }
    out.extend([0u8; 16]); // data version, memory flags, language (neutral), version, characteristics
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

/// `None` if `ico` is not a well formed icon file.
pub fn from_ico(ico: &[u8]) -> Option<Vec<u8>> {
    let count = u16_at(ico, 4)?;
    if u16_at(ico, 0)? != 0 || u16_at(ico, 2)? != 1 || count == 0 {
        return None;
    }
    let mut out = Vec::new();
    push(&mut out, 0, 0, &[]); // the empty entry every 32-bit .res file starts with
    let mut group = ico[..6].to_vec();
    for i in 0..count {
        let entry = 6 + 16 * usize::from(i);
        let (size, offset) = (u32_at(ico, entry + 8)?, u32_at(ico, entry + 12)?);
        push(&mut out, RT_ICON, i + 1, ico.get(offset..offset.checked_add(size)?)?);
        // A group entry is the file's entry with the image's id in place of its offset.
        group.extend(&ico[entry..entry + 12]);
        group.extend((i + 1).to_le_bytes());
    }
    push(&mut out, RT_GROUP_ICON, APP_ICON_ID, &group);
    Some(out)
}
