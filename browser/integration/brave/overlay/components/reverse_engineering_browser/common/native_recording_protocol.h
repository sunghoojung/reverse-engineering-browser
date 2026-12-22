// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_RECORDING_PROTOCOL_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_RECORDING_PROTOCOL_H_

// The control connection between the browser process and the recorder service
// (services/recorder/README.md). It carries requests for ring files and nothing
// else: trace words never cross it, and no page thread ever waits on it. After
// the authenticated hello of include/reb/local_ipc.hpp the browser sends fixed
// size requests and reads one fixed size reply to each, except a release, which
// has none. A grant's reply carries one descriptor per ring, in SCM_RIGHTS
// ancillary data of the same message.

#include <cstddef>
#include <cstdint>
#include <string>
#include <type_traits>

namespace reb::recording {

inline constexpr std::uint32_t kRecorderMagic = 0x52454352;
inline constexpr std::uint16_t kRecorderProtocolVersion = 1;
// Most rings one grant carries, so its descriptors fit one message.
inline constexpr std::uint32_t kMaxRingsPerGrant = 16;

enum class RecorderRequestKind : std::uint16_t {
  // Create `main_rings` large and `worker_rings` small ring files for `owner`
  // and send their descriptors.
  kGrant = 1,
  // `owner` is gone: remove its rings that no thread claimed. Rings a thread
  // claimed are sealed by the recorder from the ring itself. The recorder sends
  // no reply, so the browser thread that sends it waits for nothing.
  kRelease = 2,
  // How the recorder stands, for the launcher and tests.
  kStatus = 3,
  // The browser is about to configure the renderer process `process_id` (0 when
  // it has none yet) as `owner`, before that process can run a script. The
  // recorder lists it in the manifest, and a listed process that is never
  // granted a ring is a reason the recording is incomplete: a renderer whose
  // grant was lost on the way leaves no ring and no stream, and this is the
  // only trace it has. Answered with kOk, or kStopped once the recorder ends.
  kAnnounce = 4,
};

enum class RecorderStatus : std::uint16_t {
  kOk = 0,
  // Fewer rings than asked for: the reply says how many, and the recorder has
  // added the reason to the recording's list of what is missing.
  kPartial = 1,
  kDiskFull = 2,
  kLimit = 3,
  kStopped = 4,
  kInvalid = 5,
  kIoError = 6,
};

enum class RingRole : std::uint32_t {
  kMain = 1,
  kWorker = 2,
};

struct RecorderRequest final {
  std::uint32_t magic = kRecorderMagic;
  std::uint16_t version = kRecorderProtocolVersion;
  RecorderRequestKind kind = RecorderRequestKind::kGrant;
  // The browser's name for the page process the rings are for. Opaque to the
  // recorder, which keeps it with each ring to release them together.
  std::uint64_t owner = 0;
  std::uint32_t main_rings = 0;
  std::uint32_t worker_rings = 0;
  // kAnnounce: the operating system's id of the process, or 0.
  std::uint32_t process_id = 0;
  // kRelease: 1 when the browser put no page in the process (its spare
  // renderer), so no page script ran in it. 0 when it did, or when nobody says.
  // The recorder reads it only of a process whose rings nobody claimed.
  std::uint32_t unused = 0;
};

struct RecorderGrantedRing final {
  std::uint64_t stream_number = 0;
  std::uint64_t capacity_words = 0;
  RingRole role = RingRole::kWorker;
  std::uint32_t reserved = 0;
};

struct RecorderReply final {
  std::uint32_t magic = kRecorderMagic;
  std::uint16_t version = kRecorderProtocolVersion;
  RecorderStatus status = RecorderStatus::kOk;
  // Descriptors attached to this message, and entries of `rings` that hold a
  // ring. A status reply uses `counters` instead.
  std::uint32_t ring_count = 0;
  std::uint32_t reserved = 0;
  RecorderGrantedRing rings[kMaxRingsPerGrant];
  // kStatus: rings granted, rings claimed by a thread, streams sealed, 1 when
  // the recorder has stopped for a full disk, 1 when it has begun to end.
  std::uint64_t counters[5] = {};
};

static_assert(std::is_standard_layout_v<RecorderRequest> &&
              std::is_trivially_copyable_v<RecorderRequest>);
static_assert(sizeof(RecorderRequest) == 32);
static_assert(offsetof(RecorderRequest, owner) == 8);
static_assert(offsetof(RecorderRequest, main_rings) == 16);
static_assert(offsetof(RecorderRequest, process_id) == 24);
static_assert(std::is_standard_layout_v<RecorderGrantedRing> &&
              std::is_trivially_copyable_v<RecorderGrantedRing>);
static_assert(sizeof(RecorderGrantedRing) == 24);
static_assert(std::is_standard_layout_v<RecorderReply> &&
              std::is_trivially_copyable_v<RecorderReply>);
static_assert(sizeof(RecorderReply) == 16 + 24 * kMaxRingsPerGrant + 40);
static_assert(offsetof(RecorderReply, rings) == 16);

// Whether a reply is whole enough to act on: the right magic and version, no
// more rings than one grant carries, and one descriptor for each ring and no
// other. A reply that fails this leaves the stream of requests out of step, and
// a caller closes the connection rather than use what came with it.
[[nodiscard]] constexpr bool ReplyIsWhole(const RecorderReply& reply,
                                          const std::size_t descriptor_count) noexcept {
  return reply.magic == kRecorderMagic && reply.version == kRecorderProtocolVersion &&
         reply.ring_count <= kMaxRingsPerGrant && reply.ring_count == descriptor_count;
}

// What the browser says of its own dealings with the recorder, in a file beside
// the recorder's socket (`<socket>.browser-status`). The recorder cannot know of a
// request it never received, so the count of what failed is kept here, by the
// one process that knows it. The verifier reads it and a recording is not
// complete while any count is not zero. The browser and the verifier build and
// read this one text, so it is defined once, here.
inline constexpr char kBrowserStatusSchema[] = "reb-recording-browser-status-v1";
inline constexpr char kBrowserStatusFileSuffix[] = ".browser-status";

[[nodiscard]] inline std::string BrowserStatusJson(const std::uint64_t announces_failed,
                                                   const std::uint64_t grants_failed,
                                                   const std::uint64_t grants_short) {
  return std::string("{\"schema\": \"") + kBrowserStatusSchema +
         "\", \"announces_failed\": " + std::to_string(announces_failed) +
         ", \"grants_failed\": " + std::to_string(grants_failed) +
         ", \"grants_short\": " + std::to_string(grants_short) + "}\n";
}

}  // namespace reb::recording

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_RECORDING_PROTOCOL_H_
