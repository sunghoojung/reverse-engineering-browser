// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/browser/native_websocket_capture.h"

#include <algorithm>
#include <limits>
#include <utility>

#include "base/functional/bind.h"
#include "base/location.h"
#include "base/process/process_handle.h"
#include "base/task/sequenced_task_runner.h"
#include "base/threading/platform_thread.h"
#include "base/time/time.h"
#include "brave/components/reverse_engineering_browser/browser/native_artifact_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_network_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_probe_session.h"
#include "net/http/http_response_headers.h"
#include "services/network/public/cpp/resource_request.h"
#include "services/network/public/cpp/url_loader_completion_status.h"
#include "services/network/public/mojom/url_response_head.mojom.h"
#include "url/gurl.h"

namespace reb {
namespace {

// Entries wait here for a whole data frame, so a small message costs no frame
// of its own.
constexpr std::size_t kPendingBytes = kNativeArtifactStreamChunkBytes;
// net error codes at the pin.
constexpr std::int32_t kErrorFailed = -2;
constexpr std::int32_t kErrorAborted = -3;
constexpr std::int32_t kErrorConnectionClosed = -100;

std::size_t IndexOf(const NativeWebSocketDirection direction) noexcept {
  return direction == NativeWebSocketDirection::kSent ? 0 : 1;
}

std::span<const std::uint8_t> BytesOf(const std::string_view text) noexcept {
  return {reinterpret_cast<const std::uint8_t*>(text.data()), text.size()};
}

std::uint16_t Clamp16(const std::size_t value) noexcept {
  return static_cast<std::uint16_t>(
      std::min<std::size_t>(value, std::numeric_limits<std::uint16_t>::max()));
}

std::uint64_t ReadBytes(const std::span<const std::uint8_t> bytes, const std::size_t size) {
  std::uint64_t value = 0;
  for (std::size_t index = 0; index < size; ++index) {
    value |= static_cast<std::uint64_t>(bytes[index]) << (8U * index);
  }
  return value;
}

}  // namespace

NativeWebSocketCapture& NativeWebSocketCapture::Get() {
  static base::NoDestructor<NativeWebSocketCapture> capture;
  return *capture;
}

std::uint64_t NativeWebSocketCapture::Now() noexcept {
  return static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
}

NativeWebSocketCapture::NativeWebSocketCapture() = default;
NativeWebSocketCapture::~NativeWebSocketCapture() = default;

void NativeWebSocketCapture::Configure(const NativeProbeEmitter emitter,
                                       const std::uint64_t session_id,
                                       const std::uint64_t category_mask,
                                       const std::uint64_t expires_at_monotonic_ns,
                                       const bool capture_content) noexcept {
  const bool enabled =
      emitter && (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kNetwork)) != 0;
  ++generation_;
  connections_.clear();
  queued_.clear();
  totals_ = {};
  flushed_ = false;
  emitter_ = enabled ? emitter : nullptr;
  session_id_ = enabled ? session_id : 0;
  expires_at_monotonic_ns_ = enabled ? expires_at_monotonic_ns : 0;
  content_ = enabled && capture_content;
  logs_ = enabled && NativeArtifactCaptureSink::Get().IsEnabled();
  if (!enabled) {
    return;
  }
  totals_.flags = static_cast<std::uint8_t>((content_ ? kNativeWebSocketRecorderContent : 0) |
                                            (logs_ ? kNativeWebSocketRecorderLogs : 0) |
                                            kNativeWebSocketRecorderCountsOthers);
  Emit(nullptr, NativeProbeType::kWebSocketRecorder, EncodeNativeWebSocketRecorder(totals_));
}

NativeWebSocketCapture::Connection* NativeWebSocketCapture::Find(
    const std::uint64_t request_id) noexcept {
  const auto found = connections_.find(request_id);
  return found == connections_.end() || found->second.finished ? nullptr : &found->second;
}

