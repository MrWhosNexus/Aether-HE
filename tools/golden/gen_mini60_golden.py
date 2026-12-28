"""Generate golden vectors for rust/aether-protocol/src/mini60.rs from the Python reference.

Python is the REFERENCE only: this script calls every public builder/parser of
`protocol_mini60.py` over a table of inputs and writes the exact outputs to
rust/aether-protocol/tests/golden/mini60.json as [{"fn","args","out"}]. The Rust
test (tests/golden_mini60.rs) replays every case and must match exactly.
Nothing here touches HID.

Run (from the repo root):  python tools/golden/gen_mini60_golden.py
"""
import json
import os
import random
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)
import protocol_mini60 as M  # noqa: E402

OUT = os.path.join(ROOT, "rust", "aether-protocol", "tests", "golden", "mini60.json")
cases = []
rng = random.Random(20261215)
W, D = M.FRAME_LEN, M.FRAME_LEN_WIRELESS


def case(fn, args, call, post=None):
    try:
        out = call()
        if post:
            out = post(out)
    except (ValueError, IndexError) as e:
        out = {"error": type(e).__name__}
    if isinstance(out, (bytes, bytearray)):
        out = list(out)
    cases.append({"fn": fn, "args": args, "out": out})


def lst(x):
    return [list(f) for f in x]


def rnd(n):
    return [rng.randrange(256) for _ in range(n)]


# ---- helpers / geometry --------------------------------------------------
for fl in (64, 32, 16, 9, 8, 7, 0, 100):
    case("page_size", [fl], lambda: M.page_size(fl))
for fl in (64, 32, 9, 8, 16, 24):
    case("act_records_per_frame", [fl], lambda: M.act_records_per_frame(fl))
    case("act_page_offsets", [fl], lambda: list(M.act_page_offsets(fl)))
    case("custom_led_page_offsets", [fl], lambda: list(M.custom_led_page_offsets(fl)))
for mm in (0, 0.31, 0.305, 0.315, 1.25, 3.0, 3.4, 0.005, 0.015, -1, 2.55, 2.56, 12.345, 655.35, 100):
    case("mm_to_raw", [mm], lambda: M.mm_to_raw(mm))
for raw in (0, 1, 31, 125, 300, 255, 256, 340, 65535, 7, 15, 33):
    case("raw_to_mm", [raw], lambda: M.raw_to_mm(raw))
case("to_report", [[1, 2, 3], 0], lambda: M.to_report([1, 2, 3]))
case("to_report", [[], 0x1FF], lambda: M.to_report([], 0x1FF))
case("to_report", [[0xAA] * 4, 7], lambda: M.to_report([0xAA] * 4, 7))

# ---- device info -----------------------------------------------------------
for fl in (W, D, 24, 9, 8):
    case("build_device_info_frames", [fl], lambda: lst(M.build_device_info_frames(fl)))
    case("build_device_info", [fl], lambda: M.build_device_info(fl))
r = [0xAA] * 0 + rnd(64)
r[12:16] = [0x45, 0x0C, 0xA2, 0x80]
case("parse_device_info", [r], lambda: list(M.parse_device_info(r)))
case("parse_device_info", [[0] * 32], lambda: list(M.parse_device_info([0] * 32)))
case("parse_device_info", [[255] * 16], lambda: list(M.parse_device_info([255] * 16)))
case("parse_device_info", [[0] * 15], lambda: list(M.parse_device_info([0] * 15)))
case("parse_device_info", [[]], lambda: list(M.parse_device_info([])))

# ---- device status (same offset-0 0x10 reply) -------------------------------
F75_DONGLE = [0x55, 0x10, 0x18, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xA6, 0x38, 0x29, 0x27,
              0x55, 0x01, 0, 0, 0, 0, 0, 0, 0x02, 0x64, 0x00, 0, 0, 0, 0, 0]


def _st(**at):
    return [at.get(f"b{i}", v) for i, v in enumerate(F75_DONGLE)]


for r in (F75_DONGLE, [0] + F75_DONGLE, _st(b25=101), _st(b26=1), _st(b26=2), _st(b26=3),
          _st(b16=0x09, b17=0x02, b24=0, b25=100), F75_DONGLE[:27], F75_DONGLE[:26],
          _st(b0=0xAA), _st(b1=0x11), _st(b3=0x18), _st(b4=1), [], [0x55]):
    case("parse_device_status", [r], lambda: M.parse_device_status(r))

