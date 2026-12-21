"""One private backend over a session folder, and what it holds while it runs."""

from __future__ import annotations

import fcntl
from pathlib import Path
import subprocess
import time

from vmre_kit.mcp import TARGET, Client


class Backend:
    """`origin-trace-backend` on a free loopback port, with every store under `root`."""

    def __init__(self, root: Path, target: Path = TARGET):
        self.root, self.reb_api = root, target / "reb-api"
        endpoint = root / "endpoint"
        self.log = (root / "backend.log").open("wb")
        self.process = subprocess.Popen(
            [str(target / "origin-trace-backend"), "--port", "0", "--endpoint-file", str(endpoint),
             "--store", str(root / "events.jsonl"), "--trace-store", str(root / "trace.jsonl"),
             "--signal-store", str(root / "signals.jsonl"), "--artifacts", str(root / "artifacts"),
             "--api-collection", str(root / "collection.json"), "--local-analyst", str(root / "analyst.json")],
            stdout=self.log, stderr=self.log)
        deadline = time.monotonic() + 30
        while not (endpoint.is_file() and endpoint.read_text().strip()):
            if self.process.poll() is not None or time.monotonic() > deadline:
                self.close()
                raise RuntimeError(f"the backend did not start: {(root / 'backend.log').read_text()[-500:]}")
            time.sleep(0.02)
        self.url = endpoint.read_text().strip()

    def __enter__(self) -> Backend:
        return self

    def __exit__(self, *_) -> None:
        self.close()

    def close(self) -> None:
        if self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(10)
            except subprocess.TimeoutExpired:
                self.process.kill()
        self.process.wait()
        self.log.close()

    def client(self, *flags: str, timeout: float = 60) -> Client:
        return Client(self.reb_api, ["--base-url", self.url], list(flags), timeout)

    def resident_kib(self) -> int:
        done = subprocess.run(["ps", "-o", "rss=", "-p", str(self.process.pid)], capture_output=True, text=True,
                              check=False)
        return int(done.stdout.strip() or 0)

    def wait_for_index(self, client: Client, stream: str = "1", timeout: float = 60) -> None:
        """A request never waits for the recording's index, so a reader asks until it is whole."""
        deadline = time.monotonic() + timeout
        while not client.call("get_recording_dispatchers", stream=stream)["complete"]:
            if time.monotonic() > deadline:
                raise RuntimeError("the recording was not indexed in time")
            time.sleep(0.05)

    def leftovers(self) -> list[str]:
        """Locks still held and unpublished temporary files, which a quiet backend has none of."""
        found = []
        for path in sorted(self.root.rglob("*")):
            if path.name.endswith(".tmp"):
                found.append(f"temporary file {path.relative_to(self.root)}")
            if path.name.endswith(".reb-workspace-lock-v1"):
                with path.open("rb") as lock:
                    try:
                        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    except BlockingIOError:
                        found.append(f"held lock {path.relative_to(self.root)}")
        return found