bool NativeWebSocketCapture::Connect(const NativeWebSocketIdentity& identity,
                                     const network::ResourceRequest& request,
                                     const std::uint16_t requested_protocols) noexcept {
  if (!emitter_) {
    return false;
  }
  const NativeProbeHeader parent = NativeNetworkCaptureSink::Get().RecordRequestStarted(
      identity.request_id, identity.initiator_request_id, identity.initiator_process_id,
      identity.tab_id, identity.frame_id, identity.browser_context_id_high,
      identity.browser_context_id_low, request, NativeLoaderKind::kWebSocket);
  // After the flush before a session's expiry a connection has its row and
  // nothing else, as a response that arrives then has no body record.
  if (parent.sequence_number == 0 || flushed_) {
    return false;
  }
  Connection& connection = connections_[identity.request_id];
  connection = {};
  connection.identity = identity;
  connection.parent = parent;
  connection.url = NativeNetworkCaptureSink::ArtifactUrl(request.url, content_);
  connection.started_ns = Now();
  connection.requested_protocols = requested_protocols;
  connection.loss = std::make_shared<Loss>();
  ++totals_.connections;
  return true;
}

void NativeWebSocketCapture::OnResponse(const std::uint64_t request_id,
                                        const network::mojom::URLResponseHead& head) noexcept {
  Connection* const connection = Find(request_id);
  if (!connection) {
    return;
  }
  const int status = head.headers ? head.headers->response_code() : 0;
  connection->status_code = static_cast<std::uint16_t>(status >= 100 && status <= 999 ? status : 0);
  const NativeWebSocketIdentity& identity = connection->identity;
  static_cast<void>(NativeNetworkCaptureSink::Get().RecordResponseStarted(
      request_id, identity.initiator_request_id, identity.initiator_process_id, identity.tab_id,
      identity.frame_id, identity.browser_context_id_high, identity.browser_context_id_low, head,
      /*synthetic=*/false, /*network_headers=*/nullptr, /*has_body=*/false));
}

void NativeWebSocketCapture::OnFollowed(const std::uint64_t request_id,
                                        base::OnceClosure hand_over) noexcept {
  if (Connection* const connection = Find(request_id)) {
    connection->hand_over = std::move(hand_over);
  }
}

void NativeWebSocketCapture::OnOpened(const std::uint64_t request_id,
                                      const std::string_view protocol,
                                      const std::string_view extensions,
                                      const bool wire_observed) noexcept {
  Connection* const connection = Find(request_id);
  if (!connection || (connection->closed.flags & kNativeWebSocketClosedOpened) != 0) {
    return;
  }
  NativeWebSocketOpenedSummary summary;
  summary.status_code = connection->status_code;
  summary.requested_protocol_count = connection->requested_protocols;
  summary.selected_protocol_length = Clamp16(protocol.size());
  if (!protocol.empty()) {
    summary.flags |= kNativeWebSocketProtocolSelected;
  }
  SetNativeWebSocketExtensions(extensions, summary);
  connection->deflate = (summary.flags & kNativeWebSocketDeflate) != 0;
  // Without compression a message is as large on the wire as in the page.
  if (wire_observed || !connection->deflate) {
    summary.flags |= kNativeWebSocketWireObserved;
  }
  connection->closed.flags |= kNativeWebSocketClosedOpened;
  ++totals_.opened;
  Emit(&connection->parent, NativeProbeType::kWebSocketOpened,
       EncodeNativeWebSocketOpened(summary));
}

