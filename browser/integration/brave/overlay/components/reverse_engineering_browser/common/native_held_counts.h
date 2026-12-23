// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_HELD_COUNTS_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_HELD_COUNTS_H_

#include <array>
#include <cstdint>
#include <string_view>
#include <utility>

#if __has_include("brave/components/reverse_engineering_browser/common/native_probe_event.h")
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"
#else
#include "native_probe_event.h"
#endif

namespace reb {

// What a page process keeps back until a later record of its own writes it
// (protocol/native-stream-end-v1.md, The last counts). Each is one bit of the
// queue header's `held` word, so the browser knows what goes with a process.
enum class NativeHeld : std::uint8_t {
  // Cookie reads since the last record of their key.
  kCookieReads,
  // Executions a Wasm window omitted, and dispatch samples over their budget.
  kSteps,
  // Reasons a full ring refused.
  kReasons,
};

[[nodiscard]] constexpr std::uint64_t NativeHeldBit(const NativeHeld held) noexcept {
  return std::uint64_t{1} << static_cast<unsigned>(held);
}

// The gap that says a page process ended with something held. A reason can be of
// any category; most are of the VM.
struct NativeHeldLoss final {
  NativeHeld held;
  NativeProbeCategory category;
  std::string_view reason;
};
inline constexpr std::array<NativeHeldLoss, 3> kNativeHeldLosses{{
    {NativeHeld::kCookieReads, NativeProbeCategory::kNetwork,
     "native_script_cookie_reads_unwritten"},
    {NativeHeld::kSteps, NativeProbeCategory::kVm, "native_vm_step_counts_unwritten"},
    {NativeHeld::kReasons, NativeProbeCategory::kVm, "native_gap_reasons_unwritten"},
}};

// Runs `say` on every way out of a scope that changes what is held.
template <class Say>
class NativeSayHeldAfter final {
 public:
  explicit NativeSayHeldAfter(Say say) : say_(std::move(say)) {}
  NativeSayHeldAfter(const NativeSayHeldAfter&) = delete;
  NativeSayHeldAfter& operator=(const NativeSayHeldAfter&) = delete;
  ~NativeSayHeldAfter() { say_(); }

 private:
  const Say say_;
};
template <class Say>
NativeSayHeldAfter(Say) -> NativeSayHeldAfter<Say>;

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_HELD_COUNTS_H_
