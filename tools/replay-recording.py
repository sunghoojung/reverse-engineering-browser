#!/usr/bin/env python3
"""Replays the threads of a session's recording, offline, with reb-replay.

  tools/replay-recording.py --session <session folder> --program <reb-replay> \\
      --confirm-offline-execution [--stream N] [--global DUMP.json[.gz]] \\
      [--worker-global DUMP.json[.gz]]... [--values RECIPE.json] [--v8-flags FLAGS] [--seconds N]

A stream is the recording of one thread. Without --stream every stream is replayed,
one after the other, and each gets a line: matched, or where and why not.

A thread gets the dump of its own kind of global. Each dump says which one it is of,
so --worker-global can be given once for each kind of worker a page has. When dumps
are given and none is of a thread's kind, that thread is not replayed: with another
global it would leave its recording for a reason that is not the page's.

It runs the page's recorded code again, so it asks for that confirmation each
time, and SAFETY.md says when it may be used. The program runs without a network
and, on macOS, reads and writes only what it needs; on Linux only the network is
taken away. Where the network cannot be taken away nothing runs.

The recipe of --values is checked before anything runs. What the replay found at its
places is in values.jsonl (docs/product/replay-tool-v1.md, "Values"), and a line for
each place says how often it was read, or why it was not.

Every run gets a new folder, <session>/recording-replays/<number>/, beside the
recording and never in it. Its run.json says that a replay made the folder, and the
stream it holds keeps its number. The backend reads it when a request names that
replay (`replay=<number>`), marks every such answer, and never takes it for the
recording. Evidence packages leave it out, and `capture clear` removes it with the
recording.

A run without a verdict stays, with what the program printed in program.log, and so
does one that the program refused. With --discard-failed their folders go, as they
hold nothing of the page's run. With --owner-pid the run ends when that process is not
the parent any more, so that a program that was killed leaves no replay behind, and the
first line printed is the folder, so that the owner can remove it when this is killed.

The exit code is the program's: 0 matched, 3 left the recording, 4 refused,
5 matched what a recording that is not whole holds, 2 could not start, and 1
when the program failed or was stopped. Of several streams it is the worst one's.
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
import struct
import subprocess
import sys
import time

FOLDER = "recording-replays"
LOCK = "recorder.lock"
REFUSED = 4
VERDICTS = {0: "matched", 3: "left", REFUSED: "refused", 5: "matched_incomplete"}
CANNOT_START = 2
FAILED = 1
# The exit codes from the worst to the best, for a run of several streams.
WORST_FIRST = (FAILED, 3, REFUSED, CANNOT_START, 5, 0)
THREADS = {1: "main thread", 2: "dedicated worker", 3: "shared worker", 4: "service worker", 5: "worklet",
           6: "audio worklet"}
# The global each kind of thread has, as its dump names it, and the file in which
# `collect.mjs --page full` leaves that dump. No dump is made of the other worklets,
# whose globals the recording does not tell apart.
GLOBALS = {1: ("Window", "full.json"), 2: ("DedicatedWorkerGlobalScope", "worker.json"),
           3: ("SharedWorkerGlobalScope", "shared-worker.json"), 4: ("ServiceWorkerGlobalScope", "service-worker.json"),
           6: ("AudioWorkletGlobalScope", "audio-worklet.json")}
MIB = 1 << 20
# The replay of a complete stream is as long as the stream, and that of a light one
# as long as the steps it adds, which nothing tells beforehand. So the free disk is
# looked at while the program runs. What stays free is the artifact receiver's
# reserve: a replay never takes the disk a session needs.
RESERVE = 4096 * MIB
LOOK_EVERY = 0.2
# The largest dump of a browser's global is under 6 MiB.
MOST_REPORT = 16 * 1024 * 1024
MOST_LOG = 1024 * 1024
MOST_INPUT = 64 * MIB
ENDINGS = ("stream_end", "process_exit", "neither")
# Enough for every reason reb-recording-verify has for what the browser said.
MOST_REASONS = 8
MOST_REASON = 300
# V8's own data, which the browser's build leaves beside the program.
PROGRAM_DATA = ("icudtl.dat", "snapshot_blob.bin")
# What run.json repeats of the program's report.
MOST_WHY = 2000
OLDER = ("this program is older than the browser that made the recording, and the reb-replay built with that "
         "browser may play it")
# A line of values.jsonl repeats what did not change since the one before, so a long
# replay of a large state can take more than all else here.
MOST_VALUES = 1024 * MIB
LOOK_AT_DISK = 16 * MIB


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

    The program may read itself and the two files it was built with, the recording and
    its own folder, and the system's libraries. It may write its own folder, signal
    itself, and nothing else: no network, no other process, no other file. What else
    stands beside the program is not its business: it may stand among downloads."""
    readable = [recording, out]
    files = [program, *(program.with_name(name) for name in PROGRAM_DATA)]
    ancestors = sorted({str(parent) for path in [*files, *readable] for parent in path.parents})
    system = rules("subpath", ["/usr/lib", "/System"])
    return (f"(version 1)(deny default)"
            f"(allow process-exec (literal {quoted(program)}))"
            f"(allow file-read* {rules('literal', ['/', '/dev/null', '/dev/random', '/dev/urandom'])}{system})"
            # The data volume is also reachable under /System.
            f"(deny file-read* {rules('subpath', ['/System/Volumes/Data'])})"
            f"(allow file-read* {rules('subpath', readable)}{rules('literal', files)})"
            f"(allow file-read-metadata {rules('literal', ancestors)})"
            f"(allow file-map-executable (literal {quoted(program)}){system})"
            f"(allow file-write* (subpath {quoted(out)})(literal \"/dev/null\"))"
            "(allow sysctl-read)(allow signal (target self))")


