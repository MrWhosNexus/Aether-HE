"""Golden KeyMap for rust/aether-device: what the Python reference
(device_state.KeyMap over ui/keymap.json) derives. Reference only; no HID.

Run (from the repo root):  python tools/golden/gen_keymap_golden.py
"""
import json
import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)
import device_state  # noqa: E402

km = device_state.KeyMap()
out = {
    "source": "device_state.KeyMap(ui/keymap.json)",
    "keys": [{"index": e["index"], "name": e["name"], "hid": e["hid"], "x": e["x"], "y": e["y"]}
             for e in (km.by_index[i] for i in km.indices())],
    "code_of_index": {str(i): c for i, c in sorted(km.code_of_index.items())},
    "layer_indices": sorted(km.layer_indices),
}
path = os.path.join(ROOT, "rust", "aether-device", "tests", "golden", "keymap_golden.json")
with open(path, "w", encoding="utf-8", newline="\n") as f:
    json.dump(out, f, indent=1)
    f.write("\n")
print(f"wrote {len(out['keys'])} keys to {os.path.relpath(path, ROOT)}")
