"""Generate golden vectors for rust/aether-protocol/src/magnet.rs from the Python reference.

Python is the REFERENCE only: this script calls every public builder/parser of
`protocol_magnet.py` over a table of inputs and writes the exact outputs to
rust/aether-protocol/tests/golden/magnet.json as [{"fn","args","out"}]. The Rust
test (tests/golden_magnet.rs) replays every case and must match exactly.
Nothing here touches HID.

Run (from the repo root):  python tools/golden/gen_magnet_golden.py
"""
import json
import os
import random
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)
import protocol_magnet as M  # noqa: E402

OUT = os.path.join(ROOT, "rust", "aether-protocol", "tests", "golden", "magnet.json")
cases = []
rng = random.Random(20261216)


def case(fn, args, call, post=None):
    try:
        out = call()
        if post:
            out = post(out)
    except (ValueError, IndexError, KeyError) as e:
        out = {"error": type(e).__name__}
    if isinstance(out, (bytes, bytearray)):
        out = list(out)
    cases.append({"fn": fn, "args": args, "out": out})


def lst(x):
    return [list(f) for f in x]


def rnd(n):
    return [rng.randrange(256) for _ in range(n)]


# ---- framing ---------------------------------------------------------------
pk = M.frame(0x18, [1, 2, 3])
for pkt in (pk, M.frame(0x2A, [], 0xFF), M.frame(0x00, [0xFF] * 60), rnd(64), [0x5C, 0, 0, 0],
            [0x5C, 61, 1, 2] + [0] * 60, [0x5C, 5], [0x5C], [], [0x5C, 3, 1, 0, 9], [0x5C, 3, 1, 0, 9, 9, 9],
            [255, 255, 255, 0] + [255] * 60, [0x5C, 60, 0x18, 0] + [7] * 60):
    case("checksum", [pkt], lambda: M.checksum(pkt))
for cmd, payload, fill in [(0x18, [], 0), (0x18, [1, 2, 3], 0), (0x2A, [1, 2, 3, 4, 5], 0xFF),
                           (0x1FF, [256, -1, 0x1FF], 0x100), (0x00, [0xFF] * 60, 0),
                           (0x00, [0] * 61, 0), (-1, [1], -1), (0x23, list(range(60)), 0x55),
                           (0x23, list(range(59)), 0x55)]:
    case("frame", [cmd, payload, fill], lambda: M.frame(cmd, payload, fill))
for pkt in (pk, [], rnd(64), M.frame(0x2A, [1, 2])):
    case("to_report", [pkt], lambda: M.to_report(pkt))
bad_sum = list(pk)
bad_sum[3] ^= 1
bad_len = list(pk)
bad_len[1] = 61
bad_len[3] = M.checksum(bad_len)
bad_magic = list(pk)
bad_magic[0] = 0x5D
for pkt in (pk, bad_sum, bad_len, bad_magic, pk[:63], pk + [0], [], M.frame(0x2A, [1], 0xFF),
            M.frame(0, [0xFF] * 60)):
    case("is_valid", [pkt], lambda: M.is_valid(pkt))

# ---- lighting ----------------------------------------------------------------
# (mode, brightness, speed, power, direction, sleep_min, static_mode, color_slot, super_response, block)
EDITED = M.block_with_palette_slot(M.LIGHT_BLOCK, 2, (5, 6, 7))
DFLT = (4, 3, True, False, None, 0, 0, False, None)
for args in [(0,), (21,), (22,), (-5,), (7, 4, 3, True, False, 2, 0, 0, False),
             (3, 0, 0, False, True, 0, 0, 0, True), (3, 9, 9, True, True, 300, 300, 300, False),
             (3, -1, -1, True, False, -1, -1, -1, False), (10, 2, 4, True, False, 255, 255, 255, True),
             (7, 4, 3, True, False, 30, 3, None, False), (7, 4, 3, True, False, None, 3, 5, False, list(EDITED))]:
    full = list(args) + list(DFLT[len(args) - 1:])
    case("build_lighting", full, lambda: M.build_lighting(*full))
for slot, rgb in [(0, (9, 9, 9)), (6, (256, -1, 300)), (7, (1, 2, 3)), (-1, (1, 2, 3))]:
    case("block_with_palette_slot", [list(M.LIGHT_BLOCK), slot, list(rgb)],
         lambda: M.block_with_palette_slot(M.LIGHT_BLOCK, slot, rgb))
for blk in (M.LIGHT_BLOCK, EDITED):
    case("palette_from_block", [list(blk)], lambda: [list(c) for c in M.palette_from_block(blk)])