# ---- generic reads ----------------------------------------------------------
for cmd, off, ln, fin, fl in [(0x11, 0, None, False, W), (0x12, 0x1F8, 8, True, W),
                              (0x17, 0x3B8, 0x38, True, W), (0x17, 0x3D8, None, True, D),
                              (0x14, 0, 0x38, False, W), (0x14, 0, 0x39, False, W),
                              (0x14, 0, 0x19, False, D), (0x15, 0x190, 4, True, W),
                              (0x15, 0xFFFF, 4, True, W), (0x15, 0x10000, 4, True, W),
                              (0x15, 0, 0, False, W), (0x15, 0, None, False, 8),
                              (0x15, 0, None, False, 9), (0x15, 0x1234, 1, True, 9)]:
    case("build_table_read", [cmd, off, ln, fin, fl],
         lambda: M.build_table_read(cmd, off, ln, fin, fl))
for fl in (W, D, 24, 23, 8):
    case("build_light_read", [fl], lambda: M.build_light_read(fl))
    case("iter_actuation_reads", [fl], lambda: lst(M.iter_actuation_reads(fl)))
    case("build_config_read_frames", [fl], lambda: lst(M.build_config_read_frames(fl)))
    case("build_custom_led_read_frames", [fl], lambda: lst(M.build_custom_led_read_frames(fl)))
    case("build_key_table_read_frames", [fl], lambda: lst(M.build_key_table_read_frames(fl)))
    case("build_dks_travel_read_frames", [fl], lambda: lst(M.build_dks_travel_read_frames(fl)))
    case("build_macro_read_frames", [fl], lambda: lst(M.build_macro_read_frames(fl)))

# ---- config / dead zone -----------------------------------------------------
p56, p55 = rnd(56), rnd(55)
for payload, mm in [(p56, 0.42), (p55, 0.42), (p56, 0), (p56, -3), (p56, 2.55), (p56, 2.56),
                    (p55, 2.55), (rnd(54), 0.1), (rnd(57), 0.1), (p56, 0.005), (p56, 0.015),
                    ([0] * 56, 0.5)]:
    case("set_deadzone", [payload, mm], lambda: M.set_deadzone(payload, mm))
for payload in (p56, p55, rnd(54), rnd(64), [0] * 56):
    for fl in (W, D, 8):
        case("build_config_write_frames", [payload, fl],
             lambda: lst(M.build_config_write_frames(payload, fl)))

# ---- lighting ---------------------------------------------------------------
for mode, r_, g, b, bri, spd, al, cm, fl in [
        (1, 0x90, 0xEE, 0x90, 5, 4, 0xFF, 1, W), (0x14, 1, 2, 3, 4, 3, 0, 0, W),
        (0x08, 255, 0, 128, 0, 0, 255, 1, D), (0x1FF, 300, -1, 256, 300, -2, 512, 257, W),
        (7, 0, 0, 0, 5, 4, 255, 0, 24), (7, 0, 0, 0, 5, 4, 255, 0, 23),
        (7, 0, 0, 0, 5, 4, 255, 0, 8), (-1, 1, 2, 3, 4, 5, 6, 7, 100)]:
    case("build_light", [mode, r_, g, b, bri, spd, al, cm, fl],
         lambda: M.build_light(mode, r_, g, b, bri, spd, al, cm, fl))
for mode in range(1, 21):
    case("build_light", [mode, 0x90, 0xEE, 0x90, 5, 4, 0xFF, 1, W],
         lambda: M.build_light(mode))

# ---- per-key RGB ------------------------------------------------------------
cols = [[rng.randrange(256) for _ in range(3)] for _ in range(126)]
case("build_custom_led_table", [cols], lambda: M.build_custom_led_table(cols))
cols2 = [[300, -1, 256]] * 126
case("build_custom_led_table", [cols2], lambda: M.build_custom_led_table(cols2))
case("build_custom_led_table", [cols[:125]], lambda: M.build_custom_led_table(cols[:125]))
case("build_custom_led_table", [cols + [[1, 2, 3]]], lambda: M.build_custom_led_table(cols + [[1, 2, 3]]))
tbl = M.build_custom_led_table(cols)
for fl in (W, D, 8):
    case("build_custom_led_write_frames", [tbl, fl], lambda: lst(M.build_custom_led_write_frames(tbl, fl)))
