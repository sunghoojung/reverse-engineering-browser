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

// capture_stream_end, the producer half of include/reb/capture_stream_end.hpp:
// the browser's final counts of one record stream, written once when the
// stream ends (protocol/README.md, "Capture stream end").
inline constexpr std::uint16_t kNativeCaptureStreamEndPayloadVersion = 1;
inline constexpr std::size_t kNativeCaptureStreamEndPayloadSize = 40;

enum class NativeStreamEndReason : std::uint8_t {
  kExit = 1,
  kDisabled = 2,
  kReconfigured = 3,
  kStopped = 4,
};

struct NativeStreamEndCounts final {
  std::uint64_t last_sequence = 0;
  std::uint64_t records_drained = 0;
  std::uint64_t records_dropped = 0;
  std::uint64_t slots_unpublished = 0;
};

// `stream_process_id` is the process the record closes: a renderer's operating
// system pid, the browser's own for the browser stream, or 0 for a renderer
// that never reported one. The sequence number is the browser's.
[[nodiscard]] inline NativeProbeEvent MakeNativeCaptureStreamEndEvent(
    const std::uint64_t session_id,
    const NativeProbeCategory category,
    const std::uint64_t sequence_number,
    const std::uint64_t monotonic_time_ns,
    const std::uint32_t process_id,
    const std::uint32_t thread_id,
    const std::uint32_t stream_process_id,
    const NativeStreamEndReason reason,
    const NativeStreamEndCounts& counts) noexcept {
  NativeProbeEvent event;
  event.header.category = category;
  event.header.type = NativeProbeType::kCaptureStreamEnd;
  event.header.session_id = session_id;
  event.header.sequence_number = sequence_number;
  event.header.monotonic_time_ns = monotonic_time_ns;
  event.header.process_id = process_id;
  event.header.thread_id = thread_id;
  event.header.initiator_process_id = stream_process_id;
  event.header.payload_size = kNativeCaptureStreamEndPayloadSize;
  const auto put = [&event](const std::size_t offset, const std::uint64_t value,
                            const std::size_t size) {
    for (std::size_t index = 0; index < size; ++index)
      event.inline_payload[offset + index] =
          static_cast<std::byte>((value >> (8U * index)) & 0xffU);
  };
  put(0, kNativeCaptureStreamEndPayloadVersion, 2);
  put(2, kNativeCaptureStreamEndPayloadSize, 2);
  put(4, static_cast<std::uint8_t>(reason), 1);
  put(8, counts.last_sequence, 8);
  put(16, counts.records_drained, 8);
  put(24, counts.records_dropped, 8);
  put(32, counts.slots_unpublished, 8);
  return event;
}

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_CAPTURE_STREAM_END_H_
