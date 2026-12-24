// A recorded page has to behave like one that is not, and its log has to say what
// it did. Each scenario is played twice against the network service and server of
// websocket_network_model.h: without a session, and followed by the browser. What
// the script could see and what the server got have to be the same at every step.

// What Blink does for a script that sends and closes.
struct ScriptedPage final : SocketPage {
  std::size_t buffered_amount = 0;

  void Send(const std::string& text) {
    if (closed_ || !socket) {
      return;
    }
    buffered_amount += text.size();
    waiting_.push_back({text, false});
    Flush();
  }
  void Close(const std::uint16_t code, const std::string& reason) {
    if (closed_ || !socket) {
      return;
    }
    closed_.emplace(code, reason);
    closes = true;
    Flush();
  }
  // WebSocketChannelImpl::ProcessSendQueue().
  void Flush() {
    if (blocked_) {
      return;
    }
    while (!waiting_.empty()) {
      auto& [text, announced] = waiting_.front();
      if (!std::exchange(announced, true)) {
        socket->SendMessage(SocketType::TEXT, text.size());
      }
      std::span<std::uint8_t> room;
      while (!text.empty() && writable->BeginWriteData(text.size(), 0, room) == MOJO_RESULT_OK) {
        const std::size_t size = std::min(room.size(), text.size());
        writable->WriteAllData(BytesOfText(text).first(size));
        text.erase(0, size);
        buffered_amount -= size;
      }
      if (!text.empty()) {
        blocked_ = true;
        if (!room_) {
          room_.emplace(FROM_HERE, mojo::SimpleWatcher::ArmingPolicy::MANUAL,
                        base::SequencedTaskRunner::GetCurrentDefault());
          room_->Watch(writable.get(), MOJO_HANDLE_SIGNAL_WRITABLE,
                       MOJO_TRIGGER_CONDITION_SIGNALS_SATISFIED,
                       [this](MojoResult, const mojo::HandleSignalsState&) {
                         blocked_ = false;
                         if (socket && !stopped) {
                           Flush();
                         }
                       });
        }
        room_->ArmOrNotify();
        return;
      }
      waiting_.pop_front();
    }
    if (closed_ && !std::exchange(close_sent_, true)) {
      socket->StartClosingHandshake(closed_->first, closed_->second);
    }
  }

  void OnDropChannel(bool whole, std::uint16_t code, const std::string& reason) override {
    holds_back = buffered_amount != 0;
    SocketPage::OnDropChannel(whole, code, reason);
  }

  void GoOn() {
    SocketPage::GoOn();
    if (socket) {
      Flush();
    }
  }

 private:
  std::deque<std::pair<std::string, bool>> waiting_;
  std::optional<mojo::SimpleWatcher> room_;
  bool blocked_ = false;
  std::optional<std::pair<std::uint16_t, std::string>> closed_;
  bool close_sent_ = false;
};
using ModelSocket = SocketBetween<ScriptedPage, ModelNetwork>;

struct SocketPlay {
  // What a script does at a time, in milliseconds since the connection opened.
  struct Act {
    int at;
    std::function<void(ModelSocket&)> act;
  };
  std::string name;
  std::vector<Act> acts;
};

struct SocketPlayed {
  // What the script and the server could tell, by time.
  std::vector<std::string> seen;
  std::unique_ptr<ModelSocket> socket;
};

