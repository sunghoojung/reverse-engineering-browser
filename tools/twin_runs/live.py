"""Drive the fixture page through a real Brave, one session per run."""

from __future__ import annotations

import argparse
from dataclasses import dataclass, field
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

from live_acceptance.evidence import Session, StartError, start_session
from live_acceptance.fixture import Fixture
from twin_runs import fixture as page
from twin_runs.judge import DIFFER, SAME, UNPROVEN, judge
from twin_runs.observation import observe

CONFIGURATIONS = Path(__file__).with_name("configurations.json")
REPORT = "/twin/report"
LOOPS = ("plain", "js", "wasm", "calls", "worker")
REPORT_SECONDS = 180
# After the report the store must stop growing before the session ends, so a
# record still in the pipeline is not a difference between two runs.
QUIET_SECONDS = 2.0
DRAIN_SECONDS = 600
# What the launcher gives every Brave, for the run that has no session.
BARE_ARGUMENTS = [
    "--disable-background-networking", "--disable-component-update", "--disable-sync", "--no-default-browser-check",
    "--no-first-run", "--use-mock-keychain", "--proxy-server=http://127.0.0.1:9",
    "--proxy-bypass-list=localhost;127.0.0.1;[::1]",
    "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1, EXCLUDE [::1]"]


@dataclass
class Outcome:
    configuration: str
    path: str
    index: int
    report: dict | None = None
    requests: list[str] = field(default_factory=list)
    session_directory: str | None = None
    drain_seconds: float | None = None
    error: str | None = None


def report_of(fixture: Fixture, seen: int) -> dict | None:
    found = fixture.wait_receipts(lambda receipt: receipt.sequence > seen and receipt.request.path == REPORT
                                  and receipt.completed, 1, REPORT_SECONDS)
    return json.loads(found[-1].request.body) if found else None


def drained(directory: Path) -> float:
    """Seconds until the event store has not grown for QUIET_SECONDS."""
    store, start = directory / "events.jsonl", time.monotonic()
    size, changed = -1, start
    while time.monotonic() - start < DRAIN_SECONDS:
        now = store.stat().st_size if store.exists() else 0
        if now != size:
            size, changed = now, time.monotonic()
        elif time.monotonic() - changed >= QUIET_SECONDS:
            break
        time.sleep(0.2)
    return round(changed - start, 2)


def end(session: Session) -> None:
    session.end()
    deadline = time.monotonic() + 60
    while time.monotonic() < deadline:
        try:
            urllib.request.urlopen(session.api.endpoint + "/api/health", timeout=2).close()
        except (urllib.error.URLError, OSError):
            break
        time.sleep(0.3)


