#!/usr/bin/env python3
"""Runs reb-replay on the recordings V8's own tests left, and checks its answers.

The program compares a replay with its recording itself. This check reads both
streams again with nothing of V8 in the loop, so a program that says "matched" and
is wrong fails here. What the replay of a light recording writes is a complete
stream, so it is compared with the complete recording V8's test made of the same
scripts and inputs, and is replayed itself. Then the check breaks recordings on
purpose, one word, one missing script, one attribute of a global, and requires the
program to stop at the place and to name it.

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

import followed_replay_checks
import named_replay_checks

WALKER = Path(__file__).resolve().parent / "global-shape/walk.js"
BROWSER_GLOBAL = WALKER.with_name("dumps") / "brave-1.99.57-window.json.gz"
EMPTY_BITS = 1
RECORD_BIT, ENTRY_BIT = 1 << 63, 1 << 62
STREAM_BEGIN, STREAM_END, TASK_BEGIN, BLOB_BEGIN, BLOB_DATA = 1, 8, 9, 4, 5
JS_FUNCTION, JS_REALM, JS_SCRIPT = 0x10, 0x15, 0x17
HOST_ENTITY, HOST_CALL, HOST_RETURN, HOST_READ, HOST_PLACE = 0x30, 0x32, 0x33, 0x39, 0x3E
HOST_ENTER, HOST_EXIT = 0x34, 0x35
FUNCTION_ENTITY = 2
WASM_CALL_WENT_ON = 12  # a kind of HOST_READ
INT_TAG, NOT_KEPT_TAG = 0x04, 0x0D
VERDICTS = {0: "matched", 3: "left", 4: "refused", 5: "matched_incomplete"}
HOST_BUFFER = 0x36

# Recordings the program must refuse, with the reason it must give. Everything
# else must match. A recording that starts to match, or fails another way, fails
# this check, so the list says exactly what a replay cannot do today.
REFUSED = {
    # An object with access checks is of no class the global has.
    "host-inputs-AccessChecksAreAskedAndAnswered": "a host object of class (none)",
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
    # The embedder compiles a function and hands it to the page.
    "host-inputs-Light-TheTextsAReplayNeeds": "the embedder compiled it itself",
    # Bytes of the module arrive on another thread, and the recorder says that it
    # missed them.
    "host-inputs-Light-WasmBytesOfAnotherThread": "missed calls between the page and the browser",
}

# Recordings in which the likeliest answer, where the stream does not say, is the
# wrong one. The replay has to notice, and to say what it chose.
LEFT = {
    "host-inputs-WrongGuess": "which of several proxies",
}

# Recordings that end matched_incomplete: the page was given something the stream
# says it does not hold. The replay goes on without it, and has to name it.
LACKS = {
    # A stack the embedder made up, which looks like one of V8's.
    "host-inputs-Light-Errors": "the text the browser gave as the stack of an error",
    # A browser that did not say which message such an error was made with.
    **dict.fromkeys(("host-inputs-Light-PageOlderFirstLine", "host-inputs-Twin-PageOlderFirstLine"),
                    "the text of the stack of an error the browser made"),
}

# In V8's simulator of another processor the code of the page has a stack of its
# own, and no limit gives one of V8's functions the room it had. A replay there
# says that it is not sure of the call that ran out.
UNSURE_IN_A_SIMULATOR = "which call of the page ran out of stack"

# What a test program ran V8 with beside --reb-recording.
FLAGS = {"host-inputs-LongStringsTheValve": "--reb-recording-max-value-bytes=1000"}


def flags_of(name):
    # Its scripts force a compiler. In a replay, where V8 only interprets, that does nothing.
    if name.startswith((LIGHT, TWIN)):
        return "--allow-natives-syntax"
    return FLAGS.get(name)


# A light recording, and the complete recording of the same scripts and inputs.
LIGHT, TWIN = "host-inputs-Light-", "host-inputs-Twin-"
# Here the browser did the same things in another order in the two.
OTHER_ORDER = {"host-inputs-Light-PageCompilesSeveral"}


def words_of(folder):
    words = []
    chunks = sorted((folder / "streams/1").glob("*.rebr"), key=lambda path: int(path.stem))
    assert chunks, f"{folder.name} has no words: its test left no recording"
    for number, chunk in enumerate(chunks):
        data = chunk.read_bytes()
        assert data[:8] == b"REBCHNK1" and int(chunk.stem) == number, chunk
        words += struct.unpack(f"<{(len(data) - 64) // 8}Q", data[64:])
    return words


def version_of(words):
    """1 is a complete stream, 2 and 3 are light ones."""
    return words[0] & (1 << 48) - 1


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
    """The recorder's clock, the hash of V8's flags, and at a full stack how much of
    it there was and what the compiler kept of the variables."""
    own = set()
    for at, kind, payload, count in records(words):
        if kind == STREAM_BEGIN:
            own |= {at + 1, at + 3}
        elif kind == TASK_BEGIN:
            own.add(at + 1)
        elif kind == HOST_READ and payload & 0xFF == 4:
            own |= {at + 1, at + 2, *range(at + 9, at + 1 + count)}
    return own


def first_difference(recorded, replayed):
    own = may_differ(recorded)
    for at, (left, right) in enumerate(zip(recorded, replayed)):
        if left != right and at not in own:
            return at
    return None if len(recorded) == len(replayed) else min(len(recorded), len(replayed))


def by_order(words):
    """The words with each script ID and each realm's name replaced by its order.

    V8 numbers a text it compiles again as a new script where every step is
    recorded, and the replay's numbers are its own. A realm the inspector looks at
    has its ID for a name, which a light stream does not hold, so the replay of
    one numbers every realm."""
    low, changed = (1 << 32) - 1, list(words)
    numbers, realms = {0: 0}, {}
    # A function that crosses can stand before the script it is of.
    for _, kind, payload, _ in records(words):
        if kind == JS_SCRIPT:
            numbers.setdefault(payload & low, len(numbers))
    for at, kind, payload, count in records(words):
        if kind == JS_REALM:
            changed[at] = words[at] - payload + realms.setdefault(payload, len(realms) + 1)
            continue
        if kind == JS_SCRIPT:
            where = at
        elif kind == JS_FUNCTION:
            where = at + 1
        elif kind == HOST_ENTITY and words[at + 1] >> 56 == FUNCTION_ENTITY:
            where = at + count
        else:
            continue
        # One whose script has no record keeps its number, so it can only be equal to itself.
        changed[where] = words[where] & ~low | numbers.get(words[where] & low, words[where] & low)
    return changed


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


# What a replay that left or was refused says of a program the browser was not built with.
OTHER_BUILD = "this program was not built from the sources of the browser that made the recording"


class Replays:
    def __init__(self, program, scratch, failures=None, simulated=False):
        self.program, self.scratch, self.failures, self.count = program, scratch, failures, 0
        self.simulated = simulated

    def is_unsure(self, answer):
        return (self.simulated and answer["verdict"] == "matched_incomplete"
                and UNSURE_IN_A_SIMULATOR in answer["why"])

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
        elif flags_of(name):
            command += ["--v8-flags", flags_of(name)]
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
    recorded = words_of(folder)
    refused = REFUSED.get(name)
    lacks = LACKS.get(name)
    chose = LEFT.get(name)
    wrong = None
    if answer["verdict"] == ("matched_incomplete" if lacks else matched_as(recorded)):
        replayed = words_of(answer["out"] / "recording")
        if version_of(recorded) == 1:
            differs = first_difference(recorded, replayed)
            wrong = differs is not None and f"called {answer['verdict']}, and word {differs} differs"
        else:
            wrong = what_a_light_replay_wrote(replays, folder, answer, replayed)
        if not wrong and refused:
            wrong = "matched, and it is one that is refused"
        if not wrong and lacks and lacks not in answer["why"]:
            wrong = f"does not name what the recording lacks: {answer['why']}"
        if not wrong and chose:
            wrong = "matched, and its guess is wrong"
    elif answer["verdict"] == "left" and chose:
        if not any(chose in guess["what"] for guess in answer["guesses"]):
            wrong = f"does not name its guess: {answer['guesses']}"
    elif replays.is_unsure(answer):
        pass
    elif answer["verdict"] != "refused" or not refused or refused not in answer["why"]:
        wrong = f"{answer['verdict']} at word {answer.get('word')}: {answer['why']} ({answer.get('place')})"
    # The tests and the program are of one build.
    if not wrong and not (answer["sources"]["recorded"] == answer["sources"]["program"] == f"{recorded[3] >> 32:08x}"):
        wrong = f"names other sources than those both were built from: {answer['sources']}"
    if wrong and replays.failures:
        shutil.copytree(folder, replays.failures / name / "recorded", dirs_exist_ok=True)
        if answer["out"].is_dir():
            shutil.copytree(answer["out"], replays.failures / name / "replayed", dirs_exist_ok=True)
    shutil.rmtree(answer["out"], ignore_errors=True)
    return name, answer, wrong


def what_a_light_replay_wrote(replays, folder, answer, replayed):
    """What is wrong with the complete stream a light recording's replay left, if anything."""
    if version_of(replayed) != 1:
        return f"the replay wrote a stream of version {version_of(replayed)}"
    if not answer["light"]["call_places_compared"] and any(
            kind == HOST_CALL for _, kind, _, _ in records(words_of(folder))):
        return "no call place was compared"
    twin = folder.with_name(folder.name.replace(LIGHT, TWIN))
    answer["twin"] = twin.is_dir() and folder.name not in OTHER_ORDER
    if answer["twin"]:
        differs = first_difference(by_order(words_of(twin)), by_order(replayed))
        if differs is not None:
            return f"called {answer['verdict']}, and word {differs} of the replay is not that of {twin.name}"
    # V8 settles the promises of the page's asynchronous WebAssembly calls itself.
    # A light recording and its replay leave that out. A complete recording has it,
    # and cannot be replayed without it.
    if any(kind == HOST_READ and payload & 0xFF == WASM_CALL_WENT_ON
           for _, kind, payload, _ in records(words_of(folder))):
        return None
    again = replays.run(answer["out"] / "recording", folder.name, global_file=folder / "global.json")
    wrong = None
    # What the replay of a recording that lacks something writes can lack the same.
    lacks_it_too = folder.name in LACKS and again["verdict"] == "matched_incomplete" and LACKS[folder.name] in again["why"]
    if again["verdict"] != matched_as(replayed) and not lacks_it_too and not replays.is_unsure(again):
        wrong = f"its replay is {again['verdict']} when replayed: {again['why']} ({again.get('place')})"
    else:
        differs = first_difference(replayed, words_of(again["out"] / "recording"))
        if differs is not None:
            wrong = f"the replay of its replay has another word {differs}"
    if wrong and replays.failures and again["out"].is_dir():
        shutil.copytree(again["out"], replays.failures / folder.name / "replayed-again", dirs_exist_ok=True)
    shutil.rmtree(again["out"], ignore_errors=True)
    return wrong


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
    if verdict == "left" and version_of(recorded) == 1:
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