SocketPlayed PlaySocket(const SocketPlay& play, const SocketWay way) {
  SocketPlayed played{.seen = {}, .socket = std::make_unique<ModelSocket>(way)};
  ModelSocket& socket = *played.socket;
  Check(socket.followed == (way == SocketWay::kFollowed), "A session follows a connection");
  socket.Open();
  std::vector<std::size_t> told(3);
  const auto look = [&](const int now) {
    SettleSockets();
    const std::string at = std::to_string(now) + ": ";
    if (const std::size_t got = socket.page.got.size(); got != told[0]) {
      told[0] = got;
      played.seen.push_back(at + "got " + std::to_string(got));
    }
    if (socket.page.buffered_amount != told[1]) {
      told[1] = socket.page.buffered_amount;
      played.seen.push_back(at + "buffered " + std::to_string(told[1]));
    }
    for (const std::string& line : std::exchange(socket.page.told, {})) {
      // A script is not told of the parts of a message.
      if (!line.starts_with("data") && !line.starts_with("open")) {
        played.seen.push_back(at + line);
      }
    }
    for (; told[2] < socket.network.server_got.size(); ++told[2]) {
      played.seen.push_back(at + "server got " + socket.network.server_got[told[2]]);
    }
  };
  int now = 0;
  for (const SocketPlay::Act& act : play.acts) {
    while (now < act.at) {
      const int step = std::min(act.at - now, 500);
      now += step;
      AdvanceSockets(static_cast<std::uint64_t>(step) * 1'000'000);
      look(now);
    }
    act.act(socket);
    // Sending and closing are seen at once.
    if (socket.page.buffered_amount != told[1]) {
      told[1] = socket.page.buffered_amount;
      played.seen.push_back(std::to_string(now) + ": at once buffered " + std::to_string(told[1]));
    }
    look(now);
  }
  // The longest timer of the network service, and then some.
  for (const int step : {1'000, 1'000, 1'000, 60'000}) {
    now += step;
    AdvanceSockets(static_cast<std::uint64_t>(step) * 1'000'000);
    look(now);
  }
  return played;
}

std::size_t things_seen = 0;

// The log against what passed: every byte the network service read, whatever the
// page took of it, the page's bytes in the order the server got them with the
// count of those that went out, and the end as the page was told of it.
void LogHasWhatPassed(const std::string& name, const SocketPlayed& played) {
  const ModelSocket& socket = *played.socket;
  const auto closed = ClosedOf(socket.record);
  const auto read = ReadSocket(socket.record);
  std::string bytes[2];
  for (const int way : {0, 1}) {
    for (const auto& message : read.messages[way]) {
      bytes[way] += message.bytes;
    }
  }
  const std::string& server = socket.network.server_bytes;
  const bool sent = bytes[0].starts_with(server) &&
                    (closed.sent.wire_bytes == server.size() ||
                     // What waits for a server that takes no more was given out.
                     (closed.sent.wire_bytes > server.size() && !socket.network.WroteAll()));
  const auto told = [&played](const std::string_view what) {
    return std::any_of(played.seen.begin(), played.seen.end(), [what](const std::string& line) {
      return line.find(what) != std::string::npos;
    });
  };
  const bool clean = (closed.flags & 2) != 0;
  if (closed.sent.lost + closed.received.lost != 0 || bytes[1] != socket.network.heard || !sent ||
      (clean ? told(": lost ") : told(": clean "))) {
    throw std::runtime_error("The log is not what passed: " + name);
  }
}

// Plays it both ways. Returns the recorded one, whose log has all it had.
SocketPlayed PlaysTheSame(const SocketPlay& play) {
  // The clock starts again, so that no session is over before its connection.
  ConfigureConnections();
  const SocketPlayed direct = PlaySocket(play, SocketWay::kDirect);
  ConfigureConnections();
  SocketPlayed followed = PlaySocket(play, SocketWay::kFollowed);
  if (direct.seen != followed.seen || direct.socket->page.got != followed.socket->page.got) {
    std::string text = "A recorded page is told something else: " + play.name + "\nwithout:";
    for (const std::string& line : direct.seen) {
      text += "\n  " + line;
    }
    text += "\nrecorded:";
    for (const std::string& line : followed.seen) {
      text += "\n  " + line;
    }
    throw std::runtime_error(text);
  }
  things_seen += direct.seen.size();
  StopConnections();
  LogHasWhatPassed(play.name, followed);
  return followed;
}

using SocketAct = std::function<void(ModelSocket&)>;

SocketAct ServerSaysAll(const std::vector<std::size_t>& sizes) {
  return [sizes](ModelSocket& socket) {
    char fill = 'a';
    for (const std::size_t size : sizes) {
      socket.network.ServerSays(std::string(size, fill));
      fill = fill == 'z' ? 'a' : static_cast<char>(fill + 1);
    }
  };
}
// A script that takes `most` messages, from the start.
SocketAct Reads(const std::size_t most) {
  return [most](ModelSocket& socket) {
    socket.page.takes = most;
    socket.page.ReadsOn();
    socket.page.socket->StartReceiving();
  };
}
SocketAct Takes(const std::size_t more) {
  return [more](ModelSocket& socket) {
    socket.page.takes = more == SIZE_MAX ? SIZE_MAX : socket.page.takes + more;
    socket.page.Consume();
  };
}

