// What the sink holds until a later record of the page, at the end of a stream:
// the dispatch samples over their budget and the invocation gaps a full ring
// refused. The page of these cases makes no such later record. The real sink,
// transport and queue run; the test answers the renderer's ask as the browser
// does and plays the renderer's IO thread, on a thread of its own.
// held_record_tests.h has the other records and reads that are held.
#pragma once

#include "js_dispatch_tests.h"
#include "js_invocation_tests.h"

namespace {
constexpr auto kLastCountSettle =
    static_cast<std::int64_t>(reb::NativeProbeSink::kNativeWasmFinalCountSettleNs);
constexpr auto kLastCountLead =
    static_cast<std::int64_t>(reb::NativeProbeSink::kNativeWasmFinalCountLeadNs);
constexpr auto kVmOnly = reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kVm);

// Frame lookups enter V8, which the IO thread has no isolate for.
std::atomic<unsigned> last_count_frame_lookups{0};

template <class Work>
void OnIoThread(const Work work) {
  std::thread([work] {
    blink::test_frame_hook = [] { ++last_count_frame_lookups; };
    work();
  }).join();
}
void AdvanceIoThread(const std::int64_t ns) {
  base::test_now_ns += ns;
  OnIoThread([] { base::RunIoTasks(/*only_due=*/true); });
}

// What one stream stored of the two counts.
struct StoredCounts final {
  std::uint64_t samples = 0;
  std::uint64_t over_budget = 0;
  std::vector<std::string> gaps;
};

class StreamEndSession final {
 public:
  explicit StreamEndSession(const std::uint64_t mask,
                            const bool every_record = false,
                            const std::uint64_t length_ns = 0,
                            const bool capture_content = false) {
    reb::NativeWasmSampleBudgetPolicy policy;
    policy.every_record = every_record;
    sink.SetNativeWasmSampleBudgetPolicy(policy);
    transport.Disable();
    base::TestIoTaskRunner::tasks.clear();
    reb::mojom::NativeProbeHost::stream_end_waiters.clear();
    base::test_now_ns = kStart;
    last_count_frame_lookups = 0;
    transport.Configure(
        80, mask, length_ns ? static_cast<std::uint64_t>(kStart) + length_ns : kForever, false,
        {queue_.get(), sizeof(NativeProbeQueue)}, 7, {}, JsSiteRecords(kJsSites),
        InvocationRecords(kInvocationSites), false, capture_content);
    epoch_ = sink.NativeJsInvocationEpoch();
    AdvanceIoThread(0);
  }
  ~StreamEndSession() {
    transport.Disable();
    base::TestIoTaskRunner::tasks.clear();
    reb::mojom::NativeProbeHost::stream_end_waiters.clear();
    sink.SetNativeWasmSampleBudgetPolicy({});
    base::test_now_ns = saved_now_;
  }
  StreamEndSession(const StreamEndSession&) = delete;
  StreamEndSession& operator=(const StreamEndSession&) = delete;

  NativeProbeQueue& queue() { return *queue_; }
  static std::size_t Asks() { return reb::mojom::NativeProbeHost::stream_end_waiters.size(); }
  static void Answer(const bool write_counts) {
    OnIoThread([&] { reb::mojom::NativeProbeHost::stream_end_waiters.at(0)(write_counts); });
  }
  // What the browser reads: whether something of this kind goes with the page
  // process if it ends now.
  [[nodiscard]] bool Holds(const reb::NativeHeld kind) const {
    return (queue_->Held() & reb::NativeHeldBit(kind)) != 0;
  }
  static void Sample(const std::uint64_t count) {
    reb::NativeVmDispatchSamplePayload sample;
    sample.finding_id = 1;
    sample.investigation_id = 2;
    sample.interpreter_artifact_id = 3;
    for (std::uint64_t index = 0; index < count; ++index)
      sink.RecordVmDispatchSample(sample);
  }
  // The ring is full while `note` runs, then the browser empties it.
  template <class Note>
  void HoldGap(const Note note) {
    static_cast<void>(Take());
    Fill(*queue_);
    note(epoch_);
    static_cast<void>(Drain(*queue_));
  }
  void HoldInputGap() {
    HoldGap(
        [](const std::uint64_t epoch) { sink.NoteNativeJsInvocationInputUnavailable(epoch, 0); });
  }
  // What the ring holds, as it is.
  std::vector<NativeProbeEvent> Events() {
    std::vector<NativeProbeEvent> events;
    NativeProbeEvent event;
    while (queue_->IsClosed() ? queue_->TryPopClosed(event) == NativeProbeQueue::ClosedPop::kPopped
                              : queue_->TryPop(event))
      events.push_back(event);
    return events;
  }
  // The same, added to what was taken before.
  const StoredCounts& Take() {
    for (const NativeProbeEvent& event : Events()) {
      if (event.header.type == reb::NativeProbeType::kVmDispatchSample) {
        ++stored_.samples;
      } else if (event.header.artifact_id == 3) {
        assert(event.header.type == reb::NativeProbeType::kGap && event.header.session_id == 80);
        stored_.over_budget += reb::NativeProbeDropWeight(event);
      } else {
        stored_.gaps.emplace_back(InvocationGap(event));
      }
    }
    return stored_;
  }
  const StoredCounts& Close() {
    queue_->Close();
    transport.Disable();
    return Take();
  }

