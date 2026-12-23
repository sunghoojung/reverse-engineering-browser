// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_WEBSOCKET_CAPTURE_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_WEBSOCKET_CAPTURE_H_

#include <array>
#include <cstddef>
#include <cstdint>
#include <map>
#include <memory>
#include <optional>
#include <set>
#include <span>
#include <string>
#include <string_view>
#include <vector>

#include "base/functional/callback.h"
#include "base/no_destructor.h"
#include "brave/components/reverse_engineering_browser/browser/native_artifact_stream.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"
#include "brave/components/reverse_engineering_browser/common/native_websocket.h"

namespace network {
struct ResourceRequest;
namespace mojom {
class URLResponseHead;
}
}  // namespace network

namespace reb {

// Request IDs of WebSocket connections come from a range of their own, above
// every ID a URL loader proxy hands out and inside what JavaScript counts
// exactly.
inline constexpr std::uint64_t kNativeWebSocketRequestIdBase = 1ULL << 48U;

// Who asked for a connection, in the terms of every other network record.
struct NativeWebSocketIdentity final {
  std::uint64_t request_id = 0;
  // The renderer's request ID and process, or 0 when it recorded none.
  std::int32_t initiator_request_id = 0;
  std::uint32_t initiator_process_id = 0;
  std::uint32_t tab_id = 0;
  std::uint64_t frame_id = 0;
  std::uint64_t browser_context_id_high = 0;
  std::uint64_t browser_context_id_low = 0;
};

// Records what native_websocket_connection.h hears of a connection: a request row,
// and its messages as a log cut into segments (protocol/native-websocket-v1.md).
// It shares the artifact sink's in-flight pool, artifact IDs and ACK path, and
// knows nothing of Mojo. UI sequence only. A call for a connection it does not
// know, because none is recorded or capture ended, does nothing.
class NativeWebSocketCapture final {
 public:
  static NativeWebSocketCapture& Get();

  NativeWebSocketCapture(const NativeWebSocketCapture&) = delete;
  NativeWebSocketCapture& operator=(const NativeWebSocketCapture&) = delete;

  // Writes the record that says this session records sockets. Called after the
  // artifact sink was configured, with nullptr to stop.
  void Configure(NativeProbeEmitter emitter,
                 std::uint64_t session_id,
                 std::uint64_t category_mask,
                 std::uint64_t expires_at_monotonic_ns,
                 bool capture_content) noexcept;
  // Whether a connection opened now is recorded with its messages.
  [[nodiscard]] bool IsEnabled() const noexcept { return emitter_ != nullptr && !flushed_; }
  // The clock of every time here.
  [[nodiscard]] static std::uint64_t Now() noexcept;

  // The connection a page asked for. True when it is followed from here on.
  [[nodiscard]] bool Connect(const NativeWebSocketIdentity& identity,
                             const network::ResourceRequest& request,
                             std::uint16_t requested_protocols) noexcept;
  // The handshake's answer, whether it opened the connection or refused it.
  void OnResponse(std::uint64_t request_id, const network::mojom::URLResponseHead& head) noexcept;
  // `hand_over` runs once, as capture ends: whoever holds messages of the
  // connection that had to wait reports them now, and its end when it had one.
  // Nothing is refused then.
  void OnFollowed(std::uint64_t request_id, base::OnceClosure hand_over) noexcept;
  // `wire_observed` is whether the network service reports wire sizes.
  void OnOpened(std::uint64_t request_id,
                std::string_view protocol,
                std::string_view extensions,
                bool wire_observed) noexcept;
  // What follows has the time at which the browser heard of it, since it may have
  // waited for room in the log.
  // The next bytes of the message `direction` is in. False when the log has no
  // room: nothing was taken, and `resume` runs on this sequence once the caller
  // may try again.
  [[nodiscard]] bool OnMessage(std::uint64_t request_id,
                               NativeWebSocketDirection direction,
                               NativeWebSocketOpcode opcode,
                               bool last,
                               std::span<const std::uint8_t> bytes,
                               std::uint64_t time_ns,
                               base::OnceClosure resume) noexcept;
  // Wire sizes of the next messages of a direction, in message order.
  void OnWireSizes(std::uint64_t request_id,
                   NativeWebSocketDirection direction,
                   std::span<const std::uint64_t> sizes) noexcept;
  void OnControlFrames(std::uint64_t request_id, std::uint64_t count) noexcept;
  // The page's messages reach the network service no more: none that comes from
  // here on was on the wire.
  void OnNetworkGone(std::uint64_t request_id) noexcept;
  void OnPageClose(std::uint64_t request_id,
                   std::uint16_t code,
                   std::string_view reason,
                   std::uint64_t time_ns) noexcept;
  // The server's close frame was answered. The network service says this only
  // when no close of the page went out, so one that was recorded does not count.
  void OnServerClose(std::uint64_t request_id, std::uint64_t time_ns) noexcept;
  // The connection ended, with a `whole` closing handshake or without. `clean` is
  // what the page is told, which is false too when it had something left to send.
  void OnDropped(std::uint64_t request_id,
                 bool whole,
                 bool clean,
                 std::uint16_t code,
                 std::string_view reason,
                 std::uint64_t time_ns) noexcept;
  // `closer` is kNetwork, or kBrowser for a refusal by the browser itself, which
  // `disposition` may name for the row's end.
  void OnFailed(std::uint64_t request_id,
                NativeWebSocketCloser closer,
                std::string_view message,
                std::int32_t net_error,
                std::uint16_t status_code,
                std::string_view disposition,
                std::uint64_t time_ns) noexcept;
  void OnPageGone(std::uint64_t request_id) noexcept;
  // Nothing more will be reported: writes the rest of the log and the end.
  void Finish(std::uint64_t request_id) noexcept;

