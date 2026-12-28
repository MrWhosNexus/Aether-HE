"""Opt-in diagnostic probes and the capture session for a recognised board.

Every frame that leaves this module passes a guard first: the raw hid handle
is wrapped in a RecordingHandle for as long as anything may write. A board is
written to only when the picked device's USB product string matches its registry
entry and it can be told apart from every other attached board; anything else,
or a user who did not tick the opt-in, gets ReadOnlyCapture only.
"""
import contextlib
import ctypes
import re
import threading
import time

import hid

import aula_device
import device_state
import protocol
import protocol_mini60 as pm
from capture_tool import collect
from drivers import Mini60Driver, Win60Driver, get_driver

_MAX_FRAMES = 512      # per direction, per log
_MAX_PER_KEY = 6       # same as Api._CAP_MAX_PER_KEY
_AETHER = "Aether is running: close it (tray icon > Exit) first"


class GuardRefused(RuntimeError):
    """Not an IOError on purpose: AulaDevice.write drops the handle on those."""


class NotRecognised(ValueError):
    """The picked device must not be written to; the message says why."""


def recognised_profile(registry, device):
    """The profile for a collect.list_devices row, or None. Stricter than
    registry.by_ids(), whose fallback for an unfamiliar product string must
    never count as recognition here."""
    product = device.get("product") or ""
    profile = registry.by_ids(int(device["vid"], 16), int(device["pid"], 16),
                              product)
    return profile if profile and profile.matches_product(product) else None


def _path_str(path):
    return path.decode("utf-8", "replace") if isinstance(path, bytes) else str(path)


# \\?\HID#<hardware id>#<instance>#{class guid}
_WIN_HID = re.compile(r"^\\\\\?\\(hid)#([^#]+)#([^#]+)#\{[^}]*\}$", re.IGNORECASE)


def _usb_parent(instance_id, cfgmgr=None):
    """Instance id of the whole USB device (not one of its interfaces) above a
    HID instance id, from the Windows device tree; None when it can't be told."""
    try:
        cm = cfgmgr or ctypes.WinDLL("cfgmgr32")
        node, parent = ctypes.c_ulong(), ctypes.c_ulong()
        buf = ctypes.create_unicode_buffer(512)
        if cm.CM_Locate_DevNodeW(ctypes.byref(node), instance_id, 0):
            return None
        for _ in range(8):
            if cm.CM_Get_Parent(ctypes.byref(parent), node, 0):
                return None
            node = ctypes.c_ulong(parent.value)
            if cm.CM_Get_Device_IDW(node, buf, len(buf), 0):
                return None
            found = buf.value.upper()
            if found.startswith("USB\\") and "&MI_" not in found:
                return buf.value
    except (OSError, AttributeError):
        return None
    return None


def _same_interface(a, b):
    """Do two Windows HID paths name collections of one interface instance?"""
    def key(m):
        hardware = re.sub(r"&col[0-9a-f]+", "", m.group(2).lower())
        return hardware, m.group(3).lower().rpartition("&")[0]
    return key(a) == key(b)


def _same_keyboard(picked, target, matching):
    """True only if the two enumeration entries belong to one physical board."""
    a, b = _path_str(picked.get("path")), _path_str(target.get("path"))
    if a == b:
        return True
    win_a, win_b = _WIN_HID.match(a), _WIN_HID.match(b)
    if win_a or win_b:
        if not (win_a and win_b):
            return False
        if _same_interface(win_a, win_b):
            return True
        parents = [_usb_parent("\\".join(m.group(1, 2, 3)))
                   for m in (win_a, win_b)]
        return parents[0] is not None and parents[0] == parents[1]
    # Paths that say nothing about the device tree: refuse on any sign of a
    # second board (two paths for one interface number, or two serial numbers).
    paths = {}
    for d in matching:
        paths.setdefault(d.get("interface_number"), set()).add(d.get("path"))
    serials = {d.get("serial_number") for d in matching} - {None, ""}
    return len(serials) <= 1 and all(len(p) == 1 for p in paths.values())


def resolve_target(profile, path, enumerate_fn=None):
    """The vendor interface of the board that owns `path` (the picked row), as
    an enumeration dict. Raises NotRecognised when nothing may be written."""
    devices = list((enumerate_fn or hid.enumerate)())
    ids = (profile.vid, profile.pid)

    def matches(d):
        return ((d.get("vendor_id"), d.get("product_id")) == ids
                and profile.matches_product(d.get("product_string")))

    picked = [d for d in devices if _path_str(d.get("path")) == path]
    if not picked:
        raise NotRecognised("the picked keyboard is no longer connected")
    if not all(matches(d) for d in picked):
        raise NotRecognised(
            f"not recognised: USB product string "
            f"{picked[0].get('product_string')!r} does not match {profile.name}")
    usage_page = profile.usage_page or aula_device.VENDOR_USAGE_PAGE
    # One board has one vendor collection, so two paths means two boards.
    targets = {d.get("path"): d for d in devices
               if matches(d) and d.get("usage_page") == usage_page}
    if not targets:
        raise NotRecognised(f"the settings interface of {profile.name} was not found")
    if len(targets) > 1:
        raise NotRecognised(
            f"more than one {profile.name} is connected, so the picked one cannot "
            f"be told apart: unplug the others and try again")
    target = next(iter(targets.values()))
    if not _same_keyboard(picked[0], target, [d for d in devices if matches(d)]):
        raise NotRecognised(
            f"the settings interface found is not provably on the same keyboard as "
            f"the picked one: pick the row with usage page 0x{usage_page:04x}, or "
            f"unplug the other {profile.name}")
    return target


