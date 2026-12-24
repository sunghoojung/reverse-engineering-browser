// NativeWebSocketCapture against the production receiver and core validators
// (protocol/native-websocket-v1.md). What hears of a connection in the browser is
// not here: each call below is one it makes.
constexpr std::uint64_t kSocketExpiry = 400'000'000'000;
constexpr std::uint64_t kSocketStart = 1'000'000'000;

void ConfigureSockets(const bool content = true,
                      const std::uint64_t mask = kMask,
                      const std::uint64_t session = kSession) {
  auto& runner = *base::SequencedTaskRunner::GetCurrentDefault();
  runner.tasks.clear();
  runner.posted.clear();
  base::test_now_ns = static_cast<std::int64_t>(kSocketStart);
  auto& client = NativeArtifactSocketClient::Get();
  client.connected = true;
  client.reject_data = false;
  client.transfers.clear();
  const reb::NativeResponseBodyPolicy bodies{.enabled = content};
  reb::NativeNetworkCaptureSink::Get().SetEmitter(Emit, session, mask, kSocketExpiry, content);
  NativeArtifactCaptureSink::Get().SetEmitter(Emit, session, mask, kSocketExpiry, bodies);
  reb::NativeWebSocketCapture::Get().Configure(Emit, session, mask, kSocketExpiry, content);
}

// As NativeProbeSession::StopSession orders it.
void StopSockets() {
  NativeArtifactCaptureSink::Get().SetEmitter(nullptr, 0, 0, 0);
  reb::NativeWebSocketCapture::Get().Configure(nullptr, 0, 0, 0, false);
  reb::NativeNetworkCaptureSink::Get().SetEmitter(nullptr, 0, 0, 0);
}

// Runs the delayed tasks whose time has come, in the order they were posted.
void AdvanceSockets(const std::uint64_t by_ns) {
  base::test_now_ns += static_cast<std::int64_t>(by_ns);
  auto& runner = *base::SequencedTaskRunner::GetCurrentDefault();
  for (std::size_t index = 0; index < runner.tasks.size();) {
    if (runner.tasks[index].posted + runner.tasks[index].first > base::test_now_ns) {
      ++index;
      continue;
    }
    const auto task = std::move(runner.tasks[index].second);
    runner.tasks.erase(runner.tasks.begin() + static_cast<std::ptrdiff_t>(index));
    task();
    index = 0;
  }
  base::SequencedTaskRunner::RunPosted();
}

std::uint64_t SocketNow() {
  return reb::NativeWebSocketCapture::Now();
}

struct SocketSpec {
  std::string url = "wss://fixture.test/live?room=7";
  std::string origin = "https://fixture.test";
  std::vector<std::string> protocols{};
  std::int32_t renderer_request = 0;
  std::uint32_t renderer_process = 0;
  std::uint32_t tab = 1;
  std::uint64_t frame = kFrame;
};

// One connection as the browser hears of it.
struct Socket {
  std::uint64_t id = 0;
  bool followed = false;

  using Direction = reb::NativeWebSocketDirection;
  using Opcode = reb::NativeWebSocketOpcode;
  static reb::NativeWebSocketCapture& Capture() { return reb::NativeWebSocketCapture::Get(); }

