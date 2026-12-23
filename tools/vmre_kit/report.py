"""What the kit prints and writes about one interpreter. What is printed is short; long text goes to a file."""

from __future__ import annotations

from collections import Counter
from pathlib import Path

from . import bytecode, dispatch, programs, rerun, scripts
from .machine import Site
from .machines import Handler, Machine, Step
from .place import ENOUGH, different
from .session import Session
from .wasmcode import ranges


def build(session: Session, site: Site, found: list[Site], limit: int, code: bool = True) -> Machine:
    return (dispatch if site.kind == "wasm" else scripts).build(session, site, found, limit, code)


def write(path: Path, lines: list[str]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("\n".join(lines) + "\n", encoding="utf-8", errors="replace")


def _origin(site: Site) -> str:
    return f"{site.label} of {'script ' if site.kind == 'js' else ''}artifact {site.artifact or '(not stored)'}"


def numbers(values: list) -> str:
    return ranges(values) if all(isinstance(value, int) and value >= 0 for value in values) else ", ".join(map(str, values))


def _number(handler: Handler) -> str:
    """What the choice was made with, when only its handler is known."""
    return numbers(handler.opcodes) + "/other" * handler.others


def _row(handler: Handler, machine: Machine, never: str) -> str:
    slots = "/".join(map(str, handler.slots)) if machine.unit != "arms" else numbers(handler.slots)
    parts = []
    if machine.site.kind == "wasm":
        parts.append(f"slot {slots or ('?' if machine.unit != 'arms' else 'any other')}")
    if handler.opcodes and handler.opcodes != handler.slots:
        parts.append(f"opcode {numbers(handler.opcodes)}")
    count = f"{handler.count}x" if handler.count else never
    if len(handler.split) > 1 and handler.count:
        count += " (" + ", ".join(f"slot {slot}: {times}" for slot, times in sorted(handler.split.items()) if times) + ")"
    return " | ".join([*parts, handler.what, count])


def handlers(session: Session, machine: Machine, path: Path, shown: int) -> None:
    """One row for each handler, with its code and then the code of what they call, in a file."""
    site, holes = machine.site, machine.holes
    if holes:
        session.miss("some choices", holes)
    if machine.unplaced:
        session.miss("what some choices ran", machine.unplaced)
    never = "not known to be chosen" if machine.unplaced else "never chosen" if holes is None else \
        "not sampled" if site.stream is None else "not seen so far"
    rows = [_row(handler, machine, never) for handler in machine.handlers]
    if machine.empty:
        rows.append(f"slot {'/'.join(map(str, machine.empty))} | no function"
                    + (f" | chosen {machine.chosen_empty}x" if machine.chosen_empty else ""))
    ran = sum(1 for handler in machine.handlers if handler.count)
    head = (f"{_origin(site)}, from {site.source}: {len(machine.handlers)} {machine.unit}, {ran} chosen, "
            f"{len(machine.handlers) - ran} {never}"
            + (f", {len(machine.empty)} slots without a function" if machine.unit == "handler functions" and site.kind == "wasm" else ""))
    text, readable = [head, *([machine.selected] if machine.selected else []), *rows], False
    users: dict[object, list[str]] = {}
    for handler in machine.handlers:
        for helper in handler.calls:
            users.setdefault(helper, []).append(_short(handler, machine))
        if handler.code is None and not handler.note:
            continue
        readable = readable or handler.code is not None
        text.append(f"\n== {_section(handler, machine)} ==")
        if handler.calls:
            text.append("calls: " + ", ".join(machine.helpers[helper].what if helper in machine.helpers else str(helper)
                                              for helper in handler.calls))
        if handler.note:
            text.append(handler.note if handler.code is not None or site.kind == "js" else f"not read: {handler.note}")
        text += [handler.code] if handler.code else []
    if machine.shared:
        text.append("\n---- code that several handlers go on in ----")
        for title, code in machine.shared:
            text += [f"\n== {title} ==", code]
    if any(helper.code or helper.note for helper in machine.helpers.values()):
        text.append("\n---- functions that handlers call ----")
        for key, helper in machine.helpers.items():
            called = f"called by {', '.join(users[key])}" if key in users else "called by the shared code"
            text += [f"\n== {helper.what} ==", called, helper.code if helper.code is not None else f"not read: {helper.note}"]
    write(path, text)
    print(head)
    if machine.selected:
        print("  " + machine.selected)
    busiest = sorted(zip(machine.handlers, rows), key=lambda pair: -pair[0].count)
    for _, row in busiest[:shown]:
        print("  " + row)
    if len(busiest) > shown:
        print(f"  the busiest {shown} of {len(busiest)}; every one is in the file")
    if machine.helpers:
        print(f"  {len(machine.helpers)} functions that the handlers call, each with the handlers that call it")
    print(f"  {len(rows)} rows" + (" and their code" if readable else ", without code") + f" in {path}")


def _short(handler: Handler, machine: Machine) -> str:
    if handler.opcodes and len(handler.opcodes) < 6:
        return f"opcode {numbers(handler.opcodes)}"
    return handler.title if machine.unit == "arms" else handler.what.split(", line ")[0]


def _section(handler: Handler, machine: Machine) -> str:
    if machine.site.kind == "wasm":
        title = handler.title if machine.unit != "arms" else f"{handler.title}: {handler.what.split(', calls ')[0]}"
        return title + (f", opcode {numbers(handler.opcodes)}" if handler.opcodes and handler.opcodes != handler.slots else "")
    return (f"opcode {numbers(handler.opcodes)}: " if handler.opcodes else "") + handler.what


def trace(session: Session, machine: Machine, path: Path, limit: int) -> None:
    """Every choice in order, one a line, with each place where one is missing."""
    site, lines, total = machine.site, [], 0
    names = {handler.key: handler for handler in machine.handlers}
    # Where the slot is not the number that stands in the program, both are shown.
    both = site.kind == "wasm" and any(handler.opcodes and handler.opcodes != handler.slots for handler in machine.handlers)
    for run in machine.runs:
        lines += [f"# {run.title}"] if run.title else []
        for step in run.steps:
            if not isinstance(step, Step):
                lines.append("# " + step)
                continue
            total += 1
            handler = names.get(step.key)
            if site.kind == "wasm":
                slot = step.slot if step.slot is not None else "/".join(map(str, handler.slots)) if handler else ""
                name = f"f{step.key}" if isinstance(step.key, int) and machine.unit == "handler functions" else str(step.key)
                number = f"\t{numbers(handler.opcodes) if handler and handler.opcodes else '-'}" if both else ""
                lines.append(f"{'-' if slot == '' else slot}{number}\t{'-' if machine.unit == 'slots' else name}"
                             + (f"\tthread {step.thread}" if step.thread is not None else ""))
            else:
                number = step.slot if step.slot is not None else _number(handler) if handler and handler.opcodes else "-"
                lines.append(f"{number}\t{step.key}")
    if machine.holes:
        session.miss("some of the order", machine.holes)
    if machine.unplaced:
        session.miss("what some choices ran", machine.unplaced)
    verdict = f"NOT the whole order: {machine.holes}" if machine.holes else \
        f"every choice is here, but {machine.unplaced}" if machine.unplaced else \
        "the whole order: no sample was lost, refused or gapped" if site.stream is None else "the whole recorded order"
    head = f"{_origin(site)}: {total} choices from {site.source}; {verdict}"
    columns = ("slot<tab>opcode" if both else "slot") if site.kind == "wasm" else "opcode"
    write(path, [f"# {head}", f"# {columns}<tab>{machine.unit.rstrip('s')}", *lines])
    print(head)
    print("  first: " + " ".join(line.replace('\t', ':') for line in lines if not line.startswith('#'))[:300])
    print(f"  in {path}")


def program(session: Session, machine: Machine, path: Path, characters: int, table: list | None = None) -> bool:
    """The program with its operands where it was captured, and the order folded into loops. Whether it was found, or
    what to do about it was printed.

    `table` names opcodes, as `bytecode.opcode_table` reads them."""
    site = machine.site
    found = programs.find(session, machine)
    text = [f"{_origin(site)}, from {site.source}", *([machine.selected] if machine.selected else [])]
    short = _words(machine, table)
    folded = []
    for run in machine.runs:
        steps = [str(short.get(step.key, step.key)) if isinstance(step, Step) else f"({step})" for step in run.steps]
        folded.append((run, " ".join(bytecode.fold(steps))))
    print(f"{_origin(site)}: {found.steps} steps in {len(machine.runs)} runs, from {site.source}, "
          + ("NOT all of them" if machine.holes else "all of them"))
    if machine.holes:
        session.miss("some of the order", machine.holes)
    if machine.unplaced:
        session.miss("what some choices ran", machine.unplaced)
    counts = {short.get(key, key): count for key, count in machine.counted().items()}
    print("  most used: " + ", ".join(f"{name} x{count}" for name, count in sorted(counts.items(), key=lambda one: -one[1])[:8]))
    for run, steps in folded:
        text += [f"\n---- the order{f' of {run.title}' if run.title else ''}, folded ----", steps]
    if machine.runs:
        _cut(folded[0][1], characters, path)
        if len(machine.runs) > 1:
            same = all(run.steps == machine.runs[0].steps for run in machine.runs)
            print("  every run is the same" if same else "  the runs differ; each is in the file")
    if not found.fits:
        slots = [f"{handler.what}={numbers(handler.slots)}" for handler in machine.handlers
                 if handler.count and handler.slots and machine.unit == "handler functions"]
        if slots:
            text += ["", "table slots: " + "; ".join(slots)]
            _cut("table slots: " + "; ".join(slots), characters, path)
        advised = _unplaced(session, machine, found)
        write(path, text)
        print(f"  in {path}")
        return advised
    shown: set = set()
    for index, first, fit in found.fits:
        part = (fit.buffer.source, tuple(fit.positions))
        if part in shown:
            continue            # the same program ran in another thread
        shown.add(part)
        lines, notes = programs.listing(machine, fit)
        head = [f"the program is {fit.buffer.source}",
                f"  steps {first + fit.first + 1} to {first + fit.end} of {len(machine.runs[index].steps)} stand at "
                f"{len(set(fit.positions))} instructions; they foretell the order by {fit.bits:.0f} bits, where a chance fit stays under {ENOUGH}",
                "  which number selects which handler " + ("was found by this, not read in the code" if fit.learned
                                                            else "is what the code says")]
        if fit.jumps:
            head.append(f"  a jump goes to {fit.jumps}" + (f", or to {fit.jumps.rival}; nothing here tells them apart" if fit.jumps.rival else ""))
        text += ["", *head, "  position, opcode, handler, operands, where it went, how often", *lines, *(f"  {note}" for note in notes)]
        print("\n".join([*head, *(f"  {note}" for note in notes)]))
        _cut("\n".join(lines), characters, path)
    before, after = programs.unplaced(machine, found)
    for run, first, last in before:
        line = (f"  steps {first} to {last}{f' of {run.title}' if len(machine.runs) > 1 else ''} are another program, which ran before "
                "this one: no captured numbers give their order. The order is above; what the numbers were is not known")
        text.append(line)
        print(line)
    if after:
        lost = sum(isinstance(step, Step) for run, first, last in after for step in run.steps[first - 1:last])
        session.miss(f"where {lost} of {found.steps} steps stand in the program",
                     "the captured numbers do not go on giving the order at step " + ", ".join(str(first) for _, first, _ in after))
    for source in dict.fromkeys(fit.buffer.source for _, _, fit in found.fits if fit.buffer.is_bytes):
        rows = programs.outside([fit for _, _, fit in found.fits if fit.buffer.source == source])
        if rows:
            text += [f"\n---- {source}: bytes outside the instructions above, such as constants, names or code after the last one that ran ----", *rows]
            print(f"  {source} also holds bytes outside these instructions, such as constants, names or code after the last one that ran; "
                  "they are in the file")
    write(path, text)
    print(f"  in {path}")
    return True


def ran_again(session: Session, machine: Machine, how: rerun.Reads, inputs: rerun.Inputs, path: Path, characters: int) -> None:
    """One offline run of the module: whether it is the recorded one, and the program with the words the handlers saw."""
    result = rerun.run(session, machine, how, inputs)
    same, verdict = rerun.compared(machine, result.steps)
    ending = f"{result.outcome['status'].replace('_', ' ')}: {result.outcome['message']}"
    head = [f"{_origin(machine.site)}, run again offline: {len(result.steps)} choices; {ending}", f"  {verdict}",
            f"  the counter stands at [{how.counter}]; {', '.join(f'f{one}' for one in how.functions)} puts each word at [{how.word}], "
            f"from the words at {how.base}"]
    if result.results:
        head.append("  it returned " + ", ".join(f"{one['type']} {one['value']}" for one in result.results))
    lines, notes = rerun.listing(machine, how, result.steps, rerun.program_length(session, how, inputs))
    write(path, [*head, *(f"  {note}" for note in notes), "  position, slot, handler, the words it read, where it went, how often", *lines])
    print("\n".join([*head, *(f"  {note}" for note in notes)]))
    _cut("\n".join(lines), characters, path)
    print(f"  in {path}; the run is {result.run_id}")
    if not result.whole:
        session.miss("the end of the run", "the backend keeps no more rows of one run")
    if result.outcome["status"] != "returned":
        session.miss("the rest of the run", ending)
    if same is None:
        session.miss("whether the page made this run", "no whole order was kept to compare it with"
                     + (f": {machine.holes}" if machine.holes else "") + "; use complete_recording")
    elif not same:
        session.miss("the run that the page made", "this is another one, as said above")


def _words(machine: Machine, table: list | None) -> dict:
    """One word for each handler. Functions of one name are told apart by their number."""
    names = {handler.key: _step_name(handler, machine, table).replace(" ", "_") for handler in machine.handlers}
    times = Counter(names.values())
    return {handler.key: names[handler.key] if times[names[handler.key]] == 1 or machine.unit != "handler functions"
            or machine.site.kind != "wasm" else handler.what.split(" ")[0] for handler in machine.handlers}


def _step_name(handler: Handler, machine: Machine, table: list | None) -> str:
    numbers_of = handler.opcodes or handler.slots
    if table and numbers_of and (handler.opcodes or machine.site.entries == len(table)) and numbers_of[0] < len(table):
        return table[numbers_of[0]][0]
    if machine.site.kind == "wasm" and machine.unit == "handler functions":
        return handler.what.split(" ", 1)[-1]
    if handler.opcodes:
        return f"op{'/'.join(map(str, handler.opcodes[:3]))}" + "/other" * handler.others
    return handler.what.rsplit(", line ", 1)[0].strip("`").replace(" ", "_") if machine.site.kind == "js" else \
        f"slot{'/'.join(map(str, handler.slots[:3])) or '?'}"


def _cut(text: str, characters: int, path: Path) -> None:
    print("  " + text[:characters].replace("\n", "\n  ")
          + (f"\n  ... ({len(text)} characters; the whole is in {path.name}, or raise --characters)" if len(text) > characters else ""))


def _unplaced(session: Session, machine: Machine, found: programs.Program) -> bool:
    """Why there are no operands. Whether it also said what to do."""
    site = machine.site
    how = rerun.reads(session, machine) if site.kind == "wasm" else None
    if how:
        session.miss("the program's operands", f"the machine makes each word as it runs: f{how.functions[0]} puts it at [{how.word}], "
                     f"from the words at {how.base}. `rerun` below shows them")
        print(f"next: `rerun --function {site.function} --at {site.offset} --confirm-offline-execution --words {how.base}=ARTIFACT:LINE:COLUMN` "
              "runs the module once more offline and prints the program\n"
              "  give it what the page put in memory, as its script says: --write ADDRESS=VALUE for a number, --text ADDRESS=TEXT")
        _named("a script lists", programs.listed(session))
        return True
    count, bits = max((different([step.key for step in run.steps if isinstance(step, Step)]) for run in machine.runs),
                      key=lambda one: one[1], default=(0, 0))
    if machine.view is None:
        why = machine.unread or "the code of the interpreter was not read"
    elif not found.tried:
        why = "no captured numbers were there to try: no saved buffer, number list or encoded text"
    elif bits < 2 * ENOUGH:
        why = f"the order takes only {count} different steps, too few to tell which captured numbers it came from"
    else:
        why = f"none of {len(found.tried)} captured buffers, number lists and texts gives this order"
    session.miss("the program's operands", why)
    if site.kind != "js":
        return False
    print("next: the handlers' code, which `handlers` writes, shows which variable holds the program and how it is filled;\n"
          "  search_artifact_text finds where a script fills it. Numbers that a script works out as it runs are in no capture")
    _named("tried", found.tried)
    return True


def _named(what: str, sources: list[str]) -> None:
    """Where captured numbers stand, for the reader to look at."""
    for source in sources[:8]:
        print(f"  {what} {source}")
    if len(sources) > 8:
        print(f"  and {len(sources) - 8} more")
