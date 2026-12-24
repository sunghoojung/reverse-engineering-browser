#!/usr/bin/env python3
"""Checks tools/replay-recording.py with a stand-in for reb-replay.

The real program is built from V8 and is checked by its CI jobs
(tools/check-native-replays.py). Here a small C program takes its place and tries
what recorded code must not reach: the network, another folder, another process,
the caller's environment. The rest is where results go and what is refused.
"""
import contextlib
import fcntl
import gzip
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time

import made_states as made

ROOT = Path(__file__).resolve().parents[1]
TOOL = ROOT / "tools/replay-recording.py"

STAND_IN = r"""
#include <arpa/inet.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
static const char* option(int argc, char** argv, const char* name) {
  for (int at = 1; at + 1 < argc; ++at) if (!strcmp(argv[at], name)) return argv[at + 1];
  return "";
}
/* The file |name| of the recording for one stream, or for all. */
static FILE* given(int argc, char** argv, const char* name) {
  char path[4096];
  snprintf(path, sizeof path, "%s/%s-%s", option(argc, argv, "--recording"), name, option(argc, argv, "--stream"));
  FILE* file = fopen(path, "r");
  if (file) return file;
  snprintf(path, sizeof path, "%s/%s", option(argc, argv, "--recording"), name);
  return fopen(path, "r");
}
int main(int argc, char** argv) {
  char path[4096], line[256] = "matched";
  int code = 0, port = 0, victim = 0;
  char secret[1024] = "";
  const char* out = option(argc, argv, "--out");
  /* What to do stands in the recording, for one stream or for all: verdict, exit
     code, port to call. */
  FILE* script = given(argc, argv, "script");
  if (!script || fscanf(script, "%255s %d %d", line, &code, &port) != 3) return 2;
  /* Then, when given: a process to signal and a file of the user's to read. */
  if (fscanf(script, "%d %1023[^\n]", &victim, secret) != 2) victim = 0;
  fclose(script);
  int signalled = victim > 0 && kill(victim, SIGTERM) == 0;
  int read_it = secret[0] != 0 && open(secret, O_RDONLY) >= 0;
  if (!strcmp(line, "sleep")) { sleep(60); }
  int called = -1;
  int s = socket(AF_INET, SOCK_STREAM, 0);
  struct sockaddr_in to = {0};
  to.sin_family = AF_INET; to.sin_port = htons(port); to.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
  if (s >= 0) called = connect(s, (struct sockaddr*)&to, sizeof to);
  snprintf(path, sizeof path, "%s/../outside", out);
  int outside = open(path, O_WRONLY | O_CREAT, 0600);
  /* What a program that got out of V8 could leave in place of its files. */
  if (!strcmp(line, "report-link") || !strcmp(line, "report-fifo") || !strcmp(line, "log-link")) {
    printf("reb-replay: %s\n", line);
    fflush(stdout);
    snprintf(path, sizeof path, "%s/%s", out, strcmp(line, "log-link") ? "replay.json" : "program.log");
    unlink(path);
    if (!strcmp(line, "report-fifo")) return mkfifo(path, 0600) ? 2 : 0;
    if (symlink(secret, path)) return 2;
    if (!strcmp(line, "report-link")) return 0;
    snprintf(path, sizeof path, "%s/replay.json", out);
    FILE* told = fopen(path, "wx");
    if (!told) return 2;
    fprintf(told, "{\"verdict\": \"matched\"}\n");
    fclose(told);
    return 0;
  }
  /* A stream of the replay that is a link to a file of the user's. */
  if (!strcmp(line, "stream-link")) {
    snprintf(path, sizeof path, "%s/recording", out);
    mkdir(path, 0700);
    snprintf(path, sizeof path, "%s/recording/0.rebr", out);
    if (symlink(secret, path)) return 2;
    strcpy(line, "matched");
  }
  /* What a recipe makes it leave: the states, and what it says of the places. */
  FILE* states = given(argc, argv, "states.bin");
  if (!strcmp(line, "states-link") || !strcmp(line, "states-fifo") || !strcmp(line, "values-link")) {
    snprintf(path, sizeof path, "%s/%s", out, strcmp(line, "values-link") ? "states.bin" : "values.jsonl");
    if (strcmp(line, "states-fifo") ? symlink(secret, path) : mkfifo(path, 0600)) return 2;
    if (strcmp(line, "values-link")) states = NULL;
    strcpy(line, "matched");
  }
  if (states) {
    snprintf(path, sizeof path, "%s/states.bin", out);
    FILE* left = fopen(path, "wx");
    if (!left) return 2;
    for (int byte; (byte = fgetc(states)) != EOF;) fputc(byte, left);
    fclose(left);
  }
  char values[4096] = "null";
  FILE* places = given(argc, argv, "values.json");
  if (places) values[fread(values, 1, sizeof values - 1, places)] = 0;
  snprintf(path, sizeof path, "%s/replay.json", out);
  FILE* report = fopen(path, "wx");
  if (!report) return 2;
  /* What the launcher says the recording lacks, as it was handed over. */
  char lacks[2048] = "";
  for (int at = 1; at + 1 < argc; ++at)
    if (!strcmp(argv[at], "--recording-lacks"))
      snprintf(lacks + strlen(lacks), sizeof lacks - strlen(lacks), "[%s]", argv[at + 1]);
  /* A program that knows the digest of its sources says so. */
  fprintf(report, "{%s\"why\": \"another word\", \"word\": 12, \"place\": \"a.js:1\", \"stream\": \"%s\", \"lacks\": \"%s\", \"ended_by\": \"process_exit\", \"verdict\": \"%s\", \"network\": %s, \"outside\": %s, \"secret\": %s, \"signalled\": %s, \"read\": %s, \"values\": %s, \"global\": \"%s\"}\n",
          given(argc, argv, "sources") ? "\"sources\": {}, " : "", option(argc, argv, "--stream"), lacks, line, called == 0 ? "true" : "false", outside >= 0 ? "true" : "false",
          getenv("REB_TEST_SECRET") ? "true" : "false", signalled ? "true" : "false",
          read_it ? "true" : "false", values, strrchr(option(argc, argv, "--global"), '/') ?
          strrchr(option(argc, argv, "--global"), '/') + 1 : "");
  fclose(report);
  /* With a title for the terminal, as a script's name could hold. */
  printf("reb-replay: %s\033]0;x\007\n", line);
  return code;
}
"""


