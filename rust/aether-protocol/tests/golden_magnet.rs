//! Replays the golden vectors generated from `protocol_magnet.py`
//! (`tools/golden/gen_magnet_golden.py` -> `tests/golden/magnet.json`).
//! Every case must match the Python output exactly (floats to 1e-12).

use aether_protocol::magnet as m;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

fn i(v: &Value) -> i64 {
    v.as_i64().unwrap_or_else(|| panic!("not an int: {v}"))
}
fn b(v: &Value) -> bool {
    v.as_bool().unwrap_or_else(|| panic!("not a bool: {v}"))
}
fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}
fn ints(v: &Value) -> Vec<i64> {
    v.as_array().unwrap().iter().map(i).collect()
}
/// Byte list; the generator only feeds valid bytes where this is used.
fn bytes(v: &Value) -> Vec<u8> {
    ints(v).into_iter().map(|x| x as u8).collect()
}

fn opt_i(v: &Value) -> Option<i64> {
    (!v.is_null()).then(|| i(v))
}
fn opt_f(v: &Value) -> Option<f64> {
    (!v.is_null()).then(|| f(v))
}
fn block(v: &Value) -> [u8; m::LIGHT_BLOCK_LEN] {
    bytes(v).try_into().unwrap()
}
fn triple(v: &Value) -> [i64; 3] {
    ints(v).try_into().unwrap()
}
fn rows(v: &Value) -> &Vec<Value> {
    v.as_array().unwrap()
}
/// `[[key, [top, bottom]], ...]`.
fn dead(v: &Value) -> Vec<(i64, (i64, i64))> {
    rows(v).iter().map(|r| {
        let pair = ints(&r[1]);
        (i(&r[0]), (pair[0], pair[1]))
    }).collect()
}
fn records(v: &[(i64, i64, i64)]) -> Value {
    Value::Array(v.iter().map(|&(k, p, x)| json!([k, p, x])).collect())
}

fn res<T>(r: m::Result<T>, ok: impl FnOnce(T) -> Value) -> Value {
    match r {
        Ok(v) => ok(v),
        Err(e) => json!({ "error": e.python_name() }),
    }
}

