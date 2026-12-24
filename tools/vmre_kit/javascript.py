"""Where a piece of JavaScript stands in its script: the table and key of a handler, the case of a switch.

This reads tokens and brackets, not the language. It answers "what number selects this code" from what is
written around it, and says None when the source does not say. Nothing here runs captured code.
Every position is a UTF-16 offset, as V8 counts them."""

from __future__ import annotations

from bisect import bisect_left, bisect_right
from collections import defaultdict
from dataclasses import dataclass, field
import re
import struct

TOKEN = re.compile(r"""
  (?P<space>[\s\ufeff]+|//[^\n\r\u2028\u2029]*|/\*.*?\*/|<!--[^\n]*)
 |(?P<num>0[xX][0-9a-fA-F_]+n?|0[bB][01_]+n?|0[oO][0-7_]+n?|(?:\d[\d_]*\.?[\d_]*|\.\d[\d_]*)(?:[eE][+-]?\d+)?n?)
 |(?P<id>(?:[A-Za-z_$\#\u0080-\uffff]|\\u[0-9a-fA-F{}]+)(?:[\w$\u0080-\uffff]|\\u[0-9a-fA-F{}]+)*)
 |(?P<str>"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*')
 |(?P<p>=>|\?\.(?!\d)|\.\.\.|>>>=|\*\*=|&&=|\|\|=|\?\?=|===|!==|>>>|<<=|>>=|\*\*|&&|\|\||\?\?|\+\+|--|==|!=|<=|>=|\+=|-=|\*=|%=|&=|\|=|\^=|<<|>>|[{}()\[\];,<>+\-*%&|^!~?:=.@])
""", re.X | re.S)
REGEX = re.compile(r"/(?:[^/\\\[\n]|\\.|\[(?:[^\]\\\n]|\\.)*\])+/[a-z]*")
TEMPLATE = re.compile(r"(?:[^`\\$]|\\.|\$(?!\{))*", re.S)
# A slash after one of these starts a regular expression, not a division.
BEFORE_REGEX = {"return", "typeof", "case", "in", "of", "delete", "void", "throw", "new", "else", "do", "instanceof",
                "yield", "await"}
COLLAPSE = 200      # a nested function longer than this is named and measured, not printed


def units(text: str) -> str:
    """The text with one character for each UTF-16 unit, so that an index is V8's position."""
    if all(ord(character) < 0x10000 for character in text):
        return text
    raw = text.encode("utf-16-le", "surrogatepass")
    return "".join(map(chr, struct.unpack(f"<{len(raw) // 2}H", raw)))


def printable(text: str) -> str:
    """`units` undone, for output. A lone surrogate becomes U+FFFD."""
    return text.encode("utf-16-le", "surrogatepass").decode("utf-16-le", "replace")


@dataclass
class Token:
    kind: str       # id, num, str, template, regex or p
    text: str
    start: int
    end: int


@dataclass
class Label:
    """What selects a handler, as far as the source says."""

    keys: list = field(default_factory=list)    # numbers or strings
    name: str | None = None
    table: str | None = None                    # what the keys belong to; two handlers of one table share it


@dataclass
class Arm:
    """One way a function can go: a case of a switch, or a branch of an if."""

    start: int
    end: int
    test: str
    keys: list
    group: str = ""     # what the arms of one switch, or of one if ladder, have in common
    rest: bool = False  # it has the `default`
    empty: bool = False     # nothing in it does anything, so what comes after the switch or the if runs next
    unread: tuple = ()  # its labels whose value the source does not say
    beside: str = ""    # of an `else`: the group of its `if`


def number(text: str) -> int | float | None:
    text = text.replace("_", "").rstrip("n")
    try:
        return int(text, 0) if not re.fullmatch(r"0\d+", text) else int(text)
    except ValueError:
        try:
            value = float(text)
            return int(value) if value.is_integer() else value
        except ValueError:
            return None


def string(text: str) -> str:
    """The value of a quoted literal."""
    def escape(match: re.Match) -> str:
        what = match[1]
        if what[0] in "ux" and len(what) > 1:
            return chr(min(int(what[1:].strip("{}"), 16), 0x10FFFF))
        return {"n": "\n", "t": "\t", "r": "\r", "b": "\b", "f": "\f", "v": "\v", "0": "\0", "\n": ""}.get(what, what)
    return re.sub(r"\\(x[0-9a-fA-F]{2}|u[0-9a-fA-F]{4}|u\{[0-9a-fA-F]+\}|.)", escape, text[1:-1], flags=re.S)


