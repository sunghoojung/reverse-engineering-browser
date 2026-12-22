"""Folding a step list into loops, and disassembly with an opcode table the caller supplies."""

from __future__ import annotations

from pathlib import Path
import re
import struct

LONGEST_LOOP = 120
OPERANDS = {"i32": "<i", "u32": "<I", "const": "<I", "i8": "<b", "u8": "<B", "loc8": "<B", "const8": "<B", "u16": "<H",
            "loc": "<H", "arg": "<H", "var_ref": "<H", "npop": "<H", "i16": "<h"}
JUMPS = {"label8": "<b", "label16": "<h", "label": "<i"}


def fold(names: list[str]) -> list[str]:
    """`[x40: a b c d]` for four steps or more that repeat three times or more, else the step."""
    at, out = 0, []
    while at < len(names):
        times, size = 0, 0
        for length in range(4, LONGEST_LOOP):
            count = 1
            while names[at + count * length:at + (count + 1) * length] == names[at:at + length]:
                count += 1
            if count >= 3 and count * length > times * size:
                times, size = count, length
        if times:
            out.append(f"[x{times}: " + " ".join(names[at:at + size]) + "]")
            at += times * size
        else:
            out.append(names[at])
            at += 1
    return out


def opcode_table(path: Path) -> list[tuple[str, int, str]]:
    """Opcodes in numeric order from a header of `DEF(name, size, pops, pushes, format)` lines.

    That is how QuickJS publishes its own. The kit ships none: give the file that belongs to the
    interpreter in front of you."""
    rows = re.findall(r"^\s*DEF\(\s*(\w+),\s*(\d+),\s*-?\d+,\s*-?\d+,\s*(\w+)\)", path.read_text(), re.M)
    table = [(name, int(size), form) for name, size, form in rows]
    if not table or any(size < 1 for _, size, _ in table):
        raise ValueError(f"{path} holds no DEF(name, size, pops, pushes, format) lines")
    return table


def disassemble(code: bytes, table: list[tuple[str, int, str]]) -> tuple[list[str], str | None]:
    """The listing, and why it stopped early if it did."""
    at, out = 0, []
    while at < len(code):
        if code[at] >= len(table):
            return out, f"byte {code[at]} at {at} is not an opcode of this table"
        name, size, form = table[code[at]]
        operand = code[at + 1:at + size]
        if len(operand) != size - 1:
            return out, f"{name} at {at} runs past the end"
        layout = OPERANDS.get(form) or JUMPS.get(form)
        if layout and struct.calcsize(layout) == len(operand):
            value = struct.unpack(layout, operand)[0]
            text = f"-> {at + 1 + value}" if form in JUMPS else str(value)
        else:
            text = operand.hex()
        out.append(f"{at:5d}  {name} {text}".rstrip())
        at += size
    return out, None
