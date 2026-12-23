"""The WebSocket case's own server speaks the protocol, and its check reads what the recorder really writes.

The page's library runs in Node.js, whose WebSocket shares nothing with the
server here. The check runs on the recorded sessions of
tools/fixtures/native-websocket, beside what their script says each connection
said, and must name each difference made to either.
"""

from __future__ import annotations

from dataclasses import replace
import io
import json
from pathlib import Path
import subprocess
from types import SimpleNamespace
import unittest
from unittest import mock
import zlib

from live_acceptance import sockets
from live_acceptance.fixture import payload, sha256
from live_acceptance.socket_server import Closed, Conversation, Message, Socket, close_payload, frame
from live_acceptance.sockets import Expected, Store, connection_problems
from live_acceptance_tests.support import NODE

RECORDED = Path(__file__).resolve().parents[2] / "tools" / "fixtures" / "native-websocket"
HAS_WEBSOCKET = bool(NODE) and subprocess.run([NODE, "-e", "process.exit(typeof WebSocket === 'function' ? 0 : 1)"],
                                              check=False).returncode == 0
PLAYED = """
globalThis.location = {host: process.argv[1]};
const run = new Function(process.argv[2] + `
return (async () => {
  const got = {};
  got.text = await talk('text', ['hello', 'ünï 漢字', '', 'hello'], 'chat', ['chat.v2', 'chat.v1']);
  got.binary = await talk('binary', [new Uint8Array([0, 255, 7]).buffer, new Uint8Array(70001).fill(9)]);
  got.plain = await talk('plain', ['not compressed', ''], 'plain');
  got.large = await talk('large', ['x'.repeat(1 << 20)]);
  got.many = await talk('many', Array.from({length: 500}, (_, index) => 'n' + index));
  got.leave = await connect('leave', 'leave').closed;
  got.drop = await connect('drop', 'drop').closed;
  for (const name of ['behind', 'unread']) {
    const {socket, opened, closed} = connect(name, name);
    await opened;
    socket.send('go');
    got[name] = await closed;
  }
  got.refused = await connect('refused', 'refused').closed;
  return got;
})();`);
run().then(got => console.log(JSON.stringify(got)));
"""


class SocketServer(unittest.TestCase):
    @unittest.skipUnless(HAS_WEBSOCKET, "Node.js has no WebSocket here")
    def test_a_client_of_its_own_gets_every_answer(self):
        with sockets.fixture().start() as fx:
            out = subprocess.run([NODE, "-e", PLAYED, f"127.0.0.1:{fx.port}", sockets.LIBRARY], capture_output=True,
                                 text=True, check=True, timeout=60).stdout
            said = {receipt.request.query["c"]: receipt.conversation for receipt in fx.receipts(prefix="/sockets/")}
            told = json.loads(out)
        for name in ("text", "binary", "plain", "large", "many"):
            self.assertEqual(told[name], [1000, "done", True], name)
            self.assertEqual(said[name].page_close, (1000, "done"))
            sent, received = ([(m.type, m.length, m.sha256) for m in said[name].messages if m.direction == way]
                              for way in ("sent", "received"))
            self.assertEqual(sent, received, f"{name} is echoed")
        self.assertEqual(told["leave"], [4001, "server says", True])
        self.assertEqual((told["drop"][0], told["drop"][2]), (1006, False))
        self.assertEqual((told["refused"][0], said["refused"].status), (1006, 403))
        # A client that reads as it comes gets all of it and the server's close, whichever of the two it is.
        for name, messages, size in (("behind", 6, 20_000), ("unread", 14, 18_860)):
            self.assertEqual((told[name], said[name].page_close[0]), ([1000, "over", True], 1000), name)
            self.assertEqual([m.length for m in said[name].messages], [2] + [size] * messages, name)
        self.assertEqual([m.type for m in said["text"].messages if m.direction == "sent"], ["text"] * 4)
        self.assertEqual(said["text"].messages[0].sha256, sha256(b"hello"))
        self.assertEqual((said["text"].protocol, said["text"].extensions, said["text"].pings, said["text"].pongs),
                         ("chat.v1", "permessage-deflate", 1, 1))
        self.assertEqual(said["plain"].extensions, "")
        self.assertEqual([m.wire_length for m in said["plain"].messages], [14, 14, 0, 0])
        # Node.js itself sends uncompressed; test_a_compressed_message_in_parts has the other way.
        self.assertLess(max(m.wire_length for m in said["large"].messages if m.direction == "received"), 1 << 12)
        self.assertEqual(len(said["many"].messages), 1000)

    def test_a_compressed_message_in_parts(self):
        said = Conversation("/", 101, extensions="permessage-deflate")
        deflater, wire = zlib.compressobj(wbits=-15), []
        for text in (b"again and again and again", b"again and again and again"):
            data = (deflater.compress(text) + deflater.flush(zlib.Z_SYNC_FLUSH))[:-4]
            wire.append(len(data))
            wire.append(frame(1, data[:3], False, True, b"mask") + frame(9, b"", mask=b"\0abc")
                        + frame(0, data[3:], mask=b"\1\2\3\4"))
        socket = Socket(io.BytesIO(wire[1] + wire[3] + frame(8, close_payload(1000, "done"), mask=b"last")),
                        io.BytesIO(), said)
        self.assertEqual([socket.receive(), socket.receive()], ["again and again and again"] * 2)
        self.assertRaises(Closed, socket.receive)
        self.assertEqual([m.wire_length for m in said.messages], [wire[0], wire[2]])
        self.assertLess(wire[2], wire[0])
        self.assertEqual(said.page_close, (1000, "done"))

    @unittest.skipUnless(HAS_WEBSOCKET, "Node.js has no WebSocket here")
    def test_a_slow_handshake_ends_with_the_page(self):
        with sockets.fixture().start() as fx:
            script = ("const socket = new WebSocket(process.argv[1]); socket.onerror = () => 0;"
                      "socket.onclose = event => console.log(event.code); setTimeout(() => socket.close(), 300);")
            out = subprocess.run([NODE, "-e", script, f"ws://127.0.0.1:{fx.port}/sockets/slow?c=slow"],
                                 capture_output=True, text=True, check=True, timeout=30).stdout
            self.assertTrue(fx.gate("sockets:slow").is_set())
        self.assertEqual(out.strip(), "1006")