def isolated(command, recording, out):
    """The command, cut off from what it does not need, and what that covers."""
    if sys.platform == "darwin" and Path("/usr/bin/sandbox-exec").exists():
        profile = darwin_profile(Path(command[0]), recording, out)
        return (["/usr/bin/sandbox-exec", "-p", profile, *command],
                "sandbox-exec: no network; reads the recording, its own files and folder, and the system's "
                "libraries; writes its own folder; signals itself only")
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


def global_named(data, path):
    """Which global a dump of tools/global-shape is of."""
    try:
        name = json.loads(data)["exposure"]["global"]
        if isinstance(name, str):
            return name
    except (ValueError, KeyError, TypeError, RecursionError):
        pass
    raise Refused(f"{path} is no dump of tools/global-shape/collect.mjs: it does not say which global it is of")


class Values:
    """The recipe of --values, and what the replays say about it."""

    def __init__(self, places, replay_values, vm_states):
        self.places, self.found = places, set()
        self.replay_values, self.vm_states = replay_values, vm_states

    @classmethod
    def of(cls, path, data):
        # A Python started with -I does not look beside this file by itself.
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        try:
            import replay_values
            import vm_states
        except ImportError as why:
            # The app has this file alone. It only follows dispatchers, and reads
            # states.bin and replay.json itself.
            if cls.only_follows(data):
                return None
            raise Refused(f"what the recipe names cannot be written: {why}") from None
        try:
            return cls(replay_values.read_recipe(data), replay_values, vm_states)
        except replay_values.Wrong as why:
            raise Refused(f"{path} is no recipe: {why}") from None

    @staticmethod
    def only_follows(data):
        try:
            recipe = json.loads(data)
            return all("follow" in place for kind in ("javascript", "wasm") for place in recipe.get(kind, []))
        except (ValueError, TypeError, AttributeError, RecursionError):
            return False

    def write(self, folder, report, seconds):
        """Makes values.jsonl of the states that the program left in its folder. Gives
        how many it holds and why no more, or None where no place names anything."""
        until = time.monotonic() + seconds
        if all(place.follows for place in self.places):
            return None
        written, size, looked, cut = -1, 0, 0, None  # the first line is no state
        flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
        try:
            source = os.open("states.bin", os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=folder)
            with open(source, "rb") as file:
                if not stat.S_ISREG(os.fstat(source).st_mode):
                    raise OSError("states.bin is no regular file")
                with open(os.open("values.jsonl", flags, 0o600, dir_fd=folder), "wb") as out:
                    try:
                        states = self.vm_states.States(self.replay_values.opened(file))
                        for line in self.replay_values.Lines(self.places, states, report):
                            data = line.encode()
                            size += len(data)
                            if size - looked >= LOOK_AT_DISK:
                                looked = size
                                disk = os.fstatvfs(out.fileno())
                                if disk.f_bavail * disk.f_frsize < RESERVE:
                                    cut = f"less than {RESERVE // MIB} MiB of disk was free"
                            if size > MOST_VALUES:
                                cut = f"it would be larger than {MOST_VALUES // MIB} MiB"
                            if time.monotonic() > until:
                                cut = f"writing it took longer than {seconds} seconds"
                            if cut is not None:
                                break
                            out.write(data)
                            written += 1
                        if cut is None and states.ended is None:
                            cut = "the replay was stopped, and what it read last is missing"
                    except (OSError, ValueError, MemoryError, RecursionError) as why:
                        cut = f"states.bin: {why}"
                    if cut is not None:
                        out.write(self.replay_values.cut(max(written, 0), cut).encode())
        except OSError as why:
            cut = str(why)
        return {"states": max(written, 0), "cut": cut}

    def told(self, report, made, every):
        """A line for each place, or for each that this replay came to unless |every|."""
        lines, states = [], 0
        for at, (place, one) in enumerate(zip(self.places, self.replay_values.answers(self.places, report))):
            if one["copies"]:
                self.found.add(at)
            if one["copies"] is None or not one["copies"] and not every:
                continue
            of = "script" if place.language == "javascript" else "module"
            if one["states"]:
                said = f"{one['states']} state{'s' if one['states'] != 1 else ''}, read at offset {one['offset']}"
                if one["offset"] != one["asked"]:
                    said += f" for the choice at {one['asked']}"
                if one["copies"] != 1:
                    said += f", in {one['copies']} copies of the {of}"
            elif one["copies"]:
                said = "no state: " + ("the replay did not come to it" if one["found"] else "it cannot be read")
            else:
                said = f"no state: this replay had no {of} with its SHA-256"
            if one["left_out"]:
                said += f", {one['left_out']} value{'s' if one['left_out'] != 1 else ''} left out"
            if one["problem"]:
                said += f". {one['problem']}"
            states += one["states"] or 0
            lines.append(f"  place {at} ({place.language}): {said}")
        agreed = self.replay_values.agreed(report)
        if states > agreed:
            after = ("the page read what the recording does not say" if report.get("verdict") == "matched_incomplete"
                     else "the last thing that agreed")
            lines.append(f"  {states - agreed} of the {states} states come after {after}; "
                         "they say `\"agreed\": false`")
        if made is not None and made["cut"] is not None:
            lines.append(f"  values.jsonl holds {made['states']} states and is not whole: {made['cut']}")
        return printable("".join("\n" + line for line in lines))

    def missed(self):
        """The places that no stream had."""
        return [str(at) for at in range(len(self.places)) if at not in self.found]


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


