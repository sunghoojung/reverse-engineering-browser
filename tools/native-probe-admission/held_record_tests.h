// Two more things a renderer holds until a later record of the page, at the end
// of a stream: the cookie reads that were no power of two, and the reasons that
// are given once and met a full ring. The session, its ring and its IO thread
// are those of stream_end_tests.h, with the production cookie sink beside them.
#pragma once

#include <map>

#include "compiled_script_tests.h"
#include "script_cookie_tests.h"
#include "source_storage_tests.h"
#include "stream_end_tests.h"
#include "wasm_skip_tests.h"

namespace {
constexpr auto kNetworkOnly = reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kNetwork);
constexpr std::int64_t kHeldLength = 2'000'000'000;
constexpr std::string_view kUnwrittenReads = "native_script_cookie_reads_unwritten";

class ThreadIs final {
 public:
  explicit ThreadIs(const int id) : saved_(std::exchange(base::test_thread_id, id)) {}
  ~ThreadIs() { base::test_thread_id = saved_; }
  ThreadIs(const ThreadIs&) = delete;
  ThreadIs& operator=(const ThreadIs&) = delete;

 private:
  const int saved_;
};

// A session whose only category is Network, with the content opt-in. The page
// reads one jar with one cookie, in a frame of the caller's choice.
class CookieSession final {
 public:
  explicit CookieSession(const std::uint64_t length_ns = 0)
      : session(kNetworkOnly, false, length_ns, /*capture_content=*/true) {
    scenario = StackScenario{};
    scenario.result = reb::NativeRequestStackWalkResult::kNoScript;
    assert(reb::NativeScriptCookieSink::IsEnabled() && StreamEndSession::Asks() == 1);
  }
  ~CookieSession() { scenario = StackScenario{}; }
  CookieSession(const CookieSession&) = delete;
  CookieSession& operator=(const CookieSession&) = delete;

  static void Read(const std::uint64_t frame, const std::uint32_t times = 1) {
    for (std::uint32_t read = 0; read < times; ++read)
      reb::NativeScriptCookieSink::Get().RecordDocumentCookieGet("sid=17", frame);
  }
  // The reads that the records stored since the last call count, by frame, and
  // the thread that each frame's last record names. Every read is counted once
  // as itself and once for the name it returned.
  void Take() {
    std::map<std::uint64_t, std::uint32_t> names;
    std::map<std::uint64_t, std::uint32_t> itself;
    records = 0;
    for (const NativeProbeEvent& event : session.Events()) {
      if (event.header.type == reb::NativeProbeType::kGap) {
        assert(event.header.category == reb::NativeProbeCategory::kNetwork &&
               event.header.frame_id == 0 && event.header.session_id == 80);
        gaps.emplace_back(PayloadText(event));
        continue;
      }
      const auto value = ScriptCookie(event);
      assert(value.api == 2 && value.string_length == 6);
      (reb::IsScriptCookieReadRecord(value) ? itself : names)[event.header.frame_id] += value.count;
      threads[event.header.frame_id] = event.header.thread_id;
      ++records;
    }
    assert(names == itself);
    for (const auto& [frame, count] : itself)
      reads[frame] += count;
  }
  void Close() {
    session.queue().Close();
    transport.Disable();
    Take();
  }

  StreamEndSession session;
  std::map<std::uint64_t, std::uint32_t> reads;
  std::map<std::uint64_t, std::uint32_t> threads;
  std::vector<std::string> gaps;
  std::size_t records = 0;
};

