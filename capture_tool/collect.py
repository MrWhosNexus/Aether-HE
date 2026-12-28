"""Read-only collection: device list, input-report capture, system facts, logs.

Nothing here writes to a HID device.
"""
import os
import platform as _platform
import re
import sys
import threading
import time

import boot
import single_instance
import version

_SYNCHRONIZE = 0x00100000
_LOG_NAMES = ("aether.log", "aether.log.1", "aether.log.2", "aether-crash.log")
_STARTING = re.compile(r"\bAether (\S+) starting\b")


def list_devices(enumerate_fn):
    """Devices for the board picker. Read-only enumeration, collapsed by
    (vid, pid, interface): a keyboard exposes one physical interface as several
    HID usage collections, so raw enumeration lists it many times with
    indistinguishable rows. Group them, keep the first openable path (or the
    first vendor 0xffxx collection's, when there is one), and list
    every usage_page on that interface so the user can tell them apart."""
    groups = {}
    order = []
    for d in enumerate_fn():
        iface = d.get("interface_number", -1)
        key = (d.get("vendor_id", 0), d.get("product_id", 0), iface)
        path = d.get("path")
        path = path.decode("utf-8", "replace") if isinstance(path, bytes) else str(path)
        up = f"0x{d.get('usage_page', 0):04x}"
        if key not in groups:
            order.append(key)
            groups[key] = {
                "path": path,
                "vid": f"0x{d.get('vendor_id', 0):04x}",
                "pid": f"0x{d.get('product_id', 0):04x}",
                "manufacturer": d.get("manufacturer_string") or "",
                "product": d.get("product_string") or "",
                "usage_page": up,
                "usage_pages": [up],
                "interface_number": iface,
            }
        else:
            row = groups[key]
            if up.startswith("0xff") and not row["usage_page"].startswith("0xff"):
                row["path"], row["usage_page"] = path, up
            if up not in row["usage_pages"]:
                row["usage_pages"].append(up)
    return [groups[k] for k in order]


class ReadOnlyCapture:
    """Buffer a device's input reports on a thread. Never writes to it."""

    def __init__(self, device_factory, path, max_reports=512, *, buf=None,
                 lock=None, stop=None, t0=None):
        self._factory = device_factory
        self._path = path
        self._max = max_reports
        self._buf = [] if buf is None else buf
        self._lock = lock or threading.Lock()
        self._stop = stop or threading.Event()
        self._t0 = t0
        self._dev = None
        self._thread = None

    def start(self):
        dev = self._factory()
        try:
            path = self._path
            dev.open_path(path.encode() if isinstance(path, str) else path)
            dev.set_nonblocking(True)
        except Exception:
            dev.close()
            raise
        self._dev = dev
        if self._t0 is None:
            self._t0 = time.time()
        self._thread = threading.Thread(target=self._loop, args=(dev,), daemon=True)
        self._thread.start()

    def _loop(self, dev):
        last_hex = None
        kept = 0
        while not self._stop.is_set() and kept < self._max:
            try:
                r = dev.read(64, timeout_ms=50)
            except Exception:
                break
            if r:
                hx = bytes(r).hex()
                if hx == last_hex:
                    continue  # drop consecutive duplicate telemetry frame
                last_hex = hx
                with self._lock:
                    self._buf.append({"t": int((time.time() - self._t0) * 1000), "hex": hx})
                kept += 1
            else:
                time.sleep(0.005)

    def running(self):
        """Is the read thread still going?"""
        th = self._thread
        return th is not None and th.is_alive()

    def drain(self):
        """Return and clear the reports buffered since the last call."""
        with self._lock:
            out = self._buf[:]
            self._buf.clear()
        return out

    def stop(self):
        """Stop the thread and close the device. Safe to call again."""
        self._stop.set()
        th, self._thread = self._thread, None
        if th:
            th.join(timeout=0.3)
        dev, self._dev = self._dev, None
        if dev:
            dev.close()


def aether_running(kernel32=None, platform=None):
    """Is Aether's single-instance mutex held? None when it can't be told
    (not Windows, or the call failed)."""
    if not (platform or sys.platform).startswith("win"):
        return None
    try:
        import ctypes
        from ctypes import wintypes
        k = kernel32 or ctypes.WinDLL("kernel32", use_last_error=True)
        k.OpenMutexW.restype = wintypes.HANDLE
        k.OpenMutexW.argtypes = (wintypes.DWORD, wintypes.BOOL, wintypes.LPCWSTR)
        k.CloseHandle.restype = wintypes.BOOL
        k.CloseHandle.argtypes = (wintypes.HANDLE,)
        handle = k.OpenMutexW(_SYNCHRONIZE, False, single_instance.MUTEX_NAME)
        if not handle:
            return False
        k.CloseHandle(handle)
        return True
    except Exception:
        return None


def _installed_version(user_data_dir):
    """Version from the last "Aether <ver> starting" line in aether.log."""
    found = None
    try:
        with open(os.path.join(user_data_dir, "aether.log"), "r",
                  encoding="utf-8", errors="replace") as f:
            for line in f:
                m = _STARTING.search(line)
                if m:
                    found = m.group(1)
    except OSError:
        return None
    return found


def system_info(user_data_dir=None):
    if user_data_dir is None:
        try:
            user_data_dir = boot.user_data_dir()
        except OSError:
            user_data_dir = None
    return {
        "os": _platform.system(),
        "os_release": _platform.release(),
        "os_version": _platform.version(),
        "machine": _platform.machine(),
        "python": _platform.python_version(),
        "tool_version": version.__version__,
        "aether_running": aether_running(),
        "installed_aether_version":
            _installed_version(user_data_dir) if user_data_dir else None,
    }


def aether_files(user_data_dir):
    """(arcname, path) for each Aether log that exists."""
    out = []
    for name in _LOG_NAMES:
        path = os.path.join(user_data_dir, name)
        if os.path.isfile(path):
            out.append((f"logs/{name}", path))
    return out
