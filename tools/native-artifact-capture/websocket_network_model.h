// The network service and a server behind the page of the tests: what
// services/network/websocket.cc and net/websockets/websocket_channel.cc of the
// pinned Chromium do with one open connection, patch 0077 included. When a
// server's close is answered, a loss is noticed or a frame is cut depends on how
// far the page's pipe took what came before, so a recorder that is to change
// none of it is tested against this and not against calls made by hand.
struct ModelNetwork final : SocketNetwork {
  // How much net reads at once, and services/network reassembles.
  static constexpr std::size_t kReadAtOnce = 131'000;
  static constexpr int kCloseOpcode = 8;
  struct WireFrame {
    int opcode = 1;
    bool last = true;
    std::string bytes{};
    std::uint16_t code = 0;
    // Bytes of its head that were not read yet.
    std::size_t head = 0;
  };

  // The server's side: what it sees, and what it says that was not read yet.
  std::vector<std::string> server_got;
  std::deque<WireFrame> wire;
  enum class End { kNone, kClosed, kReset } wire_end = End::kNone;
  // How many bytes it takes before it stops reading.
  std::size_t server_room = SIZE_MAX;
  // It answers a close, and ends the connection when both have sent one.
  bool server_answers = true;
  // The connection is lost, which a write finds.
  bool lost = false;

  void ServerSays(const std::string& text, const int opcode = 1, const bool last = true) {
    const std::size_t size = text.size();
    ServerSends({.opcode = opcode,
                 .last = last,
                 .bytes = text,
                 .head = size < 126      ? std::size_t{2}
                         : size < 65'536 ? std::size_t{4}
                                         : std::size_t{10}});
  }
  void ServerCloses(const std::uint16_t code, const std::string& reason) {
    server_closed_ = true;
    ServerSends({.opcode = kCloseOpcode, .bytes = reason, .code = code, .head = 4 + reason.size()});
  }
  void ServerEnds(const End end) {
    wire_end = end;
    OnWire();
  }
  void ServerTakes(const std::size_t size) {
    server_room += size;
    if (!writing_.empty() && open()) {
      FinishWrites();
    }
  }

  // network::mojom::WebSocket, as services/network/websocket.cc:
  void SendMessage(const SocketType type, const std::uint64_t length) override {
    SocketNetwork::SendMessage(type, length);
    if (open() && !blocked_) {
      ReadAndSend(/*resume=*/false);
    }
  }
  void StartReceiving() override {
    SocketNetwork::StartReceiving();
    ReadFrames();
  }
  void StartClosingHandshake(const std::uint16_t code, const std::string& reason) override {
    const bool waits = !to_send.empty();
    SocketNetwork::StartClosingHandshake(code, reason);
    if (!waits) {
      CloseChannel(code, reason);
    }
  }

  void Open(const std::string& protocol, const std::string& extensions) {
    SocketNetwork::Open(protocol, extensions);
    writable_.emplace(FROM_HERE, mojo::SimpleWatcher::ArmingPolicy::MANUAL,
                      base::SequencedTaskRunner::GetCurrentDefault());
    writable_->Watch(to_page.get(), MOJO_HANDLE_SIGNAL_WRITABLE | MOJO_HANDLE_SIGNAL_PEER_CLOSED,
                     MOJO_TRIGGER_CONDITION_SIGNALS_SATISFIED,
                     [this](MojoResult, const mojo::HandleSignalsState&) { SendPending(true); });
    readable_.emplace(FROM_HERE, mojo::SimpleWatcher::ArmingPolicy::MANUAL,
                      base::SequencedTaskRunner::GetCurrentDefault());
    readable_->Watch(from_page.get(), MOJO_HANDLE_SIGNAL_READABLE | MOJO_HANDLE_SIGNAL_PEER_CLOSED,
                     MOJO_TRIGGER_CONDITION_SIGNALS_SATISFIED,
                     [this](MojoResult, const mojo::HandleSignalsState&) {
                       // In Chromium a notice that was on its way when a write
                       // began to wait may still take what the page added since,
                       // or come before it. Here it always comes before.
                       if (!blocked_) {
                         ReadAndSend(true);
                       }
                     });
    state_ = State::kConnected;
  }
  [[nodiscard]] bool open() const { return state_ != State::kGone; }
  // Nothing it was given waits for the server.
  [[nodiscard]] bool WroteAll() const { return writing_.empty() && writes_next_.empty(); }
  // The bytes of the messages it read for the page, and those of the page's that
  // the server got.
  std::string heard;
  std::string server_bytes;

  void PageLeft(const std::uint32_t reason, const std::string& text) override {
    TellPageLeft(reason, text);
    CloseChannel(1001, {});
    if (open()) {
      Reset();
    }
  }
  void ObserverDone(const std::uint64_t upto) override {
    SocketNetwork::ObserverDone(upto);
    if (!open() || ObserverIsBehind()) {
      return;
    }
    if (std::exchange(sending_waits_, false) && !blocked_) {
      readable_->ArmOrNotify();
    }
    if (std::exchange(receiving_waits_, false)) {
      ReadOn();
    }
  }
  void Reset() override {
    state_ = State::kGone;
    timer_.Stop();
    writable_.reset();
    readable_.reset();
    SocketNetwork::Reset();
  }