  static Socket Connect(const std::uint64_t ordinal, const SocketSpec& spec = {}) {
    network::ResourceRequest request;
    // Chromium's "other subresource"; 0 is the main frame.
    request.resource_type = 6;
    request.url = GURL(spec.url);
    request.headers.SetHeader("Origin", spec.origin);
    if (!spec.protocols.empty()) {
      std::string joined;
      for (const std::string& protocol : spec.protocols) {
        joined += (joined.empty() ? "" : ", ") + protocol;
      }
      request.headers.SetHeader("Sec-WebSocket-Protocol", joined);
    }
    Socket socket;
    socket.id = reb::kNativeWebSocketRequestIdBase + ordinal;
    socket.followed = Capture().Connect({.request_id = socket.id,
                                         .initiator_request_id = spec.renderer_request,
                                         .initiator_process_id = spec.renderer_process,
                                         .tab_id = spec.tab,
                                         .frame_id = spec.frame,
                                         .browser_context_id_high = 5,
                                         .browser_context_id_low = 6},
                                        request, static_cast<std::uint16_t>(spec.protocols.size()));
    return socket;
  }
  static network::mojom::URLResponseHead Head(
      const int status,
      std::vector<std::pair<std::string, std::string>> lines = {}) {
    network::mojom::URLResponseHead head;
    head.mime_type.clear();
    head.alpn_negotiated_protocol = "http/1.1";
    head.emitted_extra_info = true;
    head.headers->code = status;
    head.headers->lines = std::move(lines);
    return head;
  }
  void Open(const std::string_view protocol = {},
            const std::string_view extensions = {},
            const bool wire_observed = true) const {
    Capture().OnResponse(id, Head(101, {{"Upgrade", "websocket"}, {"Connection", "Upgrade"}}));
    Capture().OnOpened(id, protocol, extensions, wire_observed);
  }
  // False when the log had no room; `resumed` then counts the retry signal.
  [[nodiscard]] bool Part(const Direction direction,
                          const Opcode opcode,
                          const bool last,
                          const std::span<const std::uint8_t> bytes,
                          int* resumed = nullptr) const {
    return Capture().OnMessage(id, direction, opcode, last, bytes, SocketNow(),
                               base::OnceClosure([resumed] {
                                 if (resumed) {
                                   ++*resumed;
                                 }
                               }));
  }
  void Text(const Direction direction, const std::string_view text) const {
    Check(Part(direction, Opcode::kText, true,
               {reinterpret_cast<const std::uint8_t*>(text.data()), text.size()}),
          "A message is taken while the pool has room");
  }
  void Binary(const Direction direction, const std::span<const std::uint8_t> bytes) const {
    Check(Part(direction, Opcode::kBinary, true, bytes),
          "A message is taken while the pool has room");
  }
  void Send(const std::string_view text) const { Text(Direction::kSent, text); }
  void Receive(const std::string_view text) const { Text(Direction::kReceived, text); }
};

std::vector<NativeProbeEvent> SocketRecords(const NativeProbeType type,
                                            const std::uint64_t request_id = 0) {
  std::vector<NativeProbeEvent> found;
  for (const NativeProbeEvent& event : events) {
    if (event.header.type == type && (request_id == 0 || event.header.request_id == request_id)) {
      Check(reb::IsValidEvent(std::bit_cast<reb::EventRecord>(event)),
            "Every WebSocket record passes the core validator");
      found.push_back(event);
    }
  }
  return found;
}
reb::WebSocketMessagesPayload MessagesOf(const NativeProbeEvent& event) {
  reb::WebSocketMessagesPayload value;
  Check(reb::DecodeWebSocketMessages(event.inline_payload, value), "websocket_messages decodes");
  return value;
}
reb::WebSocketClosedPayload ClosedOf(const Socket& socket) {
  const auto closed = SocketRecords(NativeProbeType::kWebSocketClosed, socket.id);
  Check(closed.size() == 1, "A connection ends with exactly one websocket_closed record");
  reb::WebSocketClosedPayload value;
  Check(reb::DecodeWebSocketClosed(closed[0].inline_payload, value), "websocket_closed decodes");
  return value;
}
reb::WebSocketRecorderPayload RecorderEnd() {
  const auto records = SocketRecords(NativeProbeType::kWebSocketRecorder);
  Check(!records.empty(), "The recorder wrote its end");
  reb::WebSocketRecorderPayload value;
  Check(reb::DecodeWebSocketRecorder(records.back().inline_payload, value) && value.state == 2,
        "websocket_recorder decodes");
  return value;
}

