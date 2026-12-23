"""One stored session of one case, made with a throwaway profile on loopback only."""

from __future__ import annotations

import json
import os
from pathlib import Path
import shutil
import subprocess
import threading
import time
from types import SimpleNamespace

from live_acceptance.stored import alive, launcher_of
from vmre_kit import opened
from vmre_kit.mcp import TARGET

from . import corpus
from .serve import Server

ROOT = Path(__file__).resolve().parents[2]
# What a session records for each machine. A newer build adds the recording with --complete-recording.
FLAGS = {"jsv": [], "lua": ["--wasm-dispatch", "--wasm-call-indirect", "--wasm-every-record"],
         "control": ["--wasm-dispatch", "--wasm-call-indirect", "--wasm-every-record"], "array": [],
         "sealed": ["--wasm-dispatch", "--wasm-call-indirect", "--wasm-every-record"]}
# The last five are what the completeness verdict reads besides the evidence itself. The receiver's
# own record is inside `artifacts`.
STORE = ("events.jsonl", "origin-trace.jsonl", "request-signals.jsonl", "artifacts",
         "capture-configuration-v1.json", "events.jsonl.broker-stop-v1.json", "events.jsonl.reb-lock-v1",
         "origin-trace.jsonl.reb-lock-v1", "request-signals.jsonl.reb-lock-v1")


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
                           "reb-artifact-receiver"),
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


def ended(launcher: int, seconds: float) -> bool:
    """Whether the session's launcher left within `seconds`."""
    deadline = time.monotonic() + seconds
    while alive(launcher):
        if time.monotonic() >= deadline:
            return False
        time.sleep(0.2)
    return True


def completeness(stored: Path, recorded: bool) -> str:
    """What `get_session_completeness` says of the ended session, as a solver reads it."""
    checked = stored / "recording-verification.json"
    if recorded and not checked.is_file():
        raise RuntimeError(f"the session ended without a check of its recording: {checked}")
    with opened.running(stored, TARGET / "origin-trace-backend") as (_, endpoint):
        return reb_api("call", "get_session_completeness", "--endpoint-file", str(endpoint), env=dict(os.environ))["verdict"]


def capture(case: corpus.Case, pages: Path, out: Path, brave: Path, complete: bool = False,
            seconds: float = 8) -> dict:
    """One session for each load of the case. The record is that of the first."""
    given = out / "solver" / case.id
    shutil.rmtree(given, ignore_errors=True)
    records = [load(case, pages / name, out, given, "" if index == 0 else f"-{index + 1}", brave, complete, seconds)
               for index, name in enumerate(corpus.folders(case))]
    (out / "records").mkdir(exist_ok=True)
    (out / "records" / f"{case.id}.json").write_text(json.dumps(records[0], indent=1) + "\n")
    return records[0]


def load(case: corpus.Case, folder: Path, out: Path, given: Path, suffix: str, brave: Path, complete: bool,
         seconds: float) -> dict:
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
    session = launcher = None
    try:
        flags = [*FLAGS[case.machine], *(["--complete-recording"] if complete else [])]
        session = reb_api("session", "start", "--url", server.url, "--localhost-only", "--fresh-profile",
                          "--confirm-sensitive-capture", "--sessions-root", str(work / "sessions"), *flags,
                          *brave_arguments, env=env)
        launcher = launcher_of(SimpleNamespace(session_id=session["session_id"]))
        if launcher is None:
            raise RuntimeError("the session's launcher is not running")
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
    # The launcher leaves last, after it checked the recording, which takes a while for a large one.
    if not ended(launcher, 900 if complete else 60):
        raise RuntimeError(f"the session's launcher {launcher} is still running; end it")
    posted, answer = server.posted[0], corpus.answer_of(case)["demo"]
    if case.program != "env" and posted != {"input": answer["input"], "output": answer["output"]}:
        raise RuntimeError(f"the page computed {posted}, not {answer}")
    record = {"case": case.id, "brave": str(brave), "recorder": complete,
              "completeness": completeness(stored, complete),
              "options": flags, "evidence": evidence(stored)}
    # What the solver gets: the store and the page, without logs, profile or anything of ours.
    given.mkdir(parents=True, exist_ok=True)
    session_folder = given / f"session{suffix}"
    for name in (*STORE, "recording", "recording-verification.json"):
        if (stored / name).is_dir():
            shutil.copytree(stored / name, session_folder / name)
        elif (stored / name).is_file():
            session_folder.mkdir(exist_ok=True)
            shutil.copy(stored / name, session_folder / name)
    shutil.copytree(folder, given / f"page{suffix}")
    shutil.rmtree(work)
    return record
