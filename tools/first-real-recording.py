#!/usr/bin/env python3
"""Answers in one command whether owned test pages record completely and replay.

  tools/first-real-recording.py --brave-binary <Brave executable> \\
      [--replay-program <reb-replay>] [--replay-global DUMP.json] [--case NAME ...] \\
      [--sessions-root DIR] [--light] [--site-shapes] [--keep]

It serves its own pages on 127.0.0.1 and opens nothing else. Each case runs in
two sessions, started through `reb-api session start` with a fresh throwaway
profile: an ordinary one, which shows that the page works and how long it takes,
and a complete recording. After the recorded session has ended and its verifier
has finished, a backend reads the stored session: get_session_completeness and
list_recording_streams. With --replay-program the page's streams are replayed by
tools/replay-recording.py, which runs the recorded code of these owned pages
again; giving the program is the confirmation that tool asks for. The seven pages
are run unless --site-shapes asks for the longer list of small pages, one for each
thing that the pages of real sites do.

A case passes only if the page answered in both sessions with the same fixed
result, the recording is complete and every replay that was asked for matched.
With --light the second session is a light recording, which holds the page's
outside inputs and no steps. It passes when nothing failed and every input is
held. Its replay compares the inputs and the place in the page each call was made
from, and adds the steps. reb-replay plays a light stream from V8 patch 0045 on.
Exit code 0: every selected case passed. 1: a case failed. 2: none failed, but a
case could not run. The session folders of failed cases are kept, and with --keep
those of every case.
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import random
import re
import secrets
import select
import shutil
import signal
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
sys.path.insert(0, str(TOOLS))
from first_recording_bundle import make_bundle  # noqa: E402
from live_acceptance.evidence import Api, ApiError  # noqa: E402

PAGES = TOOLS / "fixtures" / "first-recording"
SHAPES = TOOLS / "fixtures" / "dispatch-shapes"
REPLAY_TOOL = TOOLS / "replay-recording.py"
# Case name, page, and the recording streams it must have by thread kind
# (1 a main thread, 2 a dedicated worker), in the order of difficulty.
CASES = [
    ("plain", "plain.html", {1: 1}),
    ("js-vm", "js-vm.html", {1: 1}),
    ("wasm-vm", "wasm-vm.html", {1: 1}),
    ("dom", "dom.html", {1: 1}),
    ("fetch", "fetch.html", {1: 1}),
    ("worker", "worker.html", {1: 1, 2: 1}),
    ("iframe", "iframe.html", {1: 2}),
]
# One page for each thing that real sites do and the pages above do not. They found
# what a replay could not play (docs/product/replay-tool-v1.md).
SITE_CASES = [(name, f"{name}.html", {1: 1}) for name in (
    "frames", "empty-document", "clean-functions", "timers", "observers", "elements", "legacy-all",
    "inline-handlers", "named-access", "events", "globals", "crypto", "storage", "streams", "rejections",
    "modules", "overflow", "bundle", "streaming-wasm", "wasm-async", "unnamed", "canvas",
    "canvas-pixels", "frozen", "listed-names")]
SITE_CASES += [("other-site", "other-site.html", {1: 2}), ("blob-worker", "blob-worker.html", {1: 1, 2: 1}),
               ("worker-global", "worker-global.html", {1: 1, 2: 1})]
SITE_CASES += [(name, f"{name}.html", {1: 1}) for name in (
    "new-elements", "records", "errors", "option-getters", "navigate", "back", "second-frame", "pipes",
    "bundler", "hydration", "analytics", "consent", "components", "library", "live-news", "written",
    "router", "editor", "database", "scheduler", "motion", "media", "policy", "requests", "reactive", "glue",
    "forms", "wrapped", "loaders", "old-requests", "tree", "files", "dates", "tiles", "peers")]
SITE_CASES += [(name, f"{name}.html", {1: 1, kind: 1}) for name, kind in (
    ("challenge", 2), ("transfers", 2), ("probe", 2), ("shared-worker", 3), ("service-worker", 4), ("audio-worklet", 6))]
SITE_CASES += [("widgets", "widgets.html", {1: 2}), ("pool", "pool.html", {1: 1, 2: 4})]
SITE_CASES += [(name, f"{name}.html", {1: 1}) for name in (
    "socket", "chart", "codec", "device", "feed", "game", "guarded", "language", "packed", "polyfilled",
    "sandboxed", "signin", "slots", "wasm-new", "scoped", "endless", "doubled", "disclosed", "zoned", "drawn",
    "addressed", "shaded", "measured", "advert", "grid", "linked", "observed", "uploaded", "caret", "staged", "filmed",
    "proof", "templated", "traced", "windows", "tabs", "sounds", "bulk", "detected", "older", "wired", "shop",
    "watched", "guided", "signed")]
SITE_CASES += [(name, f"{name}.html", {1: 1, kind: 1}) for name, kind in (
    ("remote", 2), ("cycles", 2), ("exchanged", 2), ("installed", 4), ("forgotten", 2), ("offline", 2))]
SITE_CASES += [("threads", "threads.html", {1: 1, 2: 3})]
# The page in which a job that looks for VMs has to find one (tools/check-packaged-replay.py).
SITE_CASES += [("guest", "guest.html", {1: 1})]
KINDS = {1: "main thread", 2: "dedicated worker", 3: "shared worker", 4: "service worker", 6: "audio worklet"}
CONTENT_TYPES = {".html": "text/html", ".js": "text/javascript", ".wasm": "application/wasm",
                 ".json": "application/json", ".events": "text/event-stream"}
SETTINGS_KEPT = re.compile(r"REB_.*_BINARY|REB_ORIGIN_TRACE_BACKEND|REB_VM_ANALYZER|REB_DEOBFUSCATOR_WORKER")


class NotRun(Exception):
    """Why something could not be run at all."""


# The pages ------------------------------------------------------------------


class Server(ThreadingHTTPServer):
    daemon_threads = True

    def server_bind(self):
        # http.server resolves the name of its own address here, and that lookup
        # can take half a minute.
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = "127.0.0.1", self.server_address[1]

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.answers = {}
        self.arrived = threading.Condition()
        threading.Thread(target=self.serve_forever, daemon=True).start()

    def url(self, page, run, seed):
        return f"http://127.0.0.1:{self.server_port}/first-recording/{page}?run={run}&seed={seed}"

    def wait_answer(self, run, seconds):
        with self.arrived:
            self.arrived.wait_for(lambda: run in self.answers, seconds)
            return self.answers.get(run)


class Handler(BaseHTTPRequestHandler):
    def address_string(self):
        return self.client_address[0]

    def log_message(self, *_args):
        pass

    def send(self, status, kind, body=b""):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        try:
            self.wfile.write(body)
        except ConnectionError:  # the page stopped reading
            self.close_connection = True

    def echo(self):
        """A WebSocket that sends back what it gets, and ends when it gets `end`."""
        accept = hashlib.sha1((self.headers["Sec-WebSocket-Key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode())
        lines = ["HTTP/1.1 101 Switching Protocols", "Upgrade: websocket", "Connection: Upgrade",
                 "Sec-WebSocket-Accept: " + base64.b64encode(accept.digest()).decode()]
        if asked := self.headers.get("Sec-WebSocket-Protocol"):
            lines.append("Sec-WebSocket-Protocol: " + asked.split(",")[0])
        self.wfile.write(("\r\n".join(lines) + "\r\n\r\n").encode())
        self.close_connection = True
        while len(head := self.rfile.read(2)) == 2:
            size = head[1] & 127
            if size > 125:
                size = int.from_bytes(self.rfile.read(2 if size == 126 else 8), "big")
            mask = self.rfile.read(4)
            body = bytes(byte ^ mask[i % 4] for i, byte in enumerate(self.rfile.read(size)))
            asked = head[0] & 15 == 8
            ends = asked or body == b"end"
            if ends and not asked:
                body = (1000).to_bytes(2, "big") + b"the server ends it"
            length = bytes([len(body)]) if len(body) < 126 else b"\x7e" + len(body).to_bytes(2, "big")
            self.wfile.write(bytes([0x88 if ends else head[0]]) + length + body)
            if ends:
                return None if asked else self.rfile.read(8)  # the page's own close
        return None

    def do_GET(self):
        path = urlsplit(self.path)
        folder, _, name = path.path.strip("/").partition("/")
        if (folder, name) == ("first-recording", "echo") and "Sec-WebSocket-Key" in self.headers:
            return self.echo()
        if (folder, name) == ("first-recording", "moved.js"):
            self.send_response(302)
            self.send_header("Location", "module-b.js")
            self.send_header("Content-Length", "0")
            return self.end_headers()
        if (folder, name) == ("first-recording", "data.json"):
            asked = parse_qs(path.query)
            if "late" in asked:  # the page is about to stop this one, and closes the connection then
                select.select([self.connection], [], [], 30)
                self.close_connection = True
                return None
            numbers = random.Random(int(asked.get("seed", ["0"])[0]))
            values = [numbers.randrange(1000) for _ in range(64)]
            return self.send(200, "application/json", json.dumps({"values": values}).encode())
        if (folder, name) == ("first-recording", "bundle.js"):
            return self.send(200, "text/javascript", make_bundle().encode())
        directory = {"first-recording": PAGES, "dispatch-shapes": SHAPES}.get(folder)
        found = directory / name if directory else None
        if not found or "/" in name or found.suffix not in CONTENT_TYPES or not found.is_file():
            return self.send(404, "text/plain")
        return self.send(200, CONTENT_TYPES[found.suffix], found.read_bytes())

    def do_POST(self):
        path = urlsplit(self.path)
        length = int(self.headers.get("Content-Length") or 0)
        # Read in any case: to a browser, a body that nobody reads is a broken connection.
        sent = self.rfile.read(length)
        if path.path != "/answer" or length > 65536:
            return self.send(404, "text/plain")
        try:
            body = json.loads(sent)
        except ValueError:
            body = {"error": "the answer is not JSON"}
        with self.server.arrived:
            self.server.answers.setdefault(parse_qs(path.query).get("run", [""])[0], body)
            self.server.arrived.notify_all()
        return self.send(204, "text/plain")


# One session ----------------------------------------------------------------


def commands():
    listed = subprocess.run(["ps", "-axww", "-o", "pid=,command="], capture_output=True, text=True, check=False)
    for line in listed.stdout.splitlines():
        pid, _, command = line.strip().partition(" ")
        if pid.isdigit() and int(pid) != os.getpid():
            yield int(pid), command


def launcher_of(session_id):
    """The launcher's process, which the session's own backend names."""
    for _, command in commands():
        if f"/{session_id}/research-ui.endpoint" in command:
            found = re.search(r"--launcher-pid (\d+)", command)
            if found:
                return int(found.group(1))
    return None


def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False


def gone(pid, seconds):
    deadline = time.monotonic() + seconds
    while alive(pid):
        if time.monotonic() >= deadline:
            return False
        time.sleep(0.2)
    return True


def end_session(api, launcher, seconds):
    """Ends the session and waits for its launcher, which verifies the recording
    before it exits. Returns why it did not end by itself, if it did not."""
    try:
        api.action({"action": "end", "confirm": True})
    except (ApiError, OSError) as error:
        refused = f"the end action failed: {error}"
    else:
        refused = None
    if launcher is None:
        return refused or "its launcher process was not found, so nothing says that it ended"
    if refused is None and gone(launcher, seconds):
        return None
    reason = refused or f"the session did not end within {seconds} seconds"
    for how, wait in ((signal.SIGTERM, 30), (signal.SIGKILL, 10)):
        try:
            os.killpg(launcher, how)
        except (ProcessLookupError, PermissionError):
            break
        if gone(launcher, wait):
            break
    return reason + ", so it was stopped"


def stop_leftovers(folder):
    """Kills anything still running on this run's own files, and says what it was."""
    found = [(pid, command) for pid, command in commands() if str(folder) + os.sep in command]
    for pid, _ in found:
        try:
            os.kill(pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass
    return [f"{pid} {command[:command.find(' --')][-80:] if ' --' in command else command[:80]}"
            f"{''.join(re.findall(r' --(?:type|utility-sub-type)=[^ ]+', command))}" for pid, command in found]


class Browser:
    """Sessions of the browser under test, and reads of the ones that ended."""

    def __init__(self, options):
        self.options = options

    def environment(self, folder):
        kept = {k: v for k, v in os.environ.items() if not k.startswith("REB_") or SETTINGS_KEPT.fullmatch(k)}
        for name in ("home", "no-viewer"):
            (folder / name).mkdir(mode=0o700, exist_ok=True)
        # No viewer window, and nothing of this user's own settings or profiles.
        return {**kept, "HOME": str(folder / "home"), "REB_OPEN_COMMAND": "/usr/bin/true",
                "REB_ORIGIN_TRACE_APP": str(folder / "no-viewer"),
                "REB_API_COLLECTION_STORE": str(folder / "api-collection.json"),
                "REB_LOCAL_ANALYST_STORE": str(folder / "analyst.json")}

    def session(self, folder, url, recorded, answer):
        """Runs one session: opens url, waits with answer() and ends it."""
        arguments = [str(self.options.reb_api), "session", "start", "--url", url, "--localhost-only",
                     "--fresh-profile", "--brave-binary", str(self.options.brave_binary),
                     "--sessions-root", str(folder / "sessions")]
        if recorded:
            flag = "--light-recording" if self.options.light else "--complete-recording"
            arguments += [flag, "--confirm-sensitive-capture"]
        started = subprocess.run(arguments, capture_output=True, text=True, timeout=700, check=False,
                                 env=self.environment(folder))
        if started.returncode != 0:
            raise NotRun(started.stderr.strip() or f"reb-api exited {started.returncode}")
        document = json.loads(started.stdout)
        api = Api(document["endpoint"], document["instance_id"])
        launcher = launcher_of(document["session_id"])
        result = {"directory": Path(document["session_dir"]), "answer": None, "problem": None}
        try:
            if document.get("url_opened") is False:
                result["problem"] = f"the page did not open: {document.get('url_error', 'unknown')}"
            else:
                result["answer"] = answer()
        finally:
            result["end_problem"] = end_session(api, launcher, self.options.end_timeout)
        return result

    def read(self, folder, directory):
        """The stored session's completeness and streams, from a backend that only reads it."""
        endpoint = folder / "read.endpoint"
        endpoint.unlink(missing_ok=True)
        command = [str(self.options.backend), "--host", "127.0.0.1", "--port", "0",
                   "--endpoint-file", str(endpoint), "--store", str(directory / "events.jsonl"),
                   "--trace-store", str(directory / "origin-trace.jsonl"),
                   "--signal-store", str(directory / "request-signals.jsonl"),
                   "--artifacts", str(directory / "artifacts"),
                   "--api-collection", str(folder / "api-collection.json"),
                   "--local-analyst", str(folder / "analyst.json"),
                   "--js-invocation-site-store", str(folder / "sites.json")]
        with open(folder / "read-backend.log", "wb") as log:
            backend = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=log, stderr=log, cwd=folder)
        try:
            deadline = time.monotonic() + 30
            while not endpoint.is_file() or not endpoint.read_text().strip():
                if backend.poll() is not None or time.monotonic() >= deadline:
                    raise NotRun("the backend that reads the ended session did not start")
                time.sleep(0.1)
            url = endpoint.read_text().strip().rstrip("/")
            with urlopen_local(url + "/api/session/context") as response:
                api = Api(url, json.load(response)["instance_id"])
            completeness = api.get("/api/session/completeness")
            deadline = time.monotonic() + self.options.index_timeout
            while True:
                listing = api.get("/api/recording/streams")
                pending = (listing.get("recording") or {}).get("verdict") == "pending"
                if not pending or time.monotonic() >= deadline:
                    return completeness, listing
                time.sleep(0.5)
        finally:
            backend.terminate()
            try:
                backend.wait(10)
            except subprocess.TimeoutExpired:
                backend.kill()
                backend.wait()

    def replay(self, directory, stream, kind):
        """One stream's replay: (its state, what it says). The state is the program's
        verdict, "failed" when it gave none, or "not run" when it never started."""
        command = [sys.executable, str(self.options.replay_tool), "--session", str(directory),
                   "--program", str(self.options.replay_program), "--stream", str(stream),
                   "--confirm-offline-execution"]
        # The tool picks the one of this thread's kind.
        if self.options.replay_global:
            command += ["--global", str(self.options.replay_global)]
        for described in self.options.replay_worker_global:
            command += ["--worker-global", str(described)]
        done = subprocess.run(command, capture_output=True, text=True, check=False, timeout=3900)
        verdict = {0: "matched", 3: "left", 4: "refused", 5: "matched_incomplete"}.get(done.returncode)
        said = (done.stdout + done.stderr).strip()
        if verdict is None:
            # A crash names its cause first and its stack after it.
            return ("not run" if done.returncode == 2 else "failed",
                    said[:600] or f"the replay tool exited {done.returncode}")
        try:
            report = json.loads((Path(done.stdout.strip().splitlines()[-1]) / "replay.json").read_text())
        except (OSError, ValueError, IndexError):
            return "failed", "the replay left no report that can be read: " + said[-300:]
        if report.get("verdict") != verdict:
            return "failed", "the report and the exit code give different answers"
        if verdict == "matched":
            return verdict, ""
        if verdict == "matched_incomplete":
            return verdict, "; ".join(map(str, report.get("recording_lacks") or [])) or "no reason given"
        return verdict, f"{report.get('why')} (word {report.get('word')}, {report.get('place') or 'no place'})"


