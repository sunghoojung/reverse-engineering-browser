"""WebSockets: every connection, message and end a page and its workers had.

One session with content plays the cases on a server of our own and ends at its
time limit with a connection still open; a second one keeps no content. Each
stored connection must hold the messages the server saw and sent, in order, with
their sizes on the wire, and say who ended it and how.
"""

from __future__ import annotations

from dataclasses import dataclass, replace
import hashlib
import json
from pathlib import Path
import struct
import subprocess
from types import SimpleNamespace

from live_acceptance.evidence import ApiError, StartError
from live_acceptance.fixture import Fixture, Receipt, payload
from live_acceptance.headers import check_hop
from live_acceptance.pages import document
from live_acceptance.socket_server import Message, Offer, Socket, echo
from live_acceptance.stored import Context, Ended, Launched

ISSUE = "websockets"
NAME = "sockets"
FLAGS = ["--localhost-only", "--fresh-profile"]
CONTENT = ["--request-content", "--confirm-sensitive-capture"]
# Time for every case; the open connection has to outlive it.
LIMIT_SECONDS = 90
MANY = 2000
CLOSERS = {1: "page", 2: "server", 3: "network", 4: "page_gone", 5: "browser", 6: "still_open"}
# They ended while the capture and the page went on, so the browser saw the size of every message.
SETTLED = ("page", "server", "network")
SOCKET_LOADER = 12

