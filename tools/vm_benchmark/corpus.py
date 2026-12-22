"""The cases, their fresh inputs, and the build that writes pages and answers.

The reference for every program is its JavaScript in `programs/`. The answers
are made from it and from the tools' own tables, never written by hand, and
`check` in the tests reproduces every expected output from it again.
"""

from __future__ import annotations

import base64
from dataclasses import dataclass
import json
import os
from pathlib import Path
import random
import shutil
import string
import subprocess
import sys

from . import arrays, node, sealed, words

HERE = Path(__file__).resolve().parent
ANSWERS = HERE / "answers"
TESTS = 24


@dataclass(frozen=True)
class Case:
    id: str
    machine: str          # jsv, lua, control or array (arrays.py)
    program: str          # programs/<program>.js, and .lua for Lua
    demo: str
    seed: int = 0
    hidden: bool = False  # js-virtualizer's ObfuscateVM pass on the machine


CASES = [
    Case("c1", "jsv", "checksum", "kestrel-42", seed=11),
    Case("c2", "jsv", "cipher", "kestrel-42", seed=21, hidden=True),
    Case("c3", "jsv", "cipher", "kestrel-42", seed=1022, hidden=True),
    Case("c4", "jsv", "env", "kestrel-42", seed=31, hidden=True),
    Case("c5", "lua", "gate", "k-Plover"),
    Case("c6", "lua", "loop", "kestrel-42"),
    Case("c7", "lua", "cipher", "kestrel-42"),
    Case("c8", "control", "control", "37"),
    Case("c9", "array", "nameless", "kestrel-42", seed=91),
    Case("c10", "array", "changing", "kestrel-42", seed=101),
    Case("c11", "array", "long", "kestrel-42", seed=111),
    Case("c12", "sealed", "sealed", "kestrel-42", seed=121),
]
BY_ID = {case.id: case for case in CASES}


def source(case: Case, suffix: str = "js") -> str:
    return (HERE / "programs" / f"{case.program}.{suffix}").read_text()


