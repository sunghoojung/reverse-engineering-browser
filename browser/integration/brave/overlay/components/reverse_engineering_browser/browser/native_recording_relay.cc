// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/browser/native_recording_relay.h"

#include "build/build_config.h"

#if BUILDFLAG(IS_POSIX)
#include <fcntl.h>
#include <poll.h>
#include <sys/socket.h>
#include <unistd.h>

#include <algorithm>
#include <cerrno>
#include <utility>

#include <string>

#include "base/command_line.h"
#include "base/containers/span.h"
#include "base/files/important_file_writer.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/posix/unix_domain_socket.h"
#include "base/task/thread_pool.h"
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
constexpr base::TimeDelta kRetryAfterFailure = base::Seconds(10);

// Runs on a task that may block, in the order the counts were taken, so a file
// never holds an older count than one written before it.
void WriteStatusFile(const base::FilePath& path, const std::string& text) {
  if (!base::ImportantFileWriter::WriteFileAtomically(path, text, "RebRecordingBrowserStatus")) {
    LOG(ERROR) << "The recording status file could not be written";
  }
}

}  // namespace

// static
NativeRecordingRelay& NativeRecordingRelay::Get() {
  static NativeRecordingRelay* const relay = new NativeRecordingRelay();
  return *relay;
}

NativeRecordingRelay::NativeRecordingRelay() = default;
NativeRecordingRelay::~NativeRecordingRelay() = default;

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
  status_path_ = base::FilePath(socket_path_ + recording::kBrowserStatusFileSuffix);
  status_runner_ = base::ThreadPool::CreateSequencedTaskRunner(
      {base::MayBlock(), base::TaskShutdownBehavior::BLOCK_SHUTDOWN});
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

bool NativeRecordingRelay::AnnounceProcess(const std::uint64_t owner,
                                           const std::uint32_t process_id) {
  base::AutoLock lock(lock_);
  if (!active_ || base::TimeTicks::Now() < no_attempt_before_ || !EnsureConnectedLocked()) {
    ++counters_.announces_failed;
    PublishStatusLocked();
    return false;
  }
  recording::RecorderRequest request;
  request.kind = recording::RecorderRequestKind::kAnnounce;
  request.owner = owner;
  request.process_id = process_id;
  recording::RecorderReply reply;
  std::vector<base::ScopedFD> descriptors;
  if (SendRequestLocked(request, /*wait=*/true) != SendResult::kSent ||
      !ReceiveReplyLocked(reply, descriptors, kReplyTimeoutMs) ||
      !recording::ReplyIsWhole(reply, descriptors.size()) || reply.ring_count != 0) {
    BreakConnectionLocked();
    ++counters_.announces_failed;
    PublishStatusLocked();
    return false;
  }
  if (reply.status != recording::RecorderStatus::kOk) {
    // The recorder answered and did not list the process (it is ending, or it
    // lists no more): it has its own reason for that, and this is the browser's.
    ++counters_.announces_failed;
    PublishStatusLocked();
    return false;
  }
  ++counters_.announces;
  return true;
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
    PublishStatusLocked();
    return grant;
  }
  recording::RecorderRequest request;
  request.kind = recording::RecorderRequestKind::kGrant;
  request.owner = owner;
  request.main_rings = main_rings;
  request.worker_rings = worker_rings;
  recording::RecorderReply reply;
  std::vector<base::ScopedFD> descriptors;
  if (SendRequestLocked(request, /*wait=*/true) != SendResult::kSent ||
      !ReceiveReplyLocked(reply, descriptors, kReplyTimeoutMs) ||
      !recording::ReplyIsWhole(reply, descriptors.size())) {
    // Whatever arrived, the stream is no longer in step: start again later. The
    // descriptors that came with a reply that is not whole are closed with it.
    BreakConnectionLocked();
    ++counters_.grants_failed;
    PublishStatusLocked();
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
    PublishStatusLocked();
  }
  return grant;
}

