"""aether_capture.py --cli and capture_tool.flow. Fake enumerate and handles only."""
import json
import threading
import time
import zipfile

import pytest

import aether_capture
import boards
from capture_tool import bundle, collect, flow, probe

REGISTRY = boards.load_registry()
WIN60 = REGISTRY.by_slug("aula-win60-he")


def _dev(path, vid=WIN60.vid, pid=WIN60.pid, product="WIN 60 HE", iface=2,
         usage_page=0xFF1B):
    return {"path": path.encode(), "vendor_id": vid, "product_id": pid,
            "interface_number": iface, "usage_page": usage_page,
            "product_string": product}


MOUSE = _dev("mouse", vid=1, pid=2, product="Mouse", usage_page=1)
KEYBOARD = _dev("kbd", iface=0, usage_page=1)
VENDOR = _dev("vendor")


class Handle:
    def __init__(self, frames=(), fail=False):
        self.frames, self.fail = list(frames), fail
        self.paths, self.writes, self.closes = [], [], 0

    def open_path(self, p):
        if self.fail:
            raise OSError("open failed")
        self.paths.append(p)

    def set_nonblocking(self, v):
        pass

    def read(self, n, timeout_ms=0):
        return self.frames.pop(0) if self.frames else []

    def write(self, b):
        self.writes.append(b)
        return len(b)

    send_feature_report = write

    def close(self):
        self.closes += 1


@pytest.fixture
def handle(monkeypatch):
    h = Handle([[1, 2]])
    monkeypatch.setattr(probe.hid, "device", lambda: h)
    monkeypatch.setattr(collect, "aether_running", lambda: False)
    return h


def _run(tmp_path, devices, seconds="0.1"):
    out = tmp_path / "out" / "diag.zip"
    code = aether_capture.main(["--cli", "--out", str(out), "--seconds", seconds],
                               enumerate_fn=lambda: list(devices),
                               data_dir=str(tmp_path))
    return code, out


def test_cli_captures_the_recognised_board_without_writing(handle, tmp_path, capsys):
    (tmp_path / "aether.log").write_text("Aether 0.6.5 starting\n")
    (tmp_path / "settings.json").write_text('{"profiles": [1], "secret": "x"}')
    code, out = _run(tmp_path, [MOUSE, KEYBOARD, VENDOR])
    assert code == 0 and str(out) in capsys.readouterr().out
    _, report, files = bundle.read_zip(str(out))
    assert handle.paths == [b"vendor"] and handle.writes == [] and handle.closes == 1
    assert report["board"]["slug"] == "aula-win60-he"
    assert report["board"]["recognised"] is True and report["probe"] == []
    assert report["capture"]["armed"] is False
    assert [r["hex"] for r in report["capture"]["reports"]] == ["0102"]
    assert "logs/aether.log" in files
    summary = json.loads(files["settings-summary.json"])
    assert summary["profile_count"] == 1 and "secret" not in summary
    assert all("profile" not in d for d in report["devices"])


def test_cli_without_a_recognised_board_takes_the_first(handle, tmp_path):
    code, out = _run(tmp_path, [MOUSE])
    assert code == 0 and handle.paths == [b"mouse"] and handle.writes == []
    assert bundle.read_zip(str(out))[1]["board"]["recognised"] is False


def test_cli_without_any_keyboard_still_writes_a_zip(handle, tmp_path):
    code, out = _run(tmp_path, [])
    assert code == 0 and handle.paths == []
    report = bundle.read_zip(str(out))[1]
    assert report["devices"] == [] and report["system"]["os"]
    assert report["board"]["vid"] is None


def test_cli_capture_failure_is_recorded_in_the_zip(handle, tmp_path, capsys):
    handle.fail = True
    code, out = _run(tmp_path, [VENDOR])
    assert code == 0 and "open failed" in capsys.readouterr().err
    assert "open failed" in bundle.read_zip(str(out))[1]["capture"]["refused"]


def test_cli_fails_clearly_when_the_zip_cannot_be_written(handle, tmp_path, capsys):
    (tmp_path / "out").write_text("a file where the folder should be")
    code, _ = _run(tmp_path, [])
    assert code != 0 and "could not" in capsys.readouterr().err.lower()


def test_cli_needs_an_output_path(capsys):
    with pytest.raises(SystemExit) as e:
        aether_capture.main(["--cli"])
    assert e.value.code != 0 and "--out" in capsys.readouterr().err


def test_staged_files_are_exactly_what_gets_saved(handle, tmp_path):
    rows = flow.device_rows(lambda: [VENDOR], REGISTRY)
    report = flow.build_report(rows, rows[0], "lighting", "stuck red",
                               data_dir=str(tmp_path))
    staged = flow.stage(report, str(tmp_path), str(tmp_path / "staging"))
    shown = flow.staged_files(staged)
    dest = flow.save(staged, report, str(tmp_path))
    assert "aether-diagnostic-aula-win60-he-" in dest
    with zipfile.ZipFile(dest) as z:
        assert [(n, z.read(n).decode()) for n in z.namelist()] == shown
    assert bundle.is_issue_url(flow.issue_link(report))


class _Session:
    stops = 0

    def stop(self):
        self.stops += 1


def _finish(runner):
    end = time.time() + 3
    while not runner.done and time.time() < end:
        time.sleep(0.005)
    assert runner.done


def test_runner_hands_over_the_session_and_cancel_stops_it():
    session = _Session()
    runner = flow.SessionRunner(lambda: session)
    _finish(runner)
    assert runner.session is session and session.stops == 0
    runner.cancel()
    runner.cancel()
    assert session.stops == 1 and runner.session is None


def test_runner_cancelled_while_starting_stops_the_late_session():
    session, release = _Session(), threading.Event()
    runner = flow.SessionRunner(lambda: release.wait(3) and session)
    runner.cancel()
    release.set()
    _finish(runner)
    assert session.stops == 1 and runner.session is None


def test_runner_reports_a_failed_start():
    def boom():
        raise OSError("open failed")
    runner = flow.SessionRunner(boom)
    _finish(runner)
    assert "open failed" in runner.error and runner.session is None
    runner.cancel()