def urlopen_local(url):
    return urllib.request.build_opener(urllib.request.ProxyHandler({})).open(url, timeout=30)


# Judging --------------------------------------------------------------------


def page_problem(run, seconds):
    """Why a session's page gave no usable answer, or None."""
    if run.get("problem"):
        return run["problem"]
    answer = run.get("answer")
    if answer is None:
        return f"the page never answered within {seconds} seconds"
    if "error" in answer:
        return f"the page raised an error: {answer['error']}"
    if not isinstance(answer.get("fixed"), int) or not isinstance(answer.get("mixed"), int):
        return "the page's answer has no result"
    return None


def judge_recording(completeness, listing, expected, light=False):
    """(state, reason): complete only if the stored verdict and the decoder say so.

    A light recording never says complete, since its steps are not recorded: at
    its best the verifier calls it inputs only, the decoder finds every input
    held, and the state here is "inputs held". One that says complete holds steps
    nobody asked for.
    """
    word = "inputs_only" if light else "complete"
    recording = completeness.get("recording") or {}
    summary = listing.get("recording") or {}
    causes = [cause["message"] for cause in completeness.get("causes", [])
              if cause.get("code", "").startswith("recording_") and cause.get("certainty") != "exclusion"]
    if not listing.get("recorded"):
        return "unproven", "; ".join(causes) or "the session holds no recording"
    if recording.get("state") != "judged":
        return "unproven", "; ".join(causes) or f"the recording is {recording.get('state', 'not judged')}"
    if recording.get(word) is not True or causes:
        return "not complete", "; ".join(causes) or f"the verifier's report does not say {word}"
    if summary.get("verdict") != ("inputs_complete" if light else "complete"):
        reasons = summary.get("reasons") or []
        state = "unproven" if summary.get("verdict") == "pending" else "not complete"
        return state, "; ".join(reasons) or f"the decoder's verdict is {summary.get('verdict')}"
    inputs = summary.get("inputs") or {}
    if inputs.get("held") is not True:
        return "not complete", "outside inputs are not held: " + ("; ".join(inputs.get("reasons") or []) or "no reason")
    for kind, count in expected.items():
        found = sum(1 for s in listing["streams"] if s.get("thread_kind") == kind)
        if found < count:
            return "not complete", f"{found} streams of a {KINDS[kind]} where the page has {count}"
    return GOOD[light], ""


