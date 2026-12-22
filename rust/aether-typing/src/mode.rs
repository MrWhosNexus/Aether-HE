//! `MS_TOGG` and the codes that stand for the keyboard's own two keys. Task 4.
//!
//! The Win60 handles Fn itself and never sends it, so the app writes two Fn-layer keys that send F13 (toggle) and
//! F14 (stats): `aether_device::fn_patch`. Upstream has the toggle on Fn + Space; the WIN 60 HE's firmware owns
//! Fn + Space (cmd 14 lists it, the vendor's driver calls it "not remappable"), so the toggle is on the nearest key
//! the firmware leaves free, Fn + B, unless a firmware frees Space. Either way the computer sees F13.

use crate::{Batch, Computer, KeyId, Mode, Typist};

/// What the hook sees for the toggle key (`MS_TOGG`): F13, HID usage 0x68, set-1 scan code 0x64 (not extended),
/// as Windows' HID-to-scan-code table maps it.
pub const TOGGLE_KEY: KeyId = KeyId::new(0x64, false);
/// What the hook sees for Fn + Y (`MS_STAT`): F14, HID usage 0x69, scan code 0x65.
pub const STATS_KEY: KeyId = KeyId::new(0x65, false);

impl Typist {
    /// Ghost text, then Tab-only, then off: the `MS_TOGG` branch of `ms_qmk_key`. The bookkeeping before that
    /// branch (the held-key check, `last_key`, `last_press`, `last_down`) is the key handler's: call this from it
    /// for a press of [`TOGGLE_KEY`], or directly for a cycle asked from elsewhere (the tray).
    pub fn toggle(&mut self, now: u32, pc: &dyn Computer) -> Batch {
        let next = self.engine.as_ref().map(|engine| match engine.mode() {
            Mode::GhostText => Mode::TabOnly,
            Mode::TabOnly => Mode::Off,
            Mode::Off => Mode::GhostText,
        });
        self.switch_to(next, now, pc)
    }

    /// Choose a mode outright (settings, tray), with the same drain and flash as `toggle`.
    pub fn choose_mode(&mut self, mode: Mode, now: u32, pc: &dyn Computer) -> Batch {
        self.switch_to(self.engine.is_some().then_some(mode), now, pc)
    }

    /// When the last toggle or choice was made (Task 5's `lights` may clear it once
    /// `TOGGLE_FLASH_MS` has passed).
    pub fn toggled_at(&self) -> Option<u32> {
        self.toggled_at
    }

    /// `if (ready) { kb_set_mode(..); drain(); } toggled = true, toggled_at = now;`
    fn switch_to(&mut self, mode: Option<Mode>, now: u32, pc: &dyn Computer) -> Batch {
        let mut batch = Batch::new();
        if let (Some(mode), Some(engine)) = (mode, self.engine.as_mut()) {
            engine.set_mode(mode);
            batch = self.drain(pc); // a suggestion shown in the mode before is removed
        }
        self.toggled_at = Some(now);
        batch
    }
}
