"""Every handler of one dispatcher, and the order in which they were chosen.

A handler is a function: a slot of the table a `call_indirect` goes through, or the one function a
`br_table` arm calls. Long text goes to a file; what is printed is short.
"""

from __future__ import annotations

from collections import Counter, defaultdict
from dataclasses import dataclass, field
from pathlib import Path
import re

from .machine import Site, choices
from .mcp import Refused, omitted
from .session import Session


@dataclass
class Sampled:
    """What the samples of one dispatcher hold. `lines` is `(slot, function)` in order, and text between them
    where choices are missing."""

    lines: list = field(default_factory=list)
    lost: int = 0                                   # took a sample index, and no record arrived
    refused: int = 0                                # ran and were not kept
    gaps: Counter = field(default_factory=Counter)  # named reasons the sampler gave
    restarted: bool = False                         # one renderer used a sample number twice
    threads: list = field(default_factory=list)     # of each choice, in order

    def holes(self, site: Site) -> str | None:
        """Why these are not all the choices, or None."""
        parts = [f"{self.lost} samples lost"] if self.lost else []
        parts += [f"{self.refused} executions refused"] if self.refused else []
        parts += [f"gap {reason} x{count}" for reason, count in self.gaps.items()]
        if self.restarted:
            parts += ["the sampler started its numbering again, so a lost sample may not show"]
        if not parts and not site.whole:
            parts = ["the session summary names a sampling gap, or could not be read"]
        return "; ".join(parts) or None


def samples(session: Session, site: Site, arms: dict[int, list[int]]) -> Sampled:
    """One dispatcher's samples in record order. A `br_table` sample names a selector, so `arms` says what it calls."""
    stream = "indirect" if site.indirect else "dispatch"
    events = session.pages("the dispatch order", "get_events", "events",
                           type=f"wasm_{stream}_observation,wasm_{stream}_overflow,gap")
    digests = {artifact["artifact_id"]: artifact["sha256"] for artifact in session.artifacts("wasm")}
    events.sort(key=lambda event: (event["session_id"], event["process_id"], int(event["sequence_number"])))
    seen: dict[tuple, list[int]] = defaultdict(list)
    for event in events:
        sample = event.get("wasm_observation") or {}
        if sample.get("status") == "decoded":
            seen[event["session_id"], event["process_id"]].append(sample["sample_index"])
    # The sampler numbers every record it takes, so a number that never arrived is a lost one.
    missing = {key: sorted(set(range(max(indices) + 1)) - set(indices)) for key, indices in seen.items()}
    out = Sampled(lost=sum(map(len, missing.values())),
                  restarted=any(len(set(indices)) < len(indices) for indices in seen.values()))
    renderer = None
    for event in events:
        key = (event["session_id"], event["process_id"])
        if event["type"] == "gap":
            reason = bytes.fromhex(event["payload"]).decode("utf-8", "replace")
            if reason.startswith(f"native_wasm_{stream}"):
                out.gaps[reason] += 1
                out.lines.append(f"GAP: {reason}")
            continue
        overflow = event.get("wasm_overflow")
        if overflow is not None:
            if overflow.get("kind") == "omitted":
                out.refused += overflow["omitted_count"]
                out.lines.append(f"GAP: {overflow['omitted_count']} executions refused in one window")
            elif (overflow.get("function_index"), overflow.get("module_byte_offset")) == (site.function, site.offset):
                out.refused += 1
                out.lines.append(f"GAP: one execution refused, slot {overflow.get('slot', overflow.get('selector'))}")
            continue
        sample = event.get("wasm_observation") or {}
        if sample.get("status") != "decoded":
            continue
        earlier = [index for index in missing[key] if index < sample["sample_index"]]
        if earlier:
            out.lines.append(f"GAP: {len(earlier)} samples lost")
            missing[key] = missing[key][len(earlier):]
        if (digests.get(event["artifact_id"]), sample["function_index"], sample["module_byte_offset"]) != \
                (site.sha256, site.function, site.offset):
            continue
        if renderer not in (None, key):
            out.lines.append(f"another renderer: session {key[0]}, process {key[1]}")
        renderer = key
        out.threads.append(event.get("thread_id"))
        if site.indirect:
            function = sample["callee_function_index"] if sample["resolution"] == "resolved" else None
            out.lines.append((sample["slot"], function, sample["resolution"]))
        else:
            called = arms.get(sample["selector"], arms.get(-1, []))
            out.lines.append((sample["selector"], called[0] if len(called) == 1 else None, "arm"))
    return out


