"""What a captured module's own bytes say of its types, imports, tables and data.

The back end describes these sections in sentences for people, and a sentence that changes, or a "1 byte" among
the "2 bytes", is then something the kit does not see. So they are decoded here from the binary format, which does
not change. A thing this cannot decode raises `Unread` and is never taken for absent."""

from __future__ import annotations

from typing import NamedTuple

BLOCK = 32_768      # the most bytes one read returns
NUMBERS = {0x7F: "i32", 0x7E: "i64", 0x7D: "f32", 0x7C: "f64", 0x7B: "v128"}
IMPORTS, TABLES, TYPES, DATA = 2, 4, 1, 11      # section numbers


class Unread(Exception):
    """The bytes could not be read, or hold a form that is not decoded here."""


class Segment(NamedTuple):
    """One data segment."""

    address: int | None     # where it is put, or None: passive, or placed by a value the page gives
    size: int
    place: int              # of its first byte in the module


class Import(NamedTuple):
    """One imported function."""

    module: str
    field: str
    results: list           # types, as i32


class _Cursor:
    def __init__(self, module: Module, at: int):
        self.module, self.at = module, at

    def take(self, count: int) -> bytes:
        self.at += count
        return self.module.read(self.at - count, self.at)

    def byte(self) -> int:
        return self.take(1)[0]

    def number(self, signed: bool = False) -> int:
        value = shift = 0
        while True:
            byte = self.byte()
            value |= (byte & 127) << shift
            shift += 7
            if byte < 128:
                return value - (1 << shift) if signed and byte & 64 else value
            if shift > 70:
                raise Unread(f"no number ends near byte {self.at}")

    def name(self) -> str:
        return self.take(self.number()).decode("utf-8", "replace")

    def value_type(self) -> str:
        kind = self.byte()
        if kind in (0x63, 0x64):
            self.number(signed=True)
        return NUMBERS.get(kind, "ref")

    def limits(self) -> int:
        """The least size."""
        flags, least = self.byte(), self.number()
        if flags & 1:
            self.number()
        if flags & 8:
            self.number()       # the size of a page
        return least

    def constant(self) -> int | None:
        """The value of a constant expression, or None when the page gives it."""
        stack: list[int | None] = []
        while (code := self.byte()) != 0x0B:
            if code in (0x41, 0x42):                            # i32.const, i64.const
                stack.append(self.number(signed=True))
            elif code in (0x23, 0xD2):                          # global.get, ref.func
                self.number()
                stack.append(None)
            elif code == 0xD0:                                  # ref.null
                self.number(signed=True)
                stack.append(None)
            elif code in (0x6A, 0x6B, 0x6C, 0x7C, 0x7D, 0x7E) and len(stack) > 1:
                right, left = stack.pop(), stack.pop()
                known = left is not None and right is not None
                stack.append(None if not known else left + right if code in (0x6A, 0x7C) else
                             left - right if code in (0x6B, 0x7D) else left * right)
            else:
                raise Unread(f"the constant before byte {self.at} uses instruction 0x{code:02x}")
        return stack[-1] if stack else None