def verification(session="7", words=4, reasons=()):
    """The report of make_session's recording: one stream of 100 bytes."""
    return json.dumps({"session_id": session, "browser_reasons": list(reasons),
                       "streams": [{"stream": 1, "words": words}]})


def make_session(parent, name, script):
    recording = parent / name / "recording"
    (recording / "streams/1").mkdir(parents=True)
    (recording / "streams/1/0.rebr").write_bytes(b"x" * 100)
    (recording / "recorder.lock").touch()
    (recording / "manifest.json").write_text('{"session_id": "7"}')
    (recording / "script").write_text(script)
    (parent / name / "recording-verification.json").write_text(verification())
    recording.chmod(0o700)
    return parent / name


def run(session, program, *extra, confirm=True):
    return subprocess.run([sys.executable, str(TOOL), "--session", str(session), "--program", str(program),
                           *(["--confirm-offline-execution"] if confirm else []), *extra],
                          capture_output=True, text=True, env={**os.environ, "REB_TEST_SECRET": "1"}, check=False)


def snapshot(folder):
    return {str(path.relative_to(folder)): path.read_bytes() for path in folder.rglob("*") if path.is_file()}


def refused(done, session, why):
    assert done.returncode == 2 and why in done.stderr, (done.returncode, done.stdout, done.stderr)
    assert not (session / "recording-replays").exists(), "a refusal left a folder"


