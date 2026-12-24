"""Lays a recorded handler order over captured numbers, to find where each step's instruction stands.

A recording holds the order of the handlers and no value, so it does not say where in the program each step was.
The program's bytes are often captured too. This looks for the one walk through them that gives that order:
the same number always selects the same handler, an instruction goes on at the next one, and everything else is a
jump. Each step the bytes foretell is evidence, and each jump, start or length that has to be assumed costs some,
both in bits. A walk that explains too little is no answer, so a buffer that is not the program gives none.

Nothing here knows any machine, and nothing runs."""

from __future__ import annotations

from bisect import bisect_right
from collections import Counter, defaultdict
from dataclasses import dataclass, field, replace
from heapq import nlargest
from itertools import product
import math
from typing import NamedTuple

BEAM = 100          # walks followed at once
WORTH = 40          # bits a walk may be behind the best before it is given up
FLOOR = -40         # bits below which no walk is followed
ENOUGH = 32         # bits a walk must explain to be an answer: a chance fit is then one in four billion
AGAIN = 0.5         # bits of evidence in a step that goes the way an earlier one went
RULE = 4            # bits it costs to assume one of the jump rules
LONGEST = 16        # instructions of a fixed length up to this many units are tried
WIDTHS = ((4, "big"), (4, "little"), (2, "big"), (2, "little"), (1, "big"))


@dataclass
class Buffer:
    """Captured units that may hold a program, and where they came from."""

    source: str
    values: list            # one number for each unit: a byte, or an element of a number array
    is_bytes: bool = True


@dataclass(frozen=True)
class View:
    """How an opcode is read from a unit: `mask` of it, with instructions a multiple of `stride` units long."""

    mask: int | None = None
    stride: int = 1

    def opcode(self, value: int) -> int:
        return value if self.mask is None else value & self.mask


@dataclass
class Fit:
    """One stretch of the order with the position of every step."""

    buffer: Buffer
    view: View
    first: int              # the step it begins with
    positions: list         # of each step, from there on
    bits: float
    lengths: dict           # handler to ("fixed", n) or ("counted", offset, width, order)
    opcodes: dict           # opcode value to handler
    edges: dict             # position to the positions that followed it
    learned: bool = False   # the opcodes come from this fit, not from the code
    jumps: Jumps | None = None
    reads: dict = field(default_factory=dict)       # handler to Reads, where its calls say what it reads
    layouts: dict = field(default_factory=dict)     # handler to the widths of its operands in order, where that is known

    @property
    def end(self) -> int:
        return self.first + len(self.positions)


@dataclass
class _Walk:
    rank: float             # what the walk explains less what it assumes, to tell walks over the same steps apart
    bits: float             # the same as evidence: a loop's second round proves less than its first
    stack: tuple            # the position in each frame that is still open
    opcodes: dict           # what this walk learned: opcode value to handler, and back
    bound: dict
    lengths: dict
    edges: dict
    first: int
    trail: tuple | None     # (position, the trail before)
    mark: int = 0           # stands for everything assumed so far, to tell equal walks


def _frames(depths: list[int]) -> list[tuple[int, bool]]:
    """For each step how many frames ended before it, and whether it begins one."""
    out, stack = [], []
    for depth in depths:
        ended = 0
        while stack and stack[-1] > depth:
            stack.pop()
            ended += 1
        begins = not stack or stack[-1] < depth
        if begins:
            stack.append(depth)
        out.append((ended, begins))
    return out


def _after(values: list, position: int, length: tuple) -> int | None:
    """Where the next instruction is, if this one has that length."""
    if length[0] == "fixed":
        return position + length[1]
    _, offset, width, order = length
    unit = values[position + offset:position + offset + width]
    return position + offset + width + int.from_bytes(bytes(unit), order) if len(unit) == width else None


def _lengths(buffer: Buffer, view: View) -> list[tuple]:
    fixed = [("fixed", view.stride * count) for count in range(1, LONGEST + 1)]
    counted = [("counted", offset, width, order) for offset in (1, 2, 3, 4) for width, order in WIDTHS]
    return fixed + (counted if buffer.is_bytes and view.stride == 1 else [])


