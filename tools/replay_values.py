#!/usr/bin/env python3
"""The values a recipe asks a replay for: checks the recipe, and writes them as JSON.

  tools/replay_values.py <replay folder> [--site N] [--deepest N]

A replay writes what stands at the places of its recipe to `states.bin`.
`tools/replay-recording.py` makes `values.jsonl` of that. This prints the same lines,
all of them, for a replay that is there already. docs/product/replay-tool-v1.md
("Values") says what a line means; the schema is reb-replayed-values-v1.
"""
import argparse
import json
import math
import mmap
import os
from pathlib import Path
import sys

import vm_states
from vm_states import ABSENT, States, What

RECIPE = "reb-replay-values-v1"
SCHEMA = "reb-replayed-values-v1"
# How many objects inside each other a line shows. JSON readers end at some depth, and
# one that a page can reach by a list linked a thousand times would lose the line.
DEEPEST = 30
MOST_OFFSET = (1 << 31) - 1
MOST_RANGE = 65536
SITE_KEYS = {"javascript": {"site", "names", "follow"},
             "wasm": {"module_sha256", "site", "locals", "memory", "globals", "follow"}}


class Wrong(ValueError):
    """What is wrong with a recipe."""


# The recipe.
def number_of(value, least, most, what):
    """A whole number. The guest adapter writes some of them as texts."""
    if isinstance(value, str) and value.lstrip("-").isdecimal():
        value = int(value)
    if type(value) is not int or not least <= value <= most:
        raise Wrong(f"{what} is no number from {least} to {most}")
    return value


def digest_of(value, what):
    if not (isinstance(value, str) and len(value) == 64 and set(value) <= set("0123456789abcdef")):
        raise Wrong(f"{what} is no SHA-256 in small letters")
    return value


def part(of, name, kind, what):
    found = of.get(name)
    if not isinstance(found, kind) or found in ([], {}):
        raise Wrong(f"{what} has no `{name}`")
    return found


class Source:
    """Where an address or a length comes from: a constant, a local, or a way through memory."""

    def __init__(self, given, what):
        if not isinstance(given, dict) or given.get("kind") not in ("constant", "local", "memory-chain"):
            raise Wrong(f"{what} is no constant, local or memory-chain")
        self.kind = given["kind"]
        if self.kind == "constant":
            self.value = number_of(given.get("value"), 0, (1 << 63) - 1, f"the value of {what}")
            return
        self.local = number_of(given.get("local_index"), 0, MOST_OFFSET, f"the local of {what}")
        self.memory, self.offsets = 0, []
        if self.kind == "memory-chain":
            self.memory = number_of(given.get("memory_index"), 0, MOST_OFFSET, f"the memory of {what}")
            self.offsets = [number_of(one, 0, (1 << 63) - 1, f"an offset of {what}")
                            for one in part(given, "offsets", list, what)]

    def read(self, machine):
        if self.kind == "constant":
            return self.value
        value = machine.local(self.local)
        for offset in self.offsets:
            found = None if value is None else machine.memory(self.memory, value + offset, 4)
            value = None if found is None else int.from_bytes(found, "little")
        return value


class Bookmark:
    """The guest's position in its program, and the operation that stands there."""

    def __init__(self, place, what):
        given = part(place, "pc", dict, what)
        self.local = number_of(given.get("local_index"), 0, MOST_OFFSET, f"the local of `pc` in {what}")
        self.adjustment = number_of(given.get("adjustment", 0), -MOST_OFFSET, MOST_OFFSET, f"`adjustment` in {what}")
        self.less_base = given.get("subtract_memory_base") is True
        program = part(place, "bytecode", dict, what)
        self.memory = number_of(program.get("memory_index"), 0, MOST_OFFSET, f"the memory of `bytecode` in {what}")
        self.base = Source(program.get("base"), f"`base` in {what}")
        self.length = Source(program.get("length"), f"`length` in {what}")
        opcode = part(place, "opcode", dict, what)
        self.width = opcode.get("width")
        if self.width not in (1, 2, 4):
            raise Wrong(f"the width of `opcode` in {what} is not 1, 2 or 4")
        self.order = "big" if opcode.get("endian") == "big" else "little"

    def read(self, machine):
        base, length, at = self.base.read(machine), self.length.read(machine), machine.local(self.local)
        if base is None or length is None or at is None:
            return [IS_ABSENT, IS_ABSENT]
        at += self.adjustment - (base if self.less_base else 0)
        code = machine.memory(self.memory, base + at, self.width) if 0 <= at <= length - self.width else None
        return [at, IS_ABSENT if code is None else int.from_bytes(code, self.order)]