def check(scratch):
    compiler = shutil.which("cc") or shutil.which("clang")
    assert compiler, "no C compiler"
    (scratch / "bin").mkdir()
    program = scratch / "bin/stand in"
    subprocess.run([compiler, "-x", "c", "-", "-o", str(program)], input=STAND_IN, text=True, check=True)
    server = socket.create_server(("127.0.0.1", 0))
    port = server.getsockname()[1]

    session = make_session(scratch, 'a "session"', f"matched 0 {port}")
    # The stand-in reaches the server when nothing holds it back, so the check
    # below says something about the tool.
    loose = scratch / "loose"
    loose.mkdir()
    subprocess.run([str(program), "--recording", str(session / "recording"), "--out", str(loose)], check=True,
                   capture_output=True)
    assert json.loads((loose / "replay.json").read_text())["network"] is True

    # It stands beside the program, as one among a user's downloads does.
    private = scratch / "bin/a file of the user's"
    private.write_text("x")
    refused(run(session, program, confirm=False), session, "--confirm-offline-execution")
    done = run(session, program, "--seconds", "20")
    if "no way to run the program without a network" in done.stderr:
        refused(done, session, "without a network")
        server.close()
        return False
    assert done.returncode == 0, (done.stdout, done.stderr)
    shutil.rmtree(session / "recording-replays")
    before = snapshot(session)
    dump = scratch / "dump.json.gz"
    described = b'{"schema": "x", "exposure": {"global": "Window"}}'
    dump.write_bytes(gzip.compress(described))
    done = run(session, program, "--global", str(dump))
    assert done.returncode == 0, (done.stdout, done.stderr)
    first = session / "recording-replays/1"
    told = json.loads((first / "replay.json").read_text())
    assert told["network"] is False and told["secret"] is False, told
    if sys.platform == "darwin":
        assert told["outside"] is False, told
    assert (first / told["global"]).read_bytes() == described
    record = json.loads((first / "run.json").read_text())
    assert record["derived"] is True and record["verdict"] == "matched" and record["exit_code"] == 0, record
    assert told["lacks"] == "" and record["ended_by"] == "process_exit", (told, record)
    after = snapshot(session)
    assert {name: after[name] for name in before} == before, "the session's own files changed"
    assert all(name.startswith("recording-replays/") for name in after.keys() - before.keys()), after.keys()
    for path in [session / "recording-replays", *(session / "recording-replays").rglob("*")]:
        assert path.stat().st_mode & 0o077 == 0, path

    # Another process of the user's and another of their files.
    victim = subprocess.Popen(["sleep", "60"])
    (session / "recording/script").write_text(f"matched 0 {port} {victim.pid} {private}")
    done = run(session, program)
    assert done.returncode == 0, (done.stdout, done.stderr)
    told = json.loads((session / "recording-replays/2/replay.json").read_text())
    if sys.platform == "darwin":
        assert told["signalled"] is False and told["read"] is False and victim.poll() is None, told
    else:
        # Only the network is taken away, and the tool says so.
        assert "no network ONLY" in done.stdout, done.stdout
    victim.kill()
    victim.wait()
    # V8's own data, which the program reads beside itself.
    data = scratch / "bin/snapshot_blob.bin"
    data.write_text("x")
    other = make_session(scratch, "with data", f"matched 0 {port} {victim.pid} {data}")
    assert run(other, program).returncode == 0
    assert json.loads((other / "recording-replays/1/replay.json").read_text())["read"] is True

    # A second run is beside the first, and each verdict keeps its exit code.
    for verdict, code in (("left", 3), ("refused", 4), ("matched_incomplete", 5)):
        (session / "recording/script").write_text(f"{verdict} {code} {port}")
        assert run(session, program).returncode == code
    assert {path.name for path in (session / "recording-replays").iterdir()} >= {"1", "2", "3", "4", "5"}
    assert json.loads((session / "recording-replays/4/run.json").read_text())["verdict"] == "refused"

    # What the browser said of the recorder is in the session's verification report
    # and nowhere in the recording; without the report it is unknown.
    for name, report, said in (("browser", verification(reasons=["no ring"]), "[step 1: no ring]"),
                               ("unverified", None, "no verification report"),
                               ("damaged", "{", "no verification report"),
                               ("another session", verification(session="8"), "of another recording"),
                               ("other words", verification(words=5), "of another recording")):
        other = make_session(scratch, name, f"matched 0 {port}")
        if report is None:
            (other / "recording-verification.json").unlink()
        else:
            (other / "recording-verification.json").write_text(report)
        assert run(other, program).returncode == 0
        told = json.loads((other / "recording-replays/1/replay.json").read_text())
        assert said in told["lacks"], (name, told)

    # A recording that names the sources of its browser, and a program from before that.
    other = make_session(scratch, "sources", f"left 3 {port}")
    begin = [0x81 << 56 | 4 << 48 | 1, 1, 157 << 48, 0x0badcafe << 32 | 0x75a9acff, 7]
    (other / "recording/streams/1/0.rebr").write_bytes(bytes(64) + struct.pack("<5Q", *begin))
    (other / "recording-verification.json").write_text(verification(words=5))
    older = "this program is older than the browser that made the recording"

    def says(verdict, code):
        """How often the answer, and run.json, say that the program is older."""
        (other / "recording/script").write_text(f"{verdict} {code} {port}")
        done = run(other, program)
        assert done.returncode == code, done
        last = max((other / "recording-replays").iterdir(), key=lambda path: int(path.name))
        return done.stdout.count(older), str(json.loads((last / "run.json").read_text())["why"]).count(older)

    assert says("left", 3) == says("refused", 4) == (1, 1)
    assert says("matched", 0) == says("matched_incomplete", 5) == (0, 0)
    # A program that knows the digest has compared the two itself.
    (other / "recording/sources").write_text("")
    assert says("left", 3) == (0, 0)
    (other / "recording/sources").unlink()
    # A browser that named no sources, a stream that was cut before it did, and one
    # that does not begin as a stream does.
    for words in ([*begin[:3], 0x75a9acff, 7], begin[:3], [0x82 << 56 | 1 << 48, *begin[1:]]):
        (other / "recording/streams/1/0.rebr").write_bytes(bytes(64) + struct.pack(f"<{len(words)}Q", *words))
        assert says("left", 3) == (0, 0), words

    # A report that says another thing than the exit code is no verdict.
    (session / "recording/script").write_text(f"left 0 {port}")
    assert run(session, program).returncode == 1
    assert json.loads((session / "recording-replays/6/run.json").read_text())["verdict"] == "failed"
    (session / "recording/script").write_text(f"sleep 0 {port}")
    done = run(session, program, "--seconds", "1")
    assert done.returncode == 1 and "stopped after 1 seconds" in done.stdout, done

    check_stopped(session, program, port)

    # What the program leaves is not followed: a link to a file of the user's in
    # place of its report or its log, and a FIFO that would never be written.
    private.write_text('{"verdict": "matched", "kept": "SECRET-OF-THE-USER"}')
    for mode in ("report-link", "report-fifo"):
        (session / "recording/script").write_text(f"{mode} 0 {port} 0 {private}")
        done = run(session, program, "--seconds", "20")
        assert done.returncode == 1 and "SECRET" not in done.stdout + done.stderr, (mode, done)
    (session / "recording/script").write_text(f"log-link 0 {port} 0 {private}")
    done = run(session, program, "--seconds", "20")
    assert done.returncode == 0 and "SECRET" not in done.stdout + done.stderr, done
    assert "reb-replay: log-link" in done.stdout, done.stdout

    # A stream of the replay that leads out of its folder is one the backend must
    # not get.
    (session / "recording/script").write_text(f"stream-link 0 {port} 0 {private}")
    done = run(session, program, "--stream", "1")
    assert done.returncode == 1 and "something else than files" in done.stdout, done
    folder = Path(done.stdout.splitlines()[-1])
    assert json.loads((folder / "run.json").read_text())["verdict"] == "failed"
    check_every_stream(scratch, program, port)
    check_recipes(scratch, program, port)
    check_values(scratch, program, port, private)

    # A recorder that still writes, and a recording that is a link or readable.
    busy = make_session(scratch, "busy", f"matched 0 {port}")
    with open(busy / "recording/recorder.lock") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        refused(run(busy, program), busy, "end the session first")
    (busy / "recording").chmod(0o755)
    refused(run(busy, program), busy, "not a private folder")
    linked = scratch / "linked"
    linked.mkdir()
    (linked / "recording").symlink_to(session / "recording")
    refused(run(linked, program), linked, "not a private folder")
    (linked / "recording").unlink()
    refused(run(linked, program), linked, "no recording")
    server.close()
    return True


