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
  // no number and make no record, and nothing is counted in a stream they are
  // not in. The take the closed queue refused is counted in its header, once,
  // because the record it stood for has no number and no span.
  assert(Drain(*second) == 1);
  const std::uint64_t at_close = second->Close();
  const std::uint64_t dropped_at_close = second->NumbersDropped();
  assert(second->ClosedTakes() == 0);
  sink.RecordApiCall(reb::NativeProbeCategory::kCanvas, "canvas.getImageData");
  assert(second->ClosedTakes() == 1 && second->NumbersDropped() == dropped_at_close &&
         second->NumbersUnadmitted() == 0 && Drain(*second) == 0);

  // The same refusal on the paths that send over Mojo instead of the queue: a
  // record with no number is not sent, so the browser never stores one, and the
  // queue counts it like the others. A control first: with its numbering open
  // the same call sends one record, so the check below can fail.
  using Host = reb::mojom::NativeProbeHost;
  const auto mojo_ring = std::make_unique<NativeProbeQueue>();
  RenewQueue(*mojo_ring);
  transport.Configure(42, reb::kAllNativeProbeCategoryMask, kForever, false,
                      {mojo_ring.get(), sizeof(NativeProbeQueue)}, 7, {}, {}, {}, false, true);
  constexpr std::array<std::uint8_t, 16> module{0,    97, 115,  109, 1, 0,    0, 0,
                                                0x0e, 2,  0x11, 0,   0, 0x11, 0, 0};
  reb::NativeWasmSampleBudgetPolicy every;
  every.every_record = true;
  sink.SetNativeWasmSampleBudgetPolicy(every);
  const auto dispatch = [&] {
    sink.RecordNativeWasmDispatch(7, 8, "https://owned.test/module.wasm", module, 0, 8, 0, 2, 9,
                                  10);
    static_cast<void>(base::RunIoTasks());
    base::RunPostedTasks();
  };
  const auto sent_numbers = [] {
    const std::lock_guard<std::mutex> hold(Host::sent_lock);
    std::vector<std::uint64_t> numbers;
    for (const auto& batch : Host::sent) {
      numbers.insert(numbers.end(), batch.begin(), batch.end());
    }
    return numbers;
  };
  {
    const std::lock_guard<std::mutex> hold(Host::sent_lock);
    Host::sent.clear();
  }
  dispatch();
  assert(sent_numbers().size() == 1 && sent_numbers()[0] != 0);
  static_cast<void>(mojo_ring->Close());
  {
    const std::lock_guard<std::mutex> hold(Host::sent_lock);
    Host::sent.clear();
  }
  for (int call = 0; call < 3; ++call) {
    dispatch();
  }
  assert(sent_numbers().empty() && mojo_ring->ClosedTakes() == 3);
  assert(second->ClosedTakes() == 1 && Drain(*second) == 0);

  // The next queue carries the stream on from the number the browser's close
  // returned, which the page cannot read from the queue it finds retired (the
  // refused takes moved its word); the browser writes it into the new queue.
  const auto third = std::make_unique<NativeProbeQueue>();
  third->SetStartHint(at_close);
  Configure(*third);
  assert(third->FirstSequence() == at_close && third->NextSequence() == at_close);
  sink.RecordApiCall(reb::NativeProbeCategory::kCanvas, "canvas.getImageData");
  assert(third->NextSequence() == at_close + 1 && third->ClosedTakes() == 0);
  static_cast<void>(Drain(*third));

  // Disabled: no record is made and no number is issued.
  transport.Disable();
  const std::uint64_t before_disabled = third->NextSequence();
  sink.RecordApiCall(reb::NativeProbeCategory::kCanvas, "canvas.getImageData");
  assert(third->NextSequence() == before_disabled && third->ClosedTakes() == 0);
  static_cast<void>(Drain(*third));
  std::cout << "PASS the sink takes each sequence number from its queue, counts the ones a full "
               "ring refused, continues the numbering across configurations from the number the "
               "browser's close returned, issues none and sends none once the browser ends the "
               "stream (counting each in the closed queue), and issues none while disabled\n";
}

}  // namespace
