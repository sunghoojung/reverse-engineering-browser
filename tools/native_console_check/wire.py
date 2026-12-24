"""Native Console wire records (common/native_console_protocol.h) and socket helpers."""

import socket
import struct
import time


MAGIC = 0x43424552


VERSION = 4


# A header names its payload with 32 bits, the only bound on a Console record
# (common/native_console_protocol.h). A drained reply stops adding records past
# a page and says more remain; the browser retains 64 MiB of document-start
# output for a reader that is behind.
RECORD_LIMIT = 0xFFFFFFFF


PAGE_BYTES = 8 * 1024 * 1024


RETAINED_BYTES = 64 * 1024 * 1024


# Past the 64 MiB every record was once capped at.
LARGE = 64 * 1024 * 1024 + 1


STOPPED = b"Stopped; changes are not rolled back"


REQUEST = struct.Struct("<IHHQQII")


RESPONSE = struct.Struct("<IHHQHHIII")


HELLO = struct.Struct("<IHHQ32s16s")


# A target is this header followed by its origin, label and URL bytes.
TARGET = struct.Struct("<QIIIHH")


def exact(stream, count):
    # Into one buffer: a recv of the remaining count would allocate that much
    # for every chunk of a large record.
    data = bytearray(count)
    view = memoryview(data)
    while view:
        received = stream.recv_into(view)
        if not received:
            raise EOFError("native peer disconnected")
        view = view[received:]
    return bytes(data)


def connect(path):
    stream = socket.socket(socket.AF_UNIX)
    stream.settimeout(10)
    deadline = time.monotonic() + 5
    while True:
        try:
            stream.connect(str(path))
            return stream
        except (FileNotFoundError, ConnectionRefusedError):
            if time.monotonic() >= deadline:
                stream.close()
                raise
            time.sleep(0.02)


# The flag of a listing whose browser answers a Stop for a page that does not.
STOP_ANSWERED = 4


def response(stream, request, kind, payload=b"", status=0, count=0, flags=0):
    stream.sendall(RESPONSE.pack(MAGIC, VERSION, status, request, kind, flags, count, len(payload), 0) + payload)


def target_record(target, origin, label, url, top):
    origin, label, url = origin.encode(), label.encode(), url.encode()
    return TARGET.pack(target, len(origin), len(label), len(url), 2 if top else 0, 0) + origin + label + url


def read_targets(payload, count):
    targets, offset = [], 0
    for _ in range(count):
        target, origin, label, url, flags, reserved = TARGET.unpack_from(payload, offset)
        assert reserved == 0 and flags & ~2 == 0
        offset += TARGET.size
        text = payload[offset:offset + origin + label + url]
        assert len(text) == origin + label + url, "a target ran past its listing"
        offset += len(text)
        targets.append({"id": target, "origin": text[:origin].decode(), "label": text[origin:origin + label].decode(),
                        "url": text[origin + label:].decode(), "top": bool(flags & 2)})
    assert offset == len(payload), "a listing carried bytes past its last target"
    return targets
