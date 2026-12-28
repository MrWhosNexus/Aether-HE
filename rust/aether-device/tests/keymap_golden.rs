//! KeyMap must derive exactly what the Python reference derives from the same
//! layout file (tools/golden/gen_keymap_golden.py -> tests/golden/keymap_golden.json).

use aether_device::KeyMap;
use serde_json::Value;

#[test]
fn keymap_matches_python_reference() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let km = KeyMap::from_json(&std::fs::read_to_string(format!("{root}/ui/keymap.json")).unwrap())
        .unwrap();
    let gold: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/keymap_golden.json"))
            .unwrap(),
    )
    .unwrap();
    let keys = gold["keys"].as_array().unwrap();
    assert_eq!(km.keys.len(), keys.len());
    for (k, g) in km.keys.iter().zip(keys) {
        assert_eq!(k.index as u64, g["index"].as_u64().unwrap());
        assert_eq!(k.name, g["name"].as_str().unwrap());
        assert_eq!(k.hid as u64, g["hid"].as_u64().unwrap());
        assert_eq!(k.x, g["x"].as_f64().unwrap());
        assert_eq!(k.y, g["y"].as_f64().unwrap());
    }
    let codes = gold["code_of_index"].as_object().unwrap();
    assert_eq!(km.code_of_index.len(), codes.len());
    for (i, c) in codes {
        assert_eq!(km.code_of(i.parse().unwrap()), Some(c.as_str().unwrap()), "index {i}");
    }
    let layers: Vec<usize> =
        gold["layer_indices"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as usize).collect();
    assert_eq!(km.layer_indices.iter().copied().collect::<Vec<_>>(), layers);
}
