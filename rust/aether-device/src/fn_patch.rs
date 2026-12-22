//! The typing assist's two Fn-layer keys: Fn + Space (`MS_TOGG`) and Fn + Y (`MS_STAT`) on the upstream keyboard.
//! Fn never reaches the computer, so the board itself has to send something the computer can see: F13 for the
//! toggle and F14 for the stats line, written into the Fn layer (cmd 24 layer 2) at those two keys only.
//!
//! The firmware owns some Fn keys outright (cmd 14): the vendor's driver marks them "not remappable" and never
//! writes them, and on the WIN 60 HE Space is one of them. Such a key is never patched; [`TypingKeys::candidates`]
//! then offers the nearest free key (Fn + B, above the Space bar). A key the user has bound on the Fn layer is
//! never overwritten either. Both refusals happen before anything is written.
//!
//! Every patch is undone exactly from an [`FnPatchRecord`], which the app keeps on disk from before the first
//! write until the restore succeeds.

use crate::driver::DriverError;
use crate::keymap::KeyMap;
use aether_protocol as proto;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Design codes (see [`crate::keymap::DESIGN_CODES`]).
pub const UPSTREAM_TOGGLE_CODE: &str = "Space";
/// The nearest key the firmware leaves free when it owns Fn + Space: directly above the Space bar.
pub const NEAREST_TOGGLE_CODE: &str = "B";
pub const STATS_CODE: &str = "Y";

/// What the toggle and the stats keys send: F13 and F14.
pub const TOGGLE_HID: u8 = proto::HID_F13;
pub const STATS_HID: u8 = proto::HID_F14;

pub const FN_PATCH_RECORD_VERSION: u32 = 1;
/// Keys per layer image.
const KEYS: usize = proto::KEYMAP_TABLE_BYTES / 4;

/// One Fn-layer key and the plain key it should send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FnBinding {
    /// Device key index (row * 22 + col).
    pub index: usize,
    pub hid: u8,
}

/// The two keys the typing assist wants on the Fn layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypingKeys {
    pub toggle: FnBinding,
    pub stats: FnBinding,
}

impl TypingKeys {
    /// Fn + `toggle_code` sends F13 and Fn + Y sends F14, on the board `km` describes.
    pub fn on(km: &KeyMap, toggle_code: &str) -> Option<Self> {
        let index = |code: &str| km.index_of_code.get(code).copied();
        Some(Self {
            toggle: FnBinding { index: index(toggle_code)?, hid: TOGGLE_HID },
            stats: FnBinding { index: index(STATS_CODE)?, hid: STATS_HID },
        })
    }

    /// Upstream's Fn + Space first, then the nearest key, Fn + B. Try them in order; move on only when the
    /// previous one was refused before any write ([`FnPatchError::wrote`] is false).
    pub fn candidates(km: &KeyMap) -> Vec<Self> {
        [UPSTREAM_TOGGLE_CODE, NEAREST_TOGGLE_CODE]
            .into_iter()
            .filter_map(|code| Self::on(km, code))
            .collect()
    }

    pub fn bindings(&self) -> [FnBinding; 2] {
        [self.toggle, self.stats]
    }
}

/// One patched Fn-layer entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FnPatchEntry {
    pub index: usize,
    /// What the Fn layer held here before the patch (all zero: the firmware's default).
    pub original: [u8; 4],
    /// What the patch writes here.
    pub patched: [u8; 4],
    /// The entry already held `patched` and nothing said what was there before, so `original` is the firmware
    /// default, assumed rather than read.
    #[serde(default)]
    pub assumed: bool,
}

/// Everything needed to undo the patch byte for byte. Serialise it (serde) and keep it on disk from before the
/// first write until a restore succeeds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FnPatchRecord {
    pub version: u32,
    pub entries: Vec<FnPatchEntry>,
}

impl FnPatchRecord {
    /// The key indices the record covers.
    pub fn indices(&self) -> Vec<usize> {
        self.entries.iter().map(|e| e.index).collect()
    }

    /// A record read back from disk is checked before it can drive a write.
    pub(crate) fn check(&self) -> Result<(), FnPatchError> {
        if self.version != FN_PATCH_RECORD_VERSION {
            return Err(FnPatchError::Invalid(format!("unknown record version {}", self.version)));
        }
        if self.entries.is_empty() || self.entries.len() > 2 {
            return Err(FnPatchError::Invalid(format!("{} entries", self.entries.len())));
        }
        let mut seen = std::collections::BTreeSet::new();
        for e in &self.entries {
            if e.index >= KEYS || !seen.insert(e.index) {
                return Err(FnPatchError::Invalid(format!("key index {} out of range or repeated", e.index)));
            }
            if e.original == e.patched {
                return Err(FnPatchError::Invalid(format!("key {}: nothing to undo", e.index)));
            }
        }
        Ok(())
    }
}