// Nine reads are recorded at the 1st, 2nd, 4th and 8th. The ninth is written at
// a stop by hand, while the queue is open, and the table goes on counting.
void CookieRemaindersReachAStoppedQueue() {
  {
    // A queue that is closed first refuses it: what a stop did before.
    CookieSession page;
    CookieSession::Read(5, 9);
    StreamEndSession::Answer(false);
    AdvanceIoThread(kLastCountSettle);
    page.Close();
    assert(page.reads[5] == 8 && page.gaps.empty());
  }
  CookieSession page;
  {
    const ThreadIs reader(31);
    CookieSession::Read(5, 9);
  }
  {
    const ThreadIs reader(32);
    CookieSession::Read(6, 3);
    CookieSession::Read(7, 2);
  }
  page.Take();
  assert(page.reads[5] == 8 && page.reads[6] == 2 && page.reads[7] == 2);
  StreamEndSession::Answer(true);
  page.Take();
  assert(page.records == 0 && !page.session.queue().LastCountsWritten());
  AdvanceIoThread(kLastCountSettle);
  assert(page.session.queue().LastCountsWritten() && last_count_frame_lookups == 0);
  page.threads.clear();
  page.Take();
  // One record for the read and one for its name, of the thread that read.
  assert(page.records == 4 && page.reads[5] == 9 && page.reads[6] == 3 && page.reads[7] == 2);
  assert(page.threads.size() == 2 && page.threads[5] == 31 && page.threads[6] == 32);
  // Another page process keeps the browser waiting, and this page reads on.
  CookieSession::Read(5, 3);
  AdvanceIoThread(kLastCountSettle);
  page.Take();
  assert(page.records == 2 && page.reads[5] == 12);
  // The read is still recorded by itself at a power of two.
  CookieSession::Read(5, 4);
  page.Take();
  assert(page.records == 2 && page.reads[5] == 16);
  AdvanceIoThread(kLastCountSettle);
  page.Close();
  assert(page.records == 0 && page.gaps.empty());
  std::puts(
      "PASS the cookie reads no record counts yet are written before a stop closes the queue");
}

// The time limit: nothing is admitted after it, so the reads go out before.
void CookieRemaindersAreWrittenBeforeTheTimeLimit() {
  CookieSession page(kHeldLength);
  CookieSession::Read(5, 7);
  AdvanceIoThread(kHeldLength - kLastCountLead);
  page.Take();
  assert(page.reads[5] == 4);
  AdvanceIoThread(kLastCountSettle);
  page.Take();
  assert(page.reads[5] == 7);
  // Cookies are read up to the limit.
  for (std::int64_t left = kLastCountLead - 2 * kLastCountSettle; left > 0;
       left -= kLastCountSettle) {
    CookieSession::Read(5, 1);
    AdvanceIoThread(kLastCountSettle);
  }
  AdvanceIoThread(kLastCountSettle);
  assert(base::TestIoTaskRunner::tasks.empty());
  page.Close();
  assert(page.reads[5] == 7 + (kLastCountLead / kLastCountSettle - 2) && page.gaps.empty());
  std::puts("PASS the cookie reads no record counts yet are written before a time limit");
}

// A page thread that stops in the wake-up its own record sends, with the lock or
// the held record it has at that moment.
class StopsInItsWakeUp final {
 public:
  template <class Page>
  StopsInItsWakeUp(NativeProbeQueue& queue, Page page) {
    queue.ClearNotificationPending();
    page_ = std::thread([page] {
      reb::mojom::NativeProbeHost::events_available_hook = [] {
        reb::mojom::NativeProbeHost::events_available_hook = nullptr;
        held_ = true;
        held_.notify_all();
        release_.wait(false);
      };
      page();
      reb::mojom::NativeProbeHost::events_available_hook = nullptr;
    });
    held_.wait(false);
  }
  ~StopsInItsWakeUp() { Release(); }
  StopsInItsWakeUp(const StopsInItsWakeUp&) = delete;
  StopsInItsWakeUp& operator=(const StopsInItsWakeUp&) = delete;
  void Release() {
    if (!page_.joinable())
      return;
    release_ = true;
    release_.notify_all();
    page_.join();
    held_ = false;
    release_ = false;
  }

 private:
  inline static std::atomic<bool> held_{false};
  inline static std::atomic<bool> release_{false};
  std::thread page_;
};

// The read table's lock is taken: read 3 waits in it, and read 4 is due as a
// record, which is sent under the lock.
class PageHoldsTheTable final {
 public:
  explicit PageHoldsTheTable(NativeProbeQueue& queue)
      : page_((CookieSession::Read(5, 3), queue), [] { CookieSession::Read(5, 1); }) {}
  void Release() { page_.Release(); }

