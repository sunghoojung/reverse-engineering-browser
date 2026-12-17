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
import json
import os
import platform
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

CANVAS, RUNTIME = 1, 12
API_CALL, CAPTURE_STREAM_END = 1, 54
SESSION, PROCESS = 7, 9
CLEAN_STOP = 1
VALIDATOR = Path(__file__).with_name("validate-evidence-store.py")
CONFIGURATION = {
    "schema": "reb-capture-configuration-v1", "complete_recording": False, "artifact_receiver": True,
    "category_mask": 4095, "category_mask_complete": True, "captures": {"request_content": True},
}


def record(sequence, category=CANVAS, operation=API_CALL, *, process=PROCESS, payload=b""):
    data = bytearray(320)
    struct.pack_into("<HHHHIIQQQII", data, 0, 3, 144, category, operation, len(payload), 1, sequence,
                     1000 + sequence, SESSION, process, 3)
    struct.pack_into("<QQQQQ", data, 48, 5, 6, 0, 0, 0)
    data[144:144 + len(payload)] = payload
    return bytes(data)


def stream_end(sequence, first, last, *, drops=0, burned=0, refused=0, unpublished=0,
               reason=CLEAN_STOP, process=PROCESS):
    payload = struct.pack("<HHHHIIQQQQQQ", 1, 64, reason, 0, process, 0, first, last, drops, burned,
                          refused, unpublished)
    assert len(payload) == 64
    return record(sequence, RUNTIME, CAPTURE_STREAM_END, process=process, payload=payload)


def stream(first, last, *, skip=(), end=True, drops=0, burned=0, refused=0, reason=CLEAN_STOP):
    """Sequences first..last of process 9, without `skip`, then its end record."""
    records = [record(n) for n in range(first, last + 1) if n not in skip]
    if end:
        records.append(stream_end(last + 1, first, last, drops=drops, burned=burned, refused=refused,
                                  reason=reason))
    return b"".join(records)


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

    def receiver(self):
        """A receiver that reads the artifact producer's streams to their end."""
        produced = subprocess.run([self.tools.artifact_producer], capture_output=True, timeout=30,
                                  check=True).stdout
        run = subprocess.run([self.tools.receiver, "--store", str(self.artifacts)], input=produced,
                             capture_output=True, timeout=30, check=False)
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
        with self.opener.open(self.base + path, timeout=60) as response:
            return json.load(response)

    def __exit__(self, *_):
        self.child.terminate()
        self.child.wait(timeout=10)


def causes(verdict, certainty=None):
    return [cause["code"] for cause in verdict["causes"]
            if certainty is None or cause["certainty"] == certainty]


def read(session):
    with session.backend() as backend:
        verdict = backend.get("/api/session/completeness")
        summary = backend.get("/api/session/summary")
    assert verdict["schema"] == "reb-capture-completeness-v1", verdict
    assert summary["completeness"]["verdict"] == verdict["verdict"], (summary["completeness"], verdict)
    return verdict


def faulty(session, code, *, state=None):
    verdict = read(session)
    assert verdict["verdict"] == "incomplete", verdict
    assert code in causes(verdict), (code, verdict["causes"])
    if state:
        assert verdict["capture"] == state, verdict
    return verdict


def validate(store):
    result = subprocess.run([sys.executable, str(VALIDATOR), str(store)], capture_output=True,
                            text=True, timeout=30, check=False)
    assert result.returncode == 0, result.stderr


def clean_stop(tools, folder):
    """Stream 9 issued 1 to 24; five numbers were burned for request bodies, and
    the holes they leave are accounted for rather than blamed."""
    session = Session(tools, folder)
    session.complete_session(stream(1, 24, skip=(3, 7, 11, 15, 19), burned=5))
    verdict = read(session)
    assert verdict["verdict"] == "complete", verdict
    assert verdict["capture"] == "ended_clean" and verdict["causes"] == [], verdict
    listed = verdict["streams"]["listed"][0]
    assert (listed["issued"], listed["stored"], listed["burned"], listed["missing"]) == \
        ("24", "19", "5", "0"), listed
    stop = session.stop_record("events.jsonl.broker-stop-v1.json")
    assert (stop["state"], stop["clean"], stop["reason"]) == ("stopped", True, "end_of_stream"), stop
    assert stop["stores"]["events_bytes"] == session.events.stat().st_size, stop
    assert stop["durability"]["synced"] is True and stop["counters"]["stream_ends"] == 1, stop
    receiver = session.stop_record("artifacts/receiver-stop-v1.json")
    assert (receiver["state"], receiver["clean"]) == ("stopped", True), receiver
    validate(session.events)


def exclusions_only(tools, folder):
    session = Session(tools, folder)
    session.complete_session(stream(1, 24, skip=(3, 7, 11, 15, 19), burned=5))
    session.configure(captures={"request_content": True, "request_stacks": False})
    verdict = read(session)
    assert verdict["verdict"] == "complete_with_named_exclusions", verdict
    assert causes(verdict) == ["captures_disabled"], verdict["causes"]
    assert verdict["causes"][0]["captures"] == ["request_stacks"], verdict["causes"]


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


def start_and_end_loss(tools, folder):
    """The formula that counted holes inside the stored range cannot see these."""
    session = Session(tools, folder)
    data = b"".join(record(n) for n in range(3, 25)) + stream_end(31, 1, 30)
    session.complete_session(data)
    verdict = faulty(session, "stream_records_missing")
    cause = next(c for c in verdict["causes"] if c["code"] == "stream_records_missing")
    assert cause["count"] == "8", cause  # 1, 2 before the first stored; 25 to 30 after the last
    assert cause["streams"][0]["first_sequence"] == "1" and cause["streams"][0]["last_sequence"] == "30"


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
        # Fill the volume to the last block, then send more than it can hold.
        filler = mount / "filler"
        with filler.open("wb") as handle:
            try:
                while True:
                    handle.write(b"\0" * 65536)
                    handle.flush()
            except OSError:
                pass
        try:
            child.stdin.write(stream(1, 400))
            child.stdin.close()
        except BrokenPipeError:
            pass
        child.wait(timeout=30)
        error = child.stderr.read().decode()
        assert child.returncode != 0, "a failed store write fails the broker"
        stop = json.loads(stop_path.read_text())
        assert stop["state"] == "failed" and stop["reason"] == "store_write_error", (stop, error)
        assert stop["clean"] is False and stop["detail"], stop
        filler.unlink()
        verdict = faulty(session, "store_write_failed", state="ended_unclean")
        assert verdict["verdict"] == "incomplete"
    finally:
        subprocess.run(["hdiutil", "detach", "-force", str(mount)], capture_output=True, check=False)
    return None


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
            for name, offset, size in (("stream_process_id", 8, 4), ("first_sequence", 16, 8),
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
    for name in ("broker", "receiver", "artifact-producer", "backend"):
        parser.add_argument(f"--{name}", required=True)
    tools = parser.parse_args()
    skipped = {}
    scenarios = [clean_stop, exclusions_only, missing_end_record, drop_count, start_and_end_loss,
                 broker_killed, receiver_killed, torn_last_line, missing_records, old_session,
                 no_event_store, cleared_session, full_disk]
    for scenario in scenarios:
        with tempfile.TemporaryDirectory(prefix="reb-completeness-") as folder:
            outcome = scenario(tools, folder)
        if isinstance(outcome, str):
            skipped[scenario.__name__] = outcome
    for name, reason in skipped.items():
        print(f"SKIP {name}: {reason}")
    print(f"PASS a clean session reads complete; {len(scenarios) - len(skipped) - 2} faulty endings "
          "never do and each names its cause")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
