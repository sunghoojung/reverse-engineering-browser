#!/usr/bin/env python3
"""Checks how tools/first-real-recording.py judges and reports, with made-up
sessions and answers: no browser and no backend."""
from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

TOOL = Path(__file__).with_name("first-real-recording.py")
spec = importlib.util.spec_from_file_location("first_real_recording", TOOL)
frr = importlib.util.module_from_spec(spec)
spec.loader.exec_module(frr)

STREAMS = [{"stream": 1, "thread_kind": 1, "manifest_words": 90}, {"stream": 2, "thread_kind": 1, "manifest_words": 500},
           {"stream": 3, "thread_kind": 2, "manifest_words": 7}]


def evidence(state="judged", complete=True, causes=(), verdict="complete", held=True, streams=STREAMS,
             recorded=True, reasons=(), inputs_only=False):
    return ({"verdict": "complete", "causes": [{"code": code, "certainty": "loss", "message": message}
                                               for code, message in causes],
             "recording": {"state": state, "complete": complete, "inputs_only": inputs_only}},
            {"recorded": recorded, "streams": streams,
             "recording": {"verdict": verdict, "complete": verdict == "complete", "reasons": list(reasons),
                           "inputs": {"held": held, "reasons": [] if held else ["2 values were not kept"]}}})


def light_evidence(**changes):
    """What the backend answers about a light recording that lost nothing."""
    return evidence(**{"complete": False, "inputs_only": True, "verdict": "inputs_complete", **changes})


class Server:
    def url(self, page, run, seed):
        return f"http://127.0.0.1:1/{page}?run={run}&seed={seed}"

    def wait_answer(self, run, seconds):
        return None

    def shutdown(self):
        pass

    server_close = shutdown


class Browser:
    """Made-up sessions: the ordinary one answers, the recorded one as told."""

    def __init__(self, root, recorded=None, read=None, replays=("matched", ""), refuse=None, end_problem=None,
                 plain_answer=True):
        self.root, self.recorded = root, {"fixed": 4, "mixed": 9, "ms": 500.0} if recorded is None else recorded
        self.reading, self.replays, self.refuse = read or evidence(), replays, refuse
        self.end_problem, self.plain_answer, self.replayed = end_problem, plain_answer, []

    def session(self, folder, url, recorded, answer):
        if recorded and self.refuse:
            raise frr.NotRun(self.refuse)
        directory = folder / "sessions" / "1"
        (directory / "recording").mkdir(parents=True)
        (directory / "recording" / "chunk").write_bytes(b"x" * 2048)
        if recorded:
            return {"directory": directory, "answer": self.recorded or None, "problem": None,
                    "end_problem": self.end_problem}
        return {"directory": directory, "answer": {"fixed": 4, "mixed": 2, "ms": 10.0} if self.plain_answer else None,
                "problem": None, "end_problem": None}

    def read(self, folder, directory):
        return self.reading

    def replay(self, directory, stream, _kind):
        self.replayed.append(stream)
        return self.replays[stream] if isinstance(self.replays, dict) else self.replays


def options_for(root, *extra):
    return frr.parse(["--brave-binary", "/nonexistent", "--sessions-root", str(root), *extra])


def one(root, browser, *extra, expected=None, tool=TOOL):
    options = options_for(root, *extra)
    options.replay_tool = tool
    return frr.run_case(browser, Server(), "plain", "plain.html", expected or {1: 1},
                        Path(tempfile.mkdtemp(dir=root)), options)


