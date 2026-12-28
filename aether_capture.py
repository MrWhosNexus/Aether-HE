"""Aether Capture entry point: the wizard, or `--cli --out <zip>` headless."""
import argparse
import sys
import time

import boards
import boot
from capture_tool import flow, probe


def _warn(message):
    print(f"aether-capture: {message}", file=sys.stderr)


def _headless(out, seconds, enumerate_fn, data_dir):
    """Never opts in, so nothing is ever written to a device."""
    registry = boards.load_registry()
    failure = None
    try:
        rows = flow.device_rows(enumerate_fn, registry)
    except Exception as e:
        rows, failure = [], f"device list failed: {type(e).__name__}: {e}"
    row = rows[0] if rows else None
    reports = []
    if row:
        try:
            session = probe.start_session(row["profile"], row["path"], opt_in=False)
            try:
                time.sleep(seconds)
            finally:
                session.stop()
            reports = session.drain()
        except Exception as e:
            failure = f"capture failed: {type(e).__name__}: {e}"
    if failure:
        _warn(failure)
    report = flow.build_report(rows, row, "other", "Headless capture (--cli)",
                               data_dir=data_dir, reports=reports, refused=failure)
    flow.write(out, report, data_dir)


def main(argv=None, *, enumerate_fn=None, data_dir=None):
    parser = argparse.ArgumentParser(prog="aether-capture", description=__doc__)
    parser.add_argument("--cli", action="store_true", help="no window")
    parser.add_argument("--out", help="zip to write (with --cli)")
    parser.add_argument("--seconds", type=float, default=3.0,
                        help="how long to capture (with --cli)")
    args = parser.parse_args(argv)
    if not args.cli:
        from capture_tool import gui
        gui.run()
        return 0
    if not args.out:
        parser.error("--cli needs --out <zip>")
    try:
        if enumerate_fn is None:
            import hid
            enumerate_fn = hid.enumerate
        _headless(args.out, args.seconds, enumerate_fn,
                  data_dir or boot.user_data_dir())
    except Exception as e:
        _warn(f"could not write the diagnostic: {type(e).__name__}: {e}")
        return 1
    print(args.out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
