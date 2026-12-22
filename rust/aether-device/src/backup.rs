//! The original-state backup, driver side: what a board can read back ([`DeviceState`]), the hash that
//! protects a stored copy, and the reports of a capture or a restore.
//!
//! A [`DeviceState`] is a set of named byte tables ("keymap.base", "macro.3", "trigger", ...) exactly as the
//! board reported them, plus a list of what the board cannot read back at all. It is plain data: the driver
//! fills it in ([`crate::Driver::capture_state`]) and writes it back ([`crate::Driver::restore_state`]); the
//! app decides where it is stored. Contents can include macro text and key bindings: they are never logged.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;

pub const STATE_VERSION: u32 = 1;

/// One table, exactly as read. Serialised as a lowercase hex string.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct StateTable(pub Vec<u8>);

impl Serialize for StateTable {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&to_hex(&self.0))
    }
}

impl<'de> Deserialize<'de> for StateTable {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        from_hex(&text).map(StateTable).ok_or_else(|| serde::de::Error::custom("not a hex string"))
    }
}

pub fn to_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 15) as usize] as char);
    }
    out
}

pub fn from_hex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 || !text.is_ascii() {
        return None;
    }
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    text.as_bytes().chunks(2).map(|p| Some(digit(p[0])? << 4 | digit(p[1])?)).collect()
}

/// Everything one board could read back at one moment.
///
/// The hash of a stored copy is taken over this struct's JSON, so ANY change to its fields (or to the table
/// encodings) must bump [`STATE_VERSION`] and keep reading the old version; `golden_hash_pins_the_format`
/// fails when the serialised form changes by accident.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceState {
    pub version: u32,
    /// The driver's name (a state is only ever written back to the same kind of board).
    pub driver: String,
    /// Firmware string and build date as the board reported them (informational; `None` = no answer).
    pub firmware: Option<String>,
    pub build: Option<String>,
    /// Table name -> bytes. A `BTreeMap`, so the serialised form (and its hash) is stable.
    pub tables: BTreeMap<String, StateTable>,
    /// What this board cannot read back at all (lighting mode, SOCD, poll rate, ...), in plain words. A
    /// restore never touches these and says so.
    pub not_readable: Vec<String>,
}

impl DeviceState {
    pub fn new(driver: &str) -> Self {
        Self {
            version: STATE_VERSION,
            driver: driver.to_string(),
            firmware: None,
            build: None,
            tables: BTreeMap::new(),
            not_readable: Vec::new(),
        }
    }

    pub fn table(&self, name: &str) -> Option<&[u8]> {
        self.tables.get(name).map(|t| t.0.as_slice())
    }

    pub fn put(&mut self, name: impl Into<String>, bytes: Vec<u8>) {
        self.tables.insert(name.into(), StateTable(bytes));
    }

    /// Names of the tables whose bytes differ between the two states (a table only one has counts as differing).
    pub fn differing(&self, other: &DeviceState) -> Vec<String> {
        let mut names: Vec<&String> = self.tables.keys().chain(other.tables.keys()).collect();
        names.sort();
        names.dedup();
        names
            .into_iter()
            .filter(|n| self.tables.get(*n) != other.tables.get(*n))
            .cloned()
            .collect()
    }

    /// SHA-256 (hex) over the canonical JSON of the whole state.
    pub fn hash(&self) -> String {
        let bytes = serde_json::to_vec(self).expect("a DeviceState always serialises");
        to_hex(&Sha256::digest(&bytes))
    }
}

/// Why a state could not be captured. Nothing was written to the board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureError {
    /// This board has no capture.
    Unsupported,
    /// A table could not be read whole (dropped page, no answer, short reply). `what` names it in plain words.
    Incomplete { what: String },
    /// The link failed.
    Failed(String),
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str("this keyboard cannot save its original state"),
            Self::Incomplete { what } => write!(f, "could not read {what} completely"),
            Self::Failed(m) => write!(f, "reading the keyboard failed: {m}"),
        }
    }
}

impl std::error::Error for CaptureError {}

