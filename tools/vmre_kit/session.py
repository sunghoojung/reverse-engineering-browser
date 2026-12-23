"""Paged reads of one session, and a list of what this permission level did not return."""

from __future__ import annotations

import re
from typing import NamedTuple
from urllib.parse import urlsplit

from .javascript import Script
from .mcp import Client, Refused, following, omitted
from .wasmbytes import Module, Unread

LOOPBACK = re.compile(r"^(127\.0\.0\.1|localhost|\[::1\])(:\d+)?$")


class NotAuthorized(Exception):
    """The session holds requests to a machine the caller did not name."""


class Row(NamedTuple):
    """One line of a function's readable code and the bytes it stands for."""

    first: int
    end: int
    kind: str       # header, statement, open, middle, close, case or fallback
    text: str
    calls: tuple = ()       # the functions it calls by name


# A name before an opening bracket: `f12`, one of the module's own, or a quoted one.
NAMED = re.compile(r'("(?:[^"\\]|\\.)*"(?:#\d+)?|[A-Za-z_$][\w$.:<>]*)\(', re.ASCII)


class Functions(NamedTuple):
    """What a module says of its functions."""

    names: dict             # function to the name it exports, imports or keeps in its name section
    imported: int           # how many come from the page. They stand first and have no code in the module
    shown: dict             # a name as readable code writes it, to the functions that have it


def _connection(row: dict) -> dict:
    """How the message reads name the WebSocket of a Traffic row."""
    return {name: row["root"][name] for name in ("session_id", "process_id", "request_id")}


