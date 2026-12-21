#!/usr/bin/env python3
"""Many agents on one stored session: a load test, and a scripted run of the swarm playbook.

  agent-swarm.py stress --clients 8 32 --seconds 180
  agent-swarm.py playbook --workers 1 4 8 --reading-seconds 1
  agent-swarm.py fixture DIRECTORY

Every run makes its own session of an owned virtual machine in a temporary
folder, starts a private backend on it and removes both. No browser, network or
model takes part. docs/development/agent-swarm-playbook.md has the steps.

Exit status: 0 when every check held, 1 when one did not, 2 when the run could not start.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys
import tempfile

from agent_swarm import owned_vm, playbook, stress
from agent_swarm.backend import Backend
from vmre_kit.mcp import TARGET, McpError


def session(root: Path, arguments, extra: list[bytes] = ()) -> list[owned_vm.Vm]:
    builds = [owned_vm.build(changed, filler=arguments.filler) for changed in (False, True)]
    owned_vm.write_session(root, builds, extra)
    return builds


def print_stress(report: dict) -> None:
    memory = report["resident_mib"]
    print(f"{report['clients']} clients, {report['seconds']} s: {report['calls']} calls, "
          f"{report['calls_per_second']} a second, {report['writes_stored']} functions written")
    print(f"  backend memory: {memory['before']} MiB before, {memory['peak']} at most, {memory['after']} after")
    for tool, row in report["latency_ms"].items():
        print(f"  {tool:32} {row['calls']:7} calls  p50 {row['p50']:7} ms  p99 {row['p99']:7} ms  max {row['max']:7} ms")
    for title, counts in (("refused as it should be", report["refused_as_expected"]), ("ERROR", report["errors"])):
        for text, count in counts.items():
            print(f"  {title}: {count} x {text}")
    for text in report["broken"]:
        print("  BROKEN:", text)


def print_playbook(report: dict) -> None:
    seconds = report["seconds"]
    print(f"{report['workers']} workers, {report['seconds_reading_each']} s of reading for each function: survey "
          f"{seconds['survey']} s, first build {seconds['build_a']} s, next build {seconds['build_b']} s, "
          f"{report['calls']} calls")
    for title in ("build_a", "build_b"):
        row = report[title]
        print(f"  {title}: {row['named']} of {row['handlers']} handlers named, {row['right']} rightly, {row['status']}")
    walk = report["walk"]
    print(f"  order of the captured program: {walk['in_order']} of {walk['steps']} recorded steps (no values are compared)"
          + (f", stopped: {walk['stopped']}" if walk["stopped"] else ""))
    print(f"  carried to the next build: {report['carried']['copied']}, left out {report['carried']['skipped']}")
    for kind, row in report["faults"].items():
        print(f"  planted, {kind}: {row['caught']} of {row['planted']} caught")
    for row in report["rejections"]:
        print(f"  rejected f{row['function']}: {row['why']}")
    for name in ("events", "faults_missed", "faults_not_planted", "right_claims_rejected", "partial", "problems"):
        if report[name]:
            print(f"  {name.replace('_', ' ')}: {report[name]}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--target", type=Path, default=TARGET, help="folder with origin-trace-backend and reb-api")
    parser.add_argument("--json", action="store_true", help="print each report as one line of JSON")
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--filler", type=int, default=160, help="functions in the module that are not the machine's")
    verbs = parser.add_subparsers(dest="verb", required=True)
    load = verbs.add_parser("stress", help="a realistic mix of reads and writes from many clients")
    load.add_argument("--clients", type=int, nargs="+", default=[8])
    load.add_argument("--seconds", type=float, default=60)
    load.add_argument("--module", type=Path, action="append", default=[], help="another Wasm module of yours to read")
    run = verbs.add_parser("playbook", help="a lead, workers and a reviewer on the owned machine")
    run.add_argument("--workers", type=int, nargs="+", default=[4])
    run.add_argument("--reading-seconds", type=float, default=0,
                     help="stands for the time a model would think about one function")
    verbs.add_parser("fixture", help="writes the session and leaves it").add_argument("directory", type=Path)
    arguments = parser.parse_args()
    if arguments.verb == "fixture":
        arguments.directory.mkdir(parents=True)
        session(arguments.directory, arguments)
        print(arguments.directory)
        return 0
    missing = [name for name in ("origin-trace-backend", "reb-api") if not (arguments.target / name).is_file()]
    if missing:
        print(f"{' and '.join(missing)} not in {arguments.target}; run make origin-trace-backend first", file=sys.stderr)
        return 2
    held = True
    for number in arguments.clients if arguments.verb == "stress" else arguments.workers:
        with tempfile.TemporaryDirectory(prefix="agent-swarm-") as folder:
            root = Path(folder)
            extra = [path.read_bytes() for path in getattr(arguments, "module", [])]
            builds = session(root, arguments, extra)
            with Backend(root, arguments.target.resolve()) as backend:
                if arguments.verb == "stress":
                    report = stress.run(backend, builds[0], number, seconds=arguments.seconds, seed=arguments.seed,
                                        extra=[str(10 + index) for index in range(len(extra))])
                    held &= not report["broken"] and not report["errors"]
                else:
                    report = playbook.run(backend, builds, number, think=arguments.reading_seconds, seed=arguments.seed)
                    held &= playbook.holds(report)
        if arguments.json:
            print(json.dumps(report, sort_keys=True))
        else:
            (print_stress if arguments.verb == "stress" else print_playbook)(report)
        sys.stdout.flush()
    return 0 if held else 1


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, RuntimeError, McpError) as error:
        print(f"agent-swarm: {error}", file=sys.stderr)
        raise SystemExit(2) from error