 private:
  enum class State { kConnected, kSendClosed, kCloseWait, kGone };

  // net::WebSocketChannel, reading:
  void ServerSends(WireFrame frame) {
    wire.push_back(std::move(frame));
    OnWire();
  }
  void OnWire() {
    if (reading_ && state_ != State::kGone) {
      reading_ = false;
      if (ReadOnce() && !HasPending()) {
        ReadFrames();
      }
    }
  }
  void ReadFrames() {
    if (reading_ || state_ == State::kGone) {
      return;
    }
    if (state_ == State::kConnected && close_seen_ && !Respond()) {
      return;
    }
    while (!HasPending()) {
      if (wire.empty() && wire_end == End::kNone) {
        reading_ = true;
        return;
      }
      if (!ReadOnce()) {
        return;
      }
    }
  }
  // False when the channel is gone.
  bool ReadOnce() {
    if (wire.empty()) {
      Drop(close_seen_ && wire_end == End::kClosed, close_seen_ ? close_code_ : 1006,
           close_reason_);
      return false;
    }
    std::vector<WireFrame> frames;
    for (std::size_t left = kReadAtOnce; left != 0 && !wire.empty();) {
      WireFrame& front = wire.front();
      const std::size_t head = std::min(left, front.head);
      front.head -= head;
      left -= head;
      if (front.head != 0 || (left == 0 && !front.bytes.empty())) {
        break;
      }
      if (front.opcode == kCloseOpcode) {
        frames.push_back(std::move(front));
        wire.pop_front();
        continue;
      }
      const std::size_t size = std::min(left, front.bytes.size());
      const bool whole = size == front.bytes.size();
      frames.push_back({front.opcode, front.last && whole, front.bytes.substr(0, size)});
      left -= size;
      if (whole) {
        wire.pop_front();
      } else {
        front.bytes.erase(0, size);
        front.opcode = 0;
      }
    }
    return std::all_of(frames.begin(), frames.end(),
                       [this](const WireFrame& frame) { return Handle(frame); });
  }
  bool Handle(const WireFrame& frame) {
    if (state_ == State::kCloseWait) {
      Fail("received after close", net::OK);
      return false;
    }
    if (frame.opcode != kCloseOpcode) {
      if (state_ != State::kConnected || close_seen_ || (frame.bytes.empty() && !frame.last)) {
        return true;
      }
      client->OnDataFrame(frame.last, static_cast<SocketType>(frame.opcode), frame.bytes.size());
      if (!frame.bytes.empty()) {
        pending_.push_back(frame.bytes);
      }
      SendPending(/*resume=*/false);
      heard += frame.bytes;
      Tell(SocketPart::kReceived, static_cast<SocketType>(frame.opcode), frame.last, frame.bytes);
      return state_ != State::kGone;
    }
    close_code_ = frame.code;
    close_reason_ = frame.bytes;
    close_seen_ = true;
    if (state_ == State::kSendClosed) {
      state_ = State::kCloseWait;
      StartTimer(2);
      return true;
    }
    return HasPending() || Respond();
  }
  bool Respond() {
    if (!Send({.opcode = kCloseOpcode, .bytes = close_reason_, .code = close_code_})) {
      return false;
    }
    state_ = State::kCloseWait;
    StartTimer(2);
    AnswerServersClose();
    return true;
  }
  void CloseChannel(const std::uint16_t code, const std::string& reason) {
    if (state_ != State::kConnected) {
      return;
    }
    if (close_seen_) {
      Respond();
      return;
    }
    StartTimer(60);
    if (Send({.opcode = kCloseOpcode, .bytes = reason, .code = code})) {
      state_ = State::kSendClosed;
    }
  }
  void StartTimer(const int seconds) {
    timer_.Start(FROM_HERE, base::Seconds(seconds),
                 [this] { Drop(close_seen_, close_seen_ ? close_code_ : 1006, close_reason_); });
  }
  // As net::WebSocketChannel, writing. False when the channel is gone.
  bool Send(WireFrame frame) {
    (writing_.empty() ? writing_ : writes_next_).push_back(std::move(frame));
    return !writes_next_.empty() || FinishWrites();
  }
  bool FinishWrites() {
    while (true) {
      if (lost) {
        Drop(false, 1006, {});
        return false;
      }
      std::size_t size = 0;
      for (const WireFrame& frame : writing_) {
        size += frame.bytes.size();
      }
      if (server_room < size) {
        return true;
      }
      server_room -= server_room == SIZE_MAX ? 0 : size;
      for (const WireFrame& frame : writing_) {
        ServerGets(frame);
      }
      writing_ = std::exchange(writes_next_, {});
      if (writing_.empty()) {
        blocked_ = false;
        readable_->ArmOrNotify();
        return true;
      }
    }
  }
  void ServerGets(const WireFrame& frame) {
    if (frame.opcode != kCloseOpcode) {
      server_got.push_back(std::to_string(frame.opcode) + (frame.last ? " " : " part ") +
                           std::to_string(frame.bytes.size()));
      server_bytes += frame.bytes;
      return;
    }
    server_got.push_back("close " + std::to_string(frame.code) + " " + frame.bytes);
    if (server_answers) {
      mojo::TestPipeOrder::Post(this, [this, alive = std::weak_ptr<int>(alive_), code = frame.code,
                                       reason = frame.bytes] {
        if (!alive.expired()) {
          if (!server_closed_) {
            ServerCloses(code, reason);
          }
          ServerEnds(End::kClosed);
        }
      });
    }
  }

