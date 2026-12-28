//! Replays `tests/golden/win60_tables.json` (tools/golden/gen_tables_golden.py):
//! switch, dead-band, macro and base-keymap tables must match protocol.py.

use aether_protocol as p;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

fn i(v: &Value) -> i64 {
    v.as_i64().unwrap_or_else(|| panic!("not an int: {v}"))
}
fn bytes(v: &Value) -> Vec<u8> {
    v.as_array().unwrap().iter().map(|x| i(x) as u8).collect()
}
fn opt_bytes(v: &Value) -> Option<Vec<u8>> {
    (!v.is_null()).then(|| bytes(v))
}
fn int_map(v: &Value) -> BTreeMap<i64, i64> {
    v.as_object().unwrap().iter().map(|(k, x)| (k.parse().unwrap(), i(x))).collect()
}
fn int_set(v: &Value) -> BTreeSet<i64> {
    v.as_array().unwrap().iter().map(i).collect()
}
fn events(v: &Value) -> Vec<p::MacroEvent> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|e| p::MacroEvent { delay: i(&e[0]), hid: i(&e[1]), down: e[2].as_bool().unwrap() })
        .collect()
}
fn chunk(c: Option<p::TableChunk>) -> Value {
    c.map_or(Value::Null, |c| json!({"page": c.page, "data": c.data}))
}
fn chunks(v: &Value) -> Vec<Option<p::TableChunk>> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (!c.is_null()).then(|| p::TableChunk { page: i(&c["page"]) as usize, data: bytes(&c["data"]) })
        })
        .collect()
}
fn res<T>(r: p::Result<T>, ok: impl FnOnce(T) -> Value) -> Value {
    match r {
        Ok(v) => ok(v),
        Err(_) => json!({"error": "ValueError"}),
    }
}
fn slot(m: Option<p::MacroSlot>) -> Value {
    m.map_or(Value::Null, |m| {
        json!({
            "slot": m.slot, "play_mode": m.play_mode, "repeat_count": m.repeat_count,
            "events": m.events.iter().map(|e| json!([e.delay, e.hid, e.down])).collect::<Vec<_>>(),
        })
    })
}

fn run(fun: &str, a: &[Value]) -> Value {
    match fun {
        "build_switch_table" => res(
            p::build_switch_table(&int_map(&a[0]), i(&a[1]), 132, opt_bytes(&a[2]).as_deref()),
            |r| json!(r),
        ),
        "build_read_switch_list" => json!(p::build_read_switch_list()),
        "parse_switch_list" => json!(p::parse_switch_list(&bytes(&a[0]))),
        "build_read_switch_table" => json!(p::build_read_switch_table()),
        "parse_switch_chunk" => chunk(p::parse_switch_chunk(&bytes(&a[0]))),
        "assemble_switch_table" => json!(p::assemble_switch_table(&chunks(&a[0]))),
        "build_deadband_table" => {
            let patch = a[0]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.parse().unwrap(), (i(&v[0]), i(&v[1]))))
                .collect();
            res(p::build_deadband_table(&patch, 4, 5, 132, opt_bytes(&a[1]).as_deref()), |r| json!(r))
        }
        "build_read_deadband" => json!(p::build_read_deadband()),
        "parse_deadband_chunk" => chunk(p::parse_deadband_chunk(&bytes(&a[0]))),
        "assemble_deadband_table" => json!(p::assemble_deadband_table(&chunks(&a[0]))),
        "build_macro_packets" => res(
            p::build_macro_packets(i(&a[0]), &events(&a[1]), i(&a[2]), i(&a[3])),
            |r| json!(r),
        ),
        "build_macro_table" => res(
            p::build_macro_table(i(&a[0]), &events(&a[1]), i(&a[2]), i(&a[3])),
            |r| json!(r),
        ),
        "build_read_macro" => res(p::build_read_macro(i(&a[0])), |r| json!(r)),
        "parse_macro_chunk" => chunk(p::parse_macro_chunk(&bytes(&a[0]), i(&a[1]))),
        "parse_macro_table" => slot(p::parse_macro_table(&bytes(&a[0]))),
        "macro_keymap_entry" => json!(p::macro_keymap_entry(i(&a[0]), i(&a[1]))),
        "parse_macro_bindings" => {
            let m: serde_json::Map<String, Value> = p::parse_macro_bindings(&bytes(&a[0]))
                .into_iter()
                .map(|(k, v)| (k.to_string(), json!(v)))
                .collect();
            Value::Object(m)
        }
        "compose_base_keymap" => json!(p::compose_base_keymap(
            &bytes(&a[0]), &int_map(&a[1]), &int_set(&a[2]), &int_map(&a[3]))),
        "build_base_keymap_table" => json!(p::build_base_keymap_table(
            &int_map(&a[0]), &int_map(&a[1]), &int_set(&a[2]))),
        other => panic!("no Rust dispatch for {other}"),
    }
}

#[test]
fn win60_tables_match_python_reference() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/win60_tables.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let cases = doc["cases"].as_array().unwrap();
    assert!(cases.len() >= 70, "golden file looks truncated");
    let mut failures = Vec::new();
    for c in cases {
        let fun = c["fn"].as_str().unwrap();
        let got = run(fun, c["args"].as_array().unwrap());
        if got != c["out"] {
            failures.push(format!("{fun}({})\n  python: {}\n  rust:   {}", c["args"], c["out"], got));
        }
    }
    assert!(failures.is_empty(), "{} of {} cases differ:\n{}", failures.len(), cases.len(),
            failures.join("\n"));
}

#[test]
fn keymap_chunks_reassemble_only_when_complete() {
    let table: Vec<u8> = (0..528u32).map(|x| (x % 251) as u8).collect();
    let body = |page: usize| {
        let part = &table[page * 56..(page * 56 + 56).min(528)];
        let mut b = vec![24, 128, (page >> 8) as u8, page as u8, part.len() as u8];
        b.extend_from_slice(part);
        b.resize(63, 0);
        b
    };
    let all: Vec<_> = (0..10).map(|pg| p::parse_keymap_chunk(&body(pg), false)).collect();
    assert_eq!(p::assemble_keymap_table(&all).unwrap(), table);
    assert!(p::assemble_keymap_table(&all[..9]).is_none());
    assert!(p::parse_keymap_chunk(&body(0), true).is_none());
}
