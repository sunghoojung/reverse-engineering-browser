"""Which place of a session interprets bytecode, from a recording or from samples, and how it reads its opcode.

Samples are of two kinds: a `br_table` choosing an arm, and a `call_indirect` choosing a function."""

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
    selectors: list | None = None    # (time, value): a br_table's raw selector, or a call_indirect's callee
    indirect: bool = False        # chooses a function through a table
    slots: dict | None = None     # of an indirect site: callee to the table slots that reached it
    table: int | None = None      # of an indirect site with samples: the table it calls through
    counts: Counter | None = None    # of a recording: how often it chose each handler it lists
    listed_all: bool = True       # of a recording: that list left no handler out

    @property
    def label(self) -> str:
        return f"function {self.function} at byte {self.offset}"


def _recorded(session: Session, modules: dict[str, dict]) -> list[Site]:
    listing = session.read("the recording", "list_recording_streams")
    session.recorded = bool((listing or {}).get("recorded"))
    session.streams = len((listing or {}).get("streams", []))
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
                                                           "offset": str(row["offset"])},
                              counts=Counter({item["handler"]: item["count"] for item in row.get("handlers", [])}),
                              listed_all=not row.get("handlers_truncated", True)))
    return found


def _sampled(session: Session, modules: dict[str, dict]) -> list[Site]:
    by_artifact = {artifact["artifact_id"]: artifact["sha256"] for artifact in session.artifacts("wasm")}
    seen, sizes, slots, tables = defaultdict(list), {}, defaultdict(lambda: defaultdict(set)), {}
    events = session.pages("Wasm dispatch samples", "get_events", "events",
                           type="wasm_dispatch_observation,wasm_indirect_observation")
    session.samples = len(events)
    for event in events:
        sample = event.get("wasm_observation") or {}
        sha = by_artifact.get(event["artifact_id"])
        if sample.get("status") != "decoded" or sha is None:
            session.miss("some Wasm dispatch samples", "their record is malformed or names no stored module")
            continue
        indirect = "slot" in sample
        key = (sha, sample["function_index"], sample["module_byte_offset"], indirect)
        if indirect:
            resolved = sample["resolution"] == "resolved"
            value = sample["callee_function_index"] if resolved else f"{sample['resolution']}@slot{sample['slot']}"
            slots[key][value].add(sample["slot"])
            tables[key] = sample.get("table_index")
        else:
            value = sample["selector"]
            sizes[key] = sample["table_count"]
        seen[key].append((int(event["monotonic_time_ns"]), value))
    if not seen:
        return []
    summary = session.read("whether samples are missing", "get_session_summary")
    gaps = (summary or {}).get("events", {}).get("named_gaps", [])
    whole = {}
    for indirect, kind in ((False, "native_wasm_dispatch"), (True, "native_wasm_indirect")):
        whole[indirect] = summary is not None and not any(gap["reason"].startswith(kind) for gap in gaps)
        if not whole[indirect] and any(key[3] is indirect for key in seen):
            session.miss("some interpreter steps", "sampling left records out; use complete_recording or wasm_every_record")
    return [Site(sha, modules[sha]["artifact_id"], function, offset, len(steps), len({value for _, value in steps}),
                 "samples", whole[indirect], sizes.get((sha, function, offset, indirect)), selectors=steps,
                 indirect=indirect, slots=dict(slots[sha, function, offset, indirect]) if indirect else None,
                 table=tables.get((sha, function, offset, indirect)))
            for (sha, function, offset, indirect), steps in seen.items()]


def sites(session: Session) -> list[Site]:
    """Candidates, the likeliest interpreter first. A recording counts everything, so its order is kept."""
    modules = session.modules()
    found = _recorded(session, modules)
    known = {(site.sha256, site.function, site.offset) for site in found}
    sampled = [site for site in _sampled(session, modules) if (site.sha256, site.function, site.offset) not in known]
    # A table's size stands for how many handlers there could be. An indirect call has no such number.
    sampled.sort(key=lambda site: -site.executions * min(site.handlers if site.indirect else site.entries or 0, 256)
                 * site.handlers)
    return found + sampled


def selector_note(session: Session, site: Site) -> str | None:
    """What the raw selector of a br_table is in terms of the code, only as far as the code itself says.

    Compiled switches often subtract the lowest case first, so the selector is not the value the program holds."""
    lines = session.readable(site.artifact, site.function) if site.artifact else None
    switches = [(first, text) for (first, end), text in lines or [] if "switch (" in text and first <= site.offset <= end]
    if not switches:
        return None
    text = max(switches)[1]
    tested = text[text.index("switch (") + 8:text.rindex(")")]
    shifted = re.fullmatch(r"(.+) ([+-]) (\d+)", tested)
    value, shift = tested, 0
    if shifted and _balanced(shifted[1]):
        value, shift = shifted[1], int(shifted[3]) * (-1 if shifted[2] == "+" else 1)
    while value.startswith("(") and value.endswith(")") and _balanced(value[1:-1]):
        value = value[1:-1]
    shown = value if len(value) <= 90 else value[:90] + "..."
    meaning = (f"`{shown}` = selector {'+' if shift > 0 else '-'} {abs(shift)} (mod 2^32)" if shift
               else f"the selector is `{shown}` itself")
    if value.count("load") > 1:
        meaning += ". That is read from a table in memory, so no fixed offset leads from it to the program's byte"
    elif "load" not in value:
        meaning += ". Where that value comes from was not followed, so it may not be the program's byte"
    return f"the code switches on `{tested if len(tested) <= 90 else tested[:90] + '...'}`: {meaning}"


def _balanced(text: str) -> bool:
    depth = 0
    for character in text:
        depth += {"(": 1, ")": -1}.get(character, 0)
        if depth < 0:
            return False
    return depth == 0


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
        called = session.names(site.artifact) if site.indirect and site.artifact else {}
        runs: list[list[str]] = [[]]
        previous = None
        for time, selector in site.selectors[:limit]:
            if previous is not None and time - previous > RUN_GAP_NS:
                runs.append([])
            runs[-1].append(called.get(selector, f"f{selector}") if site.indirect and isinstance(selector, int)
                            else str(selector))
            previous = time
        return runs, site.whole and len(site.selectors) <= limit
    names = session.names(site.artifact) if site.artifact else {}
    handlers, whole = choices(session, site, limit)
    out = []
    for handler in handlers:
        index = handler.rsplit(":", 1)[-1]
        out.append(names.get(int(index), f"f{index}") if handler.startswith("wasm:") else handler)
    return [out], whole


def choices(session: Session, site: Site, limit: int) -> tuple[list[str], bool]:
    """A recording's handlers in order, and whether that is all of them."""
    out, cursor = [], {}
    while len(out) < limit:
        page = session.read("the handler order", "get_recording_dispatchers", **site.stream, **cursor,
                            limit=str(min(500, limit - len(out))))
        if page is None:
            return out, False
        out += [choice["handler"] or "unrecorded" for choice in page["sequence"]["choices"]]
        if page["sequence"]["exhausted"]:
            return out, page["sequence"]["index_complete"]
        cursor = {"cursor": page["sequence"]["next_cursor"]}
    return out, False


def histogram(run: list[str], most: int = 8) -> str:
    return ", ".join(f"{name} x{count}" for name, count in Counter(run).most_common(most))