def recorded_bytes(recording, stream):
    return sum(path.stat().st_size for path in (recording / "streams" / str(stream)).glob("*.rebr"))


def recorded_sources(recording, stream):
    """The digest of the sources of the browser that made the recording: the high half
    of the third word of the stream_begin record. 0 when it wrote none."""
    try:
        with open(recording / "streams" / str(stream) / "0.rebr", "rb") as file:
            begin = struct.unpack("<4Q", file.read(64 + 4 * 8)[64:])
    except (OSError, struct.error):
        return 0
    return begin[3] >> 32 if begin[0] >> 48 == 0x8104 else 0


def streams_of(recording):
    """The number of each stream there is, with the kind of its thread where the
    recorder's manifest has it. The folders count: a recorder that was killed left
    no manifest."""
    kinds = {}
    try:
        with open(recording / "manifest.json", "rb") as file:
            for stream in json.loads(file.read(MOST_INPUT))["streams"]:
                kinds[stream["stream"]] = stream.get("thread_kind")
    except (OSError, ValueError, KeyError, TypeError, AttributeError, RecursionError):
        pass
    try:
        found = sorted(int(entry.name) for entry in (recording / "streams").iterdir() if entry.name.isdecimal())
    except OSError:
        found = []
    return {number: kinds.get(number) for number in found}


def printable(text):
    """What a program that ran recorded code says, without what moves a terminal."""
    return "".join(letter if letter == "\n" or letter.isprintable() else " " for letter in text)


def only_files(folder):
    """Whether the replayed recording is made of its own files alone. The backend
    reads them, so a link to a file the sandbox keeps from the program must not be
    among them. The program has ended, so nothing changes them after this."""
    recording = Path(folder) / "recording"
    if not os.path.lexists(recording):
        return True  # A replay that was refused at once wrote none.
    try:
        if not stat.S_ISDIR(os.lstat(recording).st_mode):
            return False
        for parent, folders, files in os.walk(recording, onerror=raise_it):
            if any(not stat.S_ISDIR(os.lstat(os.path.join(parent, name)).st_mode) for name in folders):
                return False
            for name in files:
                found = os.lstat(os.path.join(parent, name))
                if not stat.S_ISREG(found.st_mode) or found.st_nlink != 1:
                    return False
    except OSError:
        return False
    return True


def raise_it(error):
    raise error


