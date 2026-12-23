"""The guest program: which captured numbers it is, where each instruction stands, and its operands.

A recording has no value in it, and a program is only numbers. `place` lays one over the other. An operand is
printed only when the program's own numbers were captured, and what was not tried as a program is named."""

from __future__ import annotations

import base64
import binascii
from dataclasses import dataclass, field, replace
import re

from . import machine as sites
from . import place
from .javascript import Script, number, string
from .machines import Machine, Step
from .session import Session

SMALLEST = 4                    # numbers in a list that may be a program
MESSAGES = 20_000               # received messages of one WebSocket that are tried; the rest is named
PAGE = 65_536                   # bytes of a page of Wasm memory
ENCODED = re.compile(r"(?:[0-9a-fA-F]{2}){16,}|[A-Za-z0-9+/_-]{22,}={0,2}")


@dataclass
class Saved:
    """A captured buffer and why it is probably no program."""

    artifact: dict
    data: bytes | None = None
    aside: str = ""


@dataclass
class Program:
    """The order laid over the numbers it came from, and what was tried."""

    fits: list = field(default_factory=list)        # (index of the run, first step of the part, Fit)
    tried: list = field(default_factory=list)       # sources of the buffers
    steps: int = 0

    @property
    def placed(self) -> int:
        return sum(len(fit.positions) for _, _, fit in self.fits)


def saved_buffers(session: Session) -> list[Saved]:
    """Every saved buffer once. A whole memory, a module and a buffer of zeros are told apart and not read as a program."""
    out: dict[str, Saved] = {}
    for artifact in session.artifacts("bytecode_buffer"):
        if artifact["sha256"] in out:
            continue
        one = out[artifact["sha256"]] = Saved(artifact)
        size = artifact["byte_size"]
        if size >= PAGE and size % PAGE == 0:
            one.aside = "the size of a whole Wasm memory"
        elif size:
            text = session.content("captured bytecode", artifact["artifact_id"], "hex", size)
            one.data = bytes.fromhex(text) if text is not None else None
            one.aside = "a Wasm module" if (one.data or b"").startswith(b"\0asm") else \
                "only zeros" if one.data is not None and not any(one.data) else ""
        else:
            one.aside = "empty"
    return list(out.values())


def _decoded(text: str) -> bytes:
    """The bytes of a hexadecimal or base64 text, or none."""
    if re.fullmatch(r"(?:[0-9a-fA-F]{2})+", text):
        return bytes.fromhex(text)
    try:
        plain = text.replace("-", "+").replace("_", "/")
        return base64.b64decode(plain + "=" * (-len(plain) % 4), validate=True)
    except (binascii.Error, ValueError):
        return b""


def literals(script: Script, source: str) -> list[place.Buffer]:
    """Number lists and encoded texts that a script or a JSON document holds."""
    out = []
    for opening, closing in script.closes.items():
        inside = script.tokens[opening + 1:closing]
        if script.tokens[opening].text != "[" or len(inside) < 2 * SMALLEST - 1 \
                or not all(token.kind == "num" or token.text in (",", "-") for token in inside):
            continue
        parts = "".join(token.text for token in inside).strip(",").split(",")
        values = [None if not part.strip("-") else number(part.strip("-")) for part in parts]
        if all(isinstance(value, int) for value in values):
            line, column = script.place(script.tokens[opening].start)
            values = [-value if part.startswith("-") else value for part, value in zip(parts, values)]
            out.append(place.Buffer(f"the {len(values)} numbers at line {line} column {column} of {source}", values, False))
    for token in script.tokens:
        if token.kind != "str" or token.end - token.start < 24 or not ENCODED.fullmatch(token.text[1:-1]):
            continue
        data = _decoded(string(token.text))
        if len(data) >= SMALLEST:
            line, column = script.place(token.start)
            out.append(place.Buffer(f"the {len(data)} bytes in the text at line {line} column {column} of {source}", list(data)))
    return out


def _held(data: bytes, source: str) -> list[place.Buffer]:
    """What a response body or a message holds that may be a program."""
    try:
        readable = data.decode()
    except UnicodeDecodeError:
        return [place.Buffer(source, list(data))]
    out = literals(Script(readable), source)
    if ENCODED.fullmatch(readable.strip()):
        out.append(place.Buffer(source + ", decoded", list(_decoded(readable.strip()))))
    return out


