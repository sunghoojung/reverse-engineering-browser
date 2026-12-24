#!/usr/bin/env python3
"""Finds the VM of a recorded session with nothing but a packaged Origin Trace.

  tools/check-packaged-replay.py --app "build/Origin Trace.app" \\
      --session <folder of a light recording of an owned page with a VM> \\
      --confirm-offline-execution [--expect-other-build]

For whoever makes a release, before it is dispatched: CI has no recording that a real
browser made. The backend of the app reads a copy of the session and is told of no
replay program and no dump, so what it finds is what a download finds. The job has to end
with a VM whose steps can be read, and the replay has to be by the program in the app.
With --expect-other-build the session is one of another browser, and the job has to say
so. The session is left as it was. A replay runs the page's recorded code again, so it
asks for that confirmation.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request

sys.path.insert(0, str(Path(__file__).resolve().parent))
import replay_package  # noqa: E402
from live_acceptance.evidence import Api  # noqa: E402

STATES = "/api/recording/states"


class Failed(Exception):
    """What a download would not have found."""


def started(app, session, scratch):
    """The backend of the app, over the copy, and what it answers."""
    endpoint = scratch / "endpoint"
    command = [app / "Contents/MacOS/OriginTraceBackend", "--host", "127.0.0.1", "--port", "0",
               "--endpoint-file", endpoint, "--store", session / "events.jsonl",
               "--trace-store", session / "origin-trace.jsonl", "--signal-store", session / "request-signals.jsonl",
               "--artifacts", session / "artifacts", "--api-collection", scratch / "api-collection.json",
               "--local-analyst", scratch / "analyst.json", "--js-invocation-site-store", scratch / "sites.json"]
    # A program or a dump named for this shell is not one a download has.
    environment = {name: value for name, value in os.environ.items() if not name.startswith("REB_")}
    with open(scratch / "backend.log", "wb") as log:
        backend = subprocess.Popen([str(part) for part in command], stdin=subprocess.DEVNULL, stdout=log, stderr=log,
                                   cwd=scratch, env=environment)
    until = time.monotonic() + 30
    while not endpoint.is_file() or not endpoint.read_text().strip():
        if backend.poll() is not None or time.monotonic() > until:
            backend.kill()
            raise Failed(f"The backend of the app did not start: {(scratch / 'backend.log').read_text()[-1000:]}")
        time.sleep(0.1)
    url = endpoint.read_text().strip().rstrip("/")
    with urllib.request.urlopen(url + "/api/session/context", timeout=30) as response:
        return backend, Api(url, json.load(response)["instance_id"])


def searched(api, seconds):
    api.post(f"{STATES}/actions", {"action": "start", "confirm_offline_execution": True})
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        states = api.get(STATES, wait_ms=5000)
        if not states["job"]["running"]:
            return states
    raise Failed(f"The job did not end in {seconds} seconds")


def check(app, session, options):
    record = replay_package.check_folder(app / "Contents/Resources" / replay_package.FOLDER)
    print(f"In the app: the replay program of the {record['release']} browser, V8 sources {record['sources']}")
    with tempfile.TemporaryDirectory(prefix="reb-packaged-replay-") as scratch:
        scratch = Path(scratch).resolve()
        copy = scratch / "session"
        shutil.copytree(session, copy, symlinks=True, ignore=shutil.ignore_patterns("recording-replays", "profile"))
        backend, api = started(app, copy, scratch)
        try:
            tools = api.get(STATES)["tools"]
            if not tools["ready"]:
                raise Failed(f"The job cannot start: {tools['missing']}")
            states = searched(api, options.seconds)
            job = states["job"]
            if options.expect_other_build:
                if not tools["other_build"]:
                    raise Failed("Nothing says that the recording is of another browser build")
                if job["outcome"] == "failed" and tools["other_build"] not in job["error"]:
                    raise Failed(f"The job failed and does not say so: {job['error']}")
                print(f"{job['outcome']}: {job['error'] or tools['other_build']}")
                return
            if tools["other_build"]:
                raise Failed(tools["other_build"])
            if job["outcome"] != "followed":
                raise Failed(f"The job found no VM: {job['outcome']}, {job['error']}")
            run = json.loads((copy / "recording-replays" / str(job["replay"]) / "run.json").read_text())
            if run["program"]["sha256"] != record["files"][replay_package.PROGRAM]["sha256"]:
                raise Failed("The replay was made by another program than the one in the app")
            machine = api.get(f"{STATES}/machine", replay=job["replay"], site=job["site"])
            steps = api.get(f"{STATES}/steps", replay=job["replay"], site=job["site"], limit=3)
            if machine["verdict"] != "vm" or not steps["rows"]:
                raise Failed(f"The replay holds no VM that can be read: {machine['verdict']}")
            print(f"Found a VM in {machine['language']} in {job['seconds']} seconds, replay {run['verdict']}: "
                  f"{steps['total_steps']} steps, " + ", ".join(f"{role['name']} is the {role['role']}" for role in machine["roles"]))
        finally:
            backend.terminate()
            try:
                backend.wait(20)
            except subprocess.TimeoutExpired:
                backend.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--app", type=Path, required=True)
    parser.add_argument("--session", type=Path, required=True)
    parser.add_argument("--confirm-offline-execution", action="store_true")
    parser.add_argument("--expect-other-build", action="store_true")
    parser.add_argument("--seconds", type=int, default=600)
    options = parser.parse_args()
    if not options.confirm_offline_execution:
        raise Failed("A replay runs the page's recorded code again on this machine. Pass --confirm-offline-execution "
                     "when the session's authorization covers that")
    check(options.app.resolve(), options.session.resolve(), options)


if __name__ == "__main__":
    try:
        main()
    except (Failed, ValueError, OSError) as why:
        sys.exit(f"check-packaged-replay: {why}")
