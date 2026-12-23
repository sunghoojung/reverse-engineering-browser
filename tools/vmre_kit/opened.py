"""Opens a finished session again: a backend over its stored evidence, until interrupted.

A session's endpoint file goes with its browser. This puts one back at the same place, `research-ui.endpoint` in the
session's folder, so everything that takes a running session takes this one as well. Nothing is captured, and the
records are only read."""

from __future__ import annotations

from contextlib import contextmanager
import fcntl
import json
import os
from pathlib import Path
import shlex
import signal
import subprocess
import tempfile
import time

ENDPOINT = "research-ui.endpoint"
EVENTS = "events.jsonl"


class NotOpened(Exception):
    """The session cannot be opened. The message says what to do about it."""


def how(session: Path) -> str:
    """The sentence that every refusal of a finished session ends with."""
    return f"open it with `python3 tools/open-session.py {shlex.quote(str(session))}` and leave that running"


def endpoint(name: str) -> Path:
    """The endpoint file a caller named. Raises `NotOpened` when there is none, and says so when its session has ended."""
    path = Path(name).expanduser()      # start_live_session answers with ~ for the home folder
    if path.is_file():
        return path
    if (path.parent / EVENTS).is_file():
        raise NotOpened(f"the session in {path.parent} has ended, so it has no endpoint file: {how(path.parent)}")
    raise NotOpened(f"there is no endpoint file {path}. A running session has it in its folder; for a finished one, "
                    + how(Path("SESSION_FOLDER")))


def _locked(file: Path, mode: int) -> int | None:
    """The open file with a lock on it, or None when another process holds one that refuses this."""
    descriptor = os.open(file, os.O_RDONLY)
    try:
        fcntl.flock(descriptor, mode | fcntl.LOCK_NB)
        return descriptor
    except BlockingIOError:
        os.close(descriptor)
        return None


def is_open(path: Path) -> bool:
    """Whether a backend serves this endpoint file: it holds a lock on the file until it ends, however it ends."""
    try:
        descriptor = _locked(path, fcntl.LOCK_SH)
    except FileNotFoundError:
        return False
    if descriptor is not None:
        os.close(descriptor)
    return descriptor is None


def _command(session: Path, backend: Path, serve: Path, scratch: Path) -> list[str]:
    beside = session.parent / session.name
    command = [str(backend), "--port", "0", "--endpoint-file", str(serve),
               "--store", str(session / EVENTS), "--trace-store", str(session / "origin-trace.jsonl"),
               "--signal-store", str(session / "request-signals.jsonl"), "--artifacts", str(session / "artifacts"),
               "--api-collection", f"{beside}.api-collection.json", "--local-analyst", f"{beside}.analyst.json"]
    if (session / "recording").is_dir():
        configuration = session / "capture-configuration-v1.json"
        light = configuration.is_file() and json.loads(configuration.read_text()).get("light_recording") is True
        # The backend takes a recording only as part of a capture it was launched for. Nothing listens
        # at this socket, so the session reads as one whose capture has ended.
        command += ["--socket", str(scratch / "broker.sock"), "--session-request-content",
                    "--session-light-recording" if light else "--session-complete-recording",
                    "--recording-directory", str(session / "recording")]
    return command


@contextmanager
def running(session: Path, backend: Path, at: Path | None = None):
    """A backend over one stored session, and its endpoint file once it is served. Both go at the end."""
    if not (session / EVENTS).is_file():
        raise NotOpened(f"{session} is no session folder: it holds no {EVENTS}")
    if not backend.is_file():
        raise NotOpened(f"there is no backend at {backend}; run make origin-trace-backend")
    path = at or session / ENDPOINT
    # Held from here on: the endpoint file appears some seconds later, and of two openers the second to
    # end would leave the other without one.
    only = None if is_open(path) else _locked(session / EVENTS, fcntl.LOCK_EX)
    if only is None:
        raise NotOpened(f"the session in {session} is open already")
    try:
        with tempfile.TemporaryDirectory(prefix="reb-open-") as scratch:
            process = subprocess.Popen(_command(session, backend, path, Path(scratch)))
            try:
                while not is_open(path):
                    if process.poll() is not None:
                        raise NotOpened(f"the backend ended with status {process.returncode}; what it said is above")
                    time.sleep(0.05)
                yield process, path
            finally:
                process.terminate()     # and it takes its endpoint file away
                process.wait()
    finally:
        os.close(only)


def serve(session: Path, backend: Path, at: Path | None = None) -> int:
    """Serves one stored session until this is interrupted. `at` is where its endpoint file goes instead."""
    def stop(*_) -> None:
        raise KeyboardInterrupt
    before = {number: signal.signal(number, stop) for number in (signal.SIGTERM, signal.SIGINT)}
    try:
        with running(session, backend, at) as (process, path):
            print(f"endpoint file: {path}\n"
                  "give it to reb-api, scripts/reb-api-mcp.sh or tools/vmre.py with --endpoint-file. Ctrl+C closes the session",
                  flush=True)
            return process.wait()
    except KeyboardInterrupt:
        return 0
    finally:
        for number, handler in before.items():
            signal.signal(number, handler)