bool NativeWebSocketCapture::OnMessage(const std::uint64_t request_id,
                                       const NativeWebSocketDirection direction,
                                       const NativeWebSocketOpcode opcode,
                                       const bool last,
                                       const std::span<const std::uint8_t> bytes,
                                       const std::uint64_t time_ns,
                                       base::OnceClosure resume) noexcept {
  Connection* const connection = Find(request_id);
  // An empty frame inside a message says nothing the next one does not.
  if (!connection || (bytes.empty() && !last)) {
    return true;
  }
  if (connection->segment) {
    Segment& waiting = *connection->segment;
    if ((waiting.ending || waiting.pending.size() >= kPendingBytes) &&
        !Drain(waiting,
               flushing_ ? NativeArtifactPoolUse::kWhole : NativeArtifactPoolUse::kStream)) {
      if (!flushing_) {
        waiting.stream.WaitForSpace(std::move(resume));
        return false;
      }
      waiting.full = true;
    } else if (waiting.ending) {
      EndSegment(*connection);
    }
  }
  const std::size_t index = IndexOf(direction);
  Direction& state = connection->directions[index];
  Segment& segment = OpenSegment(*connection);
  NativeWebSocketDirectionRange& range =
      index == 0 ? segment.summary.sent : segment.summary.received;
  NativeWebSocketEntry entry;
  entry.time_ns = time_ns;
  entry.direction = static_cast<std::uint8_t>(direction);
  entry.length = bytes.size();
  if (content_) {
    entry.flags |= kNativeWebSocketEntryStored;
  }
  const bool first = !state.open;
  if (first) {
    entry.flags |= kNativeWebSocketEntryFirst;
    state.opcode = opcode;
    ++state.messages;
    ++range.started;
  }
  if (last) {
    entry.flags |= kNativeWebSocketEntryLast;
    ++range.finished;
  }
  state.open = !last;
  state.bytes += bytes.size();
  if (index == 0 && connection->network_gone) {
    state.off_wire = true;
  } else if (!connection->deflate) {
    state.wire_bytes += bytes.size();
  }
  range.bytes += bytes.size();
  entry.opcode = static_cast<std::uint8_t>(state.opcode);
  entry.message = state.messages - 1;
  Span& span = segment.spans[index];
  if (span.end == 0) {
    span.first = entry.message;
    span.continued = !first;
  }
  span.end = entry.message + 1;
  span.continues = !last;
  Append(*connection, entry, bytes);
  return true;
}

void NativeWebSocketCapture::OnWireSizes(const std::uint64_t request_id,
                                         const NativeWebSocketDirection direction,
                                         const std::span<const std::uint64_t> sizes) noexcept {
  Connection* const connection = Find(request_id);
  if (!connection || sizes.empty()) {
    return;
  }
  Direction& state = connection->directions[IndexOf(direction)];
  NativeWebSocketEntry entry;
  entry.time_ns = Now();
  entry.kind = NativeWebSocketEntryKind::kWireSizes;
  entry.direction = static_cast<std::uint8_t>(direction);
  entry.flags = kNativeWebSocketEntryStored;
  entry.message = state.wire_messages;
  std::vector<std::uint8_t> bytes;
  bytes.reserve(sizes.size() * 8);
  for (const std::uint64_t size : sizes) {
    AppendNativeWebSocketBytes(bytes, size, 8);
    state.wire_bytes += size;
  }
  state.wire_messages += sizes.size();
  entry.length = bytes.size();
  Append(*connection, entry, bytes);
}

void NativeWebSocketCapture::OnControlFrames(const std::uint64_t request_id,
                                             const std::uint64_t count) noexcept {
  if (Connection* const connection = Find(request_id)) {
    connection->closed.control_frames += count;
  }
}

void NativeWebSocketCapture::OnNetworkGone(const std::uint64_t request_id) noexcept {
  if (Connection* const connection = Find(request_id)) {
    connection->network_gone = true;
  }
}

void NativeWebSocketCapture::OnPageClose(const std::uint64_t request_id,
                                         const std::uint16_t code,
                                         const std::string_view reason,
                                         const std::uint64_t time_ns) noexcept {
  Connection* const connection = Find(request_id);
  if (!connection) {
    return;
  }
  // One that comes too late to go out closes nothing.
  if (!connection->closer && !connection->network_gone) {
    connection->closer = NativeWebSocketCloser::kPage;
  }
  AppendEvent(*connection, NativeWebSocketEntryKind::kPageClose, code, 0, reason, time_ns);
}