 private:
  static constexpr std::int64_t kStart = 100'000'000'000;
  const std::int64_t saved_now_ = base::test_now_ns.load();
  const std::unique_ptr<NativeProbeQueue> queue_ = std::make_unique<NativeProbeQueue>();
  std::uint64_t epoch_ = 0;
  StoredCounts stored_;
};
const std::vector<std::string> kHeldInputGap{"native_js_invocation_input_unavailable"};

// A capture stopped by hand: both counts reach the queue while it is open, from
// the IO thread, in every session that has the VM category.
void HeldCountsReachAStoppedQueue() {
  struct Kind final {
    std::uint64_t mask;
    bool every_record;
  };
  constexpr std::uint64_t kOver = 40;
  constexpr std::uint64_t kBudget = reb::kNativeVmDispatchSampleBudget;
  for (const Kind kind : {Kind{reb::kAllNativeProbeCategoryMask, false},
                          Kind{reb::kAllNativeProbeCategoryMask, true}, Kind{kVmOnly, false}}) {
    {
      // A queue that is closed first refuses both: what a stop did before.
      StreamEndSession session(kind.mask, kind.every_record);
      session.HoldInputGap();
      StreamEndSession::Sample(kBudget + kOver);
      StreamEndSession::Answer(false);
      AdvanceIoThread(kLastCountSettle);
      assert(session.queue().Held() != 0);
      const StoredCounts& stored = session.Close();
      assert(stored.samples == kBudget && stored.over_budget == 0 && stored.gaps.empty());
    }
    StreamEndSession session(kind.mask, kind.every_record);
    assert(StreamEndSession::Asks() == 1);
    session.HoldInputGap();
    StreamEndSession::Sample(kBudget + kOver);
    StreamEndSession::Answer(true);
    // Sampling ended with the answer: a later step is neither kept nor counted.
    StreamEndSession::Sample(5);
    assert(session.queue().Held() != 0);
    AdvanceIoThread(kLastCountSettle);
    assert(session.queue().Held() == 0 && last_count_frame_lookups == 0);
    {
      const StoredCounts& stored = session.Take();
      assert(stored.samples == kBudget && stored.over_budget == kOver &&
             stored.gaps == kHeldInputGap);
    }
    // Another page process keeps the browser waiting, and this page still runs.
    session.HoldGap([](const std::uint64_t epoch) {
      sink.NoteNativeJsInvocationSettleUnavailable(epoch, 0, 2);
    });
    AdvanceIoThread(kLastCountSettle);
    const StoredCounts& stored = session.Close();
    assert(stored.samples == kBudget && stored.over_budget == kOver && stored.gaps.size() == 2 &&
           stored.gaps[1] == "native_js_invocation_settle_unavailable");
    // The closed queue ends the writing: nothing is posted again.
    AdvanceIoThread(kLastCountSettle);
    AdvanceIoThread(kLastCountSettle);
    assert(std::ranges::none_of(base::TestIoTaskRunner::tasks,
                                [](const auto& task) { return task.delay_ms == 10; }));
  }
  // Any category can have a record that a full ring refused, so every session
  // asks. One that counted no step has nothing to settle and answers at once.
  StreamEndSession session(reb::kAllNativeProbeCategoryMask & ~kVmOnly);
  assert(StreamEndSession::Asks() == 1);
  StreamEndSession::Answer(true);
  assert(session.queue().Held() == 0 && session.Events().empty());
  std::puts(
      "PASS the held dispatch count and invocation gaps of a stopped capture are written "
      "before its queue closes, whether or not it paces its Wasm records");
}

// A ring that is full when the last counts are due: the gap is tried again, and
// the browser hears that all is written only when it is.
void HeldCountsWaitForRoom() {
  StreamEndSession session(kVmOnly);
  session.HoldInputGap();
  Fill(session.queue());
  StreamEndSession::Answer(true);
  AdvanceIoThread(kLastCountSettle);
  AdvanceIoThread(kLastCountSettle);
  assert(session.queue().Held() != 0);
  static_cast<void>(Drain(session.queue()));
  AdvanceIoThread(kLastCountSettle);
  assert(session.queue().Held() == 0 && session.Close().gaps == kHeldInputGap);
  std::puts("PASS a held gap that meets a full ring at the end is written once there is room");
}

