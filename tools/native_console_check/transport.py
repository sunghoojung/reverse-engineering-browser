"""The C++ transport through the bridge, and with --browser real Blink/V8 execution."""

import http.server
import json
import os
import subprocess
import sys
import threading
import time

from native_console_check.harness import bridge, exchange, kill_browser_group, receive, send
from native_console_check.wire import (LARGE, MAGIC, RECORD_LIMIT, REQUEST, RETAINED_BYTES, STOP_ANSWERED, STOPPED, TARGET, VERSION,
                                   read_targets)


# More child documents than the 64 a listing once held, for the real browser.
MANY_FRAMES = 80


class Fixture(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        content = b"<!doctype html><title>Native console fixture</title><script>window.fixture=41;window.previewCalls=0;window.previewObject={get value(){window.previewCalls++;return 1},toString(){window.previewCalls++;return 'unsafe'}};</script><h1>Native console fixture</h1>"
        if self.path == "/many-frames":
            content = ("<!doctype html><title>Many frames</title>" +
                       "".join(f'<iframe src="/frame-{index}"></iframe>' for index in range(MANY_FRAMES))).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(content)))
        self.end_headers()
        self.wfile.write(content)

    def log_message(self, *_args):
        pass


def wait_unreaped(pid, timeout=5):
    """Return once pid has exited, leaving it unreaped like waitid(WNOWAIT)."""
    if hasattr(os, "waitid"):
        os.waitid(os.P_PID, pid, os.WEXITED | os.WNOWAIT)
        return
    # macOS Python before 3.13 has no waitid; ps reports the zombie as Z.
    deadline = time.monotonic() + timeout
    while not subprocess.run(["ps", "-o", "stat=", "-p", str(pid)], capture_output=True,
                             text=True).stdout.strip().startswith("Z"):
        assert time.monotonic() < deadline, "Exited fixture never became a zombie"
        time.sleep(0.01)


