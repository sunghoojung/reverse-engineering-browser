"""The verbs. Each prints short text and leaves what it could not read in `session.missing`."""

from __future__ import annotations

from collections import Counter
from dataclasses import dataclass
import json
from pathlib import Path
import time

from . import bytecode, dispatch, machine
from .mcp import ROOT, Refused
from .session import Session


class Failed(Exception):
    """The verb has no answer. The message says what to do about it."""


@dataclass
class Options:
    recipes: Path
    opcodes: Path | None = None
    characters: int = 4000
    steps: int = 20_000
    programs: int = 12
    requests: int = 2000
    rows: int = 8
    seconds: float = 7
    confirm_page_code: bool = False
    carry: bool = False
    function: int | None = None
    at: int | None = None
    out: Path | None = None


def _stack(session: Session, row: dict) -> tuple[str, list[dict]]:
    """Who sent a request, innermost first, and the Wasm frames among them."""
    member = next((part for part in row["id"].split(":") if part.startswith("R")), None)
    if member is None:
        return "not recorded", []
    document = session.read("a request's call stack", "get_request_stack", process_id=int(member[1:]),
                            request_id=row["id"].split(":")[-1])
    parts, wasm, last = [], [], None
    for frame in (document or {}).get("frames") or []:
        if frame["kind"] == "wasm":
            parts.append(f"wasm {frame['function_index']}")
            wasm.append(frame)
            last = None
            continue
        place = frame["resolution"]
        file = str(place.get("url") or "?").rsplit("/", 1)[-1]
        if file != last:
            parts.append(f"{place.get('function_name') or '(anonymous)'}@{file}:{place.get('line')}")
        last = file
    empty = "not read" if document is None else str(document.get("status") or "not recorded").replace("_", " ")
    return " <- ".join(parts) or empty, wasm


def _senders(session: Session, most: int) -> tuple[list[dict], int]:
    """Requests that send data, at most `most` of each method, and how many there are."""
    rows, total = [], 0
    for method in ("POST", "PUT"):
        found, matching = session.requests(f"method:{method}", most)
        rows, total = rows + found, total + matching
    return rows, total


def _shown(items: list, options: Options, what: str) -> list:
    """The first `--rows` of a list. The rest is announced, never dropped in silence."""
    if len(items) > options.rows:
        print(f"  {what}: {options.rows} of {len(items)} shown; raise --rows for the rest")
    return items[:options.rows]


def _none(session: Session) -> str:
    if session.recorded:
        return ("the recording shows no interpreter so far; see what was not read" if session.missing
                else "the recording shows no interpreter")
    if session.samples:
        return f"none of the {session.samples} dispatch samples could be used; see what was not read"
    return ("there is nothing to judge by: " + ("what could be read holds" if session.missing else "the session holds")
            + " no recording and no dispatch samples")


# Kinds of artifact that can hold an interpreter or its program, and why.
HOLDS = (("dynamic_javascript", "code compiled from a string"), ("bytecode_buffer", "saved byte buffers"),
         ("response_body", "saved response bytes"), ("compiled_script", "scripts as V8 compiled them"),
         ("javascript", "script files"), ("wasm", "Wasm modules"))


def _looked_at(session: Session) -> None:
    """When nothing can be judged: what was read, what is not observed, and where one could be."""
    print(f"  looked at: {session.streams} recording streams, {session.samples} Wasm br_table and call_indirect samples")
    armed = session.count("js_dispatch_observation")
    print(f"  JavaScript: {armed} dispatch records, which these verbs do not read" if armed else
          "  JavaScript: not observed. Its dispatch is sampled only at sites armed with js_dispatch_sites")
    kinds: dict[str, list[dict]] = {}
    for artifact in session.everything():
        kinds.setdefault(artifact["kind"], []).append(artifact)
    for kind, why in HOLDS:
        found = kinds.get(kind, [])
        if found:
            shown = ", ".join(f"{a['artifact_id']} ({a['byte_size']} bytes)" for a in found[-4:])
            print(f"  could hold one: {len(found)} {kind}, {why}; newest artifacts {shown}")


def recipe_path(options: Options, sha256: str) -> Path:
    return options.recipes / f"{sha256}.json"


