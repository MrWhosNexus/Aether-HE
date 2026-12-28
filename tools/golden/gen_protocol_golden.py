"""Generate golden vectors for rust/aether-protocol from the Python reference.

Python is the REFERENCE only (design r3 §0.1): this script calls the shipped
`protocol.py` builders/parsers over a table of inputs and writes their exact
outputs to rust/aether-protocol/tests/golden/win60.json. The Rust tests replay
every case and must match byte for byte. Nothing here touches HID.

Run (from the repo root):  python tools/golden/gen_protocol_golden.py
"""
import json
import os
import random
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)
import protocol as P  # noqa: E402

OUT = os.path.join(ROOT, "rust", "aether-protocol", "tests", "golden", "win60.json")
cases = []


def case(fn, args, call):
    try:
        out = call()
    except (ValueError, TypeError) as e:
        out = {"error": type(e).__name__}
    if isinstance(out, (bytes, bytearray)):
        out = list(out)
    if isinstance(out, dict) and fn == "custom_light_colors":
        out = {str(k): list(v) for k, v in out.items()}
    cases.append({"fn": fn, "args": args, "out": out})


rng = random.Random(20261214)


def body(n=63, **at):
    b = [rng.randrange(256) for _ in range(n)]
    for k, v in at.items():
        b[int(k[1:])] = v
    return b


# ---- lighting -------------------------------------------------------------
case("build_read_light_list", [], P.build_read_light_list)
case("build_read_side_light_list", [], P.build_read_side_light_list)
for mode, bri, spd, fg, bg, dr, fc, pw, side in [
        (0, 4, 2, (255, 0, 0), (0, 0, 0), 0, 0, True, False),
        (7, 5, 3, (1, 2, 3), (250, 251, 252), 4, 1, True, False),
        (2, 0, 0, (0, 255, 128), (9, 9, 9), 1, 0, False, False),
        (10, 3, 1, (300, -1, 256), (0, 0, 0), 5, 1, True, True)]:
    case("build_light", [mode, bri, spd, list(fg), list(bg), dr, fc, pw, side],
         lambda: P.build_light(mode, bri, spd, fg, bg, dr, fc, pw, side))
for rep in ([1, 10, 0, 0, 0, 8, 0, 1, 2, 3, 6, 7, 8, 9, 0, 0, 5, 9] + [0] * 46,
            [1, 2, 0, 0, 0, 5, 1, 0, 0, 4, 5] + [0] * 53,
            [1, 10, 0, 0, 0, 60, 1, 2],
            [1, 3, 0, 0, 0, 8] + [0] * 58,
            [1, 10, 0, 0, 0, 3, 1, 2, 3] + [0] * 55):
    case("parse_light_list", [rep], lambda: P.parse_light_list(rep))

colors = {0: (255, 0, 0), 5: (1, 2, 3), 64: (10, 20, 30), 131: (7, 8, 9), 132: (1, 1, 1)}
for slot in (0, 1):
    case("build_custom_light", [{str(k): list(v) for k, v in colors.items()}, slot],
         lambda: P.build_custom_light(colors, slot=slot))
for slot in (0, 1, 2, -1):
    case("build_read_custom_light", [slot], lambda: P.build_read_custom_light(slot))
for b, slot in [([9, 0x80, 0, 3, 54] + list(range(54)) + [0] * 4, 0),
                ([9, 0x81, 0, 7, 18] + list(range(18)) + [0] * 40, 1),
                ([9, 0x81, 0, 7, 18] + [0] * 58, 0),
                ([9, 0x80, 0, 0, 0] + [0] * 58, 0),
                ([9, 0x80, 0, 0, 70] + [0] * 58, 0)]:
    case("parse_custom_light_chunk", [b, slot], lambda: P.parse_custom_light_chunk(b, slot))
full = [{"page": p, "data": [(p * 54 + i) & 0xFF for i in range(54 if p < 7 else 18)]}
        for p in range(8)]
