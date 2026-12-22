#!/usr/bin/env python3
"""Replays one thread of a session's complete recording, offline, with reb-replay.

  tools/replay-recording.py --session <session folder> --program <reb-replay> \\
      --confirm-offline-execution [--stream N] [--global DUMP.json[.gz]] \\
      [--values RECIPE.json] [--v8-flags FLAGS] [--seconds N]

It runs the page's recorded code again, so it asks for that confirmation each
time, and SAFETY.md says when it may be used. The program runs without a network
and, on macOS, reads and writes only what it needs; on Linux only the network is
taken away. Where the network cannot be taken away nothing runs.

Every run gets a new folder, <session>/recording-replays/<number>/, beside the
recording and never in it. Its run.json says that a replay made the folder.
Nothing reads it back into the captured evidence, evidence packages leave it out,
and `capture clear` removes it with the recording.

The exit code is the program's: 0 matched, 3 left the recording, 4 refused,
5 matched what a recording that is not whole holds, 2 could not start, and 1
when the program failed or ran out of time.
"""
import argparse
import contextlib
import fcntl
import gzip
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import time

FOLDER = "recording-replays"
LOCK = "recorder.lock"
VERDICTS = {0: "matched", 3: "left", 4: "refused", 5: "matched_incomplete"}
CANNOT_START = 2
FAILED = 1
MIB = 1 << 20
# A replay's stream is as long as the recording. The rest is the artifact
# receiver's reserve, so that a replay never takes the disk a session needs.
RESERVE = 4096 * MIB
# The largest dump of a browser's global is under 6 MiB.
MOST_REPORT = 16 * 1024 * 1024
MOST_LOG = 1024 * 1024
MOST_INPUT = 64 * MIB
ENDINGS = ("stream_end", "process_exit", "neither")
# Enough for every reason reb-recording-verify has for what the browser said.
MOST_REASONS = 8
MOST_REASON = 300


class Refused(Exception):
    """A reason why nothing was run."""


def private_folder(path, what):
    try:
        found = os.lstat(path)
    except FileNotFoundError:
        raise Refused(f"{path} does not exist, so there is no {what}") from None
    if not stat.S_ISDIR(found.st_mode) or found.st_uid != os.geteuid() or found.st_mode & 0o077:
        raise Refused(f"{path} is not a private folder of this user")


