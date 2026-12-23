"""Which place of a session interprets bytecode, from a recording or from samples, and how it reads its opcode.

A place is in Wasm or in JavaScript. Samples of Wasm are of two kinds: a `br_table` choosing an arm, and a
`call_indirect` choosing a function. Samples of JavaScript come from sites that were armed before the session."""

from __future__ import annotations

from collections import Counter, defaultdict
from dataclasses import dataclass, field
import re
import sys
import time

from . import jssamples
from .mcp import Refused
from .session import Session
from .wasmbytes import Unread

RUN_GAP_NS = 1_000_000_000      # samples further apart than this belong to different runs


@dataclass
class Site:
    """A place that chooses a handler."""

    sha256: str                   # of the module, or of the script's text
    artifact: str
    function: int                 # Wasm function index, or the number a recording gives a JavaScript function
    offset: int                   # module offset, bytecode offset, or for JavaScript samples the source position
    executions: int
    handlers: int
    source: str                   # recording or samples
    whole: bool                   # every execution is counted
    entries: int | None = None    # of the jump table, when a sample says
    could: int = 0                # of samples: how many handlers it can choose, as far as the evidence shows
    stream: dict | None = None    # what get_recording_dispatchers needs to give the sequence
    selectors: list | None = None    # (time, value): a br_table's raw selector, or a call_indirect's callee
    indirect: bool = False        # chooses a function through a table
    slots: dict | None = None     # of an indirect site: callee to the table slots that reached it
    table: int | None = None      # of an indirect site with samples: the table it calls through
    counts: Counter | None = None    # of a recording: how often it chose each handler it lists
    listed_all: bool = True       # of a recording: that list left no handler out
    kind: str = "wasm"            # or js
    form: str = ""                # of a recording: call, or branch for a br_table, a switch or an if ladder
    score: float = 0
    rows: list = field(default_factory=list)    # of a recording: the handlers as listed
    source_range: tuple | None = None           # of JavaScript: where the function stands in its script
    position: int | None = None                 # of JavaScript: where the choice stands in its script
    script_id: int | None = None                # of recorded JavaScript: its script's number in that thread
    aside: str = ""               # why it is probably no interpreter, although it chooses like one
    part: str = ""                # of a recording: why its counts are not those of the whole choice
    evidence: object = None       # of JavaScript samples: the records

    @property
    def label(self) -> str:
        if self.kind == "wasm":
            return f"function {self.function} at byte {self.offset}"
        return (f"js:{self.function} at bytecode {self.offset}" if self.stream else
                f"the {self.form} at position {self.offset}")

    @property
    def key(self) -> tuple:
        """The same for one place in every thread. A JavaScript function has another number in each."""
        return self.sha256, self.source_range or self.function, self.offset

    def is_at(self, function: str | None, at: int | None) -> bool:
        """Whether this is the place that `--function` and `--at` name."""
        named = f"js:{self.function}" if self.kind == "js" else str(self.function)
        return function in (None, named, named.removeprefix("js:")) and at in (None, self.offset, self.position)


def thread(stream: dict) -> dict:
    """Of what names a dispatcher, what names the thread it ran in: its stream, and the replay it is read from."""
    return {key: stream[key] for key in ("stream", "replay") if key in stream}


def ranking(session: Session, stream: dict) -> dict | None:
    """The dispatchers of one thread. A recording is indexed while it is asked about, so this waits for the whole answer."""
    deadline, told, limit = time.monotonic() + session.wait, 0.0, 20
    while True:
        try:
            found = session.client.call("get_recording_dispatchers", **stream, limit=str(limit), budget_ms="10000")
        except Refused as error:
            if error.kind == "oversized" and limit > 1:
                limit //= 2         # the likeliest come first
                continue
            session.miss(f"dispatchers of stream {stream['stream']}", session.why(error))
            return None
        index = found.get("index") or {}
        if found["complete"] or index.get("error") or index.get("complete") or time.monotonic() >= deadline:
            return found
        if time.monotonic() - told > 10:
            told = time.monotonic()
            print(f"waiting for the index of stream {stream['stream']}: {index.get('indexed_words', '?')} of "
                  f"{index.get('words', '?')} words", file=sys.stderr)
        time.sleep(0.5)


# A replay that can stand for its stream, the best first. One that left the recording is read up to there.
REPLAYS = ("matched", "matched_incomplete", "left", "refused")


def _replay_of(stream: int, replays: list[dict]) -> dict | None:
    """The replay to read in place of a light stream, which has no steps: the best verdict, and of those the newest."""
    played = [one for one in replays if one["recorded_stream"] == stream and one["verdict"] in REPLAYS]
    return min(played, key=lambda one: (REPLAYS.index(one["verdict"]), -one["number"]), default=None)