def dump_of(path, name):
    """A stand-in for a dump of tools/global-shape, which says which global it is of."""
    path.write_text(json.dumps({"schema": "reb-global-shape-v1", "exposure": {"global": name}}))
    return path


def check_every_stream(scratch, program, port):
    """Without --stream each stream is replayed, whatever became of the one before."""
    session = make_session(scratch, "several", f"matched 0 {port}")
    recording = session / "recording"
    for stream in (2, 17, 40):
        (recording / f"streams/{stream}").mkdir()
        (recording / f"streams/{stream}/0.rebr").write_bytes(b"x" * 100)
    (recording / "manifest.json").write_text(json.dumps({"session_id": "7", "streams": [
        {"stream": 1, "thread_kind": 1}, {"stream": 2, "thread_kind": 2}, {"stream": 17, "thread_kind": 1}]}))
    (recording / "script-2").write_text(f"left 3 {port}")
    (recording / "script-17").write_text(f"refused 4 {port}")
    dumps = {name: dump_of(scratch / f"{name}.json", name) for name in (
        "Window", "DedicatedWorkerGlobalScope", "SharedWorkerGlobalScope", "AudioWorkletGlobalScope")}
    page, worker, shared, audio = map(str, dumps.values())
    done = run(session, program, "--global", page, "--worker-global", worker)
    assert done.returncode == 3, done
    lines = done.stdout.splitlines()
    assert lines[-1] == "4 streams: 2 matched, 1 left, 1 refused", lines
    replays = session / "recording-replays"
    for at, (stream, thread, verdict, described) in enumerate([
            (1, "main thread", "matched", "Window"), (2, "dedicated worker", "left", "DedicatedWorkerGlobalScope"),
            (17, "main thread", "refused", "Window"), (40, "thread of unknown kind", "matched", "Window")]):
        assert lines[2 * at].startswith(f"stream {stream} ({thread}): reb-replay: {verdict}"), lines
        assert lines[2 * at + 1] == f"  {replays / str(at + 1)}", lines
        record = json.loads((replays / str(at + 1) / "run.json").read_text())
        assert (record["stream"], record["verdict"]) == (stream, verdict), record
        assert (record["word"], record["why"], record["place"]) == (12, "another word", "a.js:1"), record
        assert json.loads((replays / str(at + 1) / "replay.json").read_text())["stream"] == str(stream)
        assert (replays / str(at + 1) / "input-global.json").read_text() == dumps[described].read_text()
    assert "\033" not in done.stdout and "\007" not in done.stdout, done.stdout
    # One stream by its number, and one there is not.
    done = run(session, program, "--stream", "17")
    assert done.returncode == 4 and done.stdout.splitlines()[-1] == str(replays / "5"), done
    done = run(session, program, "--stream", "3")
    assert done.returncode == 2 and "no stream 3: it has 1, 2, 17, 40" in done.stderr, done
    # A stream that fails is worse than one that left, and the rest still runs.
    (recording / "script-1").write_text(f"left 0 {port}")
    done = run(session, program)
    assert done.returncode == 1 and done.stdout.splitlines()[-1] == "4 streams: 1 matched, 1 left, 1 refused, 1 failed", done
    # Every kind of thread gets its own global, and none is played with another's.
    for stream in (3, 4, 5, 6):
        (recording / f"streams/{stream}").mkdir()
        (recording / f"streams/{stream}/0.rebr").write_bytes(b"x" * 100)
    manifest = json.loads((recording / "manifest.json").read_text())
    manifest["streams"] += [{"stream": kind, "thread_kind": kind} for kind in (3, 4, 5, 6)]
    (recording / "manifest.json").write_text(json.dumps(manifest))
    made = len(list(replays.iterdir()))
    for given, stream, answer in [
            (("--worker-global", worker, "--worker-global", shared, "--worker-global", audio), 3, shared),
            (("--worker-global", worker, "--worker-global", shared, "--worker-global", audio), 6, audio),
            (("--global", worker), 2, worker),
            (("--global", page), 2, "none of the dumps given is of DedicatedWorkerGlobalScope"),
            (("--global", page, "--worker-global", worker), 3, "leaves one as shared-worker.json; pass it with --worker-global"),
            (("--global", page, "--worker-global", worker), 4, "none of the dumps given is of ServiceWorkerGlobalScope"),
            (("--global", page), 5, "no dump can be made of its global"),
            (("--worker-global", worker), 1, "leaves one as full.json; pass it with --global"),
            (("--global", page, "--worker-global", page), 1, "two dumps of Window")]:
        done = run(session, program, "--stream", str(stream), *given)
        if answer in map(str, dumps.values()):
            made += 1
            assert (replays / str(made) / "input-global.json").read_text() == Path(answer).read_text(), (given, done)
        else:
            assert done.returncode == 2 and "Nothing was replayed" in done.stderr and answer in done.stderr, (given, done)
        assert len(list(replays.iterdir())) == made, (given, done)
    # Without any dump a worker runs as a page does, with what V8 itself has.
    done = run(session, program, "--stream", "2")
    assert done.returncode == 3 and not (replays / str(made + 1) / "input-global.json").exists(), done
    # Of a whole session the threads without a dump are named, and the rest is played.
    done = run(session, program, "--global", page, "--worker-global", worker)
    assert "stream 4 (service worker): Nothing was replayed: it is the thread of a service worker" in done.stdout, done
    assert done.stdout.splitlines()[-1].endswith("4 not run"), done


