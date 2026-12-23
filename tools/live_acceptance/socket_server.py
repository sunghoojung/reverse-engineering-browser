"""The server side of a WebSocket (RFC 6455), and what crossed the wire.

Written from the standard library, so the case that compares a session with it
shares no code with the browser or the recorder. `Conversation` keeps every
message with its size, digest and bytes on the wire, the ping frames sent, and
both sides' closes, as the server saw them.
"""

from __future__ import annotations

import base64
from dataclasses import dataclass, field
import hashlib
import struct
from typing import BinaryIO, Callable
import zlib

ACCEPT_GUID = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
TEXT, BINARY, CLOSE, PING, PONG = 1, 2, 8, 9, 10
DEFLATE = "permessage-deflate"
# What a sender leaves off the end of a compressed message (RFC 7692, 7.2.1).
DEFLATE_TAIL = b"\x00\x00\xff\xff"


@dataclass(frozen=True)
class Message:
    # As the page sees it.
    direction: str
    type: str
    length: int
    # None in a session whose browser never saw it.
    wire_length: int | None
    sha256: str


@dataclass
class Conversation:
    """One connection, from its handshake to its end."""

    target: str
    status: int = 0
    protocol: str = ""
    extensions: str = ""
    messages: list[Message] = field(default_factory=list)
    pings: int = 0
    pongs: int = 0
    # The close frame each side sent: its code, 0 without one, and its text.
    page_close: tuple[int, str] | None = None
    server_close: tuple[int, str] | None = None
    finished: bool = False


def accept_key(key: str) -> str:
    return base64.b64encode(hashlib.sha1(key.strip().encode() + ACCEPT_GUID).digest()).decode()


