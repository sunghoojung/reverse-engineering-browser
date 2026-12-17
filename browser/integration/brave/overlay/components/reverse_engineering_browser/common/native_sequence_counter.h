// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_SEQUENCE_COUNTER_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_SEQUENCE_COUNTER_H_

#include <atomic>
#include <cstdint>

#if __has_include("brave/components/reverse_engineering_browser/common/native_probe_queue.h")
#include "brave/components/reverse_engineering_browser/common/native_probe_queue.h"
#else
#include "native_probe_queue.h"
#endif

namespace reb {

// A page process's sequence numbers: one counter for every record the process
// issues, from any thread. Each number is also published to the shared queue
// the browser reads, so that when the process dies the browser still knows the
// last number it issued, including numbers whose record never reached the
// queue. The counter itself stays process-local, so a number is never issued
// twice, and publishing is a bounded, lock-free maximum: no thread waits for
// another or for the browser.
class NativeSequenceCounter final {
 public:
  // Same contract as std::atomic<uint64_t>::fetch_add for the callers that
  // take a number: returns the number issued.
  std::uint64_t fetch_add(const std::uint64_t amount, const std::memory_order order) noexcept {
    const std::uint64_t issued = local_.fetch_add(amount, order);
    if (NativeProbeQueue* const queue = queue_.load(std::memory_order_relaxed)) {
      queue->NoteSequenceIssued(issued + amount - 1);
    }
    return issued;
  }

  // Starts publishing to `queue`, whose stream begins at the next number this
  // counter issues. Called from the serialized control sequence that
  // configures the process, before the configuration's emitters are set. The
  // queue's mapping must stay valid for the life of the process: a thread that
  // took a number just before the call may still publish to the queue it was
  // bound to, and does no harm there.
  void Bind(NativeProbeQueue* const queue) noexcept {
    if (queue) {
      queue->BeginSequences(local_.load(std::memory_order_relaxed));
    }
    queue_.store(queue, std::memory_order_seq_cst);
    if (queue) {
      // A thread that took a number after the load above and read the old
      // queue before the store above would otherwise leave that number out.
      queue->NoteSequenceIssued(local_.load(std::memory_order_seq_cst) - 1);
    }
  }

 private:
  std::atomic<std::uint64_t> local_{1};
  std::atomic<NativeProbeQueue*> queue_{nullptr};
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_SEQUENCE_COUNTER_H_
