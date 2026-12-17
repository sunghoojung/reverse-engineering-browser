// The numbers the sink issues are published on the queue it writes to, so the
// browser can name the last number of a stream whose process died
// (protocol/native-stream-end-v1.md). Through the real sink, transport and
// ring.
#pragma once

#include <memory>

namespace {

void SequenceWordsFollowIssuedNumbers() {
  const auto first = std::make_unique<NativeProbeQueue>();
  const auto second = std::make_unique<NativeProbeQueue>();
  assert(first->FirstSequence() == 0 && first->NextSequence() == 0);

  Configure(*first);
  const std::uint64_t begin = first->FirstSequence();
  assert(begin >= 1 && first->NextSequence() == begin);
  for (int call = 0; call < 5; ++call) {
    sink.RecordApiCall(reb::NativeProbeCategory::kCanvas, "canvas.getImageData");
  }
  NativeProbeEvent event;
  std::uint64_t popped = 0;
  std::uint64_t last = 0;
  while (first->TryPop(event)) {
    ++popped;
    last = event.header.sequence_number;
  }
  assert(popped >= 5 && last >= begin);
  // The next number is one past the last record the ring carried.
  assert(first->NextSequence() == last + 1);

  // A record a full ring refuses still took a number, and is counted as a drop:
  // the published range covers it, so the loss is visible and not a silent hole.
  Fill(*first);
  const std::uint64_t before_refusal = first->NextSequence();
  sink.RecordApiCall(reb::NativeProbeCategory::kCanvas, "canvas.getImageData");
  assert(first->NextSequence() == before_refusal + 1 && first->DroppedCount() >= 1);
  assert(Drain(*first) == reb::kNativeProbeQueueCapacity);

  // A new configuration begins a new stream where the numbering stands, and
  // the first queue hears nothing more.
  const std::uint64_t end_of_first = first->NextSequence();
  Configure(*second);
  assert(second->FirstSequence() == end_of_first && second->NextSequence() == end_of_first);
  sink.RecordApiCall(reb::NativeProbeCategory::kCanvas, "canvas.getImageData");
  assert(second->NextSequence() > end_of_first && first->NextSequence() == end_of_first);

  // Disabled: no record is made and no number is issued.
  transport.Disable();
  const std::uint64_t before_disabled = second->NextSequence();
  sink.RecordApiCall(reb::NativeProbeCategory::kCanvas, "canvas.getImageData");
  assert(second->NextSequence() == before_disabled);
  static_cast<void>(Drain(*second));
  std::cout << "PASS the sink publishes each issued sequence number on its queue, counts the "
               "ones a full ring refused, continues the numbering across configurations, and "
               "issues none while disabled\n";
}

}  // namespace