// Every message of a connection put together again from its stored segments.
struct ReadBack {
  struct Message {
    std::uint8_t opcode = 0;
    std::string bytes;
    std::uint64_t length = 0;
    bool whole = false;
    std::uint64_t wire = 0;
  };
  std::vector<Message> messages[2];
  std::vector<reb::WebSocketLogEntry> events;
  std::vector<std::string> texts;
  std::vector<std::uint8_t> order;
  std::size_t segments = 0;
  bool every_segment_whole = true;
};
ReadBack ReadSocket(const Socket& socket) {
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  ReadBack read;
  std::uint32_t next = 0;
  for (const NativeProbeEvent& event :
       SocketRecords(NativeProbeType::kWebSocketMessages, socket.id)) {
    const auto payload = MessagesOf(event);
    Check(payload.index == next++, "Segments are numbered without a hole");
    if (event.header.artifact_id == 0) {
      continue;
    }
    ++read.segments;
    const auto& transfer = *transfers.at(event.header.artifact_id);
    const auto log = std::as_bytes(std::span(transfer.content));
    Check(Hex(payload.sha256) == Hex(transfer.header.expected_sha256),
          "The record carries the digest of the stored bytes");
    reb::WebSocketLogReader reader(log);
    Check(reader.has_header() && reader.header().segment == payload.index &&
              reader.header().first_sent == payload.sent.first &&
              reader.header().first_received == payload.received.first,
          "A segment starts with its number and the messages before it");
    reb::WebSocketLogEntry entry;
    std::uint32_t entries = 0;
    while (reader.Next(entry)) {
      ++entries;
      const std::string text(reinterpret_cast<const char*>(entry.bytes.data()), entry.bytes.size());
      if (entry.kind == 1) {
        auto& list = read.messages[entry.direction - 1];
        if ((entry.flags & reb::kWebSocketEntryFirst) != 0) {
          Check(entry.message == list.size(), "Messages are numbered in order");
          list.emplace_back();
          list.back().opcode = entry.opcode;
          read.order.push_back(entry.direction);
        }
        Check(entry.message + 1 == list.size(), "A part belongs to the message being read");
        list.back().bytes += text;
        list.back().length += entry.length;
        list.back().whole = (entry.flags & reb::kWebSocketEntryLast) != 0;
      } else if (entry.kind == 2) {
        auto& list = read.messages[entry.direction - 1];
        for (std::size_t at = 0; at < entry.bytes.size(); at += 8) {
          list.at(static_cast<std::size_t>(entry.message) + at / 8).wire =
              reb::request_detail::Get(entry.bytes, at, 8);
        }
      } else {
        read.events.push_back(entry);
        read.events.back().bytes = {};
        read.texts.push_back(text);
      }
    }
    if (payload.state == 1) {
      Check(reader.whole() && entries == payload.entries && log.size() == payload.log_length,
            "A captured segment holds every entry its record counts");
    } else {
      read.every_segment_whole = false;
    }
  }
  return read;
}

void SocketMessagesInOrder() {
  ConfigureSockets();
  const auto start = events.size() - 1;
  Check(events[start].header.type == NativeProbeType::kWebSocketRecorder &&
            events[start].header.parent_event_id == 0 && events[start].header.request_id == 0,
        "Configuring the capture says that this session records sockets");
  const Socket socket = Socket::Connect(1, {.protocols = {"chat.v2", "chat.v1"}});
  Check(socket.followed, "A connection of a content session is followed");
  const auto root = LastOf(NativeProbeType::kRequestStarted);
  Check(root.header.loader_kind == 12 && root.header.scheme_class == 4 &&
            Payload(root) == "GET fixture.test" && root.header.resource_type == 6,
        "A connection is a request row of the WebSocket loader kind");
  socket.Open("chat.v2", "permessage-deflate; client_max_window_bits=15");
  const std::vector<std::uint8_t> blob{0, 1, 2, 3, 254, 255};
  socket.Send("hello");
  socket.Receive("hi");
  socket.Binary(Socket::Direction::kReceived, blob);
  socket.Send("");
  // One message in three parts of the pipe, with a message of the other
  // direction between them and an empty frame that says nothing.
  const auto part = [&socket](const std::string_view text, const bool last) {
    Check(socket.Part(Socket::Direction::kReceived, Socket::Opcode::kText, last,
                      {reinterpret_cast<const std::uint8_t*>(text.data()), text.size()}),
          "A part is taken");
  };
  part("one ", false);
  socket.Send("between");
  part("", false);
  part("two ", false);
  part("three", true);
  auto& capture = reb::NativeWebSocketCapture::Get();
  capture.OnWireSizes(socket.id, Socket::Direction::kSent, std::vector<std::uint64_t>{7, 1, 9});
  capture.OnWireSizes(socket.id, Socket::Direction::kReceived,
                      std::vector<std::uint64_t>{4, 8, 11});
  capture.OnControlFrames(socket.id, 3);
  capture.OnPageClose(socket.id, 1000, "done", SocketNow());
  capture.OnDropped(socket.id, true, true, 1000, "done", SocketNow());
  capture.Finish(socket.id);

  const auto opened = SocketRecords(NativeProbeType::kWebSocketOpened, socket.id);
  reb::WebSocketOpenedPayload open;
  Check(opened.size() == 1 && reb::DecodeWebSocketOpened(opened[0].inline_payload, open) &&
            open.status_code == 101 && open.requested_protocol_count == 2 &&
            open.selected_protocol_length == 7 && open.flags == 0x0d &&
            opened[0].header.parent_event_id == root.header.sequence_number,
        "The opened record names the agreed protocol and extensions");
  const ReadBack read = ReadSocket(socket);
  const auto& sent = read.messages[0];
  const auto& received = read.messages[1];
  Check(sent.size() == 3 && sent[0].bytes == "hello" && sent[1].bytes.empty() && sent[1].whole &&
            sent[2].bytes == "between" && received.size() == 3 && received[0].bytes == "hi" &&
            received[1].bytes == std::string(blob.begin(), blob.end()) && received[1].opcode == 2 &&
            received[2].bytes == "one two three" && received[2].whole,
        "Every message reads back whole, in both directions");
  Check(read.order == std::vector<std::uint8_t>({1, 2, 2, 1, 2, 1}),
        "The log keeps the order in which messages started across directions");
  Check(sent[0].wire == 7 && sent[2].wire == 9 && received[2].wire == 11,
        "Wire sizes belong to their messages");
  Check(read.events.size() == 2 && read.events[0].kind == 3 && read.events[0].code == 1000 &&
            read.texts[0] == "done" && read.events[1].kind == 5 &&
            (read.events[1].flags & reb::kWebSocketEntryClean) != 0,
        "The close handshake is in the log");
  const auto closed = ClosedOf(socket);
  Check(closed.closer == 1 && closed.code == 1000 && closed.flags == 0x1f &&
            closed.sent.messages == 3 && closed.sent.bytes == 12 && closed.sent.wire_bytes == 17 &&
            closed.received.messages == 3 && closed.received.bytes == 21 &&
            closed.received.wire_bytes == 23 && closed.sent.lost + closed.received.lost == 0 &&
            closed.control_frames == 3 && closed.segments == read.segments,
        "The closed record says who closed and what was said");
  const auto row = LastOf(NativeProbeType::kRequestCompleted);
  Check(row.header.request_id == socket.id && row.header.decoded_body_length == 21 &&
            row.header.encoded_data_length == 23,
        "A connection that closed cleanly completes its row");
  Check(SocketRecords(NativeProbeType::kResponseBody, socket.id).empty(),
        "A connection has no response body record");
  StopSockets();
  const auto end = RecorderEnd();
  Check(end.connections == 1 && end.opened == 1 && end.still_open == 0 && end.sent_messages == 3 &&
            end.received_messages == 3 && end.segments == read.segments && end.flags == 7,
        "The recorder's end counts what it recorded");
}

