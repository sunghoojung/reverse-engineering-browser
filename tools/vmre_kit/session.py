"""Paged reads of one session, and a list of what this permission level did not return."""

from __future__ import annotations

import re
from typing import NamedTuple
from urllib.parse import urlsplit

from .javascript import Script
from .mcp import Client, Refused, omitted

LOOPBACK = re.compile(r"^(127\.0\.0\.1|localhost|\[::1\])(:\d+)?$")


class NotAuthorized(Exception):
    """The session holds requests to a machine the caller did not name."""


class Row(NamedTuple):
    """One line of a function's readable code and the bytes it stands for."""

    first: int
    end: int
    kind: str       # header, statement, open, middle, close, case or fallback
    text: str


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
        """What researchers and agents named in this module."""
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
        rows = self.inspect(artifact, "table,element")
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
        # A table may be declared longer than the segments fill. Its row text says so, when this level shows it.
        sizes = [re.search(r"initial: (\d+)", str(row.get("text"))) for row in rows if row["kind"] == "table"]
        if len(sizes) == 1 and sizes[0] and list(tables) == [0]:
            for slot in range(min(int(sizes[0][1]), 1 << 16)):
                tables[0].setdefault(slot, None)
        return tables, unplaced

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
            for line, text in zip(page["lines"], page["text"].split("\n")):
                first, end = line[3][0] if line[3] else (0, 0)
                out.append(Row(first, end, page["line_kinds"][line[1]], text))
            offset = page["window"]["next_line_offset"]
        self._code[artifact, function] = out
        return out

    def readable(self, artifact: str, function: int) -> list[tuple[tuple[int, int], str]] | None:
        """One function's readable lines as `((first byte, end byte), text)`."""
        rows = self.code(artifact, function)
        return None if rows is None else [((row.first, row.end), row.text.strip()) for row in rows]
