"""The aether-diagnostic/1 bundle: build, validate, zip, and the issue URL."""
import datetime
import json
import os
import re
import urllib.parse
import zipfile

import version
from capture_tool.redact import redact, redact_obj

SCHEMA = "aether-diagnostic/1"
CATEGORIES = ("not-detected", "settings-not-applied", "lighting", "other")
MAX_REPORTS = 512
MAX_LOG_BYTES = 256 * 1024
MAX_ENTRY_BYTES = 4 * 1024 * 1024
MAX_ENTRIES = 16
MAX_TOTAL_BYTES = 8 * 1024 * 1024
MAX_URL = 8000

_REQUIRED = ("schema", "created", "system", "devices", "board", "problem", "capture", "probe")
# Redaction never renames schema fields: keys are redacted only in the free-form
# dicts under these, and the values under _VERBATIM keys are never rewritten.
_FREE_FORM = frozenset({"result"})
_VERBATIM = frozenset({"schema", "created", "category", "slug", "vid", "pid", "hex"})


def build_report(*, system, devices, board, problem, capture, probe):
    return {"schema": SCHEMA,
            "created": datetime.datetime.now().astimezone().isoformat(timespec="seconds"),
            "system": system, "devices": devices, "board": board,
            "problem": problem, "capture": capture, "probe": probe}


def validate_report(obj):
    """List of error strings; empty means valid."""
    if not isinstance(obj, dict):
        return ["report is not an object"]
    errors = [f"missing key: {k}" for k in _REQUIRED if k not in obj]
    if errors:
        return errors
    if obj["schema"] != SCHEMA:
        errors.append(f"schema is not {SCHEMA}")
    if not isinstance(obj["created"], str):
        errors.append("created is not a string")
    if not isinstance(obj["system"], dict):
        errors.append("system is not an object")
    if not (isinstance(obj["devices"], list)
            and all(isinstance(d, dict) for d in obj["devices"])):
        errors.append("devices is not a list of objects")

    board = obj["board"]
    if not isinstance(board, dict):
        errors.append("board is not an object")
    else:
        if not isinstance(board.get("recognised"), bool):
            errors.append("board.recognised is not a bool")
        for k in ("slug", "name", "vid", "pid", "firmware"):
            if k not in board or not (board[k] is None or isinstance(board[k], str)):
                errors.append(f"board.{k} must be a string or null")

    problem = obj["problem"]
    if not isinstance(problem, dict):
        errors.append("problem is not an object")
    else:
        if problem.get("category") not in CATEGORIES:
            errors.append("problem.category is not a known category")
        if not isinstance(problem.get("text"), str):
            errors.append("problem.text is not a string")

    capture = obj["capture"]
    if not isinstance(capture, dict):
        errors.append("capture is not an object")
    else:
        if not isinstance(capture.get("armed"), bool):
            errors.append("capture.armed is not a bool")
        reports = capture.get("reports")
        if not isinstance(reports, list):
            errors.append("capture.reports is not a list")
        elif len(reports) > MAX_REPORTS:
            errors.append(f"capture.reports has more than {MAX_REPORTS} entries")
        else:
            for i, r in enumerate(reports):
                t = r.get("t") if isinstance(r, dict) else None
                hx = r.get("hex") if isinstance(r, dict) else None
                if (not isinstance(t, int) or isinstance(t, bool)
                        or not isinstance(hx, str)
                        or not re.fullmatch(r"(?:[0-9a-fA-F]{2})*", hx)):
                    errors.append(f"capture.reports[{i}] is malformed")

    if not (isinstance(obj["probe"], list)
            and all(isinstance(p, dict) for p in obj["probe"])):
        errors.append("probe is not a list of objects")
    return errors


def _log_tail(path, names):
    with open(path, "rb") as f:
        size = f.seek(0, os.SEEK_END)
        f.seek(max(0, size - MAX_LOG_BYTES))
        data = f.read(MAX_LOG_BYTES)
    if size > MAX_LOG_BYTES:
        # The cut line could hold half a user name or path: drop it.
        data = data.partition(b"\n")[2]
    return redact(data.decode("utf-8", "replace"), names).encode("utf-8")


def write_zip(path, report, logs, settings_summary, names=None):
    errors = validate_report(report)
    if errors:
        raise ValueError("invalid report: " + "; ".join(errors))

    def as_json(obj):
        clean = redact_obj(obj, names, free_form=_FREE_FORM, verbatim=_VERBATIM)
        return json.dumps(clean, indent=2).encode("utf-8")

    entries = {"report.json": as_json(report)}
    for arcname, source in logs:
        try:
            entries["logs/" + os.path.basename(arcname)] = _log_tail(source, names)
        except OSError:
            continue
    entries["settings-summary.json"] = as_json(settings_summary)
    manifest = {"schema": SCHEMA, "tool_version": version.__version__,
                "files": [{"name": n, "size": len(d)} for n, d in entries.items()]}

    parent = os.path.dirname(path)
    if parent:
        os.makedirs(parent, exist_ok=True)
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("manifest.json", json.dumps(manifest, indent=2))
        for name, data in entries.items():
            z.writestr(name, data)


