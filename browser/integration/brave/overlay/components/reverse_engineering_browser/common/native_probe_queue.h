// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_PROBE_QUEUE_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_PROBE_QUEUE_H_

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <limits>

#if __has_include("brave/components/reverse_engineering_browser/common/native_probe_event.h")
#include "brave/components/reverse_engineering_browser/common/native_network_scope.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"
#else
#include "native_network_scope.h"
#include "native_probe_event.h"
#endif

namespace reb {

inline constexpr std::uint32_t kNativeProbeQueueMagic = 0x52454251;
// Version 4 adds the memory-cache counter after the scheme counters. Version 5
// gives the enqueue position a closed bit: the browser ends a stream by setting
// it, and no producer claims a slot afterwards, and puts the stream's sequence
// numbers and their counts in the header's spare words. The size is unchanged.
inline constexpr std::uint16_t kNativeProbeQueueVersion = 5;
// More headroom for bursts that overflowed 1,024 slots; not a no-loss guarantee.
// A producer that stays ahead of the consumer can still drop.
inline constexpr std::size_t kNativeProbeQueueCapacity = 8192;

inline NativeProbeEvent MakeNativeProbeGapEvent(const NativeProbeEvent& reference,
                                                const std::uint64_t dropped) noexcept {
  NativeProbeEvent gap;
  gap.header.category = reference.header.category;
  gap.header.type = NativeProbeType::kGap;
  gap.header.sequence_number = reference.header.sequence_number;
  gap.header.monotonic_time_ns = reference.header.monotonic_time_ns;
  gap.header.session_id = reference.header.session_id;
  gap.header.process_id = reference.header.process_id;
  gap.header.thread_id = reference.header.thread_id;

  std::array<char, 20> reversed{};
  std::uint64_t remaining = dropped;
  std::size_t size = 0;
  do {
    reversed[size] = static_cast<char>('0' + remaining % 10);
    remaining /= 10;
    ++size;
  } while (remaining != 0);
  for (std::size_t index = 0; index < size; ++index) {
    gap.inline_payload[index] = static_cast<std::byte>(reversed[size - index - 1]);
  }
  gap.header.payload_size = static_cast<std::uint32_t>(size);
  return gap;
}

// A gap record represents the original dropped events, not one additional
// event. If another bounded queue rejects that record, preserve its weight.
inline std::uint64_t NativeProbeDropWeight(const NativeProbeEvent& event) noexcept {
  if (event.header.type != NativeProbeType::kGap || event.header.payload_size == 0 ||
      event.header.payload_size > 20) {
    return 1;
  }
  std::uint64_t count = 0;
  for (std::uint32_t index = 0; index < event.header.payload_size; ++index) {
    const auto digit = static_cast<unsigned char>(event.inline_payload[index]);
    if (digit < '0' || digit > '9' ||
        count > (std::numeric_limits<std::uint64_t>::max() - (digit - '0')) / 10) {
      return 1;
    }
    count = count * 10 + digit - '0';
  }
  return count == 0 ? 1 : count;
}

// The top bit of a sequence word: set when numbering ended. Numbers never
// reach it.
inline constexpr std::uint64_t kNativeSequenceRetiredBit = std::uint64_t{1} << 63;

// One word of sequence numbers: 0 before it begins, the next number to issue
// while it runs, that number with the retired bit once it ends.
[[nodiscard]] inline std::uint64_t NativeTakeSequences(std::atomic<std::uint64_t>& word,
                                                       const std::uint64_t amount) noexcept {
  std::uint64_t current = word.load(std::memory_order_relaxed);
  for (;;) {
    if (current == 0 || (current & kNativeSequenceRetiredBit) != 0 || amount == 0 ||
        amount >= kNativeSequenceRetiredBit - current) {
      return 0;
    }
    if (word.compare_exchange_weak(current, current + amount, std::memory_order_relaxed,
                                   std::memory_order_relaxed)) {
      return current;
    }
  }
}

[[nodiscard]] inline std::uint64_t NativeRetireSequences(
    std::atomic<std::uint64_t>& word) noexcept {
  return word.fetch_or(kNativeSequenceRetiredBit, std::memory_order_acq_rel) &
         ~kNativeSequenceRetiredBit;
}

// A bounded multi-producer, single-consumer queue stored directly in shared
// memory. Renderer probes can run on the render thread or worker threads, so a
// single-producer queue would introduce a data race. The browser process is the
// only consumer.
//
// Construct this object once in the browser process before sharing the mapped
// region. Both processes must map exactly sizeof(NativeProbeQueue) bytes.
class alignas(64) NativeProbeQueue final {
 public:
  NativeProbeQueue() noexcept;