class Session:
    """Reads through one connection. `missing` says what an answer lacks, and why."""

    def __init__(self, client: Client, authorized: set[str] = frozenset()):
        self.client, self.authorized = client, authorized
        self.missing: list[str] = []
        self.recorded = False       # the session has a recording, whole or not
        self.streams = 0            # how many streams it lists
        self.replays: dict[str, dict] = {}    # of a stream recorded light: the replay its steps are read from
        self.light = 0              # streams recorded light that no replay can stand for
        self.samples = 0            # dispatch samples read, usable or not
        self.wait = 0.0             # seconds to wait for a recording's index
        self._scripts: dict[str, dict] | None = None
        self._texts: dict[str, Script | None] = {}
        self._code: dict[tuple[str, int], list[Row] | None] = {}
        self._modules: dict[str, Module] = {}
        self._functions: dict[str, Functions] = {}
        self._given: dict[str, dict[int, str]] = {}

    @property
    def shows_content(self) -> bool:
        """Whether this permission level returns captured code and bytes at all."""
        return "get_artifact_text" in self.client.tools

    def miss(self, what: str, why: str) -> None:
        line = f"{what}: {why}"
        if line not in self.missing:
            self.missing.append(line)

    def read(self, what: str, tool: str, /, **arguments) -> dict | None:
        """The tool's document, or None after noting what could not be read."""
        try:
            return self.client.call(tool, **arguments)
        except Refused as error:
            self.miss(what, self.why(error))
            return None

    def why(self, error: Refused) -> str:
        """Why a tool gave no document, in terms of what the caller can change."""
        return error.message if error.tool in self.client.tools else f"this permission level does not list {error.tool}"

    def allowed(self, host: str) -> bool:
        """This machine, or a host the caller named, with or without its port."""
        return bool(LOOPBACK.match(host)) or host.rsplit(":", 1)[0] in self.authorized or host in self.authorized

    def check_origin(self, origin: object) -> None:
        """Refuses to act in a page of a machine nobody named, whatever the session recorded about it."""
        parts = urlsplit(origin if isinstance(origin, str) else "")
        if parts.scheme not in ("http", "https") or "@" in parts.netloc or not self.allowed(parts.netloc):
            raise NotAuthorized(f"the open page is at {origin or 'no address'}. Running code in it needs the owner's "
                                "authorization; name its host with --authorized")

    def check_scope(self) -> None:
        """Refuses a session that holds requests to machines nobody named."""
        domains = self.client.call("get_requests", limit=1)["facets"]["domains"]
        others = sorted(name for name in (row["domain"] for row in domains)
                        if name != "unknown" and not self.allowed(name))
        if others:
            raise NotAuthorized("this session holds requests to " + ", ".join(others[:8])
                                + ". Reading it needs the owner's authorization; name each host with --authorized")

    def requests(self, query: str, most: int) -> tuple[list[dict], int]:
        """The first `most` requests a Traffic query matches, and how many it matches in all."""
        rows, matching, limit, more = [], 0, 200, {}
        while len(rows) < most:
            try:
                page = self.client.call("get_requests", q=query, offset=str(len(rows)),
                                        limit=min(limit, most - len(rows)), **more)
            except Refused as error:
                if error.kind == "oversized" and limit > 1:
                    limit //= 2
                    continue
                self.miss(f"requests of {query}", error.message)
                break
            rows += page["requests"]
            matching, more = page["matching"], {"through": str(page["through"])}
            if not page["index"]["complete"]:
                self.miss(f"some requests of {query}", "the request index is still being built; run this again")
            if not page["requests"] or len(rows) >= matching:
                break
        if len(rows) < matching:
            self.miss(f"{matching - len(rows)} of {matching} requests of {query}", "raise --requests")
        return rows, max(matching, len(rows))

    def sockets(self) -> tuple[list[dict], bool | None]:
        """Every WebSocket of the session, and whether its browser looked for them, None when that was not read."""
        rows, offset, looked = [], 0, None
        while offset is not None:
            page = self.read("the WebSockets", "get_requests", type="socket", offset=offset, limit=50)
            if page is None:
                break
            rows += page["requests"]
            looked = (page.get("connections") or {}).get("recorded", False)
            offset = page.get("next_offset")
        return rows, looked

    def messages(self, row: dict, most: int, **filters) -> tuple[list[dict], bool]:
        """The first `most` messages of a WebSocket, both directions in order, and whether that is all of them."""
        out, offset = [], 0
        while offset is not None and len(out) < most:
            page = self.read("WebSocket messages", "get_websocket_messages", **_connection(row), offset=offset,
                             limit=min(1000, most - len(out)), preview_bytes=4096, **filters)
            if page is None:
                return out, False
            out += page["messages"]
            offset = page["next_offset"]
        return out, offset is None

    def message(self, row: dict, message: dict) -> bytes | None:
        """What one message held. None when it is not stored whole or this level withholds it."""
        shown = message.get("preview")
        if message.get("not_stored") or not shown or not message["complete"]:
            self.miss("WebSocket messages that are not stored whole", "the session does not have their bytes")
            return None
        if omitted(shown) or omitted(shown["text"]):
            self.miss("WebSocket messages", "this permission level omits captured content")
            return None
        if shown["whole"]:
            return bytes.fromhex(shown["text"]) if shown["encoding"] == "hex" else shown["text"].encode()
        out, offset = b"", 0
        while offset is not None:
            page = self.read("WebSocket messages", "get_websocket_message", **_connection(row), encoding="hex",
                             direction=message["direction"], number=message["number"], offset=offset)
            if page is None:
                return None
            out += bytes.fromhex(page["text"])
            offset = page["next_offset"]
        return out

    def pages(self, what: str, tool: str, key: str, /, **filters) -> list[dict]:
        """Every record a filter admits, oldest first. A page too large to pass is asked for again smaller."""
        after, limit, out = "0", 200, []
        while True:
            try:
                page = self.client.call(tool, after=after, limit=limit, **filters)
            except Refused as error:
                if error.kind == "oversized" and limit > 1:
                    limit //= 2
                    continue
                self.miss(what, error.message)
                return out
            out += page[key]
            query = page["query"]
            following = query.get("next_after")
            if not (query["limited"] or query["budget_exhausted"]) or not following or following == after:
                return out
            after = following

    def artifacts(self, kind: str) -> list[dict]:
        return self.pages(f"{kind} artifacts", "get_artifacts", "artifacts", kind=kind)

    def everything(self) -> list[dict]:
        return self.pages("the artifacts", "get_artifacts", "artifacts")

    def count(self, event_type: str) -> int:
        """How many records of one type the session holds."""
        summary = self.read("the event counts", "get_session_summary") or {}
        return sum(int(row["count"]) for row in summary.get("events", {}).get("by_type", []) if row["type"] == event_type)

    def modules(self) -> dict[str, dict]:
        """Each captured Wasm module once, by digest, under its first artifact."""
        found: dict[str, dict] = {}
        for artifact in self.artifacts("wasm"):
            found.setdefault(artifact["sha256"], artifact)
        return found

    def scripts(self) -> list[dict]:
        """Each captured script once, by digest, under its first artifact. The page's own come before the browser's."""
        if self._scripts is None:
            self._scripts = {}
            for artifact in self.artifacts("javascript"):
                self._scripts.setdefault(artifact["sha256"], artifact)
        return sorted(self._scripts.values(), key=lambda one: not str(one.get("url", "")).startswith("http"))

    def script_artifact(self, sha256: str) -> str:
        """The artifact that holds a script's text, or nothing."""
        self.scripts()
        return self._scripts.get(sha256, {}).get("artifact_id", "")

    def script(self, sha256: str) -> Script | None:
        """A captured script's text and tokens. None when it was not stored or this level withholds it."""
        if sha256 not in self._texts:
            self.scripts()
            artifact = self._scripts.get(sha256)
            text = self.content("the page's scripts", artifact["artifact_id"], "utf-8", artifact["byte_size"]) \
                if artifact else None
            self._texts[sha256] = Script(text) if text is not None else None
        return self._texts[sha256]

    def names(self, artifact: str) -> dict[int, str]:
        """What the module itself calls its functions, and before that what researchers and agents named them."""
        if artifact not in self._given:
            self._given[artifact] = self._given_names(artifact)
        return {**self.functions(artifact).names, **self._given[artifact]}

    def functions(self, artifact: str) -> Functions:
        """What a module says of its functions."""
        if artifact not in self._functions:
            names, imported, page = {}, 0, {"artifact_id": artifact, "limit": 2000}
            while page and (document := self.read("the module's own names", "get_wasm_functions", **page)):
                names.update(document["names"])
                imported, page = document["imported_functions"], following(document)
            if imported and self.shows_content:
                try:
                    names.update(enumerate(f"{one.module}.{one.field}" for one in self.module(artifact).imports()))
                except Unread as error:
                    self.miss("the names of what the module imports", str(error))
            shown: dict[str, list[int]] = {}
            for function, name in names.items():
                shown.setdefault(name, []).append(function)
                shown.setdefault(f'"{name}"', []).append(function)
            self._functions[artifact] = Functions(names, imported, shown)
        return self._functions[artifact]

    def _calls(self, artifact: str, text: str, callees: dict[str, list[int]]) -> tuple:
        """The functions a readable line calls. The answer lists them by name, but leaves out one that stands in the
        condition of an `if`, which the module's own names then settle."""
        out = []
        for name in NAMED.findall(text):
            out += [int(name[1:])] if re.fullmatch(r"f\d+", name) else \
                callees.get(name) or self.functions(artifact).shown.get(name, [])
        return tuple(out)

    def _given_names(self, artifact: str) -> dict[int, str]:
        out, after = {}, {}
        while True:
            page = self.read("saved names", "get_wasm_annotations", artifact_id=artifact, filter="named",
                             comments="0", limit=1000, **after)
            if page is None:
                return out
            out.update({row["function"]: row["analyst_name"] for row in page["rows"]})
            if page["next_after"] is None:
                return out
            after = {"after": page["next_after"]}

    def inspect(self, artifact: str, sections: str) -> list[dict] | None:
        """Every row the static decoder gives for some sections of a module."""
        rows, offset, limit = [], 0, 2048
        while offset is not None:
            try:
                page = self.client.call("inspect_wasm", artifact_id=artifact, sections=sections,
                                        row_offset=offset, row_limit=limit)
            except Refused as error:
                if error.kind == "oversized" and limit > 1:
                    limit //= 2
                    continue
                self.miss(f"the {sections.replace(',', ' and ')} sections of artifact {artifact}", self.why(error))
                return None
            rows += page["rows"]
            offset = page["row_window"]["next_offset"]
        return rows

    def elements(self, artifact: str) -> tuple[dict[int, dict[int, int | None]], int]:
        """What the module's element segments place in each table: `{table: {slot: function or None}}`,
        and how many items have no slot that can be read from the bytes."""
        rows = self.inspect(artifact, "element")
        if rows is None:
            return {}, 0
        tables: dict[int, dict[int, int | None]] = {}
        unplaced = 0
        for row in rows:
            if row["kind"] != "element_item":
                continue
            if row["slot"] is None:
                unplaced += 1
            else:
                tables.setdefault(row["table"], {})[row["slot"]] = row.get("target_function_index")
        # A table may be declared longer than the segments fill. The rest of it leads nowhere.
        if tables and self.shows_content:
            try:
                sizes = self.module(artifact).tables()
            except Unread as error:
                self.miss("which table slots are empty", str(error))
                sizes = {}
            for table in tables:
                for slot in range(min(sizes.get(table, 0), 1 << 16)):
                    tables[table].setdefault(slot, None)
        return tables, unplaced

    def module(self, artifact: str) -> Module:
        """A captured module's own bytes."""
        if artifact not in self._modules:
            size = next((one["byte_size"] for one in self.artifacts("wasm") if one["artifact_id"] == artifact), 0)

            def read_from(start: int, length: int) -> bytes | None:
                text = self.content("the module's bytes", artifact, "hex", start + length, length, start)
                return None if text is None else bytes.fromhex(text)
            self._modules[artifact] = Module(size, read_from)
        return self._modules[artifact]

    def content(self, what: str, artifact: str, encoding: str, size: int, limit: int | None = None,
                start: int = 0) -> str | None:
        """Captured text or bytes from `start`, whole or up to `limit` bytes. None below content access."""
        out, offset, end = "", start, min(size, start + limit) if limit else size
        while offset < end:
            page = self.read(what, "get_artifact_text", artifact_id=artifact, encoding=encoding, offset=offset,
                             length=min(end - offset, 32_768))
            if page is None:
                return None
            out += page["text"]
            if page["next_offset"] is None:
                break
            offset = page["next_offset"]
        return out

    def code(self, artifact: str, function: int) -> list[Row] | None:
        """One function's readable lines. None when they could not be read, which `missing` then says."""
        try:
            rows = self.read_code(artifact, function)
        except Refused as error:
            self.miss(f"readable code of function {function}", self.why(error))
            return None
        if rows is None:
            self.miss(f"readable code of function {function}", "this permission level omits captured content")
        return rows

    def read_code(self, artifact: str, function: int) -> list[Row] | None:
        """The same, but None at a level that withholds it, and `Refused` when there is no answer."""
        if (artifact, function) in self._code:
            return self._code[artifact, function]
        offset, limit, out = 0, 2000, []
        while offset is not None:
            try:
                page = self.client.call("get_wasm_pseudocode", artifact_id=artifact, function=function,
                                        line_offset=offset, line_limit=limit)
            except Refused as error:
                if error.kind == "oversized" and limit > 1:
                    limit //= 2
                    continue
                raise
            if omitted(page["text"]):
                out = None
                break
            callees: dict[str, list[int]] = {}
            for called, name, _ in page["callees"]:
                callees.setdefault(name, []).append(called)
            for line, text in zip(page["lines"], page["text"].split("\n")):
                first, end = line[3][0] if line[3] else (0, 0)
                kind = page["line_kinds"][line[1]]
                out.append(Row(first, end, kind, text, () if kind == "header" else self._calls(artifact, text, callees)))
            offset = page["window"]["next_line_offset"]
        self._code[artifact, function] = out
        return out

    def readable(self, artifact: str, function: int) -> list[tuple[tuple[int, int], str]] | None:
        """One function's readable lines as `((first byte, end byte), text)`."""
        rows = self.code(artifact, function)
        return None if rows is None else [((row.first, row.end), row.text.strip()) for row in rows]