void NativeWebSocketCapture::OnServerClose(const std::uint64_t request_id,
                                           const std::uint64_t time_ns) noexcept {
  Connection* const connection = Find(request_id);
  if (!connection) {
    return;
  }
  if (connection->closer.value_or(NativeWebSocketCloser::kPage) == NativeWebSocketCloser::kPage) {
    connection->closer = NativeWebSocketCloser::kServer;
  }
  AppendEvent(*connection, NativeWebSocketEntryKind::kServerClose, 0, 0, {}, time_ns);
}

void NativeWebSocketCapture::OnDropped(const std::uint64_t request_id,
                                       const bool whole,
                                       const bool clean,
                                       const std::uint16_t code,
                                       const std::string_view reason,
                                       const std::uint64_t time_ns) noexcept {
  Connection* const connection = Find(request_id);
  if (!connection) {
    return;
  }
  if (!connection->closer) {
    connection->closer = NativeWebSocketCloser::kNetwork;
  }
  connection->ended = true;
  NativeWebSocketClosedSummary& closed = connection->closed;
  closed.code = code;
  closed.reason_length = Clamp16(reason.size());
  if (code != 0) {
    closed.flags |= kNativeWebSocketClosedCodePresent;
  }
  if (clean) {
    closed.flags |= kNativeWebSocketClosedClean;
  }
  // The network stack names no error for a drop; the row says what a drop
  // without a close handshake is.
  connection->row_error = whole ? 0 : kErrorConnectionClosed;
  AppendEvent(*connection, NativeWebSocketEntryKind::kDropped, code,
              clean ? kNativeWebSocketEntryClean : std::uint8_t{0}, reason, time_ns);
}

void NativeWebSocketCapture::OnFailed(const std::uint64_t request_id,
                                      const NativeWebSocketCloser closer,
                                      const std::string_view message,
                                      const std::int32_t net_error,
                                      const std::uint16_t status_code,
                                      const std::string_view disposition,
                                      const std::uint64_t time_ns) noexcept {
  Connection* const connection = Find(request_id);
  if (!connection) {
    return;
  }
  if (!connection->closer) {
    connection->closer = closer;
  }
  connection->ended = true;
  if (status_code != 0) {
    connection->status_code = status_code;
  }
  connection->closed.net_error = std::min(net_error, 0);
  connection->closed.reason_length = Clamp16(message.size());
  connection->row_error = net_error < 0 ? net_error : kErrorFailed;
  connection->disposition = disposition;
  AppendEvent(*connection, NativeWebSocketEntryKind::kFailed, static_cast<std::uint32_t>(net_error),
              0, message, time_ns);
}

void NativeWebSocketCapture::OnPageGone(const std::uint64_t request_id) noexcept {
  Connection* const connection = Find(request_id);
  if (!connection) {
    return;
  }
  if (!connection->closer) {
    connection->closer = NativeWebSocketCloser::kPageGone;
  }
  connection->ended = true;
  connection->row_error = kErrorAborted;
}

void NativeWebSocketCapture::Finish(const std::uint64_t request_id) noexcept {
  Connection* const connection = Find(request_id);
  if (!connection) {
    return;
  }
  connection->ended = true;
  connection->finished = true;
  if (connection->segment && !EndSegment(*connection)) {
    return;
  }
  WriteEnd(*connection, /*still_open=*/false);
  connections_.erase(request_id);
}

