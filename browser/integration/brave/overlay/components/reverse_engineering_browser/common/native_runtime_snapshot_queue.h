// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.
#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_RUNTIME_SNAPSHOT_QUEUE_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_RUNTIME_SNAPSHOT_QUEUE_H_

#include <array>
#include <cstddef>
#include <optional>
#include <utility>

namespace reb {
// Runtime buffer snapshots one renderer process keeps in one configuration,
// and the browser keeps in one session across every renderer. A script's
// repeats of one content share the first, so these bound distinct contents.
inline constexpr std::size_t kRuntimeTypedArrayMaxSnapshots = 64;
inline constexpr std::size_t kRuntimeTypedArraySessionSnapshots = 1024;

// Owns at most kMaxEntries payloads until the next native task checkpoint,
// whatever their size: each holds its buffer and source for one task, and the renderer's
// artifact credit bounds what is copied out. Payloads own the original
// allocator identity and safe handles, never borrowed pointers. This bound is
// independent from the renderer's admitted-snapshot session cap.
template <typename Payload>
class NativeRuntimeSnapshotQueue final {
 public:
  static constexpr std::size_t kMaxEntries = 64;
  bool CanRetain() const noexcept { return count_ < kMaxEntries; }
  bool Push(Payload payload) {
    if (!CanRetain())
      return false;
    for (auto& entry : entries_) {
      if (!entry) {
        entry.emplace(std::move(payload));
        ++count_;
        return true;
      }
    }
    return false;
  }
  // Whether a payload that satisfies the predicate already waits.
  template <typename Predicate>
  bool Contains(Predicate predicate) const {
    for (const auto& entry : entries_) {
      if (entry && predicate(*entry))
        return true;
    }
    return false;
  }
  template <typename Visitor>
  void Drain(Visitor visitor) {
    DrainIf([](const Payload&) { return true; }, std::move(visitor));
  }
  // Hands over and frees only the payloads the predicate names, so one that can
  // no longer be read does not keep out one that can.
  template <typename Predicate, typename Visitor>
  void DrainIf(Predicate predicate, Visitor visitor) {
    for (auto& entry : entries_) {
      if (!entry || !predicate(*entry))
        continue;
      Payload payload = std::move(*entry);
      entry.reset();
      --count_;
      visitor(std::move(payload));
    }
  }
  std::size_t size() const noexcept { return count_; }

 private:
  std::array<std::optional<Payload>, kMaxEntries> entries_{};
  std::size_t count_ = 0;
};
}  // namespace reb
#endif