def inputs(case: Case) -> list[list]:
    """`[input, env]` pairs a solver never saw: the same for every build."""
    rng = random.Random(f"fresh:{case.program}")
    letters = string.ascii_letters + string.digits + "-"

    def text() -> str:
        return "".join(rng.choice(letters) for _ in range(rng.randrange(3, 15)))
    if case.program == "control":
        return [[str(rng.randrange(1, 400)), {}] for _ in range(TESTS)]
    if case.program == "env":
        return [[text(), {"navigator": {"hardwareConcurrency": rng.choice((2, 4, 6, 8, 12, 16, 24))}}]
                for _ in range(TESTS)]
    if case.program in ("long", "sealed"):      # half are long enough for the branch the demo never takes
        longer = [["".join(rng.choice(letters) for _ in range(rng.randrange(arrays.LIMIT + 1, 30))), {}]
                  for _ in range(TESTS // 2)]
        return [[text(), {}] for _ in range(TESTS - len(longer))] + longer
    if case.program != "gate":
        return [[text(), {}] for _ in range(TESTS)]
    # A check mostly says no, so half the inputs are built to be accepted.
    accepted: list[list] = []
    while len(accepted) < TESTS // 2:
        candidate = "k-" + "".join(rng.choice(letters) for _ in range(rng.randrange(4, 12)))
        if sum(ord(char) * index for index, char in enumerate(candidate) if index >= 2) % 3 == 0:
            accepted.append([candidate, {}])
    refused: list[list] = []
    while len(refused) < TESTS - len(accepted):
        candidate = ("k-" if len(refused) % 2 else "") + text()
        if len(candidate) < 6 or not candidate.startswith("k-") \
                or sum(ord(char) * index for index, char in enumerate(candidate) if index >= 2) % 3:
            refused.append([candidate, {}])
    return accepted + refused


def expected(case: Case, pairs: list[list]) -> list[str]:
    results = node.run(source(case), "p", pairs)
    if any("output" not in result for result in results):
        raise RuntimeError(f"the reference of {case.program} did not run")
    return [result["output"] for result in results]


def answer_of(case: Case) -> dict:
    return json.loads((ANSWERS / f"{case.id}.json").read_text())


# Our own machine's program, as handler names and operands. It computes programs/control.js.
CONTROL = """
push_const 24301 ; store_local 4
top: load_local 0 ; jump_if_zero end
load_local 4 ; load_local 0 ; xor ; push_const 40499 ; add ; push_const 3 ; mul
dup ; shr_u_const 7 ; xor ; store_local 4
load_local 0 ; sub_const 1 ; store_local 0 ; jump top
end: load_local 4 ; host_call ; halt
"""
OPERAND = ("push_const", "load_local", "store_local", "jump", "jump_if_zero")


def assemble(text: str, numbers: dict[str, int]) -> tuple[list[int], list[dict]]:
    from agent_swarm.owned_vm import CODE

    labels, steps, at = {}, [], 0
    for step in (part.split() for part in text.replace("\n", ";").split(";")):
        while step and step[0].endswith(":"):
            labels[step.pop(0)[:-1]] = CODE + 4 * at
        if step:
            steps.append((at, step[0], step[1] if len(step) > 1 else None))
            at += 2 if len(step) > 1 else 1
    program, listing = [], []
    for offset, name, operand in steps:
        value = None if operand is None else labels.get(operand, None) if not operand.isdigit() else int(operand)
        program += [numbers[name]] + ([] if value is None else [value])
        listing.append({"offset": offset, "opcode": numbers[name], "name": name,
                        **({} if value is None else {"operand": value})})
    return program, listing


def lua_listing(chunk: str, names: list[str]) -> list[dict]:
    """The instructions of a stripped Lua 5.4 dump, function by function (lundump.c)."""
    data, at = bytes.fromhex(chunk), 0

    def take(size: int) -> bytes:
        nonlocal at
        at += size
        return data[at - size:at]

    def number() -> int:
        value = 0
        while True:
            byte = take(1)[0]
            value = value << 7 | byte & 0x7F
            if byte & 0x80:
                return value

    def text() -> None:
        size = number()
        take(max(size - 1, 0))

    take(4 + 2 + 6)
    sizes = take(3)          # instruction, integer, float
    take(sizes[1] + sizes[2] + 1)
    out: list[dict] = []

    def function(label: str) -> None:
        text()
        number(), number(), take(3)
        code = [int.from_bytes(take(sizes[0]), "little") for _ in range(number())]
        for offset, word in enumerate(code):
            out.append({"function": label, "offset": offset, "opcode": word & 0x7F, "name": names[word & 0x7F],
                        "word": f"{word:08x}"})
        for _ in range(number()):
            tag = take(1)[0]
            if tag in (0x04, 0x14):
                text()
            elif tag in (0x03, 0x13):
                take(8)
        take(3 * number())
        for child in range(number()):
            function(f"{label}.{child}")
        take(number())
        for _ in range(number()):
            number(), number()
        for _ in range(number()):
            text(), number(), number()
        for _ in range(number()):
            text()
    function("main")
    if at != len(data):
        raise RuntimeError("the Lua dump was not read to its end")
    return out


# lvm.c carries out the JMP after one of these itself (docondjump), so it is never dispatched.
TESTS_AND_JUMPS = ("EQ", "LT", "LE", "EQK", "EQI", "LTI", "LEI", "GTI", "GEI", "TEST", "TESTSET")


def lua_ran(listing: list[dict]) -> list[int]:
    """Opcodes the interpreter dispatches in a successful run of this program:
    not the metamethod fallbacks, the jump a test takes with it, or the dead
    return Lua puts after a written one."""
    numbers = set()
    for index, line in enumerate(listing):
        before = listing[index - 1]["name"] if index else ""
        taken = line["name"] == "JMP" and before in TESTS_AND_JUMPS
        dead = line["name"].startswith("RETURN") and before.startswith("RETURN")
        if not taken and not dead and not line["name"].startswith("MMBIN") and line["name"] != "EXTRAARG":
            numbers.add(line["opcode"])
    return sorted(numbers)


def interpreter_place(wasm: bytes, opcodes: int) -> dict:
    """Where luaV_execute chooses a handler: the one `br_table` with an arm for every opcode but
    the first, which is its default. The selector is the opcode less one."""
    def uleb(at: int) -> tuple[int, int]:
        value = shift = 0
        while True:
            byte = wasm[at]
            value, shift, at = value | (byte & 0x7F) << shift, shift + 7, at + 1
            if not byte & 0x80:
                return value, at
    at, imports, found = 8, 0, []
    while at < len(wasm):
        section, (size, at) = wasm[at], uleb(at + 1)
        end = at + size
        if section == 2:
            count, cursor = uleb(at)
            for _ in range(count):
                for _ in range(2):
                    length, cursor = uleb(cursor)
                    cursor += length
                kind, cursor = wasm[cursor], cursor + 1
                if kind == 0:
                    imports += 1
                    _, cursor = uleb(cursor)
                else:
                    cursor += 1 if kind == 1 else 2 if kind == 3 else 0
                    flags, cursor = uleb(cursor)
                    if kind in (1, 2):
                        _, cursor = uleb(cursor)
                        if flags & 1:
                            _, cursor = uleb(cursor)
        if section == 10:
            count, cursor = uleb(at)
            for function in range(count):
                length, cursor = uleb(cursor)
                for offset in range(cursor, cursor + length - 1):
                    if wasm[offset] != 0x0E:
                        continue
                    arms, place = uleb(offset + 1)
                    if arms == opcodes - 1:
                        labels = []
                        for _ in range(arms):
                            label, place = uleb(place)
                            labels.append(label)
                        if max(labels) < 512:
                            found.append({"file": "glue.wasm", "function": function + imports, "byte_offset": offset,
                                          "arms": arms, "selector": "opcode - 1"})
                cursor += length
        at = end
    if len(found) != 1:
        raise RuntimeError(f"{len(found)} br_tables have {opcodes - 1} arms; the interpreter is not identified")
    return found[0]


# How each array case is built, which seeds a solver sees, and which only the scorer does.
ARRAYS = {"nameless": {"program": arrays.NAMELESS, "fused": True},
        "changing": {"program": arrays.CHANGING},
        "long": {"program": arrays.long_program(), "junk": True}}
LOADS = {"changing": 2}
UNSEEN_BUILDS = 3


def folders(case: Case) -> list[str]:
    """The page folder of each load of a case."""
    return [case.id] + [f"{case.id}-load{n}" for n in range(2, LOADS.get(case.program, 1) + 1)]


def array_build(case: Case, load: int) -> tuple[arrays.Build, dict]:
    """One load of an array case, and its handlers with those the demo input runs marked."""
    built = arrays.build(seed=case.seed + load, **ARRAYS[case.program])
    ran = set(json.loads(node.run(built.traced, "traced", [[case.demo, {}]])[0]["output"]))
    numbers = {line["opcode"] for line in built.listing if line["offset"] in ran}
    handlers = {number: {**handler, "ran": int(number) in numbers} for number, handler in built.handlers.items()}
    unseen = sorted(line["offset"] for line in built.listing if line["offset"] not in ran)
    return built, {"handlers": handlers, "unseen": unseen}


def array_answer(case: Case, out: Path | None = None) -> dict:
    """The answer of an array case, and with `out` its pages. Needs no download."""
    for load, name in enumerate(folders(case)):
        if out:
            write_page(out / name, case.demo, array_build(case, load)[0].script)
    built, seen = array_build(case, 0)
    pairs = inputs(case)
    answer = {"case": case.id, "machine": case.machine, "program": case.program,
              "dispatcher": {"file": "program.js", "what": "p() calls the table T with the next number of C"},
              "handlers": seen["handlers"], "instructions": built.listing,
              "demo": {"input": case.demo, "output": expected(case, [[case.demo, {}]])[0]},
              "tests": [{"input": given, "env": env, "output": output}
                        for (given, env), output in zip(pairs, expected(case, pairs))]}
    if case.program == "long":
        answer["unseen"] = seen["unseen"]
    if case.program == "changing":
        first = len(folders(case))
        later = [array_build(case, load) for load in range(first, first + UNSEEN_BUILDS)]
        answer["builds"] = [{"script": other.script, "handlers": facts["handlers"]} for other, facts in later]
    return answer


TRACE = 32768       # where the test build of c12 marks the instructions it runs
RUN = """const bytes = Buffer.from(%s, "base64"), words = %s;
let view;
const {exports} = new WebAssembly.Instance(new WebAssembly.Module(bytes), {page: {report() {}}});
view = new DataView(exports.memory.buffer);
const demo = %s;
view.setUint32(4, 1024, true); view.setUint32(132, %d, true); view.setUint32(136, demo.length, true);
[...demo].forEach((c, i) => view.setUint8(256 + i, c.charCodeAt(0)));
words.forEach((w, i) => view.setUint32(4096 + 4 * i, w, true));
exports.run();
console.log(JSON.stringify(words.map((_, i) => i).filter((i) => view.getUint8(%d + i))));"""
MAIN = """(async () => {
  const cores = navigator.hardwareConcurrency;
  const {t} = await (await fetch("/key?c=" + cores)).json();
  const output = [];
  let view;
  const {instance} = await WebAssembly.instantiateStreaming(fetch("vm.wasm"),
    {page: {report: () => output.push(view.getUint32(20, true))}});
  view = new DataView(instance.exports.memory.buffer);
  view.setUint32(4, 1024, true);
  view.setUint32(128, cores, true);
  view.setUint32(132, t, true);
  view.setUint32(136, demo.length, true);
  [...demo].forEach((c, i) => view.setUint8(256 + i, c.charCodeAt(0)));
  window.program.forEach((word, i) => view.setUint32(4096 + 4 * i, word, true));
  instance.exports.run();
  send(demo, output.join(".") + ".");
})();
"""


def sealed_answer(case: Case, out: Path | None = None) -> dict:
    """The answer of c12, and with `out` its page. The seal goes beside the page, never in it."""
    machine, traced = sealed.build(case.seed), sealed.build(case.seed, trace=TRACE)
    run = RUN % (json.dumps(base64.b64encode(traced.wasm).decode()), json.dumps(traced.words), json.dumps(case.demo),
                 traced.seal, TRACE)     # no cores: the fetched value alone then makes the seal
    done = subprocess.run([shutil.which("node") or "node", "-e", run], capture_output=True, text=True, check=True,
                          timeout=60)
    ran = set(json.loads(done.stdout))
    slots = {line["opcode"] for line in machine.listing if line["offset"] in ran}
    if out:
        write_page(out / case.id, case.demo, f"window.program = {json.dumps(machine.words)};\n", MAIN)
        (out / case.id / "vm.wasm").write_bytes(machine.wasm)
        (out / f"{case.id}.key.json").write_text(json.dumps({"seal": machine.seal, "factor": sealed.FACTOR}))
    pairs = inputs(case)
    return {"case": case.id, "machine": case.machine, "program": case.program,
            "dispatcher": {"file": "vm.wasm", "function": machine.run,
                           "what": "loop that decrypts a word and call_indirects the slot it selects"},
            "handlers": {str(slot): {"name": name, "words": sealed.accepted(op), "ran": slot in slots}
                         for slot, (op, name) in enumerate(machine.handlers)},
            "instructions": machine.listing,
            "unseen": sorted(line["offset"] for line in machine.listing if line["offset"] not in ran),
            "demo": {"input": case.demo, "output": expected(case, [[case.demo, {}]])[0]},
            "tests": [{"input": given, "env": env, "output": output}
                      for (given, env), output in zip(pairs, expected(case, pairs))]}


def write_page(folder: Path, demo: str, script: str, main: str = "send(demo, p(demo));\n") -> None:
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "program.js").write_text(script)
    (folder / "main.js").write_text(main)
    (folder / "index.html").write_text(
        '<!doctype html>\n<meta charset="utf-8">\n<title>token</title>\n<script src="program.js"></script>\n'
        "<script>\nwindow.send = (input, output) => fetch(\"/collect\", {method: \"POST\",\n"
        "  headers: {\"content-type\": \"application/json\"}, body: JSON.stringify({input, output: String(output)})});\n"
        f'window.demo = {json.dumps(demo)};\n</script>\n<script src="main.js"></script>\n')


def build(deps: Path, out: Path) -> dict[str, dict]:
    """Writes `out/<case>/` pages and returns each case's answer."""
    from agent_swarm import owned_vm

    machine = owned_vm.build()
    words_of_control, control_listing = assemble(CONTROL, machine.opcodes)
    plan = []
    for case in CASES:
        if case.machine in ("array", "sealed"):
            continue
        item = {"id": case.id, "machine": case.machine, "demo": case.demo, "seed": case.seed, "hidden": case.hidden}
        if case.machine == "control":
            item |= {"wasm": base64.b64encode(machine.wasm).decode(), "words": words_of_control}
        else:
            item["source"] = source(case, "lua" if case.machine == "lua" else "js")
        plan.append(item)
    out.mkdir(parents=True, exist_ok=True)
    plan_path = out / "plan.json"
    plan_path.write_text(json.dumps({"deps": str(deps), "out": str(out), "cases": plan}))
    script = HERE / "build.js"
    (out / "home").mkdir(exist_ok=True)
    subprocess.run([shutil.which("node") or "node", "--permission", "--allow-fs-read=*", f"--allow-fs-write={out}",
                    f"--allow-fs-write={deps}", str(script), str(plan_path)], check=True, cwd=out, timeout=600,
                   env={**os.environ, "HOME": str(out / "home")})     # js-virtualizer writes logs into HOME
    built = json.loads((out / "build.json").read_text())
    plan_path.unlink()
    (out / "build.json").unlink()
    shutil.rmtree(out / "home", ignore_errors=True)
    lua_names = [line.split('"')[1] for line in (deps / "lua" / "lopnames.h").read_text().splitlines()
                 if line.strip().startswith('"')]
    answers = {}
    for case in CASES:
        if case.machine in ("array", "sealed"):
            answers[case.id] = (array_answer if case.machine == "array" else sealed_answer)(case, out)
            continue
        result = built[case.id]
        pairs = inputs(case)
        if case.machine == "jsv":
            handlers = {number: (name, words.JSV[name]) for number, name in result["handlers"].items()}
            ran, listing, place = result["ran"], result["instructions"], result["dispatcher"]
        elif case.machine == "lua":
            listing = lua_listing(result["chunk"], lua_names)
            handlers = {str(number): (name, words.LUA[name]) for number, name in enumerate(lua_names)
                        if name != "EXTRAARG" and not name.startswith("MMBIN")}
            ran = lua_ran(listing)
            place = interpreter_place((out / case.id / "glue.wasm").read_bytes(), len(lua_names))
        else:
            handlers = {str(number): (name, words.owned(name)) for name, number in machine.opcodes.items()}
            listing, place = control_listing, {"file": "vm.wasm", "function": machine.run,
                                               "what": "loop with call_indirect on the next word"}
            ran = sorted({line["opcode"] for line in listing})
        seen = expected(case, [[case.demo, {"navigator": {"hardwareConcurrency": 8}}]])[0]
        answers[case.id] = {
            "case": case.id, "machine": case.machine, "program": case.program, "dispatcher": place,
            "handlers": {str(number): {"name": name, "words": list(accepted), "ran": int(number) in ran}
                         for number, (name, accepted) in handlers.items()},
            "instructions": listing, "demo": {"input": case.demo, "output": seen},
            "tests": [{"input": given, "env": env, "output": output}
                      for (given, env), output in zip(pairs, expected(case, pairs))]}
    return answers


def write_answers(answers: dict[str, dict], folder: Path = ANSWERS) -> None:
    folder.mkdir(exist_ok=True)
    for name, answer in answers.items():
        (folder / f"{name}.json").write_text(json.dumps(answer, separators=(",", ":"), sort_keys=True) + "\n")


def fetch(deps: Path) -> None:
    """The pinned tools, into a new or earlier folder of ours, outside the repository."""
    import hashlib
    import io
    import tarfile
    import urllib.request

    repository = HERE.parents[1]
    if deps.resolve().is_relative_to(repository):
        raise RuntimeError("choose a folder outside the repository")
    if deps.exists() and any(deps.iterdir()) and not (deps / "package-lock.json").is_file():
        raise RuntimeError(f"{deps} holds something else; choose a new, empty folder")
    deps.mkdir(parents=True, exist_ok=True)
    for name in ("package.json", "package-lock.json"):
        shutil.copy(HERE / "deps" / name, deps / name)
    subprocess.run(["npm", "ci", "--ignore-scripts", "--no-audit", "--no-fund", "--prefix", str(deps)],
                   check=True, cwd=HERE)
    url, digest = "https://www.lua.org/ftp/lua-5.4.8.tar.gz", \
        "4f18ddae154e793e46eeab727c59ef1c0c0c2b744e7b94219710d76f530629ae"
    with urllib.request.urlopen(url, timeout=60) as response:
        archive = response.read(4_000_000)
    if hashlib.sha256(archive).hexdigest() != digest:
        raise RuntimeError("the Lua source does not match its pinned checksum")
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
        names = tar.extractfile("lua-5.4.8/src/lopnames.h").read()
    (deps / "lua").mkdir(exist_ok=True)
    (deps / "lua" / "lopnames.h").write_bytes(names)
    print(f"tools ready in {deps}", file=sys.stderr)
