// What the browser hears of a connection (browser/native_websocket_connection.cc)
// between a page and a network service played here, over Mojo in memory
// (websocket_mojo_stubs.h) and into the real recorder. Connections are opened
// through content's hook, as the connector opens them.
using SocketType = network::mojom::WebSocketMessageType;
using SocketPart = network::mojom::WebSocketObservedPart;
constexpr std::size_t kSocketPipe = 131'000;

void SettleSockets() {
  constexpr std::size_t kMost = 1'000'000;
  Check(base::SequencedTaskRunner::RunPosted(kMost) < kMost, "The connections come to rest");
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
struct SocketPage : network::mojom::WebSocketHandshakeClient, network::mojom::WebSocketClient {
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
  // A WebSocketStream takes the next message when its script asks for one.
  std::size_t takes = SIZE_MAX;
  // It asked to close, and what still comes is thrown away.
  bool closes = false;
  // Some of what the script sent did not leave the page.
  bool holds_back = false;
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
    while (watcher && !stopped && !frames.empty() && got.size() < takes) {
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
        std::string message = std::exchange(part, {});
        if (!closes) {
          got.push_back(std::move(message));
        }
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
  // blink::DOMWebSocket::DidClose(): the page's `wasClean` is this.
  void OnDropChannel(bool whole, std::uint16_t code, const std::string& reason) override {
    const bool clean = whole && !holds_back && code != 1006;
    told.push_back((clean ? "clean " : "lost ") + std::to_string(code) + " " + reason);
    Leave(whole && !clean ? reb::kNativeWebSocketPageUncleanReason : 0);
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

// What the network service does with one, and what patch 0077 has it tell the
// browser about it. The other end does what a test says.
struct SocketNetwork : network::mojom::WebSocket {
  // services/network/websocket.cc: kObservedBytesWaiting, kObservedPartBytes.
  static constexpr std::uint64_t kUnanswered = 1024 * 1024;
  static constexpr std::uint64_t kPartBytes = 256;
  struct Outgoing {
    SocketType type;
    std::uint64_t left;
    // Small enough to go out whole.
    bool whole;
  };

  std::vector<std::string> asked;
  mojo::Remote<network::mojom::WebSocketHandshakeClient> handshake;
  mojo::Remote<network::mojom::WebSocketObserver> observer;
  mojo::Receiver<network::mojom::WebSocket> socket{this};
  mojo::Remote<network::mojom::WebSocketClient> client;
  mojo::ScopedDataPipeProducerHandle to_page;
  mojo::ScopedDataPipeConsumerHandle from_page;
  // The page's messages that did not go out yet, and what was taken of the first
  // of them.
  std::deque<Outgoing> to_send;
  std::string joined;
  std::optional<std::pair<std::uint16_t, std::string>> close_waits;
  // A close of the server's was answered, after which nothing goes out.
  bool server_closed = false;
  // What the browser was told, in bytes, and how much of it it is done with.
  std::uint64_t told = 0;
  std::uint64_t told_done = 0;
  bool asks = false;

  SocketNetwork() = default;
  SocketNetwork(const SocketNetwork&) = delete;
  SocketNetwork& operator=(const SocketNetwork&) = delete;
  ~SocketNetwork() override = default;

  void SendMessage(SocketType type, std::uint64_t length) override {
    asked.push_back("send " + std::to_string(static_cast<int>(type)) + " " +
                    std::to_string(length));
    if (type == SocketType::CONTINUATION) {
      return End();
    }
    to_send.push_back({type, length, length <= 65'536});
  }
  void StartReceiving() override { asked.push_back("start"); }
  void StartClosingHandshake(std::uint16_t code, const std::string& reason) override {
    asked.push_back("close " + std::to_string(code) + " " + std::to_string(reason.size()));
    close_waits.emplace(code, reason);
    if (to_send.empty()) {
      PageCloses();
    }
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
    socket.set_disconnect_handler([this] { PageLeft(0, {}); });
    client.set_disconnect_with_reason_handler(
        [this](const std::uint32_t reason, const std::string& text) { PageLeft(reason, text); });
    if (observer) {
      observer.set_disconnect_handler([this] {
        observer.reset();
        ObserverDone(told);
      });
    }
  }
  void Frame(const std::string_view text, const bool fin, const SocketType type) {
    client->OnDataFrame(fin, type, text.size());
    Check(to_page->WriteAllData(BytesOfText(text)) == MOJO_RESULT_OK, "The network has room");
    Tell(SocketPart::kReceived, type, fin, text);
  }
  void Say(const std::string_view text, const SocketType type = SocketType::TEXT) {
    Frame(text, true, type);
  }
  // Takes what the page's pipe has of its messages, and sends it.
  std::string Read() {
    std::string all = TakeMessages(server_closed ? SocketPart::kUnsent : SocketPart::kSent);
    if (to_send.empty()) {
      PageCloses();
    }
    return all;
  }
  void AnswerServersClose() {
    client->OnClosingHandshake();
    server_closed = true;
    if (observer) {
      observer->OnServerClose();
    }
  }
  // What ends it.
  void Drop(const bool whole, const std::uint16_t code, const std::string& reason = {}) {
    client->OnDropChannel(whole, code, reason);
    if (auto left = TakeClient()) {
      observer->OnDropped(whole, code, reason, std::move(left));
    }
    Reset();
  }
  void Fail(const std::string& message, const int error, const int status = -1) {
    if (handshake) {
      handshake->OnFailure(message, error, status);
      handshake.reset();
    }
    client.ResetWithReason(0, message);
    if (observer) {
      auto left = TakeClient();
      observer->OnFailed(message, error, status, std::move(left));
    }
    Reset();
  }
  // network::WebSocket::Reset() without a word to the page.
  void End() {
    TellRest();
    Reset();
  }
  // The whole process stops.
  void Crash() { Reset(); }
  virtual void PageLeft(const std::uint32_t reason, const std::string& text) {
    TellPageLeft(reason, text);
    Reset();
  }
  // Every pipe closes.
  virtual void Reset() {
    handshake.reset();
    observer.reset();
    client.reset();
    socket.reset();
    to_page.reset();
    from_page = {};
  }

  void Tell(const SocketPart part,
            const SocketType type,
            const bool fin,
            const std::string_view bytes) {
    if (!observer) {
      return;
    }
    observer->OnMessagePart(part, type, fin, mojo_base::BigBuffer(BytesOfText(bytes)));
    told += bytes.size() + kPartBytes;
    Ask();
  }
  void Ask() {
    if (!observer || asks || told - told_done < kUnanswered / 2) {
      return;
    }
    asks = true;
    observer->WaitForParts([this, alive = std::weak_ptr<int>(alive_), upto = told] {
      if (!alive.expired()) {
        asks = false;
        ObserverDone(upto);
      }
    });
  }
  virtual void ObserverDone(const std::uint64_t upto) {
    told_done = upto;
    Ask();
  }
  // It has to take nothing more from either side.
  [[nodiscard]] bool ObserverIsBehind() const {
    return observer && told - told_done >= kUnanswered;
  }
  void TellPageLeft(const std::uint32_t reason, const std::string& text) {
    if (auto left = TakeClient()) {
      observer->OnClientGone(reason, text, std::move(left));
    }
  }

 protected:
  std::string TakeMessages(const SocketPart part) {
    std::string all;
    for (; !to_send.empty(); to_send.pop_front()) {
      Outgoing& front = to_send.front();
      std::string bytes = std::exchange(joined, {});
      do {
        if (front.left != 0 && bytes.empty()) {
          std::vector<std::uint8_t> room(std::min<std::uint64_t>(front.left, kSocketPipe));
          std::size_t size = 0;
          if (from_page->ReadData(MOJO_READ_DATA_FLAG_NONE, room, size) != MOJO_RESULT_OK) {
            if (part == SocketPart::kUnsent) {
              Tell(part, front.type, false, {});
            }
            return all;
          }
          bytes.assign(room.begin(), room.begin() + static_cast<std::ptrdiff_t>(size));
          front.left -= size;
        }
        Tell(part, front.type, front.left == 0, bytes);
        front.type = SocketType::CONTINUATION;
        all += std::exchange(bytes, {});
      } while (front.left != 0);
    }
    return all;
  }
  void PageCloses() {
    if (const auto close = std::exchange(close_waits, std::nullopt); close && observer) {
      observer->OnClientClose(close->first, close->second.substr(0, 124));
    }
  }
  // The messages the page had announced, and nothing after them.
  void TellRest() {
    if (observer && from_page) {
      TakeMessages(SocketPart::kUnsent);
      PageCloses();
    }
  }
  // What the page said beyond them. None without an observer, before the
  // connection was open, and a second time.
  network::mojom::WebSocketObservedClientPtr TakeClient() {
    TellRest();
    if (!observer || !socket.is_bound()) {
      return nullptr;
    }
    auto left = std::make_unique<network::mojom::WebSocketObservedClient>();
    std::string bytes;
    std::vector<std::uint8_t> room(kSocketPipe);
    for (std::size_t size = 0;
         from_page->ReadData(MOJO_READ_DATA_FLAG_NONE, room, size) == MOJO_RESULT_OK;) {
      bytes.append(room.begin(), room.begin() + static_cast<std::ptrdiff_t>(size));
    }
    left->bytes = mojo_base::BigBuffer(BytesOfText(bytes));
    left->calls = socket.Unbind();
    if (client) {
      left->client = client.Unbind();
    }
    // Closed on the other side, for what is still said to the page.
    client.BindNewPipeAndPassReceiver();
    return left;
  }
  std::shared_ptr<int> alive_ = std::make_shared<int>(0);
};

enum class SocketWay {
  kFollowed,
  // Something in front of the network service refuses the connection.
  kRefused,
  // No session.
  kDirect,
};
template <class Page, class Network>
struct SocketBetween {
  Page page;
  Network network;
  Socket record;
  bool followed = false;

  // content::WebSocketConnectorImpl::Connect() up to the network service.
  explicit SocketBetween(const SocketWay way = SocketWay::kFollowed) {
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
    mojo::PendingRemote<network::mojom::WebSocketObserver> observer;
    if (way != SocketWay::kDirect) {
      observer = reb::ObserveNativeWebSocket(attempt, client);
    }
    followed = static_cast<bool>(observer);
    if (SocketRecords(NativeProbeType::kRequestStarted).size() != rows) {
      record.id = LastOf(NativeProbeType::kRequestStarted).header.request_id;
      Check(
          LastOf(NativeProbeType::kRequestStarted).header.frame_id == reb::NativeContextFold(3, 4),
          "A connection has the frame that opened it");
    }
    network.handshake.Bind(std::move(client));
    if (followed) {
      network.observer.Bind(std::move(observer));
      if (way != SocketWay::kRefused) {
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
using FollowedSocket = SocketBetween<SocketPage, SocketNetwork>;

// Pages and network services of a finished test closed their pipes, and what
// follows them goes too. A connection that does not is a leak the sanitizers
// name.
void LetConnectionsGo() {
  WaitSeconds(10);
  SettleSockets();
}
void ConfigureConnections() {
  LetConnectionsGo();
  ConfigureSockets();
  reb::StartNativeWebSocketRelay();
}
void StopConnections() {
  reb::StopNativeWebSocketRelay();
  StopSockets();
  SettleSockets();
}
// The recorder has no room for more of a message until this goes.
reb::NativeArtifactReservation FillRecorder(
    const reb::NativeArtifactPoolUse use = reb::NativeArtifactPoolUse::kStream) {
  auto& pool = NativeArtifactCaptureSink::Get().memory_pool();
  const bool all = use == reb::NativeArtifactPoolUse::kWhole;
  return reb::NativeArtifactReservation::Acquire(
      pool, (all ? pool.capacity() : pool.stream_mark()) - pool.used(), use);
}
