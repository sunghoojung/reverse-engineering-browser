"""Reads one handler's readable code into a claim, and says what a claim predicts.

`Reader` stands where a model's reading of the code would stand: it follows the
lines `get_wasm_pseudocode` returned and knows only what the lead wrote down.
`predict` is the reviewer's own evaluation of a claim's words. The two share no
code path, so a wrong claim is caught by running the handler, not by agreement.

A claim's `does:` line uses these words, separated by `; `:

    words N            operand words read after the opcode; k is the first
    pop N              values taken from the stack; s1 was on top, s2 below it
    push E             E pushed, in order
    mem[E] = F         F written at an address outside the stack; mem[E] in an expression reads one
    jump E             the program goes on at address E
    if E jump F else next
    call MODULE.NAME   a call of the page
    stop               the machine's stop flag set

Every operation has its own parentheses, as in `((s1 ^ 7) * 9)`. The operators
are those of the readable code: `<`, `/`, `%` and `>>` are signed, `<u`, `/u`,
`%u` and `>>>` are not. A name in a claim says the same with `_s` or `_u`.
"""

from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass, field
import re

WORD = 0xFFFF_FFFF


class Undefined(Exception):
    """The claimed effect has no value in this state: a division by zero, which the machine traps on."""


def _signed(value: int) -> int:
    return value - (1 << 32) if value >= 1 << 31 else value


def _divide(left: int, right: int) -> int:
    """Signed, rounded toward zero, with the two traps of i32.div_s."""
    if right == 0 or (left, right) == (1 << 31, WORD):
        raise Undefined("no quotient")
    size = abs(_signed(left)) // abs(_signed(right))
    return size if (left ^ right) < 1 << 31 else -size


def _remainder(left: int, right: int) -> int:
    if right == 0:
        raise Undefined("no remainder")
    size = abs(_signed(left)) % abs(_signed(right))
    return size if left < 1 << 31 else -size


def _unsigned(operation):
    def apply(left: int, right: int) -> int:
        if right == 0:
            raise Undefined("a division by zero")
        return operation(left, right)
    return apply


