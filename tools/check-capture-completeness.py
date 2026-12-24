#!/usr/bin/env python3
"""Drive the real broker, receiver and backend through the ways a capture can end.

A stored session must say, from its files alone, whether it holds everything
its capture produced (protocol/capture-completeness-v1.md). This check authors
the browser's records, runs the real services over them, ends them in each way
a session can end, and reads get_session_completeness and get_session_summary
from the real backend. Only the clean session may read complete; every faulty
one must name its cause and must never read complete. A rebuilt Brave is not
involved: the records are authored here, to the contract.
"""

import argparse
import errno
import json
import os
import platform
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

CANVAS, NETWORK, ARTIFACT, RUNTIME = 1, 9, 11, 12
API_CALL, GAP, CAPTURE_EXCLUSION, CAPTURE_STREAM_END, WEBSOCKET_RECORDER = 1, 7, 36, 54, 55
SESSION, PROCESS = 7, 9
CLEAN_STOP = 1
VALIDATOR = Path(__file__).with_name("validate-evidence-store.py")
CONFIGURATION = {
    "schema": "reb-capture-configuration-v1", "complete_recording": False, "light_recording": False,
    "artifact_receiver": True,
    "category_mask": 4095, "category_mask_complete": True, "duration_limited": False,
    "duration_seconds": None,
    # The launcher writes every key below, and the verdict reads a configuration that lacks one
    # as unreadable: every capture on and every one the browser reported as supported.
    "captures": {"request_content": True, "canvas_images": True, "wasm_dispatch": True,
                 "wasm_call_indirect": True, "wasm_every_record": True, "request_stacks": True,
                 "promise_stacks": True, "js_invocation_sites": True, "browser_internal": True,
                 "extension_traffic": True},
    "support": {"request_content": "on", "canvas_images": "on", "wasm_dispatch": "on",
                "wasm_call_indirect": "on", "request_stacks": "on", "promise_stacks": "on",
                "js_invocation": "armed"},
    "limits": {"wasm_samples_per_function": None, "wasm_samples_per_indirect_site": None,
               "wasm_function_allow": None, "wasm_function_deny": None,
               "wasm_module_allowlist_sha256": None, "js_invocation_sites_sha256": None,
               "artifact_disk_reserve_mib": 4096},
}


def broker_clock_ns():
    """The clock the broker's deadline and arrival times are read from: std::chrono::steady_clock,
    which is CLOCK_MONOTONIC on Linux and CLOCK_MONOTONIC_RAW on macOS. Python's own
    time.monotonic_ns() is mach_absolute_time on macOS, which stops during sleep and so differs
    from it by every second the machine slept since boot."""
    raw = platform.system() == "Darwin"
    return time.clock_gettime_ns(time.CLOCK_MONOTONIC_RAW if raw else time.CLOCK_MONOTONIC)


def record(sequence, category=CANVAS, operation=API_CALL, *, process=PROCESS, payload=b"", time_ns=None,
           artifact=0):
    """`artifact` is the id the header names, as a request body or a captured artifact does. The
    first record of a stream is `connections_looked_for` where a scenario asks for no other one."""
    if sequence == 1 and (category, operation, artifact) == (CANVAS, API_CALL, 0):
        return connections_looked_for(sequence, process=process, time_ns=time_ns)
    data = bytearray(320)
    struct.pack_into("<HHHHIIQQQII", data, 0, 3, 144, category, operation, len(payload), 1, sequence,
                     1000 + sequence if time_ns is None else time_ns, SESSION, process, 3)
    struct.pack_into("<QQQQQ", data, 48, 5, 6, artifact, 0, 0)
    data[144:144 + len(payload)] = payload
    return bytes(data)


def connections_looked_for(sequence, *, process=PROCESS, time_ns=None):
    """The browser's `websocket_recorder` record (protocol/native-websocket-v1.md), state started
    with every flag. Without one the verdict says that connections were not recorded."""
    payload = struct.pack("<HHBB74x", 1, 80, 1, 7)
    data = bytearray(320)
    struct.pack_into("<HHHHIIQQQII", data, 0, 3, 144, NETWORK, WEBSOCKET_RECORDER, len(payload), 0,
                     sequence, 1000 + sequence if time_ns is None else time_ns, SESSION, process, 3)
    data[144:144 + len(payload)] = payload
    return bytes(data)


def stream_end(sequence, first, last, *, drops=0, burned=0, refused=0, unpublished=0, excluded=0,
               reason=CLEAN_STOP, process=PROCESS):
    payload = struct.pack("<HHHHIIQQQQQQ", 1, 64, reason, 0, process, excluded, first, last, drops,
                          burned, refused, unpublished)
    assert len(payload) == 64
    return record(sequence, RUNTIME, CAPTURE_STREAM_END, process=process, payload=payload)


def stream(first, last, *, skip=(), end=True, drops=0, burned=0, refused=0, excluded=0,
           reason=CLEAN_STOP):
    """Sequences first..last of process 9, without `skip`, then its end record."""
    records = [record(n) for n in range(first, last + 1) if n not in skip]
    if end:
        records.append(stream_end(last + 1, first, last, drops=drops, burned=burned, refused=refused,
                                  excluded=excluded, reason=reason))
    return b"".join(records)


def carried_end(sequence, first, last, *, carrier, process=PROCESS, excluded=0, reason=CLEAN_STOP):
    """The end record of `process`'s stream, written in the stream of `carrier`: the browser
    process writes it for a renderer, from the renderer's shared memory."""
    payload = struct.pack("<HHHHIIQQQQQQ", 1, 64, reason, 0, process, excluded, first, last, 0, 0, 0, 0)
    return record(sequence, RUNTIME, CAPTURE_STREAM_END, process=carrier, payload=payload)


def exclusion_record(sequence, *, exclusion_class=65, count=2, process=1, initiator=PROCESS):
    """A capture_exclusion record (protocol/native-network-v3.md): the browser's cumulative count
    of requests it left out for renderer `initiator`, written in the browser's own stream."""
    payload = struct.pack("<HHB3xQ", 1, 16, exclusion_class, count)
    data = bytearray(320)
    struct.pack_into("<HHHHIIQQQII", data, 0, 3, 144, NETWORK, CAPTURE_EXCLUSION, len(payload), 0,
                     sequence, 1000 + sequence, SESSION, process, 0)
    struct.pack_into("<I", data, 136, initiator)
    data[144:144 + len(payload)] = payload
    return bytes(data)


def browser_exclusions(*, excluded=3, last=24, backed=True, **arguments):
    """The browser's own stream (process 1): one exclusion record, its own end record and the end
    record of renderer PROCESS, which names `excluded` numbers. The exclusion record backs that
    count only because it is in the stream that carries the end record."""
    process = arguments.get("process", 1)
    if backed:
        return (exclusion_record(1, **arguments) + stream_end(2, 1, 1, process=process)
                + carried_end(3, 1, last, carrier=process, excluded=excluded))
    return stream_end(1, 1, 0, process=process) + carried_end(2, 1, last, carrier=process,
                                                              excluded=excluded)


class Session:
    """One session folder: the real broker and receiver over authored input."""

    def __init__(self, tools, folder):
        self.tools = tools
        self.root = Path(folder)
        self.events = self.root / "events.jsonl"
        self.artifacts = self.root / "artifacts"

    def broker_command(self):
        return [self.tools.broker, "--store", str(self.events), "--trace-store",
                str(self.root / "origin-trace.jsonl")]

    def configure(self, **changes):
        document = {**CONFIGURATION, **changes}
        (self.root / "capture-configuration-v1.json").write_text(json.dumps(document))

    def broker(self, data):
        """A broker that reads `data` to its end and stops."""
        run = subprocess.run(self.broker_command(), input=data, capture_output=True, timeout=30,
                             check=False)
        return run.returncode

    def receiver(self, *arguments):
        """A receiver that reads the artifact producer's streams to their end."""
        produced = subprocess.run([self.tools.artifact_producer], capture_output=True, timeout=30,
                                  check=True).stdout
        run = subprocess.run([self.tools.receiver, "--store", str(self.artifacts), *arguments],
                             input=produced, capture_output=True, timeout=30, check=False)
        assert run.returncode == 0, run.stderr
        return produced

    def complete_session(self, data):
        self.configure()
        assert self.broker(data) == 0
        self.receiver()

    def stop_record(self, name):
        return json.loads((self.root / name).read_text())

    def backend(self):
        return Backend(self)


