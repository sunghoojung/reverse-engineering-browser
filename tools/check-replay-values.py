#!/usr/bin/env python3
"""Checks tools/replay_values.py: what it makes of a recipe, and of a states.bin.

What a replay really leaves is checked with the program (tools/named_replay_checks.py).
Here the files are made by hand: each kind of value, and the files that a program which
ran hostile code could leave.
"""
import contextlib
import io
import json
from pathlib import Path
import random
import tempfile

import made_states as made
from made_states import Made, real, same, whole
import replay_values
from vm_states import States

DIGEST = "ab" * 32
SITE = {"site": {"source_sha256": DIGEST, "anchor_offset": 9}, "names": ["x"]}
WASM = {"module_sha256": DIGEST, "site": {"dispatch_module_offset": 129}, "locals": [0]}
RANGE = {"memory_index": 0, "base": {"kind": "local", "local_index": 0}, "length": 4}
ADAPTER = {"dispatch_module_offset": 129, "pc": {"local_index": 1, "adjustment": -1},
           "bytecode": {"memory_index": 0, "base": {"kind": "constant", "value": 2},
                        "length": {"kind": "constant", "value": 4}},
           "opcode": {"width": 2, "endian": "big"}}


def recipe(javascript=(), wasm=(), **more):
    return {"schema": "reb-replay-values-v1", "javascript": list(javascript), "wasm": list(wasm), **more}


def strict(line):
    def refused(constant):
        raise AssertionError(f"{constant} is no JSON")
    return json.loads(line.encode(), parse_constant=refused)


def shown(data, given, report=None, deepest=replay_values.DEEPEST):
    sites = replay_values.read_recipe(json.dumps(given))
    return [strict(line) for line in replay_values.Lines(sites, States(data), report or {}, deepest)]


def check_recipes():
    for good in (recipe([SITE]), recipe([], [WASM]), recipe([SITE, {**SITE, "names": ["this", "a b"]}], [WASM]),
                 recipe([{"site": {**SITE["site"], "function_offset": "3"}, "follow": True}]),
                 recipe([], [{"module_sha256": DIGEST, "site": ADAPTER, "memory": [RANGE], "globals": ["4"]}])):
        assert replay_values.read_recipe(json.dumps(good)), good
    for bad, why in (
            ("[", "no JSON"), ("[" * 100000, "no JSON"), ("[]", "schema"), ({"schema": "reb-replay-values-v2"}, "schema"),
            (recipe(), "names no site"), (recipe(wasmm=[]), "`wasmm`"), (recipe([{**SITE, "typo": 1}]), "`typo`"),
            (recipe([5]), "no object"), (recipe({"a": 1}.items()), "no object"),
            (recipe([{**SITE, "names": []}]), "`names`"), (recipe([{**SITE, "names": ["x", 5]}]), "not all texts"),
            (recipe([{"names": ["x"]}]), "`site`"),
            (recipe([{"site": {"source_sha256": DIGEST.upper(), "anchor_offset": 9}, "names": ["x"]}]), "SHA-256"),
            (recipe([{"site": {"source_sha256": DIGEST, "anchor_offset": -1}, "names": ["x"]}]), "anchor_offset"),
            (recipe([{"site": {"source_sha256": DIGEST, "anchor_offset": True}, "names": ["x"]}]), "anchor_offset"),
            (recipe([{"site": {"source_sha256": DIGEST, "anchor_offset": 1 << 40}, "names": ["x"]}]), "anchor_offset"),
            (recipe([{"site": SITE["site"], "follow": True}]), "function_offset"),
            (recipe([{"site": SITE["site"], "follow": "yes"}]), "`follow`"),
            (recipe([], [{**WASM, "locals": []}]), "names nothing"), (recipe([], [{**WASM, "globals": 3}]), "no list"),
            (recipe([], [{**WASM, "memory": [{**RANGE, "length": 65537}]}]), "`length`"),
            (recipe([], [{**WASM, "memory": [{**RANGE, "width": 3}]}]), "`width`"),
            (recipe([], [{**WASM, "memory": [{**RANGE, "base": {"kind": "global"}}]}]), "memory-chain"),
            (recipe([], [{**WASM, "site": {**ADAPTER, "opcode": {"width": 3}}}]), "width")):
        try:
            replay_values.read_recipe(bad if isinstance(bad, str) else json.dumps(bad))
        except replay_values.Wrong as wrong:
            assert why in str(wrong), (bad, str(wrong))
        else:
            raise AssertionError(f"accepted {bad}")