def check_judging(root):
    passed = one(root, Browser(root))
    assert passed["status"] == "passed" and passed["recording"]["state"] == "complete", passed
    assert passed["size"] == 2048 and passed["live"] == "same answer", passed
    assert passed["replay"] == {"state": "not run", "reason": "no --replay-program"}, passed
    assert frr.shown_time(passed) == "500 ms / 10 ms (x50.0)"

    for reading, state, words in [
        (evidence(complete=False, causes=[("recording_incomplete", "stream 2 was cut")]), "not complete",
         "stream 2 was cut"),
        (evidence(causes=[("recording_incomplete", "recording_rings_unavailable")]), "not complete", "rings"),
        (evidence(state="report_missing", complete=None, causes=[("recording_report_missing", "no report")]),
         "unproven", "no report"),
        (evidence(recorded=False), "unproven", "no recording"),
        (evidence(verdict="not_complete", reasons=["stream 1 fails condition 5"]), "not complete", "condition 5"),
        (evidence(verdict="pending"), "unproven", "pending"),
        (evidence(held=False), "not complete", "not held"),
    ]:
        row = one(root, Browser(root, read=reading))
        assert row["status"] == "failed" and row["recording"]["state"] == state, (state, row)
        assert words in row["recording"]["reason"], (words, row)

    row = one(root, Browser(root, read=evidence(streams=STREAMS[:2])), expected={1: 1, 2: 1})
    assert row["status"] == "failed" and "0 streams of a dedicated worker" in row["recording"]["reason"], row

    for answer, words in [({}, "never answered"), ({"error": "boom"}, "boom"), ({"ms": 1}, "no result"),
                          ({"fixed": 5, "mixed": 9}, "changed the page's answer")]:
        row = one(root, Browser(root, recorded=answer))
        assert row["status"] == "failed" and words in row["reason"], (words, row)
        assert row["recording"]["state"] == "complete", "the recording is judged even when the page failed"
    row = one(root, Browser(root, plain_answer=False))
    assert row["status"] == "failed" and "ordinary session" in row["reason"], row

    stuck = "the session did not end within 5 seconds, so it was stopped"
    row = one(root, Browser(root, end_problem=stuck))
    assert row["status"] == "failed" and row["recording"] == {"state": "unproven", "reason": stuck}, row

    row = one(root, Browser(root, refuse="Brave has no recorder"))
    assert row["status"] == "not run" and row["reason"] == "Brave has no recorder", row
    assert row["recording"]["state"] == "not run" and row["live"] == "ordinary only", row


def check_replay(root):
    program = ["--replay-program", "/bin/true"]
    browser = Browser(root)
    row = one(root, browser, *program, expected={1: 1, 2: 1})
    assert row["status"] == "passed" and row["replay"]["state"] == "matched", row
    assert browser.replayed == [2, 3], "the page's streams are those with the most words of each kind"
    for verdict in ("left", "refused", "failed", "matched_incomplete"):
        row = one(root, Browser(root, replays=(verdict, "no value for Node (word 7)")), *program)
        assert row["status"] == "failed" and row["replay"]["state"] == verdict, row
        assert "stream 2: no value for Node (word 7)" in row["replay"]["reason"], row
    mixed = {2: ("matched", ""), 3: ("left", "another word")}
    row = one(root, Browser(root, replays=mixed), *program, expected={1: 1, 2: 1})
    assert row["status"] == "failed" and row["replay"]["reason"] == "stream 3: another word", row
    row = one(root, Browser(root, replays=("not run", "no such program")), *program)
    assert row["status"] == "not run" and "no such program" in row["reason"], row
    row = one(root, Browser(root), *program, tool=root / "absent.py")
    assert row["status"] == "not run" and row["replay"]["reason"] == "replay tool not present", row


def check_light(root):
    """A light recording passes with its inputs held, never as a complete one."""
    row = one(root, Browser(root, read=light_evidence()), "--light")
    assert row["status"] == "passed" and row["recording"] == {"state": "inputs held", "reason": ""}, row
    browser = Browser(root, read=light_evidence())
    row = one(root, browser, "--light", "--replay-program", "/bin/true", expected={1: 1, 2: 1})
    assert row["status"] == "passed" and browser.replayed == [2, 3], row
    # So says a reb-replay from before V8 patch 0045.
    browser = Browser(root, read=light_evidence(), replays=("refused", "the stream is of version 2"))
    row = one(root, browser, "--light", "--replay-program", "/bin/true")
    assert row["status"] == "failed" and "version 2" in row["replay"]["reason"], row

    ended = "page process (not known yet) ended and no thread of it claimed a ring"
    for reading, state, words in [
        (light_evidence(inputs_only=False, verdict="not_complete", causes=[("recording_incomplete", ended)]),
         "not complete", "claimed a ring"),
        (light_evidence(inputs_only=False), "not complete", "does not say inputs_only"),
        (light_evidence(verdict="not_complete", reasons=["stream 1 fails condition 5"]), "not complete", "condition 5"),
        (light_evidence(verdict="pending"), "unproven", "pending"),
        (light_evidence(held=False), "not complete", "2 values were not kept"),
        # Steps nobody asked for: the browser did something else than it was told.
        (evidence(), "not complete", "does not say inputs_only"),
    ]:
        row = one(root, Browser(root, read=reading), "--light")
        assert row["status"] == "failed" and row["recording"]["state"] == state, (state, row)
        assert words in row["recording"]["reason"], (words, row)
    row = one(root, Browser(root, read=light_evidence()))
    assert row["status"] == "failed", "a light recording does not pass as a complete one"
    said = frr.report_text([row], options_for(root, "--light"))
    assert "Replay was NOT checked: give --replay-program." in said, said