# The one state of a recording a case passes with, without and with --light.
GOOD = {False: "complete", True: "inputs held"}


def page_streams(listing, expected):
    """The streams of the page: of each kind it must have, those with the most words."""
    chosen = []
    for kind, count in expected.items():
        found = [s for s in listing.get("streams", []) if s.get("thread_kind") == kind]
        found.sort(key=lambda s: s.get("manifest_words") or 0, reverse=True)
        chosen += [s["stream"] for s in found[:count]]
    return chosen


def folder_bytes(folder):
    return sum(path.stat().st_size for path in folder.rglob("*") if path.is_file() and not path.is_symlink())


def run_case(browser, server, name, page, expected, folder, options):
    """One case's row. status is "passed", "failed" or "not run"."""
    row = {"case": name, "status": "failed", "reason": "", "recording": {"state": "not run", "reason": ""},
           "size": None, "plain_ms": None, "recorded_ms": None, "replay": {"state": "not run", "reason": ""},
           "live": "not run", "session": None}
    seed = secrets.randbelow(100000) + 1

    def one(label, recorded):
        where = folder / label
        where.mkdir(mode=0o700, parents=True)
        run = secrets.token_hex(8)
        return browser.session(where, server.url(page, run, seed), recorded,
                               lambda: server.wait_answer(run, options.page_timeout))

    try:
        plain = one("plain", False)
        problem = page_problem(plain, options.page_timeout) or plain["end_problem"]
        if problem:
            row.update(reason="ordinary session: " + problem, live="ordinary session failed",
                       session=str(plain["directory"]))
            return row
        row["plain_ms"] = plain["answer"].get("ms")
        row["live"] = "ordinary only"
        recorded = one("recorded", True)
        directory = recorded["directory"]
        row["session"] = str(directory)
        problems = []
        problem = page_problem(recorded, options.page_timeout)
        if problem:
            row["live"] = problem
            problems.append(problem)
        elif recorded["answer"]["fixed"] != plain["answer"]["fixed"]:
            row["live"] = f"WRONG: {recorded['answer']['fixed']}, ordinary {plain['answer']['fixed']}"
            problems.append("the recorded run changed the page's answer")
        else:
            row["live"] = "same answer"
            row["recorded_ms"] = recorded["answer"].get("ms")
        if recorded["end_problem"]:
            row["recording"] = {"state": "unproven", "reason": recorded["end_problem"]}
            row["reason"] = "; ".join(problems + [recorded["end_problem"]])
            return row
        completeness, listing = browser.read(folder / "recorded", directory)
        state, why = judge_recording(completeness, listing, expected, options.light)
        row["recording"] = {"state": state, "reason": why}
        row["session_verdict"] = completeness.get("verdict")
        row["streams"] = listing.get("streams", [])
        if (directory / "recording").is_dir():
            row["size"] = folder_bytes(directory / "recording")
        if state != GOOD[options.light]:
            problems.append(f"the recording is {state}")
        missing = replay_case(browser, directory, listing, expected, options, row, problems)
        row["reason"] = "; ".join(problems + ([missing] if missing else []))
        row["status"] = "failed" if problems else "not run" if missing else "passed"
    except (NotRun, ApiError, OSError, subprocess.TimeoutExpired, ValueError, KeyError) as error:
        row.update(status="not run", reason=str(error) or type(error).__name__)
    return row