def _streams(session: Session) -> tuple[list[tuple[dict, dict]], set[str]]:
    """The dispatchers of every recorded thread, and the threads whose steps are proven to be all there."""
    listing = session.read("the recording", "list_recording_streams") or {}
    streams = listing.get("streams", [])
    session.streams, session.light, session.replays = len(streams), 0, {}
    asked, proven = [], set()
    for stream in streams:
        named = {"stream": str(stream["stream"])}
        if (stream.get("verdict") or {}).get("records") != "inputs_only":
            asked.append(named)
            continue
        replay = _replay_of(stream["stream"], listing.get("replays") or [])
        if replay is None:
            session.light += 1
            continue
        asked.append({**named, "replay": str(replay["number"])})
        session.replays[named["stream"]] = replay
        if replay["verdict"] == "matched":
            proven.add(named["stream"])
    if session.light:
        session.miss(f"the steps of {session.light} streams", "they were recorded light, which keeps what came into the page and no "
                     "step, and no replay of them has an answer; tools/replay-recording.py replays them")
    session.recorded = bool(listing.get("recorded")) and session.light < max(len(streams), 1)
    found = [(named, ranked) for named in asked if (ranked := ranking(session, named))]
    if len(session.replays) == len(asked):
        return found, proven
    # The verdict is known once the recording was read to its end, which the ranking has just waited for.
    listing = session.read("whether the recording is whole", "list_recording_streams") or {}
    recording = listing.get("recording") or {}
    if recording.get("verdict") != "complete" and not session.replays and not session.light:
        session.miss("whether the recording is whole", "; ".join(recording.get("reasons") or []) or
                     "it is still being checked; run this again")
    return found, proven | {str(stream["stream"]) for stream in listing.get("streams", [])
                            if (stream.get("verdict") or {}).get("whole")}


def _recorded(session: Session, modules: dict[str, dict]) -> list[Site]:
    ranks, proven = _streams(session)
    found = []
    for thread_of, ranked in ranks:
        number = thread_of["stream"]
        # What one function chose is counted whole as soon as the stream was read to its end.
        counted = ranked["index"].get("complete") and not ranked["index"].get("error") and number in proven
        if not ranked["complete"]:
            error = ranked["index"]["error"]
            session.miss(f"part of stream {number}", error["message"] if error else ranked.get("incomplete") or
                         "the time ran out before every function was looked at" if ranked["index"].get("complete")
                         else "the index is still being built; run this again, or raise --wait")
        elif number not in proven and "replay" in thread_of:
            session.miss(f"part of stream {number}", "its replay matched a recording that is not whole")
        for row in ranked["dispatchers"]:
            function, position = row["function"], row.get("source_position")
            whole = counted and "incomplete" not in row
            stream_of = {**thread_of, "kind": function["kind"], "id": str(function["id"]), "offset": str(row["offset"])}
            common = {"counts": Counter({item["handler"]: item["count"] for item in row.get("handlers", [])}),
                      "listed_all": not row.get("handlers_truncated", True), "form": row.get("form", ""),
                      "score": row.get("score", 0), "rows": row.get("handlers", []), "part": row.get("incomplete", "")}
            if function["kind"] == "wasm":
                module = modules.get(function["module_sha256"])
                found.append(Site(function["module_sha256"], module["artifact_id"] if module else "", function["function"],
                                  row["offset"], row["executions"], row["handler_count"], "recording", whole,
                                  stream={**stream_of, "function": str(function["function"])}, **common))
                continue
            text = (function.get("text_location") or {}).get("sha256") or ""
            site = Site(text, session.script_artifact(text), function["id"], row["offset"], row["executions"],
                        row["handler_count"], "recording", whole, stream=stream_of, kind="js",
                        source_range=(function["source_start"], function["source_end"]), position=position,
                        script_id=function.get("script_id"), **common)
            wasm = sum(count for handler, count in site.counts.items() if handler.startswith("wasm:"))
            if wasm * 2 > sum(site.counts.values()):
                site.aside = "it calls Wasm functions, so it is how the page enters the module"
            elif site.form == "branch" and position == function["source_start"]:
                site.aside = "it is how V8 goes on in an async function or a generator"
            found.append(site)
    return sorted(found, key=lambda site: (bool(site.aside), -site.score))


