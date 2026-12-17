#ifndef REB_CAPTURE_STREAM_END_HPP_
#define REB_CAPTURE_STREAM_END_HPP_

#include <array>
#include <cstddef>
#include <cstdint>
#include <span>

#include "reb/event.hpp"

namespace reb {

// A capture_stream_end record (type 54) is what a producer says about one of
// its event streams when that stream ends: the first and last sequence number
// the stream issued, and how many of those numbers stand for events that never
// reached the broker. Without it a reader sees only the highest sequence it
// received, so the tail of a stream that died looks complete. The broker
// stores the record like any other and applies neither the category mask nor
// the expiry to it, because it is accounting for what the session recorded,
// not an observation. See protocol/capture-completeness-v1.md.
inline constexpr std::uint16_t kCaptureStreamEndPayloadVersion = 1;
inline constexpr std::size_t kCaptureStreamEndPayloadSize = 64;

// Why the stream ended. Anything else is refused.
enum class CaptureStreamEndReason : std::uint16_t {
  kUnknown = 0,
  // The producer closed the stream itself, so its counters are final.
  kCleanStop = 1,
  // The process exited or crashed and another process wrote this record from
  // the stream's shared memory.
  kProcessExit = 2,
  // The session's own deadline passed.
  kSessionExpired = 3,
  // The browser shut down.
  kBrowserShutdown = 4,
  // The producer gave up waiting for room and kept running. The counters
  // describe what it had at that moment, not the stream's end.
  kStalled = 5,
  // The producer replaced or disabled this queue and may go on in another
  // span. The span's counters are final; the stream may not be.
  kReconfigured = 6,
};
inline constexpr std::uint16_t kCaptureStreamEndReasonLast = 6;

// Version 1, 64 bytes, little-endian, every unnamed byte zero.
//
// A record describes one span of a stream: the numbers first_sequence to
// last_sequence. first_sequence and last_sequence bound the numbers the span
// issued, so the reader counts issued = last - first + 1, and zero when last
// is first - 1. The record itself takes the next number, last_sequence + 1, in
// the stream that carries it. queue_drops are events a full queue refused,
// burned numbers were used for something that is not an event (the v0.6.0
// browser burns one for each request body it reads), refused events were
// turned away at admission after taking a number, unpublished events took a
// number for an event the process was still writing when it died, and excluded
// events were left out on purpose by a session rule, after a page process had
// given them a number (the requests of extension workers, and of service
// workers no page used). The browser counts the excluded ones and never the
// page. All five are producer counts of numbers inside [first_sequence,
// last_sequence], so a reader can close the ledger exactly:
// issued = stored + queue_drops + burned + refused + unpublished + excluded.
// A count beyond 32 bits does not fit excluded_events and goes in
// refused_events, so it can never hide a loss.
// A stream may have several records (a stalled one, restated later, or one
// span after another when a queue is reconfigured); see
// protocol/capture-completeness-v1.md for how a reader reads them together.
struct CaptureStreamEndPayload final {
  std::uint16_t version = kCaptureStreamEndPayloadVersion;
  std::uint16_t size = kCaptureStreamEndPayloadSize;
  CaptureStreamEndReason reason = CaptureStreamEndReason::kUnknown;
  // The process whose stream this ends. It is the writer's own process unless
  // the browser writes the record for a renderer that died.
  std::uint32_t stream_process_id = 0;
  // Numbers in the span whose records the browser left out because of a
  // session rule. Anything above zero is a named exclusion, not a loss, and a
  // reader accepts it as one only if the session holds an exclusion record
  // for the process (capture_exclusion, type 36).
  std::uint32_t excluded_events = 0;
  std::uint64_t first_sequence = 0;
  std::uint64_t last_sequence = 0;
  std::uint64_t queue_drops = 0;
  std::uint64_t burned_sequences = 0;
  std::uint64_t refused_events = 0;
  // Numbers issued for events the process was still writing when it died.
  // Anything above zero is loss.
  std::uint64_t unpublished_events = 0;
};

namespace capture_stream_end_detail {
inline void Put(std::span<std::byte> out,
                const std::size_t offset,
                const std::uint64_t value,
                const std::size_t size) noexcept {
  for (std::size_t index = 0; index < size; ++index)
    out[offset + index] = static_cast<std::byte>((value >> (8U * index)) & 0xffU);
}
inline std::uint64_t Get(std::span<const std::byte> bytes,
                         const std::size_t offset,
                         const std::size_t size) noexcept {
  std::uint64_t result = 0;
  for (std::size_t index = 0; index < size; ++index)
    result |= static_cast<std::uint64_t>(std::to_integer<std::uint8_t>(bytes[offset + index]))
              << (8U * index);
  return result;
}
}  // namespace capture_stream_end_detail

[[nodiscard]] inline std::array<std::byte, kCaptureStreamEndPayloadSize>
EncodeCaptureStreamEndPayload(const CaptureStreamEndPayload& value) noexcept {
  using capture_stream_end_detail::Put;
  std::array<std::byte, kCaptureStreamEndPayloadSize> out{};
  Put(out, 0, value.version, 2);
  Put(out, 2, value.size, 2);
  Put(out, 4, static_cast<std::uint16_t>(value.reason), 2);
  Put(out, 8, value.stream_process_id, 4);
  Put(out, 12, value.excluded_events, 4);
  Put(out, 16, value.first_sequence, 8);
  Put(out, 24, value.last_sequence, 8);
  Put(out, 32, value.queue_drops, 8);
  Put(out, 40, value.burned_sequences, 8);
  Put(out, 48, value.refused_events, 8);
  Put(out, 56, value.unpublished_events, 8);
  return out;
}

// Decodes the fields. False for a wrong size or a byte that must be zero and
// is not: bytes 6 and 7.
[[nodiscard]] inline bool DecodeCaptureStreamEndPayload(std::span<const std::byte> bytes,
                                                        CaptureStreamEndPayload& value) noexcept {
  using capture_stream_end_detail::Get;
  if (bytes.size() != kCaptureStreamEndPayloadSize)
    return false;
  for (const std::size_t index : {6U, 7U})
    if (bytes[index] != std::byte{0})
      return false;
  value.version = static_cast<std::uint16_t>(Get(bytes, 0, 2));
  value.size = static_cast<std::uint16_t>(Get(bytes, 2, 2));
  value.reason = static_cast<CaptureStreamEndReason>(Get(bytes, 4, 2));
  value.stream_process_id = static_cast<std::uint32_t>(Get(bytes, 8, 4));
  value.excluded_events = static_cast<std::uint32_t>(Get(bytes, 12, 4));
  value.first_sequence = Get(bytes, 16, 8);
  value.last_sequence = Get(bytes, 24, 8);
  value.queue_drops = Get(bytes, 32, 8);
  value.burned_sequences = Get(bytes, 40, 8);
  value.refused_events = Get(bytes, 48, 8);
  value.unpublished_events = Get(bytes, 56, 8);
  return true;
}

// Whether `event` is a well formed capture_stream_end record: the envelope's
// type and category, and a payload that decodes with its own version, size and
// a reason this protocol defines, naming a real process and a sequence range
// that starts at 1 or later and does not run backwards.
[[nodiscard]] bool IsValidCaptureStreamEnd(const EventRecord& event) noexcept;

}  // namespace reb

#endif  // REB_CAPTURE_STREAM_END_HPP_
