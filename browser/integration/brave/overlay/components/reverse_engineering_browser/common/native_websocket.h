// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_WEBSOCKET_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_WEBSOCKET_H_

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <span>
#include <string_view>
#include <vector>

#if __has_include("brave/components/reverse_engineering_browser/common/native_network_request.h")
#include "brave/components/reverse_engineering_browser/common/native_network_request.h"
#else
#include "native_network_request.h"
#endif

namespace reb {

// Producer half of protocol/native-websocket-v1.md; include/reb/websocket.hpp
// decodes and validates the same bytes. tests/websocket_test.cpp keeps the two
// in step.
inline constexpr std::uint16_t kNativeWebSocketPayloadVersion = 1;
inline constexpr std::size_t kNativeWebSocketRecorderPayloadSize = 80;
inline constexpr std::size_t kNativeWebSocketExtensionsBytes = 112;
// The longest reason a close frame has room for.
inline constexpr std::size_t kNativeWebSocketReasonBytes = 123;

// Why a side closed a pipe of a connection, for its recorder
// (browser/native_websocket_connection.h). Neither the page nor the network
// service reads a reason.
// Brave's Shields refused it (Brave patch 0030).
inline constexpr std::uint32_t kNativeWebSocketShieldsReason = 0x52454201;
// Chromium patch 0078: the script closed or aborted it before it was open, or
// the browser's own check refused the server.
inline constexpr std::uint32_t kNativeWebSocketPageCloseReason = 0x52454202;
inline constexpr std::uint32_t kNativeWebSocketThrottleReason = 0x52454203;
// Blink failed it for an error of its own, which the text beside this names.
inline constexpr std::uint32_t kNativeWebSocketPageErrorReason = 0x52454204;
// The page entered the back/forward cache, which ends its connections.
inline constexpr std::uint32_t kNativeWebSocketPageCachedReason = 0x52454205;
// The closing handshake was whole, and the page is told that the connection did
// not end cleanly, since it had data left that did not leave it.
inline constexpr std::uint32_t kNativeWebSocketPageUncleanReason = 0x52454206;

enum class NativeWebSocketDirection : std::uint8_t {
  kSent = 1,
  kReceived = 2,
};

enum class NativeWebSocketOpcode : std::uint8_t {
  kText = 1,
  kBinary = 2,
};

// websocket_recorder (type 55): the browser's own account that this session
// records sockets, and what it saw by the end.
enum class NativeWebSocketRecorderState : std::uint8_t {
  kStarted = 1,
  kEnded = 2,
};
// The session keeps what messages hold, not only their sizes.
inline constexpr std::uint8_t kNativeWebSocketRecorderContent = 1U << 0U;
// The session has an artifact channel, so message logs are kept.
inline constexpr std::uint8_t kNativeWebSocketRecorderLogs = 1U << 1U;
// WebTransport sessions and WebRTC connections are counted as capture
// exclusions 73 and 74, so none counted means none opened.
inline constexpr std::uint8_t kNativeWebSocketRecorderCountsOthers = 1U << 2U;

struct NativeWebSocketRecorderSummary final {
  NativeWebSocketRecorderState state = NativeWebSocketRecorderState::kStarted;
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

// websocket_opened (type 56).
inline constexpr std::uint8_t kNativeWebSocketProtocolSelected = 1U << 0U;
inline constexpr std::uint8_t kNativeWebSocketExtensionsTruncated = 1U << 1U;
inline constexpr std::uint8_t kNativeWebSocketDeflate = 1U << 2U;
// The network service reports the wire size of every message.
inline constexpr std::uint8_t kNativeWebSocketWireObserved = 1U << 3U;

struct NativeWebSocketOpenedSummary final {
  std::uint8_t flags = 0;
  std::uint16_t status_code = 0;
  std::uint16_t requested_protocol_count = 0;
  std::uint16_t selected_protocol_length = 0;
  std::uint16_t extensions_length = 0;
  std::array<char, kNativeWebSocketExtensionsBytes> extensions{};
};

// websocket_messages (type 57): one segment of a connection's message log.
enum class NativeWebSocketSegmentState : std::uint8_t {
  kCaptured = 1,
  // Capture ended while the receiver was behind: the log stops inside the
  // entries this record counts.
  kCapturedCut = 2,
  // The numbers response_body gives the same reasons.
  kNotCapturedArtifactUnavailable = 10,
  kNotCapturedTransferRefused = 11,
  kNotCapturedDiskReserve = 13,
};
inline constexpr std::uint8_t kNativeWebSocketSegmentContent = 1U << 0U;

struct NativeWebSocketDirectionRange final {
  // Messages that started before this segment, which is the number of the
  // first message that starts in it.
  std::uint64_t first = 0;
  // Messages whose first and whose last part this segment holds.
  std::uint32_t started = 0;
  std::uint32_t finished = 0;
  // Payload bytes of the parts this segment holds.
  std::uint64_t bytes = 0;
};

struct NativeWebSocketSegmentSummary final {
  NativeWebSocketSegmentState state = NativeWebSocketSegmentState::kCaptured;
  std::uint8_t flags = 0;
  std::uint32_t index = 0;
  std::uint32_t entries = 0;
  NativeWebSocketDirectionRange sent;
  NativeWebSocketDirectionRange received;
  // The log's length, stored or not.
  std::uint64_t log_length = 0;
  std::uint64_t first_time_ns = 0;
  std::array<std::uint8_t, 32> sha256{};
};

// websocket_closed (type 58): one per connection the browser was asked for.
enum class NativeWebSocketCloser : std::uint8_t {
  // The page called close() before a close frame from the server was seen, or
  // gave the connection up before it opened.
  kPage = 1,
  // The server sent a close frame first.
  kServer = 2,
  // The connection was lost, refused or broke the protocol.
  kNetwork = 3,
  // The page, frame, worker or its process went away.
  kPageGone = 4,
  // The browser refused it: Shields, an extension or a policy.
  kBrowser = 5,
  // It was still open when capture ended.
  kStillOpen = 6,
};
inline constexpr std::uint8_t kNativeWebSocketClosedOpened = 1U << 0U;
inline constexpr std::uint8_t kNativeWebSocketClosedClean = 1U << 1U;
inline constexpr std::uint8_t kNativeWebSocketClosedCodePresent = 1U << 2U;
// The reason, or the failure's message, is in the log.
inline constexpr std::uint8_t kNativeWebSocketClosedReasonInLog = 1U << 3U;
// Every message's wire size is known.
inline constexpr std::uint8_t kNativeWebSocketClosedWireComplete = 1U << 4U;

struct NativeWebSocketDirectionTotal final {
  std::uint64_t messages = 0;
  std::uint64_t bytes = 0;
  // Compressed bytes on the wire, of the messages whose wire size is known.
  std::uint64_t wire_bytes = 0;
  // Messages with a part in a log segment that was not stored.
  std::uint64_t lost = 0;
};

struct NativeWebSocketClosedSummary final {
  NativeWebSocketCloser closer = NativeWebSocketCloser::kNetwork;
  std::uint8_t flags = 0;
  std::uint16_t code = 0;
  std::int32_t net_error = 0;
  std::uint16_t status_code = 0;
  std::uint16_t reason_length = 0;
  std::uint32_t segments = 0;
  std::uint32_t lost_segments = 0;
  NativeWebSocketDirectionTotal sent;
  NativeWebSocketDirectionTotal received;
  // Ping and pong frames that arrived; they are counted, not kept.
  std::uint64_t control_frames = 0;
};

using NativeWebSocketPayload = std::array<std::byte, kNativeRequestPayloadSize>;

[[nodiscard]] inline NativeWebSocketPayload EncodeNativeWebSocketRecorder(
    const NativeWebSocketRecorderSummary& value) noexcept {
  using native_request_detail::Put;
  NativeWebSocketPayload out{};
  Put(out, 0, kNativeWebSocketPayloadVersion, 2);
  Put(out, 2, kNativeWebSocketRecorderPayloadSize, 2);
  Put(out, 4, static_cast<std::uint8_t>(value.state), 1);
  Put(out, 5, value.flags, 1);
  Put(out, 8, value.connections, 8);
  Put(out, 16, value.opened, 8);
  Put(out, 24, value.still_open, 8);
  Put(out, 32, value.sent_messages, 8);
  Put(out, 40, value.received_messages, 8);
  Put(out, 48, value.lost_messages, 8);
  Put(out, 56, value.segments, 8);
  Put(out, 64, value.lost_segments, 8);
  return out;
}

// Keeps the extensions the server agreed to, as Chromium reports them, up to
// the record's room.
constexpr void SetNativeWebSocketExtensions(const std::string_view extensions,
                                            NativeWebSocketOpenedSummary& value) noexcept {
  const std::size_t size = std::min(extensions.size(), value.extensions.size());
  // The protocol allows a tab where it allows a space, and the field is
  // printable ASCII.
  std::transform(extensions.begin(), extensions.begin() + static_cast<std::ptrdiff_t>(size),
                 value.extensions.begin(),
                 [](const char c) { return c >= 0x20 && c < 0x7f ? c : ' '; });
  value.extensions_length = static_cast<std::uint16_t>(size);
  if (size != extensions.size()) {
    value.flags |= kNativeWebSocketExtensionsTruncated;
  }
  if (extensions.starts_with("permessage-deflate")) {
    value.flags |= kNativeWebSocketDeflate;
  }
}

[[nodiscard]] inline NativeWebSocketPayload EncodeNativeWebSocketOpened(
    const NativeWebSocketOpenedSummary& value) noexcept {
  using native_request_detail::Put;
  NativeWebSocketPayload out{};
  Put(out, 0, kNativeWebSocketPayloadVersion, 2);
  Put(out, 2, kNativeRequestPayloadSize, 2);
  Put(out, 4, value.flags, 1);
  Put(out, 6, value.status_code, 2);
  Put(out, 8, value.requested_protocol_count, 2);
  Put(out, 10, value.selected_protocol_length, 2);
  Put(out, 12, value.extensions_length, 2);
  std::transform(
      value.extensions.begin(), value.extensions.end(), out.begin() + 16,
      [](const char c) { return static_cast<std::byte>(static_cast<unsigned char>(c)); });
  return out;
}

[[nodiscard]] inline NativeWebSocketPayload EncodeNativeWebSocketMessages(
    const NativeWebSocketSegmentSummary& value) noexcept {
  using native_request_detail::Put;
  NativeWebSocketPayload out{};
  Put(out, 0, kNativeWebSocketPayloadVersion, 2);
  Put(out, 2, kNativeRequestPayloadSize, 2);
  Put(out, 4, static_cast<std::uint8_t>(value.state), 1);
  Put(out, 5, value.flags, 1);
  Put(out, 8, value.index, 4);
  Put(out, 12, value.entries, 4);
  std::size_t at = 16;
  for (const NativeWebSocketDirectionRange* range : {&value.sent, &value.received}) {
    Put(out, at, range->first, 8);
    Put(out, at + 8, range->started, 4);
    Put(out, at + 12, range->finished, 4);
    Put(out, at + 16, range->bytes, 8);
    at += 24;
  }
  Put(out, 64, value.log_length, 8);
  Put(out, 72, value.first_time_ns, 8);
  std::transform(value.sha256.begin(), value.sha256.end(), out.begin() + 96,
                 [](const std::uint8_t byte) { return static_cast<std::byte>(byte); });
  return out;
}

[[nodiscard]] inline NativeWebSocketPayload EncodeNativeWebSocketClosed(
    const NativeWebSocketClosedSummary& value) noexcept {
  using native_request_detail::Put;
  NativeWebSocketPayload out{};
  Put(out, 0, kNativeWebSocketPayloadVersion, 2);
  Put(out, 2, kNativeRequestPayloadSize, 2);
  Put(out, 4, static_cast<std::uint8_t>(value.closer), 1);
  Put(out, 5, value.flags, 1);
  Put(out, 6, value.code, 2);
  Put(out, 8, static_cast<std::uint32_t>(value.net_error), 4);
  Put(out, 12, value.status_code, 2);
  Put(out, 14, value.reason_length, 2);
  Put(out, 16, value.segments, 4);
  Put(out, 20, value.lost_segments, 4);
  std::size_t at = 24;
  for (const NativeWebSocketDirectionTotal* total : {&value.sent, &value.received}) {
    Put(out, at, total->messages, 8);
    Put(out, at + 8, total->bytes, 8);
    Put(out, at + 16, total->wire_bytes, 8);
    Put(out, at + 24, total->lost, 8);
    at += 32;
  }
  Put(out, 88, value.control_frames, 8);
  return out;
}

// The message log ("The message log" in protocol/native-websocket-v1.md). A
// segment is one artifact: a 32-byte header, then entries of a 32-byte header
// and the bytes it says follow.
inline constexpr std::string_view kNativeWebSocketLogMimeType = "application/x-reb-websocket-log";
inline constexpr std::array<std::uint8_t, 8> kNativeWebSocketLogMagic{'R', 'E', 'B', 'W',
                                                                      'S', 'L', 'O', 'G'};
inline constexpr std::uint16_t kNativeWebSocketLogVersion = 1;
inline constexpr std::size_t kNativeWebSocketLogHeaderBytes = 32;
inline constexpr std::size_t kNativeWebSocketEntryBytes = 32;
// A segment ends at the first entry past this size, or at an age that grows
// with the connection's: a 32nd of it, at least a second and at most ten. So a
// new connection is readable after a second, an old one after ten, a million
// small messages are a few files and no file repeats another's bytes.
inline constexpr std::uint64_t kNativeWebSocketSegmentBytes = 8ULL * 1024ULL * 1024ULL;
inline constexpr std::uint64_t kNativeWebSocketSegmentFirstNs = 1'000'000'000;
inline constexpr std::uint64_t kNativeWebSocketSegmentLastNs = 10'000'000'000;
inline constexpr std::uint64_t kNativeWebSocketSegmentAgeDivisor = 32;

enum class NativeWebSocketEntryKind : std::uint8_t {
  // Part of a message, in the order the browser passed it on.
  kMessage = 1,
  // Wire sizes of finished messages, eight bytes each.
  kWireSizes = 2,
  // The page asked to close.
  kPageClose = 3,
  // The server's close frame arrived.
  kServerClose = 4,
  // The connection ended. Only wire sizes may still follow.
  kDropped = 5,
  // The handshake failed, or an open connection broke the protocol.
  kFailed = 6,
};
// `length` bytes follow the header.
inline constexpr std::uint8_t kNativeWebSocketEntryStored = 1U << 0U;
inline constexpr std::uint8_t kNativeWebSocketEntryFirst = 1U << 1U;
inline constexpr std::uint8_t kNativeWebSocketEntryLast = 1U << 2U;
inline constexpr std::uint8_t kNativeWebSocketEntryClean = 1U << 3U;

struct NativeWebSocketEntry final {
  NativeWebSocketEntryKind kind = NativeWebSocketEntryKind::kMessage;
  // NativeWebSocketDirection, or 0.
  std::uint8_t direction = 0;
  // NativeWebSocketOpcode, or 0.
  std::uint8_t opcode = 0;
  std::uint8_t flags = 0;
  // A close code, or a net error as two's complement.
  std::uint32_t code = 0;
  std::uint64_t message = 0;
  std::uint64_t time_ns = 0;
  std::uint64_t length = 0;
};

inline void AppendNativeWebSocketBytes(std::vector<std::uint8_t>& out,
                                       const std::uint64_t value,
                                       const std::size_t size) {
  for (std::size_t index = 0; index < size; ++index) {
    out.push_back(static_cast<std::uint8_t>((value >> (8U * index)) & 0xffU));
  }
}

inline void AppendNativeWebSocketLogHeader(std::vector<std::uint8_t>& out,
                                           const std::uint32_t segment,
                                           const std::uint64_t first_sent,
                                           const std::uint64_t first_received) {
  out.insert(out.end(), kNativeWebSocketLogMagic.begin(), kNativeWebSocketLogMagic.end());
  AppendNativeWebSocketBytes(out, kNativeWebSocketLogVersion, 2);
  AppendNativeWebSocketBytes(out, kNativeWebSocketEntryBytes, 2);
  AppendNativeWebSocketBytes(out, segment, 4);
  AppendNativeWebSocketBytes(out, first_sent, 8);
  AppendNativeWebSocketBytes(out, first_received, 8);
}

// Appends the header, and `bytes` when the entry says they are stored.
inline void AppendNativeWebSocketEntry(std::vector<std::uint8_t>& out,
                                       const NativeWebSocketEntry& entry,
                                       const std::span<const std::uint8_t> bytes) {
  out.push_back(static_cast<std::uint8_t>(entry.kind));
  out.push_back(entry.direction);
  out.push_back(entry.opcode);
  out.push_back(entry.flags);
  AppendNativeWebSocketBytes(out, entry.code, 4);
  AppendNativeWebSocketBytes(out, entry.message, 8);
  AppendNativeWebSocketBytes(out, entry.time_ns, 8);
  AppendNativeWebSocketBytes(out, entry.length, 8);
  if ((entry.flags & kNativeWebSocketEntryStored) != 0) {
    out.insert(out.end(), bytes.begin(), bytes.end());
  }
}

// How long a segment of a connection of `age_ns` stays open.
[[nodiscard]] constexpr std::uint64_t NativeWebSocketSegmentAge(
    const std::uint64_t age_ns) noexcept {
  return std::clamp(age_ns / kNativeWebSocketSegmentAgeDivisor, kNativeWebSocketSegmentFirstNs,
                    kNativeWebSocketSegmentLastNs);
}

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_WEBSOCKET_H_
