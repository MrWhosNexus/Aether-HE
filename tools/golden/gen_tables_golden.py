"""Golden vectors for the WIN60 paged tables (switch cmd 37, dead band cmd 38,
macros cmd 25, base keymap cmd 24) from protocol.py. Nothing here touches HID.

Run (from the repo root):  python tools/golden/gen_tables_golden.py
"""
import json
import os
import random
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)
import protocol as P  # noqa: E402

OUT = os.path.join(ROOT, "rust", "aether-protocol", "tests", "golden", "win60_tables.json")
cases = []
rng = random.Random(1337)


def norm(o):
    if isinstance(o, (bytes, bytearray)):
        return list(o)
    if isinstance(o, tuple):
        return [norm(x) for x in o]
    if isinstance(o, list):
        return [norm(x) for x in o]
    if isinstance(o, dict):
        return {str(k): norm(v) for k, v in o.items()}
    return o


def case(fn, args, call):
    try:
        out = norm(call())
    except (ValueError, TypeError) as e:
        out = {"error": type(e).__name__}
    cases.append({"fn": fn, "args": norm(args), "out": out})


def chunk_body(cmd, sub, page, data):
    b = [cmd, sub, page >> 8, page & 0xFF, len(data)] + list(data)
    return b + [0] * (63 - len(b))


# ---- switch ----
for patch, dflt, base in [({}, 1, None), ({0: 5, 3: 2, 131: 3}, 1, None),
                          ({5: 3}, 2, [rng.randrange(6) for _ in range(132)]),
                          ({7: 1}, 1, [2] * 40), ({200: 3, -1: 2}, 1, None), ({4: 256}, 1, None)]:
    case("build_switch_table", [patch, dflt, base],
         lambda: P.build_switch_table(patch, default_switch=dflt, base_table=base))
case("build_read_switch_list", [], P.build_read_switch_list)
for b in ([37, 0, 0, 0, 6, 0, 4, 1, 2, 3, 5] + [0] * 52, [37, 0, 0, 0, 6, 0, 5, 1, 2, 3, 5] + [0] * 52,
          [37, 1, 0, 0, 6, 0, 4, 1, 2, 3, 5], [37, 0, 0, 0, 1, 0, 0]):
    case("parse_switch_list", [b], lambda: P.parse_switch_list(b))
case("build_read_switch_table", [], P.build_read_switch_table)
sw = [rng.randrange(6) for _ in range(132)]
sw_chunks = [chunk_body(37, 2, p, sw[p * 58:(p + 1) * 58]) for p in range(3)]
for b in sw_chunks + [chunk_body(37, 1, 0, [1, 2]), [37, 2, 0, 0, 0, 0]]:
    case("parse_switch_chunk", [b], lambda: P.parse_switch_chunk(b))
for sel in ([0, 1, 2], [0, 2], [2, 1, 0, 0]):
    chs = [P.parse_switch_chunk(sw_chunks[i]) for i in sel]
    case("assemble_switch_table", [chs], lambda: P.assemble_switch_table(chs))

# ---- dead band ----
for patch, base in [({}, None), ({0: (2, 3), 60: (10, 20)}, None),
                    ({1: (0, 255)}, [rng.randrange(30) for _ in range(264)]),
                    ({1: (5, 5)}, [2] * 100), ({2: (256, 1)}, None), ({999: (1, 1)}, None)]:
    case("build_deadband_table", [patch, base],
         lambda: P.build_deadband_table(patch, base_table=base))
case("build_read_deadband", [], P.build_read_deadband)
db = [rng.randrange(30) for _ in range(264)]
db_chunks = [chunk_body(38, 0, p, db[p * 58:(p + 1) * 58]) for p in range(5)]
for b in db_chunks[:2] + [chunk_body(38, 1, 0, [1]), [38, 0, 0, 0, 70, 0]]:
    case("parse_deadband_chunk", [b], lambda: P.parse_deadband_chunk(b))
