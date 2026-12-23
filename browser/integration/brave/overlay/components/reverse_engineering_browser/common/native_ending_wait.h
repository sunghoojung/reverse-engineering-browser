// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_ENDING_WAIT_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_ENDING_WAIT_H_

#include <algorithm>
#include <cstdint>

namespace reb {

// How long the browser's main thread waits for page processes that are about to
// end and still hold counts (protocol/native-stream-end-v1.md, The last counts).
// One that answers needs a millisecond, or 12 when it counts steps. The bound is
// for one that does not, and the bound of a second is for a row of them, which a
// window full of tabs or a quit ends one after the other.
inline constexpr std::uint64_t kNativeEndingProcessWaitNs = 100'000'000;
inline constexpr std::uint64_t kNativeEndingWaitPerSecondNs = 250'000'000;

class NativeEndingWait final {
 public:
  // What a wait that begins now may take.
  [[nodiscard]] std::uint64_t Allowed(const std::uint64_t now_ns) noexcept {
    if (now_ns - second_began_ns_ >= 1'000'000'000) {
      second_began_ns_ = now_ns;
      spent_ns_ = 0;
    }
    return std::min(
        kNativeEndingProcessWaitNs,
        kNativeEndingWaitPerSecondNs - std::min(kNativeEndingWaitPerSecondNs, spent_ns_));
  }
  void Spend(const std::uint64_t waited_ns) noexcept { spent_ns_ += waited_ns; }

 private:
  std::uint64_t second_began_ns_ = 0;
  std::uint64_t spent_ns_ = 0;
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_ENDING_WAIT_H_