def _sampled_scripts(session: Session) -> list[Site]:
    """What armed JavaScript sites chose."""
    return [Site(one.sha256, one.artifact, 0, one.anchor, len(one.steps), len({step.key for step in one.steps}), "samples",
                 not one.holes, kind="js", form=one.shape, position=one.anchor, evidence=one)
            for one in jssamples.read(session)]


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
    found = []
    for (sha, function, offset, indirect), steps in seen.items():
        key, artifact, chosen = (sha, function, offset, indirect), modules[sha]["artifact_id"], {value for _, value in steps}
        ran, could = (len(chosen), len(chosen)) if indirect else _arms(session, artifact, offset, chosen, sizes[key])
        found.append(Site(sha, artifact, function, offset, len(steps), ran, "samples", whole[indirect], sizes.get(key), could,
                          selectors=steps, indirect=indirect, slots=dict(slots[key]) if indirect else None, table=tables.get(key)))
    return found


def _arms(session: Session, artifact: str, offset: int, chosen: set, size: int) -> tuple[int, int]:
    """How many arms of a `br_table` were chosen and how many it has. Many numbers may lead to one arm: a reader of text
    chooses by the character and does the same for most of them. Below content access the numbers stand for the arms."""
    if not session.shows_content:
        return len(chosen), size
    try:
        leads = session.module(artifact).branches(offset)
    except Unread:
        return len(chosen), size    # `handlers` reads them again, and says so
    return len({leads[min(number, len(leads) - 1)] for number in chosen}), len(set(leads))


def sites(session: Session) -> list[Site]:
    """Candidates, the likeliest interpreter first. A recording counts everything, so its order is kept."""
    modules = session.modules()
    found = _recorded(session, modules)
    known = {site.key for site in found} | {(site.sha256, site.position) for site in found if site.kind == "js"}
    sampled = [site for site in _sampled(session, modules) + _sampled_scripts(session)
               if site.key not in known and (site.sha256, site.position) not in known]
    sampled.sort(key=lambda site: -site.executions * site.handlers * min(site.could or site.handlers, 256))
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


def choices(session: Session, site: Site, limit: int) -> tuple[list[tuple[str, int, int]], bool]:
    """A recording's handlers in order, each with the depth of the stack and its step, and whether that is all of them."""
    out, cursor = [], {}
    while len(out) < limit:
        page = session.read("the handler order", "get_recording_dispatchers", **site.stream, **cursor,
                            limit=str(min(1000, limit - len(out))), budget_ms="10000")
        if page is None:
            return out, False
        out += [(choice["handler"] or "unrecorded", choice.get("depth", 0), choice["step"])
                for choice in page["sequence"]["choices"]]
        if page["sequence"]["exhausted"]:
            return out, page["sequence"]["index_complete"]
        if page["sequence"]["next_cursor"] is None:
            session.miss("the handler order", page["incomplete"])
            return out, False
        cursor = {"cursor": page["sequence"]["next_cursor"]}
    return out, False


def outcomes(session: Session, site: Site, limit: int) -> tuple[list[tuple[int, int]], bool]:
    """What a recorded `br_table` was given each time, with the depth of the stack, and whether that is all of them."""
    out, after = [], {}
    while len(out) < limit:
        page = session.read("what the br_table was given", "get_recording_site_executions", **site.stream, **after,
                            limit=str(min(1000, limit - len(out))), budget_ms="10000")
        if page is None:
            return out, False
        found = page["site"]
        out += [(hit["outcome"], hit["depth"]) for hit in found["hits"]]
        if found["exhausted"]:
            return out, found["index_complete"]
        if found["next_after_step"] is None:
            session.miss("what the br_table was given", page["incomplete"])
            return out, False
        after = {"after_step": str(found["next_after_step"])}
    return out, False


def summary(session: Session, stream: dict, what: str, **function: str) -> dict:
    """What a recording says of one function: how often it ran, what it called, and which way its branches went."""
    page = session.read(what, "get_recording_functions", **thread(stream), **function)
    return (page or {}).get("summary") or {}


def call_order(session: Session, stream: dict, step: int, handler: str, wanted: dict) -> list | None:
    """In which order the function that a step calls makes these calls itself: `wanted` says how often it calls each.
    None when the recording could not be read or its calls are not these."""
    out: list = []
    inside, at = None, {"from_step": str(step)}
    while True:
        page = session.read(f"in which order {handler} reads its operands", "get_recording_steps", **thread(stream),
                            detail="call", limit="1000", **at)
        if page is None:
            return None
        for item in page["items"]:
            callee = f"js:{(item.get('callee') or {}).get('id')}"
            if inside is None:
                inside = item["depth"] if item["kind"] == "call" and callee == handler else None
            elif item["depth"] < inside:
                return None         # it ended before it made them all
            elif item["kind"] == "call" and item["depth"] == inside + 1 and callee in wanted:
                out.append(callee)
                if len(out) == sum(wanted.values()):
                    return out if Counter(out) == Counter(wanted) else None
        following = page["next"]
        if following is None or page["at_end"]:
            return None
        at = {"from_step": str(following["step"]), "skip": str(following["skip"])}
