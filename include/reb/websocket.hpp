#ifndef REB_WEBSOCKET_HPP_
#define REB_WEBSOCKET_HPP_
#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <span>
#include <string_view>
#include "reb/event.hpp"
#include "reb/network_request.hpp"
namespace reb {
// WebSocket records and the message log, see protocol/native-websocket-v1.md.
// The Brave overlay's common/native_websocket.h is the producer half;
// tests/websocket_test.cpp keeps the two in step.
inline constexpr std::uint16_t kWebSocketPayloadVersion = 1;
inline constexpr std::size_t kWebSocketRecorderPayloadSize = 80;
inline constexpr std::size_t kWebSocketExtensionsBytes = 112;
// Chromium's close reason limit: 125 bytes of a control frame less the code.
inline constexpr std::uint16_t kWebSocketReasonBytes = 123;
// The most messages or bytes a record can count. No connection gets there, so a
// larger number is damage, and up to here sums and JSON numbers stay exact.
inline constexpr std::uint64_t kWebSocketMostCounted = std::uint64_t{1} << 53U;

enum class WebSocketRecorderState : std::uint8_t { kStarted = 1, kEnded = 2 };
inline constexpr std::uint8_t kWebSocketRecorderContent = 1U << 0U;
inline constexpr std::uint8_t kWebSocketRecorderLogs = 1U << 1U;
inline constexpr std::uint8_t kWebSocketRecorderCountsOthers = 1U << 2U;

inline constexpr std::uint8_t kWebSocketProtocolSelected = 1U << 0U;
inline constexpr std::uint8_t kWebSocketExtensionsTruncated = 1U << 1U;
inline constexpr std::uint8_t kWebSocketDeflate = 1U << 2U;
inline constexpr std::uint8_t kWebSocketWireObserved = 1U << 3U;

enum class WebSocketSegmentState : std::uint8_t {
  kCaptured = 1,
  kCapturedCut = 2,
  kNotCapturedArtifactUnavailable = 10,
  kNotCapturedTransferRefused = 11,
  kNotCapturedDiskReserve = 13,
};
inline constexpr std::uint8_t kWebSocketSegmentContent = 1U << 0U;

enum class WebSocketCloser : std::uint8_t {
  kPage = 1,
  kServer = 2,
  kNetwork = 3,
  kPageGone = 4,
  kBrowser = 5,
  kStillOpen = 6,
};
inline constexpr std::uint8_t kWebSocketClosedOpened = 1U << 0U;
inline constexpr std::uint8_t kWebSocketClosedClean = 1U << 1U;
inline constexpr std::uint8_t kWebSocketClosedCodePresent = 1U << 2U;
inline constexpr std::uint8_t kWebSocketClosedReasonInLog = 1U << 3U;
inline constexpr std::uint8_t kWebSocketClosedWireComplete = 1U << 4U;

struct WebSocketRecorderPayload final {
  std::uint16_t version = 0;
  std::uint16_t size = 0;
  std::uint8_t state = 0;
  std::uint8_t flags = 0;
  std::uint64_t connections = 0;
  std::uint64_t opened = 0;
  std::uint64_t still_open = 0;
  std::uint64_t sent_messages = 0;
  std::uint64_t received_messages = 0;
  std::uint64_t lost_messages = 0;
  std::uint64_t segments = 0;
  std::uint64_t lost_segments = 0;
};

struct WebSocketOpenedPayload final {
  std::uint16_t version = 0;
  std::uint16_t size = 0;
  std::uint8_t flags = 0;
  std::uint16_t status_code = 0;
  std::uint16_t requested_protocol_count = 0;
  std::uint16_t selected_protocol_length = 0;
  std::uint16_t extensions_length = 0;
  std::array<char, kWebSocketExtensionsBytes> extensions{};
};

struct WebSocketDirectionRange final {
  std::uint64_t first = 0;
  std::uint32_t started = 0;
  std::uint32_t finished = 0;
  std::uint64_t bytes = 0;
};

struct WebSocketMessagesPayload final {
  std::uint16_t version = 0;
  std::uint16_t size = 0;
  std::uint8_t state = 0;
  std::uint8_t flags = 0;
  std::uint32_t index = 0;
  std::uint32_t entries = 0;
  WebSocketDirectionRange sent;
  WebSocketDirectionRange received;
  std::uint64_t log_length = 0;
  std::uint64_t first_time_ns = 0;
  std::array<std::uint8_t, 32> sha256{};
};

struct WebSocketDirectionTotal final {
  std::uint64_t messages = 0;
  std::uint64_t bytes = 0;
  std::uint64_t wire_bytes = 0;
  std::uint64_t lost = 0;
};

struct WebSocketClosedPayload final {
  std::uint16_t version = 0;
  std::uint16_t size = 0;
  std::uint8_t closer = 0;
  std::uint8_t flags = 0;
  std::uint16_t code = 0;
  std::int32_t net_error = 0;
  std::uint16_t status_code = 0;
  std::uint16_t reason_length = 0;
  std::uint32_t segments = 0;
  std::uint32_t lost_segments = 0;
  WebSocketDirectionTotal sent;
  WebSocketDirectionTotal received;
  std::uint64_t control_frames = 0;
};

namespace websocket_detail {
[[nodiscard]] inline bool ZeroFrom(const std::span<const std::byte> bytes,
                                   const std::size_t offset,
                                   const std::size_t size) noexcept {
  const auto part = bytes.subspan(offset, size);
  return std::all_of(part.begin(), part.end(), [](std::byte b) { return b == std::byte{0}; });
}
[[nodiscard]] inline std::uint16_t Word(const std::span<const std::byte> bytes,
                                        const std::size_t offset) noexcept {
  return static_cast<std::uint16_t>(request_detail::Get(bytes, offset, 2));
}
[[nodiscard]] constexpr bool IsStatus(const std::uint16_t status) noexcept {
  return status == 0 || (status >= 100 && status <= 999);
}
}  // namespace websocket_detail

[[nodiscard]] inline bool DecodeWebSocketRecorder(const std::span<const std::byte> bytes,
                                                  WebSocketRecorderPayload& value) noexcept {
  using request_detail::Get;
  if (bytes.size() < kWebSocketRecorderPayloadSize || !websocket_detail::ZeroFrom(bytes, 6, 2) ||
      !websocket_detail::ZeroFrom(bytes, 72, bytes.size() - 72)) {
    return false;
  }
  value = {.version = websocket_detail::Word(bytes, 0),
           .size = websocket_detail::Word(bytes, 2),
           .state = static_cast<std::uint8_t>(Get(bytes, 4, 1)),
           .flags = static_cast<std::uint8_t>(Get(bytes, 5, 1)),
           .connections = Get(bytes, 8, 8),
           .opened = Get(bytes, 16, 8),
           .still_open = Get(bytes, 24, 8),
           .sent_messages = Get(bytes, 32, 8),
           .received_messages = Get(bytes, 40, 8),
           .lost_messages = Get(bytes, 48, 8),
           .segments = Get(bytes, 56, 8),
           .lost_segments = Get(bytes, 64, 8)};
  return true;
}

[[nodiscard]] constexpr bool IsValidWebSocketRecorder(
    const WebSocketRecorderPayload& value) noexcept {
  const auto state = static_cast<WebSocketRecorderState>(value.state);
  if (value.version != kWebSocketPayloadVersion || value.size != kWebSocketRecorderPayloadSize ||
      (value.flags & ~0x07U) != 0) {
    return false;
  }
  if (state == WebSocketRecorderState::kStarted) {
    return value.connections == 0 && value.opened == 0 && value.still_open == 0 &&
           value.sent_messages == 0 && value.received_messages == 0 && value.lost_messages == 0 &&
           value.segments == 0 && value.lost_segments == 0;
  }
  return state == WebSocketRecorderState::kEnded && value.opened <= value.connections &&
         value.still_open <= value.connections && value.lost_segments <= value.segments &&
         value.lost_messages <= value.sent_messages + value.received_messages;
}

// One per capture and state, from the browser process and about no request.
[[nodiscard]] inline bool IsValidWebSocketRecorderEvent(const EventRecord& event) noexcept {
  const auto& h = event.header;
  WebSocketRecorderPayload value;
  return h.category == EventCategory::kNetwork && h.type == EventType::kWebSocketRecorder &&
         h.payload_size == kWebSocketRecorderPayloadSize && h.flags == 0 && h.session_id != 0 &&
         h.sequence_number != 0 && h.process_id != 0 && h.tab_id == 0 && h.navigation_id == 0 &&
         h.frame_id == 0 && h.artifact_id == 0 && h.parent_event_id == 0 && h.request_id == 0 &&
         h.browser_context_id_high == 0 && h.browser_context_id_low == 0 &&
         h.encoded_data_length == 0 && h.decoded_body_length == 0 && h.status_code == 0 &&
         h.error_code == 0 && h.resource_type == 0 && h.initiator_request_id == 0 &&
         h.initiator_process_id == 0 && DecodeWebSocketRecorder(event.inline_payload, value) &&
         IsValidWebSocketRecorder(value);
}

[[nodiscard]] inline bool DecodeWebSocketOpened(const std::span<const std::byte> bytes,
                                                WebSocketOpenedPayload& value) noexcept {
  if (bytes.size() != 128 || !websocket_detail::ZeroFrom(bytes, 5, 1) ||
      !websocket_detail::ZeroFrom(bytes, 14, 2)) {
    return false;
  }
  value.version = websocket_detail::Word(bytes, 0);
  value.size = websocket_detail::Word(bytes, 2);
  value.flags = static_cast<std::uint8_t>(request_detail::Get(bytes, 4, 1));
  value.status_code = websocket_detail::Word(bytes, 6);
  value.requested_protocol_count = websocket_detail::Word(bytes, 8);
  value.selected_protocol_length = websocket_detail::Word(bytes, 10);
  value.extensions_length = websocket_detail::Word(bytes, 12);
  std::transform(bytes.begin() + 16, bytes.end(), value.extensions.begin(),
                 [](std::byte b) { return static_cast<char>(std::to_integer<unsigned char>(b)); });
  return true;
}

[[nodiscard]] inline bool IsValidWebSocketOpened(const WebSocketOpenedPayload& value) noexcept {
  const std::span<const char> text(value.extensions);
  const std::size_t length = value.extensions_length;
  const bool truncated = (value.flags & kWebSocketExtensionsTruncated) != 0;
  return value.version == kWebSocketPayloadVersion && value.size == 128 &&
         (value.flags & ~0x0fU) == 0 && websocket_detail::IsStatus(value.status_code) &&
         ((value.flags & kWebSocketProtocolSelected) != 0) ==
             (value.selected_protocol_length != 0) &&
         (value.selected_protocol_length == 0 || value.requested_protocol_count != 0) &&
         length <= text.size() && (!truncated || length == text.size()) &&
         std::all_of(text.begin(), text.begin() + static_cast<std::ptrdiff_t>(length),
                     [](char c) { return c >= 0x20 && c < 0x7f; }) &&
         request_detail::AllZero(text.subspan(length)) &&
         ((value.flags & kWebSocketDeflate) == 0 ||
          std::string_view(value.extensions.data(), length).starts_with("permessage-deflate"));
}

[[nodiscard]] inline bool DecodeWebSocketMessages(const std::span<const std::byte> bytes,
                                                  WebSocketMessagesPayload& value) noexcept {
  using request_detail::Get;
  if (bytes.size() != 128 || !websocket_detail::ZeroFrom(bytes, 6, 2) ||
      !websocket_detail::ZeroFrom(bytes, 80, 16)) {
    return false;
  }
  value.version = websocket_detail::Word(bytes, 0);
  value.size = websocket_detail::Word(bytes, 2);
  value.state = static_cast<std::uint8_t>(Get(bytes, 4, 1));
  value.flags = static_cast<std::uint8_t>(Get(bytes, 5, 1));
  value.index = static_cast<std::uint32_t>(Get(bytes, 8, 4));
  value.entries = static_cast<std::uint32_t>(Get(bytes, 12, 4));
  std::size_t at = 16;
  for (WebSocketDirectionRange* range : {&value.sent, &value.received}) {
    range->first = Get(bytes, at, 8);
    range->started = static_cast<std::uint32_t>(Get(bytes, at + 8, 4));
    range->finished = static_cast<std::uint32_t>(Get(bytes, at + 12, 4));
    range->bytes = Get(bytes, at + 16, 8);
    at += 24;
  }
  value.log_length = Get(bytes, 64, 8);
  value.first_time_ns = Get(bytes, 72, 8);
  std::transform(bytes.begin() + 96, bytes.end(), value.sha256.begin(),
                 [](std::byte b) { return std::to_integer<std::uint8_t>(b); });
  return true;
}

// has_artifact is whether the envelope names the stored segment.
[[nodiscard]] inline bool IsValidWebSocketMessages(const WebSocketMessagesPayload& value,
                                                   const bool has_artifact) noexcept {
  using enum WebSocketSegmentState;
  const auto state = static_cast<WebSocketSegmentState>(value.state);
  const bool stored = state == kCaptured || state == kCapturedCut;
  const bool known = stored || state == kNotCapturedArtifactUnavailable ||
                     state == kNotCapturedTransferRefused || state == kNotCapturedDiskReserve;
  const bool digest =
      std::any_of(value.sha256.begin(), value.sha256.end(), [](std::uint8_t b) { return b != 0; });
  // A message that started here may end later, and one that ends here may have
  // started earlier: at most one of each kind per direction.
  const auto ranged = [](const WebSocketDirectionRange& range) {
    return range.finished <= std::uint64_t{range.started} + 1 &&
           range.started <= std::uint64_t{range.finished} + 1 &&
           (range.finished <= range.started || range.first != 0) &&
           range.first <= kWebSocketMostCounted &&
           range.started <= kWebSocketMostCounted - range.first &&
           range.bytes <= kWebSocketMostCounted;
  };
  // Each message that starts and each that ends has an entry that says so.
  const auto within = [&value](const std::uint32_t sent, const std::uint32_t received) {
    return std::uint64_t{sent} + received <= value.entries;
  };
  return value.version == kWebSocketPayloadVersion && value.size == 128 && known &&
         (value.flags & ~kWebSocketSegmentContent) == 0 && has_artifact == stored &&
         digest == stored && value.entries != 0 && value.log_length >= 32 + 32ULL * value.entries &&
         value.first_time_ns != 0 && ranged(value.sent) && ranged(value.received) &&
         within(value.sent.started, value.received.started) &&
         within(value.sent.finished, value.received.finished);
}

[[nodiscard]] inline bool DecodeWebSocketClosed(const std::span<const std::byte> bytes,
                                                WebSocketClosedPayload& value) noexcept {
  using request_detail::Get;
  if (bytes.size() != 128 || !websocket_detail::ZeroFrom(bytes, 96, 32)) {
    return false;
  }
  value.version = websocket_detail::Word(bytes, 0);
  value.size = websocket_detail::Word(bytes, 2);
  value.closer = static_cast<std::uint8_t>(Get(bytes, 4, 1));
  value.flags = static_cast<std::uint8_t>(Get(bytes, 5, 1));
  value.code = websocket_detail::Word(bytes, 6);
  value.net_error = static_cast<std::int32_t>(static_cast<std::uint32_t>(Get(bytes, 8, 4)));
  value.status_code = websocket_detail::Word(bytes, 12);
  value.reason_length = websocket_detail::Word(bytes, 14);
  value.segments = static_cast<std::uint32_t>(Get(bytes, 16, 4));
  value.lost_segments = static_cast<std::uint32_t>(Get(bytes, 20, 4));
  std::size_t at = 24;
  for (WebSocketDirectionTotal* total : {&value.sent, &value.received}) {
    total->messages = Get(bytes, at, 8);
    total->bytes = Get(bytes, at + 8, 8);
    total->wire_bytes = Get(bytes, at + 16, 8);
    total->lost = Get(bytes, at + 24, 8);
    at += 32;
  }
  value.control_frames = Get(bytes, 88, 8);
  return true;
}

[[nodiscard]] constexpr bool IsValidWebSocketClosed(const WebSocketClosedPayload& value) noexcept {
  using enum WebSocketCloser;
  const auto closer = static_cast<WebSocketCloser>(value.closer);
  const bool opened = (value.flags & kWebSocketClosedOpened) != 0;
  const bool clean = (value.flags & kWebSocketClosedClean) != 0;
  const bool code = (value.flags & kWebSocketClosedCodePresent) != 0;
  const bool open = closer == kStillOpen;
  const auto counted = [](const WebSocketDirectionTotal& total) {
    return total.lost <= total.messages && total.messages <= kWebSocketMostCounted &&
           total.bytes <= kWebSocketMostCounted && total.wire_bytes <= kWebSocketMostCounted;
  };
  return value.version == kWebSocketPayloadVersion && value.size == 128 && value.closer >= 1 &&
         value.closer <= static_cast<std::uint8_t>(kStillOpen) && (value.flags & ~0x1fU) == 0 &&
         code == (value.code != 0) && (!code || opened) && (!clean || (opened && !open)) &&
         websocket_detail::IsStatus(value.status_code) && value.net_error <= 0 &&
         (!open || (value.net_error == 0 && value.reason_length == 0)) &&
         (value.reason_length != 0 || (value.flags & kWebSocketClosedReasonInLog) == 0) &&
         value.lost_segments <= value.segments && counted(value.sent) && counted(value.received) &&
         // Only a connection that opened carries messages.
         (opened || (value.sent.messages == 0 && value.received.messages == 0));
}

[[nodiscard]] inline bool IsValidWebSocketEvent(const EventRecord& event) noexcept {
  const EventType type = event.header.type;
  if (type == EventType::kWebSocketRecorder) {
    return IsValidWebSocketRecorderEvent(event);
  }
  if (!request_detail::IsRequestChildEnvelope(event, type) || event.header.request_id == 0) {
    return false;
  }
  const bool artifact = event.header.artifact_id != 0;
  if (type == EventType::kWebSocketOpened) {
    WebSocketOpenedPayload value;
    return !artifact && DecodeWebSocketOpened(event.inline_payload, value) &&
           IsValidWebSocketOpened(value);
  }
  if (type == EventType::kWebSocketMessages) {
    WebSocketMessagesPayload value;
    return DecodeWebSocketMessages(event.inline_payload, value) &&
           IsValidWebSocketMessages(value, artifact);
  }
  WebSocketClosedPayload value;
  return type == EventType::kWebSocketClosed && !artifact &&
         DecodeWebSocketClosed(event.inline_payload, value) && IsValidWebSocketClosed(value);
}

// The message log: a 32-byte segment header, then entries.
inline constexpr std::string_view kWebSocketLogMagic = "REBWSLOG";
inline constexpr std::uint16_t kWebSocketLogVersion = 1;
inline constexpr std::size_t kWebSocketLogHeaderBytes = 32;
inline constexpr std::size_t kWebSocketEntryBytes = 32;

enum class WebSocketEntryKind : std::uint8_t {
  kMessage = 1,
  kWireSizes = 2,
  kPageClose = 3,
  kServerClose = 4,
  kDropped = 5,
  kFailed = 6,
};
inline constexpr std::uint8_t kWebSocketEntryStored = 1U << 0U;
inline constexpr std::uint8_t kWebSocketEntryFirst = 1U << 1U;
inline constexpr std::uint8_t kWebSocketEntryLast = 1U << 2U;
inline constexpr std::uint8_t kWebSocketEntryClean = 1U << 3U;

struct WebSocketLogHeader final {
  std::uint32_t segment = 0;
  std::uint64_t first_sent = 0;
  std::uint64_t first_received = 0;
};

struct WebSocketLogEntry final {
  std::uint8_t kind = 0;
  std::uint8_t direction = 0;
  std::uint8_t opcode = 0;
  std::uint8_t flags = 0;
  std::uint32_t code = 0;
  std::uint64_t message = 0;
  std::uint64_t time_ns = 0;
  std::uint64_t length = 0;
  // Empty when the entry says its bytes are not stored.
  std::span<const std::byte> bytes{};
};

[[nodiscard]] inline bool IsValidWebSocketLogEntry(const WebSocketLogEntry& entry) noexcept {
  const auto kind = static_cast<WebSocketEntryKind>(entry.kind);
  const bool directed = entry.direction == 1 || entry.direction == 2;
  const bool stored = (entry.flags & kWebSocketEntryStored) != 0;
  if (entry.time_ns == 0 || (entry.flags & ~0x0fU) != 0) {
    return false;
  }
  if (kind == WebSocketEntryKind::kMessage) {
    return directed && (entry.opcode == 1 || entry.opcode == 2) && entry.code == 0 &&
           (entry.flags & kWebSocketEntryClean) == 0;
  }
  const std::uint8_t extra =
      kind == WebSocketEntryKind::kDropped ? kWebSocketEntryClean : std::uint8_t{0};
  if (entry.opcode != 0 || (entry.flags & ~(kWebSocketEntryStored | extra)) != 0) {
    return false;
  }
  if (kind == WebSocketEntryKind::kWireSizes) {
    return directed && stored && entry.code == 0 && entry.length != 0 && entry.length % 8 == 0;
  }
  if (entry.message != 0 || entry.direction != 0) {
    return false;
  }
  if (kind == WebSocketEntryKind::kServerClose) {
    return entry.length == 0 && !stored && entry.code == 0;
  }
  return (kind == WebSocketEntryKind::kPageClose || kind == WebSocketEntryKind::kDropped)
             ? entry.length <= kWebSocketReasonBytes && entry.code <= 0xffffU
             : kind == WebSocketEntryKind::kFailed;
}

// Walks one segment. An entry that is not valid, or of a kind that came later,
// is passed over and counted: its flags and length say where the next one is.
// Next() is false at the end, and where the segment does not hold a whole entry.
// whole() then says whether every byte belongs to a valid entry.
class WebSocketLogReader final {
 public:
  explicit WebSocketLogReader(const std::span<const std::byte> log) noexcept : log_(log) {
    using request_detail::Get;
    if (log.size() < kWebSocketLogHeaderBytes ||
        !std::equal(kWebSocketLogMagic.begin(), kWebSocketLogMagic.end(), log.begin(),
                    [](char c, std::byte b) {
                      return static_cast<unsigned char>(c) == std::to_integer<unsigned char>(b);
                    }) ||
        Get(log, 8, 2) != kWebSocketLogVersion || Get(log, 10, 2) != kWebSocketEntryBytes) {
      return;
    }
    header_ = {.segment = static_cast<std::uint32_t>(Get(log, 12, 4)),
               .first_sent = Get(log, 16, 8),
               .first_received = Get(log, 24, 8)};
    at_ = kWebSocketLogHeaderBytes;
  }