/// Why a restore did not start. Nothing was written (a restore that fails after its first write is a
/// [`RestoreReport`] with `failed` entries instead).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreError {
    Unsupported,
    /// The state is not for this board, or is missing a table, or a table has the wrong size.
    Invalid(String),
    /// The safety copy of the present state could not be read whole.
    Capture(CaptureError),
    /// The safety copy could not be saved, so nothing was written.
    NotPersisted(String),
}

impl fmt::Display for RestoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str("this keyboard cannot be restored to its original state"),
            Self::Invalid(m) => write!(f, "the backup cannot be used: {m}"),
            Self::Capture(e) => write!(f, "{e}; nothing was written"),
            Self::NotPersisted(m) => write!(f, "could not save the safety copy ({m}); nothing was written"),
        }
    }
}

impl std::error::Error for RestoreError {}

/// One table a restore could not put back, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableFailure {
    pub table: String,
    pub reason: String,
}

/// What a restore did, table by table. [`RestoreReport::complete`] is the only "everything is back" answer.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RestoreReport {
    /// Written, then read back and found equal to the backup.
    pub restored: Vec<String>,
    /// Already equal to the backup: not written.
    pub unchanged: Vec<String>,
    /// Written (or tried) but not confirmed, or not attempted. These are NOT restored.
    pub failed: Vec<TableFailure>,
    /// Things the user should know that are not failures (a never-written macro slot restored as unused, a
    /// different firmware).
    pub notes: Vec<String>,
    /// What the board cannot read back, so no restore can cover (copied from the backup).
    pub not_restorable: Vec<String>,
}

impl RestoreReport {
    pub fn complete(&self) -> bool {
        self.failed.is_empty()
    }

    /// Whether any table was written (the board may differ from the safety copy).
    pub fn wrote(&self) -> bool {
        !self.restored.is_empty() || self.failed.iter().any(|f| !f.reason.starts_with("not attempted"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> DeviceState {
        let mut s = DeviceState::new("Aula WIN60 HE");
        s.put("keymap.base", vec![0, 4, 0, 0]);
        s.put("macro.0", vec![0xFF; 4]);
        s.not_readable.push("lighting".into());
        s
    }

    #[test]
    fn hex_round_trips_and_rejects_garbage() {
        assert_eq!(from_hex(&to_hex(&[0, 1, 0xAB, 0xFF])), Some(vec![0, 1, 0xAB, 0xFF]));
        assert_eq!(from_hex("abc"), None);
        assert_eq!(from_hex("zz"), None);
        assert_eq!(from_hex("é"), None);
    }

    #[test]
    fn state_round_trips_through_json_with_a_stable_hash() {
        let s = sample();
        let text = serde_json::to_string(&s).unwrap();
        let back: DeviceState = serde_json::from_str(&text).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.hash(), s.hash());
        assert_eq!(s.hash().len(), 64);
        let mut other = s.clone();
        other.put("keymap.base", vec![0, 5, 0, 0]);
        assert_ne!(other.hash(), s.hash());
    }

    #[test]
    fn golden_hash_pins_the_format() {
        // If this fails you changed the stored format: bump STATE_VERSION, migrate, then update the constant.
        assert_eq!(
            sample().hash(),
            "d19ed8c903311042c44f3700aa2318146f37f0e2cf9222819757dc14a313ef66",
            "{}", serde_json::to_string(&sample()).unwrap()
        );
    }

    #[test]
    fn differing_names_changed_added_and_missing_tables() {
        let a = sample();
        let mut b = sample();
        b.put("keymap.base", vec![1]);
        b.put("switch", vec![1]);
        b.tables.remove("macro.0");
        assert_eq!(a.differing(&b), vec!["keymap.base", "macro.0", "switch"]);
        assert!(a.differing(&a).is_empty());
    }

    #[test]
    fn report_completeness() {
        let mut r = RestoreReport::default();
        assert!(r.complete() && !r.wrote());
        r.restored.push("switch".into());
        assert!(r.complete() && r.wrote());
        r.failed.push(TableFailure { table: "trigger".into(), reason: "not attempted: link lost".into() });
        assert!(!r.complete());
    }
}