class StoredSockets(unittest.TestCase):
    """What each recorded connection is, as the live case would expect it."""

    CASES = {
        "chat": Expected("page", stack=False),
        "server-closes": Expected("server", code=1001, stack=False),
        "large": Expected("page", code=1005, stack=False),
        "many-small": Expected("server", stack=False),
        "dedicated-worker": Expected("page", stack=False),
        "service-worker": Expected("page", code=3000, tab=False, stack=False),
        "refused": Expected("network", "request_failed", -2, 0, False, stack=False),
        "lost": Expected("network", "request_failed", -100, 1006, stack=False),
        "page-gone": Expected("page_gone", "request_failed", -3, 0, stack=False),
        "still-open": Expected("still_open", "", code=0, stack=False),
    }

    def setUp(self):
        self.store = Store(RECORDED / "content")
        truth = json.loads((RECORDED / "content" / "truth.json").read_text())["connections"]
        self.truth = {connection["name"]: connection for connection in truth}

    def served(self, name: str):
        """The connection as our server would have kept it, from the script that played it."""
        connection = self.truth[name]
        said = Conversation(connection["url"], 403 if name == "refused" else 101, messages=[
            Message(m["direction"], m["type"], m["length"], m["wire_length"], m["sha256"])
            for m in connection["messages"]])
        for event in self.store.of(connection["request_id"]):
            # The script does not write these down.
            if event["type"] == "websocket_opened":
                head = bytes.fromhex(event["payload"])
                said.protocol = "?" * int.from_bytes(head[10:12], "little")
                said.extensions = "permessage-deflate" if head[4] & 4 else ""
            if event["type"] == "websocket_closed":
                said.pings = sockets.Closed.of(event).controls
        return SimpleNamespace(conversation=said)

    def problems(self, name: str, served=None, want: Expected | None = None) -> list[str]:
        return connection_problems(self.store, name, self.truth[name]["request_id"], served or self.served(name),
                                   want or self.CASES[name])

    def test_the_recorder_s_own_sessions_pass(self):
        for name in self.CASES:
            with self.subTest(name):
                self.assertEqual(self.problems(name), [])
        self.assertEqual(sockets.refused_in_page_problems(self.store), [])
        named = self.store.named()
        self.assertEqual(sum(map(len, named.values())), len(self.truth))

    def test_each_difference_is_named(self):
        changed = self.served("chat")
        first = changed.conversation.messages[0]
        for other in (replace(first, sha256=sha256(b"other")), replace(first, wire_length=99),
                      replace(first, type="binary"), replace(first, length=1)):
            changed.conversation.messages[0] = other
            self.assertIn("message 0 sent is", self.problems("chat", changed)[0])
        changed.conversation.messages[:1] = [first, first]
        self.assertIn("the server had", self.problems("chat", changed)[0])
        chat = self.CASES["chat"]
        for want, said in ((replace(chat, closer="server"), "closed by page"), (replace(chat, code=1001), "with 1000"),
                           (replace(chat, stack=True), "no stack"), (replace(chat, tab=False), "it is of tab 1"),
                           (replace(chat, error=-3), "the row ends with"), (replace(chat, opened=False), "1 opened")):
            self.assertIn(said, "; ".join(self.problems("chat", want=want)))

    def test_a_message_or_a_segment_that_is_gone_is_named(self):
        request = self.truth["large"]["request_id"]
        segments = [event for event in self.store.of(request) if event["type"] == "websocket_messages"]
        self.assertGreater(len(segments), 1)
        self.store.events.remove(segments[-1])
        self.assertIn("no last part", self.problems("large")[0])
        lost = self.problems("lost-segment", want=Expected("page", stack=False))
        self.assertTrue(any("has no artifact" in problem for problem in lost), lost)

    def test_a_connection_that_went_on_after_the_capture_is_a_prefix(self):
        served = self.served("still-open")
        served.conversation.messages.append(Message("sent", "text", 9, 9, sha256(payload("later", 9))))
        self.assertEqual(self.problems("still-open", served), [])
        del served.conversation.messages[0]
        self.assertNotEqual(self.problems("still-open", served), [])

    def test_a_page_that_closes_with_messages_unread_has_a_prefix(self):
        """The log ends where the network stopped reading, inside a message, and the server says whose close it got."""
        name, entries = "server-closes", sockets.log_entries
        request = self.truth[name]["request_id"]
        whole = [m for m in self.store.messages(request)[0] if m.direction == "received"]

        def cut(content: bytes):
            seen = 0
            for kind, direction, opcode, flags, at, length, held in entries(content):
                seen += kind == 1 and direction == 2
                if seen == len(whole) and kind == 1 and direction == 2:
                    flags, length, held = flags & ~4, 1, held[:1]
                yield kind, direction, opcode, flags, at, length, held

        closed = next(event for event in self.store.of(request) if event["type"] == "websocket_closed")
        end = bytearray.fromhex(closed["payload"])
        for offset in (64, 72):
            end[offset:offset + 8] = (sum(m.length for m in whole[:-1]) + 1).to_bytes(8, "little")
        closed["payload"] = end.hex()
        served, want = self.served(name), replace(self.CASES[name], answer=(4001, "too late"))
        served.conversation.page_close = (4001, "too late")
        later = Message("received", "text", 9, 9, sha256(payload("later", 9)))
        served.conversation.messages.append(later)
        with mock.patch.object(sockets, "log_entries", cut):
            self.assertEqual(self.problems(name, served, replace(want, unread=True)), [])
            self.assertIn("no last part", self.problems(name, served, want)[0])
            served.conversation.page_close = (1000, "over")
            self.assertIn("the server got the close (1000, 'over')",
                          self.problems(name, served, replace(want, unread=True))[0])

    def test_a_size_the_browser_never_saw_is_not_compared(self):
        """Sizes come late, so the last ones are missing when the capture or the page ends first."""
        entries = sockets.log_entries

        def without_the_last(content: bytes):
            for kind, *rest, held in entries(content):
                yield kind, *rest, held[:-8] if kind == 2 else held

        request = self.truth["chat"]["request_id"]
        closed = next(event for event in self.store.of(request) if event["type"] == "websocket_closed")
        with mock.patch.object(sockets, "log_entries", without_the_last):
            stored, _, _ = self.store.messages(request)
            known = {way: [m.wire_length for m in stored if m.direction == way] for way in ("sent", "received")}
            self.assertEqual([sizes[-1] for sizes in known.values()], [None, None])
            self.assertIn("messages sent have no size", "; ".join(self.problems("chat")))
            # The end counts the sizes it saw and says that they are not all.
            end = bytearray.fromhex(closed["payload"])
            end[4], end[5] = 4, end[5] & ~16
            for offset, sizes in zip((40, 72), known.values()):
                end[offset:offset + 8] = sum(size or 0 for size in sizes).to_bytes(8, "little")
            closed["payload"] = end.hex()
            gone = replace(self.CASES["chat"], closer="page_gone")
            self.assertEqual(self.problems("chat", want=gone), [])
            end[5] |= 16
            closed["payload"] = end.hex()
            self.assertIn("have no size", self.problems("chat", want=gone)[0])

    def test_a_session_without_content_keeps_sizes(self):
        store, chat = Store(RECORDED / "metadata"), self.truth["chat"]
        stored, cut, problems = store.messages(chat["request_id"])
        self.assertEqual((cut, problems), ([], []))
        self.assertEqual([(m.direction, m.type, m.length, m.sha256) for m in stored],
                         [(m["direction"], m["type"], m["length"], "") for m in chat["messages"]])