  NativeProbeQueue(const NativeProbeQueue&) = delete;
  NativeProbeQueue& operator=(const NativeProbeQueue&) = delete;

  [[nodiscard]] bool IsValid() const noexcept {
    return magic_ == kNativeProbeQueueMagic && version_ == kNativeProbeQueueVersion &&
           record_size_ == sizeof(NativeProbeEvent) && capacity_ == kNativeProbeQueueCapacity;
  }

  [[nodiscard]] bool TryPush(const NativeProbeEvent& event,
                             const std::uint64_t dropped_weight = 1) noexcept {
    if (TryPushUncounted(event)) {
      return true;
    }
    IncrementDroppedCount(dropped_weight);
    // In sequence numbers, the unit the stream end record counts: one per
    // refused record that took a number, whatever weight it stands for.
    if (event.header.sequence_number != 0) {
      static_cast<void>(dropped_numbers_.fetch_add(1, std::memory_order_relaxed));
    }
    return false;
  }

  // Like TryPush, but a full queue counts no drop: the caller keeps the record
  // elsewhere and owns accounting for it. A closed queue refuses like a full
  // one.
  [[nodiscard]] bool TryPushUncounted(const NativeProbeEvent& event) noexcept {
    std::uint64_t position = 0;
    Slot* const slot = TryClaim(position);
    if (!slot) {
      return false;
    }
    slot->event = event;
    slot->sequence.store(position + 1, std::memory_order_release);
    return true;
  }

  [[nodiscard]] bool TryPop(NativeProbeEvent& event) noexcept {
    const std::uint64_t position = dequeue_position_.load(std::memory_order_relaxed);
    Slot& slot = slots_[static_cast<std::size_t>(position) & kIndexMask];
    const std::uint64_t sequence = slot.sequence.load(std::memory_order_acquire);
    const std::int64_t difference = static_cast<std::int64_t>(sequence - (position + 1));

    if (difference != 0) {
      return false;
    }

    event = slot.event;
    slot.sequence.store(position + kNativeProbeQueueCapacity, std::memory_order_release);
    dequeue_position_.store(position + 1, std::memory_order_relaxed);
    return true;
  }

  // Ends the stream, from the consumer. No producer takes a sequence number
  // (RetireSequences) or claims a slot afterwards: each later push is refused,
  // and counted as a drop, so what was claimed before Close() is exactly what
  // TryPopClosed() can reach. A producer that claimed a slot before it
  // publishes it as usual. Numbers first, so no number is taken for a record
  // that can no longer be claimed. Idempotent.
  void Close() noexcept {
    static_cast<void>(RetireSequences());
    static_cast<void>(enqueue_position_.fetch_or(kClosedBit, std::memory_order_acq_rel));
  }

  [[nodiscard]] bool IsClosed() const noexcept {
    return (enqueue_position_.load(std::memory_order_acquire) & kClosedBit) != 0;
  }

  // What TryPopClosed found at the head of a closed queue.
  enum class ClosedPop : std::uint8_t {
    // One published record was popped.
    kPopped,
    // The head slot was claimed by a producer that has not published it. It is
    // either about to (the producer was preempted between its claim and its
    // release store) or never will (the producer's process ended). The caller
    // decides how long to wait, then calls SkipUnpublished(); nothing here
    // waits, so no thread of this queue is held up.
    kUnpublished,
    // Every slot claimed before Close() was popped or skipped.
    kDone,
  };

