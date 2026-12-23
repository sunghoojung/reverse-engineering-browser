"""The arms of a `br_table` in one function's readable code, and which number in the program selects each.

An arm is a piece of the function, not a function: the code after the end of the block that its case leaves.
What the table is given is often not the program's own number: compiled code subtracts the lowest case, or looks
the number up in a table of the module's data first. This reads both from the code. It never runs the module."""

from __future__ import annotations

from dataclasses import dataclass
import re

from .session import Row, Session
from .wasmbytes import Module, Segment, Unread

DEPTH = re.compile(r"^\s*(?:\[depth \d+\] )?")
# A case with very many numbers is cut, so the numbers come from the br_table itself.
CASE = re.compile(r"(?:case ([\d, -]+?)(?:, \.\.\. \(\+\d+ cases?\))?|default): (.*)")
OPENED = re.compile(r"(\w+)(?: x\d+)? L(\d+)(?:\.\.L(\d+))?\b")
JUMPS = re.compile(r"\bL(\d+)\b")
LEAVES = ("br L", "return", "unreachable", "throw", "rethrow")
DEFAULT = -1
WIDE = 1 << 16          # numbers tried when nothing bounds the program's number


def numbers(text: str) -> list[int]:
    """`0, 2-3, 23` as numbers."""
    out = []
    for part in text.split(","):
        first, _, last = part.strip().partition("-")
        out += range(int(first), int(last or first) + 1)
    return out


def ranges(values: list[int]) -> str:
    """Numbers as `0, 2-3, 23`."""
    out: list[list[int]] = []
    for value in sorted(set(values)):
        if out and out[-1][1] == value - 1:
            out[-1][1] = value
        else:
            out.append([value, value])
    return ", ".join(str(first) if first == last else f"{first}-{last}" for first, last in out)


@dataclass
class Piece:
    """Code from one place until it leaves or runs into the code of another label."""

    label: int | None
    at: int                 # the module offset it begins at
    end: int
    text: str
    calls: list             # functions it names, in order of first use
    next: list              # labels it goes on at


@dataclass
class Arm:
    """What one or more cases of the table run."""

    slots: list             # what the table is given; DEFAULT for every other number
    piece: Piece | None     # None when the case leaves without code of its own
    leaves: str = ""        # how, then


@dataclass
class Switch:
    arms: list
    shared: dict            # label to Piece: code that arms jump to and no case selects
    outside: set            # labels beyond the loop, and the loop itself: the next step, or the end
    tested: str             # the expression the table is given


def _plain(row: Row) -> str:
    return DEPTH.sub("", row.text)


def called(rows: list[Row]) -> list[int]:
    """The functions some rows call, each once."""
    return list(dict.fromkeys(function for row in rows for function in row.calls))


class _Labels:
    """Where the code after each label begins, and which of them are loops."""

    def __init__(self, rows: list[Row]):
        self.after: dict[int, int] = {}         # label to the row after its end
        self.closes: dict[int, int | None] = {}     # row of an end to its label
        self.opened: dict[int, int] = {}        # label to the row that opens it
        self.loops: list[tuple[int, int, int]] = []     # (label, first row, last row)
        stack: list[tuple[int | None, str, int]] = []
        for at, row in enumerate(rows):
            if row.kind == "open":
                match = OPENED.match(_plain(row))
                if not match:
                    stack.append((None, "", at))
                    continue
                for label in range(int(match[2]), int(match[3] or match[2]) + 1):
                    self.opened[label] = at
                    stack.append((label, match[1], at))
            elif row.kind == "close" and stack:
                label, kind, opened = stack.pop()
                self.closes[at] = label
                if label is not None and kind == "loop":
                    self.loops.append((label, opened, at))
                elif label is not None:
                    self.after[label] = at + 1


def _piece(rows: list[Row], labels: _Labels, start: int, label: int | None) -> Piece:
    lines, inside, nested, onward, at = [], [], 0, [], start
    while at < len(rows):
        row, text = rows[at], _plain(rows[at])
        if row.kind in ("close", "middle") and not nested:
            # It runs into what follows the block it stands in.
            onward = [labels.closes[at]] if labels.closes.get(at) is not None else []
            lines += [f"(goes on at L{onward[0]})"] if onward else []
            break
        nested -= row.kind == "close"
        lines.append("  " * (nested - (row.kind == "middle")) + text)
        inside.append(row)
        nested += row.kind == "open"
        at += 1
        if not nested and text.startswith(LEAVES):
            break
    code = "\n".join(lines)
    return Piece(label, rows[start - 1].end, rows[at - 1].end if at > start else rows[start - 1].end, code, called(inside),
                 list(dict.fromkeys([*map(int, JUMPS.findall(code)), *onward])))


