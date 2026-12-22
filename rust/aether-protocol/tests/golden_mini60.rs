//! Replays the golden vectors generated from `protocol_mini60.py`
//! (`tools/golden/gen_mini60_golden.py` -> `tests/golden/mini60.json`).
//! Every case must match the Python output exactly (floats to 1e-12).

use aether_protocol::mini60 as m;
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn i(v: &Value) -> i64 {
    v.as_i64().unwrap_or_else(|| panic!("not an int: {v}"))
}
fn u(v: &Value) -> usize {
    i(v) as usize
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
fn floats(v: &Value) -> Vec<f64> {
    v.as_array().unwrap().iter().map(f).collect()
}
/// Byte list. Only used where the generator feeds valid bytes.
fn bytes(v: &Value) -> Vec<u8> {
    ints(v).into_iter().map(|x| x as u8).collect()
}
fn listlist(v: &Value) -> Vec<Vec<u8>> {
    v.as_array().unwrap().iter().map(bytes).collect()
}
fn events(v: &Value) -> Vec<(i64, i64, bool)> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|e| {
            let e = e.as_array().unwrap();
            (i(&e[0]), i(&e[1]), e[2].as_bool().unwrap_or_else(|| i(&e[2]) != 0))
        })
        .collect()
}
fn opt_usize(v: &Value) -> Option<usize> {
    if v.is_null() {
        None
    } else {
        Some(u(v))
    }
}

fn res<T>(r: m::Result<T>, ok: impl FnOnce(T) -> Value) -> Value {
    match r {
        Ok(v) => ok(v),
        Err(e) => json!({ "error": e.python_name() }),
    }
}

fn key_record_json(r: &m::KeyRecord) -> Value {
    use m::KeyRecord::*;
    match r {
        Unassigned => json!({"type": "unassigned"}),
        Keyboard { modifiers, hid_usage } => {
            json!({"type": "keyboard", "modifiers": modifiers, "hid_usage": hid_usage})
        }
        Macro { macro_index, play_mode, loop_count } => json!({"type": "macro",
            "macro_index": macro_index, "play_mode": play_mode, "loop_count": loop_count}),
        Dks { page_type, slot } => json!({"type": "dks", "page_type": page_type, "slot": slot}),
        Mt { page_type, tap_hid, hold_hid, delay } => json!({"type": "mt", "page_type": page_type,
            "tap_hid": tap_hid, "hold_hid": hold_hid, "delay": delay}),
        Tgl { page_type, hid_usage } => {
            json!({"type": "tgl", "page_type": page_type, "hid_usage": hid_usage})
        }
        Socd { page_type, mode, hid_a, hid_b, mode_confirmed } => json!({"type": "socd",
            "page_type": page_type, "mode": mode, "hid_a": hid_a, "hid_b": hid_b,
            "paired": true, "mode_confirmed": mode_confirmed}),
        Rs { page_type, hid_a, hid_b } => json!({"type": "rs", "page_type": page_type,
            "hid_a": hid_a, "hid_b": hid_b, "paired": true}),
        Raw { page_type, bytes } => json!({"type": "raw", "page_type": page_type, "bytes": bytes}),
    }
}

fn dks_json(d: &m::DksTravel) -> Value {
    json!({"slot": d.slot, "points_raw": d.points_raw, "points_mm": d.points_mm,
           "actions": d.actions, "trigger_masks": d.trigger_masks})
}