 private:
  StopsInItsWakeUp page_;
};

void CookieRemaindersNeverWaitForThePage() {
  constexpr std::int64_t kNamedAfter = 150'000'000;
  const std::vector<std::string> named{std::string(kUnwrittenReads)};
  {
    // The table comes free while the browser waits: every read is written.
    CookieSession page;
    CookieSession::Read(6, 3);
    PageHoldsTheTable holder(page.session.queue());
    StreamEndSession::Answer(true);
    for (std::int64_t waited = 0; waited < kNamedAfter; waited += kLastCountSettle) {
      AdvanceIoThread(kLastCountSettle);
      assert(!page.session.queue().LastCountsWritten());
    }
    holder.Release();
    AdvanceIoThread(kLastCountSettle);
    assert(page.session.queue().LastCountsWritten());
    page.Close();
    assert(page.reads[5] == 4 && page.reads[6] == 3 && page.gaps.empty());
  }
  {
    // It never does: one gap names the reads, and the browser waits no longer.
    CookieSession page;
    CookieSession::Read(6, 3);
    PageHoldsTheTable holder(page.session.queue());
    StreamEndSession::Answer(true);
    AdvanceIoThread(kLastCountSettle);
    for (std::int64_t waited = kLastCountSettle; waited < kNamedAfter; waited += kLastCountSettle)
      AdvanceIoThread(kLastCountSettle);
    assert(!page.session.queue().LastCountsWritten());
    // The gap itself waits for room.
    std::vector<NativeProbeEvent> stored = page.session.Events();
    Fill(page.session.queue());
    AdvanceIoThread(kLastCountSettle);
    assert(!page.session.queue().LastCountsWritten());
    static_cast<void>(Drain(page.session.queue()));
    AdvanceIoThread(kLastCountSettle);
    assert(page.session.queue().LastCountsWritten());
    AdvanceIoThread(kLastCountSettle);
    page.session.queue().Close();
    holder.Release();
    transport.Disable();
    page.Take();
    assert(page.gaps == named && page.records == 0);
    for (const auto& event : stored)
      assert(event.header.type == reb::NativeProbeType::kScriptCookie);
  }
  {
    // The next session has a gap of its own, here before a time limit: only the
    // last passes before it give up.
    CookieSession page(kHeldLength);
    PageHoldsTheTable holder(page.session.queue());
    AdvanceIoThread(kHeldLength - kLastCountLead);
    std::int64_t left = kLastCountLead;
    for (; left > 60'000'000; left -= kLastCountSettle)
      AdvanceIoThread(kLastCountSettle);
    std::size_t gaps = 0;
    const auto count_gaps = [&] {
      for (const auto& event : page.session.Events())
        gaps += event.header.type == reb::NativeProbeType::kGap;
    };
    count_gaps();
    assert(gaps == 0);
    for (; left > 0; left -= kLastCountSettle)
      AdvanceIoThread(kLastCountSettle);
    count_gaps();
    assert(gaps == 1);
    page.session.queue().Close();
    holder.Release();
  }
  std::puts(
      "PASS a page thread that has the cookie table is never waited for: its reads are written "
      "once it lets go, or named by one gap");
}

// A full ring refuses a remainder: it stays in the table and is written when
// there is room, however many keys wait.
void CookieRemaindersWaitForRoom() {
  constexpr std::uint64_t kFrames = 200;
  CookieSession page;
  for (std::uint64_t frame = 1; frame <= kFrames; ++frame)
    CookieSession::Read(frame, 3);
  page.Take();
  // Room for some of them only.
  Fill(page.session.queue());
  NativeProbeEvent event;
  for (int room = 0; room < 150; ++room)
    assert(page.session.queue().TryPop(event));
  StreamEndSession::Answer(true);
  AdvanceIoThread(kLastCountSettle);
  AdvanceIoThread(kLastCountSettle);
  assert(!page.session.queue().LastCountsWritten());
  std::vector<NativeProbeEvent> events = page.session.Events();
  assert(std::ranges::count_if(events, [](const auto& stored) {
           return stored.header.type == reb::NativeProbeType::kScriptCookie;
         }) == 150);
  AdvanceIoThread(kLastCountSettle);
  assert(page.session.queue().LastCountsWritten());
  const auto rest = page.session.Events();
  events.insert(events.end(), rest.begin(), rest.end());
  std::map<std::pair<std::uint64_t, bool>, std::uint32_t> written;
  for (const auto& stored : events) {
    if (stored.header.type != reb::NativeProbeType::kScriptCookie)
      continue;
    const auto value = ScriptCookie(stored);
    written[{stored.header.frame_id, reb::IsScriptCookieReadRecord(value)}] += value.count;
  }
  assert(written.size() == 2 * kFrames &&
         std::ranges::all_of(written, [](const auto& entry) { return entry.second == 1; }));
  page.Close();
  assert(page.records == 0 && page.gaps.empty());
  std::puts("PASS cookie reads that meet a full ring at the end are written once there is room");
}

