"""Golden frames for rust/aether-effects: what effects.py (the Python reference)
renders over the real key map. Reference only: no HID, no audio, no threads.

Every generator is called DIRECTLY (eng._g_wave(zone, t, frame), ...) at fixed
times, with scripted depths / actuation / calibrated / music snapshots, exactly
the way PerKeyEffectEngine._run does it minus the sleep and the send.

Generators that use `random` are recorded with random.random() -> 0.0 and
random.choice(seq) -> seq[0] (the Rust Rng::scripted() does the same), so their
spatial/temporal maths is pinned too; their real randomness is covered by
property tests on the Rust side.

Run (from the repo root):  python tools/golden/gen_effects_golden.py
numpy / soundcard are NOT needed (music is imported lazily); if `music` cannot
be imported at all it is stubbed here, never in the repo.
"""
import json
import math
import os
import random
import sys
import types

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)
import device_state  # noqa: E402
import effects  # noqa: E402
import music  # noqa: E402

km = device_state.KeyMap()
IDX = sorted(km.by_index.keys())
CODE = km.code_of_index


class FakeSnap:
    def __init__(self, levels, beat_seq, live):
        self.levels, self.beat_seq, self.live = tuple(levels), beat_seq, live


class FakeSrc:
    def __init__(self):
        self.cur = None

    def snapshot(self):
        return self.cur


def frame_json(fr):
    return {str(k): list(v) for k, v in sorted(fr.items())}


def pick(seq, *ix):
    return [seq[i] for i in ix]


# a few real device indices spread over the board
K = {"a": IDX[3], "b": IDX[17], "c": IDX[30], "d": IDX[44], "e": IDX[58], "f": IDX[9]}
PAL3 = [[255, 40, 0], [0, 200, 255], [150, 0, 255]]
PAL1 = [[255, 165, 0]]
PAL2 = [[255, 0, 80], [20, 255, 120]]
T_STD = [0.0, 0.05, 0.4, 1.3, 2.9, 7.7]
T_FINE = [0.0, 0.016, 0.033, 0.05, 0.066, 0.083, 0.1, 0.116, 0.133, 0.3, 0.55, 1.2]


def spec(mode, palette=PAL3, bg=(4, 6, 12), speed=0.5, bright=1.0, direction=0,
         orient="v", indices="all"):
    return {"mode": mode, "palette": palette, "bg": list(bg), "speed": speed,
            "bright": bright, "direction": direction, "orient": orient,
            "indices": indices}


CASES = []


def case(name, sp, times, steps=None, gen=None, scripted=False, global_bg=(0, 0, 0)):
    """steps: optional list (one per time) of dicts with depths/actuation/calibrated/music."""
    CASES.append({"name": name, "spec": sp, "times": times, "steps": steps or [],
                  "gen": gen, "scripted": scripted, "global_bg": list(global_bg)})


# ---- time-only generators -------------------------------------------------
case("static_pal3", spec("static", bright=0.8), [0.0, 1.0])
case("static_pal1", spec("static", PAL1), [0.0])
for d in (0, 1, 2, 3):
    case("wave_dir%d" % d, spec("wave", direction=d, speed=0.3 + 0.2 * d), T_STD)
case("wave_bright", spec("wave", PAL2, bright=0.4, speed=1.0), T_STD)
case("wave_pal1", spec("wave", PAL1), T_STD)
case("breath", spec("breath", speed=0.2), T_STD)
case("neon", spec("neon", speed=0.9, bright=0.7), T_STD)
case("aurora", spec("aurora", speed=0.6), T_STD)
case("aurora_bright", spec("aurora", PAL2, bright=0.5, speed=0.0), T_STD)
for d in (0, 1):
    case("radar_dir%d" % d, spec("radar", direction=d, speed=0.4), T_STD)
for d in (0, 1, 2, 3):
    case("tide_dir%d" % d, spec("tide", direction=d, speed=0.25 * (d + 1)), T_STD)