  [[nodiscard]] bool has_header() const noexcept { return at_ != 0; }
  [[nodiscard]] const WebSocketLogHeader& header() const noexcept { return header_; }
  [[nodiscard]] bool whole() const noexcept {
    return at_ != 0 && at_ == log_.size() && refused_ == 0;
  }
  [[nodiscard]] std::uint64_t refused() const noexcept { return refused_; }

  [[nodiscard]] bool Next(WebSocketLogEntry& entry) noexcept {
    while (Step(entry)) {
      if (IsValidWebSocketLogEntry(entry)) {
        return true;
      }
      ++refused_;
    }
    return false;
  }

 private:
  [[nodiscard]] bool Step(WebSocketLogEntry& entry) noexcept {
    using request_detail::Get;
    if (at_ == 0 || log_.size() - at_ < kWebSocketEntryBytes) {
      return false;
    }
    const auto head = log_.subspan(at_, kWebSocketEntryBytes);
    entry = {.kind = static_cast<std::uint8_t>(Get(head, 0, 1)),
             .direction = static_cast<std::uint8_t>(Get(head, 1, 1)),
             .opcode = static_cast<std::uint8_t>(Get(head, 2, 1)),
             .flags = static_cast<std::uint8_t>(Get(head, 3, 1)),
             .code = static_cast<std::uint32_t>(Get(head, 4, 4)),
             .message = Get(head, 8, 8),
             .time_ns = Get(head, 16, 8),
             .length = Get(head, 24, 8),
             .bytes = {}};
    const std::size_t left = log_.size() - at_ - kWebSocketEntryBytes;
    const bool stored = (entry.flags & kWebSocketEntryStored) != 0;
    if (stored && entry.length > left) {
      return false;
    }
    if (stored) {
      entry.bytes =
          log_.subspan(at_ + kWebSocketEntryBytes, static_cast<std::size_t>(entry.length));
    }
    at_ += kWebSocketEntryBytes + entry.bytes.size();
    return true;
  }

  std::span<const std::byte> log_;
  WebSocketLogHeader header_;
  std::size_t at_ = 0;
  std::uint64_t refused_ = 0;
};
}  // namespace reb
#endif