def read_zip(path):
    """(manifest, report, {name: bytes}) from a bundle; ValueError otherwise.
    Nothing is extracted to disk."""
    files = {}
    try:
        with zipfile.ZipFile(path) as z:
            infos = z.infolist()
            # Everything the directory declares is checked before any entry is read.
            if len(infos) > MAX_ENTRIES:
                raise ValueError("too many entries")
            for info in infos:
                if info.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED):
                    raise ValueError(f"unsupported compression: {info.filename}")
                if info.file_size > MAX_ENTRY_BYTES:
                    raise ValueError(f"entry too large: {info.filename}")
            if sum(i.file_size for i in infos) > MAX_TOTAL_BYTES:
                raise ValueError("entries are too large in total")
            for info in infos:
                if info.filename in files:
                    raise ValueError(f"duplicate entry: {info.filename}")
                # A capped read: z.read() would inflate whatever the data holds,
                # whatever size the entry declares.
                with z.open(info) as f:
                    data = f.read(info.file_size + 1)
                if len(data) != info.file_size:
                    raise ValueError(f"entry size is wrong: {info.filename}")
                files[info.filename] = data
    except ValueError:
        raise
    except Exception as e:
        raise ValueError(f"not a readable zip: {e}") from e

    def load(name, data):
        try:
            return json.loads(data.decode("utf-8"))
        except (ValueError, RecursionError) as e:
            raise ValueError(f"{name} is not valid JSON") from e

    if "manifest.json" not in files:
        raise ValueError("manifest.json is missing")
    manifest = load("manifest.json", files.pop("manifest.json"))
    if not isinstance(manifest, dict) or manifest.get("schema") != SCHEMA:
        raise ValueError(f"manifest is not {SCHEMA}")
    try:
        listed = {f["name"]: f["size"] for f in manifest["files"]}
    except (KeyError, TypeError) as e:
        raise ValueError("manifest file list is malformed") from e
    if listed != {n: len(d) for n, d in files.items()}:
        raise ValueError("zip contents do not match the manifest")
    if "report.json" not in files:
        raise ValueError("report.json is missing")
    report = load("report.json", files["report.json"])
    errors = validate_report(report)
    if errors:
        raise ValueError("invalid report: " + "; ".join(errors))
    return manifest, report, files


def default_zip_path(model, user_data_dir, now=None):
    slug = re.sub(r"[^a-z0-9-]", "", str(model or "").lower()).strip("-") or "unknown"
    stamp = (now or datetime.datetime.now()).strftime("%Y%m%d-%H%M%S")
    return os.path.join(user_data_dir, "diagnostics",
                        f"aether-diagnostic-{slug}-{stamp}.zip")


def is_issue_url(url):
    """Only this repo's new-issue form, over https. The URL arrives over the
    JS bridge: anything else (file:, custom schemes, other hosts) would let
    an injected script launch programs or phish through the OS browser."""
    if not isinstance(url, str) or len(url) > 8192:
        return False
    # urlsplit silently strips tabs/newlines, but webbrowser.open gets the
    # raw string: the real form URL is fully percent-encoded, so refuse
    # any control character or space.
    if any(ord(c) <= 32 or ord(c) == 127 for c in url):
        return False
    try:
        u = urllib.parse.urlsplit(url)
    except ValueError:
        return False
    return (u.scheme == "https" and u.netloc == "github.com"
            and u.path == f"/{version.GITHUB_REPO}/issues/new"
            and not u.fragment)


def issue_url(*, board, firmware, aether_version, os_name, what_happened):
    """Pre-filled board-problem form. `what_happened` is cut to fit MAX_URL."""
    def clean(v):
        return redact(str(v or ""))

    board, firmware, aether_version, os_name = (
        clean(v)[:80] for v in (board, firmware, aether_version, os_name))
    what = clean(what_happened)

    def url(n):
        query = urllib.parse.urlencode({
            "template": "board-problem.yml", "title": f"[Problem] {board}",
            "board": board, "firmware": firmware, "aether-version": aether_version,
            "os": os_name, "what-happened": what[:n]}, errors="replace")
        return f"https://github.com/{version.GITHUB_REPO}/issues/new?{query}"

    lo, hi = 0, min(len(what), MAX_URL)
    while lo < hi:
        mid = (lo + hi + 1) // 2
        if len(url(mid)) <= MAX_URL:
            lo = mid
        else:
            hi = mid - 1
    return url(lo)
