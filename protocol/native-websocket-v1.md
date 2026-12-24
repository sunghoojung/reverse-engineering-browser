# Native WebSocket records v1

A session records every WebSocket a page, a dedicated or shared worker, or a
service worker opens while it captures: the attempt, the script that opened it,
the handshake with its real headers, every message in both directions in order,
and who ended the connection and how. `WebSocket` and `WebSocketStream` share
one channel in Blink, so both are covered by the same records.

A connection is a row of Traffic like any request. It uses the network records
of [network v2](native-network-v2.md) and [network v3](native-network-v3.md) for
everything a request has, and four records of its own for what a request does
not have. This contract replaces the retired CDP capture
([WebSocket capture v1](websocket-capture-v1.md)).

[The fixture](#the-fixture) holds two whole sessions with every case below, made
by the real encoder and stored by the real receiver and broker. Build and check
a reader against it.

## Numbers

| Item | Value |
| --- | --- |
| Event type 55 | `websocket_recorder` |
| Event type 56 | `websocket_opened` |
| Event type 57 | `websocket_messages` |
| Event type 58 | `websocket_closed` |
| Loader kind 12 | `websocket` |
| Artifact kind 15 | `websocket_messages` |
| Capture origin 21 | `websocket` |
| Exclusion class 73, 74 | `web_transport`, `web_rtc_connection` |
| Chromium patch 0077 | `observe-websocket-handshakes-and-frames` |
| Chromium patch 0078 | `record-websocket-starts` |
| Brave patch 0030 | `name-websockets-shields-refused` |

The C++ definitions are `include/reb/websocket.hpp` (consumers) and the
overlay's `common/native_websocket.h` (producer). `tests/websocket_test.cpp`
keeps them equal. Every integer below is little endian and every byte not named
is zero.

## The records of one connection

In the order the browser writes them. The parent of every child is the
`request_started`.

| Record | When | What it says |
| --- | --- | --- |
| `request_initiated` (renderer) | the script opened it | method `GET`, host, scheme class 3 `ws` or 4 `wss`, frame or worker as `loader_kind` 16 to 20, with its [stack](native-network-v3.md#request-initiator-stacks) and JavaScript invocation, as for any request |
| `request_started` | the browser was asked to connect | `loader_kind` 12, scheme class 3 or 4, resource type 6 (`subresource`, since Chromium has none for a socket), tab, frame or worker, `initiator_request_id` and `initiator_process_id` of the record above |
| `request_target`, `request_body`, `request_headers` | with it | the children every request has: the whole URL (content), an empty body, the headers the page gave |
| `request_headers` (source `network`), `cookie_list` | the handshake was sent | the headers and cookies really sent |
| `response_started` | the server answered | the status: 101 for an opened connection, or 200 when it runs over HTTP/2 or HTTP/3 |
| `response_headers`, `cookie_list` | with it | the headers and cookies really received, `Set-Cookie` included |
| [`websocket_opened`](#websocket_opened-type-56) | the page may send | the selected sub-protocol and the extensions in use |
| [`websocket_messages`](#websocket_messages-type-57) | once per stored segment of the log | which messages the segment holds, and where it is |
| [`websocket_closed`](#websocket_closed-type-58) | the end, or the end of the capture | who closed it, code, whether clean, the totals and the loss |
| `request_completed` or `request_failed` | the end | the row's own end, below |

There is no `response_body` record: a handshake has no body.

Over HTTP/2 and HTTP/3 a connection opens with an extended `CONNECT`
([RFC 8441](https://www.rfc-editor.org/rfc/rfc8441),
[RFC 9220](https://www.rfc-editor.org/rfc/rfc9220)), which a server answers with
200. No upgrade takes place, so no 101 is sent, and every status in these records
is the one that was: do not tell an opened connection by it but by its
`websocket_opened`.

How the row ends:

| What happened | `closer` | Row |
| --- | --- | --- |
| Closed with a closing handshake, by the page or the server | 1 or 2 | `request_completed`, status 101 or 200 |
| The connection was lost, or ended without a whole closing handshake | 1, 2 or 3 | `request_failed`, `ERR_CONNECTION_CLOSED` (-100) |
| The script closed it, or aborted its `WebSocketStream`, before it opened | 1 | `request_failed`, `ERR_ABORTED` (-3), and no `websocket_opened` |
| The server refused the handshake, or the network failed | 3 | `request_failed` with the network error, and the server's status when it answered |
| The server broke the protocol, for example with a text frame that is not UTF-8 | 3 | `request_failed`, `ERR_FAILED` (-2), and an entry `failed` with the message the console prints |
| The document or worker went away, or into the back/forward cache | 4, or 1 or 2 when that side had closed before | `request_failed`, `ERR_ABORTED` (-3) |
| The page's own part of the browser gave up on it: a message larger than it takes, or a `Blob` to send whose bytes it could not read | 5 | `request_failed`, `ERR_FAILED` (-2), and an entry `failed` with the message the console prints, open or not |
| Shields refused it | 5 | `request_failed` payload `blocked_by_shields`, -20, as for a [request](native-network-v3.md#what-shields-did) |
| Another part of the browser refused it: an extension, a policy, or the check of what the page's process may ask for | 5 | `request_failed`, -20, with the ordinary payload `failed` |
| Refused in the page before the browser was asked | none | the renderer's own `request_failed`, below |
| Still open when the capture ended | 6 | no end record, as for a request in flight. One that had ended just before has its own end instead |

A connection the page's own security refused never reaches the browser. The
renderer ends its row with a `request_failed` whose payload names the reason:
`content_security_policy` (`ERR_BLOCKED_BY_CSP`, -30), `mixed_content`,
`subresource_filter` (`ERR_BLOCKED_BY_CLIENT`, -20) or `too_many_sockets`
(`ERR_INSUFFICIENT_RESOURCES`, -12: Chromium's limit for a page, or Brave's for
a site). Such a row has a start, a stack and this end, and none of the records
above that the browser writes. Its `blocked_reason` says why, as that of any
request the page refused does
([requests blocked before the network](native-network-v3.md#requests-blocked-before-the-network)).

The row keeps the URL the page asked for. When HTTP Strict Transport Security
turns `ws` into `wss` on the way, the headers sent and the port are those of the
secure connection.

A handshake can be sent twice: a proxy or a server that asks for a sign-in, or a
reused connection that had just closed. Each has its own `request_headers`, in
order. An answer that only asked for a sign-in has no `response_started`.

`encoded_data_length` and `decoded_body_length` of the row's end are the bytes
received on the wire and by the page. Those sent are in `websocket_closed`.

A browser request ID of a connection starts at `1 << 48`, so it never meets one
of a URL request.

### `websocket_opened` (type 56)

128 bytes, a request child: parent, request, tab, frame, initiator and
BrowserContext are those of the `request_started`.

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 2 | version, `1` |
| 2 | 2 | size, `128` |
| 4 | 1 | flags: bit 0 a sub-protocol was selected, bit 1 `extensions` is cut, bit 2 `permessage-deflate` is in use, bit 3 the sizes on the wire are observed |
| 6 | 2 | status of the handshake, 101 or 200 |
| 8 | 2 | sub-protocols the page asked for |
| 10 | 2 | length of the selected sub-protocol |
| 12 | 2 | length of `extensions` |
| 16 | 112 | `extensions`, printable ASCII, for example `permessage-deflate; client_max_window_bits=15`. A tab, which a server may send between them, is written as a space |

The selected sub-protocol and those asked for are values a page chose, so only
their length and number are here. Their text is `Sec-WebSocket-Protocol` in the
stored header blocks.

### `websocket_messages` (type 57)

One segment of the connection's [message log](#the-message-log). `artifact_id`
names its artifact and is nonzero exactly when `state` is 1 or 2.

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 2 | version, `1` |
| 2 | 2 | size, `128` |
| 4 | 1 | state |
| 5 | 1 | flags: bit 0 the log holds payloads |
| 8 | 4 | `index` of the segment in the connection, from 0 |
| 12 | 4 | entries in the segment |
| 16 | 24 | messages sent: `first` (8), `started` (4), `finished` (4), `bytes` (8) |
| 40 | 24 | messages received: the same |
| 64 | 8 | length of the whole segment |
| 72 | 8 | monotonic time of its first entry, ns |
| 96 | 32 | SHA-256 of what was stored |

| State | Meaning |
| ---: | --- |
| 1 `captured` | The whole segment is stored. |
| 2 `captured_cut` | The capture ended while the segment was still being written; its start is stored, perhaps up to the middle of an entry. |
| 10 `artifact_unavailable` | No artifact channel. |
| 11 `transfer_refused` | The receiver refused it or the transfer failed. |
| 13 `disk_reserve` | Refused to keep the disk's reserve free. |

`first` is the number of messages of that direction that started before this
segment. `started` and `finished` count those that began and ended in it, so a
message that spans segments is started in one and finished in another. Segments of
one connection have consecutive indexes and nothing is ever left out between
them: a segment that is not stored still has its record, with its ranges, bytes
and reason.

Each message that starts and each that ends is an entry, so neither the `started`
nor the `finished` of both directions together are more than `entries`. No count
of messages or bytes in this record or in `websocket_closed` is above 2^53. A
record that says otherwise is damaged and read as none: a reader must not take
its numbers for a length to allocate. Where the numbers of two segments leave a
gap, the messages between them are missing with their record; where they overlap,
a message counts once.

The record names the artifact before the receiver has confirmed it. When the
transfer fails after that, or has no answer yet when the capture ends, an
`artifact_capture_failed` names the same artifact. It says what the browser knew,
and the list of stored artifacts (`artifacts/manifest.jsonl`) has the last word: a
segment it holds is stored, whatever that record says. The last segment of every
connection that is open when a session ends usually has such a mark and is stored.

### `websocket_closed` (type 58)

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 2 | version, `1` |
| 2 | 2 | size, `128` |
| 4 | 1 | closer: 1 `page`, 2 `server`, 3 `network`, 4 `page_gone`, 5 `browser`, 6 `still_open` |
| 5 | 1 | flags: bit 0 it was open, bit 1 clean, bit 2 `code` is given, bit 3 the log holds the reason's text, bit 4 `wire_bytes` covers every message |
| 6 | 2 | close code the page saw, `1006` for a lost connection |
| 8 | 4 | network error, signed, 0 when the network named none |
| 12 | 2 | status of the handshake |
| 14 | 2 | length of the reason, or of the failure's message |
| 16 | 4 | segments of the log |
| 20 | 4 | segments not stored |
| 24 | 32 | sent: `messages`, `bytes`, `wire_bytes`, `lost` (8 each) |
| 56 | 32 | received: the same |
| 88 | 8 | ping and pong frames that arrived |

`closer` is the side whose close came first on the wire: `page` when the script
closed it, `server` when Chromium had answered the server's close by then,
`network` when neither did and the connection ended anyway or was never made. So
it is `server` too where the page had asked to close and its close still waited
behind messages it had sent, and `page` where the server's close was still
unread behind messages the page had no room for. It is `page_gone` when the
document or worker went away with the connection open, `browser` when the
browser refused it or gave up on it. A network service that stops while it has a
connection, or while it opens one, is `network`: only an attempt it was never
asked for is the browser's. A page can leave while the server's close waits
unread behind messages: Chromium still answers that close, and `closer` is then
`server`.

`clean` is the page's `wasClean`. It is not whether the closing handshake was
whole, which is how the row ends: a page whose own data had not all left it by
then is told `false` after a whole handshake too. The page itself says so to the
browser. One that says nothing for 5 seconds, or not before the capture ends, has
`clean` when the handshake was whole.

A page can go on sending until it is told of the end. What the network service
had of it by then and did not send, because it had answered the server's close or
the connection was gone, is a message like any other, but on no wire: it is not
in `wire_bytes`, and bit 4 is then clear. What the page gives to `send` after that
stays in the page and is in no log. Without a session it is the same: such a
message stays in `bufferedAmount`, and `wasClean` is `false`.

`lost` counts messages of which no byte or not every byte is stored, each once.
It is what the browser knew when it wrote the record: a segment the receiver
refuses later is an `artifact_capture_failed`, and is counted in the recorder's
totals. A segment with an `artifact_capture_failed` before this record is in
`lost`: take its messages off when the list of stored artifacts holds it.

### `websocket_recorder` (type 55)

Written by the browser process when a capture begins (`started`) and when it
ends (`ended`), about no request, tab or frame. Payload size 80.

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 2 | version, `1` |
| 2 | 2 | size, `80` |
| 4 | 1 | state: 1 `started`, 2 `ended` |
| 5 | 1 | flags: bit 0 payloads are kept, bit 1 message logs are kept, bit 2 other connections are counted (classes 73 and 74) |
| 8 | 64 | `connections`, `opened`, `still_open`, `sent_messages`, `received_messages`, `lost_messages`, `segments`, `lost_segments` (8 each), all zero in `started` |

`started` is what makes "no WebSocket" a statement: with it, a session without
a connection had none. See [completeness](#what-a-session-says-it-left-out).

## The message log

The messages of a connection are entries of one log, cut into segments. A segment is
an artifact of kind 15 and origin 21, MIME type
`application/x-reb-websocket-log`. Its `creator_event_id` is the sequence of the
connection's `request_started`.

Why not one artifact for each message, or one for the connection:

- **A million small messages.** An artifact costs a file, a manifest line and
  two transfer frames. An entry costs 32 bytes and what the message holds, and
  32 bytes is all a message costs besides.
- **One message of 100 MB.** It is written in parts as it arrives, as a response
  body is, and moves on to the next segment where one is full. Nothing holds it
  whole and no size is refused.
- **A session that ends badly.** A receiver keeps only artifacts that are
  finished. One log for the connection would be lost whole with the browser;
  segments lose the last few seconds.
- **A connection that goes on.** What was said is readable while it is open.

A segment ends when it holds 8 MiB, or when it is as old as a 32nd of the
connection's age, never under 1 second nor over 10. An idle connection writes
nothing. So a page that opens many short connections pays one small file for
each, and one that streams for hours gets one segment for each 8 MiB and at most 6
a minute besides.

### A segment

A header of 32 bytes, then entries to the end.

| Offset | Size | Header field |
| ---: | ---: | --- |
| 0 | 8 | `REBWSLOG` |
| 8 | 2 | version, `1` |
| 10 | 2 | size of an entry's head, `32` |
| 12 | 4 | index of the segment |
| 16 | 8 | messages sent before it |
| 24 | 8 | messages received before it |

| Offset | Size | Entry field |
| ---: | ---: | --- |
| 0 | 1 | kind |
| 1 | 1 | direction: 1 sent by the page, 2 received, 0 neither |
| 2 | 1 | opcode: 1 text, 2 binary, 0 for other kinds |
| 3 | 1 | flags: bit 0 `length` bytes follow, bit 1 first part, bit 2 last part, bit 3 clean |
| 4 | 4 | code |
| 8 | 8 | message number in its direction, from 0 |
| 16 | 8 | monotonic time, ns, on the clock of every event |
| 24 | 8 | length |

| Kind | Entry | Meaning |
| ---: | --- | --- |
| 1 | message | Part of a message. A whole small message is one entry with bits 1 and 2. |
| 2 | wire sizes | `length` / 8 sizes of 8 bytes: what the messages from `message` on took on the wire. Only with `permessage-deflate`. |
| 3 | page close | The script asked to close: `code` (0 when it gave none, or when the connection was not open yet) and the reason. |
| 4 | server close | The server's close frame arrived and was answered. |
| 5 | dropped | The connection is closed: `code`, clean (the page's `wasClean`), and the reason the page got. |
| 6 | failed | It failed: `code` is the network error as a signed number, and the message the browser prints. |

Entries stand in the order of the network service, where a message is taken from
the page and put on the connection or the other way round. So sent and received
messages, closes and the end interleave as they did there. The time is when the
browser process heard of that part, also when it had to wait for room.

The network service reports the wire sizes of a direction when 256 have piled up,
or 500 ms after the first unreported one, and once more when the connection ends,
and over another pipe than the messages. So their entry can stand after or before
the messages it is about, also in another segment. The entries of one direction
leave no message out and are in message order, each from where the one before
ended, so an entry that starts after a message ends the search for its size
forward, and one that ends before it the search backward. Where neither stands, a
segment that starts more than 2 s after or before the message is the last one worth
reading. A size that is not found is not known, which does not make it the length:
the exact sum of a direction is `wire_bytes` of `websocket_closed`, when bit 4 of
its flags is set.

A connection has at most one entry of kind 3, and no message the page sent comes
after it. What is in it is what goes to the server, unless `closer` is `server`:
Chromium had answered the server's close by then, with the server's own code, and
the page's close did not go out. The entry of kind 4 says that this answer went
out. The two can stand in either order: `closer` says whose close was first, not
the log. Blink refuses a wrong code
or a reason over 123 bytes before it asks, but a page's process that is not Blink
can ask for anything, and the network service then sends 1011 without a reason,
or no reason when it is not UTF-8.

To read a message, take its entries of one direction and number in order, across
segments, from the one marked first to the one marked last, and join their bytes.
A message whose parts are missing or not marked last is cut: say so. One without
an end can still go on while the connection is open. Once that is over nothing
more comes, and it is `unfinished`, unless a segment behind its last part is not
stored: then that is why. Skip an
entry of a kind you do not know: its bytes follow only when bit 0 is set. Skip
one that breaks a rule above in the same way while its length still fits in the
segment, go on behind it, and say that the segment is not whole.

A session without content capture has the same log with every entry's bit 0
clear and no text: number, direction, kind, size and time of every message
remain. Its artifact names the origin of the server and is not sensitive. With
content the artifact names the whole `ws` or `wss` URL and is sensitive, like a
response body.

### Text and bytes

A payload is what the script sent or what it was given: after the masking and
the compression of the protocol are undone. Text is UTF-8. The compressed bytes
are not kept, since they add nothing to the message and depend on every one
before it, but their size is: an entry of kind 2, `wire_bytes` in the record.
Without `permessage-deflate` the two are the same size, but for a message sent
after [the connection was gone](#websocket_closed-type-58), which has none on the
wire. Sizes on the wire leave out the 2 to 14 bytes of the frame's own head.

## Where it is watched

Three places, each for what is true there.

| Place | What it is the truth about | What it cannot see |
| --- | --- | --- |
| Blink's `WebSocketChannelImpl` (patch 0078) | that a script opened it, which one, from which stack, what the page's own security refused, and whether all it sent had left it at the end | the headers sent, the frames, whether a send left the process |
| The network service, at the connection itself (patch 0077) | headers and cookies as sent and received, refused handshakes, the messages in order in both directions, sizes on the wire, number of ping and pong frames, the end | what the script gave to `send` and has not left the page |
| The browser process, at `WebSocketConnectorImpl` (overlay `browser/native_websocket_relay.cc` and `browser/native_websocket_connection.cc`) | that it was asked to connect and by whom, what a policy, an extension or Shields refused, and the page's `wasClean` | what is said on the connection |

The messages are not taken in the page: a page process is not trusted to say what
it sent, it can end at any time, and a store of its messages would have to leave
it anyway. The network service copies each part of a message to the browser
process as it hands it on, and the browser process records it. It sits on the
page's side of compression and masking, and Shields and extensions only have a
say in the handshake, so what is recorded is what the page did and got.

A page sees no object, property or event of this, and a connection that is not
recorded is not touched. A recorded one behaves the same to its page and to its
server: the same messages, codes, order and `bufferedAmount`. Only its handshake
passes through the browser process. From then on the page and the network service
have each other and the two pipes they always have, and nothing stands between
them.

That is not a detail. Whether a message of the page's still goes out when both
sides close at once is a race between the page and the server's close: the page
puts at most 131,000 bytes into its pipe, waits until the network service took
some, and goes on, and the network service sends nothing after it has answered
the server's close. Another process in the way makes each such round longer, and
the server then gets another number of messages than without a session, however
exactly that process passes everything on.

It stays a race, and one thing a session adds to it is left: the network service
copies each part once more, for the browser process. So the server gets one of the
numbers of messages it gets without a session, each about as often and not
exactly as often.

The network service waits for the browser process in one case only: when 1 MiB of
a connection's messages is on its way there (each part counts 256 bytes more than
it holds). It then takes nothing more from the page or the server until the
browser process has recorded some of it.

What a page that is behind with reading learns of the end, and when, is up to the
network service, and the same with and without a session:

| The connection ends and the page has not read everything | The page |
| --- | --- |
| The server closes it, or it is lost and a read finds that out | learns of it when its pipe took everything before. One that is paused in the debugger, or busy in a long task, reads on where it was and gets all of it before the end. A `WebSocketStream` whose script does not read is told of the end with up to 131,000 bytes unread, and throws them away |
| The page asks to close before that | its close goes out, and it gets none of the rest |
| It is lost, and a write finds that out | learns of it at once, and gets none of what its pipe had no room for |

So the log can hold messages that the page never got: those that were on their
way when it closed or went away, or when a write found the connection lost.

What no place sees, and a reader should not claim:

- The contents of ping and pong frames, and where a frame ended inside a
  message. Only their number is kept.
- A connection that was open before the capture began, and the browser's own
  sockets.
- Whether the other side got what the page sent. A message is `sent` when the
  network service put it on the connection. One that is lost right then may not
  have carried it.
- Messages the script gave to `send` that had not left the page when it went away
  or when the connection was over. They are in the page's `bufferedAmount`.
- What the page sent after a message that did not leave it whole. The log ends
  with the start of that one.
- Messages the server sent that the network service had not read when the
  connection ended, as those behind a page that asked to close.
- What was on its way to the browser process when the capture ended. A connection
  that ended in that moment can be `still_open`.

### Off and never blocking

Outside a capture nothing is allocated and connections go the way they always
did. During one, a message part waits for room in the artifact memory every
stream shares (32 MiB, of which streams use 24). When 1 MiB of a connection waits,
the network service reads no more of it, so the page or the server is slowed by
the flow control the protocol already has. Nothing is dropped to keep up.

What waits does not grow with the length of a message:

| Where | At most |
| --- | --- |
| Frames of 64 KiB on their way to the receiver, until it has acknowledged them | 24 MiB for the streams of all connections and bodies together |
| Parts of messages between the network service and the recorder | 1 MiB for a connection, 256 bytes counted for each part, and what the page's pipe holds when it ends, 131,000 bytes |
| What is collected for the next frame | 65,536 bytes and one part more |

That is 24 MiB, and about 1 MiB more for each connection whose messages wait. The
digest is taken from the frames and keeps none. The process grows by a little
more than that, since its allocator keeps the freed frames for a while.

Empty messages of the page are not bounded: they take no room in a pipe, so flow
control does not hold them back, here or in Chromium.

A page that puts a message into a typed array can have it stored once more, as a
[runtime buffer](../docs/product/vm-dynamic-debug-v1.md). That recorder is not
part of this one and has its own limit: the browser process maps the page's
whole copy while it stores it, so that the same 100 MB made the process 127 MiB
larger.

Once the connection has ended a full memory holds back the log alone: the page
and the server have heard of it. When the capture ends, connections go on and only
the recording stops. What waited for room then is stored with the memory streams
leave free, or counted as `lost` where that is full too, and a connection that had
ended has its end.

## What a session says it left out

`capture_exclusion` classes 73 `web_transport` and 74 `web_rtc_connection` count
the WebTransport sessions and WebRTC peer connections opened during the capture.
Neither their messages nor their addresses are recorded. Both counts are
browser-wide (`initiator_process_id` 0).

A reader never says "no WebSocket" of a session that did not look:

| The session has | Completeness and summary |
| --- | --- |
| no `websocket_recorder` record | the exclusion `connections_not_recorded`: this browser did not record or count WebSocket, WebTransport and WebRTC connections. So does every session of an older browser and one with network events switched off. |
| `started`, bit 2 set, no class 73 or 74 | nothing to name: there was no such connection |
| class 73 or 74 | a named exclusion with the count |
| `lost` or a segment not stored | the loss `websocket_messages_lost` with the number of messages |

Direct Sockets (`TCPSocket`, `UDPSocket`) are open only to installed isolated
web apps and are neither recorded nor counted. An `EventSource` is a request and
is recorded as one. The connections of an extension's worker are left out and
counted like its requests ([scope](native-network-v3.md#traffic-no-tab-caused)).

A complete or light [recording](native-recording-stream-v1.md) holds what a page
read from a socket as an outside input. That is a different record with a
different purpose, and nothing here changes it.

## Reading a stored session

1. A row whose `request_started` has `loader_kind` 12 is a WebSocket (`socket`).
   Do not go by the scheme: a `request_initiated` alone, refused in the page,
   has no loader kind 12 and is one when its scheme class is 3 or 4. A start can
   be lost: a request with a record 56, 57 or 58 is a WebSocket whatever else is
   stored of it.
2. The children 56, 57 and 58 name the row's `request_started` as parent and
   carry its request, tab and frame. They are not row states.
3. Read the messages of a connection from its 57 records in `index` order. A
   missing index is a lost record; a record without an artifact names why its
   segment is not there; one whose artifact is not in the list of stored ones is
   counted the same way, and an `artifact_capture_failed` that names it says why.
   Never number messages by position: use the number in the entry.
4. While a connection is open its last seconds are not stored yet, and the newest
   message of each direction can be there in part, so read it again. It has no 58.
   A session that ended has a 58 for each connection the recorder followed; one
   whose browser was killed does not, and the last segment may be missing.
5. Payloads, reasons, failure messages and sub-protocols are captured content:
   show them as text and withhold them where content is withheld. Sizes, times,
   numbers, codes, closers and states are not.

## The fixture

`tools/fixtures/native-websocket/` holds two stored sessions, `content` and
`metadata`, with event store, manifest and artifacts, and a `truth.json` that
lists for every connection what the page and the server did. The recorder and
its encoders write the wire records from scripted connections, and the real
receiver and broker store them:

```sh
make build/reb-artifact-receiver build/reb-event-broker
python3 tools/check-native-artifact-capture.py \
  --receiver build/reb-artifact-receiver --broker build/reb-event-broker
```

checks the committed files against a new run, and `--write-websocket-fixture`
writes them again. The cases: text and binary with compression, closed by the
page, closed by the server, one large message over two segments, many small ones,
a dedicated worker, a service worker, refused by the server (403), refused by
Shields, refused by the page's policy, lost, the page gone, a segment the disk had
no room for, and one still open at the end. The last segment of that one is stored
and has a mark all the same, since no answer had come when the capture ended.
