"""Golden vectors for rust/aether-effects/src/overlays.rs: what overlays.py
(unmodified) computes with an injected clock and injected sensor values.
Reference only: no HID, no OS sensors, no nvidia-smi.

Run (from the repo root):  python tools/golden/gen_overlays_golden.py
"""
import json
import os
import sys
import tempfile
import threading

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)
import device_state  # noqa: E402
import overlays  # noqa: E402

km = device_state.KeyMap()
ALL = sorted(km.by_index)
ROWS = {oid: km.indices_for_codes(codes) for oid, codes in overlays.ROW_CODES.items()}


class Clock:
    t = 0.0

    def __call__(self):
        return self.t


def fj(fr):
    return {str(k): list(v) for k, v in sorted(fr.items())}


def base_frame():
    return {i: ((i * 7) % 256, (i * 13 + 40) % 256, (i * 29 + 5) % 256) for i in ALL}


def run_layer(name, ops, blank=True, work=3.0, brk=2.0, rows=None):
    clk = Clock()
    lay = overlays.OverlayLayer(rows or ROWS, ALL, overlays.Pomodoro(work, brk), clk, blank_base=blank)
    out = []
    for op in ops:
        if "now" in op:
            clk.t = op["now"]
        k = op["op"]
        if k == "enable":
            lay.set_enabled(op["id"], op["on"], op["now"])
        elif k == "value":
            lay.set_value(op["id"], float("nan") if op["v"] == "nan" else op["v"])
        elif k == "flash":
            lay.flash(tuple(op["rgb"]), op["ms"], op["now"])
        elif k == "apply":
            fr = base_frame()
            lay.apply(fr, op["now"])
            out.append(fj(fr))
        elif k == "pomo":
            st = lay.pomodoro_state(op["now"])
            out.append(None if st is None else [st.phase, st.remaining_s, st.progress, st.elapsed_s])
    return {"name": name, "blank": blank, "work": work, "brk": brk, "ops": ops, "out": out,
            "rows": {k: v for k, v in (rows or ROWS).items()}}


A = lambda now: {"op": "apply", "now": now}
cases = []
cases.append(run_layer("nothing_on", [A(0.0)]))
cases.append(run_layer("bars", [
    {"op": "enable", "id": "cpu", "on": True, "now": 0.0},
    {"op": "enable", "id": "ram", "on": True, "now": 0.0},
    {"op": "enable", "id": "gpu", "on": True, "now": 0.0},
    A(0.0),
    {"op": "value", "id": "cpu", "v": 0.37}, {"op": "value", "id": "ram", "v": 0.8},
    {"op": "value", "id": "gpu", "v": 1.5}, A(1.0),
    {"op": "value", "id": "cpu", "v": 0.0}, {"op": "value", "id": "ram", "v": 0.95},
    {"op": "value", "id": "gpu", "v": -3}, A(2.0),
    {"op": "value", "id": "cpu", "v": 0.66}, {"op": "value", "id": "ram", "v": 0.5},
    {"op": "value", "id": "gpu", "v": 0.91}, A(3.0),
    {"op": "value", "id": "cpu", "v": "nan"}, A(4.0),
    {"op": "enable", "id": "cpu", "on": False, "now": 5.0}, A(5.0),
]))
cases.append(run_layer("no_blank", [
    {"op": "enable", "id": "cpu", "on": True, "now": 0.0},
    {"op": "value", "id": "cpu", "v": 0.5}, A(0.0)], blank=False))
cases.append(run_layer("pomodoro", [
    {"op": "pomo", "now": 0.0},
    {"op": "enable", "id": "pomodoro", "on": True, "now": 10.0},
    {"op": "pomo", "now": 10.0}, A(10.0), A(11.0), A(12.5), {"op": "pomo", "now": 12.9},
    A(12.9), A(13.0), A(13.2), A(13.9), A(14.5), A(15.0), A(15.1), A(16.4), A(20.0), A(22.5),
    {"op": "pomo", "now": 22.5},
    {"op": "enable", "id": "pomodoro", "on": True, "now": 23.0}, A(23.0), A(24.0),
    {"op": "enable", "id": "pomodoro", "on": False, "now": 25.0}, A(25.0),
    {"op": "pomo", "now": 25.0},
]))
fl = [
    {"op": "flash", "rgb": [255, 0, 0], "ms": 500, "now": 1.0}, A(1.0), A(1.25), A(1.49), A(1.5),
    {"op": "flash", "rgb": [0, 0, 255], "ms": 10, "now": 2.0}, A(2.0), A(2.03), A(2.06),
    {"op": "flash", "rgb": [0, 255, 0], "ms": 99999, "now": 3.0}, A(3.0), A(5.0), A(7.9), A(8.1),
]
for i in range(10):
    fl.append({"op": "flash", "rgb": [20 * i, 255 - 20 * i, 9], "ms": 1000, "now": 10.0 + i * 0.01})
