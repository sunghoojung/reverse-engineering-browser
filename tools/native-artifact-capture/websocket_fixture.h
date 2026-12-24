// The recorded sessions under tools/fixtures/native-websocket: what the
// production recorder, sinks, receiver and broker write for connections
// scripted here. Only the page process's own records are made by hand, because
// Blink is not here. truth.json says what each connection really said, for a
// reader to be checked against.
class SocketFixture {
 public:
  SocketFixture(const std::filesystem::path& output,
                const bool content,
                const std::uint64_t session)
      : output_(output),
        session_(session),
        receiver_(output / "receiver", {.allow_sensitive = true}) {
    event_wire.open(output / "events.bin", std::ios::binary);
    artifact_wire.open(output / "artifacts.bin", std::ios::binary);
    ack_wire.open(output / "acks.bin", std::ios::binary);
    reb::NativeProbeSession::Get().StartSequenceAt(1);
    record_corpus = true;
    ConfigureSockets(content, kMask, session);
  }

  void Run() {
    Chat();
    ServerCloses();
    Large();
    ManySmall();
    Worker();
    ServiceWorker();
    Refused();
    Blocked();
    RefusedInThePage();
    Lost();
    PageGone();
    LostSegment();
    const Socket open = StillOpen();
    // Kinds this browser counts and does not record.
    for (const std::uint8_t kind :
         {reb::kNativeWebTransportExclusion, reb::kNativeWebRtcConnectionExclusion}) {
      Emit(reb::MakeNativeCaptureExclusionEvent(session_, NextSequence(), Time(), 42, 1, 0, kind,
                                                1));
    }
    Advance(5);
    StopSockets();
    End(open, "still_open");
    ReceiveStored(/*deliver=*/false);
    reb::NativeStreamEndCounts page;
    page.last_sequence = page_sequence_;
    Emit(reb::MakeNativeCaptureStreamEndEvent(session_, NextSequence(), Time(), 42, 1, kPage,
                                              reb::NativeStreamEndReason::kProcessExit, page));
    const std::uint64_t last = NextSequence();
    Emit(reb::MakeNativeCaptureStreamEndEvent(
        session_, last, Time(), 42, 1, 42, reb::NativeStreamEndReason::kCleanStop,
        reb::BrowserStreamEndCounts(1, last, last - 1, 0, 0)));
    std::ofstream truth(output_ / "truth.json");
    truth << "{\"session_id\":\"" << session_ << "\",\"connections\":[" << truth_ << "\n]}\n";
    event_wire.close();
    artifact_wire.close();
    ack_wire.close();
    record_corpus = false;
    Check(truth.good(), "The fixture is written");
  }

 private:
  static constexpr std::uint32_t kPage = 300;
  using Direction = Socket::Direction;
  using Opcode = Socket::Opcode;

  static std::uint64_t Time() { return static_cast<std::uint64_t>(base::test_now_ns); }
  static std::uint64_t NextSequence() {
    return reb::NativeProbeSession::Get().NextBrowserSequence();
  }
  // Every step takes time, so no two records share an instant by accident.
  void Advance(const std::uint64_t milliseconds) {
    AdvanceSockets(milliseconds * 1'000'000);
    ReceiveStored(/*deliver=*/true);
  }
  void ReceiveStored(const bool deliver) {
    auto& transfers = NativeArtifactSocketClient::Get().transfers;
    for (auto entry = transfers.begin(); entry != transfers.end();) {
      const auto id = (entry++)->first;
      if (Settled(*transfers.at(id))) {
        Receive(receiver_, id, deliver);
      }
    }
  }

  // A page process record, which the browser stamps with the page's tab.
  void PageRecord(const NativeProbeType type,
                  const std::uint64_t request_id,
                  const std::uint64_t frame,
                  const std::string_view payload,
                  const std::int32_t error = 0) {
    NativeProbeEvent event;
    event.header.category = reb::NativeProbeCategory::kNetwork;
    event.header.type = type;
    event.header.sequence_number = ++page_sequence_;
    event.header.monotonic_time_ns = Time();
    event.header.session_id = session_;
    event.header.process_id = kPage;
    event.header.thread_id = 7;
    event.header.tab_id = 1;
    event.header.frame_id = frame;
    event.header.request_id = request_id;
    event.header.scheme_class = static_cast<std::uint8_t>(reb::NativeSchemeClass::kWss);
    event.header.error_code = error;
    std::transform(payload.begin(), payload.end(), event.inline_payload.begin(), [](const char c) {
      return static_cast<std::byte>(static_cast<unsigned char>(c));
    });
    event.header.payload_size = static_cast<std::uint32_t>(payload.size());
    Emit(event);
  }

