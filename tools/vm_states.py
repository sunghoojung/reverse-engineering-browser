"""Reads states.bin, what a replay that follows a dispatcher writes.

protocol/vm-states-v1.md is the contract. This is the plain reader the checks use:
it keeps the whole state and applies one step after the other. The backend has its
own, which reads any step without the ones before it.
"""
import struct

MAGIC = b"REBSTAT1"
SITE, TEXT, TEXT_AFTER, PLACE, STEP, SET, ITEMS, MEMORY, END = range(1, 10)
NAME, ITEM, THIS, CLOSURE, LOCAL, GLOBAL, MEMORY_KEY, PRIVATE, PROTOTYPE, ENTRY = range(10)
KEY_WORDS = {THIS: "this", CLOSURE: "(closure)", LOCAL: "local", GLOBAL: "global", MEMORY_KEY: "memory",
             PROTOTYPE: "(prototype)", ENTRY: "entry"}
WORDS = {0: "absent", 1: "undefined", 2: "null", 3: "true", 4: "false", 5: "not set", 11: "symbol", 12: "function",
         13: "object", 14: "list", 15: "same as", 16: "accessor", 17: "outside", 18: "left out", 19: "other"}
PLAIN = {1: None, 2: None, 3: True, 4: False}


class What:
    """A value that is no number, text or truth value: what kind of thing stands there."""

    def __init__(self, tag, number=0):
        self.tag, self.number, self.word = tag, number, WORDS[tag]

    def __eq__(self, other):
        return isinstance(other, What) and (self.tag, self.number) == (other.tag, other.number)

    def __hash__(self):
        return hash((self.tag, self.number))

    def __repr__(self):
        return f"<{self.word}{' ' + str(self.number) if self.tag == 15 else ''}>"


ABSENT = What(0)