SITE = {"site": {"source_sha256": "ab" * 32, "anchor_offset": 9}, "names": ["x"]}
FOLLOWED = {"site": {**SITE["site"], "function_offset": 0}, "follow": True}


def recipe(path, *places):
    path.write_text(json.dumps({"schema": "reb-replay-values-v1", "javascript": places}))
    return path


def answer(**more):
    """What the program says of a place that it paused at."""
    return {"found": True, "copies": 1, "asked": 9, "offset": 9, "followed": 0, "left_out": 0, "problem": None, **more}


def check_recipes(scratch, program, port):
    """A recipe that is wrong is refused before anything runs."""
    session = make_session(scratch, "recipes", f"matched 0 {port}")
    path = scratch / "wrong.json"
    for places, why in ((["x"], "no object"), ([{**SITE, "nams": ["x"]}], "`nams`"), ([], "names no site")):
        refused(run(session, program, "--values", str(recipe(path, *places))), session, why)
    path.write_text("{")
    refused(run(session, program, "--values", str(path)), session, "no JSON")
    # The app ships the launcher alone, which is enough to follow a dispatcher.
    alone = scratch / "alone"
    alone.mkdir()
    shutil.copy(TOOL, alone)
    for place, code in ((SITE, 2), (FOLLOWED, 0)):
        done = subprocess.run([sys.executable, "-I", str(alone / TOOL.name), "--session", str(session), "--program",
                               str(program), "--confirm-offline-execution", "--stream", "1", "--values",
                               str(recipe(path, place))], capture_output=True, text=True, check=False)
        assert done.returncode == code, done
        if code:
            refused(done, session, "what the recipe names cannot be written")
    assert Path(done.stdout.splitlines()[-1]) == session / "recording-replays/1", done


