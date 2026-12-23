"""One `reb-api mcp` connection over stdio, as an agent has it.

Everything in this folder and in `agent_swarm` reads through this, so the
permission level the caller chose decides what comes back, exactly as it does
for an agent. An answer that is an error, a refusal or a summary in place of the
document is reported as that and never as data.
"""

from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import threading

LEVELS = ("read-only", "ask", "auto", "full")
ROOT = Path(__file__).resolve().parents[2]
TARGET = Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "apps/origin-trace-backend/target").resolve() / "debug"


class McpError(Exception):
    """The connection itself failed: no server, a closed pipe or an answer that is no answer."""


class Refused(Exception):
    """A tool call that gave no document. `kind` is unlisted, error or oversized."""

    def __init__(self, tool: str, kind: str, message: str):
        super().__init__(f"{tool}: {message}")
        self.tool, self.kind, self.message = tool, kind, message


def omitted(value: object) -> bool:
    """True for the marker that stands where this level withholds captured content."""
    return isinstance(value, dict) and "omitted" in value


def following(page: dict) -> dict | None:
    """The arguments of the page after this one. A list answers with as many rows as fit, never fewer unsaid."""
    return (page.get("mcp_page") or {}).get("next")


class Client:
    """A connected server. `flags` are its permission flags, `["--permission", "auto"]` for one."""

    def __init__(self, reb_api: Path, endpoint: list[str], flags: list[str], timeout: float = 60):
        self.timeout = timeout
        self.next_id = 1
        try:
            self.process = subprocess.Popen(
                [str(reb_api), "mcp", *endpoint, "--timeout", str(int(timeout)), *flags],
                stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        except OSError as error:
            raise McpError(f"{reb_api} did not start: {error}") from error
        try:
            self.request("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                        "clientInfo": {"name": "reb-tool", "version": "1"}})
            self._send({"jsonrpc": "2.0", "method": "notifications/initialized"})
            self.tools = {tool["name"] for tool in self.request("tools/list", {})["tools"]}
        except BaseException:
            self.close()
            raise

    def __enter__(self) -> Client:
        return self

    def __exit__(self, *_) -> None:
        self.close()

    def close(self) -> None:
        if self.process.poll() is None:
            self.process.kill()
        self.process.wait()
        for pipe in (self.process.stdin, self.process.stdout, self.process.stderr):
            pipe.close()

    def _send(self, message: dict) -> None:
        try:
            self.process.stdin.write(json.dumps(message).encode() + b"\n")
            self.process.stdin.flush()
        except (OSError, ValueError) as error:
            raise McpError(f"the MCP server went away: {error}") from error

    def request(self, method: str, params: dict) -> dict:
        identifier, self.next_id = self.next_id, self.next_id + 1
        # A server that hangs must not hang its caller. The margin lets its own timeout answer first.
        watchdog = threading.Timer(self.timeout + 30, self.process.kill)
        watchdog.daemon = True
        watchdog.start()
        try:
            self._send({"jsonrpc": "2.0", "id": identifier, "method": method, "params": params})
            while True:
                line = self.process.stdout.readline()
                if not line:
                    self.process.wait()
                    reason = self.process.stderr.read(2000).decode("utf-8", "replace").strip()
                    raise McpError(f"the MCP server closed its output: {reason or 'no reason given'}")
                message = json.loads(line)
                if message.get("id") == identifier:
                    break
        finally:
            watchdog.cancel()
        if "error" in message:
            raise Refused(params.get("name", method), "unlisted", message["error"].get("message", "refused"))
        return message["result"]

    def call(self, tool: str, /, **arguments) -> dict:
        """One tool's document. Raises `Refused` for everything that is not the document."""
        result = self.request("tools/call", {"name": tool, "arguments": arguments})
        # The document is the first text. Notes for a model, such as what an incomplete answer lacks, follow it.
        text = next((part.get("text", "") for part in result["content"] if part["type"] == "text"), "")
        try:
            document = json.loads(text)
        except ValueError:
            document = text
        if result.get("isError"):
            detail = document if isinstance(document, dict) else {}
            raise Refused(tool, "error", detail.get("error") or text)
        if isinstance(document, dict) and document.get("mcp_projection") == "structural_summary":
            raise Refused(tool, "oversized", f"{document['bytes']} bytes do not fit one answer; ask for a smaller page")
        return document
