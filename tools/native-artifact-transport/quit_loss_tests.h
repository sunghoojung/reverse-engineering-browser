// What the broker writer does when the connection is lost and when the browser
// quits: every record it was given is delivered or counted, and the count
// reaches stderr, where the launcher reads it. Included by main.cc inside its
// anonymous namespace after ScriptedBroker. The writer is single-use per
// process, so each scenario runs in a process of its own (main's scenario
// argument).
#pragma once

// stderr, redirected to a file for as long as the object lives, so what the
// production client writes with write(2) is read back as the launcher would.
class StderrCapture {
 public:
  explicit StderrCapture(std::string path) : path_(std::move(path)) {
    saved_ = dup(STDERR_FILENO);
    const int file = open(path_.c_str(), O_WRONLY | O_CREAT | O_TRUNC, 0600);
    Require(saved_ >= 0 && file >= 0 && dup2(file, STDERR_FILENO) >= 0, "capture stderr");
    close(file);
    g_saved_stderr = saved_;
  }
  StderrCapture(const StderrCapture&) = delete;
  StderrCapture& operator=(const StderrCapture&) = delete;
  ~StderrCapture() { Finish(); }
  // Puts stderr back and returns everything written meanwhile.
  std::string Finish() {
    if (saved_ >= 0) {
      dup2(saved_, STDERR_FILENO);
      close(saved_);
      saved_ = -1;
      g_saved_stderr = -1;
    }
    return ReadFile(path_);
  }

 private:
  std::string path_;
  int saved_ = -1;
};

// The `key=value` fields of the first line that starts with `prefix`.
std::map<std::string, std::string> FieldsOf(const std::string& text, const std::string& prefix) {
  std::map<std::string, std::string> fields;
  const std::size_t start = text.find(prefix);
  if (start == std::string::npos) {
    return fields;
  }
  std::istringstream line(text.substr(start, text.find('\n', start) - start));
  std::string token;
  while (line >> token) {
    const std::size_t equals = token.find('=');
    if (equals != std::string::npos) {
      fields[token.substr(0, equals)] = token.substr(equals + 1);
    }
  }
  return fields;
}

std::uint64_t Number(const std::map<std::string, std::string>& fields, const std::string& key) {
  const auto found = fields.find(key);
  Require(found != fields.end(), "field " + key);
  return std::stoull(found->second);
}

// Every number of a loss line, for a failed check to say what did not add up.
std::string Every(const std::map<std::string, std::string>& fields) {
  std::string text;
  for (const auto& [key, value] : fields) {
    text += " " + key + "=" + value;
  }
  return text;
}

// Starts the broker client against a scripted broker that reads and then
// stalls, and returns the emitter the session handed it.
struct BrokerScenario {
  using HoldPoint = reb::NativeProbeSocketClient::WriterHoldPoint;
  // `hold` keeps the writer from its first pass until the test moves or lifts
  // it, so the test decides what the ring and the spill hold when it starts.
  BrokerScenario(const std::string& root,
                 const std::string& name,
                 const HoldPoint hold = HoldPoint::kNone)
      : broker(root + "/" + name + ".sock") {
    ConfigureBrokerSwitches(root, root + "/" + name + ".sock",
                            reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kCanvas));
    reb::NativeProbeSocketClient::Get().HoldWriterForTesting(hold);
    Require(reb::NativeProbeSocketClient::Get().StartFromCommandLine(), "session start");
    broker.Accept();
    broker.StartReading();
    emit = reb::NativeProbeSession::Get().downstream();
    Require(emit != nullptr, "session emitter");
  }
  ScriptedBroker broker;
  reb::NativeProbeEmitter emit = nullptr;
};

// Offers `count` records from several threads, as the browser's threads do.
void EmitFromThreads(const reb::NativeProbeEmitter emit,
                     const std::uint32_t first_process,
                     const std::uint32_t threads,
                     const std::uint64_t per_thread) {
  std::vector<std::thread> producers;
  for (std::uint32_t thread = 0; thread < threads; ++thread) {
    producers.emplace_back([=] {
      for (std::uint64_t sequence = 1; sequence <= per_thread; ++sequence) {
        emit(RendererRecord(first_process + thread, sequence));
      }
    });
  }
  for (auto& producer : producers) {
    producer.join();
  }
}

