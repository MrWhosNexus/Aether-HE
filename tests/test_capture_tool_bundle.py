"""capture_tool.bundle: schema, zip write/read, issue URL."""
import copy
import datetime
import json
import os
import urllib.parse
import zipfile

import pytest

import app_web
import version
from capture_tool import bundle as b


def _report(**over):
    kw = dict(
        system={"os": "Windows", "log": r"C:\Users\bobby\x"},
        devices=[{"vid": "0x2e3c"}],
        board={"recognised": True, "slug": "win60", "name": "Win60", "vid": "0x2e3c",
               "pid": "0xc365", "firmware": None},
        problem={"category": "lighting", "text": "broke for Bobby"},
        capture={"reports": [{"t": 1, "hex": "01ab"}], "armed": False},
        probe=[])
    kw.update(over)
    return b.build_report(**kw)


def test_built_report_validates():
    rep = _report()
    assert rep["schema"] == "aether-diagnostic/1"
    datetime.datetime.fromisoformat(rep["created"])
    assert b.validate_report(rep) == []


@pytest.mark.parametrize("mutate", [
    lambda r: r.update(schema="nope"),
    lambda r: r.pop("devices"),
    lambda r: r.update(system=[]),
    lambda r: r["board"].update(recognised="yes"),
    lambda r: r["board"].update(firmware=3),
    lambda r: r["board"].pop("slug"),
    lambda r: r["problem"].update(category="weird"),
    lambda r: r["problem"].update(category=[]),
    lambda r: r["problem"].update(text=None),
    lambda r: r["capture"].update(armed=1),
    lambda r: r["capture"].update(reports=[{"t": "1", "hex": "00"}]),
    lambda r: r["capture"].update(reports=[{"t": 1, "hex": "0"}]),
    lambda r: r["capture"].update(reports=[{"t": 1, "hex": "zz"}]),
    lambda r: r["capture"].update(reports=[{"t": 1, "hex": "00"}] * 513),
    lambda r: r.update(probe=["x"]),
])
def test_validate_rejects_broken(mutate):
    rep = copy.deepcopy(_report())
    mutate(rep)
    assert b.validate_report(rep)


def test_validate_rejects_non_dict():
    assert b.validate_report(None)


def _write(tmp_path, **kw):
    log = tmp_path / "aether.log"
    log.write_bytes(b"old line\n" + b"y" * (300 * 1024) + b"\nC:\\Users\\bobby\\a bobby\n")
    path = str(tmp_path / "deep" / "out.zip")
    b.write_zip(path, kw.get("report") or _report(),
                [("logs/aether.log", str(log)), ("logs/missing.log", str(tmp_path / "no"))],
                {"profile_count": 1}, names=kw.get("names", ["bobby"]))
    return path


def test_zip_matches_manifest_and_is_redacted(tmp_path):
    path = _write(tmp_path)
    with zipfile.ZipFile(path) as z:
        assert set(z.namelist()) == {"manifest.json", "report.json", "logs/aether.log",
                                     "settings-summary.json"}
        assert all(i.compress_type == zipfile.ZIP_DEFLATED for i in z.infolist())
        manifest = json.loads(z.read("manifest.json"))
        assert manifest["schema"] == b.SCHEMA
        assert manifest["tool_version"] == version.__version__
        assert {f["name"]: f["size"] for f in manifest["files"]} == {
            i.filename: i.file_size for i in z.infolist() if i.filename != "manifest.json"}
        for name in z.namelist():
            assert b"bobby" not in z.read(name).lower(), name
        logtext = z.read("logs/aether.log")
        assert len(logtext) <= 256 * 1024 and b"old line" not in logtext
        assert logtext.endswith(b"<user>\n") or logtext.endswith(b"<user>\r\n")
    man, report, files = b.read_zip(path)
    assert man == manifest and report["problem"]["text"] == "broke for <user>"
    assert set(files) == {"report.json", "logs/aether.log", "settings-summary.json"}


@pytest.mark.parametrize("name", ["name", "text", "01ab", "board"])
def test_user_name_never_breaks_the_schema(tmp_path, name):
    _, report, _ = b.read_zip(_write(tmp_path, names=[name]))
    assert report["capture"]["reports"] == [{"t": 1, "hex": "01ab"}]
    assert report["board"]["slug"] == "win60"


def test_write_zip_refuses_an_invalid_report(tmp_path):
    with pytest.raises(ValueError):
        b.write_zip(str(tmp_path / "x.zip"), {"schema": "nope"}, [], {})
    assert not (tmp_path / "x.zip").exists()


def _rewrite(src, dst, change):
    with zipfile.ZipFile(src) as z:
        entries = {n: z.read(n) for n in z.namelist()}
    change(entries)
    with zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as z:
        for n, data in entries.items():
            z.writestr(n, data)


def _bad_report(e):
    data = e["report.json"].replace(b"aether-diagnostic/1", b"aether-diagnostic/9")
    e["report.json"] = data


@pytest.mark.parametrize("change", [
    lambda e: e.update({"logs/aether.log": b"changed"}),
    lambda e: e.update({"extra.txt": b"x"}),
    lambda e: e.pop("settings-summary.json"),
    lambda e: e.pop("manifest.json"),
    lambda e: e.update({"manifest.json": b"not json"}),
    lambda e: e.update({"manifest.json": b"[]"}),
    lambda e: e.update({"big.bin": b"0" * (4 * 1024 * 1024 + 1)}),
    _bad_report,
])
def test_read_zip_rejects_tampering(tmp_path, change):
    dst = str(tmp_path / "bad.zip")
    _rewrite(_write(tmp_path), dst, change)
    with pytest.raises(ValueError):
        b.read_zip(dst)


def test_read_zip_rejects_a_non_zip(tmp_path):
    p = tmp_path / "x.zip"
    p.write_bytes(b"nope")
    with pytest.raises(ValueError):
        b.read_zip(str(p))


def test_default_zip_path():
    now = datetime.datetime(2026, 1, 2, 3, 4, 5)
    assert b.default_zip_path("Win60 HE/..", "base", now) == os.path.join(
        "base", "diagnostics", "aether-diagnostic-win60he-20260102-030405.zip")
    assert "-unknown-" in b.default_zip_path(None, "base", now)
    assert "-unknown-" in b.default_zip_path("../..", "base", now)


def _issue(**over):
    kw = dict(board="Win60", firmware=None, aether_version="0.6.5", os_name="Windows 11",
              what_happened=r"see C:\Users\Jane Doe\x")
    kw.update(over)
    return b.issue_url(**kw)


def test_issue_url_passes_the_allowlist():
    url = _issue()
    assert b.is_issue_url(url) and app_web.Api._is_submission_url(url)
    q = urllib.parse.parse_qs(urllib.parse.urlsplit(url).query)
    assert q["template"] == ["board-problem.yml"]
    assert q["title"] == ["[Problem] Win60"]
    assert q["aether-version"] == ["0.6.5"] and q["os"] == ["Windows 11"]
    assert q["what-happened"] == [r"see C:\Users\<user>\x"]


@pytest.mark.parametrize("text", ["a" * 20000, "\u00e9\n&#" * 5000])
def test_issue_url_truncates(text):
    url = _issue(what_happened=text, board="B" * 5000)
    assert 7000 < len(url) <= 8000 and b.is_issue_url(url)


@pytest.mark.parametrize("bad", [
    "file:///C:/x.exe", None, "https://github.com/someone/else/issues/new",
    "http://github.com/MrWhosNexus/Aether-HE/issues/new",
])
def test_is_issue_url_refuses_others(bad):
    assert not b.is_issue_url(bad)