def _received(session: Session) -> list[place.Buffer]:
    """What came to the page over a WebSocket, where no response body has it."""
    out, seen = [], set()
    for row in session.sockets()[0]:
        request = row["root"]["request_id"]
        messages, whole = session.messages(row, MESSAGES, direction="received", min_size=SMALLEST)
        if not whole:
            session.miss(f"messages of WebSocket {request} after its first {len(messages)}",
                         "they were not tried as a program")
        for message in messages:
            data = session.message(row, message)
            if data is not None and data not in seen:
                seen.add(data)
                out += _held(data, f"message {message['number']} received over WebSocket {request}")
    return out


def _sources(session: Session, machine: Machine):
    """Groups of captured numbers that may be the program, the likeliest first."""
    yield [place.Buffer(f"artifact {one.artifact['artifact_id']}, a saved buffer of {len(one.data)} bytes", list(one.data))
           for one in saved_buffers(session) if one.data and not one.aside]
    scripts = sorted(session.scripts(), key=lambda one: one["sha256"] != machine.site.sha256)
    yield [buffer for artifact in scripts if (script := session.script(artifact["sha256"]))
           for buffer in literals(script, f"script artifact {artifact['artifact_id']}")]
    bodies, seen = [], set()
    for artifact in session.artifacts("response_body"):
        if artifact["sha256"] in seen or artifact["byte_size"] < SMALLEST:
            continue
        seen.add(artifact["sha256"])
        text = session.content("the response bodies", artifact["artifact_id"], "hex", artifact["byte_size"])
        if text is None:
            break
        bodies += _held(bytes.fromhex(text), f"response body artifact {artifact['artifact_id']}")
    yield bodies
    yield _received(session)


def listed(session: Session) -> list[str]:
    """Every number list and encoded text of the page's scripts, by where it stands."""
    return [buffer.source for artifact in session.scripts() if (script := session.script(artifact["sha256"]))
            for buffer in literals(script, f"script artifact {artifact['artifact_id']}")]


def _as_units(buffer: place.Buffer, machine: Machine) -> place.Buffer:
    """The same numbers in the units the machine reads."""
    if machine.words == 1 or not buffer.is_bytes:
        return buffer
    size = machine.words
    data = bytes(buffer.values)
    values = [int.from_bytes(data[at:at + size], "little") for at in range(0, len(data) - size + 1, size)]
    return replace(buffer, source=f"{buffer.source}, as {size}-byte words", values=values, is_bytes=False)


def _parts(steps: list) -> list[tuple[int, list[Step]]]:
    """The stretches of an order with nothing missing in them."""
    out: list[tuple[int, list[Step]]] = [(0, [])]
    for at, step in enumerate(steps):
        if isinstance(step, Step):
            out[-1][1].append(step)
        else:
            out.append((at + 1, []))
    return [(first, part) for first, part in out if part]


def find(session: Session, machine: Machine) -> Program:
    """Lays every run over the captured numbers. Gives the handlers the opcode numbers that this shows."""
    out = Program(steps=sum(isinstance(step, Step) for run in machine.runs for step in run.steps))
    if machine.view is None or not out.steps:
        return out
    parts = [(index, first, part) for index, run in enumerate(machine.runs) for first, part in _parts(run.steps)]
    known = {value: key for value, key in machine.known.items() if isinstance(value, int)}
    done: dict[tuple, list] = {}        # the same order in another thread is the same program
    tried: list[place.Buffer] = []
    for group in _sources(session, machine):
        tried += [_as_units(buffer, machine) for buffer in group]
        found = []
        for index, first, part in parts:
            order, depths = [step.key for step in part], [step.depth for step in part]
            key = (tuple(order), tuple(depths), len(tried))
            if key not in done:
                done[key] = _fit(order, depths, tried, known, machine)
            found += [(index, first, fit) for fit in done[key]]
        if sum(len(fit.positions) for _, _, fit in found) > out.placed:
            out.fits = found
        if out.placed * 10 >= out.steps * 9:
            break
    out.tried = [buffer.source for buffer in tried]
    if known and any(fit.learned for _, _, fit in out.fits):
        # The source's own numbers gave no program and others did, so what stands beside a handler there is no opcode.
        machine.known = {}
        for handler in machine.handlers:
            handler.opcodes = []
    for _, _, fit in out.fits:
        stands = {fit.view.opcode(fit.buffer.values[position]) for position in fit.positions}
        for value, key in fit.opcodes.items():
            handler = machine.handler(key)
            if handler and value not in handler.opcodes and (key != machine.rest or value in stands):
                handler.opcodes = sorted([*handler.opcodes, value])
    _order(session, machine, [fit for _, _, fit in out.fits])
    return out


