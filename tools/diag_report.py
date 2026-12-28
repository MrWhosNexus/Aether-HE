"""Read a diagnostic zip from Aether Capture.

    python tools/diag_report.py <zip> [--baseline <zip from a working board>]

The zip comes from a stranger: it is only read in memory (never extracted),
every value is type-checked, and nothing is printed without clean().
"""
import argparse
import difflib
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

import boards  # noqa: E402
from capture_tool import bundle  # noqa: E402

MAX_PROBES = 16
MAX_FRAMES = 512      # what the tool itself records per direction
MAX_DEVICES = 64
MAX_DIFF_LINES = 40   # per probe direction


def clean(value, limit=200):
    """One printable line: no control, escape or bidi characters."""
    if value is None:
        return "-"
    text = str(value)[:limit]
    return "".join(c if c.isprintable() else " " for c in text)


def _out(line="", stream=None):
    stream = stream or sys.stdout
    encoding = getattr(stream, "encoding", None) or "utf-8"
    print(line.encode(encoding, "replace").decode(encoding), file=stream)


def _dicts(value, limit):
    if not isinstance(value, list):
        return []
    return [v for v in value[:limit] if isinstance(v, dict)]


def _frames(entry, key):
    return [clean(f.get("hex")) for f in _dicts(entry.get(key), MAX_FRAMES)]


def _probes(report):
    """{name: entry}; the first entry of a repeated name wins."""
    out = {}
    for entry in _dicts(report["probe"], MAX_PROBES):
        out.setdefault(clean(entry.get("name"), 60), entry)
    return out


def _status(entry):
    received = len(_frames(entry, "received"))
    counts = f"(sent {len(_frames(entry, 'sent'))}, received {received})"
    if entry.get("refused"):
        return f"refused by the write guard {counts}"
    if "error" in entry:
        return f"errored {counts}: {clean(entry['error'])}"
    if not received:
        return f"no reply received {counts}"
    return f"answered {counts}"


def _registry_lines(report, registry):
    board = report["board"]
    try:
        vid, pid = int(board["vid"], 16), int(board["pid"], 16)
    except (TypeError, ValueError):
        yield f"  IDs: {clean(board['vid'])}:{clean(board['pid'])} (unreadable)"
        return
    yield f"  IDs: {vid:04x}:{pid:04x}"
    matches = [p for p in registry.profiles if (p.vid, p.pid) == (vid, pid)]
    if not matches:
        yield "  Registry: this VID:PID is not in the registry"
    else:
        yield "  Registry entries for this VID:PID: " + ", ".join(
            p.slug + ("" if p.product_strings else " (no productString)")
            for p in matches)
    slug = board["slug"]
    if slug is not None and slug not in [p.slug for p in matches]:
        yield f"  WARNING: claimed slug {clean(slug)!r} does not match these IDs"
    seen = []
    for device in _dicts(report["devices"], MAX_DEVICES):
        product = device.get("product")
        if (str(device.get("vid")).lower(), str(device.get("pid")).lower()) != (
                f"0x{vid:04x}", f"0x{pid:04x}") or not isinstance(product, str):
            continue
        if product not in seen:
            seen.append(product)
            hits = [p.slug for p in matches if p.matches_product(product)]
            yield (f"  USB product string {clean(product)!r} matches "
                   f"{', '.join(hits) or 'no registry entry'}")


def summary(report, registry):
    board, system, problem = report["board"], report["system"], report["problem"]
    capture = report["capture"]
    yield f"Created: {clean(report['created'])}"
    yield (f"System: {clean(system.get('os'))} {clean(system.get('os_version'))}, "
           f"tool {clean(system.get('tool_version'))}, installed Aether "
           f"{clean(system.get('installed_aether_version'))}, Aether running "
           f"{clean(system.get('aether_running'))}")
    yield f"Problem [{problem['category']}]: {clean(problem['text'], 2000)}"
    yield ""
    yield (f"Board: {clean(board['name'])} "
           f"({'recognised' if board['recognised'] else 'not recognised'}, "
           f"slug {clean(board['slug'])})")
    yield from _registry_lines(report, registry)
    yield f"  Firmware: {clean(board['firmware'])}"
    yield ""
    yield (f"Capture: {len(capture['reports'])} reports, "
           f"{'travel stream armed' if capture['armed'] else 'read-only'}")
    if capture.get("refused"):
        yield f"  Skipped: {clean(capture['refused'])}"
    probes = _probes(report)
    yield f"Probes: {len(probes) or 'none'}"
    for name, entry in probes.items():
        yield f"  {name}: {_status(entry)}"
    if len(report["probe"]) > MAX_PROBES:
        yield f"  (only the first {MAX_PROBES} of {len(report['probe'])} entries read)"