LIBRARY = """
const SOCKETS = 'ws://' + location.host + '/sockets/';
function connect(name, path, protocols) {
  const socket = new WebSocket(SOCKETS + (path || 'echo') + '?c=' + name, protocols || []);
  socket.binaryType = 'arraybuffer';
  const got = [];
  let waiting = [];
  const wake = () => { const all = waiting; waiting = []; all.forEach(run => run()); };
  const closed = new Promise(resolve => socket.addEventListener('close', event => {
    resolve([event.code, event.reason, event.wasClean]);
    wake();
  }));
  const opened = new Promise((resolve, reject) => {
    socket.addEventListener('open', () => resolve());
    socket.addEventListener('error', () => reject(new Error(name + ' failed')));
  });
  opened.catch(() => 0);
  socket.addEventListener('message', event => { got.push(event.data); wake(); });
  const received = async count => {
    while (got.length < count) {
      if (socket.readyState === 3) throw new Error(name + ' closed after ' + got.length + ' messages');
      await new Promise(resolve => waiting.push(resolve));
    }
    return got;
  };
  return {socket, opened, closed, received};
}
async function talk(name, messages, path, protocols) {
  const {socket, opened, closed, received} = connect(name, path, protocols);
  await opened;
  for (const message of messages) socket.send(message);
  await received(messages.length);
  socket.close(1000, 'done');
  return closed;
}
"""
WORKERS = {
    "/sockets/worker.js": """importScripts('/sockets/lib.js');
talk('worker', ['from a worker']).then(value => postMessage(value));
""",
    "/sockets/shared.js": """importScripts('/sockets/lib.js');
onconnect = event => talk('shared', ['from a shared worker']).then(value => event.ports[0].postMessage(value));
""",
    "/sockets/service.js": """importScripts('/sockets/lib.js');
self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('message', event => event.waitUntil(
  talk('service', ['from a service worker']).then(value => event.ports[0].postMessage(value))));
""",
}
INDEX = document("sockets", """<script src="/sockets/lib.js"></script>
<script>
const answer = target => new Promise((resolve, reject) => {
  target.onmessage = event => resolve(event.data);
  target.onerror = event => reject(new Error(String(event.message || event.type)));
});
const said = name => new Promise(resolve => addEventListener('message', event => {
  if (event.data === name) resolve();
}));
const framed = (name, path) => {
  const frame = document.createElement('iframe'), done = said(name);
  frame.src = path;
  document.body.append(frame);
  return done.then(() => frame);
};
const bytes = length => {
  const data = new Uint8Array(length);
  for (let at = 0, state = 1; at < length; at++) data[at] = state = state * 73 + 41 & 255 ^ at >> 8 & 255;
  return data;
};
// The server says more than the page has read and closes, all while one task holds the page. The page's own close
// comes too late when its pipe took everything the server said, and goes out when it did not.
async function late(name) {
  const {socket, opened, closed} = connect(name, name);
  await opened;
  socket.send('go');
  const held = new XMLHttpRequest();
  held.open('GET', '/__wait?t=20&k=sockets:' + name, false);
  held.send();
  for (const until = performance.now() + 500; performance.now() < until;);
  socket.close(4001, 'too late');
  return closed;
}
async function streamed() {
  const stream = new WebSocketStream(SOCKETS + 'echo?c=stream');
  const {readable, writable} = await stream.opened;
  const reader = readable.getReader(), writer = writable.getWriter();
  await writer.write('streamed');
  await writer.write(bytes(300));
  await reader.read();
  await reader.read();
  stream.close({closeCode: 1000, reason: 'done'});
  const {closeCode, reason} = await stream.closed;
  return [closeCode, reason, true];
}
REB.run('sockets:ran', async () => {
  const got = {};
  const open = connect('open');
  await open.opened;
  let tick = 0;
  setInterval(() => open.socket.send('tick ' + tick++), 200);
  got.text = await talk('text', ['hello', 'ünï 漢字 😀', '', 'hello'], 'chat', ['chat.v2', 'chat.v1']);
  got.binary = await talk('binary', [bytes(4).buffer, new Blob([bytes(900)]), bytes(70001).subarray(1)]);
  got.plain = await talk('plain', ['not compressed', bytes(200)], 'plain');
  got.large = await talk('large', [bytes(3 << 20), 'x'.repeat(2 << 20)]);
  got.many = await talk('many', Array.from({length: %d}, (_, index) => 'n' + index));
  got.leave = await connect('leave', 'leave').closed;
  got.drop = await connect('drop', 'drop').closed;
  got.behind = await late('behind');
  got.unread = await late('unread');
  got.refused = await connect('refused', 'refused').closed;
  const slow = connect('slow', 'slow');
  await REB.wait('sockets:slow', 20);
  slow.socket.close();
  got.slow = await slow.closed;
  got.worker = await answer(new Worker('/sockets/worker.js'));
  const shared = new SharedWorker('/sockets/shared.js');
  got.shared = await answer(shared.port);
  await navigator.serviceWorker.register('/sockets/service.js', {scope: '/sockets/'});
  const channel = new MessageChannel(), service = answer(channel.port1);
  (await navigator.serviceWorker.ready).active.postMessage('go', [channel.port2]);
  got.service = await service;
  if (globalThis.WebSocketStream) got.stream = await streamed();
  await framed('sockets:csp', '/sockets/csp.html');
  (await framed('sockets:gone', '/sockets/gone.html')).remove();
  await open.received(2);
  return got;
});
</script>""" % MANY)
CSP = document("sockets the page's policy refuses", """<script src="/sockets/lib.js"></script>
<script>connect('csp').opened.catch(() => parent.postMessage('sockets:csp', '*'));</script>""")
GONE = document("sockets of a frame that goes", """<script src="/sockets/lib.js"></script>
<script>
(async () => {
  const {socket, opened, received} = connect('gone');
  await opened;
  socket.send('last words');
  await received(1);
  parent.postMessage('sockets:gone', '*');
})();
</script>""")
SMALL = document("sockets without content", """<script src="/sockets/lib.js"></script>
<script>REB.run('sockets:small', () => talk('small', ['kept as a size', new Uint8Array(33)]));</script>""")


