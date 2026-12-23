"""Checks what reb-replay reads of the values a recipe names: every value that a page of
V8's tests logged while it was recorded is the one a line of values.jsonl has.

tools/check-native-replays.py runs these on the recordings the tests left. The pages of
the later ones write what they log as the reader should: test-reb-replay-values.cc has
them, and docs/product/replay-tool-v1.md ("Values") what a line means.
"""
import hashlib
import json

from followed_replay_checks import SCHEMA, utf16
import replay_values
from vm_states import States

# A call of the browser's `n` in the module of the machine with globals comes just before.
GLOBALS_DISPATCH = 147
# For each page the places it logs at, in the order of its numbers for them.
PAGES = {
    "copies-of-a-script": [("switch (op)", ["at", "op", "value"])],
    "other-forms": [
        ("k === 0", ["ip", "k", "a", "b", "text"]),
        ("switch (op) {\n      case 0: value", ["ip", "op", "value"]),
        ("switch (op) {\n        case 0: this", ["this", "op"]),
        ("switch (what)", ["topAt", "topSum", "topStack", "topSet", "what", "nowhere"]),
        ("switch (code) {\n        case 0: made", ["made", "inside", "code", "sum"]),
        ("switch (code) { case 0: ++sum", ["at", "code", "sum", "own", "lost", "unused", "later"]),
        ("switch (now + 0)", ["place", "total", "now"])],
    "kinds-of-values": [("switch (k)", ["k", "x"])],
}


