// The queue's word of what a page process holds (NativeProbeQueue::Held). The
// browser asks for the last counts only while it is not 0, and what it still
// says when the queue is closed is lost and gets a gap. So it must be set for
// everything that is held and for nothing else, whatever threads hold and write
// at once. The session, its ring and its IO thread are those of
// stream_end_tests.h.
#pragma once

#include "held_record_tests.h"

namespace {
using reb::NativeHeld;

// Each kind: set by the first thing that is held, cleared by whatever writes the
// last one, and never set by a record that the ring took.
void TheHeldWordFollowsWhatIsHeld() {
  {
    CookieSession page;
    constexpr bool kHeldAfter[] = {false, false, true, false, true, true, true, false, true};
    for (const bool held : kHeldAfter) {
      CookieSession::Read(5, 1);
      assert(page.session.Holds(NativeHeld::kCookieReads) == held);
    }
    // Another key's record says nothing about this one.
    CookieSession::Read(6, 1);
    assert(page.session.Holds(NativeHeld::kCookieReads));
    // The ring refuses the remainder, so it is still held.
    page.Take();
    Fill(page.session.queue());
    StreamEndSession::Answer(true);
    assert(page.session.Holds(NativeHeld::kCookieReads));
    static_cast<void>(Drain(page.session.queue()));
    AdvanceIoThread(kLastCountSettle);
    assert(page.session.queue().Held() == 0);
  }
  {
    // A read whose names no record can hold is recorded at once.
    CookieSession page;
    std::string jar;
    for (std::size_t name = 0; name <= reb::kNativeScriptCookieReadNames; ++name)
      jar += "c" + std::to_string(name) + "=1; ";
    reb::NativeScriptCookieSink::Get().RecordDocumentCookieGet(jar, 5);
    assert(page.session.queue().Held() == 0);
  }
  {
    // Dispatch samples over their budget, which the next sample's gap or a stop
    // reports, and one that a full ring dropped with its weight.
    StreamEndSession session(kVmOnly);
    StreamEndSession::Sample(reb::kNativeVmDispatchSampleBudget);
    assert(session.queue().Held() == 0);
    StreamEndSession::Sample(1);
    assert(session.queue().Held() == reb::NativeHeldBit(NativeHeld::kSteps));
    StreamEndSession::Answer(true);
    assert(session.Holds(NativeHeld::kSteps));
    AdvanceIoThread(kLastCountSettle);
    assert(session.queue().Held() == 0);
  }
  for (const bool indirect : {false, true}) {
    // Executions a Wasm window omits: its next window or a stop has the count.
    StreamEndSession session(reb::kAllNativeProbeCategoryMask);
    const SkipSite site{indirect, 0, indirect ? 16U : 8U, nullptr};
    std::uint32_t steps = 0;
    while (session.queue().Held() == 0) {
      SkipStep(site, 1);
      static_cast<void>(session.Events());
      assert(++steps < 3'000);
    }
    assert(session.queue().Held() == reb::NativeHeldBit(NativeHeld::kSteps));
    base::test_now_ns += 1'000'000'000;
    SkipStep(site, 1);
    assert(session.queue().Held() == 0);
    // The records of this thread that wait for more leave before their queue goes.
    AdvanceIoThread(1'000'000'000);
  }
  {
    // A gap a full ring refused, of an invocation and of any other kind.
    StreamEndSession session(kVmOnly);
    session.HoldInputGap();
    assert(session.queue().Held() == reb::NativeHeldBit(NativeHeld::kReasons));
    StreamEndSession::Answer(true);
    assert(session.queue().Held() == 0 && session.Take().gaps == kHeldInputGap);
  }
  {
    StreamEndSession session(reb::kAllNativeProbeCategoryMask);
    static_cast<void>(RefuseReasonsOnAnEndedThread(session, 41));
    assert(session.queue().Held() == reb::NativeHeldBit(NativeHeld::kReasons));
    sink.RecordApiCall(kRuntime, "Math.acos");
    assert(session.queue().Held() == 0 && session.Events().size() == 4);
  }
  std::puts("PASS the queue says what a page process holds, for each kind and for nothing else");
}

// What the word must not say: that something of the time after the stream, or
// of another configuration, went with it.
void TheHeldWordIsOfItsOwnStream() {
  {
    // Nothing is admitted past the limit, so nothing is lost by its end either.
    // A read from before it stays held.
    CookieSession page(kHeldLength);
    CookieSession::Read(5, 4);
    base::test_now_ns += kHeldLength;
    CookieSession::Read(5, 1);
    CookieSession::Read(5, 1);
    assert(page.session.queue().Held() == 0);
  }
  {
    CookieSession page(kHeldLength);
    CookieSession::Read(5, 5);
    base::test_now_ns += kHeldLength;
    CookieSession::Read(5, 1);
    assert(page.session.Holds(NativeHeld::kCookieReads));
  }
  {
    // The last look before the limit is 2 ms before it, however the passes fall.
    CookieSession page(kHeldLength);
    AdvanceIoThread(kHeldLength - kLastCountLead);
    AdvanceIoThread(kLastCountSettle + 3'000'000);
    std::int64_t left = kLastCountLead - kLastCountSettle - 3'000'000;
    for (; left > 10'000'000; left -= 1'000'000)
      AdvanceIoThread(1'000'000);
    CookieSession::Read(5, 3);
    for (; left > 2'000'000; left -= 1'000'000) {
      assert(page.session.Holds(NativeHeld::kCookieReads) || left <= 8'000'000);
      // After the last of the regular passes.
      if (left == 5'000'000) {
        assert(page.session.queue().Held() == 0);
        CookieSession::Read(5, 2);
        assert(page.session.Holds(NativeHeld::kCookieReads));
      }
      AdvanceIoThread(1'000'000);
    }
    assert(page.session.queue().Held() == 0);
    page.Take();
    assert(page.reads[5] == 5);
  }
  {
    // A closed queue: the page runs on for a moment, and nothing of that counts.
    CookieSession page;
    CookieSession::Read(5, 2);
    page.session.queue().Close();
    CookieSession::Read(5, 1);
    assert(page.session.queue().Held() == 0);
  }
  // A count from before the close stays said when a later record would have had
  // it: with a cookie, with none, and through the Cookie Store.
  for (const auto read :
       {+[] { CookieSession::Read(5, 1); },
        +[] { reb::NativeScriptCookieSink::Get().RecordDocumentCookieGet({}, 5); },
        +[] {
          reb::NativeScriptCookieSink::Get().RecordCookieStore(
              reb::NativeScriptCookieApi::kCookieStoreGet, "sid", {});
        }}) {
    CookieSession page;
    for (int before = 0; before < 3; ++before)
      read();
    assert(page.session.Holds(NativeHeld::kCookieReads));
    page.session.queue().Close();
    read();
    assert(page.session.Holds(NativeHeld::kCookieReads));
    read();
    // Its queue takes no remainder any more, so the page process keeps none.
    transport.Disable();
    assert(page.session.Holds(NativeHeld::kCookieReads));
  }
  {
    // The same for a Wasm window that the page process closes too late.
    StreamEndSession session(reb::kAllNativeProbeCategoryMask);
    const SkipSite site;
    while (session.queue().Held() == 0) {
      SkipStep(site, 1);
      static_cast<void>(session.Events());
    }
    session.queue().Close();
    base::test_now_ns += 1'000'000'000;
    SkipStep(site, 1);
    assert(session.Holds(NativeHeld::kSteps));
    AdvanceIoThread(1'000'000'000);
  }
  {
    // What a closed queue did not take is none of the next one's.
    StreamEndSession session(kVmOnly);
    session.HoldInputGap();
    static_cast<void>(RefuseReasonsOnAnEndedThread(session, 42));
    StreamEndSession::Sample(reb::kNativeVmDispatchSampleBudget + 3);
    session.queue().Close();
  }
  {
    StreamEndSession session(reb::kAllNativeProbeCategoryMask);
    assert(session.queue().Held() == 0);
    sink.RecordApiCall(kRuntime, "Math.acos");
    assert(session.queue().Held() == 0 && session.Events().size() == 1);
  }
  std::puts("PASS the queue's held word is about its own stream, up to its end");
}

// A thread that is overtaken between its look and its change of the word: what
// the other one did stands, in both directions.
void TheHeldWordOfAnOvertakenThread() {
  StreamEndSession session(kVmOnly);
  auto& queue = session.queue();
  constexpr auto kKind = NativeHeld::kReasons;
  for (const bool holds_first : {true, false}) {
    bool holds = !holds_first;
    const auto look = [&holds] { return holds; };
    const auto recording = [] { return true; };
    queue.SayHeld(kKind, look, recording);
    assert(session.Holds(kKind) == holds);
    bool overtaken = false;
    holds = holds_first;
    // Called after the look and before the change.
    queue.SayHeld(kKind, look, [&] {
      if (!std::exchange(overtaken, true)) {
        holds = !holds_first;
        queue.SayHeld(kKind, look, recording);
      }
      return true;
    });
    assert(overtaken && session.Holds(kKind) == holds);
  }
  std::puts("PASS a thread that is overtaken leaves the queue's held word true");
}

// Threads that hold and write at once. When all of them are done, the word says
// what is true, in every round: nothing is left where the writers went on until
// all was written, and in the others whatever came after their one pass, which on
// a machine with few cores can be nothing in most of them.
void TheHeldWordOfManyThreads() {
  constexpr unsigned kRounds = 400;
  unsigned left_over = 0;
  for (unsigned round = 0; round < kRounds; ++round) {
    StreamEndSession session(kNetworkOnly | kVmOnly, false, 0, /*capture_content=*/true);
    const auto generation = sink.RuntimeCaptureGeneration();
    std::atomic<unsigned> ready{0};
    std::atomic<unsigned> holding{2};
    std::atomic<unsigned> writing{2};
    std::vector<std::thread> threads;
    const auto start = [&](const auto work) {
      threads.emplace_back([&ready, work] {
        ++ready;
        while (ready.load() < 5) {
        }
        work();
      });
    };
    Fill(session.queue());
    for (const std::uint32_t thread : {0U, 1U}) {
      start([thread, &holding] {
        CookieSession::Read(5 + thread, 3);
        CompiledBeforeArming(sink.NativeJsDispatchEpoch(), thread);
        sink.NoteNativeJsInvocationInputUnavailable(sink.NativeJsInvocationEpoch(), 0);
        StreamEndSession::Sample(20);
        --holding;
      });
    }
    // Every other round writes everything: room for it, and passes until one that
    // began after the last count was held leaves nothing. A word that stays true
    // for no reason ends the round as well, for the check below.
    const bool everything = round % 2 == 0;
    for (int writer = 0; writer < 2; ++writer) {
      start([generation, everything, &session, &holding, &writing] {
        bool done = false;
        for (unsigned pass = 0; !done && pass < 1'000'000; ++pass) {
          const bool all_held = holding.load() == 0;
          static_cast<void>(sink.WriteHeldCounts(generation));
          reb::NativeScriptCookieSink::Get().WriteRemainders(generation, /*last=*/false);
          done = !everything || (all_held && session.queue().Held() == 0);
          if (!done)
            std::this_thread::yield();
        }
        --writing;
      });
    }
    start([everything, &session, &writing] {
      NativeProbeEvent event;
      for (int room = 0; room < 40 || (everything && writing.load() != 0); ++room)
        static_cast<void>(session.queue().TryPop(event));
    });
    for (auto& thread : threads)
      thread.join();
    const std::uint64_t said = session.queue().Held();
    assert(!everything || said == 0);
    left_over += said != 0;
    // The truth is what a pass with room for everything still writes.
    static_cast<void>(session.Events());
    assert(sink.WriteHeldCounts(generation) == reb::NativeProbeSink::HeldCounts::kWritten);
    std::uint64_t written = 0;
    for (const auto& event : session.Events()) {
      const bool samples = event.header.artifact_id == 3;
      written |= reb::NativeHeldBit(samples ? NativeHeld::kSteps : NativeHeld::kReasons);
    }
    reb::NativeScriptCookieSink::Get().WriteRemainders(generation, /*last=*/false);
    if (!session.Events().empty())
      written |= reb::NativeHeldBit(NativeHeld::kCookieReads);
    assert(said == written && session.queue().Held() == 0);
  }
  assert(left_over != 0);
  std::cout << "PASS threads that hold and write at once leave the queue's held word true: "
            << kRounds << " rounds, " << left_over << " with something left\n";
}

// One reason that many threads give at once while the ring gets room for one
// record: it refuses some of them and then takes another. That record is all
// there is to say, so whoever finds only after it that its own was refused must
// not leave the reason said as held.
void TheHeldWordOfOneReasonOfManyThreads() {
  constexpr unsigned kRounds = 5'000;
  constexpr unsigned kThreads = 6;
  unsigned recorded = 0;
  for (unsigned round = 0; round < kRounds; ++round) {
    StreamEndSession session(kVmOnly);
    const auto epoch = sink.NativeJsInvocationEpoch();
    Fill(session.queue());
    std::atomic<unsigned> ready{0};
    std::vector<std::thread> threads;
    const auto start = [&](const auto work) {
      threads.emplace_back([&ready, work] {
        ++ready;
        while (ready.load() <= kThreads)
          std::this_thread::yield();
        work();
      });
    };
    for (unsigned thread = 0; thread < kThreads; ++thread) {
      start([epoch] {
        for (int again = 0; again < 2; ++again)
          sink.NoteNativeJsInvocationInputUnavailable(epoch, 0);
      });
    }
    start([round, &session] {
      // The room comes at another moment in each round.
      for (std::atomic<unsigned> passed{0}; passed.fetch_add(1) < round % 256;) {
      }
      NativeProbeEvent event;
      static_cast<void>(session.queue().TryPop(event));
    });
    for (auto& thread : threads)
      thread.join();
    const bool said = session.Holds(NativeHeld::kReasons);
    const bool stored = std::ranges::any_of(session.Events(), [](const NativeProbeEvent& event) {
      return event.header.type == reb::NativeProbeType::kGap;
    });
    assert(said != stored);
    recorded += stored;
  }
  assert(recorded != 0);
  std::cout
      << "PASS a reason that a thread was refused and another recorded is not said to be held: "
      << kRounds << " rounds, " << recorded << " with a record\n";
}
}  // namespace