  // Like TryPop on a closed queue, but it can tell a head slot that is not
  // published yet from the end of the stream, so records behind a slot whose
  // producer died are reachable. The live consumer keeps using TryPop, which
  // stops at an unpublished slot because on an open queue the slot may be
  // published a moment later.
  [[nodiscard]] ClosedPop TryPopClosed(NativeProbeEvent& event) noexcept {
    const std::uint64_t fence = enqueue_position_.load(std::memory_order_acquire);
    if ((fence & kClosedBit) == 0) {
      return ClosedPop::kDone;
    }
    const std::uint64_t position = dequeue_position_.load(std::memory_order_relaxed);
    if (position >= (fence & ~kClosedBit)) {
      return ClosedPop::kDone;
    }
    Slot& slot = slots_[static_cast<std::size_t>(position) & kIndexMask];
    if (slot.sequence.load(std::memory_order_acquire) != position + 1) {
      return ClosedPop::kUnpublished;
    }
    event = slot.event;
    slot.sequence.store(position + kNativeProbeQueueCapacity, std::memory_order_release);
    dequeue_position_.store(position + 1, std::memory_order_relaxed);
    return ClosedPop::kPopped;
  }

  // Gives up on the head slot TryPopClosed reported unpublished and moves past
  // it. The slot's sequence is left alone: a producer that later publishes it
  // writes a slot nobody reads, and the queue is not reused after it closes.
  void SkipUnpublished() noexcept {
    dequeue_position_.store(dequeue_position_.load(std::memory_order_relaxed) + 1,
                            std::memory_order_relaxed);
  }

  // Claims the next slot and never publishes it: what a producer that died
  // between its claim and its publish leaves behind. For tests.
  [[nodiscard]] bool ClaimWithoutPublishingForTesting() noexcept {
    std::uint64_t position = 0;
    return TryClaim(position) != nullptr;
  }

  // Returns true only for the producer that changes the queue from an
  // unannounced to an announced state. That producer should send one Mojo
  // wake-up. Every producer must release-publish its slot through this RMW,
  // including when a notification is already pending. A load-only fast path
  // would allow the consumer to clear the flag and miss that producer's slot.
  [[nodiscard]] bool MarkNotificationPending() noexcept {
    return !notification_pending_.exchange(true, std::memory_order_acq_rel);
  }

  void ClearNotificationPending() noexcept {
    // The acquire observes all announcements preceding this clear, so Empty()
    // sees their published slots. An announcement after the clear either owns
    // a new wake-up or follows the consumer's own continuation announcement.
    static_cast<void>(notification_pending_.exchange(false, std::memory_order_acq_rel));
  }

  [[nodiscard]] bool Empty() const noexcept {
    const std::uint64_t position = dequeue_position_.load(std::memory_order_relaxed);
    const Slot& slot = slots_[static_cast<std::size_t>(position) & kIndexMask];
    return slot.sequence.load(std::memory_order_acquire) != position + 1;
  }

  [[nodiscard]] std::uint64_t DroppedCount() const noexcept {
    return dropped_.load(std::memory_order_relaxed);
  }

  // Slots claimed so far and slots popped so far. A consumer that orders this
  // queue against records kept elsewhere reads EnqueuePosition() after a
  // producer's later handoff synchronizes with it: every slot that producer
  // claimed earlier lies below the value read, and each is popped, once
  // published, before DequeuePosition() passes it. Only the consumer may read
  // DequeuePosition().
  [[nodiscard]] std::uint64_t EnqueuePosition() const noexcept {
    return enqueue_position_.load(std::memory_order_relaxed) & ~kClosedBit;
  }

  [[nodiscard]] std::uint64_t DequeuePosition() const noexcept {
    return dequeue_position_.load(std::memory_order_relaxed);
  }

  // The stream's sequence numbers live here, in shared memory, because the
  // process that issues them can die and the browser must still know the last
  // one it issued. The producer calls BeginSequences once, then takes every
  // number with TakeSequences, from any thread; the browser reads FirstSequence
  // and NextSequence after Close() has retired the word, when no taker can move
  // it. A number is taken only for a record that is then offered to the
  // stream, so the numbers of one span are first to NextSequence() - 1 and
  // each is stored, counted below, or lost with the process.
  //
  // The words are written by a page process, so the browser treats every one
  // as a claim: it cannot make a stream read complete (a stream end record
  // that disagrees with what was stored reads incomplete), only incomplete.
  // first == 0 means no producer ever began.
  void BeginSequences(const std::uint64_t first) noexcept {
    if (first == 0) {
      return;
    }
    first_sequence_.store(first, std::memory_order_relaxed);
    // Only from "never begun": a word the browser already retired stays
    // retired, and the producer's takers get no number.
    std::uint64_t expected = 0;
    static_cast<void>(next_sequence_.compare_exchange_strong(
        expected, first, std::memory_order_release, std::memory_order_relaxed));
  }