def watched(run, log, folder, seconds, owner=None):
    """Runs the program to its end: (its exit code, why it was stopped)."""
    # The page's own code is what runs, so it gets nothing of this process: no
    # variable, no input, no open file.
    program = subprocess.Popen(run, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT,
                               env={"PATH": "/usr/bin:/bin"}, cwd=folder)
    until = time.monotonic() + seconds
    try:
        while True:
            try:
                return program.wait(LOOK_EVERY), None
            except subprocess.TimeoutExpired:
                if owner is not None and os.getppid() != owner:
                    return None, "stopped when the program that asked for it was gone"
                if time.monotonic() > until:
                    return None, f"stopped after {seconds} seconds"
                if shutil.disk_usage(folder).free < RESERVE:
                    return None, f"stopped when less than {RESERVE // MIB} MiB of disk was free"
    finally:
        if program.poll() is None:
            program.kill()
            program.wait()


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


class Run:
    """What every replay of one call of this tool has in common."""

    def __init__(self, options):
        self.options = options
        self.session = options.session.resolve()
        self.recording = self.session / "recording"
        self.program = options.program.resolve()
        if not self.program.is_file() or not os.access(self.program, os.X_OK):
            raise Refused(f"{self.program} is no program")
        private_folder(self.recording, "recording in this session")
        self.recipe = None if options.values is None else input_bytes(options.values)
        self.values = None if self.recipe is None else Values.of(options.values, self.recipe)
        self.globals = {}
        for path in [getattr(options, "global"), *options.worker_global]:
            if path is None:
                continue
            data = input_bytes(path)
            name = global_named(data, path)
            if name in self.globals:
                raise Refused(f"two dumps of {name} were given, and only one can be right")
            self.globals[name] = data
        self.program_sha256 = digest(self.program)
        # Asked for before any stream, because the answer is the same for each, and
        # before a folder is made, so that a refusal leaves none.
        isolated([str(self.program)], self.recording, self.session)

    def global_for(self, kind):
        """The dump of the global the thread had, or None when no dump was given."""
        if not self.globals:
            return None
        # Without the recorder's manifest nothing says what the thread was. A page's
        # own thread is the likely one, and a replay with another global says so.
        name, file = GLOBALS.get(kind if kind in THREADS else 1, (None, None))
        if name in self.globals:
            return self.globals[name]
        thread = THREADS.get(kind, "thread of unknown kind")
        if name is None:
            raise Refused(f"it is the thread of a {thread} other than an audio one, and no dump can be made of its global")
        raise Refused(f"it is the thread of a {thread}, and none of the dumps given is of {name}. "
                      f"`node tools/global-shape/collect.mjs --page full --constants` leaves one as {file}; pass it with "
                      f"{'--global' if name == 'Window' else '--worker-global'}")

    def inputs_for(self, kind):
        """The global the thread had, and the recipe."""
        chosen = {"global": self.global_for(kind), "values": self.recipe}
        return {name: data for name, data in chosen.items() if data is not None}

    def command(self, stream, inputs, folder):
        command = [str(self.program), "--recording", str(self.recording), "--out", str(folder),
                   "--isolated-by-launcher", "yes", "--stream", str(stream)]
        for name in inputs:
            command += [f"--{name}", str(folder / f"input-{name}.json")]
        if self.options.v8_flags:
            command += ["--v8-flags", self.options.v8_flags]
        for reason in browser_reasons(self.session):
            command += ["--recording-lacks", reason]
        return command

    def replay(self, stream, kind):
        """Replays one stream into a folder of its own: (exit code, what the program
        says, how it was isolated, the folder when it is kept)."""
        inputs = self.inputs_for(kind)
        needed = recorded_bytes(self.recording, stream) + RESERVE
        if shutil.disk_usage(self.session).free < needed:
            raise Refused(f"a replay needs {needed // MIB} MiB of free disk, its reserve included")
        folder = new_folder(self.session / FOLDER)
        kept = not self.options.discard_failed
        try:
            if self.options.owner_pid is not None:
                # Whoever waits for this can then remove it when this is killed.
                print(folder, flush=True)
            for name, data in inputs.items():
                write_new(folder / f"input-{name}.json", data)
            code, said, isolation = self.run(stream, kind, inputs, folder)
            kept = kept or code not in (FAILED, CANNOT_START, REFUSED)
        finally:
            # After an interrupt too: what was asked to stop has no verdict.
            if not kept:
                shutil.rmtree(folder, ignore_errors=True)
        return code, said, isolation, folder if kept else None

    def run(self, stream, kind, inputs, folder):
        run, isolation = isolated(self.command(stream, inputs, folder), self.recording, folder)
        began = time.time()
        # The folder is held from before the program runs, so that what is read
        # and written afterwards stays in it whatever the program does to its name.
        held_folder = os.open(folder, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            with open(folder / "program.log", "x+b") as log:
                code, problem = watched(run, log, folder, self.options.seconds, self.options.owner_pid)
                said = printable(tail(log, MOST_LOG))
            verdict, report = VERDICTS.get(code), {}
            if verdict is not None:
                try:
                    report = json.loads(left_behind(held_folder, "replay.json"))
                    told = report["verdict"]
                except (OSError, ValueError, KeyError, TypeError, RecursionError):
                    report, told = {}, None
                if told != verdict:
                    verdict, problem = None, "the program's report and its exit code are not the same answer"
                elif not only_files(folder):
                    verdict, problem = None, "the program left something else than files in its recording"
            elif problem is None:
                problem = f"the program ended with {code}: {said[-2000:]}"
            if verdict is None:
                report = {}
            made = None if self.values is None else self.values.write(held_folder, report, self.options.seconds)
            manifest = self.recording / "manifest.json"
            # A program that knows the digest has compared the two, and says so itself.
            if verdict in ("left", "refused") and "sources" not in report and recorded_sources(self.recording, stream):
                report["why"] = f"{report.get('why')}; {OLDER}"
                said += f"\n  {OLDER}"
            word, why, place = (report.get(name) for name in ("word", "why", "place"))
            write_new("run.json", (json.dumps({
                "schema": "reb-recording-replay-run-v1",
                "derived": True,
                "produced_by": "a replay of this session's recording; nothing here was captured from a page",
                "verdict": verdict or "failed",
                "problem": problem,
                # Up to this word of the recorded stream the two runs are the same.
                "word": word if type(word) is int and word >= 0 else None,
                "why": why[:MOST_WHY] if isinstance(why, str) else None,
                "place": place[:MOST_WHY] if isinstance(place, str) else None,
                "ended_by": report.get("ended_by") if report.get("ended_by") in ENDINGS else None,
                "exit_code": code,
                "stream": stream,
                "thread_kind": kind,
                "began": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(began)),
                "seconds": round(time.time() - began, 1),
                "isolation": isolation,
                "program": {"sha256": self.program_sha256},
                "recording_manifest_sha256": digest(manifest) if manifest.is_file() else None,
                "inputs": {name: {"sha256": hashlib.sha256(data).hexdigest()} for name, data in inputs.items()},
                "v8_flags": self.options.v8_flags,
                # Of values.jsonl: its states, and why it does not hold them all.
                "values": made,
            }, indent=1) + "\n").encode(), held_folder)
        finally:
            os.close(held_folder)
        if verdict is None:
            code, said = CANNOT_START if code == CANNOT_START else FAILED, f"The replay failed: {problem}"
        if self.values is not None:
            said += self.values.told(report, made, self.options.stream is not None)
        return code, said, isolation