case("build_custom_led_write_frames", [tbl[:503], W], lambda: lst(M.build_custom_led_write_frames(tbl[:503], W)))


def read_replies(frames, data):
    out = []
    for f in frames:
        rep = list(f)
        rep[0] = 0x55
        ln, off = f[2], f[3] | (f[4] << 8)
        rep[8:8 + ln] = data[off:off + ln]
        out.append(rep)
    return out


for fl in (W, D):
    reps = read_replies(M.build_custom_led_read_frames(fl), tbl)
    case("parse_custom_led_replies", [reps], lambda: [list(t) for t in M.parse_custom_led_replies(reps)])
bad = [[0xAA] + [0] * 63]
case("parse_custom_led_replies", [bad], lambda: M.parse_custom_led_replies(bad))
bad = [[0x55, 0x13] + [0] * 62]
case("parse_custom_led_replies", [bad], lambda: M.parse_custom_led_replies(bad))
short = [[0x55, 0x14, 0x38, 0, 0, 0, 0, 0, 1, 2, 3]]   # claims 56 bytes, has 3
case("parse_custom_led_replies", [short], lambda: [list(t) for t in M.parse_custom_led_replies(short)])
case("parse_custom_led_replies", [[[0x55, 0x14, 2]]], lambda: M.parse_custom_led_replies([[0x55, 0x14, 2]]))
case("parse_custom_led_replies", [[[]]], lambda: M.parse_custom_led_replies([[]]))
case("parse_custom_led_replies", [[]], lambda: [list(t) for t in M.parse_custom_led_replies([])])
over = [[0x55, 0x14, 0x38, 0xF8, 0x01] + [0] * 3 + rnd(56)]   # offset 0x1F8: runs off the end
case("parse_custom_led_replies", [over], lambda: [list(t) for t in M.parse_custom_led_replies(over)])

# ---- actuation --------------------------------------------------------------
act_recs = [
    [None, None, None, None, None, None, None],
    [[0, 0.31], None, [1, 3.0, 1.25, 0.75], None, [0, 1.7, 0, 0, 5], [3, 0.08, 0.08, 0.08, 7], None],
    [[True, 1.5, 0.1, 0.2, 255]],
    [[1, 3.4, 12.345, 655.35, 300]],
    [[0, 0.0]],
    [[2, -1.0, -2.0, -3.0, -4]],
    [[1, 1.7]] * 7,
    [[1, 1.7]] * 8,
    [[1, 1.7]] * 3,
    [[1, 1.7]] * 4,
    [],
]
for off, recs, fin, fl in [(0, act_recs[1], False, W), (0x3B8, act_recs[1], True, W),
                           (0x3D8, act_recs[8], True, D), (0x18, act_recs[8], False, D),
                           (0x38, act_recs[0], False, W), (0, act_recs[2], False, W),
                           (0, act_recs[3], True, W), (0, act_recs[4], False, W),
                           (0, act_recs[5], False, W), (0, act_recs[6], True, W),
                           (0, act_recs[7], True, W), (0, act_recs[9], False, D),
                           (0, act_recs[10], False, W), (0x10000, act_recs[10], False, W),
                           (0xFFFF, act_recs[2], True, W), (0, act_recs[2], True, 8),
                           (0, act_recs[2], True, 16)]:
    case("build_actuation_frame", [off, recs, fin, fl],
         lambda: M.build_actuation_frame(off, [None if x is None else tuple(x) for x in recs], fin, fl))
for off in range(0, 0x3F0, 0x38):
    recs = [(0, 0.31 + (off % 7) * 0.1, 1.25, 0.75)] * 7
    case("build_actuation_frame", [off, [list(x) for x in recs], off == 0x3B8, W],
         lambda: M.build_actuation_frame(off, recs, off == 0x3B8, W))
for fl in (W, D):
    fr = M.build_actuation_frame(0, [(1, 1.7, 1.25, 0.75, 3), None, (0, 0.31)][:M.act_records_per_frame(fl)], False, fl)
    case("parse_actuation_records", [fr], lambda: [None if x is None else list(x)
                                                  for x in M.parse_actuation_records(fr)])
