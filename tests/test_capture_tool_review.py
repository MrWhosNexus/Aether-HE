"""Code-review regressions for Aether Capture. Fakes only: no HID, no display."""
import shutil
import tracemalloc
import zipfile
from unittest.mock import MagicMock

import pytest

import aula_device
import boards
from capture_tool import bundle, collect, gui, probe
from tools import diag_report

REGISTRY = boards.load_registry()
WIN60 = REGISTRY.by_slug("aula-win60-he")


def _report(**over):
    kw = dict(
        system={"os": "Windows", "os_version": "10"},
        devices=[{"vid": "0x2e3c", "product": "WIN 60 HE"}],
        board={"recognised": True, "slug": "win60", "name": "Win60", "vid": "0x2e3c",
               "pid": "0xc365", "firmware": None},
        problem={"category": "lighting", "text": "x"},
        capture={"reports": [], "armed": False}, probe=[])
    kw.update(over)
    return bundle.build_report(**kw)


def _good(tmp_path):
    path = str(tmp_path / "good.zip")
    bundle.write_zip(path, _report(), [], {}, names=["nobody-here"])
    with zipfile.ZipFile(path) as z:
        return path, {n: z.read(n) for n in z.namelist()}


# -- 1: hostile zips ---------------------------------------------------------

def _rejected(path, capsys, match):
    with pytest.raises(ValueError, match=match):
        bundle.read_zip(path)
    assert diag_report.main([path]) == 1
    err = capsys.readouterr().err
    assert err.startswith("diag_report: cannot read") and "Traceback" not in err


def _no_entry_read(monkeypatch):
    def refuse(*a, **k):
        raise AssertionError("an entry was read")
    monkeypatch.setattr(zipfile.ZipExtFile, "read", refuse)


@pytest.mark.parametrize("method", [zipfile.ZIP_BZIP2, zipfile.ZIP_LZMA])
def test_other_compression_is_rejected_before_reading(tmp_path, capsys,
                                                      monkeypatch, method):
    _, entries = _good(tmp_path)
    bad = str(tmp_path / "bad.zip")
    with zipfile.ZipFile(bad, "w") as z:
        for n, data in entries.items():
            z.writestr(n, data)
        z.writestr("last", b"x", compress_type=method)
    _no_entry_read(monkeypatch)
    _rejected(bad, capsys, "compression")


def test_too_many_entries_are_rejected_before_reading(tmp_path, capsys, monkeypatch):
    bad = str(tmp_path / "bad.zip")
    with zipfile.ZipFile(bad, "w") as z:
        for i in range(17):
            z.writestr(f"f{i}", b"")
    _no_entry_read(monkeypatch)
    _rejected(bad, capsys, "too many entries")


def test_total_size_is_rejected_before_reading(tmp_path, capsys, monkeypatch):
    bad = str(tmp_path / "bad.zip")
    with zipfile.ZipFile(bad, "w", zipfile.ZIP_DEFLATED) as z:
        for i in range(3):
            z.writestr(f"f{i}", b"0" * (3 * 1024 * 1024))
    _no_entry_read(monkeypatch)
    _rejected(bad, capsys, "too large in total")


