"""A stand-in Origin Trace backend and the evidence a correct capture would hold."""

from __future__ import annotations

import http.server
import json
import threading
from urllib.parse import parse_qs, urlsplit

from live_acceptance.evidence import Api
from live_acceptance.fixture import POLL_SECONDS, sha256
from live_acceptance_tests.support import INSTANCE


class FakeBackend:
    """A stand-in for the Origin Trace backend that answers with its JSON shapes."""

    def __init__(self):
        self.rows, self.events = [], []
        # What each answer says about the request index; the last one repeats.
        self.index = [{"complete": True, "indexed_end": "9", "store_end": "9"}]
        self.artifacts: dict[str, tuple[dict, bytes]] = {}
        self.answers: dict[tuple[str, str], dict] = {}
        self.summary = {"checks": [], "request_tabs": {"unresolved": "0", "rows": "0"}}
        self.context = {"capture_options": {}}
        backend = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def reply(self, status, body, extra=()):
                data = body if isinstance(body, bytes) else json.dumps(body).encode()
                self.send_response(status)
                self.send_header("Content-Length", str(len(data)))
                for name, value in extra:
                    self.send_header(name, value)
                self.end_headers()
                self.wfile.write(data)

            def do_GET(self):
                if self.headers.get("x-reb-expected-instance") != INSTANCE:
                    return self.reply(409, {"error": "the backend instance changed", "code": "state_conflict",
                                            "details": {}})
                parts = urlsplit(self.path)
                query = {key: values[0] for key, values in parse_qs(parts.query).items()}
                self.reply(*backend.answer(parts.path, query))

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, args=(POLL_SECONDS,), daemon=True).start()
        self.api = Api(f"http://127.0.0.1:{self.server.server_address[1]}", INSTANCE)

    def stop(self):
        self.server.shutdown()
        self.server.server_close()

    def artifact(self, kind: str, data: bytes, **fields) -> str:
        artifact_id = str(len(self.artifacts) + 1)
        self.artifacts[artifact_id] = ({"artifact_id": artifact_id, "kind": kind, "sha256": sha256(data),
                                        "byte_size": len(data), **fields}, data)
        return artifact_id

    @staticmethod
    def page(items, query, key):
        start, limit = int(query.get("after", "0")), int(query.get("limit", "500"))
        chosen = items[start:start + limit]
        return {"count": len(chosen), key: chosen,
                "query": {"limited": start + limit < len(items), "next_after": str(start + len(chosen))}}

    def answer(self, path, query):
        if path == "/api/requests":
            limit, offset = int(query.get("limit", "100")), int(query.get("offset", "0"))
            through = int(query.get("through", len(self.rows)))
            chosen = self.rows[offset:min(offset + limit, through)]
            return 200, {"format": "reb-request-index-v2", "total": len(self.rows), "through": through,
                         "offset": offset, "limit": limit, "returned": len(chosen),
                         "next_offset": offset + limit if offset + limit < through else None, "requests": chosen,
                         "index": self.index.pop(0) if len(self.index) > 1 else self.index[0]}
        if path in ("/api/events", "/api/events/wait"):
            types = set(query.get("type", "").split(","))
            found = [event for event in self.events if event["type"] in types
                     and all(str(event.get(key)) == query[key] for key in ("process_id", "request_id") if key in query)]
            return 200, self.page(found, query, "events")
        if path == "/api/artifacts":
            kinds = set(query["kind"].split(",")) if "kind" in query else None
            found = [meta for meta, _ in self.artifacts.values()
                     if (kinds is None or meta["kind"] in kinds)
                     and query.get("sha256", meta["sha256"]) == meta["sha256"]
                     and query.get("artifact_id", meta["artifact_id"]) == meta["artifact_id"]]
            return 200, self.page(found, query, "artifacts")
        if path.startswith("/api/artifacts/") and path.endswith("/content"):
            _, data = self.artifacts[path.split("/")[3]]
            offset, limit = int(query.get("offset", "0")), int(query.get("limit", str(2 * 1024 * 1024)))
            return 200, data[offset:offset + limit], [("x-artifact-total-bytes", str(len(data)))]
        if path == "/api/session/summary":
            return 200, self.summary
        if path == "/api/session/context":
            return 200, self.context
        key = query.get("request_id") or query.get("name") or ""
        if (path, key) in self.answers:
            return 200, self.answers[(path, key)]
        if path == "/api/request-stack":
            return 200, {"status": "not_recorded"}
        return 200, {"hops": []}


