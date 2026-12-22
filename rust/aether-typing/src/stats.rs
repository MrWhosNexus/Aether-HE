//! `MS_STAT`: type out how long 64 model steps take. `type_stats` in `ms_qmk.c`.

use std::time::Instant;

use crate::{Batch, Computer, KeyEvent, KeyId, Typist};

const LEFT_SHIFT: KeyId = KeyId::new(0x2A, false);

impl Typist {
    /// `type_stats`, when the model is ready. The time measured is this computer's, not the keyboard's chip.
    ///
    /// `ms_qmk_key` calls this for the press it has just noted, so `last_press` is the time it was made.
    pub fn type_stats(&mut self, pc: &dyn Computer) -> Batch {
        let Some(engine) = self.engine.as_mut() else {
            return Batch::new();
        };
        engine.key_other(self.last_press); // the text on screen is about to change
        let mut batch = self.drain(pc); // a suggestion it removes goes before the report, not after
        let Some(engine) = self.engine.as_mut() else {
            return batch;
        };
        engine.model_truncate(0);
        let start = Instant::now();
        for i in 0..64 {
            engine.model_step(17 + i % 26);
        }
        let took = start.elapsed().as_millis() as u16; // `(uint16_t)took`
        engine.model_truncate(0);
        // `get_u16_str(took, '0')`: five characters, padded with zeros.
        send_string(
            &mut batch,
            &format!("makes-sense: 64 model steps in {took:05} ms\n"),
        );
        engine.new_line();
        batch
    }
}

/// QMK's `send_string` on a US layout, for the characters of the report. Like it, and unlike `drain`, this leaves
/// the modifiers the user holds as they are.
fn send_string(batch: &mut Batch, text: &str) {
    let event = |id, down| KeyEvent { id, vk: 0, down };
    for c in text.bytes() {
        let (scan, shift) = key_of(c);
        let id = KeyId::new(scan, false);
        if shift {
            batch.push(event(LEFT_SHIFT, true));
        }
        batch.extend([event(id, true), event(id, false)]);
        if shift {
            batch.push(event(LEFT_SHIFT, false));
        }
    }
}

/// The scan code that types `c`, and whether with Shift.
fn key_of(c: u8) -> (u16, bool) {
    const LETTERS: [u16; 26] = [
        0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18,
        0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C,
    ];
    match c {
        b'a'..=b'z' => (LETTERS[usize::from(c - b'a')], false),
        b'1'..=b'9' => (u16::from(c - b'1') + 0x02, false),
        b'0' => (0x0B, false),
        b'-' => (0x0C, false),
        b':' => (0x27, true),
        b' ' => (0x39, false),
        b'\n' => (0x1C, false),
        _ => unreachable!("not in the report: {c}"),
    }
}
