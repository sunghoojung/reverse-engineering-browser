"""Our own array machines. Generated, so no download is needed.

A machine is a table of anonymous handlers over a stack, and a program in an
array. From a seed, `build` picks the handler numbers, the operand key, every
identifier and, among several spellings of one operation, which one each
instruction uses.
"""

from __future__ import annotations

from dataclasses import dataclass
import itertools
import json
import random
import re
import string

from . import words as vocabulary

_POP2 = "var b=m.s.pop(),a=m.s.pop();m.s.push({})"
_NEXT = "m.c[m.p++]^K"

# name: (accepted words, spellings). Values stay small and not negative, so spellings agree.
OPS = {
    "push": ("load_constant", [f"m.s.push({_NEXT})"]),
    "load": ("load_variable|move", [f"m.s.push(m.l[{_NEXT}])"]),
    "store": ("store_variable|move", [f"m.l[{_NEXT}]=m.s.pop()"]),
    "add": ("add", [_POP2.format("a+b"), _POP2.format("a-(-b)"), _POP2.format("(a^b)+2*(a&b)")]),
    "sub": ("sub", [_POP2.format("a-b"), _POP2.format("a+~b+1")]),
    "mul": ("mul", [_POP2.format("a*b"), _POP2.format("Math.imul(a,b)")]),
    "mod": ("mod", [_POP2.format("a%b"), _POP2.format("a-b*Math.floor(a/b)")]),
    "xor": ("xor", [_POP2.format("a^b"), _POP2.format("(a|b)-(a&b)"), _POP2.format("(a|b)&~(a&b)")]),
    "and": ("and", [_POP2.format("a&b"), _POP2.format("~(~a|~b)")]),
    "lt": ("compare_lt", [_POP2.format("a<b?1:0"), _POP2.format("b>a?1:0")]),
    "jump": ("jump", ["m.p=m.c[m.p]^K"]),
    "jz": ("jump_if", [f"var t={_NEXT};if(!m.s.pop())m.p=t", f"var t={_NEXT};m.p=m.s.pop()?m.p:t"]),
    "len": ("length|get_property", ["m.s.push(m.i.length)"]),
    "char": ("host_call|call|get_property", ["m.s.push(m.i.charCodeAt(m.s.pop()))"]),
    "dup": ("duplicate", ["var a=m.s.pop();m.s.push(a,a)"]),
    "drop": ("drop", ["m.s.pop()"]),
    "emit": ("concat", ['m.o+=m.s.pop()+"."']),
    "halt": ("halt|return", ["m.h=1"]),
}
# Two operations in one handler. The operand is that of the one that takes it.
FUSED = {
    ("push", "add"): f"var v={_NEXT};m.s.push(m.s.pop()+v)",
    ("load", "xor"): f"var v=m.l[{_NEXT}];m.s.push(m.s.pop()^v)",
    ("push", "mod"): f"var v={_NEXT};m.s.push(m.s.pop()%v)",
    ("lt", "jz"): f"var t={_NEXT},b=m.s.pop();if(!(m.s.pop()<b))m.p=t",
}
TAKES = {"push", "load", "store", "jump", "jz"}
# The names the handlers are written with above; every build replaces them.
FIELDS, LOCALS = "scplioh", "mabvtK"


@dataclass
class Build:
    script: str
    handlers: dict[str, dict]      # number -> {"name", "words"}
    listing: list[dict]            # offset, opcode, name, operand
    traced: str                    # the script, and a function giving the offsets one input executes


def accepted(parts: tuple[str, ...]) -> list[str]:
    """Every accepted spelling in words: `a+b` for a handler that does both, in order. Where the
    first part only fetches the operand, the second word alone is right too, as SOLVER.md says
    of adding a constant."""
    words = ["+".join(chosen) for chosen in itertools.product(*(OPS[part][0].split("|") for part in parts))]
    if len(parts) == 2 and parts[0] in ("push", "load"):
        words += OPS[parts[1]][0].split("|")
    return vocabulary.or_inverse(words) if parts == ("lt", "jz") else words