def replay(options):
    run = Run(options)
    with held(run.recording):
        streams = streams_of(run.recording)
        if options.stream is None and streams:
            return replay_all(run, streams)
        if options.stream not in streams:
            raise Refused(f"the recording has no stream {options.stream}: it has "
                          f"{', '.join(map(str, streams))}" if streams else "the recording has no stream")
        code, said, isolation, folder = run.replay(options.stream, streams[options.stream])
    print(f"{said}\nisolation: {isolation}")
    if folder:
        print(folder)
    return code


def replay_all(run, streams):
    """One replay for each stream, whatever became of the one before."""
    codes, isolation = [], "nothing ran"
    for stream, kind in streams.items():
        try:
            code, said, isolation, folder = run.replay(stream, kind)
        except (Refused, OSError) as why:
            code, said, folder = CANNOT_START, f"Nothing was replayed: {why}", None
        codes.append(code)
        print(f"stream {stream} ({THREADS.get(kind, 'thread of unknown kind')}): {said}", flush=True)
        if folder:
            print(f"  {folder}", flush=True)
    if run.values is not None and run.values.missed():
        print(f"no stream had a script or module for place {', '.join(run.values.missed())} of the recipe")
    count = {name: codes.count(code) for code, name in [*VERDICTS.items(), (FAILED, "failed"), (CANNOT_START, "not run")]}
    print(f"isolation: {isolation}")
    print(f"{len(codes)} stream{'s' if len(codes) != 1 else ''}: "
          + ", ".join(f"{number} {name}" for name, number in count.items() if number))
    return min(codes, key=WORST_FIRST.index)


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
    parser.add_argument("--worker-global", type=Path, action="append", default=[])
    parser.add_argument("--values", type=Path)
    parser.add_argument("--v8-flags")
    parser.add_argument("--seconds", type=positive, default=3600)
    parser.add_argument("--owner-pid", type=positive)
    parser.add_argument("--discard-failed", action="store_true")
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