void NativeWebSocketCapture::Flush() noexcept {
  if (!IsEnabled()) {
    return;
  }
  flushing_ = true;
  // Collected first, since a connection that ends now leaves the map.
  std::vector<base::OnceClosure> holders;
  for (auto& [request_id, connection] : connections_) {
    if (connection.hand_over) {
      holders.push_back(std::move(connection.hand_over));
    }
  }
  for (base::OnceClosure& hand_over : holders) {
    std::move(hand_over).Run();
  }
  for (auto& [request_id, connection] : connections_) {
    if (connection.segment) {
      // Nothing can wait any more, so the rest may use the pool's headroom.
      static_cast<void>(Drain(*connection.segment, NativeArtifactPoolUse::kWhole));
      WriteSegment(connection);
    }
    WriteEnd(connection, /*still_open=*/!connection.ended);
  }
  connections_.clear();
  flushing_ = false;
  flushed_ = true;
  totals_.state = NativeWebSocketRecorderState::kEnded;
  Emit(nullptr, NativeProbeType::kWebSocketRecorder, EncodeNativeWebSocketRecorder(totals_));
}

bool NativeWebSocketCapture::OnStreamRefused(const std::uint64_t artifact_id,
                                             const NativeArtifactReceiveStatus status) noexcept {
  for (auto& [request_id, connection] : connections_) {
    if (connection.segment && connection.segment->stream.is_open() &&
        connection.segment->stream.artifact_id() == artifact_id) {
      connection.segment->stream.Abort();
      connection.segment->refused = status == NativeArtifactReceiveStatus::kDiskReserve
                                        ? NativeWebSocketSegmentState::kNotCapturedDiskReserve
                                        : NativeWebSocketSegmentState::kNotCapturedTransferRefused;
      return true;
    }
  }
  return false;
}

void NativeWebSocketCapture::OnTransferCompleted(const std::uint64_t artifact_id,
                                                 const bool accepted) noexcept {
  const auto found = queued_.find(artifact_id);
  if (found == queued_.end()) {
    return;
  }
  // Its record already names the artifact; artifact_capture_failed corrects it,
  // and what follows here counts the loss.
  if (!accepted) {
    LoseSegment(*found->second.loss, found->second.spans);
  }
  queued_.erase(found);
}

NativeWebSocketCapture::Segment& NativeWebSocketCapture::OpenSegment(Connection& connection) {
  if (connection.segment) {
    return *connection.segment;
  }
  const std::uint64_t now = Now();
  Segment& segment = connection.segment.emplace();
  NativeWebSocketSegmentSummary& summary = segment.summary;
  summary.index = connection.segments++;
  summary.sent.first = connection.directions[0].messages;
  summary.received.first = connection.directions[1].messages;
  summary.log_length = kNativeWebSocketLogHeaderBytes;
  if (content_) {
    summary.flags |= kNativeWebSocketSegmentContent;
  }
  ++totals_.segments;
  auto& artifacts = NativeArtifactCaptureSink::Get();
  if (!logs_ || !artifacts.IsEnabled()) {
    segment.refused = NativeWebSocketSegmentState::kNotCapturedArtifactUnavailable;
  } else {
    NativeArtifactHeader header;
    header.kind = NativeArtifactKind::kWebSocketMessages;
    header.capture_origin = NativeArtifactCaptureOrigin::kWebSocket;
    header.flags = content_ ? kNativeArtifactFlagSensitive : std::uint32_t{0};
    header.session_id = session_id_;
    header.frame_id = connection.parent.frame_id;
    header.artifact_id = artifacts.NextArtifactId();
    header.creator_event_id = connection.parent.sequence_number;
    segment.stream =
        NativeArtifactStream(artifacts.memory_pool(), header, connection.url,
                             std::string(kNativeWebSocketLogMimeType), /*digest=*/true);
    if (!segment.stream.is_open()) {
      segment.refused = NativeWebSocketSegmentState::kNotCapturedTransferRefused;
    } else {
      AppendNativeWebSocketLogHeader(segment.pending, summary.index, summary.sent.first,
                                     summary.received.first);
    }
  }
  if (base::SequencedTaskRunner::HasCurrentDefault()) {
    base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
        FROM_HERE,
        base::BindOnce(
            [](std::uint64_t request_id, std::uint32_t index, std::uint64_t generation) {
              Get().OnSegmentDue(request_id, index, generation);
            },
            connection.identity.request_id, summary.index, generation_),
        base::Nanoseconds(
            static_cast<std::int64_t>(NativeWebSocketSegmentAge(now - connection.started_ns))));
  }
  return segment;
}

