// Connections with what a real one meets: tasks, bytes and closings of different
// pipes in any order (mojo::TestPipeOrder::random), a page that stops and goes
// on, a recorder that is full at times, and either side that ends it at any
// point. Each seed is one connection, and a seed that fails fails again.
struct RandomConnection {
  enum class End { kClean, kLost, kCut, kFails, kCrash, kPageLeaves };

  FollowedSocket socket;
  // The network's messages and the page's, in order, and what came of one the
  // end cut.
  std::vector<std::string> received, sent;
  std::string cut;
  // Every byte that went to the server.
  std::string went_out;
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
    if (Below(4) != 0) {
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
      socket.network.Frame(text.substr(0, first), false, SocketType::BINARY);
    }
    socket.network.Frame(text.substr(first), true,
                         first == 0 ? SocketType::TEXT : SocketType::CONTINUATION);
    received.push_back(text);
  }
  void PageSays() {
    const std::string text = Text();
    // Once the network service closed its pipe the rest stays in the page.
    if (socket.page.socket && socket.page.writable->pipe()->consumer_open &&
        socket.page.writable->pipe()->Room() >= text.size()) {
      socket.page.Say(text);
      sent.push_back(text);
    }
  }
  void Fill() { held = held.is_valid() ? reb::NativeArtifactReservation() : FillRecorder(); }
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
        went_out += socket.network.from_page ? socket.network.Read() : std::string();
        return;
      default:
        base::SequencedTaskRunner::RunPosted(Below(12));
    }
  }
  void Finish(const End how) {
    end = how;
    switch (how) {
      case End::kClean:
        socket.network.AnswerServersClose();
        return socket.network.Drop(true, 1000);
      case End::kLost:
        return socket.network.Drop(false, 1006);
      case End::kCut:
        cut = std::string(std::min(Below(300), socket.network.to_page->pipe()->Room()), 'C');
        socket.network.Frame(cut, false, SocketType::TEXT);
        return socket.network.Drop(false, 1006);
      case End::kFails:
        return socket.network.Fail("Invalid frame header", net::OK);
      case End::kCrash:
        return socket.network.Crash();
      case End::kPageLeaves:
        return socket.page.Leave();
    }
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

// `log` is the messages one side said up to some point. The last may miss its
// end when `cut`.
bool IsBeginningOf(const std::vector<ReadBack::Message>& log,
                   const std::vector<std::string>& messages,
                   const bool cut) {
  for (std::size_t index = 0; index < log.size(); ++index) {
    const bool last = index + 1 == log.size();
    if (index >= messages.size() ||
        !(log[index].whole ? log[index].bytes == messages[index]
                           : cut && last && messages[index].starts_with(log[index].bytes))) {
      return false;
    }
  }
  return true;
}

void ConnectionsInAnyOrder(const std::uint32_t seeds) {
  using End = RandomConnection::End;
  ConfigureConnections();
  std::size_t left_over = 0;
  ForEachSeed(seeds, [&left_over](std::mt19937& random) {
    RandomConnection run;
    const std::size_t steps = random() % 40;
    for (std::size_t step = 0; step < steps; ++step) {
      run.Step();
    }
    run.Finish(static_cast<End>(random() % 6));
    for (std::size_t step = random() % 8; step != 0; --step) {
      run.PageSays();
      base::SequencedTaskRunner::RunPosted(random() % 12);
    }
    run.held = {};
    if (run.socket.page.stopped) {
      run.socket.page.GoOn();
    }
    SettleSockets();
    const auto closed = ClosedOf(run.socket.record);
    const auto read = ReadSocket(run.socket.record);
    auto received = read.messages[1];
    if (run.end == End::kCut && !run.cut.empty()) {
      Check(!received.back().whole && received.back().bytes == run.cut, "The cut message is cut");
      received.pop_back();
    }
    Check(received.size() == run.received.size() && IsBeginningOf(received, run.received, false),
          "The log has every message the network service read");
    Check(run.socket.page.got.size() <= received.size() &&
              std::equal(run.socket.page.got.begin(), run.socket.page.got.end(),
                         run.received.begin()),
          "and the page no other");
    std::string logged;
    for (const auto& message : read.messages[0]) {
      logged += message.bytes;
    }
    Check(IsBeginningOf(read.messages[0], run.sent, true) && logged.starts_with(run.went_out) &&
              closed.sent.wire_bytes == run.went_out.size(),
          "Everything that went out is in the log, and told apart from what did not");
    left_over += logged.size() - run.went_out.size();
    Check(closed.sent.lost + closed.received.lost == 0 &&
              ((closed.flags & 0x10) == 0 || logged == run.went_out),
          "Nothing is lost, and the record says whether all of it was on the wire");
    Check(closed.closer == (run.end == End::kClean        ? 2
                            : run.end == End::kPageLeaves ? 4
                                                          : 3),
          "The log says who ended it");
  });
  Check(left_over > 1'000'000, "Connections end with something left to send");
  StopConnections();
}

// With the network service that waits for the page and the recorder
// (ModelNetwork). Whatever comes before what, a page that reads on at some time
// gets every message the server sent before its close, and then the close.
void ConnectionsWaitInAnyOrder(const std::uint32_t seeds) {
  ForEachSeed(seeds, [](std::mt19937& random) {
    ConfigureConnections();
    ModelSocket socket;
    socket.Open();
    socket.page.ReadsOn();
    socket.page.socket->StartReceiving();
    std::vector<std::string> said, sent;
    reb::NativeArtifactReservation held;
    for (std::size_t steps = random() % 40; steps != 0; --steps) {
      const std::string text = RandomConnection::Text();
      switch (random() % 6) {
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
        case 3:
          held = held.is_valid() ? reb::NativeArtifactReservation() : FillRecorder();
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
    held = {};
    if (socket.page.stopped) {
      socket.page.GoOn();
    }
    SettleSockets();
    const bool all_left = socket.page.buffered_amount == 0;
    Check(all_left || !page_closes, "A page that closes does so behind what it sent");
    Check(socket.page.told.back() == (page_closes ? "clean 4001 mine"
                                      : all_left  ? "clean 1000 theirs"
                                                  : "lost 1000 theirs"),
          "The connection ends as the server or the page wanted");
    // The last bytes may be in the page's pipe when it learns of the end.
    std::string bytes = RandomConnection::Joined(socket.page.got) + socket.page.part;
    for (std::string more = socket.page.Read(); !more.empty(); more = socket.page.Read()) {
      bytes += more;
    }
    Check(std::equal(socket.page.got.begin(), socket.page.got.end(), said.begin()) &&
              (page_closes || bytes == RandomConnection::Joined(said)),
          "A page that reads on has every message before the server's close");
    const auto read = ReadSocket(socket.record);
    const auto closed = ClosedOf(socket.record);
    Check(closed.closer == (page_closes ? 1 : 2) && ((closed.flags & 2) != 0) == all_left &&
              closed.sent.lost + closed.received.lost == 0 &&
              IsBeginningOf(read.messages[0], sent, !page_closes) &&
              (!page_closes || read.messages[0].size() == sent.size()) &&
              closed.sent.wire_bytes == socket.network.server_bytes.size() &&
              std::equal(socket.page.got.begin(), socket.page.got.end(), read.messages[1].begin(),
                         [](const std::string& got, const auto& log) { return got == log.bytes; }),
          "and so has the log, with the end the page was told of");
  });
  StopConnections();
}

// The same with a capture that stops at any point.
void ConnectionsStopInAnyOrder(const std::uint32_t seeds) {
  ForEachSeed(seeds, [](std::mt19937& random) {
    ConfigureConnections();
    RandomConnection run;
    const std::size_t steps = random() % 60;
    const std::size_t end = random() % 60;
    for (std::size_t step = 0; step < steps; ++step) {
      if (step == end) {
        run.Finish(static_cast<RandomConnection::End>(random() % 5));
      }
      run.Step();
    }
    StopConnections();
    const auto closed = ClosedOf(run.socket.record);
    const auto read = ReadSocket(run.socket.record);
    for (const int way : {0, 1}) {
      const auto& counts = way == 0 ? closed.sent : closed.received;
      const auto& log = read.messages[way];
      const auto whole = static_cast<std::uint64_t>(
          std::count_if(log.begin(), log.end(), [](const auto& message) { return message.whole; }));
      // The recorder does not know of a message that was on its way to it.
      Check(counts.messages <= (way == 0 ? run.sent : run.received).size() + 1 &&
                whole + counts.lost + 1 >= counts.messages &&
                whole + counts.lost <= counts.messages,
            "What the recorder had is in the log or counted as lost, but for a last part");
    }
    if (run.socket.network.client) {
      run.Finish(RandomConnection::End::kLost);
    }
    run.held = {};
    run.socket.page.Leave();
    SettleSockets();
  });
  LetConnectionsGo();
}

void WebSocketConnectionsRandom() {
  ConnectionsInAnyOrder(1500);
  ConnectionsWaitInAnyOrder(1000);
  ConnectionsStopInAnyOrder(1000);
  std::cout << "PASS WebSocket connections in any order: 1,500 connections, 1,000 with a page "
               "that is waited for, and 1,000 cut by the capture's end\n";
}
