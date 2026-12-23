"""Reads states.bin, what a replay writes of the values at a recipe's places.

protocol/vm-states-v1.md is the contract. This is the plain reader: it keeps the
whole state and applies one step after the other. `tools/replay_values.py` makes
`values.jsonl` with it, and the checks of the replay program use it. The backend has
its own, which reads any step without the ones before it.

The program that wrote the file ran recorded code, so nothing in it is taken on
trust: a file that makes no sense raises ValueError.
"""
import struct

MAGIC = b"REBSTAT1"
SITE, TEXT, TEXT_AFTER, PLACE, STEP, SET, ITEMS, MEMORY, END = range(1, 10)
NAME, ITEM, THIS, CLOSURE, LOCAL, GLOBAL, MEMORY_KEY, PRIVATE, PROTOTYPE, ENTRY, INNER, SYMBOL = range(12)
KEY_WORDS = {THIS: "this", CLOSURE: "(closure)", LOCAL: "local", GLOBAL: "global", MEMORY_KEY: "memory",
             PROTOTYPE: "(prototype)", ENTRY: "entry"}
WORDS = {0: "absent", 1: "undefined", 5: "not set", 8: "bigint", 10: "text", 11: "symbol", 12: "function",
         13: "object", 14: "list", 15: "same as", 16: "accessor", 17: "outside", 18: "left out", 19: "other"}
PLAIN = {2: None, 3: True, 4: False}
NUMBERED = (8, 10, 11, 12, 15)  # with the number of a text, or of a place
# An item this far behind the last one of its list is kept apart, so that a list
# with one item at 4,000,000,000 does not take the room of as many.
FAR = 1024
# What a file can ask for in a few bytes: so many items in all its lists together, and
# so many bytes in all its memories. A machine whose state is larger is not read here.
MOST_ITEMS = 1 << 27
MOST_MEMORY = 1 << 33
# How many texts that were made of others are kept as they are.
MOST_JOINED = 256


class What:
    """A value that is no number, truth value or `null`: what kind of thing stands there,
    with the number of its text or of the place that has it."""

    def __init__(self, tag, number=0):
        self.tag, self.number, self.word = tag, number, WORDS[tag]

    def __eq__(self, other):
        return isinstance(other, What) and (self.tag, self.number) == (other.tag, other.number)

    def __hash__(self):
        return hash((self.tag, self.number))

    def __repr__(self):
        return f"<{self.word}{' ' + str(self.number) if self.tag == 15 else ''}>"


ALONE = {tag: What(tag) for tag in WORDS if tag not in NUMBERED}
ABSENT, UNDEFINED = ALONE[0], ALONE[1]


class Int64(int):
    """64 bits of WebAssembly, or an item of a BigInt64Array: no JavaScript number."""


class Items:
    """What a list holds: `near` from its start on, and `far` behind a wide gap."""

    def __init__(self):
        self.length, self.near, self.far = 0, [], {}

    def cut(self, length):
        self.length = length
        del self.near[length:]
        if self.far:
            self.far = {at: item for at, item in self.far.items() if at < length}

    def room(self):
        return len(self.near) + len(self.far)

    def put(self, at, items):
        near = self.near
        if at > len(near) + FAR:
            self.far.update(zip(range(at, at + len(items)), items))
            return
        if len(near) < at:
            near.extend([ABSENT] * (at - len(near)))
        near[at:at + len(items)] = items
        if self.far:
            for number in [number for number in self.far if number < len(near)]:
                item = self.far.pop(number)
                if not at <= number < at + len(items):
                    near[number] = item

    def __iter__(self):
        """Each item that is there, with its number."""
        yield from ((at, item) for at, item in enumerate(self.near) if item is not ABSENT)
        yield from ((at, self.far[at]) for at in sorted(self.far) if self.far[at] is not ABSENT)

    def __getitem__(self, at):
        return self.near[at] if at < len(self.near) else self.far.get(at, ABSENT)


