"""capture_tool.probe: guarded probes and the capture session. Fake handles only."""
import json
import threading
import time

import pytest

import aula_device
import boards
import protocol
import protocol_mini60 as pm
from capture_tool import collect, probe
from drivers import MagnetDriver, Mini60Driver, NullDriver, Win60Driver

REGISTRY = boards.load_registry()
WIN60 = REGISTRY.by_slug("aula-win60-he")
# The dongle entry: same driver as the wired MINI 60, and the only one of the
# two that declares a productString, so the only one that may be written to.
MINI = REGISTRY.by_slug("aula-mini60he-pro-24g")
WIN68 = REGISTRY.by_slug("aula-win68-he")


def _dev(profile, path, product=None, iface=2, usage_page=None):
    return {"path": path.encode(), "vendor_id": profile.vid,
            "product_id": profile.pid, "interface_number": iface,
            "usage_page": profile.usage_page if usage_page is None else usage_page,
            "product_string": profile.product_strings[0] if product is None else product}


def _attach(monkeypatch, *devices):
    monkeypatch.setattr(aula_device.hid, "enumerate", lambda *a: list(devices))


class Handle:
    """Records writes; `echo` answers a MINI request with its 0x55 reply."""

    def __init__(self, frames=None, echo=False):
        self.frames = list(frames or [])
        self.echo = echo
        self.writes = []
        self.features = []
        self.closes = 0
        self.paths = []

    def open_path(self, p):
        self.paths.append(p)

    def set_nonblocking(self, v):
        pass

    def read(self, n, timeout_ms=0):
        return self.frames.pop(0) if self.frames else []

    def write(self, b):
        self.writes.append(list(b))
        if self.echo:
            self.frames.append([pm.REPLY_MAGIC] + list(b)[2:])
        return len(b)

    def send_feature_report(self, b):
        self.features.append(list(b))
        return len(b)

    def close(self):
        self.closes += 1


@pytest.fixture
def hid_fake(monkeypatch):
    """Route every HID open (AulaDevice and read-only capture) to one Handle."""
    handle = Handle()
    opened = []

    def factory():
        opened.append(handle)
        return handle

    monkeypatch.setattr(aula_device.hid, "device", factory)
    _attach(monkeypatch, _dev(WIN60, "win"), _dev(MINI, "mini"))
    monkeypatch.setattr(collect, "aether_running", lambda: False)
    handle.opened = opened
    return handle


def _wait(cond, timeout=3.0):
    end = time.time() + timeout
    while not cond() and time.time() < end:
        threading.Event().wait(0.005)


def _probes(monkeypatch, cls, **methods):
    for name, fn in methods.items():
        monkeypatch.setattr(cls, name, fn, raising=False)
    monkeypatch.setattr(cls, "DIAG_PROBES", tuple(methods))


def _travel(col, depth):
    f = [0] * 64
    f[0], f[1], f[5], f[6], f[8], f[9] = 1, 33, 5, 1, col, depth
    return f


def test_diag_probes_per_driver():
    assert Win60Driver.DIAG_PROBES == (
        "device_info", "read_init_info", "read_max_trigger_travel", "read_switch_list")
    assert Mini60Driver.DIAG_PROBES == ("get_lighting", "get_actuation")
    assert MagnetDriver.DIAG_PROBES == () and NullDriver.DIAG_PROBES == ()
    for cls in (Win60Driver, Mini60Driver):
        assert all(callable(getattr(cls, n)) for n in cls.DIAG_PROBES)


def test_run_probe_records_frames_and_json_safe_results(hid_fake):
    hid_fake.echo = True
    out = probe.run_probe(MINI, "mini")
    assert [p["name"] for p in out] == ["get_lighting", "get_actuation"]
    for p in out:
        assert "error" not in p and p["refused"] == []
        assert p["sent"] and p["received"]
        for f in p["sent"] + p["received"]:
            assert set(f) == {"t", "dir", "hex"}
            bytes.fromhex(f["hex"])
    assert {p["sent"][0]["dir"] for p in out} == {"out"}
    assert out[0]["received"][0]["dir"] == "in"
    assert all(isinstance(k, str) for k in out[1]["result"])
    json.dumps(out)
    assert hid_fake.closes == 1


def test_handle_is_restored_and_an_open_device_stays_open(hid_fake, monkeypatch):
    _probes(monkeypatch, Mini60Driver, noop=lambda self: None)
    device = probe.picked_device(MINI, "mini")
    device.open()
    probe.run_probe(MINI, "mini", device=device)
    assert device._dev is hid_fake and "open" not in vars(device)


