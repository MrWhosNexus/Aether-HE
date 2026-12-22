"""Golden shapes/vectors for rust/aether-host: what gamepad.py, app_web.Api's
gamepad/music bridges, music.MusicSource.status() and overlays.GpuProbe produce.
Reference only: no HID, no audio, no pad, no process. Python modules that need
hardware libs (hid, webview, pystray, PIL) are stubbed HERE only so app_web can
be imported; the repo's Python is untouched.

Run (from the repo root):  python tools/golden/gen_host_golden.py
"""
import json
import os
import sys
import types
from unittest import mock

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)
for m in ("hid", "webview", "pystray", "PIL", "PIL.Image", "PIL.ImageDraw"):
    sys.modules.setdefault(m, mock.MagicMock())
import app_web  # noqa: E402
import gamepad  # noqa: E402
import music  # noqa: E402
import overlays  # noqa: E402

REAL_PLATFORM = sys.platform


class FakeVg:
    class VX360Gamepad:
        def reset(self): pass
        def update(self): pass


def with_backend(platform, backend, fn):
    old = (sys.platform, gamepad._BACKEND, gamepad._vg, gamepad.EVDEV_AVAILABLE, gamepad._VIGEM_PRESENT)
    sys.platform = platform
    gamepad._BACKEND = backend
    gamepad._vg = FakeVg if backend == "vgamepad" else None
    gamepad.EVDEV_AVAILABLE = backend is not None
    gamepad._VIGEM_PRESENT = None
    try:
        return fn()
    finally:
        sys.platform, gamepad._BACKEND, gamepad._vg, gamepad.EVDEV_AVAILABLE, gamepad._VIGEM_PRESENT = old


combos = []
for platform, backend in (("win32", None), ("win32", "vgamepad"), ("linux", None), ("darwin", None)):
    def run():
        fake = types.SimpleNamespace(_pad_thread=None)
        return {
            "backend_status": gamepad.backend_status(),
            "platform_capable": gamepad.platform_capable(),
            "platform_info": app_web.Api.platform_info(fake),
            "gamepad_status": app_web.Api.gamepad_status(fake),
        }
    combos.append({"platform": platform, "backend": backend, **with_backend(platform, backend, run)})

# --- set_gamepad_map ---
class MapFake:
    def __init__(self):
        self.pad = None
        self._pad_map = "unset"
        self._pad_thread = None


map_payloads = [
    [], None,
    [{"key": "A", "axis": "LX", "direction": -1, "threshold_mm": 2.0}, {"key": "Space", "axis": "BTN_X"}],
    [{"key": "W", "axis": "RT"}, {"key": "", "axis": "LX"}, {"key": "Q"}, {"axis": "LY"}],
    [{"key": "A", "axis": "NOPE"}, {"key": "B", "axis": "ALSO_BAD"}, {"key": "C", "axis": "NOPE"}],
    [{"key": "A", "axis": "LX", "direction": "x"}],
    [{"key": "A", "axis": "LX", "direction": "-1", "threshold_mm": "0.5"}],
    [{"key": "A", "axis": "LX", "direction": 2.9, "threshold_mm": "abc"}],
    [{"key": "A", "axis": "LX", "direction": None}],
    [{"key": "A", "axis": "LX", "threshold_mm": None}],
    [{"key": "A", "axis": "LX", "direction": True}],
    ["A", "B"],
    [5],
    [{"key": 7, "axis": "LX"}],
]
setmaps = []
for p in map_payloads:
    f = MapFake()
    res = app_web.Api.set_gamepad_map(f, p)
    pm = f._pad_map
    setmaps.append({"payload": p, "result": res,
                    "pad_map": None if pm in (None, "unset") else [[k.key, k.axis, k.direction, k.threshold_mm] for k in pm],
                    "unset": pm == "unset"})

# --- update maths through _VgamepadPad with a recording fake ---
class RecPad:
    def __init__(self):
        self.buttons = set()
        self.calls = {}

    def press_button(self, button): self.buttons.add(button)
    def release_button(self, button): self.buttons.discard(button)
    def left_joystick_float(self, x_value_float, y_value_float): self.calls["l"] = [x_value_float, y_value_float]
    def right_joystick_float(self, x_value_float, y_value_float): self.calls["r"] = [x_value_float, y_value_float]
    def left_trigger_float(self, value_float): self.calls["lt"] = value_float
    def right_trigger_float(self, value_float): self.calls["rt"] = value_float
    def update(self): pass


BITS = {"XUSB_GAMEPAD_A": 0x1000, "XUSB_GAMEPAD_B": 0x2000, "XUSB_GAMEPAD_X": 0x4000, "XUSB_GAMEPAD_Y": 0x8000,
        "XUSB_GAMEPAD_LEFT_SHOULDER": 0x0100, "XUSB_GAMEPAD_RIGHT_SHOULDER": 0x0200}