@dataclass(frozen=True)
class Expected:
    closer: str
    # The record that ends the row, with its error; none for a connection still open.
    row: str = "request_completed"
    error: int = 0
    code: int = 1000
    opened: bool = True
    # Whether its record names a tab; none for a shared worker, which can have several.
    tab: bool | None = True
    # Whether a page's own script opened it, so its stack is recorded.
    stack: bool = True
    # The close the server got, where the case is about it.
    answer: tuple[int, str] | None = None
    # The page closed before the network had read all the server said: the log ends there, perhaps inside a message.
    unread: bool = False


EXPECTED = {
    "text": Expected("page"), "binary": Expected("page"), "plain": Expected("page"), "large": Expected("page"),
    "many": Expected("page"), "stream": Expected("page"),
    "leave": Expected("server", code=4001),
    "drop": Expected("network", "request_failed", -100, 1006),
    # What each is without a session too: the relay of a recorded connection takes no more ahead of the page.
    "behind": Expected("server", answer=(1000, "over")),
    "unread": Expected("page", answer=(4001, "too late"), unread=True),
    "refused": Expected("network", "request_failed", -2, 0, False),
    "slow": Expected("page", "request_failed", -3, 0, False),
    "gone": Expected("page_gone", "request_failed", -3, 0),
    "worker": Expected("page", stack=False), "shared": Expected("page", tab=None, stack=False),
    "service": Expected("page", tab=False, stack=False),
    "open": Expected("still_open", "", code=0),
}


def chat(socket: Socket) -> None:
    socket.send(socket.receive(), frames=2)
    socket.ping(b"still there?")
    echo(socket)


def leave(socket: Socket) -> None:
    socket.send("bye")
    socket.close(4001, "server says")
    socket.receive()


def ahead(fx: Fixture, name: str, messages: int, size: int) -> Offer:
    """Say all of it and close at once, then let the page that waits for it go on."""
    def script(socket: Socket) -> None:
        socket.receive()
        for index in range(messages):
            socket.send(payload(f"{name}-{index}", size))
        socket.close(1000, "over")
        fx.release(f"sockets:{name}")
        socket.receive()
    return Offer(script, deflate=False)


def fixture() -> Fixture:
    fx = Fixture()
    fx.page("/sockets/index.html", INDEX)
    fx.page("/sockets/small.html", SMALL)
    fx.page("/sockets/csp.html", CSP, [("Content-Security-Policy", "connect-src 'none'")])
    fx.page("/sockets/gone.html", GONE)
    fx.script("/sockets/lib.js", LIBRARY)
    for path, source in WORKERS.items():
        fx.script(path, source)
    fx.socket("/sockets/echo", Offer(echo))
    fx.socket("/sockets/chat", Offer(chat, ("chat.v1", "chat.v2"), headers=(
        ("Set-Cookie", "socket=opened; Path=/sockets"), ("X-Reb-Socket", "one"))))
    fx.socket("/sockets/plain", Offer(echo, deflate=False))
    fx.socket("/sockets/leave", Offer(leave))
    fx.socket("/sockets/drop", Offer(lambda socket: socket.send("gone without a word")))
    # One pipe to the page holds 131,000 bytes, so it takes the first and the server's close behind it. The network
    # service reads no further than the end of the up to 131,072 bytes in hand when the pipe is full. With its frame
    # headers the second is longer than both together, so its close waits in the socket. Its messages fill two pipes to
    # the last byte: a relay with another pipe ahead of the page would let that close through.
    fx.socket("/sockets/behind", ahead(fx, "behind", 6, 20_000))
    fx.socket("/sockets/unread", ahead(fx, "unread", 40, 6_550))
    fx.socket("/sockets/refused", Offer(None, status=403, headers=(("X-Reb-Why", "not today"),), body=b"no\n"))
    fx.socket("/sockets/slow", Offer(None, hold="sockets:slow"))
    return fx


# What the session stored ---------------------------------------------------


def number(payload: bytes, offset: int, size: int) -> int:
    return int.from_bytes(payload[offset:offset + size], "little")