def test_a_raising_probe_is_not_fatal(hid_fake, monkeypatch):
    def boom(self):
        raise IOError("no reply")
    _probes(monkeypatch, Mini60Driver, boom=boom, fine=lambda self: {1: b"\x02"})
    out = probe.run_probe(MINI, "mini")
    assert "no reply" in out[0]["error"] and "result" not in out[0]
    assert out[1]["result"] == {"1": "02"}


@pytest.mark.parametrize("profile,cls,report", [
    (WIN60, Win60Driver, protocol.build_reset_keyboard()),
    (MINI, Mini60Driver, pm.to_report([0xAA, 0x4F] + [0] * 62)),
    (MINI, Mini60Driver, pm.to_report([0xAA, 0x0F] + [0] * 62)),
])
def test_guarded_frame_never_reaches_the_handle(hid_fake, monkeypatch,
                                                profile, cls, report):
    def sneaky(self):
        try:
            self.dev.write(report)
        except Exception:
            pass
    _probes(monkeypatch, cls, sneaky=sneaky)
    out = probe.run_probe(profile, "win" if profile is WIN60 else "mini")
    assert hid_fake.writes == []
    assert out[0]["refused"][0]["hex"] == bytes(report).hex()
    assert out[0]["sent"] == []


def test_feature_reports_are_refused(hid_fake, monkeypatch):
    _probes(monkeypatch, Win60Driver,
            feat=lambda self: self.dev.send_feature([1, 2, 3]))
    out = probe.run_probe(WIN60, "win")
    assert hid_fake.features == [] and "error" in out[0]
    assert out[0]["refused"][0]["hex"] == "010203"


def test_no_unguarded_reopen_when_the_handle_dies(hid_fake, monkeypatch):
    def dies(self):
        self.dev.mark_dead("test")
        self._write(protocol.build_reset_keyboard())
    _probes(monkeypatch, Win60Driver, dies=dies,
            after=lambda self: self._write(protocol.build_heartbeat()))
    device = probe.picked_device(WIN60, "win")
    out = probe.run_probe(WIN60, "win", device=device)
    assert hid_fake.writes == [] and len(hid_fake.opened) == 1
    assert "error" in out[0] and "error" in out[1] and not device.is_open()


def test_run_probe_refuses_unknown_board_and_running_aether(hid_fake, monkeypatch):
    with pytest.raises(ValueError):
        probe.run_probe(None, "win")
    monkeypatch.setattr(collect, "aether_running", lambda: True)
    with pytest.raises(RuntimeError):
        probe.run_probe(WIN60, "win")
    assert hid_fake.opened == [] and hid_fake.writes == []


def _read_only(session, handle):
    _wait(lambda: not handle.frames)
    session.stop()
    session.stop()
    assert session.armed is False and session.probe == []
    assert [r["hex"] for r in session.drain()] == ["0102"]
    assert handle.writes == [] and handle.features == []
    assert handle.closes == 1


def test_unknown_board_is_never_written(hid_fake):
    hid_fake.frames = [[1, 2]]
    _read_only(probe.start_session(None, "win", opt_in=True), hid_fake)


def test_checkbox_off_never_writes(hid_fake):
    hid_fake.frames = [[1, 2]]
    _read_only(probe.start_session(WIN60, "win", opt_in=False), hid_fake)


def test_running_aether_falls_back_to_read_only(hid_fake, monkeypatch):
    monkeypatch.setattr(collect, "aether_running", lambda: True)
    hid_fake.frames = [[1, 2]]
    session = probe.start_session(WIN60, "win", opt_in=True)
    assert "Aether" in session.refused
    _read_only(session, hid_fake)


def test_armed_session_rearms_caps_per_key_and_disarms(hid_fake, monkeypatch):
    _probes(monkeypatch, Win60Driver, noop=lambda self: 1)
    session = probe.start_session(WIN60, "win", opt_in=True, indices=[0, 1],
                                  rearm_s=0.02)
    arm = protocol.build_open_trigger_test([0, 1])
    assert session.armed and session.refused is None
    assert session.probe[0]["result"] == 1
    hid_fake.frames = [_travel(1, d) for d in range(1, 21)] + [_travel(2, 9)]
    _wait(lambda: not hid_fake.frames and len(hid_fake.writes) >= 3)
    session.stop()
    session.stop()
    assert hid_fake.writes[:3] == [arm] * 3
    assert hid_fake.writes[-1] == protocol.build_close_trigger_test()
    assert hid_fake.writes.count(protocol.build_close_trigger_test()) == 1
    assert len(session.drain()) == 7          # 6 of one key, 1 of the other
    assert hid_fake.closes == len(hid_fake.opened) == 2   # probe, then capture


