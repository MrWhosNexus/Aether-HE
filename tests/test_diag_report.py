"""tools/diag_report.py: reads a diagnostic zip from an untrusted stranger."""
import json
import os
import subprocess
import sys
import warnings
import zipfile

import pytest

from capture_tool import bundle as b
from tools import diag_report

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def _frame(*head):
    return bytes(list(head) + [0] * (64 - len(head))).hex()


def _probe(name, received=(), **extra):
    entry = {"name": name, "result": {"ok": 1},
             "sent": [{"t": 0, "dir": "out", "hex": _frame(1, 13)}],
             "received": [{"t": 1, "dir": "in", "hex": h} for h in received],
             "refused": []}
    entry.update(extra)
    return entry


def _zip(path, *, board=None, probe=None, reports=None, system=None, devices=None,
         text="lights broke", refused=None):
    report = b.build_report(
        system=system or {"os": "Windows", "os_version": "10.0",
                          "installed_aether_version": "0.6.5"},
        devices=devices if devices is not None else [
            {"vid": "0x2e3c", "pid": "0xc365", "product": "WIN 60 HE"}],
        board=board or {"recognised": True, "slug": "aula-win60-he",
                        "name": "Aula Win60 HE", "vid": "0x2e3c",
                        "pid": "0xc365", "firmware": "FW-1.0"},
        problem={"category": "lighting", "text": text},
        capture={"armed": False, "refused": refused,
                 "reports": [{"t": 1, "hex": h} for h in (reports or [])]},
        probe=probe or [])
    b.write_zip(str(path), report, [], {}, names=["nobody-here"])
    return str(path)


def _run(capsys, *args):
    code = diag_report.main(list(args))
    out = capsys.readouterr()
    return code, out.out, out.err


def test_prints_board_registry_firmware_and_probe_status(tmp_path, capsys):
    path = _zip(tmp_path / "a.zip", probe=[
        _probe("device_info", [_frame(1, 13, 7)]),
        _probe("read_init_info", error="RuntimeError: no reply"),
        _probe("read_switch_list", refused=[{"t": 0, "dir": "refused", "hex": "00"}]),
        _probe("read_max_trigger_travel")])
    code, out, _ = _run(capsys, path)
    assert code == 0
    for expected in ("Aula Win60 HE", "2e3c:c365", "FW-1.0", "0.6.5", "lights broke",
                     "device_info: answered", "read_init_info: errored",
                     "no reply", "read_switch_list: refused",
                     "read_max_trigger_travel: no reply received",
                     "product string 'WIN 60 HE' matches aula-win60-he"):
        assert expected in out, expected


def test_unknown_ids_and_wrong_claim_are_called_out(tmp_path, capsys):
    path = _zip(tmp_path / "a.zip", devices=[], board={
        "recognised": True, "slug": "aula-win60-he", "name": "X", "vid": "0x1234",
        "pid": "0x0001", "firmware": None})
    code, out, _ = _run(capsys, path)
    assert code == 0
    assert "not in the registry" in out and "does not match" in out


def test_baseline_diff(tmp_path, capsys):
    same, old, new = _frame(1, 13, 1), _frame(1, 13, 2, 5), _frame(1, 13, 2, 9)
    base = _zip(tmp_path / "base.zip", reports=[_frame(1, 33)],
                probe=[_probe("device_info", [same, old]), _probe("gone")])
    theirs = _zip(tmp_path / "a.zip", reports=[_frame(1, 99)],
                  probe=[_probe("device_info", [same, new])])
    code, out, _ = _run(capsys, theirs, "--baseline", base)
    assert code == 0
    assert "device_info sent: identical" in out
    assert "device_info received: differs" in out
    assert old in out and new in out and "bytes 3" in out
    assert same not in out
    assert "gone: only in baseline" in out
    assert "0121" in out and "0163" in out      # capture report types


def test_control_characters_are_stripped(tmp_path, capsys):
    nasty = "\x1b]0;pwn\x07\x1b[2J\r\n\x9b31m\u202eend"
    path = _zip(tmp_path / "a.zip", text=nasty, refused=nasty,
                system={"os": nasty},
                devices=[{"vid": "0x2e3c", "pid": "0xc365", "product": nasty}],
                board={"recognised": False, "slug": nasty, "name": nasty,
                       "vid": "0x2e3c", "pid": "0xc365", "firmware": nasty},
                probe=[_probe(nasty, error=nasty)])
    code, out, err = _run(capsys, path, "--baseline", path)
    assert code == 0
    for ch in "\x1b\x07\r\x9b\u202e":
        assert ch not in out + err


def test_wrong_types_inside_a_valid_report(tmp_path, capsys):
    path = _zip(tmp_path / "a.zip", system={"os": [1]},
                devices=[{"vid": 5, "pid": None, "product": {}}],
                board={"recognised": False, "slug": None, "name": None,
                       "vid": "zz", "pid": None, "firmware": None},
                probe=[{}, {"name": [1], "sent": 4, "received": [3, {"hex": 5}],
                            "refused": "x"}, _probe("odd", ["not hex"])])
    code, out, err = _run(capsys, path, "--baseline", path)
    assert code == 0, err


def test_huge_lists_are_capped(tmp_path, capsys):
    path = _zip(tmp_path / "a.zip", probe=[_probe("p", ["00"] * 600)] * 40)
    code, out, _ = _run(capsys, path, "--baseline", path)
    assert code == 0 and len(out.splitlines()) < 200


def _not_a_zip(p):
    p.write_bytes(b"nope")


def _evil_name(p):
    """A duplicated entry whose name carries an escape sequence."""
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")
        with zipfile.ZipFile(p, "w") as z:
            for _ in range(2):
                z.writestr("\x1b[2Jevil", b"x")


@pytest.mark.parametrize("make", [_not_a_zip, _evil_name, lambda p: None])
def test_bad_file_is_a_message_not_a_traceback(tmp_path, capsys, make):
    p = tmp_path / "bad.zip"
    make(p)
    code, _, err = _run(capsys, str(p))
    assert code != 0
    assert "diag_report:" in err and "Traceback" not in err and "\x1b" not in err


def test_bad_baseline_fails(tmp_path, capsys):
    good = _zip(tmp_path / "a.zip")
    code, _, err = _run(capsys, good, "--baseline", str(tmp_path / "no.zip"))
    assert code != 0 and "no.zip" in err


def test_runs_as_a_script_on_a_legacy_console(tmp_path):
    path = _zip(tmp_path / "a.zip", text="\u952e\u76d8 broke")
    env = dict(os.environ, PYTHONIOENCODING="cp1252")
    env.pop("PYTHONPATH", None)
    done = subprocess.run([sys.executable, "tools/diag_report.py", path], cwd=ROOT,
                          env=env, capture_output=True, timeout=60)
    assert done.returncode == 0, done.stderr
    assert b"Aula Win60 HE" in done.stdout
    assert sorted(os.listdir(tmp_path)) == ["a.zip"]      # nothing extracted