def switch(rows: list[Row], offset: int, module: Module) -> Switch | None:
    """The `br_table` at a module offset, with the code of every arm. Raises `Unread` when its bytes cannot be read."""
    first = next((at for at, row in enumerate(rows) if row.kind == "case" and row.first == offset), None)
    if not first:
        return None
    labels, by_target, order, depths = _Labels(rows), {}, [], module.branches(offset)
    at = first
    while rows[at].kind == "case":
        match = CASE.fullmatch(_plain(rows[at]).strip())
        if not match:
            return None
        # Slots that branch equally deep share a target.
        depth = depths[numbers(match[1])[0]] if match[1] else depths[-1]
        if match[2] not in by_target:
            order.append(match[2])
            by_target[match[2]] = [slot for slot, one in enumerate(depths[:-1]) if one == depth]
        by_target[match[2]] += [] if match[1] else [DEFAULT]
        at += 1
    arms = []
    for target in order:
        jump = re.fullmatch(r"br L(\d+)", target)
        label = int(jump[1]) if jump else None
        start = labels.after.get(label) if jump else None
        arms.append(Arm(by_target[target], None if start is None else _piece(rows, labels, start, label), target))
    inner = max(((label, opened, closed) for label, opened, closed in labels.loops if opened < first < closed),
                key=lambda loop: loop[1], default=(None, -1, len(rows)))
    known = {arm.piece.label for arm in arms if arm.piece}
    shared: dict[int, Piece] = {}
    outside: set[int] = set()
    waiting = [label for arm in arms if arm.piece for label in arm.piece.next]
    while waiting:
        label = waiting.pop()
        if label in known or label in shared or label in outside:
            continue
        # A label that no piece can reach from outside is a block or a loop inside the piece itself.
        if label not in labels.after or labels.opened[label] < inner[1]:
            outside |= {label} if labels.opened.get(label, -1) <= inner[1] else set()
            continue
        if labels.opened[label] > first:
            continue
        shared[label] = _piece(rows, labels, labels.after[label], label)
        waiting += shared[label].next
    return Switch(arms, shared, outside, choice(rows, offset)[1])


# The program's number

class Unknown(Exception):
    """The code does not say."""


class Memory:
    """What a module's own data puts in memory before anything runs. The rest of a new memory is zero."""

    def __init__(self, session: Session, artifact: str):
        self.module = session.module(artifact)
        self.parts: list[Segment] | None = None
        self.unknown = ""       # why not everything that the module puts in memory is known

    def _segments(self) -> list[Segment]:
        if self.parts is None:
            try:
                every = self.module.data()
            except Unread as error:
                every, self.unknown = [], str(error)
            self.parts = [part for part in every if part.address is not None]
            if len(self.parts) < len(every):
                self.unknown = "the page decides where some of the module's data goes"
        return self.parts

    def holds(self, address: int) -> bool:
        return any(part.address <= address < part.address + part.size for part in self._segments())

    def load(self, address: int, width: int) -> int:
        out = bytearray(width)
        for start, size, place in self._segments():
            first, end = max(start, address), min(start + size, address + width)
            if first < end:
                try:
                    out[first - address:end - address] = self.module.read(place + first - start, place + end - start)
                except Unread as error:
                    self.unknown = str(error)
                    raise Unknown from error
        return int.from_bytes(out, "little")


