//! The options Aether adds to upstream's typing assist. Upstream has no runtime settings but the mode; every
//! option here defaults to exactly upstream's behaviour.

/// Which parts of the lights and the Enter guard are on. All on is upstream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypingOptions {
    /// The likeliest-letter lights (and the dark letters around them) and the cyan Tab light.
    pub light_suggestions: bool,
    /// The red Enter light while a message is held at Enter.
    pub light_guard: bool,
    /// The 600 ms green / blue / red flash after a mode change.
    pub light_flash: bool,
    /// The Enter guard: a message with a secret, or an abusive one, is held at Enter once.
    pub guard: bool,
}

impl Default for TypingOptions {
    fn default() -> Self {
        Self {
            light_suggestions: true,
            light_guard: true,
            light_flash: true,
            guard: true,
        }
    }
}