// The page's thread reads on while the IO thread writes: no read is lost and
// none is counted twice.
void CookieRemaindersOfARunningPage() {
  std::uint64_t total = 0;
  for (unsigned round = 0; round < 30; ++round) {
    CookieSession page;
    std::atomic<std::uint32_t> made{0};
    std::atomic<bool> stop{false};
    std::thread reader([&] {
      while (!stop.load(std::memory_order_relaxed)) {
        CookieSession::Read(5 + made.load(std::memory_order_relaxed) % 7, 1);
        made.fetch_add(1, std::memory_order_release);
      }
    });
    while (made.load(std::memory_order_acquire) < 100 + round) {
    }
    StreamEndSession::Answer(true);
    // The gap for a table that is never free has no place here.
    for (int pass = 0; pass < 10; ++pass)
      AdvanceIoThread(kLastCountSettle);
    stop = true;
    reader.join();
    AdvanceIoThread(kLastCountSettle);
    page.Close();
    std::uint64_t counted = 0;
    for (const auto& [frame, reads] : page.reads)
      counted += reads;
    assert(counted == made.load() && page.gaps.empty() && page.session.queue().DroppedCount() == 0);
    total += counted;
  }
  std::cout << "PASS a page that reads cookies all the time has each of its " << total
            << " reads counted once\n";
}

// What names one held reason, whole: it is written later with these unchanged.
struct HeldReason final {
  std::string reason;
  std::uint32_t thread = 0;
  std::uint64_t frame = 0;
  std::uint64_t time = 0;
  friend auto operator<=>(const HeldReason&, const HeldReason&) = default;
};
std::vector<HeldReason> Reasons(const std::vector<NativeProbeEvent>& events) {
  std::vector<HeldReason> reasons;
  std::uint64_t previous = 0;
  for (const auto& event : events) {
    assert(event.header.session_id == 80 && event.header.sequence_number > previous);
    previous = event.header.sequence_number;
    if (event.header.type == reb::NativeProbeType::kGap ||
        event.header.type == reb::NativeProbeType::kArtifactCaptureFailed) {
      reasons.push_back({std::string(PayloadText(event)), event.header.thread_id,
                         event.header.frame_id, event.header.monotonic_time_ns});
    }
  }
  std::ranges::sort(reasons);
  return reasons;
}
void CompiledBeforeArming(const std::uint64_t epoch, const std::uint32_t slot) {
  sink.NoteNativeJsDispatchStatus(epoch, slot,
                                  reb::NativeJsDispatchSiteStatus::kCompiledBeforeArming);
}
// A thread that gives three JavaScript dispatch reasons to a full ring and ends.
// The browser empties the ring only after that.
std::vector<HeldReason> RefuseReasonsOnAnEndedThread(StreamEndSession& session, const int thread) {
  Fill(session.queue());
  std::uint64_t at = 0;
  std::thread([&] {
    base::test_thread_id = thread;
    const auto epoch = sink.NativeJsDispatchEpoch();
    assert(epoch != 0);
    at = static_cast<std::uint64_t>(base::test_now_ns.load());
    for (int again = 0; again < 2; ++again) {
      sink.NoteNativeJsDispatchInputUnavailable(epoch, 77);
      CompiledBeforeArming(epoch, 3);
      CompiledBeforeArming(epoch, 255);
    }
  }).join();
  static_cast<void>(Drain(session.queue()));
  const auto id = static_cast<std::uint32_t>(thread);
  return {{"native_js_dispatch_input_unavailable", id, 77, at},
          {"native_js_dispatch_site_255_compiled_before_arming", id, 0, at},
          {"native_js_dispatch_site_3_compiled_before_arming", id, 0, at}};
}