// A lost broker counts what it did not take, by where it was held, and says so
// on stderr. With `bounded` the spill refuses past two chunks, and what it
// refused is counted, whether or not a gap record told the broker first.
void CheckLostBroker(const std::string& root, const bool bounded) {
  StderrCapture capture(root + "/stderr.txt");
  auto& client = reb::NativeProbeSocketClient::Get();
  // The default bound is finite: a stalled broker cannot take the browser's
  // memory with it. 1 GiB of 160 KiB chunks.
  const std::size_t default_limit = client.SetSpillChunkLimitForTesting(1);
  Require(default_limit == (std::size_t{1} << 30) / (160U * 1024U),
          "the spill's default bound is 1 GiB of chunks");
  static_cast<void>(client.SetSpillChunkLimitForTesting(bounded ? 2 : default_limit));
  BrokerScenario scenario(root, "lost");
  auto& session = reb::NativeProbeSession::Get();
  // What a stopping session's hosts drain, which has nowhere to go any more.
  constexpr std::uint64_t kFinalDrain = 7;
  session.on_stop = [&scenario] {
    for (std::uint64_t sequence = 1; sequence <= kFinalDrain; ++sequence) {
      scenario.emit(RendererRecord(99, sequence));
    }
  };
  scenario.broker.Pause();
  constexpr std::uint32_t kThreads = 3;
  constexpr std::uint64_t kPerThread = 10'000;
  EmitFromThreads(scenario.emit, 60, kThreads, kPerThread);
  const std::size_t read_before_death = scenario.broker.Count();
  scenario.broker.Kill();
  Require(RunBrowserUntil([&session] { return session.stop_calls.load() == 1; }),
          "broker disconnect stops the session");
  const std::string text = capture.Finish();
  const auto line = FieldsOf(text, "REB_TRANSPORT_LOSS ");
  Require(!line.empty(), "a lost broker writes a REB_TRANSPORT_LOSS line to stderr");
  Require(line.at("reason") == "broker_disconnected" && Number(line, "session") == kSessionId,
          "the loss line names the reason and the session");
  // The stopping session also writes the browser stream's end record, which
  // has nowhere to go either (a stop that is not a quit writes it at once).
  const std::uint64_t offered = kThreads * kPerThread + kFinalDrain + 1;
  const std::uint64_t lost = Number(line, "lost");
  const std::uint64_t sent = Number(line, "sent");
  const std::uint64_t held = Number(line, "ring") + Number(line, "spill") +
                             Number(line, "in_flight") + Number(line, "after_close") +
                             Number(line, "unreported_drops");
  Require(lost == held && lost > 0, "the loss is the sum of where it was held");
  Require(Number(line, "after_close") == kFinalDrain + 1,
          "the closing drains and end record of the stopping session are counted, not discarded");
  // A slow machine can get a gap record out before the broker dies.
  Require(sent - Number(line, "gap_records") + Number(line, "reported_drops") + lost == offered,
          "every record offered was sent, reported as a drop or counted as lost: offered=" +
              std::to_string(offered) + Every(line));
  Require(scenario.broker.Count() <= sent, "the broker read no more than the writer sent");
  Require(read_before_death <= scenario.broker.Count(), "the broker's count only grows");
  // Whether the broker was told of a refusal before it died depends on how soon
  // it stopped reading; lost-broker-after-gap holds the writer to have both.
  const std::uint64_t refused = Number(line, "reported_drops") + Number(line, "unreported_drops");
  if (bounded) {
    Require(refused > 0, "what the bounded spill refused is counted:" + Every(line));
  } else {
    Require(refused == 0, "at the default bound the spill kept everything:" + Every(line));
  }
  std::cout << "PASS broker writer: lost broker with " << offered
            << " records offered: sent=" << sent << " (broker read " << scenario.broker.Count()
            << ") lost=" << lost << " ring=" << line.at("ring") << " spill=" << line.at("spill")
            << " in_flight=" << line.at("in_flight") << " after_close=" << line.at("after_close")
            << " unreported_drops=" << line.at("unreported_drops")
            << " reported_drops=" << line.at("reported_drops")
            << " gap_records=" << line.at("gap_records")
            << (bounded ? " (spill bounded to two chunks)" : "") << ", written to stderr\n";
}

