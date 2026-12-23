"""Session kinds, their start flags and areas, and one run per kind."""

from __future__ import annotations

import argparse
from contextlib import nullcontext
from dataclasses import dataclass
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import traceback
from types import ModuleType
from typing import Callable
import urllib.error
import urllib.request

from live_acceptance import (accounts, backlog, baseline, bodies, buffers, callers, console_tables, cookies, debugger, endless,
                             ends, exchanges, guest_tables, headers, limits, metadata, modules, nostacks, pausing, posts, recorded,
                             reserve, sockets, stacks, tabs, tracked, volume, wasm, wasm_every, withheld, workers)
from live_acceptance.evidence import Session, StartError, start_session
from live_acceptance.fixture import Fixture
from live_acceptance.pages import document
from live_acceptance.report import Report
from live_acceptance.run import Options, Run, brotli_encoder
from live_acceptance.stored import Context

# The step 7 start command of docs/development/paired-release.md. Agent sessions
# otherwise share one research profile, so each kind takes a fresh one: no
# cookie, cache or service worker carries from one fixture session to the next,
# no run waits on a Brave that holds the shared profile, and the volume check
# finds its browser by the session's own profile.
CONTENT_FLAGS = ["--localhost-only", "--fresh-profile", "--request-content", "--confirm-sensitive-capture",
                 "--canvas-images", "--request-stacks", "--promise-stacks", "--document-start", "--wasm-dispatch",
                 "--wasm-call-indirect"]
METADATA_DROPS = {"--request-content", "--confirm-sensitive-capture", "--canvas-images"}
SETTLE_SECONDS = 3
INDEX_SECONDS = 120
# A session always turns the probes on, so the inactive path is measured outside one.
INACTIVE_STEPS = ("launch the same Brave without a session (every probe disabled), serve the pages with "
                  "`check-live-acceptance.py --serve`, and profile the renderer and browser while "
                  "/tabs/index.html, /headers/index.html, /debugger/index.html and /limits/index.html load "
                  "(Instruments Time Profiler and Allocations): each probe entry costs one atomic load and "
                  "allocates nothing; record how it was measured")


@dataclass(frozen=True)
class Kind:
    flags: list[str]
    areas: list[ModuleType]
    duration: int
    # More environment, from the directory that will hold the session.
    prepare: Callable[[Path], dict[str, str]] | None = None
    # More start arguments, from the same directory: files the launch reads.
    arguments: Callable[[Path], list[str]] | None = None


def tables_arguments(root: Path) -> list[str]:
    return [*tracked.arguments(root), *guest_tables.arguments(root)]


KINDS = {
    "content": Kind(CONTENT_FLAGS, [baseline, stacks, headers, cookies, bodies, limits, debugger, tabs, wasm], 3600),
    # Every record keeps its number and its name: the losses the browser had through v0.6.0.
    "records": Kind(CONTENT_FLAGS, [posts, buffers, modules, endless, backlog], 1800),
    # What the server saw and the capture left out or told wrongly.
    "exchanges": Kind(CONTENT_FLAGS, [exchanges, callers, withheld], 900),
    "volume": Kind(CONTENT_FLAGS, [volume], 1800),
    # Every Wasm record is session-wide, so the paced `wasm` area keeps its own session.
    "wasm-every": Kind([*CONTENT_FLAGS, "--wasm-every-record"], [wasm_every], 1800),
    "reserve": Kind(CONTENT_FLAGS, [reserve], 900, reserve.environment),
    # The renderer and browser tables that dropped or refused past 64 or 256:
    # sites armed from a launch file, and the guest adapter its own launch file.
    "tables": Kind(CONTENT_FLAGS, [tracked, console_tables, guest_tables], 1800, arguments=tables_arguments),
    "metadata": Kind([flag for flag in CONTENT_FLAGS if flag not in METADATA_DROPS], [metadata], 900),
    # Request stacks are on unless a start turns them off, and Promise stacks ride on them.
    "no-stacks": Kind([*(flag for flag in CONTENT_FLAGS if flag not in ("--request-stacks", "--promise-stacks")),
                       "--request-stacks=false"], [nostacks], 900),
}
AREAS = {area.NAME: area for kind in KINDS.values() for area in kind.areas}
# Areas that start and end sessions of their own, each with a fixture of its own.
OWN_SESSIONS = {area.NAME: area for area in (ends, workers, accounts, recorded, pausing, sockets)}


