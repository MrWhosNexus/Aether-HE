"""Generate golden vectors for rust/aether-protocol/src/sonix.rs from the Python reference.

Calls every public builder of `protocol_sonix.py` over a table of inputs and writes the exact
outputs to rust/aether-protocol/tests/golden/sonix.json as [{"fn","args","out"}]. The Rust test
(tests/golden_sonix.rs) replays every case. Nothing here touches HID.

Run (from the repo root):  python tools/golden/gen_sonix_golden.py
"""
import json
import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)
import protocol_sonix as S  # noqa: E402

OUT = os.path.join(ROOT, "rust", "aether-protocol", "tests", "golden", "sonix.json")
cases = []


def case(fn, args, call):
    try:
        out = call()
    except (ValueError, IndexError) as e:
        out = {"error": type(e).__name__}
    cases.append({"fn": fn, "args": args, "out": out})


for mm in (0, 0.005, 0.015, 0.025, 0.5, 2.0, 3.4, -1, 655.35, 655.36, 1000, 0.3, 1.005):
    case("mm_to_raw", [mm], lambda: S.mm_to_raw(mm))
for fr, rid in [([1, 2, 3], 0), ([], 0x1FF), ([0xAA] * 64, 7), ([5], -1)]:
    case("to_report", [fr, rid], lambda: S.to_report(fr, rid))
case("build_light", [2, 0x90, 0xEE, 0x90, 5, 4, 0, 0xFF], lambda: S.build_light(2))
for args in [(0, 0, 0, 0, 0, 0, 0, 0), (0x1FF, 300, -1, 256, 300, -2, 257, 512),
             (2, 255, 255, 255, 1, 1, 1, 1), (5, 1, 2, 3, 4, 5, 6, 7), (-1, 0, 0, 0, 0, 0, 0, 0)]:
    case("build_light", list(args), lambda: S.build_light(*args))
for mode in range(0, 20):
    case("build_light", [mode, 0x90, 0xEE, 0x90, 5, 4, 0, 0xFF], lambda: S.build_light(mode))
R = lambda *a: list(a)  # noqa: E731
sets = [
    [],
    [(True, 0xAA, 2.0, 2.0)],
    [(True, 0x43, 0.5, 0.3), (False, 0xAA, 1.7, 1.7)],
    [(True, 0xAA, 1.7, 1.7)] * 6,
    [(True, 0xAA, 1.7, 1.7)] * 7,
    [(True, 0xAA, 1.7, 1.7)] * 8,
    [(True, 0x1FF, 655.35, 700), (True, 0xAA, -1, -2)],
    [(False, 0, 0, 0)],
    [(1, 0x43, 0.015, 0.025)],
]
for off in (0, 0x38, 0x70, 0xFFFF, 0x1234, 0x10000, -1):
    for recs in sets:
        case("build_actuation_frame", [off, [list(r) for r in recs]],
             lambda: S.build_actuation_frame(off, recs))
for n, v in [("MAGIC", S.MAGIC), ("FRAME_LEN", S.FRAME_LEN), ("TRIGGER_UNIT_MM", S.TRIGGER_UNIT_MM),
             ("CMD_LIGHTING", S.CMD_LIGHTING), ("CMD_ACTUATION", S.CMD_ACTUATION),
             ("LIGHT_MODE_STATIC", S.LIGHT_MODE_STATIC), ("ACT_MODE_FIXED", S.ACT_MODE_FIXED),
             ("ACT_MODE_RT", S.ACT_MODE_RT)]:
    cases.append({"fn": "const:" + n, "args": [], "out": v})

with open(OUT, "w", encoding="utf-8") as fh:
    json.dump(cases, fh, separators=(",", ":"))
    fh.write("\n")
print(f"wrote {len(cases)} cases -> {OUT}")