def scan(session: Session, options: Options) -> None:
    """What the page sends, from where, and which code interprets."""
    grouped: dict[tuple, list[dict]] = {}
    rows, total = _senders(session, options.requests)
    for row in rows:
        grouped.setdefault((row["method"], row["path"] if isinstance(row["path"], str) else None), []).append(row)
    print(f"{total} requests that send data" + (f"; the first {len(rows)} are grouped here" if len(rows) < total else ""))
    for (method, path), rows in _shown(list(grouped.items()), options, "paths"):
        stack, wasm = _stack(session, rows[-1])
        print(f"  {method} {path or '(path not recorded)'}  x{len(rows)}\n    from: {stack or 'not recorded'}")
        if wasm:
            print(f"    innermost Wasm frame: function {wasm[0]['function_index']} at byte {wasm[0]['module_offset']}")
    for body in _shown(session.artifacts("request_body")[::-1], options, "request bodies, newest first"):
        text = session.content("request bodies", body["artifact_id"], "utf-8", body["byte_size"], 240)
        if text is None:
            break
        print("  body:", text + (f" ... ({body['byte_size']} bytes)" if body["byte_size"] > 240 else ""))
    found = machine.sites(session)
    if found:
        print("interpreters, likeliest first\n  a count covers every program that ran through the function, not one program")
    else:
        print(f"{'no interpreter' if session.recorded else 'interpreters not judged'}: {_none(session)}")
        if not session.recorded:
            _looked_at(session)
    for site in _shown(found, options, "interpreters"):
        names = session.names(site.artifact) if site.artifact else {}
        note = f" ({names[site.function]})" if site.function in names else ""
        print(f"  {site.label}{note} of artifact {site.artifact or '(module not stored)'}: "
              f"{site.executions} steps, {site.handlers} handlers, from {site.source}{'' if site.whole else ', partial'}"
              + (", by call_indirect" if site.indirect else ""))
    if found:
        print("their steps in order: `program`, or `program --function N --at BYTE` for another of them")
    switch = next((site for site in found if not site.indirect), None)
    if switch:
        path = recipe_path(options, switch.sha256)
        print(f"guest_adapter: {path}" if path.is_file() else "no guest_adapter for this module yet: run `recipe`")


def recipe(session: Session, options: Options) -> None:
    """Writes the guest_adapter file that lets the next session save the program's bytes."""
    found = next(((site, how) for site in [s for s in machine.sites(session) if not s.indirect][:12]
                  if (how := machine.fetch(session, site)) is not None), None)
    if not found:
        raise Failed("no interpreter here reads one byte at a counter kept in its frame"
                     + (", as far as this level can read" if session.missing else "")
                     + "; write the recipe by hand (protocol/native-wasm-guest-v1.md)")
    site, how = found
    slots = machine.program_slots(how)
    locals_only = all(name[0] == "l" and name[1:].isdigit() for name in (how.counter, how.frame))
    if not slots or not locals_only:
        raise Failed(f"{site.label} keeps its counter at {how.frame}+{how.slot}, but where the program starts "
                     "was not found; write the recipe by hand")
    senders = _senders(session, options.requests)[0]
    calls = [frame["module_offset"] for frame in (_stack(session, senders[-1])[1][:1] if senders else [])]

    def chain(tail: int) -> dict:
        return {"kind": "memory-chain", "local_index": int(how.frame[1:]), "memory_index": 0,
                "offsets": [slots[0], tail], "value_type": "i32"}
    document = {"bytecode": {"base": chain(slots[1]), "length": chain(slots[1] + 4), "memory_index": 0},
                "dispatch_module_offset": site.offset, "function_index": site.function, "import_call_offsets": calls,
                "module_sha256": site.sha256, "opcode": {"endian": "little", "width": 1},
                "pc": {"adjustment": "0", "local_index": int(how.counter[1:]), "subtract_memory_base": True,
                       "value_type": "i32"},
                "sample_limit": 4096, "version": 1}
    path = recipe_path(options, site.sha256)
    path.parent.mkdir(parents=True, exist_ok=True)
    # Older browsers take only compact JSON with no line break at the end.
    path.write_text(json.dumps(document, sort_keys=True, separators=(",", ":")))
    print(f"{site.label}: counter in {how.counter}, program at [{how.frame}+{slots[0]}]+{slots[1]}")
    print(f"assumed, not read: its length is the next field, +{slots[1] + 4}. `program` shows if that is wrong")
    print("guest_adapter:", path)


def _chosen(found: list, options: Options) -> list:
    chosen = [site for site in found if options.function in (None, site.function) and options.at in (None, site.offset)]
    if found and not chosen:
        raise Failed(f"no candidate is function {options.function} at byte {options.at}; `scan --rows 99` lists them")
    return chosen


