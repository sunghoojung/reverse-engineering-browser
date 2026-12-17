// What the production NativeProbeHost does with a queue a hostile page wrote
// (protocol/native-stream-end-v1.md, "What the browser reads from the shared
// queue"): no word the page can write decides how long the browser loops, and
// none makes a loss read as no loss. The renderer here is the real
// NativeSequenceCounter and NativeProbeQueue; the page's words are written
// through the queue's test hooks, as a hostile process would write them.
// Included by probe_host_test.h after probe_host_stream_end_test.h.
#pragma once

// A loop that never ends must fail the test, not hang the gate: the watchdog
// ends the process with the name of the case if the case does not finish.
class HostileCaseWatchdog final {
 public:
  explicit HostileCaseWatchdog(std::string what)
      : thread_([this, name = std::move(what)] {
          std::unique_lock lock(mutex_);
          if (!finished_.wait_for(lock, std::chrono::seconds(20), [this] { return done_; })) {
            std::fprintf(stderr, "FAIL native artifact capture: %s did not end within 20 s\n",
                         name.c_str());
            std::_Exit(1);
          }
        }) {}
  HostileCaseWatchdog(const HostileCaseWatchdog&) = delete;
  HostileCaseWatchdog& operator=(const HostileCaseWatchdog&) = delete;
  ~HostileCaseWatchdog() { Done(); }
  void Done() {
    {
      std::lock_guard lock(mutex_);
      done_ = true;
    }
    finished_.notify_all();
    if (thread_.joinable()) {
      thread_.join();
    }
  }

 private:
  std::mutex mutex_;
  std::condition_variable finished_;
  bool done_ = false;
  std::thread thread_;
};

// The bound on the yields a closing drain may make for producers that may
// still publish, and on the pops one drain call may make for a page that keeps
// its queue full: the same numbers as the host's, by contract
// (protocol/native-stream-end-v1.md).
inline constexpr unsigned kHostileYieldBudget = 4096;
inline constexpr std::size_t kHostilePopLimit = 2 * reb::kNativeProbeQueueCapacity;
// Namespace scope, not locals: a default argument of a lambda may not name a
// local variable under GCC.
inline constexpr std::uint32_t kHostileRenderer = 123;
inline constexpr std::uint32_t kHostileBrowser = 42;