  // Takes `amount` consecutive numbers and returns the first, or 0 when the
  // stream has not begun or is retired. Lock-free: a thread retries only when
  // another took a number between its read and its exchange.
  [[nodiscard]] std::uint64_t TakeSequences(const std::uint64_t amount) noexcept {
    return NativeTakeSequences(next_sequence_, amount);
  }

  // Ends numbering and returns the first number not issued, 0 if none began.
  // Idempotent: a later call returns the same value.
  [[nodiscard]] std::uint64_t RetireSequences() noexcept {
    return NativeRetireSequences(next_sequence_);
  }

  // For host tests that hand one queue object to a second configuration, which
  // the browser never does (every configuration has a new queue): numbering
  // begins again, and the ring keeps what it holds.
  void ReopenSequencesForTesting() noexcept { next_sequence_.store(0, std::memory_order_release); }

  [[nodiscard]] std::uint64_t FirstSequence() const noexcept {
    return first_sequence_.load(std::memory_order_relaxed);
  }

  // The first number the producer had not issued when this was read; final
  // once the word is retired.
  [[nodiscard]] std::uint64_t NextSequence() const noexcept {
    return next_sequence_.load(std::memory_order_acquire) & ~kNativeSequenceRetiredBit;
  }

  [[nodiscard]] bool SequencesRetired() const noexcept {
    return (next_sequence_.load(std::memory_order_acquire) & kNativeSequenceRetiredBit) != 0;
  }

  // What the producer did with numbers it took, in numbers, each counted once
  // where the number's record ended. A refused record is one a full or closed
  // queue turned away (TryPush counts it itself); an unadmitted one is
  // turned away before the queue, after it took its number.
  void NoteNumberUnadmitted() noexcept {
    static_cast<void>(refused_numbers_.fetch_add(1, std::memory_order_relaxed));
  }
  // `count` numbers are about to leave over the Mojo pipe instead of this
  // queue, counted before the send so a number is never both stored and
  // missing from the count.
  void NoteNumbersSentByMojo(const std::uint64_t count) noexcept {
    static_cast<void>(mojo_numbers_.fetch_add(count, std::memory_order_relaxed));
  }
  [[nodiscard]] std::uint64_t NumbersDropped() const noexcept {
    return dropped_numbers_.load(std::memory_order_relaxed);
  }
  [[nodiscard]] std::uint64_t NumbersUnadmitted() const noexcept {
    return refused_numbers_.load(std::memory_order_relaxed);
  }
  [[nodiscard]] std::uint64_t NumbersSentByMojo() const noexcept {
    return mojo_numbers_.load(std::memory_order_relaxed);
  }

  // Browser-internal requests the producer did not record, per scheme class,
  // and memory-cache reuses in pages that are not ordinary
  // (protocol/native-network-v3.md).
  // Like drops they are counts, never records; the consumer reports them.
  void CountExclusion(const std::uint8_t exclusion_class) noexcept {
    const std::size_t slot = NativeRendererExclusionSlot(exclusion_class);
    if (slot >= excluded_.size())
      return;
    auto& count = excluded_[slot];
    std::uint64_t value = count.load(std::memory_order_relaxed);
    while (value != std::numeric_limits<std::uint64_t>::max() &&
           !count.compare_exchange_weak(value, value + 1, std::memory_order_relaxed,
                                        std::memory_order_relaxed)) {
    }
  }

  [[nodiscard]] std::uint64_t ExclusionCount(const std::size_t slot) const noexcept {
    return slot < excluded_.size() ? excluded_[slot].load(std::memory_order_relaxed) : 0;
  }

 private:
  struct alignas(64) Slot final {
    std::atomic<std::uint64_t> sequence{0};
    std::array<std::byte, 56> sequence_padding{};
    NativeProbeEvent event{};
  };

