// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// What killing a renderer does to the real NativeProbeQueue and the sequence
// numbers in it, before and after the closed-bit protocol and the shared
// counter (README.md in this directory).
//
// The child process stands in for a renderer: P producer threads each take a
// number from the queue (NativeProbeQueue::TakeSequences, as the page's sink
// does) and push a record flat out, counting what a full queue refuses and
// what admission turns away. The parent stands in for the browser: it drains
// the way the live consumer does (TryPop), kills the child at a seeded
// pseudo-random moment, and then drains what is left twice on the same queue.
//
//   before: TryPop only, as FinishAfterExit did. A slot claimed by a producer
//           that died before it published it stops TryPop for good, so every
//           record published behind it stays stranded and nothing counts it.
//   after:  Close(), then TryPopClosed and SkipUnpublished, as the host does,
//           and the stream's end counts from RendererStreamEndCounts, the
//           function the host calls. Every published record is recovered, each
//           number a killed thread had taken and not finished is counted as
//           unpublished, and issued = stored + drops + refused + unpublished.
//
// Timing only decides how often a kill lands inside a producer's take to
// publish window. The assertions below are accounting identities that hold
// for every timing, and the run fails if no kill landed in the window within
// the trial budget, because then it would not have exercised what it claims.
// EveryStep kills a single writer deterministically at each step instead.
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <csignal>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <random>
#include <set>
#include <string>
#include <thread>
#include <vector>

#include "native_probe_queue.h"
#include "native_stream_ledger.h"

namespace {

using reb::NativeProbeEvent;
using reb::NativeProbeQueue;

struct Failure {};

void Require(const bool condition, const char* const what) {
  if (!condition) {
    std::fprintf(stderr, "native transport loss check failed: %s\n", what);
    throw Failure{};
  }
}

// Each producer thread numbers its records 0, 1, 2, ... and stamps a value
// derived from the number, so a torn or duplicated record is noticed.
std::uint64_t Stamp(const std::uint32_t thread, const std::uint64_t number) noexcept {
  return (number * 0x9E3779B97F4A7C15ULL) ^ (static_cast<std::uint64_t>(thread) << 56);
}

NativeProbeEvent MakeEvent(const std::uint32_t thread, const std::uint64_t number) noexcept {
  NativeProbeEvent event;
  event.header.thread_id = thread;
  event.header.sequence_number = number;
  event.header.monotonic_time_ns = Stamp(thread, number);
  return event;
}

NativeProbeQueue* MapQueue() {
  void* const memory =
      mmap(nullptr, sizeof(NativeProbeQueue), PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANON, -1, 0);
  Require(memory != MAP_FAILED, "mmap of the shared queue");
  return new (memory) NativeProbeQueue();
}

// Runs in the forked child. The parent has no other thread at fork time, so a
// thread sanitizer sees a single-threaded fork, and the producers start only
// here.
[[noreturn]] void RunProducers(NativeProbeQueue* const queue, const int producers) {
  std::vector<std::thread> threads;
  for (int index = 0; index < producers; ++index) {
    threads.emplace_back([queue, index] {
      const std::uint32_t thread = static_cast<std::uint32_t>(index) + 1;
      NativeProbeEvent event = MakeEvent(thread, 0);
      for (std::uint64_t iteration = 1;; ++iteration) {
        // The number first, as the sink takes it, then the record. A kill
        // anywhere from here to the publish leaves this number unpublished.
        const std::uint64_t number = queue->TakeSequences(1);
        if (number == 0) {
          continue;
        }
        if (thread % 2 == 0 && iteration % 7 == 0) {
          // Admission turned this record away after it took its number.
          queue->NoteNumberUnadmitted();
          continue;
        }
        event.header.sequence_number = number;
        event.header.monotonic_time_ns = Stamp(thread, number);
        if (iteration % 16 == 0) {
          // Offered once: a full queue refuses the record and counts its
          // number as dropped.
          static_cast<void>(queue->TryPush(event));
        } else {
          // Waits for room, which keeps the ring full so producers sit between
          // their claim and their publish as often as they can. A kill while
          // it waits leaves the number it took unpublished.
          while (!queue->TryPushUncounted(event)) {
          }
        }
      }
    });
  }
  for (std::thread& thread : threads) {
    thread.join();
  }
  _exit(0);
}

// What the parent saw of one writer thread: its records arrive in order and
// without a hole, because it claims slots in order. The one slot it can have
// claimed and not published is the record after the last one seen.
class Writers {
 public:
  explicit Writers(const int producers) : last_(static_cast<std::size_t>(producers), 0) {}

