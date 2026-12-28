//! Replays the golden vectors generated from the Python reference
//! (`tools/golden/gen_protocol_golden.py` -> `tests/golden/win60.json`).
//! Every case must match the Python output exactly (floats to 1e-12).

use aether_protocol as p;
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn i(v: &Value) -> i64 {
    v.as_i64().unwrap_or_else(|| panic!("not an int: {v}"))
}
fn b(v: &Value) -> bool {
    v.as_bool().unwrap_or_else(|| panic!("not a bool: {v}"))
}
fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}
fn bytes(v: &Value) -> Vec<u8> {
    v.as_array().unwrap().iter().map(|x| i(x) as u8).collect()
}
fn ints(v: &Value) -> Vec<i64> {
    v.as_array().unwrap().iter().map(i).collect()
}
fn rgb(v: &Value) -> [i64; 3] {
    let a = ints(v);
    [a[0], a[1], a[2]]
}
fn err<T>(r: p::Result<T>, ok: impl FnOnce(T) -> Value) -> Value {
    match r {
        Ok(v) => ok(v),
        Err(p::ProtocolError::KeyIndexOutOfRange(_))
        | Err(p::ProtocolError::TriggerValueOutOfRange)
        | Err(p::ProtocolError::CustomSlotOutOfRange(_))
        | Err(p::ProtocolError::TooManyPrcsPairs(_))
        | Err(p::ProtocolError::PrcsModelOutOfRange(_))
        | Err(p::ProtocolError::Value(_)) => json!({"error": "ValueError"}),
    }
}
fn reports(v: Vec<p::Report>) -> Value {
    json!(v)
}
fn chunk(v: &Value) -> Option<p::Chunk> {
    if v.is_null() {
        return None;
    }
    Some(p::Chunk { page: i(&v["page"]) as usize, data: bytes(&v["data"]) })
}

