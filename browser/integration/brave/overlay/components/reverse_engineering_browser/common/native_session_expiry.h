// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_SESSION_EXPIRY_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_SESSION_EXPIRY_H_

#include <cstdint>
#include <optional>

namespace reb {

// A session's deadline is also its end: the broker stops reading shortly after
// it, and the browser keeps running, so the browser ends every stream itself
// when the time is over (reason session_expired) and the broker can wait for
// those records (protocol/capture-completeness-v1.md, "How the broker ends a
// connected session"). Deadlines this far away are the "no deadline" value
// (the launcher's longest session is far below it) and get no timer.
inline constexpr std::uint64_t kNativeLongestExpiryTimerNs =
    10ULL * 365 * 24 * 3600 * 1'000'000'000;

// How long to wait before ending the session, or nothing when no timer is
// wanted: a deadline already past (StartSession refuses it) or too far off to
// be one.
[[nodiscard]] inline std::optional<std::uint64_t> NativeSessionExpiryDelayNs(
    const std::uint64_t now_ns,
    const std::uint64_t expires_at_ns) noexcept {
  if (expires_at_ns <= now_ns || expires_at_ns - now_ns > kNativeLongestExpiryTimerNs) {
    return std::nullopt;
  }
  return expires_at_ns - now_ns;
}

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_SESSION_EXPIRY_H_
