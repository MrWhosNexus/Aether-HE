//! Port of effects.py + the DSP half of music.py: a pure per-key frame
//! renderer ([`Renderer`]) and a threaded, paced wrapper ([`Engine`]).
//!

pub mod color;
pub mod engine;
pub mod music;
pub mod overlays;
pub mod rng;

mod gens;
mod renderer;

pub use color::Rgb;
pub use engine::{now_s, ActuationSource, CalibratedSource, DepthSource, Engine, MusicPowerHook, OverlayHook, SendFn};
pub use music::{MusicAnalyser, MusicShared, MusicSnapshot};
pub use renderer::{Inputs, KeyPos, Renderer, ZoneSpec, FPS, MAX_PARTICLES, PRESS_REACTIVE};
pub use rng::Rng;