def br_table_arms(session: Session, site: Site) -> dict[int, list[int]]:
    """The functions each arm of the `br_table` calls before it branches on; -1 is the default."""
    pages = session.read_pages("the arms of the br_table", "get_wasm_function_graph", artifact_id=site.artifact,
                               function=site.function)
    if pages is None:
        return {}
    graph = pages[0]
    if omitted(graph["rows"]):
        session.miss("the arms of the br_table", "this permission level omits captured content")
        return {}
    fields, kinds = graph["block_fields"], graph["edge_kinds"]
    blocks = [dict(zip(fields, block)) for page in pages for block in page["blocks"]]
    rows = "".join(page["rows"] for page in pages).split("\n")
    source = next((at for at, block in enumerate(blocks)
                   if block["byte_offset"] <= site.offset < block["byte_end"]), None)
    arms = {}
    for start, end, kind, label in (edge for page in pages for edge in page["edges"]):
        if start == source and kinds[kind] in ("table", "table_default"):
            block = blocks[end]
            text = rows[block["first_row"]:block["first_row"] + block["row_count"]]
            arms[-1 if kinds[kind] == "table_default" else int(label)] = [
                int(match[1]) for row in text if (match := re.search(r"\bcall (\d+)", row))]
    return arms


def _code(session: Session, artifact: str, function: int) -> str | None:
    """One function's whole readable code, or None at a level that withholds it."""
    offset, limit, parts = 0, 2000, []
    while offset is not None:
        try:
            page = session.client.call("get_wasm_pseudocode", artifact_id=artifact, function=function,
                                       line_offset=offset, line_limit=limit)
        except Refused as error:
            if error.kind == "oversized" and limit > 1:
                limit //= 2
                continue
            raise
        if omitted(page["text"]):
            return None
        parts.append(page["text"])
        offset = page["window"]["next_line_offset"]
    return "\n".join(parts)


