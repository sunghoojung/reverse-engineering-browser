// NativeWebSocketPump between two pipes of memory: the browser's relay without
// Mojo. What the page and the server get has to be what they would get with no
// capture, and the recorder has to see every byte before it is passed on.
using SocketPump = reb::NativeWebSocketPump;

struct PumpEnds final : SocketPump::Ends {
  std::vector<std::uint8_t> source{};
  std::size_t taken = 0;
  bool source_closed = false;
  std::vector<std::uint8_t> target{};
  std::size_t room = SIZE_MAX;
  bool target_closed = false;
  bool target_ended = false;
  // How many records the recorder takes before it is full.
  std::size_t records_left = SIZE_MAX;
  std::vector<SocketPump::Item> forwarded{};
  struct Part {
    std::uint8_t type;
    bool last;
    std::vector<std::uint8_t> bytes;
  };
  std::vector<Part> recorded{};
  // Every byte passed on had been recorded before.
  std::size_t recorded_bytes = 0;
  bool recorded_first = true;

  void Feed(const std::string_view text) { source.insert(source.end(), text.begin(), text.end()); }
  [[nodiscard]] std::string Recorded() const {
    std::string all;
    for (const Part& part : recorded) {
      all.append(part.bytes.begin(), part.bytes.end());
    }
    return all;
  }
  [[nodiscard]] std::string Target() const { return {target.begin(), target.end()}; }

  SocketPump::State Peek(const std::span<std::uint8_t> into, std::size_t& size) override {
    const std::size_t held = source.size() - taken;
    if (held == 0) {
      return source_closed ? SocketPump::State::kClosed : SocketPump::State::kWait;
    }
    size = std::min(held, into.size());
    std::copy_n(source.begin() + static_cast<std::ptrdiff_t>(taken), size, into.begin());
    return SocketPump::State::kReady;
  }
  void Take(const std::size_t size) override { taken += size; }
  SocketPump::State Room(std::size_t& size) override {
    if (target_closed) {
      return SocketPump::State::kClosed;
    }
    size = room;
    return room == 0 ? SocketPump::State::kWait : SocketPump::State::kReady;
  }
  void Put(const std::span<const std::uint8_t> bytes) override {
    target.insert(target.end(), bytes.begin(), bytes.end());
    room -= room == SIZE_MAX ? 0 : bytes.size();
    recorded_first = recorded_first && target.size() <= recorded_bytes;
  }
  void CloseTarget() override { target_ended = true; }
  void Forward(const SocketPump::Item& item) override { forwarded.push_back(item); }
  bool Record(const SocketPump::Item& item,
              const bool last,
              const std::span<const std::uint8_t> bytes) override {
    if (records_left == 0) {
      return false;
    }
    records_left -= records_left == SIZE_MAX ? 0 : 1;
    recorded.push_back({item.type, last, {bytes.begin(), bytes.end()}});
    recorded_bytes += bytes.size();
    return true;
  }
};

SocketPump::Item Frame(const std::uint64_t size,
                       const std::uint8_t type = 1,
                       const bool last = true) {
  return {.type = type, .last = last, .left = size};
}

void PumpKeepsOrder() {
  PumpEnds ends;
  SocketPump pump(ends);
  pump.Push(Frame(5));
  pump.Push(Frame(3, 1, false));
  pump.Push(Frame(0, 0, true));
  pump.Push({.kind = SocketPump::Kind::kPageClose, .code = 1000, .reason = "done"});
  ends.Feed("he");
  Check(pump.Run() == SocketPump::Step::kWaitSource && ends.forwarded.size() == 1 &&
            ends.Target() == "he",
        "A frame is announced at once and its bytes follow as they come");
  ends.Feed("lloabc");
  Check(pump.Run() == SocketPump::Step::kIdle && pump.idle(), "Everything was passed on");
  Check(ends.Target() == "helloabc" && ends.Recorded() == "helloabc" && ends.recorded_first,
        "The recorder has each byte before the other side");
  Check(ends.forwarded.size() == 4 && ends.forwarded[1].left == 3 && !ends.forwarded[1].last &&
            ends.forwarded[2].type == 0 && ends.forwarded[2].last &&
            ends.forwarded[3].kind == SocketPump::Kind::kPageClose &&
            ends.forwarded[3].code == 1000 && ends.forwarded[3].reason == "done",
        "Frames and the close keep their order and what they say");
  Check(ends.recorded.size() == 4 && !ends.recorded[0].last && ends.recorded[1].last &&
            !ends.recorded[2].last && ends.recorded[3].last && ends.recorded[3].bytes.empty(),
        "Only the end of a message is its last part");
}

