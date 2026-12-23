// The browser's WebSocket relay (browser/native_websocket_connection.cc) between
// a page and a network service played here, over Mojo in memory
// (websocket_mojo_stubs.h) and into the real recorder. Connections are opened
// through content's hook, as the connector opens them.
using SocketType = network::mojom::WebSocketMessageType;
constexpr std::size_t kSocketPipe = 131'000;

void SettleSockets() {
  constexpr std::size_t kMost = 1'000'000;
  Check(base::SequencedTaskRunner::RunPosted(kMost) < kMost, "The relay comes to rest");
}
// What was sent before arrives first, so that timers start now.
void WaitSeconds(const std::uint64_t seconds) {
  SettleSockets();
  AdvanceSockets(seconds * 1'000'000'000);
}

std::span<const std::uint8_t> BytesOfText(const std::string_view text) {
  return {reinterpret_cast<const std::uint8_t*>(text.data()), text.size()};
}

// What Blink does with a connection. It reads when a test says so, or after
// ReadsOn() as blink::WebSocketChannelImpl::ConsumePendingDataFrames() does.
struct RelayedPage final : network::mojom::WebSocketHandshakeClient,
                           network::mojom::WebSocketClient {
  std::vector<std::string> told;
  mojo::Receiver<network::mojom::WebSocketHandshakeClient> handshake{this};
  mojo::Receiver<network::mojom::WebSocketClient> client{this};
  mojo::Remote<network::mojom::WebSocket> socket;
  mojo::ScopedDataPipeConsumerHandle readable;
  mojo::ScopedDataPipeProducerHandle writable;
  struct Frame {
    bool last;
    std::uint64_t left;
  };
  std::deque<Frame> frames;
  std::string part;
  // The messages the script was given.
  std::vector<std::string> got;
  std::optional<mojo::SimpleWatcher> watcher;
  bool stopped = false;

  void ReadsOn() {
    watcher.emplace(FROM_HERE, mojo::SimpleWatcher::ArmingPolicy::MANUAL,
                    base::SequencedTaskRunner::GetCurrentDefault());
    watcher->Watch(readable.get(), MOJO_HANDLE_SIGNAL_READABLE,
                   MOJO_TRIGGER_CONDITION_SIGNALS_SATISFIED,
                   [this](MojoResult, const mojo::HandleSignalsState&) { Consume(); });
  }
  // The page's thread does something else for long, or stands in the debugger, or
  // its tab is frozen: nothing reaches it.
  void Stop() {
    stopped = true;
    if (client.is_bound()) {
      client.Pause();
    }
  }
  void GoOn() {
    stopped = false;
    if (client.is_bound()) {
      client.Resume();
    }
    Consume();
  }
  void Consume() {
    while (watcher && !stopped && !frames.empty()) {
      Frame& frame = frames.front();
      if (frame.left != 0) {
        const std::string more = Read(static_cast<std::size_t>(frame.left));
        if (more.empty()) {
          watcher->ArmOrNotify();
          return;
        }
        part += more;
        frame.left -= more.size();
        continue;
      }
      if (frame.last) {
        got.push_back(std::exchange(part, {}));
      }
      frames.pop_front();
    }
  }

  void OnOpeningHandshakeStarted(network::mojom::WebSocketHandshakeRequestPtr) override {}
  void OnFailure(const std::string& message, std::int32_t error, std::int32_t) override {
    told.push_back("failure " + std::to_string(error) + " " + message);
  }
  void OnConnectionEstablished(mojo::PendingRemote<network::mojom::WebSocket> to_socket,
                               mojo::PendingReceiver<network::mojom::WebSocketClient> receiver,
                               network::mojom::WebSocketHandshakeResponsePtr response,
                               mojo::ScopedDataPipeConsumerHandle from_network,
                               mojo::ScopedDataPipeProducerHandle to_network) override {
    told.push_back("open " + response->selected_protocol);
    socket.Bind(std::move(to_socket));
    client.Bind(std::move(receiver));
    client.set_disconnect_with_reason_handler([this](std::uint32_t, const std::string&) {
      told.push_back("closed");
      Leave();
    });
    readable = std::move(from_network);
    writable = std::move(to_network);
    handshake.reset();
  }
  void OnDataFrame(bool fin, SocketType type, std::uint64_t length) override {
    told.push_back("data " + std::to_string(static_cast<int>(type)) + (fin ? " " : " part ") +
                   std::to_string(length));
    frames.push_back({fin, length});
    Consume();
  }
  void OnDropChannel(bool clean, std::uint16_t code, const std::string& reason) override {
    told.push_back((clean ? "clean " : "lost ") + std::to_string(code) + " " + reason);
    Leave();
  }
  void OnClosingHandshake() override { told.push_back("closing"); }

  void Say(const std::string_view text, const SocketType type = SocketType::TEXT) {
    socket->SendMessage(type, text.size());
    Check(writable->WriteAllData(BytesOfText(text)) == MOJO_RESULT_OK, "The page has room");
  }
  std::string Read(const std::size_t most = SIZE_MAX) {
    std::vector<std::uint8_t> bytes(std::min(most, kSocketPipe));
    std::size_t size = 0;
    if (readable->ReadData(MOJO_READ_DATA_FLAG_NONE, bytes, size) != MOJO_RESULT_OK) {
      return {};
    }
    return {bytes.begin(), bytes.begin() + static_cast<std::ptrdiff_t>(size)};
  }
  // WebSocketChannelImpl::Dispose(), which keeps the pipes of bytes.
  void Leave(const std::uint32_t reason = 0, const std::string& text = {}) {
    watcher.reset();
    socket.reset();
    handshake.ResetWithReason(reason, text);
    client.ResetWithReason(reason, text);
  }
  [[nodiscard]] bool Has(const std::string_view line) const {
    return std::find(told.begin(), told.end(), line) != told.end();
  }
};

// What the network service does with one.
struct RelayedNetwork final : network::mojom::WebSocket {
  std::vector<std::string> asked;
  mojo::Remote<network::mojom::WebSocketHandshakeClient> handshake;
  mojo::Remote<network::mojom::WebSocketObserver> observer;
  mojo::Receiver<network::mojom::WebSocket> socket{this};
  mojo::Remote<network::mojom::WebSocketClient> client;
  mojo::ScopedDataPipeProducerHandle to_page;
  mojo::ScopedDataPipeConsumerHandle from_page;

  void SendMessage(SocketType type, std::uint64_t length) override {
    asked.push_back("send " + std::to_string(static_cast<int>(type)) + " " +
                    std::to_string(length));
  }
  void StartReceiving() override { asked.push_back("start"); }
  void StartClosingHandshake(std::uint16_t code, const std::string& reason) override {
    asked.push_back("close " + std::to_string(code) + " " + std::to_string(reason.size()));
  }

  void Answer(const int status) {
    if (!observer) {
      return;
    }
    observer->OnHandshakeRequest({}, {});
    std::vector<network::mojom::HttpRawHeaderPairPtr> headers;
    headers.push_back(std::make_unique<network::mojom::HttpRawHeaderPair>(
        network::mojom::HttpRawHeaderPair{"Server", "fixture"}));
    observer->OnHandshakeResponse({}, std::move(headers), status, "http/1.1", {});
  }
  void Open(const std::string& protocol, const std::string& extensions) {
    Answer(101);
    MojoCreateDataPipeOptions options;
    options.capacity_num_bytes = kSocketPipe;
    mojo::ScopedDataPipeConsumerHandle readable;
    mojo::ScopedDataPipeProducerHandle writable;
    mojo::CreateDataPipe(&options, to_page, readable);
    mojo::CreateDataPipe(&options, writable, from_page);
    auto response = std::make_unique<network::mojom::WebSocketHandshakeResponse>();
    response->selected_protocol = protocol;
    response->extensions = extensions;
    handshake->OnConnectionEstablished(socket.BindNewPipeAndPassRemote(),
                                       client.BindNewPipeAndPassReceiver(), std::move(response),
                                       std::move(readable), std::move(writable));
    handshake.reset();
  }
  void Say(const std::string_view text, const SocketType type = SocketType::TEXT) {
    client->OnDataFrame(true, type, text.size());
    Check(to_page->WriteAllData(BytesOfText(text)) == MOJO_RESULT_OK, "The network has room");
  }
  std::string Read() {
    std::vector<std::uint8_t> bytes(kSocketPipe);
    std::size_t size = 0;
    if (from_page->ReadData(MOJO_READ_DATA_FLAG_NONE, bytes, size) != MOJO_RESULT_OK) {
      return {};
    }
    return {bytes.begin(), bytes.begin() + static_cast<std::ptrdiff_t>(size)};
  }
  // Every pipe closes, as network::WebSocket::Reset() closes them and as they
  // close when the whole process stops.
  void Stop() {
    handshake.reset();
    observer.reset();
    client.reset();
    socket.reset();
    to_page.reset();
    from_page = {};
  }
  void Drop(const bool clean, const std::uint16_t code, const std::string& reason = {}) {
    client->OnDropChannel(clean, code, reason);
    Stop();
  }
  void Fail(const std::string& message, const int error, const int status = -1) {
    observer->OnFailure(message, error, status);
    handshake->OnFailure(message, error, status);
    Stop();
  }
};

struct RelayedSocket {
  RelayedPage page;
  RelayedNetwork network;
  Socket record;
  bool relayed = false;

  // content::WebSocketConnectorImpl::Connect() up to the network service.
  // `ask` is whether nothing in front of that refuses the connection.
  explicit RelayedSocket(const bool ask = true) {
    static content::BrowserContext profile(base::FilePath("/relay-profile"), false);
    static content::RenderFrameHost frame;
    frame.frame = {3, 4};
    reb::NativeNetworkCaptureSink::Get().SetOwnedProfilePath(profile.GetPath());
    const GURL url("wss://fixture.test/live");
    const url::Origin origin = url::Origin::Create(GURL("https://fixture.test/"));
    const std::vector<std::string> protocols{"chat"};
    reb::NativeWebSocketAttempt attempt;
    attempt.context = &profile;
    attempt.frame = &frame;
    attempt.render_process_id = 1;
    attempt.origin = &origin;
    attempt.url = &url;
    attempt.requested_protocols = &protocols;
    auto client = page.handshake.BindNewPipeAndPassRemote();
    page.handshake.set_disconnect_with_reason_handler([this](std::uint32_t, const std::string&) {
      page.told.push_back("refused");
      page.Leave();
    });
    const std::size_t rows = SocketRecords(NativeProbeType::kRequestStarted).size();
    auto observer = reb::ObserveNativeWebSocket(attempt, client);
    relayed = static_cast<bool>(observer);
    if (SocketRecords(NativeProbeType::kRequestStarted).size() != rows) {
      record.id = LastOf(NativeProbeType::kRequestStarted).header.request_id;
      Check(
          LastOf(NativeProbeType::kRequestStarted).header.frame_id == reb::NativeContextFold(3, 4),
          "A connection has the frame that opened it");
    }
    network.handshake.Bind(std::move(client));
    if (relayed) {
      network.observer.Bind(std::move(observer));
      if (ask) {
        network.observer->OnRequested();
      }
    }
    SettleSockets();
  }
  void Open(const std::string& extensions = {}) {
    network.Open("chat", extensions);
    SettleSockets();
    Check(page.told == std::vector<std::string>({"open chat"}), "The page's connection opened");
  }
  [[nodiscard]] bool Ended() const {
    return !SocketRecords(NativeProbeType::kWebSocketClosed, record.id).empty();
  }
  // The one record of its kind this connection has.
  NativeProbeEvent Row(const NativeProbeType type) const {
    const auto rows = SocketRecords(type, record.id);
    Check(rows.size() == 1, "The connection has the record once");
    return rows[0];
  }
};

// Pages and network services of a finished test closed their pipes, and their
// relays go with them. One that does not is a leak the sanitizers name.
void LetRelaysGo() {
  WaitSeconds(10);
  SettleSockets();
}
void ConfigureRelay() {
  LetRelaysGo();
  ConfigureSockets();
  reb::StartNativeWebSocketRelay();
}
void StopRelay() {
  reb::StopNativeWebSocketRelay();
  StopSockets();
  SettleSockets();
}

void RelayPassesOn() {
  ConfigureRelay();
  RelayedSocket socket;
  socket.Open("permessage-deflate;\tclient_max_window_bits=15");
  socket.page.socket->StartReceiving();
  socket.page.Say("hello");
  socket.network.Say("hi");
  socket.network.client->OnDataFrame(false, SocketType::BINARY, 3);
  socket.network.client->OnDataFrame(true, SocketType::CONTINUATION, 2);
  socket.network.to_page->WriteAllData(BytesOfText("abcde"));
  socket.network.observer->OnMessageWireSizes(false, {4, 7});
  socket.network.observer->OnMessageWireSizes(true, {6});
  SettleSockets();
  socket.page.socket->StartClosingHandshake(1000, "done");
  SettleSockets();
  Check(socket.network.asked == std::vector<std::string>({"start", "send 1 5", "close 1000 4"}) &&
            socket.network.Read() == "hello" && socket.page.Read() == "hiabcde",
        "The relay passes everything on as it came");
  socket.network.Drop(true, 1000, "done");
  SettleSockets();
  Check(socket.page.told == std::vector<std::string>({"open chat", "data 1 2", "data 2 part 3",
                                                      "data 0 2", "clean 1000 done"}),
        "The page is told of every frame and the end");
  const auto closed = ClosedOf(socket.record);
  const auto read = ReadSocket(socket.record);
  Check(closed.closer == 1 && closed.flags == 0x1f && read.messages[0].at(0).bytes == "hello" &&
            read.messages[1].at(0).bytes == "hi" && read.messages[1].at(1).bytes == "abcde" &&
            read.messages[1].at(1).whole && read.messages[1].at(1).wire == 7,
        "The recorder has it too");
  socket.Row(NativeProbeType::kRequestCompleted);
  socket.Row(NativeProbeType::kWebSocketOpened);

  RelayedSocket refused;
  refused.network.Answer(403);
  refused.network.Fail("Unexpected response code: 403", net::ERR_INVALID_RESPONSE, 403);
  SettleSockets();
  Check(refused.page.told ==
            std::vector<std::string>({"failure -320 Unexpected response code: 403", "refused"}),
        "The page learns why it was refused");
  Check(ClosedOf(refused.record).closer == 3 && ClosedOf(refused.record).status_code == 403,
        "and the record too");
  StopRelay();
}

// Two pipes of `kSocketPipe` bytes that the page left unread.
void FillPage(RelayedSocket& socket) {
  for (const char fill : {'a', 'b'}) {
    socket.network.Say(std::string(kSocketPipe, fill));
    SettleSockets();
  }
  Check(socket.page.told.size() == 3, "The page was told of both messages and read none");
}

void RelayEndsBehindUnread() {
  ConfigureRelay();
  const auto whole = [](const RelayedSocket& socket) {
    const auto read = ReadSocket(socket.record);
    Check(read.messages[1].size() == 2 && read.messages[1][0].bytes.size() == kSocketPipe &&
              read.messages[1][1].bytes == std::string(kSocketPipe, 'b') &&
              read.messages[1][1].whole && ClosedOf(socket.record).received.lost == 0,
          "The recorder has what the page did not read");
  };
  {
    // WebSocketStream.close(), or cancel() of its readable, and a lost
    // connection after it.
    RelayedSocket socket;
    socket.Open();
    FillPage(socket);
    socket.page.socket->StartClosingHandshake(1000, "");
    SettleSockets();
    socket.network.Drop(false, 1006);
    SettleSockets();
    Check(socket.page.told.back() == "lost 1006 " && socket.Ended(),
          "A page that asked to close learns of the end at once");
    whole(socket);
  }
  {
    // The other way round.
    RelayedSocket socket;
    socket.Open();
    FillPage(socket);
    socket.network.Drop(false, 1006);
    SettleSockets();
    Check(socket.page.told.size() == 3, "An end waits for a page that may still read");
    socket.page.socket->StartClosingHandshake(1000, "");
    SettleSockets();
    Check(socket.page.told.back() == "lost 1006 ", "until it asks to close");
    whole(socket);
    Check(ClosedOf(socket.record).closer == 3, "The network had closed it before");
  }
  {
    // A read found the loss, so nothing was thrown away. The page stands in the
    // debugger meanwhile.
    RelayedSocket socket;
    socket.Open();
    socket.page.ReadsOn();
    socket.page.Stop();
    std::vector<std::string> said;
    for (char fill = '0'; fill <= '9'; ++fill) {
      said.emplace_back(20'000, fill);
      socket.network.Say(said.back());
      SettleSockets();
    }
    socket.network.Drop(false, 1006);
    WaitSeconds(100);
    const auto closed = ClosedOf(socket.record);
    Check(closed.closer == 3 && closed.received.messages == 10 && closed.received.lost == 0 &&
              ReadSocket(socket.record).messages[1].back().bytes == said.back() &&
              socket.page.got.empty(),
          "The record of a lost connection does not wait for a page that is stopped");
    socket.page.GoOn();
    SettleSockets();
    Check(socket.page.got == said && socket.page.told.back() == "lost 1006 ",
          "and that page gets every message it would have got without a relay, then the end");
  }
  for (const std::size_t came : {std::size_t{0}, std::size_t{31'000}}) {
    // A write found it: what the network service still held is gone.
    RelayedSocket socket;
    socket.Open();
    socket.network.Say(std::string(kSocketPipe, 'a'));
    SettleSockets();
    socket.network.Say(std::string(100'000, 'b'));
    SettleSockets();
    socket.network.client->OnDataFrame(true, SocketType::TEXT, 60'000);
    socket.network.to_page->WriteAllData(BytesOfText(std::string(came, 'c')));
    socket.network.Drop(false, 1006);
    SettleSockets();
    Check(socket.page.told.back() == "lost 1006 " && socket.Ended(),
          "A page is told at once of a loss that cut a message, as without a relay");
    const auto read = ReadSocket(socket.record);
    const auto& received = read.messages[1];
    Check(received.size() == (came == 0 ? 2U : 3U) && received[1].whole &&
              received[1].bytes.size() == 100'000 &&
              (came == 0 || (received[2].bytes == std::string(came, 'c') && !received[2].whole)),
          "and the recorder has what came of it");
  }
  {
    // A pipe that closes without a drop is the other end a page can get.
    RelayedSocket socket;
    socket.Open();
    FillPage(socket);
    socket.network.Stop();
    WaitSeconds(60);
    Check(socket.page.told.size() == 3 && ClosedOf(socket.record).closer == 3,
          "A network service that stops ends the record");
    std::string got;
    for (int turn = 0; turn < 2; ++turn) {
      got += socket.page.Read(50'000);
      WaitSeconds(60);
    }
    Check(socket.page.told.size() == 3 && got.size() == 100'000, "A slow reader has its time");
    for (int turn = 0; turn < 3; ++turn) {
      got += socket.page.Read();
      SettleSockets();
    }
    Check(got == std::string(kSocketPipe, 'a') + std::string(kSocketPipe, 'b') &&
              socket.page.told.back() == "closed",
          "and gets every byte before the end");
    whole(socket);
  }
  {
    RelayedSocket socket;
    socket.Open();
    FillPage(socket);
    socket.network.client->OnClosingHandshake();
    socket.network.Drop(true, 1000, "bye");
    WaitSeconds(60);
    Check(socket.page.told.size() == 3 && ClosedOf(socket.record).closer == 2,
          "A clean close waits for the page, as it does without a relay, and its record does not");
    for (int turn = 0; turn < 5; ++turn) {
      socket.page.Read();
      SettleSockets();
    }
    Check(socket.page.Has("closing") && socket.page.told.back() == "clean 1000 bye",
          "The page is told when it has read what came before");
    whole(socket);
  }
  {
    // The page goes away with an end it never saw.
    RelayedSocket socket;
    socket.Open();
    FillPage(socket);
    socket.network.Drop(true, 1000, "bye");
    SettleSockets();
    socket.page.Leave();
    SettleSockets();
    Check(ClosedOf(socket.record).closer == 3 && (ClosedOf(socket.record).flags & 2) != 0,
          "The end the network gave is the one that counts");
    whole(socket);
  }
  StopRelay();
}

void RelayWithFullRecorder() {
  ConfigureRelay();
  auto& pool = NativeArtifactCaptureSink::Get().memory_pool();
  RelayedSocket socket;
  socket.Open();
  auto held = reb::NativeArtifactReservation::Acquire(pool, pool.stream_mark() - pool.used(),
                                                      reb::NativeArtifactPoolUse::kStream);
  const std::string part(60'000, 'r');
  std::size_t said = 0;
  std::string got;
  while (true) {
    socket.network.Say(part);
    ++said;
    SettleSockets();
    const std::string next = socket.page.Read();
    if (next.empty()) {
      break;
    }
    got += next;
    Check(said < 10, "A full recorder holds the page's data while the connection lives");
  }
  socket.network.Drop(true, 1000, "bye");
  SettleSockets();
  got += socket.page.Read();
  SettleSockets();
  Check(socket.page.told.back() == "clean 1000 bye" && got.size() == said * part.size() &&
            !socket.Ended(),
        "After the end the page has everything though the recorder has no room");
  held = {};
  SettleSockets();
  Check(ClosedOf(socket.record).received.messages == said &&
            ClosedOf(socket.record).received.lost == 0 &&
            ReadSocket(socket.record).messages[1].back().bytes == part,
        "and the recorder has it as soon as there is room");

  // Each byte the page reads gives the relay a turn, and every turn finds the
  // recorder full.
  RelayedSocket slow;
  slow.Open();
  slow.network.Say(std::string(kSocketPipe, 'f'));
  SettleSockets();
  held = reb::NativeArtifactReservation::Acquire(pool, pool.stream_mark() - pool.used(),
                                                 reb::NativeArtifactPoolUse::kStream);
  slow.network.Say(part);
  slow.network.Say(part);
  slow.network.Say("last");
  slow.page.Say("still sending");
  slow.network.Drop(true, 1000);
  SettleSockets();
  for (int turn = 0; turn < 1000; ++turn) {
    slow.page.Read(1);
    SettleSockets();
  }
  Check(!slow.Ended(), "The recorder is full");
  held = {};
  Check(base::SequencedTaskRunner::GetCurrentDefault()->posted.size() <= 2,
        "A side that waits for the recorder waits once");
  while (!slow.page.Read().empty()) {
    SettleSockets();
  }
  Check(ClosedOf(slow.record).received.messages == 4 && ClosedOf(slow.record).sent.messages == 1,
        "and goes on");
  StopRelay();
}

// The capture ends while the recorder has no room for what the page has already.
void RelayHandsOver() {
  auto& pool = NativeArtifactCaptureSink::Get().memory_pool();
  for (const bool expires : {false, true}) {
    for (const bool headroom : {true, false}) {
      ConfigureRelay();
      RelayedSocket socket;
      socket.Open();
      RelayedSocket alive;
      alive.Open();
      const std::string part(60'000, 'x');
      const auto say = [&] {
        socket.network.Say(part);
        alive.network.Say(part);
        SettleSockets();
        return socket.page.Read();
      };
      std::string got = say() + say();
      alive.page.Read();
      SettleSockets();
      auto held =
          headroom ? reb::NativeArtifactReservation::Acquire(pool, pool.stream_mark() - pool.used(),
                                                             reb::NativeArtifactPoolUse::kStream)
                   : reb::NativeArtifactReservation::Acquire(pool, pool.capacity() - pool.used(),
                                                             reb::NativeArtifactPoolUse::kWhole);
      got += say() + say() + say();
      socket.network.client->OnClosingHandshake();
      socket.network.Drop(true, 1000, "bye");
      SettleSockets();
      got += socket.page.Read();
      SettleSockets();
      Check(got.size() == 300'000 && socket.page.told.back() == "clean 1000 bye" && !socket.Ended(),
            "The page has it all and its end, and the recorder waits for room");
      if (expires) {
        AdvanceSockets(kSocketExpiry - kSocketStart - 1 -
                       (static_cast<std::uint64_t>(base::test_now_ns) - kSocketStart));
      } else {
        StopRelay();
      }
      const auto closed = ClosedOf(socket.record);
      Check(closed.closer == 2 && closed.code == 1000 && closed.received.messages == 5 &&
                closed.received.bytes == 300'000 && RecorderEnd().still_open == 1,
            "A capture that ends then has the end of the connection and every message");
      const auto read = ReadSocket(socket.record);
      std::uint64_t kept = 0;
      for (const auto& message : read.messages[1]) {
        kept += message.whole && message.bytes == part ? 1U : 0U;
      }
      Check(kept + closed.received.lost == 5 && kept == (headroom ? 5 : 2),
            "and says which of them it had no room for");
      const auto open = ClosedOf(alive.record);
      Check(open.closer == 6 && open.received.messages == 5,
            "What another connection's page has not read yet is in its log too");
      held = {};
      SettleSockets();
      StopRelay();
      NativeArtifactSocketClient::Get().transfers.clear();
    }
  }
}

// Who closed is who came first at the network service, whatever the page has
// read by then.
void RelayWhoClosed() {
  ConfigureRelay();
  for (const bool server_first : {true, false}) {
    RelayedSocket socket;
    socket.Open();
    FillPage(socket);
    if (server_first) {
      socket.network.client->OnClosingHandshake();
      SettleSockets();
    }
    socket.page.socket->StartClosingHandshake(4001, "mine");
    SettleSockets();
    if (!server_first) {
      socket.network.client->OnClosingHandshake();
    }
    socket.network.Drop(true, server_first ? 1000 : 4001, "");
    SettleSockets();
    const auto read = ReadSocket(socket.record);
    Check(ClosedOf(socket.record).closer == (server_first ? 2 : 1),
          "The side whose close came first closed the connection");
    Check(read.events.size() == 3 && read.events[0].kind == 3 && read.events[0].code == 4001 &&
              read.events[1].kind == 4 && read.events[2].kind == 5,
          "and the log has both");
  }
  {
    // The page asked first, but behind bytes the network service has no room
    // for, so its close has not gone out when the server's comes.
    RelayedSocket socket;
    socket.Open();
    socket.page.Say(std::string(kSocketPipe, 's'));
    SettleSockets();
    socket.page.Say("waits");
    socket.page.socket->StartClosingHandshake(1000, "");
    SettleSockets();
    socket.network.client->OnClosingHandshake();
    SettleSockets();
    Check(socket.network.asked.back() == "send 1 5", "The page's close is still here");
    socket.network.Read();
    SettleSockets();
    socket.network.Drop(true, 1001);
    SettleSockets();
    Check(ClosedOf(socket.record).closer == 2, "A close that had not gone out came second");
  }
  StopRelay();
}

// What the page sends once the network side is gone, which it does not know yet.
void RelaySendsAfterTheEnd() {
  ConfigureRelay();
  for (const std::string text : {"thirteen byte", ""}) {
    RelayedSocket socket;
    socket.Open();
    socket.page.Say("out");
    SettleSockets();
    Check(socket.network.Read() == "out", "One message goes out");
    FillPage(socket);
    socket.network.Drop(false, 1006);
    SettleSockets();
    socket.page.Say(text);
    SettleSockets();
    while (!socket.page.Read().empty()) {
      SettleSockets();
    }
    const auto closed = ClosedOf(socket.record);
    Check(closed.sent.messages == 2 && closed.sent.bytes == 3 + text.size() &&
              closed.sent.wire_bytes == 3 && (closed.flags & 0x10) == 0 &&
              closed.received.wire_bytes == 2 * kSocketPipe,
          "A message sent after the end is recorded, and was never on the wire");
  }
  {
    RelayedSocket socket;
    socket.Open();
    socket.page.Say(std::string(kSocketPipe, 's'));
    SettleSockets();
    socket.page.Say("never left");
    SettleSockets();
    socket.page.Leave();
    SettleSockets();
    WaitSeconds(5);
    const auto closed = ClosedOf(socket.record);
    Check(closed.closer == 4 && closed.sent.messages == 2 &&
              closed.sent.wire_bytes == kSocketPipe && (closed.flags & 0x10) == 0,
          "Nor was what still waited here when the page went away");
  }
  StopRelay();
}

// Why the page ended it, as its renderer says when it closes its pipes.
void RelayPageReasons() {
  ConfigureRelay();
  for (const bool open : {false, true}) {
    const auto end = [open](const std::uint32_t reason, const std::string& text) {
      auto socket = std::make_unique<RelayedSocket>();
      if (open) {
        socket->Open();
      }
      socket->page.Leave(reason, text);
      SettleSockets();
      WaitSeconds(5);
      return socket;
    };
    const auto failed = end(reb::kNativeWebSocketPageErrorReason, "Message size is too large.");
    const auto closed = ClosedOf(failed->record);
    Check(closed.closer == 5 && closed.net_error == 0 && closed.reason_length == 26 &&
              ReadSocket(failed->record).texts.at(0) == "Message size is too large." &&
              failed->Row(NativeProbeType::kRequestFailed).header.error_code == -2 &&
              Payload(failed->Row(NativeProbeType::kRequestFailed)) == "failed",
          "What Blink fails is the browser's, with Blink's own words");
    const auto cached = end(reb::kNativeWebSocketPageCachedReason, {});
    Check(ClosedOf(cached->record).closer == 4 &&
              cached->Row(NativeProbeType::kRequestFailed).header.error_code == -3,
          "A page that went into the back/forward cache went away");
    Check(ClosedOf(end(0, {})->record).closer == 4, "So did one that says nothing");
    const auto long_text = end(reb::kNativeWebSocketPageErrorReason, std::string(100'000, 'x'));
    Check(ClosedOf(long_text->record).reason_length == 512, "A page's own words are bounded");
  }
  const auto script = std::make_unique<RelayedSocket>();
  script->page.Leave(reb::kNativeWebSocketPageCloseReason);
  SettleSockets();
  WaitSeconds(5);
  Check(ClosedOf(script->record).closer == 1, "A script that gave up closed it");
  StopRelay();
}

// What a page's process that is not Blink can ask for.
void RelayHostilePage() {
  ConfigureRelay();
  const auto closing = [](const std::uint16_t code, const std::string& reason) {
    RelayedSocket socket;
    socket.Open();
    for (int again = 0; again < 1000; ++again) {
      socket.page.socket->StartClosingHandshake(code, reason);
    }
    socket.page.Say("too late");
    SettleSockets();
    Check(socket.network.asked.size() == 1, "The network service is asked to close once");
    socket.network.Drop(false, 1006);
    SettleSockets();
    // Reads every segment and checks that all of it is valid.
    const auto read = ReadSocket(socket.record);
    Check(read.events.size() == 2 && read.events[0].kind == 3 && read.events[1].kind == 5 &&
              read.messages[0].empty(),
          "One close is recorded, and nothing after it is a message");
    return std::pair(read.events[0].code, read.texts[0]);
  };
  using Close = std::pair<std::uint32_t, std::string>;
  Check(closing(1000, "ok") == Close(1000, "ok") && closing(4999, "") == Close(4999, "") &&
            closing(3000, std::string(123, 'r')) == Close(3000, std::string(123, 'r')) &&
            closing(1005, "") == Close(0, ""),
        "A close the protocol allows is recorded as it was asked for");
  Check(closing(1000, std::string(200, 'r')) == Close(1011, "") &&
            closing(1000, std::string(60'000, 'r')) == Close(1011, "") &&
            closing(999, "x") == Close(1011, "") && closing(1006, "x") == Close(1011, "") &&
            closing(1014, "x") == Close(1011, "") && closing(2999, "x") == Close(1011, "") &&
            closing(5000, "x") == Close(1011, "") && closing(65535, "x") == Close(1011, "") &&
            closing(1000, "\xff\xfe") == Close(1000, ""),
        "One it does not allow is recorded as what the network service sends for it");

  RelayedSocket twice;
  twice.Open();
  twice.page.socket->StartClosingHandshake(1000, "asked");
  twice.page.Leave(reb::kNativeWebSocketPageCloseReason);
  SettleSockets();
  WaitSeconds(5);
  Check(ClosedOf(twice.record).closer == 1 && ReadSocket(twice.record).events.size() == 1 &&
            ReadSocket(twice.record).texts[0] == "asked",
        "A page that closes and then says that it did has closed once");

  RelayedSocket socket;
  socket.Open();
  socket.page.Say("first");
  SettleSockets();
  socket.page.Say("never", SocketType::CONTINUATION);
  socket.page.Say("after");
  socket.page.socket->StartClosingHandshake(1000, "");
  SettleSockets();
  Check(socket.network.asked == std::vector<std::string>({"send 1 5", "send 0 5"}),
        "A continuation from the page goes on to the network service, which ends the connection");
  socket.network.Stop();
  SettleSockets();
  const auto read = ReadSocket(socket.record);
  Check(read.messages[0].size() == 1 && read.messages[0][0].bytes == "first" &&
            ClosedOf(socket.record).sent.messages == 1,
        "and is no message");
  StopRelay();
}

// The capture ends while the page still has its side open: its process is busy,
// or it has not read as far as the end.
void RelayEndedAtCaptureEnd() {
  for (const bool ended : {true, false}) {
    ConfigureRelay();
    RelayedSocket socket;
    socket.Open();
    FillPage(socket);
    socket.network.client->OnClosingHandshake();
    if (ended) {
      socket.network.Drop(true, 1001, "going away");
    }
    SettleSockets();
    Check(!socket.Ended(), "The record waits for the page's own side");
    StopRelay();
    const auto closed = ClosedOf(socket.record);
    Check(closed.closer == (ended ? 2 : 6) && closed.code == (ended ? 1001 : 0) &&
              RecorderEnd().still_open == (ended ? 0U : 1U),
          "A connection that had its end is not still open");
    if (ended) {
      socket.Row(NativeProbeType::kRequestCompleted);
    }
    WaitSeconds(10);
    for (int turn = 0; turn < 5; ++turn) {
      socket.page.Read();
      SettleSockets();
    }
    Check(socket.page.told.back() == (ended ? "clean 1001 going away" : "closing"),
          "The page's connection goes on without the recorder");
  }
  {
    // One side ended it and the other has not closed its pipes yet.
    ConfigureRelay();
    RelayedSocket left;
    left.Open();
    left.page.Leave();
    RelayedSocket cut;
    cut.Open();
    cut.page.client.set_disconnect_with_reason_handler({});
    cut.network.Stop();
    SettleSockets();
    Check(!left.Ended() && !cut.Ended(), "The records wait for the other side");
    StopRelay();
    Check(ClosedOf(left.record).closer == 4 && ClosedOf(cut.record).closer == 3 &&
              RecorderEnd().still_open == 0,
          "A capture that stops then has who ended it");
  }
}

void RelayWhoRefused() {
  ConfigureRelay();
  {
    // The browser gives up in front of the network service: a proxy that closes
    // the pipes without a word.
    RelayedSocket socket(/*ask=*/false);
    socket.network.Stop();
    SettleSockets();
    Check(socket.page.told.back() == "refused" && ClosedOf(socket.record).closer == 5 &&
              ClosedOf(socket.record).net_error == -20,
          "One the network service was never asked for was refused by the browser");
  }
  {
    RelayedSocket socket;
    socket.network.Stop();
    SettleSockets();
    Check(socket.page.told.back() == "refused" && ClosedOf(socket.record).closer == 3 &&
              socket.Row(NativeProbeType::kRequestFailed).header.error_code == -2,
          "A network service that stops is the network's end");
  }
  {
    RelayedSocket socket(/*ask=*/false);
    socket.network.handshake.ResetWithReason(reb::kNativeWebSocketShieldsReason, {});
    socket.network.observer.reset();
    SettleSockets();
    Check(ClosedOf(socket.record).closer == 5 &&
              Payload(socket.Row(NativeProbeType::kRequestFailed)) == "blocked_by_shields",
          "Shields is named");
  }
  StopRelay();
}

// Between the recorder's flush and the expiry a connection still has its row.
void RelayAfterFlush() {
  ConfigureRelay();
  RelayedSocket before;
  before.Open();
  AdvanceSockets(kSocketExpiry - kSocketStart - 1);
  Check(ClosedOf(before.record).closer == 6, "The flush before expiry closes the log");
  RelayedSocket late;
  Check(late.record.id != 0 && !late.relayed && !late.Ended(),
        "A connection opened after it has its row, and no relay");
  late.Open();
  before.network.Say("still passed on");
  SettleSockets();
  Check(before.page.Read() == "still passed on", "The page's connections go on");
  AdvanceSockets(1);
  const std::size_t rows = SocketRecords(NativeProbeType::kRequestStarted).size();
  RelayedSocket after;
  Check(after.record.id == 0 && !after.relayed &&
            SocketRecords(NativeProbeType::kRequestStarted).size() == rows,
        "One opened after the expiry has none");
  StopRelay();
  const std::size_t count = events.size();
  RelayedSocket off;
  off.Open();
  Check(!off.relayed && events.size() == count, "Without a session a connection is not touched");
}

void WebSocketRelay() {
  // The tests before this one chose their own request IDs.
  events.clear();
  RelayPassesOn();
  RelayEndsBehindUnread();
  RelayWithFullRecorder();
  RelayHandsOver();
  RelayWhoClosed();
  RelaySendsAfterTheEnd();
  RelayPageReasons();
  RelayHostilePage();
  RelayEndedAtCaptureEnd();
  RelayWhoRefused();
  RelayAfterFlush();
  LetRelaysGo();
  std::cout << "PASS WebSocket relay: a whole connection, an end behind unread data, a stopped "
               "page, a full recorder, who closed, messages after the end, the page's reasons, a "
               "hostile page, who refused, the capture's end\n";
}
