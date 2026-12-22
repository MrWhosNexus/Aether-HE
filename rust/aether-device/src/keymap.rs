//! Key index <-> name <-> design code <-> position. Port of
//! `device_state.KeyMap` (layout file `ui/keymap.json`, the vendor's
//! config/keys/<product>.json).

use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The 61 design codes of the Win60 UI, in physical order.
pub const DESIGN_CODES: [&str; 61] = [
    "Escape", "1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "Minus", "Equal", "Backspace",
    "Tab", "Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P", "Lbr", "Rbr", "Bsl",
    "Caps", "A", "S", "D", "F", "G", "H", "J", "K", "L", "Semi", "Quot", "Enter",
    "LShift", "Z", "X", "C", "V", "B", "N", "M", "Comma", "Dot", "Slash", "RShift",
    "LCtrl", "LWin", "LAlt", "Space", "RAlt", "Menu", "RCtrl", "Fn",
];

/// Web `KeyboardEvent.code` (the layout file's `code`) -> design code.
pub fn web_to_design(code: &str) -> Option<String> {
    let fixed: &[(&str, &str)] = &[
        ("Escape", "Escape"), ("Backquote", "Grave"), ("Minus", "Minus"), ("Equal", "Equal"),
        ("Backspace", "Backspace"), ("Tab", "Tab"), ("BracketLeft", "Lbr"),
        ("BracketRight", "Rbr"), ("Backslash", "Bsl"), ("CapsLock", "Caps"),
        ("Semicolon", "Semi"), ("Quote", "Quot"), ("Enter", "Enter"), ("ShiftLeft", "LShift"),
        ("Comma", "Comma"), ("Period", "Dot"), ("Slash", "Slash"), ("ShiftRight", "RShift"),
        ("ControlLeft", "LCtrl"), ("MetaLeft", "LWin"), ("AltLeft", "LAlt"), ("Space", "Space"),
        ("AltRight", "RAlt"), ("MetaRight", "RWin"), ("ContextMenu", "Menu"),
        ("ControlRight", "RCtrl"), ("KeyFn", "Fn"), ("Insert", "Ins"), ("Delete", "Del"),
        ("Home", "Home"), ("End", "End"), ("PageUp", "PgUp"), ("PageDown", "PgDn"),
        ("ArrowUp", "Up"), ("ArrowLeft", "Left"), ("ArrowDown", "Down"),
        ("ArrowRight", "Right"), ("IntlBackslash", "IntlBsl"), ("IntlRo", "IntlRo"),
        ("PrintScreen", "PrtSc"), ("ScrollLock", "ScrLk"), ("Pause", "Pause"),
    ];
    if let Some((_, d)) = fixed.iter().find(|(w, _)| *w == code) {
        return Some((*d).to_string());
    }
    if let Some(d) = code.strip_prefix("Digit") {
        if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() {
            return Some(d.to_string());
        }
    }
    if let Some(c) = code.strip_prefix("Key") {
        if c.len() == 1 && c.as_bytes()[0].is_ascii_uppercase() {
            return Some(c.to_string());
        }
    }
    if let Some(n) = code.strip_prefix('F') {
        if let Ok(n) = n.parse::<u32>() {
            if (1..=12).contains(&n) && code == format!("F{n}") {
                return Some(code.to_string());
            }
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    pub index: usize,
    pub name: String,
    pub code: String,
    pub hid: u32,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone)]
pub struct KeyMap {
    pub keys: Vec<Key>,
    pub layer_indices: BTreeSet<usize>,
    pub code_of_index: BTreeMap<usize, String>,
    pub index_of_code: HashMap<String, usize>,
}

#[derive(Deserialize)]
struct RawFile {
    keys: Vec<RawKey>,
}

#[derive(Deserialize)]
struct RawKey {
    index: StrOrNum,
    name: String,
    #[serde(default)]
    code: String,
    #[serde(rename = "hidCode", default)]
    hid_code: Option<StrOrNum>,
    #[serde(default)]
    x: Option<StrOrNum>,
    #[serde(default)]
    y: Option<StrOrNum>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StrOrNum {
    S(String),
    N(f64),
}

impl StrOrNum {
    fn as_f64(&self) -> Option<f64> {
        match self {
            Self::S(s) => s.trim().parse().ok(),
            Self::N(n) => Some(*n),
        }
    }
}

/// Upper bound on the layout file; the Python loader is also size-capped.
pub const MAX_KEYMAP_BYTES: usize = 256 * 1024;
const MAX_KEYS: usize = 22 * 8;

#[derive(Debug)]
pub struct KeymapError(pub String);

impl std::fmt::Display for KeymapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "keymap: {}", self.0)
    }
}
impl std::error::Error for KeymapError {}