class Range:
    def __init__(self, given, what):
        if not isinstance(given, dict):
            raise Wrong(f"{what} is no object")
        self.memory = number_of(given.get("memory_index"), 0, MOST_OFFSET, f"`memory_index` of {what}")
        self.base = Source(given.get("base"), f"`base` of {what}")
        self.adjustment = number_of(given.get("adjustment", 0), -(1 << 62), 1 << 62, f"`adjustment` of {what}")
        self.length = number_of(given.get("length"), 1, MOST_RANGE, f"`length` of {what}")
        self.width = given.get("width", 1)
        if self.width not in (1, 4) or self.length % self.width:
            raise Wrong(f"`width` of {what} is not 1 or 4, or does not divide its length")

    def read(self, machine):
        base = self.base.read(machine)
        found = None if base is None else machine.memory(self.memory, base + self.adjustment, self.length)
        if found is None:
            return IS_ABSENT
        if self.width == 1:
            return list(found)
        return [int.from_bytes(found[at:at + 4], "little", signed=True) for at in range(0, len(found), 4)]


class Site:
    """One place of a recipe. `follows` is one whose values only states.bin has."""

    def __init__(self, language, given, what):
        self.language, self.names = language, []
        if not isinstance(given, dict):
            raise Wrong(f"{what} is no object")
        unknown = sorted(set(given) - SITE_KEYS[language])
        if unknown:
            raise Wrong(f"{what} has `{unknown[0]}`, which no recipe has")
        self.place = part(given, "site", dict, what)
        follow = given.get("follow")
        self.follows = follow is not None
        if self.follows and not (follow is True or isinstance(follow, dict)):
            raise Wrong(f"`follow` of {what} is not `true` or an object")
        if isinstance(follow, dict) and "most_steps" in follow:
            number_of(follow["most_steps"], 1, (1 << 53), f"`most_steps` of {what}")
        (self.javascript if language == "javascript" else self.wasm)(given, what)

    def javascript(self, given, what):
        self.sha256 = digest_of(self.place.get("source_sha256"), f"`source_sha256` of {what}")
        anchor = number_of(self.place.get("anchor_offset"), 0, MOST_OFFSET, f"`anchor_offset` of {what}")
        if self.follows or "function_offset" in self.place:
            number_of(self.place.get("function_offset"), 0, anchor, f"`function_offset` of {what}")
        if not self.follows:
            self.names = part(given, "names", list, what)
            if not all(isinstance(name, str) and name for name in self.names):
                raise Wrong(f"`names` of {what} are not all texts")

    def wasm(self, given, what):
        self.sha256 = digest_of(given.get("module_sha256"), f"`module_sha256` of {what}")
        number_of(self.place.get("dispatch_module_offset"), 8, MOST_OFFSET, f"`dispatch_module_offset` of {what}")
        self.bookmark = Bookmark(self.place, what) if "pc" in self.place else None
        self.locals, self.globals = (
            [number_of(one, 0, MOST_OFFSET, f"one of `{name}` of {what}") for one in self.listed(given, name, what)]
            for name in ("locals", "globals"))
        self.ranges = [Range(one, f"memory {at} of {what}") for at, one in
                       enumerate(self.listed(given, "memory", what))]
        self.names = ([] if self.bookmark is None else ["bookmark", "opcode"]) + [
            *(f"local {one}" for one in self.locals), *(f"range {at}" for at in range(len(self.ranges))),
            *(f"global {one}" for one in self.globals)]
        if not self.names and not self.follows:
            raise Wrong(f"{what} names nothing to read")

    @staticmethod
    def listed(given, name, what):
        found = given.get(name, [])
        if not isinstance(found, list):
            raise Wrong(f"`{name}` of {what} is no list")
        return found