void NativeWebSocketCapture::Append(Connection& connection,
                                    const NativeWebSocketEntry& entry,
                                    const std::span<const std::uint8_t> bytes) {
  Segment& segment = OpenSegment(connection);
  if (segment.summary.entries++ == 0) {
    segment.summary.first_time_ns = entry.time_ns;
  }
  segment.summary.log_length += kNativeWebSocketEntryBytes;
  if ((entry.flags & kNativeWebSocketEntryStored) != 0) {
    segment.summary.log_length += bytes.size();
  }
  if (segment.full) {
    if (entry.kind == NativeWebSocketEntryKind::kMessage) {
      auto& first = segment.unkept[IndexOf(static_cast<NativeWebSocketDirection>(entry.direction))];
      first = first.value_or(entry.message);
    }
    return;
  }
  if (!segment.refused) {
    AppendNativeWebSocketEntry(segment.pending, entry, bytes);
  }
  if (segment.summary.log_length >= kNativeWebSocketSegmentBytes) {
    EndSegment(connection);
  } else if (segment.pending.size() >= kPendingBytes) {
    static_cast<void>(Drain(segment, NativeArtifactPoolUse::kStream));
  }
}

void NativeWebSocketCapture::AppendEvent(Connection& connection,
                                         const NativeWebSocketEntryKind kind,
                                         const std::uint32_t code,
                                         const std::uint8_t flags,
                                         const std::string_view text,
                                         const std::uint64_t time_ns) {
  NativeWebSocketEntry entry;
  entry.time_ns = time_ns;
  entry.kind = kind;
  entry.code = code;
  entry.flags = flags;
  entry.length = text.size();
  if (content_ && !text.empty()) {
    entry.flags |= kNativeWebSocketEntryStored;
  }
  Append(connection, entry, BytesOf(text));
}

bool NativeWebSocketCapture::Drain(Segment& segment, const NativeArtifactPoolUse use) {
  if (!segment.refused) {
    segment.offered += segment.stream.Offer(
        std::span<const std::uint8_t>(segment.pending).subspan(segment.offered), use);
    if (!segment.stream.is_open()) {
      segment.refused = NativeWebSocketSegmentState::kNotCapturedTransferRefused;
    }
  }
  if (!segment.refused && segment.offered < segment.pending.size()) {
    return false;
  }
  segment.pending.clear();
  segment.offered = 0;
  return true;
}

bool NativeWebSocketCapture::EndSegment(Connection& connection) {
  Segment& segment = *connection.segment;
  if (Drain(segment, NativeArtifactPoolUse::kStream)) {
    WriteSegment(connection);
    return true;
  }
  segment.ending = true;
  if (!segment.waiting) {
    segment.waiting = true;
    segment.stream.WaitForSpace(base::BindOnce(
        [](std::uint64_t request_id, std::uint32_t index, std::uint64_t generation) {
          Get().OnSegmentDue(request_id, index, generation);
        },
        connection.identity.request_id, segment.summary.index, generation_));
  }
  return false;
}

void NativeWebSocketCapture::OnSegmentDue(const std::uint64_t request_id,
                                          const std::uint32_t index,
                                          const std::uint64_t generation) {
  const auto found = connections_.find(request_id);
  if (generation != generation_ || found == connections_.end() || !found->second.segment ||
      found->second.segment->summary.index != index) {
    return;
  }
  Connection& connection = found->second;
  connection.segment->waiting = false;
  if (EndSegment(connection) && connection.finished) {
    WriteEnd(connection, /*still_open=*/false);
    connections_.erase(found);
  }
}

