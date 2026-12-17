// The numbers the sink issues come from the queue it writes to, so the browser
// can name the last number of a stream whose process died, and what became of
// each number is counted beside them (protocol/native-stream-end-v1.md).
// Through the real sink, transport and ring.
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
  // The next number is one past the last record the ring carried, and none of
  // the numbers was refused or turned away.
  assert(first->NextSequence() == last + 1);
  assert(first->NumbersDropped() == 0 && first->NumbersUnadmitted() == 0);

  // A record a full ring refuses still took a number, and is counted as a drop
  // in numbers: the stream's range covers it, so the loss is visible.
  Fill(*first);
  const std::uint64_t before_refusal = first->NextSequence();
  const std::uint64_t dropped_before = first->NumbersDropped();
  sink.RecordApiCall(reb::NativeProbeCategory::kCanvas, "canvas.getImageData");
  assert(first->NextSequence() == before_refusal + 1 && first->DroppedCount() >= 1);
  assert(first->NumbersDropped() == dropped_before + 1);
  assert(Drain(*first) == reb::kNativeProbeQueueCapacity);

  // A new configuration ends the first stream where the numbering stands and
  // begins the next there; the first queue is retired and hears nothing more.
  const std::uint64_t end_of_first = first->NextSequence();
  Configure(*second);
  assert(first->SequencesRetired() && first->NextSequence() == end_of_first);
  assert(second->FirstSequence() == end_of_first && second->NextSequence() == end_of_first);
  sink.RecordApiCall(reb::NativeProbeCategory::kCanvas, "canvas.getImageData");
  assert(second->NextSequence() > end_of_first && first->NextSequence() == end_of_first);

  // The browser ends the stream (Close retires the numbers): the probes take
  // no number, make no record, and nothing is counted in a stream they are not in.
  second->Close();
  const std::uint64_t at_close = second->NextSequence();
  const std::uint64_t dropped_at_close = second->NumbersDropped();
  sink.RecordApiCall(reb::NativeProbeCategory::kCanvas, "canvas.getImageData");
  assert(second->NextSequence() == at_close && second->NumbersDropped() == dropped_at_close &&
         second->NumbersUnadmitted() == 0);

  // Disabled: no record is made and no number is issued.
  transport.Disable();
  const std::uint64_t before_disabled = second->NextSequence();
  sink.RecordApiCall(reb::NativeProbeCategory::kCanvas, "canvas.getImageData");
  assert(second->NextSequence() == before_disabled);
  static_cast<void>(Drain(*second));
  std::cout << "PASS the sink takes each sequence number from its queue, counts the ones a full "
               "ring refused, continues the numbering across configurations, issues none once "
               "the browser ends the stream, and issues none while disabled\n";
}

}  // namespace