void HeldReasonsOfAnEndedThreadAreWritten() {
  {
    // What a stop did before: the thread took them with it.
    StreamEndSession session(kVmOnly);
    static_cast<void>(RefuseReasonsOnAnEndedThread(session, 41));
    StreamEndSession::Answer(false);
    session.queue().Close();
    transport.Disable();
    assert(session.Events().empty());
  }
  for (const std::int64_t length : {std::int64_t{0}, kHeldLength}) {
    StreamEndSession session(kVmOnly, false, static_cast<std::uint64_t>(length));
    auto held = RefuseReasonsOnAnEndedThread(session, 41);
    if (length != 0) {
      AdvanceIoThread(length - kLastCountLead);
    } else {
      StreamEndSession::Answer(true);
    }
    assert(session.Events().empty() && !session.queue().LastCountsWritten());
    // A ring that is still full keeps them.
    Fill(session.queue());
    AdvanceIoThread(kLastCountSettle);
    assert(Drain(session.queue()) == reb::kNativeProbeQueueCapacity &&
           !session.queue().LastCountsWritten());
    AdvanceIoThread(kLastCountSettle);
    assert(Reasons(session.Events()) == held && last_count_frame_lookups == 0);
    assert(session.queue().LastCountsWritten() == (length == 0));
    // The page makes another one while another process is waited for.
    held = RefuseReasonsOnAnEndedThread(session, 42);
    AdvanceIoThread(kLastCountSettle);
    session.queue().Close();
    transport.Disable();
    assert(Reasons(session.Events()) == held);
  }
  std::puts(
      "PASS the reasons a full ring refused are written before the queue closes, with the thread, "
      "frame and time of the thread that gave them and is gone");
}

// No end is needed: the next record the ring takes brings them along, from
// whatever thread and of whatever kind.
void HeldReasonsFollowTheNextRecord() {
  StreamEndSession session(reb::kAllNativeProbeCategoryMask);
  const auto held = RefuseReasonsOnAnEndedThread(session, 43);
  sink.RecordApiCall(kRuntime, "Math.acos");
  const auto events = session.Events();
  assert(events.size() == 4 && events[0].header.type == reb::NativeProbeType::kApiCall &&
         Reasons(events) == held);
  sink.RecordApiCall(kRuntime, "Math.acos");
  assert(session.Events().size() == 1);
  // A reason that is given again before that writes them too.
  Fill(session.queue());
  assert(!sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kWorker));
  static_cast<void>(Drain(session.queue()));
  assert(sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kWorker));
  assert(Reasons(session.Events()).size() == 1);
  assert(sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kWorker));
  assert(session.Events().empty());
  std::puts("PASS a reason that a full ring refused follows the next record the ring takes, once");
}

// Another thread is in the middle of writing a held reason: the page's word
// waits for it, and nobody waits for the thread.
void HeldReasonsThatAreBeingWritten() {
  StreamEndSession session(reb::kAllNativeProbeCategoryMask);
  Fill(session.queue());
  CompiledBeforeArming(sink.NativeJsDispatchEpoch(), 3);
  static_cast<void>(Drain(session.queue()));
  StopsInItsWakeUp page(session.queue(), [] {
    assert(sink.WriteHeldCounts(sink.RuntimeCaptureGeneration()) ==
           reb::NativeProbeSink::HeldCounts::kWritten);
  });
  StreamEndSession::Answer(true);
  AdvanceIoThread(kLastCountSettle);
  AdvanceIoThread(kLastCountSettle);
  assert(!session.queue().LastCountsWritten());
  page.Release();
  AdvanceIoThread(kLastCountSettle);
  assert(session.queue().LastCountsWritten() && Reasons(session.Events()).size() == 1);
  std::puts("PASS a stop waits for a held reason that another thread is writing");
}

