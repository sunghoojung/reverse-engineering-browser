// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_STREAM_LEDGER_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_STREAM_LEDGER_H_

#include <algorithm>
#include <cstdint>
#include <limits>

#if __has_include("brave/components/reverse_engineering_browser/common/native_probe_queue.h")
#include "brave/components/reverse_engineering_browser/common/native_capture_stream_end.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_queue.h"
#else
#include "native_capture_stream_end.h"
#include "native_probe_queue.h"
#endif

namespace reb {

// What the browser itself saw of one renderer stream while it drained it:
// every figure is the browser's own count, which a page process cannot change.
struct NativeStreamObserved final {
  // Records popped from the queue, and numbered records received over Mojo.
  std::uint64_t popped_records = 0;
  std::uint64_t mojo_received = 0;
  // Of those, records this host left out on purpose, and records the session
  // turned away at admission.
  std::uint64_t excluded_records = 0;
  std::uint64_t session_refused = 0;
  // The lowest and highest sequence number a popped record carried; 0 if none.
  std::uint64_t lowest_number = 0;
  std::uint64_t highest_number = 0;
};

// A renderer stream's end record counts (protocol/native-stream-end-v1.md),
// from the queue's shared words after Close() retired its number word and the
// final drain. The words were written by a page process, so each is a claim:
//   issued      the numbers first to last the renderer says it took, widened
//               to cover every number the browser received;
//   handed over popped records and the numbers received over Mojo, up to what the
//               renderer says it sent;
//   queue_drops and unadmitted: numbers the renderer says a full queue or
//               admission turned away;
//   unpublished everything issued that was not handed over or counted: a
//               process killed with a slot claimed and unwritten, or between
//               taking a number and offering the record.
// The claims are cut so that their sum never exceeds the numbers issued, so a
// lie costs the stream its completeness and nothing else: a record that
// disagrees with what was stored reads incomplete, and nothing a page writes
// reads complete. Returns first_sequence 0 for a queue no producer began.
[[nodiscard]] inline NativeStreamEndCounts RendererStreamEndCounts(
    const NativeProbeQueue& queue,
    const NativeStreamObserved& observed) noexcept {
  NativeStreamEndCounts counts;
  const std::uint64_t claimed_first = queue.FirstSequence();
  if (claimed_first == 0) {
    counts.first_sequence = 0;
    counts.last_sequence = 0;
    return counts;
  }
  constexpr std::uint64_t kMax = std::numeric_limits<std::uint64_t>::max();
  std::uint64_t first = claimed_first;
  std::uint64_t last = std::max(queue.NextSequence(), first) - 1;
  if (observed.lowest_number != 0) {
    first = std::min(first, observed.lowest_number);
    last = std::max(last, observed.highest_number);
  }
  const std::uint64_t issued = last - first + 1;
  const auto add = [](const std::uint64_t a, const std::uint64_t b) {
    return a > kMax - b ? kMax : a + b;
  };
  std::uint64_t room = issued;
  const auto claim = [&room](const std::uint64_t count) {
    const std::uint64_t taken = std::min(count, room);
    room -= taken;
    return taken;
  };
  // The renderer counts a Mojo send before it makes it: believe it no further
  // than the records that arrived.
  static_cast<void>(claim(
      add(observed.popped_records, std::min(queue.NumbersSentByMojo(), observed.mojo_received))));
  counts.first_sequence = first;
  counts.last_sequence = last;
  counts.queue_drops = claim(queue.NumbersDropped());
  const std::uint64_t unadmitted = claim(queue.NumbersUnadmitted());
  counts.refused_events = add(add(unadmitted, observed.excluded_records), observed.session_refused);
  counts.unpublished_events = room;
  return counts;
}

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_STREAM_LEDGER_H_
