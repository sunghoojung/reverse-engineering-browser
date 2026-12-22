#!/usr/bin/env python3
"""A backend over one stored session, until interrupted. The read tools connect to its endpoint.

Stands alone, so `kit` can copy it beside a solver's evidence.
"""

from __future__ import annotations

import json
from pathlib import Path
import subprocess
import sys


def open_session(session: Path, backend: Path) -> int:
    if not (session / "events.jsonl").is_file():
        raise RuntimeError(f"{session} holds no events.jsonl")
    endpoint = session.parent / f"{session.name}.endpoint"
    endpoint.unlink(missing_ok=True)
    command = [str(backend), "--port", "0", "--endpoint-file", str(endpoint),
               "--store", str(session / "events.jsonl"), "--trace-store", str(session / "origin-trace.jsonl"),
               "--signal-store", str(session / "request-signals.jsonl"), "--artifacts", str(session / "artifacts"),
               "--api-collection", str(session.parent / f"{session.name}.api-collection.json"),
               "--local-analyst", str(session.parent / f"{session.name}.analyst.json")]
    if (session / "recording").is_dir():
        configuration = session / "capture-configuration-v1.json"
        light = configuration.is_file() and json.loads(configuration.read_text()).get("light_recording") is True
        # The backend takes a recording only as part of a capture it was launched for. Nothing listens
        # at this socket, so the session reads as one whose capture has ended.
        command += ["--socket", str(session.parent / f"{session.name}.broker.sock"), "--session-request-content",
                    "--session-light-recording" if light else "--session-complete-recording",
                    "--recording-directory", str(session / "recording")]
    print(f"endpoint file: {endpoint} (press Ctrl+C to stop)", flush=True)
    try:
        return subprocess.run(command, check=False).returncode
    except KeyboardInterrupt:
        return 0


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: open_session.py SESSION_FOLDER")
    sys.exit(open_session(Path(sys.argv[1]).resolve(),
                          Path(__file__).resolve().parent / "apps/origin-trace-backend/target/debug/origin-trace-backend"))
