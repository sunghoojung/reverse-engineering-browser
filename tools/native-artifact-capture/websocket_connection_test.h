// What the recorder has of a connection (browser/native_websocket_connection.cc),
// with a page and a network service that do what each test says
// (websocket_harness.h).
void ConnectionFromEndToEnd() {
  ConfigureConnections();
  FollowedSocket socket;
  socket.Open("permessage-deflate;\tclient_max_window_bits=15");
  Check(socket.page.readable->pipe() == socket.network.to_page->pipe() &&
            socket.page.writable->pipe() == socket.network.from_page->pipe(),
        "The page and the network service have the pipes they have without a session");
  socket.page.socket->StartReceiving();
  socket.page.Say("hello");
  socket.network.Say("hi");
  socket.network.Frame("abc", false, SocketType::BINARY);
  socket.network.Frame("de", true, SocketType::CONTINUATION);
  socket.network.observer->OnMessageWireSizes(false, {4, 7});
  SettleSockets();
  socket.page.socket->StartClosingHandshake(1000, "done");
  SettleSockets();
  Check(socket.network.asked == std::vector<std::string>({"start", "send 1 5", "close 1000 4"}) &&
            socket.network.Read() == "hello" && socket.page.Read() == "hiabcde",
        "Each side has what the other said");
  socket.network.observer->OnMessageWireSizes(true, {6});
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
  Check(read.events.size() == 2 && read.events[0].kind == 3 && read.texts[0] == "done" &&
            read.events[1].kind == 5,
        "with the close behind the message it was sent behind");
  socket.Row(NativeProbeType::kRequestCompleted);
  socket.Row(NativeProbeType::kWebSocketOpened);

  FollowedSocket refused;
  refused.network.Answer(403);
  refused.network.Fail("Unexpected response code: 403", net::ERR_FAILED, 403);
  SettleSockets();
  Check(refused.page.told ==
            std::vector<std::string>({"failure -2 Unexpected response code: 403", "refused"}),
        "The page learns why it was refused");
  Check(ClosedOf(refused.record).closer == 3 && ClosedOf(refused.record).status_code == 403,
        "and the record too");

  FollowedSocket broken;
  broken.Open();
  broken.page.Say("before");
  broken.network.Fail("Invalid frame header", net::OK);
  SettleSockets();
  const auto failed = ReadSocket(broken.record);
  Check(broken.page.told.back() == "closed" && ClosedOf(broken.record).closer == 3 &&
            failed.texts.at(0) == "Invalid frame header" &&
            failed.messages[0].at(0).bytes == "before",
        "An open connection that fails has the network's words and what the page said");
  StopConnections();
}