@contextlib.contextmanager
def held(recording):
    """Keeps a clear from removing the recording while it is read.

    A recorder that still runs holds the same lock for itself."""
    try:
        descriptor = os.open(recording / LOCK, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
    except FileNotFoundError:
        raise Refused(f"{recording} has no {LOCK}, so no recorder made it") from None
    except OSError as error:
        raise Refused(f"{recording / LOCK}: {error.strerror}") from None
    try:
        try:
            fcntl.flock(descriptor, fcntl.LOCK_SH | fcntl.LOCK_NB)
        except BlockingIOError:
            raise Refused("the recording is still being written or is being cleared; end the session first") from None
        yield
    finally:
        os.close(descriptor)


def quoted(path):
    text = str(path)
    if any(ord(letter) < 32 for letter in text):
        raise Refused(f"{text!r} cannot be named in a sandbox profile")
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def rules(kind, paths):
    return "".join(f"({kind} {quoted(path)})" for path in paths)


def darwin_profile(program, recording, out):
    """A sandbox that denies everything a replay does not need.

    The program may read itself and what lies beside it, the recording and its own
    folder, and the system's libraries. It may write its own folder, signal
    itself, and nothing else: no network, no other process, no other file."""
    home = Path.home().resolve()
    if home.is_relative_to(program.parent):
        raise Refused(f"{program.parent} holds the home folder, which the program would then read; "
                      "put the program in a folder of its own")
    readable = [program.parent, recording, out]
    ancestors = sorted({str(parent) for path in readable for parent in path.parents})
    system = rules("subpath", ["/usr/lib", "/System"])
    return (f"(version 1)(deny default)"
            f"(allow process-exec (literal {quoted(program)}))"
            f"(allow file-read* {rules('literal', ['/', '/dev/null', '/dev/random', '/dev/urandom'])}{system})"
            # The data volume is also reachable under /System.
            f"(deny file-read* {rules('subpath', ['/System/Volumes/Data'])})"
            f"(allow file-read* {rules('subpath', readable)})"
            f"(allow file-read-metadata {rules('literal', ancestors)})"
            f"(allow file-map-executable (literal {quoted(program)}){system})"
            f"(allow file-write* (subpath {quoted(out)})(literal \"/dev/null\"))"
            "(allow sysctl-read)(allow signal (target self))")


def isolated(command, recording, out):
    """The command, cut off from what it does not need, and what that covers."""
    if sys.platform == "darwin" and Path("/usr/bin/sandbox-exec").exists():
        profile = darwin_profile(Path(command[0]), recording, out)
        return (["/usr/bin/sandbox-exec", "-p", profile, *command],
                "sandbox-exec: no network; reads its own folders and the system's libraries; "
                "writes its own folder; signals itself only")
    if sys.platform.startswith("linux") and shutil.which("unshare"):
        prefix = ["unshare", "--user", "--map-root-user", "--net"]
        if subprocess.run([*prefix, "true"], capture_output=True, check=False).returncode == 0:
            return ([*prefix, *command],
                    "unshare: no network ONLY. The program can read, write and signal whatever this user can")
    raise Refused("this machine has no way to run the program without a network (sandbox-exec or unshare)")


def digest(path):
    with open(path, "rb") as file:
        return hashlib.sha256(file.read()).hexdigest()


def input_bytes(path):
    """A small input file, unpacked."""
    with (gzip.open if path.suffix == ".gz" else open)(path, "rb") as file:
        data = file.read(MOST_INPUT + 1)
    if len(data) > MOST_INPUT:
        raise Refused(f"{path} is larger than {MOST_INPUT // MIB} MiB")
    return data


def new_folder(replays):
    replays.mkdir(mode=0o700, exist_ok=True)
    private_folder(replays, "place for a replay")
    number = max((int(entry.name) for entry in replays.iterdir() if entry.name.isdecimal()), default=0) + 1
    while True:
        try:
            (replays / str(number)).mkdir(mode=0o700)
            return replays / str(number)
        except FileExistsError:
            number += 1


def write_new(path, data, folder=None):
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
    with open(os.open(path, flags, 0o600, dir_fd=folder), "wb") as file:
        file.write(data)


# What the program left in its folder is its word, not ours: recorded code that
# got out of V8 could put a link to a file the sandbox keeps from it, or a FIFO,
# where a file is expected. Nothing is followed or waited for.
def left_behind(folder, name):
    """A regular file of the run's folder, given as its descriptor."""
    descriptor = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=folder)
    with open(descriptor, "rb") as file:
        if not stat.S_ISREG(os.fstat(descriptor).st_mode):
            raise OSError(f"{name} is no regular file")
        data = file.read(MOST_REPORT + 1)
    if len(data) > MOST_REPORT:
        raise OSError(f"{name} is larger than {MOST_REPORT // MIB} MiB")
    return data


def tail(log, most):
    """The end of the log, read from the descriptor it was written through."""
    log.seek(max(os.fstat(log.fileno()).st_size - most, 0))
    return log.read(most).decode(errors="replace").strip()


def recorded_bytes(recording):
    return sum(path.stat().st_size for path in (recording / "streams").glob("*/*.rebr"))


def stored_words(recording):
    """The words of each stream as its chunk files hold them, 64 bytes of header each."""
    words = {}
    for chunk in (recording / "streams").glob("*/*.rebr"):
        words[chunk.parent.name] = words.get(chunk.parent.name, 0) + max(chunk.stat().st_size - 64, 0) // 8
    return words


def browser_reasons(session):
    """What the browser said of its dealings with the recorder, as the end of the
    session's verification kept it: step 1 of "Complete" in the protocol asks for
    it, and the recording's folder does not hold it. A report of another session,
    or of other words than are stored, says nothing about this recording."""
    recording = session / "recording"
    try:
        with open(session / "recording-verification.json", "rb") as file:
            report = json.loads(file.read(MOST_REPORT))
        said = report["browser_reasons"]
        if not isinstance(said, list):
            raise ValueError
        checked = {str(stream["stream"]): stream["words"] for stream in report["streams"]}
        with open(recording / "manifest.json", "rb") as file:
            made_by = json.loads(file.read(MOST_INPUT))["session_id"]
        if report["session_id"] != made_by or checked != stored_words(recording):
            return ["step 1: the session's verification report is of another recording, "
                    "so what the browser said of the recorder is unknown"]
    except (OSError, ValueError, KeyError, TypeError, RecursionError):
        return ["step 1: the session has no verification report to say how the browser fared with the recorder"]
    return [f"step 1: {str(reason)[:MOST_REASON]}" for reason in said[:MOST_REASONS]]


