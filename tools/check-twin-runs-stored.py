#!/usr/bin/env python3
"""Judge twin runs stored by the real broker and read through the real backend.

The browser's records are authored here, to the contract, so no Brave runs:
four sessions of one page that fetches a script and posts a report, one of
which also fetches a decoy. tools/twin-runs.py must call the pair with the
decoy `differ`, name that request's root event, and call the others `same`.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile

TOOL = Path(__file__).with_name("twin-runs.py")
STARTED, RESPONSE, COMPLETED, REQUEST_BODY, REQUEST_TARGET = 5, 10, 11, 22, 23
BROWSER = 84
CAPTURES = {"request_content": True, "canvas_images": False, "wasm_dispatch": False}


def record(session: int, sequence: int, operation: int, request: int, payload: bytes = b"", *, parent: int = 0,
           status: int = 0) -> bytes:
    data = bytearray(320)
    struct.pack_into("<HHHHIIQQQII", data, 0, 3, 144, 9, operation, len(payload), 0, sequence, sequence * 1000,
                     session, BROWSER, 1)
    struct.pack_into("<Q", data, 72, parent)
    struct.pack_into("<QQ", data, 80, request, 99)
    struct.pack_into("<I", data, 120, status)
    data[144:144 + len(payload)] = payload
    return bytes(data)


def target(path: str) -> bytes:
    payload = bytearray(128)
    struct.pack_into("<HHIBBH", payload, 0, 1, 128, len(path), 2, 0, 0)
    payload[12:12 + len(path)] = path.encode()
    return bytes(payload)


def body(digest: int) -> bytes:
    payload = bytearray(128)
    kind = b"application/json"
    struct.pack_into("<HHBBBBQQII", payload, 0, 1, 128, 1, 3, 2 | 16, len(kind), 40, 0, 1, 0)
    payload[32:64] = bytes([digest]) * 32
    payload[64:64 + len(kind)] = kind
    return bytes(payload)


def session(number: int, digest: int, decoy: bool) -> bytes:
    """Every run posts another body, as a page that reports its own timing does."""
    records, sequence = [], 0
    paths = ["/index.html", "/vm.js", *(["/decoy.json"] if decoy else []), "/report"]
    for request, path in enumerate(paths, 1):
        start = sequence = sequence + 1
        records.append(record(number, sequence, STARTED, request, b"twin.example"))
        sequence += 1
        records.append(record(number, sequence, REQUEST_TARGET, request, target(path), parent=start))
        if path == "/report":
            sequence += 1
            records.append(record(number, sequence, REQUEST_BODY, request, body(digest), parent=start))
        for operation in (RESPONSE, COMPLETED):
            sequence += 1
            records.append(record(number, sequence, operation, request, status=200))
    return b"".join(records)


def store(broker: Path, root: Path, number: int, *, decoy: bool = False, wasm: bool = False) -> Path:
    directory = root / str(number)
    (directory / "artifacts").mkdir(parents=True)
    subprocess.run([str(broker), "--store", str(directory / "events.jsonl"),
                    "--trace-store", str(directory / "origin-trace.jsonl"),
                    "--signal-store", str(directory / "request-signals.jsonl")],
                   input=session(number, number, decoy), check=True, capture_output=True, timeout=60)
    (directory / "capture-configuration-v1.json").write_text(json.dumps(
        {"schema": "reb-capture-configuration-v1", "complete_recording": False, "category_mask": 4095,
         "captures": {**CAPTURES, "wasm_dispatch": wasm}}))
    return directory


def judge(backend: Path, *arguments: object) -> tuple[int, dict]:
    done = subprocess.run([sys.executable, str(TOOL), "--json", "--backend", str(backend), *map(str, arguments)],
                          capture_output=True, text=True, timeout=300, check=False)
    assert done.returncode in (0, 1, 3), done.stderr
    return done.returncode, json.loads(done.stdout)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--broker", type=Path, required=True)
    parser.add_argument("--backend", type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="reb-twin-stored-") as folder:
        root = Path(folder)
        low, control = store(args.broker, root, 1), store(args.broker, root, 2)
        plain = store(args.broker, root, 3, wasm=True)
        turned = store(args.broker, root, 4, wasm=True, decoy=True)

        code, report = judge(args.backend, low, plain, "--control", control)
        assert (code, report["verdict"]) == (0, "same"), report
        assert report["low"]["requests"] == report["high"]["requests"] == 3, report
        assert [(item["kind"], item["class"]) for item in report["differences"]] == [("request_body", "expected")], report

        code, report = judge(args.backend, low, turned, "--control", control)
        assert (code, report["verdict"]) == (1, "differ"), report
        blamed = [item for item in report["differences"] if item["class"] == "unexplained"]
        assert [(item["kind"], item["high"]["path"], item["low"]) for item in blamed] == [
            ("request_added", "/decoy.json", None)], report
        assert (blamed[0]["high"]["session_id"], blamed[0]["high"]["process_id"],
                blamed[0]["high"]["request_id"]) == ("4", BROWSER, "3"), report
        # The evidence identity names the record that starts the request in the stored session.
        events = [json.loads(line) for line in (turned / "events.jsonl").read_text().splitlines()]
        root_event = next(event for event in events
                          if event["sequence_number"] == blamed[0]["high"]["sequence_number"])
        assert (root_event["type"], root_event["request_id"]) == ("request_started", "3"), root_event

        code, report = judge(args.backend, low, turned)
        assert (code, report["verdict"]) == (3, "unproven"), report

        shutil.rmtree(control)
        done = subprocess.run([sys.executable, str(TOOL), "--backend", str(args.backend), str(low), str(control)],
                              capture_output=True, text=True, timeout=60, check=False)
        assert done.returncode == 2 and "not a stored session" in done.stderr, done
    print("PASS twin runs: a decoy request is named by its root event, a changed report alone is not blamed on "
          "capture, no control means no verdict, and a missing session is refused")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