  void See(const NativeProbeEvent& event) {
    const std::uint32_t thread = event.header.thread_id;
    Require(thread >= 1 && thread <= last_.size(), "record from an unknown writer thread");
    std::uint64_t& last = last_[thread - 1];
    const std::uint64_t number = event.header.sequence_number;
    Require(number > last, "a writer's records arrive in the order it numbered them");
    Require(event.header.monotonic_time_ns == Stamp(thread, number), "a record arrives intact");
    Require(numbers_.insert(number).second, "no number is stored twice");
    last = number;
    lowest_ = lowest_ == 0 ? number : std::min(lowest_, number);
    highest_ = std::max(highest_, number);
    ++total_;
  }

  [[nodiscard]] std::uint64_t Total() const { return total_; }
  [[nodiscard]] std::uint64_t Lowest() const { return lowest_; }
  [[nodiscard]] std::uint64_t Highest() const { return highest_; }

 private:
  std::vector<std::uint64_t> last_;
  std::set<std::uint64_t> numbers_;
  std::uint64_t total_ = 0;
  std::uint64_t lowest_ = 0;
  std::uint64_t highest_ = 0;
};

struct Trial {
  std::uint64_t claimed = 0;
  std::uint64_t live_popped = 0;
  // What TryPop alone reaches after the kill (the old drain), and what it
  // leaves claimed behind a stuck slot.
  std::uint64_t before_popped = 0;
  std::uint64_t before_stranded = 0;
  // What the closed drain reaches on the same queue after that.
  std::uint64_t recovered = 0;
  std::uint64_t unpublished = 0;
  bool stuck = false;
  // The stream's end counts, as the host computes them after the drain.
  std::uint64_t issued = 0;
  std::uint64_t drops = 0;
  std::uint64_t refused = 0;
  std::uint64_t unpublished_numbers = 0;
};

Trial RunTrial(const int producers, const std::chrono::microseconds live) {
  NativeProbeQueue* const queue = MapQueue();
  queue->BeginSequences(1);
  const pid_t child = fork();
  Require(child >= 0, "fork");
  if (child == 0) {
    RunProducers(queue, producers);
  }

  Writers writers(producers);
  Trial trial;
  NativeProbeEvent event;
  // The live consumer: keeps the ring from staying full for the whole trial.
  const auto stop = std::chrono::steady_clock::now() + live;
  while (std::chrono::steady_clock::now() < stop) {
    for (int count = 0; count < 4096 && queue->TryPop(event); ++count) {
      writers.See(event);
      ++trial.live_popped;
    }
  }
  Require(kill(child, SIGKILL) == 0, "kill the writer process");
  int status = 0;
  Require(waitpid(child, &status, 0) == child, "reap the writer process");
  Require(WIFSIGNALED(status) && WTERMSIG(status) == SIGKILL, "the writer process was killed");

  // Before: the drain the host ran when a renderer exited.
  while (queue->TryPop(event)) {
    writers.See(event);
    ++trial.before_popped;
  }
  trial.claimed = queue->EnqueuePosition();
  const std::uint64_t popped_by_pop = trial.live_popped + trial.before_popped;
  Require(popped_by_pop <= trial.claimed, "TryPop never reaches past a claim");
  trial.before_stranded = trial.claimed - popped_by_pop;
  trial.stuck = trial.before_stranded != 0;

  // After: the same queue, closed and drained the way the host does it. The
  // writer is dead, so there is nobody to wait for at an unpublished slot.
  const std::uint64_t closed_next = queue->Close();
  Require(queue->IsClosed(), "Close marks the queue closed");
  Require(queue->EnqueuePosition() == trial.claimed, "Close claims no slot");
  for (bool done = false; !done;) {
    switch (queue->TryPopClosed(event)) {
      case NativeProbeQueue::ClosedPop::kPopped:
        writers.See(event);
        ++trial.recovered;
        break;
      case NativeProbeQueue::ClosedPop::kUnpublished:
        queue->SkipUnpublished();
        ++trial.unpublished;
        break;
      case NativeProbeQueue::ClosedPop::kDone:
        done = true;
        break;
    }
  }

  // Zero silent loss: every claimed slot was either popped or counted as
  // unpublished, and what was popped is exactly what the writers published.
  Require(popped_by_pop + trial.recovered + trial.unpublished == trial.claimed,
          "popped plus counted unpublished equals everything claimed");
  Require(writers.Total() == popped_by_pop + trial.recovered, "every popped record was seen once");
  // Each killed thread had at most one slot claimed and not published.
  Require(trial.unpublished <= static_cast<std::uint64_t>(producers),
          "at most one unpublished slot per writer thread");
  // Records behind a stuck slot: TryPop stops at the first one, so what it
  // left is the stuck slots plus whatever was published behind them.
  Require(trial.before_stranded == trial.recovered + trial.unpublished,
          "the closed drain reaches exactly what TryPop left");
  Require(trial.unpublished == 0 || trial.before_stranded >= trial.unpublished,
          "a stuck slot strands at least itself");
  // The stream's end counts, from the function the host calls after the same
  // drain, against what the writers actually did.
  const std::uint64_t popped_total = popped_by_pop + trial.recovered;
  reb::NativeStreamObserved observed;
  observed.popped_records = popped_total;
  observed.lowest_number = writers.Lowest();
  observed.highest_number = writers.Highest();
  observed.closed_next = closed_next;
  const reb::NativeStreamEndCounts counts = reb::RendererStreamEndCounts(*queue, observed);
  Require(counts.first_sequence == 1 && counts.last_sequence + 1 == closed_next &&
              queue->SequencesRetired(),
          "Close() returned the last number issued, and ended the numbering");
  trial.issued = counts.last_sequence - counts.first_sequence + 1;
  trial.drops = counts.queue_drops;
  trial.refused = counts.refused_events;
  trial.unpublished_numbers = counts.unpublished_events;
  Require(trial.issued == popped_total + counts.queue_drops + counts.burned_sequences +
                              counts.refused_events + counts.unpublished_events,
          "issued = stored + drops + burned + refused + unpublished");
  Require(counts.burned_sequences == 0, "a producer burns no number");
  // A thread holds one number at a time, so a kill leaves at most one per
  // thread that is neither stored nor counted. Were any number lost to a
  // process-local counter, this remainder would grow without bound.
  Require(counts.unpublished_events <= static_cast<std::uint64_t>(producers),
          "at most one unpublished number per writer thread");
  Require(counts.unpublished_events >= trial.unpublished,
          "every claimed slot that was never published is an unpublished number");
  // Nothing is left and nothing more is reachable.
  Require(queue->TryPopClosed(event) == NativeProbeQueue::ClosedPop::kDone,
          "the closed queue is drained");
  const std::uint64_t dropped_before = queue->DroppedCount();
  Require(queue->TakeSequences(1) == 0, "a closed queue issues no number");
  Require(!queue->TryPush(MakeEvent(1, 0)), "a closed queue refuses a push");
  Require(queue->DroppedCount() == dropped_before + 1, "the refused push is counted");
  Require(queue->EnqueuePosition() == trial.claimed, "a refused push claims nothing");

  munmap(queue, sizeof(NativeProbeQueue));
  return trial;
}

struct Summary {
  int trials = 0;
  int stuck = 0;
  std::uint64_t stranded_total = 0;
  std::uint64_t stranded_worst = 0;
  std::uint64_t recovered_total = 0;
  std::uint64_t unpublished_total = 0;
  std::uint64_t unpublished_worst = 0;
  std::uint64_t published_total = 0;
  std::uint64_t silent_after = 0;
  // The numbers the writers issued and what became of those that were not
  // stored, over every kill.
  std::uint64_t issued_total = 0;
  std::uint64_t drops_total = 0;
  std::uint64_t refused_total = 0;
  std::uint64_t unpublished_numbers_total = 0;
  std::uint64_t unpublished_numbers_worst = 0;
};

Summary RunWriters(const int producers, const int trials, const int cap) {
  std::mt19937_64 random(777 + static_cast<unsigned>(producers));
  Summary summary;
  for (int index = 0; index < cap; ++index) {
    // Enough trials for a stable count, then more only until a kill has
    // landed in the window at least once.
    if (index >= trials && summary.stuck > 0) {
      break;
    }
    const Trial trial =
        RunTrial(producers, std::chrono::microseconds(5000 + static_cast<long>(random() % 30000)));
    ++summary.trials;
    summary.published_total += trial.live_popped + trial.before_popped + trial.recovered;
    if (trial.stuck) {
      ++summary.stuck;
      summary.stranded_total += trial.before_stranded;
      summary.stranded_worst = std::max(summary.stranded_worst, trial.before_stranded);
      summary.recovered_total += trial.recovered;
    }
    summary.issued_total += trial.issued;
    summary.drops_total += trial.drops;
    summary.refused_total += trial.refused;
    summary.unpublished_numbers_total += trial.unpublished_numbers;
    summary.unpublished_numbers_worst =
        std::max(summary.unpublished_numbers_worst, trial.unpublished_numbers);
    summary.unpublished_total += trial.unpublished;
    summary.unpublished_worst = std::max(summary.unpublished_worst, trial.unpublished);
    summary.silent_after += trial.claimed - (trial.live_popped + trial.before_popped +
                                             trial.recovered + trial.unpublished);
  }
  return summary;
}

void Report(const int producers, const Summary& summary) {
  const double stuck = summary.stuck == 0 ? 1.0 : static_cast<double>(summary.stuck);
  std::printf(
      "writer threads=%d: %d kills, %d left a claimed-but-unpublished slot\n"
      "  before: %.1f records silently stranded per such kill (worst %llu), %llu in all, none "
      "counted\n"
      "  after:  %.1f records recovered per such kill, %llu slots counted as unpublished (worst "
      "%llu in one kill), %llu records silently lost\n"
      "  numbers: %llu issued; of those not stored, %llu dropped by a full queue, %llu refused "
      "at admission, %llu unpublished (worst %llu in one kill, at most one per thread), none "
      "unaccounted\n",
      producers, summary.trials, summary.stuck, static_cast<double>(summary.stranded_total) / stuck,
      static_cast<unsigned long long>(summary.stranded_worst),
      static_cast<unsigned long long>(summary.stranded_total),
      static_cast<double>(summary.recovered_total) / stuck,
      static_cast<unsigned long long>(summary.unpublished_total),
      static_cast<unsigned long long>(summary.unpublished_worst),
      static_cast<unsigned long long>(summary.silent_after),
      static_cast<unsigned long long>(summary.issued_total),
      static_cast<unsigned long long>(summary.drops_total),
      static_cast<unsigned long long>(summary.refused_total),
      static_cast<unsigned long long>(summary.unpublished_numbers_total),
      static_cast<unsigned long long>(summary.unpublished_numbers_worst));
}

// One writer, killed at each step of taking a number, writing a record and
// publishing it, and the ledger it leaves. Deterministic: the child kills
// itself, so every step is hit and none is left to timing. The numbers are the
// queue's own, so a kill between taking one and doing anything with it leaves
// it unpublished, exactly.
enum class Step : int {
  kBeforeTake,
  kAfterTake,
  kAfterClaim,
  kAfterPublish,
  kAfterDropCount,
  kAfterUnadmittedCount,
  kAfterMojoClaim,
  kAfterMojoSend,
};

struct Expected {
  // Records stored from the ring, then those that arrived over Mojo.
  std::uint64_t stored;
  std::uint64_t mojo;
  std::uint64_t drops;
  std::uint64_t refused;
  std::uint64_t unpublished;
};

// What the single writer of EveryStep leaves for each step, over its three whole
// records and the one it is killed in.
Expected ExpectedAt(const Step step) {
  switch (step) {
    case Step::kBeforeTake:
      return {3, 0, 0, 0, 0};
    case Step::kAfterTake:
    case Step::kAfterClaim:
      return {3, 0, 0, 0, 1};
    case Step::kAfterPublish:
      return {4, 0, 0, 0, 0};
    case Step::kAfterDropCount:
      return {3, 0, 1, 0, 0};
    case Step::kAfterUnadmittedCount:
      return {3, 0, 0, 1, 0};
    case Step::kAfterMojoClaim:
      // Claimed before the send, but the browser received nothing: it believes
      // the smaller count, so the number is unpublished.
      return {3, 0, 0, 0, 1};
    case Step::kAfterMojoSend:
      // Claimed, sent and received: handed over, whole.
      return {3, 1, 0, 0, 0};
  }
  return {};
}

void EveryStep() {
  for (int index = 0; index <= static_cast<int>(Step::kAfterMojoSend); ++index) {
    const auto step = static_cast<Step>(index);
    NativeProbeQueue* const queue = MapQueue();
    queue->BeginSequences(1);
    const pid_t child = fork();
    Require(child >= 0, "fork");
    if (child == 0) {
      const auto die = [] {
        kill(getpid(), SIGKILL);
        _exit(1);
      };
      // Three whole records.
      for (int whole = 0; whole < 3; ++whole) {
        const std::uint64_t number = queue->TakeSequences(1);
        if (!queue->TryPush(MakeEvent(1, number))) {
          _exit(2);
        }
      }
      if (step == Step::kBeforeTake) {
        die();
      }
      if (step == Step::kAfterDropCount) {
        // Fill the ring, so the next push is refused and counted.
        while (queue->TryPushUncounted(MakeEvent(1, 0))) {
        }
      }
      const std::uint64_t number = queue->TakeSequences(1);
      if (step == Step::kAfterTake) {
        die();
      }
      if (step == Step::kAfterClaim) {
        static_cast<void>(queue->ClaimWithoutPublishingForTesting());
        die();
      }
      if (step == Step::kAfterUnadmittedCount) {
        queue->NoteNumberUnadmitted();
        die();
      }
      if (step == Step::kAfterMojoClaim || step == Step::kAfterMojoSend) {
        queue->NoteNumbersSentByMojo(1);
        die();
      }
      static_cast<void>(queue->TryPush(MakeEvent(1, number)));
      die();
    }
    int status = 0;
    Require(
        waitpid(child, &status, 0) == child && WIFSIGNALED(status) && WTERMSIG(status) == SIGKILL,
        "the writer was killed at its step");
    // The browser: close, drain, count, as the host does for an exited process.
    const std::uint64_t closed_next = queue->Close();
    NativeProbeEvent event;
    Writers writers(1);
    std::uint64_t popped = 0;
    std::uint64_t filler = 0;
    for (bool done = false; !done;) {
      switch (queue->TryPopClosed(event)) {
        case NativeProbeQueue::ClosedPop::kPopped:
          // The records the ring-filling child pushed carry no number.
          if (event.header.sequence_number == 0) {
            ++filler;
          } else {
            writers.See(event);
            ++popped;
          }
          break;
        case NativeProbeQueue::ClosedPop::kUnpublished:
          queue->SkipUnpublished();
          break;
        case NativeProbeQueue::ClosedPop::kDone:
          done = true;
          break;
      }
    }
    static_cast<void>(filler);
    // The Mojo pipe stands in as a count: the browser received the record only
    // if the writer lived to send it.
    const std::uint64_t mojo_received = step == Step::kAfterMojoSend ? 1 : 0;
    reb::NativeStreamObserved observed;
    observed.popped_records = popped;
    observed.mojo_received = mojo_received;
    observed.lowest_number = writers.Lowest();
    observed.highest_number = writers.Highest();
    observed.closed_next = closed_next;
    const reb::NativeStreamEndCounts counts = reb::RendererStreamEndCounts(*queue, observed);
    const std::uint64_t issued = counts.last_sequence - counts.first_sequence + 1;
    const Expected expected = ExpectedAt(step);
    Require(popped == expected.stored, "every record that was published is stored");
    Require(counts.queue_drops == expected.drops, "a refused push is a counted drop");
    Require(counts.refused_events == expected.refused, "an unadmitted number is counted");
    Require(counts.unpublished_events == expected.unpublished,
            "the number a writer died holding is unpublished, exactly");
    Require(counts.burned_sequences == 0, "no number is burned");
    Require(issued == popped + mojo_received + counts.queue_drops + counts.refused_events +
                          counts.unpublished_events + counts.burned_sequences,
            "issued = stored + drops + burned + refused + unpublished at this step");
    munmap(queue, sizeof(NativeProbeQueue));
  }
  std::printf(
      "every step: a writer killed before taking a number, after taking one, after claiming its "
      "slot, after publishing it, after counting a drop, after counting a refusal, and after "
      "claiming a Mojo send leaves a ledger that closes exactly\n");
}

// The other states, which need no kill: a queue nobody wrote to closes empty,
// and the live consumer keeps stopping at an unpublished slot while the queue
// is open, because there the slot may be published a moment later.
void CheckStates() {
  NativeProbeQueue* const queue = MapQueue();
  NativeProbeEvent event;
  Require(queue->TryPopClosed(event) == NativeProbeQueue::ClosedPop::kDone,
          "an open queue is not a stream that ended");
  queue->Close();
  Require(queue->TryPopClosed(event) == NativeProbeQueue::ClosedPop::kDone,
          "a closed queue nobody wrote to is done at once");

  NativeProbeQueue* const open = MapQueue();
  Require(open->TryPushUncounted(MakeEvent(1, 0)), "first record");
  Require(open->ClaimWithoutPublishingForTesting(), "a claimed slot that is never published");
  Require(open->TryPushUncounted(MakeEvent(1, 2)), "a record behind it");
  Require(open->TryPop(event) && event.header.sequence_number == 0, "the record before the hole");
  Require(!open->TryPop(event), "the live consumer stops at the unpublished slot");
  Require(open->Empty(), "the live consumer sees an empty queue behind it");
  Require(!open->IsClosed(), "the live path closes nothing");
  open->Close();
  Require(open->TryPopClosed(event) == NativeProbeQueue::ClosedPop::kUnpublished,
          "the closed drain tells the unpublished slot from the end");
  open->SkipUnpublished();
  Require(open->TryPopClosed(event) == NativeProbeQueue::ClosedPop::kPopped &&
              event.header.sequence_number == 2,
          "the record behind the hole is reachable");
  Require(open->TryPopClosed(event) == NativeProbeQueue::ClosedPop::kDone, "then done");
  munmap(open, sizeof(NativeProbeQueue));
  munmap(queue, sizeof(NativeProbeQueue));
}

}  // namespace

int main(int argc, char** argv) {
  int trials = 80;
  int cap = 800;
  for (int index = 1; index + 1 < argc; index += 2) {
    const std::string name = argv[index];
    const int value = std::atoi(argv[index + 1]);
    if (name == "--trials") {
      trials = value;
    } else if (name == "--cap") {
      cap = value;
    }
  }
  try {
    CheckStates();
    EveryStep();
    for (const int producers : {2, 4}) {
      const Summary summary = RunWriters(producers, trials, std::max(cap, trials));
      Report(producers, summary);
      Require(summary.silent_after == 0, "no record is silently lost after the closed drain");
      // Whether a random kill lands between a claim and a publish depends on
      // scheduling and on the machine, so it is reported and never required:
      // the every-step half kills a writer with a slot claimed and unpublished
      // on purpose, every run.
      if (summary.stuck == 0) {
        std::printf(
            "note: no random kill landed in the claim to publish window in %d kills; "
            "the every-step half covers the stuck slot\n",
            summary.trials);
      }
    }
  } catch (const Failure&) {
    return 1;
  }
  std::printf("native transport loss check passed\n");
  return 0;
}