fn run(fun: &str, a: &[Value]) -> Value {
    match fun {
        "checksum" => res(m::checksum(&bytes(&a[0])), |v| json!(v)),
        "frame" => res(m::frame(i(&a[0]), &ints(&a[1]), i(&a[2])), |v| json!(v)),
        "to_report" => json!(m::to_report(&bytes(&a[0]))),
        "is_valid" => json!(m::is_valid(&bytes(&a[0]))),
        "build_lighting" => {
            let p = m::LightingParams {
                brightness: i(&a[1]),
                speed: i(&a[2]),
                power: b(&a[3]),
                direction: b(&a[4]),
                sleep_min: opt_i(&a[5]),
                static_mode: i(&a[6]),
                color_slot: opt_i(&a[7]),
                super_response: b(&a[8]),
                block: (!a[9].is_null()).then(|| block(&a[9])),
            };
            res(m::build_lighting(i(&a[0]), &p), |v| json!(v))
        }
        "block_with_palette_slot" => res(m::block_with_palette_slot(&block(&a[0]), i(&a[1]), triple(&a[2])), |v| json!(&v[..])),
        "palette_from_block" => json!(m::palette_from_block(&block(&a[0]))),
        "build_lighting_read" => res(m::build_lighting_read(), |v| json!(v)),
        "build_ambient_read" => res(m::build_ambient_read(), |v| json!(v)),
        "build_key_rgb" => res(m::build_key_rgb(i(&a[0]), i(&a[1]), i(&a[2]), i(&a[3])), |v| json!(v)),
        "build_key_rgb_read" => res(m::build_key_rgb_read(&ints(&a[0])), |v| json!(v)),
        "build_key_config_read" => res(m::build_key_config_read(i(&a[0]), &ints(&a[1])), |v| json!(v)),
        "build_key_config_write" => {
            let recs: Vec<(i64, i64, i64)> = a[0]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| {
                    let r = ints(r);
                    (r[0], r[1], r[2])
                })
                .collect();
            res(m::build_key_config_write(&recs), |v| json!(v))
        }
        "mm_to_um" => json!(m::mm_to_um(f(&a[0]), f(&a[1]), f(&a[2]))),
        "split_mode" => json!(<[i64; 2]>::from(m::split_mode(i(&a[0])))),
        "mode_value" => json!(m::mode_value(i(&a[0]), i(&a[1]))),
        "standard_rt_dead_um" => json!(m::standard_rt_dead_um(i(&a[0]))),
        "dead_um" => json!(m::dead_um(i(&a[0]))),
        "actuation_records" => {
            let adv: BTreeMap<i64, i64> = rows(&a[3]).iter().map(|r| (i(&r[0]), i(&r[1]))).collect();
            let p = m::ActuationParams { mode: i(&a[2]), press_mm: opt_f(&a[4]), release_mm: opt_f(&a[5]), ..Default::default() };
            let dead: BTreeMap<i64, (i64, i64)> = dead(&a[6]).into_iter().collect();
            res(m::actuation_records(&ints(&a[0]), f(&a[1]), &adv, &dead, &p), |v| records(&v))
        }
        "deadband_records" => {
            let skip: BTreeSet<i64> = ints(&a[1]).into_iter().collect();
            records(&m::deadband_records(&dead(&a[0]), &skip))
        }
        "build_key_rgb_batch" => {
            let recs: Vec<(i64, [i64; 3])> = rows(&a[0]).iter().map(|r| (i(&r[0]), triple(&r[1]))).collect();
            res(m::build_key_rgb_batch(&recs), |v| json!(v))
        }
        "reply_body" => json!(m::reply_body(&bytes(&a[0]), i(&a[1]) as u8)),
        "parse_key_config_reply" => Value::Array(
            m::parse_key_config_reply(&bytes(&a[0])).iter().map(|&(k, p, v)| json!([k, p, v])).collect()),
        "parse_version" => json!(m::parse_version(&bytes(&a[0])).map(|v| [v.0, v.1, v.2])),
        "parse_travel_limits" => m::parse_travel_limits(&bytes(&a[0])).map_or(Value::Null, |l| {
            json!({"precision_mm": l.precision_mm, "min_mm": l.min_mm, "max_mm": l.max_mm})
        }),
        "parse_device_name" => json!(m::parse_device_name(&bytes(&a[0]))),
        "parse_lighting_reply" => m::parse_lighting_reply(&bytes(&a[0])).map_or(Value::Null, |s| {
            json!({"block": &s.block[..], "power": s.power, "direction": s.direction,
                   "super_response": s.super_response, "brightness": s.brightness, "mode": s.mode,
                   "speed": s.speed, "sleep_min": s.sleep_min, "static_mode": s.static_mode,
                   "color_slot": s.color_slot})
        }),
        "build_hello" => res(m::build_hello(), |v| json!(v)),
        "build_sys_query" => res(m::build_sys_query(i(&a[0])), |v| json!(v)),
        "build_global_travel_read" => res(m::build_global_travel_read(), |v| json!(v)),
        "build_hid_matrix_read" => res(m::build_hid_matrix_read(i(&a[0])), |v| json!(v)),
        "build_travel_request" => res(m::build_travel_request(i(&a[0])), |v| json!(v)),
        "is_travel_reply_head" => json!(m::is_travel_reply_head(&bytes(&a[0]))),
        "parse_travel_reply" => res(m::parse_travel_reply(&bytes(&a[0]), i(&a[1])), |v| {
            Value::Array(v.iter().map(|&(k, mm)| json!([k, mm])).collect())
        }),
        "build_socd" => {
            let o = m::SocdOptions { bind: i(&a[3]), delay_ms: i(&a[4]), value1: opt_i(&a[5]), value2: opt_i(&a[6]) };
            res(m::build_socd(i(&a[0]), i(&a[1]), i(&a[2]), &o), |v| json!(v))
        }
        other => panic!("golden case for unported function {other}"),
    }
}