def read_recipe(data):
    """The places of a recipe in the order of their numbers: JavaScript first."""
    try:
        recipe = json.loads(data)
    except (ValueError, RecursionError) as why:
        raise Wrong(f"it is no JSON: {why}") from None
    if not isinstance(recipe, dict) or recipe.get("schema") != RECIPE:
        raise Wrong(f"its schema is not {RECIPE}")
    unknown = sorted(set(recipe) - {"schema", *SITE_KEYS})
    if unknown:
        raise Wrong(f"it has `{unknown[0]}`, which no recipe has")
    sites = []
    for language, _ in SITE_KEYS.items():
        for at, given in enumerate(Site.listed(recipe, language, "the recipe")):
            sites.append(Site(language, given, f"{language} site {at}"))
    if not sites:
        raise Wrong("it names no site")
    return sites


# The values.
IS_ABSENT = {"is": "absent"}
ALONE = {0: IS_ABSENT, 1: {"is": "undefined"}, 5: {"is": "not set yet"}, 16: {"is": "getter"},
         18: {"is": "left out"}}
KINDS = {12: "function", 13: "object", 14: "array", 17: "browser object", 19: "other"}


def text(letters):
    """A text as JSON has it. One with half of a surrogate pair is no text there."""
    try:
        letters.encode()
        return letters
    except UnicodeEncodeError:
        units = letters.encode("utf-16-le", "surrogatepass")
        return {"is": "string", "utf16": [units[at] | units[at + 1] << 8 for at in range(0, len(units), 2)]}


def number(value):
    if math.isfinite(value) and (value != 0 or math.copysign(1, value) > 0):
        return value
    name = "NaN" if value != value else "-0" if value == 0 else "Infinity" if value > 0 else "-Infinity"
    return {"is": "number", "value": name}


class Shown:
    """The state of one site as JSON values."""

    def __init__(self, states, site, wasm, deepest):
        self.states, self.site, self.wasm, self.deepest = states, site, wasm, deepest

    def value(self, place, value, depth=0):
        """|value|, which stands at |place|. A place is None for what holds nothing."""
        states = self.states
        if isinstance(value, vm_states.Int64):
            return {"is": "int64" if self.wasm else "bigint", "value": str(int(value))}
        if isinstance(value, float):
            return number(value)
        if not isinstance(value, What):
            return value
        if value.tag == 10:
            return text(states.text(value.number))
        if value.tag == 8:
            return {"is": "bigint", "value": states.text(value.number)}
        if value.tag == 11:
            return {"is": "symbol", "description": text(states.text(value.number))}
        if value.tag in ALONE:
            return ALONE[value.tag]
        below = {} if place is None else self.below(place)
        inner = {states.text(states.places[one][3]): one for one, _ in below.get(vm_states.INNER, ())}
        kind = states.values.get(inner.get("kind"))
        kind = states.text(kind.number) if isinstance(kind, What) and kind.tag == 10 else ""
        if value.tag == 15:
            way = self.way(value.number)
            return {"is": kind, "same_bytes_as": way} if kind else {"is": "same", "as": way}
        shown = {"is": kind or KINDS[value.tag]}
        if value.tag == 12:
            shown["name"] = text(states.text(value.number))
        if depth >= self.deepest and (below or states.lists.get(place)):
            return {**shown, "deeper": True}
        for name in ("class", "value", "source", "flags", "target"):
            if name in inner:
                shown[name] = self.value(inner[name], states.standing(inner[name]), depth + 1)
        if shown.get("class") == shown["is"]:
            del shown["class"]
        return self.held(shown, value.tag, place, below, inner, depth)

    def below(self, place):
        """What stands below a place now, by the kind of its key: (place, value)."""
        states, found = self.states, {}
        for one in states.below.get(place, ()):
            kind = states.places[one][2]
            value = states.standing(one)
            if value is not ABSENT:
                found.setdefault(kind, []).append((one, value))
        return found

    def held(self, shown, tag, place, below, inner, depth):
        """The properties, items and entries of an object."""
        states = self.states
        is_map = shown["is"] in ("Map", "WeakMap")
        slots = {states.places[one][3]: one for one, _ in below.get(vm_states.ITEM, ())}
        items = [(at, self.value(slots.get(at), item, depth + 1)) for at, item in states.lists.get(place, ())]
        named = below
        if is_map:
            entries = [[text(states.text(states.places[one][3])), self.value(one, value, depth + 1)]
                       for one, value in below.get(vm_states.NAME, ())]
            entries += [[at, item] for at, item in items]
            for one, value in below.get(vm_states.ENTRY, ()):
                key = next(other for other in states.below[one] if states.key(other) == "[key]")
                entries.append([self.value(key, states.standing(key), depth + 1), self.value(one, value, depth + 1),
                                states.places[one][3]])
            shown["entries"] = entries
            named, items = self.below(inner["own"]) if "own" in inner else {}, []
        properties, others = {}, []
        for one, value in named.get(vm_states.NAME, ()):
            name = text(states.text(states.places[one][3]))
            if isinstance(name, str):
                properties[name] = self.value(one, value, depth + 1)
            else:
                others.append([name, self.value(one, value, depth + 1)])
        for key, word in ((vm_states.PRIVATE, "private"), (vm_states.SYMBOL, "symbol")):
            for one, value in named.get(key, ()):
                name = text(states.text(states.places[one][3]))
                others.append([{"is": word, "name" if word == "private" else "description": name},
                               self.value(one, value, depth + 1)])
        if tag == 14 or shown["is"] == "Arguments":
            holes = self.lay(shown, items, states.lists[place].length if place in states.lists else 0)
            if tag == 14 and shown == {"is": "array", "items": shown["items"]} and not (properties or others or holes):
                return shown["items"]
        elif items:
            # To the page the number of an item is the name of a property.
            properties = {**{str(at): item for at, item in items}, **properties}
        if properties or shown["is"] == "object":
            shown["properties"] = properties
        if others:
            shown["others"] = others
        return shown

    @staticmethod
    def lay(shown, items, length):
        """Puts the items of a list in order. True when one is missing."""
        near, holes = [], False
        shown["items"] = near
        for at, item in items:
            if at > len(near) + vm_states.FAR or "far" in shown:
                shown.setdefault("far", []).append([at, item])
                continue
            holes = holes or at > len(near)
            near.extend([{"is": "hole"}] * (at - len(near)))
            near.append(item)
        if len(near) != length:
            shown["length"] = length
        return holes

    def way(self, place):
        """How a place is reached from the names of the recipe."""
        states, way = self.states, []
        while place is not None:
            parent, _, kind, key = states.places[place]
            if kind == vm_states.ITEM:
                way.append(key)
            elif kind in (vm_states.NAME, vm_states.PRIVATE, vm_states.THIS):
                way.append(text(states.key(place)))
            elif kind == vm_states.ENTRY:
                way.append({"entry": key})
            elif kind == vm_states.SYMBOL:
                way.append({"is": "symbol", "description": text(states.text(key))})
            elif kind == vm_states.INNER and states.text(key) != "own":
                way.append({"in": states.text(key)})
            place = parent
        return way[::-1]