def program(session: Session, options: Options) -> None:
    """The steps folded into loops, then the saved bytecode."""
    table = bytecode.opcode_table(options.opcodes) if options.opcodes else None
    found = machine.sites(session)
    chosen = _chosen(found, options)
    if not found:
        session.miss("the handler order", _none(session))
    else:
        site = chosen[0]
        if options.function is not None and len(chosen) > 1:
            print("function", site.function, "also chooses at bytes",
                  ", ".join(str(other.offset) for other in chosen[1:]) + "; pick one with --at")
        runs, whole = machine.steps(session, site, options.steps)
        if table and site.stream is None and site.entries == len(table):
            runs = [[table[int(step)][0] if int(step) < len(table) else step for step in run] for run in runs]
        print(f"{site.label}: {sum(map(len, runs))} steps in {len(runs)} runs, from {site.source}, "
              + ("all of them" if whole else "NOT all of them"))
        if whole and len(runs) > 1:
            print("every run is the same" if all(run == runs[0] for run in runs) else "the runs differ")
        print("  most used:", machine.histogram(runs[0]))
        text = " ".join(bytecode.fold(runs[0]))
        print("  " + text[:options.characters] + (f" ... ({len(text)} characters; raise --characters)"
                                                  if len(text) > options.characters else ""))
        if site.indirect:
            print("  table slots:", ", ".join(
                f"{callee if isinstance(callee, str) else f'f{callee}'}={'/'.join(map(str, sorted(at)))}"
                for callee, at in list(site.slots.items())[:40]))
        elif site.stream is None:
            note = machine.selector_note(session, site)
            print("  the steps are the br_table's raw selector" + (f"; {note}" if note else ""))
    buffers: dict[str, dict] = {}
    for artifact in session.artifacts("bytecode_buffer"):
        buffers.setdefault(artifact["sha256"], artifact)
    if not buffers:
        print(NO_PROGRAM)
    for artifact in list(buffers.values())[:options.programs]:
        print(f"bytecode artifact {artifact['artifact_id']}: {artifact['byte_size']} bytes")
        shown = artifact["byte_size"] if table else 200
        text = session.content("captured bytecode", artifact["artifact_id"], "hex", artifact["byte_size"], shown)
        if text is None:
            continue
        code = bytes.fromhex(text)
        if table is None:
            print("  " + code.hex(" ") + (" ..." if len(code) < artifact["byte_size"] else ""))
            continue
        listing, stopped = bytecode.disassemble(code, table)
        print("\n".join(listing) + (f"\n  STOPPED: {stopped}" if stopped else ""))
    if len(buffers) > options.programs:
        session.miss(f"{len(buffers) - options.programs} more programs", "raise --programs")


NO_PROGRAM = """no program bytes saved. To find them:
  1. `recipe`, then a new session with guest_adapter set to it. It handles one shape only: one byte read
     at a counter kept in the frame.
  2. Otherwise follow the value the dispatcher chooses by back to where it is loaded: get_wasm_pseudocode
     and get_wasm_value_flow of the dispatcher.
  3. The words may come from a script (search_artifact_text), a response body (get_artifacts
     kind=response_body) or memory the machine fills as it runs.
  They may be encrypted with run-time state, so the captured words need not be what the handlers see."""

HOOK = """(() => { if (window.__vmre) return 'already';
 const log = window.__vmre = [], canvas = CanvasRenderingContext2D.prototype, measure = canvas.measureText;
 canvas.measureText = function (text) {
   const result = measure.call(this, text); log.push(['measureText', text, this.font, result.width]); return result; };
 for (const key of Object.getOwnPropertyNames(Navigator.prototype)) {
   const own = Object.getOwnPropertyDescriptor(Navigator.prototype, key);
   if (!own.get || !own.configurable) continue;
   Object.defineProperty(Navigator.prototype, key, {...own, get() {
     const value = own.get.call(this); log.push(['navigator', key, String(value)]); return value; }}); }
 return 'ready'; })()"""