void SocketClosers() {
  ConfigureSockets();
  auto& capture = reb::NativeWebSocketCapture::Get();
  std::uint64_t next = 20;
  const Socket server = Socket::Connect(next++);
  server.Open();
  capture.OnServerClose(server.id, SocketNow());
  capture.OnDropped(server.id, true, true, 1001, "going away", SocketNow());
  capture.Finish(server.id);
  Check(ClosedOf(server).closer == 2 && ClosedOf(server).code == 1001,
        "A close frame of the server's that came first makes the server the closer");

  const Socket lost = Socket::Connect(next++);
  lost.Open();
  capture.OnDropped(lost.id, false, false, 1006, "", SocketNow());
  capture.Finish(lost.id);
  Check(ClosedOf(lost).closer == 3 && (ClosedOf(lost).flags & 2) == 0 &&
            LastOf(NativeProbeType::kRequestFailed).header.error_code == -100,
        "A dropped connection failed");

  const Socket refused = Socket::Connect(next++);
  capture.OnResponse(refused.id, Socket::Head(403, {{"X-Why", "closed"}}));
  capture.OnFailed(refused.id, reb::NativeWebSocketCloser::kNetwork,
                   "Error during WebSocket handshake: Unexpected response code: 403", -320, 403, {},
                   SocketNow());
  capture.Finish(refused.id);
  const auto closed = ClosedOf(refused);
  Check(closed.closer == 3 && closed.status_code == 403 && closed.net_error == -320 &&
            (closed.flags & 1) == 0 && ReadSocket(refused).texts.at(0).ends_with("403"),
        "A refused handshake keeps its status, error and reason");
  Check(LastOf(NativeProbeType::kResponseStarted).header.status_code == 403,
        "The row of a refused handshake has its status");

  const Socket blocked = Socket::Connect(next++);
  capture.OnFailed(blocked.id, reb::NativeWebSocketCloser::kBrowser, "", -20, 0,
                   "blocked_by_shields", SocketNow());
  capture.Finish(blocked.id);
  Check(ClosedOf(blocked).closer == 5 &&
            Payload(LastOf(NativeProbeType::kRequestFailed)) == "blocked_by_shields",
        "A connection Shields refused says so");

  const Socket given_up = Socket::Connect(next++);
  capture.OnFailed(given_up.id, reb::NativeWebSocketCloser::kPage, "", -3, 0, {}, SocketNow());
  capture.Finish(given_up.id);
  Check(ClosedOf(given_up).closer == 1 && (ClosedOf(given_up).flags & 1) == 0 &&
            LastOf(NativeProbeType::kRequestFailed).header.error_code == -3,
        "A script that closed before the connection opened is the closer");

  const Socket gone = Socket::Connect(next++);
  gone.Open();
  gone.Send("last words");
  capture.OnPageGone(gone.id);
  capture.Finish(gone.id);
  Check(ClosedOf(gone).closer == 4 && ReadSocket(gone).messages[0].size() == 1 &&
            LastOf(NativeProbeType::kRequestFailed).header.error_code == -3,
        "A page that went away leaves its messages");

  const Socket open = Socket::Connect(next++);
  open.Open();
  open.Send("still here");
  const auto rows = SocketRecords(NativeProbeType::kRequestCompleted).size();
  // These ended before the capture did, and nobody said Finish() yet.
  const Socket dropped = Socket::Connect(next++);
  dropped.Open();
  capture.OnDropped(dropped.id, true, true, 1000, "", SocketNow());
  const Socket failed = Socket::Connect(next++);
  capture.OnFailed(failed.id, reb::NativeWebSocketCloser::kNetwork, "refused", -102, 0, {},
                   SocketNow());
  const Socket left = Socket::Connect(next++);
  left.Open();
  capture.OnPageGone(left.id);
  StopSockets();
  Check(ClosedOf(dropped).closer == 3 && ClosedOf(failed).closer == 3 &&
            ClosedOf(failed).net_error == -102 && ClosedOf(left).closer == 4,
        "The end of a capture keeps an end that came before it");
  Check(SocketRecords(NativeProbeType::kRequestCompleted, dropped.id).size() == 1 &&
            SocketRecords(NativeProbeType::kRequestFailed, failed.id).size() == 1 &&
            SocketRecords(NativeProbeType::kRequestFailed, left.id).size() == 1,
        "and so do their rows");
  Check(ClosedOf(open).closer == 6 && ReadSocket(open).messages[0].at(0).bytes == "still here" &&
            SocketRecords(NativeProbeType::kRequestCompleted).size() == rows + 1,
        "A connection still open at the end keeps its messages and its open row");
  Check(RecorderEnd().still_open == 1 && RecorderEnd().connections == 10,
        "The recorder says how many were still open");
}