case("build_lighting_read", [], M.build_lighting_read)
case("build_ambient_read", [], M.build_ambient_read)

# ---- per-key colour / config ------------------------------------------------------
for k, r, g, b in [(0x29, 255, 0, 0), (0x01, 1, 2, 3), (0x1FF, 300, -1, 256), (0xE6, 0, 0, 0)]:
    case("build_key_rgb", [k, r, g, b], lambda: M.build_key_rgb(k, r, g, b))
for ids in (list(M.KEY_ORDER), list(M.KEY_ORDER)[:14], list(M.KEY_ORDER)[:15], list(M.KEY_ORDER)[:1], [],
            [0x1FF, -1, 0]):
    case("build_key_rgb_read", [ids], lambda: lst(M.build_key_rgb_read(ids)))
for prop in (0, 4, 0x14, 25, 0x1FF, -1):
    case("build_key_config_read", [prop, list(M.KEY_ORDER)], lambda: lst(M.build_key_config_read(prop, M.KEY_ORDER)))
case("build_key_config_read", [4, []], lambda: lst(M.build_key_config_read(4, [])))
case("build_key_config_read", [4, [0x29, 0x1E]], lambda: lst(M.build_key_config_read(4, [0x29, 0x1E])))
for recs in ([], [(0x29, 4, 1700)], [(0x29, 4, 1700)] * 14, [(0x29, 4, 1700)] * 15,
             [(k, 8, k * 300) for k in range(40)], [(0x1FF, 0x1FF, 0x1FFFF)], [(1, 2, -1)],
             [(1, 2, 65535), (3, 4, 256)]):
    case("build_key_config_write", [[list(r) for r in recs]], lambda: lst(M.build_key_config_write(recs)))
for mm in (0, 0.1, 0.0999, 1.7, 3.4, 3.5, 100, -1, 0.1005, 0.1234, 0.0005, 1.2345, 2.675, 0.3, 1.5):
    case("mm_to_um", [mm, M.TRAVEL_MIN_MM, M.TRAVEL_MAX_MM], lambda: M.mm_to_um(mm))
case("mm_to_um", [9, 0.2, 3.3], lambda: M.mm_to_um(9, 0.2, 3.3))
for v in (0, 0x08, 0x10, 0x28, 0xFF, 0x1234):
    case("split_mode", [v], lambda: list(M.split_mode(v)))
for touch, adv in [(0, 0), (1, 8), (2, 8), (0x1F, 0x1F), (-1, -1)]:
    case("mode_value", [touch, adv], lambda: M.mode_value(touch, adv))
for um in (0, 50, 59, 60, 61, 100, 1500, 3400, 3401, 99999, -5):
    case("standard_rt_dead_um", [um], lambda: M.standard_rt_dead_um(um))
    case("dead_um", [um], lambda: M.dead_um(um))
ADV = {0x29: 0, 0x1E: 8, 0x07: 6}
DEAD = {0x29: (150, 2000), 0x07: (-1, 40)}
# (keys, travel, mode, adv, press, release, dead)
for ids, tr, mode, adv, pr, rl, dead in [
        ([0x29, 0x1E], 1.7, 0, ADV, None, None, {}), ([0x29, 0x1E], 1.7, 12, ADV, 0.05, 0.05, DEAD),
        ([0x29, 0x1E, 0x07], 0.3, 13, ADV, 0.0, 0.0, DEAD), ([0x29], 5, 13, ADV, 0.123, 4.5, {}),
        ([0x29, 0x07], 1.5, 0, ADV, 0.1, 0.1, DEAD), ([0x29], 2.0, 12, ADV, 0.01, None, {}),
        ([], 1, 12, ADV, 0.05, 0.05, {}), ([0x29], 1, 2, ADV, None, None, {}),
        ([0x29, 0x1F], 1, 0, ADV, None, None, {}), ([0x29], 0.05, 13, ADV, 0.0151, -1, {})]:
    case("actuation_records",
         [ids, tr, mode, [list(i) for i in adv.items()], pr, rl, [[k, list(v)] for k, v in dead.items()]],
         lambda: [list(r) for r in M.actuation_records(ids, tr, mode, adv_by_key=adv, press_mm=pr,
                                                       release_mm=rl, dead_by_key=dead)])
for dead, skip in [({}, []), (DEAD, []), (DEAD, [0x29]), ({0x07: (40, 1001), 0x04: (0, 5)}, [0x04, 0x07])]:
    case("deadband_records", [[[k, list(v)] for k, v in dead.items()], skip],
         lambda: [list(r) for r in M.deadband_records(dead, set(skip))])
