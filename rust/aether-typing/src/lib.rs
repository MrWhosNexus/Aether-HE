//! The makes-sense keyboard's jobs on the PC. The decisions are the vendored C, unmodified
//! (`third_party/makes_sense/`); this crate is what `firmware/qmk/ms_qmk.c` is on the keyboard.
//!
//! This crate declares the C functions but does not compile them: the final binary links exactly one build of
//! the core (`aether-typing-c` for the real model, `aether-typing-scripted` for the tests' scripted one).
//! Windows only.
#![cfg(windows)]

pub mod engine;
pub mod focus;
pub mod keys;
pub mod typist;

mod keys_in;
mod lights;
mod mode;
mod options;
mod output;
mod stats;

pub mod win_focus;
pub mod win_hook;
pub mod win_host;
pub mod win_send;

pub use engine::{Engine, Mode, Out, Verdict};
pub use keys::{
    Batch, Computer, FieldId, FieldKind, Focus, KeyEvent, KeyId, Led, LightPlan, Mods, Origin, Reaction,
};
pub use mode::{STATS_KEY, TOGGLE_KEY};
pub use options::TypingOptions;
pub use output::send_string;
pub use typist::Typist;