# A replay that fails is a finding like the others: its session is kept.
REPLAY_PROBLEMS = {"left": "the replay left the recording", "refused": "the replay refused",
                   "failed": "the replay failed", "matched_incomplete": "the replay matched a recording that is not whole"}


def replay_case(browser, directory, listing, expected, options, row, problems):
    """Fills row["replay"]; returns why an asked replay could not run."""
    if not options.replay_program:
        row["replay"]["reason"] = "no --replay-program"
        return None
    if not options.replay_tool.is_file():
        row["replay"]["reason"] = "replay tool not present"
        return "replay tool not present"
    streams = page_streams(listing, expected)
    if not streams:
        row["replay"]["reason"] = "the recording has no stream of the page"
        return "the recording has no stream of the page"
    kinds = {stream["stream"]: stream.get("thread_kind") for stream in listing["streams"]}
    answers = [(stream, *browser.replay(directory, stream, kinds[stream])) for stream in streams]
    for wanted in ("left", "refused", "failed", "matched_incomplete", "not run", "matched"):
        found = [(stream, said) for stream, verdict, said in answers if verdict == wanted]
        if found:
            stream, said = found[0]
            row["replay"] = {"state": wanted, "reason": f"stream {stream}: {said}" if said else "",
                             "streams": [list(answer) for answer in answers]}
            break
    state = row["replay"]["state"]
    if state in REPLAY_PROBLEMS:
        problems.append(REPLAY_PROBLEMS[state])
    return "the replay could not run: " + row["replay"]["reason"] if state == "not run" else None


