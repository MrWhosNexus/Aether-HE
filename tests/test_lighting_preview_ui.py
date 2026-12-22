"""WIN 68 HE Max preview honesty: custom mode shows the background (no phantom
keys), a board switched off is dark, and effect names read from the vendor
driver's source are marked. The pure helpers run in node when installed."""
import json
import os
import re
import shutil
import subprocess

import pytest

import app_web
import boards

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
NODE = shutil.which("node")


def _read(*parts):
    with open(os.path.join(HERE, "ui", "runtime_src", *parts), encoding="utf-8") as fh:
        return fh.read()


LIGHTING = _read("workspaces", "lighting.jsx")
APP = _read("src", "app.jsx")


def _fn(name):
    return re.search(r"const %s = \(.*?\n\};" % name, LIGHTING, re.S).group(0)


@pytest.mark.skipif(not NODE, reason="node not installed")
def test_custom_preview_and_unverified_names():
    js = "\n".join([
        'const LIGHT_MODES=[{id:"static"},{id:"custom"}], DATA_MODE_ICONS={};',
        "const modeRuleFor=()=>null;",
        _fn("modeGridFor"), _fn("previewSimColor"),
        """const mode={id:"fw-a",name:"A",nameUnverified:true};
        const s={pattern:"custom",colors:["#ff0000"],bgColor:"#000010"};
        console.log(JSON.stringify({
          custom:[0,1,6].map(i=>previewSimColor(null,s,i)),
          host:modeGridFor({hostEngine:true,modes:[mode,{id:"static",nameUnverified:true}]}),
          fw:modeGridFor({hostEngine:false,modes:[mode]})}))""",
    ])
    out = json.loads(subprocess.run([NODE, "-e", js], capture_output=True, text=True,
                                    check=True).stdout)
    assert out["custom"] == ["#000010"] * 3
    assert [m["id"] for m in out["host"] if m.get("nameUnverified")] == ["static", "fw-a"]
    assert out["fw"][0]["nameUnverified"] is True


def test_preview_is_dark_when_the_lights_are_off():
    memo = re.search(r"const ledMap = useMemo\(.*?\}, \[([^\]]*)\]\);", APP, re.S)
    assert 'if (!power) { m[code] = "#000000"; return; }' in memo.group(0)
    assert "power" in [d.strip() for d in memo.group(1).split(",")]


def test_the_grid_marks_unverified_names_and_says_why():
    assert "data-unverified-note" in LIGHTING
    assert "vendor driver's source" in LIGHTING


def test_the_flag_reaches_the_ui_from_python():
    board = boards.load_registry().by_slug("aula-win68he-max")
    modes = app_web._lighting_block(board)["modes"]
    assert [m["id"] for m in modes if m.get("nameUnverified")] == [
        m["id"] for m in modes if m["id"].startswith("fw-")]
    assert any(m.get("nameUnverified") for m in modes)