for sel in ([0, 1, 2, 3, 4], [0, 1, 2, 4]):
    chs = [P.parse_deadband_chunk(db_chunks[i]) for i in sel]
    case("assemble_deadband_table", [chs], lambda: P.assemble_deadband_table(chs))

# ---- macros ----
ev_ok = [(0, 4, True), (30, 4, False), (120, 5, True), (65535, 5, False)]
long_ev = [(rng.randrange(1000), rng.randrange(256), bool(i % 2)) for i in range(62)]
for slot, ev, rep, mode in [(0, ev_ok, 1, 0), (9, long_ev, 3, 1), (3, [], 1, 0), (2, ev_ok, 65535, 3),
                            (10, ev_ok, 1, 0), (1, ev_ok, 1, 4), (1, ev_ok, 65536, 0),
                            (1, [(0, 256, True)], 1, 0), (1, [(70000, 4, True)], 1, 0),
                            (1, long_ev + [(0, 4, True)], 1, 0)]:
    case("build_macro_packets", [slot, ev, rep, mode],
         lambda: P.build_macro_packets(slot, ev, rep, mode))
    case("build_macro_table", [slot, ev, rep, mode],
         lambda: P.build_macro_table(slot, ev, rep, mode))
for s in (0, 9, 10, -1):
    case("build_read_macro", [s], lambda: P.build_read_macro(s))
tbl = P.build_macro_table(4, ev_ok, 2, 1)
m_chunks = [chunk_body(25, 0x84, p, tbl[p * 58:(p + 1) * 58]) for p in range(5)]
for b, s in [(m_chunks[0], 4), (m_chunks[4], 4), (m_chunks[0], 5), ([25, 0x84, 0, 0, 0, 1], 4)]:
    case("parse_macro_chunk", [b, s], lambda: P.parse_macro_chunk(b, s))
for t in (tbl, [0xFF] * 256, [0] * 256, P.build_macro_table(9, long_ev, 3, 1), [1, 0, 0, 5, 0, 1, 0, 0, 9, 0x10, 0, 7] + [0] * 244):
    case("parse_macro_table", [t], lambda: P.parse_macro_table(t))
for s, h in ((0, 0x10), (9, 300)):
    case("macro_keymap_entry", [s, h], lambda: P.macro_keymap_entry(s, h))
km = [0] * 528
km[96 * 4:96 * 4 + 4] = [0x10, 0x10, 0, 0]
km[95 * 4:95 * 4 + 4] = [0x10, 0x11, 1, 0]
km[3 * 4:3 * 4 + 4] = [0, 4, 0, 0]
case("parse_macro_bindings", [km], lambda: P.parse_macro_bindings(km))

# ---- base keymap ----
defaults = {i: 4 + (i % 90) for i in range(0, 132, 2)}
layer = [9, 52]
rb = [0] * 528
rb[10 * 4:10 * 4 + 4] = [0, 0x2C, 0, 0]
rb[96 * 4:96 * 4 + 4] = [0x10, 0x10, 0, 0]
for read_back, ov in [([0] * 528, {}), (rb, {12: 0x29}), (rb[:100], {500: 1}), ([], {})]:
    case("compose_base_keymap", [read_back, defaults, layer, ov],
         lambda: P.compose_base_keymap(read_back, defaults, layer, ov))
for ov in ({}, {2: 0x29, 9: 0x04, 133: 7}):
    case("build_base_keymap_table", [defaults, ov, layer],
         lambda: P.build_base_keymap_table(defaults, ov, layer))

os.makedirs(os.path.dirname(OUT), exist_ok=True)
with open(OUT, "w", encoding="utf-8", newline="\n") as f:
    json.dump({"source": "protocol.py", "cases": cases}, f, indent=0, separators=(",", ":"))
    f.write("\n")
print(f"wrote {len(cases)} cases to {os.path.relpath(OUT, ROOT)}")