# Reporting ------------------------------------------------------------------


def shown_time(row):
    plain, recorded = row["plain_ms"], row["recorded_ms"]
    if plain is None:
        return "-"
    if recorded is None:
        return f"- / {plain:.0f} ms"
    return f"{recorded:.0f} ms / {plain:.0f} ms (x{recorded / max(plain, 1):.1f})"


def shown(value):
    state, reason = value["state"], " ".join(value["reason"].split())
    if not reason:
        return state
    return f"{state}: {reason[:57] + '...' if len(reason) > 60 else reason}"


def exit_code(rows):
    states = {row["status"] for row in rows}
    return 1 if "failed" in states else 2 if "not run" in states or not rows else 0


def report_text(rows, options):
    table = [["case", "result", "recording", "size", "time recorded / ordinary", "replay", "live"]]
    for row in rows:
        size = "-" if row["size"] is None else f"{row['size'] / (1 << 20):.1f} MiB"
        table.append([row["case"], row["status"], shown(row["recording"]), size, shown_time(row),
                      shown(row["replay"]), row["live"][:60]])
    widths = [max(len(line[i]) for line in table) for i in range(len(table[0]))]
    lines = ["  ".join(cell.ljust(width) for cell, width in zip(line, widths)).rstrip() for line in table]
    reasons = {}
    for row in rows:
        if row["reason"]:
            reasons.setdefault(row["reason"], []).append(row["case"])
    for reason, cases in reasons.items():
        lines += ["", f"{', '.join(cases)}: {reason}"]
    passed = sum(row["status"] == "passed" for row in rows)
    lines += ["", f"{passed} of {len(rows)} selected cases passed."]
    if not options.replay_program:
        lines.append("Replay was NOT checked: give --replay-program.")
    return "\n".join(lines)


