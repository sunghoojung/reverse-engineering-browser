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
  std::vector<SocketPump::Kind> noted{};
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
  void Pass(const SocketPump::Item& item) override { forwarded.push_back(item); }
  void Note(const SocketPump::Item& event) override { noted.push_back(event.kind); }
  [[nodiscard]] bool Told(const SocketPump::Kind kind) const {
    return std::any_of(forwarded.begin(), forwarded.end(),
                       [kind](const SocketPump::Item& item) { return item.kind == kind; });
  }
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

// The network ends a connection whose reader takes no more.
void PumpEndsBehindUnread() {
  using Kind = SocketPump::Kind;
  using Step = SocketPump::Step;
  const std::string large(200'000, 'z');
  const auto unread = [&large](PumpEnds& ends, SocketPump& pump) {
    ends.Feed(large);
    ends.room = 70'000;
    pump.Push(Frame(large.size()));
    Check(pump.Run() == Step::kWaitTarget && !pump.ending(), "The reader is full");
    ends.source_closed = true;
    pump.Push(Frame(0));
    pump.Push({.kind = Kind::kServerClose});
    pump.Push({.kind = Kind::kDropped, .code = 1006});
  };
  {
    PumpEnds ends;
    SocketPump pump(ends);
    unread(ends, pump);
    Check(pump.Run() == Step::kWaitTarget && pump.ending() && pump.recorded() && !pump.idle() &&
              ends.Recorded() == large && ends.recorded.back().last &&
              ends.noted == std::vector<Kind>({Kind::kServerClose, Kind::kDropped}),
          "The recorder has everything at once, the end included");
    Check(!ends.Told(Kind::kDropped) && ends.target.size() == 70'000,
          "The reader is told of the end after what came before it");
    ends.room = SIZE_MAX;
    Check(pump.Run() == Step::kIdle && pump.idle() && ends.Target() == large &&
              ends.forwarded.size() == 4 && ends.forwarded[1].left == 0 &&
              ends.forwarded[3].kind == Kind::kDropped && ends.recorded_first,
          "A reader that goes on gets all of it, in order");
    Check(ends.noted.size() == 2 && ends.recorded_bytes == large.size(),
          "Nothing is recorded twice");
  }
  for (const bool before : {true, false}) {
    PumpEnds ends;
    SocketPump pump(ends);
    if (before) {
      pump.EndAtOnce();
    }
    unread(ends, pump);
    if (!before) {
      Check(pump.Run() == Step::kWaitTarget && !ends.Told(Kind::kDropped), "The end waits");
      pump.EndAtOnce();
    }
    Check(pump.Run() == Step::kIdle && pump.idle() && ends.Told(Kind::kServerClose) &&
              ends.Told(Kind::kDropped),
          "A reader that asked to close is told of the end at once");
    Check(ends.Recorded() == large && ends.target.size() == 70'000 && ends.forwarded.size() == 3 &&
              ends.noted.size() == 2,
          "and what is in front of it is recorded and passed to nobody");
  }
  {
    // A write found the loss, so the source ends inside a frame.
    PumpEnds ends;
    SocketPump pump(ends);
    ends.Feed(large);
    ends.room = 70'000;
    pump.Push(Frame(large.size()));
    Check(pump.Run() == Step::kWaitTarget, "The reader is full");
    ends.Feed("half");
    ends.source_closed = true;
    pump.Push(Frame(10));
    pump.Push(Frame(6));
    pump.Push({.kind = Kind::kDropped, .code = 1006});
    Check(pump.Run() == Step::kIdle && pump.idle() && ends.Told(Kind::kDropped) &&
              ends.target.size() == 70'000,
          "A frame that was cut says that the rest was thrown away, so the end does not wait");
    Check(ends.Recorded() == large + "half" && ends.recorded.size() >= 2 &&
              !ends.recorded.back().last && ends.recorded[ends.recorded.size() - 2].last,
          "What came is recorded, and the frame without a byte is not");
  }
  {
    // The end finds the recorder full.
    PumpEnds ends;
    SocketPump pump(ends);
    ends.Feed("one");
    ends.records_left = 0;
    pump.Push(Frame(3));
    Check(pump.Run() == Step::kWaitRecord && ends.target.empty(), "The recorder is full");
    ends.Feed("two");
    ends.source_closed = true;
    pump.Push(Frame(3));
    pump.Push(Frame(0, 2));
    pump.Push({.kind = Kind::kDropped, .code = 1000, .clean = true});
    Check(pump.Run() == Step::kWaitRecord && ends.Target() == "onetwo" &&
              ends.Told(Kind::kDropped) && ends.recorded.empty() && !pump.recorded(),
          "After the end a full recorder holds back nobody");
    ends.records_left = 1;
    Check(pump.Run() == Step::kWaitRecord && ends.Recorded() == "one", "It goes on where it was");
    ends.records_left = SIZE_MAX;
    Check(pump.Run() == Step::kIdle && pump.idle() && ends.Recorded() == "onetwo" &&
              ends.recorded.size() == 3 && ends.recorded[2].type == 2 && ends.recorded[2].last &&
              ends.forwarded.size() == 4 && ends.noted.size() == 1,
          "and misses nothing");
  }
  {
    // The end comes before the last bytes, and the source ends inside a frame.
    PumpEnds ends;
    SocketPump pump(ends);
    pump.Push(Frame(10));
    pump.Push({.kind = Kind::kEnded});
    ends.Feed("half");
    Check(pump.Run() == Step::kWaitSource && ends.Target() == "half" && !ends.Told(Kind::kEnded),
          "Bytes on their way are waited for");
    ends.source_closed = true;
    Check(pump.Run() == Step::kIdle && ends.target_ended && ends.Told(Kind::kEnded) &&
              ends.Recorded() == "half" && !ends.recorded.back().last,
          "A frame cut by the end is recorded as cut");
  }
}

// The capture ends while the recorder or the reader is behind.
void PumpHandsOver() {
  using Kind = SocketPump::Kind;
  using Step = SocketPump::Step;
  {
    PumpEnds ends;
    SocketPump pump(ends);
    ends.records_left = 0;
    ends.room = 1;
    ends.Feed("onetwo");
    pump.Push(Frame(3));
    pump.Push(Frame(3));
    for (std::size_t index = 0; index < 10'000; ++index) {
      pump.Push(Frame(0));
    }
    pump.Push({.kind = Kind::kDropped, .code = 1000, .clean = true});
    Check(pump.Run() == Step::kWaitTarget && ends.recorded.empty(), "Both are full");
    ends.records_left = SIZE_MAX;
    pump.HandOver();
    Check(pump.recorded() && !pump.idle() && ends.Recorded() == "onetwo" &&
              ends.recorded.size() == 10'002 && ends.noted == std::vector<Kind>({Kind::kDropped}),
          "The recorder gets everything in one turn, the end included");
    ends.room = SIZE_MAX;
    while (pump.Run() != Step::kIdle) {
    }
    Check(ends.Target() == "onetwo" && ends.forwarded.size() == 10'003 &&
              ends.recorded.size() == 10'002 && ends.noted.size() == 1,
          "and the reader the rest, which is recorded once");
  }
  {
    PumpEnds ends;
    SocketPump pump(ends);
    pump.Push(Frame(10));
    pump.Push(Frame(2));
    pump.Push({.kind = Kind::kEnded});
    ends.Feed("half");
    Check(pump.Run() == Step::kWaitSource, "Bytes are on their way");
    pump.HandOver();
    Check(pump.recorded() && ends.Recorded() == "half" && !ends.recorded.back().last &&
              ends.noted.size() == 1,
          "Nothing that is not there is waited for");
    ends.Feed(" whole");
    ends.Feed("ok");
    Check(pump.Run() == Step::kIdle && ends.Target() == "half wholeok" && ends.Told(Kind::kEnded) &&
              ends.Recorded() == "half",
          "The reader still gets it");
  }
}

// Messages without a byte pass a full pipe, so only this queue bounds them.
void PumpHoldsManyEmpty() {
  PumpEnds ends;
  SocketPump pump(ends);
  ends.Feed("x");
  ends.records_left = 0;
  pump.Push(Frame(1));
  Check(pump.Run() == SocketPump::Step::kWaitRecord, "The recorder is full");
  constexpr std::size_t kMany = 10'000'000;
  for (std::size_t index = 0; index < kMany; ++index) {
    pump.Push(Frame(0, index < kMany / 2 ? 2 : 1));
  }
  Check(pump.waiting() == 3, "Empty messages of one type wait as one");
  pump.Push(Frame(0, 0, false));
  pump.Push(Frame(0, 1));
  Check(pump.waiting() == 5, "Only whole messages are taken together");
  // Counts instead of keeping them.
  std::size_t count = 0;
  bool in_order = true;
  ends.records_left = SIZE_MAX;
  while (pump.Run() == SocketPump::Step::kYield || !ends.recorded.empty()) {
    for (const auto& part : ends.recorded) {
      const std::size_t index = count++;
      if (index != 0 && index <= kMany) {
        in_order = in_order && part.type == (index <= kMany / 2 ? 2 : 1) && part.last;
      }
    }
    in_order = in_order && ends.forwarded.size() == ends.recorded.size();
    ends.recorded.clear();
    ends.forwarded.clear();
  }
  Check(count == kMany + 3 && in_order && pump.idle(),
        "and each is recorded and passed on, with its type and in its place");
}

// As many messages as the pipe of bytes holds, for a reader that takes them one
// at a time and for one that takes them all.
void PumpEndsBehindManySmall() {
  using Step = SocketPump::Step;
  constexpr std::size_t kMany = 131'000;
  for (const bool slow : {true, false}) {
    PumpEnds ends;
    SocketPump pump(ends);
    ends.room = 0;
    ends.source.assign(kMany, 's');
    for (std::size_t index = 0; index < kMany; ++index) {
      pump.Push(Frame(1));
    }
    pump.Push({.kind = SocketPump::Kind::kDropped, .code = 1006});
    std::size_t turns = 0;
    Step step = pump.Run();
    const auto start = std::chrono::steady_clock::now();
    if (!slow) {
      ends.room = SIZE_MAX;
    }
    for (; step != Step::kIdle; step = pump.Run()) {
      if (slow && step == Step::kWaitTarget) {
        ends.room = 1;
      }
      ++turns;
    }
    Check(ends.target.size() == kMany && ends.recorded.size() == kMany && pump.idle(),
          "A reader gets every small message");
    Check(turns >= (slow ? kMany : kMany / 4096), "They share the thread");
    // Some 20 ms, and a minute for a pump that looks at every message again.
    Check(std::chrono::steady_clock::now() - start < std::chrono::seconds(20),
          "A turn costs what it moves, not what waits");
  }
}

void WebSocketPump() {
  PumpKeepsOrder();
  PumpHoldsBack();
  PumpEndsEarly();
  PumpEndsBehindUnread();
  PumpHandsOver();
  PumpHoldsManyEmpty();
  PumpEndsBehindManySmall();
  std::cout
      << "PASS WebSocket pump: order, back pressure, a full recorder, early ends, an end "
         "behind unread data, the capture's end, ten million empty messages, many small ones\n";
}