case("tide_direct_up", spec("tide", direction=0, speed=0.5), T_STD, gen="tide")
case("tide_direct_down", spec("tide", direction=2, speed=0.8), T_STD, gen="tide")
AR_T = [0.0, 0.9, 1.0, 1.9, 2.6, 3.0, 3.7, 4.4, 5.2, 6.1]
for d in (0, 1, 2, 3):
    case("autorip_dir%d" % d, spec("autorip", direction=d, speed=0.5), AR_T)
case("autorip_fast", spec("autorip", PAL2, speed=1.0), AR_T)
for d in (0, 1, 2, 3):
    case("comet_dir%d" % d, spec("comet", direction=d, speed=0.4), T_STD)
case("zone_subset", spec("wave", indices=IDX[12:30]), T_STD)
case("unknown_mode_is_wave", spec("nonsense", speed=0.6), T_STD)

# ---- random generators, scripted random --------------------------------------
case("twinkle_scripted", spec("twinkle", speed=0.5), [0.0, 0.05, 0.4, 0.9, 1.0, 1.5, 3.0], scripted=True)
case("twinkle_fast", spec("twinkle", PAL1, speed=1.0, bright=0.6), [0.0, 0.2, 0.41, 0.8], scripted=True)
case("striation_scripted", spec("striation", speed=0.5), [0.0, 0.2, 0.5, 0.8, 1.1, 1.5, 2.0, 3.0], scripted=True)
case("striation_rtl", spec("striation", direction=1, speed=0.9), [0.0, 0.1, 0.3, 0.5, 0.9, 1.2], scripted=True)
case("frenzy_scripted", spec("frenzy", speed=0.5), [0.0, 0.05, 0.3, 0.6, 1.0, 1.4, 2.0], scripted=True)
case("rain_scripted", spec("rain", speed=0.5), [0.0, 0.1, 0.4, 0.8, 1.2, 2.0], scripted=True)
case("rain_up", spec("rain", direction=2, speed=1.0), [0.0, 0.1, 0.4, 0.8, 1.2, 2.0], scripted=True)

# ---- press-reactive generators with scripted depths ----------------------------
D_SCRIPT = [
    {},
    {K["a"]: 0.2},
    {K["a"]: 0.9, K["b"]: 0.4},
    {K["a"]: 1.5, K["b"]: 0.7, K["c"]: 0.3},
    {K["a"]: 0.1, K["b"]: 1.2, K["c"]: 0.55},
    {K["a"]: 0.0, K["b"]: 0.1, K["c"]: 1.8, K["d"]: 3.4},
    {K["c"]: 0.2, K["d"]: 2.0, K["e"]: 0.8},
    {K["d"]: 0.0, K["e"]: 0.0, K["f"]: 0.66},
    {},
    {K["a"]: 0.8},
    {},
    {},
]


def dsteps(n):
    return [{"depths": D_SCRIPT[i % len(D_SCRIPT)]} for i in range(n)]


for mode in ("ripple", "cross", "fireworks"):
    case(mode + "_scripted", spec(mode, speed=0.5), T_FINE, dsteps(len(T_FINE)), scripted=True)
    case(mode + "_bright", spec(mode, PAL2, speed=1.0, bright=0.5), T_FINE, dsteps(len(T_FINE)), scripted=True)
case("speedres", spec("speedres", speed=0.5), T_FINE, dsteps(len(T_FINE)))
for d in (1, 2, 3):
    case("speedres_dir%d" % d, spec("speedres", direction=d, speed=0.8), T_FINE, dsteps(len(T_FINE)))
case("reactive", spec("reactive", speed=0.5), T_FINE, dsteps(len(T_FINE)))
case("reactive_fast", spec("reactive", PAL2, speed=1.0, bright=0.7), T_FINE, dsteps(len(T_FINE)))
case("reactive_pal1", spec("reactive", PAL1, speed=0.0), T_FINE, dsteps(len(T_FINE)))
ACT = {K["a"]: 1.2, K["b"]: 2.5, K["c"]: 0.4, K["d"]: 1.7}
ACT2 = {K["a"]: 2.0, K["c"]: 0.9}
P_STEPS = []
for i in range(len(T_FINE)):
    P_STEPS.append({"depths": D_SCRIPT[i % len(D_SCRIPT)],
                    "actuation": ACT if i < 7 else ACT2})
