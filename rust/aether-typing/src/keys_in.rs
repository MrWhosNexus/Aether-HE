//! `ms_qmk_key`, `typed_char` and `repeated` (`firmware/qmk/ms_qmk.c`). Task 2.
//!
//! QMK keycodes name positions on a US layout, so keys are matched here by scan code. Where the computer does
//! something the keyboard never had to deal with, the comment starts "PC:".

use crate::typist::{HELD_MS, REPEAT_GAP_MS};
use crate::{
    Batch, Computer, Engine, KeyEvent, KeyId, Origin, Reaction, Typist, Verdict, STATS_KEY, TOGGLE_KEY, Mode,
};

const BACKSPACE: KeyId = KeyId::new(0x0E, false); // KC_BSPC
const TAB: KeyId = KeyId::new(0x0F, false); // KC_TAB
/// `KC_ENT`. The numpad's Enter is the extended key with this scan code: `KC_PENT`, any other key.
const ENTER: KeyId = KeyId::new(0x1C, false);

/// `KC_LSFT` or `KC_RSFT`.
fn is_shift(key: KeyId) -> bool {
    // PC: Windows reports the right Shift to a low-level hook with the extended flag set.
    key == KeyId::new(0x2A, false) || key.scan == 0x36
}

impl Typist {
    /// `typed_char`: the character the key at this position types, if it is one the keyboard reads.
    pub fn typed_char(key: KeyId, shift: bool) -> Option<u8> {
        // The extended keys that share a scan code with these (numpad /) are not them.
        if key.extended {
            return None;
        }
        // One row of neighbouring scan codes: the characters without Shift, then with it.
        let (first, plain, shifted): (u16, &[u8], &[u8]) = match key.scan {
            0x02..=0x0D => (0x02, b"1234567890-=", b"!@#$%^&*()_+"),
            0x10..=0x1B => (0x10, b"qwertyuiop[]", b"QWERTYUIOP{}"),
            0x1E..=0x29 => (0x1E, b"asdfghjkl;'`", b"ASDFGHJKL:\"~"),
            0x2B..=0x35 => (0x2B, b"\\zxcvbnm,./", b"|ZXCVBNM<>?"),
            0x39 => (0x39, b" ", b" "),
            _ => return None,
        };
        let row = if shift { shifted } else { plain };
        row.get(usize::from(key.scan - first)).copied()
    }