# The readable code's operator, the word for it in a name, and what it gives.
OPERATORS = {
    "+": ("add", lambda a, b: a + b), "-": ("sub", lambda a, b: a - b), "*": ("mul", lambda a, b: a * b),
    "/": ("div_s", _divide), "/u": ("div_u", _unsigned(lambda a, b: a // b)),
    "%": ("rem_s", _remainder), "%u": ("rem_u", _unsigned(lambda a, b: a % b)),
    "&": ("and", lambda a, b: a & b), "|": ("or", lambda a, b: a | b), "^": ("xor", lambda a, b: a ^ b),
    "<<": ("shl", lambda a, b: a << (b & 31)), ">>": ("shr_s", lambda a, b: _signed(a) >> (b & 31)),
    ">>>": ("shr_u", lambda a, b: a >> (b & 31)), "==": ("eq", lambda a, b: a == b), "!=": ("ne", lambda a, b: a != b),
    "<": ("lt_s", lambda a, b: _signed(a) < _signed(b)), "<u": ("lt_u", lambda a, b: a < b),
    ">": ("gt_s", lambda a, b: _signed(a) > _signed(b)), ">u": ("gt_u", lambda a, b: a > b),
    "<=": ("le_s", lambda a, b: _signed(a) <= _signed(b)), "<=u": ("le_u", lambda a, b: a <= b),
    ">=": ("ge_s", lambda a, b: _signed(a) >= _signed(b)), ">=u": ("ge_u", lambda a, b: a >= b),
}
_SIGNS = "|".join(re.escape(sign) for sign in sorted(OPERATORS, key=len, reverse=True))
TOKEN = re.compile(rf"\s*(i32\.load|\d+|t\d+|offset|{_SIGNS}|[(),])")
WORDS = re.compile(rf"\s*(\d+|k|s\d+|mem|{_SIGNS}|[()\[\]])")


class Unclear(Exception):
    """The code holds something this reader has no words for. A model would keep reading; it says so."""


class Reader:
    """`machine` holds the addresses the dispatcher's note gives: pc, sp and stop.

    `code_of(function)` returns readable code and `names` maps names in it to functions."""

    def __init__(self, machine: dict[str, int], code_of, names: dict[str, int]):
        self.machine, self.code_of, self.names = machine, code_of, names

    def claim(self, function: int, helper: bool = False) -> str:
        """The `does:` line of one handler, or of a helper, whose registers are its result."""
        pc, sp = self.machine["pc"], self.machine["sp"]
        self.cells: dict[int, tuple] = {pc: ("pc", 0), sp: ("sp", 0)}
        self.stack: dict[int, str] = {}
        self.lowest, self.effects = 0, []
        self._follow(function, 0)
        kind, value = self.cells[pc]
        if kind == "value":
            self.effects.append(f"jump {value}")
        out = [f"words {value // 4}"] if kind == "pc" and value else []
        if self.lowest:
            out.append(f"pop {-self.lowest // 4}")
        out += [f"push {self.stack[at]}" for at in range(self.lowest, self.cells[sp][1], 4)]
        if helper:
            out += [f"mem[{at}] = {self._text(value)}" for at, value in self.cells.items() if at not in (pc, sp)]
        return "; ".join(out + self.effects) or "nothing"

    def _follow(self, function: int, depth: int) -> None:
        if depth > 4:
            raise Unclear("calls nest too deep")
        lines = [line.strip() for line in self.code_of(function).strip().split("\n")]
        temporaries: dict[str, tuple] = {}
        body = [line for line in lines[1:-1] if not line.startswith("var ")]
        at = 0
        while at < len(body):
            line = body[at]
            call = re.match(r"(?:f(\d+)|([\w.]+))\(\)$", line)
            if call and call[1]:
                self._follow(int(call[1]), depth + 1)
            elif call:
                known = self.names.get(call[2])
                if known is not None:
                    self._follow(known, depth + 1)
                else:
                    self.effects.append(f"call {call[2]}")
            elif line.startswith("if ("):
                at = self._branch(body, at, temporaries)
            elif match := re.match(r"(t\d+) = (.+)$", line):
                temporaries[match[1]] = self._value(match[2], temporaries)
            elif match := re.match(r"i32\.store\((.+?)(?:, offset (\d+))?\) = (.+)$", line):
                self._store(self._value(match[1], temporaries), int(match[2] or 0),
                            self._value(match[3], temporaries))
            else:
                raise Unclear(f"no words for: {line}")
            at += 1

    def _branch(self, body: list[str], at: int, temporaries: dict) -> int:
        """`if (E) { pc = F } else { pc = next }`, the one branch a handler of a stack machine needs."""
        condition = self._text(self._value(body[at][4:-3], temporaries))
        taken, other, end = body[at + 1], body[at + 3], body[at + 4]
        pc = self.machine["pc"]
        if end != "}" or body[at + 2] != "} else {" or other != f"i32.store({pc}) = i32.load({pc}) + 4":
            raise Unclear("a branch that is no conditional jump")
        match = re.match(rf"i32\.store\({pc}\) = (.+)$", taken)
        if not match:
            raise Unclear("a branch that is no conditional jump")
        self.effects.append(f"if {condition} jump {self._text(self._value(match[1], temporaries))} else next")
        self.cells[pc] = ("done", 0)
        return at + 4

    def _store(self, address: tuple, offset: int, value: tuple) -> None:
        kind, place = address
        if kind == "sp":
            self.stack[place + offset] = self._text(value)
        elif kind == "value" and place.isdigit():
            place = int(place) + offset
            if place == self.machine["stop"] and value == ("value", "1"):
                self.effects.append("stop")
            else:
                self.cells[place] = value
                if place == self.machine["sp"] and value[0] == "sp":
                    self.lowest = min(self.lowest, value[1])
        elif kind == "value" and place == "k":
            self.effects.append(f"mem[k + {offset}] = {self._text(value)}")
        else:
            raise Unclear("a store to an address with no name")

    def _load(self, address: tuple, offset: int) -> tuple:
        kind, place = address
        if kind == "pc":
            if place + offset:
                raise Unclear("a second operand word")
            return "value", "k"
        if kind == "sp":
            at = place + offset
            return "value", self.stack.get(at) or f"s{-at // 4}"
        if place == "k":
            return "value", f"mem[k + {offset}]"
        if place.isdigit():
            return self.cells.get(int(place) + offset, ("value", f"mem[{int(place) + offset}]"))
        raise Unclear("a load from an address with no name")

    @staticmethod
    def _text(value: tuple) -> str:
        if value[0] != "value":
            raise Unclear("the counter or the stack pointer used as a value")
        return value[1]

    def _value(self, text: str, temporaries: dict) -> tuple:
        tokens, at = [], 0
        while at < len(text):
            match = TOKEN.match(text, at)
            if not match:
                raise Unclear(f"no words for: {text}")
            tokens.append(match[1])
            at = match.end()
        value, rest = self._expression(tokens, temporaries)
        if rest:
            raise Unclear(f"no words for: {text}")
        return value

    def _expression(self, tokens: list[str], temporaries: dict) -> tuple[tuple, list[str]]:
        left, tokens = self._operand(tokens, temporaries)
        if tokens and tokens[0] in OPERATORS:
            sign = tokens[0]
            right, tokens = self._operand(tokens[1:], temporaries)
            if left[0] in ("pc", "sp") and right[0] == "value" and right[1].isdigit() and sign in "+-":
                return (left[0], left[1] + int(right[1]) * (1 if sign == "+" else -1)), tokens
            return ("value", f"({self._text(left)} {sign} {self._text(right)})"), tokens
        return left, tokens

    def _operand(self, tokens: list[str], temporaries: dict) -> tuple[tuple, list[str]]:
        head, tokens = tokens[0], tokens[1:]
        if head == "i32.load":
            address, tokens = self._expression(tokens[1:], temporaries)
            offset = 0
            if tokens[0] == ",":
                offset, tokens = int(tokens[2]), tokens[3:]
            return self._load(address, offset), tokens[1:]
        if head == "(":
            value, tokens = self._expression(tokens, temporaries)
            return value, tokens[1:]
        if head in temporaries:
            return temporaries[head], tokens
        if head.isdigit():
            return ("value", head), tokens
        raise Unclear(f"no words for: {head}")


SHAPES = [
    (r"pop 2; push \(s2 (\S+) s1\)", lambda m: f"op_{OPERATORS[m[1]][0]}"),
    (r"words 1; pop 1; push \(s1 (\S+) k\)", lambda m: f"op_{OPERATORS[m[1]][0]}_const"),
    (r"pop 1; push \(\(s1 \^ (\d+)\) \* \d+\)", lambda m: f"op_mix_{int(m[1]):x}"),
    (r"words 1; push k", lambda m: "op_push_const"),
    (r"pop 1; push s1; push s1", lambda m: "op_dup"),
    (r"pop 1", lambda m: "op_drop"),
    (r"pop 2; push s1; push s2", lambda m: "op_swap"),
    (r"words 1; push mem\[k \+ \d+\]", lambda m: "op_load_local"),
    (r"words 1; pop 1; mem\[k \+ \d+\] = s1", lambda m: "op_store_local"),
    (r"jump k", lambda m: "op_jump"),
    (r"pop 1; if \(s1 == 0\) jump k else next", lambda m: "op_jump_if_zero"),
    (r"pop 1; call \w+\.(\w+)", lambda m: f"op_call_{m[1]}"),
    (r"stop", lambda m: "op_stop"),
    (r"push mem\[(\d+)\]", lambda m: f"vm_push_from_{m[1]}"),
    (r"pop 1; mem\[(\d+)\] = s1", lambda m: f"vm_pop_into_{m[1]}"),
]


def name_for(does: str, function: int) -> str:
    """The name the convention gives this effect. One with no usual word keeps its index, so it is unique."""
    return next((name(match) for shape, name in SHAPES if (match := re.fullmatch(shape, does))),
                f"op_other_f{function}")


@dataclass
class State:
    """The machine before or after one instruction. `memory` holds the words written so far outside
    the stack, and `read` gives the word at any other address."""

    pc: int
    stack: list[int]
    memory: dict[int, int] = field(default_factory=dict)
    stopped: bool = False
    calls: int = 0
    read: Callable[[int], int] = lambda address: 0

    def word(self, address: int) -> int:
        return self.memory[address] if address in self.memory else self.read(address)


def _evaluate(text: str, values: dict[str, int], state: State) -> int:
    """An expression of the claim's words over 32-bit numbers."""
    tokens, at = [], 0
    while at < len(text):
        match = WORDS.match(text, at)
        if not match:
            raise ValueError("a word no claim has")
        tokens.append(match[1])
        at = match.end()
    tokens.reverse()

    def take(wanted: str) -> None:
        if not tokens or tokens.pop() != wanted:
            raise ValueError("an expression that does not close")

    def operand(depth: int = 0) -> int:
        if not tokens or depth > 40:
            raise ValueError("an expression that does not end")
        head = tokens.pop()
        if head.isdigit() and int(head) <= WORD:
            return int(head)
        if head == "mem":
            take("[")
            address = binary(depth + 1)
            take("]")
            return state.word(address)
        if head == "(":
            value = binary(depth + 1)
            take(")")
            return value
        if head not in values:
            raise ValueError("a value the machine does not have here")
        return values[head]

    def binary(depth: int) -> int:
        left = operand(depth)
        if tokens and tokens[-1] in OPERATORS:
            apply = OPERATORS[tokens.pop()][1]
            left = int(apply(left, operand(depth))) & WORD
        return left
    value = operand()
    if tokens:
        raise ValueError("an operation without parentheses")
    return value


def predict(does: str, before: State, operand: int) -> State:
    """The state after the claimed effect. ValueError for words with no meaning, Undefined for a trap.

    An error never repeats the claim: its text may be something that must not be passed on."""
    values = {"k": operand, **{f"s{depth}": value for depth, value in enumerate(reversed(before.stack), 1)}}
    after = State(before.pc, list(before.stack), dict(before.memory), before.stopped, before.calls, before.read)

    def number(text: str) -> int:
        return _evaluate(text, values, before)
    for part in (does.split("; ") if does != "nothing" else []):
        if match := re.fullmatch(r"words ([1-9])", part):
            after.pc += 4 * int(match[1])
        elif match := re.fullmatch(r"pop ([1-9])", part):
            if int(match[1]) > len(after.stack):
                raise ValueError("more values popped than the stack has")
            del after.stack[len(after.stack) - int(match[1]):]
        elif match := re.fullmatch(r"push (.+)", part):
            after.stack.append(number(match[1]))
        elif match := re.fullmatch(r"mem\[(.+?)\] = (.+)", part):
            after.memory[number(f"({match[1]})")] = number(match[2])
        elif match := re.fullmatch(r"jump (.+)", part):
            after.pc = number(match[1])
        elif match := re.fullmatch(r"if (.+) jump (.+) else next", part):
            after.pc = number(match[2]) if number(match[1]) else before.pc + 4
        elif re.fullmatch(r"call [A-Za-z_]\w*\.[A-Za-z_]\w*", part):
            after.calls += 1
        elif part == "stop":
            after.stopped = True
        else:
            raise ValueError("a part no claim has")
    return after
