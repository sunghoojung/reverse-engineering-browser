// Generated code that skips a refused br_table or call_indirect step instead
// of calling this sink (V8 patch 0037). The table and the scope are the real
// ones out of that patch; `Step` plays the instructions Liftoff emits. A run
// with skips must leave the same records, in the same order, as a run whose
// every step calls.

struct SkipSite final {
  bool indirect = false;
  std::uint32_t function = 0;
  std::uint32_t offset = 8;
  std::uint32_t number = 0;  // 0 always calls, as every step did before.
};
constexpr v8::internal::Address kSkipIsolate = 0x1000;
std::uint64_t skip_calls = 0;
// Plays a full queue: the browser took nothing.
bool skip_queue_full = false;
std::uint64_t skip_drops = 0;
reb::NativeProbeEmitStatus RecordSkipEvent(const NativeProbeEvent& event,
                                           std::uint64_t generation) noexcept {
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

void SkipStep(const SkipSite& site, const std::uint32_t value) {
  using Table = v8::internal::wasm::RebWasmDispatchSkipTable;
  Table& table = site.indirect ? v8::internal::wasm::RebWasmCallIndirectSkips()
                               : v8::internal::wasm::RebWasmBrTableSkips();
  if (site.number != 0 &&
      table.sites[site.number % Table::kSites].load(std::memory_order_relaxed) ==
          table.shared.window.load(std::memory_order_relaxed) + site.number &&
      table.owner.load(std::memory_order_relaxed) == kSkipIsolate) {
    table.shared.skipped.store(table.shared.skipped.load(std::memory_order_relaxed) + 1,
                               std::memory_order_relaxed);
    return;
  }
  ++skip_calls;
  const bool enabled =
      site.indirect ? sink.IsNativeWasmIndirectEnabled() : sink.IsNativeWasmDispatchEnabled();
  if (!enabled)
    return;
  const v8::internal::wasm::RebWasmDispatchSkipScope scope(table, site.number, kSkipIsolate);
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

// The browser's IO thread: runs the sink's deadline at the time it asked for.
struct SkipClock final {
  std::optional<std::int64_t> due;
  void Advance(const std::int64_t ns) {
    base::test_now_ns += ns;
    if (due && base::test_now_ns.load() >= *due) {
      base::RunIoTasks();
      due.reset();
    }
  }
  void NoteTasks() {
    const std::lock_guard<std::mutex> hold(base::TestIoTaskRunner::lock);
    if (!due && !base::TestIoTaskRunner::tasks.empty())
      due = base::test_now_ns.load() + base::test_nanoseconds.load();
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
        sites.push_back({indirect, function, (indirect ? 16U : 8U) + second * 4,
                         skips ? v8::internal::wasm::AllocateRebWasmDispatchSite() : 0});
    }
  }
  SkipClock clock;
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
    clock.Advance(static_cast<std::int64_t>(2'000 + (draw >> 32) % 18'000));
    SkipStep(sites[site], static_cast<std::uint32_t>(draw >> 40));
    clock.NoteTasks();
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
  auto* const skips = v8::GetWasmBrTableDispatchSkips();
  const auto skipped_before = skips->skipped.load();
  skip_records.clear();
  skip_records.reserve(1'000'000);
  backlog_events.clear();
  backlog_events.reserve(200'000);
  skip_calls = 0;
  std::atomic<bool> stop{false};
  std::uint64_t steps = 0;
  std::thread loop([&] {
    const SkipSite site{false, 0, 8, v8::internal::wasm::AllocateRebWasmDispatchSite()};
    while (!stop.load(std::memory_order_relaxed)) {
      SkipStep(site, 1);
      ++steps;
    }
  });
  for (unsigned window = 0; window < 200; ++window) {
    const auto spin = std::chrono::steady_clock::now() + std::chrono::microseconds(window * 5);
    while (std::chrono::steady_clock::now() < spin) {
    }
    if (window % 3 == 0)
      sink.ResetNativeWasmSampleBudgets();
    base::test_now_ns += static_cast<std::int64_t>(reb::kNativeWasmSampleWindowNs);
    base::RunIoTasks();
  }
  // The clock stands still in a window whose deadline has not passed: skips
  // open. After the deadline of every armed window they are closed for good.
  const auto opened = std::chrono::steady_clock::now() + std::chrono::seconds(20);
  while (skips->window.load() == 0 && std::chrono::steady_clock::now() < opened)
    std::this_thread::yield();
  assert(skips->window.load() != 0);
  base::RunIoTasks();
  // A step that was opening them when the deadline ran closes them itself.
  while (skips->window.load() != 0 && std::chrono::steady_clock::now() < opened)
    std::this_thread::yield();
  stop = true;
  loop.join();
  assert(skips->window.load() == 0);
  assert(steps == skip_calls + (skips->skipped.load() - skipped_before));
  sink.SetNativeWasmDispatchEmitter(nullptr);
  sink.SetEmitters(nullptr, nullptr, 0, 0, 0);
  sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
  base::RunIoTasks();
  base::test_now_ns = saved_now;
  std::cout << "PASS skips end from another thread: " << steps << " steps, " << skip_calls
            << " calls, none skipped past the last deadline\n";
}
