//! The makes-sense keyboard's jobs on the computer. The decisions are the vendored C, unmodified
//! (`third_party/makes_sense/`); this crate is what `firmware/qmk/ms_qmk.c` is on the keyboard.
//!
//! This crate declares the C functions but does not compile them: the final binary links exactly one build of
//! the core (`aether-typing-c` for the real model, `aether-typing-scripted` for the tests' scripted one).
//! Windows and macOS.
#![cfg(any(windows, target_os = "macos"))]

pub mod engine;
pub mod focus;
pub mod host;
pub mod keys;
pub mod typist;

mod keys_in;
mod lights;
mod mode;
mod options;
mod output;
mod stats;

#[cfg(windows)]
pub mod win_focus;
#[cfg(windows)]
pub mod win_hook;
#[cfg(windows)]
pub mod win_host;
#[cfg(windows)]
pub mod win_send;

#[cfg(target_os = "macos")]
pub mod mac_focus;
#[cfg(target_os = "macos")]
mod mac_hook;
#[cfg(target_os = "macos")]
pub mod mac_host;
#[cfg(target_os = "macos")]
pub mod mac_keys;
#[cfg(target_os = "macos")]
mod mac_main;
#[cfg(target_os = "macos")]
pub mod mac_secret;
#[cfg(target_os = "macos")]
pub mod mac_send;
// Public for the tests only.
#[cfg(target_os = "macos")]
#[doc(hidden)]
pub mod mac_sys;

// For the tests.
#[cfg(target_os = "macos")]
#[doc(hidden)]
pub use mac_main::is_our_hotkey;

/// The thread of the computer this is built for: the same API on both.
#[cfg(target_os = "macos")]
pub use mac_host::TypingThread;
#[cfg(windows)]
pub use win_host::TypingThread;

pub use engine::{Engine, Mode, Out, Verdict};
pub use keys::{
    Batch, Computer, FieldId, FieldKind, Focus, KeyEvent, KeyId, Led, LightPlan, Mods, Origin, Reaction,
};
pub use mode::{STATS_KEY, TOGGLE_KEY};
pub use options::TypingOptions;
pub use output::send_string;
pub use typist::Typist;