void SocketSegments(reb::ArtifactReceiver& receiver) {
  ConfigureSockets();
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  auto& capture = reb::NativeWebSocketCapture::Get();
  const Socket socket = Socket::Connect(40);
  socket.Open();
  socket.Send("first");
  Check(SocketRecords(NativeProbeType::kWebSocketMessages, socket.id).empty(),
        "A segment stays open while it is young");
  AdvanceSockets(reb::kNativeWebSocketSegmentFirstNs);
  Check(SocketRecords(NativeProbeType::kWebSocketMessages, socket.id).size() == 1,
        "A new connection is readable after a second");
  AdvanceSockets(60 * reb::kNativeWebSocketSegmentFirstNs);
  Check(SocketRecords(NativeProbeType::kWebSocketMessages, socket.id).size() == 1,
        "An idle connection writes nothing");
  socket.Receive("second");
  AdvanceSockets(reb::kNativeWebSocketSegmentFirstNs);
  Check(SocketRecords(NativeProbeType::kWebSocketMessages, socket.id).size() == 1,
        "An older connection's segments last longer");
  AdvanceSockets(reb::kNativeWebSocketSegmentFirstNs);
  Check(SocketRecords(NativeProbeType::kWebSocketMessages, socket.id).size() == 2,
        "and end after a 32nd of its age");

  // 24 MiB of one message is cut into segments by size, and never held.
  const std::vector<std::uint8_t> chunk(128U * 1024U, 0x5a);
  std::uint64_t written = 0;
  for (int index = 0; index < 192; ++index) {
    Check(socket.Part(Socket::Direction::kReceived, Socket::Opcode::kBinary, index == 191, chunk),
          "A large message is taken while the receiver keeps up");
    written += chunk.size();
    for (auto entry = transfers.begin(); entry != transfers.end();) {
      const auto id = (entry++)->first;
      if (transfers.at(id)->ended) {
        Receive(receiver, id);
      }
    }
  }
  capture.OnPageGone(socket.id);
  capture.Finish(socket.id);
  const auto closed = ClosedOf(socket);
  Check(closed.received.bytes == written + 6 && closed.received.messages == 2 &&
            closed.segments == 2 + 3 && closed.lost_segments == 0,
        "A large message spans segments of 8 MiB");
  const auto segments = SocketRecords(NativeProbeType::kWebSocketMessages, socket.id);
  Check(MessagesOf(segments[3]).received.started == 0 &&
            MessagesOf(segments[3]).received.first == 2 && MessagesOf(segments[3]).sent.first == 1,
        "A segment inside a message starts none");
  while (!transfers.empty()) {
    Receive(receiver, transfers.begin()->first);
  }
  Check(NativeArtifactCaptureSink::Get().in_flight_bytes() == 0, "Every byte left the pool");
  StopSockets();
}