class Machine:
    """What a recipe's place in WebAssembly reads of."""

    def __init__(self, states, number):
        self.states = states
        self.places = {(kind, key): place for place in states.below.get(("site", number), ())
                       for _, _, kind, key in [states.places[place]]}

    def standing(self, kind, number):
        place = self.places.get((kind, number))
        return place, ABSENT if place is None else self.states.values.get(place, ABSENT)

    def local(self, number):
        """A local as an address: one of 32 bits has no sign."""
        value = self.standing(vm_states.LOCAL, number)[1]
        if isinstance(value, vm_states.Int64):
            return int(value)
        return value & 0xFFFFFFFF if type(value) is int else None

    def memory(self, number, address, length):
        memory = self.states.memories.get(self.places.get((vm_states.MEMORY_KEY, number)))
        if memory is None or address < 0 or address + length > len(memory):
            return None
        return memory[address:address + length]


# What a line says of a place, the name of that in replay.json, and its kind.
ANSWERS = (("found", "found", bool), ("copies", "copies", int), ("asked", "asked", int), ("offset", "offset", int),
           ("states", "followed", int), ("left_out", "left_out", int), ("problem", "problem", str))


def answers(sites, report):
    """What replay.json says of each place of the recipe, or None for what it does not."""
    told = report.get("values")
    told = told.get("sites") if isinstance(told, dict) else None
    told = told if isinstance(told, list) else []
    found = []
    for at in range(len(sites)):
        answer = told[at] if at < len(told) and isinstance(told[at], dict) else {}
        found.append({name: answer.get(theirs) if type(answer.get(theirs)) is kind else None
                      for name, theirs, kind in ANSWERS})
    return found


