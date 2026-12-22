"""The Console path an MCP agent takes through reb-api mcp into a page with frames."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from native_console_check.harness import SCRIPT


class McpClient:
    """A stdio JSON-RPC client for reb-api mcp, used the way an agent uses it."""

    def __init__(self, reb_api, url):
        self.process = subprocess.Popen(
            [reb_api, "mcp", "--base-url", url, "--allow-effects", "--allow-content", "--timeout", "15"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        self.next_id = 1
        initialized = self.request("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                                  "clientInfo": {"name": "console-iframe-check", "version": "1"}})
        self.instructions = initialized["instructions"]
        self.process.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
        self.process.stdin.flush()

    def request(self, method, params):
        identifier = self.next_id
        self.next_id += 1
        self.process.stdin.write(json.dumps({"jsonrpc": "2.0", "id": identifier, "method": method, "params": params}) + "\n")
        self.process.stdin.flush()
        while True:
            line = self.process.stdout.readline()
            assert line, "reb-api mcp closed stdout"
            message = json.loads(line)
            if message.get("id") == identifier:
                assert "error" not in message, message
                return message["result"]

    def tool(self, name, arguments=None, error=False):
        result = self.request("tools/call", {"name": name, "arguments": arguments or {}})
        assert result["isError"] is error, (name, arguments, result["content"][0]["text"])
        if error:
            return result["content"][0]["text"]
        return result.get("structuredContent") or json.loads(result["content"][0]["text"])

    def console(self, body, error=False):
        return self.tool("native_console_action", {"body": body}, error)

    def close(self):
        self.process.stdin.close()
        self.process.wait(timeout=10)
        self.process.stdout.close()


def check_agent_iframes(binary, backend):
    """The Console path an MCP agent takes into a page with frames: find each
    frame, connect to a cross-site child, evaluate there and read its output,
    see a navigated document go stale, arm a child-frame document-start rule
    and clear it. Only the browser peer is synthetic."""
    reb_api = Path(backend).parent / "reb-api"
    with tempfile.TemporaryDirectory(prefix="reb-console-agent.", dir="/tmp") as directory:
        root = Path(directory)
        endpoint = root / "endpoint"
        live_directory = root / "live"
        live_directory.mkdir(mode=0o700)
        command = [backend, "--port", "0", "--endpoint-file", str(endpoint),
                   "--native-console", binary, "--brave-binary", str(SCRIPT),
                   "--native-console-live-directory", str(live_directory)]
        for flag in ["store", "trace-store", "signal-store", "artifacts", "api-collection", "local-analyst"]:
            command += [f"--{flag}", str(root / flag)]
        process = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        peer = None
        mcp = None
        try:
            deadline = time.monotonic() + 15
            while not (endpoint.exists() and (live_directory / "binding").exists()):
                assert process.poll() is None, "Backend exited before publishing its endpoint"
                assert time.monotonic() < deadline
                time.sleep(0.02)
            binding_id, socket_path, token = (live_directory / "binding").read_text().splitlines()
            peer = subprocess.Popen([
                sys.executable, str(SCRIPT), "--reb-native-console", "--reb-native-console-live-binding",
                "--reb-native-console-document-start", "--reb-test-frames",
                f"--reb-native-console-socket={socket_path}", f"--reb-native-console-token-file={token}",
                f"--reb-native-console-session-id={binding_id}",
                f"--user-data-dir={Path(socket_path).parent / 'profile'}",
            ])
            mcp = McpClient(str(reb_api), endpoint.read_text().strip())
            for name in ["get_native_console", "native_console_action", "get_native_console_document_start"]:
                assert name in mcp.instructions, name
            tools = {tool["name"] for tool in mcp.request("tools/list", {})["tools"]}
            assert {"get_native_console", "native_console_action", "get_native_console_document_start"} <= tools

            # 1. Find each frame. The listing says which is the top document,
            # which child shares its site and which is cross-site and so out of
            # process; the agent picks by frame, origin and url, never by label.
            deadline = time.monotonic() + 15
            while True:
                listing = mcp.tool("get_native_console")
                if listing.get("live_available") and len(listing.get("targets", [])) == 3:
                    break
                assert time.monotonic() < deadline, listing
                time.sleep(0.1)
            assert listing["state"] == "idle" and listing["session_id"] is None
            assert listing["selection"] == {"status": "none"}, listing
            assert listing["document_start_supported"] is True
            frames = {target["origin"]: target for target in listing["targets"]}
            top = frames["http://localhost:41001"]
            same = frames["http://localhost:41002"]
            cross = frames["http://127.0.0.1:41003"]
            assert top["frame"] == "top" and "top_relation" not in top
            assert (same["frame"], same["top_relation"], same["out_of_process"]) == ("child", "same_site", None)
            assert (cross["frame"], cross["top_relation"], cross["out_of_process"]) == ("child", "cross_site", True)
            assert cross["url"] == "http://127.0.0.1:41003/challenge.html"

            # 2. Select the cross-site child and evaluate there.
            connected = mcp.console({"action": "connect_live", "binding_id": listing["binding_id"],
                                     "target_id": cross["id"], "confirm_live": True})
            session = connected["session_id"]
            assert connected["selection"] == {"status": "selected", "target_id": cross["id"]}
            run = {"action": "evaluate", "session_id": session, "target_id": cross["id"]}
            result = mcp.console({**run, "source": "location.origin"})
            assert (result["status"], result["type"], result["text"]) == ("ok", "string", "http://127.0.0.1:41003"), result
            ancestors = mcp.console({**run, "source": "Array.from(location.ancestorOrigins)"})
            assert json.loads(ancestors["text"]) == ["http://localhost:41001"], ancestors
            # Console messages are read with runtime poll.
            runtime = {"action": "runtime", "session_id": session, "target_id": cross["id"]}
            mcp.console({**runtime, "command": {"operation": "evaluate", "source": 'console.log("hello")'}})
            polled = mcp.console({**runtime, "command": {"operation": "poll"}})
            assert [message["text"] for message in polled["runtime"]["messages"]] == ["hello"], polled

            # 3. Another document is refused before the wire, with the next step.
            other = mcp.console({**run, "target_id": top["id"], "source": "location.origin"})
            assert other["status"] == "stale_target" and other["code"] == "target_unavailable"
            assert f"connect_live with target_id {top['id']}" in other["text"], other
            busy = mcp.console({"action": "connect_live", "binding_id": listing["binding_id"],
                                "target_id": same["id"], "confirm_live": True}, error=True)
            assert "already open" in busy and session in busy, busy

            # 4. A navigated document goes stale with a clear status and runs nothing.
            mcp.console({**run, "source": "location.reload()"})
            stale = mcp.tool("get_native_console")
            assert stale["selected_target_id"] is None
            assert stale["selection"]["status"] == "stale" and stale["selection"]["target_id"] == cross["id"], stale
            refused = mcp.console({**run, "source": "location.origin"})
            assert refused["status"] == "stale_target" and "replaced or closed" in refused["text"], refused
            reloaded = next(target for target in stale["targets"] if target["origin"] == cross["origin"])
            assert reloaded["id"] != cross["id"]
            assert mcp.console({"action": "stop", "session_id": session})["state"] == "idle"

            # 5. Reconnect to the reloaded child, then the same-site child.
            session = mcp.console({"action": "connect_live", "binding_id": listing["binding_id"],
                                   "target_id": reloaded["id"], "confirm_live": True})["session_id"]
            again = mcp.console({"action": "evaluate", "session_id": session, "target_id": reloaded["id"],
                                 "source": "location.origin"})
            assert again["text"] == "http://127.0.0.1:41003", again
            mcp.console({"action": "stop", "session_id": session})
            session = mcp.console({"action": "connect_live", "binding_id": listing["binding_id"],
                                   "target_id": same["id"], "confirm_live": True})["session_id"]
            assert mcp.console({"action": "evaluate", "session_id": session, "target_id": same["id"],
                                "source": "location.origin"})["text"] == "http://localhost:41002"

            # 6. Document-start for the cross-site child: one exact origin, frame child.
            armed = mcp.console({"action": "arm_document_start", "session_id": session,
                                 "confirm_document_start": True,
                                 "scripts": [{"origin": cross["origin"], "frame": "child",
                                              "source": "report(typeof window.challenge);"}]})
            script = armed["document_start"]["scripts"][0]
            assert script["rule"] == {"origin": "http://127.0.0.1:41003", "frame": "child"}, script
            records = mcp.tool("get_native_console_document_start", {"after_sequence": "0"})
            output = records["document_start"]["output"]["records"]
            assert [record["record"] for record in output] == ["injected", "report"], output
            assert all(record["document_id"] and record["frame_id"] for record in output)
            later = mcp.tool("get_native_console_document_start", {"after_sequence": output[-1]["sequence"]})
            assert later["document_start"]["output"]["records"] == []
            cleared = mcp.console({"action": "clear_document_start", "session_id": session})
            assert cleared["document_start"]["scripts"] == []

            # 7. End the Console connection; the binding returns for the next one.
            assert mcp.console({"action": "stop", "session_id": session})["state"] == "idle"
            assert mcp.tool("get_native_console")["selection"] == {"status": "none"}
            print("PASS agent iframe flow over reb-api mcp: frames listed with kind and site relation, cross-site child selected, evaluated and polled, other and navigated documents refused with the next step, child-frame document-start armed, read and cleared")
        finally:
            if mcp:
                mcp.close()
            process.terminate()
            process.wait(timeout=10)
            if peer:
                peer.wait(timeout=10)
