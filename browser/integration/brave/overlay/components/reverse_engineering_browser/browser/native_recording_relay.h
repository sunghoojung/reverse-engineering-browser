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
#include "base/memory/scoped_refptr.h"
#include "base/synchronization/lock.h"
#include "base/task/sequenced_task_runner.h"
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
// the browser, a renderer or Mojo, so that wait always ends. Releasing rings
// waits for nothing: the recorder sends no reply to it.
//
// What goes wrong between the browser and the recorder is counted here and
// written, after each failure, to `<recorder socket>.browser-status`. The
// recorder cannot know of a request it never received, so this file is the
// second path by which the verdict learns that a renderer got no ring. The
// write is made by a task that may block, never by the thread that failed.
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
    std::uint64_t announces = 0;
    // A page process the recorder was not told of, or refused to list.
    std::uint64_t announces_failed = 0;
    // A release that could not be sent at once. Not an incompleteness of its own:
    // a ring a thread claimed is sealed from the ring itself.
    std::uint64_t releases_failed = 0;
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

  // Tells the recorder the browser is about to configure page process `owner`
  // (its own name for it) before that process can run a script, so the recorder
  // lists it and a process that is never granted a ring is named. `process_id`
  // is the operating system's, or 0 while it has none. False when the recorder
  // did not list it: counted, and written to the status file.
  [[nodiscard]] bool AnnounceProcess(std::uint64_t owner, std::uint32_t process_id);
  // Rings for the page process `owner` (the browser's own name for it), or an
  // empty grant whose status says why not. The first call connects.
  [[nodiscard]] Grant GrantRings(std::uint64_t owner,
                                 std::uint32_t main_rings,
                                 std::uint32_t worker_rings);
  // `owner` ended: the recorder removes the rings no thread claimed. Rings a
  // thread claimed are sealed by the recorder from the ring itself. Sent without
  // waiting for anything, and a connection that cannot take it now is left as it
  // is: other renderers' requests go over it too. `unused` says that the browser
  // put no page in the process, so rings nobody claimed are no loss.
  void ReleaseRings(std::uint64_t owner, bool unused);

  [[nodiscard]] Counters counters() const;

 private:
  NativeRecordingRelay();
  ~NativeRecordingRelay();

  [[nodiscard]] bool EnsureConnectedLocked() EXCLUSIVE_LOCKS_REQUIRED(lock_);
  void CloseLocked() EXCLUSIVE_LOCKS_REQUIRED(lock_);
  enum class SendResult { kSent, kWouldBlock, kBroken };
  // `wait` false sends without blocking: a full socket is `kWouldBlock` and the
  // request is not sent at all, not partly.
  [[nodiscard]] SendResult SendRequestLocked(const recording::RecorderRequest& request, bool wait)
      EXCLUSIVE_LOCKS_REQUIRED(lock_);
  // An exchange with the recorder that did not come out whole: the stream is out
  // of step, so it is closed and no attempt is made for a while.
  void BreakConnectionLocked() EXCLUSIVE_LOCKS_REQUIRED(lock_);
  // Writes the counters of what failed to the status file, on a task that may
  // block. Called after every increase of one of them.
  void PublishStatusLocked() EXCLUSIVE_LOCKS_REQUIRED(lock_);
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
  // Where the counters go, and the one sequence they go through, so that an
  // older count never overwrites a newer one.
  base::FilePath status_path_ GUARDED_BY(lock_);
  scoped_refptr<base::SequencedTaskRunner> status_runner_ GUARDED_BY(lock_);
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_RECORDING_RELAY_H_
