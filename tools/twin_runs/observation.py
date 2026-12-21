"""What one stored session says the page did, as seen from outside the page.

The session is read through the real backend (`origin-trace-backend --store`),
so requests are the rows Traffic shows and losses are the ones
`get_session_completeness` names. Nothing here parses the event store itself.
"""

from __future__ import annotations

from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import time
from typing import Iterator
import urllib.request

from live_acceptance.evidence import Api, for_row, request_records

START_SECONDS = 60
INDEX_SECONDS = 900
# The evidence a page's behavior is judged on. A named gap in another category,
# such as a sampling window that closed, cannot hide a request or a script.
JUDGED_CATEGORIES = {"network", "artifact"}


class ReadError(Exception):
    pass


@contextmanager
def backend(executable: Path, directory: Path) -> Iterator[Api]:
    store = directory / "events.jsonl"
    if not store.is_file():
        raise ReadError(f"{directory} is not a stored session: it has no events.jsonl")
    with tempfile.TemporaryDirectory(prefix="reb-twin-read-") as scratch:
        own = Path(scratch)
        endpoint = own / "endpoint"
        log = own / "log"
        with log.open("wb") as output:
            process = subprocess.Popen(
                [str(executable), "--port", "0", "--endpoint-file", str(endpoint), "--store", str(store),
                 "--trace-store", str(directory / "origin-trace.jsonl"),
                 "--signal-store", str(directory / "request-signals.jsonl"),
                 "--artifacts", str(directory / "artifacts"), "--api-collection", str(own / "collection.json"),
                 "--local-analyst", str(own / "analyst.json"),
                 "--js-invocation-site-store", str(own / "sites.json")],
                stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + START_SECONDS
            while not (endpoint.is_file() and endpoint.read_text().strip()):
                if process.poll() is not None or time.monotonic() > deadline:
                    raise ReadError(f"the backend did not serve {directory}: {log.read_text(errors='replace')[-800:]}")
                time.sleep(0.05)
            address = endpoint.read_text().strip()
            with urllib.request.urlopen(address + "/api/health", timeout=30) as response:
                instance = json.load(response).get("instance_id", "")
            yield Api(address, instance)
        finally:
            process.terminate()
            try:
                process.wait(15)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def indexed(api: Api) -> dict:
    """The completeness answer, once every index has read the whole store.

    A backend answers while it still reads a large store, and its request list
    then lacks the newest requests. Judged too early, those would look like
    requests the page never made.
    """
    deadline = time.monotonic() + INDEX_SECONDS
    while True:
        verdict = api.get("/api/session/completeness")
        behind = any(cause["code"] == "index_behind" for cause in verdict["causes"])
        if not behind and api.get("/api/requests", limit=1)["index"]["complete"]:
            return verdict
        if time.monotonic() > deadline:
            raise ReadError("the backend did not finish indexing the session")
        time.sleep(0.3)


def without_port(host: str) -> str:
    head, separator, port = host.rpartition(":")
    return head if separator and port.isdigit() and not head.endswith(":") else host


def configuration(directory: Path) -> dict | None:
    try:
        stored = json.loads((directory / "capture-configuration-v1.json").read_text())
    except (OSError, ValueError):
        return None
    sites = directory / "native-js-dispatch-sites.json"
    return {"category_mask": stored.get("category_mask"), "complete_recording": stored.get("complete_recording"),
            "captures": stored.get("captures") or {},
            "js_dispatch_sites_sha256": hashlib.sha256(sites.read_bytes()).hexdigest() if sites.is_file() else None}


def request_of(api: Api, row: dict, bodies: dict) -> dict:
    target = row.get("target")
    path, separator, query = (target or "").partition("?")
    # None means no record says what was sent, which a lost record also looks like.
    known = [body for body in for_row(bodies, row) if body.sha256 or body.state in ("no_body", "empty")]
    sent = next((body for body in known if body.sha256), known[0] if known else None)
    body = {"length": sent.body_length, "sha256": sent.sha256, "artifact_id": sent.artifact_id} if sent else None
    # Only a JSON body of a session that kept its bytes can be compared field by field.
    if sent and sent.artifact_id not in (None, "0"):
        try:
            body["json"] = json.loads(api.content(sent.artifact_id))
        except (ValueError, UnicodeDecodeError):
            pass
    got = row.get("response_body") or {}
    root = row["root"]
    return {
        "evidence": {"session_id": root["session_id"], "process_id": root["process_id"],
                     "sequence_number": root["sequence_number"], "request_id": root["request_id"]},
        "method": row.get("method"), "host": without_port(row.get("domain") or row.get("host") or ""),
        "path": path if target is not None else None, "query": query if separator else None,
        "type": row.get("type"), "status": row.get("status"), "sent": body,
        "response_sha256": got.get("sha256"), "started_ns": int(row["first_time_ns"]),
        "ended_ns": int(row["last_time_ns"]),
    }


def losses(causes: list[dict]) -> list[dict]:
    """The losses that could hide a request, a script or an artifact."""
    named = [cause for cause in causes if cause["code"] == "named_gap"]
    elsewhere = sum(int(cause["count"]) for cause in named if cause.get("category") not in JUDGED_CATEGORIES)
    found = []
    for cause in causes:
        if cause["certainty"] != "loss" or cause in named and cause.get("category") not in JUDGED_CATEGORIES:
            continue
        # The broker counts each gap marker it stores as a drop, whatever the
        # marker names, so a closed sampling window alone is a count of 1.
        if cause["code"] == "broker_queue_drops" and int(cause["count"]) <= elsewhere:
            continue
        found.append({"code": cause["code"], "count": cause.get("count"), "message": cause.get("message")})
    return found


def observe(executable: Path, directory: Path) -> dict:
    directory = directory.absolute()
    with backend(executable, directory) as api:
        verdict = indexed(api)
        bodies, _ = request_records(api)
        rows = [row for row in api.rows() if not row.get("browser_internal") and not row.get("extension_id")]
        requests = [request_of(api, row, bodies) for row in rows]
        scripts = [{"sha256": event["compiled_script"]["sha256"], "kind": event["compiled_script"]["kind"],
                    "evidence": {key: event[key] for key in ("session_id", "process_id", "sequence_number")}}
                   for event in api.events("script_compiled") if (event.get("compiled_script") or {}).get("sha256")]
        artifacts = [{"sha256": item["sha256"], "kind": item["kind"], "origin": item.get("capture_origin"),
                      "evidence": {"session_id": item["session_id"], "artifact_id": item["artifact_id"]}}
                     for item in api.artifacts()]
    return {"directory": str(directory), "configuration": configuration(directory),
            "completeness": verdict["verdict"], "losses": losses(verdict["causes"]), "requests": requests, "scripts": scripts,
            "artifacts": artifacts}
