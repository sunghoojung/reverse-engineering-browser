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
// size requests and reads one fixed size reply to each. A grant's reply carries
// one descriptor per ring, in SCM_RIGHTS ancillary data of the same message.

#include <cstddef>
#include <cstdint>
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
  // claimed are sealed by the recorder from the ring itself.
  kRelease = 2,
  // How the recorder stands, for the launcher and tests.
  kStatus = 3,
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
  std::uint64_t reserved = 0;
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
static_assert(std::is_standard_layout_v<RecorderGrantedRing> &&
              std::is_trivially_copyable_v<RecorderGrantedRing>);
static_assert(sizeof(RecorderGrantedRing) == 24);
static_assert(std::is_standard_layout_v<RecorderReply> &&
              std::is_trivially_copyable_v<RecorderReply>);
static_assert(sizeof(RecorderReply) == 16 + 24 * kMaxRingsPerGrant + 40);
static_assert(offsetof(RecorderReply, rings) == 16);

}  // namespace reb::recording

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_RECORDING_PROTOCOL_H_
