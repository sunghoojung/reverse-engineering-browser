"""The synthetic browser peer: an explicit wire fixture, never Blink or V8."""

import hashlib
import json
import os
from pathlib import Path

from native_console_check.wire import (HELLO, MAGIC, PAGE_BYTES, REQUEST, RESPONSE, RETAINED_BYTES, STOP_ANSWERED, STOPPED, VERSION, connect,
                                   exact, response, target_record)


def fnv1a(text):
    encoded = text.encode()
    # The browser's FNV-1a, byte by byte, is far too slow in Python for the
    # snippets past 64 MiB these checks arm; past 1 MiB the synthetic peer
    # reports a 64-bit digest of the same shape instead.
    if len(encoded) > 1 << 20:
        return hashlib.blake2b(encoded, digest_size=8).hexdigest()
    value = 0xcbf29ce484222325
    for byte in encoded:
        value = ((value ^ byte) * 0x100000001b3) & 0xFFFFFFFFFFFFFFFF
    return f"{value:016x}"


class DocumentStart:
    """Synthetic mirror of the browser-process registry: byte-bounded, non-draining.

    It never compiles or runs JavaScript. It exists so the owner's wire
    admission, cursor, drop counting and refusal paths are exercised by the
    real C++ transport and the real HTTP API. Like the browser, it counts no
    scripts, snippet bytes or records per document: it retains 64 MiB of
    output and pages the records after the cursor, the first whole however
    large and then whole records while the page has room.
    """

    RECORD_OVERHEAD = 96
    PAGE_RECORD_BYTES = 320

    def __init__(self, permitted):
        self.permitted = permitted
        self.generation = 0
        self.next_script = 1
        self.next_sequence = 1
        self.scripts = []
        self.output = []
        self.retained_bytes = 0
        self.dropped = 0

    def record(self, script, kind, text):
        cost = self.RECORD_OVERHEAD + len(text.encode())
        while self.output and self.retained_bytes + cost > RETAINED_BYTES:
            oldest = self.output.pop(0)
            self.retained_bytes -= self.RECORD_OVERHEAD + len(oldest["text"].encode())
            self.dropped += 1
        self.retained_bytes += cost
        self.output.append({
            "sequence": str(self.next_sequence), "record": kind,
            "provenance": "console-document-start-script", "script_id": script["script_id"],
            "document_id": "7", "frame_id": "99", "top_frame": script["rule"]["frame"] == "top",
            "time": 1700000000000.0, "text": text,
        })
        self.next_sequence += 1
        script["records"] += 1
        if kind == "injected":
            script["injected_documents"] += 1
        if kind == "refused":
            script["refused"] += 1

    def refusal(self, text):
        # Mirror the browser: report what is still armed, without the output
        # page a reader already has.
        state = self.state(0)
        state.pop("output", None)
        state["status"] = "error"
        state["text"] = text
        return state

    def prepare(self, scripts):
        # Returns the new scripts, or a refusal; ids are spent only on success.
        if not isinstance(scripts, list) or not scripts:
            return None, self.refusal("Arm at least one document-start script")
        prepared = []
        for index, entry in enumerate(scripts):
            if not isinstance(entry, dict) or entry.get("frame") not in {"top", "child"}:
                return None, self.refusal("A document-start rule matches frame top or child")
            source = entry.get("source") or ""
            if not source:
                return None, self.refusal("A document-start snippet must be nonempty")
            rule = {"origin": entry["origin"], "frame": entry["frame"]}
            if entry.get("path_prefix"):
                rule["path_prefix"] = entry["path_prefix"]
            prepared.append({"script_id": str(self.next_script + index), "rule": rule,
                             "source_bytes": len(source.encode()), "digest": fnv1a(source),
                             "records": 0, "injected_documents": 0, "refused": 0, "source": source})
        self.next_script += len(prepared)
        return prepared, None

    def run(self, scripts):
        # A matching new document would run each new script exactly once.
        for script in scripts[:4]:
            self.record(script, "injected", "Snippet ran before this document's own scripts")
            if "__flood__" in script["source"]:
                # More reported text than the browser retains, so the oldest
                # records are evicted and counted.
                for index in range(9000):
                    self.record(script, "report", f"flood-{index:05d}-" + "x" * 7990)
            else:
                self.record(script, "report", "kinds=string:12 return=4 digest=0f0f")

    def arm(self, scripts):
        prepared, refusal = self.prepare(scripts)
        if refusal:
            return refusal
        # Replacing the set discards the previous set's output; sequences go on.
        self.scripts = prepared
        self.generation += 1
        self.output = []
        self.retained_bytes = 0
        self.dropped = 0
        self.run(prepared)
        return self.state(0)

    def add(self, scripts):
        prepared, refusal = self.prepare(scripts)
        if refusal:
            return refusal
        # The armed scripts keep running and their output stays.
        self.scripts += prepared
        self.generation += 1
        self.run(prepared)
        return self.state(0)

    def remove(self, ids):
        if not isinstance(ids, list) or not ids:
            return self.refusal("Name at least one armed script id to remove")
        armed = {script["script_id"] for script in self.scripts}
        for entry in ids:
            if entry not in armed:
                return self.refusal(f"Script {entry} is not armed")
        self.scripts = [script for script in self.scripts if script["script_id"] not in ids]
        self.generation += 1
        return self.state(0)

    def clear(self):
        # A synthetic stand-in for a clear the browser could not apply, so the
        # owner's unconfirmed-removal path runs through the real C++ relay.
        if any("__refuse_clear__" in script["source"] for script in self.scripts):
            return self.refusal("Synthetic browser kept the armed set")
        self.generation += 1
        self.scripts = []
        self.output = []
        self.retained_bytes = 0
        self.dropped = 0
        return self.state(0)

    def state(self, after):
        page, used, more = [], 0, False
        for record in self.output:
            if int(record["sequence"]) <= after:
                continue
            cost = self.PAGE_RECORD_BYTES + len(record["text"].encode())
            if page and used + cost > PAGE_BYTES:
                more = True
                break
            used += cost
            page.append(record)
        return {
            "status": "ok", "contract_version": 4, "permitted": self.permitted,
            "generation": str(self.generation), "renderer_processes": 1,
            "pending_renderer_processes": 0,
            "scripts": [{key: value for key, value in script.items() if key != "source"}
                        for script in self.scripts],
            "output": {
                "records": page, "more": more, "next_sequence": str(self.next_sequence),
                "oldest_sequence": self.output[0]["sequence"] if self.output else "0",
                "retained": len(self.output), "retained_bytes": self.retained_bytes,
                "dropped": self.dropped, "unattributed": 0, "stale": 0,
            },
        }

    def command(self, source):
        try:
            command = json.loads(source)
        except json.JSONDecodeError:
            return self.refusal("Malformed document-start command")
        if not self.permitted:
            return {"status": "unavailable", "permitted": False, "scripts": [],
                    "text": "This browser session does not permit document-start scripts"}
        operation = command.get("operation")
        if operation in {"arm", "add"}:
            if set(command) != {"operation", "scripts"}:
                return self.refusal(f"{operation} takes exactly operation and scripts")
            return (self.arm if operation == "arm" else self.add)(command["scripts"])
        if operation == "remove":
            if set(command) != {"operation", "script_ids"}:
                return self.refusal("remove takes exactly operation and script_ids")
            return self.remove(command["script_ids"])
        if operation == "clear":
            return self.clear()
        if operation == "state":
            cursor = command.get("after")
            if not isinstance(cursor, str) or not cursor.isdigit():
                return self.refusal("state takes a decimal after cursor")
            return self.state(int(cursor))
        return self.refusal("Unknown document-start operation")


