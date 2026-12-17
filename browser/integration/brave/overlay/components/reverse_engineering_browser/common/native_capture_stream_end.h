// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_CAPTURE_STREAM_END_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_CAPTURE_STREAM_END_H_

#include <cstddef>
#include <cstdint>

#if __has_include("brave/components/reverse_engineering_browser/common/native_probe_event.h")
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"
#else
#include "native_probe_event.h"
#endif

namespace reb {

// capture_stream_end, the producer half of include/reb/capture_stream_end.hpp
// (protocol/capture-completeness-v1.md has the layout, protocol/
// native-stream-end-v1.md what each native stream puts in it): a producer's
// account of one event stream when it ends. Version 1, 64 bytes, little-endian.
inline constexpr std::uint16_t kNativeCaptureStreamEndPayloadVersion = 1;
inline constexpr std::size_t kNativeCaptureStreamEndPayloadSize = 64;

// The numbers the core's CaptureStreamEndReason gives them.
enum class NativeStreamEndReason : std::uint16_t {
  // The producer, or the browser on its behalf, closed the stream itself.
  kCleanStop = 1,
  // The page process exited or crashed; the browser wrote the record.
  kProcessExit = 2,
  kSessionExpired = 3,
  // The browser quit.
  kBrowserShutdown = 4,
  kStalled = 5,
  // The queue was replaced or disabled; the span's counts are final and the
  // stream may go on in another span.
  kReconfigured = 6,
};

struct NativeStreamEndCounts final {
  // The first sequence number the stream could issue and the last it did;
  // last is first - 1 for a stream that issued none.
  std::uint64_t first_sequence = 1;
  std::uint64_t last_sequence = 0;
  // Numbers of events a full or closed queue refused.
  std::uint64_t queue_drops = 0;
  // Numbers used for something that is not an event. The browser takes a
  // number only for a record it then emits, so this is 0 unless a path does
  // not; anything above 0 makes a session read unproven.
  std::uint64_t burned_sequences = 0;
  // Events turned away at admission after taking a number.
  std::uint64_t refused_events = 0;
  // Numbers whose records the browser left out on purpose by a session rule
  // (extension workers and service workers no page used), counted by the
  // browser alone. The field is 32 bits wide: what does not fit is refused,
  // never excluded, so it cannot hide a loss (SplitExcluded).
  std::uint32_t excluded_events = 0;
  // Numbers issued for events the process never handed over: it died with a
  // slot claimed and unwritten, or between taking a number and offering the
  // record.
  std::uint64_t unpublished_events = 0;
};

// Splits the numbers a stream left out on purpose into the 32-bit field the
// record has for them and the rest, which the record counts as refused. The
// caller adds the rest to refused_events.
[[nodiscard]] inline std::uint64_t SplitExcluded(const std::uint64_t excluded,
                                                 NativeStreamEndCounts& counts) noexcept {
  constexpr std::uint64_t kField = 0xffffffffULL;
  counts.excluded_events = static_cast<std::uint32_t>(excluded < kField ? excluded : kField);
  return excluded - counts.excluded_events;
}

// The browser's own stream as its end record counts it. The browser takes the
// numbers `first` to `next - 1` and every one is a record it sent (`sent`, of
// which the transport then `dropped` some), turned away at admission
// (`refused`), or not a record at all: that remainder is what a path took and
// did not use, the only numbers it may call burned. A count above what the
// stream held is shrunk to fit.
[[nodiscard]] inline NativeStreamEndCounts BrowserStreamEndCounts(
    const std::uint64_t first,
    const std::uint64_t next,
    const std::uint64_t sent,
    const std::uint64_t dropped,
    const std::uint64_t refused) noexcept {
  const std::uint64_t issued = next > first ? next - first : 0;
  const std::uint64_t explained = sent > issued ? issued : sent;
  const std::uint64_t unexplained = issued - explained > refused ? issued - explained - refused : 0;
  NativeStreamEndCounts counts;
  counts.first_sequence = first;
  counts.last_sequence = first + issued - 1;
  counts.queue_drops = dropped > explained ? explained : dropped;
  counts.burned_sequences = unexplained;
  counts.refused_events = refused;
  return counts;
}

// `stream_process_id` is the process whose stream the record ends: a page
// process's operating system id, or the browser's own for the browser stream.
// The record itself takes the browser's next sequence number, `process_id` is
// the browser's, and every envelope field a stream end cannot use stays zero.
[[nodiscard]] inline NativeProbeEvent MakeNativeCaptureStreamEndEvent(
    const std::uint64_t session_id,
    const std::uint64_t sequence_number,
    const std::uint64_t monotonic_time_ns,
    const std::uint32_t process_id,
    const std::uint32_t thread_id,
    const std::uint32_t stream_process_id,
    const NativeStreamEndReason reason,
    const NativeStreamEndCounts& counts) noexcept {
  NativeProbeEvent event;
  event.header.category = NativeProbeCategory::kRuntime;
  event.header.type = NativeProbeType::kCaptureStreamEnd;
  event.header.session_id = session_id;
  event.header.sequence_number = sequence_number;
  event.header.monotonic_time_ns = monotonic_time_ns;
  event.header.process_id = process_id;
  event.header.thread_id = thread_id;
  event.header.payload_size = static_cast<std::uint32_t>(kNativeCaptureStreamEndPayloadSize);
  const auto put = [&event](const std::size_t offset, const std::uint64_t value,
                            const std::size_t size) {
    for (std::size_t index = 0; index < size; ++index)
      event.inline_payload[offset + index] =
          static_cast<std::byte>((value >> (8U * index)) & 0xffU);
  };
  put(0, kNativeCaptureStreamEndPayloadVersion, 2);
  put(2, kNativeCaptureStreamEndPayloadSize, 2);
  put(4, static_cast<std::uint16_t>(reason), 2);
  put(8, stream_process_id, 4);
  put(12, counts.excluded_events, 4);
  put(16, counts.first_sequence, 8);
  put(24, counts.last_sequence, 8);
  put(32, counts.queue_drops, 8);
  put(40, counts.burned_sequences, 8);
  put(48, counts.refused_events, 8);
  put(56, counts.unpublished_events, 8);
  return event;
}

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_CAPTURE_STREAM_END_H_