def javascript_recipe(folder, places):
    """A recipe of |places|, (text there, names), in the scripts of a recording."""
    scripts = [path.read_bytes().decode() for path in (folder / "scripts").glob("*.js")]
    # A text that a page compiles stands between backticks there, and is the shorter one.
    sources = sorted(scripts + [text for script in scripts for text in script.split("`")[1::2]], key=len)
    sites = []
    for marker, names in places:
        source = next(text for text in sources if marker in text)
        sites.append({"names": names, "site": {
            "source_sha256": hashlib.sha256(utf16(source)).hexdigest(),
            "anchor_offset": len(utf16(source[:source.index(marker)])) // 2}})
    return {"schema": SCHEMA, "javascript": sites}


def stack_recipe(module):
    """The bookmark, the opcode, the height and the top of the machine in the older Wasm test."""
    return {"schema": SCHEMA, "wasm": [{
        "module_sha256": hashlib.sha256(module).hexdigest(),
        "site": {"dispatch_module_offset": 129, "pc": {"local_index": 1},
                 "bytecode": {"memory_index": 0, "base": {"kind": "constant", "value": 0},
                              "length": {"kind": "constant", "value": 1024}},
                 "opcode": {"width": 1, "endian": "little"}},
        "locals": [3, 2],
        "memory": [{"memory_index": 0, "base": {"kind": "local", "local_index": 2},
                    "adjustment": 1020, "length": 4, "width": 4}]}]}


def globals_recipe(module):
    return {"schema": SCHEMA, "wasm": [{
        "module_sha256": hashlib.sha256(module).hexdigest(), "site": {"dispatch_module_offset": GLOBALS_DISPATCH},
        "locals": [1, 2], "globals": [0, 1, 2, 3, 4, 5]}]}


def refused(constant):
    raise ValueError(f"{constant} is no JSON")


def lines_of(replays, folder, recipe, name=None):
    """What the program answers with |recipe|, and the lines of values.jsonl."""
    path = replays.scratch / f"recipe-{replays.count}-{folder.name}.json"
    path.write_text(json.dumps(recipe))
    answer = replays.run(folder, name or folder.name, "--values", str(path))
    assert (answer["out"] / "states.bin").is_file(), answer
    states = States((answer["out"] / "states.bin").read_bytes())
    lines = [line.encode() for line in replay_values.Lines(replay_values.read_recipe(path.read_bytes()), states, answer)]
    head, *read = [json.loads(line, parse_constant=refused) for line in lines]
    assert states.ended is not None and [state["step"] for state in read] == list(range(len(read))), states.ended
    places = [(state["word"], state["bits"]) for state in read]
    assert places == sorted(places), folder.name
    assert len(read) == sum(site["states"] for site in head["sites"]), head
    return answer, head, read


def truth_of(folder):
    # A text can hold what str.splitlines() takes for the end of a line.
    return [json.loads(line) for line in (folder / "truth.jsonl").read_text().split("\n") if line]


def plain(value):
    """A value as the pages that log plain JSON write it."""
    if isinstance(value, list):
        return [plain(one) for one in value]
    if not isinstance(value, dict):
        return value
    assert value["is"] in ("object", "Int32Array", "Float64Array", "Uint8Array"), value
    return (plain(value["items"]) if "items" in value else
            {name: plain(one) for name, one in value["properties"].items()})


def check(replays, folder, recipe, as_logged, verdict, least=30):
    """Every state the page logged is the state the replay read, in order."""
    answer, head, read = lines_of(replays, folder, recipe)
    assert answer["verdict"] == head["verdict"] == verdict, answer
    assert all(state["agreed"] is True for state in read), folder.name
    truth = truth_of(folder)
    for step, (was, state) in enumerate(zip(truth, read)):
        assert was == as_logged(state), (folder.name, step, was, as_logged(state))
    assert len(truth) == len(read) > least, (folder.name, len(truth), len(read))
    print(f"  {folder.name}: {len(read)} dispatches read, every value the one the page logged", flush=True)
    return len(read)


def check_after_it_left(replays, stack, broken, recipe):
    """|broken| is |stack|, a light recording, without its last call. The machine goes on
    from there until it calls, and what is read meanwhile is marked."""
    answer, head, read = lines_of(replays, broken, recipe, stack.name)
    assert answer["verdict"] == head["verdict"] == "left", answer
    agreed = sum(1 for state in read if state["agreed"])
    assert 0 < agreed < len(read) and all(state["agreed"] for state in read[:agreed]), (agreed, len(read))
    assert [plain(state["values"]) for state in read[:agreed]] == truth_of(stack)[:agreed]
    print(f"  a replay that left: {agreed} of {len(read)} states agreed, the rest is marked", flush=True)
    return [agreed, len(read)]


def check_not_there(replays, stack, recipe):
    """Places that no script has, or that V8 cannot pause at, are told and change nothing else."""
    place = recipe["javascript"][0]
    digest = place["site"]["source_sha256"]
    other = {**recipe, "javascript": [
        place, {**place, "site": {"source_sha256": "0" * 64, "anchor_offset": 5}},
        {**place, "site": {"source_sha256": digest, "anchor_offset": 1 << 20}}]}
    answer, head, read = lines_of(replays, stack, other)
    assert answer["verdict"] == "matched" and [plain(state["values"]) for state in read] == truth_of(stack), answer
    told = [(site["found"], site["copies"], site["states"], site["problem"]) for site in head["sites"]]
    assert told == [(True, 1, len(read), ""), (False, 0, 0, ""), (False, 1, 0, "the script ends before this place")], told
    return told


def check_all(replays, folders, module_bytes, verdict_of, altered):
    """|module_bytes| and |verdict_of| read a folder's stream, |altered| gives a copy of a
    light recording that lacks a call. Each page was recorded twice, whole and light."""
    def machine(name, light=""):
        return folders / f"host-inputs-{light}Replay-values-{name}"

    def noted(state):
        return {"site": state["site"], "values": state["values"]}

    def named(state):
        return plain(state["values"])

    pages = {
        "stack-machine": ([("switch (op)", ["pc", "op", "sp", "count", "limit", "stack"])], named),
        "handler-table": ([("handler(code);", ["pc", "acc", "steps", "regs", "frame"])], named),
        **{name: (places, noted) for name, places in PAGES.items()}}
    recipes = {name: (javascript_recipe(machine(name), places), as_logged)
               for name, (places, as_logged) in pages.items()}
    # The page logs the bookmark once it has moved past the opcode, which local 3 has too.
    recipes["wasm-machine"] = stack_recipe(module_bytes(machine("wasm-machine"))), lambda state: [
        state["values"][0], state["values"][2], state["values"][3], state["values"][4][0]]
    recipes["wasm-globals"] = globals_recipe(module_bytes(machine("wasm-globals"))), noted
    done = {}
    for name, (recipe, as_logged) in recipes.items():
        for light in ("", "Light-"):
            folder = machine(name, light)
            done[folder.name] = check(replays, folder, recipe, as_logged, verdict_of(folder))
    stack, recipe = machine("stack-machine", "Light-"), recipes["stack-machine"][0]
    done["left"] = check_after_it_left(replays, stack, altered(stack), recipe)
    done["not there"] = check_not_there(replays, stack, recipe)
    return done
