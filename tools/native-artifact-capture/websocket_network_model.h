// The network service and a server behind the page of the relay's tests: what
// services/network/websocket.cc and net/websockets/websocket_channel.cc of the
// pinned Chromium do with one open connection, patch 0077 included. When a
// server's close is answered, a loss is noticed or a frame is cut depends on how
// far the page's pipe took what came before, so a relay that is to change none
// of it is tested against this and not against calls made by hand.
struct ModelNetwork final : RelayedNetwork {
  // How much net reads at once, and services/network reassembles.
  static constexpr std::size_t kReadAtOnce = 131'000;
  static constexpr std::size_t kSmallMessage = 65'536;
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
    RelayedNetwork::SendMessage(type, length);
    if (type == SocketType::CONTINUATION) {
      return Reset();
    }
    to_send_.push_back({type, length, length <= kSmallMessage});
    if (!blocked_) {
      ReadAndSend(/*resume=*/false);
    }
  }
  void StartReceiving() override {
    RelayedNetwork::StartReceiving();
    ReadFrames();
  }
  void StartClosingHandshake(const std::uint16_t code, const std::string& reason) override {
    RelayedNetwork::StartClosingHandshake(code, reason);
    if (to_send_.empty()) {
      CloseChannel(code, reason);
    } else {
      close_waits_.emplace(code, reason);
    }
  }

  void Open(const std::string& protocol, const std::string& extensions) {
    RelayedNetwork::Open(protocol, extensions);
    socket.set_disconnect_handler([this] { LeaveChannel(); });
    client.set_disconnect_handler([this] { LeaveChannel(); });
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
    if (observer) {
      observer.set_disconnect_handler([this] {
        observer.reset();
        asked_ = false;
        ReadOn();
      });
    }
    state_ = State::kConnected;
  }
  [[nodiscard]] bool open() const { return state_ != State::kGone; }
  // The bytes that went into the page's pipe.
  [[nodiscard]] std::uint64_t HandedOver() const { return written_; }
  // The process stops: everything closes and nothing is said.
  void Crash() { Reset(); }

 private:
  enum class State { kConnected, kSendClosed, kCloseWait, kGone };
  struct Outgoing {
    SocketType type;
    std::uint64_t left;
    bool whole;
  };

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
      client.ResetWithReason(0, "received after close");
      Reset();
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
    client->OnClosingHandshake();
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
  bool HasPending() { return !pending_.empty() || !ObserverPassedOn(); }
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
        written_ += size;
      }
      if (result == MOJO_RESULT_FAILED_PRECONDITION) {
        return LeaveChannel();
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
    if (pending_.empty() && ObserverPassedOn()) {
      ReadFrames();
    }
  }
  bool ObserverPassedOn() {
    if (!observer || written_ <= fit_) {
      return true;
    }
    if (!asked_) {
      asked_ = true;
      observer->OnReceivedBytes(
          written_, [this, alive = std::weak_ptr<int>(alive_)](const std::uint64_t fit) {
            if (!alive.expired() && state_ != State::kGone) {
              asked_ = false;
              fit_ = std::max(fit_, fit);
              ReadOn();
            }
          });
    }
    return false;
  }

  // And from the page:
  void ReadAndSend(const bool resume) {
    if (state_ == State::kGone || (starved_ && !resume)) {
      return;
    }
    starved_ = false;
    while (!to_send_.empty()) {
      if (!SendFrameOf(to_send_.front())) {
        return;
      }
      to_send_.pop_front();
    }
    if (close_waits_) {
      const auto [code, reason] = *std::exchange(close_waits_, std::nullopt);
      CloseChannel(code, reason);
    }
  }
  bool SendFrameOf(Outgoing& frame) {
    const auto opcode = static_cast<int>(frame.type);
    while (frame.left != 0) {
      std::span<const std::uint8_t> here;
      const MojoResult result = from_page->BeginReadData(0, here);
      if (result == MOJO_RESULT_SHOULD_WAIT) {
        starved_ = true;
        if (!blocked_) {
          readable_->ArmOrNotify();
        }
        return false;
      }
      if (result != MOJO_RESULT_OK) {
        LeaveChannel();
        return false;
      }
      const bool joins = frame.whole && (here.size() < frame.left || !joined_.empty());
      const auto size = static_cast<std::size_t>(std::min<std::uint64_t>(here.size(), frame.left));
      std::string bytes(here.begin(), here.begin() + static_cast<std::ptrdiff_t>(size));
      frame.left -= size;
      if (joins) {
        joined_ += bytes;
        Took(size);
        if (frame.left != 0) {
          continue;
        }
        bytes = std::exchange(joined_, {});
      }
      blocked_ = true;
      const bool alive = Send({.opcode = opcode, .last = frame.left == 0, .bytes = bytes});
      if (!alive) {
        return false;
      }
      if (!joins) {
        Took(size);
      }
      if (frame.left == 0) {
        return true;
      }
      frame.type = SocketType::CONTINUATION;
      return SendFrameOf(frame);
    }
    return Send({.opcode = opcode});
  }
  void Took(const std::size_t size) {
    from_page->EndReadData(size);
    took += size;
    if (observer && !report_waits_) {
      report_waits_ = true;
      mojo::TestPipeOrder::Post(&report_waits_, [this, alive = std::weak_ptr<int>(alive_)] {
        if (!alive.expired() && observer) {
          report_waits_ = false;
          observer->OnSentBytes(took);
        }
      });
    }
  }

  // The page's pipes closed.
  void LeaveChannel() {
    CloseChannel(1001, {});
    if (state_ != State::kGone) {
      Reset();
    }
  }
  void Drop(const bool clean, const std::uint16_t code, const std::string& reason) {
    client->OnDropChannel(clean, code, reason);
    Reset();
  }
  void Reset() {
    state_ = State::kGone;
    timer_.Stop();
    writable_.reset();
    readable_.reset();
    Stop();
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
  std::deque<Outgoing> to_send_;
  std::string joined_;
  bool starved_ = false;
  bool blocked_ = false;
  std::optional<std::pair<std::uint16_t, std::string>> close_waits_;
  std::optional<mojo::SimpleWatcher> writable_, readable_;
  // What patch 0077 adds.
  std::uint64_t written_ = 0;
  std::uint64_t fit_ = 0;
  bool asked_ = false;
  bool report_waits_ = false;
  std::shared_ptr<int> alive_ = std::make_shared<int>(0);
};
