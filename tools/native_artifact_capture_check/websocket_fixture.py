"""The recorded WebSocket sessions under tools/fixtures/native-websocket.

The driver scripts the connections and the production receiver and broker store
them, so the committed sessions are what a browser with this recorder writes.
The check rebuilds them and compares every byte.
"""

from __future__ import annotations

import filecmp
import hashlib
import json
from pathlib import Path
import shutil
import struct

from native_artifact_capture_check.drivers import ROOT, run

FIXTURE = ROOT / "tools/fixtures/native-websocket"
MODES = ("content", "metadata")
STORED = ("events.jsonl", "origin-trace.jsonl", "request-signals.jsonl", "truth.json")
LOG_MIME_TYPE = "application/x-reb-websocket-log"


def store(driver: str, receiver: str, broker: str, mode: str, work: Path) -> Path:
    """One session as the services store it."""
    wire = work / f"{mode}-wire"
    session = work / mode
    session.mkdir(parents=True)
    run(driver, "--websocket-fixture", str(wire), mode)
    with (wire / "artifacts.bin").open("rb") as stream:
        run(
            receiver,
            "--store",
            str(session / "artifacts"),
            # The live launcher passes it for content sessions alone, so a
            # metadata session that marked a log sensitive would lose it here.
            *(("--allow-sensitive",) if mode == "content" else ()),
            stdin=stream,
        )
    with (wire / "events.bin").open("rb") as stream:
        run(
            broker,
            "--store",
            str(session / "events.jsonl"),
            "--trace-store",
            str(session / "origin-trace.jsonl"),
            "--signal-store",
            str(session / "request-signals.jsonl"),
            stdin=stream,
        )
    shutil.copyfile(wire / "truth.json", session / "truth.json")
    return session


def files(session: Path) -> list[str]:
    """What a stored session is committed as: no locks and no stop records."""
    blobs = sorted(path.name for path in (session / "artifacts/blobs").iterdir())
    return [*STORED, "artifacts/manifest.jsonl", *(f"artifacts/blobs/{name}" for name in blobs)]


def read_log(content: bytes) -> tuple[tuple[int, int, int], list[tuple]]:
    """A second reader of the log format, from the contract alone."""
    magic, version, entry_size, segment, sent, received = struct.unpack_from("<8sHHIQQ", content)
    assert magic == b"REBWSLOG" and version == 1 and entry_size == 32, "log header"
    entries = []
    at = 32
    while at < len(content):
        kind, direction, opcode, flags, code, message, time_ns, length = struct.unpack_from(
            "<BBBBIQQQ", content, at
        )
        at += 32
        stored = content[at : at + length] if flags & 1 else None
        assert stored is None or len(stored) == length, "stored bytes are whole"
        at += length if flags & 1 else 0
        entries.append((kind, direction, opcode, flags, code, message, time_ns, length, stored))
    return (segment, sent, received), entries


def check_session(session: Path, content: bool) -> None:
    """The stored session says what truth.json says each connection said."""
    events = [json.loads(line) for line in (session / "events.jsonl").read_text().splitlines()]
    manifest = {
        item["artifact_id"]: item
        for item in map(json.loads, (session / "artifacts/manifest.jsonl").read_text().splitlines())
    }
    truth = json.loads((session / "truth.json").read_text())["connections"]
    lost_connections = 0
    for connection in truth:
        records = [e for e in events if e["request_id"] == connection["request_id"]]
        types = [e["type"] for e in records]
        assert types.count("request_started") == 1, connection["name"]
        assert types.count("websocket_closed") == 1, connection["name"]
        said: dict[tuple[int, int], dict] = {}
        wire: dict[tuple[int, int], int] = {}
        segments = [e for e in records if e["type"] == "websocket_messages"]
        lost = [e for e in segments if e["artifact_id"] == "0"]
        lost_connections += bool(lost)
        for event in segments:
            if event in lost:
                continue
            item = manifest[event["artifact_id"]]
            assert item["kind"] == "websocket_messages", item
            assert item["mime_type"] == LOG_MIME_TYPE and item["sensitive"] is content, item
            blob = (session / "artifacts" / item["content_path"]).read_bytes()
            for entry in read_log(blob)[1]:
                kind, direction, opcode, flags, _, message, time_ns, length, stored = entry
                if kind == 1:
                    part = said.setdefault(
                        (direction, message), {"opcode": opcode, "time_ns": time_ns, "length": 0,
                                               "digest": hashlib.sha256(), "last": False}
                    )
                    part["length"] += length
                    part["last"] = bool(flags & 4)
                    assert (stored is not None) is content, "payloads follow the content gate"
                    part["digest"].update(stored or b"")
                elif kind == 2:
                    for index, (size,) in enumerate(struct.iter_unpack("<Q", stored)):
                        wire[(direction, message + index)] = size
        numbers = {1: 0, 2: 0}
        missing = 0
        for message in connection["messages"]:
            direction = 1 if message["direction"] == "sent" else 2
            key = (direction, numbers[direction])
            numbers[direction] += 1
            if key not in said:
                missing += 1
                continue
            got = said.pop(key)
            assert got["last"] and got["length"] == message["length"], (connection["name"], key)
            assert got["opcode"] == (1 if message["type"] == "text" else 2), key
            assert str(got["time_ns"]) == message["time_ns"], key
            assert wire.get(key, message["length"]) == message["wire_length"], key
            if content:
                assert got["digest"].hexdigest() == message["sha256"], key
        assert not said, f"{connection['name']}: messages nobody said"
        assert bool(missing) == bool(lost), f"{connection['name']}: a loss is a lost segment"
    assert lost_connections == 1, "One scripted connection loses a segment"


def check(driver: str, receiver: str, broker: str, work: Path, write: bool) -> None:
    for mode in MODES:
        session = store(driver, receiver, broker, mode, work)
        check_session(session, mode == "content")
        committed = FIXTURE / mode
        names = files(session)
        if write:
            shutil.rmtree(committed, ignore_errors=True)
            for name in names:
                (committed / name).parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(session / name, committed / name)
            continue
        assert files(committed) == names, f"{committed} holds other files"
        _, differ, errors = filecmp.cmpfiles(session, committed, names, shallow=False)
        assert not differ and not errors, (
            f"{committed} is not what the recorder writes: {differ + errors}; rebuild it with "
            "tools/check-native-artifact-capture.py --write-websocket-fixture"
        )
    print(
        f"WROTE {FIXTURE}"
        if write
        else "PASS recorded WebSocket sessions are what the recorder, receiver and broker write"
    )