// A held reason belongs to its session: a queue that is replaced while it is
// open takes it, and a closed one keeps it from nobody else.
void HeldReasonsBelongToOneSession() {
  {
    StreamEndSession session(kVmOnly);
    const auto held = RefuseReasonsOnAnEndedThread(session, 44);
    transport.Disable();
    assert(Reasons(session.Events()) == held);
  }
  {
    StreamEndSession session(kVmOnly);
    static_cast<void>(RefuseReasonsOnAnEndedThread(session, 45));
    session.queue().Close();
  }
  StreamEndSession session(reb::kAllNativeProbeCategoryMask);
  sink.RecordApiCall(kRuntime, "Math.acos");
  StreamEndSession::Answer(true);
  AdvanceIoThread(kLastCountSettle);
  assert(session.queue().LastCountsWritten() && session.Events().size() == 1);
  std::puts("PASS a held reason is written into its own session or into none");
}

// The table is bounded. A reason that finds it full is given again at its
// thread's next occasion, as every refused reason was before.
void HeldReasonsPastTheirSlots() {
  constexpr std::uint32_t kThreads = 4;
  StreamEndSession session(kVmOnly);
  const auto epoch = sink.NativeJsDispatchEpoch();
  Fill(session.queue());
  for (std::uint32_t thread = 0; thread < kThreads; ++thread) {
    std::thread([&] {
      base::test_thread_id = static_cast<int>(60 + thread);
      for (std::uint32_t slot = 0; slot < reb::kNativeJsDispatchSiteLimit; ++slot)
        CompiledBeforeArming(epoch, slot);
    }).join();
  }
  std::thread([&] {
    base::test_thread_id = 70;
    CompiledBeforeArming(epoch, 9);
    static_cast<void>(Drain(session.queue()));
    CompiledBeforeArming(epoch, 9);
    CompiledBeforeArming(epoch, 9);
  }).join();
  const auto reasons = Reasons(session.Events());
  assert(reasons.size() == kThreads * reb::kNativeJsDispatchSiteLimit + 1 &&
         std::ranges::adjacent_find(reasons) == reasons.end());
  assert(std::ranges::count(reasons, 70U, &HeldReason::thread) == 1);
  std::puts("PASS 1,024 reasons are held at once and one more is given again by its thread");
}

