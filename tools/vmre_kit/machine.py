"""Which place of a session interprets bytecode, from a recording or from samples, and how it reads its opcode."""

from __future__ import annotations

from collections import Counter, defaultdict
from dataclasses import dataclass
import re

from .session import Session

RUN_GAP_NS = 1_000_000_000      # samples further apart than this belong to different runs


@dataclass
class Site:
    """A place that chooses a handler. `steps` is what it chose, in order, as text."""

    sha256: str
    artifact: str
    function: int
    offset: int
    executions: int
    handlers: int
    source: str                   # recording or samples
    whole: bool                   # every execution is counted
    entries: int | None = None    # of the jump table, when a sample says
    stream: dict | None = None    # what get_recording_dispatchers needs to give the sequence
    selectors: list | None = None

    @property
    def label(self) -> str:
        return f"function {self.function} at byte {self.offset}"


def _recorded(session: Session, modules: dict[str, dict]) -> list[Site]:
    listing = session.read("the recording", "list_recording_streams")
    session.recorded = bool((listing or {}).get("recorded"))
    found = []
    for stream in (listing or {}).get("streams", []):
        number = str(stream["stream"])
        ranking = session.read(f"dispatchers of stream {number}", "get_recording_dispatchers", stream=number)
        if not ranking:
            continue
        if not ranking["complete"]:
            why = ranking["index"]["error"]["message"] if ranking["index"]["error"] else "the index is still being built"
            session.miss(f"part of stream {number}", why)
        for row in ranking["dispatchers"]:
            function = row["function"]
            if function["kind"] != "wasm":
                session.miss(f"a JavaScript dispatcher in stream {number}", "these verbs read Wasm interpreters only")
                continue
            module = modules.get(function["module_sha256"])
            found.append(Site(function["module_sha256"], module["artifact_id"] if module else "", function["function"],
                              row["offset"], row["executions"], row["handler_count"], "recording",
                              ranking["complete"], stream={"stream": number, "kind": "wasm", "id": str(function["id"]),
                                                           "function": str(function["function"]),
                                                           "offset": str(row["offset"])}))
    return found


def _sampled(session: Session, modules: dict[str, dict]) -> list[Site]:
    by_artifact = {artifact["artifact_id"]: artifact["sha256"] for artifact in session.artifacts("wasm")}
    seen, sizes = defaultdict(list), {}
    for event in session.pages("Wasm dispatch samples", "get_events", "events", type="wasm_dispatch_observation"):
        sample = event.get("wasm_observation") or {}
        sha = by_artifact.get(event["artifact_id"])
        if sample.get("status") != "decoded" or sha is None:
            session.miss("some Wasm dispatch samples", "their record is malformed or names no stored module")
            continue
        key = (sha, sample["function_index"], sample["module_byte_offset"])
        seen[key].append((int(event["monotonic_time_ns"]), sample["selector"]))
        sizes[key] = sample["table_count"]
    if not seen:
        return []
    summary = session.read("whether samples are missing", "get_session_summary")
    gaps = (summary or {}).get("events", {}).get("named_gaps", [])
    whole = summary is not None and not any(gap["reason"].startswith("native_wasm_dispatch") for gap in gaps)
    if not whole:
        session.miss("some interpreter steps", "sampling left records out; use complete_recording or wasm_every_record")
    return [Site(sha, modules[sha]["artifact_id"], function, offset, len(steps), len({value for _, value in steps}),
                 "samples", whole, sizes[sha, function, offset], selectors=steps)
            for (sha, function, offset), steps in seen.items()]


def sites(session: Session) -> list[Site]:
    """Candidates, the likeliest interpreter first. A recording counts everything, so its order is kept."""
    modules = session.modules()
    found = _recorded(session, modules)
    known = {(site.sha256, site.function, site.offset) for site in found}
    sampled = [site for site in _sampled(session, modules) if (site.sha256, site.function, site.offset) not in known]
    sampled.sort(key=lambda site: -site.executions * min(site.entries or 0, 256) * site.handlers)
    return found + sampled


@dataclass
class Fetch:
    """`br_table` on one byte at a counter that lives in a slot of the function's frame."""

    before: list
    counter: str
    frame: str
    slot: int


def _defined(lines: list, name: str) -> str:
    return next((text[len(name) + 3:] for _, text in reversed(lines) if text.startswith(name + " = ")), "")


def fetch(session: Session, site: Site) -> Fetch | None:
    """How the site reads its opcode, when it is that shape."""
    lines = session.readable(site.artifact, site.function) if site.artifact else None
    if not lines:
        return None
    # A switch is one line whose bytes hold the br_table, or end where it starts.
    at = next((index for index, ((first, end), text) in enumerate(lines)
               if "switch (" in text and first <= site.offset <= end and site.offset - first < 16), None)
    if at is None:
        return None
    before = lines[:at]
    selector = re.search(r"switch \((\w+)", lines[at][1])
    load = selector and re.search(r"i32\.load8_u\((\w+)\)", _defined(before, selector[1]))
    slot = load and re.match(r"i32\.load\((\w+), offset (\d+)\)", _defined(before, load[1]))
    return Fetch(before, load[1], slot[1], int(slot[2])) if slot else None


def program_slots(found: Fetch) -> tuple[int, int] | None:
    """The frame offset of the program object and the field in it where the bytes start.

    Read from the place that first fills the counter: `[[frame + a] + b]` stored into its slot."""
    for index, (_, text) in enumerate(found.before):
        stored = re.match(rf"i32\.store\({found.frame}, offset {found.slot}\) = (\w+)$", text)
        if not stored:
            continue
        near = found.before[max(0, index - 8):index]
        start = re.match(r"i32\.load\((\w+), offset (\d+)\)", _defined(near, stored[1]))
        holder = start and re.match(rf"i32\.load\({found.frame}, offset (\d+)\)", _defined(near, start[1]))
        if holder:
            return int(holder[1]), int(start[2])
    return None


def steps(session: Session, site: Site, limit: int) -> tuple[list[list[str]], bool]:
    """What the site chose, run by run, and whether that is everything it chose."""
    if site.stream is None:
        runs: list[list[str]] = [[]]
        previous = None
        for time, selector in site.selectors[:limit]:
            if previous is not None and time - previous > RUN_GAP_NS:
                runs.append([])
            runs[-1].append(str(selector))
            previous = time
        return runs, site.whole and len(site.selectors) <= limit
    names = session.names(site.artifact) if site.artifact else {}
    out, cursor = [], {}
    while len(out) < limit:
        page = session.read("the handler order", "get_recording_dispatchers", **site.stream, **cursor,
                            limit=str(min(500, limit - len(out))))
        if page is None:
            return [out], False
        for choice in page["sequence"]["choices"]:
            handler = choice["handler"] or "unrecorded"
            index = handler.rsplit(":", 1)[-1]
            out.append(names.get(int(index), f"f{index}") if handler.startswith("wasm:") else handler)
        if page["sequence"]["exhausted"]:
            return [out], page["sequence"]["index_complete"]
        cursor = {"cursor": page["sequence"]["next_cursor"]}
    return [out], False


def histogram(run: list[str], most: int = 8) -> str:
    return ", ".join(f"{name} x{count}" for name, count in Counter(run).most_common(most))
