// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// What killing a renderer does to the real NativeProbeQueue, before and after
// the closed-bit protocol (README.md in this directory).
//
// The child process stands in for a renderer: P producer threads push records
// into a shared mapping flat out. The parent stands in for the browser: it
// drains the way the live consumer does (TryPop), kills the child at a seeded
// pseudo-random moment, and then drains what is left twice on the same queue.
//
//   before: TryPop only, as FinishAfterExit did. A slot claimed by a producer
//           that died before it published it stops TryPop for good, so every
//           record published behind it stays stranded and nothing counts it.
//   after:  Close(), then TryPopClosed and SkipUnpublished, as the host does.
//           Every published record is recovered and each slot that was
//           claimed and never published is counted.
//
// Timing only decides how often a kill lands inside a producer's claim to
// publish window. The assertions below are accounting identities that hold
// for every timing, and the run fails if no kill landed in the window within
// the trial budget, because then it would not have exercised what it claims.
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
#include <string>
#include <thread>
#include <vector>

#include "native_probe_queue.h"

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
      for (std::uint64_t number = 0;; ++number) {
        event.header.sequence_number = number;
        event.header.monotonic_time_ns = Stamp(thread, number);
        // Wait for room. This keeps the ring full so producers sit between
        // their claim and their publish as often as they can.
        while (!queue->TryPushUncounted(event)) {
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
  explicit Writers(const int producers) : next_(static_cast<std::size_t>(producers), 0) {}

  void See(const NativeProbeEvent& event) {
    const std::uint32_t thread = event.header.thread_id;
    Require(thread >= 1 && thread <= next_.size(), "record from an unknown writer thread");
    std::uint64_t& next = next_[thread - 1];
    Require(event.header.sequence_number == next, "a writer's records arrive in order, no hole");
    Require(event.header.monotonic_time_ns == Stamp(thread, next), "a record arrives intact");
    ++next;
  }

  [[nodiscard]] std::uint64_t Total() const {
    std::uint64_t total = 0;
    for (const std::uint64_t count : next_) {
      total += count;
    }
    return total;
  }

 private:
  std::vector<std::uint64_t> next_;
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
};

Trial RunTrial(const int producers, const std::chrono::microseconds live) {
  NativeProbeQueue* const queue = MapQueue();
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
  queue->Close();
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
  // Nothing is left and nothing more is reachable.
  Require(queue->TryPopClosed(event) == NativeProbeQueue::ClosedPop::kDone,
          "the closed queue is drained");
  const std::uint64_t dropped_before = queue->DroppedCount();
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
      "%llu in one kill), %llu records silently lost\n",
      producers, summary.trials, summary.stuck, static_cast<double>(summary.stranded_total) / stuck,
      static_cast<unsigned long long>(summary.stranded_worst),
      static_cast<unsigned long long>(summary.stranded_total),
      static_cast<double>(summary.recovered_total) / stuck,
      static_cast<unsigned long long>(summary.unpublished_total),
      static_cast<unsigned long long>(summary.unpublished_worst),
      static_cast<unsigned long long>(summary.silent_after));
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
    for (const int producers : {2, 4}) {
      const Summary summary = RunWriters(producers, trials, std::max(cap, trials));
      Report(producers, summary);
      Require(summary.silent_after == 0, "no record is silently lost after the closed drain");
      Require(summary.stuck > 0,
              "a kill landed between a claim and a publish, so the check exercised the stuck slot");
    }
  } catch (const Failure&) {
    return 1;
  }
  std::printf("native transport loss check passed\n");
  return 0;
}