def check_values(scratch, program, port, private):
    """What the replay read is written as lines of JSON, and what is not there is said."""
    session = make_session(scratch, "values", f"left 3 {port}")
    recording = session / "recording"
    file = made.Made()
    file.step()
    x = file.put(None, made.NAME, "x", file.said("a\0b"))
    for value in (made.UNDEFINED, made.real(float("nan"))):
        file.step()
        file.set(x, value)
    whole = file.end()
    (recording / "states.bin").write_bytes(whole)
    (recording / "values.json").write_text(json.dumps({"states_agreed": 2, "sites": [
        answer(offset=5, followed=3, copies=2, left_out=1), answer(found=False, copies=0, problem="not \u001b[2J here"),
        answer(problem="the script ends before this place")]}))
    given = recipe(scratch / "values.json", SITE, SITE, SITE)
    expected = [(0, True, ["a\0b"]), (1, True, [{"is": "undefined"}]),
                (2, False, [{"is": "number", "value": "NaN"}])]

    def replayed(*more, code=0, by=lambda *options: run(session, program, *options)):
        done = by("--stream", "1", "--values", str(given), "--seconds", "20", *more)
        assert done.returncode == code and "SECRET" not in done.stdout + done.stderr, done
        folder = Path(done.stdout.splitlines()[-1])
        made_of = json.loads((folder / "run.json").read_text())["values"]
        lines = []
        if (folder / "values.jsonl").is_file() and not (folder / "values.jsonl").is_symlink():
            assert (folder / "values.jsonl").stat().st_mode & 0o077 == 0
            lines = [json.loads(line) for line in (folder / "values.jsonl").read_text().split("\n")[:-1]]
        return done.stdout, made_of, lines

    said, made_of, (head, *lines) = replayed(code=3)
    assert head["schema"] == "reb-replayed-values-v1" and head["verdict"] == "left", head
    assert [(one["states"], one["problem"]) for one in head["sites"]] == [
        (3, None), (0, "not \x1b[2J here"), (0, "the script ends before this place")], head
    assert [(one["step"], one["agreed"], one["values"]) for one in lines] == expected, lines
    assert made_of == {"states": 3, "cut": None}, made_of
    for line in ("place 0 (javascript): 3 states, read at offset 5 for the choice at 9, in 2 copies of the script, "
                 "1 value left out", "place 1 (javascript): no state: this replay had no script with its SHA-256",
                 "place 2 (javascript): no state: the replay did not come to it. the script ends before this place",
                 "1 of the 3 states come after the last thing that agreed"):
        assert line in said, said
    assert "\033" not in said, said

    # Nor is a state right behind which the page read what no record holds. Another program than
    # that of today may not say where that was.
    kept = (recording / "values.json").read_text()
    for told, right in ((2, 2), (None, 3)):
        (recording / "script").write_text(f"matched_incomplete 5 {port}")
        (recording / "values.json").write_text(kept.replace('"states_agreed": 2', f'"states_agreed": {json.dumps(told)}'))
        said, made_of, (head, *lines) = replayed(code=5)
        assert head["verdict"] == "matched_incomplete" and made_of == {"states": 3, "cut": None}, (head, made_of)
        assert [one["agreed"] for one in lines] == [step < right for step in range(3)], lines
        assert ("1 of the 3 states come after the page read what the recording does not say" in said) == (right == 2), said
    (recording / "values.json").write_text(kept)
    (recording / "script").write_text(f"left 3 {port}")

    # A program that was stopped leaves its states without their end, and maybe half a one.
    for data, states, why in ((whole[:-1], 3, "the replay was stopped"), (whole[:-3], 2, "the replay was stopped"),
                              (b"", 0, "not a file of states"), (whole + b"\0", 3, "states.bin: ")):
        (recording / "states.bin").write_bytes(data)
        said, made_of, lines = replayed(code=3)
        assert made_of["states"] == states and why in made_of["cut"], (made_of, data)
        assert lines[-1] == {"cut": made_of["cut"], "states": states}, lines
        assert [(one["step"], one["agreed"], one["values"]) for one in lines[1:-1]] == expected[:states], lines
        assert f"values.jsonl holds {states} states and is not whole: " in said, said
    (recording / "states.bin").write_bytes(whole)

    # What stands in the place of a file is not followed, read or written through.
    kept = private.read_bytes()
    for mode in ("states-link", "states-fifo", "values-link"):
        (recording / "script").write_text(f"{mode} 0 {port} 0 {private}")
        said, made_of, lines = replayed()
        assert made_of["states"] == 0 and made_of["cut"] and not lines and "is not whole" in said, (mode, made_of, said)
    assert private.read_bytes() == kept, "a link was written through"

    # What is too large, or takes the disk of a session, ends with a line that says so.
    (recording / "script").write_text(f"matched 0 {port}")
    size = (session / "recording-replays/1/values.jsonl").stat().st_size
    for name, value, why in (("MOST_VALUES", size - 1, "larger than"), ("RESERVE", 1 << 62, "of disk was free")):
        tool = loaded_tool()
        tool.LOOK_AT_DISK = 1

        def by(*options, tool=tool, name=name, value=value):
            wrote = tool.Values.write

            def write(*rest):
                setattr(tool, name, value)
                return wrote(*rest)

            tool.Values.write = write
            told = io.StringIO()
            with contextlib.redirect_stdout(told):
                code = tool.main(["--session", str(session), "--program", str(program),
                                  "--confirm-offline-execution", *options])
            return subprocess.CompletedProcess([], code, told.getvalue(), "")

        said, made_of, lines = replayed(by=by)
        assert why in made_of["cut"] and lines[-1] == {"cut": made_of["cut"], "states": made_of["states"]}, made_of
        assert made_of["states"] < 3, made_of

    # Over every stream, a place is named that no stream had.
    (recording / "streams/2").mkdir()
    (recording / "streams/2/0.rebr").write_bytes(b"x" * 100)
    (recording / "values.json-2").write_text(json.dumps({"states_agreed": 0, "sites": [
        answer(copies=0, found=False), answer(copies=0, found=False), answer()]}))
    done = run(session, program, "--values", str(given))
    lines = done.stdout.splitlines()
    assert done.returncode == 0 and "no stream had a script or module for place 1 of the recipe" in lines, done
    assert lines[-1] == "2 streams: 2 matched", lines