def bare(brave: Path, url: str, fixture: Fixture, seen: int) -> dict | None:
    with tempfile.TemporaryDirectory(prefix="reb-twin-bare-", ignore_cleanup_errors=True) as profile:
        browser = subprocess.Popen([str(brave), f"--user-data-dir={profile}", *BARE_ARGUMENTS, url],
                                   stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            return report_of(fixture, seen)
        finally:
            browser.terminate()
            try:
                browser.wait(20)
            except subprocess.TimeoutExpired:
                browser.kill()
                browser.wait()


def run(configuration: dict, path: str, index: int, fixture: Fixture, args: argparse.Namespace) -> Outcome:
    outcome = Outcome(configuration["name"], path, index)
    seen, url = len(fixture.receipts(include_control=True)), fixture.origin + path
    if configuration.get("session", True) is False:
        outcome.report = bare(args.brave, url, fixture, seen)
    else:
        sites = args.output / "dispatch-sites.json"
        arguments = [str(sites) if argument == "{dispatch_sites}" else argument
                     for argument in configuration["arguments"]]
        root = args.output / "sessions"
        # The viewer window is no part of the run, and a private endpoint and
        # stores keep another session on this Mac out of it.
        environment = {"REB_OPEN_COMMAND": "/usr/bin/true", "REB_LIVE_SESSION_ROOT": str(root),
                       "REB_ACTIVE_ENDPOINT_FILE": str(args.output / "endpoint")}
        try:
            session = start_session(args.reb_api, ["--url", url, "--localhost-only", "--fresh-profile", *arguments,
                                                   "--brave-binary", str(args.brave), "--sessions-root", str(root),
                                                   "--duration-seconds", "1800"], environment)
        except (StartError, subprocess.TimeoutExpired, ValueError, KeyError) as error:
            outcome.error = str(error)
            return outcome
        directory = Path(session.document["session_dir"])
        try:
            outcome.report = report_of(fixture, seen)
            outcome.drain_seconds = drained(directory)
        finally:
            end(session)
        outcome.session_directory = str(directory)
        shutil.rmtree(directory / "brave-profile", ignore_errors=True)
    outcome.requests = [f"{receipt.request.method} {receipt.request.target}" for receipt in fixture.receipts()
                        if receipt.sequence > seen and receipt.request.path.startswith("/twin/")]
    if outcome.report is None:
        outcome.error = "the page never reported"
    elif "error" in outcome.report:
        outcome.error = f"the page failed: {outcome.report['error']}"
    return outcome


def spread(values: list[float]) -> str:
    return f"{statistics.median(values):.2f} [{min(values):.2f}-{max(values):.2f}]"


def table(outcomes: list[Outcome], names: list[str], path: str) -> list[str]:
    """What the server received for one page, a line per configuration."""
    rows = {name: [o for o in outcomes if o.configuration == name and o.path == path and not o.error]
            for name in names}
    rows = {name: found for name, found in rows.items() if found}
    lines = [f"{path}: medians [lowest-highest] in ms by performance.now(), and the ratio of medians to "
             f"{next(iter(rows), 'nothing')}"]
    base: dict[str, float] = {}
    for name, found in rows.items():
        cells = []
        for loop in LOOPS:
            values = [o.report["timings"][loop]["performance_ms"] for o in found]
            median = statistics.median(values)
            base.setdefault(loop, median)
            cells.append(f"{loop} {spread(values)} x{median / max(base[loop], 0.001):.1f}")
        dates = [o.report["timings"]["js"]["date_ms"] for o in found]
        tokens = sorted({o.report["token"] for o in found})
        steps = sorted({json.dumps(o.report["steps"], sort_keys=True) for o in found})
        right = tokens == [page.expected_token()] and steps == [json.dumps(page.EXPECTED_STEPS, sort_keys=True)]
        taken = sorted({o.report["path"] for o in found})
        lines.append(f"  {name:9} n={len(found)}  " + "  ".join(cells)
                     + f"  js by Date.now() {spread(dates)}  token {'right' if right else 'WRONG ' + ' '.join(tokens)}"
                     + f"  path {','.join(taken)}  request orders {len({tuple(o.requests) for o in found})}")
    return lines


def judged(outcomes: list[Outcome], low_name: str, path: str, backend: Path) -> tuple[list[str], int]:
    """Every stored run judged against the low configuration, and how many verdicts the server contradicts.

    The server's copy of the page's report is the truth here: a run whose token
    and path equal the low run's behaved the same, whatever it cost the page.
    """
    runs = [o for o in outcomes if o.path == path and o.session_directory and not o.error]
    lows = [o for o in runs if o.configuration == low_name]
    if not lows:
        return [f"{path}: no {low_name} run to judge against"], 0
    low, *others = [observe(backend, Path(o.session_directory)) for o in lows]
    lines, wrong, tally = [], 0, {}
    for outcome in runs:
        if outcome.configuration == low_name:
            continue
        report = judge(low, observe(backend, Path(outcome.session_directory)), others, ["$.timings"], ["$.steps"])
        changed = any(outcome.report[key] != lows[0].report[key] for key in ("token", "path", "steps"))
        verdict = report["verdict"]
        if verdict != UNPROVEN and verdict != (DIFFER if changed else SAME):
            wrong += 1
            lines.append(f"  WRONG {outcome.configuration} run {outcome.index}: {verdict}, but the server saw "
                         f"{'another' if changed else 'the same'} token and path")
        found = sorted({" ".join(str(part) for part in item["signature"] if part)
                        for item in report["differences"] if item["class"] == "unexplained"})
        key = (outcome.configuration, "changed" if changed else "same", verdict, "; ".join(found))
        tally[key] = tally.get(key, 0) + 1
    lines = [f"  {name:9} server saw {truth:7}  judge says {verdict:8} n={count}{'  ' + why if why else ''}"
             for (name, truth, verdict, why), count in tally.items()] + lines
    return [f"{path}: stored runs against {low_name}, with {len(others)} controls", *lines], wrong


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="check-twin-runs.py", description="Run the owned twin-run fixture live.")
    parser.add_argument("--reb-api", type=Path, default=Path("apps/origin-trace-backend/target/debug/reb-api"))
    parser.add_argument("--backend", type=Path,
                        default=Path("apps/origin-trace-backend/target/debug/origin-trace-backend"))
    parser.add_argument("--brave", default=os.environ.get("REB_BRAVE_BINARY"),
                        help="the Brave Browser Development executable (default: REB_BRAVE_BINARY)")
    parser.add_argument("--configurations", type=Path, default=CONFIGURATIONS,
                        help="JSON list of {name, means, arguments} rows, lowest capture first")
    parser.add_argument("--only", type=lambda text: text.split(","), help="comma-separated configuration names")
    parser.add_argument("--runs", type=int, default=5, help="runs of each configuration and page (default 5)")
    parser.add_argument("--pages", type=lambda text: text.split(","), default=list(page.PATHS))
    parser.add_argument("--output", type=Path, required=True, help="a new directory for the sessions and results.json")
    args = parser.parse_args(argv)
    if not args.brave or not os.access(Path(args.brave).expanduser(), os.X_OK):
        print("UNAVAILABLE: set REB_BRAVE_BINARY or pass --brave to a Brave built from this tree", file=sys.stderr)
        return 2
    args.brave, args.output = Path(args.brave).expanduser().absolute(), args.output.absolute()
    configurations = json.loads(args.configurations.read_text())
    if args.only:
        configurations = [c for c in configurations if c["name"] in args.only]
    args.output.mkdir(parents=True)
    (args.output / "dispatch-sites.json").write_text(page.dispatch_sites())
    outcomes: list[Outcome] = []
    unavailable: dict[str, str] = {}
    fixture = page.build().start()
    try:
        # Interleaved, so a slow minute on this Mac touches every configuration.
        for index in range(args.runs):
            for path in args.pages:
                for configuration in configurations:
                    name = configuration["name"]
                    if name in unavailable:
                        continue
                    outcome = run(configuration, path, index, fixture, args)
                    if outcome.error and index == 0 and outcome.report is None and not outcome.session_directory:
                        unavailable[name] = outcome.error
                    outcomes.append(outcome)
                    print(f"RUN {name} {path} {index}: {outcome.error or outcome.report['token']}", flush=True)
                    (args.output / "results.json").write_text(json.dumps([vars(o) for o in outcomes], indent=1))
    finally:
        fixture.stop()
    names = [configuration["name"] for configuration in configurations]
    for path in args.pages:
        print("\n".join(table(outcomes, names, path)), flush=True)
    for name, reason in unavailable.items():
        print(f"UNAVAILABLE {name}: {reason}")
    low = next((c["name"] for c in configurations if c.get("low")), None)
    wrong = 0
    for path in args.pages if low else []:
        lines, count = judged(outcomes, low, path, args.backend)
        wrong += count
        print("\n".join(lines), flush=True)
    failed = [o for o in outcomes if o.error and o.configuration not in unavailable]
    print(f"RESULT {len(outcomes)} runs, {len(failed)} failed, {len(unavailable)} configurations unavailable, "
          f"{wrong} verdicts the server contradicts")
    return 1 if failed or wrong else 0