    /// `ms_qmk_key`: one key event the hook saw, at `now` milliseconds.
    pub fn key(
        &mut self,
        event: KeyEvent,
        origin: Origin,
        now: u32,
        pc: &dyn Computer,
    ) -> Reaction {
        // PC: injected input, ours or another program's, never went through the keyboard.
        if origin != Origin::Physical {
            return Reaction::default();
        }
        let key = event.id;
        let ours = key == TOGGLE_KEY || key == STATS_KEY;
        if !event.down {
            if self.last_key == Some(key) && self.last_down {
                self.last_down = false;
                self.forget_if_repeated(now);
            }
            self.down.remove(&key);
            // PC: the computer never saw a swallowed press go down, so it does not see it come up.
            let swallowed = self.swallowed.remove(&key);
            // Nothing is drained here, as upstream: what this queued goes out with the next `work` or key.
            return Reaction {
                swallow: ours || swallowed,
                send: Batch::new(),
            };
        }

        // PC: the computer makes auto-repeat, not the keyboard. Another down for the key it is repeating is not a
        // press: it goes where the press went and the core does not hear of it. The computer repeats only the last
        // key pressed, so any other second down means a release went unseen, and it is a press.
        let repeat = !self.down.insert(key)
            && self.last_key == Some(key)
            && now.wrapping_sub(self.last_seen) <= REPEAT_GAP_MS;
        self.last_seen = now;
        if repeat {
            let swallow = self.swallowed.contains(&key);
            // PC: a repeat the computer received has put text on screen, even one sooner than HELD_MS.
            if !swallow {
                self.host_repeated = true;
            }
            return Reaction {
                swallow,
                send: Batch::new(),
            };
        }
        self.swallowed.remove(&key);

        if self.last_down {
            self.forget_if_repeated(now);
        }
        (self.last_key, self.last_press, self.last_down) = (Some(key), now, true);
        self.host_repeated = false;
        if key == TOGGLE_KEY {
            let send = self.toggle(now, pc);
            return self.keep(key, send);
        }
        if key == STATS_KEY {
            let send = if self.engine.is_some() {
                self.type_stats(pc)
            } else {
                Batch::new()
            };
            return self.keep(key, send);
        }
        let Some(engine) = self.engine.as_mut().filter(|engine| engine.enabled()) else {
            return Reaction::default();
        };
        // Part of typing. (`IS_QK_MOMENTARY`, the Fn key, is handled inside the Win60 and never reaches the PC.)
        if is_shift(key) {
            return Reaction::default();
        }
        let mods = pc.mods();
        let verdict = if key == ENTER {
            let modified = mods.beyond_shift();
            let enter = |engine: &mut Engine| {
                if modified {
                    engine.key_enter_modified(now)
                } else {
                    engine.key_enter(now)
                }
            };
            let first = enter(engine);
            if !self.options.guard && first == Verdict::Swallow {
                // Deliberate difference from upstream: with the guard off the held Enter is sent. The core treats a
                // second Enter within its hold window as "send anyway" and passes it, leaving the state of a sent
                // message (the C is untouched). Both calls share `now`, so the window is always open.
                enter(engine)
            } else {
                first
            }
        } else if mods.beyond_shift() || pc.caps_lock() {
            engine.key_other(now) // a shortcut, or text the keyboard cannot follow
        } else if key == BACKSPACE {
            engine.key_backspace(now)
        } else if key == TAB {
            // Shift+Tab is the computer's (moving back through fields), never an accept.
            if mods.shift() {
                engine.key_other(now)
            } else {
                engine.key_tab(now)
            }
        } else {
            match Self::typed_char(key, mods.shift()) {
                Some(c) => engine.key_char(c, now),
                None => engine.key_other(now),
            }
        };
        // Before the key itself: Enter must not land before the suggestion it removes.
        let mut send = self.drain(pc);
        match verdict {
            Verdict::Swallow => self.keep(key, send),
            Verdict::Pass if send.is_empty() => Reaction::default(),
            Verdict::Pass => {
                // PC: a key let through here could reach the computer before what is sent from the hook, so it is
                // held back and sent again as the last event. The computer does get it: its repeats and release
                // pass, so it is not in `swallowed`.
                send.push(event);
                Reaction {
                    swallow: true,
                    send,
                }
            }
        }
    }

    /// The hook is coming out (or going back in): keys go unseen, so forget which are down, the line and the message
    /// typed so far, without typing anything.
    pub fn reset_keys(&mut self, now: u32) {
        self.down.clear();
        self.swallowed.clear();
        self.last_key = None;
        self.last_down = false;
        self.host_repeated = false;
        if let Some(engine) = self.engine.as_mut() {
            engine.key_other(now);
            // Only the core's Off forgets the message: nothing typed outlives the hook.
            let mode = engine.mode();
            engine.set_mode(Mode::Off);
            engine.set_mode(mode);
            // Removing a shown suggestion, or anything else still queued, must not reach the screen.
            while engine.output().is_some() {}
        }
    }

    /// Keep this press from the computer, and with it the key's repeats and release.
    fn keep(&mut self, key: KeyId, send: Batch) -> Reaction {
        self.swallowed.insert(key);
        Reaction {
            swallow: true,
            send,
        }
    }

    /// `ready && repeated()`: then `kb_key_other`.
    fn forget_if_repeated(&mut self, now: u32) {
        if self.repeated(now) {
            if let Some(engine) = self.engine.as_mut() {
                engine.key_other(now);
            }
        }
    }

    /// `repeated`: the last key puts text on screen (or takes it off) and the computer has been repeating it.
    fn repeated(&self, now: u32) -> bool {
        self.last_key.is_some_and(|key| {
            (Self::typed_char(key, false).is_some() || key == BACKSPACE)
                // PC: `host_repeated` is a computer set to repeat sooner than HELD_MS.
                && (now.wrapping_sub(self.last_press) > HELD_MS || self.host_repeated)
        })
    }
}
