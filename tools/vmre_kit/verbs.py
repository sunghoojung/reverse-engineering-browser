"""The verbs. Each prints short text and leaves what it could not read in `session.missing`."""

from __future__ import annotations

from collections import Counter
from dataclasses import dataclass, field
import json
from pathlib import Path
import re

from . import bytecode, machine, pagereads, programs, report, rerun as offline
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
    function: str | None = None
    at: int | None = None
    out: Path | None = None
    confirm_offline_execution: bool = False
    inputs: offline.Inputs = field(default_factory=offline.Inputs)


def _stack(session: Session, row: dict) -> tuple[str, list[dict]]:
    """Who sent a request, innermost first, and the Wasm frames among them."""
    # A renderer asks and the browser's process sends, which is where the root record is. Only the first has a stack.
    sender = (row["root"] or {}).get("process_id")
    member = min(row["members"], key=lambda one: one["process_id"] == sender)
    document = session.read("a request's call stack", "get_request_stack", process_id=member["process_id"],
                            request_id=member["request_id"])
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


RECORD = """next: record every choice, then run this again. Only on a page you own or are authorized to test:
  start_live_session {"url": "...", "complete_recording": true}, cookbook recipe 34"""


REPLAY = """next: replay the recording offline, then run this again. The replay has the steps:
  python3 tools/replay-recording.py --session <session folder> --program <reb-replay> --confirm-offline-execution
  docs/product/replay-tool-v1.md says how to build the program and what it needs"""


def _next(session: Session) -> str:
    return REPLAY if session.light else RECORD


def _none(session: Session) -> str:
    if session.recorded:
        return ("the recording shows no interpreter so far; see what was not read" if session.missing
                else "the recording shows no interpreter")
    if session.samples:
        return f"none of the {session.samples} dispatch samples could be used; see what was not read"
    if session.light:
        return "the page was recorded light, which keeps no step, and no replay of it can be read"
    return ("there is nothing to judge by: " + ("what could be read holds" if session.missing else "the session holds")
            + " no recording and no dispatch samples")


# Kinds of artifact that can hold an interpreter or its program, and why.
HOLDS = (("dynamic_javascript", "code compiled from a string"), ("bytecode_buffer", "saved byte buffers"),
         ("response_body", "saved response bytes"), ("compiled_script", "scripts as V8 compiled them"),
         ("javascript", "script files"), ("wasm", "Wasm modules"))


def _looked_at(session: Session) -> None:
    """When nothing can be judged: what was read, what is not observed, and where one could be."""
    print(f"  looked at: {session.streams} recording streams, {session.samples} Wasm br_table and call_indirect samples, "
          f"{session.count('js_dispatch_observation')} JavaScript dispatch records")
    kinds: dict[str, list[dict]] = {}
    for artifact in session.everything():
        kinds.setdefault(artifact["kind"], []).append(artifact)
    for kind, why in HOLDS:
        found = kinds.get(kind, [])
        if found:
            shown = ", ".join(f"{a['artifact_id']} ({a['byte_size']} bytes)" for a in found[-4:])
            print(f"  could hold one: {len(found)} {kind}, {why}; newest artifacts {shown}")
    print(_next(session))
    places = _armable(session)
    if places:
        print("  or, for JavaScript without a recording, pass js_dispatch_sites: the text at js_dispatch_arming.file of one of these\n"
              "  workspaces of get_vm_opcode_workspace: "
              + ", ".join(f"interpreter_artifact_id {artifact} ({count} places)" for artifact, count in places[:8])
              + (f" and {len(places) - 8} more" if len(places) > 8 else ""))


def _armable(session: Session) -> list[tuple[str, int]]:
    """Scripts whose text shows where they choose a handler, so that a new session can watch those places."""
    if "get_vm_opcode_workspace" not in session.client.tools:
        return []
    try:
        workspaces = session.client.call("get_vm_opcode_workspace")["workspaces"]
    except Refused:
        return []           # it only adds a second way to go on
    return [(one["interpreter_artifact_id"], len(one["js_dispatch_arming"]["sites"])) for one in workspaces
            if (one.get("js_dispatch_arming") or {}).get("sites")]