def build(program: str, seed: int, fused: bool = False, junk: bool = False) -> Build:
    """`program` is `op operand` steps split by `;`, with `name:` labels. `junk` puts a
    push and drop of a random number before some statements, which moves everything after."""
    rng = random.Random(seed)
    key = rng.randrange(1, 4096)
    table = [((name,), body) for name, (_, bodies) in OPS.items() for body in bodies]
    if fused:
        table += [(parts, body) for parts, body in FUSED.items()]
    rng.shuffle(table)
    used: set[str] = set()
    while len(used) < len(FIELDS) + len(LOCALS):
        used.add(rng.choice(string.ascii_lowercase) + rng.choice(string.ascii_uppercase) + rng.choice(string.digits))
    chosen = sorted(used)
    rng.shuffle(chosen)
    new = dict(zip(FIELDS + LOCALS, chosen))
    pc, key_name = new["p"], new["K"]

    def renamed(text: str) -> str:
        text = re.sub(rf"\bm\.([{FIELDS}])\b", lambda found: "m." + new[found[1]], text)
        return re.sub(rf"(?<![.\w\"])[{LOCALS}]\b", lambda found: new[found[0]], text)
    steps: list[list[str]] = []
    for text in program.replace("\n", ";").split(";"):
        words = text.split()
        while words and words[0].endswith(":"):
            steps.append([words.pop(0)])
        if words:
            if junk and words[0] == "push" and rng.random() < 0.3:
                steps += [["push", str(rng.randrange(1000, 9000))], ["drop"]]
            steps.append(words)
    joined: list[tuple[tuple[str, ...], str | None]] = []
    index = 0
    while index < len(steps):
        first = steps[index]
        pair = (first[0], steps[index + 1][0]) if index + 1 < len(steps) else None
        if fused and pair in FUSED:
            operand = first[1:] or steps[index + 1][1:]
            joined.append((pair, operand[0]))
            index += 2
            continue
        joined.append(((first[0],), first[1] if len(first) > 1 else None))
        index += 1
    labels, offset = {}, 0
    for parts, operand in joined:
        if parts[0].endswith(":"):
            labels[parts[0][:-1]] = offset
        else:
            offset += 1 + any(part in TAKES for part in parts)
    code: list[int] = []
    turns: dict[tuple[str, ...], itertools.count] = {}      # so a repeated operation changes spelling
    listing = []
    for parts, operand in joined:
        if parts[0].endswith(":"):
            continue
        spellings = [n for n, (have, _) in enumerate(table) if have == parts]
        number = spellings[turns.setdefault(parts, itertools.count(rng.randrange(8))).__next__() % len(spellings)]
        line = {"offset": len(code), "opcode": number, "name": "+".join(parts)}
        code.append(number)
        if operand is not None:
            value = labels[operand] if operand in labels else int(operand)
            line["operand"] = value
            code.append(value ^ key)
        listing.append(line)
    bodies = ",\n".join(renamed("function(m){%s}" % body) for _, body in table)
    m = new["m"]
    fields = ",".join(f"{new[field]}:{value}" for field, value in zip(FIELDS, ("[]", "C", "0", "[]", "input", '""', "0")))
    script = (f"var {key_name}={key};\nvar T=[{bodies}];\nvar C={json.dumps(code, separators=(',', ':'))};\n"
              f"function p(input){{var {m}={{{fields}}};while(!{m}.{new['h']})T[{m}.{new['c']}[{m}.{pc}++]]({m});"
              f"return {m}.{new['o']}}}\n")
    handlers = {str(number): {"name": "+".join(parts), "words": accepted(parts)}
                for number, (parts, _) in enumerate(table)}
    traced = script + (f"function traced(input){{var seen={{}};T.forEach(function(f,i){{T[i]=function(m){{"
                       f"seen[m.{pc}-1]=1;f(m)}}}});p(input);return JSON.stringify(Object.keys(seen).map(Number))}}")
    return Build(script, handlers, listing, traced)


# c9: a checksum with a branch on each character.
NAMELESS = """
push 7 ; store 0 ; push 0 ; store 1
top: load 1 ; len ; lt ; jz done
load 1 ; char ; store 2
load 0 ; push 33 ; mul ; load 2 ; add ; push 65521 ; mod ; store 0
load 2 ; push 97 ; lt ; jz upper
load 0 ; push 500 ; add ; load 2 ; sub ; store 0 ; jump next
upper: load 0 ; load 2 ; push 15 ; and ; xor ; store 0
next: load 1 ; push 1 ; add ; store 1 ; jump top
done: load 0 ; emit ; load 0 ; load 1 ; mul ; load 0 ; load 1 ; add ; xor ; push 9973 ; mod ; emit ; halt
"""


# c10: a small mix. The program stays the same in every build; the machine does not.
CHANGING = """
push 4213 ; store 0 ; push 0 ; store 1
top: load 1 ; len ; lt ; jz done
load 0 ; push 31 ; mul ; load 1 ; char ; add ; push 4213 ; xor ; push 100003 ; mod ; store 0
load 1 ; push 1 ; add ; store 1 ; jump top
done: load 0 ; emit ; halt
"""

ROUNDS = [(33, 4211, 50021), (29, 913, 65521), (37, 2741, 40009), (31, 77, 30011), (41, 6007, 20011),
          (43, 1543, 60013), (23, 3301, 10007), (47, 5119, 45007), (19, 881, 35023), (53, 7001, 25013)]
LATE = [(59, 1299, 15013), (61, 2203, 55001), (67, 431, 12007), (71, 3511, 33013)]
LIMIT = 16        # inputs longer than this take the branch the captured run never takes


def long_program() -> str:
    """c11: ten unrolled rounds a character, and four more only for long inputs."""
    def rounds(table: list[tuple[int, int, int]]) -> str:
        return "".join(f"load 0 ; push {a} ; mul ; load 2 ; add ; push {b} ; xor ; push {c} ; mod ; store 0\n"
                       for a, b, c in table)
    return (f"""push 5 ; store 0 ; push 0 ; store 1
    top: load 1 ; len ; lt ; jz done
    load 1 ; char ; store 2
    {rounds(ROUNDS)}
    push {LIMIT} ; len ; lt ; jz short
    {rounds(LATE)}
    load 0 ; push 1000 ; add ; store 0
    short: load 1 ; push 1 ; add ; store 1 ; jump top
    done: load 0 ; emit ; halt""")