def _order(session: Session, machine: Machine, fits: list) -> None:
    """Asks the recording in which order a handler reads its operands, where some are wide and nothing else says it."""
    orders: dict = {}
    for fit in fits:
        for handler, reads in fit.reads.items():
            if handler in fit.layouts or handler not in machine.began or handler not in fit.opcodes.values():
                continue
            if (handler, reads) not in orders:
                orders[handler, reads] = sites.call_order(
                    session, *machine.began[handler], {reads.unit_reader: reads.units, reads.wide_reader: reads.wide})
            if orders[handler, reads]:
                fit.layouts[handler] = tuple(reads.width if one == reads.wide_reader else 1 for one in orders[handler, reads])


def unplaced(machine: Machine, found: Program) -> tuple[list, list]:
    """The stretches of steps that no fit covers, as `(run, first, last)`: those before a program that was found, which
    are another program, and those after one, where the program was lost."""
    before, after = [], []
    for index, run in enumerate(machine.runs):
        at, fits = 0, sorted((first + fit.first, first + fit.end) for where, first, fit in found.fits if where == index)
        for start, end in fits:
            if start > at:
                before.append((run, at + 1, start))
            at = end
        if at < len(run.steps):
            after.append((run, at + 1, len(run.steps)))

    def steps(parts: list) -> list:         # a mark of a gap is no step
        return [part for part in parts if any(isinstance(step, Step) for step in part[0].steps[part[1] - 1:part[2]])]
    return steps(before), steps(after)


def _fit(order: list, depths: list, buffers: list, known: dict, machine: Machine) -> list[place.Fit]:
    if known:
        if machine.rest is not None:
            known = {**{value: machine.rest for one in buffers for value in one.values}, **known}
        views = {True: machine.view, False: replace(machine.view, stride=1)}
        found = [fit for is_bytes, view in views.items()
                 for fit in place.fit(order, depths, [one for one in buffers if one.is_bytes is is_bytes], known, view,
                                      keys=machine.constants)]
        best = max((True, False), key=lambda kind: sum(len(fit.positions) for fit in found if fit.buffer.is_bytes is kind))
        found = [fit for fit in found if fit.buffer.is_bytes is best]
        if found or not machine.calls:
            return found
    return place.fit(order, depths, buffers, calls=machine.calls, keys=machine.constants) if machine.calls else []


# Text

def _operands(fit: place.Fit, line: place.Line, fields: list | None) -> str:
    values = fit.buffer.values
    if fit.view.stride > 1 and fit.buffer.is_bytes:
        word = int.from_bytes(bytes(values[line.position:line.position + fit.view.stride]), "little")
        return f"0x{word:0{2 * fit.view.stride}x}" + _bits(word, fields)
    if fit.view.mask is not None:
        return f"0x{values[line.position]:08x}" + _bits(values[line.position], fields)
    units = values[line.position + 1:line.position + line.size]
    length, rule = fit.lengths.get(line.handler), fit.jumps
    if not line.sure:
        return " ".join([PERHAPS, *map(str, units)]) if units else ""
    if not fit.buffer.is_bytes:
        out = " ".join(map(str, units))
        if rule and rule.kind == "xor" and rule.key and units:
            out += f"  (XOR {rule.key}: {' '.join(str(unit ^ rule.key) for unit in units)})"
        return out
    if length and length[0] == "counted" and len(units) >= length[1] + length[2] - 1:
        before = length[1] - 1
        text = bytes(units[before + length[2]:])
        return " ".join(filter(None, [_numbers(fit, line, units[:before]), f"length {len(text)}", _readable(text)]))
    return _numbers(fit, line, units)


BYTES = "bytes"         # stands before operands that are known only as bytes
PERHAPS = "perhaps"     # stands before what follows an instruction whose length no step showed


def _numbers(fit: place.Fit, line: place.Line, units: list) -> str:
    """The operands as the handler reads them. Where that is not known they are bytes, and are said to be."""
    layout, rule, at = fit.layouts.get(line.handler), fit.jumps, 0
    jump = rule.offset.get(line.handler) if rule else None
    if sum(layout or ()) != len(units):
        if not jump or jump + rule.width - 1 > len(units):
            return _bytes(units)
        end = jump - 1 + rule.width         # the operand that says where it goes is known, and nothing beside it
        return " ".join(filter(None, [_bytes(units[:jump - 1]), _number(fit, units[jump - 1:end], True), _bytes(units[end:])]))
    out = []
    for width in layout or ():
        out.append(_number(fit, units[at:at + width], jump == at + 1 and rule.width == width))
        at += width
    return " ".join(out)