void NativeProbeHostHostilePage() {
  record_corpus = false;
  auto& session = reb::NativeProbeSession::Get();
  session.active = true;
  session.id = kSession;
  session.mask = kMask;
  session.expires = 200;
  session.adapter_json.clear();
  session.js_sites.clear();
  session.invocation_sites.reset();
  session.invocation_digests = false;
  session.request_content = true;
  session.exclusions.clear();
  session.refused.clear();
  session.extension_traffic = false;
  session.emitted = [](const NativeProbeEvent& event) { Emit(event); };
  Configure(kSession, kMask);
  events.clear();

  auto& process = content::RenderProcessHost::Instance();
  process.present = true;
  process.process_.pid = 123;
  process.frames.clear();

  const auto make = [](std::uint64_t sequence, std::uint32_t pid = kHostileRenderer) {
    NativeProbeEvent record;
    record.header.category = reb::NativeProbeCategory::kVm;
    record.header.type = NativeProbeType::kApiCall;
    record.header.session_id = kSession;
    record.header.process_id = pid;
    record.header.thread_id = 7;
    record.header.sequence_number = sequence;
    record.header.monotonic_time_ns = 100;
    return record;
  };
  struct Stream {
    RecordingProbeClient client;
    std::unique_ptr<reb::NativeProbeHost> host;
    base::WritableSharedMemoryMapping mapping;
    reb::NativeProbeQueue* queue = nullptr;
    reb::NativeSequenceCounter counter;
    std::uint64_t Take() { return counter.fetch_add(1, std::memory_order_relaxed); }
  };
  const auto start = [&] {
    auto stream = std::make_unique<Stream>();
    stream->host = std::make_unique<reb::NativeProbeHost>(session, 1);
    stream->host->BindClient({&stream->client});
    stream->mapping = stream->client.region.Map();
    stream->queue = static_cast<reb::NativeProbeQueue*>(stream->mapping.memory());
    stream->counter.Bind(stream->queue);
    return stream;
  };
  const auto end_of = [](const std::vector<NativeProbeEvent>& list) {
    const auto found = std::find_if(list.rbegin(), list.rend(), [](const auto& event) {
      return event.header.type == NativeProbeType::kCaptureStreamEnd;
    });
    Check(found != list.rend(), "The stream has an end record");
    reb::CaptureStreamEndPayload payload;
    const auto record = std::bit_cast<reb::EventRecord>(*found);
    Check(reb::DecodeCaptureStreamEndPayload(
              std::span<const std::byte>(record.inline_payload.data(), record.header.payload_size),
              payload),
          "The end record decodes");
    return payload;
  };
  const auto gap_weight = [](const std::vector<NativeProbeEvent>& list) {
    std::uint64_t total = 0;
    for (const auto& event : list) {
      if (event.header.type == NativeProbeType::kGap) {
        total += reb::NativeProbeDropWeight(event);
      }
    }
    return total;
  };
  constexpr std::uint64_t kHuge = std::uint64_t{1} << 62;

  // A page that says it claimed 2^62 slots must not decide how long the browser
  // loops when the stream ends: the drain looks at the slots an honest
  // producer could have claimed (one ring's worth), waits no more than its
  // yield budget for slots nobody publishes, and counts the rest as lost.
  {
    events.clear();
    auto stream = start();
    for (int index = 0; index < 3; ++index) {
      Check(stream->queue->TryPush(make(stream->Take())), "The ring admits an honest record");
    }
    stream->queue->PageWritesPositionsForTesting(kHuge, 0);
    const unsigned yields = base::test_yields;
    HostileCaseWatchdog watchdog("closing a queue whose page claims 2^62 slots");
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    watchdog.Done();
    Check(base::test_yields - yields <= kHostileYieldBudget,
          "The closing drain's waits for a claimed slot are bounded, whatever the page says");
    const auto api = std::count_if(events.begin(), events.end(), [](const auto& event) {
      return event.header.type == NativeProbeType::kApiCall;
    });
    Check(api == 3, "The honest records behind the lie are all published");
    Check(IsStreamEnd(events.back(), reb::NativeStreamEndReason::kCleanStop, 1, 3, 0, 0, 0, 123),
          "The end record says what the numbers say: three issued, three stored");
    Check(gap_weight(events) >= kHuge - reb::kNativeProbeQueueCapacity,
          "The slots the page claimed and never published are marked as lost in its stream");
  }

  // The same page changes its words between two reads: the first record of the
  // drain makes it claim 2^62 slots again and move the browser's own position
  // back. What the browser read once is what bounds the drain.
  {
    events.clear();
    auto stream = start();
    for (int index = 0; index < 3; ++index) {
      Check(stream->queue->TryPush(make(stream->Take())), "The ring admits an honest record");
    }
    bool armed = true;
    session.emitted = [&](const NativeProbeEvent& event) {
      Emit(event);
      if (armed && event.header.type == NativeProbeType::kApiCall) {
        armed = false;
        stream->queue->PageWritesPositionsForTesting((std::uint64_t{1} << 63) | kHuge, 0);
      }
    };
    const unsigned yields = base::test_yields;
    HostileCaseWatchdog watchdog("a drain whose page changes its positions between two reads");
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    watchdog.Done();
    session.emitted = [](const NativeProbeEvent& event) { Emit(event); };
    Check(!armed, "The page changed its words during the drain");
    Check(base::test_yields - yields <= kHostileYieldBudget,
          "A page that moves its words mid-drain does not lengthen the drain");
    // The page moved the browser's position back, which cost the drain one of
    // its three slots to skip; the slot it never reached held a number the
    // page issued and the drain did not store: counted, not silent.
    const auto stored = std::count_if(events.begin(), events.end(), [](const auto& event) {
      return event.header.type == NativeProbeType::kApiCall;
    });
    const auto payload = end_of(events);
    Check(stored == 2 && payload.first_sequence == 1 && payload.last_sequence == 3 &&
              payload.unpublished_events == 1 && payload.queue_drops == 0,
          "What the page made unreachable is counted as an unpublished number");
  }

  // A page that keeps its queue full forever cannot hold the browser in one
  // drain call: the call stops at its pop limit and goes on in a task of its
  // own, after whatever else is waiting.
  {
    events.clear();
    auto stream = start();
    const std::uint64_t number = stream->Take();
    Check(stream->queue->TryPush(make(number)), "The ring admits a record");
    bool republish = true;
    session.emitted = [&](const NativeProbeEvent& event) {
      Emit(event);
      if (republish) {
        // Every record the browser pops is there again: a page that rewrites
        // the slot and its own positions.
        stream->queue->PageWritesPositionsForTesting(1, 0);
        stream->queue->PagePublishesSlotForTesting(0, make(number));
      }
    };
    auto& runner = base::SequencedTaskRunner::GetCurrentDefault();
    runner->posted.clear();
    HostileCaseWatchdog watchdog("a drain of a queue its page keeps full");
    stream->host->EventsAvailable();
    Check(events.size() == kHostilePopLimit,
          "One drain call pops no more than its limit however full the page keeps the queue");
    Check(runner->posted.size() == 1, "The rest of the queue is left to a task of its own");
    // One task, not RunPosted: it runs every task, the one this posts included.
    auto continuation = std::move(runner->posted.front());
    runner->posted.erase(runner->posted.begin());
    std::move(continuation).Run();
    watchdog.Done();
    Check(events.size() == 2 * kHostilePopLimit && runner->posted.size() == 1,
          "The next task pops its own limit and leaves the rest to another");
    republish = false;
    session.emitted = [](const NativeProbeEvent& event) { Emit(event); };
    runner->posted.clear();
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
  }

  // A record that names another process is not this stream's: a page that
  // writes the browser's, or another renderer's, process id into its records
  // cannot fill a hole in that stream or widen its own span.
  {
    events.clear();
    auto stream = start();
    Check(stream->queue->TryPush(make(stream->Take())), "The ring admits an honest record");
    Check(stream->queue->TryPush(make(stream->Take(), kHostileBrowser)),
          "A record names the browser's process");
    Check(stream->queue->TryPush(make(stream->Take(), 999)),
          "A record names another renderer's process");
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    const auto own = std::count_if(events.begin(), events.end(), [](const auto& event) {
      return event.header.type == NativeProbeType::kApiCall;
    });
    Check(own == 1 && std::none_of(events.begin(), events.end(),
                                   [&](const auto& event) {
                                     return event.header.type == NativeProbeType::kApiCall &&
                                            event.header.process_id != kHostileRenderer;
                                   }),
          "Only the page's own record is emitted: none names another process");
    Check(IsStreamEnd(events.back(), reb::NativeStreamEndReason::kCleanStop, 1, 3, 0, 2, 0, 123),
          "The two records that named another process are refused and counted");
  }
  {
    events.clear();
    auto stream = start();
    Check(stream->queue->TryPush(make(stream->Take())), "The ring admits an honest record");
    // A number far outside the span, in another renderer's name.
    Check(stream->queue->TryPush(make(9999, 999)), "A forged record names another renderer");
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    const auto payload = end_of(events);
    Check(payload.first_sequence == 1 && payload.last_sequence == 1,
          "A number forged in another process's name does not widen the page's span");
    Check(payload.refused_events == 1, "The forged record is refused and counted");
  }

  // A number far beyond any stream, from a record or a word: the stream's end
  // is cut to the largest number a stream can issue, so no arithmetic wraps.
  {
    events.clear();
    auto stream = start();
    Check(stream->queue->TryPush(make(stream->Take())), "The ring admits an honest record");
    Check(stream->queue->TryPush(make(std::numeric_limits<std::uint64_t>::max())),
          "The page writes a record numbered 2^64-1");
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    const auto payload = end_of(events);
    Check(payload.first_sequence == 1 && payload.last_sequence == reb::kNativeSequenceLimit,
          "A record numbered 2^64-1 ends the span at the largest number a stream can issue");
  }

  // The page lowers or clears its words after the browser read them: the
  // browser's own readings, taken at each drain pass, keep what it had seen,
  // so the number the page took and never published is still counted.
  {
    events.clear();
    auto stream = start();
    Check(stream->queue->TryPush(make(stream->Take())) &&
              stream->queue->TryPush(make(stream->Take())),
          "The ring admits two honest records");
    static_cast<void>(stream->Take());
    stream->host->EventsAvailable();
    Check(events.size() == 2, "The drain pass publishes the two records");
    // First word cleared, next word lowered to the number after the first.
    stream->queue->PageWritesSequenceWordsForTesting(0, 2);
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(IsStreamEnd(events.back(), reb::NativeStreamEndReason::kCleanStop, 1, 3, 0, 0, 1, 123),
          "A page that lowers its words after a drain pass still has its third number counted");
  }

  // Records the browser leaves out on purpose are counted in the end record's
  // own field, taken out of the refused events, and the capture_exclusion
  // record that explains them names the same process.
  {
    events.clear();
    session.exclusions.clear();
    auto& resolver = reb::NativeTabResolver::Get();
    const std::string extension_id(32, 'd');
    const reb::NativeToken128 worker{0xe1, 0xe2};
    resolver.ServiceWorkerStarted(21, worker, extension_id,
                                  "chrome-extension://" + extension_id + "/");
    auto stream = start();
    NativeProbeEvent worker_start = make(stream->Take());
    worker_start.header.category = reb::NativeProbeCategory::kNetwork;
    worker_start.header.type = NativeProbeType::kRequestInitiated;
    worker_start.header.request_id = 31;
    worker_start.header.frame_id = worker.fold();
    worker_start.header.loader_kind =
        static_cast<std::uint8_t>(reb::NativeLoaderKind::kServiceWorker);
    worker_start.header.scheme_class = 2;
    worker_start.header.payload_size = 3;
    worker_start.inline_payload[0] = std::byte{'G'};
    worker_start.inline_payload[1] = std::byte{'E'};
    worker_start.inline_payload[2] = std::byte{'T'};
    NativeProbeEvent completion = make(stream->Take());
    completion.header.category = reb::NativeProbeCategory::kNetwork;
    completion.header.type = NativeProbeType::kRequestCompleted;
    completion.header.request_id = 31;
    Check(stream->queue->TryPush(worker_start) && stream->queue->TryPush(completion) &&
              stream->queue->TryPush(make(stream->Take())),
          "The ring admits an excluded request's two records and one ordinary record");
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(std::none_of(events.begin(), events.end(),
                       [](const auto& event) {
                         return event.header.category == reb::NativeProbeCategory::kNetwork;
                       }),
          "The excluded request's records are not recorded");
    Check(IsStreamEnd(events.back(), reb::NativeStreamEndReason::kCleanStop, 1, 3, 0, 0, 0, 123, 2),
          "The end record counts the two left out on purpose apart from the refused ones");
    Check(!session.exclusions.empty() && session.exclusions.back().process == 123,
          "The exclusion record names the process the end record names");
  }

  // More left out than the field holds: the field is full and the rest is
  // refused, so a count can never hide a loss.
  {
    const auto owner = std::make_unique<reb::NativeProbeQueue>();
    owner->BeginSequences(1);
    reb::NativeStreamObserved observed;
    observed.excluded_records = std::uint64_t{0xffffffff} + 6;
    observed.popped_records = observed.excluded_records;
    observed.lowest_number = 1;
    observed.highest_number = observed.excluded_records;
    observed.closed_next = observed.excluded_records + 1;
    const reb::NativeStreamEndCounts counts = reb::RendererStreamEndCounts(*owner, observed);
    Check(counts.excluded_events == 0xffffffffU && counts.refused_events == 6,
          "Above 2^32-1 the field is full and the rest stays refused");
    reb::NativeStreamObserved small = observed;
    small.excluded_records = 5;
    small.popped_records = 5;
    small.highest_number = 5;
    small.closed_next = 6;
    const reb::NativeStreamEndCounts few = reb::RendererStreamEndCounts(*owner, small);
    Check(few.excluded_events == 5 && few.refused_events == 0,
          "Records left out on purpose are not refused ones");
  }

  // The page's count of Mojo sends is believed no further than the records the
  // browser received, and the received records no further than the page said
  // it sent: three arrived of one counted, so one number is explained and two
  // are not.
  {
    events.clear();
    auto stream = start();
    Check(stream->queue->TryPush(make(stream->Take())), "The ring admits a record");
    static_cast<void>(stream->Take());
    static_cast<void>(stream->Take());
    stream->queue->NoteNumbersSentByMojo(1);
    for (int index = 0; index < 3; ++index) {
      stream->host->CaptureRendererTarget({}, "", "");
    }
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(IsStreamEnd(events.back(), reb::NativeStreamEndReason::kCleanStop, 1, 3, 0, 0, 1, 123),
          "A page that counted one Mojo send explains one number however many arrived");
  }

  // A reconfiguration ends the stream where the browser's close says it ended,
  // not where the page's word says: takes the closed queue refused moved that
  // word, and the next span must still begin right after the last number of
  // this one. The records those takes stood for are reported once the page
  // has gone on to the new queue.
  {
    events.clear();
    auto stream = start();
    Check(stream->queue->TryPush(make(stream->Take())), "The ring admits a record");
    stream->host->Configure(kSession, kMask, 200, false, true);
    Check(stream->Take() == 0 && stream->Take() == 0 && stream->Take() == 0,
          "The closed stream issues no number");
    Check(stream->queue->ClosedTakes() == 3, "The closed queue counts the takes it refused");
    auto next_mapping = stream->client.region.Map();
    auto* const next_queue = static_cast<reb::NativeProbeQueue*>(next_mapping.memory());
    const std::size_t before = events.size();
    stream->host->EventsAvailable();
    Check(gap_weight(
              std::vector(events.begin() + static_cast<std::ptrdiff_t>(before), events.end())) == 0,
          "Nothing is reported while the page has not gone on to the new queue");
    stream->counter.Bind(next_queue);
    Check(next_queue->FirstSequence() == 2,
          "The next span begins right after the last number of this one, whatever the word says");
    stream->host->EventsAvailable();
    Check(gap_weight(
              std::vector(events.begin() + static_cast<std::ptrdiff_t>(before), events.end())) == 3,
          "The three records between the spans are reported as lost once the page went on");
    stream->host->EventsAvailable();
    Check(gap_weight(
              std::vector(events.begin() + static_cast<std::ptrdiff_t>(before), events.end())) == 3,
          "They are reported once");
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
  }

  // A stream that ends for good reports no interval: nothing followed it.
  {
    events.clear();
    auto stream = start();
    Check(stream->queue->TryPush(make(stream->Take())), "The ring admits a record");
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(stream->Take() == 0 && stream->Take() == 0, "The closed stream issues no number");
    stream->host.reset();
    Check(gap_weight(events) == 0, "A stream that ended for good has no interval to report");
  }

  session.active = false;
  session.emitted = {};
  session.exclusions.clear();
  std::cout << "PASS production NativeProbeHost against a hostile page: positions, claims and "
               "numbers it writes bound no loop, change no count in its favour, and another "
               "process's records are refused\n";
}