def check_values():
    """Values that no page of the program's own checks has, or not at such a place."""
    file = Made()
    file.step()
    x = file.put(None, made.NAME, "x", made.OBJECT)
    file.put(x, made.INNER, "class", file.said("Machine"))
    file.put(x, made.NAME, "left", made.LEFT_OUT)
    file.put(x, made.NAME, "gone", made.ABSENT)
    file.put(x, made.NAME, "early", made.NOT_SET)
    file.put(x, made.NAME, "outside", made.OUTSIDE)
    file.put(x, 57, 5, whole(1))  # a kind of key that a later version may have
    bare = file.put(x, made.NAME, "bare", made.LIST)
    file.items(bare, 5000, [(0, [whole(1)]), (4000, [whole(2), made.UNDEFINED])])
    file.put(x, made.NAME, "again", same(bare))
    view = file.put(x, made.NAME, "view", same(bare))
    file.put(view, made.INNER, "kind", file.said("DataView"))
    file.put(x, made.PRIVATE, "#n", real(float("nan")))
    file.put(x, made.PRIVATE, "\ud800", made.NULL)
    file.step()
    file.set(bare, whole(7))
    file.step()
    file.set(bare, made.LIST)
    file.items(bare, 1, [])
    file.step()
    file.set(x, made.NOT_SET)
    head, *lines = shown(file.end(), recipe([{**SITE, "names": ["x", "y"]}]), {"verdict": "left", "values": {
        "states_agreed": 2, "sites": [{"found": True, "copies": 2, "asked": 9, "offset": 5, "followed": 4,
                                       "left_out": 1, "problem": "\ud800"}]}})
    assert head == {"schema": "reb-replayed-values-v1", "verdict": "left", "sites": [
        {"site": 0, "language": "javascript", "sha256": DIGEST, "names": ["x", "y"], "follow": False, "found": True,
         "copies": 2, "asked": 9, "offset": 5, "states": 4, "left_out": 1,
         "problem": {"is": "string", "utf16": [0xD800]}}]}, head
    first = {"is": "object", "class": "Machine", "properties": {
        "left": {"is": "left out"}, "early": {"is": "not set yet"}, "outside": {"is": "browser object"},
        "bare": {"is": "array", "items": [1], "far": [[4001, 2], [4002, {"is": "undefined"}]], "length": 5000},
        "again": {"is": "same", "as": ["x", "bare"]}, "view": {"is": "DataView", "same_bytes_as": ["x", "bare"]}},
        "others": [[{"is": "private", "name": "#n"}, {"is": "number", "value": "NaN"}],
                   [{"is": "private", "name": {"is": "string", "utf16": [0xD800]}}, None]]}
    second = {**first, "properties": {**first["properties"], "bare": 7}}
    third = {**first, "properties": {**first["properties"], "bare": [1]}}
    absent = {"is": "absent"}
    assert [line["values"] for line in lines] == [
        [first, absent], [second, absent], [third, absent], [{"is": "not set yet"}, absent]], lines
    assert [(line["step"], line["word"], line["agreed"]) for line in lines] == [
        (0, 2, True), (1, 4, True), (2, 6, False), (3, 8, False)], lines


def check_deep():
    """A list that is linked a thousand times ends where the line says so."""
    file = Made()
    file.step()
    below = file.put(None, made.NAME, "x", made.OBJECT)
    for _ in range(1000):
        below = file.put(below, made.NAME, "next", made.OBJECT)
    data = file.end()
    for deepest in (3, 200):
        value, depth = shown(data, recipe([SITE]), deepest=deepest)[1]["values"][0], 0
        while "deeper" not in value:
            value, depth = value["properties"]["next"], depth + 1
        assert depth == deepest and value == {"is": "object", "deeper": True}, (depth, value)


def check_wasm():
    file = Made()
    file.step()
    local = [file.put(None, made.LOCAL, at, value) for at, value in enumerate(
        (whole(8), whole(1), made.int64(-1), whole(-4)))]
    memory = file.place(None, made.MEMORY, 0)
    file.memory(memory, 16, [(2, b"\x01\x02\x03\x04"), (2, b"\xff\xff\xff\x7f")])
    file.put(None, made.GLOBAL, 0, real(-0.0))
    file.step()
    file.set(local[1], whole(4))
    sources = [RANGE, {**RANGE, "width": 4},
               {**RANGE, "base": {"kind": "local", "local_index": 3}},  # 0xfffffffc, and no address before 0
               {**RANGE, "base": {"kind": "memory-chain", "memory_index": 0, "local_index": 1,
                                  "offsets": [100]}},
               {**RANGE, "base": {"kind": "constant", "value": 14}}]
    head, *lines = shown(file.end(), recipe([], [{"module_sha256": DIGEST, "site": ADAPTER, "locals": [2, 9],
                                                  "memory": sources, "globals": [0, 7]}]))
    absent = {"is": "absent"}
    assert head["sites"][0]["sha256"] == DIGEST and head["sites"][0]["names"] == [
        "bookmark", "opcode", "local 2", "local 9", "range 0", "range 1", "range 2", "range 3", "range 4",
        "global 0", "global 7"], head
    rest = [{"is": "int64", "value": "-1"}, absent, [255, 255, 255, 127], [0x7FFFFFFF], absent, absent, absent,
            {"is": "number", "value": "-0"}, absent]
    assert [line["values"] for line in lines] == [[0, 0x0102, *rest], [3, absent, *rest]], lines