def fake_browser(arguments):
    flags = dict(argument[2:].split("=", 1) for argument in arguments if argument.startswith("--") and "=" in argument)
    assert not any("remote-debugging" in argument for argument in arguments)
    # The switch alone permits the experiment; it arms nothing by itself.
    document_start = DocumentStart("--reb-native-console-document-start" in arguments)
    live = "--reb-native-console-live-binding" in arguments
    token_path = Path(flags["reb-native-console-token-file"])
    assert token_path.stat().st_mode & 0o777 == 0o600
    assert token_path.parent.stat().st_mode & 0o777 == 0o700
    assert Path(flags["user-data-dir"]) == token_path.parent / "profile"
    (token_path.parent / "fixture-pid").write_text(f"{os.getpid()} {os.getppid()}")
    stream = connect(flags["reb-native-console-socket"])
    stream.sendall(HELLO.pack(0x52454249, 1, 64, int(flags["reb-native-console-session-id"]), bytes.fromhex(token_path.read_text().strip()), bytes(16)))
    stream.settimeout(None)
    origin = "http://127.0.0.1:fixture"
    target_id = 0
    # Opt-in page with frames for the agent iframe check: a top document, a
    # same-site child on another localhost port and a cross-site child on
    # 127.0.0.1, which site isolation would put in its own renderer process.
    # Listing order follows the browser's, which groups frames by process.
    frames = None
    # More documents than the 64 a listing once held, the last with a URL and
    # label far past the fixed fields a target record once had.
    extra = []
    if "--reb-test-many-targets" in arguments:
        extra = [target_record(1000 + index, f"http://127.0.0.1:{20000 + index}", f"frame #{1000 + index}",
                               f"http://127.0.0.1:{20000 + index}/frame.html", False) for index in range(298)]
        extra.append(target_record(1298, "http://127.0.0.1:29999", "long " + "l" * (64 << 10),
                                   "http://127.0.0.1:29999/" + "u" * (1 << 20), False))
    if "--reb-test-frames" in arguments:
        frames = [
            {"id": 1, "origin": "http://localhost:41001", "url": "http://localhost:41001/top.html", "top": True, "name": "", "parent": None},
            {"id": 2, "origin": "http://localhost:41002", "url": "http://localhost:41002/same-site.html", "top": False, "name": "same", "parent": 1},
            {"id": 3, "origin": "http://127.0.0.1:41003", "url": "http://127.0.0.1:41003/challenge.html", "top": False, "name": "challenge", "parent": 1},
        ]
        next_frame_id = 4
    handles = {}
    pending_handles = set()
    logs = []
    next_handle = 0
    last = None
    answered = 0
    def endless(request):
        # A command runs until the owner's Stop names it, forwarded while it
        # is in flight; then it answers stopped, as the renderer does.
        magic, version, operation, stop, target, size, reserved = REQUEST.unpack(exact(stream, 32))
        assert (magic, version, operation, stop, target, size, reserved) == (MAGIC, VERSION, 5, request, 0, 0, 0)
        response(stream, request, 0, STOPPED, status=7)
    try:
        while True:
            magic, version, operation, request, target, size, reserved = REQUEST.unpack(exact(stream, 32))
            assert magic == MAGIC and version == VERSION and reserved == 0
            # A Stop that crossed the answer to the request it names is spent.
            if operation == 5:
                assert request == answered and target == 0 and size == 0
                continue
            answered = request
            source = exact(stream, size).decode()
            frame = next((entry for entry in frames if entry["id"] == target), None) if frames else None
            if operation == 1 and frames:
                records = []
                for entry in frames:
                    label = f"{'top' if entry['top'] else 'frame'} #{entry['id']}{'' if entry['top'] else ' ' + entry['name']} · Synthetic frames"
                    records.append(target_record(entry["id"], entry["origin"], label, entry["url"], entry["top"]))
                response(stream, request, 10, b"".join(records), count=len(records),
                         flags=STOP_ANSWERED | (2 if document_start.permitted else 0))
            elif operation == 1:
                # A live capture document keeps its identity across listings; a
                # disposable fixture renumbers so stale-target paths are reachable.
                if not (live and target_id):
                    target_id += 1
                records = [target_record(target_id, origin, "Synthetic transport fixture", "http://127.0.0.1:fixture/page", True), *extra]
                response(stream, request, 10, b"".join(records), count=len(records),
                         flags=STOP_ANSWERED | (2 if document_start.permitted else 0))
            elif operation == 4:
                # No target: the armed set belongs to the session, so it can
                # never be pinned to or satisfied by a stale document.
                assert target == 0
                response(stream, request, 12, json.dumps(document_start.command(source)).encode())
            elif frames and frame is None:
                response(stream, request, 0, b"Selected document changed", status=2)
            elif frames and operation == 2 and source == "location.origin":
                response(stream, request, 4, frame["origin"].encode())
            elif frames and operation == 2 and source == "Array.from(location.ancestorOrigins)":
                parent = next((entry for entry in frames if entry["id"] == frame["parent"]), None)
                response(stream, request, 8, json.dumps([parent["origin"]] if parent else []).encode())
            elif frames and operation == 2 and source == "location.reload()":
                # A reload commits a new document in the same frame: a new id,
                # never the old one, exactly like the browser's weak documents.
                frame["id"] = next_frame_id
                next_frame_id += 1
                response(stream, request, 0, b"undefined")
            elif not frames and target != target_id:
                response(stream, request, 0, b"Selected document changed", status=2)
            elif operation == 3:
                command = json.loads(source)
                op = command["operation"]
                value = {"status": "ok"}
                if op == "evaluate":
                    expression = command["source"]
                    if expression == "while (true) {}":
                        endless(request)
                        continue
                    elif expression == "__malformed_native_reply__":
                        stream.sendall(RESPONSE.pack(MAGIC, VERSION, 0, request, 11, 0, 0, 0xFFFFFFFF, 0))
                        continue
                    elif expression.startswith("throw "):
                        value = {"status": "exception", "text": "Error: fixture exception", "location": {"url": "reb-console", "line": 1, "column": 7}, "stack": [{"url": "reb-console", "line": 1, "column": 7}]}
                    else:
                        kind, text = "string", expression
                        if expression == "window.fixture + 1":
                            kind, text = "number", "42"
                        elif expression == "console.log(\"hello\")":
                            kind, text = "undefined", "undefined"
                            logs.append({"text": "hello", "url": "reb-console", "line": 1, "level": "info", "time": 1, "stack": ""})
                        elif expression.startswith("console.log('x'.repeat(") and expression.endswith("))"):
                            # A message of any size is kept and polled whole.
                            kind, text = "undefined", "undefined"
                            logs.append({"text": "x" * int(expression[23:-2]), "url": "reb-console", "line": 1, "level": "info", "time": 1, "stack": ""})
                        elif expression.startswith("await ") or expression == "new Promise(() => {})":
                            kind, text = "promise", "Promise {<pending>}"
                        elif expression == "window.previewObject":
                            kind, text = "object", "Object"
                        elif expression == "document.body":
                            kind, text = "object", "<BODY>"
                        elif expression == "document.querySelector":
                            kind, text = "function", "ƒ querySelector(…)"
                        elif expression == "$_" and last:
                            kind, text = last["type"], last["text"]
                        preview = {"type": kind, "text": text}
                        if expression.startswith("await "):
                            preview["top_level_await"] = True
                        if kind in ["object", "function", "promise"]:
                            next_handle += 1
                            preview["handle"] = str(next_handle)
                            handles[str(next_handle)] = preview
                            if expression == "new Promise(() => {})":
                                pending_handles.add(str(next_handle))
                        if kind == "function":
                            preview["location"] = {"url": "https://checkout.acme.test/assets/cart.js", "line": 1, "column": 1}
                        value["value"] = preview
                        last = preview
                elif op == "poll":
                    # At least one message, then whole messages while the page has room.
                    page, used = [], 0
                    while logs and (not page or used + len(logs[0]["text"]) <= PAGE_BYTES):
                        used += len(logs[0]["text"])
                        page.append(logs.pop(0))
                    value.update(messages=page, dropped=0, more=bool(logs))
                elif op == "traffic":
                    value.update(events=[{"event_id": "1", "document_id": str(target), "resource_id": "81", "after_request_id": "2", "origin": "http://127.0.0.1", "method": "GET", "status": 200, "network_error": 0, "cached": False, "time": 1, "operation": "resource_load_complete"}], dropped=0)
                elif op == "clear":
                    handles.clear()
                    logs.clear()
                    last = None
                elif op == "complete":
                    entries = ["fixture", "previewObject"] if not command["path"] else ["value", "toString"]
                    value["items"] = [{"name": name, "kind": "function" if name == "toString" else "property"} for name in entries if name.startswith(command["prefix"])]
                elif op == "last":
                    value["value"] = last
                elif command.get("handle") not in handles:
                    value = {"status": "error", "text": "Value was released, cleared, or belongs to another document"}
                elif op == "inspect":
                    properties = [{"name": "value", "accessor": True, "value": {"type": "accessor", "text": "[Getter / Setter]"}}, {"name": "fixture", "value": {"type": "number", "text": "41"}}] if command["offset"] == 0 else []
                    value.update(properties=properties, more=False, offset=2)
                elif op == "await" and command["handle"] in pending_handles:
                    value["status"] = "pending"
                elif op == "await":
                    value["value"] = {"type": "number", "text": "42"}
                elif op in ["release", "cancel"]:
                    handles.pop(command["handle"])
                    value["text"] = "Value released"
                elif op == "store":
                    value["text"] = "window.temp1"
                elif op == "source":
                    value["text"] = "function querySelector(selector) { /* synthetic fixture */ }"
                elif op == "listeners":
                    value.update(properties=[], more=False, offset=0)
                elif op in ["monitor", "unmonitor"]:
                    value["text"] = "Synthetic event monitor response"
                response(stream, request, 11, json.dumps(value).encode())
            elif source == "__malformed_native_reply__":
                stream.sendall(RESPONSE.pack(MAGIC, VERSION, 0, request, 4, 0, 0, 0xFFFFFFFF, 0))
            elif source.startswith("throw "):
                response(stream, request, 0, b"fixture exception", status=4)
            elif source == "while (true) {}":
                endless(request)
            elif source.startswith("/*") and source.endswith("*/ 6 * 7"):
                response(stream, request, 3, b"42")
            elif source == "window.fixture + 1":
                response(stream, request, 3, b"42")
            else:
                response(stream, request, 4, source.encode())
    except (EOFError, BrokenPipeError, ConnectionResetError):
        pass
    finally:
        stream.close()
    return 0
