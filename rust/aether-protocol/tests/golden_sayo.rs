//! Replays the golden vectors generated from `protocol_sayo.py`
//! (`tools/golden/gen_sayo_golden.py` -> `tests/golden/sayo.json`).

use aether_protocol::sayo as s;
use serde_json::{json, Value};

fn i(v: &Value) -> i64 {
    v.as_i64().unwrap_or_else(|| panic!("not an int: {v}"))
}
fn bytes(v: &Value) -> Vec<u8> {
    v.as_array().unwrap().iter().map(|x| i(x) as u8).collect()
}
fn res<T>(r: s::Result<T>, ok: impl FnOnce(T) -> Value) -> Value {
    match r {
        Ok(v) => ok(v),
        Err(e) => json!({ "error": e.python_name() }),
    }
}

fn run(fun: &str, a: &[Value]) -> Value {
    match fun {
        "checksum" => json!(s::checksum(&bytes(&a[0]))),
        "build_packet" => {
            let owned: Vec<(i64, i64, Vec<u8>)> = a[0]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| (i(&c[0]), i(&c[1]), bytes(&c[2])))
                .collect();
            let cmds: Vec<(i64, i64, &[u8])> = owned.iter().map(|(c, x, d)| (*c, *x, d.as_slice())).collect();
            res(s::build_packet(&cmds, i(&a[1]), i(&a[2]), i(&a[3]) as usize), |v| json!(v))
        }
        "build_lighting" => res(s::build_lighting(i(&a[0]), i(&a[1])), |v| json!(v)),
        "build_key_analog_raw" => res(s::build_key_analog_raw(i(&a[0]), &bytes(&a[1]), i(&a[2])), |v| json!(v)),
        "build_key_poll" => res(s::build_key_poll(i(&a[0]), i(&a[1])), |v| json!(v)),
        "build_save" => res(s::build_save(i(&a[0])), |v| json!(v)),
        other => panic!("golden case for unported function {other}"),
    }
}

fn consts() -> Vec<(&'static str, Value)> {
    macro_rules! c {
        ($($n:ident),*) => { vec![ $( (stringify!($n), json!(s::$n)) ),* ] };
    }
    let mut v = c!(PACKET_SIZE_FF12, PACKET_SIZE_FF11, REPORT_ID_FF12, REPORT_ID_FF11, USAGE_PAGE_FF12,
        USAGE_PAGE_FF11, DEFAULT_ECHO, CMD_CONFIG, CMD_SAVE, CMD_REBOOT, CMD_KEY_POLL, CMD_KEY_ANALOG,
        CMD_LIGHTING, SAVE_MAGIC, LIGHT_MODE_0, LIGHT_MODE_1);
    v.push(("LIGHT_TEMPLATE", json!(&s::LIGHT_TEMPLATE[..])));
    v.push(("CAPTURED_ANALOG_PAYLOAD", json!(&s::CAPTURED_ANALOG_PAYLOAD[..])));
    v
}

#[test]
fn sayo_protocol_matches_python_reference() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/sayo.json");
    let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(cases.len() >= 150, "golden file looks truncated");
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
        if got != c["out"] {
            let cut = |s: String| if s.len() > 300 { format!("{}...", &s[..300]) } else { s };
            failures.push(format!("{}\n  python: {}\n  rust:   {}", cut(label), cut(c["out"].to_string()), cut(got.to_string())));
        }
    }
    assert_eq!(seen, consts.len());
    assert!(failures.is_empty(), "{} of {} cases differ:\n{}", failures.len(), cases.len(), failures.join("\n"));
}