void NativeRecordingRelay::ReleaseRings(const std::uint64_t owner, const bool unused) {
  base::AutoLock lock(lock_);
  if (!active_ || descriptor_ < 0) {
    return;
  }
  recording::RecorderRequest request;
  request.kind = recording::RecorderRequestKind::kRelease;
  request.owner = owner;
  request.unused = unused ? 1 : 0;
  // The recorder sends no answer, so nothing is waited for. A connection too
  // full to take it now keeps its place for the requests that follow: the
  // recorder releases every owner of a connection that ends, and seals the rings
  // a thread claimed from the rings themselves.
  switch (SendRequestLocked(request, /*wait=*/false)) {
    case SendResult::kSent:
      break;
    case SendResult::kWouldBlock:
      ++counters_.releases_failed;
      break;
    case SendResult::kBroken:
      CloseLocked();
      ++counters_.releases_failed;
      break;
  }
}

void NativeRecordingRelay::BreakConnectionLocked() {
  CloseLocked();
  no_attempt_before_ = base::TimeTicks::Now() + kRetryAfterFailure;
}

void NativeRecordingRelay::PublishStatusLocked() {
  if (!status_runner_) {
    return;
  }
  status_runner_->PostTask(FROM_HERE,
                           base::BindOnce(&WriteStatusFile, status_path_,
                                          recording::BrowserStatusJson(counters_.announces_failed,
                                                                       counters_.grants_failed,
                                                                       counters_.grants_short)));
}

bool NativeRecordingRelay::EnsureConnectedLocked() {
  if (descriptor_ >= 0) {
    return true;
  }
  descriptor_ = ConnectNativeLocalIpc(socket_path_, token_path_, session_id_, false);
  if (descriptor_ < 0) {
    return false;
  }
  // Every wait on this connection is a poll with a bound, and a send that has no
  // room says so. macOS ignores MSG_DONTWAIT on a send to a stream socket that is
  // full and blocks the thread until the recorder reads, which a recorder that
  // is stalled never does; only the descriptor's own flag is honoured.
  const int flags = fcntl(descriptor_, F_GETFL);
  if (flags < 0 || fcntl(descriptor_, F_SETFL, flags | O_NONBLOCK) != 0) {
    CloseLocked();
    return false;
  }
  return true;
}

void NativeRecordingRelay::CloseLocked() {
  if (descriptor_ >= 0) {
    close(descriptor_);
    descriptor_ = -1;
  }
}

NativeRecordingRelay::SendResult NativeRecordingRelay::SendRequestLocked(
    const recording::RecorderRequest& request,
    const bool wait) {
  int flags = 0;
#if defined(MSG_NOSIGNAL)
  flags |= MSG_NOSIGNAL;
#endif
  base::span<const uint8_t> bytes = base::byte_span_from_ref(request);
  const std::size_t whole = bytes.size();
  while (!bytes.empty()) {
    const ssize_t count = send(descriptor_, bytes.data(), bytes.size(), flags);
    if (count < 0 && errno == EINTR) {
      continue;
    }
    if (count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
      if (!wait) {
        // Nothing of the request went out: the connection is as it was.
        return bytes.size() == whole ? SendResult::kWouldBlock : SendResult::kBroken;
      }
      // The recorder reads requests on its own thread and waits for nothing of the
      // browser's, so room comes back unless it is stalled: wait as long as for a
      // reply, no longer.
      pollfd room{descriptor_, POLLOUT, 0};
      int ready = 0;
      do {
        ready = poll(&room, 1, kReplyTimeoutMs);
      } while (ready < 0 && errno == EINTR);
      if (ready <= 0) {
        return SendResult::kBroken;
      }
      continue;
    }
    if (count <= 0) {
      // Part of a request went out, or the other end is gone: either way the
      // stream cannot be used again.
      return SendResult::kBroken;
    }
    if (!wait && static_cast<std::size_t>(count) < bytes.size()) {
      return SendResult::kBroken;
    }
    bytes = bytes.subspan(static_cast<std::size_t>(count));
  }
  return SendResult::kSent;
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

NativeRecordingRelay::NativeRecordingRelay() = default;
NativeRecordingRelay::~NativeRecordingRelay() = default;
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
bool NativeRecordingRelay::AnnounceProcess(std::uint64_t, std::uint32_t) {
  return false;
}
NativeRecordingRelay::Grant NativeRecordingRelay::GrantRings(std::uint64_t,
                                                             std::uint32_t,
                                                             std::uint32_t) {
  return {};
}
void NativeRecordingRelay::ReleaseRings(std::uint64_t, bool) {}

}  // namespace reb

#endif