void SocketLosses() {
  ConfigureSockets();
  auto& client = NativeArtifactSocketClient::Get();
  auto& capture = reb::NativeWebSocketCapture::Get();
  const Socket socket = Socket::Connect(60);
  socket.Open();
  socket.Send("kept");
  AdvanceSockets(reb::kNativeWebSocketSegmentFirstNs);
  const auto first = SocketRecords(NativeProbeType::kWebSocketMessages, socket.id);
  Check(first.size() == 1, "The first segment was stored");

  // The receiver refuses the open stream in the middle of a message.
  const std::vector<std::uint8_t> chunk(70'000, 1);
  Check(socket.Part(Socket::Direction::kReceived, Socket::Opcode::kBinary, false, chunk),
        "A part is taken");
  const auto stream = client.transfers.rbegin()->first;
  NativeArtifactCaptureSink::TransferCompleted(stream,
                                               reb::NativeArtifactReceiveStatus::kDiskReserve);
  socket.Send("refused with it");
  AdvanceSockets(reb::kNativeWebSocketSegmentFirstNs);
  auto segments = SocketRecords(NativeProbeType::kWebSocketMessages, socket.id);
  Check(segments.size() == 2 && segments[1].header.artifact_id == 0 &&
            MessagesOf(segments[1]).state == 13 && MessagesOf(segments[1]).sent.started == 1 &&
            MessagesOf(segments[1]).received.bytes == chunk.size(),
        "A refused segment still says what it would have held, and why it does not");

  // The next segment is tried again; its end is refused after its record.
  Check(socket.Part(Socket::Direction::kReceived, Socket::Opcode::kBinary, true, chunk),
        "The message goes on");
  AdvanceSockets(reb::kNativeWebSocketSegmentFirstNs);
  segments = SocketRecords(NativeProbeType::kWebSocketMessages, socket.id);
  Check(segments.size() == 3 && MessagesOf(segments[2]).state == 1,
        "The next segment is kept again");
  NativeArtifactCaptureSink::TransferCompleted(segments[2].header.artifact_id,
                                               reb::NativeArtifactReceiveStatus::kIoError);
  Check(events.back().header.type == NativeProbeType::kArtifactCaptureFailed &&
            events.back().header.artifact_id == segments[2].header.artifact_id,
        "A late refusal is its own record");
  capture.OnPageGone(socket.id);
  capture.Finish(socket.id);
  const auto closed = ClosedOf(socket);
  Check(closed.sent.messages == 2 && closed.sent.lost == 1 && closed.received.messages == 1 &&
            closed.received.lost == 1 && closed.lost_segments == 2 && closed.segments == 3,
        "A message lost in two segments is one lost message");

  // A channel that is gone loses segments, not counts.
  const Socket after = Socket::Connect(61);
  after.Open();
  client.connected = false;
  after.Send("unstored");
  capture.OnPageGone(after.id);
  capture.Finish(after.id);
  Check(ClosedOf(after).sent.lost == 1 &&
            MessagesOf(SocketRecords(NativeProbeType::kWebSocketMessages, after.id).at(0)).state ==
                10,
        "A lost channel is named");
  client.connected = true;
  StopSockets();
  Check(RecorderEnd().lost_messages == 3 && RecorderEnd().lost_segments == 3,
        "The recorder's end counts every loss");
}

void SocketPoolPressure() {
  ConfigureSockets();
  auto& client = NativeArtifactSocketClient::Get();
  auto& capture = reb::NativeWebSocketCapture::Get();
  auto& pool = NativeArtifactCaptureSink::Get().memory_pool();
  const Socket socket = Socket::Connect(70);
  socket.Open();
  const std::vector<std::uint8_t> chunk(60'000, 2);
  // The rest of the browser holds the pool, so the log fills its own room.
  auto held = reb::NativeArtifactReservation::Acquire(pool, pool.stream_mark() - pool.used(),
                                                      reb::NativeArtifactPoolUse::kStream);
  int resumed = 0;
  int taken = 0;
  while (
      socket.Part(Socket::Direction::kReceived, Socket::Opcode::kBinary, true, chunk, &resumed)) {
    Check(++taken < 10, "A full pool stops the page's data");
  }
  Check(taken == 2 && resumed == 0, "One data frame waits, and the caller holds the rest");
  held = {};
  base::SequencedTaskRunner::RunPosted();
  Check(resumed == 1, "Room in the pool lets the caller go on");
  Check(socket.Part(Socket::Direction::kReceived, Socket::Opcode::kBinary, true, chunk),
        "The refused message is taken whole");

  // A connection that ends while the pool is full ends once it is not.
  held = reb::NativeArtifactReservation::Acquire(pool, pool.stream_mark() - pool.used(),
                                                 reb::NativeArtifactPoolUse::kStream);
  capture.OnPageGone(socket.id);
  capture.Finish(socket.id);
  Check(SocketRecords(NativeProbeType::kWebSocketClosed, socket.id).empty(),
        "The end waits for the log");
  held = {};
  base::SequencedTaskRunner::RunPosted();
  Check(ClosedOf(socket).received.messages == 3 && ClosedOf(socket).received.lost == 0 &&
            ReadSocket(socket).messages[1].size() == 3,
        "Nothing was lost to a full pool");

  // Capture ends while even the headroom is taken: the log is cut, counted.
  const Socket cut = Socket::Connect(71);
  cut.Open();
  Check(cut.Part(Socket::Direction::kSent, Socket::Opcode::kBinary, true, chunk), "One is taken");
  Check(cut.Part(Socket::Direction::kSent, Socket::Opcode::kBinary, true, chunk), "Two are taken");
  held = reb::NativeArtifactReservation::Acquire(pool, pool.capacity() - pool.used(),
                                                 reb::NativeArtifactPoolUse::kWhole);
  cut.Send("three");
  cut.Receive("four");
  StopSockets();
  const auto record = SocketRecords(NativeProbeType::kWebSocketMessages, cut.id).at(0);
  Check(MessagesOf(record).state == 2 && record.header.artifact_id != 0 &&
            ClosedOf(cut).sent.messages == 3 && ClosedOf(cut).sent.lost == 1 &&
            ClosedOf(cut).received.lost == 1 && RecorderEnd().lost_messages == 2,
        "A log cut by the end of capture counts what it cut");
  const auto read = ReadSocket(cut);
  Check(read.messages[0].size() == 2 && !read.every_segment_whole, "What it kept still reads back");
  held = {};
  client.transfers.clear();
}

void SocketModes(reb::ArtifactReceiver& receiver) {
  // A metadata session keeps everything but what was said.
  ConfigureSockets(false);
  auto& capture = reb::NativeWebSocketCapture::Get();
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  const Socket socket =
      Socket::Connect(80, {.url = "wss://fixture.test/secret-path?token=secret-query",
                           .protocols = {"secret-protocol"}});
  socket.Open("secret-protocol");
  socket.Send("secret-payload");
  capture.OnPageClose(socket.id, 1000, "secret-reason", SocketNow());
  capture.OnDropped(socket.id, true, true, 1000, "secret-reason", SocketNow());
  capture.Finish(socket.id);
  Check(transfers.size() == 1, "A metadata session keeps its log");
  const auto& transfer = *transfers.begin()->second;
  const std::string log(transfer.content.begin(), transfer.content.end());
  Check(log.find("secret") == std::string::npos && transfer.url == "wss://fixture.test" &&
            transfer.header.flags == 0,
        "A metadata session's log holds no text and names only the origin");
  for (const NativeProbeEvent& event : events) {
    Check(
        event.header.request_id != socket.id || Payload(event).find("secret") == std::string::npos,
        "A metadata session's records hold no text");
  }
  const auto read = ReadSocket(socket);
  Check(read.messages[0].at(0).length == 14 && read.messages[0].at(0).bytes.empty() &&
            read.messages[0].at(0).whole && ClosedOf(socket).reason_length == 13 &&
            (ClosedOf(socket).flags & 8) == 0,
        "It still has every size, time and code");
  Receive(receiver, transfers.begin()->first);
  StopSockets();
  Check(RecorderEnd().flags == 6, "The recorder says that no content was kept");

  // Without an artifact channel the records remain.
  constexpr auto kNetworkOnly = reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kNetwork);
  ConfigureSockets(true, kNetworkOnly);
  const Socket bare = Socket::Connect(81);
  bare.Open();
  bare.Send("counted");
  capture.OnPageGone(bare.id);
  capture.Finish(bare.id);
  Check(
      ClosedOf(bare).sent.messages == 1 && ClosedOf(bare).sent.lost == 1 &&
          MessagesOf(SocketRecords(NativeProbeType::kWebSocketMessages, bare.id).at(0)).state == 10,
      "A session without an artifact channel counts what it cannot keep");
  StopSockets();
  Check(RecorderEnd().flags == 5, "The recorder says that no logs were kept");

  // Off: no record, no row, no work.
  const auto count = events.size();
  ConfigureSockets(true, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kArtifact));
  Check(!capture.IsEnabled() && !Socket::Connect(82).followed, "Without Network nothing is kept");
  StopSockets();
  Check(!Socket::Connect(83).followed && events.size() == count,
        "A stopped capture records nothing");

  // After the flush before expiry a connection has its row alone.
  ConfigureSockets();
  const Socket before = Socket::Connect(84);
  before.Open();
  AdvanceSockets(kSocketExpiry - kSocketStart - 1);
  Check(ClosedOf(before).closer == 6, "The flush before expiry closes the log");
  const Socket late = Socket::Connect(85);
  Check(!late.followed && LastOf(NativeProbeType::kRequestStarted).header.request_id == late.id,
        "A later connection has its row");
  before.Send("not recorded");
  Check(SocketRecords(NativeProbeType::kWebSocketRecorder).size() % 2 == 0,
        "The recorder ended once");
  StopSockets();
}

