"""The public HTTP API, Rust manager and native C++ relay with the synthetic browser peer."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

from native_console_check.harness import SCRIPT
from native_console_check.wire import LARGE, PAGE_BYTES, RECORD_LIMIT, RETAINED_BYTES, STOPPED


def check_backend(binary, backend):
    # Exercise the real public API, Rust manager and native C++ relay. Only the
    # final browser peer is synthetic. Keep every fixture store private.
    with tempfile.TemporaryDirectory(prefix="reb-console-http.", dir="/tmp") as directory:
        root = Path(directory)
        endpoint = root / "endpoint"
        live_directory = root / ("long-capture-path-" * 4) / ("session-evidence-" * 4)
        live_directory.mkdir(parents=True, mode=0o700)
        assert len(str(live_directory / "console.sock").encode()) > 108
        command = [backend, "--port", "0", "--endpoint-file", str(endpoint),
                   "--native-console", binary, "--brave-binary", str(SCRIPT),
                   "--native-console-live-directory", str(live_directory)]
        for flag in ["store", "trace-store", "signal-store", "artifacts", "api-collection", "local-analyst"]:
            command += [f"--{flag}", str(root / flag)]
        process = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        live_peer = None
        live_transport = None
        def call(action=None, status=200, headers=None, path=None):
            data = json.dumps(action).encode() if action is not None else None
            route = path or ("/api/native-console/actions" if data else "/api/native-console")
            request = urllib.request.Request(url + route, data=data,
                                             headers={"Content-Type": "application/json", **(headers or {})})
            try:
                result = urllib.request.urlopen(request, timeout=40)
            except urllib.error.HTTPError as error:
                result = error
            with result:
                assert result.status == status, (result.status, result.read())
                return json.load(result)

        def read_document_start(after="0", status=200):
            return call(status=status, path=f"/api/native-console/document-start?after_sequence={after}")
        try:
            deadline = time.monotonic() + 15
            while not endpoint.exists():
                assert process.poll() is None, "Backend exited before publishing its endpoint"
                assert time.monotonic() < deadline
                time.sleep(0.02)
            url = endpoint.read_text().strip()
            binding = live_directory / "binding"
            assert binding.is_file(), "Long capture path prevented the live Console binding"
            live_id, live_socket, live_token = binding.read_text().splitlines()
            live_transport = Path(live_socket).parent
            assert len(live_socket.encode()) < 104 and Path(live_socket).is_socket()
            assert live_transport.stat().st_mode & 0o777 == 0o700
            assert Path(live_token).stat().st_mode & 0o777 == 0o600
            assert not (live_directory / "binding.absent").exists(), "A published binding left a stale absence marker"
            # No browser has connected yet. The backend's handshake waits for its
            # first answer, so a read returns at once instead of blocking on it.
            started = time.monotonic()
            early = call()
            assert time.monotonic() - started < 5, "A state read waited for the capture browser"
            assert early["binding_state"] == "connecting" and early["live_available"] is False, early
            # A capture launched with REB_CONSOLE_DOCUMENT_START=1: its registry
            # outlives every Console connection, exactly like the real browser's.
            live_peer = subprocess.Popen([
                sys.executable, str(SCRIPT), "--reb-native-console",
                "--reb-native-console-live-binding", "--reb-native-console-document-start",
                "--reb-test-many-targets",
                f"--reb-native-console-socket={live_socket}",
                f"--reb-native-console-token-file={live_token}",
                f"--reb-native-console-session-id={live_id}",
                f"--user-data-dir={live_transport / 'profile'}",
            ])
            deadline = time.monotonic() + 35
            state = call()
            while state.get("binding_state") == "connecting":
                assert time.monotonic() < deadline, "Live bridge never answered its first listing"
                time.sleep(0.05)
                state = call()
            assert state["available"] and state["state"] == "idle"
            assert state["binding_state"] == "ready", state
            assert state["live_available"] and state["targets"], "Live bridge did not authenticate"
            # Every listed document, with its metadata whole, through HTTP.
            assert len(state["targets"]) == 300 and state["truncated"] is False, len(state["targets"])
            assert state["targets"][-1]["url"] == "http://127.0.0.1:29999/" + "u" * (1 << 20)
            assert "truncated" not in state["targets"][-1]
            # The packaged app launches its captures with the permission. Before
            # any Console connection, the listing carries the browser's own report
            # of it, which the Console header shows.
            assert state.get("document_start_supported") is True, state
            # A read with no session reports which gate is missing and starts
            # nothing: no process, profile or armed set may appear.
            idle = read_document_start()
            assert idle["state"] == "idle" and idle["session_id"] is None
            assert idle["document_start"]["permitted"] is False
            assert idle["document_start"]["scripts"] == []
            assert idle["limits"] == {"record_bytes": RECORD_LIMIT, "page_bytes": PAGE_BYTES,
                                      "retained_bytes": RETAINED_BYTES}, idle["limits"]
            # Out-of-scope contexts are stated rather than silently skipped.
            contexts = {entry["context"] for entry in idle["unsupported"]}
            assert {"service_worker", "dedicated_worker", "isolated_world", "already_open_document"} <= contexts
            assert call()["state"] == "idle", "A document-start read started a session"
            read_document_start(after="01", status=400)
            call(status=400, path="/api/native-console/document-start?unexpected=1")
            call({"action": "start", "url": "http://127.0.0.1/fixture"}, 403, {"Origin": "https://example.invalid"})
            call({"action": "start", "url": "file:///tmp/fixture"}, 400)
            call({"action": "start", "url": "http://user:secret@127.0.0.1/"}, 400)
            value = call({"action": "start", "url": "http://127.0.0.1/fixture"})
            session = value["session_id"]
            target = value["targets"][0]["id"]
            base = {"action": "evaluate", "session_id": session, "target_id": target}
            # Disabled control: a session started without the opt-in advertises
            # no support, so arming fails closed and nothing is relaunched.
            assert value.get("document_start_supported") is False, value
            disabled = read_document_start()
            assert disabled["document_start"]["permitted"] is False
            assert disabled["document_start"]["status"] == "unavailable"
            # The notice names the app control that grants the permission, not
            # an environment variable.
            message = disabled["document_start"]["message"]
            assert "Allow document-start Console scripts" in message, message
            assert "REB_" not in message, message
            armed_request = {"action": "arm_document_start", "session_id": session,
                             "confirm_document_start": True,
                             "scripts": [{"origin": "http://127.0.0.1:8080", "frame": "top",
                                          "source": "report('x');"}]}
            call(armed_request, 503)
            # Clearing a session that never permitted the experiment reports
            # that instead of sending an operation this browser would reject.
            unavailable = call({"action": "clear_document_start", "session_id": session})
            assert unavailable["document_start"]["status"] == "unavailable"
            assert call()["state"] == "ready", "A refused arm retired the session"
            assert call({**base, "source": "window.fixture + 1"})["text"] == "42"
            call({**base, "session_id": "1", "source": "1"}, 409)
            # Input of any size up to the record bound, past the 64 MiB a
            # command was once capped at.
            assert call({**base, "source": "/*" + "雪" * 2731 + "*/ 6 * 7"})["text"] == "42"
            assert call({**base, "source": "/*" + "a" * LARGE + "*/ 6 * 7"})["text"] == "42"
            call({**base, "source": "a\0b"}, 400)
            call({**base, "target_id": "01", "source": "1"}, 400)
            call({**base, "target_id": "18446744073709551616", "source": "1"}, 400)
            failure = call({**base, "source": "throw 'fixture'"})
            assert failure["status"] == "exception" and failure["code"] == "application_failed"
            assert failure["details"] == {}
            # A command runs until it returns. State reads report it rather
            # than waiting, and interrupt stops it without waiting either.
            assert call({"action": "interrupt", "session_id": session})["command"] == "none"
            stopped = {}
            endless = threading.Thread(target=lambda: stopped.update(call({**base, "source": "while (true) {}"})))
            endless.start()
            deadline = time.monotonic() + 10
            while "command" not in (state := call()):
                assert time.monotonic() < deadline, "A running command was not reported"
                time.sleep(0.02)
            assert state["state"] == "ready" and state["command"]["status"] == "running", state
            call({**base, "source": "1"}, 409)
            assert call({"action": "interrupt", "session_id": session})["command"] == "stopping"
            endless.join(timeout=10)
            assert not endless.is_alive(), "Stop did not end the command"
            assert stopped["status"] == "stopped" and stopped["code"] == "cancelled", stopped
            assert stopped["text"] == STOPPED.decode()
            assert "command" not in call()
            assert call({**base, "source": "window.fixture + 1"})["text"] == "42"
            runtime = {"action": "runtime", "session_id": session, "target_id": target}
            def command(operation, **fields):
                result = call({**runtime, "command": {"operation": operation, **fields}})
                if result["runtime"]["status"] in {"error", "exception", "rejected"}:
                    assert result["code"] == "application_failed" and result["details"] == {}
                else:
                    assert "code" not in result and "details" not in result
                return result["runtime"]
            assert command("evaluate", source="window.fixture + 1")["value"]["text"] == "42"
            assert command("evaluate", source='console.log("hello")')["value"]["type"] == "undefined"
            assert command("poll")["messages"][0]["text"] == "hello"
            assert command("poll")["messages"] == []
            obj = command("evaluate", source="window.previewObject")["value"]
            assert command("inspect", handle=obj["handle"], offset=0)["properties"][0]["accessor"]
            assert command("complete", path=[], prefix="fix")["items"][0]["name"] == "fixture"
            assert command("store", handle=obj["handle"])["text"] == "window.temp1"
            command("release", handle=obj["handle"])
            assert command("inspect", handle=obj["handle"], offset=0)["status"] == "error"
            promise = command("evaluate", source="await Promise.resolve(42)")["value"]
            assert promise["top_level_await"] is True, promise
            assert command("await", handle=promise["handle"])["value"]["text"] == "42"
            command("cancel", handle=promise["handle"])
            assert command("await", handle=promise["handle"])["status"] == "error"
            # A completion path of any depth; only its shape is checked.
            assert command("complete", path=["a"] * 32, prefix="to")["items"] == [{"name": "toString", "kind": "function"}]
            for invalid in [{"operation": "complete", "path": "window", "prefix": ""}, {"operation": "inspect", "handle": "01", "offset": 0}, {"operation": "inspect", "handle": "1", "offset": -1}, {"operation": "poll", "source": "1"}]:
                call({**runtime, "command": invalid}, 400)
            activity = command("traffic")
            assert activity["events"][0]["document_id"] == target and activity["dropped"] == 0
            fn = command("evaluate", source="document.querySelector")["value"]
            assert "synthetic fixture" in command("source", handle=fn["handle"])["text"]
            dom = command("evaluate", source="document.body")["value"]
            assert command("listeners", handle=dom["handle"])["properties"] == []
            command("monitor", handle=dom["handle"])
            command("unmonitor", handle=dom["handle"])
            waiting = command("evaluate", source="new Promise(() => {})")["value"]
            assert "top_level_await" not in waiting, waiting
            assert command("await", handle=waiting["handle"])["status"] == "pending"
            command("cancel", handle=waiting["handle"])
            assert command("await", handle=waiting["handle"])["status"] == "error"
            command("clear")
            call({"action": "targets", "session_id": session})
            failure = call({**base, "source": "1"})
            assert failure["status"] == "stale_target" and failure["code"] == "target_unavailable"
            assert failure["details"] == {}
            # Locate only our authenticated synthetic child; verify both the
            # browser process and private session directory disappear on Stop.
            def owned_directories():
                result = []
                for path in Path("/tmp").glob("reb-console.*/fixture-pid"):
                    try:
                        identity = path.read_text().split()
                    except FileNotFoundError:
                        continue
                    if len(identity) == 2 and identity[1] == str(process.pid):
                        result.append(path.parent)
                return result
            owned = owned_directories()
            assert len(owned) == 1, "Synthetic browser ownership could not be established"
            call({"action": "stop", "session_id": "1"}, 409)
            call({"action": "stop", "session_id": session})
            assert all(not p.exists() for p in owned), "Disposable console profile survived Stop"
            assert call()["state"] == "idle"
            value = call({"action": "start", "url": "http://127.0.0.1/fixture"})
            failure = call({"action": "evaluate", "session_id": value["session_id"], "target_id": value["targets"][0]["id"],
                            "source": "__malformed_native_reply__"}, 500)
            assert failure["code"] == "command_outcome_unknown"
            assert failure["details"] == {"phase": "command_exchange", "cause": "transport_failure"}
            assert call()["state"] == "idle", "Malformed native response did not retire the session"
            assert not owned_directories(), "Failed console session leaked its profile"
            # Document-start enabled: the same public API, Rust manager and C++
            # bridge, with the browser session permitted at launch.
            value = call({"action": "start", "url": "http://127.0.0.1/fixture", "document_start": True})
            session = value["session_id"]
            assert value.get("document_start_supported") is True, value
            ready = read_document_start()
            assert ready["document_start"]["permitted"] is True
            assert ready["document_start"]["scripts"] == []
            assert ready["document_start"]["pending_renderer_processes"] == 0
            armed = call({"action": "arm_document_start", "session_id": session,
                          "confirm_document_start": True,
                          "scripts": [{"origin": "http://127.0.0.1:8080", "frame": "child",
                                       "path_prefix": "/lab/", "source": "report('kinds=string:12');"}]})
            assert armed["contract_version"] == 4 and armed["document_start"]["status"] == "ok"
            assert armed["document_start"]["scripts"][0]["rule"]["frame"] == "child"
            records = armed["document_start"]["output"]["records"]
            assert [record["record"] for record in records] == ["injected", "report"]
            assert all(record["provenance"] == "console-document-start-script" for record in records)
            # A cursor read is non-draining and never fabricates a record.
            assert read_document_start()["document_start"]["output"]["records"] == records
            assert read_document_start(after=records[-1]["sequence"])["document_start"]["output"]["records"] == []
            # Consent and rule shape are enforced before the wire.
            for refused in [
                {"confirm_document_start": False},
                {"confirm_document_start": None},
                {"scripts": []},
                {"scripts": [{"origin": "fixture.test", "frame": "top", "source": "1"}]},
                {"scripts": [{"origin": "https://Fixture.test", "frame": "top", "source": "1"}]},
                {"scripts": [{"origin": "https://fixture.test/", "frame": "top", "source": "1"}]},
                {"scripts": [{"origin": "https://*.fixture.test", "frame": "top", "source": "1"}]},
                {"scripts": [{"origin": "https://fixture.test", "frame": "any", "source": "1"}]},
                {"scripts": [{"origin": "https://fixture.test", "frame": "top", "source": ""}]},
                {"scripts": [{"origin": "https://fixture.test", "frame": "top", "path_prefix": "lab", "source": "1"}]},
                {"scripts": [{"origin": "https://fixture.test", "frame": "top", "source": "1", "extra": 1}]},
            ]:
                call({"action": "arm_document_start", "session_id": session,
                      "confirm_document_start": True,
                      "scripts": [{"origin": "http://127.0.0.1:8080", "frame": "top", "source": "report(1);"}],
                      **refused}, 400)
            preserved = read_document_start()["document_start"]
            assert preserved["scripts"] == armed["document_start"]["scripts"], "A refusal changed the armed set"
            # Add and remove change the set without replacing it, with the
            # same consent, and keep its output.
            first = armed["document_start"]["scripts"][0]["script_id"]
            add = {"action": "add_document_start", "session_id": session, "confirm_document_start": True,
                   "scripts": [{"origin": "https://fixture.test", "frame": "top", "source": "report(2);"}]}
            call({**add, "confirm_document_start": False}, 400)
            added = call(add)["document_start"]
            assert added["status"] == "ok" and len(added["scripts"]) == 2, added
            assert added["output"]["records"][:2] == records
            second = added["scripts"][1]["script_id"]
            assert int(second) > int(first)
            call({"action": "remove_document_start", "session_id": session, "script_ids": []}, 400)
            call({"action": "remove_document_start", "session_id": session, "script_ids": ["01"]}, 400)
            missing = call({"action": "remove_document_start", "session_id": session, "script_ids": [str(int(second) + 1)]})
            assert missing["document_start"]["status"] == "error" and len(missing["document_start"]["scripts"]) == 2
            removed = call({"action": "remove_document_start", "session_id": session, "script_ids": [first]})["document_start"]
            assert [script["script_id"] for script in removed["scripts"]] == [second], removed
            assert read_document_start()["document_start"]["output"]["records"] == added["output"]["records"]
            # Through HTTP too, the set has no script count or snippet budget,
            # and a command past the 64 MiB it was once capped at arms.
            large = call({"action": "arm_document_start", "session_id": session, "confirm_document_start": True,
                          "scripts": [{"origin": "https://fixture.test", "frame": "top", "source": f"report({index});"}
                                      for index in range(500)] +
                                     [{"origin": "https://fixture.test", "frame": "child", "source": "/*" + "a" * LARGE + "*/"}]})
            assert large["document_start"]["status"] == "ok", large["document_start"].get("text")
            assert len(large["document_start"]["scripts"]) == 501
            cleared = call({"action": "clear_document_start", "session_id": session})
            assert cleared["document_start"]["status"] == "ok" and cleared["document_start"]["scripts"] == []
            assert read_document_start()["document_start"]["output"]["records"] == []
            call({"action": "arm_document_start", "session_id": "1", "confirm_document_start": True,
                  "scripts": [{"origin": "http://127.0.0.1:8080", "frame": "top", "source": "report(1);"}]}, 409)
            call({"action": "stop", "session_id": session})
            print("PASS document-start HTTP surface: disabled control, launch-time permission, consent and rule refusals that preserve the armed set, add and remove beside it, a command past 64 MiB, non-draining cursor reads and clearing")

            # Live capture: the browser's armed set outlives each Console
            # connection, so Disconnect must clear it before reporting idle.
            def connect_live():
                listing = call()
                assert listing["live_available"] and listing["targets"], listing
                return call({"action": "connect_live", "binding_id": listing["binding_id"],
                             "target_id": listing["targets"][0]["id"], "confirm_live": True})["session_id"]
            live_session = connect_live()
            live_rule = {"origin": "http://127.0.0.1:8080", "frame": "top", "source": "report('kinds=string:12');"}
            armed = call({"action": "arm_document_start", "session_id": live_session,
                          "confirm_document_start": True, "scripts": [live_rule]})
            assert armed["document_start"]["status"] == "ok" and len(armed["document_start"]["scripts"]) == 1
            assert call({"action": "stop", "session_id": live_session})["state"] == "idle"
            assert read_document_start()["document_start"]["status"] == "idle"
            live_session = connect_live()
            reconnected = read_document_start()["document_start"]
            assert reconnected["scripts"] == [] and reconnected["output"]["records"] == [], \
                "Disconnect left document-start scripts armed in the capture browser"
            # A clear the browser does not confirm fails the Disconnect and is
            # reported as unconfirmed, never as an idle experiment.
            call({"action": "arm_document_start", "session_id": live_session, "confirm_document_start": True,
                  "scripts": [{**live_rule, "source": "report('__refuse_clear__');"}]})
            refused = call({"action": "stop", "session_id": live_session}, 409)
            assert "did not confirm" in refused["error"], refused
            unconfirmed = read_document_start()
            assert unconfirmed["state"] == "idle" and unconfirmed["document_start"]["status"] == "unconfirmed"
            assert "Restart the capture" in unconfirmed["document_start"]["message"]
            lost = call()
            assert lost["live_available"] is False, "An unconfirmed clear handed the live binding back"
            assert lost["binding_state"] == "lost" and "restart the capture" in lost["message"], lost
            print("PASS live Disconnect clears and confirms armed document-start scripts, and an unconfirmed clear is never reported idle")
            print("PASS public HTTP -> Rust session -> actual C++ bridge -> synthetic browser; locality, UTF-8 checks, input past 64 MiB, a 300-document listing with 1 MiB metadata, identity guards, Stop of a running command while reads go on, malformed peer retirement and profile disposal")
        finally:
            process.terminate()
            process.wait(timeout=10)
            if live_peer:
                live_peer.wait(timeout=10)
            if process.stderr:
                process.stderr.close()
        assert live_transport is not None and not live_transport.exists(), "Live Console transport survived backend shutdown"
        assert live_directory.is_dir() and binding.is_file(), "Stopping Console removed capture-owned evidence"
        print("PASS long live capture paths use an authenticated private short socket directory; shutdown removes transport and preserves capture-owned files")