def test_an_entry_that_lies_about_its_size_is_not_inflated(tmp_path, capsys):
    bad = tmp_path / "bad.zip"
    real = 64 * 1024 * 1024
    with zipfile.ZipFile(bad, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("bomb", b"\0" * real)
    data = bytearray(bad.read_bytes())
    at = data.index(b"PK\x01\x02") + 24      # central directory: file_size
    assert data[at:at + 4] == real.to_bytes(4, "little")
    data[at:at + 4] = (10).to_bytes(4, "little")
    bad.write_bytes(bytes(data))
    tracemalloc.start()
    try:
        with pytest.raises(ValueError):
            bundle.read_zip(str(bad))
        peak = tracemalloc.get_traced_memory()[1]
    finally:
        tracemalloc.stop()
    assert peak < 8 * 1024 * 1024
    assert diag_report.main([str(bad)]) == 1


# -- 2: GUI waits for the board ----------------------------------------------

class _Widget:
    def __init__(self):
        self.disabled, self.text = False, ""

    def state(self, spec):
        self.disabled = spec == ["disabled"]

    def config(self, text):
        self.text = text


class _Root:
    destroyed = False

    def after(self, *a):
        pass

    def destroy(self):
        self.destroyed = True


class _Runner:
    def __init__(self, start=None):
        self.session = self.error = None
        self.done = self.cancelled = False

    def cancel(self):
        self.cancelled = True


class _Session:
    armed, refused, probe = True, None, []

    def drain(self):
        return []


class _Flag:
    def __init__(self, value=True):
        self.value = value

    def get(self):
        return self.value


def _app(monkeypatch):
    monkeypatch.setattr(gui.flow, "SessionRunner", _Runner)
    app = gui.App.__new__(gui.App)
    app.root, app.row = _Root(), {"profile": WIN60, "path": "p"}
    app.opt_in, app.enumerate_fn = _Flag(), lambda: []
    app.runner = app.last_runner = None
    app.start_button, app.status = _Widget(), _Widget()
    app.nav_buttons = [_Widget(), _Widget()]
    app.reports, app.probe_results = [], []
    return app


def test_next_and_back_wait_for_the_session(monkeypatch):
    app = _app(monkeypatch)
    app.start_capture()
    assert all(b.disabled for b in app.nav_buttons)
    assert app.status.text == "Asking the board, please wait"
    app._poll(app.runner)
    assert all(b.disabled for b in app.nav_buttons)
    assert "key" not in app.status.text.lower()
    left = []
    app.show_review, app.show_problem = (lambda: left.append(1),) * 2
    app.leave_capture()
    app.leave_capture_back()
    assert left == [] and not app.runner.cancelled
    app.runner.session = _Session()
    app._poll(app.runner)
    assert not any(b.disabled for b in app.nav_buttons)
    assert "Press every key once" in app.status.text


NOT_RECORDED = ("Key presses are NOT being recorded. To record them, press Back, "
                "then Next, tick the box and press Start capture. "
                "Capturing: 0 reports.")
READ_ONLY = ("This capture is read-only, so key presses may not be recorded. "
             "Capturing: 0 reports.")


@pytest.mark.parametrize("profile, ticked, refused, expected", [
    (WIN60, False, None, NOT_RECORDED),
    (None, False, None, READ_ONLY),
    (WIN60, True, None, READ_ONLY),
    (WIN60, False, "nope", READ_ONLY + "\nnope"),
    (WIN60, True, "nope", READ_ONLY + "\nnope"),
])
def test_unarmed_status_says_keys_are_not_recorded(monkeypatch, profile, ticked,
                                                   refused, expected):
    app = _app(monkeypatch)
    app.row["profile"], app.opt_in = profile, _Flag(ticked)
    app.start_capture()
    app.runner.session = session = _Session()
    session.armed, session.refused = False, refused
    app._poll(app.runner)
    assert app.status.text == expected


def test_toggling_the_box_while_capturing_does_not_change_the_status(monkeypatch):
    app = _app(monkeypatch)
    app.start_capture()                 # started with the box ticked
    app.runner.session = session = _Session()
    session.armed = False
    app.opt_in.value = False
    app._poll(app.runner)
    assert app.status.text == READ_ONLY


def test_back_then_next_gives_a_fresh_start_button_and_box(monkeypatch):
    app = _app(monkeypatch)
    ttk = MagicMock()
    ttk.Button.side_effect = lambda *a, **kw: MagicMock()
    monkeypatch.setattr(gui, "ttk", ttk)
    monkeypatch.setattr(gui.collect, "aether_running", lambda: False)
    app.frame, app.text, app.entry = None, "", MagicMock()
    app.show_problem = lambda: None
    app.show_capture()
    first = app.start_button
    app.start_capture()
    app.runner.session, app.runner.done = MagicMock(), True
    app.leave_capture_back()
    ttk.Checkbutton.reset_mock()
    app.leave_problem()
    assert app.start_button is not first
    app.start_button.state.assert_not_called()
    assert ttk.Checkbutton.call_args.kwargs["variable"] is app.opt_in
    ttk.Checkbutton.return_value.state.assert_not_called()
    app.start_capture()
    assert app.runner is not None


def test_the_read_only_questions_box_starts_ticked(monkeypatch, tmp_path):
    tk = MagicMock()
    tk.BooleanVar.side_effect = lambda _root, value: _Flag(value)
    monkeypatch.setattr(gui, "tk", tk)
    monkeypatch.setattr(gui.tempfile, "mkdtemp", lambda **kw: str(tmp_path))
    monkeypatch.setattr(gui.boards, "load_registry", lambda: None)
    monkeypatch.setattr(gui.App, "show_pick", lambda self: None)
    app = gui.App(MagicMock(), enumerate_fn=lambda: [], data_dir=str(tmp_path))
    assert app.opt_in.get() is True


def test_picking_again_ticks_the_box_again(monkeypatch):
    app = _app(monkeypatch)
    app.opt_in = MagicMock()
    app.listbox = MagicMock()
    app.listbox.curselection.return_value = ()
    app.rows = []
    app.show_problem = lambda: None
    app.leave_pick()
    app.opt_in.set.assert_called_once_with(True)


def test_a_failed_start_gives_next_and_back_again(monkeypatch):
    app = _app(monkeypatch)
    app.start_capture()
    app.runner.error = "OSError: open failed"
    app._poll(app.runner)
    assert not any(b.disabled for b in app.nav_buttons)
    assert "open failed" in app.status.text


def test_closing_while_asking_cancels_and_cleans_up(monkeypatch, tmp_path):
    app = _app(monkeypatch)
    app.scratch = str(tmp_path / "scratch")
    (tmp_path / "scratch").mkdir()
    app.start_capture()
    runner = app.runner
    app.close()
    assert runner.cancelled and app.root.destroyed
    assert not (tmp_path / "scratch").exists()


# -- 3: the vendor collection's path wins ------------------------------------

def _collection(path, usage_page):
    return {"path": path, "vendor_id": 1, "product_id": 2, "interface_number": 0,
            "usage_page": usage_page}


def test_the_vendor_collection_replaces_the_first_path():
    rows = collect.list_devices(lambda: [
        _collection(b"col01", 0x0001), _collection(b"col02", 0xFF1B),
        _collection(b"col03", 0xFF60), _collection(b"col04", 0x000C)])
    assert [(r["path"], r["usage_page"]) for r in rows] == [("col02", "0xff1b")]
    assert rows[0]["usage_pages"] == ["0x0001", "0xff1b", "0xff60", "0x000c"]


# -- 4: a user name never renames schema keys --------------------------------

@pytest.mark.parametrize("name", ["Ver", "Sent", "Pro"])
def test_user_name_inside_a_schema_key_renames_nothing(tmp_path, name):
    entry = {"name": "device_info", "sent": [], "received": [], "refused": [],
             "result": {f"{name}-key": [{f"{name}-inner": f"{name} value"}]}}
    path = str(tmp_path / "a.zip")
    bundle.write_zip(path, _report(probe=[entry]), [], {"profile_count": 1},
                     names=[name])
    _, report, files = bundle.read_zip(path)
    assert "os_version" in report["system"] and "product" in report["devices"][0]
    assert set(report["probe"][0]) == set(entry)
    assert report["probe"][0]["result"] == {
        "<user>-key": [{"<user>-inner": "<user> value"}]}
    assert b"profile_count" in files["settings-summary.json"]


# -- 5: only the picked physical keyboard is probed --------------------------

def _path(instance, mi=2, col=1):
    return (f"\\\\?\\HID#VID_2E3C&PID_C365&MI_0{mi}&Col0{col}#{instance}&000{col - 1}"
            "#{4d1e55b2-f16f-11cf-88cb-001111000030}")


def _entry(path, iface=2, usage_page=0xFF1B):
    return {"path": path.encode(), "vendor_id": WIN60.vid, "product_id": WIN60.pid,
            "interface_number": iface, "usage_page": usage_page,
            "product_string": WIN60.product_strings[0]}


def _resolve(devices, picked):
    return probe.resolve_target(WIN60, picked, lambda: devices)


UNIT_A_KBD, UNIT_A_VENDOR = _path("7&aaaa&0", mi=0), _path("7&aaab&0")
UNIT_B_VENDOR = _path("7&bbbb&0")


def _parents(monkeypatch, table):
    monkeypatch.setattr(probe, "_usb_parent",
                        lambda instance: table.get(instance.split("\\")[2]))


def test_another_units_vendor_interface_is_refused(monkeypatch):
    _parents(monkeypatch, {"7&aaaa&0&0000": "USB\\A", "7&bbbb&0&0000": "USB\\B"})
    with pytest.raises(probe.NotRecognised, match="same keyboard"):
        _resolve([_entry(UNIT_A_KBD, 0, 1), _entry(UNIT_B_VENDOR)], UNIT_A_KBD)


def test_an_unknown_parent_is_refused(monkeypatch):
    _parents(monkeypatch, {})
    with pytest.raises(probe.NotRecognised):
        _resolve([_entry(UNIT_A_KBD, 0, 1), _entry(UNIT_A_VENDOR)], UNIT_A_KBD)


def test_the_same_units_other_interface_is_accepted(monkeypatch):
    _parents(monkeypatch, {"7&aaaa&0&0000": "USB\\A", "7&aaab&0&0000": "USB\\A"})
    got = _resolve([_entry(UNIT_A_KBD, 0, 1), _entry(UNIT_A_VENDOR)], UNIT_A_KBD)
    assert got["path"] == UNIT_A_VENDOR.encode()


def test_another_collection_of_the_same_interface_needs_no_lookup(monkeypatch):
    _parents(monkeypatch, {})
    first, second = _path("7&aaab&0", col=1), _path("7&aaab&0", col=2)
    got = _resolve([_entry(first, 2, 1), _entry(second)], first)
    assert got["path"] == second.encode()


def test_opaque_paths_with_two_units_are_refused():
    devices = [_entry("a-kbd", 0, 1), _entry("b-kbd", 0, 1), _entry("b-vendor")]
    with pytest.raises(probe.NotRecognised):
        _resolve(devices, "a-kbd")


def test_opaque_paths_with_different_serials_are_refused():
    a, b = _entry("a-kbd", 0, 1), _entry("b-vendor")
    a["serial_number"], b["serial_number"] = "AAA", "BBB"
    with pytest.raises(probe.NotRecognised):
        _resolve([a, b], "a-kbd")


class _CfgMgr:
    """devnode n's parent is n - 1."""

    def __init__(self, ids):
        self.ids = ids

    def CM_Locate_DevNodeW(self, out, instance, flags):
        if instance not in self.ids:
            return 13
        out._obj.value = self.ids.index(instance)
        return 0

    def CM_Get_Parent(self, out, node, flags):
        if not node.value:
            return 13
        out._obj.value = node.value - 1
        return 0

    def CM_Get_Device_IDW(self, node, buf, length, flags):
        buf.value = self.ids[node.value]
        return 0


def test_usb_parent_is_the_whole_usb_device_not_one_interface():
    ids = ["HTREE\\ROOT\\0", "USB\\VID_2E3C&PID_C365\\5&1&0&2",
           "USB\\VID_2E3C&PID_C365&MI_02\\6&2&0&0002",
           "HID\\VID_2E3C&PID_C365&MI_02\\7&3&0&0000"]
    assert probe._usb_parent(ids[3], _CfgMgr(ids)) == ids[1]
    assert probe._usb_parent("HID\\gone\\1", _CfgMgr(ids)) is None
    assert probe._usb_parent(ids[0], _CfgMgr(ids)) is None


# -- 6: the scratch folder goes even without the close button ----------------

def test_run_removes_the_scratch_folder(monkeypatch, tmp_path):
    scratch = tmp_path / "scratch"
    scratch.mkdir()
    (scratch / "staged.zip").write_bytes(b"x")

    class Root:
        def mainloop(self):
            raise KeyboardInterrupt

    class FakeApp:
        runner = None

        def __init__(self, root):
            self.scratch = str(scratch)

    monkeypatch.setattr(gui.tk, "Tk", Root)
    monkeypatch.setattr(gui, "App", FakeApp)
    with pytest.raises(KeyboardInterrupt):
        gui.run()
    assert not scratch.exists()


# -- 7: no heartbeat while a read-only capture runs --------------------------

def test_read_only_capture_suppresses_the_heartbeat(monkeypatch):
    import app_web

    class Fresh:
        def open_path(self, p): pass
        def set_nonblocking(self, v): pass
        def read(self, n, timeout_ms=0): return []
        def close(self): pass

    class Dev:
        def rx_age(self): return 0.0

    monkeypatch.setattr(app_web.hid, "device", Fresh)
    api = app_web.Api.__new__(app_web.Api)
    api.dev = Dev()
    assert api.open_capture("p")["ok"]
    try:
        assert api._probe_link() is None
    finally:
        api.stop_capture()
    assert api._probe_link() is True
