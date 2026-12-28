"""capture_tool.redact: user names out of paths/logs; settings allowlist."""
import json

import pytest

from capture_tool import redact as r


@pytest.mark.parametrize("text", [
    r"C:\Users\Jane Doe\AppData\Local\AetherHE\aether.log",
    json.dumps(r"C:\Users\Jane Doe\AppData\x"),
    "c:/users/Jane Doe/Desktop/a.txt",
    "/home/Jane Doe/.config/AetherHE",
    "/Users/Jane Doe/Library",
    r"log=C:\Users\Jane Doe",
])
def test_redacts_any_user_folder_even_unknown_names(text):
    out = r.redact(text, names=["somebodyelse"])
    assert "Jane" not in out and "Doe" not in out
    assert "<user>" in out


def test_keeps_the_rest_of_the_path():
    assert r.redact(r"C:\Users\bob\AppData\x.log", names=[]) == r"C:\Users\<user>\AppData\x.log"


def test_redacts_the_name_anywhere_case_insensitively():
    assert r.redact("host BOBBY-PC user Bobby", names=["bobby"]) == "host <user>-PC user <user>"


def test_short_names_only_inside_paths():
    out = r.redact(r"al value C:\Users\al\x", names=["al"])
    assert out == r"al value C:\Users\<user>\x"


def test_name_that_is_part_of_the_placeholder():
    assert r.redact(r"C:\Users\user\x by user", names=["user"]) == r"C:\Users\<user>\x by <user>"


def test_default_name_comes_from_the_environment(monkeypatch):
    monkeypatch.setenv("USERNAME", "Zelda99")
    assert r.redact("hello zelda99") == "hello <user>"


def test_redact_obj_walks_keys_and_values():
    out = r.redact_obj({"bobby": ["by Bobby", {"n": 3, "p": None}]}, names=["bobby"])
    assert out == {"<user>": ["by <user>", {"n": 3, "p": None}]}


ALLOWED = {"startMinimized", "autoUpdate", "collectKeyStats", "games.autoSwitch",
           "globals.autoConnect", "globals.section", "profile_count"}


def test_settings_summary_is_an_allowlist():
    s = {"startMinimized": True, "autoUpdate": False, "collectKeyStats": False,
         "games": {"autoSwitch": True, "map": {"SECRETGAME": "SECRETPATH"}},
         "globals": {"autoConnect": True, "section": "lighting", "other": "SECRET"},
         "profiles": [{"id": "SECRETID", "name": "SECRETNAME"}, {}],
         "activeProfile": "SECRETID", "macroNames": {"0": "SECRETMACRO"},
         "overlays": {"SECRETID": {}}}
    out = r.settings_summary(s)
    assert out == {"startMinimized": True, "autoUpdate": False, "collectKeyStats": False,
                   "games.autoSwitch": True, "globals.autoConnect": True,
                   "globals.section": "lighting", "profile_count": 2}
    assert "SECRET" not in json.dumps(out)


@pytest.mark.parametrize("bad", [
    None, 5, "x", [],
    {"games": 3, "globals": "x", "profiles": {}, "startMinimized": "yes",
     "autoUpdate": "SECRET", "collectKeyStats": 1},
    {"globals": {"section": "C:\\Users\\bob"}}, {"globals": {"section": "a" * 40}},
])
def test_settings_summary_tolerates_junk(bad):
    out = r.settings_summary(bad)
    assert set(out) == ALLOWED
    assert out["autoUpdate"] is None and out["games.autoSwitch"] is None
    assert out["globals.section"] is None and out["profile_count"] == 0
    assert isinstance(out["startMinimized"], bool)
    assert isinstance(out["collectKeyStats"], bool)