for recs in ([], [(0x29, (1, 2, 3))], [(k, (i, 300, -1)) for i, k in enumerate(M.KEY_ORDER)],
             [(0x1FF, (0, 0, 0))] * 15):
    case("build_key_rgb_batch", [[[k, list(c)] for k, c in recs]], lambda: lst(M.build_key_rgb_batch(recs)))

# ---- replies -----------------------------------------------------------------------------
ok = [0xDC, 3, 0x98, 0, 0, 1, 2] + [0] * 57
for rep in (ok, [0] + ok, [0x5C, 2, 0x18, 0, 7, 8], [0xAA] + ok[1:], ok[:4], [], [0xDC, 0, 0x98, 0, 0],
            [0xDC, 61, 0x98, 0] + [0] * 61, [0xDC, 9, 0x98, 0, 1], [0xDC, 3, 0xA3, 0, 0, 1, 2]):
    case("reply_body", [rep, M.CMD_LIGHTING], lambda: M.reply_body(rep, M.CMD_LIGHTING))
for body in ([0, 4, 8, 0x28, 0, 7, 8, 0x10, 1, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0], [], [0], [0, 4, 8, 1],
             [0, 4, 0xFF, 1, 1, 5, 5, 5]):
    case("parse_key_config_reply", [body], lambda: [list(r) for r in M.parse_key_config_reply(body)])
for body in ([0, 1, 0x09, 0x01], [0, 1, 0xFF, 0xF2, 9], [0, 2, 9, 1], [0, 1, 9]):
    case("parse_version", [body], lambda: M.parse_version(body), lambda v: None if v is None else list(v))
for body in ([0, 0x25, 10, 100, 0, 0x48, 0x0D], [0, 0x25, 10, 0, 0, 0, 0], [0, 0x25, 1, 9, 0, 9, 0],
             [0, 0x26, 10, 100, 0, 0x48, 0x0D], [0, 0x25, 10, 100, 0, 0x48]):
    case("parse_travel_limits", [body], lambda: M.parse_travel_limits(body))
for body in ([0, 0x26] + list(b"  WIN 68 HE MAX \x00junk"), [0, 0x26, 0], [0, 0x26, 0xFF, 0x41],
             [0, 0x26] + [65] * 40, [0, 0x25, 65], [0, 0x26]):
    case("parse_device_name", [body], lambda: M.parse_device_name(body))
full = [0] + list(EDITED) + [0x13, 4, 9, 2, 30, 3, 5]
for body in (full, full[:43], full[:42], full + [1, 2], [0] * 44):
    case("parse_lighting_reply", [body], lambda: M.parse_lighting_reply(body),
         lambda v: None if v is None else dict(v, block=list(v["block"])))

# ---- other reads ------------------------------------------------------------------------
case("build_hello", [], M.build_hello)
for sub in (0x01, 0x21, 0x22, 0x25, 0x26, 0x76, 0x1FF, -1):
    case("build_sys_query", [sub], lambda: M.build_sys_query(sub))
case("build_global_travel_read", [], M.build_global_travel_read)
for page in (0, 1, 2, 3, 127, 128, -1):
    case("build_hid_matrix_read", [page], lambda: M.build_hid_matrix_read(page))

# ---- travel matrix ------------------------------------------------------------------------
for half in (1, 2, 0, 3, -1):
    case("build_travel_request", [half], lambda: M.build_travel_request(half))
head = [0x5C, 0, 0x92, 0, 0, 0x02] + [0] * 126
for rep in (head, [0xDC, 0, 0x92, 0, 0, 0x02], [0x5C, 0, 0x92, 0, 0, 0x03], [0x5C, 0, 0x12, 0, 0, 2],
            [0x5C, 0, 0x92, 0, 0], [], [0x5D, 0, 0x92, 0, 0, 2], [0x5C, 0, 0x92, 0, 0, 2, 9, 9]):
    case("is_travel_reply_head", [rep], lambda: M.is_travel_reply_head(rep))
data = [0x5C, 0, 0x92, 0, 0, 2]
for i in range(63):
    um = [0, 29, 30, 31, 1700, 4499, 4500, 4501, 65535, 1000, 250][i % 11]
    data += [um & 0xFF, um >> 8]