def _sockets(session: Session, options: Options) -> None:
    """What the page said over WebSockets, which no request body has."""
    rows, looked = session.sockets()
    if not rows:
        print("no WebSocket" if looked else "WebSockets: not read" if looked is None else "WebSockets: this browser did not record them")
        return
    print(f"{len(rows)} WebSockets")
    for row in _shown(rows, options, "WebSockets"):
        one, request = row["socket"], row["root"]["request_id"]
        counts = f"{one['sent']['messages']} sent, {one['received']['messages']} received" if one else "messages not known"
        print(f"  {row['path'] or '(path not recorded)'}  {one['state'].replace('_', ' ') if one else 'not recorded'}: "
              f"{counts}; request {request}\n    from: {_stack(session, row)[0]}")
        for message in session.messages(row, 4)[0]:
            if message.get("not_stored"):
                print(f"    messages that are not stored: {message['missing']}")
                continue
            text = (message.get("preview") or {}).get("text")
            text = text[:120] if isinstance(text, str) else "(not kept, or not shown at this level)"
            print(f"    {message['direction']} {message['number']}, {message['length']} bytes: {text}")


def _built_with(session: Session, artifact: str) -> None:
    """What made a module, and what its own names begin with, which often says which interpreter it is."""
    about = session.read("what built the module", "get_wasm_identification", artifact_id=artifact, row_limit=1)
    if about is None:
        return
    functions = session.functions(artifact)
    families = Counter(match[0] for number, name in functions.names.items() if number >= functions.imported
                       and (match := re.match(r"[A-Za-z][A-Za-z0-9]*_", name)))
    often = [f"{family}* (x{times})" for family, times in families.most_common(4) if times > 2]
    tools = ", ".join(about["summary"]["toolchains"])
    print((f"  artifact {artifact} was built with {tools}" if tools else f"  nothing in artifact {artifact} says what built it")
          + (f"; names of its functions: {', '.join(often)}" if often else ""))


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
    _sockets(session, options)
    found = machine.sites(session)
    if found:
        print("interpreters, likeliest first\n  a count covers every program that ran through the function, not one program")
    else:
        print(f"{'no interpreter' if session.recorded else 'interpreters not judged'}: {_none(session)}")
        if not session.recorded:
            session.miss("whether the page runs an interpreter", _none(session))
            _looked_at(session)
    for stream, replay in session.replays.items():
        print(f"  stream {stream} was recorded light: its steps are those of replay {replay['number']} ({replay['verdict']}), "
              "not captured from the page")
    threads = Counter(site.key for site in found if site.stream)
    once = list({site.key: site for site in reversed(found)}.values())[::-1]
    for site in _shown(once, options, "interpreters"):
        names = session.names(site.artifact) if site.artifact and site.kind == "wasm" else {}
        note = f" ({names[site.function]})" if site.function in names else ""
        what = "script artifact" if site.kind == "js" else "artifact"
        print(f"  {site.label}{note} of {what} {site.artifact or '(not stored)'}: "
              f"{site.executions} steps, {site.handlers} handlers, from {site.source}{'' if site.whole else ', partial'}"
              + (", by call_indirect" if site.indirect else "")
              + (f", in {threads[site.key]} threads, the counts are of one" if threads[site.key] > 1 else "")
              + (f"; probably no interpreter: {site.aside}" if site.aside else ""))
    if found:
        first = found[0]
        if first.kind == "wasm" and first.artifact:
            _built_with(session, first.artifact)
        where = f"--function {'js:' if first.kind == 'js' else ''}{first.function} --at {first.offset}"
        if first.evidence:
            where = f"--at {first.offset}"
        print(f"next: `handlers` for what each handler does, then `program`. Both take the first of these; {where} names it")
    switch = next((site for site in found if site.kind == "wasm" and not site.indirect and not site.aside
                   and site.form != "call"), None)
    if switch:
        path = recipe_path(options, switch.sha256)
        print(f"guest_adapter: {path}" if path.is_file() else
              "no guest_adapter for this module yet: `recipe` makes one, if the program's bytes were not saved")