ENUM = types.SimpleNamespace(**BITS)
custom = [gamepad.KeyMap("A", "LX", -1), gamepad.KeyMap("D", "LX", 1), gamepad.KeyMap("W", "LY", 1),
          gamepad.KeyMap("Q", "RX", -1), gamepad.KeyMap("E", "RY", 1), gamepad.KeyMap("R", "LT"),
          gamepad.KeyMap("F", "RT"), gamepad.KeyMap("G", "RT"), gamepad.KeyMap("Z", "BTN_B", threshold_mm=0.5),
          gamepad.KeyMap("X", "BTN_LB", threshold_mm=2.0), gamepad.KeyMap("C", "BTN_RB"),
          gamepad.KeyMap("V", "BTN_Y", threshold_mm=1.0), gamepad.KeyMap("V2", "BTN_Y", threshold_mm=3.0)]
depth_sets = [
    {}, {"A": 3.4}, {"A": 0.1}, {"A": 0.15}, {"A": 1.0, "D": 2.0}, {"A": 5.0, "D": -1.0},
    {"W": 0.5, "S": 3.0, "Space": 1.0}, {"W": 3.4, "S": 3.4, "Space": 0.99}, {"Space": 1.0}, {"Space": 4.0},
    {"A": 2.0, "D": 2.0, "W": 1.7, "Q": 3.0, "E": 0.2, "R": 1.1, "F": 2.5, "G": 2.5, "Z": 0.5, "X": 2.0, "C": 1.49,
     "V": 1.0, "V2": 4.0},
    {"F": 3.4, "G": 3.4}, {"V": 2.0, "V2": 0.0},
]
updates = []
for name, maps in (("default", gamepad.DEFAULT_DRIVING_MAP), ("custom", custom)):
    for d in depth_sets:
        p = gamepad._VgamepadPad(list(maps), gamepad.MAX_TRAVEL_MM)
        p._pad = RecPad()
        p._btn_enum = ENUM
        p.update(d)
        bits = 0
        # buttons are tracked as enum values == bit masks
        for b in p._pad.buttons:
            bits |= b
        c = p._pad.calls
        updates.append({"map": name, "depths": d, "l": c["l"], "r": c["r"], "lt": c["lt"], "rt": c["rt"], "buttons": bits})
maps_json = {
    "default": [[k.key, k.axis, k.direction, k.threshold_mm] for k in gamepad.DEFAULT_DRIVING_MAP],
    "custom": [[k.key, k.axis, k.direction, k.threshold_mm] for k in custom],
}

# --- music status shapes ---
def mk(avail):
    return music.MusicSource(backend_factory=lambda: None, spectrum_factory=lambda *a: None, available=avail)


mstat = []
for avail in ((True, None), (False, "Music visualizer needs Windows (WASAPI loopback capture).")):
    for state, device, error in (("off", None, None), ("starting", None, None), ("listening", "Fake Speakers", None),
                                 ("no_device", None, None), ("error", None, "boom"), ("error", None, None)):
        s = mk(avail)
        s._state, s._device, s._error = state, device, error
        mstat.append({"avail": [avail[0], avail[1]], "state": state, "device": device, "error": error,
                      "status": dict(s.status(), ok=True)})
idle = app_web.Api.music_status(types.SimpleNamespace(_music=None))

# --- GpuProbe ---
class Boom(Exception):
    pass


def probe_run(exe, seq):
    it = iter(seq)

    def runner(_exe):
        v = next(it)
        if v == "RAISE":
            raise Boom("x")
        return v
    p = overlays.GpuProbe(which=lambda n: exe, runner=runner)
    out = []
    for _ in seq:
        r = p.read()
        out.append([r, p.available, p.reason])
    return out


gpu = [
    {"exe": "C:/x/nvidia-smi.exe", "seq": ["50\n", "", "abc", "RAISE", "7\n", "12\n87\n"], "out": None},
    {"exe": "C:/x/nvidia-smi.exe", "seq": ["", "", "", "50\n"], "out": None},
    {"exe": None, "seq": [], "out": None},
]
for g in gpu:
    g["out"] = probe_run(g["exe"], g["seq"])
no_exe = overlays.GpuProbe(which=lambda n: None, runner=lambda e: "")
gpu_none = [no_exe.available, no_exe.reason, no_exe.read()]

procstat = ["cpu  100 5 50 800 20 0 3 0 0 0\ncpu0 1 1 1 1\n", "intr 1\n", "cpu  1 2 3\n", "cpu  a b c d\n", ""]
meminfo = ["MemTotal: 1000 kB\nMemAvailable: 250 kB\n", "MemTotal: 0 kB\nMemAvailable: 0 kB\n", "MemFree: 1 kB\n", ""]
sensors = {
    "proc_stat": [[t, list(r) if (r := overlays.parse_proc_stat(t)) else None] for t in procstat],
    "meminfo": [[t, overlays.parse_meminfo(t)] for t in meminfo],
}

out = {"gamepad_combos": combos, "set_map": setmaps, "updates": updates, "maps": maps_json,
       "music_status": mstat, "music_idle_keys": sorted(idle.keys()), "gpu": gpu, "gpu_none": gpu_none,
       "sensors": sensors}
path = os.path.join(ROOT, "rust", "aether-host", "tests", "golden", "host.json")
with open(path, "w", encoding="utf-8", newline="\n") as f:
    json.dump(out, f, separators=(",", ":"), allow_nan=False)
    f.write("\n")
print("wrote %s (%d bytes)" % (os.path.relpath(path, ROOT), os.path.getsize(path)))