/// Why a patch or restore did not complete. [`FnPatchError::wrote`] says whether the board may have changed.
#[derive(Debug)]
pub enum FnPatchError {
    /// This board has no typing keys.
    Unsupported,
    /// Bad keys or a bad record. Nothing written.
    Invalid(String),
    /// A table the change depends on could not be read whole. Nothing written.
    Unreadable(String),
    /// The firmware owns this key's Fn function (cmd 14). Nothing written.
    FirmwareOwned { index: usize },
    /// The user has something on Fn + this key. Nothing written.
    UserBound { index: usize, entry: [u8; 4] },
    /// Restore: the entry is neither the patch nor the original (changed since). Nothing written.
    Changed { index: usize, entry: [u8; 4] },
    /// The record could not be saved. Nothing written.
    NotPersisted(String),
    /// Writing failed part way: the board may hold either layer half written. Keep the record and retry.
    Write(DriverError),
    /// Everything was written but the Fn layer did not read back as written. Keep the record.
    Unverified(String),
}

impl FnPatchError {
    /// Whether anything may have reached the board.
    pub fn wrote(&self) -> bool {
        matches!(self, Self::Write(_) | Self::Unverified(_))
    }
}

impl fmt::Display for FnPatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str("this keyboard has no typing keys"),
            Self::Invalid(m) => write!(f, "typing keys: {m}"),
            Self::Unreadable(m) => write!(f, "could not read {m}; nothing was written"),
            Self::FirmwareOwned { index } => {
                write!(f, "the keyboard's firmware owns Fn + key {index}; nothing was written")
            }
            Self::UserBound { index, entry } => write!(
                f,
                "Fn + key {index} already does something ({}); nothing was written",
                hex(entry)
            ),
            Self::Changed { index, entry } => write!(
                f,
                "Fn + key {index} was changed since the typing keys were set ({}); nothing was written",
                hex(entry)
            ),
            Self::NotPersisted(m) => write!(f, "could not save the restore record ({m}); nothing was written"),
            Self::Write(e) => write!(f, "writing the key layers failed part way: {e}"),
            Self::Unverified(m) => write!(f, "the Fn layer did not read back as written: {m}"),
        }
    }
}

impl std::error::Error for FnPatchError {}

fn hex(entry: &[u8; 4]) -> String {
    entry.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}

/// Two different keys of this board, sending two different non-zero usages.
pub(crate) fn check_keys(keys: &TypingKeys, known_keys: &dyn Fn(usize) -> bool) -> Result<(), FnPatchError> {
    let [a, b] = keys.bindings();
    if a.index == b.index || a.hid == b.hid {
        return Err(FnPatchError::Invalid("the two keys must differ".into()));
    }
    for binding in [a, b] {
        if binding.index >= KEYS || !known_keys(binding.index) || binding.hid == 0 {
            return Err(FnPatchError::Invalid(format!(
                "key {} / usage {:#04x} is not a key of this board",
                binding.index, binding.hid
            )));
        }
    }
    Ok(())
}

/// Check `keys` against the board's Fn layer and the keys its firmware owns, and say what the patch would change.
/// `previous` is a record still on disk from an earlier patch: its originals stand for entries that already hold
/// the patch.
pub(crate) fn plan(
    keys: &TypingKeys,
    known_keys: &dyn Fn(usize) -> bool,
    firmware_owned: &std::collections::BTreeSet<usize>,
    fn_layer: &[u8],
    previous: Option<&FnPatchRecord>,
) -> Result<FnPatchRecord, FnPatchError> {
    check_keys(keys, known_keys)?;
    let mut entries = Vec::new();
    for binding in keys.bindings() {
        if firmware_owned.contains(&binding.index) {
            return Err(FnPatchError::FirmwareOwned { index: binding.index });
        }
        let patched = proto::plain_keymap_entry(binding.hid);
        let entry = proto::keymap_entry(fn_layer, binding.index)
            .ok_or_else(|| FnPatchError::Unreadable("the Fn layer (short table)".into()))?;
        let (original, assumed) = if entry == patched {
            match previous.and_then(|r| r.entries.iter().find(|e| e.index == binding.index && e.patched == patched))
            {
                Some(e) => (e.original, e.assumed),
                None => ([0; 4], true),
            }
        } else if entry == [0; 4] {
            (entry, false)
        } else {
            return Err(FnPatchError::UserBound { index: binding.index, entry });
        };
        entries.push(FnPatchEntry { index: binding.index, original, patched, assumed });
    }
    Ok(FnPatchRecord { version: FN_PATCH_RECORD_VERSION, entries })
}

/// `fn_layer` with each entry set to `pick(entry)`.
pub(crate) fn patched_layer(fn_layer: &[u8], record: &FnPatchRecord, pick: impl Fn(&FnPatchEntry) -> [u8; 4])
    -> Vec<u8> {
    let mut t = fn_layer.to_vec();
    t.resize(proto::KEYMAP_TABLE_BYTES, 0);
    for e in &record.entries {
        t[e.index * 4..e.index * 4 + 4].copy_from_slice(&pick(e));
    }
    t
}