@dataclass
class Closed:
    """protocol/native-websocket-v1.md, `websocket_closed`."""

    closer: str
    opened: bool
    clean: bool
    code: int
    status: int
    segments: int
    lost_segments: int
    # messages, bytes, wire bytes, lost
    sent: list[int]
    received: list[int]
    controls: int
    # The wire bytes are those of every message.
    sizes_known: bool

    @classmethod
    def of(cls, event: dict) -> Closed:
        payload = bytes.fromhex(event["payload"])
        return cls(CLOSERS.get(payload[4], f"closer_{payload[4]}"), bool(payload[5] & 1), bool(payload[5] & 2),
                   number(payload, 6, 2), number(payload, 12, 2), number(payload, 16, 4), number(payload, 20, 4),
                   [number(payload, 24 + 8 * index, 8) for index in range(4)],
                   [number(payload, 56 + 8 * index, 8) for index in range(4)], number(payload, 88, 8),
                   bool(payload[5] & 16))


def log_entries(content: bytes):
    """The message log, from the contract alone: (kind, direction, opcode, flags, message, length, bytes)."""
    magic, version, size = struct.unpack_from("<8sHH", content)
    if magic != b"REBWSLOG" or version != 1 or size != 32:
        raise ValueError("this is no message log of version 1")
    at = 32
    while at < len(content):
        kind, direction, opcode, flags, _code, message, _time, length = struct.unpack_from("<BBBBIQQQ", content, at)
        at += 32
        held = content[at:at + length] if flags & 1 else None
        at += length if flags & 1 else 0
        yield kind, direction, opcode, flags, message, length, held


class Store:
    """The records and artifacts of one ended session, by connection."""

    def __init__(self, directory: Path) -> None:
        self.events = list(Ended(directory).events())
        self.artifacts = directory / "artifacts"
        manifest = self.artifacts / "manifest.jsonl"
        self.manifest = {item["artifact_id"]: item for item in map(json.loads, manifest.read_text().splitlines())}

    def of(self, request: str) -> list[dict]:
        return [event for event in self.events if event.get("request_id") == request]

    def named(self) -> dict[str, list[str]]:
        """The request IDs of each case, from the target its page asked for."""
        found: dict[str, list[str]] = {}
        starts = {event["request_id"] for event in self.events
                  if event["type"] == "request_started" and event.get("loader_kind") == SOCKET_LOADER}
        for event in self.events:
            if event["type"] == "request_target" and event["request_id"] in starts:
                target = bytes.fromhex(event["payload"])[12:].rstrip(b"\0").decode()
                found.setdefault(target.partition("?c=")[2], []).append(event["request_id"])
        return found

    def messages(self, request: str) -> tuple[list[Message], list[Message], list[str]]:
        """Every message of a connection, in order, those without their last part, and what is wrong with its log."""
        open_, done, problems = {}, [], []
        wire: dict[tuple[int, int], int] = {}
        compressed = False
        for event in self.of(request):
            if event["type"] == "websocket_opened":
                compressed = bool(bytes.fromhex(event["payload"])[4] & 4)
            if event["type"] != "websocket_messages":
                continue
            item = self.manifest.get(event["artifact_id"])
            if item is None:
                problems.append(f"a segment has no artifact, state {bytes.fromhex(event['payload'])[4]}")
                continue
            for kind, direction, opcode, flags, at, length, held in log_entries(
                    (self.artifacts / item["content_path"]).read_bytes()):
                if kind == 2:
                    wire.update({(direction, at + index): size
                                 for index, (size,) in enumerate(struct.iter_unpack("<Q", held))})
                if kind != 1:
                    continue
                if flags & 2:
                    open_[direction] = [at, opcode, 0, hashlib.sha256(), item["sensitive"]]
                part = open_.get(direction)
                if part is None or part[0] != at:
                    problems.append(f"message {at} has a part without its first")
                    continue
                if (held is not None) != item["sensitive"]:
                    problems.append(f"message {at} keeps bytes in an artifact that says otherwise")
                part[2] += length
                part[3].update(held or b"")
                if flags & 4:
                    done.append((direction, *open_.pop(direction)))

        def message(direction, at, opcode, length, digest, content) -> Message:
            # Without compression the two sizes are the same. With it a size that is not there is not known.
            return Message("sent" if direction == 1 else "received", "text" if opcode == 1 else "binary", length,
                           wire.get((direction, at), None if compressed else length),
                           digest.hexdigest() if content else "")

        return ([message(*part) for part in done],
                [message(direction, *part) for direction, part in open_.items()], problems)


