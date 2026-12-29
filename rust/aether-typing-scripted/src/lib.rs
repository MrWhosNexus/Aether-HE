//! Dev only: the makes-sense core built with upstream's scripted model (`fake_model.c`) instead of the trained one,
//! so the tests can check what the keyboard does with an answer, not what a model would answer. Nothing depends on
//! this crate; its tests run upstream's `tests/test_keyboard.py` against `aether-typing`.
//!
//! A binary or test has to use something from this crate, or the C is not linked into it. Windows and macOS.
#![cfg(any(windows, target_os = "macos"))]

pub use aether_typing::Engine;

/// What upstream passes as the packed model for the scripted engine: nothing (`b""`). The wrapper wants a header's
/// worth of bytes before it will call the C, and the scripted `ms_open` ignores them.
pub static NO_MODEL: [u8; 16] = [0; 16];

/// `kb_open` with the scripted model and this packed word list and guard. Waits while another thread has an
/// `Engine`; see [`Engine::open`].
pub fn open(words: &'static [u8], guard: &'static [u8]) -> Option<Engine> {
    Engine::open(&NO_MODEL, words, guard)
}