def index_page(areas: list[ModuleType]) -> str:
    links = "\n".join(f'<li><a href="/{area.NAME}/index.html">{area.ISSUE} {area.NAME}</a></li>'
                      for area in areas if area.NAME not in ("metadata", "no-stacks"))
    return document("REB live acceptance", f"<h1>REB live acceptance fixture</h1>\n<ul>\n{links}\n</ul>")


def build_fixture(areas: list[ModuleType], options: Options) -> Fixture:
    fixture = Fixture()
    fixture.page("/", index_page(areas))
    for area in areas:
        area.install(fixture, options)
    return fixture


def check_indexed(run: Run) -> None:
    behind = run.api.wait_indexed(INDEX_SECONDS)
    if behind:
        run.report.failed("setup", "request index", behind)


def check_context(run: Run) -> None:
    context = run.api.context()
    options = context.get("capture_options") or {}
    want = {"request_content": run.kind != "metadata", "canvas_images": run.kind != "metadata",
            "request_stacks": run.kind != "no-stacks", "document_start": "permitted"}
    problems = [f"capture_options.{key} {options.get(key)!r}, expected {value!r}"
                for key, value in want.items() if options.get(key) != value]
    # Filter lists would block some of the fixtures, on the Macs that have them.
    lists = (options.get("shields_lists") or {}).get("state")
    if lists != "off":
        problems.append(f"capture_options.shields_lists.state {lists!r}, expected 'off'")
    # Content capture has no limits to report; a backend that names them is stale.
    if "content_limits" in options:
        problems.append(f"capture_options.content_limits {options['content_limits']}, expected none")
    log = run.session.log_text
    promise = "promise_stacks=1" in log
    if run.kind != "no-stacks" and not promise:
        problems.append("the launch log does not say promise_stacks=1")
    if run.kind == "no-stacks" and promise:
        problems.append("the launch log says promise_stacks=1 without request stacks")
    run.report.check("setup", "session context", problems,
                     f"get_session_context capture_options match the {run.kind} start"
                     + ("; promise stacks on" if promise else ""))


def ended(session: Session, timeout: float = 30) -> None:
    """Wait until the backend stops answering, so its files can be removed, then close its window."""
    session.end()
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            urllib.request.urlopen(session.api.endpoint + "/api/health", timeout=2).close()
        except (urllib.error.URLError, OSError):
            break
        time.sleep(0.5)
    session.close_app()


def guarded(report: Report, issue: str, step: str, work) -> None:
    """Run one step; an error fails that step and the run goes on to the next."""
    try:
        work()
    except Exception as error:  # A driver bug or an unexpected answer must not stop the other cases.
        frame = traceback.extract_tb(error.__traceback__)[-1]
        report.failed(issue, step, f"{type(error).__name__}: {error} at {Path(frame.filename).name}:{frame.lineno}")


def run_kind(name: str, args: argparse.Namespace, options: Options) -> Report:
    kind = KINDS[name]
    areas = [area for area in kind.areas if not args.only or area.NAME in args.only]
    report = Report(name)
    if not areas:
        return report
    fixture = build_fixture(areas, options).start()
    print(f"START {name} session against {fixture.origin}/ ({', '.join(a.NAME for a in areas)})", flush=True)
    keep = args.sessions_root / name if args.sessions_root else None
    holder = nullcontext(str(keep)) if keep else tempfile.TemporaryDirectory(
        prefix=f"reb-live-{name}-", ignore_cleanup_errors=True)
    with holder as root:
        Path(root).mkdir(parents=True, exist_ok=True)
        arguments = ["--url", fixture.origin + "/", *kind.flags, "--brave-binary", str(args.brave),
                     "--sessions-root", str(Path(root).absolute()), "--duration-seconds", str(kind.duration)]
        if kind.arguments:
            arguments += kind.arguments(Path(root).absolute())
        environment = kind.prepare(Path(root)) if kind.prepare else {}
        try:
            session = start_session(args.reb_api, arguments, environment)
        except (StartError, subprocess.TimeoutExpired, ValueError, KeyError) as error:
            report.failed("setup", "session start", str(error))
            fixture.stop()
            print(report.summary(), flush=True)
            return report
        run = Run(name, fixture, report, session, options)
        try:
            guarded(report, "setup", "session context", lambda: check_context(run))
            for area in areas:
                guarded(report, area.ISSUE, f"{area.NAME} drive", lambda area=area: area.drive(run))
            time.sleep(SETTLE_SECONDS)
            guarded(report, "setup", "request index", lambda: check_indexed(run))
            # A drive may read rows mid-page; verification reads them after every page ran.
            run.forget()
            for area in areas:
                guarded(report, area.ISSUE, f"{area.NAME} verify", lambda area=area: area.verify(run))
            if name == "content":
                report.manual("#425 #427 #434 #436", "inactive probe path cost", INACTIVE_STEPS)
        finally:
            ended(session)
            fixture.stop()
        for note in run.notes:
            print(f"NOTE {note}", flush=True)
        if keep:
            print(f"NOTE {name} evidence kept in {keep}", flush=True)
    print(report.summary(), flush=True)
    return report