fl.append(A(10.2))
cases.append(run_layer("flash_only", fl))
cases.append(run_layer("flash_over_bars", [
    {"op": "enable", "id": "cpu", "on": True, "now": 0.0}, {"op": "value", "id": "cpu", "v": 0.7},
    {"op": "flash", "rgb": [255, 255, 255], "ms": 400, "now": 1.0}, A(1.0), A(1.2), A(1.39)]))
partial = dict(ROWS)
partial["ram"] = ROWS["ram"][:4]
cases.append(run_layer("partial_row", [
    {"op": "enable", "id": "ram", "on": True, "now": 0.0}, {"op": "value", "id": "ram", "v": 0.5}, A(0.0)],
    rows=partial))

# --- pure helpers ---
helpers = {
    "mix": [[list(a), list(b), t, list(overlays.mix(a, b, t))]
            for a, b in (((0, 0, 0), (255, 255, 255)), ((14, 14, 22), (0, 210, 80)), ((5, 7, 9), (6, 8, 10)))
            for t in (-1, 0, 0.1, 0.25, 0.5, 0.5001, 0.75, 1, 2)],
    "color_for": [[oid, v, list(overlays.color_for(oid, v))]
                  for oid in ("cpu", "ram", "gpu") for v in (None, 0, 0.1, 0.3, 0.65, 0.7, 0.75, 0.8, 0.9, 0.92, 0.95, 1.0)],
    "bar_levels": [[v, n, overlays.bar_levels(v, n)] for v in (None, 0, 0.05, 0.37, 0.5, 0.999, 1.0) for n in (1, 10, 12)],
    "cpu_load": [[p, c, overlays.cpu_load(p, c)] for p, c in (
        (None, [1, 2]), ([10, 100], [20, 200]), ([10, 100], [10, 100]), ([10, 100], [100, 200]),
        ([10, 100], [5, 200]), ([0, 0], [50, 100]))],
    "gpu_output": [[t, overlays.parse_gpu_output(t)] for t in ("", "12\n", "12\n87\n3\n", "abc\n40\n", " 100 \n", "250\n")],
}
helpers["cpu_load"] = [[None if p is None else list(p), list(c), r] for p, c, r in
                       [(p, c, overlays.cpu_load(tuple(p) if p else None, tuple(c))) for p, c in (
                        (None, [1, 2]), ([10, 100], [20, 200]), ([10, 100], [10, 100]), ([10, 100], [100, 200]),
                        ([10, 100], [5, 200]), ([0, 0], [50, 100]))]]

# --- carrier ---
idx = ALL
carrier = []
cases_c = [
    None,
    ("light", {"fg": (255, 100, 0), "bg": (10, 20, 30), "brightness": 2, "power_on": True, "full_color": False}),
    ("light", {"fg": (255, 100, 0), "bg": (10, 20, 30), "brightness": 4, "power_on": False}),
    ("light", {"fg": (255, 100, 0), "brightness": 1, "full_color": True}),
    ("light", {"fg": (1, 2, 3), "bg": (4, 5, 6), "brightness": 3}),
    ("custom", {ALL[0]: (255, 0, 0), ALL[5]: (10, 200, 90)}, 3),
    ("custom", {ALL[1]: (255, 255, 255)}, 0),
]
for src in cases_c:
    plan = overlays.carrier_plan(src, idx)
    carrier.append({
        "src": None if src is None else {"kind": src[0], "data": (
            {k: (list(v) if isinstance(v, tuple) else v) for k, v in src[1].items()} if src[0] == "light"
            else {str(k): list(v) for k, v in src[1].items()}), "brightness": src[2] if src[0] == "custom" else None},
        "plan": {"zones": [{**z, "palette": [list(c) for c in z["palette"]], "bg": list(z["bg"])} for z in plan["zones"]],
                 "bg": list(plan["bg"]), "base": {str(k): list(v) for k, v in sorted(plan["base"].items())}}})

# --- prefs ---
settings_docs = [
    {}, {"overlays": 5}, {"other": 1, "overlays": {"profiles": {"p1": {"cpu": True, "ram": 1, "gpu": "", "pomodoro": None}}}},
    {"overlays": {"profiles": {"": {"cpu": True}, "x" * 65: {"cpu": True}, "ok": {"cpu": True}, "bad": [1]},
                  "pomodoro": {"workMin": 50, "breakMin": True}}},
    {"overlays": {"pomodoro": {"workMin": 500, "breakMin": 0.2}}},
    {"overlays": {"pomodoro": {"workMin": "x", "breakMin": 10}}},
]
prefs = []
tmp = tempfile.mkdtemp(dir=os.path.join(ROOT, ".scratch"))
for d in settings_docs:
    p = os.path.join(tmp, "s.json")
    with open(p, "w", encoding="utf-8") as f:
        json.dump(d, f)
    pr = overlays.load_prefs(p)
    prefs.append({"settings": d, "profiles": pr["profiles"], "pomodoro": pr["pomodoro"],
                  "toggles_p1": overlays.toggles_for(pr, "p1"), "toggles_zz": overlays.toggles_for(pr, "zz"),
                  "seconds": list(overlays.pomodoro_seconds(pr))})