for fr in (rnd(64), rnd(32), [0] * 64, [0] * 8, [0] * 7, [0] * 3, [], rnd(15), rnd(16), rnd(17)):
    case("parse_actuation_records", [fr], lambda: [None if x is None else list(x)
                                                  for x in M.parse_actuation_records(fr)])

# ---- key records ------------------------------------------------------------
for hid, mods in [(0x48, 0), (0x45, 0x40), (0x1FF, 0x1FF), (-1, -1), (0, 0)]:
    case("key_record_remap", [hid, mods], lambda: M.key_record_remap(hid, mods))
for idx, pm, lc in [(0, 1, 7), (1, 0, 1), (99, 2, 255), (100, 0, 1), (-1, 0, 1), (0, 3, 1),
                    (0, -1, 1), (0, 0, 256), (0, 0, -1), (0, 0, 0)]:
    case("key_record_macro", [idx, pm, lc], lambda: M.key_record_macro(idx, pm, lc))
case("key_record_unassigned", [], M.key_record_unassigned)
for a, b, mode in [(4, 7, 3), (4, 7, 1), (4, 7, 2), (4, 7, 4), (4, 7, 0), (4, 7, 5), (0x104, 0x207, 3),
                   (-1, -2, 3)]:
    case("key_record_socd", [a, b, mode], lambda: M.key_record_socd(a, b, mode))
for a, b in [(0x14, 0x08), (0x114, -1), (0, 0)]:
    case("key_record_rs", [a, b], lambda: M.key_record_rs(a, b))
for d, t, h in [(0x28, 0, 0), (0, 0x04, 0x05), (255, 0x1FF, -1), (256, 0, 0), (-1, 0, 0)]:
    case("key_record_mt", [d, t, h], lambda: M.key_record_mt(d, t, h))
for h in (0, 5, 0x1FF, -1):
    case("key_record_tgl", [h], lambda: M.key_record_tgl(h))
for s in (0, 1, 63, 64, -1):
    case("key_record_dks", [s], lambda: M.key_record_dks(s))

# ---- key-table patching ------------------------------------------------------
t512 = rnd(512)
t504 = rnd(504)
rec = M.key_record_socd(4, 7)
for table, idx, rc in [(t512, 49, rec), (t512, 0, rec), (t512, 127, rec), (t512, 128, rec),
                       (t504, 125, rec), (t504, 126, rec), (t504, -1, rec), (t512, 3, [1, 2, 3]),
                       (t512, 3, [1, 2, 3, 4, 5]), (rnd(100), 0, rec), (t512, 3, [256, -1, 0x1FF, 4])]:
    case("apply_key_record", [table, idx, rc], lambda: M.apply_key_record(table, idx, rc))
for table, a, b, rc in [(t512, 49, 51, rec), (t512, 33, 35, M.key_record_rs(0x14, 0x08)),
                        (t512, 49, 49, rec), (t512, 1, 2, [2, 0, 4, 0]), (t512, 1, 2, [11, 0, 4]),
                        (t512, 1, 200, rec), (t504, 1, 126, rec), (rnd(7), 1, 2, rec)]:
    case("apply_paired_key_record", [table, a, b, rc], lambda: M.apply_paired_key_record(table, a, b, rc))


def kr(d):
    d = dict(d)
    return d


records = [[0, 0, 0, 0], [0, 1, 0, 0], [0, 0, 0, 9], [2, 0, 0x45, 0], [2, 0x40, 0, 0], [6, 0, 1, 7],
           [6, 1, 0, 1], [8, 1, 0, 0], [9, 0, 0, 0x28], [9, 4, 5, 6], [10, 0, 0, 0], [10, 7, 0, 0],
           [11, 3, 4, 7], [11, 1, 4, 7], [12, 0, 0x14, 8], [12, 5, 0x14, 8], [1, 2, 3, 4],
           [3, 2, 3, 4], [13, 1, 2, 3], [255, 255, 255, 255], [256, 257, -1, 0x1FF], [2, 1, 2, 3, 4, 5]]
for rc in records:
    case("parse_key_record", [rc], lambda: M.parse_key_record(rc))
case("parse_key_record", [[1, 2, 3]], lambda: M.parse_key_record([1, 2, 3]))
case("parse_key_record", [[]], lambda: M.parse_key_record([]))

