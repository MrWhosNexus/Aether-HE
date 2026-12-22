//! Device layer for Aether HE: key map, HID link + interface pick, and the
//! WIN60 HE driver. Automated tests use `link::MockLink` only; nothing here
//! opens a real device unless the app calls `session::open_board`.

mod common;
pub mod fn_patch;
pub mod backup;
pub mod driver;
#[cfg(any(test, feature = "testkit"))]
pub mod fake_board;
pub mod guarded;
pub mod keymap;
pub mod link;
pub mod live;
pub mod magnet;
pub mod mini60;
pub mod win60;

#[cfg(feature = "hid")]
pub mod session;

pub use keymap::KeyMap;
pub use link::{InterfaceInfo, Link, MockLink};
pub use driver::{CalibFrame, DResult, Driver, DriverError, Inert, KeymapCtx, SocdKeyPair, SocdPair,
                 TriggerDetail};
pub use live::{CalibStatus, CalibrationReader, LiveReader, LiveState};
pub use fn_patch::{FnBinding, FnPatchEntry, FnPatchError, FnPatchRecord, TypingKeys};
pub use magnet::Magnet;
pub use mini60::Mini60;
pub use win60::{LightRange, TriggerCfg, Win60};
