"""What armed JavaScript dispatch sites chose, from `js_dispatch_observation` records (protocol/native-js-dispatch-v1.md).

A record holds the number the page selected with, and for a call or a read of a table where the chosen function
stands. It names its script by the text V8 compiled, so it joins only a captured script with that very text."""

from __future__ import annotations

from collections import Counter, defaultdict
from dataclasses import dataclass, field
import hashlib
import struct

from .mcp import omitted
from .session import Session

SHAPES = {1: "switch", 2: "indexed call", 3: "indexed read", 4: "if ladder"}
KINDS = {1: "integer", 2: "number", 3: "string", 4: "symbol", 5: "undefined", 6: "null", 7: "boolean", 8: "bigint",
         9: "object"}
LAYOUT = struct.Struct("<HHBBBB10I32sQB")


@dataclass(frozen=True)
class Step:
    """One dispatch."""

    key: object             # the selected number, or the kind of what was selected with
    handler: tuple | None   # where the chosen function stands, when the record says
    depth: int              # armed frames around it
    thread: tuple


@dataclass
class Armed:
    """One armed site and everything it recorded, thread by thread."""

    sha256: str             # of the captured script, or of the text V8 compiled when none has it
    artifact: str
    anchor: int
    shape: str
    steps: list = field(default_factory=list)
    lost: int = 0
    gaps: Counter = field(default_factory=Counter)

    @property
    def holes(self) -> str | None:
        """Why these are not all the choices, or None."""
        parts = [f"{self.lost} records lost"] if self.lost else []
        parts += [f"gap {reason} x{count}" for reason, count in self.gaps.items()]
        return "; ".join(parts) + "; a complete_recording keeps every choice" if parts else None


def _texts(session: Session) -> dict[bytes, dict]:
    """The captured scripts by the digest V8 names them with, as far as this level can read them."""
    out = {}
    for artifact in session.scripts():
        script = session.script(artifact["sha256"])
        if script is None:
            return out
        text = script.text.removeprefix("\ufeff")
        out[hashlib.sha256(text.encode("utf-16-le", "surrogatepass")).digest()] = artifact
    return out


def read(session: Session) -> list[Armed]:
    if not session.count("js_dispatch_observation"):
        return []
    events = session.pages("JavaScript dispatch records", "get_events", "events", type="js_dispatch_observation,gap")
    events.sort(key=lambda event: (event["session_id"], event["process_id"], event.get("thread_id", 0),
                                   int(event["sequence_number"])))
    if any(omitted(event["payload"]) for event in events):
        session.miss("the JavaScript dispatch records", "this permission level withholds what they hold")
        return []
    scripts, found, gaps = _texts(session), {}, Counter()
    expected: dict[tuple, int] = defaultdict(int)
    depths: dict[tuple, int] = {}
    for event in events:
        data = bytes.fromhex(event["payload"])
        if event["type"] == "gap":
            reason = data.decode("utf-8", "replace")
            if reason.startswith("native_js_dispatch"):
                gaps[reason] += 1
            continue
        if len(data) != 128 or data[:2] not in (b"\x02\x00", b"\x03\x00", b"\x04\x00") or data[4] not in SHAPES or data[5] not in KINDS:
            session.miss("some JavaScript dispatch records", "their payload is malformed or of an earlier version")
            continue
        (version, _, shape, kind, _, flags, _, anchor, _, selector, _, start, end, activation, parent, ordinal, digest,
         _, _) = LAYOUT.unpack(data[:LAYOUT.size])
        artifact = scripts.get(digest)
        site = found.setdefault((digest, anchor), Armed(artifact["sha256"] if artifact else digest.hex(),
                                                        artifact["artifact_id"] if artifact else "", anchor, SHAPES[shape]))
        thread = (event["session_id"], event["process_id"], event.get("thread_id"), event.get("frame_id"))
        counted = (thread if version >= 4 else thread[:2], digest, anchor)      # before that one count ran for the renderer
        site.lost += max(0, ordinal - expected[counted])
        expected[counted] = ordinal + 1
        if (thread, activation) not in depths:
            depths[thread, activation] = depths.get((thread, parent), 0) + 1
        signed = selector - (1 << 32) if selector >> 31 else selector
        site.steps.append(Step(signed if kind in (1, 7) else KINDS[kind], (start, end) if flags & 8 else None,
                               depths[thread, activation], thread))
    for site in found.values():
        site.gaps = gaps
    return list(found.values())
