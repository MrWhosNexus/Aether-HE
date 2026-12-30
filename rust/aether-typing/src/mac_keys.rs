//! macOS keys as this crate knows them: virtual key codes to and from set-1 scan codes, and what a `CGEventFlags`
//! says about the modifiers. No system call here.
//!
//! A Mac's virtual key code is a position too (`kVK_ANSI_A` is the key left of S whatever it types), so the map is one
//! to one.

use crate::{KeyEvent, KeyId, Mods};

/// `CGEventFlags`.
pub const CAPS: u64 = 0x1_0000;
const SHIFT: u64 = 0x2_0000;
const CTRL: u64 = 0x4_0000;
const ALT: u64 = 0x8_0000;
const CMD: u64 = 0x10_0000;
/// Set on every arrow key's events, with `FN`: a Mac keyboard sends them so, and apps look.
pub const NUMERIC_PAD: u64 = 0x20_0000;
pub const FN: u64 = 0x80_0000;
/// On every event a keyboard makes (`NX_NONCOALSESCEDMASK`).
pub const PLAIN: u64 = 0x100;

pub const CAPS_LOCK: u16 = 0x39;

/// A key code this map has no scan code for keeps its own number, out of the way of every scan code: an "other" key.
const UNMAPPED: u16 = 0x200;

/// (`kVK_*`, set-1 scan code, extended).
const KEYS: [(u16, u16, bool); 116] = [
    (0x00, 0x1E, false), // A
    (0x01, 0x1F, false), // S
    (0x02, 0x20, false), // D
    (0x03, 0x21, false), // F
    (0x04, 0x23, false), // H
    (0x05, 0x22, false), // G
    (0x06, 0x2C, false), // Z
    (0x07, 0x2D, false), // X
    (0x08, 0x2E, false), // C
    (0x09, 0x2F, false), // V
    (0x0A, 0x56, false), // the extra key of ISO keyboards
    (0x0B, 0x30, false), // B
    (0x0C, 0x10, false), // Q
    (0x0D, 0x11, false), // W
    (0x0E, 0x12, false), // E
    (0x0F, 0x13, false), // R
    (0x10, 0x15, false), // Y
    (0x11, 0x14, false), // T
    (0x12, 0x02, false), // 1
    (0x13, 0x03, false), // 2
    (0x14, 0x04, false), // 3
    (0x15, 0x05, false), // 4
    (0x16, 0x07, false), // 6
    (0x17, 0x06, false), // 5
    (0x18, 0x0D, false), // =
    (0x19, 0x0A, false), // 9
    (0x1A, 0x08, false), // 7
    (0x1B, 0x0C, false), // -
    (0x1C, 0x09, false), // 8
    (0x1D, 0x0B, false), // 0
    (0x1E, 0x1B, false), // ]
    (0x1F, 0x18, false), // O
    (0x20, 0x16, false), // U
    (0x21, 0x1A, false), // [
    (0x22, 0x17, false), // I
    (0x23, 0x19, false), // P
    (0x24, 0x1C, false), // Return
    (0x25, 0x26, false), // L
    (0x26, 0x24, false), // J
    (0x27, 0x28, false), // '
    (0x28, 0x25, false), // K
    (0x29, 0x27, false), // ;
    (0x2A, 0x2B, false), // backslash
    (0x2B, 0x33, false), // ,
    (0x2C, 0x35, false), // /
    (0x2D, 0x31, false), // N
    (0x2E, 0x32, false), // M
    (0x2F, 0x34, false), // .
    (0x30, 0x0F, false), // Tab
    (0x31, 0x39, false), // Space
    (0x32, 0x29, false), // `
    (0x33, 0x0E, false), // Delete (Backspace)
    (0x35, 0x01, false), // Escape
    (0x36, 0x5C, true),  // right Command
    (0x37, 0x5B, true),  // left Command
    (0x38, 0x2A, false), // left Shift
    (0x39, 0x3A, false), // Caps Lock
    (0x3A, 0x38, false), // left Option
    (0x3B, 0x1D, false), // left Control
    (0x3C, 0x36, false), // right Shift
    (0x3D, 0x38, true),  // right Option
    (0x3E, 0x1D, true),  // right Control
    (0x40, 0x68, false), // F17
    (0x41, 0x53, false), // numpad .
    (0x43, 0x37, false), // numpad *
    (0x45, 0x4E, false), // numpad +
    (0x47, 0x45, false), // numpad Clear (Num Lock)
    (0x4B, 0x35, true),  // numpad /
    (0x4C, 0x1C, true),  // numpad Enter
    (0x4E, 0x4A, false), // numpad -
    (0x4F, 0x69, false), // F18
    (0x50, 0x6A, false), // F19
    (0x51, 0x59, false), // numpad =
    (0x52, 0x52, false), // numpad 0
    (0x53, 0x4F, false), // numpad 1
    (0x54, 0x50, false), // numpad 2
    (0x55, 0x51, false), // numpad 3
    (0x56, 0x4B, false), // numpad 4
    (0x57, 0x4C, false), // numpad 5
    (0x58, 0x4D, false), // numpad 6
    (0x59, 0x47, false), // numpad 7
    (0x5A, 0x6B, false), // F20
    (0x5B, 0x48, false), // numpad 8
    (0x5C, 0x49, false), // numpad 9
    (0x5D, 0x7D, false), // JIS yen
    (0x5E, 0x73, false), // JIS underscore
    (0x5F, 0x7E, false), // JIS numpad comma
    (0x60, 0x3F, false), // F5
    (0x61, 0x40, false), // F6
    (0x62, 0x41, false), // F7
    (0x63, 0x3D, false), // F3
    (0x64, 0x42, false), // F8
    (0x65, 0x43, false), // F9
    (0x66, 0x7B, false), // JIS eisu
    (0x67, 0x57, false), // F11
    (0x68, 0x70, false), // JIS kana
    (0x69, 0x64, false), // F13
    (0x6A, 0x67, false), // F16
    (0x6B, 0x65, false), // F14
    (0x6D, 0x44, false), // F10
    (0x6E, 0x5D, true),  // Menu
    (0x6F, 0x58, false), // F12
    (0x71, 0x66, false), // F15
    (0x72, 0x52, true),  // Help (Insert)
    (0x73, 0x47, true),  // Home
    (0x74, 0x49, true),  // Page Up
    (0x75, 0x53, true),  // forward Delete
    (0x76, 0x3E, false), // F4
    (0x77, 0x4F, true),  // End
    (0x78, 0x3C, false), // F2
    (0x79, 0x51, true),  // Page Down
    (0x7A, 0x3B, false), // F1
    (0x7B, 0x4B, true),  // Left
    (0x7C, 0x4D, true),  // Right
    (0x7D, 0x50, true),  // Down
    (0x7E, 0x48, true),  // Up
];