def direction_problems(way: str, stored: list[Message], served: list[Message], ended: bool) -> list[str]:
    """Two lists of one direction. A connection that went on after the capture has more on the wire."""
    have, want = ([m for m in messages if m.direction == way] for messages in (stored, served))
    if len(have) > len(want) or (ended and len(have) != len(want)):
        return [f"{len(have)} messages {way}, the server had {len(want)}"]
    for index, (mine, wire) in enumerate(zip(have, want)):
        if mine != (replace(wire, wire_length=None) if mine.wire_length is None else wire):
            return [f"message {index} {way} is {mine}, on the wire it was {wire}"]
    return []


def connection_problems(store: Store, name: str, request: str, served: Receipt, want: Expected) -> list[str]:
    records = store.of(request)
    by_type: dict[str, list[dict]] = {}
    for event in records:
        by_type.setdefault(event["type"], []).append(event)
    said, problems = served.conversation, []
    if said is None:
        return ["the server never saw it"]
    if [len(by_type.get(kind, [])) for kind in ("request_started", "websocket_closed")] != [1, 1]:
        return [f"records {({kind: len(found) for kind, found in by_type.items()})}"]
    start, closed = by_type["request_started"][0], Closed.of(by_type["websocket_closed"][0])
    first = [event for event in store.events if event["type"] == "request_initiated"
             and event["process_id"] == start["initiator_process_id"]
             and event["request_id"] == str(start["initiator_request_id"])]
    if len(first) != 1:
        problems.append(f"{len(first)} records say that a script opened it")
    if want.tab is not None and (start["tab_id"] != 0) != want.tab:
        problems.append(f"it is of tab {start['tab_id']}")
    if want.stack and first and not any(
            event["type"] == "request_initiator_stack" and event["process_id"] == first[0]["process_id"]
            and event["request_id"] == first[0]["request_id"] for event in store.events):
        problems.append("it has no stack of the script that opened it")
    opened = by_type.get("websocket_opened", [])
    if len(opened) != int(want.opened) or closed.opened != want.opened:
        problems.append(f"{len(opened)} opened records, the end says opened {closed.opened}")
    if opened:
        payload = bytes.fromhex(opened[0]["payload"])
        extensions = payload[16:16 + number(payload, 12, 2)].decode()
        if (number(payload, 10, 2), extensions.partition(";")[0]) != (len(said.protocol), said.extensions):
            problems.append(f"it opened with {number(payload, 10, 2)} bytes of sub-protocol and {extensions!r}")
    if (closed.closer, closed.code) != (want.closer, want.code):
        problems.append(f"closed by {closed.closer} with {closed.code}, expected {want.closer} with {want.code}")
    if closed.clean != (want.row == "request_completed"):
        problems.append(f"closed clean {closed.clean}")
    if closed.status != said.status:
        problems.append(f"status {closed.status}, the server sent {said.status}")
    if closed.controls != said.pings:
        problems.append(f"{closed.controls} ping and pong frames, the server sent {said.pings}")
    if want.answer and said.page_close != want.answer:
        problems.append(f"the server got the close {said.page_close}, expected {want.answer}")
    stored, cut, log = store.messages(request)
    unread = ["received"] if want.unread else []
    problems += log + [f"the last message {m.direction} has no last part" for m in cut if m.direction not in unread]
    for way, totals in (("sent", closed.sent), ("received", closed.received)):
        problems += direction_problems(way, stored, said.messages, way not in unread and want.closer != "still_open")
        mine = [message for message in [*stored, *cut] if message.direction == way]
        if totals != [len(mine), sum(m.length for m in mine), sum(m.wire_length or 0 for m in mine), 0]:
            problems.append(f"the end counts {totals} {way}, the log holds {len(mine)} messages")
        unknown = sum(m.wire_length is None for m in mine)
        if unknown and (closed.sizes_known or closed.closer in SETTLED):
            problems.append(f"{unknown} messages {way} have no size on the wire")
    ends = [(event["type"], event["error_code"]) for event in records
            if event["type"] in ("request_completed", "request_failed")]
    if ends != ([(want.row, want.error)] if want.row else []):
        problems.append(f"the row ends with {ends}, expected {want.row or 'nothing'} {want.error}")
    return problems