fn run(fun: &str, a: &[Value]) -> Value {
    match fun {
        "page_size" => res(m::page_size(u(&a[0])), |v| json!(v)),
        "act_records_per_frame" => res(m::act_records_per_frame(u(&a[0])), |v| json!(v)),
        "act_page_offsets" => res(m::act_page_offsets(u(&a[0])), |v| json!(v)),
        "custom_led_page_offsets" => res(m::custom_led_page_offsets(u(&a[0])), |v| json!(v)),
        "mm_to_raw" => json!(m::mm_to_raw(f(&a[0]))),
        "raw_to_mm" => json!(m::raw_to_mm(i(&a[0]))),
        "to_report" => json!(m::to_report(&bytes(&a[0]), i(&a[1]))),
        "build_device_info_frames" => res(m::build_device_info_frames(u(&a[0])), |v| json!(v)),
        "build_device_info" => res(m::build_device_info(u(&a[0])), |v| json!(v)),
        "parse_device_info" => res(m::parse_device_info(&bytes(&a[0])), |(v, p)| json!([v, p])),
        "parse_device_status" => res(m::parse_device_status(&bytes(&a[0])), |s| {
            json!({"firmware": s.firmware, "version": s.version, "work_mode": s.work_mode,
                   "battery": s.battery, "charging": s.charging})
        }),
        "build_table_read" => res(
            m::build_table_read(i(&a[0]) as u8, u(&a[1]), opt_usize(&a[2]), b(&a[3]), u(&a[4])),
            |v| json!(v),
        ),
        "build_light_read" => res(m::build_light_read(u(&a[0])), |v| json!(v)),
        "iter_actuation_reads" => res(m::iter_actuation_reads(u(&a[0])), |v| json!(v)),
        "build_config_read_frames" => res(m::build_config_read_frames(u(&a[0])), |v| json!(v)),
        "set_deadzone" => res(m::set_deadzone(&bytes(&a[0]), f(&a[1])), |v| json!(v)),
        "build_config_write_frames" => {
            res(m::build_config_write_frames(&bytes(&a[0]), u(&a[1])), |v| json!(v))
        }
        "build_light" => {
            let p = m::LightParams {
                r: i(&a[1]),
                g: i(&a[2]),
                b: i(&a[3]),
                brightness: i(&a[4]),
                speed: i(&a[5]),
                alpha: i(&a[6]),
                color_mode: i(&a[7]),
            };
            res(m::build_light(i(&a[0]), &p, u(&a[8])), |v| json!(v))
        }
        "build_custom_led_table" => {
            let cols: Vec<[i64; 3]> = a[0]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| {
                    let c = ints(c);
                    [c[0], c[1], c[2]]
                })
                .collect();
            res(m::build_custom_led_table(&cols), |v| json!(v))
        }
        "build_custom_led_read_frames" => res(m::build_custom_led_read_frames(u(&a[0])), |v| json!(v)),
        "build_custom_led_write_frames" => {
            res(m::build_custom_led_write_frames(&bytes(&a[0]), u(&a[1])), |v| json!(v))
        }
        "parse_custom_led_replies" => {
            res(m::parse_custom_led_replies(&listlist(&a[0])), |v| json!(v))
        }
        "build_actuation_frame" => {
            let recs: Vec<Option<m::ActRecordSpec>> = a[1]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| {
                    if r.is_null() {
                        return None;
                    }
                    let r = r.as_array().unwrap();
                    // rt_flags may be a JSON bool (Python True)
                    let flags = r[0].as_bool().map(i64::from).unwrap_or_else(|| i(&r[0]));
                    let g = |k: usize| r.get(k).map(f).unwrap_or(0.0);
                    Some(m::ActRecordSpec {
                        rt_flags: flags,
                        trip_mm: g(1),
                        rt_press_mm: g(2),
                        rt_release_mm: g(3),
                        axis_type: r.get(4).map(i).unwrap_or(0),
                    })
                })
                .collect();
            res(m::build_actuation_frame(u(&a[0]), &recs, b(&a[2]), u(&a[3])), |v| json!(v))
        }
        "parse_actuation_records" => {
            let v = m::parse_actuation_records(&bytes(&a[0]));
            Value::Array(
                v.iter()
                    .map(|r| match r {
                        None => Value::Null,
                        Some(r) => json!([r.rt_flags, r.trip_mm, r.rt_press_mm, r.rt_release_mm,
                                          r.axis_type]),
                    })
                    .collect(),
            )
        }
        "key_record_remap" => json!(m::key_record_remap(i(&a[0]), i(&a[1]))),
        "key_record_macro" => res(m::key_record_macro(i(&a[0]), i(&a[1]), i(&a[2])), |v| json!(v)),
        "key_record_unassigned" => json!(m::key_record_unassigned()),
        "key_record_socd" => res(m::key_record_socd(i(&a[0]), i(&a[1]), i(&a[2])), |v| json!(v)),
        "key_record_rs" => json!(m::key_record_rs(i(&a[0]), i(&a[1]))),
        "key_record_mt" => res(m::key_record_mt(i(&a[0]), i(&a[1]), i(&a[2])), |v| json!(v)),
        "key_record_tgl" => json!(m::key_record_tgl(i(&a[0]))),
        "key_record_dks" => res(m::key_record_dks(i(&a[0])), |v| json!(v)),
        "apply_key_record" => {
            res(m::apply_key_record(&bytes(&a[0]), i(&a[1]), &ints(&a[2])), |v| json!(v))
        }
        "apply_paired_key_record" => res(
            m::apply_paired_key_record(&bytes(&a[0]), i(&a[1]), i(&a[2]), &ints(&a[3])),
            |v| json!(v),
        ),
        "parse_key_record" => res(m::parse_key_record(&ints(&a[0])), |r| key_record_json(&r)),
        "find_paired_key_records" => Value::Array(
            m::find_paired_key_records(&bytes(&a[0]))
                .into_iter()
                .map(|(k, v)| json!([k, v]))
                .collect(),
        ),
        "parse_key_table" => res(m::parse_key_table(&bytes(&a[0])), |v| {
            Value::Array(v.iter().map(|(k, r)| json!([k, key_record_json(r)])).collect())
        }),
        "build_key_table_read_frames" => res(m::build_key_table_read_frames(u(&a[0])), |v| json!(v)),
        "build_key_table_write_frames" => {
            res(m::build_key_table_write_frames(&bytes(&a[0]), u(&a[1])), |v| json!(v))
        }
        "parse_key_table_replies" => {
            res(m::parse_key_table_replies(&listlist(&a[0])), |v| json!(v))
        }
        "dks_mm_to_raw" => res(m::dks_mm_to_raw(f(&a[0])), |v| json!(v)),
        "dks_raw_to_mm" => json!(m::dks_raw_to_mm(i(&a[0]))),
        "dks_slot_record" => {
            res(m::dks_slot_record(&floats(&a[0]), &ints(&a[1]), &ints(&a[2])), |v| json!(v))
        }
        "build_dks_table" => {
            let slots: BTreeMap<i64, Vec<i64>> = a[0]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.parse().unwrap(), ints(v)))
                .collect();
            res(m::build_dks_table(&slots), |v| json!(v))
        }
        "build_dks_travel_read_frames" => {
            res(m::build_dks_travel_read_frames(u(&a[0])), |v| json!(v))
        }
        "build_dks_travel_write_frames" => {
            res(m::build_dks_travel_write_frames(&bytes(&a[0]), u(&a[1])), |v| json!(v))
        }
        "build_dks_travel_frames" => res(
            m::build_dks_travel_frames(&floats(&a[0]), i(&a[1]), &ints(&a[2]), &ints(&a[3]), u(&a[4])),
            |v| json!(v),
        ),
        "parse_dks_travel" => res(m::parse_dks_travel(&ints(&a[0]), i(&a[1])), |d| dks_json(&d)),
        "parse_dks_table" => res(m::parse_dks_table(&bytes(&a[0])), |v| {
            Value::Array(v.iter().map(|d| json!([d.slot, dks_json(d)])).collect())
        }),
        "parse_dks_travel_replies" => {
            res(m::parse_dks_travel_replies(&listlist(&a[0])), |v| json!(v))
        }
        "encode_macro_events" => res(m::encode_macro_events(&events(&a[0])), |v| json!(v)),
        "decode_macro_events" => res(m::decode_macro_events(&bytes(&a[0])), |v| json!(v)),
        "macro_body_size" => json!(m::macro_body_size(i(&a[0]))),
        "build_macro_table" => {
            let t: BTreeMap<i64, Vec<(i64, i64, bool)>> = a[0]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.parse().unwrap(), events(v)))
                .collect();
            res(m::build_macro_table(&t), |v| json!(v))
        }
        "parse_macro_header" => res(m::parse_macro_header(&bytes(&a[0])), |v| json!(v)),
        "parse_macro_table" => res(m::parse_macro_table(&bytes(&a[0])), |v| {
            Value::Array(v.iter().map(|(s, ev)| json!([s, ev])).collect())
        }),
        "build_macro_read_frames" => res(m::build_macro_read_frames(u(&a[0])), |v| json!(v)),
        "build_macro_count_read" => {
            res(m::build_macro_count_read(u(&a[0]), u(&a[1])), |v| json!(v))
        }
        "build_macro_body_read_frames" => {
            res(m::build_macro_body_read_frames(u(&a[0]), i(&a[1]), u(&a[2])), |v| json!(v))
        }
        "build_macro_write_frames" => {
            res(m::build_macro_write_frames(&bytes(&a[0]), u(&a[1])), |v| json!(v))
        }
        "parse_macro_replies" => res(m::parse_macro_replies(&listlist(&a[0])), |v| json!(v)),
        other => panic!("golden case for unported function {other}"),
    }
}