def _write(path: Path, lines: list[str]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("\n".join(lines) + "\n")


def _table(tables: dict, functions: set[int]) -> dict[int, int | None]:
    """A recording names functions, not a table: the one that holds most of them, or none."""
    best = max(tables.values(), key=lambda table: len(set(table.values()) & functions), default={})
    return dict(best) if set(best.values()) & functions else {}


def _same(found: list[Site], site: Site) -> list[Site]:
    """This dispatcher in every recorded thread."""
    return [other for other in found if other.stream
            and (other.sha256, other.function, other.offset) == (site.sha256, site.function, site.offset)]


def handlers(session: Session, site: Site, found: list[Site], path: Path, shown: int) -> None:
    if not site.artifact:
        raise ValueError(f"the module of {site.label} was not stored")
    tables, unplaced = session.elements(site.artifact)
    arms = br_table_arms(session, site) if site.stream is None and not site.indirect else {}
    by_slot: Counter = Counter()
    by_function: Counter = Counter()
    observed: dict[int, set] = defaultdict(set)     # slot to what a sample saw it call, None for nothing
    holes = None
    if site.stream is None:
        if not site.indirect and not arms:
            raise ValueError("what the arms of this br_table call could not be read; it needs --permission full")
        sampled = samples(session, site, arms)
        holes = sampled.holes(site)
        for line in sampled.lines:
            if isinstance(line, tuple):
                slot, function, _ = line
                by_slot[slot] += 1
                observed[slot].add(function)
                if function is not None:
                    by_function[function] += 1
        if site.indirect:
            slots = dict(tables.get(site.table, {}))
        else:
            slots = {arm: called[0] if len(called) == 1 else None for arm, called in arms.items() if arm >= 0}
    else:
        same = _same(found, site)
        for other in same:
            for handler, count in other.counts.items():
                if handler.startswith("wasm:"):
                    by_function[int(handler.rsplit(":", 1)[1])] += count
        if not all(other.whole and other.listed_all for other in same):
            holes = "the recording is not whole, or lists only the most frequent handlers"
        if not by_function:
            raise ValueError(f"{site.label} chooses places in its own code, not functions")
        slots = _table(tables, set(by_function))
    if holes:
        session.miss("some choices", holes)
    at: dict[int | None, set] = defaultdict(set)
    for slot, function in slots.items():
        at[function].add(slot)
    for slot, seen in observed.items():
        for function in seen:           # the table may have changed after the module filled it
            at[function].add(slot)
    for function in by_function:
        at.setdefault(function, set())
    empty = sorted(at.pop(None, set()) - {slot for function, held in at.items() for slot in held})
    never = "never chosen" if holes is None else "not sampled"
    names = session.names(site.artifact)
    order = sorted(at, key=lambda function: (min(at[function], default=1 << 32), function))
    rows = []
    for function in order:
        held = sorted(at[function])
        count = by_function[function]
        note = f"{count}x" if count else never
        if len(held) > 1 and site.stream is None:
            note += " (" + ", ".join(f"slot {slot}: {by_slot[slot]}" for slot in held) + ")"
        rows.append(f"slot {'/'.join(map(str, held)) or '?'} | f{function}"
                    + (f" {names[function]}" if function in names else "") + f" | {note}")
    if empty:
        what = "no function" if site.indirect or site.stream else "no single call in the arm"
        rows.append(f"slot {'/'.join(map(str, empty))} | {what}"
                    + (f" | chosen {sum(by_slot[slot] for slot in empty)}x" if any(by_slot[s] for s in empty) else ""))
    head = (f"{site.label} of artifact {site.artifact}, from {site.source}: {len(at)} handler functions, "
            f"{sum(1 for function in at if by_function[function])} chosen, "
            f"{sum(1 for function in at if not by_function[function])} {never}, {len(empty)} slots without a function")
    text, withheld, failed = [head, *rows], False, 0
    for function in order:
        try:
            code = None if withheld else _code(session, site.artifact, function)
        except Refused as error:
            failed += 1
            text += [f"\n== f{function} ==", f"not read: {error.message}"]
            continue
        withheld = code is None
        if not withheld:
            text += [f"\n== f{function}, slot {'/'.join(map(str, sorted(at[function]))) or '?'} ==", code]
    if withheld:
        session.miss("the code of the handlers", "this permission level omits captured content")
    if failed:
        session.miss(f"the code of {failed} handlers", "see the file")
    if unplaced:
        session.miss(f"{unplaced} table items", "their slot cannot be read from the module's bytes")
    _write(path, text)
    print(head)
    for row in sorted(rows, key=lambda row: -by_function[int(match[1])] if (match := re.search(r"\| f(\d+)", row))
                      else 1)[:shown]:
        print("  " + row)
    print(f"  {len(rows)} rows" + (" and their code" if not withheld else ", without code") + f" in {path}")


def trace(session: Session, site: Site, found: list[Site], path: Path, limit: int) -> None:
    lines, total, incomplete = [], 0, []
    tables, _ = session.elements(site.artifact) if site.artifact else ({}, 0)
    if site.stream is None:
        arms = {} if site.indirect or not site.artifact else br_table_arms(session, site)
        sampled = samples(session, site, arms)
        mixed = len(set(sampled.threads)) > 1
        for line in sampled.lines:
            if isinstance(line, str):
                lines.append("# " + line)
                continue
            slot, function, resolution = line
            thread = f"\tthread {sampled.threads[total]}" if mixed else ""
            total += 1
            lines.append(f"{slot}\t" + (f"f{function}" if function is not None else
                                        "-" if resolution == "arm" else resolution) + thread)
        if mixed:
            lines.insert(0, f"# {len(set(sampled.threads))} threads are mixed here; the third column says which")
        if holes := sampled.holes(site):
            incomplete.append(holes)
    else:
        for other in _same(found, site):
            order, whole = choices(session, other, limit - total)
            total += len(order)
            lines.append(f"# stream {other.stream['stream']}")
            chosen = {int(handler.rsplit(":", 1)[1]) for handler in order if handler.startswith("wasm:")}
            at: dict[int, list] = defaultdict(list)
            for slot, function in sorted(_table(tables, chosen).items()):
                at[function].append(str(slot))
            for handler in order:
                if handler.startswith("wasm:"):
                    index = int(handler.rsplit(":", 1)[1])
                    lines.append(f"{'/'.join(at.get(index, [])) or '-'}\tf{index}")
                else:
                    lines.append(f"-\t{handler}")
            if not whole:
                incomplete.append(f"stream {other.stream['stream']} is not all there (raise --steps)")
    verdict = ("NOT the whole order: " + "; ".join(incomplete)) if incomplete else \
        "the whole order: no sample was lost, refused or gapped" if site.stream is None else "the whole recorded order"
    if incomplete:
        session.miss("some of the order", "; ".join(incomplete))
    head = f"{site.label}: {total} choices from {site.source}; {verdict}"
    _write(path, [f"# {head}", "# slot<tab>function", *lines])
    print(head)
    print("  first: " + " ".join(line.replace('\t', ':') for line in lines if not line.startswith('#'))[:300])
    print(f"  in {path}")
