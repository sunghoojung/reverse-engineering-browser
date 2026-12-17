// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_ARTIFACT_SOCKET_CLIENT_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_ARTIFACT_SOCKET_CLIENT_H_

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <deque>
#include <memory>
#include <set>
#include <string>
#include <vector>

#include "base/files/file_path.h"
#include "base/memory/scoped_refptr.h"
#include "base/no_destructor.h"
#include "base/synchronization/condition_variable.h"
#include "base/synchronization/lock.h"
#include "base/thread_annotations.h"
#include "base/threading/thread.h"
#include "base/time/time.h"
#include "brave/components/reverse_engineering_browser/common/native_artifact_header.h"
#include "brave/components/reverse_engineering_browser/common/native_artifact_memory_pool.h"

namespace base {
class SequencedTaskRunner;
}

namespace reb {

enum class NativeArtifactTransferOp : std::uint8_t {
  // A version 1 header, metadata and all content in one frame.
  kWhole,
  // A version 2 header and metadata; stream frames for its ID follow.
  kOpen,
  // One stream frame, with `content` for a data frame.
  kStream,
};

struct NativeArtifactTransfer final {
  NativeArtifactTransferOp op = NativeArtifactTransferOp::kWhole;
  NativeArtifactHeader header;
  std::string url;
  std::string mime_type;
  std::vector<std::uint8_t> content;
  NativeArtifactStreamFrame frame;
  // Pool share for content and metadata, returned when the writer drops the
  // transfer. Control frames hold none.
  NativeArtifactReservation reservation;
};

// Exactly once per artifact ID: a whole frame's ACK; a stream's end ACK or its
// first refusal; a checkpoint's ACK under its snapshot ID. An abort is silent.
using NativeArtifactCompletion = void (*)(std::uint64_t artifact_id,
                                          NativeArtifactReceiveStatus status) noexcept;
// Runs once on the starting sequence when the channel is lost for the rest of
// the session, after every queued transfer has been reported.
using NativeArtifactChannelLost = void (*)() noexcept;

// Lifecycle of the artifact channel. Writer-driven changes go through
// Transition(); only start, Stop() and its completion set a state outright.
enum class NativeArtifactChannelState : std::uint8_t {
  // Not started, or Stop() has finished.
  kIdle,
  // The writer owns an authenticated receiver connection.
  kConnected,
  // That connection failed. The writer reconnects while new transfers wait in
  // the same queue, still bounded by the in-flight pool.
  kReconnecting,
  // Reconnection failed. Queued transfers were reported as I/O errors, the
  // loss was announced, and new transfers are refused until Stop().
  kLost,
  // Stop() is shutting the connection down and joining the writer.
  kStopping,
};

// Owns the browser-process side of the artifact channel. Network and
// generated-source capture sequences enqueue whole items and stream frames,
// each holding its share of the in-flight pool; a dedicated writer thread
// performs all socket I/O and waits for durable receiver acks. A receiver that
// stops reading for kTransferTimeoutSeconds loses the connection, which
// returns every share and ends every waiting stream.
class NativeArtifactSocketClient final {
 public:
  static NativeArtifactSocketClient& Get();

  NativeArtifactSocketClient(const NativeArtifactSocketClient&) = delete;
  NativeArtifactSocketClient& operator=(const NativeArtifactSocketClient&) = delete;

  [[nodiscard]] bool StartFromCommandLine(std::uint64_t session_id,
                                          NativeArtifactCompletion completion,
                                          NativeArtifactChannelLost channel_lost);
  [[nodiscard]] bool Enqueue(std::unique_ptr<NativeArtifactTransfer> transfer) noexcept;
  // True while transfers are accepted: connected, or reconnecting with them
  // held in the queue. Capture admission keys off this, so a brief
  // reconnect never skips a capture without a record.
  [[nodiscard]] bool IsConnected() const noexcept;
  [[nodiscard]] NativeArtifactChannelState state() const noexcept;
  // At a clean browser quit: waits up to `timeout` for the writer to send, and
  // the receiver to acknowledge, every transfer queued so far. Returns the
  // transfers still queued or being sent, 0 when all were acknowledged. It
  // waits only on the writer thread, never on a message the caller handles,
  // and ends early when the channel is no longer connected. It sleeps in short
  // steps instead of waiting on a condition variable: the main thread is not
  // allowed to block on one at quit.
  [[nodiscard]] std::size_t WaitUntilDrained(base::TimeDelta timeout);
  void Stop();

 private:
  friend class base::NoDestructor<NativeArtifactSocketClient>;

  NativeArtifactSocketClient();
  ~NativeArtifactSocketClient();

  [[nodiscard]] bool Transition(NativeArtifactChannelState from,
                                NativeArtifactChannelState to) noexcept;
  [[nodiscard]] int Connect() const;
  [[nodiscard]] bool Reconnect();
  void LoseChannel();
  void Run();
  void Report(std::uint64_t artifact_id, NativeArtifactReceiveStatus status);
  // Sends one transfer and reports it under the exactly-once rule above.
  [[nodiscard]] bool Send(int descriptor, const NativeArtifactTransfer& transfer);
  void ReportUnsent(const NativeArtifactTransfer& transfer, NativeArtifactReceiveStatus status);
  // The receiver abandons open streams with the connection that carried them.
  void LoseOpenStreams(NativeArtifactReceiveStatus status);
  void DisconnectPending(NativeArtifactReceiveStatus status);
  void JoinWriter();
  void FinishStop();

  base::Lock lock_;
  base::ConditionVariable wakeup_{&lock_};
  // The writer holds a transfer it has not finished: set when it takes one off
  // the queue, cleared when it comes back for the next.
  bool sending_ GUARDED_BY(lock_) = false;
  std::deque<std::unique_ptr<NativeArtifactTransfer>> queue_ GUARDED_BY(lock_);
  // Writer thread only: streams the receiver opened on this connection.
  std::set<std::uint64_t> open_streams_;
  // The writer replaces it on reconnect and Stop() shuts it down, both under
  // lock_, so Stop() never touches a descriptor the writer already closed.
  int socket_descriptor_ GUARDED_BY(lock_) = -1;
  base::Thread writer_thread_{"REB artifact writer"};
  // Written before the writer starts and cleared after it is joined.
  scoped_refptr<base::SequencedTaskRunner> browser_task_runner_;
  NativeArtifactCompletion completion_ = nullptr;
  NativeArtifactChannelLost channel_lost_ = nullptr;
  std::string socket_path_;
  base::FilePath token_path_;
  std::uint64_t session_id_ = 0;
  // Transitions that order against the descriptor happen under lock_; the
  // atomic lets admission read it without the lock.
  std::atomic<NativeArtifactChannelState> state_{NativeArtifactChannelState::kIdle};
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_ARTIFACT_SOCKET_CLIENT_H_