class States:
    """The steps of one file, in order: `for step in States(data)` gives the state itself."""

    def __init__(self, data):
        if data[:8] != MAGIC:
            raise ValueError("not a file of states")
        self.data, self.at = data, 8
        self.sites, self.texts, self.places = {}, [], []
        self.joined = {}
        self.below = {}  # the places below a place, or below ("site", its number)
        self.values, self.lists, self.memories = {}, {}, {}
        self.room = 0  # how many items the lists have room for
        self.changed = set()  # the places at the top of a site below which something is new
        self.tops = []  # of each place, the place at the top above it
        self.site = self.word = self.bits = self.depth = 0
        self.pick = None
        self.steps = 0
        self.ended = None  # (steps, values left out), when the file has its end

    # The numbers.
    def unsigned(self):
        data, at = self.data, self.at
        byte = data[at]
        at += 1
        value = byte & 0x7F
        shift = 7
        while byte >= 0x80:
            if shift > 63:
                raise ValueError("a number is longer than 64 bits")
            byte = data[at]
            at += 1
            value |= (byte & 0x7F) << shift
            shift += 7
        self.at = at
        return value

    def signed(self):
        value = self.unsigned()
        return (value >> 1) ^ -(value & 1)

    def bytes(self, count):
        self.at += count
        if self.at > len(self.data):
            raise IndexError("the file ends inside a record")
        return self.data[self.at - count:self.at]

    def letters(self):
        return self.bytes(self.unsigned()).decode("utf-8", "surrogatepass")

    def text(self, number):
        """A text by its number. One that grew letter by letter is put together when it is asked for."""
        found = self.texts[number]
        if isinstance(found, str):
            return found
        pieces, at = [], number
        while not isinstance(found, str) and at not in self.joined:
            at, more = found
            pieces.append(more)
            found = self.texts[at]
        pieces.append(self.joined.get(at) or found)
        if len(self.joined) >= MOST_JOINED:
            self.joined.clear()
        self.joined[number] = "".join(reversed(pieces))
        return self.joined[number]

    def value(self):
        tag = self.data[self.at]
        self.at += 1
        if tag == 6:
            return self.signed()
        if tag in PLAIN:
            return PLAIN[tag]
        if tag == 9:
            return Int64(self.signed())
        if tag == 7:
            return struct.unpack("<d", self.bytes(8))[0]
        if tag in NUMBERED:
            number = self.unsigned()
            if number >= len(self.places if tag == 15 else self.texts):
                raise ValueError("a value names what is not there")
            return What(tag, number)
        if tag not in ALONE:
            raise ValueError(f"no value has the tag {tag}")
        return ALONE[tag]

    # What the checks ask: the state as plain Python values.
    def path(self, place):
        """The keys from the top to a place: names, item numbers and words."""
        path = []
        while place is not None:
            path.append(self.key(place))
            place = self.places[place][0]
        return tuple(reversed(path))

    def key(self, place):
        _, _, kind, key = self.places[place]
        if kind in (NAME, PRIVATE):
            return self.text(key)
        if kind == ITEM:
            return key
        if kind in (INNER, SYMBOL):
            return f"[{self.text(key)}]"
        # A kind of key that this reader does not know is never asked for by what it says.
        word = KEY_WORDS.get(kind, f"(kind {kind})")
        return word + (str(key) if kind in (LOCAL, GLOBAL, MEMORY_KEY, ENTRY) else "")

    def find(self, *path, site=0):
        """The place with these keys, the innermost of several with one name; `None` when there is none."""
        place = ("site", site)
        for key in path:
            place = next((one for one in self.below.get(place, ()) if self.key(one) == key), None)
            if place is None:
                return None
        return place

    def read(self, *path, site=0):
        """What stands at a path, whole: a list as a list, an object as a dictionary."""
        place = self.find(*path, site=site)
        return ABSENT if place is None else self.whole(place)

    def whole(self, place):
        return self.opened(place, self.standing(place))

    def standing(self, place):
        """What was last said of a place. An item stands in its list."""
        if place in self.values:
            return self.values[place]
        parent, _, kind, key = self.places[place]
        return self.lists[parent][key] if kind == ITEM and parent in self.lists else ABSENT

    def opened(self, place, value):
        """A value with what it holds, which stands at the places below |place|."""
        if value is UNDEFINED:
            return None
        if not isinstance(value, What):
            return value
        if value.word == "text":
            return self.text(value.number)
        if value.word == "bigint":
            return int(self.text(value.number), 0)
        if value.word == "same as":
            return self.whole(value.number)
        if value.word not in ("object", "list"):
            return value
        below = {self.key(number): number for number in self.below.get(place, ())}
        items = self.lists.get(place) or Items()
        opened = {at: self.opened(below.get(at), item) for at, item in items}
        if value.word == "list":
            last = max(opened, default=-1)
            return [opened.get(at, ABSENT) for at in range(last + 1)]
        held = {name: self.whole(number) for name, number in below.items()
                if self.places[number][2] not in (ITEM, INNER) and self.values.get(number, ABSENT) is not ABSENT}
        return {**held, **opened}

    # The file.
    def __iter__(self):
        """Each step whose changes are all there. A replay that was stopped leaves a file
        without its end, and nothing says that its last step is whole."""
        open_step = False
        try:
            while self.ended is None:
                kind = self.data[self.at]
                self.at += 1
                if kind not in (STEP, END):
                    self.record(kind)
                    continue
                if open_step:
                    yield self
                    self.changed.clear()
                open_step = kind == STEP
                if kind == STEP:
                    self.step()
                else:
                    self.ended = (self.unsigned(), self.unsigned())
        except IndexError:
            return
        if self.at != len(self.data) or self.ended[0] != self.steps:
            raise ValueError("the end of the file is not where it says")

    def step(self):
        self.site = self.unsigned()
        self.word += self.unsigned()
        self.bits, self.depth = self.unsigned(), self.unsigned()
        self.at += 1
        self.pick = self.signed() if self.data[self.at - 1] else None
        self.steps += 1

    def new_place(self):
        parent = self.unsigned() - 1
        if parent < 0:
            parent, site = None, self.unsigned()
        elif parent >= len(self.places):
            raise ValueError("a place is below one that is not there")
        else:
            site = self.places[parent][1]
        kind = self.data[self.at]
        self.at += 1
        key = self.unsigned()
        if kind in (NAME, PRIVATE, INNER, SYMBOL) and key >= len(self.texts):
            raise ValueError("a place has a name that is not there")
        number = len(self.places)
        self.places.append((parent, site, kind, key))
        self.tops.append(number if parent is None else self.tops[parent])
        self.below.setdefault(("site", site) if parent is None else parent, []).append(number)

    def at_place(self):
        """The number of a place that is about to change."""
        place = self.unsigned()
        if place >= len(self.places):
            raise ValueError("a change of a place that is not there")
        self.changed.add(self.tops[place])
        return place

    def record(self, kind):
        if kind == SET:
            place = self.at_place()
            self.values[place] = self.value()
        elif kind == ITEMS:
            self.items()
        elif kind == PLACE:
            self.new_place()
        elif kind == TEXT:
            self.texts.append(self.letters())
        elif kind == TEXT_AFTER:
            before = self.unsigned()
            if before >= len(self.texts):
                raise ValueError("a text continues one that is not there")
            self.texts.append((before, self.letters()))
        elif kind == MEMORY:
            self.memory()
        elif kind == SITE:
            number, wasm = self.unsigned(), self.unsigned()
            self.sites[number] = {"wasm": bool(wasm), "sha256": self.letters(), "asked": self.unsigned(),
                                  "paused": self.unsigned()}
        else:
            raise ValueError(f"no record is of kind {kind}")

    def memory(self):
        place, size = self.at_place(), self.unsigned()
        memory = self.memories.setdefault(place, bytearray())
        if sum(map(len, self.memories.values())) - len(memory) + size > MOST_MEMORY:
            raise ValueError(f"a memory of {size} bytes is too large for this reader")
        if len(memory) != size:  # another instance of the module can have a smaller one
            made = bytearray(size)
            made[:min(size, len(memory))] = memory[:size]
            memory = self.memories[place] = made
        at = 0
        for _ in range(self.unsigned()):
            at += self.unsigned()
            count = self.unsigned()
            if at + count > size:
                raise ValueError("a write lies outside its memory")
            memory[at:at + count] = self.bytes(count)
            at += count

    def items(self):
        items = self.lists.setdefault(self.at_place(), Items())
        self.room -= items.room()
        items.cut(self.unsigned())
        at = 0
        for _ in range(self.unsigned()):
            at += self.unsigned()
            count = self.unsigned()
            form = self.data[self.at]
            self.at += 1
            if at + count > items.length or form > 2:
                raise ValueError("a run of items lies outside its list")
            if self.room + items.room() + count > MOST_ITEMS:
                raise ValueError(f"lists of more than {MOST_ITEMS} items are too large for this reader")
            if form == 2:
                values = [self.value()] * count
            elif form == 1:
                values = [self.signed() for _ in range(count)]
            else:
                values = [self.value() for _ in range(count)]
            items.put(at, values)
            at += count
        self.room += items.room()
