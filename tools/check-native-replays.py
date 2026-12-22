#!/usr/bin/env python3
"""Runs reb-replay on the recordings V8's own tests left, and checks its answers.

The program compares a replay with its recording itself. This check reads both
streams again with nothing of V8 in the loop, so a program that says "matched" and
is wrong fails here. Then it breaks recordings on purpose, one word, one missing
script, one attribute of a global, and requires the program to stop at the place
and to name it.

  tools/check-native-replays.py --program out/native-runtime/reb-replay \\
      --recordings <folder with javascript/> [--report FILE]
"""
import argparse
import collections
import concurrent.futures
import gzip
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile

WALKER = Path(__file__).resolve().parent / "global-shape/walk.js"
BROWSER_GLOBAL = WALKER.with_name("dumps") / "brave-1.99.57-window.json.gz"
EMPTY_BITS = 1
RECORD_BIT, ENTRY_BIT = 1 << 63, 1 << 62
STREAM_BEGIN, STREAM_END, TASK_BEGIN, BLOB_BEGIN, BLOB_DATA, JS_SCRIPT = 1, 8, 9, 4, 5, 0x17
HOST_RETURN, HOST_READ = 0x33, 0x39
INT_TAG, NOT_KEPT_TAG = 0x04, 0x0D
VERDICTS = {0: "matched", 3: "left", 4: "refused", 5: "matched_incomplete"}
HOST_BUFFER, ENTITY = 0x36, 0x30

# Recordings the program must refuse, with the reason it must give. Everything
# else must match. A recording that starts to match, or fails another way, fails
# this check, so the list says exactly what a replay cannot do today.
REFUSED = {
    # An object with access checks is of no class the global has.
    "host-inputs-AccessChecksAreAskedAndAnswered": "a host object of class (none)",
    "host-inputs-AnUndetectableObjectCrossesByItsClass": "the page gets document.all",
    "host-inputs-CallbackThatRunsInsidePageCodeWritesAsTheEmbedder": "acted in the middle of page code",
    # Its valve is a kilobyte, so the bytes are not in the stream.
    "host-inputs-CrossingCostDependsOnTheBytesGiven": "did not keep the bytes of a buffer",
    # V8 tells the embedder of an unhandled rejection, and no record says which
    # object of the page that hands over.
    "host-inputs-DetachingABufferIsARecord": "acted in the middle of page code",
    # Its test hands the page objects of templates it makes itself, and no dump
    # of a global has their interfaces.
    "host-inputs-EmbedderObjectsWithoutEmbedderFieldsAreHostObjects": "a host object of class HTMLElement",
    # Its valve is a kilobyte too, for the strings the page is given.
    "host-inputs-LongStringsTheValve": "did not keep a value the page is about to get",
    "host-inputs-NearHeapLimitAnswerIsRecorded": "a question of kind 17",
}

# Where the recorded stack ran out depends on how the recording process was laid
# out: in some layouts the frame that did not fit was one being entered, and V8
# has checks before that one. Such a recording is refused for that, and in the
# other layouts it matches.
MAY_BE_REFUSED = dict.fromkeys(
    ("recursion-to-a-stack-overflow", "stack-overflow-in-a-getter-and-a-callback"),
    "ran out of stack while entering a function")

# What a test program ran V8 with beside --reb-recording.
FLAGS = {"host-inputs-LongStringsTheValve": "--reb-recording-max-value-bytes=1000"}


def words_of(folder):
    words = []
    chunks = sorted((folder / "streams/1").glob("*.rebr"), key=lambda path: int(path.stem))
    for number, chunk in enumerate(chunks):
        data = chunk.read_bytes()
        assert data[:8] == b"REBCHNK1" and int(chunk.stem) == number, chunk
        words += struct.unpack(f"<{(len(data) - 64) // 8}Q", data[64:])
    return words


def records(words):
    """Every record of more than one word, as (index, kind, payload, count)."""
    at = 0
    while at < len(words):
        word = words[at]
        if not word & RECORD_BIT or word & ENTRY_BIT:
            at += 1
            continue
        count = word >> 48 & 0xFF
        yield at, word >> 56 & 0x3F, word & (1 << 48) - 1, count
        at += 1 + count