// A gap record reaches the broker before it dies, as on a slow machine. The
// drops it reported are no longer the browser's to count, and the gap record
// is one of the records it sent, so the loss line names both and its reader
// can still add it up.
void CheckLostBrokerAfterGap(const std::string& root) {
  StderrCapture capture(root + "/stderr.txt");
  auto& client = reb::NativeProbeSocketClient::Get();
  using Hold = BrokerScenario::HoldPoint;
  static_cast<void>(client.SetSpillChunkLimitForTesting(2));
  BrokerScenario scenario(root, "after-gap", Hold::kBeforePass);
  auto& session = reb::NativeProbeSession::Get();
  constexpr std::uint32_t kThreads = 3;
  constexpr std::uint64_t kPerThread = 10'000;
  const auto hold_writer = [&client] {
    client.HoldWriterForTesting(Hold::kBeforePass);
    Require(WaitFor([&] { return client.WriterWaitingForTesting() == Hold::kBeforePass; }),
            "the writer finished its pass and waits");
  };
  const auto gaps = [&scenario] {
    std::vector<reb::NativeProbeEvent> found;
    for (const auto& event : scenario.broker.Events()) {
      if (event.header.type == reb::NativeProbeType::kGap) {
        found.push_back(event);
      }
    }
    return found;
  };
  // The held writer lets the spill fill and refuse, then reports the refused
  // records to a broker that is still reading.
  hold_writer();
  EmitFromThreads(scenario.emit, 60, kThreads, kPerThread);
  client.HoldWriterForTesting(Hold::kNone);
  Require(WaitFor([&] { return !gaps().empty(); }), "the broker was told of the refused records");
  // Held again, it cannot report what is refused from here before the broker
  // dies.
  hold_writer();
  const auto told = gaps();
  std::uint64_t told_drops = 0;
  for (const auto& gap : told) {
    told_drops += reb::NativeProbeDropWeight(gap);
  }
  EmitFromThreads(scenario.emit, 70, kThreads, kPerThread);
  scenario.broker.Kill();
  client.HoldWriterForTesting(Hold::kNone);
  Require(RunBrowserUntil([&session] { return session.stop_calls.load() == 1; }),
          "the lost broker stops the session");
  const auto line = FieldsOf(capture.Finish(), "REB_TRANSPORT_LOSS ");
  Require(!line.empty() && line.at("reason") == "broker_disconnected",
          "the loss is written to stderr");
  // Both bursts and the browser stream's end record.
  const std::uint64_t offered = 2 * kThreads * kPerThread + 1;
  const std::uint64_t sent = Number(line, "sent");
  const std::uint64_t lost = Number(line, "lost");
  Require(Number(line, "gap_records") == told.size() &&
              Number(line, "reported_drops") == told_drops && told_drops > 0,
          "the line names the drops the broker was told of and the records that told it: broker "
          "got " +
              std::to_string(told.size()) + " gaps for " + std::to_string(told_drops) + ";" +
              Every(line));
  Require(Number(line, "unreported_drops") > 0,
          "the second burst's refused records were never reported:" + Every(line));
  Require(sent - Number(line, "gap_records") + Number(line, "reported_drops") + lost == offered,
          "every record offered was sent, reported as a drop or counted as lost: offered=" +
              std::to_string(offered) + Every(line));
  std::cout << "PASS broker writer: a broker lost after it was told of drops, with " << offered
            << " records offered:" << Every(line) << ", which adds up\n";
}

reb::NativeProbeEvent LastEvent(ScriptedBroker& broker) {
  const auto events = broker.Events();
  Require(!events.empty(), "the broker received records");
  return events.back();
}