// A million small messages and one of 100 MB, which one file per message or
// one held message could not carry.
void SocketScale(reb::ArtifactReceiver& receiver) {
  ConfigureSockets();
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  auto& capture = reb::NativeWebSocketCapture::Get();
  std::size_t peak = 0;
  const auto receive_ended = [&] {
    peak = std::max(peak, NativeArtifactCaptureSink::Get().in_flight_bytes());
    for (auto entry = transfers.begin(); entry != transfers.end();) {
      const auto id = (entry++)->first;
      if (transfers.at(id)->ended) {
        Receive(receiver, id);
      }
    }
  };
  const Socket many = Socket::Connect(90);
  many.Open();
  constexpr std::uint64_t kMany = 1'000'000;
  for (std::uint64_t index = 0; index < kMany; ++index) {
    const auto direction = index % 2 == 0 ? Socket::Direction::kSent : Socket::Direction::kReceived;
    many.Text(direction, "message ten");
    if (index % 50'000 == 0) {
      receive_ended();
    }
  }
  capture.OnPageGone(many.id);
  capture.Finish(many.id);
  receive_ended();
  Check(ClosedOf(many).sent.messages + ClosedOf(many).received.messages == kMany &&
            ClosedOf(many).segments == 6 && ClosedOf(many).lost_segments == 0,
        "A million small messages are six files");
  const Socket large = Socket::Connect(91);
  large.Open();
  const std::vector<std::uint8_t> chunk(131'000, 3);
  constexpr std::uint64_t kLarge = 100'000'000;
  for (std::uint64_t at = 0; at < kLarge; at += chunk.size()) {
    const auto size = std::min<std::uint64_t>(chunk.size(), kLarge - at);
    Check(large.Part(Socket::Direction::kReceived, Socket::Opcode::kBinary, at + size == kLarge,
                     std::span(chunk).first(static_cast<std::size_t>(size))),
          "A part of a large message is taken");
    receive_ended();
  }
  capture.OnPageGone(large.id);
  capture.Finish(large.id);
  receive_ended();
  Check(ClosedOf(large).received.messages == 1 && ClosedOf(large).received.bytes == kLarge &&
            ClosedOf(large).received.lost == 0 && ClosedOf(large).segments == 12,
        "A 100 MB message is twelve files");
  Check(peak < 16U * 1024U * 1024U, "Neither was held in the browser");
  StopSockets();
}

void WebSockets(const std::filesystem::path& output) {
  record_corpus = false;
  reb::ArtifactReceiver receiver(output / "websocket-artifacts", {.allow_sensitive = true});
  SocketMessagesInOrder();
  SocketClosers();
  SocketSegments(receiver);
  SocketLosses();
  SocketPoolPressure();
  SocketModes(receiver);
  SocketScale(receiver);
  std::cout << "PASS WebSocket logs: order, wire sizes, closers, segments by age and size, "
               "refusals, a full pool, a cut end, metadata only, a million messages, 100 MB\n";
}