fn consts() -> BTreeMap<&'static str, Value> {
    let mut c: BTreeMap<&'static str, Value> = BTreeMap::new();
    macro_rules! k {
        ($($n:ident),* $(,)?) => { $( c.insert(stringify!($n), json!(m::$n)); )* };
    }
    k!(REPORT_ID, FRAME_LEN, MAGIC, CHECKSUM_SEED, OP_READ, OP_WRITE, CMD_SYS, CMD_HELLO,
       CMD_TRAVEL_MATRIX, CMD_LIGHTING, CMD_AMBIENT, CMD_KEY_CONFIG, CMD_GLOBAL_TRAVEL, CMD_KEY_RGB,
       CMD_HID_MATRIX, CMD_SOCD, RECORDS_PER_FRAME, RECORD_PAYLOAD_LEN, LIGHT_FLAG_POWER,
       LIGHT_FLAG_DIRECTION, LIGHT_FLAG_SUPER_RESPONSE, LIGHT_MODE_STATIC, LIGHT_MODE_CUSTOM,
       LIGHT_MODE_MAX, LIGHT_LEVEL_MAX, PROP_REMAP, PROP_ACTUATION, PROP_ACTUATION_2, PROP_MODE,
       PROP_RT_PRESS, PROP_RT_RELEASE, TOUCH_FIXED, TOUCH_RAPID, TRAVEL_MIN_MM, TRAVEL_MAX_MM,
       TRAVEL_COLS, TRAVEL_HALF_KEYS, TRAVEL_REPLY_CMD, TRAVEL_REPLY_LEN, TRAVEL_UM_MIN,
       TRAVEL_UM_MAX, LIGHT_BLOCK_LEN, LIGHT_SLEEP_CAPTURED, PALETTE_SLOTS, PALETTE_OFFSET,
       STATIC_SPECTRUM, EFFECT_SPECTRUM, LIGHT_EFFECT_MIN, LIGHT_EFFECT_MAX, PROP_DEAD_TOP,
       PROP_DEAD_BOTTOM, TOUCH_GLOBAL, ADV_NONE, ADV_SOCD, DEAD_MAX_UM, DEAD_DEFAULT_UM,
       STANDARD_RT_DEAD_GAP_UM, STANDARD_RT_DEAD_MIN_UM, STANDARD_RT_DEAD_MAX_UM, MODE_FIXED,
       MODE_RT_STANDARD, MODE_RT_CONTINUOUS, SOCD_DELAY_MAX_MS, SOCD_BIND_POSITION,
       SOCD_BIND_VALUES, SOCD_MODELS, REPLY_MAGICS);
    c.insert("KEY_ORDER", json!(&m::KEY_ORDER[..]));
    c.insert("LIGHT_BLOCK", json!(&m::LIGHT_BLOCK[..]));
    c.insert("LIGHT_READ_PAYLOAD", json!(&m::LIGHT_READ_PAYLOAD[..]));
    c.insert("LIGHT_EFFECTS", json!(m::LIGHT_EFFECTS.iter().map(|e| json!([e.0, e.1, e.2])).collect::<Vec<_>>()));
    let v4 = m::PROTOCOL_SOCD_V4;
    c.insert("PROTOCOL_SOCD_V4", json!([v4.0, v4.1, v4.2]));
    c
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
fn magnet_protocol_matches_python_reference() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/magnet.json");
    let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(cases.len() >= 150, "golden file looks truncated");
    let consts = consts();
    let mut failures = Vec::new();
    let mut seen_consts = 0;
    for c in &cases {
        let fun = c["fn"].as_str().unwrap();
        let (got, label) = if let Some(name) = fun.strip_prefix("const:") {
            seen_consts += 1;
            let v = consts.get(name).unwrap_or_else(|| panic!("constant {name} not ported")).clone();
            (v, name.to_string())
        } else {
            (run(fun, c["args"].as_array().unwrap()), format!("{fun}({})", c["args"]))
        };
        if !same(&got, &c["out"]) {
            let (py, rs) = (c["out"].to_string(), got.to_string());
            let cut = |s: String| if s.len() > 300 { format!("{}...", &s[..300]) } else { s };
            failures.push(format!("{}\n  python: {}\n  rust:   {}", cut(label), cut(py), cut(rs)));
        }
    }
    assert_eq!(seen_consts, consts.len(), "every ported constant must have a golden value");
    assert!(failures.is_empty(), "{} of {} cases differ:\n{}", failures.len(), cases.len(),
            failures.join("\n"));
}
