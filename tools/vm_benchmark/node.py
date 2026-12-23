"""Runs JavaScript functions in a separate, permission-limited Node process."""

from __future__ import annotations

import json
from pathlib import Path
import shutil
import subprocess

RUNNER = Path(__file__).with_name("runner.js")


def run(code: str, name: str, inputs: list, seconds: float = 30) -> list[dict]:
    """`{"output": text or None}` or `{"error": True}` for each `[input, env]`.

    The code gets no file, child process or (Node 25 and newer) network access,
    and an empty environment. It is still a model's code: read it if that matters.
    """
    try:
        done = subprocess.run(
            [shutil.which("node") or "node", "--permission", f"--allow-fs-read={RUNNER}", "--max-old-space-size=256",
             "--disallow-code-generation-from-strings", str(RUNNER)],
            input=json.dumps({"code": code, "name": name, "inputs": inputs}), capture_output=True, text=True,
            timeout=seconds, env={}, cwd=RUNNER.parent, check=True)
        results = json.loads(done.stdout)
    except (subprocess.SubprocessError, ValueError):
        return [{"error": True}] * len(inputs)
    return results if isinstance(results, list) and len(results) == len(inputs) else [{"error": True}] * len(inputs)