class _PickedDevice(aula_device.AulaDevice):
    """AulaDevice that opens the picked board only, never the first match."""

    def __init__(self, profile, path, enumerate_fn=None):
        super().__init__(profile)
        self.picked_path = path
        self._enumerate = enumerate_fn

    def open(self):
        if self.is_open():
            return self.info()
        info = resolve_target(self._profile, self.picked_path, self._enumerate)
        dev = hid.device()
        try:
            dev.open_path(info["path"])
            dev.set_nonblocking(False)
        except Exception:
            dev.close()
            raise
        with self._lock:
            self._dev, self._info, self._last_rx = dev, info, 0.0
        return info


def picked_device(profile, path, enumerate_fn=None):
    return _PickedDevice(profile, path, enumerate_fn)


def _win60_guard(report):
    return protocol.dangerous_command_reason(report[1:])


def _mini60_guard(report):
    body = report[1:]     # to_report() prefix; body = [0xAA, cmd, ...]
    if len(body) > 1 and (body[1] & 0xFF) in pm.DANGEROUS_CMDS:
        return f"dangerous command 0x{body[1] & 0xFF:02X}"
    return None


def _guard_for(driver):
    if isinstance(driver, Win60Driver):
        return _win60_guard
    if isinstance(driver, Mini60Driver):
        return _mini60_guard
    return lambda report: "no guard for this board"     # fail closed


class RecordingHandle:
    """The raw hid handle, with every write guarded and logged."""

    def __init__(self, raw, guard, log_reads=True):
        self._raw = raw
        self._guard = guard
        self._log_reads = log_reads
        self.reset()

    def reset(self):
        """Start a new log."""
        self.t0 = time.time()
        self.sent, self.received, self.refused = [], [], []

    def _log(self, log, direction, data):
        if len(log) < _MAX_FRAMES:
            log.append({"t": int((time.time() - self.t0) * 1000),
                        "dir": direction, "hex": bytes(data).hex()})

    def _refuse(self, data, reason):
        self._log(self.refused, "refused", data)
        raise GuardRefused(f"refusing to send: {reason}")

    def write(self, payload):
        data = list(payload)
        reason = self._guard(data)
        if reason:
            self._refuse(data, reason)
        self._log(self.sent, "out", data)
        return self._raw.write(data)

    def send_feature_report(self, payload):
        self._refuse(list(payload), "feature reports are never sent")

    def read(self, *args, **kwargs):
        r = self._raw.read(*args, **kwargs)
        if r and self._log_reads:
            self._log(self.received, "in", r)
        return r

    def __getattr__(self, name):
        return getattr(self._raw, name)


@contextlib.contextmanager
def _recording(device, guard, log_reads=True):
    """Swap the open device's raw handle for a RecordingHandle. Reopening is
    refused meanwhile: a fresh handle would bypass the guard."""
    def no_reopen():
        if device.is_open():
            return device.info()
        raise IOError("device lost while recording; not reopening")

    had = vars(device).get("open")
    with device._lock:
        rec = RecordingHandle(device._dev, guard, log_reads)
        device._dev = rec
    device.open = no_reopen
    try:
        yield rec
    finally:
        with device._lock:
            if device._dev is rec:
                device._dev = rec._raw
        if had is None:
            del device.open
        else:
            device.open = had


