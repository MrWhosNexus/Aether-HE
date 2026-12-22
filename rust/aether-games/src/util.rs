//! Small helpers shared by the modules: the text normalisers of games.py and a few
//! Python-semantics shims (truthiness, iteration over a JSON value).

use serde_json::Value;

pub const MAX_NAME: usize = 64;
pub const MAX_EXE: usize = 260;
pub const MAX_SEGMENTS: usize = 8;
pub const MAX_EXES_PER_GAME: usize = 32;

/// `[\x00-\x1f\x7f]`
pub fn is_ctrl(c: char) -> bool {
    (c as u32) < 0x20 || c == '\x7f'
}

/// Untrusted display name -> stripped text without control characters, at most
/// MAX_NAME chars; None if nothing is left.
pub fn clean_name(s: &str) -> Option<String> {
    let t: String = s.chars().filter(|c| !is_ctrl(*c)).collect();
    let t: String = t.trim().chars().take(MAX_NAME).collect();
    if t.is_empty() {
        None
    } else {
        Some(t)
    }
}

/// [`clean_name`] for a JSON value (only strings qualify).
pub fn clean_name_v(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) => clean_name(s),
        _ => None,
    }
}

/// Executable path or pattern -> lowercase '/'-joined segments without a drive, a
/// leading '>' (Discord's "file name only" marker) or empty/./.. segments.
/// `C:\Games\Foo\FOO.exe` -> `games/foo/foo.exe`. None if empty, too long, or containing
/// control characters.
pub fn norm_exe(s: &str) -> Option<String> {
    if s.is_empty() || s.chars().count() > MAX_EXE || s.chars().any(is_ctrl) {
        return None;
    }
    let lowered = s.trim().trim_start_matches('>').replace('\\', "/").to_lowercase();
    let chars: Vec<char> = lowered.chars().collect();
    let body: String = if chars.len() >= 2 && chars[1] == ':' { chars[2..].iter().collect() } else { lowered };
    let segs: Vec<&str> = body.split('/').filter(|p| !p.is_empty() && *p != "." && *p != "..").collect();
    let joined = segs.join("/");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

pub fn norm_exe_v(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) => norm_exe(s),
        _ => None,
    }
}

/// The last `segments` path segments of `path`, normalised.
pub fn exe_suffix(path: &str, segments: usize) -> Option<String> {
    let n = norm_exe(path)?;
    let parts: Vec<&str> = n.split('/').collect();
    let from = parts.len().saturating_sub(segments);
    Some(parts[from..].join("/"))
}

fn trim_nl(s: &str) -> &str {
    // Python's `$` also matches before one trailing newline.
    s.strip_suffix('\n').unwrap_or(s)
}

/// `^[0-9]{1,24}$`
pub fn id_ok(s: &str) -> bool {
    let t = trim_nl(s);
    (1..=24).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_digit())
}

/// `^[A-Za-z0-9_-]{1,64}$`
pub fn profile_ok(s: &str) -> bool {
    let t = trim_nl(s);
    (1..=64).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Python truthiness of a JSON value.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `for x in (value or [])` over a JSON value: list items, string characters, dict
/// keys. A truthy number/bool is not iterable (Python raises TypeError) -> Err.
pub fn iter_items(v: Option<&Value>) -> Result<Vec<Value>, ()> {
    let v = match v {
        None => return Ok(Vec::new()),
        Some(v) => v,
    };
    if !truthy(v) {
        return Ok(Vec::new());
    }
    match v {
        Value::Array(a) => Ok(a.clone()),
        Value::String(s) => Ok(s.chars().map(|c| Value::String(c.to_string())).collect()),
        Value::Object(o) => Ok(o.keys().map(|k| Value::String(k.clone())).collect()),
        _ => Err(()),
    }
}

/// Normalised, capped exe patterns of a JSON `exes` value (the comprehension used by
/// parse_cache and the settings loader).
pub fn norm_exes(v: Option<&Value>) -> Result<Vec<String>, ()> {
    let items = iter_items(v)?;
    Ok(items
        .iter()
        .filter_map(|x| match x {
            Value::String(s) => norm_exe(s),
            _ => None,
        })
        .filter(|n| n.matches('/').count() < MAX_SEGMENTS)
        .take(MAX_EXES_PER_GAME)
        .collect())
}

/// `json.dumps(s)` for a string (ensure_ascii).
pub fn py_json_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(ch),
            _ => {
                let mut buf = [0u16; 2];
                for u in ch.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{:04x}", u));
                }
            }
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalisers() {
        assert_eq!(norm_exe("C:\\Games\\Foo\\FOO.exe").as_deref(), Some("games/foo/foo.exe"));
        assert_eq!(norm_exe(">Game.EXE").as_deref(), Some("game.exe"));
        assert_eq!(norm_exe("a/../b/./c").as_deref(), Some("a/b/c"));
        assert_eq!(norm_exe(""), None);
        assert_eq!(norm_exe("a\u{1}b"), None);
        assert_eq!(norm_exe(&"x".repeat(261)), None);
        assert_eq!(exe_suffix("C:\\a\\b\\c\\d.exe", 2).as_deref(), Some("c/d.exe"));
        assert_eq!(clean_name("  a\u{0}b  ").as_deref(), Some("ab"));
        assert_eq!(clean_name("\u{1}\u{2}"), None);
        assert!(id_ok("123") && id_ok("123\n") && !id_ok("") && !id_ok("12a"));
        assert!(profile_ok("a_b-9") && !profile_ok("a b"));
    }
}