def other_sources(change):
    """|change| in a recording of a browser that was built from other sources."""
    def alter(words):
        words[3] ^= 1 << 32
        return change(words)
    return alter


def other_version(words):
    words[2] += 1
    return 2


def a_full_stack_of_a_development_build(words):
    """Each says how much room there was, and not from where: the high half of its limit is zero."""
    full = [at for at, kind, payload, count in records(words)
            if kind == HOST_READ and payload & 0xFF == 4 and count >= 12]
    for at in full:
        assert words[at + 2] >> 32 == 1, words[at + 2]
        words[at + 2] &= (1 << 32) - 1
    # The first one in a call of V8's, where the room says which call it was.
    first = next((at for at in full if words[at + 7] >> 32), None)
    assert first is not None, f"none of its {len(full)} full stacks is in a call of V8's"
    return first


def check_older_full_stack(replays, folder):
    if replays.simulated:  # its pages run on two stacks, and the test records none that is full
        return []
    return [check_altered(replays, folder, f"{folder.name}, of a development build",
                          a_full_stack_of_a_development_build, "refused",
                          lambda answer, at: "in another form than this version reads" in answer["why"]
                          and answer["word"] == at)]


def blob_with(words, start=b"", inside=b""):
    """The bytes of the stream's first blob that begins with |start| and has |inside|."""
    blobs = []
    for at, kind, payload, count in records(words):
        if kind == BLOB_BEGIN:
            blobs.append([])
        elif kind == BLOB_DATA:
            blobs[-1].append(struct.pack(f"<{count}Q", *words[at + 1:at + 1 + count])[:payload])
    return next(data for data in map(b"".join, blobs) if data.startswith(start) and inside in data)


