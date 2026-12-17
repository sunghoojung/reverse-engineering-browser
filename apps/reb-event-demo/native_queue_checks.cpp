#include <array>
#include <atomic>
#include <barrier>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <iostream>
#include <limits>
#include <memory>
#include <string>
#include <string_view>
#include <thread>
#include <type_traits>
#include <vector>

#include "components/reverse_engineering_browser/common/native_console_messages.h"
#include "components/reverse_engineering_browser/common/native_probe_queue.h"
#include "components/reverse_engineering_browser/common/native_sequence_counter.h"
#include "native_checks.hpp"

namespace event_demo {

bool CheckNativeConsoleMessages() {
  // Queue counters and their owned strings must never acquire separate owners.
  static_assert(!std::is_copy_constructible_v<reb::NativeConsoleMessages>);
  static_assert(!std::is_copy_assignable_v<reb::NativeConsoleMessages>);
  static_assert(!std::is_move_constructible_v<reb::NativeConsoleMessages>);
  static_assert(!std::is_move_assignable_v<reb::NativeConsoleMessages>);
  reb::NativeConsoleMessages queue;
  const auto reply = [](std::string_view records, std::uint32_t dropped, bool more = false) {
    return "{\"status\":\"ok\",\"messages\":[" + std::string(records) +
           "],\"dropped\":" + std::to_string(dropped) + ",\"more\":" + (more ? "true" : "false") +
           "}";
  };
  const std::string empty = reply("", 0);
  if (queue.Poll() != empty)
    return false;

  // Every message is kept whole and in order, with no count bound. Quoted
  // controls and UTF-8 remain serialized inert text.
  std::string expected;
  for (unsigned i = 0; i < 10000; ++i) {
    const auto record = "{\"text\":\"雪\\n\\\"\\\\\",\"id\":" + std::to_string(i) + "}";
    queue.Push(record);
    if (!expected.empty())
      expected += ',';
    expected += record;
  }
  if (queue.Poll() != reply(expected, 0) || queue.Poll() != empty)
    return false;

  // A message far larger than a page arrives whole, alone, and the rest
  // follow on the next poll.
  const std::string huge =
      "{\"text\":\"" + std::string(reb::kNativeConsolePageBytes + 1024 * 1024, 'x') + "\"}";
  queue.Push(huge);
  queue.Push("{}");
  if (queue.Poll() != reply(huge, 0, true) || queue.Poll() != reply("{}", 0) ||
      queue.Poll() != empty)
    return false;

  // A backlog larger than a page drains as several pages, each whole and in
  // order, and none is lost.
  const std::string mebibyte = "{\"text\":\"" + std::string(1024 * 1024 - 12, 'y') + "\"}";
  const std::size_t backlog = 3 * reb::kNativeConsolePageBytes / mebibyte.size();
  for (std::size_t i = 0; i < backlog; ++i)
    queue.Push(mebibyte);
  std::size_t received = 0;
  for (bool more = true; more;) {
    const auto page = queue.Poll();
    if (page.size() > reb::kNativeConsolePageBytes + 128)
      return false;
    for (std::size_t at = page.find("{\"text"); at != std::string::npos;
         at = page.find("{\"text", at + 1))
      ++received;
    more = page.ends_with(",\"more\":true}");
  }
  if (received != backlog)
    return false;

  // Only an owner that stops polling for this many bytes loses the oldest
  // messages, and the loss is reported once with the next page.
  const std::size_t over = reb::NativeConsoleMessages::kRetainedBytes / mebibyte.size() + 3;
  for (std::size_t i = 0; i < over; ++i)
    queue.Push(mebibyte);
  const auto first = queue.Poll();
  if (first.find("\"dropped\":3,") == std::string::npos)
    return false;
  while (queue.Poll().ends_with(",\"more\":true}")) {
  }
  if (queue.Poll() != empty)
    return false;

  queue.Push("{}");
  queue.Push("");
  if (queue.Poll() != reply("{}", 1))
    return false;
  queue.Drop(std::numeric_limits<std::uint32_t>::max());
  queue.Drop();
  if (queue.Poll() != reply("", reb::NativeConsoleMessages::kDropLimit))
    return false;
  queue.Push(huge);
  queue.Drop();
  queue.Reset();
  if (queue.Poll() != empty)
    return false;

  std::cout
      << "Native console messages: escaping=passed no_count_limit=passed whole_message=passed "
         "paging=passed unpolled_backlog=passed rejected_record=passed "
         "drop_saturation=passed reset=passed\n";
  return true;
}

bool CheckNativeQueueLimits() {
  // Three megabytes: on the heap, not the stack.
  const auto queue_owner = std::make_unique<reb::NativeProbeQueue>();
  reb::NativeProbeQueue& queue = *queue_owner;
  reb::NativeProbeEvent event;
  for (std::uint64_t sequence = 1; sequence <= reb::kNativeProbeQueueCapacity; ++sequence) {
    event.header.sequence_number = sequence;
    if (!queue.TryPush(event)) {
      return false;
    }
  }
  const reb::NativeProbeEvent gap = reb::MakeNativeProbeGapEvent(event, 23);
  if (queue.TryPush(event) || queue.TryPush(gap, reb::NativeProbeDropWeight(gap)) ||
      queue.DroppedCount() != 24) {
    return false;
  }
  for (std::uint64_t sequence = 1; sequence <= reb::kNativeProbeQueueCapacity; ++sequence) {
    if (!queue.TryPop(event) || event.header.sequence_number != sequence) {
      return false;
    }
  }
  if (!queue.Empty() || queue.TryPop(event) || !queue.TryPush(event) || !queue.TryPop(event) ||
      queue.DroppedCount() != 24) {
    return false;
  }
  for (std::size_t index = 0; index < reb::kNativeProbeQueueCapacity; ++index) {
    if (!queue.TryPush(event)) {
      return false;
    }
  }
  const reb::NativeProbeEvent saturated_gap =
      reb::MakeNativeProbeGapEvent(event, std::numeric_limits<std::uint64_t>::max());
  if (queue.TryPush(saturated_gap, reb::NativeProbeDropWeight(saturated_gap)) ||
      queue.TryPush(event) || queue.DroppedCount() != std::numeric_limits<std::uint64_t>::max()) {
    return false;
  }
  std::cout << "Native queue limits: capacity=" << reb::kNativeProbeQueueCapacity
            << " bytes=" << sizeof(queue) << " weighted_drops=24 saturation=passed\n";
  return true;
}

// Closing a queue ends its stream: the consumer reaches every record
// published behind a slot whose producer died, counts that slot, and no
// producer claims a slot afterwards.
bool CheckNativeQueueClose() {
  using Pop = reb::NativeProbeQueue::ClosedPop;
  reb::NativeProbeEvent event;
  const auto record = [](std::uint64_t sequence) {
    reb::NativeProbeEvent value;
    value.header.sequence_number = sequence;
    return value;
  };
  // An open queue keeps its behaviour: the head slot may be published a
  // moment later, so the live consumer stops at it, and the closed read refuses
  // to treat an open queue as ended.
  // Each queue is 3 MiB: on the heap, so three of them do not overrun a stack.
  const auto queue_owner = std::make_unique<reb::NativeProbeQueue>();
  reb::NativeProbeQueue& queue = *queue_owner;
  if (!queue.IsValid() || queue.IsClosed() || !queue.TryPush(record(1)) ||
      !queue.ClaimWithoutPublishingForTesting() || !queue.TryPush(record(3)) ||
      !queue.TryPush(record(4)) || queue.EnqueuePosition() != 4) {
    return false;
  }
  if (!queue.TryPop(event) || event.header.sequence_number != 1 || queue.TryPop(event) ||
      !queue.Empty() || queue.TryPopClosed(event) != Pop::kDone) {
    return false;
  }

  // After the close, no producer claims a slot: a push is refused and counted,
  // an uncounted push is refused, and the claimed range stays exact.
  queue.Close();
  queue.Close();
  if (!queue.IsClosed() || queue.EnqueuePosition() != 4 || queue.TryPush(record(5)) ||
      queue.TryPushUncounted(record(5)) || queue.ClaimWithoutPublishingForTesting() ||
      queue.DroppedCount() != 1 || queue.EnqueuePosition() != 4) {
    return false;
  }
  // The slot nobody published is reported, not skipped silently, and nothing
  // moves until the caller decides to give up on it.
  if (queue.TryPopClosed(event) != Pop::kUnpublished ||
      queue.TryPopClosed(event) != Pop::kUnpublished || queue.DequeuePosition() != 1) {
    return false;
  }
  queue.SkipUnpublished();
  if (queue.TryPopClosed(event) != Pop::kPopped || event.header.sequence_number != 3 ||
      queue.TryPopClosed(event) != Pop::kPopped || event.header.sequence_number != 4 ||
      queue.TryPopClosed(event) != Pop::kDone || queue.DequeuePosition() != 4) {
    return false;
  }

  // Several dead producers, and a ring that wrapped, drain the same way.
  const auto wrapped_owner = std::make_unique<reb::NativeProbeQueue>();
  reb::NativeProbeQueue& wrapped = *wrapped_owner;
  std::uint64_t pushed = 0;
  for (std::uint64_t round = 0; round < 3; ++round) {
    for (std::uint64_t index = 0; index < reb::kNativeProbeQueueCapacity - 4; ++index) {
      if (!wrapped.TryPush(record(++pushed)) || !wrapped.TryPop(event)) {
        return false;
      }
    }
  }
  const std::uint64_t first = pushed + 1;
  std::uint64_t unpublished = 0;
  for (std::uint64_t index = 0; index < 3; ++index) {
    if (!wrapped.TryPush(record(++pushed))) {
      return false;
    }
    if (!wrapped.ClaimWithoutPublishingForTesting()) {
      return false;
    }
    ++unpublished;
  }
  wrapped.Close();
  std::uint64_t popped = 0;
  std::uint64_t skipped = 0;
  for (;;) {
    const Pop result = wrapped.TryPopClosed(event);
    if (result == Pop::kDone) {
      break;
    }
    if (result == Pop::kUnpublished) {
      wrapped.SkipUnpublished();
      ++skipped;
      continue;
    }
    if (event.header.sequence_number != first + popped) {
      return false;
    }
    ++popped;
  }
  if (popped != 3 || skipped != unpublished ||
      wrapped.DequeuePosition() != wrapped.EnqueuePosition()) {
    return false;
  }

  // A full queue closes with every slot reachable.
  const auto full_owner = std::make_unique<reb::NativeProbeQueue>();
  reb::NativeProbeQueue& full = *full_owner;
  for (std::uint64_t sequence = 1; sequence <= reb::kNativeProbeQueueCapacity; ++sequence) {
    if (!full.TryPush(record(sequence))) {
      return false;
    }
  }
  full.Close();
  for (std::uint64_t sequence = 1; sequence <= reb::kNativeProbeQueueCapacity; ++sequence) {
    if (full.TryPopClosed(event) != Pop::kPopped || event.header.sequence_number != sequence) {
      return false;
    }
  }
  if (full.TryPopClosed(event) != Pop::kDone || full.DroppedCount() != 0) {
    return false;
  }
  std::cout << "Native queue close: live_consumer_unchanged=passed claimed_range_exact=passed "
               "unpublished_counted=passed wrapped=passed full=passed\n";
  return true;
}

// The queue holds the stream's sequence numbers, so the consumer can name the
// last one issued by a process that died. A number is taken by one atomic
// exchange on the shared word, each once, from any thread; ending the stream
// retires the word so no number is taken after it; what became of a number is
// counted beside it.
bool CheckNativeQueueSequences() {
  // Three megabytes: on the heap, not the stack.
  const auto queue_owner = std::make_unique<reb::NativeProbeQueue>();
  reb::NativeProbeQueue& queue = *queue_owner;
  if (queue.FirstSequence() != 0 || queue.NextSequence() != 0 || queue.TakeSequences(1) != 0) {
    return false;
  }
  // Zero is not a first number, and a word that never began issues none.
  queue.BeginSequences(0);
  if (queue.FirstSequence() != 0 || queue.TakeSequences(1) != 0) {
    return false;
  }
  queue.BeginSequences(5);
  if (queue.FirstSequence() != 5 || queue.NextSequence() != 5 || queue.SequencesRetired()) {
    return false;
  }
  // Consecutive numbers, none twice; an empty or absurd request issues none.
  if (queue.TakeSequences(1) != 5 || queue.NextSequence() != 6 || queue.TakeSequences(3) != 6 ||
      queue.NextSequence() != 9 || queue.TakeSequences(0) != 0 ||
      queue.TakeSequences(std::uint64_t{1} << 63) != 0 || queue.NextSequence() != 9) {
    return false;
  }
  // Ending the numbering keeps the count, issues nothing more, and cannot be
  // undone by a producer that begins again. The number it returns is exact for
  // the call that retired the word. A take refused afterwards still adds to the
  // word, so a later reading is too large and says so (retired_here false): the
  // browser keeps the number its own retiring call returned.
  bool retired_here = false;
  if (queue.RetireSequences(&retired_here) != 9 || !retired_here || !queue.SequencesRetired() ||
      queue.RetireSequences(&retired_here) != 9 || retired_here || queue.TakeSequences(1) != 0 ||
      queue.NextSequence() != 10 || queue.RetireSequences(&retired_here) != 10 || retired_here) {
    return false;
  }
  queue.BeginSequences(40);
  if (queue.TakeSequences(1) != 0 || !queue.SequencesRetired()) {
    return false;
  }
  // The refused takes are the producer's own count to report, apart from the
  // word: a record with no number is one nothing else counts.
  if (queue.ClosedTakes() != 0) {
    return false;
  }
  queue.NoteClosedTakes(3);
  if (queue.ClosedTakes() != 3) {
    return false;
  }
  // Closing the queue retires the word too, in the order that leaves no number
  // taken for a record that cannot be claimed.
  // Three megabytes: on the heap, not the stack.
  const auto closing_owner = std::make_unique<reb::NativeProbeQueue>();
  reb::NativeProbeQueue& closing = *closing_owner;
  closing.BeginSequences(1);
  if (closing.TakeSequences(2) != 1) {
    return false;
  }
  if (closing.Close() != 3 || !closing.SequencesRetired() || closing.TakeSequences(1) != 0) {
    return false;
  }
  // A second close also counts the take refused since, so it is one too large:
  // the number the first close returned is the exact one, and the one to keep.
  if (closing.Close() != 4) {
    return false;
  }
  // A queue the browser retired before the renderer began it stays empty.
  // Three megabytes: on the heap, not the stack.
  const auto unbegun_owner = std::make_unique<reb::NativeProbeQueue>();
  reb::NativeProbeQueue& unbegun = *unbegun_owner;
  static_cast<void>(unbegun.RetireSequences());
  unbegun.BeginSequences(7);
  if (unbegun.TakeSequences(1) != 0 || unbegun.NextSequence() != 0 ||
      unbegun.FirstSequence() != 7) {
    return false;
  }

  // What became of numbers is counted in numbers, once each, beside them.
  // Three megabytes: on the heap, not the stack.
  const auto counted_owner = std::make_unique<reb::NativeProbeQueue>();
  reb::NativeProbeQueue& counted = *counted_owner;
  counted.BeginSequences(1);
  reb::NativeProbeEvent numbered;
  numbered.header.sequence_number = 1;
  reb::NativeProbeEvent unnumbered;
  for (std::size_t slot = 0; slot < reb::kNativeProbeQueueCapacity; ++slot) {
    if (!counted.TryPush(numbered)) {
      return false;
    }
  }
  // A full queue refuses a numbered record and counts one number, whatever
  // weight it stands for; a record with no number is not one of the stream's.
  if (counted.TryPush(numbered, 7) || counted.NumbersDropped() != 1 ||
      counted.DroppedCount() != 7 || counted.TryPush(unnumbered) || counted.NumbersDropped() != 1 ||
      counted.DroppedCount() != 8) {
    return false;
  }
  counted.NoteNumberUnadmitted();
  counted.NoteNumbersSentByMojo(3);
  if (counted.NumbersUnadmitted() != 1 || counted.NumbersSentByMojo() != 3 ||
      counted.NumbersDropped() != 1) {
    return false;
  }

  reb::NativeSequenceCounter counter;
  const auto first_queue = std::make_unique<reb::NativeProbeQueue>();
  const auto second_queue = std::make_unique<reb::NativeProbeQueue>();
  const auto third_queue = std::make_unique<reb::NativeProbeQueue>();
  // Numbers issued before any queue is bound are still issued, once each.
  for (std::uint64_t expected = 1; expected <= 3; ++expected) {
    if (counter.fetch_add(1, std::memory_order_relaxed) != expected) {
      return false;
    }
  }
  counter.Bind(first_queue.get());
  if (first_queue->FirstSequence() != 4 || first_queue->NextSequence() != 4) {
    return false;
  }
  if (counter.fetch_add(1, std::memory_order_relaxed) != 4 || first_queue->NextSequence() != 5 ||
      counter.fetch_add(3, std::memory_order_relaxed) != 5 || first_queue->NextSequence() != 8) {
    return false;
  }
  // A new configuration ends the old queue's numbering where it stands and
  // begins the next stream there: the spans touch and never overlap.
  counter.Bind(second_queue.get());
  if (!first_queue->SequencesRetired() || first_queue->NextSequence() != 8 ||
      second_queue->FirstSequence() != 8 || second_queue->NextSequence() != 8 ||
      counter.fetch_add(1, std::memory_order_relaxed) != 8 || second_queue->NextSequence() != 9 ||
      first_queue->NextSequence() != 8) {
    return false;
  }
  // The browser ends the stream first: no number is issued until the next
  // queue is bound, and the record is in no stream. The queue counts it, once,
  // for the browser to report; the number the close returned is the exact end.
  const std::uint64_t second_final = second_queue->Close();
  if (second_final != 9 || counter.fetch_add(1, std::memory_order_relaxed) != 0 ||
      second_queue->ClosedTakes() != 1 || first_queue->ClosedTakes() != 0) {
    return false;
  }
  // The browser tells the next queue where the stream goes on: the page cannot
  // read that from the queue it finds already retired (the refused take
  // moved its word). The next queue was retired before the renderer began it:
  // numbering continues past it with the same rule, and issues nothing.
  third_queue->SetStartHint(second_final);
  static_cast<void>(third_queue->Close());
  counter.Bind(third_queue.get());
  if (third_queue->FirstSequence() != 9 || counter.fetch_add(1, std::memory_order_relaxed) != 0 ||
      third_queue->ClosedTakes() != 1) {
    return false;
  }
  counter.NoteUnadmitted();
  if (third_queue->NumbersUnadmitted() != 1 || first_queue->NumbersUnadmitted() != 0) {
    return false;
  }
  // Binding nothing changes nothing.
  counter.Bind(nullptr);
  if (third_queue->NextSequence() != 0) {
    return false;
  }
  // A page that retires its own queue (the browser has not) reads the exact
  // end itself, hint or not; one that finds it retired without a hint starts
  // where it last knew numbering stood, and the hint corrects that.
  reb::NativeSequenceCounter alone;
  const auto own_queue = std::make_unique<reb::NativeProbeQueue>();
  const auto next_queue = std::make_unique<reb::NativeProbeQueue>();
  alone.Bind(own_queue.get());
  if (alone.fetch_add(5, std::memory_order_relaxed) != 1) {
    return false;
  }
  alone.Bind(next_queue.get());
  if (next_queue->FirstSequence() != 6) {
    return false;
  }

  // Threads taking numbers together: each is issued once, none is missing, and
  // the queue ends one past the largest.
  reb::NativeSequenceCounter shared;
  const auto shared_queue = std::make_unique<reb::NativeProbeQueue>();
  shared.Bind(shared_queue.get());
  constexpr std::size_t kThreads = 4;
  constexpr std::uint64_t kPerThread = 50'000;
  std::vector<std::vector<std::uint64_t>> taken(kThreads);
  std::vector<std::thread> threads;
  for (std::size_t index = 0; index < kThreads; ++index) {
    threads.emplace_back([&, index] {
      taken[index].reserve(kPerThread);
      for (std::uint64_t count = 0; count < kPerThread; ++count) {
        taken[index].push_back(shared.fetch_add(1, std::memory_order_relaxed));
      }
    });
  }
  for (std::thread& thread : threads) {
    thread.join();
  }
  std::vector<bool> seen(kThreads * kPerThread + 1, false);
  for (const auto& numbers : taken) {
    for (const std::uint64_t number : numbers) {
      if (number == 0 || number >= seen.size() || seen[number]) {
        return false;
      }
      seen[number] = true;
    }
  }
  if (shared_queue->FirstSequence() != 1 ||
      shared_queue->NextSequence() != kThreads * kPerThread + 1) {
    return false;
  }
  std::cout << "Native queue sequences: shared_word=passed retire=passed rebind=passed "
               "counts=passed threads="
            << kThreads << " numbers=" << kThreads * kPerThread << " duplicates=0 missing=0\n";
  return true;
}

bool CheckNativeQueueNotifications(const std::uint64_t iterations) {
  // Three megabytes: on the heap, not the stack.
  const auto queue_owner = std::make_unique<reb::NativeProbeQueue>();
  reb::NativeProbeQueue& queue = *queue_owner;
  std::barrier iteration_barrier(2);
  // The end barrier publishes these results; the next start barrier prevents
  // the producer from changing them until the consumer has inspected them.
  bool producer_pushed = false;
  bool producer_notified = false;
  std::thread producer([&] {
    reb::NativeProbeEvent event;
    for (std::uint64_t iteration = 0; iteration < iterations; ++iteration) {
      event.header.sequence_number = iteration + 1;
      iteration_barrier.arrive_and_wait();
      producer_pushed = queue.TryPush(event);
      producer_notified = producer_pushed && queue.MarkNotificationPending();
      iteration_barrier.arrive_and_wait();
    }
  });

  std::uint64_t stranded = 0;
  std::uint64_t invalid = 0;
  for (std::uint64_t iteration = 0; iteration < iterations; ++iteration) {
    // Model an existing wake-up after Drain has removed the previous batch.
    static_cast<void>(queue.MarkNotificationPending());
    iteration_barrier.arrive_and_wait();
    queue.ClearNotificationPending();
    const bool saw_empty = queue.Empty();
    if (!saw_empty) {
      static_cast<void>(queue.MarkNotificationPending());
    }
    iteration_barrier.arrive_and_wait();
    if (saw_empty && producer_pushed && !producer_notified) {
      ++stranded;
    }
    reb::NativeProbeEvent event;
    if (!producer_pushed || !queue.TryPop(event) || event.header.sequence_number != iteration + 1 ||
        !queue.Empty()) {
      ++invalid;
    }
    queue.ClearNotificationPending();
  }
  producer.join();
  std::cout << "Native queue handoffs: iterations=" << iterations << " stranded=" << stranded
            << " invalid=" << invalid << " dropped=" << queue.DroppedCount() << '\n';
  return stranded == 0 && invalid == 0 && queue.DroppedCount() == 0;
}

bool CheckNativeQueueProducers() {
  // Three megabytes: on the heap, not the stack.
  const auto queue_owner = std::make_unique<reb::NativeProbeQueue>();
  reb::NativeProbeQueue& queue = *queue_owner;
  constexpr std::size_t kProducerCount = 4;
  constexpr std::uint64_t kEventsPerProducer = 100'000;
  std::atomic<std::size_t> producers_done{0};
  std::array<std::thread, kProducerCount> producers;
  for (std::size_t index = 0; index < producers.size(); ++index) {
    producers[index] = std::thread([&, index] {
      reb::NativeProbeEvent event;
      event.header.thread_id = static_cast<std::uint32_t>(index);
      for (std::uint64_t sequence = 1; sequence <= kEventsPerProducer; ++sequence) {
        event.header.sequence_number = sequence;
        if (queue.TryPush(event)) {
          static_cast<void>(queue.MarkNotificationPending());
        }
      }
      producers_done.fetch_add(1, std::memory_order_release);
    });
  }
  std::uint64_t consumed = 0;
  std::uint64_t invalid = 0;
  std::array<std::uint64_t, kProducerCount> last_sequences{};
  while (producers_done.load(std::memory_order_acquire) != kProducerCount || !queue.Empty()) {
    reb::NativeProbeEvent event;
    if (!queue.TryPop(event)) {
      queue.ClearNotificationPending();
      std::this_thread::yield();
      continue;
    }
    ++consumed;
    if (event.header.thread_id >= kProducerCount ||
        event.header.sequence_number <= last_sequences[event.header.thread_id]) {
      ++invalid;
    } else {
      last_sequences[event.header.thread_id] = event.header.sequence_number;
    }
  }
  for (std::thread& producer : producers) {
    producer.join();
  }
  const std::uint64_t attempted = kEventsPerProducer * kProducerCount;
  std::cout << "Native queue producers: attempted=" << attempted << " consumed=" << consumed
            << " dropped=" << queue.DroppedCount() << " invalid=" << invalid << '\n';
  return invalid == 0 && consumed + queue.DroppedCount() == attempted && queue.Empty();
}

bool MeasureNativeQueueReuse(const std::uint64_t iterations) {
  // Three megabytes: on the heap, not the stack.
  const auto queue_owner = std::make_unique<reb::NativeProbeQueue>();
  reb::NativeProbeQueue& queue = *queue_owner;
  reb::NativeProbeEvent event;
  constexpr std::uint64_t kBatchSize = 32;
  std::uint64_t produced = 0;
  std::uint64_t consumed = 0;
  std::uint64_t notifications = 0;
  const auto start = std::chrono::steady_clock::now();
  while (produced < iterations) {
    for (std::uint64_t index = 0; index < kBatchSize && produced < iterations; ++index) {
      event.header.sequence_number = ++produced;
      if (!queue.TryPush(event)) {
        return false;
      }
      if (queue.MarkNotificationPending()) {
        ++notifications;
      }
    }
    while (queue.TryPop(event)) {
      if (event.header.sequence_number != ++consumed) {
        return false;
      }
    }
    queue.ClearNotificationPending();
  }
  const auto elapsed = std::chrono::duration<double>(std::chrono::steady_clock::now() - start);
  std::cout << "Native queue bounded batches: produced=" << produced << " consumed=" << consumed
            << " dropped=" << queue.DroppedCount() << " notifications=" << notifications
            << " ns_per_event=" << elapsed.count() * 1'000'000'000.0 / static_cast<double>(consumed)
            << '\n';
  const std::uint64_t expected_notifications =
      iterations / kBatchSize + (iterations % kBatchSize != 0 ? 1U : 0U);
  return consumed == iterations && queue.DroppedCount() == 0 && queue.Empty() &&
         notifications == expected_notifications;
}

}  // namespace event_demo
