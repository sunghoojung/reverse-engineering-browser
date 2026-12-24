"""Sessions an area starts and ends by itself, and reads of them after they ended.

Most areas share one session that the driver ends. An area that checks how a
session ends, or that needs its own launch options, runs its own through here.
"""

from __future__ import annotations

from collections.abc import Iterator
from contextlib import contextmanager
from dataclasses import dataclass
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import time

from live_acceptance.evidence import Api, ApiError, Session, start_session
from live_acceptance.fixture import Fixture
from live_acceptance.report import Report
from live_acceptance.run import Options

LAUNCHER_PID = re.compile(r"--launcher-pid (\d+)")
STREAM_END_REASONS = {1: "clean_stop", 2: "process_exit", 3: "session_expired", 4: "browser_shutdown", 5: "stalled",
                      6: "reconfigured"}


@dataclass
class Context:
    """What the driver gives an area that runs its own sessions."""

    reb_api: Path
    brave: Path
    # A directory of this area's own, for its sessions and files.
    root: Path
    report: Report
    options: Options

    @property
    def backend(self) -> Path:
        return self.reb_api.with_name("origin-trace-backend")

    def start(self, name: str, fixture: Fixture, path: str, flags: list[str], timeout: float = 300) -> Launched:
        root = self.root / name
        root.mkdir(parents=True, exist_ok=True)
        # An agent session opens no window of its own for a person to read here.
        session = start_session(self.reb_api, ["--url", fixture.origin + path, *flags, "--brave-binary",
                                               str(self.brave), "--sessions-root", str(root.absolute())],
                                {"REB_OPEN_COMMAND": "/usr/bin/true"}, timeout)
        return Launched(session, launcher_of(session))


def commands() -> Iterator[tuple[int, str]]:
    listed = subprocess.run(["ps", "-axww", "-o", "pid=,command="], capture_output=True, text=True, check=False)
    for line in listed.stdout.splitlines():
        pid, _, command = line.strip().partition(" ")
        if pid.isdigit() and int(pid) != os.getpid():
            yield int(pid), command


def launcher_of(session: Session) -> int | None:
    """The launcher's process, which the session's own backend names on its command line."""
    for _, command in commands():
        found = LAUNCHER_PID.search(command) if f"/{session.session_id}/research-ui.endpoint" in command else None
        if found:
            return int(found.group(1))
    return None


def alive(pid: int) -> bool:
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False


@dataclass
class Launched:
    session: Session
    launcher: int | None
    # A page process the area killed.
    killed: int | None = None
    # The page process that still ran the area's page when the session ended.
    page: int | None = None

    @property
    def api(self) -> Api:
        return self.session.api

    @property
    def directory(self) -> Path:
        return Path(self.session.document["session_dir"])

    def browser(self) -> int | None:
        """The capture browser's main process: the one with this session's profile and no --type."""
        profile = f"--user-data-dir={self.directory}/brave-profile"
        return next((pid for pid, command in commands() if profile in command and " --type=" not in command), None)

    def end(self) -> None:
        self.api.action({"action": "end", "confirm": True})

    def wait_ended(self, seconds: float) -> bool:
        """Whether the launcher exited by itself. It writes the end line and the verdicts before it does."""
        deadline = time.monotonic() + seconds
        while self.launcher is not None and alive(self.launcher):
            if time.monotonic() >= deadline:
                return False
            time.sleep(0.2)
        return self.launcher is not None

    def wait_limit(self, seconds: float) -> bool:
        """Whether the capture stopped at its time limit; then closes the session.

        Brave stays open past the limit and the launcher waits for it, so the
        broker's own statement says when the capture stopped.
        """
        ended = Ended(self.directory)
        deadline = time.monotonic() + seconds
        while ended.broker_stop().get("state") != "stopped":
            if time.monotonic() >= deadline:
                return False
            time.sleep(0.5)
        self.end()
        return self.wait_ended(60)

    def close(self) -> None:
        """Stop whatever a failed area left running, so no later session shares the machine with it."""
        if self.launcher is not None and alive(self.launcher):
            try:
                self.end()
            except (ApiError, OSError):
                pass
            if not self.wait_ended(60):
                for how in (signal.SIGTERM, signal.SIGKILL):
                    try:
                        os.killpg(self.launcher, how)
                    except (ProcessLookupError, PermissionError):
                        break
                    if self.wait_ended(20):
                        break
        self.session.close_app()


@dataclass(frozen=True)
class StreamEnd:
    process: int
    reason: str
    excluded: int
    first: int
    last: int
    queue_drops: int
    burned: int
    refused: int
    unpublished: int

    @property
    def issued(self) -> int:
        return self.last - self.first + 1


def decode_stream_end(event: dict) -> StreamEnd:
    """protocol/capture-completeness-v1.md, `capture_stream_end`."""
    payload = bytes.fromhex(event["payload"])
    words = [int.from_bytes(payload[at:at + 8], "little") for at in range(16, 64, 8)]
    reason = int.from_bytes(payload[4:6], "little")
    return StreamEnd(int.from_bytes(payload[8:12], "little"), STREAM_END_REASONS.get(reason, f"reason_{reason}"),
                     int.from_bytes(payload[12:16], "little"), *words)


class Ended:
    """The files of a session that ended: its events from disk, its verdicts from a reading backend."""

    def __init__(self, directory: Path) -> None:
        self.directory = directory

    def events(self) -> Iterator[dict]:
        with open(self.directory / "events.jsonl", encoding="utf-8", errors="replace") as lines:
            for line in lines:
                try:
                    yield json.loads(line)
                except ValueError:
                    continue

    def broker_stop(self) -> dict:
        try:
            return json.loads((self.directory / "events.jsonl.broker-stop-v1.json").read_text())
        except (OSError, ValueError):
            return {}

    def browser_log(self) -> str:
        try:
            return (self.directory / "brave.log").read_text(errors="replace")
        except OSError:
            return ""

    @contextmanager
    def reading(self, backend: Path) -> Iterator[Api]:
        """A backend that only reads this session, as the app opens a stored one."""
        folder = self.directory.parent / f"reading-{self.directory.name}"
        folder.mkdir(exist_ok=True)
        endpoint = folder / "read.endpoint"
        endpoint.unlink(missing_ok=True)
        command = [str(backend), "--host", "127.0.0.1", "--port", "0", "--endpoint-file", str(endpoint),
                   "--store", str(self.directory / "events.jsonl"),
                   "--trace-store", str(self.directory / "origin-trace.jsonl"),
                   "--signal-store", str(self.directory / "request-signals.jsonl"),
                   "--artifacts", str(self.directory / "artifacts"),
                   "--api-collection", str(folder / "api-collection.json"),
                   "--local-analyst", str(folder / "analyst.json"),
                   "--js-invocation-site-store", str(folder / "sites.json")]
        with open(folder / "backend.log", "wb") as log:
            process = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=log, stderr=log, cwd=folder)
        try:
            deadline = time.monotonic() + 30
            while not endpoint.is_file() or not endpoint.read_text().strip():
                if process.poll() is not None or time.monotonic() >= deadline:
                    raise OSError(f"the reading backend did not start: {folder / 'backend.log'}")
                time.sleep(0.1)
            api = Api(endpoint.read_text().strip(), "")
            api.instance = api.get("/api/session/context")["instance_id"]
            yield api
        finally:
            process.terminate()
            try:
                process.wait(10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
