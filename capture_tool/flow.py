"""What the GUI and `--cli` share: pick a board, build the report, save the zip.

No widgets here, and nothing here writes to a HID device.
"""
import json
import os
import shutil
import tempfile
import threading
import zipfile

from capture_tool import bundle, collect, probe
from capture_tool.redact import settings_summary


def _rank(row, registry):
    """Recognised boards, then registered VID:PIDs, then the rest; within each,
    a vendor interface first (Windows will not let a keyboard one be read)."""
    if row["profile"]:
        tier = 0
    else:
        tier = 1 if registry.by_ids(int(row["vid"], 16), int(row["pid"], 16)) else 2
    return tier, not any(u.startswith("0xff") for u in row["usage_pages"])


def device_rows(enumerate_fn, registry):
    """collect.list_devices rows, best candidate first, each with "profile"
    (None for an unknown board)."""
    rows = collect.list_devices(enumerate_fn)
    for row in rows:
        row["profile"] = probe.recognised_profile(registry, row)
    return sorted(rows, key=lambda r: _rank(r, registry))


def _settings(data_dir):
    try:
        with open(os.path.join(data_dir, "settings.json"), encoding="utf-8-sig") as f:
            return json.load(f)
    except (OSError, ValueError, RecursionError):
        return {}


def build_report(rows, row, category, text, *, data_dir, armed=False,
                 reports=(), probe_results=(), refused=None):
    """`row` is the picked device_rows() entry, or None when there is none."""
    profile = row["profile"] if row else None
    firmware = None
    for entry in probe_results:
        if entry.get("name") == "device_info" and isinstance(entry.get("result"), dict):
            firmware = entry["result"].get("firmware")
    board = {"recognised": profile is not None,
             "slug": profile.slug if profile else None,
             "name": profile.name if profile else (row and row["product"]) or None,
             "vid": row["vid"] if row else None,
             "pid": row["pid"] if row else None,
             "firmware": firmware if isinstance(firmware, str) else None}
    return bundle.build_report(
        system=collect.system_info(data_dir),
        devices=[{k: v for k, v in r.items() if k != "profile"} for r in rows],
        board=board,
        problem={"category": category, "text": text},
        capture={"armed": armed, "reports": list(reports)[:bundle.MAX_REPORTS],
                 "refused": refused},
        probe=list(probe_results))


def write(path, report, data_dir):
    bundle.write_zip(path, report, collect.aether_files(data_dir),
                     settings_summary(_settings(data_dir)))


def stage(report, data_dir, directory=None):
    """Write the zip to a scratch folder so it can be reviewed before saving."""
    directory = directory or tempfile.mkdtemp(prefix="aether-capture-")
    path = os.path.join(directory, "staged.zip")
    write(path, report, data_dir)
    return path


def staged_files(path):
    """[(name, text)] for every file in the zip."""
    with zipfile.ZipFile(path) as z:
        return [(n, z.read(n).decode("utf-8", "replace")) for n in z.namelist()]


def save(staged, report, data_dir):
    """Move the reviewed zip into the diagnostics folder; returns its path."""
    dest = bundle.default_zip_path(report["board"]["slug"], data_dir)
    os.makedirs(os.path.dirname(dest), exist_ok=True)
    shutil.move(staged, dest)
    return dest


def issue_link(report):
    board, system = report["board"], report["system"]
    return bundle.issue_url(
        board=board["name"] or "unknown board", firmware=board["firmware"],
        aether_version=system.get("installed_aether_version"),
        os_name=f"{system.get('os')} {system.get('os_version')}",
        what_happened=report["problem"]["text"])


class SessionRunner:
    """Runs a blocking `start()` off the UI thread. The UI polls `done`, so no
    tkinter call is ever made from the worker. The thread is not a daemon: a
    session that arrives after cancel() is still stopped before exit."""

    def __init__(self, start):
        self._start = start
        self._lock = threading.Lock()
        self._cancelled = False
        self.session = self.error = None
        self.done = False
        threading.Thread(target=self._run).start()

    def _run(self):
        try:
            session = self._start()
        except Exception as e:
            self.error = f"{type(e).__name__}: {e}"
        else:
            with self._lock:
                if self._cancelled:
                    session.stop()
                else:
                    self.session = session
        self.done = True

    def cancel(self):
        """Stop the session, now or as soon as it arrives. Safe to repeat."""
        with self._lock:
            self._cancelled = True
            session, self.session = self.session, None
        if session:
            session.stop()