// Every reason a renderer gives only once, refused by a full ring.
void EveryReasonGivenOnceIsHeld() {
  sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
  const std::array<std::uint8_t, 11> module{0, 97, 115, 109, 1, 0, 0, 0, 0x0e, 0, 0};
  StreamEndSession session(reb::kAllNativeProbeCategoryMask, false, 0, /*capture_content=*/true);
  sink.ConfigureNativeWasmGuest(GuestTestAdapter(module), &GuestCapture, &GuestHost);
  const auto generation = sink.RuntimeCaptureGeneration();
  // The renderer's whole credit is with the browser, so no other text is sent.
  sink.RecordCompiledScript(CreditHog(900));
  static_cast<void>(session.Events());
  Fill(session.queue());
  const auto at = static_cast<std::uint64_t>(base::test_now_ns.load());
  {
    const ThreadIs page(51);
    for (int again = 0; again < 2; ++again) {
      assert(!sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kWorker));
      assert(!sink.NoteNativeWasmIndirectScope(reb::NativeWasmScopeGap::kWorklet));
      sink.RecordNativeWasmDispatch(7, 0, "", kSkipModule, 0, 8, 1, 2, 9, 10);
      sink.RecordNativeWasmIndirect({});
      EnterWasm();
      sink.ReportWasmTrap(reb::NativeWasmExecutionReason::kSignatureMismatch,
                          reb::NativeWasmExecutionBounds::kNone, false, 9, false, 0, 7, 8, "", 9,
                          10, kSkipModule);
      LeaveWasm();
      sink.InvalidateNativeWasmGuest({0, 0, 414, 8, 0, 0, nullptr, &GuestRead, &GuestCopy});
      assert(!sink.RuntimeBufferHasSignal(generation, 7, 8, 32, 99, false));
    }
    // These two follow the record that they explain, which takes the last place.
    NativeProbeEvent taken;
    for (std::uint32_t again = 0; again < 2; ++again) {
      assert(session.queue().TryPop(taken));
      sink.RecordCompiledScript(
          CompiledScript(NativeCompiledScriptKind::kScript, 901 + again, ScriptBytes(77, 1000)));
      assert(session.queue().TryPop(taken));
      scenario = StackScenario{};
      scenario.depth = 2;
      scenario.scripts = 1 + again;
      scenario.seed = 9300 + again;
      reb::NativeScriptCookieSink::Get().RecordDocumentCookieSet("a=b", 5);
      scenario = StackScenario{};
    }
  }
  static_cast<void>(Drain(session.queue()));
  StreamEndSession::Answer(true);
  AdvanceIoThread(kLastCountSettle);
  assert(session.queue().LastCountsWritten());
  const auto reasons = Reasons(session.Events());
  std::vector<std::string> names;
  for (const auto& held : reasons) {
    assert(held.thread == 51 && held.time == at);
    names.push_back(held.reason);
  }
  const std::vector<std::string> expected{"compiled_script_source_backlog",
                                          "native_guest_runtime_identity_unavailable",
                                          "native_wasm_dispatch_input_unavailable",
                                          "native_wasm_dispatch_worker_unsupported",
                                          "native_wasm_execution_input_unavailable",
                                          "native_wasm_indirect_input_unavailable",
                                          "native_wasm_indirect_worklet_unsupported",
                                          "runtime_script_classification_unavailable",
                                          "stack_script_source_backlog"};
  assert(names == expected);
  // A complete recording says once that a wait for that credit ran out. The
  // worker that waited is gone when there is room.
  ConfigureCompiledScripts(true, /*complete_recording=*/true);
  answer_compiled_sources_stored = false;
  sink.RecordCompiledScript(CreditHog(910));
  compiled_reasons_find_it_full = true;
  RecordOnWorker(911, ScriptBytes(78, 1000));
  assert(GapsNamed("complete_recording_credit_wait_expired") == 0);
  compiled_reasons_find_it_full = false;
  assert(sink.WriteHeldCounts(sink.RuntimeCaptureGeneration()) ==
         reb::NativeProbeSink::HeldCounts::kWritten);
  assert(GapsNamed("complete_recording_credit_wait_expired") == 1);
  const auto expired = std::ranges::find_if(compiled_events, [](const auto& event) {
    return PayloadText(event) == "complete_recording_credit_wait_expired";
  });
  assert(expired->header.thread_id == 2 &&
         expired->header.category == reb::NativeProbeCategory::kArtifact);
  transport.Disable();
  sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
  std::puts("PASS each kind of reason that is given once is held when a full ring refuses it");
}

// The omitted count of the window that a stop ends meets a full ring. Its drop
// count says only that one record is missing, so the count is held.
void TheLastOmittedCountIsHeld() {
  constexpr std::uint32_t kSteps = 3'000;
  StreamEndSession session(reb::kAllNativeProbeCategoryMask);
  const SkipSite site{false, 0, 8, nullptr};
  for (std::uint32_t step = 0; step < kSteps; ++step)
    SkipStep(site, 1);
  std::uint64_t named = 0;
  for (const auto& event : session.Events())
    named += event.header.type == reb::NativeProbeType::kWasmDispatchOverflow;
  Fill(session.queue());
  StreamEndSession::Answer(true);
  AdvanceIoThread(kLastCountSettle);
  assert(!session.queue().LastCountsWritten());
  static_cast<void>(Drain(session.queue()));
  AdvanceIoThread(kLastCountSettle);
  assert(session.queue().LastCountsWritten());
  const auto omitted = ReadDispatchOverflow(One(session.queue())).omitted_count;
  assert(omitted + named + reb::kNativeWasmDispatchSampleBudget == kSteps);
  AdvanceIoThread(kLastCountSettle);
  assert(session.Events().empty());
  std::puts("PASS the omitted count of the last window is held when a full ring refuses it");
}
}  // namespace
