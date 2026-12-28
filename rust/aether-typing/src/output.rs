//! `drain` and `ms_qmk_work`, and QMK's `send_string` for them. Task 3.
//!
//! PC difference: upstream's `TAP_CODE_DELAY` (2 ms per typed key) has no equivalent. A keyboard reports its keys'
//! state when the computer polls it, so a tap shorter than a poll can be lost. `SendInput` queues every press and
//! release as its own input event: nothing is sampled, so nothing merges. A delay would also split a batch, and let
//! the user's keys into the middle of it.

use crate::{Batch, Computer, KeyEvent, KeyId, Mode, Mods, Out, Typist};

const LEFT_SHIFT: KeyId = KeyId::new(0x2A, false);
const BACKSPACE: KeyId = KeyId::new(0x0E, false);
/// The arrows of the arrow block: without `extended` these scan codes are the numpad's 4 and 6.
const LEFT: KeyId = KeyId::new(0x4B, true);
const RIGHT: KeyId = KeyId::new(0x4D, true);

/// A modifier's place in [`Mods`].
type Held = fn(&mut Mods) -> &mut bool;

/// The eight modifier keys, in the order of a HID report.
pub(crate) const MODIFIERS: [(KeyId, Held); 8] = [
    (KeyId::new(0x1D, false), |m| &mut m.left_ctrl),
    (LEFT_SHIFT, |m| &mut m.left_shift),
    (KeyId::new(0x38, false), |m| &mut m.left_alt),
    (KeyId::new(0x5B, true), |m| &mut m.left_gui),
    (KeyId::new(0x1D, true), |m| &mut m.right_ctrl),
    (KeyId::new(0x36, false), |m| &mut m.right_shift),
    (KeyId::new(0x38, true), |m| &mut m.right_alt),
    (KeyId::new(0x5C, true), |m| &mut m.right_gui),
];

/// US layout: the first scan code of a run of keys, what they type, and what they type with Shift.
const ROWS: [(u16, &str, &str); 4] = [
    (0x02, "1234567890-=", "!@#$%^&*()_+"),
    (0x10, "qwertyuiop[]", "QWERTYUIOP{}"),
    (0x1E, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
    (0x2B, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
];

fn event(id: KeyId, down: bool) -> KeyEvent {
    KeyEvent { id, vk: 0, down }
}

fn tap(batch: &mut Batch, id: KeyId) {
    batch.extend([event(id, true), event(id, false)]);
}

/// The key that types `c` on a US layout, and whether it takes Shift.
fn key_for(c: char) -> Option<(KeyId, bool)> {
    let plain = |scan| Some((KeyId::new(scan, false), false));
    match c {
        ' ' => return plain(0x39),
        '\n' => return plain(0x1C),
        '\t' => return plain(0x0F),
        _ => {}
    }
    for (first, unshifted, shifted) in ROWS {
        for (keys, shift) in [(unshifted, false), (shifted, true)] {
            if let Some(at) = keys.chars().position(|key| key == c) {
                return Some((KeyId::new(first + at as u16, false), shift));
            }
        }
    }
    None
}

/// QMK's `send_string`: type `text` on a US layout, with Shift for each character that needs it. A character the
/// layout has no key for is left out. The user's modifiers are not touched (`drain` does that).
pub fn send_string(batch: &mut Batch, text: &str) {
    for (id, shift) in text.chars().filter_map(key_for) {
        if shift {
            batch.push(event(LEFT_SHIFT, true));
        }
        tap(batch, id);
        if shift {
            batch.push(event(LEFT_SHIFT, false));
        }
    }
}

impl Typist {
    /// Everything `kb_output` holds, as events, with the user's modifiers out of the way.
    pub fn drain(&mut self, pc: &dyn Computer) -> Batch {
        let mut batch = Batch::new();
        let Some(engine) = self.engine.as_mut() else {
            return batch;
        };
        while let Some(out) = engine.output() {
            let mut mods = pc.mods();
            let held = MODIFIERS.map(|(id, flag)| flag(&mut mods).then_some(id));
            batch.extend(held.into_iter().flatten().map(|id| event(id, false)));
            match out {
                Out::Text(text) => {
                    send_string(&mut batch, &text);
                    crate::engine::wipe(&mut text.into_bytes());
                }
                Out::SelectBack(count) => {
                    batch.push(event(LEFT_SHIFT, true));
                    (0..count).for_each(|_| tap(&mut batch, LEFT));
                    batch.push(event(LEFT_SHIFT, false));
                }
                Out::Right => tap(&mut batch, RIGHT),
                Out::Backspace(count) => (0..count).for_each(|_| tap(&mut batch, BACKSPACE)),
            }
            batch.extend(held.into_iter().flatten().map(|id| event(id, true)));
        }
        batch
    }

    /// `ms_qmk_work`: at most one model step, then drain.
    pub fn work(&mut self, now: u32, pc: &dyn Computer) -> Batch {
        match self.engine.as_mut() {
            Some(engine) if engine.mode() != Mode::Off => engine.work(now),
            _ => return Batch::new(),
        }
        self.drain(pc)
    }
}
