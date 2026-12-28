"""Aether Capture (the diagnostic tool) is packaged, released, and never
mistaken for an app update.

Same bug class as test_packaging.py: the protocol modules are resolved by name
from the board registry, and data files are read from disk, so a missing spec
entry only shows up in the frozen exe.
"""
import ast
import glob
import os

import pytest

import boards
import updater

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SPEC = os.path.join(ROOT, "AetherCapture.spec")


def _read(*parts):
    with open(os.path.join(ROOT, *parts), encoding="utf-8") as f:
        return f.read()


def _spec_list(name):
    for node in ast.walk(ast.parse(_read("AetherCapture.spec"))):
        if (isinstance(node, ast.Assign)
                and any(getattr(t, "id", None) == name for t in node.targets)):
            return ast.literal_eval(node.value)
    raise AssertionError(f"AetherCapture.spec has no `{name} = [...]`")


def _call_kwargs(func):
    for node in ast.walk(ast.parse(_read("AetherCapture.spec"))):
        if isinstance(node, ast.Call) and getattr(node.func, "id", None) == func:
            return {k.arg: k.value for k in node.keywords}, node.args
    raise AssertionError(f"AetherCapture.spec never calls {func}()")


def test_spec_hidden_imports():
    needed = {"hid", "validate_keymap", "capture_tool.gui", "protocol",
              "protocol_mini60", "protocol_magnet", "protocol_sonix",
              "protocol_sayo"}
    assert not needed - set(_spec_list("hidden"))


def test_spec_hidden_imports_cover_registry_protocols():
    named = {p.protocol for p in boards.load_registry().profiles if p.protocol}
    assert named
    assert not named - set(_spec_list("hidden"))


def test_spec_bundles_the_files_read_at_runtime():
    datas = set(_spec_list("datas"))
    assert {("data/board_registry.json", "data"),
            ("ui/keymap.json", "ui"),
            ("ui/layouts/*.json", "ui/layouts")} <= datas
    # Every keymap the registry points at is matched by one of those entries.
    bundled = {os.path.normcase(os.path.normpath(p))
               for src, _ in datas for p in glob.glob(os.path.join(ROOT, src))}
    for p in boards.load_registry().profiles:
        if p.keymap:
            assert os.path.normcase(os.path.normpath(p.keymap)) in bundled, p.keymap


def test_spec_is_a_windowed_one_file_exe():
    kwargs, args = _call_kwargs("EXE")
    assert ast.literal_eval(kwargs["name"]) == "AetherCapture"
    assert ast.literal_eval(kwargs["console"]) is False
    assert ast.literal_eval(kwargs["icon"]) == "ui/assets/logo.ico"
    assert "exclude_binaries" not in kwargs, "that would make it one-folder"
    assert "COLLECT(" not in _read("AetherCapture.spec")
    analysis, a_args = _call_kwargs("Analysis")
    assert ast.literal_eval(a_args[0]) == ["aether_capture.py"]
    assert ast.literal_eval(analysis["pathex"]) == [".", "tools"]
    assert "tkinter" not in ast.literal_eval(analysis["excludes"])


def test_build_script_builds_capture_after_the_app():
    bat = _read("build_installer.bat")
    step = (r"venv-web\Scripts\pyinstaller.exe --clean --noconfirm "
            r"AetherCapture.spec || exit /b 1")
    assert step in bat
    assert bat.index("AetherHE.spec || exit") < bat.index(step)
    assert r"dist\AetherCapture.exe" in bat.split("echo Done.", 1)[1]


def test_release_workflow_ships_capture():
    y = _read(".github", "workflows", "release.yml")
    windows = y.split("\n  windows:\n", 1)[1].split("\n  linux:\n", 1)[0]
    assert "dist/AetherCapture.exe" in windows
    mandatory = next(l for l in y.splitlines() if l.strip().startswith("for f in "))
    assert "artifacts/windows/AetherCapture.exe" in mandatory
    files = next(l for l in y.splitlines() if l.strip().startswith("FILES=$'"))
    assert r"\nartifacts/windows/AetherCapture.exe" in files


def _asset(name):
    return {"name": name, "state": "uploaded", "size": 1, "digest": "",
            "browser_download_url": "https://x/" + name}


@pytest.mark.parametrize("names, expected", [
    (["AetherCapture.exe"], None),
    (["AetherCapture.exe", "AetherHE-Setup.exe"], "AetherHE-Setup.exe"),
    (["AetherCapture.exe", "AetherHE.exe"], "AetherHE.exe"),
])
def test_updater_never_offers_capture_as_the_update(names, expected):
    got = updater._pick_asset_full([_asset(n) for n in names], "windows")
    assert (got and got["name"]) == expected
