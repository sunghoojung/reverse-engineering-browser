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
#include "brave/components/reverse_engineering_browser/common/native_held_counts.h"
#include "brave/components/reverse_engineering_browser/common/native_network_scope.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"
#else
#include "native_held_counts.h"
#include "native_network_scope.h"
#include "native_probe_event.h"
#endif

namespace reb {

inline constexpr std::uint32_t kNativeProbeQueueMagic = 0x52454251;
// Version 4 adds the memory-cache counter after the scheme counters. Version 5
// gives the enqueue position a closed bit: the browser ends a stream by setting
// it, and no producer claims a slot afterwards, and puts the stream's sequence
// numbers, their counts and the records a closed queue refused a number in the
// header's spare words. Version 6 puts what the producer holds back for a later
// record in the last of the header's first line. The size is unchanged.
inline constexpr std::uint16_t kNativeProbeQueueVersion = 6;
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

// Bits of a sequence word. The low 62 bits are the next number to issue; no
// stream gets near them (2^62 numbers), and a word a page process sets to
// anything is only a claim about its own stream.
//   not begun  the producer has not started numbering (a new word's state);
//              takes are refused;
//   retired    numbering ended (the browser closed the stream): takes are
//              refused for good.
inline constexpr std::uint64_t kNativeSequenceRetiredBit = std::uint64_t{1} << 63;
inline constexpr std::uint64_t kNativeSequenceNotBegunBit = std::uint64_t{1} << 62;
inline constexpr std::uint64_t kNativeSequenceFlags =
    kNativeSequenceRetiredBit | kNativeSequenceNotBegunBit;
// The largest number a stream can issue; a count a page reports beyond it is
// cut to it.
inline constexpr std::uint64_t kNativeSequenceLimit = kNativeSequenceNotBegunBit - 1;

// Takes `amount` consecutive numbers from one word of sequence numbers and
// returns the first, or 0 when the word has not begun or is retired. One
// fetch_add: wait-free for every thread of the page, with no retry loop. A
// take that finds a flag set is refused but has still added to the word, so
// the word's low bits are final only in the value the retiring fetch_or
// returned (NativeRetireSequences), never when read later. `previous` receives
// what the word held, so the caller can tell a retired word from one that
// never began.
[[nodiscard]] inline std::uint64_t NativeTakeSequences(
    std::atomic<std::uint64_t>& word,
    const std::uint64_t amount,
    std::uint64_t* const previous = nullptr) noexcept {
  if (amount == 0 || amount >= kNativeSequenceNotBegunBit) {
    return 0;
  }
  const std::uint64_t first = word.fetch_add(amount, std::memory_order_relaxed);
  if (previous) {
    *previous = first;
  }
  return (first & kNativeSequenceFlags) != 0 ? 0 : first;
}

// Retires a word and returns the first number it had not issued, exactly: it
// is the value of the RMW that set the bit, so every take before it counted
// and every take after it saw the bit. `retired_here` is false when the word
// was already retired, and then the number returned also holds the takes
// refused since: it can only be too large, never too small. A word that never
// began returns 0.
[[nodiscard]] inline std::uint64_t NativeRetireSequences(
    std::atomic<std::uint64_t>& word,
    bool* const retired_here = nullptr) noexcept {
  const std::uint64_t previous =
      word.fetch_or(kNativeSequenceRetiredBit, std::memory_order_acq_rel);
  if (retired_here) {
    *retired_here = (previous & kNativeSequenceRetiredBit) == 0;
  }
  return (previous & kNativeSequenceNotBegunBit) != 0 ? 0 : previous & ~kNativeSequenceFlags;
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
  // that can no longer be claimed. Idempotent. Returns the first number the
  // producer had not issued: exact when this call retired the word (the value
  // of the fetch_or that did it), and the only place that number can be read,
  // because a take refused after it still adds to the word.
  std::uint64_t Close() noexcept {
    const std::uint64_t next = RetireSequences();
    static_cast<void>(enqueue_position_.fetch_or(kClosedBit, std::memory_order_acq_rel));
    return next;
  }

  [[nodiscard]] bool IsClosed() const noexcept {
    return (enqueue_position_.load(std::memory_order_acquire) & kClosedBit) != 0;
  }

  // The slots the producer's own enqueue word says were claimed and not yet
  // popped, read once when the browser closes the stream. Both words can be
  // written by a page process, so this is a claim: an honest producer is never
  // more than kNativeProbeQueueCapacity slots ahead of the consumer, and the
  // host's drain stops there whatever this says.
  [[nodiscard]] std::uint64_t ClaimedSlots() const noexcept {
    const std::uint64_t claimed = enqueue_position_.load(std::memory_order_acquire) & ~kClosedBit;
    const std::uint64_t popped = dequeue_position_.load(std::memory_order_relaxed);
    return claimed > popped ? claimed - popped : 0;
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

  // The words a page process can write, written as a hostile page would. For
  // tests of what the browser does with a claim that has nothing behind it.
  void PageWritesPositionsForTesting(const std::uint64_t enqueue,
                                     const std::uint64_t dequeue) noexcept {
    enqueue_position_.store(enqueue, std::memory_order_release);
    dequeue_position_.store(dequeue, std::memory_order_relaxed);
  }
  void PageWritesSequenceWordsForTesting(const std::uint64_t first,
                                         const std::uint64_t next_word) noexcept {
    first_sequence_.store(first, std::memory_order_relaxed);
    next_sequence_.store(next_word, std::memory_order_release);
  }
  void PagePublishesSlotForTesting(const std::uint64_t position,
                                   const NativeProbeEvent& event) noexcept {
    Slot& slot = slots_[static_cast<std::size_t>(position) & kIndexMask];
    slot.event = event;
    slot.sequence.store(position + 1, std::memory_order_release);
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
  // number with TakeSequences, from any thread. The browser reads FirstSequence
  // and NextSequence at every drain pass while the stream is open, and takes
  // the number the stream ended at from what Close() returns: a take refused
  // after the word is retired still adds to it, so a later reading is only an
  // upper bound. A number is taken only for a record that is then offered to
  // the stream, so the numbers of one span are first to that end - 1 and each
  // is stored, counted below, or lost with the process.
  //
  // The words are written by a page process, so the browser treats every one
  // as a claim: it cannot make a stream read complete (a stream end record
  // that disagrees with what was stored reads incomplete), only incomplete.
  // first == 0 means no producer ever began.
  void BeginSequences(const std::uint64_t first) noexcept {
    if (first == 0 || first > kNativeSequenceLimit) {
      return;
    }
    first_sequence_.store(first, std::memory_order_relaxed);
    // Only from "never begun": a word the browser already retired stays
    // retired, and the producer's takers get no number. Takes refused before
    // this have added to the low bits, which this replaces.
    std::uint64_t current = next_sequence_.load(std::memory_order_relaxed);
    while ((current & kNativeSequenceNotBegunBit) != 0 &&
           (current & kNativeSequenceRetiredBit) == 0) {
      if (next_sequence_.compare_exchange_weak(current, first, std::memory_order_release,
                                               std::memory_order_relaxed)) {
        return;
      }
    }
  }

  // Takes `amount` consecutive numbers and returns the first, or 0 when the
  // stream has not begun or is retired. Wait-free: one fetch_add, with no
  // retry loop in the page.
  [[nodiscard]] std::uint64_t TakeSequences(const std::uint64_t amount) noexcept {
    return NativeTakeSequences(next_sequence_, amount);
  }

  // A producer whose take the retired word refused, and that has no later
  // queue to retry on, counts the records it lost here (the counter does,
  // once, so a take that moved to the next queue is not counted twice).
  void NoteClosedTakes(const std::uint64_t amount) noexcept {
    static_cast<void>(closed_takes_.fetch_add(amount, std::memory_order_relaxed));
  }

  // Ends numbering and returns the first number not issued, 0 if none began.
  // Exact only for the call that retired the word (`retired_here`); a later
  // call also counts the takes refused since, so it can be too large.
  [[nodiscard]] std::uint64_t RetireSequences(bool* const retired_here = nullptr) noexcept {
    return NativeRetireSequences(next_sequence_, retired_here);
  }

  // For host tests that hand one queue object to a second configuration, which
  // the browser never does (every configuration has a new queue): numbering
  // begins again, and the ring keeps what it holds.
  void ReopenSequencesForTesting() noexcept {
    next_sequence_.store(kNativeSequenceNotBegunBit, std::memory_order_release);
  }

  [[nodiscard]] std::uint64_t FirstSequence() const noexcept {
    return first_sequence_.load(std::memory_order_relaxed);
  }

  // The first number the producer had not issued when this was read, 0 if it
  // had not begun. Live only: after the word is retired, refused takes keep
  // adding to it, and the number that ended the stream is the one Close()
  // returned. The browser reads this at every drain pass, so its own highest
  // reading survives a page that lowers the word later.
  [[nodiscard]] std::uint64_t NextSequence() const noexcept {
    const std::uint64_t word = next_sequence_.load(std::memory_order_acquire);
    return (word & kNativeSequenceNotBegunBit) != 0 ? 0 : word & ~kNativeSequenceFlags;
  }

  [[nodiscard]] bool SequencesRetired() const noexcept {
    return (next_sequence_.load(std::memory_order_acquire) & kNativeSequenceRetiredBit) != 0;
  }

  // Records the retired word refused a number: events that happened after the
  // browser ended this queue's stream and before the producer bound the next
  // one (or never). In records, not numbers: they have none.
  [[nodiscard]] std::uint64_t ClosedTakes() const noexcept {
    return closed_takes_.load(std::memory_order_relaxed);
  }

  // Says whether the producer holds something of `kind` for a later record
  // (NativeHeld), so the browser asks for it before it ends the process, and
  // knows after a process is gone that it went too. Any thread calls this after
  // it held or wrote something, and `holds` answers from the holder's own state.
  // It is asked again after each change of the word, so the last change leaves
  // what is true however many threads do this. The word is about this stream:
  // once numbering has ended, or `still_recorded` says that the time is over, it
  // stays as it is. Nothing starts to be held then, and a count that the ended
  // stream refused is what the browser names as lost.
  template <class Holds, class StillRecorded>
  void SayHeld(const NativeHeld kind,
               const Holds& holds,
               const StillRecorded& still_recorded) noexcept {
    const std::uint64_t bit = NativeHeldBit(kind);
    for (;;) {
      // Pairs with the fence of a thread that changes the holder's state or the
      // word at the same time: one of the two sees what the other did. And who
      // was refused by the closed queue sees below that numbering has ended.
      std::atomic_thread_fence(std::memory_order_seq_cst);
      const bool held = holds();
      if (held == ((held_.load(std::memory_order_relaxed) & bit) != 0) || SequencesRetired() ||
          !still_recorded()) {
        return;
      }
      // Release: whoever reads a cleared bit also finds the records.
      static_cast<void>(held ? held_.fetch_or(bit, std::memory_order_acq_rel)
                             : held_.fetch_and(~bit, std::memory_order_acq_rel));
    }
  }
  // The NativeHeldBit of everything held. A page process writes the word, so
  // it is a claim: it can cost the browser one bounded wait and a gap.
  [[nodiscard]] std::uint64_t Held() const noexcept {
    return held_.load(std::memory_order_acquire);
  }

  // The number the browser says the stream after this one starts at: written
  // by the browser, before it shares the queue, to the final number of the
  // queue it replaces. A producer that finds its previous queue already retired
  // cannot read that number from it (see NativeRetireSequences).
  void SetStartHint(const std::uint64_t first) noexcept {
    start_hint_.store(first, std::memory_order_relaxed);
  }
  [[nodiscard]] std::uint64_t StartHint() const noexcept {
    return start_hint_.load(std::memory_order_relaxed);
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
  std::atomic<std::uint64_t> next_sequence_{kNativeSequenceNotBegunBit};
  std::atomic<std::uint64_t> dropped_numbers_{0};
  std::atomic<std::uint64_t> refused_numbers_{0};
  std::atomic<std::uint64_t> mojo_numbers_{0};
  // Beside them because it is written when the producer begins or stops to hold
  // something, which is far rarer than a number is taken.
  std::atomic<std::uint64_t> held_{0};

  alignas(64) std::atomic<std::uint64_t> enqueue_position_{0};
  [[maybe_unused]] std::array<std::byte, 56> enqueue_padding_{};
  alignas(64) std::atomic<std::uint64_t> dequeue_position_{0};
  [[maybe_unused]] std::array<std::byte, 56> dequeue_padding_{};
  alignas(64) std::atomic<std::uint64_t> dropped_{0};
  // Beside the drop count because both are written only on a refusal or at
  // configuration, never on the path that takes a number.
  std::atomic<std::uint64_t> closed_takes_{0};
  std::atomic<std::uint64_t> start_hint_{0};
  [[maybe_unused]] std::array<std::byte, 40> dropped_padding_{};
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