void NativeWebSocketCapture::WriteSegment(Connection& connection) {
  Segment segment = std::move(*connection.segment);
  connection.segment.reset();
  NativeWebSocketSegmentSummary& summary = segment.summary;
  auto& artifacts = NativeArtifactCaptureSink::Get();
  std::uint64_t artifact_id = 0;
  if (!segment.refused) {
    artifact_id = segment.stream.artifact_id();
    summary.sha256 = segment.stream.Digest();
    if (segment.stream.kept() == 0 || !segment.stream.End()) {
      segment.stream.Abort();
      segment.refused = NativeWebSocketSegmentState::kNotCapturedTransferRefused;
      summary.sha256 = {};
      artifact_id = 0;
    }
  }
  if (segment.refused) {
    summary.state = *segment.refused;
    LoseSegment(*connection.loss, segment.spans);
  } else {
    artifacts.TrackStream(artifact_id, connection.parent.request_id, connection.parent.frame_id,
                          connection.parent.sequence_number);
    queued_.emplace(artifact_id, Queued{connection.loss, segment.spans});
    if (segment.offered < segment.pending.size() || segment.full) {
      summary.state = NativeWebSocketSegmentState::kCapturedCut;
      CountLost(*connection.loss, CutSpans(segment));
    }
  }
  Emit(&connection.parent, NativeProbeType::kWebSocketMessages,
       EncodeNativeWebSocketMessages(summary), artifact_id);
}

NativeWebSocketCapture::Spans NativeWebSocketCapture::CutSpans(const Segment& segment) {
  Spans cut;
  // Nothing behind the first entry that is not whole is kept.
  const auto lose = [&cut, &segment](const std::size_t index, const std::uint64_t message) {
    if (cut[index].end == 0) {
      const Span& span = segment.spans[index];
      cut[index] = {
          .first = message, .end = span.end, .continued = message == span.first && span.continued};
    }
  };
  const std::span<const std::uint8_t> pending(segment.pending);
  // The log's own header is only in front of what never left.
  std::size_t at = segment.stream.kept() == segment.offered ? kNativeWebSocketLogHeaderBytes : 0;
  while (pending.size() - at >= kNativeWebSocketEntryBytes) {
    const auto head = pending.subspan(at, kNativeWebSocketEntryBytes);
    const std::uint64_t length =
        (head[3] & kNativeWebSocketEntryStored) != 0 ? ReadBytes(head.subspan(24), 8) : 0;
    at += kNativeWebSocketEntryBytes + static_cast<std::size_t>(length);
    if (at <= segment.offered ||
        head[0] != static_cast<std::uint8_t>(NativeWebSocketEntryKind::kMessage)) {
      continue;
    }
    lose(IndexOf(static_cast<NativeWebSocketDirection>(head[1])), ReadBytes(head.subspan(8), 8));
  }
  for (std::size_t index = 0; index < cut.size(); ++index) {
    if (segment.unkept[index]) {
      lose(index, *segment.unkept[index]);
    }
  }
  return cut;
}

void NativeWebSocketCapture::LoseSegment(Loss& loss, const Spans& spans) {
  ++loss.segments;
  ++totals_.lost_segments;
  CountLost(loss, spans);
}

void NativeWebSocketCapture::CountLost(Loss& loss, const Spans& spans) {
  for (std::size_t index = 0; index < spans.size(); ++index) {
    const Span& span = spans[index];
    if (span.end == 0) {
      continue;
    }
    std::uint64_t lost = span.end - span.first;
    // Counted already if another of its segments was lost.
    const auto counted = [&loss, index](const std::uint64_t message) {
      return !loss.shared[index].insert(message).second;
    };
    if (span.continued && counted(span.first)) {
      --lost;
    }
    if (span.continues && !(span.continued && span.end == span.first + 1) &&
        counted(span.end - 1)) {
      --lost;
    }
    loss.messages[index] += lost;
    totals_.lost_messages += lost;
  }
}

