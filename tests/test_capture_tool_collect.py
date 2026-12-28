"""capture_tool.collect: device grouping, read-only capture, system info."""
import threading
import time
import types

import pytest

import single_instance
import version
from capture_tool import collect


class FakeHandle:
    """Raises on any write, so a passing test proves nothing was written."""

    def __init__(self, frames=None, endless=False):
        self.frames = list(frames or [])
        self.endless = endless
        self.n = 0
        self.closes = 0
        self.opened = None
        self.writes = 0

    def open_path(self, p):
        self.opened = p

    def set_nonblocking(self, v):
        pass

    def read(self, n, timeout_ms=0):
        if self.frames:
            return self.frames.pop(0)
        if self.endless:
            self.n += 1
            return [self.n % 251, self.n // 251 % 251]
        return []

    def write(self, b):
        self.writes += 1
        raise AssertionError("read-only capture wrote to the device")

    def send_feature_report(self, b):
        self.write(b)

    def close(self):
        self.closes += 1


def _wait(cond, timeout=3.0):
    end = time.time() + timeout
    while not cond() and time.time() < end:
        threading.Event().wait(0.005)


def test_list_devices_groups_by_interface():
    fake = [
        {"path": b"p1", "vendor_id": 0x2E3C, "product_id": 0xC365, "usage_page": 1,
         "interface_number": 1},
        {"path": b"p2", "vendor_id": 0x2E3C, "product_id": 0xC365, "usage_page": 0xC,
         "interface_number": 1},
        {"path": "p3", "vendor_id": 0x2E3C, "product_id": 0xC365, "usage_page": 0xFF1B,
         "interface_number": 2, "manufacturer_string": "Aula", "product_string": "Win60"},
    ]
    devs = collect.list_devices(lambda: fake)
    assert len(devs) == 2
    assert devs[0] == {"path": "p1", "vid": "0x2e3c", "pid": "0xc365", "manufacturer": "",
                       "product": "", "usage_page": "0x0001",
                       "usage_pages": ["0x0001", "0x000c"], "interface_number": 1}
    assert devs[1]["product"] == "Win60"


def test_capture_never_writes_dedupes_and_closes_once():
    h = FakeHandle([[1, 0], [1, 0], [2, 0], [2, 0], [1, 0]])
    cap = collect.ReadOnlyCapture(lambda: h, "some-path")
    cap.start()
    _wait(lambda: not h.frames)
    cap.stop()
    cap.stop()
    assert [r["hex"] for r in cap.drain()] == ["0100", "0200", "0100"]
    assert cap.drain() == []
    assert h.opened == b"some-path"
    assert h.writes == 0
    assert h.closes == 1


def test_capture_caps_at_512():
    h = FakeHandle(endless=True)
    cap = collect.ReadOnlyCapture(lambda: h, b"p")
    cap.start()
    _wait(lambda: h.n > 600)
    cap.stop()
    out = cap.drain()
    assert len(out) == 512
    assert all(isinstance(r["t"], int) for r in out)
    assert h.writes == 0


def test_capture_uses_callers_buffer_lock_stop_and_clock():
    buf, lock, stop = [], threading.Lock(), threading.Event()
    h = FakeHandle([[9]])
    cap = collect.ReadOnlyCapture(lambda: h, "p", 5, buf=buf, lock=lock, stop=stop,
                                  t0=time.time() - 10)
    cap.start()
    _wait(lambda: buf)
    cap.stop()
    assert stop.is_set() and buf[0]["hex"] == "09" and buf[0]["t"] >= 9000


def test_capture_closes_handle_when_open_fails():
    class Bad(FakeHandle):
        def open_path(self, p):
            raise OSError("open failed")
    h = Bad()
    cap = collect.ReadOnlyCapture(lambda: h, "p")
    with pytest.raises(OSError):
        cap.start()
    cap.stop()
    assert h.closes == 1


def _kernel(handle, log):
    def OpenMutexW(access, inherit, name):
        log.append(("open", name))
        return handle

    def CloseHandle(h):
        log.append(("close", h))
        return 1
    return types.SimpleNamespace(OpenMutexW=OpenMutexW, CloseHandle=CloseHandle)


def test_aether_running():
    log = []
    assert collect.aether_running(_kernel(77, log), platform="win32") is True
    assert log == [("open", single_instance.MUTEX_NAME), ("close", 77)]
    log.clear()
    assert collect.aether_running(_kernel(None, log), platform="win32") is False
    assert [e[0] for e in log] == ["open"]
    assert collect.aether_running(_kernel(1, []), platform="linux") is None


def test_system_info_reads_the_last_logged_version(tmp_path, monkeypatch):
    monkeypatch.setattr(collect, "aether_running", lambda: False)
    (tmp_path / "aether.log").write_text(
        "x INFO aether.boot Aether 0.6.3 starting (frozen=True)\n"
        "noise\n"
        "x INFO aether.boot Aether 0.6.4 starting (frozen=True)\n", encoding="utf-8")
    info = collect.system_info(str(tmp_path))
    assert info["installed_aether_version"] == "0.6.4"
    assert info["tool_version"] == version.__version__
    assert info["aether_running"] is False
    assert {"os", "os_release", "os_version", "machine", "python"} <= set(info)


def test_system_info_without_a_log(tmp_path, monkeypatch):
    monkeypatch.setattr(collect, "aether_running", lambda: None)
    assert collect.system_info(str(tmp_path))["installed_aether_version"] is None


def test_aether_files_lists_only_existing_logs(tmp_path):
    for n in ("aether.log", "aether.log.2", "aether-crash.log", "settings.json"):
        (tmp_path / n).write_text("x")
    got = collect.aether_files(str(tmp_path))
    assert [a for a, _ in got] == ["logs/aether.log", "logs/aether.log.2",
                                   "logs/aether-crash.log"]
    assert got[0][1] == str(tmp_path / "aether.log")