def _bytes(units: list) -> str:
    return " ".join([*([BYTES] if len(units) > 1 else []), *map(str, units)])


def _number(fit: place.Fit, units: list, jump: bool) -> str:
    """One operand. The order of its bytes is known when a jump or a length has the same width."""
    width, rule = len(units), fit.jumps
    orders = {rule.order} if rule and rule.width == width else {
        one[3] for one in fit.lengths.values() if one[0] == "counted" and one[2] == width}
    if width == 1:
        return str(units[0])
    if len(orders) != 1:
        return _bytes(units)
    whole = int.from_bytes(bytes(units), *orders)
    signed = whole - (1 << 8 * width) if whole >> (8 * width - 1) else whole
    if jump:
        return str(signed if rule.kind == "relative" else whole)
    return str(whole) if signed == whole else f"{whole} (signed {signed})"


def _bits(word: int, fields: list | None) -> str:
    return "".join(f"  bits {low}-{low + count - 1}: {(word >> low) & ((1 << count) - 1)}"
                   + (f" (- {bias} = {((word >> low) & ((1 << count) - 1)) - bias})" if bias else "")
                   for low, count, bias in fields or [])


def _readable(data: bytes) -> str:
    try:
        return repr(data.decode())
    except UnicodeDecodeError:
        return data.hex(" ")


def listing(machine: Machine, fit: place.Fit) -> tuple[list[str], list[str]]:
    """The program as text, and what the captured numbers hold that the listing does not explain."""
    lines, out, unseen, dark, unsure, open_ended = place.listing(fit), [], [], [], False, False
    names = {handler.key: handler.title if machine.unit == "arms" else handler.what.split(", line ")[0]
             for handler in machine.handlers}
    expected = lines[0].position
    for line in lines:
        if line.position > expected:
            dark.append((expected, line.position - 1))
        expected = max(expected, line.position + line.size)
        beyond = line.position + line.size
        ways = [target for target in line.targets if target != beyond]
        rule = fit.jumps
        if rule and line.handler in rule.offset:
            target = rule.target(fit.buffer.values, line.position, rule.offset[line.handler])
            ways = list(dict.fromkeys([*ways, *([target] if target is not None else [])]))
        goes = f"  -> {' or '.join(map(str, ways))}" if ways else ""
        goes += f" or {beyond}" if ways and beyond in line.targets else ""
        operands = _operands(fit, line, machine.fields.get(line.handler))
        unsure = unsure or BYTES in operands.split("length ")[0]        # a text comes after its length
        open_ended = open_ended or operands.startswith(PERHAPS)
        out.append(f"{line.position:6d}  {line.opcode:4d}  {str(names.get(line.handler, line.handler))}  "
                   f"{operands}".rstrip() + goes + (f"  x{line.count}" if line.count else "  never chosen"))
        if not line.count:
            if unseen and unseen[-1][1] + 1 == line.position:
                unseen[-1][1] = beyond - 1
            else:
                unseen.append([line.position, beyond - 1])
    notes = []
    if unsure:
        notes.append(f"`{BYTES}` stands before operands whose widths are not known: the numbers after it are single bytes, "
                     "and the handler's code says which of them belong together")
    if open_ended:
        notes.append(f"`{PERHAPS}` stands before the numbers after an instruction from which the program never went straight on: "
                     "how long it is was not seen, so they may be no part of it")
    if unseen:
        notes.append("never chosen: " + ", ".join(f"{first}-{last}" for first, last in unseen))
    if dark:
        notes.append("between instructions and not decoded: " + ", ".join(f"{first}-{last}" for first, last in dark))
    before, after = lines[0].position, len(fit.buffer.values) - expected
    if before or after:
        notes.append(f"outside these instructions: {before} units before them and {after} after them"
                     + (", where more of the program may stand that did not run" if after else ""))
    return out, notes


def outside(fits: list[place.Fit]) -> list[str]:
    """The bytes of one buffer outside the listed instructions: constants, names, and code past the last one that ran."""
    values, covered = fits[0].buffer.values, set()
    for fit in fits:
        for line in place.listing(fit):
            covered.update(range(line.position, line.position + line.size))
    out, at = [], 0
    while at < len(values):
        if at in covered:
            at += 1
            continue
        end = at
        while end < len(values) and end not in covered and end - at < 16:
            end += 1
        data = bytes(values[at:end])
        out.append(f"{at:6d}  {data.hex(' '):47s}  " + "".join(chr(byte) if 32 <= byte < 127 else "." for byte in data))
        at = end
    return out