fn run(fun: &str, a: &[Value]) -> Value {
    match fun {
        "build_read_light_list" => json!(p::build_read_light_list()),
        "build_read_side_light_list" => json!(p::build_read_side_light_list()),
        "build_light" => json!(p::build_light(&p::Light {
            mode: i(&a[0]),
            brightness: i(&a[1]),
            speed: i(&a[2]),
            fg: rgb(&a[3]),
            bg: rgb(&a[4]),
            direction: i(&a[5]),
            full_color: i(&a[6]),
            power_on: b(&a[7]),
            side: b(&a[8]),
        })),
        "parse_light_list" => match p::parse_light_list(&bytes(&a[0])) {
            Some(l) => json!({"modes": l.modes, "max_speed": l.max_speed,
                              "max_brightness": l.max_brightness}),
            None => Value::Null,
        },
        "build_custom_light" => {
            let colors: BTreeMap<i64, [i64; 3]> = a[0]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.parse().unwrap(), rgb(v)))
                .collect();
            reports(p::build_custom_light(&colors, i(&a[1])))
        }
        "build_read_custom_light" => err(p::build_read_custom_light(i(&a[0])), |r| json!(r)),
        "parse_custom_light_chunk" => match p::parse_custom_light_chunk(&bytes(&a[0]), i(&a[1])) {
            Some(c) => json!({"page": c.page, "data": c.data}),
            None => Value::Null,
        },
        "assemble_custom_light_table" => {
            let chunks: Vec<_> = a[0].as_array().unwrap().iter().map(chunk).collect();
            json!(p::assemble_custom_light_table(&chunks))
        }
        "custom_light_colors" => {
            let m = p::custom_light_colors(&bytes(&a[0]));
            Value::Object(m.into_iter().map(|(k, v)| (k.to_string(), json!(v))).collect())
        }
        "build_read_custom_number" => json!(p::build_read_custom_number()),
        "parse_custom_number" => json!(p::parse_custom_number(&bytes(&a[0]))),
        "mm_to_raw" => json!(p::mm_to_raw(f(&a[0]))),
        "build_trigger_raw" => err(
            p::build_trigger_raw(i(&a[0]), &ints(&a[1]), i(&a[2]), i(&a[3]), i(&a[4])),
            |r| json!(r),
        ),
        "build_trigger" => err(
            p::build_trigger(i(&a[0]), &ints(&a[1]), f(&a[2]), f(&a[3]), f(&a[4])),
            |r| json!(r),
        ),
        "build_open_trigger_test" => err(p::build_open_trigger_test(&ints(&a[0])), |r| json!(r)),
        "build_close_trigger_test" => json!(p::build_close_trigger_test()),
        "build_reset_trigger" => json!(p::build_reset_trigger()),
        "build_poll_rate" => json!(p::build_poll_rate(i(&a[0]))),
        "build_remap" => json!(p::build_remap(i(&a[0]))),
        "build_read_keymap_init" => json!(p::build_read_keymap_init(b(&a[0]))),
        "build_fn_keymap_table" => reports(p::build_fn_keymap_table(&bytes(&a[0]))),
        "build_base_keymap_raw" => reports(p::build_base_keymap_raw(&bytes(&a[0]))),
        "build_revise" => json!(p::build_revise(i(&a[0]), i(&a[1]))),
        "build_calibration" => json!(p::build_calibration(b(&a[0]), b(&a[1]))),
        "build_read_trigger_config" => json!(p::build_read_trigger_config(i(&a[0]))),
        "parse_trigger_config" => match p::parse_trigger_config(&bytes(&a[0])) {
            Some(c) => json!({"mode": c.mode, "travel": c.travel, "interval1": c.interval1,
                              "interval2": c.interval2, "row": c.row, "col": c.col,
                              "index": c.index}),
            None => Value::Null,
        },
        "parse_trigger_read" => {
            let s = p::parse_trigger_read(&bytes(&a[0]));
            json!({"row": s.row, "col": s.col, "travel": s.travel})
        }
        "build_prcs_power" => json!(p::build_prcs_power(b(&a[0]))),
        "build_prcs" => {
            let pairs: Vec<p::PrcsPair> = a[0]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| p::PrcsPair {
                    model: i(&x["model"]),
                    key1_hid: i(&x["key1_hid"]),
                    key2_hid: i(&x["key2_hid"]),
                })
                .collect();
            err(p::build_prcs(&pairs), reports)
        }
        "build_gamepad_mode" => json!(p::build_gamepad_mode(i(&a[0]))),
        "build_win_lock" => json!(p::build_win_lock(b(&a[0]), b(&a[1]), b(&a[2]), b(&a[3]), b(&a[4]))),
        "build_reset_keyboard" => json!(p::build_reset_keyboard()),
        "dangerous_command_reason" => json!(p::dangerous_command_reason(&bytes(&a[0]))),
        "build_heartbeat" => json!(p::build_heartbeat()),
        "build_music_rhythm" => json!(p::build_music_rhythm(b(&a[0]))),
        "build_device_info_query" => json!(p::build_device_info_query()),
        "parse_device_info" => match p::parse_device_info(&bytes(&a[0])) {
            Some(d) => json!({"index": d.index, "text": d.text}),
            None => Value::Null,
        },
        "parse_init_info" => match p::parse_init_info(&bytes(&a[0])) {
            Some(n) => json!({
                "charging": n.charging, "battery": n.battery, "tri_mode": n.tri_mode,
                "is_prcs": n.is_prcs, "is_any_key_calibration": n.is_any_key_calibration,
                "is_custom_light": n.is_custom_light, "is_more_switch": n.is_more_switch,
                "is_poll_rate": n.is_poll_rate, "is_dead_band": n.is_dead_band,
                "is_music_rhythm": n.is_music_rhythm,
                "is_all_and_6key_switch": n.is_all_and_6key_switch,
                "is_high_precision": n.is_high_precision, "is_gamepad": n.is_gamepad,
                "is_rs": n.is_rs, "is_rkrt": n.is_rkrt,
                "is_music_rhythm_on": n.is_music_rhythm_on, "is_6key_mode": n.is_6key_mode,
            }),
            None => Value::Null,
        },
        "build_read_max_trigger_travel" => json!(p::build_read_max_trigger_travel()),
        "parse_max_trigger_travel" => match p::parse_max_trigger_travel(&bytes(&a[0]), b(&a[1])) {
            Some(m) => json!({
                "unit_numerator": m.unit_numerator, "divisor": m.divisor, "unit_mm": m.unit_mm,
                "max_travel_raw": m.max_travel_raw, "min_travel_raw": m.min_travel_raw,
                "max_travel_mm": m.max_travel_mm, "min_travel_mm": m.min_travel_mm,
            }),
            None => Value::Null,
        },
        other => panic!("golden case for unported function {other}"),
    }
}

/// JSON equality with float tolerance (Python and Rust print doubles differently).
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) if x.is_f64() || y.is_f64() => {
            (x.as_f64().unwrap() - y.as_f64().unwrap()).abs() < 1e-12
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(u, v)| same(u, v))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

#[test]
fn win60_protocol_matches_python_reference() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/win60.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let cases = doc["cases"].as_array().unwrap();
    assert!(cases.len() >= 100, "golden file looks truncated");
    let mut failures = Vec::new();
    for c in cases {
        let fun = c["fn"].as_str().unwrap();
        let got = run(fun, c["args"].as_array().unwrap());
        if !same(&got, &c["out"]) {
            failures.push(format!("{fun}({})\n  python: {}\n  rust:   {}", c["args"], c["out"], got));
        }
    }
    assert!(failures.is_empty(), "{} of {} cases differ:\n{}", failures.len(), cases.len(),
            failures.join("\n"));
}
