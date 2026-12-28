"""Generate golden vectors for rust/aether-protocol/src/sayo.rs from the Python reference.

Calls every public builder of `protocol_sayo.py` over a table of inputs and writes the exact
outputs to rust/aether-protocol/tests/golden/sayo.json as [{"fn","args","out"}]. The Rust test
(tests/golden_sayo.rs) replays every case. Nothing here touches HID.

Run (from the repo root):  python tools/golden/gen_sayo_golden.py
"""
import json
import os
import random
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)
import protocol_sayo as S  # noqa: E402

OUT = os.path.join(ROOT, "rust", "aether-protocol", "tests", "golden", "sayo.json")
cases = []
rng = random.Random(20261217)


def case(fn, args, call):
    try:
        out = call()
    except (ValueError, IndexError) as e:
        out = {"error": type(e).__name__}
    cases.append({"fn": fn, "args": args, "out": out})


def rnd(n):
    return [rng.randrange(256) for _ in range(n)]


for pkt in ([], [1], [1, 2], [1, 2, 3], [1, 2, 3, 4], [1, 2, 3, 4, 5], [0xFF] * 7, [0xFF] * 64,
            rnd(64), rnd(1024), rnd(1023), [0x22, 0x12, 0xAA, 0xBB, 1, 0, 0, 0]):
    case("checksum", [pkt], lambda: S.checksum(pkt))

D, R, P = S.DEFAULT_ECHO, S.REPORT_ID_FF12, S.PACKET_SIZE_FF12
datas = [[], [1], [1, 2], [1, 2, 3], [1, 2, 3, 4], rnd(24), rnd(48), rnd(251), rnd(1019), rnd(1020), rnd(1021)]
for d in datas:
    for echo, rid, size in [(D, R, P), (0x1FF, 0x121, P), (-1, -1, P), (D, S.REPORT_ID_FF11, S.PACKET_SIZE_FF11),
                            (D, R, 8), (D, R, 5), (D, R, 4), (D, R, 3)]:
        case("build_packet", [[[0x26, 0, d]], echo, rid, size],
             lambda: S.build_packet([(0x26, 0, d)], echo, rid, size))
multi = [[(0x15, 1, [5]), (0x0D, 0, [0x96, 0x72])], [(0x1C, 0x2F, rnd(24)), (0x15, 0x1FF, [1, 2, 3])],
         [], [(0x100, -1, [1])], [(0x03, 0, rnd(5))] * 20]
for cmds in multi:
    case("build_packet", [[list(c) for c in cmds], D, R, P], lambda: S.build_packet(cmds, D, R, P))
    case("build_packet", [[list(c) for c in cmds], D, S.REPORT_ID_FF11, 64],
         lambda: S.build_packet(cmds, D, S.REPORT_ID_FF11, 64))

for mode in (0, 1, 2, 0x1FF, -1, 255):
    for echo in (D, 0, 0x1FF):
        case("build_lighting", [mode, echo], lambda: S.build_lighting(mode, echo))
for kidx in (0x2F, 0, 0x1FF, -1):
    for payload in (list(S.CAPTURED_ANALOG_PAYLOAD), rnd(24), rnd(23), rnd(25), []):
        case("build_key_analog_raw", [kidx, payload, D], lambda: S.build_key_analog_raw(kidx, payload, D))
for k in (0, 0x2F, 255, 256, -1):
    for echo in (D, 0x34):
        case("build_key_poll", [k, echo], lambda: S.build_key_poll(k, echo))
for echo in (D, 0, 255, 0x1FF, -1):
    case("build_save", [echo], lambda: S.build_save(echo))

consts = {n: getattr(S, n) for n in (
    "PACKET_SIZE_FF12", "PACKET_SIZE_FF11", "REPORT_ID_FF12", "REPORT_ID_FF11", "USAGE_PAGE_FF12",
    "USAGE_PAGE_FF11", "DEFAULT_ECHO", "CMD_CONFIG", "CMD_SAVE", "CMD_REBOOT", "CMD_KEY_POLL",
    "CMD_KEY_ANALOG", "CMD_LIGHTING", "SAVE_MAGIC", "LIGHT_MODE_0", "LIGHT_MODE_1")}
consts["LIGHT_TEMPLATE"] = list(S._LIGHT_TEMPLATE)
consts["CAPTURED_ANALOG_PAYLOAD"] = list(S.CAPTURED_ANALOG_PAYLOAD)
for n, v in consts.items():
    cases.append({"fn": "const:" + n, "args": [], "out": v})

with open(OUT, "w", encoding="utf-8") as fh:
    json.dump(cases, fh, separators=(",", ":"))
    fh.write("\n")
print(f"wrote {len(cases)} cases -> {OUT}")