def module_bytes(words):
    return blob_with(words, start=b"\0asm")


def without_a_call(replays, folder):
    """A copy of a light recording that lacks its last call."""
    altered = words_of(folder)
    drop_last_call(altered)
    broken = replays.scratch / f"without-a-call-{folder.name}"
    write_recording(broken, altered)
    shutil.copy(folder / "global.json", broken)
    return broken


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
    # A program that was left from an earlier build says so, unless it played it all.
    def names_the_build(answer, _):
        sources = answer["sources"]
        return OTHER_BUILD in answer["why"] and sources["recorded"] != sources["program"]

    assert not any(OTHER_BUILD in one for one in checked), checked
    checked.append(check_altered(replays, stack, "another input, of another build",
                                 other_sources(add_to_last_return(1)), "left", names_the_build))
    checked.append(check_altered(replays, stack, "no text for a script, of another build",
                                 other_sources(drop_script), "refused", names_the_build))
    checked.append(check_altered(replays, stack, "the same, of another build", other_sources(lambda words: 0), "matched",
                                 lambda answer, _: answer["why"] == ""))
    checked += check_older_full_stack(replays, folders / "host-inputs-LimitGrowing")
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


def last_place(words):
    """The words of the last place of a light recording that stands for a call."""
    return [at for at, kind, _, count in records(words) if kind == HOST_PLACE and count == 3][-1]