void PumpHoldsBack() {
  PumpEnds ends;
  SocketPump pump(ends);
  const std::string large(200'000, 'x');
  ends.Feed(large);
  ends.room = 70'000;
  pump.Push(Frame(large.size(), 2));
  Check(pump.Run() == SocketPump::Step::kWaitTarget && ends.target.size() == 70'000 &&
            ends.taken == 70'000 && ends.recorded_bytes == 70'000,
        "A slow reader leaves the rest with the sender, as it would without capture");
  ends.records_left = 1;
  ends.room = SIZE_MAX;
  Check(pump.Run() == SocketPump::Step::kWaitRecord && ends.taken == ends.recorded_bytes &&
            ends.target.size() == ends.recorded_bytes && ends.taken > 70'000,
        "A full recorder holds the connection and takes no byte away");
  ends.records_left = SIZE_MAX;
  Check(pump.Run() == SocketPump::Step::kIdle && ends.Target() == large && ends.Recorded() == large,
        "Nothing is lost or repeated when the recorder has room again");
  Check(ends.forwarded.size() == 1 && ends.recorded_first, "A frame is announced once");

  const std::string huge(3U * 1024U * 1024U, 'y');
  ends.Feed(huge);
  pump.Push(Frame(huge.size(), 2));
  std::size_t turns = 1;
  while (pump.Run() == SocketPump::Step::kYield) {
    ++turns;
  }
  Check(turns >= 3 && pump.idle() && ends.target.size() == large.size() + huge.size(),
        "A large message shares the thread");
  for (std::size_t index = 0; index < 10'000; ++index) {
    pump.Push(Frame(0));
  }
  Check(pump.Run() == SocketPump::Step::kYield, "So do many empty ones");
}

void PumpEndsEarly() {
  {
    PumpEnds ends;
    SocketPump pump(ends);
    ends.Feed("half");
    ends.source_closed = true;
    pump.Push(Frame(10));
    pump.Push({.kind = SocketPump::Kind::kDropped, .code = 1006});
    Check(pump.Run() == SocketPump::Step::kIdle && ends.target_ended && ends.Recorded() == "half" &&
              ends.Target() == "half" && ends.forwarded.back().kind == SocketPump::Kind::kDropped,
          "A sender that left inside a message ends it, and what follows is still told");
    Check(!ends.recorded.back().last, "Half a message is not a whole one");
  }
  {
    PumpEnds ends;
    SocketPump pump(ends);
    ends.Feed("unread");
    ends.target_closed = true;
    pump.Push(Frame(6));
    Check(
        pump.Run() == SocketPump::Step::kIdle && ends.Recorded() == "unread" && ends.target.empty(),
        "What the other side no longer reads is recorded");
  }
  {
    PumpEnds ends;
    SocketPump pump(ends);
    pump.Discard();
    ends.Feed("late");
    pump.Push(Frame(4));
    Check(pump.Run() == SocketPump::Step::kIdle && ends.Recorded() == "late" &&
              ends.target.empty() && ends.forwarded.empty(),
          "After the end bytes are recorded and passed to nobody");
    pump.Push(Frame(4));
    Check(pump.Run() == SocketPump::Step::kWaitSource && !pump.idle(), "A frame waits");
    pump.Clear();
    Check(pump.idle() && pump.Run() == SocketPump::Step::kIdle, "Clear forgets what waits");
  }
}

void WebSocketPump() {
  PumpKeepsOrder();
  PumpHoldsBack();
  PumpEndsEarly();
  std::cout << "PASS WebSocket pump: order, back pressure, a full recorder, early ends\n";
}