  Socket Connect(const std::string& name, SocketSpec spec, const bool initiated = true) {
    if (initiated) {
      spec.renderer_request = static_cast<std::int32_t>(++page_request_);
      spec.renderer_process = kPage;
      PageRecord(NativeProbeType::kRequestInitiated, page_request_, spec.frame, "GET fixture.test");
      Advance(1);
    }
    const Socket socket = Socket::Connect(++ordinal_, spec);
    spec_ = spec;
    name_ = name;
    messages_.clear();
    truth_wire_ = false;
    Advance(1);
    return socket;
  }
  static std::vector<network::mojom::HttpRawHeaderPairPtr> Raw(
      const std::vector<std::pair<std::string, std::string>>& lines) {
    std::vector<network::mojom::HttpRawHeaderPairPtr> raw;
    for (const auto& [name, value] : lines) {
      raw.push_back(std::make_unique<network::mojom::HttpRawHeaderPair>(
          network::mojom::HttpRawHeaderPair{name, value}));
    }
    return raw;
  }
  static std::string HeaderId(const std::uint64_t request_id) {
    std::array<char, 24> text{};
    std::snprintf(text.data(), text.size(), "reb-%016llx",
                  static_cast<unsigned long long>(request_id));
    return text.data();
  }
  // What the network service reports of the handshake, then its answer.
  void Handshake(const Socket& socket,
                 const int status,
                 const std::string& protocol = {},
                 const std::string& extensions = {}) {
    auto& sink = reb::NativeNetworkCaptureSink::Get();
    const std::string id = HeaderId(socket.id);
    std::vector<std::pair<std::string, std::string>> request{
        {"Host", "fixture.test"},
        {"Connection", "Upgrade"},
        {"Upgrade", "websocket"},
        {"Origin", spec_.origin},
        {"Sec-WebSocket-Version", "13"},
        {"Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="},
        {"Sec-WebSocket-Extensions", "permessage-deflate; client_max_window_bits"},
        {"Cookie", "visitor=fixture"}};
    std::vector<std::pair<std::string, std::string>> response{{"Server", "fixture"}};
    if (status == 101) {
      response.insert(response.end(), {{"Upgrade", "websocket"},
                                       {"Connection", "Upgrade"},
                                       {"Sec-WebSocket-Accept", "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="}});
    }
    if (!protocol.empty()) {
      response.emplace_back("Sec-WebSocket-Protocol", protocol);
    }
    if (!extensions.empty()) {
      response.emplace_back("Sec-WebSocket-Extensions", extensions);
    }
    net::CookieWithAccessResult sent;
    sent.cookie.name = "visitor";
    sent.cookie.value = "fixture";
    const std::vector<net::CookieWithAccessResult> sent_list{sent};
    const std::vector<net::CookieAndLineWithAccessResult> received_list;
    sink.RecordNetworkHeaders(reb::NativeNetworkHeadersKind::kRawRequest, id, Raw(request),
                              {.sent = &sent_list, .received = nullptr});
    Advance(3);
    sink.RecordNetworkHeaders(reb::NativeNetworkHeadersKind::kRawResponse, id, Raw(response),
                              {.sent = nullptr, .received = &received_list}, status);
    Socket::Capture().OnResponse(socket.id, Socket::Head(status, response));
    if (status == 101) {
      Socket::Capture().OnOpened(socket.id, protocol, extensions, true);
      truth_wire_ = extensions.starts_with("permessage-deflate");
    }
    Advance(1);
  }