pt = [0] * 512
for i, rc in [(33, [12, 0, 0x14, 8]), (35, [12, 0, 0x14, 8]), (49, [11, 3, 4, 7]), (51, [11, 3, 4, 7]),
              (50, [11, 1, 4, 7]), (34, [8, 1, 0, 0]), (65, [10, 0, 0, 0]), (66, [9, 0, 0, 0x28]),
              (86, [2, 0, 0x45, 0]), (10, [6, 0, 1, 7]), (127, [12, 0, 0x14, 8])]:
    pt[i * 4:i * 4 + 4] = rc
for table in (pt, pt[:504], [0] * 512, t512, t504):
    case("find_paired_key_records", [table],
         lambda: [[list(k), v] for k, v in M.find_paired_key_records(table).items()])
case("find_paired_key_records", [[11, 3, 4, 7, 11, 3, 4]],
     lambda: [[list(k), v] for k, v in M.find_paired_key_records([11, 3, 4, 7, 11, 3, 4]).items()])
for table in (pt, pt[:504], t512, t504, [0] * 100, []):
    case("parse_key_table", [table],
         lambda: [[k, v] for k, v in M.parse_key_table(table).items()])

# key-table writes / replies
for table in (pt, pt[:504], t512[:504] + [0] * 8, t512, rnd(100), []):
    for fl in (W, D):
        case("build_key_table_write_frames", [table, fl],
             lambda: lst(M.build_key_table_write_frames(table, fl)))
case("build_key_table_write_frames", [pt, 8], lambda: lst(M.build_key_table_write_frames(pt, 8)))
for fl in (W, D):
    reps = read_replies(M.build_key_table_read_frames(fl), t512)
    case("parse_key_table_replies", [reps], lambda: M.parse_key_table_replies(reps))
case("parse_key_table_replies", [[]], lambda: M.parse_key_table_replies([]))
case("parse_key_table_replies", [[[0xAA] * 64]], lambda: M.parse_key_table_replies([[0xAA] * 64]))
case("parse_key_table_replies", [[[0x55, 0x14] + [0] * 62]], lambda: M.parse_key_table_replies([[0x55, 0x14] + [0] * 62]))
case("parse_key_table_replies", [[[0x55, 0x12, 0x38, 0, 0, 0, 0, 0, 1, 2, 3]]],
     lambda: M.parse_key_table_replies([[0x55, 0x12, 0x38, 0, 0, 0, 0, 0, 1, 2, 3]]))
tail = [[0x55, 0x12, 0x38, 0xF8, 1, 0, 0, 0] + rnd(56)]
case("parse_key_table_replies", [tail], lambda: M.parse_key_table_replies(tail))
case("parse_key_table_replies", [[[0x55, 0x12, 4]]], lambda: M.parse_key_table_replies([[0x55, 0x12, 4]]))
case("parse_key_table_replies", [[[0x55]]], lambda: M.parse_key_table_replies([[0x55]]))
case("parse_key_table_replies", [[[]]], lambda: M.parse_key_table_replies([[]]))

# ---- DKS ----------------------------------------------------------------------
for mm in (0, 1.6, 3.0, 0.05, 0.15, 0.25, -1, 25.5, 25.54, 25.56, 25.6, 100, 0.35):
    case("dks_mm_to_raw", [mm], lambda: M.dks_mm_to_raw(mm))
for raw in (0, 1, 3, 16, 30, 255, 7, 99, 128):
    case("dks_raw_to_mm", [raw], lambda: M.dks_raw_to_mm(raw))
slots_in = [([1.6, 3.0, 3.0, 1.6], [], [0, 0, 0, 0]),
            ([1.6, 3.0, 3.0, 1.6], [0x1A], [1, 1, 1, 1]),
            ([0, 25.5, 12.3, 0.1], [4, 5, 6, 7], [0x11, 0x22, 0x33, 0x44]),
            ([1.6, 3.0, 3.0], [], [0, 0, 0, 0]),
            ([1.6, 3.0, 3.0, 1.6, 1], [], [0, 0, 0, 0]),
            ([1.6, 3.0, 3.0, 1.6], [1, 2, 3, 4, 5], [0, 0, 0, 0]),
            ([1.6, 3.0, 3.0, 1.6], [], [0, 0, 0]),
            ([1.6, 3.0, 3.0, 99], [], [0, 0, 0, 0]),
            ([1.6, 3.0, 3.0, 1.6], [0x1FF, -1], [0x1FF, -1, 256, 255])]