def run_own(name: str, args: argparse.Namespace, options: Options) -> Report:
    """An area that runs its own sessions, after the shared ones."""
    report = Report(name)
    print(f"START {name}: sessions of its own", flush=True)
    keep = args.sessions_root / name if args.sessions_root else None
    holder = nullcontext(str(keep)) if keep else tempfile.TemporaryDirectory(
        prefix=f"reb-live-{name}-", ignore_cleanup_errors=True)
    with holder as root:
        context = Context(args.reb_api.absolute(), args.brave, Path(root), report, options)
        guarded(report, OWN_SESSIONS[name].ISSUE, name, lambda: OWN_SESSIONS[name].run(context))
        if keep:
            print(f"NOTE {name} evidence kept in {keep}", flush=True)
    print(report.summary(), flush=True)
    return report


def serve(options: Options, port: int) -> int:
    """Serve every fixture page for the MANUAL steps, until interrupted."""
    areas = list(AREAS.values())
    fixture = build_fixture(areas, options).start(port)
    print(f"SERVING {fixture.origin}/ (cross-site origin {fixture.cross_site_origin}); Ctrl-C stops", flush=True)
    for area in areas:
        print(f"  {area.ISSUE} {area.NAME}: {fixture.origin}/{area.NAME}/index.html", flush=True)
    try:
        while True:
            time.sleep(3600)
    except KeyboardInterrupt:
        fixture.stop()
    return 0


def parse(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="check-live-acceptance.py",
        description="Run the paired-release live acceptance (docs/development/paired-release.md step 7) "
                    "against owned loopback fixtures, through a Brave built from this tree.")
    parser.add_argument("--reb-api", type=Path, default=Path("apps/origin-trace-backend/target/debug/reb-api"))
    parser.add_argument("--brave", default=os.environ.get("REB_BRAVE_BINARY"),
                        help="the Brave Browser Development executable (default: REB_BRAVE_BINARY)")
    parser.add_argument("--session", choices=[*KINDS, *OWN_SESSIONS, "all"], default="all")
    parser.add_argument("--only", type=lambda text: set(text.split(",")), default=set(),
                        help=f"comma-separated areas: {', '.join(AREAS)}")
    parser.add_argument("--sessions-root", type=lambda text: Path(text).absolute(),
                        help="keep each session's evidence under this directory instead of a temporary one")
    parser.add_argument("--serve", action="store_true", help="only serve the fixture pages, for MANUAL steps")
    parser.add_argument("--port", type=int, default=0, help="the --serve port (default: any free port)")
    args = parser.parse_args(argv)
    unknown = args.only - set(AREAS)
    if unknown:
        parser.error(f"unknown areas: {', '.join(sorted(unknown))}")
    return args


def main(argv: list[str] | None = None) -> int:
    args = parse(argv)
    encoder, source = brotli_encoder()
    options = Options(encoder, source)
    if args.serve:
        return serve(options, args.port)
    if not args.brave:
        print("UNAVAILABLE: set REB_BRAVE_BINARY or pass --brave to a Brave built from this tree", file=sys.stderr)
        return 2
    args.brave = Path(args.brave).expanduser().absolute()
    if not (args.brave.is_file() and os.access(args.brave, os.X_OK)):
        print(f"UNAVAILABLE: no Brave executable at {args.brave}", file=sys.stderr)
        return 2
    options.brave = args.brave
    if not args.reb_api.is_file():
        print(f"UNAVAILABLE: no reb-api at {args.reb_api}; run make origin-trace-backend", file=sys.stderr)
        return 2
    names = [*KINDS, *([] if args.only else OWN_SESSIONS)] if args.session == "all" else [args.session]
    reports = [(run_own if name in OWN_SESSIONS else run_kind)(name, args, options) for name in names]
    failed = sum(report.count("FAIL") for report in reports)
    manual = sum(report.count("MANUAL") for report in reports)
    passed = sum(report.count("PASS") for report in reports)
    skipped = sum(report.count("SKIP") for report in reports)
    print(f"RESULT {args.session}: {passed} passed, {failed} failed, {manual} manual, {skipped} skipped", flush=True)
    return 1 if failed else 0