case("pressure", spec("pressure"), T_FINE, P_STEPS)
case("pressure_pal1", spec("pressure", PAL1, bright=0.6), T_FINE, P_STEPS)
case("pressure_noact", spec("pressure"), T_FINE,
     [{"depths": s["depths"]} for s in P_STEPS])
# refresh window: actuation changes at t=0.7 (after the 0.5 s refresh)
T_REF = [0.0, 0.2, 0.45, 0.6, 0.75, 1.3]
case("pressure_refresh", spec("pressure"), T_REF,
     [{"depths": {K["a"]: 1.0, K["b"]: 1.0},
       "actuation": ACT if i < 3 else ACT2} for i in range(len(T_REF))])

# ---- calibrate / music ----------------------------------------------------------
CAL = [CODE[IDX[5]], CODE[IDX[20]], CODE[IDX[21]], "NoSuchCode"]
case("calibrate", spec("calibrate"), [0.0, 1.0],
     [{"calibrated": []}, {"calibrated": CAL}])
LV = [0.9, 0.8, 0.7, 0.6, 0.5, 0.4, 0.3, 0.2, 0.15, 0.1, 0.5, 0.0, 0.0, 1.0]
LV2 = [0.2] * 14
LV3 = [i / 13.0 for i in range(14)]
M_T = [0.0, 0.016, 0.033, 0.05, 0.1, 0.2, 0.3, 0.4, 0.6, 1.0, 1.5, 2.5, 3.0]
M_STEPS = [
    {"music": {"levels": LV, "beat_seq": 0, "live": True}},
    {"music": {"levels": LV, "beat_seq": 0, "live": True}},
    {"music": {"levels": LV, "beat_seq": 1, "live": True}},
    {"music": {"levels": LV2, "beat_seq": 1, "live": True}},
    {"music": {"levels": LV2, "beat_seq": 1, "live": True}},
    {"music": {"levels": LV3, "beat_seq": 2, "live": True}},
    {"music": {"levels": [0.0] * 14, "beat_seq": 2, "live": True}},
    {"music": {"levels": [0.0] * 14, "beat_seq": 2, "live": True}},
    {"music": {"levels": [0.0] * 14, "beat_seq": 2, "live": False}},
    {"music": {"levels": [0.0] * 14, "beat_seq": 2, "live": False}},
    {"music": {"levels": LV, "beat_seq": 3, "live": True}},
    {"music": {"levels": LV, "beat_seq": 3, "live": True}},
    {"music": {"levels": LV3, "beat_seq": 4, "live": True}},
]
case("music_live", spec("music", speed=0.5), M_T, M_STEPS)
case("music_fast_gradient", spec("music", PAL3, speed=1.0, bright=0.8, bg=(10, 0, 20)), M_T, M_STEPS)
case("music_slow_pal1", spec("music", PAL1, speed=0.0), M_T, M_STEPS)
case("music_no_source", spec("music"), [0.0, 0.5, 1.5, 3.0], [{"music": None}] * 4)
case("music_idle", spec("music", PAL2), [0.0, 0.7, 1.5, 2.2],
     [{"music": {"levels": [0.0] * 14, "beat_seq": 0, "live": False}}] * 4)
case("global_bg", spec("wave", indices=IDX[:20]), [0.0, 1.0], global_bg=(9, 8, 7))