class Script:
    """One script's tokens, and which bracket closes which."""

    def __init__(self, text: str):
        self.text = units(text)
        self.tokens = list(self._scan())
        self.starts = [token.start for token in self.tokens]
        self.closes: dict[int, int] = {}
        self.opener: dict[int, int] = {}        # token index to the bracket it stands in
        stack: list[int] = []
        for at, token in enumerate(self.tokens):
            if token.kind != "p":
                self.opener[at] = stack[-1] if stack else -1
                continue
            if token.text in ")]}" and stack:
                self.closes[stack.pop()] = at
            self.opener[at] = stack[-1] if stack else -1
            if token.text in "([{":
                stack.append(at)
        self.opens = {end: start for start, end in self.closes.items()}
        self._references: dict[str, list[tuple[str, object]]] | None = None
        self._constants: dict[str, object] | None = None
        self._functions: list[tuple[int, int]] | None = None

    def _scan(self):
        text, at, templates, depth = self.text, 0, [], 0
        last: Token | None = None
        while at < len(text):
            match = TOKEN.match(text, at)
            if match is None and text[at] == "/":
                divides = last is not None and (last.kind in ("num", "str", "template", "regex") or last.text in (")", "]", "}")
                                                or last.kind == "id" and last.text not in BEFORE_REGEX)
                match = None if divides else REGEX.match(text, at)
                last = Token("regex", match[0], at, match.end()) if match else Token("p", "/", at, at + 1)
                yield last
                at = last.end
                continue
            if match is None and text[at] == "`" or templates and text[at] == "}" and templates[-1] == depth:
                if text[at] == "}":
                    templates.pop()
                    yield Token("p", "}", at, at + 1)
                    depth -= 1
                end = TEMPLATE.match(text, at + 1).end()
                last = Token("template", text[at:end + 1], at, min(end + 1, len(text)))
                yield last
                at = last.end
                if text[end:end + 2] == "${":
                    depth += 1
                    templates.append(depth)
                    last = Token("p", "{", end, end + 2)
                    yield last
                    at = end + 2
                continue
            if match is None:
                at += 1         # a character of no token, as in a script that does not parse
                continue
            at = match.end()
            if match.lastgroup == "space":
                continue
            last = Token(match.lastgroup, match[0], match.start(), at)
            depth += (last.text == "{") - (last.text == "}") if last.kind == "p" else 0
            yield last

    def place(self, position: int) -> tuple[int, int]:
        """Line and column of a position, both from 1."""
        return self.text.count("\n", 0, position) + 1, position - self.text.rfind("\n", 0, position)

    def at(self, position: int) -> int:
        """The token that holds a position, or the next one."""
        found = bisect_right(self.starts, position) - 1
        return found if found >= 0 and position < self.tokens[found].end else bisect_left(self.starts, position)

    def _is(self, at: int, *texts: str) -> bool:
        return 0 <= at < len(self.tokens) and self.tokens[at].kind in ("p", "id") and self.tokens[at].text in texts

    def _split(self, opening: int) -> list[tuple[int, int]]:
        """The comma separated parts inside a bracket, as token ranges."""
        end, start, at, parts = self.closes.get(opening, len(self.tokens)), opening + 1, opening + 1, []
        while at < end:
            if self._is(at, ","):
                parts.append((start, at))
                start = at + 1
            at = self.closes.get(at, at) + 1
        if start < end:
            parts.append((start, end))
        return parts

    def _is_array(self, opening: int) -> bool:
        """An array literal, not an index into something."""
        before = self.tokens[opening - 1] if opening else None
        return before is None or not (before.kind in ("str", "template") or before.text in (")", "]", "}", "?.")
                                      or before.kind == "id" and before.text not in BEFORE_REGEX)

    def source(self, first: int, end: int) -> str:
        """The text of a token range."""
        return self.text[self.tokens[first].start:self.tokens[end - 1].end] if first < end else ""

    # Constants

    def constant(self, first: int, end: int) -> object:
        """The number or string a token range is, directly or through one name that is given it once."""
        if end - first == 1:
            token = self.tokens[first]
            if token.kind == "num":
                return number(token.text)
            if token.kind == "str":
                return string(token.text)
        if end - first == 2 and self._is(first, "-") and self.tokens[first + 1].kind == "num":
            return -number(self.tokens[first + 1].text)
        if self._constants is None:
            self._constants = self._read_constants()
        return self._constants.get(re.sub(r"\s", "", self.source(first, end)))

    def _read_constants(self) -> dict[str, object]:
        """`NAME = 5` and `NAME = {A: 1, B: 2}`, where the script gives the name one value only."""
        found: dict[str, object] = {}
        twice = set()

        def give(name: str, value: object) -> None:
            if found.setdefault(name, value) != value:
                twice.add(name)
        for at, token in enumerate(self.tokens):
            if token.kind == "id" and self._is(at + 1, "++", "--", "+=", "-=", "^=", "*=", "|=", "&="):
                twice.add(token.text)
            if token.text != "=" or token.kind != "p" or not at or self.tokens[at - 1].kind != "id":
                continue
            name, value = self.tokens[at - 1].text, at + 1
            if value >= len(self.tokens):
                continue
            size = 2 if self._is(value, "-") else 1
            literal = self.tokens[min(value + size - 1, len(self.tokens) - 1)]
            if self._is(value, "{"):
                for first, end in self._split(value):
                    if end - first >= 3 and self._is(first + 1, ":") and self.tokens[first + 2].kind in ("num", "str"):
                        key = self.tokens[first]
                        text = string(key.text) if key.kind == "str" else key.text
                        amount = self.constant_literal(first + 2)
                        give(f"{name}.{text}", amount)
                        give(f'{name}["{text}"]', amount)
            elif literal.kind in ("num", "str") and not self._is(value + size, "+", "-", "*", "/", "^", "&", "|", ".", "[", "(",
                                                                 "<<", ">>", ">>>"):
                amount = self.constant_literal(value + size - 1)
                give(name, -amount if size == 2 and isinstance(amount, (int, float)) else amount)
            else:
                twice.add(name)
        return {name: value for name, value in found.items() if name not in twice}

    def constant_literal(self, at: int) -> object:
        token = self.tokens[at]
        return number(token.text) if token.kind == "num" else string(token.text) if token.kind == "str" else None

    def outside(self, first: int, end: int) -> dict[str, object]:
        """Named constants that code between two positions uses."""
        self.constant(0, 0)
        out = {}
        for at in range(self.at(first), self.at(end)):
            token = self.tokens[at]
            if token.kind == "id" and not self._is(at - 1, ".") and token.text in self._constants:
                out[token.text] = self._constants[token.text]
        return out

    # Handlers

    def header(self, start: int) -> tuple[int, str | None, object, bool]:
        """Where a function that V8 starts at `start` (its parameters) begins, its name, its key if it is a
        method, and whether it is one."""
        at = self.at(start)
        before = at - 1
        if self._is(at, "("):
            if self._is(before, "*"):
                before -= 1
            if self._is(before, "function"):
                return before - self._is(before - 1, "async"), None, None, False
            token = self.tokens[before] if before >= 0 else None
            if token and token.kind == "id" and (self._is(before - 1, "function")
                                                 or self._is(before - 1, "*") and self._is(before - 2, "function")):
                first = before - 1 - self._is(before - 1, "*")
                return first - self._is(first - 1, "async"), token.text, None, False
            closed = self.closes.get(at)
            if token and closed is not None and self._is(closed + 1, "{") and not self._is(before, *"=(,:[{};?&|!", "=>",
                                                                                           "return", "&&", "||", "async"):
                first = self.opens.get(before, before)
                key = self.constant(first + 1, before) if first != before else self.member(first)
                name = key if isinstance(key, str) else None
                while self._is(first - 1, "get", "set", "async", "static", "*"):
                    first -= 1
                return first, name, key, True
        return at - self._is(at - 1, "async"), None, None, False

    def member(self, at: int) -> object:
        """The key a token names in an object or class."""
        token = self.tokens[at]
        return token.text if token.kind == "id" else self.constant_literal(at)

    def label(self, start: int) -> Label:
        """The name of a function and the keys under which a table of handlers holds it."""
        first, name, key, method = self.header(start)
        out = Label(name=name)
        if method:
            out.table = f"{{{self.opener.get(first, -1)}"
            out.keys = [key] if key is not None else []
        else:
            self._owner(first, out)
        # A table can also list the function by its name.
        if out.name and not any(isinstance(key, (int, float)) for key in out.keys):
            for table, key in self._named().get(out.name, []):
                out.table, out.keys = table, [*(out.keys if out.table == table else []), key]
        return out

    def _owner(self, first: int, out: Label) -> None:
        while self._is(first - 1, "(") and not self._is_call(first - 1):
            first -= 1
        before, opening = first - 1, self.opener.get(first, -1)
        if self._is(before, ":") and opening >= 0 and self._is(opening, "{"):
            key = before - 1
            begins = self.opens.get(key, key)
            value = self.constant(begins + 1, key) if begins != key else self.member(key)
            out.table, out.keys = f"{{{opening}", [value] if value is not None else []
            out.name = out.name or (value if isinstance(value, str) else None)
        elif self._is(before, "="):
            end = before - 1
            if end in self.opens:                       # X[12] = function
                value, holder = self.constant(self.opens[end] + 1, end), self._expression(self.opens[end])
                out.table, out.keys = f"{holder}[]", [value] if value is not None else []
            elif end >= 0 and self.tokens[end].kind == "id":
                out.name = out.name or self.tokens[end].text
                if self._is(end - 1, "."):              # X.add = function
                    out.table, out.keys = f"{self._expression(end - 1)}[]", [self.tokens[end].text]
        elif opening >= 0 and self._is(before, ",", "[", "(") and self._is(opening, "[", "("):
            parts = self._split(opening)
            index = next((number for number, (begin, end) in enumerate(parts) if begin <= first < end), None)
            if self._is(opening, "(") or index and len(parts) == 2 and self._is(self.opener.get(opening, -1), "["):
                # define(12, function ...), or a pair [12, function ...] in a list of them.
                keys = [value for begin, end in parts[:index] if (value := self.constant(begin, end)) is not None]
                holder = opening if self._is(opening, "(") else self.opener[opening]
                out.table = f"{self._expression(holder)}()" if self._is(opening, "(") else f"[{holder}"
                out.keys = keys[:1]
            elif self._is_array(opening) and index is not None:
                out.table, out.keys = f"[{opening}", [index]

    def _is_call(self, opening: int) -> bool:
        before = self.tokens[opening - 1] if opening else None
        return before is not None and (before.kind == "id" and before.text not in BEFORE_REGEX or before.text in (")", "]"))

    def _expression(self, end: int) -> str:
        """The member expression that ends before a token."""
        at = end
        while at > 0:
            if at - 1 in self.opens:
                at = self.opens[at - 1]
            elif self.tokens[at - 1].kind == "id" and self.tokens[at - 1].text not in BEFORE_REGEX:
                at -= 1
                if not self._is(at - 1, "."):
                    break
            elif self._is(at - 1, "."):
                at -= 1
            else:
                break
        return re.sub(r"\s", "", self.source(at, end))

    def _reference(self, first: int, end: int) -> str | None:
        """The function a table element names: `add`, `this.add`, `ops.add` or `this.add.bind(this)`."""
        if end - 1 in self.opens and self._is(self.opens[end - 1] - 1, "bind"):
            end = self.opens[end - 1] - 2
        if end <= first or self.tokens[end - 1].kind != "id":
            return None
        if all(self.tokens[at].kind == "id" or self._is(at, ".") for at in range(first, end)):
            return self.tokens[end - 1].text
        return None

    def _named(self) -> dict[str, list[tuple[str, object]]]:
        """Every function name a table holds, with the table and the key. A table has three such entries or more."""
        if self._references is None:
            self._references = defaultdict(list)
            for opening in self.closes:
                if not self._is(opening, "[", "{") or self._is(opening, "[") and not self._is_array(opening):
                    continue
                rows = []
                for index, (first, end) in enumerate(self._split(opening)):
                    key = index
                    if self._is(opening, "{"):
                        begins = first
                        first = self.closes.get(first, first) + 1
                        if not self._is(first, ":"):
                            continue
                        key = self.constant(begins + 1, first - 1) if self._is(begins, "[") else self.member(begins)
                        first += 1
                    name = self._reference(first, end)
                    if name and key is not None:
                        rows.append((name, key))
                if len(rows) >= 3:
                    for name, key in rows:
                        self._references[name].append((f"{self.tokens[opening].text}{opening}", key))
            assigned = defaultdict(list)
            for at in range(1, len(self.tokens)):
                if self._is(at, "=") and at - 1 in self.opens and at + 1 < len(self.tokens):
                    end = at + 1
                    while end < len(self.tokens) and (self.tokens[end].kind == "id" or self._is(end, ".")):
                        end += 1
                    name = self._reference(at + 1, end)
                    key = self.constant(self.opens[at - 1] + 1, at - 1)
                    if name and key is not None:
                        assigned[f"{self._expression(self.opens[at - 1])}[]"].append((name, key))
            for table, rows in assigned.items():
                if len(rows) >= 3:
                    for name, key in rows:
                        self._references[name].append((table, key))
        return self._references

    def functions(self) -> list[tuple[int, int]]:
        """Where each function starts, as V8 counts, and ends."""
        if self._functions is None:
            self._functions = self._read_functions()
        return self._functions

    def _read_functions(self) -> list[tuple[int, int]]:
        out = []
        for at, token in enumerate(self.tokens):
            if self._is(at, "(") and at in self.closes:
                body = self.closes[at] + 1
                if self._is(body, "{") and body in self.closes and not self._is(at - 1, "if", "for", "while", "switch",
                                                                                 "with", "catch"):
                    out.append((token.start, self.tokens[self.closes[body]].end))
                    continue
            arrow = self.closes.get(at, at) + 1
            if (self._is(at, "(") or token.kind == "id" and not self._is(at - 1, ".")) and self._is(arrow, "=>"):
                body = arrow + 1
                end = self.closes.get(body) if self._is(body, "{") else self._ends(body) - 1
                if end is not None and end < len(self.tokens):
                    out.append((token.start, self.tokens[end].end))
        return out

    def _ends(self, at: int) -> int:
        """Where an expression or statement that begins here ends: the first comma, semicolon or closing bracket."""
        while at < len(self.tokens) and not self._is(at, ",", ";", ")", "]", "}"):
            at = self.closes.get(at, at) + 1
        return at

    # Arms

    def arms(self, start: int, end: int) -> list[Arm]:
        """Every case of the switches and every branch of the ifs in one function, not in those nested in it."""
        out = []
        at, last = self.at(start), self.at(end - 1)
        inner = {self.at(begin): self.at(stop - 1) for begin, stop in self.functions() if start < begin and stop < end}
        while at <= last:
            if at in inner:
                at = inner[at] + 1
                continue
            if self._is(at, "switch") and self._is(at + 1, "(") and self._is(self.closes.get(at + 1, -1) + 1, "{"):
                out += self._cases(self.closes[at + 1] + 1)
            elif self._is(at, "if") and self._is(at + 1, "(") and at + 1 in self.closes:
                closed = self.closes[at + 1]
                stop = self._statement(closed + 1)
                test = self.source(at + 2, closed)
                keys, against, unread = self._compared(at + 2, closed)
                out.append(Arm(self._start(closed + 1), self._start(stop), test, keys, against, empty=self._bare(closed + 1, stop),
                               unread=unread))
                if self._is(stop, "else"):
                    after = self._statement(stop + 1)
                    out.append(Arm(self._start(stop + 1), self._start(after), f"not ({test})", [], empty=self._bare(stop + 1, after),
                                   beside=against))
            at += 1
        return out

    def _bare(self, first: int, end: int) -> bool:
        """Whether a token range holds nothing but brackets of blocks and semicolons."""
        return all(self._is(at, "{", "}", ";") for at in range(first, end))

    def choosing(self, position: int, start: int = 0) -> str | None:
        """The group of the switch whose head or whose labels hold a position, in the function that starts at `start`."""
        found = self._chooser(position, start)
        return found and f"switch at {found}"

    def _chooser(self, position: int, start: int) -> int | None:
        """The bracket that opens the cases of that switch."""
        found = None
        for at in range(self.at(start), len(self.tokens)):
            if self.tokens[at].start > position:
                break
            opening = self.closes.get(at + 1, -2) + 1
            if self._is(at, "switch") and self._is(at + 1, "(") and self._is(opening, "{") and \
                    position < self._start(self.closes.get(opening, len(self.tokens))):
                inside = any(arm.start <= position < arm.end for arm in self._cases(opening))
                found = None if inside else opening
        return found

    def _start(self, at: int) -> int:
        return self.tokens[at].start if at < len(self.tokens) else len(self.text)

    def _statement(self, at: int) -> int:
        """The token after the statement that begins here."""
        if self._is(at, "{"):
            return self.closes.get(at, len(self.tokens) - 1) + 1
        if self._is(at, "if", "for", "while", "switch") and at + 1 in self.closes:
            after = self._statement(self.closes[at + 1] + 1)
            return self._statement(after + 1) if self._is(at, "if") and self._is(after, "else") else after
        while at < len(self.tokens) and not self._is(at, ";", "}"):
            at = self.closes.get(at, at) + 1
        return at + 1 if self._is(at, ";") else at

    def _compared(self, first: int, end: int) -> tuple[list, str, tuple]:
        """The constant a test compares with `===`, what it compares with it, as `op === 3` or `3 === op`, and what the
        source does not say of it: in `op === name(3)` a label that is worked out when the test runs."""
        for at in range(first, end):
            if self._is(at, "===", "=="):
                ways = ((at + 1, end), (first, at)), ((first, at), (at + 1, end))
                for label, other in ways:
                    if (value := self.constant(*label)) is not None:
                        return [value], self.source(*other), ()
                for label, (other, last) in ways:
                    if last - other == 1 and self.tokens[other].kind == "id" and not self._joins(*label):
                        return [], self.source(other, last), (self.source(*label),)
        return [], "", ()

    def _joins(self, first: int, end: int) -> bool:
        """Whether a token range is more than one value: conditions that are joined, or a choice."""
        while first < end:
            if self._is(first, "&&", "||", "??", "?", ","):
                return True
            first = self.closes.get(first, first) + 1
        return False

    def _cases(self, opening: int) -> list[Arm]:
        end, at, marks = self.closes.get(opening, len(self.tokens) - 1), opening + 1, []
        while at < end:
            if self._is(at, "case", "default"):
                stop, ternaries = at + 1, 0
                while stop < end and not (self._is(stop, ":") and not ternaries):
                    ternaries += self._is(stop, "?") - (self._is(stop, ":") and ternaries > 0)
                    stop = self.closes.get(stop, stop) + 1
                marks.append((at, stop))
                at = stop
            at = self.closes.get(at, at) + 1
        arms, waiting = [], []
        for (at, stop), following in zip(marks, [mark for mark, _ in marks[1:]] + [end]):
            value = self.constant(at + 1, stop) if self._is(at, "case") else None
            waiting.append((self.source(at, stop), value))
            bare = self._bare(stop + 1, following)
            if bare and following != end:       # `case 1: case 2: body` is one arm
                continue
            labels = [text for text, _ in waiting]
            arms.append(Arm(self._start(stop + 1), self._start(following), ", ".join(labels),
                            [value for _, value in waiting if value is not None], f"switch at {opening}", "default" in labels, bare,
                            tuple(text for text, value in waiting if value is None and text != "default")))
            waiting = []
        return arms

    # Text

    def around(self, position: int, longest: int = 160) -> str:
        """The statement that holds a position, on one line. Of a switch that is its head, also for a place in its labels."""
        switch = self._chooser(position, 0)
        first = end = self.at(position) if switch is None else self.opens[switch - 1]
        while first and not self._is(first - 1, ";", "{", "}"):
            first = self.opens.get(first - 1, first - 1)
        while end < len(self.tokens) and not self._is(end, ";", "{", "}"):
            end = self.closes.get(end, end) + 1
        text = " ".join(printable(self.source(first, end)).split())
        return text if len(text) <= longest else text[:longest] + "..."

    def numbers(self, start: int, end: int) -> set[int]:
        """The whole numbers that code between two positions holds or names."""
        found = {number(token.text) for token in self.tokens[self.at(start):self.at(end)] if token.kind == "num"}
        return {value for value in found | set(self.outside(start, end).values()) if isinstance(value, int)}

    def excerpt(self, start: int, end: int, longest: int = COLLAPSE) -> str:
        """Code between two positions. A long string, or a long function inside a function, is measured instead of shown."""
        out, at = [], start
        inside = sorted((begin, stop) for begin, stop in self.functions() if start <= begin and stop <= end)
        nested = [one for one in inside if one[1] - one[0] > longest and one != (inside[0][0], end)]
        cuts = []
        for begin, stop in nested:
            opening = next((index for index in range(self.at(begin), self.at(stop - 1)) if self._is(index, "{")
                            and self.closes.get(index) == self.at(stop - 1)), None)
            if opening is not None:
                cuts.append((self.tokens[opening].end, self.tokens[self.closes[opening]].start, "characters of code"))
        for index in range(self.at(start), min(self.at(end - 1) + 1, len(self.tokens))):
            token = self.tokens[index]
            if token.kind in ("str", "template", "regex") and token.end - token.start > longest:
                cuts.append((token.start + 24, token.end - 1, "characters"))
        for begin, stop, what in sorted(cuts):
            if begin >= at:
                out += [self.text[at:begin], f" /* {stop - begin} {what}, from {begin} */ "]
                at = stop
        return printable("".join([*out, self.text[at:end]]))