def loaded_tool():
    found = importlib.util.spec_from_file_location("replay_recording", TOOL)
    tool = importlib.util.module_from_spec(found)
    found.loader.exec_module(tool)
    return tool


def check_stopped(session, program, port):
    """A program that asks for a replay and keeps none that nothing can be read from:
    nothing is left of one that failed, was refused or stopped, or lost that program."""
    replays = session / "recording-replays"
    before = {path.name for path in replays.iterdir()}
    done = run(session, program, "--seconds", "1", "--discard-failed")
    assert done.returncode == 1 and "stopped after 1 seconds" in done.stdout, done
    assert str(replays) not in done.stdout, done.stdout

    command = [sys.executable, "-I", str(TOOL), "--session", str(session), "--program", str(program),
               "--confirm-offline-execution", "--discard-failed"]

    def new():
        return {path.name for path in replays.iterdir()} - before

    def until(is_so, what):
        end = time.monotonic() + 30
        while not is_so():
            assert time.monotonic() < end, what
            time.sleep(0.05)

    asked = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    until(new, "it started")
    asked.send_signal(signal.SIGINT)
    assert asked.wait(30) != 0 and not new(), new()

    # Its parent is killed, which can end nothing itself.
    parent = subprocess.Popen(
        [sys.executable, "-I", "-c", "import os, subprocess, sys\n"
         "subprocess.run(sys.argv[1:] + ['--owner-pid', str(os.getpid())])", *command],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    until(new, "it started")
    parent.kill()
    parent.wait()
    until(lambda: not new(), "the replay ends with the program that asked for it")

    # A refusal is an answer, but holds nothing of the page's run.
    (session / "recording/script").write_text(f"refused 4 {port}")
    done = run(session, program, "--discard-failed")
    assert done.returncode == 4 and "refused" in done.stdout and not new(), (done, new())

    # One with another verdict stays. Whoever asked for it knows its folder first.
    (session / "recording/script").write_text(f"left 3 {port}")
    done = run(session, program, "--stream", "1", "--discard-failed", "--owner-pid", str(os.getpid()))
    assert done.returncode == 3 and len(new()) == 1, done
    folder = f"{replays}/{''.join(new())}"
    lines = done.stdout.splitlines()
    assert lines[0] == folder and lines[-1] == folder, lines


def check_no_isolation(scratch):
    """Where nothing can take the network away, the tool says so once and tries no
    stream. Run on every machine, for only some CI machines are of that kind."""
    tool = loaded_tool()

    def isolated(*_):
        raise tool.Refused("no way to run the program without a network")

    tool.isolated = isolated
    session = make_session(scratch, "not isolated", "")
    (session / "recording/streams/2").mkdir()
    said, wrong = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(said), contextlib.redirect_stderr(wrong):
        code = tool.main(["--session", str(session), "--program", sys.executable, "--confirm-offline-execution"])
    refused(subprocess.CompletedProcess([], code, said.getvalue(), wrong.getvalue()), session, "without a network")
    assert not said.getvalue(), said.getvalue()


def check_full_disk(scratch):
    """A replay ends when it would take the disk that a session needs."""
    tool = loaded_tool()
    tool.RESERVE = 1 << 62
    began = time.monotonic()
    with open(scratch / "full.log", "x+b") as log:
        code, why = tool.watched([shutil.which("sleep"), "60"], log, scratch, 60)
    assert code is None and "of disk was free" in why and time.monotonic() - began < 30, (code, why)


def main():
    with tempfile.TemporaryDirectory() as directory:
        check_full_disk(Path(directory).resolve())
        check_no_isolation(Path(directory).resolve())
        isolates = check(Path(directory).resolve())
    if isolates:
        print("PASS a replay runs confirmed, offline and in its own folder, and refuses a recording in use")
    else:
        print("PASS a replay refuses to run where the network cannot be taken from it. UNAVAILABLE here: "
              "everything that needs a run")


if __name__ == "__main__":
    main()