for d, half in [(data, 1), (data, 2), (data, 0), (data, 3), (data[:131], 1), (data + [1, 2, 3], 1), ([], 1),
                (rnd(132), 1), (rnd(200), 2)]:
    case("parse_travel_reply", [d, half],
         lambda: [[k, v] for k, v in M.parse_travel_reply(d, half).items()])

# ---- SOCD ---------------------------------------------------------------------------------
# (key1, key2, model, bind, delay_ms, value1, value2)
for args in [(0x04, 0x07, 0, 0, 0, None, None), (0x04, 0x07, 1, 0, 0, None, None), (0x04, 0x07, 4, 0, 0, None, None),
             (0x04, 0x07, 5, 0, 0, None, None), (0x1FF, -1, 2, 1, 10, None, None),
             (0x50, 0x4F, 3, 1, 999, 0x1234, 0x1FFFF), (0, 0, 2, 5, -3, 7, None), (4, 7, 1, 0, 25, 9, 9)]:
    case("build_socd", list(args), lambda: M.build_socd(*args[:3], bind=args[3], delay_ms=args[4],
                                                        value1=args[5], value2=args[6]))

# ---- constants --------------------------------------------------------------------------------
CONSTS = ["REPORT_ID", "FRAME_LEN", "MAGIC", "CHECKSUM_SEED", "OP_READ", "OP_WRITE", "CMD_SYS", "CMD_HELLO",
          "CMD_TRAVEL_MATRIX", "CMD_LIGHTING", "CMD_AMBIENT", "CMD_KEY_CONFIG", "CMD_GLOBAL_TRAVEL",
          "CMD_KEY_RGB", "CMD_HID_MATRIX", "CMD_SOCD", "RECORDS_PER_FRAME", "RECORD_PAYLOAD_LEN",
          "LIGHT_FLAG_POWER", "LIGHT_FLAG_DIRECTION", "LIGHT_FLAG_SUPER_RESPONSE", "LIGHT_MODE_STATIC",
          "LIGHT_MODE_CUSTOM", "LIGHT_MODE_MAX", "LIGHT_LEVEL_MAX", "PROP_REMAP", "PROP_ACTUATION",
          "PROP_ACTUATION_2", "PROP_MODE", "PROP_RT_PRESS", "PROP_RT_RELEASE", "TOUCH_FIXED", "TOUCH_RAPID",
          "TRAVEL_MIN_MM", "TRAVEL_MAX_MM", "TRAVEL_COLS", "TRAVEL_HALF_KEYS", "TRAVEL_REPLY_CMD",
          "TRAVEL_REPLY_LEN", "TRAVEL_UM_MIN", "TRAVEL_UM_MAX", "LIGHT_BLOCK_LEN", "LIGHT_SLEEP_CAPTURED",
          "PALETTE_SLOTS", "PALETTE_OFFSET", "STATIC_SPECTRUM", "EFFECT_SPECTRUM", "LIGHT_EFFECT_MIN",
          "LIGHT_EFFECT_MAX", "PROP_DEAD_TOP", "PROP_DEAD_BOTTOM", "TOUCH_GLOBAL", "ADV_NONE", "ADV_SOCD",
          "DEAD_MAX_UM", "DEAD_DEFAULT_UM", "STANDARD_RT_DEAD_GAP_UM", "STANDARD_RT_DEAD_MIN_UM",
          "STANDARD_RT_DEAD_MAX_UM", "MODE_FIXED", "MODE_RT_STANDARD", "MODE_RT_CONTINUOUS", "SOCD_DELAY_MAX_MS",
          "SOCD_BIND_POSITION", "SOCD_BIND_VALUES"]
consts = {n: getattr(M, n) for n in CONSTS}
consts["KEY_ORDER"] = list(M.KEY_ORDER)
consts["LIGHT_BLOCK"] = list(M.LIGHT_BLOCK)
consts["LIGHT_READ_PAYLOAD"] = list(M.LIGHT_READ_PAYLOAD)
consts["LIGHT_EFFECTS"] = [list(e) for e in M.LIGHT_EFFECTS]
consts["SOCD_MODELS"] = list(M.SOCD_MODELS)
consts["REPLY_MAGICS"] = list(M.REPLY_MAGICS)
consts["PROTOCOL_SOCD_V4"] = list(M.PROTOCOL_SOCD_V4)
for n, v in consts.items():
    cases.append({"fn": "const:" + n, "args": [], "out": v})

with open(OUT, "w", encoding="utf-8") as fh:
    json.dump(cases, fh, separators=(",", ":"))
    fh.write("\n")
print(f"wrote {len(cases)} cases -> {OUT}")