// The time limit: nothing is admitted after it, so the counts go out before.
void HeldCountsAreWrittenBeforeTheTimeLimit() {
  constexpr std::int64_t kLength = 2'000'000'000;
  for (const bool every_record : {false, true}) {
    StreamEndSession session(reb::kAllNativeProbeCategoryMask, every_record, kLength);
    session.HoldInputGap();
    StreamEndSession::Sample(reb::kNativeVmDispatchSampleBudget + 9);
    AdvanceIoThread(kLength - kLastCountLead);
    // Paced or not, dispatch sampling is over. Only paced Wasm sampling is too.
    StreamEndSession::Sample(7);
    assert(sink.IsNativeWasmDispatchEnabled() == every_record);
    assert(session.Take().over_budget == 0 && session.Take().gaps.empty());
    AdvanceIoThread(kLastCountSettle);
    assert(session.Take().over_budget == 9 && session.Take().gaps == kHeldInputGap);
    // Calls are recorded up to the limit, so a gap can still be held.
    session.HoldGap([](const std::uint64_t epoch) {
      sink.NoteNativeJsInvocationSettleUnavailable(epoch, 0, 2);
    });
    AdvanceIoThread(kLastCountSettle);
    assert(session.Take().gaps.size() == 2);
    AdvanceIoThread(kLastCountLead);
    assert(base::TestIoTaskRunner::tasks.empty() && last_count_frame_lookups == 0);
    const StoredCounts& stored = session.Close();
    assert(stored.over_budget == 9 && stored.gaps.size() == 2);
  }
  std::puts("PASS the held dispatch count and invocation gaps are written before a time limit");
}

// The page's thread never leaves its loop. Every step it made before the stop is
// a sample or in the count, and each held gap is written exactly once however
// the page's thread and the IO thread share the held stack.
void HeldCountsOfARunningPage() {
  std::uint64_t total = 0;
  constexpr std::uint32_t kSlots = 500;
  for (unsigned round = 0; round < 40; ++round) {
    StreamEndSession session(kVmOnly);
    session.HoldGap([](const std::uint64_t epoch) {
      using Status = reb::NativeJsInvocationSiteStatus;
      for (std::uint32_t slot = 0; slot < kSlots; ++slot) {
        sink.NoteNativeJsInvocationStatus(epoch, slot, Status::kCompiledBeforeArming);
        sink.NoteNativeJsInvocationStatus(epoch, slot, Status::kUnsupportedFunction);
      }
    });
    std::atomic<std::uint64_t> made{0};
    std::atomic<bool> calls{false};
    std::atomic<bool> stop{false};
    std::thread page([&] {
      const auto epoch = sink.NativeJsInvocationEpoch();
      bool called = false;
      while (!stop.load(std::memory_order_relaxed)) {
        StreamEndSession::Sample(1);
        made.fetch_add(1, std::memory_order_release);
        // A later record of the page writes what is held too: in every second
        // round, while the IO thread does.
        if (!called && calls.load(std::memory_order_relaxed)) {
          sink.NoteNativeJsInvocationInputUnavailable(epoch, 0);
          called = true;
        }
      }
    });
    while (made.load(std::memory_order_acquire) < 2'000 + round * 100) {
    }
    const std::uint64_t before = made.load(std::memory_order_acquire);
    StreamEndSession::Answer(true);
    // The settle time, on a clock that both threads read.
    const std::uint64_t seen = made.load(std::memory_order_acquire);
    while (made.load(std::memory_order_acquire) < seen + 2) {
    }
    calls = round % 2 != 0;
    AdvanceIoThread(kLastCountSettle);
    while (session.queue().Held() != 0)
      AdvanceIoThread(kLastCountSettle);
    session.queue().Close();
    const std::uint64_t after = seen + 1;
    stop = true;
    page.join();
    StoredCounts stored = session.Close();
    const std::uint64_t accounted = stored.samples + stored.over_budget;
    assert(accounted >= before && accounted <= after);
    std::erase(stored.gaps, kHeldInputGap[0]);
    std::ranges::sort(stored.gaps);
    assert(stored.gaps.size() == 2 * kSlots &&
           std::ranges::adjacent_find(stored.gaps) == stored.gaps.end());
    total += accounted;
  }
  std::cout << "PASS a page that never leaves its loop has its held counts written at a stop: "
            << total << " steps accounted for and every held gap written once\n";
}
}  // namespace