// The log is what passed the connection, whatever the page read of it.
void ConnectionEndsBehindUnread() {
  ConfigureConnections();
  for (const int how : {0, 1, 2}) {
    FollowedSocket socket;
    socket.Open();
    socket.network.Say(std::string(kSocketPipe, 'a'));
    SettleSockets();
    const auto page_leaves = [&socket] {
      socket.page.Leave();
      SettleSockets();
    };
    how == 0 ? socket.network.Drop(false, 1006) : how == 1 ? socket.network.Crash() : page_leaves();
    SettleSockets();
    Check(how == 2 || (socket.page.told.back() == (how == 0 ? "lost 1006 " : "closed") &&
                       socket.page.Read() == std::string(kSocketPipe, 'a')),
          "The page learns of the end at once and has what its pipe took before");
    const auto closed = ClosedOf(socket.record);
    const auto read = ReadSocket(socket.record);
    Check(closed.closer == (how == 2 ? 4 : 3) && read.messages[1].size() == 1 &&
              read.messages[1][0].whole && read.messages[1][0].bytes.size() == kSocketPipe,
          "The recorder has what the page did not read");
  }
  {
    // The page stands in the debugger.
    FollowedSocket socket;
    socket.Open();
    socket.page.ReadsOn();
    socket.page.Stop();
    std::vector<std::string> said;
    for (char fill = '0'; fill <= '5'; ++fill) {
      said.emplace_back(20'000, fill);
      socket.network.Say(said.back());
      SettleSockets();
    }
    socket.network.Drop(false, 1006);
    WaitSeconds(100);
    const auto closed = ClosedOf(socket.record);
    Check(closed.closer == 3 && closed.received.messages == 6 && closed.received.lost == 0 &&
              ReadSocket(socket.record).messages[1].back().bytes == said.back() &&
              socket.page.got.empty(),
          "The record of a lost connection does not wait for a page that is stopped");
    socket.page.GoOn();
    SettleSockets();
    Check(socket.page.got == said && socket.page.told.back() == "lost 1006 ",
          "and that page gets every message, then the end");
  }
  {
    FollowedSocket socket;
    socket.Open();
    socket.network.Say("whole");
    socket.network.Frame("the beg", false, SocketType::TEXT);
    socket.network.Drop(false, 1006);
    SettleSockets();
    const auto read = ReadSocket(socket.record);
    Check(read.messages[1].size() == 2 && read.messages[1][0].whole &&
              read.messages[1][1].bytes == "the beg" && !read.messages[1][1].whole,
          "A message the end cut is there as far as it came");
  }
  StopConnections();
}

// The network service is told when the recorder is done, and only then.
void ConnectionWithFullRecorder() {
  ConfigureConnections();
  FollowedSocket socket;
  socket.Open();
  auto held = FillRecorder();
  const std::string part(60'000, 'r');
  std::size_t said = 0;
  std::size_t sent = 0;
  const auto fill = [&] {
    while (!socket.network.ObserverIsBehind()) {
      socket.network.Say(part);
      ++said;
      SettleSockets();
      Check(socket.page.Read() == part, "The page gets a message before the recorder has it");
      socket.page.Say(part);
      ++sent;
      SettleSockets();
      Check(socket.network.Read() == part, "So does the server");
      SettleSockets();
      Check(said < 100, "A full recorder holds the connection back");
    }
  };
  fill();
  WaitSeconds(100);
  Check(socket.network.ObserverIsBehind() && !socket.Ended(), "It waits as long as it takes");
  held = {};
  SettleSockets();
  Check(!socket.network.asks && !socket.network.ObserverIsBehind(),
        "It goes on when the recorder has room");
  held = FillRecorder();
  fill();
  Check(said > 10, "Every byte counts once");
  socket.network.Drop(true, 1000, "bye");
  SettleSockets();
  Check(socket.page.told.back() == "clean 1000 bye" && !socket.Ended(),
        "The page has its end though the recorder has no room");
  const std::uint64_t ended = static_cast<std::uint64_t>(base::test_now_ns);
  WaitSeconds(100);
  Check(!socket.Ended() && base::SequencedTaskRunner::GetCurrentDefault()->posted.empty(),
        "The record waits for room, and does not ask again and again");
  held = {};
  SettleSockets();
  const auto closed = ClosedOf(socket.record);
  const auto read = ReadSocket(socket.record);
  Check(closed.received.messages == said && closed.sent.messages == sent &&
            closed.received.lost + closed.sent.lost == 0 && read.messages[1].back().bytes == part &&
            read.messages[0].back().bytes == part && (closed.flags & 0x12) == 0x12,
        "and the recorder has everything as soon as there is some");
  Check(read.events.back().kind == 5 && read.events.back().time_ns == ended,
        "with the time at which the connection ended");
  StopConnections();
}

// The capture ends while the recorder has no room for what came already.
void ConnectionHandsOver() {
  for (const bool expires : {false, true}) {
    for (const bool headroom : {true, false}) {
      ConfigureConnections();
      FollowedSocket socket;
      socket.Open();
      FollowedSocket alive;
      alive.Open();
      const std::string part(60'000, 'x');
      const auto say = [&](const int times) {
        for (int time = 0; time < times; ++time) {
          socket.network.Say(part);
          alive.network.Say(part);
          SettleSockets();
          Check(socket.page.Read() == part && alive.page.Read() == part, "The pages have it");
        }
      };
      say(2);
      auto held = FillRecorder(headroom ? reb::NativeArtifactPoolUse::kStream
                                        : reb::NativeArtifactPoolUse::kWhole);
      say(3);
      socket.network.AnswerServersClose();
      socket.network.Drop(true, 1000, "bye");
      SettleSockets();
      Check(socket.page.told.back() == "clean 1000 bye" && !socket.Ended(),
            "The recorder waits for room");
      if (expires) {
        AdvanceSockets(kSocketExpiry - kSocketStart - 1 -
                       (static_cast<std::uint64_t>(base::test_now_ns) - kSocketStart));
      } else {
        StopConnections();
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
            "So does the log of a connection that is still open");
      held = {};
      SettleSockets();
      Check(!alive.network.observer, "The network service is told that nobody listens");
      alive.network.Say("still passed on");
      alive.page.Say("both ways");
      SettleSockets();
      Check(alive.page.Read() == "still passed on" && alive.network.Read() == "both ways",
            "The page's connection goes on");
      StopConnections();
      NativeArtifactSocketClient::Get().transfers.clear();
    }
  }
}

// What had left the page when the connection was over: it is in the log, and
// was never on the wire.
void ConnectionLeftovers() {
  ConfigureConnections();
  const auto sent_of = [](const FollowedSocket& socket) {
    return ReadSocket(socket.record).messages[0];
  };
  for (const std::string text : {"thirteen byte", ""}) {
    for (const bool announced : {false, true}) {
      FollowedSocket socket;
      socket.Open();
      socket.page.Say("out");
      SettleSockets();
      Check(socket.network.Read() == "out", "One message goes out");
      socket.network.Say("in");
      socket.page.Say(text);
      if (announced) {
        // The network service has the call, and did not come to the bytes.
        SettleSockets();
        Check(socket.network.to_send.size() == 1, "It knows of the message");
      }
      socket.network.Drop(false, 1006);
      SettleSockets();
      const auto closed = ClosedOf(socket.record);
      Check(closed.sent.messages == 2 && closed.sent.bytes == 3 + text.size() &&
                closed.sent.wire_bytes == 3 && (closed.flags & 0x10) == 0 &&
                closed.received.wire_bytes == 2 && sent_of(socket).at(1).bytes == text &&
                sent_of(socket)[1].whole,
            "A message the network service did not send is recorded as one");
    }
  }
  {
    // The page sends and goes away at once, which closes one pipe before what it
    // said on the other was heard.
    FollowedSocket socket;
    socket.Open();
    socket.page.Say("bye");
    socket.page.Say(std::string(100'000, 'n'));
    socket.page.socket->StartClosingHandshake(1000, "leaving");
    socket.network.PageLeft(0, {});
    socket.page.Leave(reb::kNativeWebSocketPageCloseReason);
    SettleSockets();
    const auto closed = ClosedOf(socket.record);
    const auto read = ReadSocket(socket.record);
    Check(closed.closer == 4 && closed.sent.messages == 2 && closed.sent.wire_bytes == 0 &&
              read.messages[0].at(1).bytes.size() == 100'000 && read.events.size() == 1 &&
              read.texts[0] == "leaving",
          "The last words of a page that goes away are there, and closed nothing");
  }
  {
    // Its process stops in the middle of a message.
    FollowedSocket socket;
    socket.Open();
    socket.page.Say("whole");
    socket.page.socket->SendMessage(SocketType::BINARY, 10);
    Check(socket.page.writable->WriteAllData(BytesOfText("half")) == MOJO_RESULT_OK, "It writes");
    socket.page.socket->SendMessage(SocketType::TEXT, 0);
    socket.network.PageLeft(0, {});
    socket.page.Leave();
    SettleSockets();
    const auto messages = sent_of(socket);
    Check(messages.size() == 2 && messages[0].whole && messages[1].bytes == "half" &&
              messages[1].opcode == 2 && !messages[1].whole,
          "A message of which a part left the page is there as far as it did");
  }
  {
    // The same when the network service had the calls.
    FollowedSocket socket;
    socket.Open();
    socket.page.socket->SendMessage(SocketType::BINARY, 10);
    Check(socket.page.writable->WriteAllData(BytesOfText("half")) == MOJO_RESULT_OK, "It writes");
    SettleSockets();
    Check(socket.network.Read() == "half", "The half of it goes out");
    Check(socket.page.writable->WriteAllData(BytesOfText("and")) == MOJO_RESULT_OK, "It writes");
    socket.page.Leave();
    SettleSockets();
    const auto messages = sent_of(socket);
    Check(messages.size() == 1 && messages[0].bytes == "halfand" && !messages[0].whole &&
              ClosedOf(socket.record).sent.wire_bytes == 4,
          "and one of which a part went out has both");
  }
  StopConnections();
}

// `clean` is the page's `wasClean`, and the row's end whether the closing
// handshake was whole.
void ConnectionCleanForThePage() {
  ConfigureConnections();
  for (const bool whole : {true, false}) {
    for (const bool holds_back : {true, false}) {
      FollowedSocket socket;
      socket.Open();
      socket.page.holds_back = holds_back;
      socket.network.AnswerServersClose();
      socket.page.Say("too late");
      SettleSockets();
      Check(socket.network.Read() == "too late", "The network service still takes it");
      socket.network.Drop(whole, whole ? 1000 : 1006);
      SettleSockets();
      const bool clean = whole && !holds_back;
      const auto closed = ClosedOf(socket.record);
      const auto read = ReadSocket(socket.record);
      Check(
          socket.page.told.back() == (whole ? clean ? "clean 1000 " : "lost 1000 " : "lost 1006 "),
          "The page is told what Blink makes of it");
      Check(((closed.flags & 2) != 0) == clean && closed.closer == 2 &&
                ((read.events.back().flags & reb::kWebSocketEntryClean) != 0) == clean,
            "The record says the same");
      Check(socket.Row(whole ? NativeProbeType::kRequestCompleted : NativeProbeType::kRequestFailed)
                    .header.error_code == (whole ? 0 : -100),
            "The row's end is about the connection alone");
      Check(closed.sent.messages == 1 && closed.sent.wire_bytes == 0 && (closed.flags & 0x10) == 0,
            "What the page sent after the server's close was not on the wire");
    }
  }
  {
    // A page that says nothing: its process is busy.
    FollowedSocket socket;
    socket.Open();
    socket.page.holds_back = true;
    socket.page.Stop();
    socket.network.Drop(true, 1000);
    WaitSeconds(4);
    Check(!socket.Ended(), "The record waits for the page's word");
    WaitSeconds(1);
    Check(ClosedOf(socket.record).code == 1000 && (ClosedOf(socket.record).flags & 2) != 0,
          "and not for longer than five seconds");
    socket.page.GoOn();
    SettleSockets();
    Check(socket.page.told.back() == "lost 1000 ", "The page is told when it goes on");
  }
  StopConnections();
}

// Why the page ended it, as its renderer says when it closes its pipes.
void ConnectionPageReasons() {
  ConfigureConnections();
  for (const bool open : {false, true}) {
    const auto end = [open](const std::uint32_t reason, const std::string& text) {
      auto socket = std::make_unique<FollowedSocket>();
      if (open) {
        socket->Open();
      }
      socket->page.Leave(reason, text);
      SettleSockets();
      if (!open) {
        // The network service has not answered, and gives up when it is told.
        socket->network.Crash();
      }
      SettleSockets();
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
  const auto script = std::make_unique<FollowedSocket>();
  script->page.Leave(reb::kNativeWebSocketPageCloseReason);
  SettleSockets();
  WaitSeconds(5);
  Check(ClosedOf(script->record).closer == 1, "A script that gave up closed it");
  StopConnections();
}

// What a page's process that is not Blink can ask for.
void ConnectionHostilePage() {
  ConfigureConnections();
  const auto closing = [](const std::uint16_t code, const std::string& reason, const bool heard) {
    FollowedSocket socket;
    socket.Open();
    for (int again = 0; again < 1000; ++again) {
      socket.page.socket->StartClosingHandshake(code, reason);
    }
    socket.page.Say("too late");
    if (heard) {
      SettleSockets();
    }
    socket.network.Drop(false, 1006);
    SettleSockets();
    // Reads every segment and checks that all of it is valid.
    const auto read = ReadSocket(socket.record);
    Check(read.events.size() == 2 && read.events[0].kind == 3 && read.events[1].kind == 5 &&
              read.messages[0].empty() && ClosedOf(socket.record).closer == (heard ? 1 : 3),
          "One close is recorded, and nothing after it is a message");
    return std::pair(read.events[0].code, read.texts[0]);
  };
  using Close = std::pair<std::uint32_t, std::string>;
  for (const bool heard : {true, false}) {
    const auto is = [&](const std::uint16_t code, const std::string& reason, const Close& sent) {
      Check(closing(code, reason, heard) == sent,
            "A close is recorded as what the network service sends for it");
    };
    is(1000, "ok", {1000, "ok"});
    is(4999, "", {4999, ""});
    is(3000, std::string(123, 'r'), {3000, std::string(123, 'r')});
    is(1005, "", {0, ""});
    is(1000, "\xff\xfe", {1000, ""});
    is(1000, std::string(200, 'r'), {1011, ""});
    is(1000, std::string(60'000, 'r'), {1011, ""});
    for (const std::uint16_t code :
         std::vector<std::uint16_t>{999, 1006, 1014, 2999, 5000, 65535}) {
      is(code, "x", {1011, ""});
    }
  }

  FollowedSocket twice;
  twice.Open();
  twice.page.socket->StartClosingHandshake(1000, "asked");
  SettleSockets();
  twice.page.Leave(reb::kNativeWebSocketPageCloseReason);
  SettleSockets();
  Check(ClosedOf(twice.record).closer == 1 && ReadSocket(twice.record).events.size() == 1 &&
            ReadSocket(twice.record).texts[0] == "asked",
        "A page that closes and then says that it did has closed once");

  FollowedSocket socket;
  socket.Open();
  socket.page.Say("first");
  SettleSockets();
  Check(socket.network.Read() == "first", "One message goes out");
  socket.page.Say("never", SocketType::CONTINUATION);
  socket.page.Say("after");
  SettleSockets();
  const auto read = ReadSocket(socket.record);
  Check(ClosedOf(socket.record).closer == 3 && read.messages[0].size() == 1 &&
            read.messages[0][0].bytes == "first",
        "A continuation from the page is no message, and the network service ends it there");

  FollowedSocket late;
  late.Open();
  late.page.Say("never", SocketType::CONTINUATION);
  late.page.socket->SendMessage(SocketType::TEXT, UINT64_MAX);
  late.page.socket->SendMessage(SocketType::TEXT, UINT64_MAX);
  late.network.Drop(false, 1006);
  SettleSockets();
  const auto left = ReadSocket(late.record).messages[0];
  Check(left.size() == 1 && left[0].bytes == "never" && !left[0].whole,
        "What is left of one is read like that, and not beyond what came");
  StopConnections();
}

// The capture ends while the page still has its side open: its process is busy.
void ConnectionAtCaptureEnd() {
  for (const bool ended : {true, false}) {
    ConfigureConnections();
    FollowedSocket socket;
    socket.Open();
    socket.network.Say(std::string(100'000, 'u'));
    SettleSockets();
    socket.page.Stop();
    socket.network.AnswerServersClose();
    if (ended) {
      socket.network.Drop(true, 1001, "going away");
    }
    SettleSockets();
    Check(!socket.Ended(), "The record waits for the page's own side");
    StopConnections();
    const auto closed = ClosedOf(socket.record);
    Check(closed.closer == (ended ? 2 : 6) && closed.code == (ended ? 1001 : 0) &&
              RecorderEnd().still_open == (ended ? 0U : 1U),
          "A connection that had its end is not still open");
    if (ended) {
      socket.Row(NativeProbeType::kRequestCompleted);
    }
    WaitSeconds(10);
    socket.page.GoOn();
    SettleSockets();
    Check(socket.page.told.back() == (ended ? "clean 1001 going away" : "closing"),
          "The page's connection goes on without the recorder");
  }
  {
    // Before the handshake is answered.
    ConfigureConnections();
    FollowedSocket socket;
    StopConnections();
    Check(ClosedOf(socket.record).closer == 6 && RecorderEnd().still_open == 1,
          "A connection that is not open yet is still open too");
    socket.Open();
    socket.network.Say("hi");
    SettleSockets();
    Check(socket.page.Read() == "hi", "It opens all the same");
  }
}

void ConnectionRefused() {
  ConfigureConnections();
  {
    // The browser gives up in front of the network service: a proxy that closes
    // the pipes without a word.
    FollowedSocket socket(SocketWay::kRefused);
    socket.network.Crash();
    SettleSockets();
    Check(socket.page.told.back() == "refused" && ClosedOf(socket.record).closer == 5 &&
              ClosedOf(socket.record).net_error == -20,
          "One the network service was never asked for was refused by the browser");
  }
  {
    FollowedSocket socket;
    socket.network.Crash();
    SettleSockets();
    Check(socket.page.told.back() == "refused" && ClosedOf(socket.record).closer == 3 &&
              socket.Row(NativeProbeType::kRequestFailed).header.error_code == -2,
          "A network service that stops is the network's end");
  }
  {
    FollowedSocket socket(SocketWay::kRefused);
    socket.network.handshake.ResetWithReason(reb::kNativeWebSocketShieldsReason, {});
    socket.network.observer.reset();
    SettleSockets();
    Check(ClosedOf(socket.record).closer == 5 &&
              Payload(socket.Row(NativeProbeType::kRequestFailed)) == "blocked_by_shields",
          "Shields is named");
  }
  StopConnections();
}

// Between the recorder's flush and the expiry a connection still has its row.
void ConnectionAfterFlush() {
  ConfigureConnections();
  FollowedSocket before;
  before.Open();
  AdvanceSockets(kSocketExpiry - kSocketStart - 1);
  Check(ClosedOf(before.record).closer == 6, "The flush before expiry closes the log");
  FollowedSocket late;
  Check(late.record.id != 0 && !late.followed && !late.Ended(),
        "A connection opened after it has its row, and is not followed");
  late.Open();
  before.network.Say("still passed on");
  SettleSockets();
  Check(before.page.Read() == "still passed on", "The page's connections go on");
  AdvanceSockets(1);
  const std::size_t rows = SocketRecords(NativeProbeType::kRequestStarted).size();
  FollowedSocket after;
  Check(after.record.id == 0 && !after.followed &&
            SocketRecords(NativeProbeType::kRequestStarted).size() == rows,
        "One opened after the expiry has none");
  StopConnections();
  const std::size_t count = events.size();
  FollowedSocket off;
  off.Open();
  Check(!off.followed && events.size() == count, "Without a session a connection is not touched");
}

void WebSocketConnections() {
  // The tests before this one chose their own request IDs.
  events.clear();
  ConnectionFromEndToEnd();
  ConnectionEndsBehindUnread();
  ConnectionWithFullRecorder();
  ConnectionHandsOver();
  ConnectionLeftovers();
  ConnectionCleanForThePage();
  ConnectionPageReasons();
  ConnectionHostilePage();
  ConnectionAtCaptureEnd();
  ConnectionRefused();
  ConnectionAfterFlush();
  LetConnectionsGo();
  std::cout << "PASS WebSocket connections: a whole one, an end behind unread data, a stopped "
               "page, a full recorder, what was left to send, what the page is told, its "
               "reasons, a hostile page, a refusal, the capture's end\n";
}