TOKEN = re.compile(r"\s*(0x[0-9a-f]+|\d+|[A-Za-z_]\w*(?:\.\w+)*|<<|>>>|>>|[-+*&|^()=,]|%u|/u)")
LOADS = {"i32.load": 4, "i32.load8_u": 1, "i32.load16_u": 2, "i64.load8_u": 1, "i64.load16_u": 2, "i64.load32_u": 4}
OPERATORS = {"+": lambda a, b: a + b, "-": lambda a, b: a - b, "*": lambda a, b: a * b, "&": lambda a, b: a & b,
             "|": lambda a, b: a | b, "^": lambda a, b: a ^ b, "<<": lambda a, b: a << (b & 31), ">>>": lambda a, b: a >> (b & 31),
             "%u": lambda a, b: a % b if b else 0, "/u": lambda a, b: a // b if b else 0}


class _Reader:
    """Readable code of one expression as nested tuples. Stops at what it does not know."""

    def __init__(self, text: str):
        self.text, self.at = text, 0

    def _peek(self) -> str | None:
        match = TOKEN.match(self.text, self.at)
        return match[1] if match else None

    def _next(self) -> str:
        match = TOKEN.match(self.text, self.at)
        if not match:
            raise Unknown
        self.at = match.end()
        return match[1]

    def expression(self) -> tuple:
        left = self._value()
        while (symbol := self._peek()) in OPERATORS:
            self._next()
            left = ("op", symbol, left, self._value())
        return left

    def _value(self) -> tuple:
        token = self._next()
        if token == "(":
            inner = self.expression()
            if self._next() != ")":
                raise Unknown
            return inner
        if token == "-" and (self._peek() or "").isdigit():
            return ("number", -int(self._next()))
        if token[0].isdigit():
            return ("number", int(token, 0))
        if self._peek() == "=":
            self._next()
            return ("set", token, self.expression())
        if self._peek() != "(":
            return ("name", token)
        self._next()
        inside, offset = self.expression(), 0
        if self._peek() == ",":
            self._next()
            if self._next() != "offset":
                raise Unknown
            offset = int(self._next(), 0)
        if self._next() != ")" or token not in LOADS:
            raise Unknown
        return ("load", LOADS[token], inside, offset)


def expression(text: str) -> tuple:
    """One readable expression as nested tuples: ("load", bytes, address, offset), ("op", symbol, left, right) and so on."""
    return _Reader(text).expression()


@dataclass
class Field:
    """The program's number: bits of a unit that the code loads, and the slot each value leads to."""

    width: int              # bytes loaded
    shift: int
    mask: int
    slots: dict             # number to slot
    names: set              # variables that hold the loaded unit
    table: bool             # it went through a table in the module's data


def _resolved(rows: list[Row], at: int, tree: tuple, depth: int = 0) -> tuple:
    """The tree with each variable replaced by the last thing it was given, where the code before says so."""
    if tree[0] == "name" and depth < 12:
        pattern = re.compile(rf"(?<![\w.]){re.escape(tree[1])} = (?!=)")
        crossed = False
        for before in range(at - 1, -1, -1):
            found = list(pattern.finditer(rows[before].text))
            if found:
                # After a label the value may have come another way, unless this is the only place that gives one.
                if crossed and sum(len(pattern.findall(row.text)) for row in rows) > 1:
                    return tree
                try:
                    value = _Reader(rows[before].text[found[-1].end():]).expression()
                except Unknown:
                    return tree
                return ("set", tree[1], _resolved(rows, before, value, depth + 1))
            crossed = crossed or rows[before].kind in ("close", "middle") or rows[before].text.lstrip().startswith("loop")
        return tree
    return tuple(_resolved(rows, at, part, depth) if isinstance(part, tuple) else part for part in tree)


def loads(tree: tuple, above: tuple = ()) -> list[tuple[tuple, tuple]]:
    """Every load with the nodes around it, the innermost first."""
    out = []
    for part in tree:
        if isinstance(part, tuple):
            out += loads(part, (*above, tree))
    return out + ([(tree, above)] if tree[0] == "load" else [])


def _bits(load: tuple, above: tuple) -> tuple[int, int] | None:
    """The shift and mask that are applied to a loaded unit before anything else, or None when nothing bounds it."""
    shift, inner = 0, load
    for node in reversed(above):
        if node[0] == "set":
            inner = node
            continue
        if node[0] == "op" and node[2] is inner and node[3][0] == "number":
            if node[1] == ">>>":
                shift, inner = shift + node[3][1], node
                continue
            if node[1] == "&" and (node[3][1] & (node[3][1] + 1)) == 0:
                return shift, node[3][1]
        break
    whole = (1 << 8 * load[1]) - 1
    return (shift, whole >> shift) if whole >> shift < WIDE else None


def choice(rows: list[Row], offset: int) -> tuple[int, str]:
    """The line of a `br_table` or `call_indirect`, and the expression that chooses."""
    for at, row in enumerate(rows):
        if row.kind == "case" and row.first == offset:
            text = _plain(rows[at - 1])
            return at - 1, text[text.index("switch (") + 8:text.rindex(")")] if "switch (" in text else ""
        if row.first <= offset < row.end and "call_indirect(index " in row.text:
            return at, row.text.split("call_indirect(index ", 1)[1].split(", type ")[0]
    return 0, ""


def chosen(rows: list[Row], offset: int) -> tuple:
    """The expression that a `br_table` or `call_indirect` chooses by, with every variable followed back."""
    at, tested = choice(rows, offset)
    try:
        return _resolved(rows, at, expression(tested))
    except Unknown:
        return ("name", tested)


def opcode_field(rows: list[Row], offset: int, selected: set, memory: Memory) -> Field | str:
    """Which bits of the program select the slot of the `br_table` or `call_indirect` at an offset, and how, or why
    that is not known. `selected` are the slots that lead somewhere."""
    tree = chosen(rows, offset)
    why = "how the program's number becomes the choice could not be followed in the code"

    def value(node: tuple, unit: tuple, given: int, looked_up: list) -> int:
        if node is unit:
            return given
        if node[0] == "number":
            return node[1]
        if node[0] == "set":
            return value(node[2], unit, given, looked_up)
        if node[0] == "op":
            return OPERATORS[node[1]](value(node[2], unit, given, looked_up), value(node[3], unit, given, looked_up)) & 0xFFFFFFFF
        if node[0] == "load" and any(node is one for one in looked_up):
            return memory.load((value(node[2], unit, given, looked_up) + node[3]) & 0xFFFFFFFF, node[1])
        raise Unknown
    for load, above in loads(tree):
        bits = _bits(load, above)
        looked_up = [node for node in above if node[0] == "load"]
        if bits is None and looked_up:
            continue        # an address, or a unit that nothing bounds, cannot be tried out
        shift, mask = bits or (0, 0xFFFFFFFF)
        try:
            slots = {number: value(tree, load, number << shift, looked_up) for number in range(min(mask + 1, WIDE))}
            tables = [value(node[2], load, number << shift, looked_up) + node[3] for node in looked_up for number in slots]
        except Unknown:
            why = f"the module's data could not be read: {memory.unknown}" if memory.unknown else why
            continue
        if tables and not any(map(memory.holds, tables)):
            return (f"the program's number goes through a table at {min(tables)}, which the module's own data does not "
                    + (f"show: {memory.unknown}" if memory.unknown else "hold, so the page makes it as it runs"))
        if tables and memory.unknown:
            return f"the program's number goes through a table in the module's data, and not all of that is known: {memory.unknown}"
        names = set()
        for node in reversed(above):
            if node[0] != "set":
                break
            names.add(node[1])
        return Field(load[1], shift, mask, {number: slot if slot in selected else DEFAULT for number, slot in slots.items()},
                     names, bool(looked_up))
    return why


def operands(text: str, names: set) -> list[tuple[int, int, int]]:
    """The bit fields a piece of code takes from the program's unit: `(lowest bit, how many, what is subtracted)`."""
    out = set()
    for name in names:
        # Compilers reuse a variable, so after the line that gives it something else it is not the unit any more.
        given = re.search(rf"(?<![\w.]){re.escape(name)} = (?!=)[^\n]*", text)
        text = text[:given.end()] if given else text
        shifted = rf"(?<!\w){re.escape(name)} >>> (\d+)"
        for match in re.finditer(rf"\({shifted}\) & (\d+)", text):
            out.add(_field(int(match[1]), int(match[2])))
        for match in re.finditer(rf"\({shifted}\)(?! &)(?: - (\d+))?|{shifted}(?!\d|\) &)", text):
            shift = int(match[1] or match[3])
            out.add((shift, 32 - shift, int(match[2] or 0)))
        for match in re.finditer(rf"(?<!\w){re.escape(name)} & (\d+)", text):
            out.add(_field(0, int(match[1])))
    return sorted(part for part in out if part[1])


def _field(shift: int, mask: int) -> tuple[int, int, int]:
    low = (mask & -mask).bit_length() - 1 if mask else 0
    return shift + low, (mask >> low).bit_length(), 0