case("assemble_custom_light_table", [full], lambda: P.assemble_custom_light_table(full))
case("assemble_custom_light_table", [full[:7]], lambda: P.assemble_custom_light_table(full[:7]))
table = bytes((i * 7) & 0xFF for i in range(396))
case("custom_light_colors", [list(table)], lambda: P.custom_light_colors(table))
case("build_read_custom_number", [], P.build_read_custom_number)
for b in ([9, 1, 0, 0, 0] + [0] * 58, [9, 0, 0, 0, 0], [9, 0, 0, 0, 54], [9, 2, 0, 0, 0], [8, 0, 0, 0, 0]):
    case("parse_custom_number", [b], lambda: P.parse_custom_number(b))

# ---- trigger / actuation ---------------------------------------------------
for mm in (0.0, 0.08, 0.1, 0.125, 0.135, 0.145, 0.155, 1.005, 1.7, 2.675, 3.4, -1.0, 0.004, 0.005, 0.015):
    case("mm_to_raw", [mm], lambda: P.mm_to_raw(mm))
for mode, keys, t, i1, i2 in [(0, [0], 170, 1, 1), (12, [0, 21, 22, 43, 131], 340, 15, 30),
                              (13, list(range(0, 132, 5)), 8, 0xFFFF, 0), (0, [175], 1, 1, 1),
                              (0, [176], 1, 1, 1), (0, [5], 0x10000, 1, 1), (0, [-1], 1, 1, 1)]:
    case("build_trigger_raw", [mode, keys, t, i1, i2], lambda: P.build_trigger_raw(mode, keys, t, i1, i2))
for mode, keys, t, p, r in [(0, [10, 11], 1.7, 0.0, 0.0), (12, [64], 0.4, 0.15, 0.3), (13, [3], 3.4, 0.125, 0.135)]:
    case("build_trigger", [mode, keys, t, p, r], lambda: P.build_trigger(mode, keys, t, p, r))
case("build_open_trigger_test", [[0, 1, 2, 100]], lambda: P.build_open_trigger_test([0, 1, 2, 100]))
case("build_close_trigger_test", [], P.build_close_trigger_test)
case("build_reset_trigger", [], P.build_reset_trigger)
for rate in (0, 1, 3, 6, 300):
    case("build_poll_rate", [rate], lambda: P.build_poll_rate(rate))
for idx in (0, 21, 22, 131):
    case("build_remap", [idx], lambda: P.build_remap(idx))
for fn_layer in (False, True):
    case("build_read_keymap_init", [fn_layer], lambda: P.build_read_keymap_init(fn_layer))
raw528 = bytes((i * 3) & 0xFF for i in range(528))
case("build_fn_keymap_table", [list(raw528)], lambda: P.build_fn_keymap_table(raw528))
case("build_fn_keymap_table", [list(raw528[:100])], lambda: P.build_fn_keymap_table(raw528[:100]))
case("build_base_keymap_raw", [list(raw528)], lambda: P.build_base_keymap_raw(raw528))
for a, b in ((8, 0), (8, 1), (300, 2)):
    case("build_revise", [a, b], lambda: P.build_revise(a, b))
for start, anyk in ((True, False), (False, False), (True, True), (False, True)):
    case("build_calibration", [start, anyk], lambda: P.build_calibration(start, anyk))
for idx in (0, 22, 23, 131):
    case("build_read_trigger_config", [idx], lambda: P.build_read_trigger_config(idx))
for b in ([0x21, 0, 0, 0, 0x0c, 5, 0, 0xaa, 0xaa, 1, 1, 0, 0, 0, 0, 1, 0] + [0] * 46,
          body(n=63, b0=33, b5=5),
          [0x21, 0, 0, 0, 0x0c, 5, 0, 0xaa],
          body(n=63, b0=33, b5=1),
          body(n=63, b0=7, b5=5)):
    case("parse_trigger_config", [b], lambda: P.parse_trigger_config(b))
