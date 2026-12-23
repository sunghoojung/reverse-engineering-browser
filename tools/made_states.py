"""Writes a states.bin (protocol/vm-states-v1.md) for the checks of what reads one."""
import struct

NAME, ITEM, THIS, CLOSURE, LOCAL, GLOBAL, MEMORY, PRIVATE, PROTOTYPE, ENTRY, INNER, SYMBOL = range(12)
ABSENT, UNDEFINED, NULL, TRUE, FALSE, NOT_SET = (bytes([tag]) for tag in range(6))
OBJECT, LIST, GETTER, OUTSIDE, LEFT_OUT, OTHER = (bytes([tag]) for tag in (13, 14, 16, 17, 18, 19))


def unsigned(number):
    out = bytearray()
    while number > 0x7F:
        out.append(number & 0x7F | 0x80)
        number >>= 7
    return bytes(out + bytes([number]))


def signed(number):
    return unsigned((number << 1) ^ (number >> 63))


def whole(number):
    return b"\x06" + signed(number)


def int64(number):
    return b"\x09" + signed(number)


def real(number):
    return b"\x07" + struct.pack("<d", number)


def same(place):
    return b"\x0f" + unsigned(place)


class Made:
    """The bytes of a file, record after record."""

    def __init__(self):
        self.data, self.texts, self.places, self.steps = bytearray(b"REBSTAT1"), {}, 0, 0

    def text(self, letters):
        if letters not in self.texts:
            data = letters.encode("utf-8", "surrogatepass")
            self.data += b"\x02" + unsigned(len(data)) + data
            self.texts[letters] = len(self.texts)
        return self.texts[letters]

    def said(self, letters, tag=10):
        """The value of a text, or with another tag of a BigInt, a symbol or a function."""
        return bytes([tag]) + unsigned(self.text(letters))

    def place(self, below, kind, key, site=0):
        """A place below another, or below the site when |below| is None."""
        if isinstance(key, str):
            key = self.text(key)
        self.data += b"\x04" + (unsigned(0) + unsigned(site) if below is None else unsigned(below + 1))
        self.data += bytes([kind]) + unsigned(key)
        self.places += 1
        return self.places - 1

    def step(self, site=0, words=2, bits=0):
        self.data += b"\x05" + unsigned(site) + unsigned(words) + unsigned(bits) + b"\x00\x00"
        self.steps += 1

    def set(self, place, value):
        self.data += b"\x06" + unsigned(place) + value

    def put(self, below, kind, key, value, site=0):
        """A new place that has |value|."""
        place = self.place(below, kind, key, site)
        self.set(place, value)
        return place

    def items(self, place, length, runs):
        """|runs| are (items passed over, values)."""
        self.data += b"\x07" + unsigned(place) + unsigned(length) + unsigned(len(runs))
        for passed, values in runs:
            self.data += unsigned(passed) + unsigned(len(values)) + b"\x00" + b"".join(values)

    def memory(self, place, size, runs):
        self.data += b"\x08" + unsigned(place) + unsigned(size) + unsigned(len(runs))
        for passed, data in runs:
            self.data += unsigned(passed) + unsigned(len(data)) + data

    def end(self, left_out=0):
        self.data += b"\x09" + unsigned(self.steps) + unsigned(left_out)
        return bytes(self.data)
