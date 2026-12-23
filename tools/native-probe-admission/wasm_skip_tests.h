// Generated code that skips a refused br_table or call_indirect step instead
// of calling this sink (V8 patches 0037 and 0041). The cells, the windows and
// the scope are the real ones out of those patches; `SkipStep` plays the
// instructions Liftoff emits. A run with skips must leave the same records, in
// the same order, as a run whose every step calls.
#pragma once

#include "wasm_backlog_tests.h"

struct SkipSite final {
  bool indirect = false;
  std::uint32_t function = 0;
  std::uint32_t offset = 8;
  // Null always calls, as every step did before.
  std::shared_ptr<v8::internal::wasm::RebWasmDispatchCell> cell;
};
std::shared_ptr<v8::internal::wasm::RebWasmDispatchCell> SkipCell() {
  return std::make_shared<v8::internal::wasm::RebWasmDispatchCell>();
}
std::uint64_t skip_calls = 0;
// Plays a full queue: the browser took nothing.
bool skip_queue_full = false;
// Runs before the browser answers for an event of the sink.
void (*skip_on_event)(const NativeProbeEvent&) = nullptr;
std::uint64_t skip_drops = 0;
reb::NativeProbeEmitStatus RecordSkipEvent(const NativeProbeEvent& event,
                                           std::uint64_t generation) noexcept {
  if (skip_on_event)
    skip_on_event(event);
  if (skip_queue_full) {
    ++skip_drops;
    return reb::NativeProbeEmitStatus::kQueueFull;
  }
  return RecordBacklogEvent(event, generation);
}
// Records of the two streams in the order they were sent.
std::vector<std::array<std::uint64_t, 7>> skip_records;
template <class Observation>
void KeepSkipRecord(const std::uint64_t stream, const Observation& observation) {
  skip_records.push_back({stream, observation.header.sequence_number,
                          observation.header.monotonic_time_ns, observation.sample_index,
                          observation.function_index, observation.module_byte_offset,
                          observation.module_bytes.size()});
}
bool SkipDispatch(const reb::NativeWasmDispatchObservation& observation, std::uint64_t) noexcept {
  KeepSkipRecord(0, observation);
  return true;
}
bool SkipIndirect(const reb::NativeWasmIndirectObservation& observation, std::uint64_t) noexcept {
  KeepSkipRecord(1, observation);
  return true;
}

constexpr std::array<std::uint8_t, 24> kSkipModule{
    0, 97, 115, 109, 1, 0, 0, 0, 0x0e, 2, 0, 0, 0x0e, 2, 0, 0, 0x11, 0, 0, 0, 0x11, 0, 0, 0};

// The document's isolate, unless the caller plays a worker's: what its callback
// does is `worker_gap` for this stream and nothing else.
void SkipStep(const SkipSite& site,
              const std::uint32_t value,
              const std::optional<reb::NativeWasmScopeGap> worker_gap = {}) {
  auto& hooks = v8::internal::Isolate::TryGetCurrent()->reb_wasm_hooks();
  if (site.cell) {
    const auto& shared = site.indirect ? hooks.windows->call_indirect : hooks.windows->br_table;
    const auto window = shared.load(std::memory_order_relaxed);
    for (const auto& skipped_in : site.cell->skipped_in) {
      if (skipped_in.load(std::memory_order_relaxed) != window)
        continue;
      auto& skipped = site.indirect ? hooks.skipped.call_indirect : hooks.skipped.br_table;
      skipped.store(skipped.load(std::memory_order_relaxed) + 1, std::memory_order_relaxed);
      return;
    }
  }
  ++skip_calls;
  const bool enabled =
      site.indirect ? sink.IsNativeWasmIndirectEnabled() : sink.IsNativeWasmDispatchEnabled();
  if (!enabled)
    return;
  using Stream = v8::internal::wasm::RebWasmDispatchStream;
  const v8::internal::wasm::RebWasmDispatchSkipScope scope(
      hooks, site.indirect ? Stream::kCallIndirect : Stream::kBrTable, site.cell.get());
  if (worker_gap) {
    static_cast<void>(site.indirect ? sink.NoteNativeWasmIndirectScope(*worker_gap)
                                    : sink.NoteNativeWasmDispatchScope(*worker_gap));
    return;
  }
  if (!site.indirect) {
    sink.RecordNativeWasmDispatch(7, 8, "https://owned.test/skip.wasm", kSkipModule, site.function,
                                  site.offset, value, 2, 9, 10);
    return;
  }
  reb::NativeWasmIndirectObservation indirect;
  indirect.header.frame_id = 8;
  indirect.execution_context_id = 7;
  indirect.document_token_high = 9;
  indirect.document_token_low = 10;
  indirect.source_url = "https://owned.test/skip.wasm";
  indirect.module_bytes = kSkipModule;
  indirect.module_byte_offset = site.offset;
  indirect.function_index = site.function;
  indirect.slot = value;
  indirect.resolution = reb::NativeWasmIndirectResolution::kNull;
  assert(reb::IsValidNativeWasmIndirectInput(indirect));
  sink.RecordNativeWasmIndirect(indirect);
}