def may_differ(words):
    """The recorder's clock, the hash of V8's flags and two machine addresses."""
    own = set()
    for at, kind, payload, _ in records(words):
        if kind == STREAM_BEGIN:
            own |= {at + 1, at + 3}
        elif kind == TASK_BEGIN:
            own.add(at + 1)
        elif kind == HOST_READ and payload & 0xFF == 4:
            own |= {at + 1, at + 2}
    return own


def first_difference(recorded, replayed):
    own = may_differ(recorded)
    for at, (left, right) in enumerate(zip(recorded, replayed)):
        if left != right and at not in own:
            return at
    return None if len(recorded) == len(replayed) else min(len(recorded), len(replayed))


def whole(words):
    """Whether the stream's last record is its end, so that it can be matched whole."""
    last = [(at, kind, count) for at, kind, _, count in records(words)][-1]
    return last[1] == STREAM_END and last[0] + 1 + last[2] == len(words)


def matched_as(words):
    return "matched" if whole(words) else "matched_incomplete"


def write_manifest(folder):
    """The recorder's account of a whole stream, over the chunks that are there."""
    chunks = sorted((folder / "streams/1").glob("*.rebr"), key=lambda path: int(path.stem))
    listed = [{"words": (len(data) - 64) // 8, "sha256": hashlib.sha256(data[64:]).hexdigest()}
              for data in (chunk.read_bytes() for chunk in chunks)]
    (folder / "manifest.json").write_text(json.dumps({
        "schema": "reb-recording-manifest-v1", "session_id": "1", "closed": True, "incomplete": [],
        "streams": [{"stream": 1, "state": "ended", "discarded_words": 0, "chunks": listed}]}))


def write_recording(folder, words):
    (folder / "streams/1").mkdir(parents=True)
    header = b"REBCHNK1" + struct.pack("<IIQQQQ", 1, 0, 1, 0, 0, len(words)) + bytes(16)
    (folder / "streams/1/0.rebr").write_bytes(header + struct.pack(f"<{len(words)}Q", *words))
    write_manifest(folder)


class Replays:
    def __init__(self, program, scratch, failures=None):
        self.program, self.scratch, self.failures, self.count = program, scratch, failures, 0

    def run(self, recording, name, *extra, global_file=None, env=None):
        self.count += 1
        out = self.scratch / f"out-{name}-{self.count}"
        command = [str(self.program), "--recording", str(recording), "--out", str(out),
                   "--isolated-by-launcher", "yes", *extra]
        global_file = global_file or recording / "global.json"
        if global_file.is_file():
            command += ["--global", str(global_file)]
        # What the test programs of test-reb-js-recording.cc run V8 with: blocks
        # are counted, and an error's stack has no asynchronous frames.
        if not name.startswith(("host-inputs-", "dispatch-")):
            command += ["--block-coverage", "yes", "--v8-flags", "--no-async-stack-traces"]
        elif name in FLAGS:
            command += ["--v8-flags", FLAGS[name]]
        try:
            done = subprocess.run(command, capture_output=True, text=True, timeout=300, errors="replace",
                                  env=env and {**os.environ, **env})
        except subprocess.TimeoutExpired:
            return {"verdict": "hung", "why": "no answer in 300 s", "out": out}
        answer = {"verdict": VERDICTS.get(done.returncode, f"exit {done.returncode}"), "out": out}
        report = out / "replay.json"
        if done.returncode not in VERDICTS:
            answer["why"] = (done.stderr or done.stdout)[-3000:]
        elif not report.is_file():
            answer.update(verdict="no report", why=done.stderr[-3000:])
        else:
            told = json.loads(report.read_text())
            assert told["verdict"] == answer["verdict"], told
            answer.update(told)
        return answer


def check_recording(replays, folder):
    """The verdict of one recording, and what is wrong with it if anything."""
    name = folder.name
    answer = replays.run(folder, name)
    # A light recording holds no steps, and the program says so by its version.
    version = words_of(folder)[0] & (1 << 48) - 1
    refused = REFUSED.get(name) if version == 1 else f"the stream is of version {version}"
    wrong = None
    if answer["verdict"] == matched_as(words_of(folder)):
        differs = first_difference(words_of(folder), words_of(answer["out"] / "recording"))
        if differs is not None:
            wrong = f"called {answer['verdict']}, and word {differs} differs"
        elif refused:
            wrong = "matched, and it is one that is refused"
    elif answer["verdict"] == "refused" and name in MAY_BE_REFUSED and MAY_BE_REFUSED[name] in answer["why"]:
        pass
    elif answer["verdict"] != "refused" or not refused or refused not in answer["why"]:
        wrong = f"{answer['verdict']} at word {answer.get('word')}: {answer['why']} ({answer.get('place')})"
    if wrong and replays.failures:
        shutil.copytree(folder, replays.failures / name / "recorded", dirs_exist_ok=True)
        if answer["out"].is_dir():
            shutil.copytree(answer["out"], replays.failures / name / "replayed", dirs_exist_ok=True)
    shutil.rmtree(answer["out"], ignore_errors=True)
    return name, answer, wrong


def check_altered(replays, folder, name, change, verdict, expect, **options):
    """A recording broken by |change| ends with |verdict| where |expect| says."""
    recorded = words_of(folder)
    altered = list(recorded)
    at = change(altered)
    broken = replays.scratch / f"altered-{replays.count}-{name}"
    write_recording(broken, altered)
    if (folder / "global.json").is_file():
        shutil.copy(folder / "global.json", broken)
    answer = replays.run(broken, folder.name, **options)
    told = f"{name}: {answer['verdict']} at word {answer.get('word')} (altered at {at}): {answer.get('why')}; " \
           f"{answer.get('place')}"
    print("  " + told, flush=True)
    assert answer["verdict"] == verdict, told
    assert expect(answer, at), told
    if verdict == "left":
        # The place is the first word that differs, found here again from the files.
        differs = first_difference(altered, words_of(answer["out"] / "recording"))
        assert differs == answer["word"], (told, differs)
    assert answer["place"] or answer["word"] == 0, told
    return told


def last_return(words):
    """The cell of the last call answered with a whole number."""
    found = [at + 1 for at, kind, _, count in records(words)
             if kind == HOST_RETURN and count and words[at + 1] >> 56 == INT_TAG]
    return found[-1]


def add_to_last_return(change):
    def alter(words):
        at = last_return(words)
        words[at] = INT_TAG << 56 | (words[at] + change) & (1 << 56) - 1
        return at
    return alter


def drop_last_return(words):
    at = last_return(words)
    words[at] = NOT_KEPT_TAG << 56 | 1 << 48
    return at


def drop_script(words):
    at = next(at for at, kind, _, _ in records(words) if kind == JS_SCRIPT)
    words[at + 1] = 0
    return at


def other_version(words):
    words[2] += 1
    return 2


def utf16_digest(text):
    return hashlib.sha256(text.encode("utf-16-le", "surrogatepass")).hexdigest()


def module_bytes(words):
    """The bytes of the stream's first blob that is a WebAssembly module."""
    data = b""
    for at, kind, payload, count in records(words):
        if kind == BLOB_BEGIN:
            if data[:4] == b"\0asm":
                break
            data = b""
        elif kind == BLOB_DATA:
            data += struct.pack(f"<{count}Q", *words[at + 1:at + 1 + count])[:payload]
    assert data[:4] == b"\0asm"
    return data


def javascript_recipe(folder, marker, names):
    source = max((path.read_bytes().decode() for path in (folder / "scripts").glob("*.js")),
                 key=lambda text: marker in text)
    offset = len(source[:source.index(marker)].encode("utf-16-le")) // 2
    return {"schema": "reb-replay-values-v1", "javascript": [
        {"site": {"source_sha256": utf16_digest(source), "anchor_offset": offset}, "names": names}]}


def wasm_recipe(folder):
    return {"schema": "reb-replay-values-v1", "wasm": [{
        "module_sha256": hashlib.sha256(module_bytes(words_of(folder))).hexdigest(),
        "site": {"dispatch_module_offset": 129, "pc": {"local_index": 1},
                 "bytecode": {"memory_index": 0, "base": {"kind": "constant", "value": 0},
                              "length": {"kind": "constant", "value": 1024}},
                 "opcode": {"width": 1, "endian": "little"}},
        "locals": [3, 2],
        "memory": [{"memory_index": 0, "base": {"kind": "local", "local_index": 2},
                    "adjustment": 1020, "length": 4, "width": 4}]}]}


def check_values(replays, folder, recipe, as_logged):
    """Every state the page logged is the state the replay read, in order."""
    path = replays.scratch / f"recipe-{folder.name}.json"
    path.write_text(json.dumps(recipe))
    answer = replays.run(folder, folder.name, "--values", str(path))
    assert answer["verdict"] == matched_as(words_of(folder)), answer
    truth = [json.loads(line) for line in (folder / "truth.jsonl").read_text().splitlines()]
    read = [json.loads(line) for line in (answer["out"] / "values.jsonl").read_text().splitlines()]
    assert [state["step"] for state in read] == list(range(len(read)))
    places = [(state["word"], state["bits"]) for state in read]
    assert places == sorted(places)
    values = [as_logged(state["values"]) for state in read]
    for step, (was, seen) in enumerate(zip(truth, values)):
        assert was == seen, (folder.name, step, was, seen)
    assert len(truth) == len(values) > 30, (folder.name, len(truth), len(values))
    print(f"  {folder.name}: {len(values)} dispatches read, every state the one the page logged", flush=True)
    return len(values)


def property_at(objects, key):
    for made in objects:
        properties = made[4]
        for at in range(0, len(properties), 3):
            if properties[at] == key:
                return properties, at
    raise AssertionError(key)


def not_enumerable(objects):
    properties, at = property_at(objects, "nodeName")
    properties[at + 1] ^= 2


def other_order(objects):
    properties, at = property_at(objects, "createElement")
    properties[at - 3:at + 3] = properties[at:at + 3] + properties[at - 3:at]


def digest_only(objects):
    """What a page wrote on an interface: a dump has the digest of it alone."""
    properties, at = property_at(objects, "DOCUMENT_NODE")
    del properties[at + 2][2:]


def check_broken(replays, folders, scratch):
    stack = folders / "host-inputs-Replay-values-stack-machine"
    checked = []

    def after(answer, at):
        return answer["word"] > at

    checked.append(check_altered(replays, stack, "an input that turns a jump", add_to_last_return(1), "left", after))
    checked.append(check_altered(replays, stack, "an input that changes no decision",
                                 add_to_last_return(2), "left", after))
    checked.append(check_altered(replays, stack, "an input the recording does not hold", drop_last_return, "refused",
                                 lambda answer, at: "did not keep a value" in answer["why"]
                                 and answer["word"] == at - 1))
    checked.append(check_altered(replays, stack, "a script the recording does not hold", drop_script, "refused",
                                 lambda answer, _: "no text for script" in answer["why"]))
    checked.append(check_altered(replays, stack, "another V8", other_version, "refused",
                                 lambda answer, _: "was made by V8" in answer["why"]))
    page = folders / "host-inputs-Replay-globals"
    for change, verdict, expect in (
            (not_enumerable, "left", after), (other_order, "left", after),
            (digest_only, "refused", lambda answer, _: "the page reads Node" in answer["why"]
             and "DOCUMENT_NODE, whose value" in answer["why"])):
        shape = json.loads((page / "global.json").read_text())
        change(shape["objects"])
        path = scratch / f"{change.__name__}.json"
        path.write_text(json.dumps(shape))
        checked.append(check_altered(replays, page, f"a global with {change.__name__}", lambda words: 0, verdict,
                                     expect, global_file=path))
    return checked


def first_buffer(words, inline):
    """The header of the first host_buffer record that holds bytes, inline or in a blob."""
    for at, kind, payload, count in records(words):
        if kind == HOST_BUFFER and count >= 3 and (payload >> 42) == (1 if inline else 0):
            return at
    return None


def wrapping_offset(words, at):
    # offset + length wraps to 8, which is inside any buffer of 16 bytes.
    words[at + 1], words[at + 2] = (1 << 64) - 4096, 4104


def longer_than_the_record(words, at):
    words[at + 1], words[at + 2] = 0, 1 << 32


def no_such_blob(words, at):
    words[at + 3] = 1 << 40


def script_of_no_blob(words):
    at = next(at for at, kind, _, _ in records(words) if kind == JS_SCRIPT)
    words[at + 1] = 1 << 40
    return at


def check_crafted(replays, folders, scratch):
    """Words a hostile page could have put there. Each ends the replay with a verdict that says so."""
    checked = []
    for inline, name, change in ((True, "a buffer offset that wraps", wrapping_offset),
                                 (False, "a buffer offset that wraps, in a blob", wrapping_offset),
                                 (True, "more inline bytes than the record holds", longer_than_the_record),
                                 (False, "a buffer blob that is not there", no_such_blob)):
        for folder in sorted(folders.iterdir()):
            if not (folder / "streams/1").is_dir() or folder.name in REFUSED:
                continue
            words = words_of(folder)
            at = first_buffer(words, inline) if words[0] & (1 << 48) - 1 == 1 else None
            if at is None:
                continue

            def alter(altered, change=change, at=at):
                change(altered, at)
                return at
            checked.append(check_altered_either(replays, folder, name, alter))
            break
        else:
            raise AssertionError(f"no recording has a buffer to make {name}")
    stack = folders / "host-inputs-Replay-values-stack-machine"
    checked.append(check_altered(replays, stack, "a script of a blob that is not there", script_of_no_blob,
                                 "refused", lambda answer, _: "a blob it does not hold" in answer["why"]))
    return checked


def check_altered_either(replays, folder, name, change):
    """A crafted record ends the replay, left or refused, and never in a crash."""
    altered = words_of(folder)
    change(altered)
    broken = replays.scratch / f"crafted-{replays.count}"
    write_recording(broken, altered)
    if (folder / "global.json").is_file():
        shutil.copy(folder / "global.json", broken)
    answer = replays.run(broken, folder.name)
    told = f"{name}: {answer['verdict']} at word {answer.get('word')}: {answer.get('why')}"
    print("  " + told, flush=True)
    said = ("a buffer is smaller", "whose bytes the recording does not hold")
    assert answer["verdict"] in ("left", "refused") and any(text in answer["why"] for text in said), told
    return told


def check_other_types(replays, folders):
    """A recording of a V8 that numbers object types differently is refused by that name."""
    folder = folders / "host-inputs-InterceptedWriteAnswersTrueUnlessTheCallbackSaysNot"

    def renumber(words):
        # The descriptor of an object whose content the recording does not describe.
        at = next(at + 1 for at, kind, _, _ in records(words) if kind == ENTITY and words[at + 1] >> 48 & 0x40)
        words[at] += 8
        return at

    return check_altered(replays, folder, "other object types", renumber, "refused",
                         lambda answer, at: "numbers its object types differently" in answer["why"])


def check_not_whole(replays, folders, scratch):
    """"matched" is for a stream that is whole, step 1 to 4 of "Complete" in the protocol.

    That is what reb-recording-verify asks, but for one thing: a replay does not
    call a stream matched whose producer died inside a record."""
    stack = folders / "host-inputs-Replay-values-stack-machine"
    ran = words_of(stack)
    while whole(ran):
        ran = ran[:[at for at, kind, _, _ in records(ran) if kind == STREAM_END][-1]]
    # A renderer's main stream stops with its process: no stream_end, and a last
    # word that was in progress.
    gone = ran + [0]
    long_record = [(at, count) for at, _, _, count in records(ran) if count >= 2][-1]
    cut = ran[:long_record[0] + 2]
    # Every word of the last record is there, so its last one was in progress.
    last_word = ran[:long_record[0] + 1 + long_record[1]]
    checked = []

    def one(name, words, state="producer_gone", change=None, extra=(), lay=None):
        folder = scratch / f"not-whole-{replays.count}-{name}"
        write_recording(folder, words)
        shutil.copy(stack / "global.json", folder)
        manifest = json.loads((folder / "manifest.json").read_text())
        manifest["streams"][0]["state"] = state
        if change:
            change(manifest)
        (folder / "manifest.json").write_text(json.dumps(manifest))
        if lay:
            lay(folder)
        return replays.run(folder, stack.name, *extra)

    def expect(name, words, verdict, why="", ended_by=None, **how):
        answer = one(name, words, **how)
        told = f"{name}: {answer['verdict']}, ended by {answer.get('ended_by')}: {answer.get('why')}"
        assert answer["verdict"] == verdict and why in answer["why"], told
        assert ended_by is None or answer["ended_by"] == ended_by, told
        checked.append(told)

    expect("producer gone", gone, "matched", ended_by="process_exit")
    expect("cut inside a record", cut, "matched_incomplete", "is cut short", "process_exit")
    expect("last word inside a record", last_word, "matched_incomplete", "is cut short", "process_exit")
    expect("ended without stream_end", gone[:-1], "matched_incomplete", "marked ended", "neither", state="ended")
    expect("gave up", gone, "matched_incomplete", "gave_up", state="gave_up")
    expect("discarded words", gone, "matched_incomplete", "discarded",
           change=lambda all: all["streams"][0].update(discarded_words=7))
    expect("not closed", gone, "matched_incomplete", "not closed", change=lambda all: all.update(closed=False))
    expect("recorder's reason", gone, "matched_incomplete", "says it is incomplete",
           change=lambda all: all.update(incomplete=["a thread found no ring"]))
    expect("unlisted stream", gone, "matched_incomplete", "folder 2 is not in the manifest",
           extra=("--stream", "1"), lay=lambda folder: (folder / "streams/2").mkdir())
    expect("launcher's reason", gone, "matched_incomplete", "the browser said so",
           extra=("--recording-lacks", "the browser said so"))
    end = ran + [(1 << 63) | (STREAM_END << 56) | (1 << 48) | 1]
    expect("stream_end", end + [len(ran)], "matched", ended_by="stream_end", state="ended")
    expect("stream_end of another index", end + [len(ran) + 1], "matched_incomplete",
           "does not name its own index", state="ended")
    answer = one("chunk missing", gone, change=lambda all: all["streams"][0]["chunks"].append(
        {"words": 1, "sha256": "0" * 64}))
    assert answer["verdict"] == "exit 2" and "manifest lists" in answer["why"], answer
    checked.append("chunk missing: nothing replayed")
    answer = one("no manifest", gone, lay=lambda folder: (folder / "manifest.json").unlink())
    assert answer["verdict"] == "exit 2" and "manifest.json" in answer["why"], answer
    checked.append("no manifest: nothing replayed")
    for line in checked:
        print("  " + line, flush=True)
    return checked


def check_host_zone(replays, folders):
    """The time zone is the recording's: another one on the host changes nothing."""
    # A zone no recording is made in, 45 minutes off any whole hour.
    elsewhere = {"TZ": "Pacific/Chatham"}
    count = 0
    for folder in sorted(folders.glob("host-inputs-Replay-*")):
        words = words_of(folder)
        if not any(kind == HOST_READ and payload & 0xFF == 6 for _, kind, payload, _ in records(words)):
            continue
        answer = replays.run(folder, folder.name, env=elsewhere)
        if folder.name in REFUSED or words[0] & (1 << 48) - 1 != 1:
            continue
        assert answer["verdict"] == matched_as(words), (folder.name, answer["verdict"], answer.get("why"))
        shutil.rmtree(answer["out"], ignore_errors=True)
        count += 1
    assert count, "no recording holds a time zone"
    print(f"  {count} replays on a host of another time zone", flush=True)
    return count


def check_browser_global(replays, program, folders, scratch):
    """How far the global of a real page is made again, and that programs run on it."""
    dump = json.loads(gzip.decompress(BROWSER_GLOBAL.read_bytes()))
    whole, plain = scratch / "browser.json", scratch / "browser-global.json"
    whole.write_text(json.dumps(dump))
    # The program describes what the global alone reaches.
    plain.write_text(json.dumps(dump | {"roots": {"global": 0}}))
    out = scratch / "rebuilt"
    done = subprocess.run([str(program), "--describe-global", str(whole), "--walker", str(WALKER), "--out", str(out)],
                          capture_output=True, text=True, timeout=600)
    assert done.returncode == 0, (done.returncode, done.stderr[-3000:])
    print("  " + done.stdout.strip(), flush=True)
    compared = subprocess.run(["node", str(WALKER.with_name("compare.mjs")), str(plain), str(out / "rebuilt.json")],
                              capture_output=True, text=True, timeout=600)
    lines = compared.stdout.splitlines()
    assert compared.returncode in (0, 1) and lines, compared.stderr[-3000:]
    print("  " + lines[-1], flush=True)
    # What is left: values the walker keeps only a digest of. The page is refused
    # there by name. A new kind of difference is a change of the builder's.
    other = [line for line in lines[:-1] if ': value: ["string",' not in line]
    assert not other, (len(other), other[:20])
    answers = {}
    for folder in sorted(folders.iterdir()):
        if (folder / "global.json").is_file() or not folder.name.startswith(("dispatch-", "host-inputs-Replay-values")):
            continue
        answer = replays.run(folder, folder.name, global_file=whole)
        answers[folder.name] = [answer["verdict"], answer.get("why"), answer.get("place")]
        shutil.rmtree(answer["out"], ignore_errors=True)
    print(f"  on the browser's global: {dict(collections.Counter(a[0] for a in answers.values()))}", flush=True)
    return {"report": json.loads((out / "report.json").read_text()), "differences": lines[:-1], "summary": lines[-1],
            "programs": answers}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--program", type=Path, required=True)
    parser.add_argument("--recordings", type=Path, required=True)
    parser.add_argument("--report", type=Path)
    parser.add_argument("--jobs", type=int, default=os.cpu_count())
    args = parser.parse_args()
    folders = args.recordings.resolve() / "javascript"
    names = sorted(path for path in folders.iterdir() if (path / "streams/1").is_dir())
    # The tests write chunks alone, and the program takes no recording without
    # the recorder's account of it.
    for folder in names:
        if not (folder / "manifest.json").is_file():
            write_manifest(folder)
    failures, told, tally = [], {}, collections.Counter()
    with tempfile.TemporaryDirectory() as directory:
        scratch = Path(directory).resolve()
        replays = Replays(args.program.resolve(), scratch, args.report and args.report.resolve().parent / "failed-replays")
        with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
            for name, answer, wrong in pool.map(lambda path: check_recording(replays, path), names):
                tally[answer["verdict"]] += 1
                told[name] = {key: answer.get(key) for key in (
                    "verdict", "why", "word", "place", "recorded_word", "replayed_word", "compared_words",
                    "calls_answered", "records_played", "global")}
                if wrong:
                    failures.append(f"{name}: {wrong}")
                    print(f"FAIL {failures[-1]}", flush=True)
        print(f"{len(names)} recordings: {dict(tally)}", flush=True)
        extra = {}
        for label, check in (
            ("broken", lambda: check_broken(replays, folders, scratch)),
            ("crafted", lambda: check_crafted(replays, folders, scratch)),
            ("not whole", lambda: check_not_whole(replays, folders, scratch)),
            ("other types", lambda: check_other_types(replays, folders)),
            ("stack machine", lambda: check_values(
                replays, folders / "host-inputs-Replay-values-stack-machine",
                javascript_recipe(folders / "host-inputs-Replay-values-stack-machine", "switch (op)",
                                  ["pc", "op", "sp", "count", "limit", "stack"]), lambda values: values)),
            ("handler table", lambda: check_values(
                replays, folders / "host-inputs-Replay-values-handler-table",
                javascript_recipe(folders / "host-inputs-Replay-values-handler-table", "handler(code);",
                                  ["pc", "acc", "steps", "regs", "frame"]), lambda values: values)),
            ("host zone", lambda: check_host_zone(replays, folders)),
            ("browser global", lambda: check_browser_global(replays, args.program.resolve(), folders, scratch)),
            # The page logs the bookmark once it has moved past the opcode.
            ("wasm machine", lambda: check_values(
                replays, folders / "host-inputs-Replay-values-wasm-machine",
                wasm_recipe(folders / "host-inputs-Replay-values-wasm-machine"),
                lambda values: [values[0], values[2], values[3], values[4][0]])),
        ):
            try:
                extra[label] = check()
            except (AssertionError, OSError, KeyError, StopIteration, ValueError,
                    subprocess.SubprocessError) as error:
                failures.append(f"{label}: {type(error).__name__} {error}")
                print(f"FAIL {failures[-1]}", flush=True)
    if args.report:
        args.report.parent.mkdir(parents=True, exist_ok=True)
        args.report.write_text(json.dumps({"tally": tally, "recordings": told, "checks": extra,
                                           "failures": failures}, indent=1) + "\n")
    if failures:
        sys.exit(f"{len(failures)} checks of the replay program failed")
    print(f"Every replay is the recording or is refused by name, and {len(extra['broken'])} broken inputs were found")


if __name__ == "__main__":
    main()