  struct Said {
    Direction direction;
    Opcode opcode;
    std::uint64_t time_ns;
    std::uint64_t length;
    std::string sha256;
    std::uint64_t wire;
  };
  void Say(const Socket& socket,
           const Direction direction,
           const Opcode opcode,
           const std::string_view bytes,
           const std::uint64_t wait_ms = 2,
           const std::size_t part = 131'000) {
    const std::span<const std::uint8_t> all(reinterpret_cast<const std::uint8_t*>(bytes.data()),
                                            bytes.size());
    crypto::hash::Hasher hasher(crypto::hash::HashKind::kSha256);
    hasher.Update(all);
    std::array<std::uint8_t, 32> digest{};
    hasher.Finish(digest);
    // A stand-in for what deflate made of it: shorter, and not its size.
    messages_.push_back({direction, opcode, Time(), bytes.size(), Hex(digest),
                         truth_wire_ ? bytes.size() / 2 + 2 : bytes.size()});
    std::size_t at = 0;
    do {
      const std::size_t size = std::min(part, all.size() - at);
      Check(socket.Part(direction, opcode, at + size == all.size(), all.subspan(at, size)),
            "The fixture's receiver keeps up");
      at += size;
      Advance(wait_ms);
    } while (at < all.size());
  }
  void WireSizes(const Socket& socket) {
    for (const Direction direction : {Direction::kSent, Direction::kReceived}) {
      std::vector<std::uint64_t> sizes;
      for (const Said& said : messages_) {
        if (said.direction == direction) {
          sizes.push_back(said.wire);
        }
      }
      Socket::Capture().OnWireSizes(socket.id, direction, sizes);
    }
  }
  void End(const Socket& socket, const std::string& closer) {
    std::ostringstream out;
    out << (truth_.empty() ? "\n" : ",\n") << "{\"name\":\"" << name_ << "\",\"request_id\":\""
        << socket.id << "\",\"url\":\"" << spec_.url << "\",\"closer\":\"" << closer
        << "\",\"messages\":[";
    for (std::size_t index = 0; index < messages_.size(); ++index) {
      const Said& said = messages_[index];
      out << (index ? ",\n " : "\n ") << "{\"direction\":\""
          << (said.direction == Direction::kSent ? "sent" : "received") << "\",\"type\":\""
          << (said.opcode == Opcode::kText ? "text" : "binary") << "\",\"time_ns\":\""
          << said.time_ns << "\",\"length\":" << said.length << ",\"wire_length\":" << said.wire
          << ",\"sha256\":\"" << said.sha256 << "\"}";
    }
    out << "]}";
    truth_ += out.str();
  }
  void Close(const Socket& socket,
             const std::string& closer,
             const bool clean,
             const std::uint16_t code,
             const std::string_view reason) {
    if (closer == "page") {
      Socket::Capture().OnPageClose(socket.id, code, reason, SocketNow());
    } else if (closer == "server") {
      Socket::Capture().OnServerClose(socket.id, SocketNow());
    }
    Advance(2);
    Socket::Capture().OnDropped(socket.id, clean, clean, code, reason, SocketNow());
    if (truth_wire_) {
      WireSizes(socket);
    }
    Socket::Capture().OnControlFrames(socket.id, 2);
    Finish(socket, closer);
  }
  void Finish(const Socket& socket, const std::string& closer) {
    Socket::Capture().Finish(socket.id);
    End(socket, closer);
    Advance(1);
  }