class States:
    """The steps of one file, in order: `for step in States(data)` gives the state itself."""

    def __init__(self, data):
        if data[:8] != MAGIC:
            raise ValueError("not a file of states")
        self.data, self.at = data, 8
        self.sites, self.texts, self.places = {}, [], []
        self.values, self.lists, self.memories = {}, {}, {}
        self.site = self.word = self.bits = self.depth = 0
        self.pick = None
        self.steps = 0
        self.ended = None  # (steps, values left out), when the file has its end

    def byte(self):
        self.at += 1
        return self.data[self.at - 1]

    def unsigned(self):
        value = shift = 0
        while True:
            byte = self.byte()
            value |= (byte & 0x7F) << shift
            if byte < 0x80:
                return value
            shift += 7

    def signed(self):
        value = self.unsigned()
        return (value >> 1) ^ -(value & 1)

    def bytes(self, count):
        self.at += count
        if self.at > len(self.data):
            raise ValueError("the file ends inside a record")
        return self.data[self.at - count:self.at]

    def text(self):
        return self.bytes(self.unsigned()).decode("utf-8", "surrogatepass")

    def value(self):
        tag = self.byte()
        if tag in PLAIN:
            return PLAIN[tag]
        if tag in (6, 9):
            return self.signed()
        if tag == 7:
            return struct.unpack("<d", self.bytes(8))[0]
        if tag == 8:
            return int(self.texts[self.unsigned()], 0)
        if tag == 10:
            return self.texts[self.unsigned()]
        return What(tag, self.unsigned() if tag in (11, 12, 15) else 0)

    def path(self, place):
        """The keys from the top to a place: names, item numbers and words."""
        parent, _, kind, key = self.places[place]
        word = self.texts[key] if kind in (NAME, PRIVATE) else key if kind == ITEM else KEY_WORDS[kind]
        if kind in (LOCAL, GLOBAL, MEMORY_KEY, ENTRY):
            word += str(key)
        return (() if parent is None else self.path(parent)) + (word,)

    def find(self, *path, site=0):
        """The place with these keys, the innermost of several with one name; `None` when there is none."""
        parent = None
        for key in path:
            for number, (up, of, kind, own) in enumerate(self.places):
                if up != parent or (up is None and of != site):
                    continue
                if self.path(number)[-1] == key:
                    parent = number
                    break
            else:
                return None
        return parent

    def read(self, *path, site=0):
        """What stands at a path, whole: a list as a list, an object as a dictionary."""
        place = self.find(*path, site=site)
        return ABSENT if place is None else self.whole(place)

    def whole(self, place):
        return self.opened(place, self.values.get(place, ABSENT))

    def opened(self, place, value):
        """A value with what it holds, which stands at the places below |place|."""
        if not isinstance(value, What):
            return value
        if value.word == "same as":
            return self.whole(value.number) if value.number in self.values else self.item(value.number)
        if value.word not in ("object", "list"):
            return value
        below = {self.path(number)[-1]: number for number, one in enumerate(self.places) if one[0] == place}
        items = [self.opened(below.get(at), item) for at, item in enumerate(self.lists.get(place, []))]
        if value.word == "list":
            return items
        held = {name: self.whole(number) for name, number in below.items() if self.values.get(number, ABSENT) != ABSENT}
        held.update({at: item for at, item in enumerate(items) if item != ABSENT})
        return held

    def item(self, place):
        """An item of a list stands in the list, and not at its own place."""
        parent, _, _, at = self.places[place]
        return self.opened(place, self.lists[parent][at])

    def __iter__(self):
        open_step = False
        while self.at < len(self.data):
            kind = self.byte()
            if kind == STEP:
                if open_step:
                    yield self
                self.site = self.unsigned()
                self.word += self.unsigned()
                self.bits, self.depth = self.unsigned(), self.unsigned()
                self.pick = self.signed() if self.byte() else None
                self.steps += 1
                open_step = True
            else:
                self.record(kind)
        if open_step:
            yield self

    def record(self, kind):
        if kind == SITE:
            number, wasm = self.unsigned(), self.byte()
            self.sites[number] = {"wasm": bool(wasm), "sha256": self.text(), "asked": self.unsigned(),
                                  "paused": self.unsigned()}
        elif kind == TEXT:
            self.texts.append(self.text())
        elif kind == TEXT_AFTER:
            before = self.unsigned()
            self.texts.append(self.texts[before] + self.text())
        elif kind == PLACE:
            parent = self.unsigned()
            site = self.unsigned() if parent == 0 else self.places[parent - 1][1]
            self.places.append((parent - 1 if parent else None, site, self.byte(), self.unsigned()))
        elif kind == SET:
            place = self.unsigned()
            self.values[place] = self.value()
        elif kind == ITEMS:
            self.items()
        elif kind == MEMORY:
            place, size = self.unsigned(), self.unsigned()
            memory = self.memories.setdefault(place, bytearray())
            del memory[size:]  # another instance of the module can have a smaller one
            memory.extend(bytes(size - len(memory)))
            at = 0
            for _ in range(self.unsigned()):
                at += self.unsigned()
                count = self.unsigned()
                memory[at:at + count] = self.bytes(count)
                at += count
        elif kind == END:
            self.ended = (self.unsigned(), self.unsigned())
            if self.at != len(self.data) or self.ended[0] != self.steps:
                raise ValueError("the end of the file is not where it says")
        else:
            raise ValueError(f"no record is of kind {kind}")

    def items(self):
        items = self.lists.setdefault(self.unsigned(), [])
        length = self.unsigned()
        del items[length:]
        at = 0
        for _ in range(self.unsigned()):
            at += self.unsigned()
            count, form = self.unsigned(), self.byte()
            # A list with great holes is as long as its last item, and no longer.
            if len(items) < at + count:
                items.extend([ABSENT] * (at + count - len(items)))
            if form == 2:
                items[at:at + count] = [self.value()] * count
            else:
                items[at:at + count] = [self.signed() if form == 1 else self.value() for _ in range(count)]
            at += count
