"""Seven UI defects: failed writes that looked like success, a disconnect that
did not hold, a palette count over its limit, and overlapping layouts. The JSX
is read as source; the Actuation layout planner is also run under node."""
import json
import os
import re
import shutil
import subprocess

import pytest

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(HERE, "ui", "runtime_src")
NODE = shutil.which("node")


def _read(*parts):
    with open(os.path.join(SRC, *parts), encoding="utf-8") as fh:
        return fh.read()


def _between(text, start, end):
    i = text.index(start)
    return text[i:text.index(end, i + len(start))]


# 1. Keymap: a failed remap is shown as a failure
def test_remap_returns_the_reply_and_fails_when_offline():
    fn = _between(_read("src", "app.jsx"), "const remapSelected", "ctx — the single object")
    assert 'return bridgeReply("set_remap"' in fn
    assert 'return bridgeReply("reset_remap"' in fn
    assert "the keyboard is not connected" in fn


def test_remap_editor_claims_success_only_on_an_ok_reply():
    km = _read("workspaces", "keymap.jsx")
    assert "await remapSelected(" in km and "await resetRemapSelected()" in km
    assert "Not remapped: " in km and "Default not restored: " in km
    assert 'showFlash("applied")' not in km


# 2. A manual disconnect holds
def test_manual_disconnect_is_not_undone_by_the_watchdog():
    app = _read("src", "app.jsx")
    assert "userDisconnected.current = true" in _between(app, "const togglePair", "const sameJson")
    dog = _between(app, "const tick = async () => {\n      if (!alive || busy || connectingRef",
                   "setInterval(tick, 2500)")
    assert "if (autoConnect && !userDisconnected.current)" in dog
    assert "if (autoConnect) userDisconnected.current = false;" in app
    assert "userDisconnected.current = false;" in _between(app, "const selectBoard", "const c = await")


# 3. A failed lighting write is reported, once per notice lifetime
def test_lighting_writes_report_failures():
    app = _read("src", "app.jsx")
    assert "Lighting not written: " in app
    effects = _between(app, "PER-BOARD DISPATCH", "Actuation / Rapid Trigger: EXPLICIT")
    assert "sendLight(built.calls)" in effects
    assert 'sendLight([["start_multicolor"' in effects
    assert 'sendLight([["start_zones"' in effects
    assert "now - lightFailAt.current < 6000" in app


# 4. Palette count and limit agree
def test_palette_limit_covers_the_default_colours():
    app = _read("src", "app.jsx")
    default = re.search(r"const \[colors, setColors\] = useState\(\[(.*?)\]\)", app).group(1)
    lit = _read("workspaces", "lighting.jsx")
    limit = int(re.search(r"const MAX_COLORS = (\d+);", lit).group(1))
    assert len(default.split(",")) <= limit
    assert "{palette.length}/4" not in lit and "palette.length < 4" not in lit
    assert "Math.max(MAX_COLORS, palette.length)" in lit


# 5. The board chip is part of the top bar, not floating over the page
def test_board_picker_does_not_float_over_the_workspace():
    picker = _read("src", "components", "board-picker.jsx")
    assert 'className="fixed' not in picker
    assert "renderPicker" in _read("src", "desktop.jsx")
    assert "renderPicker={" in _read("src", "app.jsx")


# 6. Actuation layout and key legends
OLD = {"travel": (40, 32, 680, 430), "dead": (736, 32, 460, 300), "switch": (736, 352, 460, 430),
       "poll": (40, 488, 380, 300), "calib": (440, 488, 456, 360)}

HARNESS = r"""
const fs = require("fs");
const input = JSON.parse(process.argv[3]);
global.React = { useState: () => [], useMemo: () => null, createElement: () => null };
const mem = (o) => ({ getItem: k => k in o ? o[k] : null, removeItem: k => { delete o[k]; } });
global.window = { localStorage: mem({}) };
eval(fs.readFileSync(process.argv[2], "utf8"));   // our own built bundle, as in test_socd_model
const B = window.AetherWorkspaces.ACTUATION_BOARD;
const store = { ...input };
const plan = B.planLayout(mem(store));
const widgets = window.AetherWorkspaces.ACTUATION_WIDGETS;
console.log(JSON.stringify({ plan, left: Object.keys(store),
  fresh: widgets.map(w => ({ id: w.id, ...w.default, min: w.min })) }));
"""


def _plan(tmp_path, saved):
    harness = tmp_path / "plan.js"
    harness.write_text(HARNESS, encoding="utf-8")
    built = os.path.join(SRC, "build", "ws_actuation.js")
    out = subprocess.run([NODE, str(harness), built, json.dumps(saved)],
                         capture_output=True, text=True, check=True)
    return json.loads(out.stdout)


def _saved(rects, dy=0, keyboard=True):
    out = {f"aether-wgt:actuation:{k}": json.dumps(
        {"pos": {"x": x, "y": y + dy}, "size": {"w": w, "h": h}, "minimized": False})
        for k, (x, y, w, h) in rects.items()}
    if keyboard:
        out["aether-wgt:actuation:keyboard"] = json.dumps(
            {"pos": {"x": 40, "y": 32}, "size": {"w": 1156, "h": 440}, "minimized": False})
    return out


def _overlaps(rects):
    hit = []
    for i, a in enumerate(rects):
        for b in rects[i + 1:]:
            if (a["x"] < b["x"] + b["w"] and b["x"] < a["x"] + a["w"]
                    and a["y"] < b["y"] + b["h"] and b["y"] < a["y"] + a["h"]):
                hit.append((a["id"], b["id"]))
    return hit


@pytest.mark.skipif(not NODE, reason="node not installed")
def test_fresh_actuation_layout_has_no_overlap(tmp_path):
    fresh = _plan(tmp_path, {})["fresh"]
    assert _overlaps(fresh) == []
    for w in fresh:
        assert w["w"] >= w["min"]["w"] and w["h"] >= w["min"]["h"], w["id"]


@pytest.mark.skipif(not NODE, reason="node not installed")
def test_untouched_saved_layout_moves_to_the_new_arrangement(tmp_path):
    got = _plan(tmp_path, _saved(OLD, dy=460))
    assert got["plan"]["migrated"] is True
    assert got["left"] == ["aether-wgt:actuation:keyboard"]
    d = got["plan"]["defaults"]
    assert _overlaps([{"id": k, **v} for k, v in d.items()]) == []


@pytest.mark.skipif(not NODE, reason="node not installed")
def test_a_layout_the_user_arranged_is_kept(tmp_path):
    saved = _saved({**OLD, "dead": (800, 40, 460, 300)}, dy=460)
    got = _plan(tmp_path, saved)
    assert got["plan"]["migrated"] is False
    assert sorted(got["left"]) == sorted(saved)


def test_actuation_key_legends_sit_above_the_value_and_clear_of_the_mark():
    kb = _read("src", "keyboard.jsx")
    assert 'mode === "actuation" ? "absolute top-1 left-1.5"' in kb
    assert re.search(r'data-act-tick className="absolute right-0 w-1 ', kb)


# 7. Calibration shows only what the keyboard accepted
def test_calibration_state_follows_the_reply():
    fn = _between(_read("src", "app.jsx"), "const handleCalibrate", "// Gamepad: push")
    assert re.search(r"if \(r && r\.ok\) \{[^}]*setCalibrating\(start\);", fn, re.S)
    assert "Calibration did not start: " in fn and "Calibration did not stop: " in fn
    assert not re.search(r"const handleCalibrate = \(start\) => \{\s*setCalibrating", fn)