def check_replay_tool_answers(root):
    """Browser.replay reads what tools/replay-recording.py prints and writes."""
    tool = root / "replay-stand-in.py"
    tool.write_text("import json, os, sys\nfrom pathlib import Path\n"
                    "out = Path(os.environ['OUT'])\nout.mkdir(exist_ok=True)\n"
                    "(out / 'replay.json').write_text(json.dumps({'verdict': os.environ['SAYS'], 'why': 'w',"
                    " 'word': 12, 'place': 'a.js:1', 'recording_lacks': ['the end record']}))\n"
                    "print('a log line')\nprint(out)\nsys.exit(int(os.environ['CODE']))\n")
    options = options_for(root, "--replay-program", "/bin/true")
    options.replay_tool = tool
    browser = frr.Browser(options)
    os.environ["OUT"] = str(root / "replayed")
    for says, code, expected in [("matched", "0", ("matched", "")), ("left", "3", ("left", "w (word 12, a.js:1)")),
                                 ("refused", "4", ("refused", "w (word 12, a.js:1)")),
                                 ("matched_incomplete", "5", ("matched_incomplete", "the end record"))]:
        os.environ.update(SAYS=says, CODE=code)
        assert browser.replay(root, 1, 1) == expected
    os.environ.update(SAYS="matched", CODE="3")
    assert browser.replay(root, 1, 1)[0] == "failed"
    os.environ.update(SAYS="matched", CODE="1")
    assert browser.replay(root, 1, 1)[0] == "failed"
    os.environ.update(SAYS="matched", CODE="2")
    assert browser.replay(root, 1, 1)[0] == "not run"
    # The cause of a crash comes before a long stack.
    tool.write_text("import sys\nprint('The replay failed: Debug check failed')\nprint('frame\\n' * 500)\nsys.exit(1)\n")
    state, said = browser.replay(root, 1, 1)
    assert state == "failed" and "Debug check failed" in said, said
    # The replay tool gets every description there is, and picks the thread's own.
    tool.write_text("import sys\nprint('The replay failed: ' + ' '.join(sys.argv[1:]))\nsys.exit(1)\n")
    browser.options = options_for(root, "--replay-program", "/bin/true", "--replay-global", "/page.json",
                                  "--replay-worker-global", "/worker.json", "--replay-worker-global", "/shared.json")
    browser.options.replay_tool = tool
    given = "--global /page.json --worker-global /worker.json --worker-global /shared.json"
    assert given in browser.replay(root, 1, 2)[1]


def check_run_and_report(root):
    real = frr.Server, frr.stop_leftovers
    frr.Server, frr.stop_leftovers = Server, lambda folder: []
    try:
        for name, browser, code, kept in [
            ("passed", Browser(root), 0, False),
            ("failed", Browser(root, read=evidence(complete=False)), 1, True),
            ("refused", Browser(root, refuse="Brave has no recorder"), 2, False),
        ]:
            options = options_for(root / name, "--case", "plain", "--case", "js-vm")
            said = io.StringIO()
            with contextlib.redirect_stdout(said), contextlib.redirect_stderr(io.StringIO()):
                assert frr.run(options, browser) == code, said.getvalue()
            (folder,) = (root / name).iterdir()
            report = json.loads((folder / "report.json").read_text())
            assert report["exit_code"] == code and [c["case"] for c in report["cases"]] == ["plain", "js-vm"]
            assert (folder / "plain").is_dir() == kept, "only failed cases keep their sessions"
            text = said.getvalue()
            assert "Replay was NOT checked" in text and f"{2 if code == 0 else 0} of 2" in text, text
            assert ("Kept session of plain" in text) == kept, text
            if code == 2:
                assert "plain, js-vm: Brave has no recorder" in text, text
        options = options_for(root / "unbuilt", "--case", "plain", "--reb-api", str(root / "none"))
        with contextlib.redirect_stdout(io.StringIO()) as said:
            assert frr.run(options) == 2
        assert "not built" in said.getvalue()
    finally:
        frr.Server, frr.stop_leftovers = real