def another_instruction(words):
    at = last_place(words)
    words[at + 2] += 1 << 32
    return at


def another_function(words):
    at = last_place(words)
    words[at + 2] ^= 1
    return at


def drop_last_call(words):
    """Takes out the last call of the browser that has nothing between it and its answer."""
    found = list(records(words))
    call = [index for index, record in enumerate(found) if record[1] == HOST_CALL
            and found[index + 1][1] == HOST_RETURN][-1]
    first, after = found[call][0], found[call + 2][0]
    del words[first:after]
    words[-1] = len(words) - 2
    return first


def a_version_to_come(words):
    words[0] += 9
    return 0


def the_version_before(words):
    words[0] += 2 - version_of(words)
    return 0


def check_light_broken(replays, folders):
    """A light recording holds no step, so what does not fit shows in the next input or call."""
    chosen = [next(iter(sorted(folders.glob(f"{LIGHT}{name}-*")))) for name in ("values", "random-1")]
    checked = []

    def after(answer, at):
        return answer["word"] >= at

    for folder in chosen:
        for name, change, verdict, expect in (
                ("an input", add_to_last_return(1), "left", after),
                ("an input the recording does not hold", drop_last_return, "refused",
                 lambda answer, at: "did not keep a value" in answer["why"]),
                ("another instruction called", another_instruction, "left",
                 lambda answer, at: "from another place" in answer["why"] and after(answer, at)),
                ("another function called", another_function, "left",
                 lambda answer, at: "from another place" in answer["why"] and after(answer, at)),
                ("a call that is missing", drop_last_call, "left", after),
                ("a script the recording does not hold", drop_script, "refused",
                 lambda answer, _: "no text for script" in answer["why"]),
                ("a version to come", a_version_to_come, "refused",
                 lambda answer, _: "the stream is of version" in answer["why"]),
                ("another V8", other_version, "refused",
                 lambda answer, _: "was made by V8" in answer["why"])):
            checked.append(check_altered(replays, folder, f"{folder.name}, {name}", change, verdict, expect))
    checked += check_older_full_stack(replays, folders / f"{LIGHT}LimitGrowing")
    # The recorder that wrote version 2 did not say which arrays were frozen, and
    # no step is compared that would show it.
    folder = next(iter(sorted(folders.glob(f"{LIGHT}objects-*"))))
    checked.append(check_altered(replays, folder, f"{folder.name}, of version 2", the_version_before, "matched_incomplete",
                                 lambda answer, _: "was frozen" in answer["recording_lacks"][0]))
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
            at = first_buffer(words, inline) if version_of(words) == 1 else None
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


