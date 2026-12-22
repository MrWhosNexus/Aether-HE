//! Python-compatible number rounding and `json.dumps(..., sort_keys=True,
//! separators=(",", ":"))` (ensure_ascii on) so day files match byte for byte.

use serde_json::Value;

/// Python's `round(x, ndigits)` (correctly rounded on the exact binary value, ties to
/// even). Rust's `{:.N}` formatting is exact with ties-to-even, so format-and-parse
/// gives the same double.
pub fn py_round(x: f64, ndigits: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{:.*}", ndigits, x).parse().unwrap_or(x)
}

/// Python's `int(round(x))` (banker's rounding), saturating at the i64 range.
pub fn py_round_int(x: f64) -> i64 {
    x.round_ties_even() as i64
}

fn dump_str(s: &str, out: &mut String) {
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

/// Compact, key-sorted, ASCII-only JSON like Python's `json.dumps`.
pub fn dump_json(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => dump_str(s, out),
        Value::Array(a) => {
            out.push('[');
            for (i, e) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                dump_json(e, out);
            }
            out.push(']');
        }
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort(); // UTF-8 byte order == code point order == Python's str order
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                dump_str(k, out);
                out.push(':');
                dump_json(&m[*k], out);
            }
            out.push('}');
        }
    }
}

pub fn dump_json_string(v: &Value) -> String {
    let mut s = String::new();
    dump_json(v, &mut s);
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rounding_matches_python() {
        assert_eq!(py_round(0.125, 2), 0.12); // exact tie -> even
        assert_eq!(py_round(0.375, 2), 0.38);
        assert_eq!(py_round(2.675, 2), 2.67); // binary value is below the tie
        assert_eq!(py_round(0.25, 1), 0.2);
        assert_eq!(py_round(0.35, 1), 0.3); // 0.35 is 0.34999...
        assert_eq!(py_round(12.5, 0), 12.0);
        assert_eq!(py_round_int(12.5), 12);
        assert_eq!(py_round_int(13.5), 14);
        assert_eq!(py_round_int(-0.5), 0);
    }

    #[test]
    fn json_dump_matches_python() {
        let name = format!("{}{}", "\u{e9}", "\u{1F600}");
        let v = json!({"b": 1, "a": [1, 2], name: "q\"\\\n\u{7f}"});
        let want = [
            r#"{"a":[1,2],"b":1,"#,
            "\"\\u00e9\\ud83d\\ude00\"",
            r#":"q\"\\\n\u007f"}"#,
        ]
        .concat();
        assert_eq!(dump_json_string(&v), want);
    }
}