// The browser's IO thread: runs each of the sink's timers when it is due.
struct SkipClock final {
  static void Advance(const std::int64_t ns) {
    base::test_now_ns += ns;
    base::RunIoTasks(/*only_due=*/true);
  }
};

struct SkipRun final {
  std::vector<std::array<std::uint64_t, 7>> records;
  std::vector<std::array<std::uint64_t, 5>> events;
  std::vector<std::string> payloads;
  std::uint64_t drops = 0;
  std::uint64_t calls = 0;
  std::uint64_t omitted = 0;
  bool operator==(const SkipRun& other) const {
    return records == other.records && events == other.events && payloads == other.payloads &&
           drops == other.drops && omitted == other.omitted;
  }
};

// Names the first difference, which the assertion after it cannot.
void ReportSkipDifference(const SkipRun& called, const SkipRun& skipped) {
  if (called == skipped)
    return;
  std::cerr << "called: " << called.records.size() << " records, " << called.events.size()
            << " events, " << called.drops << " drops, " << called.omitted
            << " omitted; skipped: " << skipped.records.size() << " records, "
            << skipped.events.size() << " events, " << skipped.drops << " drops, "
            << skipped.omitted << " omitted\n";
  for (std::size_t at = 0; at < std::min(called.events.size(), skipped.events.size()); ++at) {
    if (called.events[at] == skipped.events[at] && called.payloads[at] == skipped.payloads[at])
      continue;
    std::cerr << "event " << at << ": time " << called.events[at][1] << " and "
              << skipped.events[at][1] << ", type " << called.events[at][2] << " and "
              << skipped.events[at][2] << "\n";
    return;
  }
}

