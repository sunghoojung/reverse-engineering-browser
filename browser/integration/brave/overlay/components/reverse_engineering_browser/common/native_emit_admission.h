// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_EMIT_ADMISSION_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_EMIT_ADMISSION_H_

#include <cstddef>
#include <cstdint>
#include <map>

#include "base/synchronization/lock.h"
#include "base/thread_annotations.h"

#if __has_include("brave/components/reverse_engineering_browser/common/native_probe_event.h")
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"
#else
#include "native_probe_event.h"
#endif

namespace reb {

// What the session does with a record it is asked to emit.
enum class NativeEmitAdmission : std::uint8_t {
  // Pass it to the broker.
  kForward,
  // Of this session and turned away: it took a sequence number, so its stream
  // counts it (NativeRefusalLedger) instead of letting the number look lost.
  kRefused,
  // Of another session, which no stream of this one accounts for.
  kOtherSession,
};

// A stream end is accounting for what the session recorded, not an
// observation: like the broker, neither the category mask nor the expiry
// applies to it, so a stream that ends after the session's deadline still says
// so. Every other record needs its category in the mask and a time before the
// deadline.
[[nodiscard]] inline NativeEmitAdmission AdmitNativeEvent(const NativeProbeEvent& event,
                                                          const bool this_session,
                                                          const std::uint64_t category_mask,
                                                          const bool expired) noexcept {
  if (!this_session) {
    return NativeEmitAdmission::kOtherSession;
  }
  if (event.header.type == NativeProbeType::kCaptureStreamEnd) {
    return NativeEmitAdmission::kForward;
  }
  const std::uint64_t category_bit = NativeProbeCategoryMask(event.header.category);
  if (category_bit != 0 && (category_mask & category_bit) != 0 && !expired) {
    return NativeEmitAdmission::kForward;
  }
  return NativeEmitAdmission::kRefused;
}

// The records the session turned away, by the stream (process id) they belong
// to, until that stream's end record reports them. Bounded: past
// kMaxStreams the newest stream is forgotten, and its refusals show to a
// reader as numbers no record accounts for.
class NativeRefusalLedger final {
 public:
  static constexpr std::size_t kMaxStreams = 4096;

  NativeRefusalLedger();
  ~NativeRefusalLedger();

  void Add(const std::uint32_t process_id) noexcept {
    base::AutoLock lock(lock_);
    const auto found = counts_.find(process_id);
    if (found != counts_.end()) {
      ++found->second;
    } else if (counts_.size() < kMaxStreams) {
      counts_.emplace(process_id, 1);
    }
  }

  // Returns and forgets the count, so a stream's refusals are reported once.
  [[nodiscard]] std::uint64_t Take(const std::uint32_t process_id) noexcept {
    base::AutoLock lock(lock_);
    const auto found = counts_.find(process_id);
    if (found == counts_.end()) {
      return 0;
    }
    const std::uint64_t count = found->second;
    counts_.erase(found);
    return count;
  }

  // The count without forgetting it, for a stream that ends more than once.
  [[nodiscard]] std::uint64_t Peek(const std::uint32_t process_id) const noexcept {
    base::AutoLock lock(lock_);
    const auto found = counts_.find(process_id);
    return found == counts_.end() ? 0 : found->second;
  }

  void Clear() noexcept {
    base::AutoLock lock(lock_);
    counts_.clear();
  }

 private:
  mutable base::Lock lock_;
  std::map<std::uint32_t, std::uint64_t> counts_ GUARDED_BY(lock_);
};

// Chromium refuses a complex class's constructor or destructor defined inside
// the class. This header is all there is of the ledger, so they are here.
inline NativeRefusalLedger::NativeRefusalLedger() = default;
inline NativeRefusalLedger::~NativeRefusalLedger() = default;

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_EMIT_ADMISSION_H_
