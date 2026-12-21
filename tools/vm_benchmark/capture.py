"""One stored session of one case, made with a throwaway profile on loopback only."""

from __future__ import annotations

import json
import os
from pathlib import Path
import shutil
import subprocess
import threading
import time

from vmre_kit.mcp import TARGET

from . import corpus
from .serve import Server

ROOT = Path(__file__).resolve().parents[2]
# What a session records for each machine. A newer build adds the recording with --complete-recording.
FLAGS = {"jsv": [], "lua": ["--wasm-dispatch", "--wasm-call-indirect", "--wasm-every-record"],
         "control": ["--wasm-dispatch", "--wasm-call-indirect", "--wasm-every-record"]}
STORE = ("events.jsonl", "origin-trace.jsonl", "request-signals.jsonl", "artifacts")


def reb_api(*arguments: str, env: dict) -> dict:
    done = subprocess.run([str(TARGET / "reb-api"), *arguments], capture_output=True, text=True, env=env,
                          timeout=300, check=False)
    if done.returncode:
        raise RuntimeError(f"reb-api {arguments[0]} failed: {done.stderr.strip() or done.stdout.strip()}")
    return json.loads(done.stdout)


def brave_environment(brave: Path, home: Path) -> tuple[list[str], dict]:
    """The launcher's arguments and environment. HOME is scratch, so no real profile or setting is used."""
    binary = brave / "Contents/MacOS" / brave.stem if brave.suffix == ".app" else brave
    if not binary.is_file():
        raise RuntimeError(f"no browser at {binary}; pass --brave")
    env = {**os.environ, "HOME": str(home), "REB_OPEN_COMMAND": "/usr/bin/true"}
    app = brave.parent / "Origin Trace.app"
    if app.is_dir():
        env["REB_ORIGIN_TRACE_APP"] = str(app)
    for variable, name in (("REB_BROKER_BINARY", "reb-event-broker"), ("REB_ARTIFACT_RECEIVER_BINARY",
                           "reb-artifact-receiver"), ("REB_HEAP_SNAPSHOT_BINARY", "reb-heap-snapshot"),
                           ("REB_DECODER_BINARY", "reb-decoder"), ("REB_RECORDER_BINARY", "reb-recorder"),
                           ("REB_RECORDING_VERIFY_BINARY", "reb-recording-verify")):
        env[variable] = str(ROOT / "build" / name)
    return ["--brave-binary", str(binary)], env


def evidence(session: Path) -> dict:
    """What the stored session holds, counted by event type, with each gap's reason."""
    counts: dict[str, int] = {}
    with (session / "events.jsonl").open(encoding="utf-8", errors="replace") as events:
        for line in events:
            kind = json.loads(line).get("type", "unknown")
            counts[str(kind)] = counts.get(str(kind), 0) + 1
    return counts


def capture(case: corpus.Case, pages: Path, out: Path, brave: Path, complete: bool = False,
            seconds: float = 8) -> dict:
    folder = pages / case.id
    if not (folder / "index.html").is_file():
        raise RuntimeError(f"no page at {folder}; run `build` first")
    if out.resolve().is_relative_to(ROOT):
        raise RuntimeError("choose an output folder outside the repository")
    work = out / "work" / case.id
    shutil.rmtree(work, ignore_errors=True)
    (work / "home").mkdir(parents=True)
    brave_arguments, env = brave_environment(brave, work / "home")
    server = Server(folder)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    session = None
    try:
        flags = [*FLAGS[case.machine], *(["--complete-recording"] if complete else [])]
        session = reb_api("session", "start", "--url", server.url, "--localhost-only", "--fresh-profile",
                          "--confirm-sensitive-capture", "--sessions-root", str(work / "sessions"), *flags,
                          *brave_arguments, env=env)
        if not server.arrived.wait(120):
            raise RuntimeError("the page did not send its result within 120 seconds")
        time.sleep(seconds)                     # what the page did still has to reach the store
    finally:
        if session:
            body = work / "end.json"
            body.write_text(json.dumps({"action": "end", "confirm": True}))
            reb_api("call", "session_action", "--endpoint-file", session["endpoint_file"],
                    "--body-file", str(body), env=env)
        server.shutdown()
        server.server_close()
    stored = Path(session["session_dir"])
    deadline = time.monotonic() + 60
    while subprocess.run(["pgrep", "-f", str(work)], capture_output=True, check=False).returncode == 0:
        if time.monotonic() > deadline:
            raise RuntimeError(f"processes of {work} are still running; end them")
        time.sleep(0.5)
    posted, answer = server.posted[0], corpus.answer_of(case)["demo"]
    if case.program != "env" and posted != {"input": answer["input"], "output": answer["output"]}:
        raise RuntimeError(f"the page computed {posted}, not {answer}")
    verdict_path = stored / "recording-verification.json"
    verdict = json.loads(verdict_path.read_text()).get("verdict") if verdict_path.is_file() else None
    record = {"case": case.id, "brave": str(brave), "recorder": verdict_path.is_file(), "verdict": verdict,
              "options": flags, "evidence": evidence(stored)}
    # What the solver gets: the store and the page, without logs, profile or anything of ours.
    given = out / "solver" / case.id
    shutil.rmtree(given, ignore_errors=True)
    given.mkdir(parents=True)
    for name in (*STORE, "recording", "recording-verification.json"):
        if (stored / name).is_dir():
            shutil.copytree(stored / name, given / "session" / name)
        elif (stored / name).is_file():
            (given / "session").mkdir(exist_ok=True)
            shutil.copy(stored / name, given / "session" / name)
    shutil.copytree(folder, given / "page")
    for document in ("tools/vm_benchmark/SOLVER.md", "docs/development/agent-swarm-playbook.md",
                     "tools/vmre_kit/README.md"):
        name = "vmre.md" if document.endswith("vmre_kit/README.md") else Path(document).name
        shutil.copy(ROOT / document, given / name)
    (out / "records").mkdir(exist_ok=True)
    (out / "records" / f"{case.id}.json").write_text(json.dumps(record, indent=1) + "\n")
    shutil.rmtree(work)
    return record


def open_session(session: Path) -> int:
    """A backend over one stored session, until interrupted. The read tools connect to its endpoint."""
    if not (session / "events.jsonl").is_file():
        raise RuntimeError(f"{session} holds no events.jsonl")
    endpoint = session.parent / "endpoint"
    endpoint.unlink(missing_ok=True)
    command = [str(TARGET / "origin-trace-backend"), "--port", "0", "--endpoint-file", str(endpoint),
               "--store", str(session / "events.jsonl"), "--trace-store", str(session / "origin-trace.jsonl"),
               "--signal-store", str(session / "request-signals.jsonl"), "--artifacts", str(session / "artifacts"),
               "--api-collection", str(session.parent / "api-collection.json"),
               "--local-analyst", str(session.parent / "analyst.json")]
    if (session / "recording").is_dir():
        command += ["--session-complete-recording", "--recording-directory", str(session / "recording")]
    print(f"endpoint file: {endpoint} (press Ctrl+C to stop)", flush=True)
    try:
        return subprocess.run(command, check=False).returncode
    except KeyboardInterrupt:
        return 0
