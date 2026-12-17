// The shared ring header and its producer and consumer primitives
// (components/reverse_engineering_browser/common/native_recording_ring.h):
// claims, wrap, waiting and giving up, and what the recorder takes of a word
// in progress. The layout itself is held by static_asserts in the header.
#include <signal.h>
#include <sys/mman.h>
#include <unistd.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <iostream>
#include <thread>
#include <utility>
#include <vector>

#include "../src/recording/fault_guard.hpp"
#include "recording_test_support.hpp"

namespace {

using namespace reb::recording;
using namespace reb::recording::test;

struct AnonymousRing {
  explicit AnonymousRing(const std::uint64_t capacity) : bytes(RingView::FileBytes(capacity)) {
    base = mmap(nullptr, bytes, PROT_READ | PROT_WRITE, MAP_ANON | MAP_SHARED, -1, 0);
    Check(base != MAP_FAILED, "anonymous ring maps");
    RingView::Initialize(base, capacity, 7, 42, RingClockNs());
    Check(view.Attach(base, bytes), "a fresh ring attaches");
  }
  ~AnonymousRing() { munmap(base, bytes); }
  void* base = nullptr;
  std::uint64_t bytes;
  RingView view;
};

std::uint64_t Milliseconds(const std::uint64_t nanoseconds) {
  return nanoseconds / 1'000'000;
}

void TestAttachRefusesDamage() {
  AnonymousRing ring(1024);
  RingView other;
  auto* header = static_cast<RingHeader*>(ring.base);
  Check(!other.Attach(ring.base, kRingHeaderBytes), "a mapping without its words is refused");
  header->magic[0] = 'X';
  Check(!other.Attach(ring.base, ring.bytes), "a wrong magic is refused");
  header->magic[0] = 'R';
  header->capacity_words = 1000;
  Check(!other.Attach(ring.base, ring.bytes), "a capacity that is not a power of two is refused");
  header->capacity_words = 256;
  Check(!other.Attach(ring.base, ring.bytes), "a capacity below the minimum is refused");
  header->capacity_words = 512;
  Check(other.Attach(ring.base, ring.bytes), "the smallest capacity, 512 words, is accepted");
  header->capacity_words = 1024;
  header->version = 2;
  Check(!other.Attach(ring.base, ring.bytes), "a wrong version is refused");
  header->version = 1;
  Check(other.Attach(ring.base, ring.bytes), "the repaired ring attaches again");
  Check(other.Slot(1024) == other.Slot(0) && other.Slot(1025) == other.Slot(1),
        "word i lives at i mod capacity");
}

void TestClaimIsExclusive() {
  AnonymousRing ring(1024);
  std::atomic<int> winners{0};
  std::vector<std::thread> threads;
  for (std::uint32_t id = 1; id <= 8; ++id) {
    threads.emplace_back([&, id] {
      if (RingProducer::TryClaim(ring.view, 4242, id, kThreadDedicatedWorker)) {
        winners.fetch_add(1);
      }
    });
  }
  for (std::thread& thread : threads) {
    thread.join();
  }
  Check(winners.load() == 1, "exactly one of eight racing threads claims a ring");
  RingHeader& header = ring.view.header();
  Check(header.process_id.load() == 4242 && header.producer_state.load() == kProducerWriting &&
            header.thread_kind.load() == kThreadDedicatedWorker,
        "a claim records process, thread kind and the writing state");
  Check(!RingProducer::TryClaim(ring.view, 99, 1, kThreadMain),
        "a claimed ring is not claimed twice");
  RingProducer::RecordUnserved(ring.view);
  RingProducer::RecordUnserved(ring.view);
  Check(header.unserved_threads.load() == 2, "threads without a ring leave a count");
}

// Rounds of a race between threads, each started together: the main thread
// readies the round, every worker runs it, and the main thread waits for all
// before it checks. The rounds are what make a window of a few instructions
// show up, which one run of a few threads would almost never hit.
class Rounds {
 public:
  explicit Rounds(const int workers) : workers_(workers) {}