constexpr std::uint32_t kSkipFunctions = 24;
SkipRun RunSkipWorkload(const reb::NativeWasmSampleBudgetPolicy& policy,
                        const bool skips,
                        const std::uint64_t seed) {
  const auto saved_now = base::test_now_ns.load();
  base::test_now_ns = 70'000'000'000;
  base::RunIoTasks();
  sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
  sink.SetNativeWasmSampleBudgetPolicy(policy);
  sink.SetNativeWasmDispatchEmitter(&SkipDispatch);
  sink.SetNativeWasmIndirectEmitter(&SkipIndirect);
  // The session ends in the fifth window.
  const std::uint64_t expires = 74'100'000'000;
  sink.SetEmitters(&RecordSkipEvent, &HoldBacklogArtifact, 60, reb::kAllNativeProbeCategoryMask,
                   expires, false, &BacklogFrame);
  backlog_events.clear();
  skip_records.clear();
  skip_calls = skip_drops = 0;
  skip_queue_full = false;
  std::vector<SkipSite> sites;
  for (std::uint32_t function = 0; function < kSkipFunctions; ++function) {
    for (const bool indirect : {false, true}) {
      for (std::uint32_t second = 0; second < 2; ++second)
        sites.push_back(
            {indirect, function, (indirect ? 16U : 8U) + second * 4, skips ? SkipCell() : nullptr});
    }
  }
  std::uint64_t state = seed;
  const auto random = [&state] {
    state ^= state << 13;
    state ^= state >> 7;
    state ^= state << 17;
    return state;
  };
  for (std::uint32_t step = 0; step < 400'000; ++step) {
    const std::uint64_t draw = random();
    // Most steps are of a few hot instructions; the rest are spread out. Site 6
    // is much hotter than site 7 of the same function, so it meets its own cap
    // well before the function's fills.
    constexpr std::array<std::size_t, 12> kHot{4, 5, 6, 6, 6, 6, 6, 6, 6, 7, 8, 9};
    const std::size_t hot = kHot[(draw >> 8) % kHot.size()];
    const std::size_t site = (draw & 7) != 0 ? hot : (draw >> 16) % sites.size();
    // A window lasts about 90,000 steps. The queue is full over the start of
    // every other one, so its gaps, its identities and the count of the window
    // before it are refused, and the first two are tried again.
    skip_queue_full = step > 10'000 && (step + 2'000) % 180'000 < 6'000;
    if (step == 180'000)
      sink.ResetNativeWasmSampleBudgets();
    // Content that nobody has copied out yet holds the whole credit across
    // the start of a window, so its first records cannot carry their module,
    // and comes back inside the window: the same instructions are kept again.
    if (step % 90'000 == 85'000) {
      sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
      HoldArtifactCredit(kCredit);
    }
    if (step > 90'000 && step % 90'000 == 25'000)
      sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
    SkipClock::Advance(static_cast<std::int64_t>(2'000 + (draw >> 32) % 18'000));
    SkipStep(sites[site], static_cast<std::uint32_t>(draw >> 40));
  }
  skip_queue_full = false;
  assert(static_cast<std::uint64_t>(base::test_now_ns.load()) > expires);
  assert(!sink.IsNativeWasmDispatchEnabled());
  // Nothing is skipped once the session has expired.
  const auto calls = skip_calls;
  SkipStep(sites[4], 1);
  assert(skip_calls == calls + 1);

  SkipRun run;
  std::uint64_t first = std::numeric_limits<std::uint64_t>::max();
  for (const auto& event : backlog_events)
    first = std::min(first, event.header.sequence_number);
  for (const auto& record : skip_records)
    first = std::min(first, record[1]);
  for (auto record : skip_records) {
    record[1] -= first;
    run.records.push_back(record);
  }
  for (const auto& event : backlog_events) {
    run.events.push_back({event.header.sequence_number - first, event.header.monotonic_time_ns,
                          static_cast<std::uint64_t>(event.header.type), event.header.frame_id,
                          event.header.thread_id});
    run.payloads.emplace_back(PayloadText(event));
    if (event.header.type == reb::NativeProbeType::kWasmDispatchOverflow)
      run.omitted += ReadDispatchOverflow(event).omitted_count;
    if (event.header.type == reb::NativeProbeType::kWasmIndirectOverflow)
      run.omitted += ReadIndirectOverflow(event).omitted_count;
  }
  run.drops = skip_drops;
  run.calls = skip_calls;
  sink.SetNativeWasmDispatchEmitter(nullptr);
  sink.SetNativeWasmIndirectEmitter(nullptr);
  sink.SetEmitters(nullptr, nullptr, 0, 0, 0);
  sink.SetNativeWasmSampleBudgetPolicy({});
  sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
  base::RunIoTasks();
  base::test_now_ns = saved_now;
  return run;
}

void NativeWasmSkipsLeaveTheSameRecords() {
  reb::NativeWasmSampleBudgetPolicy window_only;
  reb::NativeWasmSampleBudgetPolicy per_function;  // The default session.
  per_function.samples_per_function = reb::kNativeWasmDefaultSamplesPerFunction;
  reb::NativeWasmSampleBudgetPolicy filtered = per_function;
  filtered.function_deny_count = 1;
  filtered.function_deny[0] = 2;
  filtered.samples_per_indirect_site = 40;
  reb::NativeWasmSampleBudgetPolicy per_site;
  per_site.samples_per_indirect_site = 40;
  std::uint64_t called = 0, calls_before = 0;
  std::size_t compared = 0;
  for (const auto& policy : {window_only, per_function, filtered, per_site}) {
    for (const std::uint64_t seed : {0x9e3779b97f4a7c15ULL, 0xd1b54a32d192ed03ULL, 77ULL}) {
      const SkipRun every_call = RunSkipWorkload(policy, false, seed);
      const SkipRun skipping = RunSkipWorkload(policy, true, seed);
      ReportSkipDifference(every_call, skipping);
      assert(every_call == skipping);
      assert(every_call.records.size() > 2'000 && every_call.omitted > 50'000 &&
             every_call.drops != 0);
      assert(skipping.calls < every_call.calls);
      called += skipping.calls;
      calls_before += every_call.calls;
      compared += every_call.records.size() + every_call.events.size();
    }
  }
  std::cout << "PASS skipped Wasm steps leave the same records: " << compared
            << " records, gaps, identities and omitted counts equal in order, bytes, sequence "
               "and time; "
            << calls_before << " calls became " << called << "\n";
}

// The timer, the turnover and a reset end the skips while another thread runs
// the loop. No order of them may leave skips open past the last deadline, and
// each step is either a call or a skip.
void NativeWasmSkipsEndFromAnotherThread() {
  const auto saved_now = base::test_now_ns.load();
  base::test_now_ns = 90'000'000'000;
  base::RunIoTasks();
  sink.SetNativeWasmDispatchEmitter(&SkipDispatch);
  sink.SetEmitters(&RecordSkipEvent, &HoldBacklogArtifact, 61, reb::kAllNativeProbeCategoryMask,
                   kForever, false, &BacklogFrame);
  auto* const window = &v8::GetWasmDispatchWindows(v8::WasmDispatchGroup::kDocument)->br_table;
  std::uint64_t skipped = 0;
  skip_records.clear();
  skip_records.reserve(1'000'000);
  backlog_events.clear();
  backlog_events.reserve(200'000);
  skip_calls = 0;
  std::atomic<bool> stop{false};
  std::uint64_t steps = 0;
  std::thread loop([&] {
    const SkipSite site{false, 0, 8, SkipCell()};
    while (!stop.load(std::memory_order_relaxed)) {
      SkipStep(site, 1);
      ++steps;
    }
    skipped = v8::internal::Isolate::TryGetCurrent()->reb_wasm_hooks().skipped.br_table.load();
  });
  for (unsigned turn = 0; turn < 200; ++turn) {
    const auto spin = std::chrono::steady_clock::now() + std::chrono::microseconds(turn * 5);
    while (std::chrono::steady_clock::now() < spin) {
    }
    if (turn % 3 == 0)
      sink.ResetNativeWasmSampleBudgets();
    base::test_now_ns += static_cast<std::int64_t>(reb::kNativeWasmSampleWindowNs);
    base::RunIoTasks();
  }
  // The clock stands still in a window whose deadline has not passed: skips
  // open. After the deadline of every armed window they are closed for good.
  const auto opened = std::chrono::steady_clock::now() + std::chrono::seconds(20);
  while (window->load() == 0 && std::chrono::steady_clock::now() < opened)
    std::this_thread::yield();
  assert(window->load() != 0);
  base::RunIoTasks();
  // A step that was opening them when the deadline ran closes them itself.
  while (window->load() != 0 && std::chrono::steady_clock::now() < opened)
    std::this_thread::yield();
  stop = true;
  loop.join();
  assert(window->load() == 0);
  assert(steps == skip_calls + skipped);
  sink.SetNativeWasmDispatchEmitter(nullptr);
  sink.SetEmitters(nullptr, nullptr, 0, 0, 0);
  sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
  base::RunIoTasks();
  base::test_now_ns = saved_now;
  std::cout << "PASS skips end from another thread: " << steps << " steps, " << skip_calls
            << " calls, none skipped past the last deadline\n";
}

// A session of its own for one short case, on the clock of the test.
class SkipSession final {
 public:
  SkipSession(const std::uint64_t id,
              const std::uint64_t length_ns,
              const bool every_record = false) {
    base::test_now_ns = 100'000'000'000;
    base::RunIoTasks();
    sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
    reb::NativeWasmSampleBudgetPolicy policy;
    if (every_record) {
      policy.every_record = true;
    } else {
      policy.samples_per_function = 4;
      policy.function_deny_count = 1;
      policy.function_deny[0] = 2;
    }
    sink.SetNativeWasmSampleBudgetPolicy(policy);
    sink.SetNativeWasmDispatchEmitter(&SkipDispatch);
    sink.SetNativeWasmIndirectEmitter(&SkipIndirect);
    sink.SetEmitters(&RecordSkipEvent, &HoldBacklogArtifact, id, reb::kAllNativeProbeCategoryMask,
                     100'000'000'000 + length_ns, false, &BacklogFrame);
    backlog_events.clear();
    skip_records.clear();
    skip_calls = skip_drops = 0;
    skip_queue_full = false;
  }
  ~SkipSession() {
    skip_on_event = nullptr;
    skip_queue_full = false;
    sink.SetNativeWasmDispatchEmitter(nullptr);
    sink.SetNativeWasmIndirectEmitter(nullptr);
    sink.SetEmitters(nullptr, nullptr, 0, 0, 0);
    sink.SetNativeWasmSampleBudgetPolicy({});
    sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
    base::RunIoTasks();
    base::test_now_ns = saved_now_;
  }
  static std::vector<std::uint32_t> Omitted() {
    std::vector<std::uint32_t> counts;
    for (const auto& event : backlog_events) {
      if (event.header.type != reb::NativeProbeType::kWasmDispatchOverflow)
        continue;
      if (const auto count = ReadDispatchOverflow(event).omitted_count; count != 0)
        counts.push_back(count);
    }
    return counts;
  }
  static std::size_t Gaps(const std::string_view reason) {
    return static_cast<std::size_t>(
        std::count_if(backlog_events.begin(), backlog_events.end(), [&](const auto& event) {
          return event.header.type == reb::NativeProbeType::kGap && PayloadText(event) == reason;
        }));
  }

 private:
  const std::int64_t saved_now_ = base::test_now_ns.load();
};
constexpr std::uint32_t kKept = 4;  // The cap of a function above.
constexpr std::uint32_t kRingLimit = static_cast<std::uint32_t>(reb::kWasmOverflowRingLimit);

// The last window of a session that ends at its limit is counted: the count
// goes out before the limit, after which nothing is admitted.
void NativeWasmFinalWindowIsCounted() {
  constexpr std::uint64_t kLength = 2'500'000'000;
  constexpr auto kLead = reb::NativeProbeSink::kNativeWasmFinalCountLeadNs;
  constexpr std::uint32_t kSteps = 5'000;
  for (const bool skips : {false, true}) {
    const SkipSession session(62, kLength);
    const SkipSite site{false, 0, 8, skips ? SkipCell() : nullptr};
    // Into the third window, which the session's limit cuts short.
    for (unsigned window = 0; window < 3; ++window) {
      for (std::uint32_t step = 0; step < kSteps; ++step)
        SkipStep(site, 1);
      if (window < 2)
        SkipClock::Advance(1'000'000'000);
    }
    assert(SkipSession::Omitted().size() == 2);
    SkipClock::Advance(static_cast<std::int64_t>(500'000'000 - kLead));
    assert(!sink.IsNativeWasmDispatchEnabled() && !sink.IsNativeWasmIndirectEnabled());
    SkipClock::Advance(
        static_cast<std::int64_t>(reb::NativeProbeSink::kNativeWasmFinalCountSettleNs));
    const std::vector<std::uint32_t> each(3, kSteps - kKept - kRingLimit);
    assert(SkipSession::Omitted() == each);
    // Nothing is left for the disable, which comes after the limit.
    SkipClock::Advance(static_cast<std::int64_t>(kLead));
    sink.SetEmitters(nullptr, nullptr, 0, 0, 0);
    assert(SkipSession::Omitted() == each);
    if (skips)
      assert(skip_calls == 3 * (kKept + kRingLimit + 1));
  }
  // A session that keeps every record omits none, so it samples to its limit.
  const SkipSession session(62, kLength, /*every_record=*/true);
  SkipClock::Advance(static_cast<std::int64_t>(kLength - 1));
  assert(sink.IsNativeWasmDispatchEnabled() && sink.IsNativeWasmIndirectEnabled());
  SkipClock::Advance(1);
  assert(!sink.IsNativeWasmDispatchEnabled() && !sink.IsNativeWasmIndirectEnabled());
  std::puts("PASS the last Wasm window of a timed session is counted before its limit");
}

// The window that is open when a capture is stopped by hand is counted too: the
// browser says so on the renderer's IO thread, waits for the counts, and only
// then closes the queue. The page's thread is in its loop all the time, through
// the production transport and queue.
void NativeWasmStoppedWindowIsCounted() {
  using Host = reb::mojom::NativeProbeHost;
  constexpr auto kSettle =
      static_cast<std::int64_t>(reb::NativeProbeSink::kNativeWasmFinalCountSettleNs);
  const auto saved_now = base::test_now_ns.load();
  base::test_now_ns = 100'000'000'000;
  // A configuration has its own queue. A renderer keeps every mapping; here the
  // one before is kept, for an answer that comes late.
  std::unique_ptr<NativeProbeQueue> queue;
  std::unique_ptr<NativeProbeQueue> previous;
  const auto configure = [&](const bool every_record) {
    reb::NativeWasmSampleBudgetPolicy policy;
    policy.every_record = every_record;
    policy.samples_per_function = every_record ? 0 : kKept;
    sink.SetNativeWasmSampleBudgetPolicy(policy);
    base::RunIoTasks();
    Host::stream_end_waiters.clear();
    transport.Disable();
    previous = std::exchange(queue, std::make_unique<NativeProbeQueue>());
    transport.Configure(70, reb::kAllNativeProbeCategoryMask, kForever, false,
                        {queue.get(), sizeof(*queue)}, 7);
    base::RunIoTasks(/*only_due=*/true);
  };
  // Everything of the queue, as the browser's last drain takes it: how many
  // omitted executions its records of each stream count, and how many name one.
  struct Counted final {
    std::uint64_t omitted[2]{};
    std::uint64_t identities[2]{};
  };
  const auto close_queue = [&] {
    Counted counted;
    queue->Close();
    NativeProbeEvent event;
    while (queue->TryPopClosed(event) == NativeProbeQueue::ClosedPop::kPopped) {
      const bool indirect = event.header.type == reb::NativeProbeType::kWasmIndirectOverflow;
      if (!indirect && event.header.type != reb::NativeProbeType::kWasmDispatchOverflow)
        continue;
      const std::uint64_t omitted = indirect ? ReadIndirectOverflow(event).omitted_count
                                             : ReadDispatchOverflow(event).omitted_count;
      counted.omitted[indirect] += omitted;
      counted.identities[indirect] += omitted == 0;
    }
    transport.Disable();
    return counted;
  };
  constexpr std::uint32_t kSteps = 5'000;
  constexpr std::uint64_t kEach = kSteps - kKept - kRingLimit;
  for (const bool skips : {false, true}) {
    const SkipSite sites[] = {{false, 0, 8, skips ? SkipCell() : nullptr},
                              {true, 0, 16, skips ? SkipCell() : nullptr}};
    const auto steps = [&](const std::uint32_t count) {
      for (std::uint32_t step = 0; step < count; ++step) {
        for (const auto& site : sites)
          SkipStep(site, 1);
      }
    };
    // Any other end of the configuration changes nothing in the renderer, and a
    // queue that is closed first loses the open window: what a stop did before.
    configure(/*every_record=*/false);
    assert(Host::stream_end_waiters.size() == 1);
    steps(kSteps);
    SkipClock::Advance(1'000'000'000);
    steps(kSteps);
    Host::stream_end_waiters[0](false);
    base::RunIoTasks(/*only_due=*/true);
    SkipClock::Advance(kSettle);
    assert(sink.IsNativeWasmDispatchEnabled() && !queue->LastCountsWritten());
    Counted counted = close_queue();
    assert(counted.omitted[0] == kEach && counted.omitted[1] == kEach);

    // Stopped by hand: the open window is counted before the queue closes, and
    // an execution after the stop is neither kept nor counted.
    configure(/*every_record=*/false);
    steps(kSteps);
    SkipClock::Advance(1'000'000'000);
    steps(kSteps);
    Host::stream_end_waiters[0](true);
    assert(!sink.IsNativeWasmDispatchEnabled() && !sink.IsNativeWasmIndirectEnabled());
    steps(kSteps);
    assert(!queue->LastCountsWritten());
    SkipClock::Advance(kSettle);
    assert(queue->LastCountsWritten());
    counted = close_queue();
    for (const std::size_t stream : {0U, 1U}) {
      assert(counted.omitted[stream] == 2 * kEach && counted.identities[stream] == 2 * kRingLimit);
    }
  }

  // The answer of a configuration that was replaced ends nothing.
  configure(/*every_record=*/false);
  const auto old = Host::stream_end_waiters[0];
  configure(/*every_record=*/false);
  old(true);
  assert(sink.IsNativeWasmDispatchEnabled());
  static_cast<void>(close_queue());
  // A session that keeps every record omits none. It is asked for what else the
  // sink holds, and records until its queue closes.
  configure(/*every_record=*/true);
  assert(Host::stream_end_waiters.size() == 1);
  Host::stream_end_waiters[0](true);
  SkipClock::Advance(kSettle);
  assert(queue->LastCountsWritten() && sink.IsNativeWasmDispatchEnabled() &&
         sink.IsNativeWasmIndirectEnabled());
  static_cast<void>(close_queue());

  // While the page's thread runs its loop: every step before the stop is a
  // record, an identity or in the count, and none that came after the counts.
  std::uint64_t total = 0;
  for (unsigned round = 0; round < 40; ++round) {
    configure(/*every_record=*/false);
    std::atomic<std::uint64_t> made{0};
    std::atomic<bool> stop{false};
    std::thread page([&] {
      const SkipSite site{false, 0, 8, SkipCell()};
      while (!stop.load(std::memory_order_relaxed)) {
        SkipStep(site, 1);
        made.fetch_add(1, std::memory_order_release);
      }
    });
    while (made.load(std::memory_order_acquire) < 2'000 + round * 100) {
    }
    const std::uint64_t before = made.load(std::memory_order_acquire);
    Host::stream_end_waiters[0](true);
    // The settle time, on a clock that both threads read.
    const std::uint64_t seen = made.load(std::memory_order_acquire);
    while (made.load(std::memory_order_acquire) < seen + 2) {
    }
    SkipClock::Advance(kSettle);
    assert(queue->LastCountsWritten());
    const std::uint64_t after = made.load(std::memory_order_acquire) + 1;
    const Counted counted = close_queue();
    stop = true;
    page.join();
    const std::uint64_t accounted = kKept + counted.identities[0] + counted.omitted[0];
    assert(accounted >= before && accounted <= after);
    total += accounted;
  }
  sink.SetNativeWasmSampleBudgetPolicy({});
  sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
  base::RunIoTasks();
  base::test_posted_tasks.clear();
  Host::stream_end_waiters.clear();
  base::test_now_ns = saved_now;
  std::cout << "PASS the open Wasm window of a capture stopped by hand is counted before the "
               "queue closes: "
            << total << " steps of a running loop accounted for\n";
}

// A step is skipped only when the gap that names its reason is stored. Here
// the first refusal for a new reason meets a full ring; while the browser
// still holds that gap, another instruction is refused for the same reason,
// and then the browser refuses the gap.
void NativeWasmSkipNeedsARecordedGap() {
  for (const bool indirect : {false, true}) {
    const std::uint32_t at = indirect ? 16 : 8;
    const SkipSession session(63, 10'000'000'000);
    const SkipSite hot{indirect, 0, at, SkipCell()};
    const SkipSite denied{indirect, 2, at, SkipCell()};
    static SkipSite other;
    other = {indirect, 2, at, SkipCell()};
    for (std::uint32_t step = 0; step < 1'000; ++step)
      SkipStep(hot, 1);
    skip_on_event = [](const NativeProbeEvent& event) {
      if (event.header.type != reb::NativeProbeType::kGap)
        return;
      skip_on_event = nullptr;
      SkipStep(other, 1);
      skip_queue_full = true;
    };
    SkipStep(denied, 1);
    assert(skip_on_event == nullptr && skip_drops == 1);
    skip_queue_full = false;
    // Nothing has named these executions yet, so the next one still calls, and
    // is what stores the gap.
    const auto calls = skip_calls;
    SkipStep(other, 1);
    assert(skip_calls == calls + 1);
    assert(SkipSession::Gaps(indirect ? "native_wasm_indirect_filtered"
                                      : "native_wasm_dispatch_filtered") == 1);
    SkipStep(other, 1);
    assert(skip_calls == calls + 1);
  }
  std::puts("PASS no Wasm step is skipped before its gap is stored");
}

// Skips that no window can claim stay out of every count: those of an
// execution that read its window just before it closed, and those made between
// sessions.
void NativeWasmLateSkipsJoinNoWindow() {
  const SkipSite site{false, 0, 8, SkipCell()};
  constexpr std::uint32_t kSteps = 1'000;
  constexpr std::uint32_t kEach = kSteps - kKept - kRingLimit;
  auto& skipped = v8::internal::Isolate::TryGetCurrent()->reb_wasm_hooks().skipped.br_table;
  for (std::uint64_t id = 64; id < 66; ++id) {
    const SkipSession session(id, 10'000'000'000);
    for (unsigned window = 0; window < 2; ++window) {
      for (std::uint32_t step = 0; step < kSteps; ++step)
        SkipStep(site, 1);
      SkipClock::Advance(1'000'000'000);
      // Turns the window over, and is the first of the next one.
      sink.ResetNativeWasmSampleBudgets();
      skipped += 500;
    }
    assert((SkipSession::Omitted() == std::vector<std::uint32_t>{kEach, kEach}));
  }
  std::puts("PASS late skips join no window's count");
}

// Between sessions no step calls. In a worker or a worklet every step calls
// until the scope gap that says it is not observed is stored, and none after
// that for the rest of the session.
void NativeWasmUnobservedStepsNeverCall() {
  std::thread([] {
    using Gap = reb::NativeWasmScopeGap;
    const SkipSite sites[] = {{false, 0, 8, SkipCell()}, {true, 0, 16, SkipCell()}};
    const auto steps = [&](const std::uint32_t count, const std::optional<Gap> gap = {}) {
      const auto before = skip_calls;
      for (std::uint32_t step = 0; step < count; ++step) {
        for (const auto& site : sites)
          SkipStep(site, 1, gap);
      }
      return skip_calls - before;
    };
    assert(steps(1'000) == 0);
    for (const Gap gap : {Gap::kWorker, Gap::kWorklet}) {
      for (std::uint64_t id = 66; id < 68; ++id) {
        {
          const SkipSession session(id, 10'000'000'000);
          skip_queue_full = true;
          assert(steps(5, gap) == 10);
          skip_queue_full = false;
          assert(steps(1'000, gap) == 2);
          SkipClock::Advance(3'000'000'000);
          assert(steps(1'000, gap) == 0);
          assert(skip_records.empty() && backlog_events.size() == 2);
        }
        assert(steps(1'000, gap) == 0);
      }
    }
  }).join();
  // A worker's window is not the document's: in a new window of its own the
  // document's steps of the same code are records again.
  const SkipSession session(68, 10'000'000'000);
  const SkipSite site{false, 0, 8, SkipCell()};
  for (int step = 0; step < 1'000; ++step)
    SkipStep(site, 1);
  SkipClock::Advance(1'000'000'000);
  std::thread([&] {
    for (int step = 0; step < 1'000; ++step)
      SkipStep(site, 1, reb::NativeWasmScopeGap::kWorker);
  }).join();
  const auto calls = skip_calls;
  const auto records = skip_records.size();
  for (int step = 0; step < 3; ++step)
    SkipStep(site, 1);
  assert(skip_calls == calls + 3 && skip_records.size() == records + 3);
  std::puts("PASS unobserved Wasm steps call nothing");
}