for b in (body(n=63, b0=33, b5=1), [33, 0, 0, 0, 5, 1, 2, 3, 0x2c, 0x01]):
    case("parse_trigger_read", [b], lambda: P.parse_trigger_read(b))

# ---- SOCD / misc / info ----------------------------------------------------
for on in (True, False):
    case("build_prcs_power", [on], lambda: P.build_prcs_power(on))
for lst in ([], [{"model": 1, "key1_hid": 4, "key2_hid": 7}],
            [{"model": m % 4, "key1_hid": 4 + m, "key2_hid": 30 + m} for m in range(13)],
            [{"model": 4, "key1_hid": 4, "key2_hid": 7}],
            [{"model": 0, "key1_hid": 1, "key2_hid": 2}] * 21):
    case("build_prcs", [lst], lambda: P.build_prcs(lst))
for m in (0, 1, 2):
    case("build_gamepad_mode", [m], lambda: P.build_gamepad_mode(m))
for args in ((False, False, False, False, True), (True, True, False, True, False)):
    case("build_win_lock", list(args), lambda: P.build_win_lock(*args))
case("build_reset_keyboard", [], P.build_reset_keyboard)
for b in ([20, 0, 0, 0, 1, 1, 0], [20, 0, 0, 0, 1, 0, 0], [20, 3, 0, 0, 1, 1, 0],
          [33, 0, 0, 0, 24, 6, 0], [33, 0, 0, 0, 24, 8, 0], [33, 0, 0, 0, 24, 8, 1],
          [33, 0, 0, 0, 24, 15, 0], [33, 0, 0, 0, 24, 16, 0], [33, 0, 0, 0, 12, 6, 0], [20, 0, 0]):
    case("dangerous_command_reason", [b], lambda: P.dangerous_command_reason(b))
case("build_heartbeat", [], P.build_heartbeat)
for on in (True, False):
    case("build_music_rhythm", [on], lambda: P.build_music_rhythm(on))
case("build_device_info_query", [], P.build_device_info_query)
for b in ([13, 0, 0, 0, 12] + list(b"W669,34,KB,S") + [0] * 46,
          [13, 0, 0, 1, 20] + list(b"Apr 15 2026\x00junk!!!!") + [0] * 38,
          [13, 0, 0, 0, 3] + [0xC3, 0x28, 0x41] + [0] * 55,
          [12, 0, 0, 0, 0, 0]):
    case("parse_device_info", [b], lambda: P.parse_device_info(b))
for b in ([1, 0, 0, 0, 0x11, 0, 0, 0, 1, 77, 0, 0, 0, 0, 1, 0, 0, 0x7f, 0x00, 0, 0, 1, 1] + [0] * 40,
          [1, 0, 0, 0, 0x11, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0x80, 0x1d, 0, 0, 0, 0] + [0] * 40,
          [1, 0, 0, 0, 0x10] + [0] * 58, [1, 0, 0, 0, 0x11]):
    case("parse_init_info", [b], lambda: P.parse_init_info(b))
case("build_read_max_trigger_travel", [], P.build_read_max_trigger_travel)
for b, hp in (([0x21, 0, 0, 0, 6, 4, 0x54, 1, 1, 1, 8] + [0] * 52, False),
              ([0x21, 0, 0, 0, 6, 4, 0x54, 0, 1, 1, 8] + [0] * 52, True),
              ([0x21, 0, 0, 0, 6, 5, 0x54, 1, 1, 1, 8], False)):
    case("parse_max_trigger_travel", [b, hp], lambda: P.parse_max_trigger_travel(b, hp))

os.makedirs(os.path.dirname(OUT), exist_ok=True)
with open(OUT, "w", encoding="utf-8", newline="\n") as f:
    json.dump({"source": "protocol.py", "cases": cases}, f, indent=0, separators=(",", ":"))
    f.write("\n")
print(f"wrote {len(cases)} cases to {os.path.relpath(OUT, ROOT)}")