def check_choice(root):
    names = [case[0] for case in frr.CASES + frr.SITE_CASES]
    assert len(set(names)) == len(names)
    assert frr.chosen(options_for(root)) == frr.CASES
    assert frr.chosen(options_for(root, "--site-shapes")) == frr.SITE_CASES
    assert [case[0] for case in frr.chosen(options_for(root, "--case", "frames", "--case", "dom"))] == ["dom", "frames"]


def check_ending(root):
    """A launcher that ignores the end action and the first signal is killed."""
    class Api:
        def action(self, body):
            assert body == {"action": "end", "confirm": True}

    stubborn = subprocess.Popen(["/bin/sh", "-c", "trap '' TERM; sleep 60"], start_new_session=True)
    time.sleep(0.3)
    # This process is the test's own child, so only waiting for it says it ended.
    real, frr.gone = frr.gone, lambda pid, seconds: wait(stubborn, min(seconds, 1))
    try:
        said = frr.end_session(Api(), stubborn.pid, 1)
    finally:
        frr.gone = real
    assert said == "the session did not end within 1 seconds, so it was stopped", said
    assert stubborn.wait(10) == -9
    assert frr.end_session(Api(), None, 1).startswith("its launcher process was not found")
    finished = subprocess.Popen(["/bin/sh", "-c", "exit 0"])
    finished.wait()
    assert frr.end_session(Api(), finished.pid, 5) is None


def wait(process, seconds):
    try:
        process.wait(seconds)
    except subprocess.TimeoutExpired:
        return False
    return True


# Names a page uses that the server does not have: ones that must fail, ones a service worker
# answers, one the page's policy refuses, and the names of an import map.
NOT_SERVED = {"missing.png", "made-up.json", "own.png", "bare", "plain", "own/module-b.js", "library", "/part",
              "kept.txt", "made.json", "streamed", "refused", "moved"}


def check_server():
    server = frr.Server()
    try:
        base = f"http://127.0.0.1:{server.server_port}"
        for _, page, _ in frr.CASES + frr.SITE_CASES:
            with frr.urlopen_local(f"{base}/first-recording/{page}") as response:
                text = response.read().decode()
            assert "<!doctype html>" in text
            for name in re.findall(r'(?:src=|fetch\(|import\(|from |src = )"([^"?#:]+)["?#]', text):
                if name in NOT_SERVED or "no-such" in name:
                    continue
                with frr.urlopen_local(urllib.parse.urljoin(f"{base}/first-recording/", name)) as response:
                    assert response.read(), (page, name)
        with frr.urlopen_local(f"{base}/first-recording/bundle.js") as response:
            assert response.read().decode() == frr.make_bundle(), "the bundle is not the same text every time"
        for name in ("switch-interpreter.js", "cursor-interpreter.wasm"):
            with frr.urlopen_local(f"{base}/dispatch-shapes/{name}") as response:
                assert response.read()
        with frr.urlopen_local(f"{base}/first-recording/data.json?seed=3") as response:
            assert len(json.load(response)["values"]) == 64
        for path in ("/first-recording/../../first-real-recording.py", "/other/answer.js", "/first-recording/"):
            try:
                frr.urlopen_local(base + path)
            except urllib.error.HTTPError as error:
                assert error.code == 404
            else:
                raise AssertionError(path)
        assert server.wait_answer("run", 0) is None
        post = urllib.request.Request(f"{base}/answer?run=run", data=b'{"fixed":1,"mixed":2}', method="POST")
        urllib.request.build_opener(urllib.request.ProxyHandler({})).open(post, timeout=10)
        assert server.wait_answer("run", 5) == {"fixed": 1, "mixed": 2}
    finally:
        server.shutdown()
        server.server_close()


def main():
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary).resolve()
        check_judging(root)
        check_replay(root)
        check_light(root)
        check_replay_tool_answers(root)
        check_run_and_report(root)
        check_choice(root)
        check_ending(root)
    check_server()
    print("first real recording: judging, reporting, ending and pages hold")


if __name__ == "__main__":
    sys.exit(main())
