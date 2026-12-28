//! Replays the golden vectors generated from `protocol_sonix.py`
//! (`tools/golden/gen_sonix_golden.py` -> `tests/golden/sonix.json`).

use aether_protocol::sonix as s;
use serde_json::{json, Value};

fn i(v: &Value) -> i64 {
    v.as_i64().unwrap_or_else(|| panic!("not an int: {v}"))
}
fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}
fn bytes(v: &Value) -> Vec<u8> {
    v.as_array().unwrap().iter().map(|x| i(x) as u8).collect()
}

fn run(fun: &str, a: &[Value]) -> Value {
    match fun {
        "mm_to_raw" => json!(s::mm_to_raw(f(&a[0]))),
        "to_report" => json!(s::to_report(&bytes(&a[0]), i(&a[1]))),
        "build_light" => {
            let p = s::LightParams {
                r: i(&a[1]),
                g: i(&a[2]),
                b: i(&a[3]),
                brightness: i(&a[4]),
                speed: i(&a[5]),
                flag: i(&a[6]),
                alpha: i(&a[7]),
            };
            json!(s::build_light(i(&a[0]), &p))
        }
        "build_actuation_frame" => {
            let recs: Vec<s::ActRecordSpec> = a[1]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| s::ActRecordSpec {
                    enabled: r[0].as_bool().unwrap_or_else(|| i(&r[0]) != 0),
                    mode: i(&r[1]),
                    press_mm: f(&r[2]),
                    release_mm: f(&r[3]),
                })
                .collect();
            json!(s::build_actuation_frame(i(&a[0]), &recs))
        }
        other => panic!("golden case for unported function {other}"),
    }
}

fn consts() -> Vec<(&'static str, Value)> {
    vec![
        ("MAGIC", json!(s::MAGIC)),
        ("FRAME_LEN", json!(s::FRAME_LEN)),
        ("TRIGGER_UNIT_MM", json!(s::TRIGGER_UNIT_MM)),
        ("CMD_LIGHTING", json!(s::CMD_LIGHTING)),
        ("CMD_ACTUATION", json!(s::CMD_ACTUATION)),
        ("LIGHT_MODE_STATIC", json!(s::LIGHT_MODE_STATIC)),
        ("ACT_MODE_FIXED", json!(s::ACT_MODE_FIXED)),
        ("ACT_MODE_RT", json!(s::ACT_MODE_RT)),
    ]
}

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) if x.is_f64() || y.is_f64() => {
            (x.as_f64().unwrap() - y.as_f64().unwrap()).abs() < 1e-12
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(u, v)| same(u, v))
        }
        _ => a == b,
    }
}

#[test]
fn sonix_protocol_matches_python_reference() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/sonix.json");
    let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(cases.len() >= 80, "golden file looks truncated");
    let consts = consts();
    let (mut failures, mut seen) = (Vec::new(), 0);
    for c in &cases {
        let fun = c["fn"].as_str().unwrap();
        let (got, label) = if let Some(name) = fun.strip_prefix("const:") {
            seen += 1;
            let v = consts.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("{name} not ported"));
            (v.1.clone(), name.to_string())
        } else {
            (run(fun, c["args"].as_array().unwrap()), format!("{fun}({})", c["args"]))
        };
        if !same(&got, &c["out"]) {
            failures.push(format!("{label}\n  python: {}\n  rust:   {got}", c["out"]));
        }
    }
    assert_eq!(seen, consts.len());
    assert!(failures.is_empty(), "{} of {} cases differ:\n{}", failures.len(), cases.len(), failures.join("\n"));
}