def check_cut_in_page_code(replays, folders):
    """A page that runs when its process ends leaves a stream cut in the middle of its code."""
    checked = []

    def cut(source, words):
        folder = replays.scratch / f"cut-{replays.count}"
        write_recording(folder, words)
        manifest = json.loads((folder / "manifest.json").read_text())
        manifest["streams"][0]["state"] = "producer_gone"
        (folder / "manifest.json").write_text(json.dumps(manifest))
        if (source / "global.json").is_file():
            shutil.copy(source / "global.json", folder)
        return folder

    # Every step up to the last word matches, and so does every state up to there.
    # The replay's own recording has all those words and then an end, as its readers need.
    stack = folders / "host-inputs-Replay-values-stack-machine"
    ran, truth = words_of(stack), named_replay_checks.truth_of(stack)
    recipe = named_replay_checks.javascript_recipe(
        stack, [("switch (op)", ["pc", "op", "sp", "count", "limit", "stack"])])
    # The page's decisions stand between the records.
    steps = set(range(len(ran))) - {word for at, _, _, count in records(ran) for word in range(at, at + 1 + count)}
    before = 0
    for part in (3, 6, 9):
        words = ran[:sorted(steps)[len(steps) * part // 10] + 1]
        answer, _, read = named_replay_checks.lines_of(replays, cut(stack, words), recipe, stack.name)
        told = f"a complete recording of {len(words)} words: {answer['verdict']}, {len(read)} states: {answer['why']}"
        assert answer["verdict"] == "matched" and answer["ended_by"] == "process_exit", told
        replayed = words_of(answer["out"] / "recording")
        assert first_difference(words, replayed[:len(words)]) is None, told
        assert whole(replayed) and replayed[-1] == len(replayed) - 2, (told, replayed[-1], len(replayed))
        assert before <= len(read) <= len(truth), told
        assert [named_replay_checks.plain(state["values"]) for state in read] == truth[:len(read)], told
        before = len(read)
        checked.append(told)
    assert before > 100, before
    # A dialog that is open when the process ends leaves the page in a call. The
    # word after a whole record is the one V8 had in progress.
    call = [at + 1 + count for at, kind, _, count in records(ran) if kind == HOST_CALL][-1]
    answer = replays.run(cut(stack, ran[:call] + [0]), stack.name)
    assert answer["verdict"] == "matched" and answer["word"] == call, answer

    # A light recording has no step after its last input, so where the page's code
    # still ran the replay names that input. Where it did not, nothing is missing.
    page = folders / f"{LIGHT}PageOptions"
    ran = words_of(page)
    found = list(records(ran))
    inside = next(at + 1 + count for at, kind, _, count in found[len(found) // 2:] if kind == HOST_RETURN)
    outside = next(at + 1 + count for at, kind, _, count in found if kind == HOST_EXIT)
    for end, verdict in ((inside, "matched_incomplete"), (outside, "matched")):
        answer = replays.run(cut(page, ran[:end] + [0]), page.name)
        told = f"a light recording of {end} words: {answer['verdict']}: {answer['why']}"
        assert answer["verdict"] == verdict and answer["ended_by"] == "process_exit", told
        assert ("the steps after the last input, at word" in answer["why"]) == (verdict != "matched"), told
        checked.append(told)
    for line in checked:
        print("  " + line, flush=True)
    return checked


def check_what_is_not_said(replays, folders):
    """States after the page read what the recording does not say are not called agreed."""
    checked = []
    for name in ("host-inputs-Twin-PageOlderFirstLine", "host-inputs-Light-PageOlderFirstLine"):
        source = blob_with(words_of(folders / name), inside=b"switch (at)").decode("ascii")
        recipe = {"schema": "reb-replay-values-v1", "javascript": [{"names": ["at"], "site": {
            "source_sha256": hashlib.sha256(source.encode("utf-16-le")).hexdigest(),
            "anchor_offset": source.index("switch (at)")}}]}
        answer, _, read = named_replay_checks.lines_of(replays, folders / name, recipe)
        told = f"{name}: {answer['verdict']}, {[(state['values'], state['agreed']) for state in read]}"
        assert answer["verdict"] == "matched_incomplete", told
        assert [(state["values"], state["agreed"]) for state in read] == [([0], True), ([1], True), ([2], False)], told
        checked.append(told)
        print("  " + told, flush=True)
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
        if folder.name in REFUSED:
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
    parser.add_argument("--simulated", action="store_true", help="V8 runs its code in a simulator of another processor")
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
        replays = Replays(args.program.resolve(), scratch, args.report and args.report.resolve().parent / "failed-replays",
                          args.simulated)
        with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
            for name, answer, wrong in pool.map(lambda path: check_recording(replays, path), names):
                tally[answer["verdict"]] += 1
                told[name] = {key: answer.get(key) for key in (
                    "verdict", "why", "word", "place", "recorded_word", "replayed_word", "compared_words",
                    "calls_answered", "records_played", "global", "light", "twin")}
                if wrong:
                    failures.append(f"{name}: {wrong}")
                    print(f"FAIL {failures[-1]}", flush=True)
        print(f"{len(names)} recordings: {dict(tally)}", flush=True)
        light = [answer for answer in told.values() if answer["light"] and answer["verdict"] == "matched"]
        twins = sum(1 for answer in light if answer["twin"])
        print(f"{len(light)} light recordings played, {twins} compared with a complete one", flush=True)
        extra = {}
        for label, check in (
            ("broken", lambda: check_broken(replays, folders, scratch)),
            ("light broken", lambda: check_light_broken(replays, folders)),
            ("crafted", lambda: check_crafted(replays, folders, scratch)),
            ("not whole", lambda: check_not_whole(replays, folders, scratch)),
            ("cut in page code", lambda: check_cut_in_page_code(replays, folders)),
            ("named", lambda: named_replay_checks.check_all(
                replays, folders, lambda folder: module_bytes(words_of(folder)),
                lambda folder: matched_as(words_of(folder)), lambda folder: without_a_call(replays, folder))),
            ("followed", lambda: followed_replay_checks.check_all(
                replays, folders, lambda folder: module_bytes(words_of(folder)),
                lambda folder: matched_as(words_of(folder)))),
            ("what is not said", lambda: check_what_is_not_said(replays, folders)),
            ("host zone", lambda: check_host_zone(replays, folders)),
            ("browser global", lambda: check_browser_global(replays, args.program.resolve(), folders, scratch)),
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
    print(f"Every replay is the recording or is refused by name, "
          f"and {len(extra['broken']) + len(extra['light broken'])} broken inputs were found")


if __name__ == "__main__":
    main()