// A clean quit sends the ring and the spill, the records of the session's
// closing drains, and the browser stream's end record, then closes the
// connection so the broker reads to its end.
void CheckQuitFlush(const std::string& root) {
  StderrCapture capture(root + "/stderr.txt");
  BrokerScenario scenario(root, "quit");
  auto& session = reb::NativeProbeSession::Get();
  constexpr std::uint64_t kFinalDrain = 50;
  session.on_stop = [&scenario] {
    for (std::uint64_t sequence = 1; sequence <= kFinalDrain; ++sequence) {
      scenario.emit(RendererRecord(99, sequence));
    }
  };
  scenario.broker.Pause();
  constexpr std::uint32_t kThreads = 3;
  constexpr std::uint64_t kPerThread = 10'000;
  EmitFromThreads(scenario.emit, 60, kThreads, kPerThread);
  Require(reb::NativeProbeSocketClient::Get().SpillChunkCountForTesting() > 0,
          "the broker is stalled with records held in the spill");
  // The broker catches up while the quit waits, as a slow disk would let it.
  std::thread resume([&scenario] {
    std::this_thread::sleep_for(std::chrono::milliseconds(150));
    scenario.broker.Resume();
  });
  const auto started = Clock::now();
  reb::NativeProbeSocketClient::Get().FlushAtQuit(base::Milliseconds(20'000));
  const auto waited = std::chrono::duration_cast<std::chrono::milliseconds>(Clock::now() - started);
  resume.join();
  const std::uint64_t offered = kThreads * kPerThread + kFinalDrain;
  Require(session.stop_calls.load() == 1 &&
              session.stop_reason == reb::NativeStreamEndReason::kBrowserShutdown,
          "the quit stops the session first and says the browser shut down");
  Require(session.count_waits_ns == std::vector<std::int64_t>{250'000'000},
          "the page processes were asked for their last counts before that, once");
  Require(WaitFor([&] { return scenario.broker.Count() >= offered + 1; }),
          "every record and the end record reach the broker");
  Require(WaitFor([&] { return scenario.broker.Eof(); }),
          "the writer closes its end, so the broker reads to the end of the stream");
  Require(scenario.broker.Count() == offered + 1, "nothing but the end record is added");
  std::map<std::uint32_t, std::uint64_t> last;
  for (const auto& event : scenario.broker.Events()) {
    if (event.header.type == reb::NativeProbeType::kCaptureStreamEnd) {
      continue;
    }
    std::uint64_t& previous = last[event.header.process_id];
    Require(event.header.sequence_number == previous + 1,
            "each thread's records arrive whole and in order");
    previous = event.header.sequence_number;
  }
  Require(last.size() == kThreads + 1, "every thread's records and the final drain arrive");
  static_assert(sizeof(reb::NativeProbeEvent) == sizeof(reb::EventRecord));
  const reb::NativeProbeEvent end = LastEvent(scenario.broker);
  const auto record = std::bit_cast<reb::EventRecord>(end);
  reb::CaptureStreamEndPayload payload;
  Require(
      reb::IsValidCaptureStreamEnd(record) &&
          reb::DecodeCaptureStreamEndPayload(
              std::span<const std::byte>(record.inline_payload.data(), record.header.payload_size),
              payload),
      "the last record is a valid capture_stream_end");
  Require(end.header.process_id == static_cast<std::uint32_t>(base::kTestBrowserProcessId) &&
              end.header.initiator_process_id == 0 &&
              payload.stream_process_id == end.header.process_id &&
              end.header.category == reb::NativeProbeCategory::kRuntime &&
              end.header.session_id == kSessionId &&
              end.header.sequence_number >= reb::NativeProbeSession::kFirstBrowserSequence,
          "it is the browser's own, closing the browser's stream");
  // The quit leaves the browser stream's one end record for the writer: it
  // is the only record the browser itself issued.
  Require(payload.reason == reb::CaptureStreamEndReason::kBrowserShutdown &&
              payload.first_sequence == reb::NativeProbeSession::kFirstBrowserSequence &&
              payload.last_sequence == end.header.sequence_number - 1 &&
              payload.last_sequence + 1 == payload.first_sequence && payload.queue_drops == 0 &&
              payload.burned_sequences == 0 && payload.refused_events == 0 &&
              payload.unpublished_events == 0,
          "it names a browser shutdown, the numbers the browser issued, and no loss");
  const auto flush = FieldsOf(capture.Finish(), "REB_TRANSPORT_FLUSH ");
  Require(!flush.empty() && Number(flush, "sent") == offered + 1 &&
              Number(flush, "spill_dropped") == 0 && Number(flush, "after_close") == 0,
          "a complete flush says what it sent on stderr");
  // A second quit, or one after the transport ended, does nothing.
  reb::NativeProbeSocketClient::Get().FlushAtQuit(base::Milliseconds(10));
  Require(session.stop_calls.load() == 1 && session.count_waits_ns.size() == 1,
          "a second quit is a no-op");
  std::cout << "PASS broker writer: a quit with " << offered
            << " records stalled in the ring and spill sends them all, the session's closing "
               "drain and the browser stream's end record in "
            << waited.count() << " ms, then closes the stream\n";
}

// A bounded spill refuses records while the broker is stalled. The browser
// stream's end record counts the browser's own among them and no other
// process's, whose streams show their own holes.
void CheckQuitBoundedSpill(const std::string& root) {
  StderrCapture capture(root + "/stderr.txt");
  auto& client = reb::NativeProbeSocketClient::Get();
  static_cast<void>(client.SetSpillChunkLimitForTesting(2));
  BrokerScenario scenario(root, "bounded-quit");
  scenario.broker.Pause();
  // These fill the ring and the spill's two chunks, so the rest are refused.
  EmitFromThreads(scenario.emit, 60, 3, 10'000);
  constexpr std::uint32_t kBrowser = static_cast<std::uint32_t>(base::kTestBrowserProcessId);
  constexpr std::uint64_t kBrowserOffered = 300;
  constexpr std::uint64_t kRendererExtra = 200;
  for (std::uint64_t sequence = 1; sequence <= kBrowserOffered; ++sequence) {
    // As the browser's own records do: through the session, which counts them.
    reb::NativeProbeSession::Get().Emit(
        RendererRecord(kBrowser, reb::NativeProbeSession::Get().NextBrowserSequence()));
    if (sequence <= kRendererExtra) {
      scenario.emit(RendererRecord(61, 10'000 + sequence));
    }
  }
  std::thread resume([&scenario] {
    std::this_thread::sleep_for(std::chrono::milliseconds(150));
    scenario.broker.Resume();
  });
  reb::NativeProbeSocketClient::Get().FlushAtQuit(base::Milliseconds(20'000));
  resume.join();
  Require(WaitFor([&] { return scenario.broker.Eof(); }),
          "the writer closes its end after the flush");
  std::uint64_t browser_received = 0;
  for (const auto& event : scenario.broker.Events()) {
    if (event.header.process_id == kBrowser &&
        event.header.type == reb::NativeProbeType::kApiCall) {
      ++browser_received;
    }
  }
  const reb::NativeProbeEvent end = LastEvent(scenario.broker);
  const auto record = std::bit_cast<reb::EventRecord>(end);
  reb::CaptureStreamEndPayload payload;
  Require(
      reb::IsValidCaptureStreamEnd(record) &&
          reb::DecodeCaptureStreamEndPayload(
              std::span<const std::byte>(record.inline_payload.data(), record.header.payload_size),
              payload),
      "the last record is a valid capture_stream_end");
  Require(browser_received < kBrowserOffered,
          "the spill refused some of the browser's own records");
  Require(payload.queue_drops == kBrowserOffered - browser_received,
          "the end record counts the browser's own refused records, not the pages'");
  Require(payload.burned_sequences == 0, "every number the browser took was a record it sent");
  const auto flush = FieldsOf(capture.Finish(), "REB_TRANSPORT_FLUSH ");
  Require(
      !flush.empty() && Number(flush, "spill_dropped") > payload.queue_drops,
      "the flush line counts every process's refused records, the end record only the browser's");
  std::cout << "PASS broker writer: a quit past a bounded spill counts " << payload.queue_drops
            << " of the browser's own " << kBrowserOffered
            << " records as drops in its end record, apart from the pages' "
            << Number(flush, "spill_dropped") - payload.queue_drops << "\n";
}

// A broker that never reads cannot hold the quit: it gives up at its bound,
// says what it could not send, and the page is never asked to wait.
void CheckQuitStalled(const std::string& root) {
  StderrCapture capture(root + "/stderr.txt");
  auto& client = reb::NativeProbeSocketClient::Get();
  using Hold = BrokerScenario::HoldPoint;
  BrokerScenario scenario(root, "stalled", Hold::kBeforePass);
  scenario.broker.Pause();
  // The writer is held, so the ring fills and the rest spills, as a page that
  // outruns the broker leaves them. Then its first pass takes the spill out and
  // pops a batch of the ring, and stops there before it sends anything: the
  // records are in the ring, in the batch and in the spill the pass took out,
  // which is where a pass that is blocked on a full socket holds them.
  EmitFromThreads(scenario.emit, 60, 3, 10'000);
  Require(client.SpillChunkCountForTesting() > 0,
          "the spill holds records the ring had no room for");
  client.HoldWriterForTesting(Hold::kAfterBatchTaken);
  Require(WaitFor([&] { return client.WriterWaitingForTesting() == Hold::kAfterBatchTaken; }),
          "the writer's pass took the spill and a batch out");
  const auto started = Clock::now();
  reb::NativeProbeSocketClient::Get().FlushAtQuit(base::Milliseconds(500));
  const auto waited = std::chrono::duration_cast<std::chrono::milliseconds>(Clock::now() - started);
  Require(waited.count() >= 400 && waited.count() < 5000, "the quit waits for its bound, no more");
  const auto loss = FieldsOf(capture.Finish(), "REB_TRANSPORT_LOSS ");
  Require(
      !loss.empty() && loss.at("reason") == "quit_flush_timeout" && loss.at("sent") == "unknown",
      "a quit that gave up says so on stderr");
  // Nothing was sent: every record offered was in the ring, in the batch the
  // pass popped or in the spill it took out, and the count is the whole of it,
  // to the record. A count that read the ring after the batch was popped but
  // before the batch was counted would be a batch short, and one that forgot
  // the spill the pass held would be about 21,000 short.
  Require(Number(loss, "lost") == 30'000,
          "it counts what it could not send: lost=" + loss.at("lost") + " ring=" + loss.at("ring") +
              " spill=" + loss.at("spill") + " in_flight=" + loss.at("in_flight"));
  // Let the writer finish before the process goes.
  client.HoldWriterForTesting(Hold::kNone);
  scenario.broker.Resume();
  Require(WaitFor([&] { return scenario.broker.Eof(); }), "the writer ends once the broker reads");
  std::cout << "PASS broker writer: a quit against a stalled broker returns after "
            << waited.count() << " ms and counts " << loss.at("lost") << " unsent records\n";
}

// The broker dies after the writer's pass took the spill out and before it sent
// anything. The spill the pass holds is counted with the rest: a failed ring
// send does not forget the records it took out of the spill.
void CheckLostBrokerAfterSpillTaken(const std::string& root) {
  StderrCapture capture(root + "/stderr.txt");
  auto& client = reb::NativeProbeSocketClient::Get();
  using Hold = BrokerScenario::HoldPoint;
  BrokerScenario scenario(root, "taken", Hold::kBeforePass);
  auto& session = reb::NativeProbeSession::Get();
  scenario.broker.Pause();
  constexpr std::uint32_t kThreads = 3;
  constexpr std::uint64_t kPerThread = 10'000;
  EmitFromThreads(scenario.emit, 60, kThreads, kPerThread);
  const std::size_t chunks = client.SpillChunkCountForTesting();
  Require(chunks > 0, "the spill holds records the ring had no room for");
  client.HoldWriterForTesting(Hold::kAfterSpillTaken);
  Require(WaitFor([&] { return client.WriterWaitingForTesting() == Hold::kAfterSpillTaken; }),
          "the writer's pass took the spill out");
  scenario.broker.Kill();
  client.HoldWriterForTesting(Hold::kNone);
  Require(RunBrowserUntil([&session] { return session.stop_calls.load() == 1; }),
          "the lost broker stops the session");
  const auto line = FieldsOf(capture.Finish(), "REB_TRANSPORT_LOSS ");
  Require(!line.empty() && line.at("reason") == "broker_disconnected",
          "the loss is written to stderr");
  // The stopping session also writes the browser stream's end record, which
  // has nowhere to go either.
  const std::uint64_t offered = kThreads * kPerThread + 1;
  const std::uint64_t lost = Number(line, "lost");
  const std::uint64_t sent = Number(line, "sent");
  Require(sent + lost == offered && Number(line, "gap_records") == 0,
          "every record offered was sent or counted as lost: offered=" + std::to_string(offered) +
              Every(line));
  // The ring holds at most 8,160 of them: what the pass took out of the spill
  // is counted as unsent, in the writer's hands.
  Require(Number(line, "in_flight") >= (kThreads * kPerThread - 8'160) - 4096,
          "the spill the failed pass held is counted: in_flight=" + line.at("in_flight"));
  std::cout << "PASS broker writer: a broker lost after the pass took the spill out counts "
               "everything it held: sent="
            << sent << " lost=" << lost << " in_flight=" << line.at("in_flight") << "\n";
}

// Nothing was started: a quit has nothing to flush and writes nothing.
void CheckQuitWithoutCapture(const std::string& root) {
  StderrCapture capture(root + "/stderr.txt");
  reb::NativeProbeSocketClient::Get().FlushAtQuit();
  Require(capture.Finish().empty() && reb::NativeProbeSession::Get().stop_calls.load() == 0,
          "a quit with no capture writes nothing and stops nothing");
  std::cout << "PASS broker writer: a quit without a capture does nothing\n";
}

// The artifact writer sends and has acknowledged everything queued before a
// quit returns, and reports what it could not.
void CheckArtifactDrain(const std::string& receiver, const std::string& root) {
  const std::string socket_path = root + "/drain-artifact.sock";
  const std::string log_path = root + "/drain-receiver.log";
  const pid_t pid = SpawnReceiver(receiver, root, socket_path, log_path, "drain-artifacts");
  ConfigureArtifactSwitches(socket_path, root + "/token");
  auto& client = reb::NativeArtifactSocketClient::Get();
  Require(client.StartFromCommandLine(
              kSessionId, &reb::NativeArtifactCaptureSink::TransferCompleted, &ChannelLost),
          "start against the production receiver");
  constexpr std::uint64_t kFirst = 400;
  constexpr std::uint64_t kCount = 24;
  for (std::uint64_t id = kFirst; id < kFirst + kCount; ++id) {
    Require(Enqueue(MakeTransfer(id, 64 * 1024)), "enqueue before the quit");
  }
  Require(client.WaitUntilDrained(base::Milliseconds(20'000)) == 0,
          "the quit waits until the receiver acknowledged every queued transfer");
  Require(RunBrowserUntil([] { return Completions().size() >= kCount; }),
          "each acknowledgement was reported");
  for (std::uint64_t id = kFirst; id < kFirst + kCount; ++id) {
    Require(StatusOf(id) == NativeArtifactReceiveStatus::kAccepted, "transfer accepted");
  }
  StopArtifactClient();
  StopReceiver(pid);

  // A receiver that takes the connection and never answers holds one transfer;
  // the quit counts it and moves on at its bound.
  const std::string silent_path = root + "/silent-artifact.sock";
  const int listener = Listen(silent_path);
  ConfigureArtifactSwitches(silent_path, root + "/token");
  Require(client.StartFromCommandLine(
              kSessionId, &reb::NativeArtifactCaptureSink::TransferCompleted, &ChannelLost),
          "start against a receiver that never answers");
  const int connection = AcceptHello(listener);
  Require(Enqueue(MakeTransfer(500, 16)) && Enqueue(MakeTransfer(501, 16)), "enqueue two");
  const auto started = Clock::now();
  const std::size_t pending = client.WaitUntilDrained(base::Milliseconds(300));
  const auto waited = std::chrono::duration_cast<std::chrono::milliseconds>(Clock::now() - started);
  Require(
      pending == 2 && waited.count() >= 250 && waited.count() < 5000,
      "a receiver that never acknowledges is waited for to the bound and its transfers counted");
  close(connection);
  close(listener);
  unlink(silent_path.c_str());
  StopArtifactClient();
  Completions().clear();
  std::cout << "PASS artifact writer: a quit waits for " << kCount
            << " acknowledged transfers, and counts the two a silent receiver held\n";
}