// What a page does that is behind with reading.
std::vector<SocketPlay> SlowPages(const std::size_t messages) {
  const SocketAct stops = [](ModelSocket& socket) { socket.page.Stop(); };
  const SocketAct goes_on = [](ModelSocket& socket) { socket.page.GoOn(); };
  const SocketAct closes = [](ModelSocket& socket) { socket.page.Close(4001, "too late"); };
  const SocketAct leaves = [](ModelSocket& socket) { socket.page.Leave(); };
  return {
      {"a stream nobody reads", {{0, Reads(0)}, {400, closes}}},
      {"a stream of which one message is read", {{0, Reads(1)}, {400, closes}}},
      {"a stream read late", {{0, Reads(0)}, {3000, Takes(SIZE_MAX)}}},
      {"a stream read one at a time",
       {{0, Reads(1)}, {200, Takes(1)}, {400, Takes(1)}, {600, Takes(SIZE_MAX)}}},
      {"a busy page that closes",
       {{0, stops}, {0, Reads(SIZE_MAX)}, {400, closes}, {400, goes_on}}},
      {"a busy page that reads on", {{0, stops}, {0, Reads(SIZE_MAX)}, {3000, goes_on}}},
      {"a page that closes at half of them",
       {{0, stops},
        {0, Reads(messages / 2)},
        {300, goes_on},
        {300, closes},
        {300, Takes(SIZE_MAX)}}},
      {"a page that leaves", {{0, Reads(0)}, {400, leaves}}},
  };
}

void PlaysWithSlowPages(const std::string& name,
                        const std::vector<std::size_t>& sizes,
                        const std::vector<SocketPlay::Act>& server) {
  std::size_t bytes = 0;
  for (const std::size_t size : sizes) {
    bytes += size;
  }
  for (SocketPlay& play : SlowPages(sizes.size())) {
    play.name = std::to_string(sizes.size()) + " messages, " + std::to_string(bytes) + " bytes, " +
                name + ", " + play.name;
    play.acts.insert(play.acts.begin(), {0, ServerSaysAll(sizes)});
    play.acts.insert(play.acts.end(), server.begin(), server.end());
    std::stable_sort(play.acts.begin(), play.acts.end(),
                     [](const auto& left, const auto& right) { return left.at < right.at; });
    PlaysTheSame(play);
  }
}