  // services/network/websocket.cc, to the page:
  bool HasPending() { return !pending_.empty() || ReceivingWaits(); }
  bool ReceivingWaits() { return receiving_waits_ = ObserverIsBehind(); }
  void SendPending(const bool resume) {
    if (state_ == State::kGone || interrupted_ != resume) {
      return;
    }
    interrupted_ = false;
    while (!pending_.empty()) {
      std::string& frame = pending_.front();
      std::span<std::uint8_t> room;
      MojoResult result = MOJO_RESULT_OK;
      while (!frame.empty() &&
             (result = to_page->BeginWriteData(frame.size(), 0, room)) == MOJO_RESULT_OK) {
        const std::size_t size = std::min(room.size(), frame.size());
        to_page->WriteAllData(BytesOfText(frame).first(size));
        frame.erase(0, size);
      }
      if (result == MOJO_RESULT_FAILED_PRECONDITION) {
        mojo::TestPipeOrder::Post(this, [this, alive = std::weak_ptr<int>(alive_)] {
          if (!alive.expired() && open()) {
            PageLeft(0, {});
          }
        });
        return;
      }
      if (!frame.empty()) {
        interrupted_ = true;
        writable_->ArmOrNotify();
        return;
      }
      pending_.pop_front();
    }
    if (resume) {
      ReadOn();
    }
  }
  void ReadOn() {
    if (!HasPending()) {
      ReadFrames();
    }
  }

  // And from the page:
  void ReadAndSend(const bool resume) {
    if (state_ == State::kGone || (starved_ && !resume)) {
      return;
    }
    starved_ = false;
    while (!to_send.empty()) {
      if (!SendNext()) {
        return;
      }
    }
    if (close_waits) {
      const auto [code, reason] = *close_waits;
      PageCloses();
      CloseChannel(code, reason);
    }
  }
  // The page's first message, or false when it waits for something or the
  // channel is gone.
  bool SendNext() {
    while (true) {
      Outgoing& frame = to_send.front();
      if (frame.left != 0) {
        std::span<const std::uint8_t> here;
        sending_waits_ = ObserverIsBehind();
        if (sending_waits_ || from_page->BeginReadData(0, here) != MOJO_RESULT_OK) {
          starved_ = true;
          if (!blocked_ && !sending_waits_) {
            readable_->ArmOrNotify();
          }
          return false;
        }
        const auto size =
            static_cast<std::size_t>(std::min<std::uint64_t>(here.size(), frame.left));
        joined.append(here.begin(), here.begin() + static_cast<std::ptrdiff_t>(size));
        from_page->EndReadData(size);
        frame.left -= size;
        if (frame.whole && frame.left != 0) {
          continue;
        }
        blocked_ = true;
      }
      const bool last = frame.left == 0;
      const SocketType type = std::exchange(frame.type, SocketType::CONTINUATION);
      const std::string bytes = std::exchange(joined, {});
      if (last) {
        to_send.pop_front();
      }
      Tell(server_closed ? SocketPart::kUnsent : SocketPart::kSent, type, last, bytes);
      // net::WebSocketChannel::SendFrame() drops what comes after a close.
      if (state_ == State::kConnected &&
          !Send({.opcode = static_cast<int>(type), .last = last, .bytes = bytes})) {
        return false;
      }
      if (last) {
        return true;
      }
    }
  }

  State state_ = State::kGone;
  bool reading_ = false;
  bool close_seen_ = false;
  bool server_closed_ = false;
  std::uint16_t close_code_ = 0;
  std::string close_reason_;
  base::OneShotTimer timer_;
  std::vector<WireFrame> writing_, writes_next_;
  std::deque<std::string> pending_;
  bool interrupted_ = false;
  bool starved_ = false;
  bool blocked_ = false;
  std::optional<mojo::SimpleWatcher> writable_, readable_;
  // What patch 0077 adds.
  bool sending_waits_ = false;
  bool receiving_waits_ = false;
};