class Module:
    """A module's bytes, read block by block as they are needed. `read_from(start, length)` gives some of them, or None."""

    def __init__(self, size: int, read_from):
        self.size, self._read_from = size, read_from
        self._blocks: dict[int, bytes] = {}
        self._sections: dict[int, int] | None = None

    def read(self, start: int, end: int) -> bytes:
        if not 0 <= start <= end <= self.size:
            raise Unread(f"the module ends before byte {end}")
        out = b""
        for first in range(start - start % BLOCK, end, BLOCK):
            if first not in self._blocks:
                length = min(BLOCK, self.size - first)
                block = self._read_from(first, length)
                if block is None or len(block) != length:
                    raise Unread("the module's bytes were not returned")
                self._blocks[first] = block
            out += self._blocks[first][max(start - first, 0):end - first]
        return out

    def _entries(self, number: int) -> tuple[_Cursor, int]:
        """A place at the first entry of a section, and how many it has."""
        if self._sections is None:
            if self.read(0, 8) != b"\0asm\1\0\0\0":
                raise Unread("this is no core module of version 1")
            self._sections, at = {}, 8
            while at < self.size:
                cursor = _Cursor(self, at)
                kind, size = cursor.byte(), cursor.number()
                self._sections.setdefault(kind, cursor.at)
                at = cursor.at + size
        if number not in self._sections:
            return _Cursor(self, 0), 0
        cursor = _Cursor(self, self._sections[number])
        return cursor, cursor.number()

    def data(self) -> list[Segment]:
        """Every data segment."""
        cursor, count = self._entries(DATA)
        out = []
        for _ in range(count):
            flags = cursor.number()
            memory = cursor.number() if flags == 2 else 0
            address = None if flags == 1 else cursor.constant()
            size = cursor.number()
            out.append(Segment(None if address is None or memory else address & 0xFFFFFFFF, size, cursor.at))
            cursor.at += size
            if cursor.at > self.size:
                raise Unread(f"the module ends inside data segment {len(out) - 1}")
        return out

    def tables(self) -> dict[int, int]:
        """The declared least size of each table the module makes itself, by table index."""
        first = self._imported()[1]
        cursor, count = self._entries(TABLES)
        out = {}
        for index in range(first, first + count):
            filled = cursor.module.read(cursor.at, cursor.at + 1) == b"\x40"
            cursor.at += 2 * filled
            cursor.value_type()
            out[index] = cursor.limits()
            if filled:
                cursor.constant()
        return out

    def imports(self) -> list[Import]:
        """Every imported function, in order."""
        types = self._results()
        try:
            return [Import(module, field, types[kind]) for module, field, kind in self._imported()[0]]
        except IndexError as error:
            raise Unread("an import names a type that is not there") from error

    def _imported(self) -> tuple[list[tuple[str, str, int]], int]:
        """The function imports as `(module, field, type index)`, and how many tables are imported."""
        cursor, count = self._entries(IMPORTS)
        functions, tables = [], 0
        for _ in range(count):
            module, field, kind = cursor.name(), cursor.name(), cursor.byte()
            if kind == 0:
                functions.append((module, field, cursor.number()))
            elif kind == 1:
                tables += 1
                cursor.value_type()
                cursor.limits()
            elif kind == 2:
                cursor.limits()
            elif kind == 3:
                cursor.value_type()
                cursor.byte()
            elif kind == 4:
                cursor.byte()
                cursor.number()
            else:
                raise Unread(f"import {module}.{field} is of unknown kind {kind}")
        return functions, tables

    def _results(self) -> list[list[str]]:
        """What a function of each type returns, by type index."""
        cursor, count = self._entries(TYPES)
        out: list[list[str]] = []
        while count:
            count -= 1
            form = cursor.byte()
            if form == 0x4E:                    # a group of types that name each other
                count += cursor.number()
                continue
            if form in (0x4F, 0x50):            # a subtype, after what it extends
                for _ in range(cursor.number()):
                    cursor.number()
                form = cursor.byte()
            results: list[str] = []
            if form == 0x60:
                for _ in range(cursor.number()):
                    cursor.value_type()
                results = [cursor.value_type() for _ in range(cursor.number())]
            elif form in (0x5E, 0x5F):          # an array, or a struct and its fields
                for _ in range(cursor.number() if form == 0x5F else 1):
                    cursor.value_type()
                    cursor.byte()
            else:
                raise Unread(f"type {len(out)} is of unknown form 0x{form:02x}")
            out.append(results)
        return out

    def branches(self, offset: int) -> list[int]:
        """The depth each slot of the `br_table` at a module offset branches to, the default's last."""
        cursor = _Cursor(self, offset)
        if cursor.byte() != 0x0E:
            raise Unread(f"no br_table stands at byte {offset}")
        return [cursor.number() for _ in range(cursor.number() + 1)]
