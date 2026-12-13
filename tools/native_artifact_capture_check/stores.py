"""What the receiver, broker and analyzer stored from the native corpus."""

from __future__ import annotations

import hashlib
import json
from pathlib import Path
import re

from native_artifact_capture_check.drivers import ROOT, run


def check_schedule_table(replays: list[dict]) -> None:
    """The contract's partial body sizing table must be what the capture does."""
    text = (ROOT / "protocol/native-network-v3.md").read_text()
    mib, second = 1024 * 1024, 1_000_000_000
    for replay in replays:
        row = re.search(
            r"^\| " + re.escape(replay["name"]) + r" \| (\d+) \| (\d+) MiB \| (\d+) s old([^|]*)\|$",
            text,
            re.MULTILINE,
        )
        if not row:
            raise SystemExit(f"native-network-v3.md has no sizing row for {replay['name']}")
        expected = (int(row[1]), int(row[2]), int(row[3]))
        actual = (replay["snapshots"], replay["copied_bytes"] // mib, replay["stale_ns"] // second)
        if expected != actual:
            raise SystemExit(f"native-network-v3.md sizing row {replay['name']} says {expected}, the replay {actual}")
        if replay["withheld"] != ("snapshots withheld" in row[4]):
            raise SystemExit(f"native-network-v3.md sizing row {replay['name']} names withheld snapshots wrongly")
    print(f"PASS partial body sizing table matches the replay of {len(replays)} streams")


def records(path: Path) -> list[dict]:
    return (
        [json.loads(line) for line in path.read_text().splitlines()]
        if path.exists()
        else []
    )


def check_stores(output: Path, cases: list[dict]) -> None:
    artifacts = records(output / "artifacts/manifest.jsonl")
    component = {
        item["artifact_id"]: item
        for item in records(output / "in-process-artifacts/manifest.jsonl")
    }
    events = records(output / "events.jsonl")
    assert artifacts and events, "Real production stores must be nonempty"
    for item in artifacts:
        assert item == component[item["artifact_id"]], (
            "Production receiver must retain the same metadata"
        )
        data = (output / "artifacts" / item["content_path"]).read_bytes()
        assert hashlib.sha256(data).hexdigest() == item["sha256"]
        assert (
            data
            == (output / "in-process-artifacts" / item["content_path"]).read_bytes()
        )
    roots = {
        item["sequence_number"]: item
        for item in events
        if item["type"] == "request_started"
    }
    for case in cases:
        selection = case["selection"]
        root = roots[selection["root_event"]["sequence_number"]]
        assert root["request_id"] == selection["request_id"]
        assert int(root["sequence_number"]) > 2**53
        for artifact_id in case["expected_artifact_ids"]:
            item = next(
                item for item in artifacts if item["artifact_id"] == artifact_id
            )
            capture = next(
                item
                for item in events
                if item["type"] == "artifact_captured"
                and item["artifact_id"] == artifact_id
            )
            assert capture["parent_event_id"] == item["creator_event_id"] != "0"
    check_request_bodies(output, artifacts, events)
    check_response_bodies(output, artifacts, events)
    check_request_headers(output, artifacts, events)
    print(
        "PASS production receiver/broker consumed exact native bytes, preserved metadata/hash/uint64 identity"
    )


def check_response_bodies(output: Path, artifacts: list[dict], events: list[dict]) -> None:
    """Response bodies (native-network-v3.md) survive the production receiver and broker."""
    expected = json.loads((output / "response-bodies.json").read_text())
    by_sequence = {item["sequence_number"]: item for item in events}
    retained = 0
    for body in expected:
        record = by_sequence[body["record_sequence"]]
        assert record["type"] == "response_body" and record["category"] == "network"
        assert record["parent_event_id"] == body["response_sequence"]
        assert record["request_id"] == body["request_id"]
        assert record["artifact_id"] == body["artifact_id"]
        payload = bytes.fromhex(record["payload"])
        assert payload[4] == body["state"]
        assert int.from_bytes(payload[8:16], "little") == body["body_length"]
        assert int.from_bytes(payload[16:24], "little") == body["captured_length"]
        assert payload[32:64].hex() == body["sha256"]
        if body["artifact_id"] == "0":
            assert body["captured_length"] == 0 and body["sha256"] == "00" * 32
            continue
        retained += 1
        item = next(a for a in artifacts if a["artifact_id"] == body["artifact_id"])
        assert item["kind"] == "response_body" and item["capture_origin"] == "network_response"
        assert item["sensitive"] is True and item["execution_context_id"] == "0"
        assert item["creator_event_id"] == body["response_sequence"]
        assert item["url"] == body["url"] and item["mime_type"] == body["mime_type"]
        data = (output / "artifacts" / item["content_path"]).read_bytes()
        assert len(data) == body["captured_length"] == item["byte_size"]
        assert hashlib.sha256(data).hexdigest() == body["sha256"] == item["sha256"]
        captured = next(
            e
            for e in events
            if e["type"] == "artifact_captured" and e["artifact_id"] == body["artifact_id"]
        )
        assert captured["parent_event_id"] == body["response_sequence"]
    assert retained >= 7 and len(expected) > retained
    print(
        "PASS production receiver/broker retained response bodies, partial and refused records, exact creator joins"
    )


def check_request_headers(output: Path, artifacts: list[dict], events: list[dict]) -> None:
    """Content-mode header blocks (native-network-v3.md) survive the receiver and broker."""
    expected = json.loads((output / "request-headers.json").read_text())
    assert expected, "The corpus must contain header blocks"
    by_sequence = {item["sequence_number"]: item for item in events}
    for block in expected:
        item = next(a for a in artifacts if a["artifact_id"] == block["artifact_id"])
        assert item["kind"] == "request_headers" and item["capture_origin"] == "network_request"
        assert item["sensitive"] is True and item["execution_context_id"] == "0"
        assert item["url"] == block["url"] and item["mime_type"] == "text/plain"
        assert item["creator_event_id"] == block["header_sequence"]
        data = (output / "artifacts" / item["content_path"]).read_bytes()
        assert data == b"Content-Type: application/json;charset=UTF-8\r\n", data
        record = by_sequence[block["header_sequence"]]
        assert record["type"] == "request_headers" and record["category"] == "network"
        assert record["artifact_id"] == block["artifact_id"]
        assert record["parent_event_id"] == block["start_sequence"]
        payload = bytes.fromhex(record["payload"])
        assert payload[48:80].hex() == hashlib.sha256(data).hexdigest()
        assert int.from_bytes(payload[12:16], "little") == len(data)


def check_request_bodies(output: Path, artifacts: list[dict], events: list[dict]) -> None:
    """Content-mode request bodies survive the production receiver and broker."""
    expected = json.loads((output / "request-bodies.json").read_text())
    assert expected, "The corpus must contain request bodies"
    by_sequence = {item["sequence_number"]: item for item in events}
    for body in expected:
        item = next(a for a in artifacts if a["artifact_id"] == body["artifact_id"])
        assert item["kind"] == "request_body" and item["capture_origin"] == "network_request"
        assert item["sensitive"] is True and item["execution_context_id"] == "0"
        assert item["url"] == body["url"] and item["mime_type"] == body["mime_type"]
        assert item["creator_event_id"] == body["body_sequence"]
        data = (output / "artifacts" / item["content_path"]).read_bytes()
        # Every body is kept whole, and its record carries the digest.
        assert len(data) == body["captured_length"] == body["body_length"] == item["byte_size"]
        assert body["state"] == 4
        assert hashlib.sha256(data).hexdigest() == body["sha256"]
        record = by_sequence[body["body_sequence"]]
        assert record["type"] == "request_body" and record["category"] == "network"
        assert record["artifact_id"] == body["artifact_id"]
        assert record["parent_event_id"] == body["start_sequence"]
        payload = bytes.fromhex(record["payload"])
        assert int.from_bytes(payload[0:2], "little") == 2
        assert payload[32:64].hex() == body["sha256"]
        assert int.from_bytes(payload[8:16], "little") == body["body_length"]
        target = next(
            e
            for e in events
            if e["type"] == "request_target"
            and e["parent_event_id"] == body["start_sequence"]
        )
        prefix = bytes.fromhex(target["payload"])[12:].rstrip(b"\0").decode()
        assert body["url"].removeprefix("https://api.hcaptcha.test").startswith(prefix)
        captured = next(
            e
            for e in events
            if e["type"] == "artifact_captured" and e["artifact_id"] == body["artifact_id"]
        )
        assert captured["parent_event_id"] == body["body_sequence"]
    for target in json.loads((output / "request-targets.json").read_text()):
        item = next(a for a in artifacts if a["artifact_id"] == target["artifact_id"])
        assert item["kind"] == "request_target" and item["capture_origin"] == "network_request"
        assert item["sensitive"] is True and item["execution_context_id"] == "0"
        assert item["url"] == target["origin"] and item["mime_type"] == "text/plain"
        assert item["creator_event_id"] == target["target_sequence"]
        data = (output / "artifacts" / item["content_path"]).read_bytes()
        assert len(data) == target["target_length"] == item["byte_size"]
        assert hashlib.sha256(data).hexdigest() == target["sha256"] == item["sha256"]
        record = by_sequence[target["target_sequence"]]
        assert record["type"] == "request_target" and record["artifact_id"] == item["artifact_id"]
        assert record["parent_event_id"] == target["start_sequence"]
        payload = bytes.fromhex(record["payload"])
        assert payload[0:2] == b"\x02\x00" and payload[9] == 1
        assert int.from_bytes(payload[4:8], "little") == target["target_length"]
        assert data.startswith(payload[12:].rstrip(b"\0"))
        captured = next(
            e
            for e in events
            if e["type"] == "artifact_captured" and e["artifact_id"] == item["artifact_id"]
        )
        assert captured["parent_event_id"] == target["target_sequence"]
    # The independent Python mirror of the record rules accepts the broker output.
    run(
        "python3",
        str(ROOT / "tools/validate-evidence-store.py"),
        str(output / "events.jsonl"),
    )
    print(
        "PASS production receiver/broker retained sensitive request bodies, full targets and exact creator-record joins"
    )


def check_analysis(output: Path, cases: list[dict]) -> None:
    document = json.loads((output / "analysis.json").read_text())
    results = document["results"]
    assert results, "Authored source must produce actual VM candidates"
    for case in cases:
        selection = case["selection"]
        matches = {
            result["artifact_id"]
            for result in results
            for link in result.get("exact_request_links", [])
            if link["request_id"] == selection["request_id"]
            and link["root_event"] == selection["root_event"]
        }
        assert matches == set(case["expected_artifact_ids"]), (case["name"], matches)
    for result in results:
        assert result["tier"] != "proven", (
            "Source-only fixture must not invent executed guest VM proof"
        )
    print(
        "PASS real VM analyzer: exact selections, missing ACK/creator, generated/runtime and ambiguous identities"
    )