def refused_in_page_problems(store: Store) -> list[str]:
    """The connection a page's policy refused: its row is the page's own, and says why."""
    failed = [event for event in store.events if event["type"] == "request_failed"
              and bytes.fromhex(event["payload"]) == b"content_security_policy"]
    if len(failed) != 1 or failed[0]["error_code"] != -30:
        return [f"{len(failed)} rows were refused by a page's policy"]
    started = [event for event in store.events if event["type"] == "request_initiated"
               and (event["process_id"], event["request_id"]) == (failed[0]["process_id"], failed[0]["request_id"])]
    return [] if len(started) == 1 and started[0].get("scheme_class") in (3, 4) else ["its row does not say it was a socket"]


def recorder_problems(store: Store, connections: int) -> list[str]:
    found = [bytes.fromhex(event["payload"]) for event in store.events if event["type"] == "websocket_recorder"]
    if [payload[4] for payload in found] != [1, 2]:
        return [f"recorder records {[payload[4] for payload in found]}"]
    totals = [number(found[1], offset, 8) for offset in range(8, 72, 8)]
    problems = []
    if totals[0] != connections:
        problems.append(f"the recorder counts {totals[0]} connections, {connections} are stored")
    if totals[5] or totals[7]:
        problems.append(f"the recorder counts {totals[5]} lost messages and {totals[7]} lost segments")
    return problems


def check(context: Context, directory: Path, fx: Fixture, page: dict) -> None:
    report, store = context.report, Store(directory)
    named, served = store.named(), {}
    for receipt in fx.receipts(prefix="/sockets/"):
        if receipt.conversation:
            served.setdefault(receipt.request.query.get("c", ""), []).append(receipt)
    for name, want in EXPECTED.items():
        if name == "stream" and name not in page:
            report.skipped(ISSUE, name, "this browser has no WebSocketStream")
            continue
        found, there = named.get(name, []), served.get(name, [])
        if (len(found), len(there)) != (1, 1):
            report.failed(ISSUE, name, f"{len(found)} connections stored, the server had {len(there)}")
            continue
        problems = connection_problems(store, name, found[0], there[0], want)
        # What the page was told: refused and lost connections look alike to it.
        if name in page and page[name][0] != (want.code or 1006):
            problems.append(f"the page was told {page[name]}")
        report.check(ISSUE, name, problems, f"{len(there[0].conversation.messages)} messages on the wire, "
                                            f"ended by {want.closer}")
    report.check(ISSUE, "refused by the page's policy", refused_in_page_problems(store), "one row, with its reason")
    report.check(ISSUE, "recorder totals", recorder_problems(store, sum(map(len, named.values()))),
                 f"{len(named)} connections, nothing lost")
    with Ended(directory).reading(context.backend) as api:
        problems: list[str] = []
        for name in ("text", "refused"):
            if name in named and name in served:
                hops = api.get("/api/request-headers", session_id=store.events[0]["session_id"],
                               request_id=named[name][0]).get("hops", [])
                if len(hops) != 1:
                    problems.append(f"{name}: {len(hops)} handshakes")
                    continue
                check_hop(SimpleNamespace(api=api), name, hops[0], served[name][0], problems)
        report.check(ISSUE, "handshake headers", problems, "as the server got and sent them, cookies included")
        rows = api.get("/api/requests", type="socket", limit=1).get("matching")
        completeness = api.get("/api/session/completeness")
    causes = [cause.get("code") for cause in completeness.get("causes") or []]
    # One connection more: the page's own policy refused it.
    problems = [f"{rows} WebSocket rows"] if rows != len(named) + 1 else []
    if completeness.get("verdict") not in ("complete", "complete_with_named_exclusions"):
        problems.append(f"the verdict is {completeness.get('verdict')}: {causes}")
    report.check(ISSUE, "requests and completeness", problems, f"{rows} rows, verdict {completeness.get('verdict')}")