impl KeyMap {
    pub fn from_json(text: &str) -> Result<Self, KeymapError> {
        if text.len() > MAX_KEYMAP_BYTES {
            return Err(KeymapError("file too large".into()));
        }
        let raw: RawFile =
            serde_json::from_str(text).map_err(|e| KeymapError(format!("invalid JSON: {e}")))?;
        if raw.keys.is_empty() || raw.keys.len() > MAX_KEYS {
            return Err(KeymapError(format!("{} keys", raw.keys.len())));
        }
        let mut keys = Vec::with_capacity(raw.keys.len());
        let mut seen = BTreeSet::new();
        for k in raw.keys {
            let index = k.index.as_f64().filter(|v| v.fract() == 0.0 && *v >= 0.0)
                .ok_or_else(|| KeymapError(format!("bad index for {}", k.name)))? as usize;
            if index >= MAX_KEYS || !seen.insert(index) {
                return Err(KeymapError(format!("index {index} out of range or duplicated")));
            }
            let hid = match &k.hid_code {
                // Python's int(s, 16) also accepts a 0x prefix ("0xfa" on Fn).
                Some(StrOrNum::S(s)) => u32::from_str_radix(
                    s.trim().trim_start_matches("0x").trim_start_matches("0X"), 16)
                    .map_err(|_| KeymapError(format!("bad hidCode for {}", k.name)))?,
                Some(StrOrNum::N(n)) => *n as u32,
                None => 0,
            };
            keys.push(Key {
                index,
                name: k.name,
                code: k.code,
                hid,
                x: k.x.and_then(|v| v.as_f64()).unwrap_or(0.0),
                y: k.y.and_then(|v| v.as_f64()).unwrap_or(0.0),
            });
        }
        let layer_indices = keys.iter().filter(|k| k.code == "KeyFn").map(|k| k.index).collect();

        // Design codes by each key's layout code; if any is unknown or
        // duplicated, the legacy positional pairing (row, then x).
        let mut code_of_index = BTreeMap::new();
        let mut by_code = BTreeMap::new();
        let mut ok = true;
        let mut used = BTreeSet::new();
        for k in &keys {
            match web_to_design(&k.code) {
                Some(d) if used.insert(d.clone()) => {
                    by_code.insert(k.index, d);
                }
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            code_of_index = by_code;
        } else {
            let mut ordered: Vec<&Key> = keys.iter().collect();
            ordered.sort_by(|a, b| {
                let ra = (a.y / 10.0).round_ties_even();
                let rb = (b.y / 10.0).round_ties_even();
                ra.partial_cmp(&rb).unwrap().then(a.x.partial_cmp(&b.x).unwrap())
            });
            for (k, code) in ordered.into_iter().zip(DESIGN_CODES) {
                code_of_index.insert(k.index, code.to_string());
            }
        }
        let index_of_code = code_of_index.iter().map(|(i, c)| (c.clone(), *i)).collect();
        Ok(Self { keys, layer_indices, code_of_index, index_of_code })
    }

    pub fn indices(&self) -> Vec<usize> {
        self.keys.iter().map(|k| k.index).collect()
    }

    pub fn by_index(&self, index: usize) -> Option<&Key> {
        self.keys.iter().find(|k| k.index == index)
    }

    pub fn code_of(&self, index: usize) -> Option<&str> {
        self.code_of_index.get(&index).map(String::as_str)
    }

    /// Device indices for the given design codes; unknown codes are skipped.
    pub fn indices_for_codes<S: AsRef<str>>(&self, codes: &[S]) -> Vec<usize> {
        codes.iter().filter_map(|c| self.index_of_code.get(c.as_ref()).copied()).collect()
    }

    pub fn hid_for_code(&self, code: &str) -> u32 {
        self.index_of_code
            .get(code)
            .and_then(|i| self.by_index(*i))
            .map(|k| k.hid)
            .unwrap_or(0)
    }
}
