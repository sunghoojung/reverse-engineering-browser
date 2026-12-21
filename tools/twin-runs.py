#!/usr/bin/env python3
"""Say whether two stored sessions of one page behaved the same, seen from outside.

LOW and HIGH are session directories (the `session_dir` a start returns): the
same page, with capture low and with capture turned up. Compares the requests
the page sent, the scripts it compiled and the artifacts it loaded. Give
--control sessions, more runs under the same capture as LOW or HIGH, so what
varies by itself is not blamed on capture. Reads each session through
origin-trace-backend, starts no browser and prints no captured value.

Exits 0 for `same`, 1 for `differ`, 3 for `unproven` and 2 when it cannot read
a session. See tools/twin_runs/README.md.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys

from twin_runs.judge import DIFFER, SAME, judge, text
from twin_runs.observation import ReadError, observe

BACKEND = Path(__file__).resolve().parents[1] / "apps/origin-trace-backend/target/debug/origin-trace-backend"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("low", type=Path)
    parser.add_argument("high", type=Path)
    parser.add_argument("--control", type=Path, action="append", default=[],
                        help="another run under the same capture as LOW or HIGH; repeat it, three or more is best")
    parser.add_argument("--clock", action="append", default=[], metavar="FIELD",
                        help="a JSON field of a request body that holds times, such as $.timings; repeatable")
    parser.add_argument("--count", action="append", default=[], metavar="FIELD",
                        help="a numeric JSON field that must not change, such as $.steps; repeatable")
    parser.add_argument("--backend", type=Path, default=BACKEND)
    parser.add_argument("--json", action="store_true", help="print the whole report as JSON")
    args = parser.parse_args()
    if not args.backend.is_file():
        print(f"UNAVAILABLE: no backend at {args.backend}; run make origin-trace-backend", file=sys.stderr)
        return 2
    paths = [path.resolve() for path in (args.low, args.high, *args.control)]
    if len(set(paths)) != len(paths):
        print("ERROR: each run must be a different session", file=sys.stderr)
        return 2
    try:
        low, high, *controls = [observe(args.backend, path) for path in paths]
        report = judge(low, high, controls, args.clock, args.count)
    except (ReadError, ValueError, OSError) as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 2
    print(json.dumps(report, indent=2) if args.json else "\n".join(text(report)))
    return {SAME: 0, DIFFER: 1}.get(report["verdict"], 3)


if __name__ == "__main__":
    raise SystemExit(main())
