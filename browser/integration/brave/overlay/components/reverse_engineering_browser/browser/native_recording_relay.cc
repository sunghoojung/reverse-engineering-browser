// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/browser/native_recording_relay.h"

#include "build/build_config.h"

#if BUILDFLAG(IS_POSIX)
#include <poll.h>
#include <sys/socket.h>
#include <unistd.h>

#include <algorithm>
#include <cerrno>
#include <utility>

#include "base/command_line.h"
#include "base/containers/span.h"
#include "base/logging.h"
#include "base/posix/unix_domain_socket.h"
#include "brave/components/reverse_engineering_browser/browser/native_local_ipc_client.h"

namespace reb {
namespace {

// Defined and read here only: the launcher passes it, and a launcher that
// finds no browser code naming it knows this Brave cannot record completely.
constexpr char kRecorderSocketSwitch[] = "reb-recorder-socket";
constexpr char kBrokerTokenFileSwitch[] = "reb-broker-token-file";
// How long the thread that configures a renderer waits for the recorder. The
// recorder answers from its own thread and waits for nothing of the browser's,
// so a longer silence means it is gone or stalled; the renderer then runs
// without rings and says so.
constexpr int kReplyTimeoutMs = 5000;
// A release is not worth a wait: the answer is read only to keep the stream in
// step, and a recorder that is slow to give it is closed on, not waited for.
constexpr int kReleaseTimeoutMs = 250;
constexpr base::TimeDelta kRetryAfterFailure = base::Seconds(10);

}  // namespace

// static
NativeRecordingRelay& NativeRecordingRelay::Get() {
  static NativeRecordingRelay* const relay = new NativeRecordingRelay();
  return *relay;
}

bool NativeRecordingRelay::StartSession(const std::uint64_t session_id) {
  const base::CommandLine& command_line = *base::CommandLine::ForCurrentProcess();
  base::AutoLock lock(lock_);
  CloseLocked();
  counters_ = {};
  active_ = false;
  if (!command_line.HasSwitch(kRecorderSocketSwitch) ||
      !command_line.HasSwitch(kBrokerTokenFileSwitch)) {
    LOG(ERROR) << "A complete recording requires --" << kRecorderSocketSwitch << " and --"
               << kBrokerTokenFileSwitch;
    return false;
  }
  socket_path_ = command_line.GetSwitchValueASCII(kRecorderSocketSwitch);
  token_path_ = command_line.GetSwitchValuePath(kBrokerTokenFileSwitch);
  session_id_ = session_id;
  no_attempt_before_ = base::TimeTicks();
  active_ = true;
  return true;
}

void NativeRecordingRelay::StopSession() {
  base::AutoLock lock(lock_);
  CloseLocked();
  active_ = false;
}

bool NativeRecordingRelay::active() const {
  base::AutoLock lock(lock_);
  return active_;
}

NativeRecordingRelay::Counters NativeRecordingRelay::counters() const {
  base::AutoLock lock(lock_);
  return counters_;
}

NativeRecordingRelay::Grant NativeRecordingRelay::GrantRings(const std::uint64_t owner,
                                                             const std::uint32_t main_rings,
                                                             const std::uint32_t worker_rings) {
  Grant grant;
  grant.requested = main_rings + worker_rings;
  if (main_rings + worker_rings == 0 || main_rings + worker_rings > recording::kMaxRingsPerGrant) {
    grant.status = recording::RecorderStatus::kInvalid;
    return grant;
  }
  base::AutoLock lock(lock_);
  if (!active_ || base::TimeTicks::Now() < no_attempt_before_ || !EnsureConnectedLocked()) {
    ++counters_.grants_failed;
    return grant;
  }
  recording::RecorderRequest request;
  request.kind = recording::RecorderRequestKind::kGrant;
  request.owner = owner;
  request.main_rings = main_rings;
  request.worker_rings = worker_rings;
  recording::RecorderReply reply;
  std::vector<base::ScopedFD> descriptors;
  if (!SendRequestLocked(request) || !ReceiveReplyLocked(reply, descriptors, kReplyTimeoutMs) ||
      reply.magic != recording::kRecorderMagic ||
      reply.version != recording::kRecorderProtocolVersion ||
      reply.ring_count > recording::kMaxRingsPerGrant || reply.ring_count != descriptors.size()) {
    // Whatever arrived, the stream is no longer in step: start again later.
    CloseLocked();
    no_attempt_before_ = base::TimeTicks::Now() + kRetryAfterFailure;
    ++counters_.grants_failed;
    return grant;
  }
  grant.status = reply.status;
  for (base::ScopedFD& descriptor : descriptors) {
    grant.rings.emplace_back(std::move(descriptor));
  }
  ++counters_.grants;
  counters_.rings_granted += grant.rings.size();
  if (grant.rings.size() < grant.requested) {
    ++counters_.grants_short;
  }
  return grant;
}

void NativeRecordingRelay::ReleaseRings(const std::uint64_t owner) {
  base::AutoLock lock(lock_);
  if (!active_ || descriptor_ < 0) {
    return;
  }
  recording::RecorderRequest request;
  request.kind = recording::RecorderRequestKind::kRelease;
  request.owner = owner;
  recording::RecorderReply reply;
  std::vector<base::ScopedFD> descriptors;
  if (!SendRequestLocked(request) || !ReceiveReplyLocked(reply, descriptors, kReleaseTimeoutMs)) {
    CloseLocked();
  }
}

bool NativeRecordingRelay::EnsureConnectedLocked() {
  if (descriptor_ >= 0) {
    return true;
  }
  descriptor_ = ConnectNativeLocalIpc(socket_path_, token_path_, session_id_, false);
  return descriptor_ >= 0;
}

void NativeRecordingRelay::CloseLocked() {
  if (descriptor_ >= 0) {
    close(descriptor_);
    descriptor_ = -1;
  }
}

bool NativeRecordingRelay::SendRequestLocked(const recording::RecorderRequest& request) {
  base::span<const uint8_t> bytes = base::byte_span_from_ref(request);
  while (!bytes.empty()) {
#if defined(MSG_NOSIGNAL)
    const ssize_t count = send(descriptor_, bytes.data(), bytes.size(), MSG_NOSIGNAL);
#else
    const ssize_t count = send(descriptor_, bytes.data(), bytes.size(), 0);
#endif
    if (count < 0 && errno == EINTR) {
      continue;
    }
    if (count <= 0) {
      return false;
    }
    bytes = bytes.subspan(static_cast<std::size_t>(count));
  }
  return true;
}

bool NativeRecordingRelay::ReceiveReplyLocked(recording::RecorderReply& reply,
                                              std::vector<base::ScopedFD>& descriptors,
                                              const int timeout_ms) {
  pollfd wait{descriptor_, POLLIN, 0};
  int ready = 0;
  do {
    ready = poll(&wait, 1, timeout_ms);
  } while (ready < 0 && errno == EINTR);
  if (ready <= 0) {
    return false;
  }
  // The descriptors arrive with the first byte of the reply; the reply is far
  // below the socket buffer and the recorder sends it in one message.
  base::span<uint8_t> bytes = base::byte_span_from_ref(reply);
  const ssize_t first = base::UnixDomainSocket::RecvMsg(descriptor_, bytes, &descriptors);
  if (first <= 0) {
    return false;
  }
  std::size_t received = static_cast<std::size_t>(first);
  while (received < bytes.size()) {
    pollfd more{descriptor_, POLLIN, 0};
    if (poll(&more, 1, timeout_ms) <= 0) {
      return false;
    }
    const base::span<uint8_t> rest = bytes.subspan(received);
    const ssize_t count = recv(descriptor_, rest.data(), rest.size(), 0);
    if (count <= 0) {
      return false;
    }
    received += static_cast<std::size_t>(count);
  }
  return true;
}

}  // namespace reb

#else  // !BUILDFLAG(IS_POSIX)

namespace reb {

NativeRecordingRelay& NativeRecordingRelay::Get() {
  static NativeRecordingRelay* const relay = new NativeRecordingRelay();
  return *relay;
}
bool NativeRecordingRelay::StartSession(std::uint64_t) {
  return false;
}
void NativeRecordingRelay::StopSession() {}
bool NativeRecordingRelay::active() const {
  return false;
}
NativeRecordingRelay::Counters NativeRecordingRelay::counters() const {
  return {};
}
NativeRecordingRelay::Grant NativeRecordingRelay::GrantRings(std::uint64_t,
                                                             std::uint32_t,
                                                             std::uint32_t) {
  return {};
}
void NativeRecordingRelay::ReleaseRings(std::uint64_t) {}

}  // namespace reb

#endif
