// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_RECORDING_RELAY_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_RECORDING_RELAY_H_

#include <cstdint>
#include <string>
#include <vector>

#include "base/files/file.h"
#include "base/files/file_path.h"
#include "base/files/scoped_file.h"
#include "base/synchronization/lock.h"
#include "base/thread_annotations.h"
#include "base/time/time.h"
#include "brave/components/reverse_engineering_browser/common/native_recording_protocol.h"

namespace reb {

// The browser process's link to the recorder service
// (services/recorder/README.md, protocol/native-recording-stream-v1.md). It
// asks the recorder for ring files for a page process and hands the
// descriptors to the NativeProbeHost that sends them to that renderer before
// the renderer runs page script. It copies no recorded word: the renderer
// writes into the ring and the recorder drains it, so a browser that dies
// loses nothing.
//
// A page thread never waits on this class. The one waiting caller is the
// browser thread that configures a new renderer, and it waits for the
// recorder's reply for at most `kReplyTimeoutMs`. The recorder never waits for
// the browser, a renderer or Mojo, so that wait always ends.
class NativeRecordingRelay final {
 public:
  struct Grant final {
    std::vector<base::File> rings;
    recording::RecorderStatus status = recording::RecorderStatus::kIoError;
    // The rings asked for, to say how many were missing.
    std::uint32_t requested = 0;
  };

  struct Counters final {
    std::uint64_t grants = 0;
    std::uint64_t rings_granted = 0;
    // A request the recorder could not answer in full or at all.
    std::uint64_t grants_short = 0;
    std::uint64_t grants_failed = 0;
  };

  static NativeRecordingRelay& Get();

  NativeRecordingRelay(const NativeRecordingRelay&) = delete;
  NativeRecordingRelay& operator=(const NativeRecordingRelay&) = delete;

  // Reads --reb-recorder-socket and --reb-broker-token-file for the session. A
  // session that did not start with a recorder has no relay, and the browser
  // then starts no complete recording. UI thread.
  bool StartSession(std::uint64_t session_id);
  void StopSession();
  [[nodiscard]] bool active() const;

  // Rings for the page process `owner` (the browser's own name for it), or an
  // empty grant whose status says why not. The first call connects.
  [[nodiscard]] Grant GrantRings(std::uint64_t owner,
                                 std::uint32_t main_rings,
                                 std::uint32_t worker_rings);
  // `owner` ended: the recorder removes the rings no thread claimed. Rings a
  // thread claimed are sealed by the recorder from the ring itself.
  void ReleaseRings(std::uint64_t owner);

  [[nodiscard]] Counters counters() const;

 private:
  NativeRecordingRelay() = default;

  [[nodiscard]] bool EnsureConnectedLocked() EXCLUSIVE_LOCKS_REQUIRED(lock_);
  void CloseLocked() EXCLUSIVE_LOCKS_REQUIRED(lock_);
  [[nodiscard]] bool SendRequestLocked(const recording::RecorderRequest& request)
      EXCLUSIVE_LOCKS_REQUIRED(lock_);
  [[nodiscard]] bool ReceiveReplyLocked(recording::RecorderReply& reply,
                                        std::vector<base::ScopedFD>& descriptors,
                                        int timeout_ms) EXCLUSIVE_LOCKS_REQUIRED(lock_);

  mutable base::Lock lock_;
  bool active_ GUARDED_BY(lock_) = false;
  std::string socket_path_ GUARDED_BY(lock_);
  base::FilePath token_path_ GUARDED_BY(lock_);
  std::uint64_t session_id_ GUARDED_BY(lock_) = 0;
  int descriptor_ GUARDED_BY(lock_) = -1;
  // After a request the recorder did not answer, the browser thread does not
  // wait for it again until this time, so a stalled recorder costs one wait.
  base::TimeTicks no_attempt_before_ GUARDED_BY(lock_);
  Counters counters_ GUARDED_BY(lock_);
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_RECORDING_RELAY_H_