def masked(data: bytes, mask: bytes) -> bytes:
    """Masking and unmasking are the same step."""
    whole = (mask * (len(data) // 4 + 1))[: len(data)]
    return (int.from_bytes(data, "big") ^ int.from_bytes(whole, "big")).to_bytes(len(data), "big")


def frame(opcode: int, data: bytes, last: bool = True, compressed: bool = False, mask: bytes = b"") -> bytes:
    head = bytes([(0x80 if last else 0) | (0x40 if compressed else 0) | opcode])
    bit = 0x80 if mask else 0
    if len(data) < 126:
        head += bytes([bit | len(data)])
    elif len(data) < 65536:
        head += bytes([bit | 126]) + struct.pack(">H", len(data))
    else:
        head += bytes([bit | 127]) + struct.pack(">Q", len(data))
    return head + mask + (masked(data, mask) if mask else data)


def close_payload(code: int, reason: str) -> bytes:
    return struct.pack(">H", code) + reason.encode() if code else b""


class Closed(Exception):
    """The page closed the connection, or it is gone."""


class Socket:
    """The open connection a script of the case plays on."""

    def __init__(self, reader: BinaryIO, writer: BinaryIO, said: Conversation) -> None:
        self.reader, self.writer, self.said = reader, writer, said
        self.inflater = self.deflater = None
        if said.extensions.startswith(DEFLATE):
            # Both sides keep their window from one message to the next.
            self.inflater = zlib.decompressobj(-15)
            self.deflater = zlib.compressobj(wbits=-15)

    def _exactly(self, size: int) -> bytes:
        data = self.reader.read(size)
        if len(data) != size:
            raise Closed
        return data

    def _frame(self) -> tuple[int, bool, bool, bytes]:
        first, second = self._exactly(2)
        size = second & 0x7F
        if size == 126:
            size = struct.unpack(">H", self._exactly(2))[0]
        elif size == 127:
            size = struct.unpack(">Q", self._exactly(8))[0]
        if not second & 0x80:
            raise ValueError("a frame of a page is always masked")
        mask = self._exactly(4)
        return first & 15, bool(first & 0x80), bool(first & 0x40), masked(self._exactly(size), mask)

    def receive(self) -> str | bytes:
        """The page's next message. Raises Closed at its close frame or its end."""
        parts: list[bytes] = []
        kind, compressed = 0, False
        while True:
            opcode, last, rsv1, data = self._frame()
            if opcode == CLOSE:
                code = struct.unpack(">H", data[:2])[0] if data else 0
                self.said.page_close = (code, data[2:].decode())
                raise Closed
            if opcode in (PING, PONG):
                self.said.pongs += opcode == PONG
                continue
            if opcode:
                kind, compressed = opcode, rsv1
            parts.append(data)
            if last:
                break
        wire = whole = b"".join(parts)
        if compressed and self.inflater:
            whole = self.inflater.decompress(wire + DEFLATE_TAIL)
        self._keep("sent", kind, whole, len(wire))
        return whole.decode() if kind == TEXT else whole

    def send(self, message: str | bytes, frames: int = 1) -> None:
        """Send one message, cut into this many frames."""
        kind, data = (TEXT, message.encode()) if isinstance(message, str) else (BINARY, message)
        wire = data
        if self.deflater:
            # An empty message is one empty block (RFC 7692, 7.2.3.6): zlib flushes nothing for it.
            wire = ((self.deflater.compress(data) + self.deflater.flush(zlib.Z_SYNC_FLUSH))[: -len(DEFLATE_TAIL)]
                    if data else b"\0")
        self._keep("received", kind, data, len(wire))
        size = max(1, -(-len(wire) // frames))
        parts = [wire[at:at + size] for at in range(0, len(wire), size)] or [b""]
        for index, part in enumerate(parts):
            first = index == 0
            self.writer.write(frame(kind if first else 0, part, index == len(parts) - 1,
                                    first and self.deflater is not None))
        self.writer.flush()

    def ping(self, data: bytes = b"") -> None:
        self.said.pings += 1
        self.writer.write(frame(PING, data))
        self.writer.flush()

    def close(self, code: int = 0, reason: str = "") -> None:
        self.said.server_close = (code, reason)
        self.writer.write(frame(CLOSE, close_payload(code, reason)))
        self.writer.flush()

    def _keep(self, direction: str, kind: int, data: bytes, wire_length: int) -> None:
        self.said.messages.append(Message(direction, "text" if kind == TEXT else "binary", len(data), wire_length,
                                          hashlib.sha256(data).hexdigest()))


Script = Callable[[Socket], None]


@dataclass(frozen=True)
class Offer:
    """How the server answers a handshake, and what it does after it."""

    script: Script | None
    protocols: tuple[str, ...] = ()
    deflate: bool = True
    headers: tuple[tuple[str, str], ...] = ()
    # Any other status refuses the connection.
    status: int = 101
    body: bytes = b""
    # Never answer: say so at this gate and wait until the page gives up.
    hold: str = ""


def answer(offer: Offer, asked: dict[str, str], said: Conversation) -> list[tuple[str, str]]:
    """The response headers, from the request's by lower-case name."""
    said.status = offer.status
    if offer.status != 101:
        return [("Content-Type", "text/plain"), ("Content-Length", str(len(offer.body))), *offer.headers]
    wanted = [name.strip() for name in asked.get("sec-websocket-protocol", "").split(",") if name.strip()]
    said.protocol = next((name for name in offer.protocols if name in wanted), "")
    if offer.deflate and DEFLATE in asked.get("sec-websocket-extensions", ""):
        said.extensions = DEFLATE
    headers = [("Upgrade", "websocket"), ("Connection", "Upgrade"),
               ("Sec-WebSocket-Accept", accept_key(asked.get("sec-websocket-key", "")))]
    if said.protocol:
        headers.append(("Sec-WebSocket-Protocol", said.protocol))
    if said.extensions:
        headers.append(("Sec-WebSocket-Extensions", said.extensions))
    return [*headers, *offer.headers]


def play(offer: Offer, reader: BinaryIO, writer: BinaryIO, said: Conversation) -> None:
    """Run the case's script on the open connection and end it as the protocol asks."""
    socket = Socket(reader, writer, said)
    try:
        offer.script(socket)
    except Closed:
        # Answer a close frame with the same code; one that was already sent needs none.
        if said.page_close and not said.server_close:
            try:
                socket.close(*said.page_close)
            except OSError:
                pass
    finally:
        said.finished = True


def echo(socket: Socket) -> None:
    while True:
        socket.send(socket.receive())