def light_known(reb_api):
    helped = subprocess.run([str(reb_api), "session", "start", "--help"], capture_output=True, text=True,
                            timeout=60, check=False)
    return "--light-recording" in helped.stdout


def run(options, browser=None):
    """Runs the selected cases and writes the reports. Returns the exit code."""
    root = options.sessions_root
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    folder = Path(tempfile.mkdtemp(prefix=time.strftime("%Y%m%d-%H%M%S-"), dir=root)).resolve()
    selected = chosen(options)
    blocked = None
    if browser is None:
        browser = Browser(options)
        missing = [str(p) for p in (options.reb_api, options.backend) if not p.is_file()]
        if missing:
            blocked = f"not built: {', '.join(missing)}"
        elif not os.access(options.brave_binary, os.X_OK):
            blocked = f"{options.brave_binary} is no executable"
        elif options.light and not light_known(options.reb_api):
            blocked = "--light: this reb-api has no --light-recording option (pull request 677 adds it)"
    server = Server()
    rows = []
    try:
        for name, page, expected in selected:
            case = folder / name
            if blocked:
                row = {"case": name, "status": "not run", "reason": blocked, "size": None, "plain_ms": None,
                       "recorded_ms": None, "live": "not run", "session": None,
                       "recording": {"state": "not run", "reason": ""}, "replay": {"state": "not run", "reason": ""}}
            else:
                print(f"{name}: running", file=sys.stderr, flush=True)
                try:
                    row = run_case(browser, server, name, page, expected, case, options)
                finally:
                    left = stop_leftovers(case)
                if left:
                    row.update(status="failed",
                               reason=(f"{row['reason']}; {len(left)} processes outlived the session: "
                                       f"{', '.join(left)}").lstrip("; "))
            if row["status"] != "failed" and not options.keep:
                shutil.rmtree(case, ignore_errors=True)
                row["session"] = None
            rows.append(row)
    finally:
        server.shutdown()
        server.server_close()
    text = report_text(rows, options)
    report = folder / "report.json"
    report.write_text(json.dumps({
        "schema": "reb-first-real-recording-v1", "light": options.light,
        "brave_binary": str(options.brave_binary),
        "replay_program": str(options.replay_program) if options.replay_program else None,
        "tool_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "exit_code": exit_code(rows), "cases": rows}, indent=1) + "\n")
    print(text)
    print(f"Report: {report}")
    for row in rows:
        if row["session"]:
            print(f"Kept session of {row['case']}: {row['session']}")
    return exit_code(rows)


def chosen(options):
    if options.case:
        return [case for case in CASES + SITE_CASES if case[0] in options.case]
    return SITE_CASES if options.site_shapes else CASES


def parse(arguments):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    target = ROOT / "apps" / "origin-trace-backend" / "target" / "debug"
    brave = os.environ.get("REB_BRAVE_BINARY")
    parser.add_argument("--brave-binary", type=Path, default=Path(brave) if brave else None, required=not brave)
    parser.add_argument("--sessions-root", type=Path, default=Path.home() / "reb-first-recording")
    parser.add_argument("--case", action="append", choices=[case[0] for case in CASES + SITE_CASES])
    parser.add_argument("--site-shapes", action="store_true")
    parser.add_argument("--replay-program", type=Path)
    parser.add_argument("--replay-global", type=Path, help="a tools/global-shape dump of the browser under test")
    parser.add_argument("--replay-worker-global", type=Path, action="append", default=[],
                        help="the same of a worker, once for each kind of worker")
    parser.add_argument("--light", action="store_true")
    parser.add_argument("--keep", action="store_true", help="keep the sessions of cases that passed too")
    parser.add_argument("--reb-api", type=Path, default=target / "reb-api")
    parser.add_argument("--backend", type=Path, help="default: origin-trace-backend beside --reb-api")
    parser.add_argument("--page-timeout", type=int, default=300)
    parser.add_argument("--end-timeout", type=int, default=1100, help="the verifier alone may take 15 minutes")
    parser.add_argument("--index-timeout", type=int, default=600)
    options = parser.parse_args(arguments)
    options.replay_worker_global = [path.expanduser().absolute() for path in options.replay_worker_global]
    for name in ("brave_binary", "sessions_root", "reb_api", "replay_program", "replay_global", "backend"):
        value = getattr(options, name)
        if value is not None:
            setattr(options, name, value.expanduser().absolute())
    options.backend = options.backend or options.reb_api.parent / "origin-trace-backend"
    options.replay_tool = REPLAY_TOOL
    return options


def interrupted(*_args):
    raise KeyboardInterrupt


if __name__ == "__main__":
    os.umask(0o077)
    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGHUP, interrupted)
    sys.exit(run(parse(sys.argv[1:])))
