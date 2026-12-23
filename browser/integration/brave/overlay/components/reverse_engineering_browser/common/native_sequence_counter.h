// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_SEQUENCE_COUNTER_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_SEQUENCE_COUNTER_H_

#include <algorithm>
#include <atomic>
#include <cstdint>

#if __has_include("brave/components/reverse_engineering_browser/common/native_probe_queue.h")
#include "brave/components/reverse_engineering_browser/common/native_probe_queue.h"
#else
#include "native_probe_queue.h"
#endif

namespace reb {

// A page process's sequence numbers. While a queue is bound the number source
// is the queue's own word in shared memory (NativeProbeQueue::TakeSequences),
// so a process killed at any instruction leaves the browser the exact last
// number it issued. Before the first queue the source is a process-local word
// with the same protocol, and Bind continues from wherever it ended.
//
// A number is taken only for a record that is then offered to the stream.
// Takers get 0 when numbering has ended (the browser closed the stream, and no
// successor is bound yet): the record is then in no stream and is not emitted,
// and the queue counts it (NativeProbeQueue::ClosedTakes) so the browser can
// report it. Nothing here waits or retries: a take is one fetch_add.
class NativeSequenceCounter final {
 public:
  // The same shape as std::atomic<uint64_t>::fetch_add for the callers that
  // take a number: returns the first number issued, or 0 for none.
  std::uint64_t fetch_add(const std::uint64_t amount, const std::memory_order) noexcept {
    for (int attempt = 0; attempt < 3; ++attempt) {
      NativeProbeQueue* const queue = queue_.load(std::memory_order_acquire);
      const std::uint64_t number =
          queue ? queue->TakeSequences(amount) : NativeTakeSequences(local_, amount);
      if (number != 0) {
        return number;
      }
      // Retired with no successor yet: the record is in no stream. A taker
      // that raced the first Bind sees the new queue on its next attempt.
      if (queue && queue_.load(std::memory_order_acquire) == queue) {
        // The browser ended this stream: these records fell between two
        // spans, and the queue says how many.
        if (queue->SequencesRetired()) {
          queue->NoteClosedTakes(amount);
        }
        return 0;
      }
    }
    return 0;
  }

  // Ends the numbering of the current queue and begins `queue`, whose stream
  // continues at the number after the last the previous one issued. Called
  // from the serialized control sequence that configures the process, before
  // the configuration's emitters are set. A queue's mapping stays valid for
  // the life of the process: a thread that took a number from the old queue
  // just before may still count its record there, and does no harm.
  //
  // Where the stream continues is the largest of three: what this process
  // read when it retired the previous queue itself (exact only if it was the
  // one that retired it), the start the browser wrote into `queue` (the final
  // number of the queue it closed, which only it can read exactly), and where
  // this process last knew numbering stood.
  void Bind(NativeProbeQueue* const queue) noexcept {
    if (!queue) {
      return;
    }
    NativeProbeQueue* const previous = queue_.load(std::memory_order_acquire);
    bool exact = true;
    const std::uint64_t ended = previous && previous != queue
                                    ? previous->RetireSequences(&exact)
                                    : NativeRetireSequences(local_, &exact);
    std::uint64_t start = next_start_.load(std::memory_order_relaxed);
    start = std::max(start, exact ? ended : 0);
    start = std::max(start, std::min(queue->StartHint(), kNativeSequenceLimit));
    next_start_.store(start, std::memory_order_relaxed);
    queue->BeginSequences(start);
    queue_.store(queue, std::memory_order_release);
  }

  // Ends numbering and detaches from the queue (the transport's Disable): no
  // number is issued until the next Bind, which continues from here. The
  // mapping outlives this call, so the queue is read once more, for its final
  // number when this call retires it.
  void Unbind() noexcept {
    NativeProbeQueue* const previous = queue_.exchange(nullptr, std::memory_order_acq_rel);
    if (previous) {
      bool exact = true;
      const std::uint64_t ended = previous->RetireSequences(&exact);
      if (exact && ended > next_start_.load(std::memory_order_relaxed)) {
        next_start_.store(ended, std::memory_order_relaxed);
      }
    }
  }

  // For tests whose queues are destroyed while still bound: forgets the queue
  // without reading it. Production queues are mapped for the life of the
  // process and never need this.
  void ForgetQueueForTesting() noexcept { queue_.store(nullptr, std::memory_order_release); }

  // For tests that call SetEmitters without a transport: numbering starts over
  // from the process-local word at `first`, as in a process that has not yet
  // configured.
  void ResetForTesting(const std::uint64_t first) noexcept {
    queue_.store(nullptr, std::memory_order_release);
    local_.store(first, std::memory_order_relaxed);
    next_start_.store(first, std::memory_order_relaxed);
  }

  // A record of this process took a number and was turned away before the
  // queue: counted in the stream that issued the number.
  void NoteUnadmitted() const noexcept {
    if (NativeProbeQueue* const queue = queue_.load(std::memory_order_acquire)) {
      queue->NoteNumberUnadmitted();
    }
  }

  // NativeProbeQueue::SayHeld in the stream that is being numbered.
  template <class Holds, class StillRecorded>
  void SayHeld(const NativeHeld kind,
               const Holds& holds,
               const StillRecorded& still_recorded) const noexcept {
    if (NativeProbeQueue* const queue = queue_.load(std::memory_order_acquire)) {
      queue->SayHeld(kind, holds, still_recorded);
    }
  }

 private:
  std::atomic<std::uint64_t> local_{1};
  std::atomic<std::uint64_t> next_start_{1};
  std::atomic<NativeProbeQueue*> queue_{nullptr};
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_SEQUENCE_COUNTER_H_
