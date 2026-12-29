//! The real build of the core: `build.rs` compiles third_party/makes_sense/ with the real model engine, and this
//! embeds the packed model, word list and guard the upstream firmware loads. A binary or test has to use something
//! from this crate, or the C is not linked into it. Windows and macOS.
#![cfg(any(windows, target_os = "macos"))]

pub use aether_typing::Engine;

/// The packed student model (`student.bin`).
pub static MODEL: &[u8] = include_bytes!("../../../third_party/makes_sense/packed/model.bin");
/// The packed word list.
pub static WORDS: &[u8] = include_bytes!("../../../third_party/makes_sense/packed/words.bin");
/// The packed guard classifier.
pub static GUARD: &[u8] = include_bytes!("../../../third_party/makes_sense/packed/guard.bin");

/// The keyboard with the real model, in ghost-text mode. See [`Engine::open`].
pub fn open() -> Option<Engine> {
    let mut engine = Engine::open(MODEL, WORDS, GUARD)?;
    engine.set_scrubber(scrub);
    Some(engine)
}

extern "C" {
    fn kb_scrub();
    fn ms_scrub();
    fn kb_residue(needle: *const u8, length: usize) -> bool;
    fn ms_scrubbed() -> bool;
}

/// Erase what the core has forgotten. Only the `Engine` calls it, so the core is open and on this thread.
fn scrub() {
    // SAFETY: see above; both only write the core's own static buffers.
    unsafe {
        kb_scrub();
        ms_scrub();
    }
}

/// For tests: whether one of the core's text buffers holds `needle`. Call only on the thread of the `Engine`, or
/// after it is dropped with no other one open.
#[doc(hidden)]
pub fn residue(needle: &[u8]) -> bool {
    // SAFETY: reads the core's static buffers and `needle` only.
    unsafe { kb_residue(needle.as_ptr(), needle.len()) }
}

/// For tests, as [`residue`]: whether the model's cache is all zeros.
#[doc(hidden)]
pub fn model_cache_is_clear() -> bool {
    // SAFETY: reads the model's static arrays only.
    unsafe { ms_scrubbed() }
}