def test_armed_session_caps_total_and_defaults_to_keymap(hid_fake, monkeypatch):
    _probes(monkeypatch, Win60Driver, noop=lambda self: 1)
    session = probe.start_session(WIN60, "win", opt_in=True)
    hid_fake.frames = [_travel(i % 250, i // 250) for i in range(700)]
    _wait(lambda: len(hid_fake.frames) <= 188)
    session.stop()
    assert len(session.drain()) == 512
    assert len(hid_fake.writes[0]) == 64


def test_board_without_travel_stream_probes_then_captures_read_only(hid_fake):
    hid_fake.echo = True
    session = probe.start_session(MINI, "mini", opt_in=True)
    n = len(hid_fake.writes)
    session.stop()
    assert session.armed is False
    assert [p["name"] for p in session.probe] == ["get_lighting", "get_actuation"]
    assert n and len(hid_fake.writes) == n     # nothing written after the probes


def test_board_without_probes_is_never_written(hid_fake):
    hid_fake.frames = [[1, 2]]
    profile = REGISTRY.by_slug("aula-win68he-max")   # magnet driver
    _read_only(probe.start_session(profile, "win", opt_in=True), hid_fake)


# -- only a board whose product string matches is ever written to -------------

def _not_written(handle, profile, path):
    handle.echo = True
    with pytest.raises(probe.NotRecognised) as e:
        probe.run_probe(profile, path)
    assert handle.opened == [] and handle.writes == []
    handle.frames = [[1, 2]]
    session = probe.start_session(profile, path, opt_in=True)
    assert session.refused == str(e.value)
    _read_only(session, handle)


@pytest.mark.parametrize("product", ["SOMETHING NEW", "", None])
def test_unfamiliar_or_missing_product_string_is_never_written(hid_fake, monkeypatch,
                                                              product):
    dev = _dev(WIN60, "win")
    dev["product_string"] = product
    _attach(monkeypatch, dev)
    # by_ids still falls back to a profile for it; that must not be enough.
    fallback = REGISTRY.by_ids(WIN60.vid, WIN60.pid, product)
    assert fallback is not None
    _not_written(hid_fake, fallback, "win")


def test_board_without_a_declared_product_string_is_never_written(hid_fake, monkeypatch):
    wired = REGISTRY.by_slug("aula-mini60he-pro")
    _attach(monkeypatch, _dev(wired, "wired", product="MINI 60 HE PRO"))
    _not_written(hid_fake, wired, "wired")


def test_two_matching_boards_are_never_written(hid_fake, monkeypatch):
    _attach(monkeypatch, _dev(WIN60, "a"),
            _dev(WIN60, "b", product=WIN60.product_strings[1]))
    _not_written(hid_fake, WIN60, "b")


def test_picked_board_that_is_gone_is_never_written(hid_fake):
    with pytest.raises(probe.NotRecognised):
        probe.run_probe(WIN60, "unplugged")
    assert hid_fake.opened == []


def test_one_board_with_several_interfaces_is_not_ambiguous(hid_fake, monkeypatch):
    _attach(monkeypatch, _dev(WIN60, "kbd", iface=0, usage_page=0x0001), _dev(WIN60, "vendor"))
    _probes(monkeypatch, Win60Driver, noop=lambda self: 1)
    assert probe.run_probe(WIN60, "kbd")[0]["result"] == 1
    assert hid_fake.paths == [b"vendor"]


def test_the_picked_board_is_probed_not_the_first_match(hid_fake, monkeypatch):
    # Both share a VID:PID; the WIN60 enumerates first.
    _attach(monkeypatch, _dev(WIN60, "win60"),
            _dev(WIN68, "win68-kbd", iface=0, usage_page=0x0001),
            _dev(WIN68, "win68"))
    _probes(monkeypatch, Win60Driver,
            hello=lambda self: self._write(protocol.build_heartbeat()))
    session = probe.start_session(WIN68, "win68-kbd", opt_in=True, indices=[0])
    session.stop()
    assert session.armed and hid_fake.paths == [b"win68", b"win68"]


def test_recognised_profile_needs_the_product_string():
    def row(product):
        return {"vid": "0x2e3c", "pid": "0xc365", "product": product}

    assert probe.recognised_profile(REGISTRY, row("WIN 68 HE")) == WIN68
    assert probe.recognised_profile(REGISTRY, row("win 60 he")) == WIN60
    assert probe.recognised_profile(REGISTRY, row("NEW BOARD")) is None
    assert probe.recognised_profile(REGISTRY, row("")) is None