for pts, acts, masks in slots_in:
    case("dks_slot_record", [pts, acts, masks], lambda: M.dks_slot_record(pts, acts, masks))
srec = M.dks_slot_record([1.6, 3.0, 3.0, 1.6], [0x1A], [1, 1, 1, 1])
for sl in ({}, {0: srec}, {1: srec, 63: srec}, {64: srec}, {-1: srec}, {1: srec[:15]}, {1: srec + [0]},
           {2: [256, -1] + [0] * 14}):
    case("build_dks_table", [{str(k): v for k, v in sl.items()}], lambda: M.build_dks_table(sl))
dtab = M.build_dks_table({0: M.dks_slot_record([1.6, 3.0, 3.0, 1.6], [], [0] * 4), 1: srec, 63: srec})
for fl in (W, D, 8):
    case("build_dks_travel_write_frames", [dtab, fl], lambda: lst(M.build_dks_travel_write_frames(dtab, fl)))
case("build_dks_travel_write_frames", [dtab[:1023], W], lambda: lst(M.build_dks_travel_write_frames(dtab[:1023], W)))
for pts, slot, acts, masks, fl in [([1.6, 3.0, 3.0, 1.6], 1, [0x1A], [1, 1, 1, 1], D),
                                   ([1.6, 3.0, 3.0, 1.6], 0, [], [0, 0, 0, 0], W),
                                   ([1.6, 3.0, 3.0, 1.6], 64, [], [0, 0, 0, 0], W),
                                   ([1.6, 3.0, 3.0], 1, [], [0, 0, 0, 0], W),
                                   ([1.6, 3.0, 3.0, 1.6], 1, [], [0, 0, 0, 0], 8)]:
    case("build_dks_travel_frames", [pts, slot, acts, masks, fl],
         lambda: lst(M.build_dks_travel_frames(pts, slot, acts, masks, fl)))
for payload, slot in [(srec, 0), (srec, 5), (dtab, 1), (dtab, 63), (dtab, 64), (dtab, -1),
                      (srec[:15], 0), (dtab[:1000], 0), ([300, -1] + [0] * 14, 2)]:
    case("parse_dks_travel", [payload, slot], lambda: M.parse_dks_travel(payload, slot))
for table in (dtab, [0] * 1024, dtab[:1023]):
    case("parse_dks_table", [table], lambda: [[k, v] for k, v in M.parse_dks_table(table).items()])
for fl in (W, D):
    reps = read_replies(M.build_dks_travel_read_frames(fl), dtab)
    case("parse_dks_travel_replies", [reps], lambda: M.parse_dks_travel_replies(reps))
case("parse_dks_travel_replies", [[[0x55, 0x12] + [0] * 62]], lambda: M.parse_dks_travel_replies([[0x55, 0x12] + [0] * 62]))
tail = [[0x55, 0x18, 0x10, 0xF0, 3, 0, 0, 0] + rnd(8)]
case("parse_dks_travel_replies", [tail], lambda: M.parse_dks_travel_replies(tail))

# ---- macros --------------------------------------------------------------------
m1 = [(0, 0xE1, True), (300, 0x04, True), (770, 0x04, False), (10, 0xE1, False)]
m2 = [(0, 0x05, True), (65535, 0x05, False)]
for ev in (m1, m2, [], [(-1, 4, True)], [(65536, 4, True)], [(0, 256, True)], [(0, -1, True)],
           [(0, 4, 1), (1, 4, 0)], [(0, 4, True)] * 100):
    case("encode_macro_events", [[list(e) for e in ev]], lambda: M.encode_macro_events(ev))
b1, b2 = M.encode_macro_events(m1), M.encode_macro_events(m2)
for body in (b1, b2, b1 + [1, 2], b1[:-1], b1[:3], [], [3, 0, 0, 0], [2, 0, 0, 0, 0, 0, 4, 0x99],
             [2, 0, 0, 0, 0, 0, 4, 0xB0], [0, 0, 0, 0], [0, 1, 0, 0] + [0] * 300,
             M.encode_macro_events([(0, 4, True)] * 2)):
    case("decode_macro_events", [body], lambda: [list(e) for e in M.decode_macro_events(body)])
for w in (0, 8, 16, 65535, 3):
    case("macro_body_size", [w], lambda: M.macro_body_size(w))
