//! The keyboard's state: the statics of `ms_qmk.c`. Each job is an `impl Typist` block in its own file
//! (`keys_in`, `output`, `mode`, `lights`, `stats`).

use std::collections::BTreeSet;

use crate::{Engine, KeyId, TypingOptions};

/// `ms_qmk.c`: a key held longer than this puts repeated text on screen the keyboard never sees.
pub(crate) const HELD_MS: u32 = 300;
/// PC: a down for the last key pressed, this soon after its last down, is auto-repeat. Windows waits at most 1 s
/// before repeating; a release the hook never saw (lock screen, elevated window) must not count for ever.
pub(crate) const REPEAT_GAP_MS: u32 = 1500;
/// `ms_qmk.c`: how long the letters and Space show the mode Fn + Space chose.
pub(crate) const TOGGLE_FLASH_MS: u32 = 600;

pub struct Typist {
    /// `None` is `!ready`.
    pub(crate) engine: Option<Engine>,
    pub(crate) last_key: Option<KeyId>,
    pub(crate) last_press: u32,
    pub(crate) last_down: bool,
    /// When Fn + Space was last pressed, while its flash shows.
    pub(crate) toggled_at: Option<u32>,
    /// Keys down now: a second down for one of them is the computer's auto-repeat, not a press.
    pub(crate) down: BTreeSet<KeyId>,
    /// Keys whose press was kept from the computer: their repeats and release are kept too.
    pub(crate) swallowed: BTreeSet<KeyId>,
    /// The computer has repeated `last_key`.
    pub(crate) host_repeated: bool,
    /// The last down of `last_key`, repeats included.
    pub(crate) last_seen: u32,
    /// Aether's switches; the default is upstream.
    pub(crate) options: TypingOptions,
}

impl Typist {
    pub fn new(engine: Option<Engine>) -> Self {
        Self {
            engine,
            last_key: None,
            last_press: 0,
            last_down: false,
            toggled_at: None,
            down: BTreeSet::new(),
            swallowed: BTreeSet::new(),
            host_repeated: false,
            last_seen: 0,
            options: TypingOptions::default(),
        }
    }

    pub fn options(&self) -> TypingOptions {
        self.options
    }

    /// Takes effect with the next key and the next `lights`; nothing else about the line or the mode changes.
    pub fn set_options(&mut self, options: TypingOptions) {
        self.options = options;
    }

    pub fn engine(&self) -> Option<&Engine> {
        self.engine.as_ref()
    }

    pub fn engine_mut(&mut self) -> Option<&mut Engine> {
        self.engine.as_mut()
    }
}