def run_case(c):
    sp = c["spec"]
    indices = IDX if sp["indices"] == "all" else list(sp["indices"])
    eng = effects.PerKeyEffectEngine(km, lambda f: None)
    eng.global_bg = tuple(c["global_bg"])
    eng._base_frame = {i: eng.global_bg for i in eng.indices}
    pal = [tuple(p) for p in sp["palette"]]
    z = effects.Zone(indices, sp["mode"], pal, tuple(sp["bg"]), sp["speed"],
                     sp["bright"], sp["direction"], sp["orient"])
    src = FakeSrc()
    eng.music = src
    cur = {"act": None, "cal": None}
    eng.get_actuation = lambda: cur["act"]
    eng.get_calibrated = lambda: cur["cal"]
    name = c["gen"] or ("music" if sp["mode"] == "music" else None)
    gen = (getattr(eng, "_g_" + c["gen"]) if c["gen"]
           else eng._gens.get(sp["mode"], eng._g_wave))
    saved = (random.random, random.choice)
    if c["scripted"]:
        random.random = lambda: 0.0
        random.choice = lambda s: s[0]
    frames = []
    try:
        for i, t in enumerate(c["times"]):
            st = c["steps"][i] if i < len(c["steps"]) else {}
            eng._depths = {int(k): v for k, v in st.get("depths", {}).items()}
            a = st.get("actuation")
            cur["act"] = None if a is None else dict(a)
            cl = st.get("calibrated")
            cur["cal"] = None if cl is None else list(cl)
            m = st.get("music", "unset")
            if m == "unset" or m is None:
                src.cur = None
                if m is None:
                    eng.music = None
                else:
                    eng.music = src
            else:
                eng.music = src
                src.cur = FakeSnap(m["levels"], m["beat_seq"], m["live"])
            frame = dict(eng._base_frame)
            gen(z, t, frame)
            frames.append(frame_json(frame))
    finally:
        random.random, random.choice = saved
    out = dict(c)
    out["spec"] = dict(sp)
    out["spec"]["indices"] = indices
    out["frames"] = frames
    return out


def helpers():
    pal3 = [tuple(p) for p in PAL3]
    h = {"gamma_lut": list(effects._GAMMA_LUT)}
    h["scale"] = [[list(c), f, list(effects._scale(c, f))]
                  for c in ((255, 165, 0), (10, 20, 30), (1, 2, 3), (255, 255, 255), (0, 0, 0))
                  for f in (-1.0, 0.0, 0.1, 0.333, 0.5, 0.9, 0.999, 1.0, 2.0)]
    h["lerp"] = [[list(a), list(b), t, list(effects._lerp(a, b, t))]
                 for a, b in (((0, 0, 0), (255, 255, 255)), ((255, 100, 0), (0, 100, 255)),
                              ((5, 200, 33), (250, 3, 99)))
                 for t in (-0.5, 0.0, 0.01, 0.25, 0.5, 0.75, 0.999, 1.0, 1.5)]
    pos = [-7.3, -1.0, -0.001, 0.0, 0.4, 1.0, 1.5, 2.999, 3.0, 3.2, 10.7, 123.456]
    h["palette_at"] = [[[list(p) for p in pl], x, list(effects._palette_at(pl, x))]
                       for pl in (pal3, [pal3[0]], pal3[:2]) for x in pos]
    us = [-1.0, 0.0, 0.1, 0.5, 0.77, 1.0, 1.4]
    h["gradient"] = [[[list(p) for p in pl], u, list(effects._gradient(pl, u))]
                     for pl in (pal3, [pal3[0]], pal3[:2]) for u in us]
    h["pressure_level"] = [[mm, act, effects.pressure_level(mm, act)]
                           for mm in (-1.0, 0.0, 0.04, 0.05, 0.5, 1.0, 1.7, 2.5, 3.39, 3.4, 5.0)
                           for act in (0.0, 0.08, 0.5, 1.7, 3.35, 9.0)]
    return h


out = {
    "source": "effects.PerKeyEffectEngine generators over device_state.KeyMap(ui/keymap.json)",
    "fps": effects.FPS,
    "keys": [{"index": i, "code": CODE.get(i, ""), "x": km.by_index[i]["x"],
              "y": km.by_index[i]["y"]} for i in IDX],
    "helpers": helpers(),
    "cases": [run_case(c) for c in CASES],
}
path = os.path.join(ROOT, "rust", "aether-effects", "tests", "golden", "effects.json")
with open(path, "w", encoding="utf-8", newline="\n") as f:
    json.dump(out, f, separators=(",", ":"))
    f.write("\n")
print("wrote %d cases, %d keys to %s (%d bytes)" % (
    len(out["cases"]), len(IDX), os.path.relpath(path, ROOT), os.path.getsize(path)))