void NativeWebSocketCapture::WriteEnd(Connection& connection, const bool still_open) {
  NativeWebSocketClosedSummary& closed = connection.closed;
  closed.closer = still_open ? NativeWebSocketCloser::kStillOpen
                             : connection.closer.value_or(NativeWebSocketCloser::kNetwork);
  if (still_open) {
    ++totals_.still_open;
    // What was said so far is in the log; the connection has no end yet.
    closed.code = 0;
    closed.net_error = 0;
    closed.reason_length = 0;
    closed.flags &= kNativeWebSocketClosedOpened;
  }
  closed.status_code = connection.status_code;
  closed.segments = connection.segments;
  closed.lost_segments = connection.loss->segments;
  if (content_ && logs_ && closed.reason_length != 0) {
    closed.flags |= kNativeWebSocketClosedReasonInLog;
  }
  bool wire_complete = true;
  for (std::size_t index = 0; index < connection.directions.size(); ++index) {
    const Direction& direction = connection.directions[index];
    NativeWebSocketDirectionTotal& total = index == 0 ? closed.sent : closed.received;
    total.messages = direction.messages;
    total.bytes = direction.bytes;
    total.wire_bytes = direction.wire_bytes;
    total.lost = connection.loss->messages[index];
    wire_complete = wire_complete && !direction.off_wire &&
                    (!connection.deflate || direction.wire_messages == direction.messages);
  }
  if ((closed.flags & kNativeWebSocketClosedOpened) != 0 && wire_complete) {
    closed.flags |= kNativeWebSocketClosedWireComplete;
  }
  totals_.sent_messages += closed.sent.messages;
  totals_.received_messages += closed.received.messages;
  Emit(&connection.parent, NativeProbeType::kWebSocketClosed, EncodeNativeWebSocketClosed(closed));
  if (still_open) {
    return;
  }
  network::URLLoaderCompletionStatus status;
  status.error_code = connection.row_error;
  status.encoded_data_length = base::ByteSize(closed.received.wire_bytes);
  status.decoded_body_length = base::ByteSize(closed.received.bytes);
  const NativeWebSocketIdentity& identity = connection.identity;
  NativeNetworkCaptureSink::Get().RecordRequestCompleted(
      identity.request_id, identity.initiator_request_id, identity.initiator_process_id,
      identity.tab_id, identity.frame_id, identity.browser_context_id_high,
      identity.browser_context_id_low, status, connection.disposition);
}

void NativeWebSocketCapture::Emit(const NativeProbeHeader* const parent,
                                  const NativeProbeType type,
                                  const NativeWebSocketPayload& payload,
                                  const std::uint64_t artifact_id) noexcept {
  const std::uint64_t now = Now();
  if (!emitter_ || now >= expires_at_monotonic_ns_) {
    return;
  }
  NativeProbeEvent event;
  event.header.category = NativeProbeCategory::kNetwork;
  event.header.type = type;
  event.header.sequence_number = NativeProbeSession::Get().NextBrowserSequence();
  event.header.monotonic_time_ns = now;
  event.header.session_id = session_id_;
  event.header.process_id = static_cast<std::uint32_t>(base::GetCurrentProcId());
  event.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  event.header.artifact_id = artifact_id;
  if (parent) {
    event.header.tab_id = parent->tab_id;
    event.header.request_id = parent->request_id;
    event.header.initiator_request_id = parent->initiator_request_id;
    event.header.initiator_process_id = parent->initiator_process_id;
    event.header.frame_id = parent->frame_id;
    event.header.browser_context_id_high = parent->browser_context_id_high;
    event.header.browser_context_id_low = parent->browser_context_id_low;
    event.header.parent_event_id = parent->sequence_number;
  }
  event.header.payload_size = static_cast<std::uint32_t>(type == NativeProbeType::kWebSocketRecorder
                                                             ? kNativeWebSocketRecorderPayloadSize
                                                             : kNativeRequestPayloadSize);
  event.inline_payload = payload;
  emitter_(event);
}

}  // namespace reb