  // Capture end, while the session can still record: takes what had to wait,
  // writes every connection that has not ended as still open, then the
  // recorder's own totals. What the artifact memory has no room for is counted
  // as lost.
  void Flush() noexcept;
  // As NativeResponseBodyCapture's.
  bool OnStreamRefused(std::uint64_t artifact_id, NativeArtifactReceiveStatus status) noexcept;
  void OnTransferCompleted(std::uint64_t artifact_id, bool accepted) noexcept;

 private:
  friend class base::NoDestructor<NativeWebSocketCapture>;

  // The messages of one direction with a part in a segment: [first, end).
  struct Span final {
    std::uint64_t first = 0;
    std::uint64_t end = 0;
    // The first has a part in an earlier segment, the last in a later one.
    bool continued = false;
    bool continues = false;
  };
  using Spans = std::array<Span, 2>;
  // What a connection lost, sent then received. Segments still waiting for the
  // receiver's verdict keep this after their connection ended.
  struct Loss final {
    std::array<std::uint64_t, 2> messages{};
    // Lost messages with parts in several segments, so none is counted twice.
    std::array<std::set<std::uint64_t>, 2> shared;
    std::uint32_t segments = 0;
  };
  struct Direction final {
    std::uint64_t messages = 0;
    std::uint64_t bytes = 0;
    std::uint64_t wire_messages = 0;
    std::uint64_t wire_bytes = 0;
    NativeWebSocketOpcode opcode = NativeWebSocketOpcode::kText;
    // The last message still misses its end.
    bool open = false;
    // Some of it never was on the wire.
    bool off_wire = false;
  };
  struct Segment final {
    NativeWebSocketSegmentSummary summary;
    NativeArtifactStream stream;
    // Why the bytes stopped being retained, if they did.
    std::optional<NativeWebSocketSegmentState> refused;
    // Whole entries the stream has not taken yet, from `offered` on. It starts
    // at an entry and is dropped when the stream has all of it.
    std::vector<std::uint8_t> pending;
    std::size_t offered = 0;
    Spans spans;
    // Capture ends and there is no room: entries are counted and not kept, from
    // these messages of each direction on.
    bool full = false;
    std::array<std::optional<std::uint64_t>, 2> unkept;
    // Full or old enough; it only waits for the pool to take the rest.
    bool ending = false;
    bool waiting = false;
  };
  struct Connection final {
    NativeWebSocketIdentity identity;
    NativeProbeHeader parent{};
    std::string url;
    std::uint64_t started_ns = 0;
    std::uint16_t requested_protocols = 0;
    std::uint16_t status_code = 0;
    std::uint32_t segments = 0;
    std::optional<Segment> segment;
    std::array<Direction, 2> directions;
    std::shared_ptr<Loss> loss;
    bool deflate = false;
    base::OnceClosure hand_over;
    bool network_gone = false;
    // What the end record says so far.
    NativeWebSocketClosedSummary closed;
    std::optional<NativeWebSocketCloser> closer;
    // The request row's end: the net error it carries and what refused it.
    std::int32_t row_error = 0;
    std::string disposition;
    // How it ended is known, though Finish() may still wait for the page or the
    // network service.
    bool ended = false;
    bool finished = false;
  };
  // An ended segment the receiver has not answered for yet.
  struct Queued final {
    std::shared_ptr<Loss> loss;
    Spans spans;
  };

  NativeWebSocketCapture();
  ~NativeWebSocketCapture();

  // The connection, or null when it is not followed or capture is over.
  [[nodiscard]] Connection* Find(std::uint64_t request_id) noexcept;
  // The segment the next entry goes to, opening one when there is none.
  Segment& OpenSegment(Connection& connection);
  void Append(Connection& connection,
              const NativeWebSocketEntry& entry,
              std::span<const std::uint8_t> bytes);
  // An entry that is not a message's; `text` is kept in content sessions.
  void AppendEvent(Connection& connection,
                   NativeWebSocketEntryKind kind,
                   std::uint32_t code,
                   std::uint8_t flags,
                   std::string_view text,
                   std::uint64_t time_ns);
  // Hands the stream what the pool has room for; false while some is left.
  [[nodiscard]] static bool Drain(Segment& segment, NativeArtifactPoolUse use);
  // Ends the segment and writes its record; false while the pool is full, and
  // then the segment ends as soon as it is not.
  bool EndSegment(Connection& connection);
  // Writes the record of a segment whose bytes are with the stream or lost.
  void WriteSegment(Connection& connection);
  // The messages the end of capture cuts off.
  [[nodiscard]] static Spans CutSpans(const Segment& segment);
  void LoseSegment(Loss& loss, const Spans& spans);
  void CountLost(Loss& loss, const Spans& spans);
  // The segment is old enough, or the pool has room again.
  void OnSegmentDue(std::uint64_t request_id, std::uint32_t index, std::uint64_t generation);
  void WriteEnd(Connection& connection, bool still_open);
  void Emit(const NativeProbeHeader* parent,
            NativeProbeType type,
            const NativeWebSocketPayload& payload,
            std::uint64_t artifact_id = 0) noexcept;

  NativeProbeEmitter emitter_ = nullptr;
  std::uint64_t session_id_ = 0;
  std::uint64_t expires_at_monotonic_ns_ = 0;
  bool content_ = false;
  bool logs_ = false;
  // Flush() is at work: a message part waits for no room.
  bool flushing_ = false;
  bool flushed_ = false;
  // Tasks of an earlier configuration find another value and do nothing.
  std::uint64_t generation_ = 0;
  std::map<std::uint64_t, Connection> connections_;
  std::map<std::uint64_t, Queued> queued_;
  NativeWebSocketRecorderSummary totals_;
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_WEBSOCKET_CAPTURE_H_