class Builder:
    """The evidence a correct capture would hold, in the backend's shapes."""

    def __init__(self, backend: FakeBackend):
        self.backend = backend
        self.next_request = 100

    def row(self, target: str | None, method: str = "GET", **fields) -> dict:
        self.next_request += 1
        request_id = str(self.next_request)
        row = {"id": f"1:7:{request_id}", "method": method, "target": target[:116] if target else None,
               "host": "127.0.0.1:1", "url_truncated": bool(target) and len(target) > 116,
               "target_length": len(target) if target else None, "tab_id": "1", "tab_ids": ["1"],
               "tab_link": None, "tab_reason": None, "initiator": "script", "initiator_frame": None,
               "root": {"session_id": "1", "process_id": 7, "sequence_number": "1", "request_id": request_id},
               "members": [{"session_id": "1", "process_id": 7, "request_id": request_id, "records": 3}],
               "response_body": {"case": "no_record"}, **fields}
        self.backend.rows.append(row)
        return row

    def kept_body(self, row: dict, data: bytes) -> None:
        row["response_body"] = {"case": "captured", "artifact_id": self.backend.artifact("response_body", data),
                                "body_length": str(len(data)), "captured_length": str(len(data)),
                                "sha256": sha256(data)}

    def block(self, source: str, pairs, status: int | None = None) -> dict:
        first = f"HTTP/1.1 {status} OK" if status else "GET /x HTTP/1.1"
        data = ("\r\n".join([first, *(f"{name}: {value}" for name, value in pairs)]) + "\r\n\r\n").encode("latin-1")
        kind = "response_headers" if status else "request_headers"
        block = {"source": source, "state": "captured", "artifact": "verified", "block_bytes": len(data),
                 "header_count": len(pairs), "artifact_id": self.backend.artifact(kind, data),
                 "headers": [{"name": name, "value": value} for name, value in pairs]}
        if status:
            block["status_code"] = status
        return block

    def stack(self, row: dict, frames: list, **fields) -> None:
        self.backend.answers[("/api/request-stack", row["root"]["request_id"])] = {
            "status": "recorded", "state": "captured", "frames": frames, **fields}

    def request_body(self, row: dict, state: int, data: bytes, kind: int = 1, flags: int = 0x13,
                     version: int = 2) -> None:
        """A request_body record (native network v2 and v3); flag bit 1 carries the digest."""
        artifact = "0"
        captured = 0
        if state in (4, 5):
            captured = len(data) if state == 4 else 16 * 1024 * 1024
            artifact = self.backend.artifact("request_body", data[:captured])
        digest = bytes.fromhex(sha256(data)) if flags & 0x02 else bytes(32)
        record = (version.to_bytes(2, "little") + b"\x80\x00" + bytes([kind, state, flags, 0])
                  + len(data).to_bytes(8, "little")
                  + captured.to_bytes(8, "little") + bytes(8) + digest + bytes(64))
        self.event("request_body", row, record, artifact)

    def request_target(self, row: dict, target: bytes, retention: int = 1) -> None:
        artifact = self.backend.artifact("request_target", target)
        record = (b"\x01\x00\x80\x00" + len(target).to_bytes(4, "little") + bytes([0, retention, 0, 0])
                  + target[:116].ljust(116, b"\x00"))
        self.event("request_target", row, record, artifact)

    def event(self, kind: str, row: dict, record: bytes, artifact: str) -> None:
        self.backend.events.append({"type": kind, "process_id": 7, "request_id": row["root"]["request_id"],
                                    "sequence_number": str(len(self.backend.events) + 1),
                                    "artifact_id": artifact, "payload": record.hex()})


def frame(index, url, line, kind="javascript", **fields):
    return {"index": index, "kind": kind, "resolution": {"status": "resolved", "url": f"http://127.0.0.1:1{url}",
                                                          "line": line, "column": 5, "artifact_id": "1"}, **fields}