class Backend:
    def __init__(self, session):
        self.session = session
        self.child = None

    def __enter__(self):
        root = self.session.root
        endpoint = root / "endpoint"
        self.child = subprocess.Popen(
            [self.session.tools.backend, "--port", "0", "--endpoint-file", str(endpoint),
             "--store", str(self.session.events), "--trace-store", str(root / "origin-trace.jsonl"),
             "--signal-store", str(root / "request-signals.jsonl"),
             "--artifacts", str(self.session.artifacts), "--api-collection", str(root / "collection"),
             "--local-analyst", str(root / "analyst")],
            stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        deadline = time.monotonic() + 15
        while not endpoint.exists():
            assert self.child.poll() is None, "Backend exited before endpoint publication"
            assert time.monotonic() < deadline, "Backend startup timeout"
            time.sleep(0.02)
        self.base = endpoint.read_text().strip()
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        return self

    def get(self, path):
        with self.opener.open(self.base + path, timeout=90) as response:
            return json.load(response)

    def __exit__(self, *_):
        self.child.terminate()
        self.child.wait(timeout=10)


def causes(verdict, certainty=None):
    return [cause["code"] for cause in verdict["causes"]
            if certainty is None or cause["certainty"] == certainty]


def read(session, *, verify=False):
    """The verdict from the real backend. `verify` also reads every stored blob back."""
    with session.backend() as backend:
        verdict = backend.get("/api/session/completeness" + ("?verify=contents" if verify else ""))
        summary = backend.get("/api/session/summary")
    assert verdict["schema"] == "reb-capture-completeness-v1", verdict
    # The summary never reads stored contents, so it may say less than a read that did.
    if not verify:
        assert summary["completeness"]["verdict"] == verdict["verdict"], (summary["completeness"], verdict)
        assert summary["completeness"]["qualifier"] == verdict["qualifier"], (summary["completeness"], verdict)
    return verdict


def faulty(session, code, *, state=None, verify=False):
    """The verdict is not complete and names `code`: `incomplete` when some cause is a proven
    loss, `unproven` when every cause only cannot be shown."""
    verdict = read(session, verify=verify)
    word = "incomplete" if causes(verdict, "loss") else "unproven"
    assert verdict["verdict"] == word, verdict
    assert verdict["qualifier"] is None, verdict
    assert code in causes(verdict), (code, verdict["causes"])
    if state:
        assert verdict["capture"] == state, verdict
    return verdict


def validate(store):
    result = subprocess.run([sys.executable, str(VALIDATOR), str(store)], capture_output=True,
                            text=True, timeout=30, check=False)
    assert result.returncode == 0, result.stderr


def clean_stop(tools, folder):
    """Stream 9 issued 1 to 24 and the store holds all 24: the ledger closes
    exactly with nothing to explain."""
    session = Session(tools, folder)
    session.complete_session(stream(1, 24))
    verdict = read(session)
    assert verdict["verdict"] == "complete", verdict
    assert verdict["capture"] == "ended_clean" and verdict["causes"] == [], verdict
    # The stored files are there but were not read back, and the word says so.
    assert verdict["qualifier"] == "stored files present, contents not checked", verdict
    assert verdict["receiver"]["artifact_store"]["contents"]["state"] == "not_checked", verdict
    assert verdict["receiver"]["artifact_store"]["manifest"]["entries"] == "3", verdict
    verified = read(session, verify=True)
    assert verified["verdict"] == "complete" and verified["qualifier"] is None, verified
    assert verified["receiver"]["artifact_store"]["contents"] == {"state": "checked"}, verified
    span = verdict["streams"]["listed"][0]["spans"][0]
    assert (span["issued"], span["stored"], span["burned"], span["missing"]) == \
        ("24", "24", "0", "0"), span
    stop = session.stop_record("events.jsonl.broker-stop-v1.json")
    assert (stop["state"], stop["clean"], stop["reason"]) == ("stopped", True, "end_of_stream"), stop
    assert stop["stores"]["events_bytes"] == session.events.stat().st_size, stop
    assert stop["durability"]["synced"] is True and stop["counters"]["stream_ends"] == 1, stop
    assert stop["connection"] == {"authenticated": False, "records_received": 0}, stop
    assert stop["browser_connected"] is False, stop
    assert stop["drain"]["partial_bytes"] == 0, stop
    receiver = session.stop_record("artifacts/receiver-stop-v1.json")
    assert (receiver["state"], receiver["clean"]) == ("stopped", True), receiver
    assert receiver["artifacts"]["manifest_bytes"] == (session.artifacts / "manifest.jsonl").stat().st_size, \
        receiver
    assert receiver["recovery"] == {"removed_stream_files": 0, "recovered_manifest_bytes": 0,
                                    "earlier_runs_killed": 0}, receiver
    validate(session.events)


def burned_numbers(tools, folder):
    """Five numbers a producer calls burned leave holes the store cannot tell from lost
    events, so they are never proof: the session reads incomplete, unproven, not lost."""
    session = Session(tools, folder)
    session.complete_session(stream(1, 24, skip=(3, 7, 11, 15, 19), burned=5))
    verdict = faulty(session, "burned_numbers_unverified")
    assert causes(verdict, "loss") == [] and causes(verdict, "unproven") == \
        ["burned_numbers_unverified"], verdict["causes"]
    # Two lost events counted as burned close the same ledger: still incomplete.
    session = Session(tools, Path(folder) / "second")
    session.root.mkdir()
    session.complete_session(stream(1, 24, skip=(3, 7, 11), burned=3))
    faulty(session, "burned_numbers_unverified")


def overclaimed_ledger(tools, folder):
    """Counts that add up to more than the stream issued, up to a wrapped counter, are named."""
    for index, counts in enumerate(({"burned": 2 ** 64 - 1}, {"drops": 30}, {"refused": 2 ** 63})):
        session = Session(tools, Path(folder) / str(index))
        session.root.mkdir()
        session.complete_session(stream(1, 24, **counts))
        verdict = faulty(session, "stream_ledger_overclaims")
        cause = next(c for c in verdict["causes"] if c["code"] == "stream_ledger_overclaims")
        assert cause["certainty"] == "unproven", cause


def exclusions_only(tools, folder):
    session = Session(tools, folder)
    session.complete_session(stream(1, 24))
    session.configure(captures={**CONFIGURATION["captures"], "request_stacks": False})
    verdict = read(session)
    assert verdict["verdict"] == "complete_with_named_exclusions", verdict
    assert causes(verdict) == ["captures_disabled"], verdict["causes"]
    assert verdict["causes"][0]["captures"] == ["request_stacks"], verdict["causes"]


def capture_limits(tools, folder):
    """A deny list, an allowlist, a sample cap, a time limit and a category mask are named."""
    session = Session(tools, folder)
    session.complete_session(stream(1, 24))
    limits = {"wasm_samples_per_function": None, "wasm_samples_per_indirect_site": None,
              "wasm_function_allow": None, "wasm_function_deny": None,
              "wasm_module_allowlist_sha256": None, "js_invocation_sites_sha256": None,
              "artifact_disk_reserve_mib": 4096}
    for name, value in (("wasm_function_deny", "3,4"), ("wasm_function_allow", "7"),
                        ("wasm_samples_per_function", 1), ("wasm_samples_per_indirect_site", 2),
                        ("wasm_module_allowlist_sha256", "ab" * 32),
                        ("js_invocation_sites_sha256", "cd" * 32)):
        session.configure(captures=CONFIGURATION["captures"], limits={**limits, name: value},
                          duration_limited=False)
        verdict = read(session)
        assert verdict["verdict"] == "complete_with_named_exclusions", (name, verdict)
        assert causes(verdict) == ["capture_limits"], (name, verdict["causes"])
        assert verdict["causes"][0]["limits"] == [name], verdict["causes"]
    session.configure(captures=CONFIGURATION["captures"], limits=limits, duration_limited=True,
                      duration_seconds=30)
    verdict = read(session)
    assert verdict["verdict"] == "complete_with_named_exclusions", verdict
    assert verdict["causes"][0]["limits"] == ["duration_seconds"], verdict["causes"]
    session.configure(captures=CONFIGURATION["captures"], limits=limits, category_mask=5,
                      category_mask_complete=False)
    verdict = read(session)
    assert verdict["verdict"] == "complete_with_named_exclusions", verdict
    assert verdict["causes"][0]["captures"] == ["category_mask"], verdict["causes"]
    # A configuration that does not say which limits it set is not "no limits".
    document = json.loads((session.root / "capture-configuration-v1.json").read_text())
    del document["limits"]
    (session.root / "capture-configuration-v1.json").write_text(json.dumps(document))
    faulty(session, "configuration_unreadable")


def missing_end_record(tools, folder):
    session = Session(tools, folder)
    session.complete_session(stream(1, 24, skip=(3, 7, 11, 15, 19), end=False))
    verdict = faulty(session, "browser_end_missing", state="ended_clean")
    assert causes(verdict, "loss") == [], "holes alone are never named loss"
    cause = next(c for c in verdict["causes"] if c["code"] == "browser_end_missing")
    assert cause["streams"][0]["process_id"] == PROCESS and "did not report" in cause["message"], cause
    assert verdict["streams"]["unreported"] == "1", verdict["streams"]


def drop_count(tools, folder):
    session = Session(tools, folder)
    session.complete_session(stream(1, 24, skip=(3, 7, 11, 15, 19, 20, 21), burned=5, drops=2))
    verdict = faulty(session, "queue_drops")
    cause = next(c for c in verdict["causes"] if c["code"] == "queue_drops")
    assert cause["count"] == "2" and cause["streams"][0]["process_id"] == PROCESS, cause


def named_gap_is_no_drop(tools, folder):
    """A sampling window that filled, and a full queue, in one stream: two numbers everywhere."""
    session = Session(tools, folder)
    vm, reason = 10, b"native_wasm_dispatch_budget_incomplete"
    named = record(24, vm, GAP, payload=reason)
    session.complete_session(stream(1, 23) + named + named + stream_end(25, 1, 24))
    stopped = session.stop_record("events.jsonl.broker-stop-v1.json")
    counters = stopped["counters"]
    assert stopped["schema"] == "reb-broker-stop-v2" and counters["named_gaps"] == 2, stopped
    assert counters["queue_drops"] == 0, counters
    verdict = read(session)
    assert causes(verdict, "loss") == ["named_gap"], verdict["causes"]
    assert verdict["causes"][0]["count"] == "2", verdict["causes"]
    with session.backend() as backend:
        window = backend.get("/api/events?limit=100")
        checks = [check["code"] for check in backend.get("/api/session/summary")["checks"]]
    assert window["queue_drops"] == "0" and window["named_gaps"][0]["count"] == "2", window
    assert "named_gap" in checks and "queue_drops" not in checks, checks

    second = Path(folder) / "second"
    second.mkdir()
    dropped = Session(tools, second)
    dropped.complete_session(stream(1, 23) + named + record(24, vm, GAP, payload=b"3") + stream_end(25, 1, 24))
    counters = dropped.stop_record("events.jsonl.broker-stop-v1.json")["counters"]
    assert (counters["named_gaps"], counters["queue_drops"]) == (1, 3), counters
    found = {cause["code"]: cause["count"] for cause in read(dropped)["causes"] if cause["certainty"] == "loss"}
    assert found["named_gap"] == "1" and found["broker_queue_drops"] == found["queue_drops"] == "3", found


def start_and_end_loss(tools, folder):
    """The formula that counted holes inside the stored range cannot see these."""
    session = Session(tools, folder)
    data = b"".join(record(n) for n in range(3, 25)) + stream_end(31, 1, 30)
    session.complete_session(data)
    verdict = faulty(session, "stream_records_missing")
    cause = next(c for c in verdict["causes"] if c["code"] == "stream_records_missing")
    assert cause["count"] == "8", cause  # 1, 2 before the first stored; 25 to 30 after the last
    assert cause["streams"][0]["process_id"] == PROCESS, cause
    span = verdict["streams"]["listed"][0]["spans"][0]
    assert (span["first_sequence"], span["last_sequence"], span["missing"]) == ("1", "30", "8"), span


def broker_killed(tools, folder):
    session = Session(tools, folder)
    session.configure()
    session.receiver()
    child = subprocess.Popen(session.broker_command(), stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                             stderr=subprocess.DEVNULL)
    child.stdin.write(stream(1, 24, burned=0))
    child.stdin.flush()
    deadline = time.monotonic() + 10
    while not (session.events.exists() and session.events.stat().st_size >= 24 * 320 // 2):
        assert time.monotonic() < deadline, "the broker stored nothing"
        time.sleep(0.02)
    os.kill(child.pid, signal.SIGKILL)
    child.wait(timeout=10)
    stop = session.stop_record("events.jsonl.broker-stop-v1.json")
    assert stop["state"] == "running", "a killed broker leaves the record it started with"
    verdict = faulty(session, "broker_not_stopped", state="ended_unclean")
    assert verdict["verdict"] != "complete"


def receiver_killed(tools, folder):
    session = Session(tools, folder)
    session.configure()
    assert session.broker(stream(1, 24)) == 0
    produced = subprocess.run([tools.artifact_producer], capture_output=True, timeout=30,
                              check=True).stdout
    child = subprocess.Popen([tools.receiver, "--store", str(session.artifacts)], stdin=subprocess.PIPE,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    child.stdin.write(produced)
    child.stdin.flush()
    manifest = session.artifacts / "manifest.jsonl"
    deadline = time.monotonic() + 10
    while not (manifest.exists() and len(manifest.read_text().splitlines()) == 3):
        assert time.monotonic() < deadline, "the receiver stored nothing"
        time.sleep(0.02)
    os.kill(child.pid, signal.SIGKILL)
    child.wait(timeout=10)
    assert session.stop_record("artifacts/receiver-stop-v1.json")["state"] == "running"
    faulty(session, "receiver_not_stopped")


def torn_last_line(tools, folder):
    session = Session(tools, folder)
    session.complete_session(stream(1, 24))
    with session.events.open("ab") as events:
        events.write(b'{"protocol_version":3,"category":"canvas","type":"api_c')
    verdict = faulty(session, "torn_last_record")
    assert "store_extended" in causes(verdict), "bytes after the broker's stop are named too"


def missing_records(tools, folder):
    """Lines cut out of the store after the broker wrote it."""
    session = Session(tools, folder)
    session.complete_session(stream(1, 24))
    lines = session.events.read_bytes().splitlines(keepends=True)
    session.events.write_bytes(b"".join(lines[:10]))
    faulty(session, "store_truncated")


def old_session(tools, folder):
    """A session recorded before stop records: events and nothing else."""
    session = Session(tools, folder)
    assert session.broker(stream(1, 24, skip=(5,), end=False)) == 0
    (session.root / "events.jsonl.broker-stop-v1.json").unlink()
    verdict = faulty(session, "broker_stop_missing")
    assert {"broker_stop_missing", "receiver_stop_missing", "configuration_missing",
            "browser_end_missing"} <= set(causes(verdict)), verdict["causes"]
    assert verdict["capture"] == "unknown", verdict


def no_event_store(tools, folder):
    session = Session(tools, folder)
    verdict = faulty(session, "no_event_store")
    assert verdict["streams"]["reported"] == "0", verdict


def stores_that_are_gone(tools, folder):
    """A store the broker's stop record says it wrote is missed by name when it is not there."""
    session = Session(tools, folder)
    # The second record names the first as its parent, which is one link in the trace store.
    records = bytearray(stream(1, 24))
    struct.pack_into("<Q", records, 320 + 72, 1)
    session.complete_session(bytes(records))
    trace = session.root / "origin-trace.jsonl"
    links = trace.read_bytes()
    assert links.count(b"\n") == 1, links
    assert read(session)["verdict"] == "complete"
    for change, code in ((trace.unlink, "derived_store_missing"),
                         (lambda: trace.write_bytes(b"x" * (len(links) - 1) + b"\n"),
                          "derived_store_damaged")):
        change()
        found = cause_of(faulty(session, code), code)
        assert found["certainty"] == "unproven" and found["file"] == trace.name, found
        trace.write_bytes(links)
        assert read(session)["verdict"] == "complete"
    session.events.unlink()
    verdict = faulty(session, "store_missing")
    assert verdict["verdict"] == "incomplete", verdict
    assert "events.jsonl" in cause_of(verdict, "store_missing")["message"], verdict


def cleared_session(tools, folder):
    """A clear's journal line, as protocol/capture-completeness-v1.md writes it."""
    session = Session(tools, folder)
    session.complete_session(stream(1, 24))
    size = session.events.stat().st_size
    journal = session.root / "events.jsonl.cleared-v1.jsonl"
    journal.write_text(json.dumps({"schema": "reb-clear-journal-v1", "time_unix_ms": 1,
                                   "events_bytes": size, "origin_trace_bytes": 0,
                                   "request_signal_bytes": 0}) + "\n")
    session.events.write_bytes(b"")
    verdict = faulty(session, "evidence_cleared")
    cause = next(c for c in verdict["causes"] if c["code"] == "evidence_cleared")
    assert cause["count"] == "1" and cause["events_bytes"] == str(size), cause


def fill_volume(mount):
    """Writes zero-filled files until the volume refuses even one more byte, and returns them.
    The sizes step down from a megabyte to one byte so a volume of any block size ends with no
    room left. A runner whose image is already full refuses the first file itself: that is the
    state wanted, so a refusal for lack of space is the end of the fill and never an error."""
    made = []
    for size in (1 << 20, 1 << 16, 1 << 12, 1 << 9, 1):
        path = mount / f"filler-{len(made)}"
        made.append(path)
        try:
            with path.open("wb") as handle:
                while True:
                    handle.write(bytes(size))
                    handle.flush()
        except OSError as error:
            if error.errno != errno.ENOSPC:
                raise
    return made


def full_disk(tools, folder):
    """A volume that fills while the broker runs. The stop record was written in
    place over blocks the broker allocated at start, so it still lands."""
    if platform.system() != "Darwin" or shutil.which("hdiutil") is None:
        return "skipped: a full APFS volume needs macOS hdiutil"
    image = Path(folder) / "small.dmg"
    mount = Path(folder) / "volume"
    mount.mkdir()
    created = subprocess.run(["hdiutil", "create", "-size", "12m", "-fs", "APFS", "-volname", "reb-full",
                              str(image)], capture_output=True, text=True, check=False)
    if created.returncode != 0:
        return f"skipped: hdiutil cannot create an APFS image ({created.stderr.strip()[:80]})"
    attached = subprocess.run(["hdiutil", "attach", "-nobrowse", "-mountpoint", str(mount), str(image)],
                              capture_output=True, text=True, check=False)
    if attached.returncode != 0:
        return f"skipped: hdiutil cannot attach the image ({attached.stderr.strip()[:80]})"
    try:
        session = Session(tools, mount)
        session.configure()
        child = subprocess.Popen(session.broker_command(), stdin=subprocess.PIPE,
                                 stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        deadline = time.monotonic() + 10
        stop_path = session.root / "events.jsonl.broker-stop-v1.json"
        while not stop_path.exists():
            assert time.monotonic() < deadline, "the broker did not start"
            time.sleep(0.02)
        # Fill the volume to the last byte, then send more than what is left could hold: a line
        # of the store is at least a hundred bytes, so a record for every 100 free bytes and
        # four hundred more cannot fit.
        fillers = fill_volume(mount)
        left = shutil.disk_usage(mount).free
        try:
            child.stdin.write(stream(1, 400 + min(left // 100, 100_000)))
            child.stdin.close()
        except BrokenPipeError:
            pass
        child.wait(timeout=30)
        error = child.stderr.read().decode()
        assert child.returncode != 0, "a failed store write fails the broker"
        stop = json.loads(stop_path.read_text())
        assert stop["state"] == "failed" and stop["reason"] == "store_write_error", (stop, error)
        assert stop["clean"] is False and stop["detail"], stop
        for filler in fillers:
            filler.unlink(missing_ok=True)
        verdict = faulty(session, "store_write_failed", state="ended_unclean")
        assert verdict["verdict"] == "incomplete"
    finally:
        subprocess.run(["hdiutil", "detach", "-force", str(mount)], capture_output=True, check=False)
    return None


class SocketBroker:
    """The real broker in socket mode, as the launcher runs it, and the browser's end of it."""

    HELLO_MAGIC = 0x52454249

    def __init__(self, session, *, drain_seconds=None, duration=3600):
        self.session = session
        self.directory = tempfile.mkdtemp(prefix="reb-s-", dir="/tmp")
        self.path = os.path.join(self.directory, "b.sock")
        self.token = os.path.join(self.directory, "token")
        command = [session.tools.broker, "--store", str(session.events), "--trace-store",
                   str(session.root / "origin-trace.jsonl"), "--socket", self.path,
                   "--token-file", self.token, "--session-id", str(SESSION), "--category-mask",
                   "4095", "--duration-seconds", str(duration)]
        if drain_seconds:
            command += ["--drain-seconds", str(drain_seconds)]
        self.child = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        deadline = time.monotonic() + 10
        while not (os.path.exists(self.path) and os.path.exists(self.token)):
            assert self.child.poll() is None, self.child.stderr.read()
            assert time.monotonic() < deadline, "the broker did not listen"
            time.sleep(0.01)
        self.client = None
        # Set by connect(): the broker's deadline is the duration after it.
        self.started_ns = None

    def connect(self, *, hello=True):
        self.client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        deadline = time.monotonic() + 10
        while self.client.connect_ex(self.path) != 0:
            assert time.monotonic() < deadline, "the broker refused the connection"
            time.sleep(0.01)
        if hello:
            token = bytes.fromhex(Path(self.token).read_text().strip())
            assert len(token) == 32, token
            self.client.sendall(struct.pack("<IHHQ32s16s", self.HELLO_MAGIC, 1, 64, SESSION, token,
                                            bytes(16)))
            self.started_ns = broker_clock_ns()
        return self.client

    def wait_until(self, seconds):
        """Waits until this long after the browser connected."""
        while broker_clock_ns() < self.started_ns + int(seconds * 1_000_000_000):
            time.sleep(0.005)

    def send(self, data):
        self.client.sendall(data)

    def signal(self, number):
        self.child.send_signal(number)

    def close(self):
        if self.client is not None:
            self.client.close()
            self.client = None

    def finish(self, timeout=20):
        """Waits for the broker to stop; its exit status and how long it took."""
        started = time.monotonic()
        try:
            self.child.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            raise AssertionError("the broker did not stop") from None
        finally:
            self.close()
            if self.child.poll() is None:
                self.child.kill()
        return self.child.returncode, time.monotonic() - started

    def cleanup(self):
        self.close()
        if self.child.poll() is None:
            self.child.kill()
            self.child.wait(timeout=10)
        shutil.rmtree(self.directory, ignore_errors=True)


def lines(session):
    return len(session.events.read_bytes().splitlines()) if session.events.exists() else 0


def socket_session(tools, folder, **options):
    session = Session(tools, folder)
    session.configure()
    return session, SocketBroker(session, **options)


def whole_stream(first, last, *, process=PROCESS):
    return b"".join(record(n, process=process) for n in range(first, last + 1))


def drain_after_a_burst(tools, folder):
    """Records the browser sent just before the stop are in the socket when SIGTERM arrives."""
    session, broker = socket_session(tools, folder)
    try:
        broker.connect()
        broker.send(whole_stream(1, 400) + stream_end(401, 1, 400))
        broker.signal(signal.SIGTERM)
        time.sleep(0.05)
        broker.close()
        code, _ = broker.finish()
        assert code == 0, broker.child.stderr.read()
        assert lines(session) == 401, f"{lines(session)} of 401 records were stored"
        stop = session.stop_record("events.jsonl.broker-stop-v1.json")
        assert (stop["reason"], stop["clean"]) == ("stop_signal", True), stop
        assert stop["drain"]["attempted"] and stop["drain"]["completed"], stop
        assert stop["browser_connected"] is True, stop
        assert (stop["drain"]["kind"], stop["drain"]["browser_open"]) == ("session_end", False), stop
        # Whether the burst was read before the signal or by the drain depends on timing; the
        # drain never counts more end records than the broker accepted.
        assert 0 <= stop["drain"]["stream_ends"] <= stop["counters"]["stream_ends"] == 1, stop
        assert stop["connection"] == {"authenticated": True, "records_received": 401}, stop
        session.receiver()
        verdict = read(session)
        assert verdict["verdict"] == "complete", verdict
    finally:
        broker.cleanup()


def end_record_after_the_signal(tools, folder):
    """A browser sends its stream end while it shuts down, after the broker was signalled:
    300 ms of silence did not end the drain, the browser closing did."""
    session, broker = socket_session(tools, folder)
    try:
        broker.connect()
        broker.send(whole_stream(1, 24))
        time.sleep(0.2)
        broker.signal(signal.SIGTERM)
        time.sleep(0.8)
        assert broker.child.poll() is None, "the broker stopped reading while the browser was connected"
        broker.send(stream_end(25, 1, 24))
        time.sleep(0.05)
        broker.close()
        code, _ = broker.finish()
        assert code == 0, broker.child.stderr.read()
        assert lines(session) == 25, "the end record sent after the signal was not stored"
        stop = session.stop_record("events.jsonl.broker-stop-v1.json")
        assert stop["drain"]["completed"] and stop["drain"]["records"] >= 1, stop
        assert stop["counters"]["stream_ends"] == 1, stop
        # The end record came after the signal, so the drain itself read it.
        assert (stop["drain"]["kind"], stop["drain"]["stream_ends"]) == ("session_end", 1), stop
        session.receiver()
        assert read(session)["verdict"] == "complete"
    finally:
        broker.cleanup()


def stop_before_the_connection_is_accepted(tools, folder):
    """The browser connected and sent its hello and its records, and the stop reached the broker
    before it had accepted the connection or read the hello. A stop wins every wait, so the
    broker must still take the connection in and drain it, not leave what the browser sent in
    the socket. The broker is held still with SIGSTOP so the order is the one wanted."""
    session, broker = socket_session(tools, folder)
    try:
        broker.child.send_signal(signal.SIGSTOP)
        time.sleep(0.1)
        broker.connect()
        broker.send(whole_stream(1, 24) + stream_end(25, 1, 24))
        broker.signal(signal.SIGTERM)
        broker.child.send_signal(signal.SIGCONT)
        time.sleep(0.3)
        broker.close()
        code, _ = broker.finish()
        assert code == 0, broker.child.stderr.read()
        assert lines(session) == 25, f"{lines(session)} of 25 records were stored"
        stop = session.stop_record("events.jsonl.broker-stop-v1.json")
        assert stop["drain"]["attempted"] and stop["drain"]["completed"], stop
        assert stop["connection"] == {"authenticated": True, "records_received": 25}, stop
        session.receiver()
        assert read(session)["verdict"] == "complete"
    finally:
        broker.cleanup()


def silent_connection_does_not_hold_the_stop(tools, folder):
    """A browser that connected and never sent its hello cannot hold a stopped broker: the
    short wait for a hello that was already in the socket ends within a fraction of a second."""
    session, broker = socket_session(tools, folder)
    try:
        broker.connect(hello=False)
        time.sleep(0.2)
        broker.signal(signal.SIGTERM)
        code, took = broker.finish(timeout=10)
        assert took < 3, f"the broker took {took:.1f} s to stop for a silent connection"
        stop = session.stop_record("events.jsonl.broker-stop-v1.json")
        assert stop["reason"] == "stop_signal", stop
        assert stop["connection"]["authenticated"] is False, stop
    finally:
        broker.cleanup()


def sender_continues_after_the_signal(tools, folder):
    """A producer that keeps sending through its own shutdown is read to its last record."""
    session, broker = socket_session(tools, folder)
    try:
        broker.connect()
        broker.send(whole_stream(1, 10))
        broker.signal(signal.SIGTERM)
        for first in range(11, 41, 10):
            time.sleep(0.4)
            broker.send(whole_stream(first, first + 9))
        broker.send(stream_end(41, 1, 40))
        broker.close()
        code, _ = broker.finish()
        assert code == 0, broker.child.stderr.read()
        assert lines(session) == 41, f"{lines(session)} of 41 records were stored"
        session.receiver()
        assert read(session)["verdict"] == "complete"
    finally:
        broker.cleanup()


def silent_browser_is_bounded_and_named(tools, folder):
    """A connected browser that never closes holds the broker for the drain bound, no longer,
    and the stop record says the drain did not complete."""
    session, broker = socket_session(tools, folder, drain_seconds=2)
    try:
        broker.connect()
        broker.send(whole_stream(1, 24) + stream_end(25, 1, 24))
        time.sleep(0.2)
        broker.signal(signal.SIGTERM)
        code, elapsed = broker.finish()
        assert code == 0, broker.child.stderr.read()
        assert 1.8 <= elapsed <= 8, f"the drain ran {elapsed:.1f} s, not its 2 s bound"
        assert lines(session) == 25
        stop = session.stop_record("events.jsonl.broker-stop-v1.json")
        assert stop["drain"]["attempted"] and stop["drain"]["completed"] is False, stop
        assert "drain bound" in stop["detail"], stop
        # The browser was connected, and the broker says it still was when it gave up.
        assert stop["browser_connected"] is True and stop["connection"]["authenticated"] is True, stop
        assert (stop["drain"]["kind"], stop["drain"]["browser_open"]) == ("session_end", True), stop
        session.receiver()
        verdict = faulty(session, "broker_drain_incomplete")
        assert causes(verdict, "loss") == [], verdict["causes"]
    finally:
        broker.cleanup()


def connection_ends_inside_a_record(tools, folder):
    """The browser dies mid-record with no stop signal: the broken record is named."""
    session, broker = socket_session(tools, folder)
    try:
        broker.connect()
        broker.send(whole_stream(1, 10) + record(11)[:100])
        time.sleep(0.2)
        broker.close()
        code, _ = broker.finish()
        assert code != 0, "a connection that ended inside a record is not a clean end"
        assert lines(session) == 10
        stop = session.stop_record("events.jsonl.broker-stop-v1.json")
        assert stop["reason"] == "read_error" and stop["drain"]["partial_bytes"] == 100, stop
        session.receiver()
        verdict = faulty(session, "broker_partial_record")
        assert "broker_stopped_unclean" in causes(verdict), verdict["causes"]
    finally:
        broker.cleanup()


def stop_with_a_partial_record_buffered(tools, folder):
    """SIGTERM arrives while half a record sits in the broker's buffer and the browser then closes."""
    session, broker = socket_session(tools, folder)
    try:
        broker.connect()
        broker.send(whole_stream(1, 10) + record(11)[:100])
        time.sleep(0.2)
        broker.signal(signal.SIGTERM)
        time.sleep(0.3)
        broker.close()
        broker.finish()
        stop = session.stop_record("events.jsonl.broker-stop-v1.json")
        assert stop["drain"]["attempted"] and stop["drain"]["completed"] is False, stop
        assert stop["drain"]["partial_bytes"] == 100 and lines(session) == 10, stop
        session.receiver()
        verdict = faulty(session, "broker_drain_incomplete")
        assert "100 bytes" in next(c["message"] for c in verdict["causes"]
                                   if c["code"] == "broker_drain_incomplete"), verdict["causes"]
    finally:
        broker.cleanup()


def capture_stop_with_the_browser_running(tools, folder):
    """SIGUSR1 stops capture while the browser carries on: the broker reads what was sent, does
    not wait for a browser that is not going away, and the stop is named as what it is: a named
    exclusion, never a loss and never a drain that failed. The streams the browser still has open
    could not report, which is named too."""
    session, broker = socket_session(tools, folder)
    try:
        broker.connect()
        broker.send(whole_stream(1, 24))
        time.sleep(0.2)
        broker.signal(signal.SIGUSR1)
        code, elapsed = broker.finish()
        assert code == 0 and elapsed < 10, (code, elapsed)
        assert lines(session) == 24
        stop = session.stop_record("events.jsonl.broker-stop-v1.json")
        assert stop["reason"] == "stop_signal" and stop["drain"]["completed"] is False, stop
        assert stop["browser_connected"] is True, stop
        assert (stop["drain"]["kind"], stop["drain"]["browser_open"]) == ("capture_stop", True), stop
        session.receiver()
        verdict = read(session)
        assert verdict["verdict"] == "complete_with_named_exclusions", verdict
        assert set(causes(verdict, "exclusion")) >= {"browser_running_at_stop", "streams_open_at_stop"}, \
            verdict["causes"]
        assert causes(verdict, "loss") == [] and causes(verdict, "unproven") == [], verdict["causes"]
        # The exclusion says what is proven: the stream is whole from 1 up to its highest number.
        open_streams = next(c for c in verdict["causes"] if c["code"] == "streams_open_at_stop")
        assert open_streams["streams"][0]["recorded_whole_up_to"] == "24", open_streams
        assert "up to number 24" in open_streams["message"], open_streams
    finally:
        broker.cleanup()


def capture_stop_over_a_stream_that_cannot_be_shown_whole(tools, folder):
    """The same stop is not an excuse for a stream the store cannot show whole: one with a missing
    sequence number, or one that does not start at 1, may have lost records before the stop, and
    reads unproven (browser_end_missing), never an exclusion."""
    for name, numbers in (("a hole", [n for n in range(1, 25) if n != 12]),
                          ("a start after 1", list(range(2, 25))),
                          ("a hole and a late start", [n for n in range(3, 25) if n != 12])):
        attempt_folder = Path(folder) / name.replace(" ", "-")
        attempt_folder.mkdir()
        session, broker = socket_session(tools, attempt_folder)
        try:
            broker.connect()
            broker.send(b"".join(record(n) for n in numbers))
            time.sleep(0.2)
            broker.signal(signal.SIGUSR1)
            code, elapsed = broker.finish()
            assert code == 0 and elapsed < 10, (name, code, elapsed)
            assert lines(session) == len(numbers), name
            session.receiver()
            verdict = read(session)
            assert verdict["verdict"] == "unproven", (name, verdict)
            assert "streams_open_at_stop" not in causes(verdict), (name, verdict["causes"])
            assert "browser_end_missing" in causes(verdict, "unproven"), (name, verdict["causes"])
            assert causes(verdict, "loss") == [], (name, verdict["causes"])
            assert "browser_running_at_stop" in causes(verdict, "exclusion"), (name, verdict["causes"])
        finally:
            broker.cleanup()


def deadline_reads_the_end_records_the_browser_writes_at_it(tools, folder):
    """The browser knows the deadline too and ends its streams at it, then keeps the connection.
    The broker waits for those end records, stops a moment after the last, and does not wait for
    the browser to close. The stop is named and the stream is reported, so nothing is unproven."""
    duration = 2
    session, broker = socket_session(tools, folder, duration=duration)
    try:
        broker.connect()
        broker.send(whole_stream(1, 24))
        broker.wait_until(duration + 0.4)
        assert broker.child.poll() is None, "the broker stopped at the deadline without waiting"
        broker.send(stream_end(25, 1, 24, reason=3))
        code, elapsed = broker.finish(timeout=20)
        assert code == 0, broker.child.stderr.read()
        # The end record came a fraction of a second after the deadline, and the broker left
        # within a second of it instead of waiting for the connection to close.
        assert elapsed < 3, f"the broker took {elapsed:.1f} s after the end record"
        assert lines(session) == 25, "the end record the browser wrote at the deadline was not stored"
        stop = session.stop_record("events.jsonl.broker-stop-v1.json")
        assert stop["reason"] == "session_expired" and stop["clean"] is True, stop
        assert (stop["drain"]["kind"], stop["drain"]["browser_open"]) == ("deadline", True), stop
        assert stop["drain"]["stream_ends"] == 1 and stop["counters"]["stream_ends"] == 1, stop
        session.receiver()
        verdict = read(session)
        assert verdict["verdict"] == "complete_with_named_exclusions", verdict
        assert causes(verdict) == ["browser_running_at_stop"], verdict["causes"]
        assert verdict["streams"]["reported"] == "1" and verdict["streams"]["unreported"] == "0"
        span = verdict["streams"]["listed"][0]["spans"][0]
        assert span["reason"] == "session_expired" and span["missing"] == "0", span
    finally:
        broker.cleanup()


def deadline_counts_from_the_browsers_connection(tools, folder):
    """A browser that took most of the time limit to start still gets all of it, and ends its
    streams a moment before the broker's own deadline. The broker keeps reading until then and
    does not wait for another end record."""
    duration = 2
    session, broker = socket_session(tools, folder, duration=duration)
    try:
        time.sleep(1.5)
        broker.connect()
        broker.send(whole_stream(1, 24))
        broker.wait_until(duration - 0.4)
        broker.send(stream_end(25, 1, 24, reason=3))
        code, elapsed = broker.finish(timeout=20)
        assert code == 0, broker.child.stderr.read()
        assert 0.2 < elapsed < 3, f"the broker stopped {elapsed:.1f} s after the end record"
        stop = session.stop_record("events.jsonl.broker-stop-v1.json")
        assert stop["reason"] == "session_expired" and stop["clean"] is True, stop
        # The end record came while the session still ran, so the drain read none.
        assert (stop["drain"]["kind"], stop["drain"]["stream_ends"]) == ("deadline", 0), stop
        assert stop["counters"]["stream_ends"] == 1 and stop["counters"]["expired"] == 0, stop
        session.receiver()
        verdict = read(session)
        assert causes(verdict) == ["browser_running_at_stop"], verdict["causes"]
    finally:
        broker.cleanup()


def deadline_with_a_browser_that_writes_no_end_records(tools, folder):
    """A browser that does not end its streams at the deadline (the half that is not written
    yet) holds the broker for the bounded wait and no longer. The streams it left open are a
    named exclusion, not a loss, and not an unproven drain."""
    duration = 2
    session, broker = socket_session(tools, folder, duration=duration)
    try:
        broker.connect()
        broker.send(whole_stream(1, 24))
        started = time.monotonic()
        code, elapsed = broker.finish(timeout=30)
        assert code == 0, broker.child.stderr.read()
        waited = time.monotonic() - started - duration
        assert 3.5 <= waited <= 10, f"the broker waited {waited:.1f} s past the deadline"
        stop = session.stop_record("events.jsonl.broker-stop-v1.json")
        assert stop["reason"] == "session_expired", stop
        assert (stop["drain"]["kind"], stop["drain"]["browser_open"], stop["drain"]["completed"]) == \
            ("deadline", True, False), stop
        session.receiver()
        verdict = read(session)
        assert verdict["verdict"] == "complete_with_named_exclusions", verdict
        assert set(causes(verdict)) == {"browser_running_at_stop", "streams_open_at_stop"}, verdict["causes"]
        open_streams = next(c for c in verdict["causes"] if c["code"] == "streams_open_at_stop")
        assert open_streams["streams"][0]["recorded_whole_up_to"] == "24", open_streams
    finally:
        broker.cleanup()


def running_capture_is_live(tools, folder):
    """While the broker holds its lock the verdict is live and incomplete; it reads complete after."""
    session, broker = socket_session(tools, folder)
    try:
        broker.connect()
        broker.send(whole_stream(1, 24) + stream_end(25, 1, 24))
        time.sleep(0.3)
        verdict = faulty(session, "capture_running", state="live")
        assert causes(verdict, "loss") == [], verdict["causes"]
        broker.close()
        code, _ = broker.finish()
        assert code == 0
        session.receiver()
        assert read(session)["verdict"] == "complete"
    finally:
        broker.cleanup()


def connection_that_delivered_nothing(tools, folder):
    """A browser that authenticated and sent no record leaves neither an event nor an end record."""
    session, broker = socket_session(tools, folder)
    try:
        broker.connect()
        time.sleep(0.1)
        broker.close()
        code, _ = broker.finish()
        assert code == 0
        stop = session.stop_record("events.jsonl.broker-stop-v1.json")
        assert stop["connection"] == {"authenticated": True, "records_received": 0}, stop
        session.receiver()
        verdict = faulty(session, "connection_delivered_nothing")
        assert "no_streams" in causes(verdict), verdict["causes"]
    finally:
        broker.cleanup()


def deadline_judges_a_record_by_its_own_time(tools, folder):
    """A record made before the deadline that reaches the broker after it is evidence of the
    session; one made after the deadline and its allowance is expired. The window after the
    deadline is a few hundred milliseconds, so an attempt that missed it is run again."""
    duration, allowance = 2, 5_000_000_000
    for attempt in range(4):
        attempt_folder = Path(folder) / str(attempt)
        attempt_folder.mkdir()
        session, broker = socket_session(tools, attempt_folder, duration=duration)
        try:
            started = broker_clock_ns()
            broker.connect()
            broker.send(record(1, time_ns=started) + record(2, time_ns=started))
            broker.wait_until(duration + 0.06)
            future = broker_clock_ns() + 2 * allowance
            try:
                broker.send(record(3, time_ns=started) + record(4, time_ns=future)
                            + stream_end(5, 1, 4))
            except OSError:
                continue
            broker.close()
            broker.finish()
        finally:
            broker.cleanup()
        stop = session.stop_record("events.jsonl.broker-stop-v1.json")
        if stop["counters"]["expired"] != 1:
            continue  # the late records did not arrive in the window after the deadline
        assert lines(session) == 4, "a record made before the deadline was dropped for arriving late"
        assert stop["counters"]["stream_ends"] == 1, "the end record is exempt from the deadline"
        session.receiver()
        verdict = faulty(session, "records_expired")
        assert verdict["causes"][0]["count"] == "1" or "records_expired" in causes(verdict, "loss")
        return None
    return "skipped: the machine was too slow to land a record in the window after the deadline"


def stop_record_that_lacks_a_group(tools, folder):
    """A broker record cut down to a few fields reads as invalid, never as zero counts."""
    session = Session(tools, folder)
    session.complete_session(stream(1, 24))
    path = session.root / "events.jsonl.broker-stop-v1.json"
    original = json.loads(path.read_text())
    for group in ("drain", "counters", "connection", "stores"):
        broken = {key: value for key, value in original.items() if key != group}
        path.write_text(json.dumps(broken).ljust(4095) + "\n")
        verdict = faulty(session, "broker_stop_invalid")
        assert any(group in problem for problem in next(
            c for c in verdict["causes"] if c["code"] == "broker_stop_invalid")["problems"]), group
    wrong = json.loads(json.dumps(original))
    wrong["counters"]["queue_drops"] = "7"
    path.write_text(json.dumps(wrong).ljust(4095) + "\n")
    faulty(session, "broker_stop_invalid")


def broker_and_store_count_the_same_end_records(tools, folder):
    """The broker's count of end records it accepted must equal those the store holds."""
    session = Session(tools, folder)
    session.complete_session(stream(1, 24))
    path = session.root / "events.jsonl.broker-stop-v1.json"
    original = json.loads(path.read_text())
    original["counters"]["stream_ends"] = 2
    path.write_text(json.dumps(original).ljust(4095) + "\n")
    verdict = faulty(session, "end_records_lost")
    assert next(c for c in verdict["causes"] if c["code"] == "end_records_lost")["certainty"] == "loss"
    original["counters"]["stream_ends"] = 0
    path.write_text(json.dumps(original).ljust(4095) + "\n")
    faulty(session, "end_records_unexplained")


def two_spans_each_checked(tools, folder):
    """A process that reconfigured its queue reports two spans; each is checked on its own."""
    session = Session(tools, folder)
    first = b"".join(record(n) for n in range(1, 11)) + stream_end(11, 1, 10, reason=6)
    second = b"".join(record(n) for n in range(12, 22)) + stream_end(22, 12, 21)
    session.complete_session(first + second)
    verdict = read(session)
    assert verdict["verdict"] == "complete", verdict
    assert [s["reason"] for s in verdict["streams"]["listed"][0]["spans"]] == \
        ["reconfigured", "clean_stop"], verdict["streams"]
    # The first span lost two events and the second is whole: the last record alone would hide it.
    session = Session(tools, Path(folder) / "lossy")
    session.root.mkdir()
    first = b"".join(record(n) for n in range(1, 11) if n not in (4, 5)) + stream_end(11, 1, 10, reason=6)
    session.complete_session(first + second)
    verdict = faulty(session, "stream_records_missing")
    assert next(c for c in verdict["causes"] if c["code"] == "stream_records_missing")["count"] == "2"
    # Spans that overlap, and events stored outside every span.
    session = Session(tools, Path(folder) / "overlap")
    session.root.mkdir()
    overlapping = b"".join(record(n) for n in range(1, 21)) + stream_end(21, 1, 10, reason=6) + \
        stream_end(22, 8, 20)
    session.complete_session(overlapping)
    faulty(session, "span_overlap")
    session = Session(tools, Path(folder) / "outside")
    session.root.mkdir()
    session.complete_session(b"".join(record(n) for n in range(1, 11)) + stream_end(11, 1, 5))
    verdict = faulty(session, "records_outside_spans")
    assert next(c for c in verdict["causes"] if c["code"] == "records_outside_spans")["count"] == "5"


def wait_for_record(path, wanted, what):
    """Waits until the stop record at `path` is a running one for which wanted(record) holds. A
    receiver killed before leaves its own running record, so the state alone is not enough."""
    deadline = time.monotonic() + 10
    while True:
        try:
            record = json.loads(path.read_text())
            if record.get("state") == "running" and wanted(record):
                return record
        except (OSError, ValueError):
            pass
        assert time.monotonic() < deadline, what
        time.sleep(0.02)


def open_stream(artifact_id):
    """The header that opens an artifact stream (version 2, no size yet), then its URL and type.
    The receiver writes the stream to artifact-<id>.part in its store folder until it ends."""
    url, mime = b"fixture://open-stream.js", b"text/javascript"
    header = struct.pack("<IHHHHIQQQQQQQII32sQHHI", 0x41424552, 2, 128, 1, 0, 0, 7, 0, 0,
                         artifact_id, 0, 0, 0, len(url), len(mime), bytes(32), 2200, 2, 0, 0)
    assert len(header) == 128
    return header + url + mime


def receiver_with_open_streams(session, artifact_ids):
    """A receiver that is part-way through one stream per id, as a browser leaves it when the
    receiver is killed: the files are on disk and nothing has ended them."""
    child = subprocess.Popen([session.tools.receiver, "--store", str(session.artifacts)],
                             stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                             stderr=subprocess.DEVNULL)
    wait_for_record(session.artifacts / "receiver-stop-v1.json", lambda record: True,
                    "the receiver did not start")
    for artifact_id in artifact_ids:
        child.stdin.write(open_stream(artifact_id))
    child.stdin.flush()
    deadline = time.monotonic() + 10
    while not all((session.artifacts / f"artifact-{n}.part").exists() for n in artifact_ids):
        assert time.monotonic() < deadline, "the receiver opened no stream file"
        time.sleep(0.02)
    return child


class SocketReceiver:
    """The real receiver in socket mode, as the launcher runs it, and the browser's end of it."""

    def __init__(self, session):
        self.session = session
        self.directory = tempfile.mkdtemp(prefix="reb-r-", dir="/tmp")
        self.path = os.path.join(self.directory, "r.sock")
        self.token = os.path.join(self.directory, "token")
        descriptor = os.open(self.token, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        os.write(descriptor, (os.urandom(32).hex() + "\n").encode())
        os.close(descriptor)
        self.child = subprocess.Popen(
            [session.tools.receiver, "--store", str(session.artifacts), "--socket", self.path,
             "--token-file", self.token, "--session-id", str(SESSION)],
            stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        deadline = time.monotonic() + 10
        while not os.path.exists(self.path):
            assert self.child.poll() is None, self.child.stderr.read()
            assert time.monotonic() < deadline, "the receiver did not listen"
            time.sleep(0.01)

    def send_and_close(self, data):
        """The browser's last artifacts: connect, authenticate, send and go away without reading
        one acknowledgment."""
        client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        client.connect(self.path)
        token = bytes.fromhex(Path(self.token).read_text().strip())
        client.sendall(struct.pack("<IHHQ32s16s", SocketBroker.HELLO_MAGIC, 1, 64, SESSION, token,
                                   bytes(16)))
        client.sendall(data)
        client.close()

    def wait_until_stopped_by_the_system(self):
        """SIGSTOP is asynchronous: a connection sent before the process stopped may be accepted."""
        deadline = time.monotonic() + 10
        while True:
            state = subprocess.run(["ps", "-o", "stat=", "-p", str(self.child.pid)],
                                   capture_output=True, text=True, check=False).stdout.strip()
            if state.startswith("T"):
                return
            assert time.monotonic() < deadline, f"the receiver did not stop (state {state!r})"
            time.sleep(0.01)

    def finish(self, timeout=20):
        try:
            self.child.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            raise AssertionError("the receiver did not stop") from None
        finally:
            if self.child.poll() is None:
                self.child.kill()
        return self.child.returncode

    def cleanup(self):
        if self.child.poll() is None:
            self.child.kill()
            self.child.wait(timeout=10)
        shutil.rmtree(self.directory, ignore_errors=True)


def browser_frames(tools):
    """Three artifacts for the session, as the browser writes them to the receiver."""
    return subprocess.run([tools.artifact_producer, "--session-id", str(SESSION)], capture_output=True,
                          timeout=30, check=True).stdout


def receiver_serves_a_connection_it_had_not_accepted(tools, folder):
    """The browser connected and sent its last three artifacts, then SIGTERM reached a receiver
    that had not accepted the connection yet. Dropping it lost three artifacts with a clean stop
    record, which the verdict could not see; the receiver now serves it before it stops."""
    session = Session(tools, folder)
    session.configure()
    assert session.broker(stream(1, 24)) == 0
    receiver = SocketReceiver(session)
    try:
        receiver.child.send_signal(signal.SIGSTOP)
        receiver.wait_until_stopped_by_the_system()
        receiver.send_and_close(browser_frames(tools))
        receiver.child.send_signal(signal.SIGTERM)
        receiver.child.send_signal(signal.SIGCONT)
        assert receiver.finish() == 0
    finally:
        receiver.cleanup()
    manifest = (session.artifacts / "manifest.jsonl").read_text().splitlines()
    assert len(manifest) == 3, manifest
    stop = session.stop_record("artifacts/receiver-stop-v1.json")
    assert (stop["state"], stop["reason"], stop["artifacts"]["accepted"]) == \
        ("stopped", "stop_signal", 3), stop
    assert stop["connections"] == 1, stop
    verdict = read(session)
    assert verdict["verdict"] == "complete", verdict["causes"]


def receiver_reads_what_a_closed_connection_sent(tools, folder):
    """A browser that wrote three artifacts and was killed cannot read acknowledgments. The
    frames are in the connection, so the receiver reads them all, whatever the first
    acknowledgment did."""
    session = Session(tools, folder)
    session.configure()
    assert session.broker(stream(1, 24)) == 0
    receiver = SocketReceiver(session)
    try:
        receiver.send_and_close(browser_frames(tools))
        manifest = session.artifacts / "manifest.jsonl"
        deadline = time.monotonic() + 10
        while not (manifest.exists() and len(manifest.read_text().splitlines()) == 3):
            assert time.monotonic() < deadline, "the receiver stored fewer than three artifacts"
            time.sleep(0.02)
        receiver.child.send_signal(signal.SIGTERM)
        assert receiver.finish() == 0
    finally:
        receiver.cleanup()
    stop = session.stop_record("artifacts/receiver-stop-v1.json")
    assert (stop["state"], stop["artifacts"]["accepted"]) == ("stopped", 3), stop
    assert read(session)["verdict"] == "complete"


def restarted_receiver_keeps_what_an_earlier_run_lost(tools, folder):
    """A receiver killed with streams open, restarted and killed again, then restarted once more:
    the streams the second removed and the kills are still in the record the third writes."""
    session = Session(tools, folder)
    session.configure()
    assert session.broker(stream(1, 24)) == 0
    record_path = session.artifacts / "receiver-stop-v1.json"

    def receiver(earlier_runs_killed):
        child = subprocess.Popen([tools.receiver, "--store", str(session.artifacts)],
                                 stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                                 stderr=subprocess.DEVNULL)
        wait_for_record(record_path, lambda record: record["recovery"]["earlier_runs_killed"]
                        == earlier_runs_killed, "the receiver did not record its start")
        return child

    first = receiver_with_open_streams(session, (1, 2))
    os.kill(first.pid, signal.SIGKILL)
    first.wait(timeout=10)
    second = receiver(1)
    stop = json.loads(record_path.read_text())
    assert stop["recovery"]["removed_stream_files"] == 2 and stop["recovery"]["earlier_runs_killed"] == 1, stop
    os.kill(second.pid, signal.SIGKILL)
    second.wait(timeout=10)
    third = receiver(2)
    stop = json.loads(record_path.read_text())
    assert stop["recovery"] == {"removed_stream_files": 2, "recovered_manifest_bytes": 0,
                                "earlier_runs_killed": 2}, stop
    third.stdin.close()
    assert third.wait(timeout=10) == 0
    stop = json.loads(record_path.read_text())
    assert stop["state"] == "stopped" and stop["recovery"]["removed_stream_files"] == 2, stop
    verdict = faulty(session, "earlier_receiver_streams_lost")
    by_code = {c["code"]: c for c in verdict["causes"]}
    assert by_code["earlier_receiver_streams_lost"]["count"] == "2", verdict["causes"]
    assert by_code["earlier_receiver_killed"]["count"] == "2", verdict["causes"]


def killed_receivers_partial_streams_are_counted(tools, folder):
    """A killed receiver's half-written streams are found on disk by the verdict."""
    session = Session(tools, folder)
    session.configure()
    assert session.broker(stream(1, 24)) == 0
    child = receiver_with_open_streams(session, (5, 6, 7))
    os.kill(child.pid, signal.SIGKILL)
    child.wait(timeout=10)
    verdict = faulty(session, "artifact_streams_lost")
    assert next(c for c in verdict["causes"] if c["code"] == "artifact_streams_lost")["count"] == "3"


def store_checked_against_the_receivers_record(tools, folder):
    """The receiver's stop record is compared with the store it left: a manifest that is gone,
    short or garbage, a blob that is gone or changed, and a stop record that names a manifest
    length the file no longer has. None of them may read complete."""
    session = Session(tools, folder)
    session.complete_session(stream(1, 24))
    manifest = session.artifacts / "manifest.jsonl"
    original = manifest.read_bytes()
    entries = original.splitlines(keepends=True)
    assert len(entries) == 3, entries
    # Three artifacts accepted and no manifest.
    manifest.unlink()
    verdict = faulty(session, "artifact_manifest_short")
    found = next(c for c in verdict["causes"] if c["code"] == "artifact_manifest_short")
    assert found["certainty"] == "loss" and found["count"] == "3", found
    # Two of the three lines are left.
    manifest.write_bytes(b"".join(entries[:2]))
    verdict = faulty(session, "artifact_manifest_short")
    found = next(c for c in verdict["causes"] if c["code"] == "artifact_manifest_short")
    assert found["count"] == "1" and found["lines_found"] == "2", found
    # Three lines of the same sizes that are not records: damaged, and never read as whole.
    manifest.write_bytes(b"".join(b"x" * (len(entry) - 1) + b"\n" for entry in entries))
    verdict = faulty(session, "artifact_manifest_damaged")
    assert causes(verdict, "loss") == [], verdict["causes"]
    # A line written after the receiver stopped.
    manifest.write_bytes(original + entries[0])
    faulty(session, "artifact_manifest_grown")
    manifest.write_bytes(original)
    assert read(session)["verdict"] == "complete"
    # A blob that is gone.
    first = session.artifacts / "blobs" / f"{json.loads(entries[0])['sha256']}.bin"
    kept = first.read_bytes()
    first.unlink()
    verdict = faulty(session, "artifact_blobs_missing")
    assert next(c for c in verdict["causes"] if c["code"] == "artifact_blobs_missing")["certainty"] == "loss"
    # A blob of another size.
    first.write_bytes(kept[:-1])
    faulty(session, "artifact_blobs_changed")
    # A blob of the same size and other bytes: only reading it back finds that.
    first.write_bytes(bytes([kept[0] ^ 0xFF]) + kept[1:])
    plain = read(session)
    assert plain["verdict"] == "complete" and plain["qualifier"] == \
        "stored files present, contents not checked", plain
    verdict = faulty(session, "artifact_blobs_corrupt", verify=True)
    assert next(c for c in verdict["causes"] if c["code"] == "artifact_blobs_corrupt")["count"] == "1"
    first.write_bytes(kept)
    verified = read(session, verify=True)
    assert verified["verdict"] == "complete" and verified["qualifier"] is None, verified


def receiver_disk_reserve_refuses_artifacts(tools, folder):
    """A receiver that keeps more disk free than there is refuses the artifact that would leave
    less, counts it as a disk reserve refusal and stops: nothing is stored, and the verdict says
    the artifact was refused and that the receiver did not end cleanly."""
    session = Session(tools, folder)
    session.configure()
    assert session.broker(stream(1, 24)) == 0
    produced = subprocess.run([tools.artifact_producer], capture_output=True, timeout=30,
                              check=True).stdout
    run = subprocess.run([tools.receiver, "--store", str(session.artifacts), "--disk-reserve-bytes",
                          str(1 << 60)], input=produced, capture_output=True, timeout=30, check=False)
    assert run.returncode != 0, run.stderr
    stop = session.stop_record("artifacts/receiver-stop-v1.json")
    assert stop["state"] == "failed", (run.returncode, run.stderr, stop)
    assert stop["refusals"]["disk_reserve"] == 1 and stop["artifacts"]["accepted"] == 0, stop
    verdict = faulty(session, "artifacts_refused")
    found = next(c for c in verdict["causes"] if c["code"] == "artifacts_refused")
    assert found["certainty"] == "loss" and found["count"] == "1", found
    assert "disk reserve 1" in found["message"], found
    assert "receiver_stopped_unclean" in causes(verdict, "unproven"), verdict["causes"]


def excluded_events_are_a_named_exclusion_only_with_a_record(tools, folder):
    """The browser left numbers out by a session rule and counted them in the end record it wrote
    for the renderer. With an exclusion record for that renderer in the stream that carries the
    end record they are a named exclusion and the session reads complete_with_named_exclusions;
    without one they are unproven. Either way the ledger closes."""
    pages = stream(1, 24, skip=(5, 6, 7), end=False)
    session = Session(tools, folder)
    session.complete_session(pages + browser_exclusions())
    verdict = read(session)
    assert verdict["verdict"] == "complete_with_named_exclusions", verdict
    found = next(c for c in verdict["causes"] if c["code"] == "events_excluded")
    assert found["certainty"] == "exclusion" and found["count"] == "3", found
    assert found["classes"] == ["extension_worker"], found
    assert found["streams"][0]["classes"][0]["browser_count"] == "2", found
    assert "stream_records_missing" not in causes(verdict), verdict["causes"]
    stream_9 = next(s for s in verdict["streams"]["listed"] if s["process_id"] == PROCESS)
    span = stream_9["spans"][0]
    assert (span["issued"], span["stored"], span["excluded"], span["missing"]) == \
        ("24", "21", "3", "0"), span
    # The same end record with no exclusion record: unproven, never an exclusion.
    with tempfile.TemporaryDirectory(prefix="reb-completeness-") as other:
        bare = Session(tools, other)
        bare.complete_session(pages + browser_exclusions(backed=False))
        verdict = faulty(bare, "events_excluded_unbacked")
        assert "events_excluded" not in causes(verdict), verdict["causes"]
        assert "stream_records_missing" not in causes(verdict), verdict["causes"]
        # An exclusion record of another process backs nothing.
        elsewhere = Session(tools, str(Path(other) / "elsewhere"))
        elsewhere.root.mkdir()
        elsewhere.complete_session(pages + browser_exclusions(initiator=PROCESS + 1))
        faulty(elsewhere, "events_excluded_unbacked")
        # Neither does one the page's own stream holds: the page is not the one who says what the
        # browser left out of its stream, and the end record is the browser's.
        own = Session(tools, str(Path(other) / "own"))
        own.root.mkdir()
        own.complete_session(stream(1, 24, skip=(6, 7), end=False) + exclusion_record(5, process=PROCESS,
                                                                                       initiator=PROCESS)
                             + browser_exclusions(excluded=2, backed=False))
        faulty(own, "events_excluded_unbacked")
    # Excluded events do not hide numbers the store lacks beyond them.
    with tempfile.TemporaryDirectory(prefix="reb-completeness-") as other:
        short = Session(tools, other)
        short.complete_session(stream(1, 24, skip=(5, 6, 7, 8, 9), end=False) + browser_exclusions())
        verdict = faulty(short, "stream_records_missing")
        found = next(c for c in verdict["causes"] if c["code"] == "stream_records_missing")
        assert found["count"] == "2", found
        assert "events_excluded" in causes(verdict, "exclusion"), verdict["causes"]


def artifact_ids_the_events_name_are_in_the_manifest(tools, folder):
    """An event that names an artifact says the browser meant to store it. Every id the events
    name must be in the manifest or be explained, so an artifact the receiver never counted (a
    connection it did not read, a manifest line that was lost) is a loss however clean its stop
    record reads."""
    # The producer's three artifacts are 300, 301 and 302.
    named = record(1) + b"".join(record(n, artifact=300 + n % 3) for n in range(2, 25)) + stream_end(25, 1, 24)
    session = Session(tools, folder)
    session.complete_session(named)
    verdict = read(session)
    assert verdict["verdict"] == "complete", verdict["causes"]
    ids = verdict["receiver"]["artifact_ids"]
    assert (ids["named"], ids["stored"], ids["unaccounted"], ids["compared"]) == ("3", "3", "0", True), ids
    # Naming only some is no fault: a manifest entry no event names is still stored.
    with tempfile.TemporaryDirectory(prefix="reb-completeness-") as other:
        some = Session(tools, other)
        some.complete_session(record(1) + b"".join(record(n, artifact=300) for n in range(2, 25))
                              + stream_end(25, 1, 24))
        assert read(some)["verdict"] == "complete"
    # An event names an artifact the manifest does not hold, and nothing explains it.
    with tempfile.TemporaryDirectory(prefix="reb-completeness-") as other:
        lost = Session(tools, other)
        lost.complete_session(record(1)
                              + b"".join(record(n, artifact=300 + n % 3 if n != 9 else 999) for n in range(2, 25))
                              + stream_end(25, 1, 24))
        verdict = faulty(lost, "artifact_ids_unaccounted")
        found = next(c for c in verdict["causes"] if c["code"] == "artifact_ids_unaccounted")
        assert found["certainty"] == "loss" and found["count"] == "1" and found["examples"] == ["999"], found
        # The same session with a manifest line gone is also a loss, from the receiver's own record.
        manifest = lost.artifacts / "manifest.jsonl"
        entries = manifest.read_bytes().splitlines(keepends=True)
        manifest.write_bytes(b"".join(entries[:2]))
        verdict = faulty(lost, "artifact_manifest_short")
        assert "artifact_ids_unaccounted" in causes(verdict, "loss"), verdict["causes"]


def lines_and_identities_agree(tools, folder):
    """Equal bytes do not make equal lines, and a record identity must be held by one record. Two
    lines joined into one keep the store's length and the broker's byte count; a record written
    twice keeps the line count right and the ledger wrong."""
    session = Session(tools, folder)
    session.complete_session(stream(1, 24))
    store = session.events
    original = store.read_bytes()
    first = original.index(b"\n")
    store.write_bytes(original[:first] + b" " + original[first + 1:])
    verdict = faulty(session, "store_lines_missing")
    found = next(c for c in verdict["causes"] if c["code"] == "store_lines_missing")
    assert found["certainty"] == "loss" and found["count"] == "1", found
    assert "store_truncated" not in causes(verdict), verdict["causes"]
    store.write_bytes(original)
    assert read(session)["verdict"] == "complete"
    with tempfile.TemporaryDirectory(prefix="reb-completeness-") as other:
        twice = Session(tools, other)
        twice.complete_session(stream(1, 24) + record(5))
        verdict = faulty(twice, "duplicate_event_identity")
        found = next(c for c in verdict["causes"] if c["code"] == "duplicate_event_identity")
        assert found["certainty"] == "unproven" and found["count"] == "1", found


def a_stream_that_starts_above_one_is_not_whole(tools, folder):
    """Every stream numbers its records from 1. A first span that starts higher leaves the numbers
    before it in no span, which the ledger cannot count, so it is unproven and never complete."""
    session = Session(tools, folder)
    session.complete_session(stream(2, 24))
    verdict = faulty(session, "stream_starts_late")
    found = next(c for c in verdict["causes"] if c["code"] == "stream_starts_late")
    assert found["certainty"] == "unproven" and found["streams"][0]["first_sequence"] == "2", found
    assert causes(verdict, "loss") == [], verdict["causes"]


def a_configuration_that_is_not_whole_is_unreadable(tools, folder):
    """A configuration that holds empty groups, a wrong type or a missing key must not read as no
    capture switched off."""
    session = Session(tools, folder)
    session.complete_session(stream(1, 24))
    assert read(session)["verdict"] == "complete"
    for name, change in (("empty captures", {"captures": {}}), ("empty limits", {"limits": {}}),
                         ("receiver as text", {"artifact_receiver": "false"}),
                         ("support state", {"support": {**CONFIGURATION["support"], "canvas_images": "yes"}}),
                         ("no mask", {"category_mask": None})):
        session.configure(**change)
        verdict = faulty(session, "configuration_unreadable")
        found = next(c for c in verdict["causes"] if c["code"] == "configuration_unreadable")
        assert found["problems"], (name, found)
    # A configuration that says no receiver ran, beside one that did, contradicts the store.
    session.configure(artifact_receiver=False)
    faulty(session, "configuration_contradicts_store")


RECORDING_QUALIFIER = "recording checked by conditions 1 to 4 of its contract, not by the decoder"


def real_recording(tools, session, *, light=False):
    """A recording the real recorder made of real producers (tests/recording_throughput.cpp keeps it
    in the session folder, closed), or why there is none: that tool declines a disk with less than
    1 GiB to spare."""
    run = subprocess.run([tools.recording_throughput, "--producers", "2", "--seconds", "1",
                          "--words-per-producer", "20000", "--recording-directory",
                          str(session.root / "recording")] + (["--light"] if light else []),
                         capture_output=True, text=True, timeout=180, check=False)
    assert run.returncode == 0, run.stdout + run.stderr
    if not (session.root / "recording" / "manifest.json").exists():
        return run.stdout.strip() or "the recorder made no recording"
    return None


def verify_recording(tools, session, *, browser_status=None):
    """What scripts/live-session/cleanup.sh does when the session ends: the real verifier writes its
    JSON report beside recording/, from the files and the browser's own status file. Returns its
    exit status: 0 only for a complete recording, 3 for a sound light one."""
    command = [tools.recording_verify, "--json-out", str(session.root / "recording-verification.json")]
    if browser_status is not None:
        command += ["--browser-status", str(browser_status)]
    run = subprocess.run(command + [str(session.root / "recording")], capture_output=True, text=True,
                         timeout=60, check=False)
    assert run.returncode in (0, 1, 3), run.stdout + run.stderr
    return run.returncode


def browser_status(session, *, announces_failed=0):
    """The file the browser writes of its dealings with the recorder (`<recorder socket>.browser-status`)."""
    path = session.root / "browser-status.json"
    path.write_text(json.dumps({"schema": "reb-recording-browser-status-v1",
                                "announces_failed": announces_failed, "grants_failed": 0,
                                "grants_short": 0}))
    return path


def cause_of(verdict, code):
    return next(c for c in verdict["causes"] if c["code"] == code)


def a_complete_recording_is_judged_by_the_verifiers_report(tools, folder):
    """A session started with complete_recording is complete only when its recording is: the real
    recorder's recording, checked by the real verifier the way the launcher does, decides."""
    session = Session(tools, folder)
    session.complete_session(stream(1, 24))
    session.configure(complete_recording=True)
    # The session has ended and there is no report: the launcher died, or the verifier was killed.
    faulty(session, "recording_report_missing")
    skipped = real_recording(tools, session)
    if skipped:
        return skipped
    faulty(session, "recording_report_missing")
    assert verify_recording(tools, session) == 0
    verdict = read(session)
    assert verdict["verdict"] == "complete" and verdict["causes"] == [], verdict
    assert verdict["qualifier"] == f"stored files present, contents not checked; {RECORDING_QUALIFIER}", verdict
    recording = verdict["recording"]
    assert (recording["state"], recording["complete"], recording["streams"],
            recording["whole_streams"], recording["conditions_checked"]) == \
        ("judged", True, "2", "2", "1 to 4"), recording
    assert verdict["sources"]["recording_report"] == {"state": "present"}, verdict
    assert read(session, verify=True)["qualifier"] == RECORDING_QUALIFIER

    # The browser says it could not tell the recorder about two renderers: the same files are lost.
    assert verify_recording(tools, session, browser_status=browser_status(session, announces_failed=2)) == 1
    verdict = faulty(session, "recording_incomplete")
    found = cause_of(verdict, "recording_incomplete")
    assert found["certainty"] == "loss" and "could not tell the recorder about 2" in found["message"], found
    assert (found["streams"], found["whole_streams"]) == ("2", "2"), found
    # Verified again without it, the recording is whole again.
    assert verify_recording(tools, session) == 0
    assert read(session)["verdict"] == "complete"

    # A stream the recorder wrote and the manifest lost: the report names it.
    stream_folder = session.root / "recording" / "streams" / "9"
    shutil.copytree(session.root / "recording" / "streams" / "1", stream_folder)
    assert verify_recording(tools, session) == 1
    found = cause_of(faulty(session, "recording_incomplete"), "recording_incomplete")
    assert "the folder of stream 9 is not in the manifest" in found["message"], found
    shutil.rmtree(stream_folder)
    assert verify_recording(tools, session) == 0

    # The report still says whole, and a file it was about is not what it was.
    chunk = session.root / "recording" / "streams" / "1" / "0.rebr"
    whole = chunk.read_bytes()
    middle = len(whole) // 2
    flipped = whole[:middle] + bytes([whole[middle] ^ 1]) + whole[middle + 1:]
    for change, code in ((lambda: chunk.write_bytes(flipped), "recording_files_damaged"),
                         (lambda: chunk.write_bytes(whole[:middle]), "recording_files_damaged"),
                         (chunk.unlink, "recording_files_missing")):
        change()
        found = cause_of(faulty(session, code), code)
        assert found["certainty"] == "loss" and "recording/streams/1/0.rebr" in found["message"], found
        chunk.write_bytes(whole)
        assert read(session)["verdict"] == "complete"

    # The recording was written again after the verifier ran: its report is not about it.
    manifest = session.root / "recording" / "manifest.json"
    report = session.root / "recording-verification.json"
    newer = report.stat().st_mtime + 30
    os.utime(manifest, (newer, newer))
    faulty(session, "recording_report_stale")
    assert verify_recording(tools, session) == 0
    # A manifest of another number of streams that is not newer than the report (a copied folder).
    old = report.stat().st_mtime - 30
    os.utime(manifest, (old, old))
    assert read(session)["verdict"] == "complete"
    written = manifest.read_text()
    document = json.loads(written)
    document["streams"].pop()
    manifest.write_text(json.dumps(document))
    os.utime(manifest, (old, old))
    stale = cause_of(faulty(session, "recording_report_stale"), "recording_report_stale")
    assert "counts 2 streams but the manifest lists 1 stream" in stale["message"], stale
    manifest.write_text(written)
    os.utime(manifest, (old, old))
    assert read(session)["verdict"] == "complete"
    # A verifier that was killed while it wrote.
    report.write_bytes(report.read_bytes()[:40])
    faulty(session, "recording_report_unreadable")
    # A report that says complete beside a stream it calls not whole disagrees with itself.
    assert verify_recording(tools, session) == 0
    document = json.loads(report.read_text())
    document["streams"][0]["whole"] = False
    report.write_text(json.dumps(document))
    faulty(session, "recording_report_unreadable")
    assert verify_recording(tools, session) == 0
    # And the same folder under a configuration that says there was no complete recording.
    session.configure(complete_recording=False)
    faulty(session, "configuration_contradicts_store")


def a_light_recording_is_never_complete(tools, folder):
    """A light recording holds the outside inputs and no step. The real recorder stores one, the real
    verifier says so, and the verdict names the missing steps instead of reading as complete."""
    session = Session(tools, folder)
    session.complete_session(stream(1, 24))
    session.configure(light_recording=True)
    faulty(session, "recording_report_missing")
    skipped = real_recording(tools, session, light=True)
    if skipped:
        return skipped
    assert verify_recording(tools, session) == 3
    verdict = read(session)
    assert verdict["verdict"] == "complete_with_named_exclusions", verdict
    assert causes(verdict) == ["recording_steps_not_recorded"], verdict["causes"]
    assert cause_of(verdict, "recording_steps_not_recorded")["certainty"] == "exclusion", verdict
    recording = verdict["recording"]
    assert (recording["light_recording"], recording["state"], recording["complete"],
            recording["inputs_only"], recording["whole_streams"]) == (True, "judged", False, True, "0"), recording
    assert verdict["qualifier"].endswith("for inputs marked as not kept, not by the decoder"), verdict
    assert recording["inputs_checked"] is True, recording

    # A lost input makes a replay impossible, so it is a loss as in a complete recording.
    assert verify_recording(tools, session, browser_status=browser_status(session, announces_failed=1)) == 1
    found = cause_of(faulty(session, "recording_incomplete"), "recording_incomplete")
    assert found["certainty"] == "loss", found
    assert verify_recording(tools, session) == 3
    # The same streams in a session that asked for every step: the steps are missing.
    session.configure(complete_recording=True)
    found = cause_of(faulty(session, "recording_incomplete"), "recording_incomplete")
    assert found["certainty"] == "loss", found
    # One session has one mode, and a session that asked for none has no recording.
    session.configure(complete_recording=True, light_recording=True)
    faulty(session, "configuration_unreadable")
    session.configure()
    faulty(session, "configuration_contradicts_store")


def a_light_session_that_recorded_steps_contradicts_itself(tools, folder):
    """A browser that recorded steps in a session that asked for a light recording did something else
    than it was told, which no verdict of that session may pass over."""
    session = Session(tools, folder)
    session.complete_session(stream(1, 24))
    session.configure(light_recording=True)
    skipped = real_recording(tools, session)
    if skipped:
        return skipped
    assert verify_recording(tools, session) == 0
    verdict = faulty(session, "configuration_contradicts_store")
    assert verdict["recording"]["state"] == "of_another_mode", verdict["recording"]
    assert "recording_steps_not_recorded" not in causes(verdict), verdict["causes"]


def recording_gap_events_are_one_loss_with_the_verifiers_reasons(tools, folder):
    """The browser's own events about a renderer it could not record are a loss of the recording,
    in the same cause as the verifier's reasons, and not a second loss under another name."""
    session = Session(tools, folder)
    data = b"".join(record(n, ARTIFACT, GAP, payload=b"recording_rings_unavailable") if n == 5
                    else record(n) for n in range(1, 25)) + stream_end(25, 1, 24)
    session.complete_session(data)
    # Without a complete recording it is the named gap it always was.
    verdict = faulty(session, "named_gap")
    assert "recording_incomplete" not in causes(verdict), verdict
    assert verdict["recording"] == {"complete_recording": False}, verdict
    session.configure(complete_recording=True)
    verdict = faulty(session, "recording_incomplete")
    assert "named_gap" not in causes(verdict), verdict
    found = cause_of(verdict, "recording_incomplete")
    assert found["events"] == [{"reason": "recording_rings_unavailable", "count": "1"}], found
    assert "recording_report_missing" in causes(verdict, "unproven"), verdict
    skipped = real_recording(tools, session)
    if skipped:
        return skipped
    # The verifier finds the recording whole; the browser's event still stands.
    assert verify_recording(tools, session) == 0
    verdict = faulty(session, "recording_incomplete")
    found = cause_of(verdict, "recording_incomplete")
    assert found["events"] == [{"reason": "recording_rings_unavailable", "count": "1"}], found
    assert "the browser reported 1 gap event" in found["message"], found
    assert verdict["recording"]["state"] == "judged" and verdict["recording"]["complete"] is True, verdict
    assert "named_gap" not in causes(verdict), verdict
    # With the verifier's own reasons too, it is still one cause that lists both.
    assert verify_recording(tools, session, browser_status=browser_status(session, announces_failed=2)) == 1
    verdict = faulty(session, "recording_incomplete")
    assert [c["code"] for c in verdict["causes"]].count("recording_incomplete") == 1, verdict
    found = cause_of(verdict, "recording_incomplete")
    assert found["events"] == [{"reason": "recording_rings_unavailable", "count": "1"}], found
    assert any("could not tell the recorder about 2" in reason for reason in found["reasons"]), found
    assert "the verifier reports" in found["message"] and "the browser reported 1 gap event" in found["message"], found


def payload_vectors():
    """The evidence store validator reads the same bytes as the C++ header and the backend."""
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from evidence_store_validation.capture_stream_end import valid_capture_stream_end

    document = json.loads((Path(__file__).resolve().parent.parent / "protocol"
                           / "capture-stream-end-v1.vectors.json").read_text())
    envelope = {"protocol_version": 3, "category": "runtime", "flags": 0, "payload_truncated": False,
                "encoded_data_length": "0", "decoded_body_length": "0", "status_code": 0,
                "error_code": 0, "resource_type": 0, "initiator_request_id": 0,
                "initiator_process_id": 0}
    valid = refused = 0
    for vector in document["vectors"]:
        accepted = valid_capture_stream_end(envelope, bytes.fromhex(vector["hex"]))
        assert accepted == vector["valid"], f"the validator disagrees on {vector['name']}"
        if accepted:
            fields = vector["fields"]
            payload = bytes.fromhex(vector["hex"])
            for name, offset, size in (("stream_process_id", 8, 4), ("excluded_events", 12, 4),
                                       ("first_sequence", 16, 8),
                                       ("last_sequence", 24, 8), ("queue_drops", 32, 8),
                                       ("burned_sequences", 40, 8), ("refused_events", 48, 8),
                                       ("unpublished_events", 56, 8)):
                assert int.from_bytes(payload[offset:offset + size], "little") == int(fields[name]), \
                    f"{vector['name']}: {name}"
            valid += 1
        else:
            refused += 1
    assert valid >= 10 and refused >= 8, f"{valid} valid and {refused} refused vectors"


def main() -> int:
    payload_vectors()
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("broker", "receiver", "artifact-producer", "backend", "recording-throughput",
                 "recording-verify"):
        parser.add_argument(f"--{name}", required=True)
    tools = parser.parse_args()
    skipped = {}
    scenarios = [clean_stop, burned_numbers, overclaimed_ledger, exclusions_only, capture_limits,
                 missing_end_record, drop_count, named_gap_is_no_drop, start_and_end_loss, broker_killed, receiver_killed,
                 torn_last_line, missing_records, old_session, no_event_store,
                 stores_that_are_gone, cleared_session,
                 full_disk, stop_record_that_lacks_a_group, broker_and_store_count_the_same_end_records,
                 two_spans_each_checked, drain_after_a_burst, end_record_after_the_signal,
                 sender_continues_after_the_signal, stop_before_the_connection_is_accepted,
                 silent_connection_does_not_hold_the_stop, silent_browser_is_bounded_and_named,
                 connection_ends_inside_a_record, stop_with_a_partial_record_buffered,
                 capture_stop_with_the_browser_running, capture_stop_over_a_stream_that_cannot_be_shown_whole,
                 running_capture_is_live,
                 deadline_reads_the_end_records_the_browser_writes_at_it,
                 deadline_counts_from_the_browsers_connection,
                 deadline_with_a_browser_that_writes_no_end_records,
                 store_checked_against_the_receivers_record, receiver_disk_reserve_refuses_artifacts,
                 excluded_events_are_a_named_exclusion_only_with_a_record,
                 connection_that_delivered_nothing, deadline_judges_a_record_by_its_own_time,
                 restarted_receiver_keeps_what_an_earlier_run_lost,
                 receiver_serves_a_connection_it_had_not_accepted,
                 receiver_reads_what_a_closed_connection_sent,
                 killed_receivers_partial_streams_are_counted,
                 artifact_ids_the_events_name_are_in_the_manifest, lines_and_identities_agree,
                 a_stream_that_starts_above_one_is_not_whole,
                 a_configuration_that_is_not_whole_is_unreadable,
                 a_complete_recording_is_judged_by_the_verifiers_report,
                 a_light_recording_is_never_complete,
                 a_light_session_that_recorded_steps_contradicts_itself,
                 recording_gap_events_are_one_loss_with_the_verifiers_reasons]
    for scenario in scenarios:
        with tempfile.TemporaryDirectory(prefix="reb-completeness-") as folder:
            outcome = scenario(tools, folder)
        if isinstance(outcome, str):
            skipped[scenario.__name__] = outcome
    for name, reason in skipped.items():
        print(f"SKIP {name}: {reason}")
    print(f"PASS {len(scenarios) - len(skipped)} scenarios: a clean session reads complete and every "
          "faulty ending, driven through the real broker's socket, receiver and backend, names its cause")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