  void Chat() {
    const Socket socket = Connect(
        "chat", {.url = "wss://fixture.test/chat?room=7", .protocols = {"chat.v2", "chat.v1"}});
    Handshake(socket, 101, "chat.v2", "permessage-deflate; client_max_window_bits=15");
    Say(socket, Direction::kSent, Opcode::kText, "{\"join\":7}");
    Say(socket, Direction::kReceived, Opcode::kText, "{\"joined\":7,\"users\":[\"ada\",\"lin\"]}");
    Say(socket, Direction::kSent, Opcode::kText, "gr\xc3\xbc\xc3\x9f dich \xf0\x9f\x91\x8b");
    Say(socket, Direction::kReceived, Opcode::kText, "<b>not markup</b>");
    Close(socket, "page", true, 1000, "done");
  }
  void ServerCloses() {
    const Socket socket = Connect("server-closes", {.url = "wss://fixture.test/feed"});
    Handshake(socket, 101);
    std::string bytes;
    for (int value = 0; value < 256; ++value) {
      bytes.push_back(static_cast<char>(value));
    }
    Say(socket, Direction::kReceived, Opcode::kBinary, bytes);
    Say(socket, Direction::kSent, Opcode::kText, "");
    Say(socket, Direction::kSent, Opcode::kBinary, std::string_view("\0\1", 2));
    Close(socket, "server", true, 1001, "maintenance");
  }
  // Each part comes a little later than the last, so the message spans two
  // segments and neither holds it whole.
  void Large() {
    const Socket socket = Connect("large", {.url = "wss://fixture.test/blob"});
    Handshake(socket, 101);
    std::string bytes;
    while (bytes.size() < 300'000) {
      bytes += "block " + std::to_string(bytes.size()) + " of one large message\n";
    }
    Say(socket, Direction::kReceived, Opcode::kBinary, bytes, 600);
    Say(socket, Direction::kSent, Opcode::kText, bytes.substr(0, 70'000));
    Close(socket, "page", true, 1005, "");
  }
  void ManySmall() {
    const Socket socket = Connect("many-small", {.url = "wss://fixture.test/ticks"});
    Handshake(socket, 101, {}, "permessage-deflate");
    for (int index = 0; index < 500; ++index) {
      Say(socket, index % 5 == 0 ? Direction::kSent : Direction::kReceived, Opcode::kText,
          "tick " + std::to_string(index), 6);
    }
    Close(socket, "server", true, 1000, "");
  }
  void Worker() {
    const Socket socket =
        Connect("dedicated-worker", {.url = "wss://fixture.test/worker", .frame = 900'001});
    Handshake(socket, 101);
    Say(socket, Direction::kSent, Opcode::kText, "from a worker");
    Say(socket, Direction::kReceived, Opcode::kText, "to a worker");
    Close(socket, "page", true, 1000, "");
  }
  void ServiceWorker() {
    const Socket socket =
        Connect("service-worker", {.url = "wss://fixture.test/sync", .tab = 0, .frame = 900'002});
    Handshake(socket, 101);
    Say(socket, Direction::kSent, Opcode::kText, "from no tab");
    Close(socket, "page", true, 3000, "app code");
  }
  void Refused() {
    const Socket socket = Connect("refused", {.url = "wss://fixture.test/private"});
    Handshake(socket, 403);
    Socket::Capture().OnFailed(socket.id, reb::NativeWebSocketCloser::kNetwork,
                               "Error during WebSocket handshake: Unexpected response code: 403",
                               -2, 403, {}, SocketNow());
    Finish(socket, "network");
  }
  void Blocked() {
    const Socket socket = Connect("blocked", {.url = "wss://tracker.fixture.test/beacon"});
    Socket::Capture().OnFailed(socket.id, reb::NativeWebSocketCloser::kBrowser, "", -20, 0,
                               "blocked_by_shields", SocketNow());
    Finish(socket, "browser");
  }
  // The page refuses these itself, so the browser never hears of them.
  void RefusedInThePage() {
    PageRecord(NativeProbeType::kRequestInitiated, ++page_request_, kFrame, "GET fixture.test");
    PageRecord(NativeProbeType::kRequestFailed, page_request_, kFrame, "content_security_policy",
               -30);
    Advance(1);
  }
  void Lost() {
    const Socket socket = Connect("lost", {.url = "wss://fixture.test/flaky"});
    Handshake(socket, 101);
    Say(socket, Direction::kReceived, Opcode::kText, "before the cable was pulled");
    Close(socket, "network", false, 1006, "");
  }
  void PageGone() {
    const Socket socket = Connect("page-gone", {.url = "wss://fixture.test/page"});
    Handshake(socket, 101);
    Say(socket, Direction::kSent, Opcode::kText, "leaving");
    Socket::Capture().OnPageGone(socket.id);
    Finish(socket, "page_gone");
  }
  // The receiver runs into its disk reserve during the second segment.
  void LostSegment() {
    const Socket socket = Connect("lost-segment", {.url = "wss://fixture.test/disk"});
    Handshake(socket, 101);
    Say(socket, Direction::kReceived, Opcode::kText, "stored");
    Advance(1'100);
    Say(socket, Direction::kReceived, Opcode::kText, "lost");
    Say(socket, Direction::kSent, Opcode::kText, "lost as well");
    NativeArtifactCaptureSink::TransferCompleted(
        NativeArtifactSocketClient::Get().transfers.rbegin()->first,
        reb::NativeArtifactReceiveStatus::kDiskReserve);
    Advance(1'100);
    Say(socket, Direction::kReceived, Opcode::kText, "stored again");
    Close(socket, "page", true, 1000, "");
  }
  Socket StillOpen() {
    const Socket socket = Connect("still-open", {.url = "wss://fixture.test/live"});
    Handshake(socket, 101);
    Say(socket, Direction::kReceived, Opcode::kText, "one");
    Advance(1'100);
    Say(socket, Direction::kReceived, Opcode::kText, "two");
    return socket;
  }

  std::filesystem::path output_;
  std::uint64_t session_;
  reb::ArtifactReceiver receiver_;
  std::uint64_t page_sequence_ = 0;
  std::uint64_t page_request_ = 0;
  std::uint64_t ordinal_ = 0;
  SocketSpec spec_;
  std::string name_;
  std::vector<Said> messages_;
  bool truth_wire_ = false;
  std::string truth_;
};

void WriteWebSocketFixture(const std::filesystem::path& output, const bool content) {
  std::filesystem::create_directories(output);
  SocketFixture(output, content, content ? 7001 : 7002).Run();
}