  // Worker side: waits for round `round` to be released.
  void Await(const int round) const {
    while (released_.load(std::memory_order_acquire) != round) {
      std::this_thread::yield();
    }
  }
  void Done() { done_.fetch_add(1, std::memory_order_acq_rel); }
  // Main side.
  void Release(const int round) { released_.store(round, std::memory_order_release); }
  void WaitDone(const int round) const {
    while (done_.load(std::memory_order_acquire) < workers_ * round) {
      std::this_thread::yield();
    }
  }

 private:
  int workers_;
  std::atomic<int> released_{0};
  std::atomic<int> done_{0};
};

// Eight threads reach for the same free ring at once, round after round, and
// one of them wins every round. A claim that reads the owner and then writes it
// lets two of them think they won: that needs the reads to meet, which a single
// race of eight threads seldom does and thousands of rounds do.
void TestClaimRace() {
  constexpr int kThreads = 8;
  constexpr int kRounds = 3000;
  AnonymousRing ring(1024);
  Rounds rounds(kThreads);
  std::atomic<int> winners{0};
  std::vector<std::thread> threads;
  for (std::uint32_t id = 1; id <= kThreads; ++id) {
    threads.emplace_back([&, id] {
      for (int round = 1; round <= kRounds; ++round) {
        rounds.Await(round);
        if (RingProducer::TryClaim(ring.view, 4242, id, kThreadDedicatedWorker)) {
          winners.fetch_add(1);
        }
        rounds.Done();
      }
    });
  }
  int wrong_rounds = 0;
  for (int round = 1; round <= kRounds; ++round) {
    ring.view.header().process_id.store(0);
    winners.store(0);
    rounds.Release(round);
    rounds.WaitDone(round);
    if (winners.load() != 1) {
      ++wrong_rounds;
    }
  }
  for (std::thread& thread : threads) {
    thread.join();
  }
  Check(wrong_rounds == 0, "one thread wins the ring in each of " + std::to_string(kRounds) +
                               " races; the others lost: " + std::to_string(wrong_rounds) +
                               " rounds had not exactly one winner");
}

// A reader that sees a producer's final state must see its final count. The
// producer stores the count and then the state, and the reader reads the state
// and then the count; a reader that read the count first could pair an old count
// with the final state, and the recorder would seal a stream short. Both the end
// and the give-up are raced, round after round, with the count one behind until
// the last moment, as V8's is while a word is in progress.
void TestObserveSeesFinalCountWithFinalState() {
  constexpr int kRounds = 8000;
  for (const bool give_up : {false, true}) {
    AnonymousRing ring(1024);
    Rounds rounds(2);
    std::atomic<int> wrong{0};
    std::atomic<int> seen_final{0};
    std::thread producer_thread([&] {
      RingHeader& header = ring.view.header();
      Rng rng(give_up ? 17 : 19);
      for (int round = 1; round <= kRounds; ++round) {
        rounds.Await(round);
        for (std::uint64_t spin = rng.Below(40); spin > 0; --spin) {
          std::atomic_signal_fence(std::memory_order_seq_cst);
        }
        if (give_up) {
          // The recorder said it stopped, so the producer's next ask for room
          // ends the stream at word 6.
          RingProducer producer;
          producer.Start(ring.view, WaitPolicy{});
          static_cast<void>(producer.MoreWords(6));
        } else {
          header.finished.store(6, std::memory_order_release);
          header.producer_state.store(kProducerEnded, std::memory_order_release);
        }
        rounds.Done();
      }
    });
    std::thread reader_thread([&] {
      const RingConsumer consumer(ring.view);
      for (int round = 1; round <= kRounds; ++round) {
        rounds.Await(round);
        for (;;) {
          const RingObservation seen = consumer.Observe();
          if (seen.producer_state >= kProducerEnded) {
            seen_final.fetch_add(1);
            if (seen.finished != 6) {
              wrong.fetch_add(1);
            }
            break;
          }
        }
        rounds.Done();
      }
    });
    for (int round = 1; round <= kRounds; ++round) {
      RingHeader& header = ring.view.header();
      header.finished.store(5);
      header.producer_state.store(kProducerWriting);
      header.recorder_state.store(give_up ? kRecorderStopped : kRecorderStoring);
      rounds.Release(round);
      rounds.WaitDone(round);
    }
    producer_thread.join();
    reader_thread.join();
    const std::string what = give_up ? "give-up" : "end";
    Check(seen_final.load() == kRounds, "every " + what + " is seen");
    Check(wrong.load() == 0, "a reader that sees the state of an " + what +
                                 " sees the final count: " + std::to_string(wrong.load()) + " of " +
                                 std::to_string(kRounds) + " looks saw an old one");
  }
}

#if REB_FAULT_GUARD_ENABLED
// Which field a page's first store goes to. The page holding the header is made
// read-only, the first store faults, and the handler notes the address it
// stored to and lets the store through.
namespace first_store {
inline void* page = nullptr;
inline std::size_t length = 0;
inline std::atomic<void*> address{nullptr};

void Handler(int, siginfo_t* info, void*) {
  void* expected = nullptr;
  address.compare_exchange_strong(expected, info->si_addr);
  mprotect(page, length, PROT_READ | PROT_WRITE);
}

void Install() {
  struct sigaction action {};
  action.sa_sigaction = &Handler;
  action.sa_flags = SA_SIGINFO | SA_NODEFER;
  sigemptyset(&action.sa_mask);
  sigaction(SIGSEGV, &action, nullptr);
  sigaction(SIGBUS, &action, nullptr);
}
}  // namespace first_store

// A producer that gives up stores the final count and then the state: a reader
// that reads the state and then the count must find the final count with state
// 3. The race above shows the order only by luck; this is deterministic, since
// the first store the producer makes is the one the reader would see first.
void TestGiveUpStoresCountBeforeState() {
  AnonymousRing ring(1024);
  RingHeader& header = ring.view.header();
  Check(RingProducer::TryClaim(ring.view, 1, 1, kThreadMain), "claim for the give-up order test");
  header.finished.store(5);
  header.recorder_state.store(kRecorderStopped);
  const auto page = static_cast<std::size_t>(sysconf(_SC_PAGESIZE));
  first_store::page = ring.base;
  first_store::length = page;
  first_store::address.store(nullptr);
  first_store::Install();
  RingProducer producer;
  producer.Start(ring.view, WaitPolicy{});
  Check(mprotect(ring.base, page, PROT_READ) == 0, "the header page is made read-only");
  const RingWords answer = producer.MoreWords(6);
  mprotect(ring.base, page, PROT_READ | PROT_WRITE);
  signal(SIGSEGV, SIG_DFL);
  signal(SIGBUS, SIG_DFL);
  Check(answer.begin == answer.end && producer.gave_up() == GaveUpReason::kRecorderSaidStopped,
        "a producer asking a stopped recorder for room gives up");
  Check(first_store::address.load() == static_cast<void*>(&header.finished),
        "the first store of a give-up is the final count, not the state");
  Check(header.finished.load() == 6 && header.producer_state.load() == kProducerGaveUp,
        "and both are stored");
}
#endif

// The stall budget runs from the last progress, not from the first wait: a
// recorder that frees a few words every 40 ms, too few for the producer to go on
// (it waits for 64, so one grant takes at least 8 steps, 320 ms, however fast the
// machine is), keeps it waiting past the 250 ms budget, and the producer gives up
// only when the freeing stops. A budget counted from the start of the wait would
// give up inside the first grant, so this fails for it on any machine.
void TestStallBudgetRestartsOnProgress() {
  AnonymousRing ring(1024);
  Check(RingProducer::TryClaim(ring.view, 1, 1, kThreadMain), "claim for the progress test");
  RingProducer producer;
  WaitPolicy policy;
  policy.stall_budget_ns = 250'000'000;
  policy.slice_ns = 10'000'000;
  policy.minimum_grant_words = 64;
  producer.Start(ring.view, policy);
  ModelRecorder<RingProducer> recorder(producer);
  recorder.Begin();
  constexpr std::uint64_t kProgressMs = 1200;
  const std::uint64_t started = RingClockNs();
  std::atomic<bool> running{true};
  std::thread consumer_thread([&] {
    const RingConsumer consumer(ring.view);
    std::uint64_t next_step = 0;
    while (running.load()) {
      const std::uint64_t now = RingClockNs();
      consumer.Beat(now);
      if (Milliseconds(now - started) < kProgressMs && Milliseconds(now - started) >= next_step) {
        next_step = Milliseconds(now - started) + 40;
        const RingObservation seen = consumer.Observe();
        if (seen.finished > seen.drained) {
          consumer.Advance(std::min(seen.finished, seen.drained + 8));
        }
      }
      std::this_thread::sleep_for(std::chrono::milliseconds(5));
    }
  });
  Rng rng(21);
  std::uint64_t index = 0;
  while (!recorder.ended() && index < 1'000'000) {
    ApplyItem(recorder, rng, index++);
  }
  const std::uint64_t waited = RingClockNs() - started;
  running = false;
  consumer_thread.join();
  Check(recorder.ended() && producer.gave_up() == GaveUpReason::kNoProgress,
        "the producer gives up for want of progress once the progress stops");
  Check(Milliseconds(waited) >= kProgressMs,
        "it kept waiting while words were freed every 40 ms: gave up after " +
            std::to_string(Milliseconds(waited)) + " ms");
  // Room comes 8 words every 40 ms and a grant needs 64, so a grant lands about
  // every 320 ms. How many land in the window depends on the machine's clock, so
  // only the first is required: the ring was full and then took more words.
  Check(ring.view.header().finished.load() >= 1024 + 64,
        "and it stored the words the freed room allowed, " +
            std::to_string(ring.view.header().finished.load()) + " in all");
}

// A consumer that drains a ring in small random steps, as a recorder under
// load would, and keeps the words it took.
struct SteppingConsumer {
  explicit SteppingConsumer(const RingView& view, const std::uint64_t seed)
      : consumer(view), ring(view), rng(seed) {}