tables = [{}, {0: m1}, {0: m1, 1: m2}, {5: m2, 3: m1}, {99: m1}, {100: m1}, {-1: m1}, {0: []}, {0: m1, 99: m2}]
for mt in tables:
    case("build_macro_table", [{str(k): [list(e) for e in v] for k, v in mt.items()}],
         lambda: M.build_macro_table(mt))
mtab = M.build_macro_table({0: m1, 1: m2})
mtab_gap = M.build_macro_table({5: m2, 3: m1})
for table in (mtab, mtab_gap, [0] * 400, [0] * 399, mtab[:-1], mtab[:410], [0] * 400):
    case("parse_macro_header", [table], lambda: M.parse_macro_header(table))
    case("parse_macro_table", [table],
         lambda: [[k, [list(e) for e in v]] for k, v in M.parse_macro_table(table).items()])
bad_off = [0] * 400
bad_off[0:4] = [0xFF, 0xFF, 0, 0]
case("parse_macro_table", [bad_off], lambda: M.parse_macro_table(bad_off))
case("build_macro_write_frames", [bad_off, W], lambda: lst(M.build_macro_write_frames(bad_off, W)))
for table in (mtab, mtab_gap, [0] * 400, [0] * 399, mtab[:-1], bad_off, M.build_macro_table({0: [(0, 4, True)] * 40})):
    for fl in (W, D):
        case("build_macro_write_frames", [table, fl], lambda: lst(M.build_macro_write_frames(table, fl)))
case("build_macro_write_frames", [mtab, 8], lambda: lst(M.build_macro_write_frames(mtab, 8)))
for off, fl in [(0x190, W), (0, D), (0xFFFF, W), (0x10000, W), (0x190, 8)]:
    case("build_macro_count_read", [off, fl], lambda: M.build_macro_count_read(off, fl))
for off, words, fl in [(0x190, 8, W), (0x190, 0x10, W), (0x190, 0, W), (0x190, 100, W), (0x190, 100, D),
                       (0x190, -3, W), (0xFFF0, 100, W), (0x190, 8, 8), (0x190, 0, 8), (0, 14, D),
                       (0, 28, W), (0, 29, W)]:
    case("build_macro_body_read_frames", [off, words, fl],
         lambda: lst(M.build_macro_body_read_frames(off, words, fl)))
macro_img = rnd(900)
for fl in (W, D):
    reps = read_replies(M.build_macro_read_frames(fl), macro_img)
    case("parse_macro_replies", [reps], lambda: M.parse_macro_replies(reps))
body_reps = read_replies(M.build_macro_body_read_frames(0x190, 100, W), macro_img[:0x190 + 4 + 200] + [0] * 8)
case("parse_macro_replies", [body_reps], lambda: M.parse_macro_replies(body_reps))
dup = [[0x55, 0x15, 4, 0x90, 1, 0, 1, 0, 1, 2, 3, 4], [0x55, 0x15, 4, 0x90, 1, 0, 1, 0, 9, 8, 7, 6],
       [0x55, 0x15, 4, 0x92, 1, 0, 1, 0, 5, 5, 5, 5]]
case("parse_macro_replies", [dup], lambda: M.parse_macro_replies(dup))
case("parse_macro_replies", [[]], lambda: M.parse_macro_replies([]))
case("parse_macro_replies", [[[0x55, 0x12] + [0] * 62]], lambda: M.parse_macro_replies([[0x55, 0x12] + [0] * 62]))
tiny = [[0x55, 0x15, 9, 0xF0, 0x01, 0, 0]]   # shorter than the payload origin
case("parse_macro_replies", [tiny], lambda: M.parse_macro_replies(tiny))
case("parse_macro_replies", [[[0x55, 0x15, 2]]], lambda: M.parse_macro_replies([[0x55, 0x15, 2]]))