def walk(order: list, depths: list[int], buffer: Buffer, view: View, known: dict | None = None,
         sizes: dict | None = None, keys: frozenset = frozenset()) -> Fit | None:
    """The best walk through one buffer.

    `known` maps opcode values to handlers. The walk may then begin at any step, so a program that ran after
    another one is found too. Without it opcodes are learned, and `sizes` must say how long most instructions are."""
    values = buffer.values
    opcodes = [view.opcode(value) for value in values]
    by_value = defaultdict(list)
    for position, value in enumerate(opcodes):
        by_value[value].append(position)
    accepted = defaultdict(list)
    for value, handler in (known or {}).items():
        accepted[handler] += by_value.get(value, [])
    worth = {handler: 0.1 - math.log2(count / len(order)) for handler, count in Counter(order).items()}
    lengths = _lengths(buffer, view)
    length_costs = [2 + math.log2(1 + index) for index in range(len(lengths))]
    anywhere = math.log2(max(len(values), 2)) + 1       # the cost of a place nothing foretold
    late = math.log2(len(order)) if order else 0
    frames = _frames(depths)

    def fits(one: _Walk, position: int, handler: object) -> bool | None:
        """True when the bytes foretell the handler, None when they only allow it, False when they do not."""
        if not 0 <= position < len(opcodes):
            return False
        held = (one.opcodes if known is None else known).get(opcodes[position])
        if held is not None:
            return held == handler
        return None if known is None and handler not in one.bound else False

    def places(one: _Walk, handler: object) -> list[int]:
        if known is not None:
            return accepted.get(handler, [])
        if handler in one.bound:
            return by_value[one.bound[handler]]
        return [position for position, value in enumerate(opcodes) if value not in one.opcodes]

    def moved(rank: float, bits: float, one: _Walk, stack: tuple, before: int | None, position: int, handler: object,
              length: tuple | None, last: object) -> _Walk:
        bound, held, sized, edges, mark = one.bound, one.opcodes, one.lengths, one.edges, one.mark
        value = opcodes[position]
        if known is None and value not in held:
            held, bound = {**held, value: handler}, {**bound, handler: value}
            mark ^= hash(("bind", value, handler))
        if length is not None:
            sized = {**sized, last: length}
            mark ^= hash(("length", last, length))
        if before is not None and position not in edges.get(before, ()):
            edges = {**edges, before: (*edges.get(before, ()), position)}
            mark ^= hash(("edge", before, position))
        return _Walk(rank, bits, (*stack, position), held, bound, sized, edges, one.first, (position, one.trail), mark)

    walks: list[_Walk] = []
    leaders: list[_Walk] = []       # the walks of the step where the best one was best
    for step, handler in enumerate(order):
        ended, begins = frames[step]
        reward = worth[handler]
        options: list[tuple] = []       # the arguments of `moved`
        jumping = []
        for one in walks:
            stack = one.stack[:len(one.stack) - ended] if ended else one.stack
            if begins or not stack:
                jumping.append((one, stack, None, ()))
                continue
            position, stack = stack[-1], stack[:-1]
            tried, ways = set(), one.edges.get(position, ())
            for target in ways:
                tried.add(target)
                if fits(one, target, handler):
                    options.append((one.rank + reward - math.log2(len(ways)), one.bits + AGAIN,
                                    one, stack, position, target, handler, None, None))
            last = (one.opcodes if known is None else known)[opcodes[position]]
            held = one.lengths.get(last)
            for length, cost in [(held, 0.0)] if held else zip(lengths, length_costs):
                target = _after(values, position, length)
                if target is None or target in tried or (match := fits(one, target, handler)) is False:
                    continue
                gain = (reward if match else 0) - cost
                options.append((one.rank + gain, one.bits + gain, one, stack, position, target, handler,
                                None if held else length, last))
                if held:
                    tried.add(target)
            jumping.append((one, stack, position, tried))
        limit = max(max((option[0] for option in options), default=-math.inf) - WORTH, FLOOR)
        for one, stack, position, tried in jumping:
            if one.rank - anywhere + reward < limit:
                continue
            for target in places(one, handler):
                if target not in tried:
                    gain = (reward if fits(one, target, handler) else 0) - anywhere
                    options.append((one.rank + gain, one.bits + gain, one, stack, position, target, handler, None, None))
        if step == 0 or known is not None:
            blank = _Walk(0, 0, (), {}, {}, dict(sizes or {}), {}, step, None)
            for target in places(blank, handler):
                bits = -(anywhere if target else 0) - (late if step else 0)
                options.append((bits, bits, blank, (), None, target, handler, None, None))
        following: dict[tuple, _Walk] = {}
        for option in nlargest(2 * BEAM, options, key=lambda option: option[0]):
            if option[0] >= limit:
                one = moved(*option)
                following.setdefault((one.stack, one.mark), one)
        walks = list(following.values())[:BEAM]         # the best first, as nlargest gave them
        if not walks and known is None:
            break
        if walks and (not leaders or walks[0].bits >= leaders[0].bits):
            leaders = walks
    best = None
    for one in leaders:
        positions, trail = [], one.trail
        while trail:
            positions.append(trail[0])
            trail = trail[1]
        found = Fit(buffer, view, one.first, positions[::-1], one.bits, one.lengths,
                    one.opcodes if known is None else dict(known), one.edges, known is None)
        found.jumps = jumps(found, keys)
        if found.jumps:         # a rule foretells the jumps, after the one that a key was read from
            found.bits += anywhere * (found.jumps.seen - bool(found.jumps.key)) - RULE
        found.bits -= anywhere * _overlaps(found)
        if best is None or found.bits > best.bits:
            best = found
    return best if best and best.bits >= ENOUGH else None