def agreed(report):
    """How many states stand before anything in which the replay and the recording differ, and before
    the page read something that the recording does not say."""
    verdict = report.get("verdict")
    if verdict == "matched":
        return math.inf
    told = report.get("values")
    told = told.get("states_agreed") if isinstance(told, dict) else None
    if type(told) is int:
        return told
    return math.inf if verdict == "matched_incomplete" else 0


class Lines:
    """The lines of values.jsonl for one replay."""

    def __init__(self, sites, states, report, deepest=DEEPEST, only=None):
        self.sites, self.states, self.deepest, self.only = sites, states, deepest, only
        self.report, self.agreed = report, agreed(report)
        self.kept = {}  # the JSON of each name, until something below it changes
        self.shown = {at: Shown(states, at, site.language == "wasm", deepest) for at, site in enumerate(sites)}

    def head(self):
        """What the values are of, and what became of each place."""
        sites = []
        for at, (site, answer) in enumerate(zip(self.sites, answers(self.sites, self.report))):
            names, problem = [text(name) for name in site.names], answer["problem"]
            sites.append({"site": at, "language": site.language, "sha256": site.sha256, "names": names,
                          "follow": site.follows, **answer, "problem": None if problem is None else text(problem)})
        return written({"schema": SCHEMA, "verdict": self.report.get("verdict"), "sites": sites})

    def __iter__(self):
        yield self.head()
        for step in self.states:
            if step.site >= len(self.sites):
                raise ValueError("a step at a place that the recipe has not")
            site = self.sites[step.site]
            if site.follows or self.only not in (None, step.site):
                self.kept.clear()
                continue
            values = self.wasm(site) if site.language == "wasm" else self.javascript(site)
            yield (f'{{"site": {step.site}, "step": {step.steps - 1}, "word": {step.word}, "bits": {step.bits}, '
                   f'"agreed": {"true" if step.steps <= self.agreed else "false"}, "values": [{", ".join(values)}]}}\n')

    def javascript(self, site):
        states, values = self.states, []
        top = {states.key(place): place for place in states.below.get(("site", states.site), ())}
        for name in site.names:
            place = top.get(name)
            if place is None:
                values.append(json.dumps(IS_ABSENT))
                continue
            if place in states.changed or place not in self.kept:
                value = self.shown[states.site].value(place, states.standing(place))
                self.kept[place] = json.dumps(value, ensure_ascii=False, allow_nan=False)
            values.append(self.kept[place])
        return values

    def wasm(self, site):
        machine, show = Machine(self.states, self.states.site), self.shown[self.states.site].value
        values = site.bookmark.read(machine) if site.bookmark is not None else []
        values += [show(*machine.standing(vm_states.LOCAL, one)) for one in site.locals]
        values += [one.read(machine) for one in site.ranges]
        values += [show(*machine.standing(vm_states.GLOBAL, one)) for one in site.globals]
        return [json.dumps(value, ensure_ascii=False, allow_nan=False) for value in values]


def written(value):
    return json.dumps(value, ensure_ascii=False, allow_nan=False) + "\n"


def cut(written_states, why):
    """The last line of a file that does not hold every state."""
    return written({"cut": why, "states": written_states})


def opened(file):
    """The bytes of a file of states, without reading them all into memory."""
    size = os.fstat(file.fileno()).st_size
    return mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ) if size else b""


def main(arguments=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("replay", type=Path)
    parser.add_argument("--site", type=int, help="the states of this place alone")
    parser.add_argument("--deepest", type=int, default=DEEPEST,
                        help=f"how many objects inside each other to show ({DEEPEST})")
    options = parser.parse_args(arguments)
    if not 1 <= options.deepest <= 200:
        parser.error("--deepest is from 1 to 200")
    folder = options.replay
    try:
        sites = read_recipe((folder / "input-values.json").read_bytes())
        try:
            report = json.loads((folder / "replay.json").read_bytes())
        except FileNotFoundError:
            report = {}  # a replay that was stopped
        with open(folder / "states.bin", "rb") as file:
            for line in Lines(sites, States(opened(file)), report, options.deepest, options.site):
                sys.stdout.write(line)
    except BrokenPipeError:
        os.dup2(os.open(os.devnull, os.O_WRONLY), sys.stdout.fileno())
        return 1
    except (OSError, ValueError, MemoryError) as why:
        print(f"{folder}: {why}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