/// The key at a virtual key code.
pub fn key_of(code: u16) -> KeyId {
    KEYS.iter()
        .find(|key| key.0 == code)
        .map_or(KeyId::new(UNMAPPED + code, false), |&(_, scan, extended)| KeyId::new(scan, extended))
}

/// The virtual key code of a key; `None` for a key no Mac keyboard has.
pub fn code_of(key: KeyId) -> Option<u16> {
    if key.scan >= UNMAPPED && !key.extended {
        return Some(key.scan - UNMAPPED);
    }
    KEYS.iter()
        .find(|&&(_, scan, extended)| (scan, extended) == (key.scan, key.extended))
        .map(|key| key.0)
}

/// A key event of the user's. `vk == 0` means "made by the typist" and the code of A is 0, so the code goes in as
/// one more than it is.
pub fn event(code: u16, down: bool) -> KeyEvent {
    KeyEvent { id: key_of(code), vk: code + 1, down }
}

/// A modifier's key code, the bit all keys of its kind share, its own bit (`NX_DEVICE*KEYMASK`) and its place in
/// [`Mods`].
type Modifier = (u16, u64, u64, fn(&mut Mods) -> &mut bool);

const MODIFIERS: [Modifier; 8] = [
    (0x3B, CTRL, 0x0001, |m| &mut m.left_ctrl),
    (0x38, SHIFT, 0x0002, |m| &mut m.left_shift),
    (0x3C, SHIFT, 0x0004, |m| &mut m.right_shift),
    (0x37, CMD, 0x0008, |m| &mut m.left_gui),
    (0x36, CMD, 0x0010, |m| &mut m.right_gui),
    (0x3A, ALT, 0x0020, |m| &mut m.left_alt),
    (0x3D, ALT, 0x0040, |m| &mut m.right_alt),
    (0x3E, CTRL, 0x2000, |m| &mut m.right_ctrl),
];

/// The modifiers `flags` says are held. An event that names a kind of modifier but not which one (some software makes
/// them so) counts as the left one.
pub fn mods_of(flags: u64) -> Mods {
    let mut mods = Mods::default();
    for (_, _, own, place) in MODIFIERS {
        *place(&mut mods) = flags & own != 0;
    }
    let sided = |kind| MODIFIERS.iter().any(|m| m.1 == kind && flags & m.2 != 0);
    for (kind, place) in [
        (CTRL, MODIFIERS[0].3),
        (SHIFT, MODIFIERS[1].3),
        (CMD, MODIFIERS[3].3),
        (ALT, MODIFIERS[5].3),
    ] {
        // The shared bit decides: a side bit without it is not a held key.
        if flags & kind == 0 {
            for m in MODIFIERS.iter().filter(|m| m.1 == kind) {
                *(m.3)(&mut mods) = false;
            }
        } else if !sided(kind) {
            *place(&mut mods) = true;
        }
    }
    mods
}

/// The flags of a key event made while `mods` are held.
pub fn flags_of(mut mods: Mods, key: KeyId) -> u64 {
    let mut flags = PLAIN;
    for (_, kind, own, place) in MODIFIERS {
        if *place(&mut mods) {
            flags |= kind | own;
        }
    }
    if key.extended && matches!(key.scan, 0x48 | 0x4B | 0x4D | 0x50) {
        flags |= NUMERIC_PAD | FN;
    }
    flags
}

/// A `flagsChanged` event as the keys going down or up that it stands for: a Mac says only which key it was and what
/// is held after it.
///
/// Caps Lock comes once for each change of its light, not when it is let go, so it is a whole tap. Fn (and a code that
/// is no modifier) is nothing: as upstream's Fn, it is part of typing.
pub fn flags_changed(code: u16, flags: u64) -> Vec<KeyEvent> {
    if code == CAPS_LOCK {
        return vec![event(code, true), event(code, false)];
    }
    MODIFIERS
        .iter()
        .find(|m| m.0 == code)
        .map(|m| vec![event(code, *(m.3)(&mut mods_of(flags)))])
        .unwrap_or_default()
}