def recipe(session: Session, options: Options) -> None:
    """Writes the guest_adapter file that lets the next session save the program's bytes."""
    found = next(((site, how) for site in [s for s in machine.sites(session) if s.kind == "wasm" and not s.indirect][:12]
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


def _chosen(session: Session, options: Options) -> tuple[machine.Site | None, list]:
    """The candidate that `--function` and `--at` name, or the first, and all of them."""
    found = machine.sites(session)
    chosen = [site for site in found if site.is_at(options.function, options.at)]
    if found and not chosen:
        raise Failed(f"no candidate is function {options.function} at {options.at}; `scan --rows 99` lists them")
    others = {site.key: site for site in chosen[1:] if site.key != chosen[0].key}
    if options.function is not None and others:
        print(f"{chosen[0].label.split(' at ')[0]} also chooses at", ", ".join(str(site.offset) for site in others.values())
              + "; pick one with --at")
    return (chosen[0] if chosen else None), found


def _built(session: Session, options: Options, code: bool = True) -> report.Machine:
    site, found = _chosen(session, options)
    if site is None:
        raise Failed(_none(session) + ("" if session.recorded else ". `scan` says what the session holds and what to do"))
    return report.build(session, site, found, options.steps, code)


def handlers(session: Session, options: Options) -> None:
    """Every handler of one dispatcher, how often it was chosen, its code, and the code of what it calls."""
    built = _built(session, options)
    if built.site.kind == "js":
        programs.find(session, built)       # the program shows the numbers that the source does not say, or hides
    report.handlers(session, built, options.out or _default(built.site, "handlers"), options.rows)


def trace(session: Session, options: Options) -> None:
    """Every choice in order, with each place where one is missing."""
    built = _built(session, options, session.shows_content)     # an order needs no code
    if built.site.kind == "js" and session.shows_content:
        programs.find(session, built)       # as in `handlers`
    elif built.site.kind == "js":
        session.miss("the number that selected each handler", "this permission level withholds the script")
    report.trace(session, built, options.out or _default(built.site, "trace"), options.steps)


def program(session: Session, options: Options) -> None:
    """The program with its operands where its numbers were captured, and the steps folded into loops."""
    table = bytecode.opcode_table(options.opcodes) if options.opcodes else None
    site, found = _chosen(session, options)
    placed = False
    if site is None:
        session.miss("the handler order", _none(session))
        if not session.recorded:
            print(_next(session))
    else:
        built = report.build(session, site, found, options.steps)
        placed = report.program(session, built, options.out or _default(site, "program"), options.characters, table)
    saved = programs.saved_buffers(session)
    likely = [one for one in saved if not one.aside]
    if site and not likely and not placed:
        print(NO_PROGRAM)
    for one in likely[:options.programs]:
        print(f"bytecode artifact {one.artifact['artifact_id']}: {one.artifact['byte_size']} bytes")
        if one.data is None:
            continue
        if table is None:
            print("  " + one.data[:200].hex(" ") + (" ..." if len(one.data) > 200 else ""))
            continue
        listing, stopped = bytecode.disassemble(one.data, table)
        print("\n".join(listing) + (f"\n  STOPPED: {stopped}" if stopped else ""))
    aside = [f"{one.artifact['artifact_id']} ({one.artifact['byte_size']} bytes, {one.aside})" for one in saved if one.aside]
    if aside:
        print("saved buffers that are no program: " + ", ".join(aside))
    if len(likely) > options.programs:
        session.miss(f"{len(likely) - options.programs} more programs", "raise --programs")


def rerun(session: Session, options: Options) -> None:
    """Runs a Wasm machine once more, offline, to print a program that the machine decrypts as it runs."""
    if not {"run_wasm_function", "get_wasm_run_memory"} <= session.client.tools:
        raise Failed("this permission level cannot run captured code offline; it needs --permission full")
    built = _built(session, options)
    if built.site.kind != "wasm":
        raise Failed("only a Wasm module can be run again offline; `program` reads what a script holds")
    how = offline.reads(session, built)
    if how is None:
        raise Failed("this machine does not keep its counter and the word it read last at fixed places in memory, which is the "
                     "one shape `rerun` knows. Name the instructions and the memory to watch yourself: `observe` of "
                     "run_wasm_function (cookbook recipe 27)")
    if not options.confirm_offline_execution:
        raise Failed("this runs the captured module in the backend's interpreter, with no page, network or clock; pass "
                     "--confirm-offline-execution when that is authorized")
    report.ran_again(session, built, how, options.inputs, options.out or _default(built.site, "rerun"), options.characters)


NO_PROGRAM = """no program bytes saved. To find them:
  1. `recipe`, then a new session with guest_adapter set to it. It handles one shape only: one byte read
     at a counter kept in the frame.
  2. Otherwise follow the value the dispatcher chooses by back to where it is loaded: get_wasm_pseudocode
     and get_wasm_value_flow of the dispatcher.
  3. The words may come from a script (search_artifact_text), a response body (get_artifacts
     kind=response_body) or memory the machine fills as it runs.
  They may be encrypted with run-time state, so the captured words need not be what the handlers see."""

def inputs(session: Session, options: Options) -> None:
    """Reloads the page once and lists the browser properties it reads. Runs code in the page.

    What the Console returns is page data, not evidence, and the page can notice the wrapped
    properties. No cookie, token or form value is read."""
    needed = {"get_native_console", "native_console_action", "get_native_console_document_start"}
    if not needed <= session.client.tools:
        raise Failed("this permission level cannot use the page's Console; it needs --permission full")
    # Asked first: at a level that withholds the result the page would be reloaded for nothing.
    if not session.client.call("get_session_context")["mcp_admission"]["content_reads"]:
        raise Failed("this permission level withholds what the Console returns; it needs --permission full")
    if not options.confirm_page_code:
        raise Failed("this reloads the page and runs code in it; pass --confirm-page-code when that is authorized")
    listing = session.client.call("get_native_console")
    tops = [target for target in listing.get("targets", []) if target["frame"] == "top"]
    if not tops:
        raise Failed(f"the Console lists no page: {listing.get('message') or 'open one in the session first'}")
    if len(tops) > 1:
        raise Failed("several pages are open and it reloads one: " + ", ".join(str(target.get("url") or target["origin"]) for target in tops)
                     + ". Close the others first (browser_action close_tab)")
    session.check_origin(tops[0]["origin"])
    if not listing.get("document_start_supported"):
        raise Failed("this session cannot run a script before the page's own, and a later one would miss what the page reads first. "
                     "Start it without \"document_start\": false, in Brave Browser Development v0.5.1 or newer")
    try:
        pagereads.report(session, listing["binding_id"], tops[0]["id"], tops[0]["origin"], options.seconds)
    except pagereads.NotWatched as error:
        raise Failed(f"the page's reads are not known: {error}") from error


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


def _default(site: machine.Site, verb: str) -> Path:
    where = f"f{site.function}" if site.kind == "wasm" else f"js{site.function or site.offset}"
    return ROOT / "build/vmre" / f"{site.sha256[:12]}-{where}-{verb}.txt"


VERBS = {"scan": scan, "recipe": recipe, "program": program, "inputs": inputs, "builds": builds,
         "handlers": handlers, "trace": trace, "rerun": rerun}


def run(session: Session, verb: str, options: Options) -> None:
    try:
        session.check_scope()
        VERBS[verb](session, options)
    except Refused as error:
        raise Failed(str(error)) from error