  void Run() {
    while (!stop.load()) {
      consumer.Beat(RingClockNs());
      const RingObservation seen = consumer.Observe();
      if (seen.finished > seen.drained) {
        std::uint64_t take = 1 + rng.Below(seen.finished - seen.drained);
        if (rng.Below(4) == 0) {
          take = seen.finished - seen.drained;
        }
        for (std::uint64_t index = seen.drained; index < seen.drained + take; ++index) {
          words.push_back(ring.Slot(index)->load(std::memory_order_relaxed));
        }
        consumer.Advance(seen.drained + take);
      } else if (seen.producer_state >= kProducerEnded) {
        break;
      } else {
        std::this_thread::sleep_for(std::chrono::microseconds(rng.Below(300)));
      }
    }
  }

  RingConsumer consumer;
  RingView ring;
  Rng rng;
  std::vector<std::uint64_t> words;
  std::atomic<bool> stop{false};
};

void TestWrapAndRandomDrain() {
  // 1024 words, and a stream of some 200000 items: every word passes the ring
  // many times, and the producer waits whenever the consumer lags.
  AnonymousRing ring(1024);
  Check(RingProducer::TryClaim(ring.view, 1, 1, kThreadMain), "claim for the wrap test");
  constexpr std::uint64_t kSeed = 99;
  constexpr std::uint64_t kItems = 200000;
  SteppingConsumer consumer(ring.view, 5);
  std::thread drain([&] { consumer.Run(); });
  RingProducer producer;
  WaitPolicy policy;
  producer.Start(ring.view, policy);
  ModelRecorder<RingProducer> recorder(producer);
  recorder.Begin();
  Rng rng(kSeed);
  for (std::uint64_t index = 0; index < kItems; ++index) {
    ApplyItem(recorder, rng, index);
  }
  const std::uint64_t end_words[] = {0};
  recorder.AppendRecord(0x08, 1, end_words, 1);
  recorder.End();
  producer.MarkEnded();
  drain.join();
  Check(producer.gave_up() == GaveUpReason::kNone,
        "a consumer that keeps up never makes the producer give up");
  Check(recorder.discarded() == 0, "nothing is discarded while the consumer keeps up");
  const std::vector<std::uint64_t> expected = ExpectedWords(kSeed, kItems, true);
  Check(consumer.words == expected, "the words that came out are the words that went in, in order");
  Check(consumer.words.size() > 10 * 1024, "the stream wrapped the ring many times");
  Check(ring.view.header().producer_state.load() == kProducerEnded, "an ended producer says so");
}

void TestGivesUpWithNoProgress() {
  AnonymousRing ring(1024);
  Check(RingProducer::TryClaim(ring.view, 1, 1, kThreadMain), "claim for the stall test");
  RingProducer producer;
  WaitPolicy policy;
  policy.stall_budget_ns = 150'000'000;
  policy.slice_ns = 10'000'000;
  producer.Start(ring.view, policy);
  ModelRecorder<RingProducer> recorder(producer);
  recorder.Begin();
  // The heartbeat is fresh and nothing drains, so the stall budget decides.
  std::atomic<bool> beating{true};
  std::thread beat([&] {
    RingConsumer consumer(ring.view);
    while (beating.load()) {
      consumer.Beat(RingClockNs());
      std::this_thread::sleep_for(std::chrono::milliseconds(5));
    }
  });
  Rng rng(3);
  const std::uint64_t started = RingClockNs();
  std::uint64_t index = 0;
  while (!recorder.ended() && index < 100000) {
    ApplyItem(recorder, rng, index++);
  }
  const std::uint64_t waited = RingClockNs() - started;
  beating = false;
  beat.join();
  Check(recorder.ended(), "a producer without room gives up");
  Check(producer.gave_up() == GaveUpReason::kNoProgress, "it says it made no progress");
  Check(Milliseconds(waited) >= 140 && Milliseconds(waited) < 1500,
        "it waited its budget and no longer: " + std::to_string(Milliseconds(waited)) + " ms");
  RingHeader& header = ring.view.header();
  Check(header.producer_state.load() == kProducerGaveUp, "state 3 says it gave up");
  const std::uint64_t finished = header.finished.load();
  Check(finished <= 1024 && finished > 1000, "it stored what fitted: " + std::to_string(finished));
  // The words that followed went nowhere and are counted.
  for (int more = 0; more < 100; ++more) {
    ApplyItem(recorder, rng, index++);
  }
  producer.SetDiscarded(recorder.discarded());
  producer.MarkEnded();
  Check(header.producer_state.load() == kProducerGaveUp,
        "ending a stream that gave up leaves state 3");
  Check(header.discarded.load() > 0, "the words after the give-up are counted");
  Check(header.finished.load() == finished, "the final count does not move after the give-up");
  // What the consumer sees is a prefix of the stream.
  const RingObservation seen = RingConsumer(ring.view).Observe();
  Check(seen.producer_state == kProducerGaveUp && seen.finished == finished,
        "a reader that sees state 3 sees the final count");
  std::vector<std::uint64_t> stored;
  for (std::uint64_t word = 0; word < finished; ++word) {
    stored.push_back(ring.view.Slot(word)->load());
  }
  const std::vector<std::uint64_t> expected = ExpectedWords(3, index, true);
  Check(std::equal(stored.begin(), stored.end(), expected.begin()),
        "the stored words are a prefix of the stream the thread would have made");
}

void TestGivesUpWhenRecorderIsSilent() {
  AnonymousRing ring(1024);
  Check(RingProducer::TryClaim(ring.view, 1, 1, kThreadMain), "claim for the silent test");
  // A heartbeat of 1 ns is older than any limit.
  ring.view.header().heartbeat.store(1);
  RingProducer producer;
  producer.Start(ring.view, WaitPolicy{});
  ModelRecorder<RingProducer> recorder(producer);
  recorder.Begin();
  Rng rng(4);
  const std::uint64_t started = RingClockNs();
  std::uint64_t index = 0;
  while (!recorder.ended() && index < 100000) {
    ApplyItem(recorder, rng, index++);
  }
  Check(producer.gave_up() == GaveUpReason::kRecorderSilent, "a silent recorder is why it gave up");
  Check(Milliseconds(RingClockNs() - started) < 500,
        "and it did not wait for the 30 second budget");
}

// Everything that can make a producer give up, by the contract's rules: a
// recorder that says it stopped, a heartbeat older than 10 seconds, 30 seconds
// without progress. No thread has another rule, an audio worklet's included.
void TestGivesUpWhenRecorderStopped() {
  static_assert(kHeartbeatStaleNs == 10'000'000'000 && kStallBudgetNs == 30'000'000'000);
  // Stopped before the producer needs room: it says so at once, with room free.
  {
    AnonymousRing ring(1024);
    Check(RingProducer::TryClaim(ring.view, 1, 1, kThreadAudioWorklet),
          "claim for the stopped test");
    RingConsumer(ring.view).SetRecorderState(kRecorderStopped);
    RingProducer producer;
    producer.Start(ring.view, WaitPolicy{});
    const RingWords run = producer.MoreWords(0);
    Check(run.begin == run.end && producer.gave_up() == GaveUpReason::kRecorderSaidStopped,
          "a producer that asks for room after the recorder stopped gives up at once");
    Check(ring.view.header().producer_state.load() == kProducerGaveUp &&
              ring.view.header().finished.load() == 0,
          "and the stream ends at the word it asked for");
  }
  // Stopped while the producer waits with a fresh heartbeat and no room.
  {
    AnonymousRing ring(1024);
    Check(RingProducer::TryClaim(ring.view, 1, 1, kThreadMain), "claim for the waiting test");
    RingProducer producer;
    producer.Start(ring.view, WaitPolicy{});
    ModelRecorder<RingProducer> recorder(producer);
    recorder.Begin();
    std::atomic<bool> beating{true};
    std::thread beat([&] {
      RingConsumer consumer(ring.view);
      while (beating.load()) {
        consumer.Beat(RingClockNs());
        std::this_thread::sleep_for(std::chrono::milliseconds(5));
      }
    });
    std::thread stopper([&] {
      std::this_thread::sleep_for(std::chrono::milliseconds(300));
      RingConsumer(ring.view).SetRecorderState(kRecorderStopped);
    });
    Rng rng(5);
    const std::uint64_t started = RingClockNs();
    std::uint64_t index = 0;
    while (!recorder.ended() && index < 100000) {
      ApplyItem(recorder, rng, index++);
    }
    const std::uint64_t waited = RingClockNs() - started;
    stopper.join();
    beating = false;
    beat.join();
    Check(producer.gave_up() == GaveUpReason::kRecorderSaidStopped,
          "a waiting producer gives up when the recorder says it stopped");
    Check(Milliseconds(waited) >= 250 && Milliseconds(waited) < 1500,
          "at once, not after 30 seconds: " + std::to_string(Milliseconds(waited)) + " ms");
  }
}

// A page thread waits only while the embedder allows it: the renderer passes
// the complete recording check, and a stream that finds it off gives up at the
// next slice instead of waiting for the recorder. An abandoned stream says so.
std::atomic<bool> g_waiting_allowed{true};
bool WaitingAllowed() noexcept {
  return g_waiting_allowed.load();
}

void TestWaitsOnlyWhileAllowed() {
  AnonymousRing ring(1024);
  Check(RingProducer::TryClaim(ring.view, 1, 1, kThreadMain), "claim for the allowed test");
  RingProducer producer;
  WaitPolicy policy;
  policy.keep_waiting = &WaitingAllowed;
  policy.slice_ns = 5'000'000;
  producer.Start(ring.view, policy);
  ModelRecorder<RingProducer> recorder(producer);
  recorder.Begin();
  std::atomic<bool> beating{true};
  std::thread beat([&] {
    RingConsumer consumer(ring.view);
    while (beating.load()) {
      consumer.Beat(RingClockNs());
      std::this_thread::sleep_for(std::chrono::milliseconds(5));
    }
  });
  std::thread switch_off([&] {
    std::this_thread::sleep_for(std::chrono::milliseconds(200));
    g_waiting_allowed.store(false);
  });
  Rng rng(6);
  const std::uint64_t started = RingClockNs();
  std::uint64_t index = 0;
  while (!recorder.ended() && index < 100000) {
    ApplyItem(recorder, rng, index++);
  }
  const std::uint64_t waited = RingClockNs() - started;
  switch_off.join();
  beating = false;
  beat.join();
  g_waiting_allowed.store(true);
  Check(producer.gave_up() == GaveUpReason::kNotRecording,
        "a waiting producer gives up when waiting is no longer allowed");
  Check(Milliseconds(waited) >= 150 && Milliseconds(waited) < 1500,
        "within a slice of that, not after the stall budget: " +
            std::to_string(Milliseconds(waited)) + " ms");
  Check(ring.view.header().producer_state.load() == kProducerGaveUp,
        "and the stream is marked as gave up");

  AnonymousRing refused(1024);
  Check(RingProducer::TryClaim(refused.view, 1, 2, kThreadDedicatedWorker),
        "claim for the abandoned stream");
  RingProducer abandoned;
  abandoned.Start(refused.view, WaitPolicy{});
  abandoned.Abandon();
  abandoned.MarkEnded();
  Check(refused.view.header().producer_state.load() == kProducerGaveUp &&
            refused.view.header().finished.load() == 0,
        "a stream V8 refused is a stream that gave up with no word, and ending it changes nothing");
}

// The heartbeat bound is 10 seconds: 9.7 seconds old is stale within 0.3
// seconds, 5 seconds old is not stale at all.
void TestHeartbeatBound() {
  const auto run = [](const std::uint64_t age_ns, const std::uint64_t stall_ns) {
    AnonymousRing ring(1024);
    Check(RingProducer::TryClaim(ring.view, 1, 1, kThreadMain), "claim for the heartbeat test");
    ring.view.header().heartbeat.store(RingClockNs() - age_ns);
    RingProducer producer;
    WaitPolicy policy;
    policy.stall_budget_ns = stall_ns;
    policy.slice_ns = 10'000'000;
    producer.Start(ring.view, policy);
    ModelRecorder<RingProducer> recorder(producer);
    recorder.Begin();
    Rng rng(6);
    const std::uint64_t started = RingClockNs();
    std::uint64_t index = 0;
    while (!recorder.ended() && index < 100000) {
      ApplyItem(recorder, rng, index++);
    }
    return std::pair{producer.gave_up(), Milliseconds(RingClockNs() - started)};
  };
  const auto stale = run(9'700'000'000, 30'000'000'000);
  Check(stale.first == GaveUpReason::kRecorderSilent && stale.second >= 200 && stale.second < 1500,
        "a heartbeat 9.7 seconds old goes stale after 10: " + std::to_string(stale.second) + " ms");
  const auto fresh = run(5'000'000'000, 400'000'000);
  Check(fresh.first == GaveUpReason::kNoProgress,
        "a heartbeat 5 seconds old is not stale, so the stall budget decides");
}

// A recorder that died and was started again within the bound maps the same
// ring and goes on: the producer never gives up and not a word is lost.
void TestRestartedRecorderContinues() {
  AnonymousRing ring(1024);
  Check(RingProducer::TryClaim(ring.view, 1, 1, kThreadMain), "claim for the restart test");
  constexpr std::uint64_t kSeed = 31;
  constexpr std::uint64_t kItems = 200000;
  // The first consumer is a recorder that dies after a while. A second one,
  // with its own mapping state, starts a second later, as a restarted recorder
  // does, adopts the ring where `drained` says and beats at once.
  std::atomic<bool> first_dead{false};
  SteppingConsumer first(ring.view, 1);
  std::thread first_thread([&] {
    std::thread watchdog([&] {
      std::this_thread::sleep_for(std::chrono::milliseconds(20));
      first.stop = true;
    });
    first.Run();
    watchdog.join();
    first_dead = true;
  });
  std::vector<std::uint64_t> second_words;
  std::thread second_thread([&] {
    while (!first_dead.load()) {
      std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(1200));
    const RingConsumer consumer(ring.view);
    consumer.SetRecorderState(kRecorderStoring);
    for (;;) {
      consumer.Beat(RingClockNs());
      const RingObservation seen = consumer.Observe();
      if (seen.finished > seen.drained) {
        for (std::uint64_t index = seen.drained; index < seen.finished; ++index) {
          second_words.push_back(ring.view.Slot(index)->load(std::memory_order_relaxed));
        }
        consumer.Advance(seen.finished);
      } else if (seen.producer_state >= kProducerEnded) {
        break;
      } else {
        std::this_thread::sleep_for(std::chrono::microseconds(100));
      }
    }
  });
  RingProducer producer;
  producer.Start(ring.view, WaitPolicy{});
  ModelRecorder<RingProducer> recorder(producer);
  recorder.Begin();
  Rng rng(kSeed);
  const std::uint64_t started = RingClockNs();
  for (std::uint64_t index = 0; index < kItems; ++index) {
    ApplyItem(recorder, rng, index);
  }
  const std::uint64_t end_words[] = {0};
  recorder.AppendRecord(0x08, 1, end_words, 1);
  recorder.End();
  producer.MarkEnded();
  first_thread.join();
  second_thread.join();
  Check(producer.gave_up() == GaveUpReason::kNone, "a producer waits out a recorder restart");
  Check(Milliseconds(RingClockNs() - started) >= 1000, "the producer did wait for the restart");
  std::vector<std::uint64_t> all = first.words;
  all.insert(all.end(), second_words.begin(), second_words.end());
  Check(all == ExpectedWords(kSeed, kItems, true),
        "the stream is whole across the two recorders, in order");
}

void TestInProgressWord() {
  AnonymousRing ring(1024);
  const RingConsumer consumer(ring.view);
  auto put = [&](const std::uint64_t index, const std::uint64_t word) {
    ring.view.Slot(index)->store(word);
  };
  // The recorder keeps whatever the slot holds and never reads records: only a
  // reader can tell the real word from the 1 V8 prepares before it.
  Check(consumer.InProgressWord(0) == 0, "an unwritten word is kept as it is, 0");
  put(5, 1);
  Check(consumer.InProgressWord(5) == 1, "the prepared 1 is kept");
  put(5, 0b1011);
  Check(consumer.InProgressWord(5) == 0b1011, "a branch word with decisions is kept");
  put(5, kRecordBit | kJsEntryBit | 77);
  Check(consumer.InProgressWord(5) == (kRecordBit | kJsEntryBit | 77), "a function entry is kept");
  put(5, Header(0x09, 1, 1));
  Check(consumer.InProgressWord(5) == Header(0x09, 1, 1), "a record header is kept");
  // The slot of the word in progress is the one at index mod capacity.
  put(1024 + 7, 0b101);
  Check(consumer.InProgressWord(7) == 0b101, "the slot wraps");
}

void TestGrantSizes() {
  AnonymousRing ring(1024);
  Check(RingProducer::TryClaim(ring.view, 1, 1, kThreadMain), "claim for the grant test");
  RingProducer producer;
  producer.Start(ring.view, WaitPolicy{});
  RingWords run = producer.MoreWords(0);
  Check(run.end - run.begin == 1024, "an empty ring grants all its words");
  RingConsumer consumer(ring.view);
  ring.view.header().finished.store(1000);
  consumer.Advance(100);
  run = producer.MoreWords(1000);
  Check(run.begin == ring.view.Slot(1000) && run.end - run.begin == 24,
        "a run ends where the ring does, so the producer asks again");
  ring.view.header().finished.store(1030);
  consumer.Advance(1030);
  run = producer.MoreWords(1030);
  Check(run.begin == ring.view.Slot(1030) && run.end - run.begin == 1024 - 6,
        "after a drain the grant runs to the end of the ring");
  Check(ring.view.header().wake.load() == 2, "every drain changes the wake word");
}

}  // namespace

int main() {
  TestAttachRefusesDamage();
  TestClaimIsExclusive();
  TestClaimRace();
  TestObserveSeesFinalCountWithFinalState();
  TestStallBudgetRestartsOnProgress();
#if REB_FAULT_GUARD_ENABLED
  TestGiveUpStoresCountBeforeState();
#else
  std::cout << "  SKIP the give-up order test: a sanitizer owns SIGSEGV and SIGBUS\n";
#endif
  TestGrantSizes();
  TestInProgressWord();
  TestWrapAndRandomDrain();
  TestGivesUpWithNoProgress();
  TestGivesUpWhenRecorderIsSilent();
  TestGivesUpWhenRecorderStopped();
  TestWaitsOnlyWhileAllowed();
  TestHeartbeatBound();
  TestRestartedRecorderContinues();
  if (failures != 0) {
    std::cerr << failures << " recording ring checks failed\n";
    return 1;
  }
  std::cout << "recording ring checks passed\n";
  return 0;
}
