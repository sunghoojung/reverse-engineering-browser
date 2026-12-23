// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_HELD_RECORDS_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_HELD_RECORDS_H_

#include <algorithm>
#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>

#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"

namespace reb {

// Records that a full ring refused and whose loss its drop count does not
// explain: a reason that is given once, and the omitted count of a Wasm sample
// window. Each keeps the thread, frame and time it was made with, because that
// thread can be gone when the ring has room again. Any thread may hold and
// write, and none waits or allocates. A constinit instance needs no memory
// until a ring is full.
class NativeHeldRecords final {
 public:
  // One thread alone can hold a reason for each of 256 JavaScript dispatch
  // sites.
  static constexpr std::size_t kSlots = 1024;
  static constexpr std::size_t kMaxPayload = 64;

  enum class Left : std::uint8_t {
    kNone,
    kRefused,  // The ring took no more.
    kBusy,     // Another thread is putting one in or writing one.
  };

  [[nodiscard]] bool Any() const noexcept { return held_.load(std::memory_order_acquire) != 0; }

  // Keeps the category, type, times, identities and payload of `event`, which
  // has no other field set. False when every slot is taken or the payload does
  // not fit.
  [[nodiscard]] bool Hold(const NativeProbeEvent& event, const std::uint64_t generation) noexcept {
    if (event.header.payload_size > kMaxPayload) {
      return false;
    }
    for (std::size_t slot = 0; slot < kSlots; ++slot) {
      State state = State::kFree;
      if (!states_[slot].compare_exchange_strong(state, State::kBusy, std::memory_order_acquire,
                                                 std::memory_order_relaxed)) {
        continue;
      }
      Record& record = records_[slot];
      record.generation = generation;
      record.monotonic_time_ns = event.header.monotonic_time_ns;
      record.session_id = event.header.session_id;
      record.frame_id = event.header.frame_id;
      record.process_id = event.header.process_id;
      record.thread_id = event.header.thread_id;
      record.category = event.header.category;
      record.type = event.header.type;
      record.payload_size = event.header.payload_size;
      std::copy_n(event.inline_payload.begin(), record.payload_size, record.payload.begin());
      held_.fetch_add(1, std::memory_order_relaxed);
      states_[slot].store(State::kHeld, std::memory_order_release);
      return true;
    }
    return false;
  }

  // Hands each record of `generation` to `emit`, which numbers it and returns
  // whether the ring took it, until one is refused. Records of an earlier
  // configuration are forgotten.
  template <class Emit>
  Left Write(const std::uint64_t generation, Emit&& emit) noexcept {
    for (std::size_t slot = 0; slot < kSlots && Any(); ++slot) {
      State state = State::kHeld;
      if (!states_[slot].compare_exchange_strong(state, State::kBusy, std::memory_order_acquire,
                                                 std::memory_order_relaxed)) {
        continue;
      }
      const Record& record = records_[slot];
      const bool later = record.generation > generation;
      const bool refused = record.generation == generation && !emit(EventOf(record));
      if (later || refused) {
        states_[slot].store(State::kHeld, std::memory_order_release);
        if (refused) {
          return Left::kRefused;
        }
        continue;
      }
      states_[slot].store(State::kFree, std::memory_order_release);
      held_.fetch_sub(1, std::memory_order_release);
    }
    return Any() ? Left::kBusy : Left::kNone;
  }

 private:
  enum class State : std::uint8_t { kFree, kBusy, kHeld };
  // All zero, so the whole table is.
  struct Record final {
    std::uint64_t generation = 0;
    std::uint64_t monotonic_time_ns = 0;
    std::uint64_t session_id = 0;
    std::uint64_t frame_id = 0;
    std::uint32_t process_id = 0;
    std::uint32_t thread_id = 0;
    NativeProbeCategory category = NativeProbeCategory::kUnknown;
    NativeProbeType type = NativeProbeType::kUnknown;
    std::uint32_t payload_size = 0;
    std::array<std::byte, kMaxPayload> payload{};
  };

  [[nodiscard]] static NativeProbeEvent EventOf(const Record& record) noexcept {
    NativeProbeEvent event;
    event.header.category = record.category;
    event.header.type = record.type;
    event.header.monotonic_time_ns = record.monotonic_time_ns;
    event.header.session_id = record.session_id;
    event.header.process_id = record.process_id;
    event.header.thread_id = record.thread_id;
    event.header.frame_id = record.frame_id;
    event.header.payload_size = record.payload_size;
    std::copy_n(record.payload.begin(), record.payload_size, event.inline_payload.begin());
    return event;
  }

  // The records that are held or on their way in or out.
  std::atomic<std::uint32_t> held_{0};
  // Whoever moves a slot to kBusy owns its record until it stores another state.
  std::array<std::atomic<State>, kSlots> states_{};
  std::array<Record, kSlots> records_{};
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_HELD_RECORDS_H_