# ---- constants (pinned so a drifting Rust value is caught) --------------------
CONSTS = ["MAGIC", "REPLY_MAGIC", "FRAME_LEN", "FRAME_LEN_WIRELESS", "PAYLOAD_START", "PAGE",
          "TRIGGER_UNIT_MM", "CMD_DEVICE_INFO", "CMD_CONFIG_READ", "CMD_KEY_TABLE_READ",
          "CMD_TABLE12_READ", "CMD_LIGHT_READ", "CMD_GET_CUSTOM_LED", "CMD_TABLE14_READ",
          "CMD_MACRO_READ", "CMD_ACTUATION_READ", "CMD_DKS_TRAVEL_READ", "CMD_CONFIG_WRITE",
          "CMD_KEY_TABLE_WRITE", "CMD_LIGHTING", "CMD_SET_CUSTOM_LED", "CMD_MACRO_WRITE",
          "CMD_ACTUATION", "CMD_DKS_TRAVEL_WRITE", "CONFIG_TABLE_SIZE", "KEY_TABLE_SIZE",
          "TABLE12_SIZE", "KEY_RECORD_SIZE", "KEY_RECORD_COUNT", "KEY_WRITABLE_RECORDS",
          "KEY_TABLE_WRITE_SIZE", "KEY_PAGE_UNASSIGNED", "KEY_PAGE_MOUSE", "KEY_PAGE_KEYBOARD",
          "KEY_PAGE_CONSUMER", "KEY_PAGE_MACRO", "KEY_PAGE_DKS", "KEY_PAGE_MOD_TAP",
          "KEY_PAGE_TOGGLE", "KEY_PAGE_SOCD", "KEY_PAGE_RS", "KEY_PAGE_SYSTEM",
          "PAGE_TYPE_UNASSIGNED", "PAGE_TYPE_MOUSE", "PAGE_TYPE_REMAP", "PAGE_TYPE_CONSUMER",
          "PAGE_TYPE_MACRO", "PAGE_TYPE_DKS", "PAGE_TYPE_MT", "PAGE_TYPE_TGL", "PAGE_TYPE_SOCD",
          "PAGE_TYPE_RS", "PAGE_TYPE_SYSTEM", "SOCD_MODE_KEY1_PRIORITY", "MT_DELAY_CAPTURED_DEFAULT",
          "MT_DELAY_UNIT_MS", "DKS_TABLE_SIZE", "DKS_SLOT_SIZE", "DKS_SLOT_COUNT",
          "DKS_USABLE_SLOTS", "DKS_TRAVEL_POINTS", "DKS_TRAVEL_UNIT_MM", "DKS_ACTION_SLOTS",
          "DKS_TRIGGER_MASK_OFFSET", "MACRO_SLOTS", "MACRO_HEADER_SIZE", "MACRO_EVENT_SIZE",
          "MACRO_EVENT_DOWN", "MACRO_EVENT_UP", "MACRO_PLAY_ONCE", "MACRO_PLAY_REPEAT",
          "MACRO_PLAY_UNTIL_PRESSED", "ACT_TABLE_SIZE", "ACT_RECORD_SIZE", "ACT_RECORDS_PER_FRAME",
          "CUSTOM_LED_COUNT", "CUSTOM_LED_RECORD_SIZE", "CUSTOM_LED_TABLE_SIZE", "TABLE14_SIZE",
          "CONFIG_DEADZONE_OFFSET", "DEVICE_INFO_SIZE"] + \
         [n for n in dir(M) if n.startswith("LIGHT_MODE_") and n != "LIGHT_MODE_NAMES"]
consts = {n: getattr(M, n) for n in CONSTS}
consts["DANGEROUS_CMDS"] = sorted(M.DANGEROUS_CMDS)
consts["PAIRED_PAGE_TYPES"] = sorted(M.PAIRED_PAGE_TYPES)
consts["SOCD_MODES_UNVERIFIED"] = list(M.SOCD_MODES_UNVERIFIED)
consts["SOCD_MODES_KNOWN"] = sorted(M.SOCD_MODES_KNOWN)
consts["DKS_ACTION_OFFSETS"] = list(M.DKS_ACTION_OFFSETS)
consts["ACT_PAGE_OFFSETS"] = list(M.ACT_PAGE_OFFSETS)
consts["CUSTOM_LED_PAGE_OFFSETS"] = list(M.CUSTOM_LED_PAGE_OFFSETS)
consts["LIGHT_MODE_NAMES"] = [[k, v] for k, v in M.LIGHT_MODE_NAMES.items()]
for n, v in consts.items():
    cases.append({"fn": "const:" + n, "args": [], "out": v})

with open(OUT, "w", encoding="utf-8") as fh:
    json.dump(cases, fh, separators=(",", ":"))
    fh.write("\n")
print(f"wrote {len(cases)} cases -> {OUT}")
