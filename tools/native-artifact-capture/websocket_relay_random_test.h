// The relay with what a real one meets: tasks, bytes and closings of different
// pipes in any order (mojo::TestPipeOrder::random), a page that stops and goes
// on, a recorder that is full at times, and either side that ends it at any
// point. Each seed is one connection, and a seed that fails fails again.
struct RandomConnection {
  enum class End { kClean, kLost, kCut, kStopped, kPageCloses, kPageLeaves };

  RelayedSocket socket;
  // The network's messages and the page's, in order, and what came of one the
  // end cut.
  std::vector<std::string> received, sent;
  std::string cut;
  // Every byte the network service was given.
  std::string passed_on;
  bool reads = false;
  End end = End::kClean;
  reb::NativeArtifactReservation held{};

  static std::size_t Below(const std::size_t limit) { return mojo::TestPipeOrder::Below(limit); }
  static std::string Text() {
    constexpr std::size_t kSizes[] = {1, 2, 200, 70'000};
    // One after the other, so that a seed is the same connection everywhere.
    const std::size_t size = Below(kSizes[Below(4)]);
    return std::string(size, static_cast<char>('a' + Below(26)));
  }
  static std::string Joined(const std::vector<std::string>& messages) {
    return std::accumulate(messages.begin(), messages.end(), std::string());
  }

  RandomConnection() {
    socket.Open();
    reads = Below(4) != 0;
    if (reads) {
      socket.page.ReadsOn();
    }
  }

  void NetworkSays() {
    const std::string text = Text();
    if (!socket.network.to_page || socket.network.to_page->pipe()->Room() < text.size()) {
      return;
    }
    const std::size_t first = text.size() < 2 ? 0 : Below(text.size());
    if (first != 0) {
      socket.network.client->OnDataFrame(false, SocketType::BINARY, first);
    }
    socket.network.client->OnDataFrame(
        true, first == 0 ? SocketType::TEXT : SocketType::CONTINUATION, text.size() - first);
    socket.network.to_page->WriteAllData(BytesOfText(text));
    received.push_back(text);
  }
  void PageSays() {
    const std::string text = Text();
    if (socket.page.socket && end != End::kPageCloses &&
        socket.page.writable->pipe()->Room() >= text.size()) {
      socket.page.Say(text);
      sent.push_back(text);
    }
  }
  void Fill() {
    auto& pool = NativeArtifactCaptureSink::Get().memory_pool();
    const std::size_t used = pool.used();
    held = held.is_valid() || used >= pool.stream_mark()
               ? reb::NativeArtifactReservation()
               : reb::NativeArtifactReservation::Acquire(pool, pool.stream_mark() - used,
                                                         reb::NativeArtifactPoolUse::kStream);
  }
  void Step() {
    switch (Below(8)) {
      case 0:
      case 1:
        return NetworkSays();
      case 2:
        return PageSays();
      case 3:
        return socket.page.stopped ? socket.page.GoOn() : socket.page.Stop();
      case 4:
        return Fill();
      case 5:
        passed_on += socket.network.from_page ? socket.network.Read() : std::string();
        return;
      default:
        base::SequencedTaskRunner::RunPosted(Below(12));
    }
  }
  void Finish(const End how) {
    end = how;
    switch (how) {
      case End::kClean:
        socket.network.client->OnClosingHandshake();
        return socket.network.Drop(true, 1000);
      case End::kLost:
        return socket.network.Drop(false, 1006);
      case End::kCut:
        cut = std::string(std::min(Below(300), socket.network.to_page->pipe()->Room()), 'C');
        socket.network.client->OnDataFrame(true, SocketType::TEXT, cut.size() + 1);
        socket.network.to_page->WriteAllData(BytesOfText(cut));
        return socket.network.Drop(false, 1006);
      case End::kStopped:
        return socket.network.Stop();
      case End::kPageCloses:
        socket.page.socket->StartClosingHandshake(1000, "");
        held = {};
        // It goes out behind everything the page sent.
        while (socket.network.asked.empty() || !socket.network.asked.back().starts_with("close")) {
          SettleSockets();
          passed_on += socket.network.Read();
        }
        return socket.network.Drop(true, 1000);
      case End::kPageLeaves:
        socket.page.Leave();
        base::SequencedTaskRunner::RunPosted(Below(12));
        return socket.network.Stop();
    }
  }
  // Everything that is still on its way arrives. Returns every byte the page was
  // given, and says whether the messages are those the network sent.
  std::string PageGot() {
    held = {};
    if (socket.page.stopped) {
      socket.page.GoOn();
    }
    SettleSockets();
    std::string bytes = Joined(socket.page.got) + socket.page.part;
    for (std::string more = socket.page.Read(); !more.empty(); more = socket.page.Read()) {
      bytes += more;
      SettleSockets();
    }
    Check(socket.page.got.size() <= received.size() &&
              std::equal(socket.page.got.begin(), socket.page.got.end(), received.begin()),
          "The page's messages are those the network sent");
    Check((Joined(received) + cut).starts_with(bytes) && Joined(sent).starts_with(passed_on),
          "Each side gets a beginning of what the other sent");
    return bytes;
  }
  // This network service does not wait for the page before it ends (that one is
  // ModelNetwork), so a page is without what its full pipe had no room for.
  [[nodiscard]] bool PageGotAll(const std::string& bytes) const {
    return bytes == Joined(received) + cut || bytes.size() >= kSocketPipe;
  }
  [[nodiscard]] bool PageWasTold() const {
    return socket.page.told.size() > 1 && !socket.page.told.back().starts_with("data") &&
           !socket.page.told.back().starts_with("closing");
  }
};

// Runs `test` once for each seed, and names the one that fails.
template <class Test>
void ForEachSeed(const std::uint32_t seeds, Test test) {
  for (std::uint32_t seed = 0; seed < seeds; ++seed) {
    std::mt19937 random(seed);
    mojo::TestPipeOrder::random = &random;
    events.clear();
    NativeArtifactSocketClient::Get().transfers.clear();
    try {
      test(random);
    } catch (const std::exception& error) {
      throw std::runtime_error("Seed " + std::to_string(seed) + ": " + error.what());
    }
    mojo::TestPipeOrder::random = nullptr;
  }
}

void RelayInAnyOrder(const std::uint32_t seeds) {
  using End = RandomConnection::End;
  ConfigureRelay();
  ForEachSeed(seeds, [](std::mt19937& random) {
    RandomConnection run;
    const std::size_t steps = random() % 40;
    for (std::size_t step = 0; step < steps; ++step) {
      run.Step();
    }
    run.Finish(static_cast<End>(random() % 6));
    for (std::size_t step = random() % 8; step != 0; --step) {
      if (run.socket.network.client) {
        break;
      }
      run.PageSays();
      base::SequencedTaskRunner::RunPosted(random() % 12);
    }
    const std::string bytes = run.PageGot();
    run.socket.page.Leave();
    SettleSockets();

    const auto closed = ClosedOf(run.socket.record);
    const auto read = ReadSocket(run.socket.record);
    const auto same = [](const std::vector<ReadBack::Message>& log,
                         const std::vector<std::string>& messages) {
      return std::equal(log.begin(), log.end(), messages.begin(), messages.end(),
                        [](const ReadBack::Message& entry, const std::string& message) {
                          return entry.whole && entry.bytes == message;
                        });
    };
    Check(closed.sent.lost + closed.received.lost == 0 && same(read.messages[0], run.sent),
          "The log has every message of the page");
    auto received = read.messages[1];
    if (run.end == End::kPageLeaves) {
      std::string log;
      for (const auto& message : received) {
        log += message.bytes;
      }
      Check(run.Joined(run.received).starts_with(log) && log.starts_with(bytes),
            "The log has what the page got before it left");
      return;
    }
    if (!run.cut.empty()) {
      Check(!received.back().whole && received.back().bytes == run.cut, "The cut message is cut");
      received.pop_back();
    }
    Check(same(received, run.received), "The log has every message the network sent");
    Check(run.end == End::kPageCloses || run.PageGotAll(bytes), "and so has the page");
    Check(closed.closer == (run.end == End::kClean        ? 2
                            : run.end == End::kPageCloses ? 1
                                                          : 3),
          "The log says who ended it");
  });
  StopRelay();
}

// With the network service that waits for the page (ModelNetwork). Whatever
// comes before what, a page that reads on at some time gets every message the
// server sent before its close, and then the close.
void RelayWaitsInAnyOrder(const std::uint32_t seeds) {
  ForEachSeed(seeds, [](std::mt19937& random) {
    ConfigureRelay();
    ModelSocket socket;
    socket.Open();
    socket.page.ReadsOn();
    socket.page.socket->StartReceiving();
    std::vector<std::string> said, sent;
    for (std::size_t steps = random() % 40; steps != 0; --steps) {
      const std::string text = RandomConnection::Text();
      switch (random() % 5) {
        case 0:
          said.push_back(text);
          socket.network.ServerSays(text);
          break;
        case 1:
          sent.push_back(text);
          socket.page.Send(text);
          break;
        case 2:
          socket.page.stopped ? socket.page.GoOn() : socket.page.Stop();
          break;
        default:
          base::SequencedTaskRunner::RunPosted(random() % 12);
      }
    }
    const bool page_closes = random() % 2 != 0;
    if (page_closes) {
      socket.page.Close(4001, "mine");
    } else {
      socket.network.ServerCloses(1000, "theirs");
    }
    base::SequencedTaskRunner::RunPosted(random() % 12);
    if (socket.page.stopped) {
      socket.page.GoOn();
    }
    SettleSockets();
    Check(socket.page.told.back() == (page_closes ? "clean 4001 mine" : "clean 1000 theirs"),
          "The connection ends as the server or the page wanted");
    // The last bytes may be in the page's pipe when it learns of the end.
    std::string bytes = RandomConnection::Joined(socket.page.got) + socket.page.part;
    for (std::string more = socket.page.Read(); !more.empty(); more = socket.page.Read()) {
      bytes += more;
    }
    Check(std::equal(socket.page.got.begin(), socket.page.got.end(), said.begin()) &&
              (page_closes || bytes == RandomConnection::Joined(said)),
          "A page that reads on has every message before the server's close");
    // The page may have announced a message whose last bytes had no room yet,
    // and not have come to the next.
    WaitSeconds(5);
    const auto read = ReadSocket(socket.record);
    const auto closed = ClosedOf(socket.record);
    Check(closed.closer == (page_closes ? 1 : 2) &&
              (page_closes ? closed.sent.messages == sent.size()
                           : closed.sent.messages <= sent.size()) &&
              closed.sent.lost + closed.received.lost == 0 &&
              std::equal(socket.page.got.begin(), socket.page.got.end(), read.messages[1].begin(),
                         [](const std::string& got, const auto& log) { return got == log.bytes; }),
          "and so has the log");
  });
  StopRelay();
}

// The same with a capture that stops at any point.
void RelayStopsInAnyOrder(const std::uint32_t seeds) {
  ForEachSeed(seeds, [](std::mt19937& random) {
    ConfigureRelay();
    RandomConnection run;
    const std::size_t steps = random() % 60;
    const std::size_t end = random() % 60;
    for (std::size_t step = 0; step < steps; ++step) {
      if (step == end) {
        run.Finish(static_cast<RandomConnection::End>(random() % 4));
      }
      run.Step();
    }
    const std::size_t got = run.socket.page.got.size();
    const bool told = run.PageWasTold();
    reb::StopNativeWebSocketRelay();
    StopSockets();
    const auto closed = ClosedOf(run.socket.record);
    const auto read = ReadSocket(run.socket.record);
    const auto& received = read.messages[1];
    const auto whole = static_cast<std::uint64_t>(std::count_if(
        received.begin(), received.end(), [](const auto& message) { return message.whole; }));
    Check(
        got <= whole + closed.received.lost && closed.received.messages <= run.received.size() + 1,
        "What the page got is in the log or counted as lost");
    Check(whole + closed.received.lost + 1 >= closed.received.messages &&
              whole + closed.received.lost <= closed.received.messages,
          "and only a message that was still coming is neither");
    Check(!told || closed.closer != 6, "A connection whose page knows its end is not still open");
    if (run.socket.network.client) {
      run.Finish(RandomConnection::End::kLost);
    }
    Check(run.PageGotAll(run.PageGot()), "The page gets everything without the recorder too");
    run.socket.page.Leave();
    SettleSockets();
  });
  LetRelaysGo();
}

void WebSocketRelayRandom() {
  RelayInAnyOrder(1500);
  RelayWaitsInAnyOrder(1000);
  RelayStopsInAnyOrder(1000);
  std::cout << "PASS WebSocket relay in any order: 1,500 connections, 1,000 with a page that "
               "is waited for, and 1,000 cut by the capture's end\n";
}
