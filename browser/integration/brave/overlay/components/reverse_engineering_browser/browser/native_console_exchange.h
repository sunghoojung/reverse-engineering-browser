// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_CONSOLE_EXCHANGE_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_CONSOLE_EXCHANGE_H_

#include <cstdint>
#include <memory>
#include <string>

#include "base/functional/callback.h"
#include "base/memory/shared_memory_mapping.h"
#include "base/memory/unsafe_shared_memory_region.h"
#include "base/synchronization/lock.h"
#include "base/synchronization/waitable_event.h"
#include "base/thread_annotations.h"
#include "base/time/time.h"
#include "brave/components/reverse_engineering_browser/common/native_console_protocol.h"

namespace reb {

// What one Console request has while it is answered. The thread on the owner's
// socket and the browser's UI thread share it.

struct NativeConsoleAnswer final {
  NativeConsoleStatus status = NativeConsoleStatus::kOk;
  NativeConsoleType type = NativeConsoleType::kUndefined;
  std::uint16_t flags = 0;
  std::uint32_t item_count = 0;
  std::string payload = {};
};

// One request's answer: given once on the UI thread, read by the socket thread
// once WaitFor() says that it is there. Finish() is the only way to write it,
// so what the socket thread reads never changes under it. The first answer is
// the answer. One the browser gave for a page that was late stays, and the
// page's own goes nowhere.
class NativeConsoleReply final {
 public:
  explicit NativeConsoleReply(std::uint64_t request_id);
  NativeConsoleReply(const NativeConsoleReply&) = delete;
  NativeConsoleReply& operator=(const NativeConsoleReply&) = delete;
  ~NativeConsoleReply();

  // UI thread.
  bool finished() const { return finished_; }
  // The record format names a payload with 32 bits, and that is the only size
  // an answer is ever refused for.
  void Finish(NativeConsoleAnswer answer);
  void Fail(NativeConsoleStatus status, const char* message);
  // Runs before the owner can read the answer, whatever the answer is.
  void BeforeAnswer(base::OnceClosure closure);

  // Socket thread. The answer is there to read once this says so.
  bool WaitFor(base::TimeDelta time) { return ready_.TimedWait(time); }
  // The whole answer. However large, it fails only when it stops moving.
  [[nodiscard]] bool WriteTo(int socket) const;

 private:
  NativeConsoleResponse header_;
  std::string payload_;
  base::OnceClosure before_answer_;
  bool finished_ = false;
  base::WaitableEvent ready_{base::WaitableEvent::ResetPolicy::MANUAL,
                             base::WaitableEvent::InitialState::NOT_SIGNALED};
};

// The browser's end of a page command's turn (common/native_console_turn.h).
// Both threads ask it, so a Stop ends a command that has not begun without
// waiting for either the page or the UI thread.
class NativeConsoleCommandTurn final {
 public:
  // Null when there is no shared memory to be had. Such a command could not be
  // taken back from a busy page, so it is refused.
  static std::shared_ptr<NativeConsoleCommandTurn> Create();

  NativeConsoleCommandTurn(base::UnsafeSharedMemoryRegion region,
                           base::WritableSharedMemoryMapping mapping);
  NativeConsoleCommandTurn(const NativeConsoleCommandTurn&) = delete;
  NativeConsoleCommandTurn& operator=(const NativeConsoleCommandTurn&) = delete;
  ~NativeConsoleCommandTurn();

  // The word, for the page's renderer.
  base::UnsafeSharedMemoryRegion Share() const;
  // For a command that the browser answers without the page. False once it was
  // withdrawn: then nothing of it may happen.
  [[nodiscard]] bool Begin();
  // True once, for whoever took the command back: it has not begun, never will,
  // and the owner's answer is the caller's to give.
  bool Withdraw();
  // Whether somebody did, so that nobody else answers.
  bool withdrawn() const;
  // Whether the page has begun with the command.
  bool begun() const;

 private:
  const base::UnsafeSharedMemoryRegion region_;
  mutable base::Lock lock_;
  base::WritableSharedMemoryMapping mapping_ GUARDED_BY(lock_);
  bool withdrawn_ GUARDED_BY(lock_) = false;
};

// The last evaluation that a page began with, for what is told of a page
// afterwards. One that its page was handed counts from when it begins, which it
// may never do. UI thread.
class NativeConsoleLastEvaluation final {
 public:
  NativeConsoleLastEvaluation();
  NativeConsoleLastEvaluation(const NativeConsoleLastEvaluation&) = delete;
  NativeConsoleLastEvaluation& operator=(const NativeConsoleLastEvaluation&) = delete;
  ~NativeConsoleLastEvaluation();

  void HandedOver(std::uint64_t request_id, std::shared_ptr<NativeConsoleCommandTurn> turn);
  // 0 while no page has begun with one.
  std::uint64_t request_id();

 private:
  std::uint64_t begun_ = 0;
  std::uint64_t handed_over_ = 0;
  std::shared_ptr<NativeConsoleCommandTurn> turn_;
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_CONSOLE_EXCHANGE_H_