  // Claims the slot at the enqueue position for the caller, who must fill it
  // and publish it with a release store of claimed + 1, or null when the queue
  // is full or closed. The one place a slot changes from free to claimed.
  [[nodiscard]] Slot* TryClaim(std::uint64_t& claimed) noexcept {
    std::uint64_t position = enqueue_position_.load(std::memory_order_relaxed);

    for (;;) {
      if ((position & kClosedBit) != 0) {
        return nullptr;
      }
      Slot& slot = slots_[static_cast<std::size_t>(position) & kIndexMask];
      const std::uint64_t sequence = slot.sequence.load(std::memory_order_acquire);
      const std::int64_t difference = static_cast<std::int64_t>(sequence - position);

      if (difference == 0) {
        if (enqueue_position_.compare_exchange_weak(
                position, position + 1, std::memory_order_relaxed, std::memory_order_relaxed)) {
          claimed = position;
          return &slot;
        }
        continue;
      }

      if (difference < 0) {
        return nullptr;
      }

      position = enqueue_position_.load(std::memory_order_relaxed);
    }
  }

  void IncrementDroppedCount(const std::uint64_t weight) noexcept {
    std::uint64_t dropped = dropped_.load(std::memory_order_relaxed);
    while (dropped != std::numeric_limits<std::uint64_t>::max()) {
      const std::uint64_t remaining = std::numeric_limits<std::uint64_t>::max() - dropped;
      const std::uint64_t bounded_weight = weight == 0 ? 1 : weight;
      const std::uint64_t next =
          dropped + (bounded_weight > remaining ? remaining : bounded_weight);
      if (dropped_.compare_exchange_weak(dropped, next, std::memory_order_relaxed,
                                         std::memory_order_relaxed)) {
        return;
      }
    }
  }

  // The top bit of enqueue_position_. Positions never reach it.
  static constexpr std::uint64_t kClosedBit = std::uint64_t{1} << 63;
  static constexpr std::size_t kIndexMask = kNativeProbeQueueCapacity - 1;
  static_assert((kNativeProbeQueueCapacity & kIndexMask) == 0,
                "Queue capacity must be a power of two");
  static_assert(std::atomic<std::uint64_t>::is_always_lock_free,
                "Probe queue counters must be lock-free");
  static_assert(std::atomic<bool>::is_always_lock_free,
                "Probe queue notifications must be lock-free");

  const std::uint32_t magic_ = kNativeProbeQueueMagic;
  const std::uint16_t version_ = kNativeProbeQueueVersion;
  const std::uint16_t record_size_ = static_cast<std::uint16_t>(sizeof(NativeProbeEvent));
  const std::uint32_t capacity_ = kNativeProbeQueueCapacity;
  [[maybe_unused]] std::array<std::byte, 4> sequence_alignment_{};
  // Written by the producer, read by the consumer: the stream's sequence
  // numbers and what became of them, in numbers. They share the header's cache
  // line with fields no one writes after construction, so a reader of those
  // pays nothing.
  std::atomic<std::uint64_t> first_sequence_{0};
  std::atomic<std::uint64_t> next_sequence_{0};
  std::atomic<std::uint64_t> dropped_numbers_{0};
  std::atomic<std::uint64_t> refused_numbers_{0};
  std::atomic<std::uint64_t> mojo_numbers_{0};
  [[maybe_unused]] std::array<std::byte, 8> metadata_padding_{};

  alignas(64) std::atomic<std::uint64_t> enqueue_position_{0};
  [[maybe_unused]] std::array<std::byte, 56> enqueue_padding_{};
  alignas(64) std::atomic<std::uint64_t> dequeue_position_{0};
  [[maybe_unused]] std::array<std::byte, 56> dequeue_padding_{};
  alignas(64) std::atomic<std::uint64_t> dropped_{0};
  [[maybe_unused]] std::array<std::byte, 56> dropped_padding_{};
  alignas(64) std::atomic<bool> notification_pending_{false};
  [[maybe_unused]] std::array<std::byte, 63> notification_padding_{};
  alignas(64) std::array<std::atomic<std::uint64_t>, kNativeRendererExclusionSlots> excluded_{};
  [[maybe_unused]] std::array<std::byte, 64 - 8 * kNativeRendererExclusionSlots>
      excluded_padding_{};
  alignas(64) std::array<Slot, kNativeProbeQueueCapacity> slots_{};
};

static_assert(sizeof(NativeProbeQueue) == 3146112);
static_assert(alignof(NativeProbeQueue) == 64);

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_PROBE_QUEUE_H_
