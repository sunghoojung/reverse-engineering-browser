"""The native recording stream of protocol/native-recording-stream-v1.md, as words.

`Stream` writes exactly what `RebRecorder` writes: a branch word starts as 1 and
takes decisions at its low end; a full word (marker in bit 62) is stored only
when the next decision arrives; a record first finishes the word in progress.
`Reader` is the other half and lets a decoder see decisions and records in
stream order.
"""
import struct

KIND_STREAM_BEGIN, KIND_TIME, KIND_EVENT = 0x01, 0x02, 0x03
KIND_BLOB_BEGIN, KIND_BLOB_DATA, KIND_BLOB_END = 0x04, 0x05, 0x06
KIND_CHECKPOINT, KIND_STREAM_END, KIND_TASK_BEGIN, KIND_TASK_END = 0x07, 0x08, 0x09, 0x0A
COMMON_KINDS = range(0x01, 0x0B)

KIND_WASM_MODULE, KIND_WASM_INSTANCE, KIND_WASM_ENTER = 0x20, 0x21, 0x22
KIND_WASM_CALLEE, KIND_WASM_CALLEE_HOST, KIND_WASM_TRAP = 0x23, 0x24, 0x25
KIND_WASM_LAND, KIND_WASM_UNWIND, KIND_WASM_STOP = 0x26, 0x27, 0x28
KIND_WASM_GROW, KIND_WASM_SUSPEND, KIND_WASM_RESUME = 0x29, 0x2A, 0x2B

BLOB_WASM_MODULE_BYTES = 3
COVERS_WASM = 2     # stream_begin coverage, bit 1: Wasm cannot run unrecorded
MASK48 = (1 << 48) - 1
FULL = 1 << 62      # a branch word with its marker here holds 62 decisions
BLOB_DATA_MAX = 2040


def funcref(instance, index):
    """A function reference: instance number in bits 47..20, function index below."""
    assert 0 < instance < 1 << 28 and 0 <= index < 1 << 20
    return instance << 20 | index


class Stream:
    def __init__(s):
        s.words = []
        s.cur = 1
        s.decisions = 0
        s.records = 0
        s.blobs = 0
        s.record(KIND_STREAM_BEGIN, 1, [0, 0, 0, COVERS_WASM])

    def bit(s, v):
        if s.cur >= FULL:
            s.words.append(s.cur)
            s.cur = 1
        s.cur = s.cur << 1 | (v & 1)
        s.decisions += 1

    def bits(s, value, width):
        """Appends `width` decisions, the highest bit of `value` first."""
        assert 0 <= value < 1 << width
        for i in range(width - 1, -1, -1):
            s.bit(value >> i & 1)

    def record(s, kind, payload, words=()):
        assert 0 <= payload <= MASK48 and len(words) < 256 and 0 < kind < 64
        if s.cur != 1:
            s.words.append(s.cur)
            s.cur = 1
        s.words.append(1 << 63 | kind << 56 | len(words) << 48 | payload)
        s.words.extend(words)
        s.records += 1

    def blob(s, kind, data):
        """Writes one blob and returns its number, counted from 1 in this stream."""
        s.blobs += 1
        s.record(KIND_BLOB_BEGIN, kind, [s.blobs, len(data)])
        for i in range(0, len(data), BLOB_DATA_MAX):
            chunk = data[i:i + BLOB_DATA_MAX]
            padded = chunk + bytes(-len(chunk) % 8)
            s.record(KIND_BLOB_DATA, len(chunk), list(struct.unpack('<%dQ' % (len(padded) // 8), padded)))
        s.record(KIND_BLOB_END, 0)
        return s.blobs

    def final(s):
        """The stored words, with the word in progress last when it holds decisions."""
        return s.words + ([s.cur] if s.cur != 1 else [])


def is_record(w):
    return w >> 63 == 1 and w >> 62 & 1 == 0


def header(w):
    return w >> 56 & 63, w >> 48 & 255, w & MASK48


def decisions_of(w):
    """The decisions of one branch word, oldest first."""
    n = w.bit_length() - 1
    return [w >> i & 1 for i in range(n - 1, -1, -1)]


class Reader:
    """Hands out decisions and records in stream order."""

    def __init__(s, words):
        s.w = list(words)
        if s.w and s.w[-1] == 0:
            s.w.pop()       # the only word of a writer killed before its first holds nothing
        s.i = 0
        s.bits = []

    def _fill(s):
        """Loads the next branch word if no decisions are waiting."""
        while not s.bits and s.i < len(s.w):
            w = s.w[s.i]
            if w >> 63 or w == 0:
                return
            s.i += 1
            s.bits = decisions_of(w)

    def peek(s):
        """The record that stands next, or None when decisions or the end do."""
        s._fill()
        if s.bits or s.i >= len(s.w):
            return None
        w = s.w[s.i]
        if w >> 62 == 3:
            return ('js_entry', 0, w)
        kind, count, payload = header(w)
        if s.i + count >= len(s.w):
            return ('truncated', 0, 0)
        return (kind, payload, s.w[s.i + 1:s.i + 1 + count])

    def skip(s):
        w = s.w[s.i]
        s.i += 1 if w >> 62 == 3 else 1 + header(w)[1]

    def take(s, n):
        """Takes n decisions, the oldest as the highest bit."""
        v = 0
        for _ in range(n):
            s._fill()
            if not s.bits:
                raise EOFError('decision wanted at word %d' % s.i)
            v = v << 1 | s.bits.pop(0)
        return v

    def at_end(s):
        s._fill()
        return not s.bits and s.i >= len(s.w)