// How much a page left unread, around what one pipe holds and what two do.
void EqualBehindUnread() {
  using End = ModelNetwork::End;
  const SocketAct closes = [](ModelSocket& socket) { socket.network.ServerCloses(1000, "over"); };
  const auto ends = [](const End end) {
    return [end](ModelSocket& socket) { socket.network.ServerEnds(end); };
  };
  // Found by a write of the page, or of the answer to a close.
  const SocketAct is_lost = [](ModelSocket& socket) { socket.network.lost = true; };
  const SocketAct says = [](ModelSocket& socket) { socket.page.Send("still there?"); };
  std::vector<std::vector<std::size_t>> unread;
  for (const std::size_t count : {6U, 7U, 10U, 13U, 14U, 19U, 20U, 40U}) {
    unread.emplace_back(count, 20'000);
  }
  // Two pipes to the last byte, as the live check of the browser sends them.
  unread.emplace_back(40, 6'550);
  for (const std::size_t pipes : {1U, 2U}) {
    for (const std::size_t over : {0U, 1U, 5U, 10U, 11U, 20U}) {
      unread.push_back({pipes * kSocketPipe + over - 10});
      unread.push_back({100, pipes * kSocketPipe + over - 110});
    }
  }
  for (const auto& sizes : unread) {
    PlaysWithSlowPages("the server closes", sizes, {{0, closes}});
    PlaysWithSlowPages("the connection is lost", sizes, {{0, ends(End::kReset)}});
    PlaysWithSlowPages("a write finds the loss", sizes, {{200, is_lost}, {200, says}});
  }
  for (const std::size_t count : {6U, 10U, 20U}) {
    const std::vector<std::size_t> sizes(count, 20'000);
    PlaysWithSlowPages("the server says no more", sizes, {});
    PlaysWithSlowPages("the server closes late", sizes, {{350, closes}});
    PlaysWithSlowPages("the server just ends it", sizes, {{0, ends(End::kClosed)}});
    PlaysWithSlowPages("the answer to a close finds the loss", sizes, {{0, closes}, {0, is_lost}});
    PlaysWithSlowPages("a server that does not answer", sizes,
                       {{0, [](ModelSocket& socket) { socket.network.server_answers = false; }}});
    PlaysWithSlowPages("the network service stops", sizes,
                       {{350, [](ModelSocket& socket) { socket.network.Crash(); }}});
  }
}

// What a page can tell of what it sends: `bufferedAmount`, and what the server
// is sent, in which parts.
void EqualSending() {
  const SocketAct slow = [](ModelSocket& socket) { socket.network.server_room = 0; };
  const auto sends = [](const std::vector<std::size_t>& sizes) {
    return [sizes](ModelSocket& socket) {
      for (const std::size_t size : sizes) {
        socket.page.Send(std::string(size, 's'));
      }
    };
  };
  const auto takes = [](const std::size_t size) {
    return [size](ModelSocket& socket) { socket.network.ServerTakes(size); };
  };
  const SocketAct closes = [](ModelSocket& socket) { socket.page.Close(1000, "done"); };
  std::vector<std::vector<std::size_t>> all{{10},
                                            {0, 10, 0},
                                            {65'536},
                                            {65'537},
                                            {kSocketPipe - 1},
                                            {kSocketPipe},
                                            {kSocketPipe + 1},
                                            {2 * kSocketPipe - 1},
                                            {2 * kSocketPipe},
                                            {2 * kSocketPipe + 1},
                                            {500'000},
                                            {100'000, 100'000, 100'000},
                                            {65'000, 65'000, 65'000, 65'000, 10}};
  all.emplace_back(20, 20'000);
  all.emplace_back(500, 700);
  for (const auto& sizes : all) {
    const std::string name = std::to_string(sizes.size()) + " messages from " +
                             std::to_string(sizes.front()) + " bytes, ";
    const std::vector<SocketPlay::Act> acts{{0, Reads(SIZE_MAX)}, {100, sends(sizes)}};
    const auto play = [&](const std::string& how, const std::vector<SocketPlay::Act>& more) {
      SocketPlay played{.name = name + how, .acts = acts};
      played.acts.insert(played.acts.end(), more.begin(), more.end());
      std::stable_sort(played.acts.begin(), played.acts.end(),
                       [](const auto& left, const auto& right) { return left.at < right.at; });
      PlaysTheSame(played);
    };
    play("sent and closed", {{100, closes}});
    play("sent twice", {{200, sends(sizes)}, {300, closes}});
    play("to a slow server", {{0, slow},
                              {200, takes(1)},
                              {300, takes(kSocketPipe)},
                              {400, closes},
                              {500, takes(kSocketPipe)},
                              {600, takes(200'000)},
                              {700, takes(10'000'000)}});
    play("to a server that takes nothing", {{0, slow}, {200, sends(sizes)}, {300, closes}});
    play("lost while they wait", {{0, slow}, {200, [](ModelSocket& socket) {
                                                socket.network.lost = true;
                                                socket.network.ServerTakes(1);
                                              }}});
    play("and the page leaves",
         {{0, slow}, {200, [](ModelSocket& socket) { socket.page.Leave(); }}});
  }
}

// Anything after anything. A seed that fails fails again.
void EqualAtRandom(const std::uint32_t seeds) {
  for (std::uint32_t seed = 0; seed < seeds; ++seed) {
    std::mt19937 random(seed);
    const auto below = [&random](const std::size_t limit) { return random() % limit; };
    const auto size = [&below] {
      constexpr std::size_t kSizes[] = {
          0, 1, 200, 20'000, 65'536, 70'000, kSocketPipe, kSocketPipe + 1, 2 * kSocketPipe};
      return kSizes[below(std::size(kSizes))];
    };
    SocketPlay play{.name = "seed " + std::to_string(seed), .acts = {}};
    const std::size_t first = below(4) == 0 ? below(4) : SIZE_MAX;
    play.acts.push_back({0, Reads(first)});
    int now = 0;
    for (std::size_t left = 2 + below(14); left != 0; --left) {
      now += static_cast<int>(below(3) * 100);
      const std::size_t bytes = size();
      const auto add = [&](SocketAct act) { play.acts.push_back({now, std::move(act)}); };
      // A script that is stopped does nothing.
      const auto script = [&](SocketAct act) {
        add([act = std::move(act)](ModelSocket& socket) {
          if (!socket.page.stopped) {
            act(socket);
          }
        });
      };
      switch (below(18)) {
        default:
          add(ServerSaysAll(std::vector<std::size_t>(1 + below(4), bytes)));
          break;
        case 5:
        case 6:
        case 7:
          script([bytes](ModelSocket& socket) { socket.page.Send(std::string(bytes, 's')); });
          break;
        case 8:
          script(Takes(1 + below(3)));
          break;
        case 9:
        case 10:
          add([](ModelSocket& socket) {
            socket.page.stopped ? socket.page.GoOn() : socket.page.Stop();
          });
          break;
        case 11:
          script([](ModelSocket& socket) { socket.page.Close(4001, "random"); });
          break;
        case 12:
          add([](ModelSocket& socket) { socket.network.server_room = 0; });
          break;
        case 13:
          add([bytes](ModelSocket& socket) { socket.network.ServerTakes(bytes); });
          break;
        case 14:
          add([](ModelSocket& socket) { socket.network.ServerCloses(1000, "over"); });
          break;
        case 15:
          add([](ModelSocket& socket) { socket.network.lost = true; });
          break;
        case 16:
          add([clean = below(2) == 0](ModelSocket& socket) {
            socket.network.ServerEnds(clean ? ModelNetwork::End::kClosed
                                            : ModelNetwork::End::kReset);
          });
          break;
        case 17:
          script([](ModelSocket& socket) { socket.page.Leave(); });
          break;
      }
    }
    PlaysTheSame(play);
  }
}

// Who closed is whose close went out first, and the log has both in the order
// the browser saw them.
void EqualWhoClosed() {
  struct Ended {
    std::string name;
    std::vector<SocketPlay::Act> acts;
    std::uint8_t closer;
    std::vector<std::uint8_t> kinds;
  };
  const SocketAct closes = [](ModelSocket& socket) { socket.page.Close(4001, "mine"); };
  const SocketAct server = [](ModelSocket& socket) {
    socket.network.server_answers = false;
    socket.network.ServerCloses(1000, "theirs");
  };
  const auto says = [](const std::size_t count) {
    return ServerSaysAll(std::vector<std::size_t>(count, 20'000));
  };
  constexpr std::uint8_t kPageClose = 3, kServerClose = 4, kDropped = 5;
  const std::vector<Ended> cases{
      {"the page closes", {{0, Reads(0)}, {0, says(6)}, {400, closes}}, 1, {kPageClose, kDropped}},
      {"the server closes, then the page",
       {{0, Reads(0)}, {0, says(6)}, {100, server}, {400, closes}},
       2,
       {kServerClose, kPageClose, kDropped}},
      {"the server's close waits behind unread data",
       {{0, says(10)}, {0, server}, {0, Reads(0)}, {400, closes}},
       2,
       {kPageClose, kServerClose, kDropped}},
      {"the page's close waits behind what it sent",
       {{0, Reads(0)},
        {0, [](ModelSocket& socket) { socket.network.server_room = 0; }},
        {100, [](ModelSocket& socket) { socket.page.Send(std::string(200'000, 's')); }},
        {200, closes},
        {300, server},
        {400, [](ModelSocket& socket) { socket.network.ServerTakes(SIZE_MAX); }}},
       2,
       {kServerClose, kPageClose, kDropped}},
  };
  for (const Ended& one : cases) {
    const SocketPlayed recorded = PlaysTheSame({.name = one.name, .acts = one.acts});
    const auto read = ReadSocket(recorded.socket->record);
    std::vector<std::uint8_t> kinds;
    for (const auto& event : read.events) {
      kinds.push_back(event.kind);
    }
    if (ClosedOf(recorded.socket->record).closer != one.closer || kinds != one.kinds) {
      throw std::runtime_error("The log has something else when " + one.name);
    }
  }
}

void WebSocketEqual() {
  events.clear();
  EqualWhoClosed();
  EqualBehindUnread();
  EqualSending();
  EqualAtRandom(500);
  Check(things_seen > 5'000, "Pages and servers see something");
  LetConnectionsGo();
  std::cout
      << "PASS WebSocket connections: a recorded page sees and does the same as one without a "
         "session: who closed, behind unread data, sending to a slow server, 500 random "
         "connections\n";
}