fn consts() -> BTreeMap<&'static str, Value> {
    let mut c: BTreeMap<&'static str, Value> = BTreeMap::new();
    macro_rules! k {
        ($($n:ident),* $(,)?) => { $( c.insert(stringify!($n), json!(m::$n)); )* };
    }
    k!(MAGIC, REPLY_MAGIC, FRAME_LEN, FRAME_LEN_WIRELESS, PAYLOAD_START, PAGE, TRIGGER_UNIT_MM,
       CMD_DEVICE_INFO, CMD_CONFIG_READ, CMD_KEY_TABLE_READ, CMD_TABLE12_READ, CMD_LIGHT_READ,
       CMD_GET_CUSTOM_LED, CMD_TABLE14_READ, CMD_MACRO_READ, CMD_ACTUATION_READ,
       CMD_DKS_TRAVEL_READ, CMD_CONFIG_WRITE, CMD_KEY_TABLE_WRITE, CMD_LIGHTING,
       CMD_SET_CUSTOM_LED, CMD_MACRO_WRITE, CMD_ACTUATION, CMD_DKS_TRAVEL_WRITE,
       CONFIG_TABLE_SIZE, KEY_TABLE_SIZE, TABLE12_SIZE, KEY_RECORD_SIZE, KEY_RECORD_COUNT,
       KEY_WRITABLE_RECORDS, KEY_TABLE_WRITE_SIZE, KEY_PAGE_UNASSIGNED, KEY_PAGE_MOUSE,
       KEY_PAGE_KEYBOARD, KEY_PAGE_CONSUMER, KEY_PAGE_MACRO, KEY_PAGE_DKS, KEY_PAGE_MOD_TAP,
       KEY_PAGE_TOGGLE, KEY_PAGE_SOCD, KEY_PAGE_RS, KEY_PAGE_SYSTEM, PAGE_TYPE_UNASSIGNED,
       PAGE_TYPE_MOUSE, PAGE_TYPE_REMAP, PAGE_TYPE_CONSUMER, PAGE_TYPE_MACRO, PAGE_TYPE_DKS,
       PAGE_TYPE_MT, PAGE_TYPE_TGL, PAGE_TYPE_SOCD, PAGE_TYPE_RS, PAGE_TYPE_SYSTEM,
       SOCD_MODE_KEY1_PRIORITY, MT_DELAY_CAPTURED_DEFAULT, MT_DELAY_UNIT_MS, DKS_TABLE_SIZE,
       DKS_SLOT_SIZE, DKS_SLOT_COUNT, DKS_USABLE_SLOTS, DKS_TRAVEL_POINTS, DKS_TRAVEL_UNIT_MM,
       DKS_ACTION_SLOTS, DKS_TRIGGER_MASK_OFFSET, MACRO_SLOTS, MACRO_HEADER_SIZE,
       MACRO_EVENT_SIZE, MACRO_EVENT_DOWN, MACRO_EVENT_UP, MACRO_PLAY_ONCE, MACRO_PLAY_REPEAT,
       MACRO_PLAY_UNTIL_PRESSED, ACT_TABLE_SIZE, ACT_RECORD_SIZE, ACT_RECORDS_PER_FRAME,
       CUSTOM_LED_COUNT, CUSTOM_LED_RECORD_SIZE, CUSTOM_LED_TABLE_SIZE, TABLE14_SIZE,
       CONFIG_DEADZONE_OFFSET, DEVICE_INFO_SIZE, DANGEROUS_CMDS, PAIRED_PAGE_TYPES,
       SOCD_MODES_UNVERIFIED, SOCD_MODES_KNOWN, DKS_ACTION_OFFSETS, ACT_PAGE_OFFSETS,
       CUSTOM_LED_PAGE_OFFSETS, LIGHT_MODE_STATIC, LIGHT_MODE_SINGLE_POINT,
       LIGHT_MODE_SINGLE_EXTINGUISH, LIGHT_MODE_TWINKLING_STARS, LIGHT_MODE_SNOWFLAKES,
       LIGHT_MODE_RIOT_OF_FLOWERS, LIGHT_MODE_DYNAMIC_BREATHING, LIGHT_MODE_SPECTRAL_CYCLING,
       LIGHT_MODE_COLORFUL_SPRINGS, LIGHT_MODE_COLORFUL_DIVERSE, LIGHT_MODE_GO_WITH_THE_FLOW,
       LIGHT_MODE_TWIST_OF_FATE, LIGHT_MODE_VERGE_OF_EXPLODING, LIGHT_MODE_KILL_TWO_BIRDS,
       LIGHT_MODE_RIPPLE_SPREAD, LIGHT_MODE_FLOWING, LIGHT_MODE_MOUNTAINS,
       LIGHT_MODE_SLANTING_WIND, LIGHT_MODE_SHUTTLING, LIGHT_MODE_CUSTOM);
    c.insert("LIGHT_MODE_NAMES", json!(m::LIGHT_MODE_NAMES));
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
fn mini60_protocol_matches_python_reference() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/mini60.json");
    let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(cases.len() >= 500, "golden file looks truncated");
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
