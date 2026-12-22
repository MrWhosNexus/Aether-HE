"""The on-screen keyboard: every registry entry is drawn with a row set that
holds exactly the keys of its layout JSON, so every key can be selected.
`uiLayout` in the registry picks the drawing; without it both apps infer
"60"/"68" from the key codes. The row arrays in keyboard.jsx are plain JSON
literals so this test can read them without a JS runtime."""
import json
import os
import re

import pytest

import app_web
import boards
import device_state as ds

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def _read(*parts):
    with open(os.path.join(HERE, *parts), encoding="utf-8") as fh:
        return fh.read()


KB = _read("ui", "runtime_src", "src", "keyboard.jsx")
REG = boards.load_registry()


def _layouts():
    """{uiLayout id: (rows, cols)} from keyboard.jsx's LAYOUTS table."""
    out = {}
    table = re.search(r"const LAYOUTS = \{(.*?)\n\};", KB, re.S).group(1)
    for lid, const, cols in re.findall(r'"([\w-]+)": \{ rows: (\w+), cols: (\d+) \}', table):
        literal = re.search(r"const %s = (\[\n.*?\n\]);" % const, KB, re.S).group(1)
        out[lid] = (json.loads(literal), int(cols))
    return out


def _ui_layout_of(profile):
    api = app_web.Api.__new__(app_web.Api)
    api.board, api.km = profile, ds.KeyMap(profile.keymap)
    return api._ui_layout()


def test_every_drawing_is_known_to_both_apps_and_rows_fill_the_grid():
    layouts = _layouts()
    assert set(layouts) == set(boards.UI_LAYOUTS)
    rust = re.search(r"const UI_LAYOUTS: \[&str; \d+\] = \[(.*?)\];",
                     _read("rust", "aether-app", "src", "boards.rs")).group(1)
    assert set(re.findall(r'"([\w-]+)"', rust)) == set(boards.UI_LAYOUTS)
    for lid, (rows, cols) in layouts.items():
        codes = [k[2] for row in rows for k in row if k[2]]
        assert len(codes) == len(set(codes)), lid
        for i, row in enumerate(rows):
            assert sum(k[1] for k in row) == cols, (lid, i)


@pytest.mark.parametrize("slug", [p.slug for p in REG.profiles])
def test_every_key_of_every_board_can_be_selected(slug):
    profile = REG.by_slug(slug)
    km = ds.KeyMap(profile.keymap)
    assert ds.design_codes_for(km.keys) is not None, "layout has an unknown or duplicate code"
    rows, _cols = _layouts()[_ui_layout_of(profile)]
    drawn = {k[2] for row in rows for k in row if k[2]}
    assert drawn == set(km.index_of_code)
    assert len(km.index_of_code) == len(km.keys)


def test_every_entry_declares_its_drawing():
    assert [p.slug for p in REG.profiles if not p.ui_layout] == []
    want = {"aula-kp-te153": "69-iso", "aula-f75-he": "75", "aula-f75-he-24g": "75",
            "aula-f75-tri-mode": "75-tri", "aula-win68-he": "68", "aula-win60-he": "60"}
    for slug, lid in want.items():
        assert REG.by_slug(slug).ui_layout == lid, slug


def test_declared_ui_layout_wins_and_inference_is_the_fallback():
    api = app_web.Api.__new__(app_web.Api)
    api.km = ds.KeyMap("ui/keymap.json")
    api.board = None
    assert api._ui_layout() == "60"
    api.board = REG.by_slug("aula-kp-te153")
    assert api._ui_layout() == "69-iso"


def test_unknown_ui_layout_fails_closed(tmp_path):
    path = tmp_path / "registry.json"
    path.write_text(json.dumps({"default": "a", "boards": [
        {"slug": "a", "vid": "0x1234", "pid": "0x0001", "keymap": "ui/keymap.json",
         "uiLayout": "96"}]}), encoding="utf-8")
    with pytest.raises(boards.BoardRegistryError, match="uiLayout"):
        boards.load_registry(str(path))


def test_iso_enter_spans_two_rows_with_a_spacer_under_it():
    rows, _ = _layouts()["69-iso"]
    enter = next(k for k in rows[1] if k[2] == "Enter")
    assert enter[4:] == ["tall"]
    assert [k for k in rows[2] if not k[2]] == [["", enter[1], ""]]
    # spacer sits under the Enter: same start column
    start = lambda row, pred: sum(k[1] for k in row[:next(i for i, k in enumerate(row) if pred(k))])
    assert start(rows[1], lambda k: k[2] == "Enter") == start(rows[2], lambda k: not k[2])
    # the rest of the app never sees spacers
    assert "const keysOnly" in KB