def _byte_offsets(a, b):
    """Which byte positions differ between two hex strings."""
    n = (max(len(a), len(b)) + 1) // 2
    return [str(i) for i in range(n) if a[2 * i:2 * i + 2] != b[2 * i:2 * i + 2]]


def _frame_diff(base, theirs):
    matcher = difflib.SequenceMatcher(None, base, theirs, autojunk=False)
    for tag, i1, i2, j1, j2 in matcher.get_opcodes():
        if tag == "equal":
            continue
        for k in range(max(i2 - i1, j2 - j1)):
            a = base[i1 + k] if i1 + k < i2 else None
            b = theirs[j1 + k] if j1 + k < j2 else None
            if a is not None:
                yield f"    - baseline #{i1 + k}: {a}"
            if b is not None:
                yield f"    + report   #{j1 + k}: {b}"
            if a is not None and b is not None:
                offsets = _byte_offsets(a, b)
                yield (f"      differs at bytes {', '.join(offsets[:16])}"
                       + (" ..." if len(offsets) > 16 else ""))


def _capture_diff(base, theirs):
    a = [r["hex"].lower() for r in base["capture"]["reports"]]
    b = [r["hex"].lower() for r in theirs["capture"]["reports"]]
    yield f"Capture reports: baseline {len(a)}, report {len(b)}"
    if base["capture"]["armed"] != theirs["capture"]["armed"]:
        yield "  NOTE: only one of the two had the travel stream armed"
    # A report type is its first two bytes (report id, command).
    types_a, types_b = [h[:4] for h in a], [h[:4] for h in b]
    for kind in sorted(set(types_a) | set(types_b))[:MAX_DIFF_LINES]:
        yield (f"  type {kind or '(empty)'}: baseline {types_a.count(kind)}, "
               f"report {types_b.count(kind)}")
    for label, only in (("baseline", set(a) - set(b)), ("report", set(b) - set(a))):
        yield f"  {len(only)} distinct reports only in the {label}"
        for h in sorted(only)[:3]:
            yield f"    {clean(h)}"


def diff(base, theirs):
    yield ""
    yield "=== Difference from baseline ==="
    yield (f"Firmware: baseline {clean(base['board']['firmware'])}, "
           f"report {clean(theirs['board']['firmware'])}")
    a, b = _probes(base), _probes(theirs)
    for name in list(a) + [n for n in b if n not in a]:
        if name not in b:
            yield f"  {name}: only in baseline"
            continue
        if name not in a:
            yield f"  {name}: only in report"
            continue
        for direction in ("sent", "received"):
            old, new = _frames(a[name], direction), _frames(b[name], direction)
            if old == new:
                yield f"  {name} {direction}: identical ({len(old)} frames)"
                continue
            yield (f"  {name} {direction}: differs "
                   f"(baseline {len(old)}, report {len(new)} frames)")
            for i, line in enumerate(_frame_diff(old, new)):
                if i == MAX_DIFF_LINES:
                    yield "    (more differences not shown)"
                    break
                yield line
    yield from _capture_diff(base, theirs)


def main(argv=None):
    parser = argparse.ArgumentParser(prog="diag_report", description=__doc__)
    parser.add_argument("zip", help="the diagnostic to read")
    parser.add_argument("--baseline", help="diagnostic from a working board")
    args = parser.parse_args(argv)
    path = args.zip
    try:
        report = bundle.read_zip(path)[1]
        base = None
        if args.baseline:
            path = args.baseline
            base = bundle.read_zip(path)[1]
        path = args.zip
        lines = list(summary(report, boards.load_registry()))
        if base:
            lines += diff(base, report)
    except Exception as e:
        _out(f"diag_report: cannot read {clean(path, 500)}: "
             f"{clean(type(e).__name__)}: {clean(e, 500)}", sys.stderr)
        return 1
    for line in lines:
        _out(line)
    return 0


if __name__ == "__main__":
    sys.exit(main())