def check_hostile():
    """A file that makes no sense ends in ValueError, whatever is in it, and never in a wrong line."""
    file = Made()
    file.step()
    x = file.put(None, made.NAME, "x", made.LIST)
    file.items(x, 3, [(0, [whole(5), made.ABSENT, file.said("a")])])
    file.step()
    file.items(x, 3, [(1, [whole(6)])])
    data = file.end()
    whole_file = shown(data, recipe([SITE]))
    assert [line["values"] for line in whole_file[1:]] == [
        [{"is": "array", "items": [5, {"is": "hole"}, "a"]}], [[5, 6, "a"]]], whole_file
    # A replay that was stopped, at each byte: whole steps, as many as are there.
    for end in range(8, len(data)):
        states = States(data[:end])
        steps = [line for line in replay_values.Lines(
            replay_values.read_recipe(json.dumps(recipe([SITE]))), states, {})][1:]
        assert states.ended is None and [strict(line) for line in steps] == whole_file[1:1 + len(steps)], end
    for bad in (b"", b"REBSTAT2" + data[8:], data + b"\x00", data[:-2] + b"\x09\x00",
                data[:8] + b"\x05\x07\x01\x00\x00\x00\x09\x01\x00",  # a site the recipe has not
                data[:8] + b"\x06\x00\x01", data[:8] + b"\x03\x00\x01a", data[:8] + b"\x04\x09\x00\x00",
                data[:8] + b"\x05" + b"\xff" * 11, data[:8] + b"\x0a",
                data[:8] + b"\x04\x00\x00\x01\x00\x07\x00" + made.unsigned(1 << 60) + b"\x01\x00"
                + made.unsigned(1 << 59) + b"\x02\x01",  # 2^59 items
                data[:8] + b"\x04\x00\x00\x06\x00\x08\x00" + made.unsigned(1 << 62) + b"\x00"):
        try:
            shown(bad, recipe([SITE]))
        except ValueError:
            continue
        raise AssertionError(f"no complaint of {bad[:40]}")
    # Any byte may be another one.
    chance = random.Random(0)
    for _ in range(4000):
        other = bytearray(data)
        for _ in range(chance.randrange(1, 4)):
            other[chance.randrange(8, len(other))] = chance.randrange(256)
        with contextlib.suppress(ValueError):
            shown(bytes(other), recipe([SITE]))


def check_command(folder):
    file = Made()
    file.step()
    file.put(None, made.NAME, "x", file.said("\u2028"))
    file.step(site=1)
    file.put(None, made.NAME, "y", whole(2), site=1)
    (folder / "states.bin").write_bytes(file.end())
    (folder / "input-values.json").write_text(json.dumps(recipe([SITE, {**SITE, "names": ["y"]}])))
    for more, values in (([], [["\u2028"], [2]]), (["--site", "1"], [[2]])):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            assert replay_values.main([str(folder), *more]) == 0
        head, *lines = map(strict, out.getvalue().rstrip("\n").split("\n"))
        assert head["verdict"] is None and [line["values"] for line in lines] == values, lines
        assert not any(line["agreed"] for line in lines), lines
    (folder / "states.bin").write_bytes(b"")
    said = io.StringIO()
    with contextlib.redirect_stderr(said), contextlib.redirect_stdout(io.StringIO()):
        assert replay_values.main([str(folder)]) == 1
    assert "not a file of states" in said.getvalue(), said.getvalue()


def main():
    check_recipes()
    check_values()
    check_deep()
    check_wasm()
    check_hostile()
    with tempfile.TemporaryDirectory() as folder:
        check_command(Path(folder))
    print("PASS the values of a replay are JSON, each as what it is, and a broken file is refused")


if __name__ == "__main__":
    main()
