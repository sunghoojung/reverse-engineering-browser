// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_CONSOLE_TURN_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_CONSOLE_TURN_H_

#include <atomic>
#include <cstdint>

namespace reb {

// Whether a page command has begun. A page whose script keeps its thread does
// not hear that the command it was sent is not wanted any more, so the browser
// and the page's renderer share one word per command instead: whoever moves it
// away from `kWaiting` has decided, and the other side sees that it lost. There
// is no third outcome and no time in it, so a command waits for a busy page for
// as long as the page is busy, and one that was withdrawn never runs.
//
// The browser makes the word, in shared memory that starts as zeros. The
// renderer is not trusted with it: a value that is not `kWaiting` reads as
// begun, and nothing but the words of an answer hangs on it.
enum class NativeConsoleTurn : std::uint32_t {
  kWaiting = 0,
  // The renderer took it: the command runs, once.
  kBegun = 1,
  // The browser took it back: the command never runs.
  kWithdrawn = 2,
};

using NativeConsoleTurnWord = std::atomic<std::uint32_t>;
// Two processes meet in it, so it can hold no lock of either.
static_assert(NativeConsoleTurnWord::is_always_lock_free);
static_assert(sizeof(NativeConsoleTurnWord) == sizeof(std::uint32_t));

// The order is what a Stop relies on: a browser that finds the command begun
// also finds everything the renderer did before it began, such as naming the
// execution that the Stop ends.
[[nodiscard]] inline bool MoveNativeConsoleTurn(NativeConsoleTurnWord& word,
                                                NativeConsoleTurn to) noexcept {
  auto waiting = static_cast<std::uint32_t>(NativeConsoleTurn::kWaiting);
  return word.compare_exchange_strong(waiting, static_cast<std::uint32_t>(to),
                                      std::memory_order_acq_rel, std::memory_order_acquire);
}

// The renderer, before anything of the command runs. False: nothing may run.
[[nodiscard]] inline bool BeginNativeConsoleTurn(NativeConsoleTurnWord& word) noexcept {
  return MoveNativeConsoleTurn(word, NativeConsoleTurn::kBegun);
}

// Whether either side took it. For a browser that did not withdraw it, that is
// whether the command began.
[[nodiscard]] inline bool IsNativeConsoleTurnTaken(const NativeConsoleTurnWord& word) noexcept {
  return word.load(std::memory_order_acquire) !=
         static_cast<std::uint32_t>(NativeConsoleTurn::kWaiting);
}

// The browser. True: the command has not begun, and never will.
[[nodiscard]] inline bool WithdrawNativeConsoleTurn(NativeConsoleTurnWord& word) noexcept {
  return MoveNativeConsoleTurn(word, NativeConsoleTurn::kWithdrawn);
}

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_CONSOLE_TURN_H_