def _json_safe(value):
    if isinstance(value, dict):
        return {str(k): _json_safe(v) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        return [_json_safe(v) for v in value]
    if isinstance(value, (bytes, bytearray)):
        return bytes(value).hex()
    if value is None or isinstance(value, (bool, int, float, str)):
        return value
    return str(value)


def run_probe(profile, path, *, device=None, enumerate_fn=None):
    """Run the board driver's DIAG_PROBES on the board owning `path`.
    Returns [{"name", "sent", "received", "refused", and "result" or "error"}].
    `device`, if given, must come from picked_device() for the same path.
    Raises ValueError for an unknown board (NotRecognised when the picked
    device does not qualify), RuntimeError while Aether runs, IOError if the
    board cannot be opened."""
    if profile is None:
        raise ValueError("unknown board: never written to")
    if collect.aether_running():
        raise RuntimeError(_AETHER)
    if device is None:
        device = picked_device(profile, path, enumerate_fn)
    elif not (isinstance(device, _PickedDevice) and device.picked_path == path
              and device._profile == profile):
        raise NotRecognised("the device was not opened for the picked keyboard")
    driver = get_driver(profile, device)
    if not driver.DIAG_PROBES:
        return []
    resolve_target(profile, path, enumerate_fn)
    was_open = device.is_open()
    device.open()      # not driver.connect(), which writes extra frames
    out = []
    try:
        with _recording(device, _guard_for(driver)) as rec:
            for name in driver.DIAG_PROBES:
                rec.reset()
                entry = {"name": name}
                try:
                    entry["result"] = _json_safe(getattr(driver, name)())
                except Exception as e:
                    entry["error"] = f"{type(e).__name__}: {e}"
                entry.update(sent=rec.sent, received=rec.received,
                             refused=rec.refused)
                out.append(entry)
    finally:
        if not was_open:
            device.close()
    return out


class Session:
    """A running capture. `probe` is run_probe's result, `armed` whether the
    travel stream was enabled, `refused` why an opted-in action was skipped."""

    def __init__(self, max_reports):
        self.armed = False
        self.probe = []
        self.refused = None
        self._max = max_reports
        self._buf = []
        self._lock = threading.Lock()
        self._stop = threading.Event()
        self._t0 = time.time()
        self._ro = None
        self._thread = None
        self._device = self._driver = self._recording = None

    def drain(self):
        """Return and clear the reports ({"t", "hex"}) since the last call."""
        with self._lock:
            out = self._buf[:]
            self._buf.clear()
        return out

    def stop(self):
        """Disarm, restore the handle and close. Safe to call again."""
        self._stop.set()
        ro, self._ro = self._ro, None
        if ro:
            ro.stop()
        th, self._thread = self._thread, None
        if th:
            th.join(timeout=1.0)
        recording, self._recording = self._recording, None
        if recording:
            try:
                self._driver.close_trigger_test()
            except Exception:
                pass
            recording.__exit__(None, None, None)
            self._device.close()

    def _read_only(self, factory, path):
        self._ro = collect.ReadOnlyCapture(
            factory, path, self._max, buf=self._buf, lock=self._lock,
            stop=self._stop, t0=self._t0)
        self._ro.start()

    def _arm(self, indices):
        try:
            self._driver.open_trigger_test(indices)
        except Exception:
            pass       # the capture then just sees what the board sends anyway

    def _armed_loop(self, indices, rearm_s):
        # Mirrors the shared-handle loop in Api.open_capture.
        device = self._device
        last_arm = time.time()
        kept = 0
        per_key = {}
        while not self._stop.is_set() and kept < self._max:
            if time.time() - last_arm > rearm_s:
                last_arm = time.time()
                self._arm(indices)
            got = False
            try:
                with device._lock:
                    if not device._dev:
                        break
                    device._dev.set_nonblocking(True)
                    for _ in range(256):
                        r = device._dev.read(64)
                        if not r:
                            break
                        if len(r) >= 11 and r[1] == 33 and r[5] == 5:
                            kid = (r[7], r[8])
                        else:
                            kid = bytes(r).hex()
                        if per_key.get(kid, 0) >= _MAX_PER_KEY:
                            continue
                        per_key[kid] = per_key.get(kid, 0) + 1
                        with self._lock:
                            self._buf.append(
                                {"t": int((time.time() - self._t0) * 1000),
                                 "hex": bytes(r).hex()})
                        kept += 1
                        got = True
                        if kept >= self._max:
                            break
            except Exception:
                time.sleep(0.05)
                continue
            if not got:
                time.sleep(0.01)


def start_session(profile, path, *, opt_in=False, enumerate_fn=None,
                  indices=None, max_reports=512, rearm_s=0.8):
    """Start capturing from the picked device. Blocks while probing (seconds),
    so call it off the UI thread.

    `profile` is the recognised boards.BoardProfile, or None for an unknown
    board; `path` the picked device's HID path. Nothing is written unless
    profile is set, `opt_in` is true, the driver has DIAG_PROBES, Aether is not
    running and resolve_target() accepts the picked device."""
    session = Session(max_reports)
    if profile is not None and opt_in:
        if collect.aether_running():
            session.refused = _AETHER
        else:
            device = picked_device(profile, path, enumerate_fn)
            driver = get_driver(profile, device)
            if driver.DIAG_PROBES:
                try:
                    session.probe = run_probe(profile, path, device=device,
                                              enumerate_fn=enumerate_fn)
                    if driver.supports("travel_stream"):
                        if indices is None:
                            indices = device_state.KeyMap(profile.keymap).indices()
                        _start_armed(session, device, driver, list(indices),
                                     rearm_s)
                        return session
                except NotRecognised as e:
                    session.refused = str(e)
                except Exception as e:
                    session.refused = f"{type(e).__name__}: {e}"
    session._read_only(hid.device, path)
    return session


def _start_armed(session, device, driver, indices, rearm_s):
    device.open()
    recording = _recording(device, _guard_for(driver), log_reads=False)
    recording.__enter__()
    session._device, session._driver = device, driver
    session._recording = recording
    session.armed = True
    session._arm(indices)
    session._thread = threading.Thread(
        target=session._armed_loop, args=(indices, rearm_s), daemon=True)
    session._thread.start()