def replay(options):
    session = options.session.resolve()
    program = options.program.resolve()
    if not program.is_file() or not os.access(program, os.X_OK):
        raise Refused(f"{program} is no program")
    recording = session / "recording"
    private_folder(recording, "complete recording in this session")
    inputs = {}
    for name in ("global", "values"):
        path = getattr(options, name)
        if path is not None:
            inputs[name] = input_bytes(path)
    with held(recording):
        needed = recorded_bytes(recording) + RESERVE
        if shutil.disk_usage(session).free < needed:
            raise Refused(f"a replay needs {needed // MIB} MiB of free disk, its reserve included")
        # Asked for once before a folder is made, so that a refusal leaves none.
        isolated([str(program)], recording, session)
        folder = new_folder(session / FOLDER)
        command = [str(program), "--recording", str(recording), "--out", str(folder),
                   "--isolated-by-launcher", "yes"]
        if options.stream is not None:
            command += ["--stream", str(options.stream)]
        for name, data in inputs.items():
            path = folder / f"input-{name}.json"
            write_new(path, data)
            command += [f"--{name}", str(path)]
        if options.v8_flags:
            command += ["--v8-flags", options.v8_flags]
        for reason in browser_reasons(session):
            command += ["--recording-lacks", reason]
        run, isolation = isolated(command, recording, folder)
        began = time.time()
        problem = None
        # The folder is held from before the program runs, so that what is read
        # and written afterwards stays in it whatever the program does to its name.
        held_folder = os.open(folder, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        with open(folder / "program.log", "x+b") as log:
            try:
                # The page's own code is what runs, so it gets nothing of this
                # process: no variable, no input, no open file.
                code = subprocess.run(run, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT,
                                      env={"PATH": "/usr/bin:/bin"}, cwd=folder, timeout=options.seconds,
                                      check=False).returncode
            except subprocess.TimeoutExpired:
                code, problem = None, f"stopped after {options.seconds} seconds"
            said = tail(log, MOST_LOG)
        verdict = VERDICTS.get(code)
        ended_by = None
        if verdict is not None:
            try:
                report = json.loads(left_behind(held_folder, "replay.json"))
                told = report["verdict"]
                ended_by = report.get("ended_by")
                ended_by = ended_by if ended_by in ENDINGS else None
            except (OSError, ValueError, KeyError, TypeError, RecursionError):
                told = None
            if told != verdict:
                verdict, problem = None, "the program's report and its exit code are not the same answer"
        elif problem is None:
            problem = f"the program ended with {code}: {said[-2000:]}"
        manifest = recording / "manifest.json"
        write_new("run.json", (json.dumps({
            "schema": "reb-recording-replay-run-v1",
            "derived": True,
            "produced_by": "a replay of this session's recording; nothing here was captured from a page",
            "verdict": verdict or "failed",
            "problem": problem,
            "ended_by": ended_by,
            "exit_code": code,
            "stream": options.stream,
            "began": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(began)),
            "seconds": round(time.time() - began, 1),
            "isolation": isolation,
            "program": {"sha256": digest(program)},
            "recording_manifest_sha256": digest(manifest) if manifest.is_file() else None,
            "inputs": {name: {"sha256": hashlib.sha256(data).hexdigest()} for name, data in inputs.items()},
            "v8_flags": options.v8_flags,
        }, indent=1) + "\n").encode(), held_folder)
        os.close(held_folder)
    if verdict is None:
        print(f"The replay failed: {problem}\n{folder}")
        return CANNOT_START if code == CANNOT_START else FAILED
    print(f"{said}\nisolation: {isolation}\n{folder}")
    return code


def positive(text):
    number = int(text)
    if number <= 0:
        raise argparse.ArgumentTypeError("must be above 0")
    return number


def main(arguments=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--session", type=Path, required=True)
    parser.add_argument("--program", type=Path, required=True)
    parser.add_argument("--confirm-offline-execution", action="store_true")
    parser.add_argument("--stream", type=positive)
    parser.add_argument("--global", type=Path)
    parser.add_argument("--values", type=Path)
    parser.add_argument("--v8-flags")
    parser.add_argument("--seconds", type=positive, default=3600)
    options = parser.parse_args(arguments)
    os.umask(0o077)
    try:
        if not options.confirm_offline_execution:
            raise Refused("a replay runs the page's recorded code again on this machine. Pass "
                          "--confirm-offline-execution when the session's authorization covers that")
        return replay(options)
    except (Refused, OSError, EOFError) as why:
        print(f"Nothing was replayed: {why}", file=sys.stderr)
        return CANNOT_START


if __name__ == "__main__":
    sys.exit(main())