def check(binary, browser):
    # Keep an exited group leader unreaped, exactly as a peer can be when
    # the console closes its socket before bridge() tears the fixture down.
    with subprocess.Popen([sys.executable, "-c", "pass"], start_new_session=True) as exited:
        wait_unreaped(exited.pid)
        kill_browser_group(exited)
        assert exited.wait(timeout=5) == 0, "Exited browser fixture was not reaped"
    for flag in ["--version", "-v", "-V"]:
        assert subprocess.check_output([binary, flag]) == b"4\n"
    invalid = subprocess.run([binary, "--unexpected"], capture_output=True)
    assert invalid.returncode == 2 and b"USAGE" in invalid.stdout
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    url = f"http://127.0.0.1:{server.server_port}/"
    try:
        with bridge(binary, (browser, url) if browser else None) as process:
            request = 0
            def run(operation=1, target=0, source=""):
                nonlocal request
                request += 1
                return exchange(process, request, operation, target, source)
            # This wait includes the browser's own start. A build's first launch
            # on a loaded machine once missed 15 s before spawning any helper;
            # later launches list the frame in 3-4 s. The message says whether
            # the browser connected (status 6 is disconnected) and still runs.
            started = time.monotonic()
            while True:
                header, payload = run()
                if header[6]:
                    break
                browser_state = "running" if process.native_browser is None or process.native_browser.poll() is None \
                    else f"exited {process.native_browser.returncode}"
                assert time.monotonic() - started < 60, (
                    f"HTTP fixture never became an eligible frame in {time.monotonic() - started:.1f} s: "
                    f"last status {header[2]}, {header[6]} targets, browser {browser_state}")
                time.sleep(0.1)
            target = TARGET.unpack_from(payload)[0]
            header, payload = run(2, target, "window.fixture + 1")
            assert header[2] == 0 and header[4] == 3 and payload == b"42"
            header, _ = run(2, target, "throw 'fixture'")
            assert header[2] == 4
            # A command runs until it returns. A Stop from the owner, sent while
            # it runs, ends it in the page and the session goes on.
            request += 1
            send(process, request, 2, target, "while (true) {}")
            time.sleep(0.5)
            send(process, request, 5)
            header, payload = receive(process, request)
            assert header[2] == 7 and payload == STOPPED, (header, payload)
            # A Stop that crosses the answer is spent, not an error.
            send(process, request, 5)
            header, payload = run(2, target, "window.fixture + 1")
            assert header[2] == 0 and payload == b"42", "Execution did not recover after Stop"
            # Input of any size up to the record bound reaches the page whole,
            # including one past the 64 MiB a record was once capped at.
            header, payload = run(2, target, "/*" + "a" * (8 << 20) + "*/ 6 * 7")
            assert header[2] == 0 and payload == b"42", (header, payload)
            header, payload = run(2, target, "/*" + "a" * LARGE + "*/ 6 * 7")
            assert header[2] == 0 and payload == b"42", (header, payload)
            if browser:
                header, _ = run(2, target, "window.previewObject")
                assert header[4] == 8
                _, payload = run(2, target, "window.previewCalls")
                assert payload == b"0", "Preview invoked page code"
                # A result of any size returns whole: 3 MiB of UTF-8 here.
                header, payload = run(2, target, "'雪'.repeat(1 << 20)")
                assert header[2] == 0 and header[5] == 0 and payload.decode("utf-8", errors="strict") == "雪" * (1 << 20)
                def runtime(operation, **fields):
                    header, data = run(3, target, json.dumps({"operation": operation, **fields}))
                    assert header[4] == 11 and header[2] == 0, (header, data)
                    return json.loads(data)
                logged = runtime("evaluate", source='console.log("hello")')
                assert logged["value"]["type"] == "undefined", logged
                assert any(message["text"] == "hello" for message in runtime("poll")["messages"])
                obj = runtime("evaluate", source="window.previewObject")["value"]
                properties = runtime("inspect", handle=obj["handle"], offset=0)["properties"]
                assert next(p for p in properties if p["name"] == "value")["accessor"]
                assert runtime("evaluate", source="window.previewCalls")["value"]["text"] == "0"
                runtime("evaluate", source="let consoleLexical = {method() {return 1}}")
                assert any(item["name"] == "consoleLexical" for item in runtime("complete", path=[], prefix="consoleLex" )["items"])
                assert any(item["name"] == "method" for item in runtime("complete", path=["consoleLexical"], prefix="met")["items"])
                # Engine REPL promises are distinct from promises returned by
                # user code. Top-level await may settle before the reply.
                awaited = runtime("evaluate", source="await Promise.resolve(42)")["value"]
                if awaited["type"] == "promise":
                    awaited = runtime("await", handle=awaited["handle"])["value"]
                assert awaited["type"] == "number" and awaited["text"] == "42", awaited
                deferred = runtime("evaluate", source="await new Promise(resolve => setTimeout(() => resolve(43), 500))")["value"]
                # The browser before #799 does not say that the command waits.
                assert deferred["type"] == "promise" and deferred["top_level_await"] is True, deferred
                assert runtime("await", handle=deferred["handle"])["status"] == "pending"
                assert runtime("store", handle=deferred["handle"])["status"] == "error"
                last_deferred = runtime("last")["value"]
                deadline = time.monotonic() + 5
                while True:
                    settled = runtime("await", handle=last_deferred["handle"])
                    if settled["status"] != "pending":
                        break
                    assert time.monotonic() < deadline, settled
                    time.sleep(.05)
                assert settled["status"] == "ok" and settled["value"]["text"] == "43", settled
                promise = runtime("evaluate", source="Promise.resolve(42)")["value"]
                assert promise["type"] == "promise" and "top_level_await" not in promise, promise
                assert runtime("await", handle=promise["handle"])["value"]["text"] == "42"
                # An object that resembles the engine wrapper remains user
                # evidence, including its property descriptor and getter.
                fake = runtime("evaluate", source="Promise.resolve({get ['.repl_result']() { window.previewCalls++; return 99 }})")["value"]
                fake_result = runtime("await", handle=fake["handle"])["value"]
                assert fake_result["type"] == "object", fake_result
                assert runtime("inspect", handle=fake_result["handle"], offset=0)["properties"][0]["accessor"]
                assert runtime("evaluate", source="window.previewCalls")["value"]["text"] == "0"
                runtime("release", handle=obj["handle"])
                assert runtime("inspect", handle=obj["handle"], offset=0)["status"] == "error"
                stored = runtime("store", handle=promise["handle"])["text"]
                assert stored.startswith("window.temp")
                assert runtime("evaluate", source=stored)["value"]["type"] == "promise"
                function = runtime("evaluate", source="function consoleSample(a) {return a}; consoleSample")["value"]
                assert "consoleSample" in runtime("source", handle=function["handle"])["text"]
                dom = runtime("evaluate", source="document.body")["value"]
                runtime("evaluate", source="document.body.addEventListener('click', function fixtureClick() {})")
                assert any(prop["name"].startswith("click") and prop["value"]["type"] == "function" for prop in runtime("listeners", handle=dom["handle"])["properties"])
                runtime("monitor", handle=dom["handle"])
                runtime("evaluate", source="document.body.click()")
                assert any(message["text"] == "event: click" for message in runtime("poll")["messages"])
                # Standalone unmonitorEvents reevaluates the Element and gets a
                # new handle. Monitoring follows native node identity, not IDs.
                same_dom = runtime("evaluate", source="document.body")["value"]
                runtime("unmonitor", handle=same_dom["handle"])
                runtime("evaluate", source="document.body.click()")
                assert not any(message["text"] == "event: click" for message in runtime("poll")["messages"])
                pending = runtime("evaluate", source="new Promise(() => {})")["value"]
                assert runtime("await", handle=pending["handle"])["status"] == "pending"
                runtime("cancel", handle=pending["handle"])
                assert runtime("await", handle=pending["handle"])["status"] == "error"
                typed = runtime("evaluate", source="new Uint8Array(65537)")["value"]
                # Paging reaches every index, past the 65536 once listed.
                typed_properties = runtime("inspect", handle=typed["handle"], offset=65520)
                assert typed_properties["status"] == "ok" and len(typed_properties["properties"]) == 16
                assert typed_properties["more"] is True and typed_properties["offset"] == 65536, typed_properties
                assert all(prop["value"]["type"] == "number" and prop["value"]["text"] == "0" for prop in typed_properties["properties"])
                last_page = runtime("inspect", handle=typed["handle"], offset=65536)
                assert [prop["name"] for prop in last_page["properties"]] == ["65536"] and last_page["more"] is False, last_page
                proxy = runtime("evaluate", source="new Proxy(new Uint8Array(4), {getOwnPropertyDescriptor() { window.previewCalls++; return undefined }})")["value"]
                assert runtime("inspect", handle=proxy["handle"], offset=0)["status"] == "error"
                assert runtime("evaluate", source="window.previewCalls")["value"]["text"] == "0"
                # No message count or size: every message is kept whole until
                # polled, and a backlog past one page arrives over several.
                runtime("evaluate", source="for (let i=0;i<40;i++) console.log('queue-' + i)")
                messages = runtime("poll")
                assert [message["text"] for message in messages["messages"]] == [f"queue-{i}" for i in range(40)], messages
                assert messages["dropped"] == 0 and messages["more"] is False
                runtime("evaluate", source="for (let i=0;i<16;i++) console.log(String.fromCharCode(1).repeat(2048))")
                messages = runtime("poll")
                assert len(messages["messages"]) == 16 and messages["dropped"] == 0
                assert all(message["text"] == "\x01" * 2048 for message in messages["messages"])
                runtime("evaluate", source="for (let i=0;i<12;i++) console.log(String(i).padEnd(1 << 20, 'x'))")
                polled, pages = [], 0
                while True:
                    page = runtime("poll")
                    polled += [message["text"] for message in page["messages"]]
                    pages += 1
                    if not page["more"]:
                        break
                assert pages > 1, "a 12 MiB backlog fit one page"
                assert polled == [str(i).ljust(1 << 20, "x") for i in range(12)], "a message was lost or cut across pages"
                runtime("evaluate", source="fetch('/console-resource')")
                deadline = time.monotonic() + 5
                while True:
                    activity = runtime("traffic")
                    if activity["events"]:
                        break
                    assert time.monotonic() < deadline, "No browser resource completion metadata"
                    time.sleep(.05)
                assert all(event["document_id"] == str(target) and event["operation"] == "resource_load_complete" for event in activity["events"])
                assert runtime("evaluate", source="throw new Error('console failure')")["status"] == "exception"
                runtime("clear")
                run(2, target, "location.href = '/next'; 1")
                time.sleep(0.3)
            else:
                run()
            header, _ = run(2, target, "window.fixture + 1")
            assert header[2] == 2, "Stale selection was reused"
            if not browser:
                # A message of any size polls whole through the real relay.
                header, payload = run()
                target = TARGET.unpack_from(payload)[0]
                header, data = run(3, target, json.dumps({"operation": "evaluate", "source": "console.log('x'.repeat(3145728))"}))
                assert header[2] == 0, (header, data[:200])
                header, data = run(3, target, json.dumps({"operation": "poll"}))
                polled = json.loads(data)
                assert [len(message["text"]) for message in polled["messages"]] == [3 << 20] and polled["more"] is False
            if browser:
                # Every eligible document is listed and selectable, past the
                # 64 a listing once held: a top document with eighty frames.
                header, payload = run()
                top = next(item for item in read_targets(payload, header[6]) if item["top"])
                run(2, top["id"], "location.href = '/many-frames'; 1")
                deadline = time.monotonic() + 30
                while True:
                    header, payload = run()
                    listed = read_targets(payload, header[6])
                    frames = [item for item in listed if "/frame-" in item["url"]]
                    if len(frames) == MANY_FRAMES and any(item["top"] and item["url"].endswith("/many-frames") for item in listed):
                        break
                    assert time.monotonic() < deadline, f"{len(frames)} of {MANY_FRAMES} frames listed, partial {bool(header[5] & 1)}"
                    time.sleep(0.2)
                assert len({item["id"] for item in listed}) == len(listed)
                for item in (frames[0], frames[-1]):
                    header, payload = run(2, item["id"], "window.fixture + 1")
                    assert header[2] == 0 and payload == b"42", (item, header, payload)
                process.stdin.close()
                assert process.wait(timeout=5) == 0
                process.native_browser.wait(timeout=10)
        with bridge(binary) as process:
            # A browser session without the switch must leave the capability
            # bit clear, so the owner never sends operation 4 to it.
            header, _ = exchange(process, 1)
            assert header[5] & 2 == 0, "A session without the switch advertised document-start support"
        with bridge(binary, extra=["--reb-test-many-targets"]) as process:
            # A listing of any length, with metadata of any length, crosses whole.
            header, payload = exchange(process, 1)
            assert header[2] == 0 and header[5] == STOP_ANSWERED and header[6] == 300, header
            listed = read_targets(payload, header[6])
            assert listed[0]["top"] and not any(entry["top"] for entry in listed[1:])
            assert len(listed[-1]["url"]) == len("http://127.0.0.1:29999/") + (1 << 20)
            assert listed[-1]["label"] == "long " + "l" * (64 << 10)
        with bridge(binary, document_start=True) as process:
            request = 0
            def run(operation=1, target=0, source=""):
                nonlocal request
                request += 1
                return exchange(process, request, operation, target, source)
            header, _ = run()
            assert header[5] & 2 == 2, "A permitted session did not advertise document-start support"
            def document_start(**command):
                header, payload = run(4, 0, json.dumps(command))
                assert header[4] == 12 and header[2] == 0, (header, payload)
                return json.loads(payload)
            idle = document_start(operation="state", after="0")
            assert idle["status"] == "ok" and idle["scripts"] == [] and idle["permitted"]
            armed = document_start(operation="arm", scripts=[
                {"origin": "http://127.0.0.1:8080", "frame": "top", "path_prefix": "/lab/",
                 "source": "report('kinds=string:12');"}])
            assert armed["status"] == "ok" and len(armed["scripts"]) == 1, armed
            assert armed["scripts"][0]["rule"] == {"origin": "http://127.0.0.1:8080", "frame": "top", "path_prefix": "/lab/"}
            records = armed["output"]["records"]
            assert [record["record"] for record in records] == ["injected", "report"], records
            assert all(record["provenance"] == "console-document-start-script" for record in records)
            assert armed["output"]["more"] is False
            # Reads never drain: the same cursor repeats, a later cursor advances.
            assert document_start(operation="state", after="0")["output"]["records"] == records
            assert document_start(operation="state", after=records[-1]["sequence"])["output"]["records"] == []
            # A set is built and pruned one script at a time. An added script
            # joins the armed ones and their output stays; ids are never reused.
            added = document_start(operation="add", scripts=[
                {"origin": "https://b.test", "frame": "child", "source": "report('second');"}])
            assert [script["script_id"] for script in added["scripts"]] == ["1", "2"], added
            assert added["output"]["records"][:2] == records and len(added["output"]["records"]) == 4
            pruned = document_start(operation="remove", script_ids=["1"])
            assert [script["script_id"] for script in pruned["scripts"]] == ["2"], pruned
            assert pruned["output"]["records"] == added["output"]["records"], "removing a script dropped output"
            armed = pruned
            # Each refusal leaves the previously armed set exactly as it was.
            for refused in [
                {"operation": "arm", "scripts": []},
                {"operation": "arm", "scripts": [{"origin": "https://a.test", "frame": "any", "source": "1"}]},
                {"operation": "arm", "scripts": [{"origin": "https://a.test", "frame": "top", "source": ""}]},
                {"operation": "add", "scripts": []},
                {"operation": "remove", "script_ids": []},
                {"operation": "remove", "script_ids": ["1"]},
                {"operation": "unknown"},
                {"operation": "state", "after": "not-a-number"},
            ]:
                refusal = document_start(**refused)
                assert refusal["status"] == "error", refused
                assert refusal["scripts"] == armed["scripts"], refused
                assert "output" not in refusal, "a refusal must not re-send records"
            assert document_start(operation="state", after="0")["scripts"] == armed["scripts"]
            # No script count or snippet budget: a thousand scripts and a
            # snippet past the 64 MiB a record was once capped at arm through
            # the real relay in one command.
            many = document_start(operation="arm", scripts=[
                {"origin": "https://a.test", "frame": "top", "source": f"report({index});"}
                for index in range(1000)] + [
                {"origin": "https://b.test", "frame": "top", "source": "/*" + "a" * LARGE + "*/"}])
            assert many["status"] == "ok" and len(many["scripts"]) == 1001, many.get("text")
            assert many["scripts"][-1]["source_bytes"] == LARGE + 4
            # Past 64 MiB of reported text the oldest records are evicted and
            # counted. A read returns the records after its cursor a page at a
            # time and says when more remain, so paging from the oldest reads
            # every retained record exactly once, in order.
            flooded = document_start(operation="arm", scripts=[
                {"origin": "https://a.test", "frame": "child", "source": "report('__flood__');"}])
            assert flooded["output"]["dropped"] > 0, flooded["output"]["dropped"]
            assert flooded["output"]["retained_bytes"] <= RETAINED_BYTES
            assert len(flooded["output"]["records"]) > 32, "a page is bounded by its bytes, not by 32 records"
            assert flooded["output"]["more"] is True, "64 MiB of output fit one page"
            cursor, seen, more = "0", [], True
            while more:
                output = document_start(operation="state", after=cursor)["output"]
                assert output["records"], "a page that says more remain carried nothing"
                seen += [int(record["sequence"]) for record in output["records"]]
                cursor, more = output["records"][-1]["sequence"], output["more"]
            assert document_start(operation="state", after=cursor)["output"]["records"] == []
            assert len(seen) == flooded["output"]["retained"], (len(seen), flooded["output"]["retained"])
            assert seen == list(range(seen[0], seen[0] + len(seen))), "paging skipped or repeated a record"
            assert seen[0] == int(flooded["output"]["oldest_sequence"])
            cleared = document_start(operation="clear")
            assert cleared["status"] == "ok" and cleared["scripts"] == []
            assert cleared["output"]["records"] == [] and cleared["output"]["dropped"] == 0 and cleared["output"]["more"] is False
            # Operation 4 is session-scoped: a target makes it malformed, so a
            # stale document can never satisfy or block the armed set.
            process.stdin.write(REQUEST.pack(MAGIC, VERSION, 4, request + 1, 1, 2, 0) + b"{}")
            process.stdin.flush()
            assert process.wait(timeout=5) == 1, "A document-start request with a target was accepted"
        with bridge(binary) as process:
            # Any declared size is a valid record, so a payload that ends
            # before the size its header names is what the bridge refuses.
            _, targets = exchange(process, 1)
            target = TARGET.unpack_from(targets)[0]
            process.stdin.write(REQUEST.pack(MAGIC, VERSION, 2, 2, target, RECORD_LIMIT, 0) + b"1 + 1")
            process.stdin.close()
            assert process.wait(timeout=5) == 1, "A payload cut short of its declared size was accepted"
        with bridge(binary) as process:
            exchange(process, 1)
            # A Stop that names neither the running nor the answered request
            # makes the exchange ambiguous, so the bridge ends.
            send(process, 5, 5)
            assert process.wait(timeout=5) == 1, "A Stop for an unknown request was accepted"
        with bridge(binary) as process:
            _, targets = exchange(process, 1)
            target = TARGET.unpack_from(targets)[0]
            send(process, 2, 2, target, "while (true) {}")
            send(process, 3, 5)
            assert process.wait(timeout=5) == 1, "A Stop for another request was forwarded"
        with bridge(binary) as process:
            _, targets = exchange(process, 1)
            target = TARGET.unpack_from(targets)[0]
            malformed = b"__malformed_native_reply__"
            process.stdin.write(REQUEST.pack(MAGIC, VERSION, 2, 2, target, len(malformed), 0) + malformed)
            process.stdin.flush()
            assert process.wait(timeout=7) == 1, "Oversized peer response was accepted"
        with bridge(binary, binary_mode=False) as process:
            output, _ = process.communicate(b":use 1\nwindow.fixture + 1\nthrow 'fixture'\n:quit\n", timeout=10)
            assert process.returncode == 1 and b"42" in output and b"EXCEPTION" in output, "Scripted errors must exit nonzero"
        with bridge(binary, binary_mode=False) as process:
            process.communicate(b":unknown\n:quit\n", timeout=10)
            assert process.returncode == 2, "Invalid stdin commands must exit with a usage error"
        print("PASS native console version/usage, authentication, actual C++ pipe/socket handoff, short payloads, stale selection, exception responses, Stop of a running command, input past 64 MiB, a 3 MiB message and a 300-document listing with 1 MiB metadata, whole")
        print("PASS document-start capability advertisement, session-scoped operation 4, add and remove beside an armed set, a thousand scripts and a snippet past 64 MiB, paged non-draining reads of every retained record, 64 MiB retention drops, refusals that preserve the armed set")
        print("PASS real Blink/V8 execution, Stop of an endless loop and recovery, input past 64 MiB, a 3 MiB result, every typed-array index, a paged 12 MiB log backlog, eighty frames listed and selectable, preview isolation" if browser else "NOT RUN browser overlay compilation and actual Blink/V8 execution; supply --browser after rebuilding Brave")
    finally:
        server.shutdown()
        server.server_close()
