// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.
#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_RUNTIME_SNAPSHOT_QUEUE_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_RUNTIME_SNAPSHOT_QUEUE_H_

#include <cstddef>
#include <cstdint>
#include <initializer_list>
#include <unordered_map>
#include <utility>
#include <vector>

#include "brave/components/reverse_engineering_browser/common/native_artifact_header.h"

namespace reb {

// What one pending payload keeps alive. Payloads that name the same identity
// share it, so it is charged once; 0 is an identity no other payload shares.
struct NativeRuntimeSnapshotCharge final {
  std::uintptr_t buffer = 0;
  std::size_t buffer_bytes = 0;
  std::uint64_t source = 0;
  std::size_t source_bytes = 0;
};

// The key under which Contains finds a payload of these identifying values.
inline std::uint64_t NativeRuntimeSnapshotMatchHash(
    const std::initializer_list<std::uint64_t> values) noexcept {
  std::uint64_t hash = 1469598103934665603ULL;
  for (const std::uint64_t value : values) {
    hash = (hash ^ value) * 1099511628211ULL;
    hash ^= hash >> 29U;
  }
  return hash;
}

// Owns payloads until the next native task checkpoint, however many, bounded
// by the bytes they keep alive. Payloads own the original allocator identity
// and safe handles, never borrowed pointers.
template <typename Payload>
class NativeRuntimeSnapshotQueue final {
 public:
  // A task that never ends must not keep every buffer it makes alive. The
  // bound is the renderer's artifact credit: what the checkpoint copies out of
  // distinct buffers and sources is charged there, so holding more could only
  // end in refused copies.
  static constexpr std::size_t kMaxRetainedBytes =
      static_cast<std::size_t>(kNativeRendererArtifactCreditBytes);
  // Covers one payload's handles, the objects they keep alive besides the
  // bytes, and the bookkeeping here, so a flood of tiny buffers is bounded.
  static constexpr std::size_t kEntryChargeBytes = 1024;

  // Like the artifact credit, an empty queue holds one payload of any size.
  // The bound then applies to what comes after it.
  bool CanRetain(const NativeRuntimeSnapshotCharge& charge) const noexcept {
    if (entries_.empty())
      return true;
    const std::size_t added = kEntryChargeBytes +
                              Added(buffers_, charge.buffer, charge.buffer_bytes) +
                              Added(sources_, charge.source, charge.source_bytes);
    const std::size_t limit = kMaxRetainedBytes + oversize_;
    return retained_bytes_ <= limit && added <= limit - retained_bytes_;
  }
  bool Push(Payload payload,
            const NativeRuntimeSnapshotCharge& charge,
            const std::uint64_t match_hash = 0) {
    if (!CanRetain(charge))
      return false;
    const bool first = entries_.empty();
    latest_[match_hash] = entries_.size();
    entries_.push_back(Entry{std::move(payload), charge, match_hash});
    Hold(charge);
    if (first && retained_bytes_ > kMaxRetainedBytes)
      oversize_ = retained_bytes_;
    refused_ = 0;
    return true;
  }
  // Whether the newest payload pushed under this hash satisfies the predicate.
  // One lookup: an older payload under the same hash is not examined, so a
  // caller may at worst keep two that match.
  template <typename Predicate>
  bool Contains(const std::uint64_t match_hash, Predicate predicate) const {
    const auto found = latest_.find(match_hash);
    return found != latest_.end() && predicate(entries_[found->second].payload);
  }
  // Called once per refusal. True when the caller should look for payloads to
  // drop: at the first refusal after a push, then once per size() refusals, so
  // that walk costs a constant amount per refusal.
  bool TakeReclaimTurn() noexcept {
    if (refused_ != 0 && refused_ < entries_.size()) {
      ++refused_;
      return false;
    }
    refused_ = 1;
    return true;
  }
  // Hands over every payload in push order and frees the queue's own memory.
  template <typename Visitor>
  void Drain(Visitor visitor) {
    std::vector<Entry> taken = std::move(entries_);
    Reset();
    for (Entry& entry : taken)
      visitor(std::move(entry.payload));
  }
  // Hands over and frees only the payloads the predicate names, so one that can
  // no longer be read does not keep out one that can.
  template <typename Predicate, typename Visitor>
  void DrainIf(Predicate predicate, Visitor visitor) {
    std::vector<Entry> all = std::move(entries_);
    const std::size_t oversize = oversize_;
    Reset();
    std::vector<Entry> dropped;
    for (Entry& entry : all) {
      if (predicate(std::as_const(entry.payload))) {
        dropped.push_back(std::move(entry));
        continue;
      }
      latest_[entry.match_hash] = entries_.size();
      Hold(entry.charge);
      entries_.push_back(std::move(entry));
    }
    if (!entries_.empty())
      oversize_ = oversize;
    for (Entry& entry : dropped)
      visitor(std::move(entry.payload));
  }
  std::size_t size() const noexcept { return entries_.size(); }
  std::size_t retained_bytes() const noexcept { return retained_bytes_; }

 private:
  struct Entry final {
    Payload payload;
    NativeRuntimeSnapshotCharge charge;
    std::uint64_t match_hash;
  };
  // The bytes held under each shared identity. A queue only ever releases
  // everything or rebuilds, so no holder is counted down.
  template <typename Key>
  using Holders = std::unordered_map<Key, std::size_t>;

  template <typename Key>
  static std::size_t Added(const Holders<Key>& holders,
                           const Key key,
                           const std::size_t bytes) noexcept {
    if (key == 0)
      return bytes;
    const auto found = holders.find(key);
    if (found == holders.end())
      return bytes;
    return bytes > found->second ? bytes - found->second : 0;
  }
  template <typename Key>
  void Hold(Holders<Key>& holders, const Key key, const std::size_t bytes) {
    retained_bytes_ += Added(holders, key, bytes);
    if (key != 0) {
      std::size_t& held = holders[key];
      if (bytes > held)
        held = bytes;
    }
  }
  void Hold(const NativeRuntimeSnapshotCharge& charge) {
    retained_bytes_ += kEntryChargeBytes;
    Hold(buffers_, charge.buffer, charge.buffer_bytes);
    Hold(sources_, charge.source, charge.source_bytes);
  }
  // Assigning new containers frees the old ones' memory, which clear() keeps.
  void Reset() noexcept {
    entries_ = std::vector<Entry>();
    latest_ = std::unordered_map<std::uint64_t, std::size_t>();
    buffers_ = Holders<std::uintptr_t>();
    sources_ = Holders<std::uint64_t>();
    retained_bytes_ = 0;
    oversize_ = 0;
    refused_ = 0;
  }

  std::vector<Entry> entries_;
  std::unordered_map<std::uint64_t, std::size_t> latest_;
  Holders<std::uintptr_t> buffers_;
  Holders<std::uint64_t> sources_;
  std::size_t retained_bytes_ = 0;
  std::size_t oversize_ = 0;
  std::size_t refused_ = 0;
};
}  // namespace reb
#endif
