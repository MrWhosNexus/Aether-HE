"""The app says what each board's support rests on, the same way the README and
docs/BOARD_SUPPORT.md do: a preview board is labelled preview in both pickers,
the WIN 68 HE is "reported by owners" (not "bring-up"), and the top-bar chip
tells the cable from the 2.4 GHz dongle. Also: the zone editor takes as many
colours as the palette. The JSX is read as source; small pure helpers run
under node."""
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


def _registry():
    with open(os.path.join(HERE, "data", "board_registry.json"), encoding="utf-8") as fh:
        return {b["slug"]: b for b in json.load(fh)["boards"]}


def _node(js):
    out = subprocess.run([NODE, "-e", js], check=True, capture_output=True, text=True)
    return json.loads(out.stdout)


def _decl(src, name):
    """The text of `const <name> = ...;` up to the first line that is just `};` or ends with `;`."""
    i = src.index(f"const {name} =")
    j = src.index("\n};\n", i) + 3 if src[i:].split("\n", 1)[0].rstrip().endswith("{") \
        else src.index(";\n", i) + 1
    return src[i:j]


# Level 2 (user reported) and level 3 (preview) per docs/BOARD_SUPPORT.md; no board above its evidence.
LEVEL_STATUS = {
    "aula-win60-he": "supported",
    "aula-mini60he-pro": "supported",
    "aula-mini60he-pro-24g": "supported",
    "aula-win68-he": "reported",
    "aula-win68he-max": "bringup",
    "aula-f75-he": "bringup",
    "aula-f75-he-24g": "bringup",
}


def test_registry_status_matches_the_documented_level():
    reg = _registry()
    offered = {s for s, b in reg.items() if b.get("offerInUi")}
    assert offered == set(LEVEL_STATUS)
    for slug, status in LEVEL_STATUS.items():
        assert reg[slug]["status"] == status, slug


@pytest.mark.skipif(NODE is None, reason="node not installed")
def test_one_label_per_status_shared_by_both_pickers():
    picker = _read("src", "components", "board-picker.jsx")
    js = _decl(picker, "SUPPORT_LABEL") + "\n" + _decl(picker, "supportLabel") + (
        "\nconsole.log(JSON.stringify(['supported','reported','bringup','planned'].map(s => supportLabel({status: s}))));")
    assert _node(js) == [None, "Reported by owners", "Preview", "Preview"]
    # The picker shows it on every row that has one, and both pickers use the same helper.
    assert "supportLabel(b)" in picker
    assert "window.AetherBoardPicker = { BoardPicker, supportLabel };" in picker
    wizard = _read("src", "wizard.jsx")
    assert "Bring-up" not in wizard and "STATUS_LABEL" not in wizard
    assert "supportLabel" in wizard


def test_wizard_fallback_list_mirrors_the_offered_boards():
    wizard = _read("src", "wizard.jsx")
    table = wizard[wizard.index("const BOARDS = ["):wizard.index("];", wizard.index("const BOARDS = ["))]
    rows = dict(re.findall(r'slug: "([\w-]+)",.*?status: "(\w+)"', table))
    assert rows == LEVEL_STATUS


@pytest.mark.skipif(NODE is None, reason="node not installed")
def test_top_bar_chip_tells_cable_from_dongle():
    desk = _read("src", "desktop.jsx")
    js = "\n".join(_decl(desk, n) for n in ("BOARD_CHIP_LABEL", "BOARD_CHIP_68", "boardChipName")) + (
        "\nconsole.log(JSON.stringify(["
        "boardChipName({slug: 'aula-mini60he-pro', name: 'Aula Mini 60 HE Pro (wired)'}),"
        "boardChipName({slug: 'aula-mini60he-pro-24g', name: 'Aula Mini 60 HE Pro (2.4GHz dongle)'}),"
        "boardChipName({slug: 'aula-f75-he', name: 'AULA F75 HE (wired)'}),"
        "boardChipName({slug: 'aula-f75-he-24g', name: 'AULA F75 HE (2.4GHz dongle)'}),"
        "boardChipName({slug: 'aula-win60-he', name: 'Aula Win60 HE'}),"
        "boardChipName(null)]));")
    cable, dongle, f75, f75_dongle, win60, none = _node(js)
    assert cable != dongle and f75 != f75_dongle
    assert cable.startswith("MINI 60 HE PRO") and dongle.startswith("MINI 60 HE PRO")
    assert "2.4 GHZ" in dongle and "2.4 GHZ" in f75_dongle
    assert "CABLE" in cable and "CABLE" in f75
    assert win60 == "WIN 60 HE" and none == "WIN 60 HE"


def test_zone_colours_follow_the_palette_limit():
    lighting = _read("workspaces", "lighting.jsx")
    assert "(z.colors || []).length < MAX_COLORS" in lighting
    assert "length < 4" not in lighting
    # Declared before the zone editor that reads it.
    assert lighting.index("const MAX_COLORS = 6;") < lighting.index("(z.colors || []).length < MAX_COLORS")