def _overlaps(found: Fit) -> int:
    """How many instructions reach over the start of another. Such a length is a jump that was taken for one."""
    starts = sorted(found.edges.keys() | set(found.positions))
    out = 0
    for position, following in zip(starts, starts[1:]):
        length = found.lengths.get(found.opcodes[found.view.opcode(found.buffer.values[position])])
        after = _after(found.buffer.values, position, length) if length else None
        out += after is not None and after > following
    return out


# Lengths from calls

def _readers(calls: dict) -> list[dict]:
    """Every way to say which called functions read operands, as the length of each handler's instruction.

    A machine written in JavaScript often reads its program through a function: one call for one unit, another for
    a whole number, another for a text with its length in front. `calls` maps a handler to how often it ran and how
    often it called each function. A handler that does not call a reader the same number of times each run gets no length."""
    callers = Counter(callee for _, called in calls.values() for callee in called)
    shared = [callee for callee, count in callers.items() if count >= 2]
    counted = [None, *((callee, width, order) for callee in callers for width, order in WIDTHS)]
    wide = [None, *((callee, width) for callee in callers for width in (2, 4, 8))]
    out = {}
    for unit, whole, text in product(shared, wide, counted):
        widths = {unit: 1}
        if whole and whole[0] != unit:
            widths[whole[0]] = whole[1]
        if text and text[0] in widths:
            continue
        sizes = {}
        for handler, (times, called) in calls.items():
            if any(called.get(callee, 0) % times for callee in (*widths, text[0] if text else None)):
                continue
            length = 1 + sum(width * called.get(callee, 0) // times for callee, width in widths.items())
            if not text or not called.get(text[0]):
                sizes[handler] = ("fixed", length)
            elif called[text[0]] == times:
                sizes[handler] = ("counted", length, text[1], text[2])
        out.setdefault(tuple(sorted(sizes.items(), key=str)), sizes)
    return list(out.values())


class Reads(NamedTuple):
    """What a handler reads after its opcode: numbers of one byte, and numbers of `width` bytes, each through a function."""

    units: int
    wide: int = 0
    width: int = 1
    unit_reader: object = None
    wide_reader: object = None


def _reads(calls: dict, lengths: dict) -> dict:
    """What each handler reads, as far as every reading of the calls that gives these lengths agrees on it.

    A length alone does not say it: five units are five numbers or one number and one of four bytes."""
    callers = Counter(callee for _, called in calls.values() for callee in called)
    sizes = {handler: (length[1], length[0] == "counted") for handler, length in lengths.items() if handler in calls}

    def way(unit: object, whole: object, width: int) -> dict | None:
        out = {}
        for handler, (times, called) in calls.items():
            units, wide = called.get(unit, 0), called.get(whole, 0) if whole is not None else 0
            size, counted = sizes.get(handler, (None, False))
            if units % times or wide % times:
                if size is not None and not counted:
                    return None
                continue
            units, wide = units // times, wide // times
            if size is not None and size != 1 + units + wide * width:
                return None
            out[handler] = Reads(units, wide, width, unit, whole) if wide else Reads(units)
        return out
    agreed: dict | None = None
    for unit in (callee for callee, count in callers.items() if count >= 2):
        for whole, width in [(None, 1), *product((one for one in callers if one != unit), (2, 4, 8))]:
            found = way(unit, whole, width)
            if found is not None:
                agreed = found if agreed is None else {
                    handler: reads for handler, reads in agreed.items() if found.get(handler) == reads}
    return agreed or {}


def _straight(order: list, depths: list[int], values: list, worth: dict, sizes: dict, position: int) -> float:
    """The bits that lengths explain from one start until the first step that has to be a jump."""
    bits, held, bound = 0.0, {}, {}
    for step, handler in enumerate(order):
        if position is None or position >= len(values) or depths[step] != depths[0]:
            break
        value = values[position]
        if value in held or handler in bound:
            if held.get(value) != handler:
                break
            bits += worth[handler]
        held[value], bound[handler] = handler, value
        if handler not in sizes:
            break
        position = _after(values, position, sizes[handler])
    return bits


def learn(order: list, depths: list[int], buffer: Buffer, calls: dict, keys: frozenset = frozenset()) -> Fit | None:
    """The best walk when the code does not say which number selects which handler, from what the handlers call."""
    ways = _readers(calls)
    if not ways:
        return None
    worth = {handler: 0.1 - math.log2(count / len(order)) for handler, count in Counter(order).items()}
    starts = range(min(LONGEST + 1, len(buffer.values)))
    tried = [(_straight(order, depths, buffer.values, worth, sizes, start), index)
             for index, sizes in enumerate(ways) for start in starts]
    best = None
    for index in dict.fromkeys(index for bits, index in nlargest(8, tried) if bits > 0):
        found = walk(order, depths, buffer, View(), None, ways[index], keys)
        if found and (best is None or found.bits > best.bits):
            best = found
    if best:
        best.bits -= math.log2(len(ways))       # the more ways were tried, the likelier one fits by chance
    return best if best and best.bits >= ENOUGH else None


# The whole order

def different(order: list) -> tuple[int, float]:
    """How many different steps an order takes, and the bits they could be worth. A loop's later rounds prove little."""
    counts = Counter(order)
    pairs = set(zip([None, *order], order))
    return len(pairs), sum(math.log2(len(order) / counts[handler]) for _, handler in pairs)


def shortened(order: list, depths: list[int], longest: int = 60) -> list[int]:
    """The steps to look at: of a loop that repeats exactly, the first two rounds and the last. The rest say nothing new."""
    kept, at = [], 0
    keys = list(zip(order, depths))
    while at < len(keys):
        size = times = 0
        for length in range(1, min(longest, (len(keys) - at) // 4) + 1):
            if keys[at + length] != keys[at]:
                continue
            count = 1
            while keys[at + count * length:at + (count + 1) * length] == keys[at:at + length]:
                count += 1
            if count >= 4 and count * length > size * times:
                size, times = length, count
        if times:
            kept += [*range(at, at + 2 * size), *range(at + (times - 1) * size, at + times * size)]
            at += size * times
        else:
            kept.append(at)
            at += 1
    return kept


def fit(order: list, depths: list[int], buffers: list[Buffer], known: dict | None = None, view: View = View(),
        calls: dict | None = None, keys: frozenset = frozenset()) -> list[Fit]:
    """The stretches of the order that captured numbers explain, in order, each by its best buffer."""
    out: list[Fit] = []
    kept = shortened(order, depths)
    pending = [(0, len(kept))]
    while pending:
        first, end = pending.pop()
        part = [order[at] for at in kept[first:end]]
        levels = [depths[at] for at in kept[first:end]]
        found = [one for buffer in buffers if part and buffer.values for one in (
            walk(part, levels, buffer, view, known, keys=keys) if known else
            learn(part, levels, buffer, calls or {}, keys),) if one]
        if not found:
            continue
        best = max(found, key=lambda one: one.bits)
        start, stop = first + best.first, first + best.end
        out.append(_whole(best, order, kept, start, stop))
        pending += [(first, start), (stop, end)]
    out.sort(key=lambda one: one.first)
    for one, end in zip(out, [*(other.first for other in out[1:]), len(order)]):
        _resume(one, order, depths, end)
        one.reads = _reads(calls or {}, one.lengths) if one.buffer.is_bytes else {}
        one.layouts = {handler: layout for handler, reads in one.reads.items() if (layout := _layout(one, handler, reads))}
    return out


def _layout(found: Fit, handler: object, reads: Reads) -> tuple | None:
    """The widths of a handler's operands in order. Between narrow and wide ones only a jump's operand says the order here."""
    if not reads.units or not reads.wide:
        return (reads.width,) * reads.wide or (1,) * reads.units
    rule = found.jumps
    at = rule.offset.get(handler) if rule and rule.width == reads.width and reads.wide == 1 else None
    return (*(1,) * (at - 1), reads.width, *(1,) * (reads.units - at + 1)) if at and at <= reads.units + 1 else None


def _whole(found: Fit, order: list, kept: list[int], start: int, stop: int) -> Fit:
    """The fit over every step, with the rounds `shortened` left out filled in from the round before them."""
    place = dict(zip(kept[start:stop], found.positions))
    first, last = kept[start], kept[stop - 1]
    positions = []
    for at in range(first, last + 1):
        if at in place:
            positions.append(place[at])
            continue
        # A left out step repeats the second round of its loop, which is the last that was kept before it.
        before = at - 1
        while before not in place:
            before -= 1
        size = next(size for size in range(1, before + 2 - first) if all(
            order[before - size + 1 + index] == order[before + 1 + index] and before - size + 1 + index in place
            for index in range(size)))
        positions.append(place[before - size + 1 + (at - before - 1) % size])
    return replace(found, first=first, positions=positions)


# Jumps

@dataclass
class Jumps:
    """How a jump's target stands in its operand, when one rule explains every jump of the program."""

    kind: str       # xor, add or relative
    key: int
    seen: int       # jumps it explains
    offset: dict    # handler to the unit of its operand
    width: int = 1
    order: str = "big"
    rival: Jumps | None = None      # another rule that explains as many, when nothing tells them apart

    def __str__(self) -> str:
        unit = "the operand" if self.width == 1 else f"the {self.width}-byte {self.order}-endian operand"
        signed = f" {'+' if self.key >= 0 else '-'} {abs(self.key)}" if self.key else ""
        return {"xor": f"{unit} XOR {self.key}" if self.key else f"{unit} itself", "add": unit + signed,
                "relative": f"the instruction's own position + {unit}{signed}"}[self.kind]

    def target(self, values: list, position: int, offset: int | None) -> int | None:
        """Where the jump at a position goes, with its operand at that offset."""
        operand = _operand(values, position + offset, self.width, self.order, self.kind == "relative") if offset else None
        if operand is None:
            return None
        return operand ^ self.key if self.kind == "xor" else operand + self.key + (position if self.kind == "relative" else 0)


def _operand(values: list, at: int, width: int, order: str, signed: bool) -> int | None:
    unit = values[at:at + width]
    if len(unit) < width:
        return None
    if any(not 0 <= value < 256 for value in unit):
        return unit[0] if width == 1 else None
    return int.from_bytes(bytes(unit), order, signed=signed)


def jumps(found: Fit, keys: frozenset = frozenset()) -> Jumps | None:
    """One rule that gives every jump's target from the units after its opcode, or None. `keys` are numbers that
    stand in the handlers' own code, so a rule with one of them is likelier than one that only fits.

    A step that went a few units on may be a jump or an instruction of that length. A rule needs a jump that is none:
    its handler went elsewhere too, or its operand names the target and whole instructions stand between them."""
    values = found.buffer.values
    if found.view.mask is not None:
        return None
    taken, ways, starts = [], defaultdict(set), sorted(found.edges.keys() | set(found.positions))
    for position, targets in found.edges.items():
        handler = found.opcodes[found.view.opcode(values[position])]
        length = found.lengths.get(handler)
        beyond = _after(values, position, length) if length else None
        # An operand lies inside its instruction, which ends before the next one that ran.
        following = bisect_right(starts, position)
        room = min(7, length[1] if length and length[0] == "fixed" else 7,
                   starts[following] - position if following < len(starts) else 7)
        ways[handler] |= {target - position for target in targets}
        taken += [(handler, position, target, room) for target in targets if target != beyond]
    jumped = {handler for handler, *_ in taken if handler in found.lengths or len(ways[handler]) > 1
              or not 0 < min(ways[handler]) <= LONGEST * found.view.stride}
    where: dict[tuple, dict] = defaultdict(lambda: defaultdict(Counter))
    for handler, position, target, room in taken:
        for width, order in WIDTHS if found.buffer.is_bytes else ((1, "big"),):
            for offset in range(1, max(room - width + 1, 1)):
                plain = _operand(values, position + offset, width, order, False)
                if plain is None:
                    continue
                signed = _operand(values, position + offset, width, order, True) if found.buffer.is_bytes else plain
                for rule in (("xor", plain ^ target), ("add", target - plain), ("relative", target - position - signed)):
                    where[(*rule, width, order)][handler][offset] += 1
    each = Counter(handler for handler, *_ in taken)
    rules = []
    for (kind, key, width, order), handlers in where.items():
        offsets = {handler: offset for handler, tried in handlers.items()
                   for offset, count in tried.most_common(1) if count == each[handler]}
        seen = sum(each[handler] for handler in offsets)
        # One jump alone fits some key of every kind. Only a plain target is believable then, or a key from the code.
        believable = seen >= 2 or not key or key in keys
        if believable and (jumped & offsets.keys() or not key and any(
                _between(found, position + offsets[handler] + width, target)
                for handler, position, target, _ in taken if handler in offsets)):
            rules.append(((seen, not key or abs(key) in keys, -abs(key), width, kind == "xor"),
                          Jumps(kind, key, seen, offsets, width, order)))
    if not rules:
        return None
    rules.sort(key=lambda rule: rule[0], reverse=True)
    best = rules[0][1]
    if best.key and abs(best.key) not in keys and len(rules) > 1 and rules[1][0][0] == best.seen:
        best.rival = rules[1][1]
    return best


def _between(found: Fit, position: int, target: int) -> bool:
    """Whether instructions of known length fill the units from a position up to a target."""
    at: int | None = position
    while at is not None and at < target:
        length = found.lengths.get(found.opcodes.get(found.view.opcode(found.buffer.values[at])))
        at = _after(found.buffer.values, at, length) if length else None
    return position < target == at


def _resume(found: Fit, order: list, depths: list[int], end: int) -> None:
    """Goes on where the walk ended, as far as the jump rule and the known lengths foretell every step."""
    values, position, rule = found.buffer.values, found.positions[-1], found.jumps

    def holds(way: int, handler: object) -> bool:
        held = found.opcodes.get(found.view.opcode(values[way]))
        return held == handler or found.learned and held is None and handler not in found.opcodes.values()
    while found.end < end and depths[found.end] == depths[found.end - 1]:
        handler = found.opcodes[found.view.opcode(values[position])]
        length = found.lengths.get(handler)
        # A handler that never jumped before may have its operand at any unit of its instruction.
        offsets = () if rule is None else [rule.offset[handler]] if handler in rule.offset else \
            range(1, length[1] - rule.width + 1) if length and length[0] == "fixed" else ()
        ways = {rule.target(values, position, offset): offset for offset in offsets}
        ways[_after(values, position, length) if length else None] = None
        targets = [way for way in ways if way is not None and 0 <= way < len(values) and holds(way, order[found.end])]
        if len(targets) != 1:
            break
        if ways[targets[0]]:
            rule.offset[handler] = ways[targets[0]]
        position = _go_on(found, order, targets[0])
    _only(found, order, depths, end)


def _go_on(found: Fit, order: list, target: int) -> int:
    """Places the next step."""
    position, opcode = found.positions[-1], found.view.opcode(found.buffer.values[target])
    if found.learned:
        found.opcodes.setdefault(opcode, order[found.end])
    if target not in found.edges.get(position, ()):
        found.edges[position] = (*found.edges.get(position, ()), target)
    found.positions.append(target)
    return target


def _only(found: Fit, order: list, depths: list[int], end: int) -> None:
    """Places the last steps where the only instructions stand that can be them, when one place in the program can."""
    rest, values = order[found.end:end], found.buffer.values
    if not rest or any(depth != depths[found.end - 1] for depth in depths[found.end:end]):
        return
    inside, ways = set(), []
    for position in set(found.positions):
        length = found.lengths.get(found.opcodes[found.view.opcode(values[position])])
        inside |= set(range(position + 1, _after(values, position, length) or 0)) if length else set()
    for start in range(len(values)):
        way: list[int] = []
        position: int | None = None if start in inside else start
        for handler in rest:
            if position is None or position >= len(values) or found.opcodes.get(found.view.opcode(values[position])) != handler:
                break
            way.append(position)
            length = found.lengths.get(handler)
            position = _after(values, position, length) if length else None
        if len(way) == len(rest):
            ways.append(way)
    for target in ways[0] if len(ways) == 1 else ():
        _go_on(found, order, target)


# The listing

@dataclass
class Line:
    """One instruction of the listing."""

    position: int
    opcode: int
    handler: object
    size: int
    count: int
    targets: list
    sure: bool = True       # False where no step showed its length, so `size` is only the most it can be


def listing(found: Fit) -> list[Line]:
    """Every instruction that ran, and between them those that did not, as far as the known lengths reach."""
    values, lengths = found.buffer.values, dict(found.lengths)
    if found.jumps:
        # A handler that always jumped showed no length. It ends with the jump's operand at the earliest.
        for handler, offset in found.jumps.offset.items():
            lengths.setdefault(handler, ("fixed", offset + found.jumps.width))
    if found.view.stride > 1:
        # Every instruction is one word. A longer way on is a word that the instruction passed over or took itself.
        lengths = dict.fromkeys(found.opcodes.values(), ("fixed", found.view.stride))
    lines: dict[int, Line] = {}

    def size(handler: object, position: int) -> int | None:
        after = _after(values, position, lengths[handler]) if handler in lengths else None
        return None if after is None else after - position
    for position, count in Counter(found.positions).items():
        opcode = found.view.opcode(values[position])
        handler = found.opcodes[opcode]
        lines[position] = Line(position, opcode, handler, size(handler, position) or 0, count,
                               list(found.edges.get(position, ())))
    starts = sorted(lines)
    longest = max((length[1] for length in lengths.values() if length[0] == "fixed"), default=found.view.stride)
    for position, following in zip(starts, [*starts[1:], len(values)]):
        if not lines[position].size:
            # Its length was never seen, because it always jumped. The next known instruction ends it at the latest.
            lines[position].size, lines[position].sure = min(following - position, longest), False
    # What lies between: decode on, and keep it only when it meets the next known instruction exactly.
    for position in starts:
        at, between = position + lines[position].size, []
        while at < len(values) and at not in lines:
            opcode = found.view.opcode(values[at])
            handler = found.opcodes.get(opcode)
            length = size(handler, at)
            if length is None:
                break
            between.append(Line(at, opcode, handler, length, 0, []))
            at += length
        if at in lines:
            lines.update({line.position: line for line in between})
    return [lines[at] for at in sorted(lines)]