def inputs(session: Session, options: Options) -> None:
    """Reloads the page once and lists the browser properties it reads. Runs code in the page.

    What the Console returns is page data, not evidence, and the page can notice the wrapped
    properties. No cookie, token or form value is read."""
    needed = {"get_native_console", "native_console_action"}
    if not needed <= session.client.tools:
        raise Failed("this permission level cannot use the page's Console; it needs --permission full")
    # Asked first: at a level that withholds the result the page would be reloaded for nothing.
    if not session.client.call("get_session_context")["mcp_admission"]["content_reads"]:
        raise Failed("this permission level withholds what the Console returns; it needs --permission full")
    if not options.confirm_page_code:
        raise Failed("this reloads the page and runs code in it; pass --confirm-page-code when that is authorized")
    call = session.client.call

    def tops() -> tuple[dict, dict]:
        listing = call("get_native_console")
        return listing, {target["id"]: target for target in listing.get("targets", []) if target["frame"] == "top"}
    listing, before = tops()
    if len(before) != 1:
        raise Failed("open exactly one page in the session first")
    old, origin = next((key, target["origin"]) for key, target in before.items())
    session.check_origin(origin)

    def act(**body) -> dict:
        return call("native_console_action", body=body)

    def connect(listing: dict, target: str) -> str:
        return act(action="connect_live", binding_id=listing["binding_id"], target_id=target,
                   confirm_live=True)["session_id"]
    console = connect(listing, old)
    try:
        act(action="evaluate", session_id=console, target_id=old, source="setTimeout(() => location.reload(), 0)")
    finally:
        act(action="stop", session_id=console)
    deadline = time.monotonic() + 15
    while True:
        listing, now = tops()
        for key, target in now.items():
            if key not in before:
                session.check_origin(target["origin"])      # it may have gone somewhere else
        fresh = next((key for key, target in now.items() if key not in before and target["origin"] == origin), None)
        if fresh:
            break
        if time.monotonic() > deadline:
            raise Failed("the page did not reload within 15 seconds")
        time.sleep(0.05)
    console = connect(listing, fresh)
    try:
        act(action="evaluate", session_id=console, target_id=fresh, source=HOOK)
        time.sleep(options.seconds)
        answer = act(action="evaluate", session_id=console, target_id=fresh,
                     source="(() => { const all = window.__vmre.map((row) => JSON.stringify(row)); const seen = {};"
                            " for (const row of all) seen[row] = (seen[row] || 0) + 1; return JSON.stringify(seen); })()")
    finally:
        act(action="stop", session_id=console)
    if not isinstance(answer.get("text"), str):
        session.miss("the values", "this permission level omits what the Console returns")
        return
    if answer.get("truncated"):
        raise Failed("the page read more values than one Console answer holds; lower --seconds")
    counts = json.loads(answer["text"])
    print(f"{sum(counts.values())} reads, {len(counts)} different, first use first")
    print("a read before the properties were wrapped is not in this list")
    for text, count in counts.items():
        print(f"  x{count} {text}"[:300])


def builds(session: Session, options: Options) -> None:
    """Which captured modules are builds of one another, and what names would move between them."""
    modules = list(session.modules().values())
    noted = {}
    for artifact in modules:
        page = session.read("saved names", "get_wasm_annotations", artifact_id=artifact["artifact_id"], limit=1)
        noted[artifact["artifact_id"]] = page["counts"] if page else {}
        counts = noted[artifact["artifact_id"]]
        print(f"artifact {artifact['artifact_id']}: {artifact['byte_size']} bytes, "
              f"{counts.get('named', '?')} named, {counts.get('commented', '?')} commented")
    if not modules:
        print("no Wasm module was captured")
        return
    if len(modules) < 2:
        print("one module only, so there is no other build to compare with")
        return
    old = max(modules, key=lambda artifact: noted[artifact["artifact_id"]].get("named", 0))
    for new in modules:
        if new is old:
            continue
        pair = {"artifact_id": old["artifact_id"], "compare_artifact_id": new["artifact_id"]}
        name = f"{pair['artifact_id']} -> {pair['compare_artifact_id']}"
        report = session.read(f"the comparison {name}", "get_wasm_module_diff", **pair, row_limit=1)
        if not report:
            continue
        if report["status"] != "complete":
            session.miss(f"part of the comparison {name}", "a limit stopped it")
        statuses = Counter(report["summary"]["statuses"])
        print(f"{name}: " + ", ".join(f"{count} {status}" for status, count in statuses.items() if count))
        if report["summary"]["matched"] * 2 < report["a"]["defined_functions"]:
            print("  fewer than half match, so these are probably different programs")
            continue
        result = session.read(f"the names that would move {name}", "wasm_annotation_action",
                              body={"action": "carry_wasm_annotations", **pair, "dry_run": not options.carry})
        if result:
            skipped = Counter({reason: count for reason, count in result["skipped"].items()})
            print(("  copied: " if options.carry else "  would copy: ") + json.dumps(result["copied"])
                  + (f"; left out: {dict(skipped)}" if skipped else ""))


def handlers(session: Session, options: Options) -> None:
    """Every table slot or br_table arm of one dispatcher, how often it was chosen, and its code."""
    found = machine.sites(session)
    if not found:
        raise Failed(_none(session))
    site = _chosen(found, options)[0]
    dispatch.handlers(session, site, found, options.out or _default(site, "handlers"), options.rows)


def trace(session: Session, options: Options) -> None:
    """Slot and function of every choice, in order, with each place where one is missing."""
    found = machine.sites(session)
    if not found:
        raise Failed(_none(session))
    site = _chosen(found, options)[0]
    dispatch.trace(session, site, found, options.out or _default(site, "trace"), options.steps)


def _default(site: machine.Site, verb: str) -> Path:
    return ROOT / "build/vmre" / f"{site.sha256[:12]}-f{site.function}-{verb}.txt"


VERBS = {"scan": scan, "recipe": recipe, "program": program, "inputs": inputs, "builds": builds,
         "handlers": handlers, "trace": trace}


def run(session: Session, verb: str, options: Options) -> None:
    try:
        session.check_scope()
        VERBS[verb](session, options)
    except Refused as error:
        raise Failed(str(error)) from error