saves = []
doc = {"keep": [1, 2], "overlays": {"profiles": {"p1": {"cpu": True}}, "pomodoro": {"workMin": 30}}}
p = os.path.join(tmp, "save.json")
with open(p, "w", encoding="utf-8") as f:
    json.dump(doc, f)
lock = threading.Lock()
steps = [("p1", "ram", True), ("p2", "cpu", False), ("p1", "cpu", False)]
for pid, oid, on in steps:
    overlays.save_toggle(p, lock, pid, oid, on)
    saves.append({"pid": pid, "oid": oid, "on": on, "after": json.load(open(p, encoding="utf-8"))})
with open(p, "w", encoding="utf-8") as f:
    json.dump({"overlays": "junk"}, f)
overlays.save_toggle(p, lock, "p9", "gpu", True)
saves.append({"pid": "p9", "oid": "gpu", "on": True, "from_junk": True, "after": json.load(open(p, encoding="utf-8"))})

# --- manager ---
class FakeGpu:
    available = True
    reason = None

    def read(self):
        return 0.5


def run_manager(name, settings_doc, gpu_ok=True, cpu_ok=True, mem_ok=True, partial_rows=False):
    clk = Clock()
    p = os.path.join(tmp, name + ".json")
    with open(p, "w", encoding="utf-8") as f:
        json.dump(settings_doc, f)
    g = FakeGpu()
    if not gpu_ok:
        g.available, g.reason = False, "nvidia-smi not found (NVIDIA GPU only)"
    rows = dict(ROWS)
    if partial_rows:
        rows["gpu"] = rows["gpu"][:3]
    mgr = overlays.OverlayManager(rows, ALL, p, threading.Lock(), cpu=(lambda: (1, 2)) if cpu_ok else (lambda: None),
                                  mem=(lambda: 0.5) if mem_ok else (lambda: None), gpu=g,
                                  gate=lambda: False, clock=clk, interval=1000.0)
    steps = []
    def rec(op, now, res):
        steps.append({"op": op, "now": now, "res": res, "status": mgr.status(),
                      "settings": json.load(open(p, encoding="utf-8"))})
    try:
        mgr.follow_profile("p1")
        steps.append({"op": ["follow", "p1"], "now": 0.0, "status": mgr.status(),
                      "settings": json.load(open(p, encoding="utf-8"))})
        for oid, on, now in (("pomodoro", True, 5.0), ("cpu", True, 6.0), ("gpu", True, 7.0), ("nope", True, 8.0),
                             ("ram", True, 9.0), ("cpu", False, 10.0), ("pomodoro", False, 11.0)):
            clk.t = now
            res = mgr.set(oid, on)
            rec(["set", oid, on], now, res)
        clk.t = 12.0
        mgr.follow_profile("p2")
        steps.append({"op": ["follow", "p2"], "now": 12.0, "status": mgr.status(),
                      "settings": json.load(open(p, encoding="utf-8"))})
    finally:
        mgr.close()
    return {"name": name, "settings": settings_doc, "gpu_ok": gpu_ok, "cpu_ok": cpu_ok, "mem_ok": mem_ok,
            "partial_rows": partial_rows, "steps": steps}


mdoc = {"overlays": {"profiles": {"p1": {"ram": True}, "p2": {"pomodoro": True}}, "pomodoro": {"workMin": 2, "breakMin": 1}}}
managers = [
    run_manager("m_ok", mdoc),
    run_manager("m_nogpu", {}, gpu_ok=False),
    run_manager("m_nocpu", {}, cpu_ok=False, mem_ok=False),
    run_manager("m_partial", {}, partial_rows=True),
]

out = {"rows": {k: v for k, v in ROWS.items()}, "all": ALL, "layers": cases, "helpers": helpers,
       "carrier": carrier, "prefs": prefs, "saves": saves, "saves_start": doc, "managers": managers,
       "keys": [{"code": c, "index": i} for c, i in sorted(km.index_of_code.items())]}
path = os.path.join(ROOT, "rust", "aether-effects", "tests", "golden", "overlays.json")
with open(path, "w", encoding="utf-8", newline="\n") as f:
    json.dump(out, f, separators=(",", ":"), allow_nan=False)
    f.write("\n")
print("wrote %d layer cases, %d managers to %s" % (len(cases), len(managers), os.path.relpath(path, ROOT)))