def check_small(context: Context, directory: Path, fx: Fixture) -> None:
    store = Store(directory)
    starts = [event["request_id"] for event in store.events
              if event["type"] == "request_started" and event.get("loader_kind") == SOCKET_LOADER]
    served = [receipt.conversation for receipt in fx.receipts("/sockets/echo") if receipt.conversation]
    problems = []
    if (len(starts), len(served)) != (1, 1):
        problems.append(f"{len(starts)} connections stored, the server had {len(served)}")
    else:
        stored, cut, problems = store.messages(starts[0])
        problems += [f"the last message {message.direction} has no last part" for message in cut]
        bare = [Message(m.direction, m.type, m.length, m.wire_length, "") for m in served[0].messages]
        for way in ("sent", "received"):
            problems += direction_problems(way, stored, bare, True)
        problems += recorder_problems(store, 1)
        logs = [item for item in store.manifest.values() if item["kind"] == "websocket_messages"]
        problems += [f"an artifact names {item['url']}" for item in logs if item["url"].count("/") > 2]
        problems += ["a message log is marked sensitive" for item in logs if item["sensitive"]]
    context.report.check(ISSUE, "a session without content", problems,
                         "number, direction, kind and size of every message, no byte of one and no path")


def session(context: Context, name: str, page: str, beacon: str, flags: list[str], end) -> tuple | None:
    """Run one page to its beacon and end its session: the stored folder, the fixture and the page's answer."""
    with fixture().start() as fx:
        try:
            launched = context.start(name, fx, page, [*FLAGS, *flags])
        except (StartError, subprocess.TimeoutExpired, ValueError, KeyError) as error:
            context.report.failed(ISSUE, name, f"the session did not start: {error}")
            return None
        try:
            missing = fx.wait_beacons([beacon], LIMIT_SECONDS - 10)
            answer = fx.beacon(beacon) or {}
            if missing or not answer.get("ok"):
                context.report.failed(ISSUE, name, f"the page did not finish: {answer.get('error', 'no answer')}")
                return None
            if not end(launched):
                context.report.failed(ISSUE, name, "the session did not end in time")
                return None
            return launched.directory, fx, answer["value"]
        except (ApiError, OSError) as error:
            context.report.failed(ISSUE, name, f"{type(error).__name__}: {error}")
            return None
        finally:
            launched.close()


def at_limit(launched: Launched) -> bool:
    return launched.wait_limit(LIMIT_SECONDS + 30)


def at_once(launched: Launched) -> bool:
    launched.end()
    return launched.wait_ended(60)


def run(context: Context) -> None:
    whole = session(context, "content", "/sockets/index.html", "sockets:ran",
                    [*CONTENT, "--duration-seconds", str(LIMIT_SECONDS)], at_limit)
    if whole:
        check(context, *whole)
    small = session(context, "metadata", "/sockets/small.html", "sockets:small", [], at_once)
    if small:
        check_small(context, small[0], small[1])
