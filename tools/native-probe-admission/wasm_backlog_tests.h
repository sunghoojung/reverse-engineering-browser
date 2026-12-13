// A renderer whose 256 MiB artifact credit is in use while a hot Wasm loop
// runs (issue #561). A record whose module the credit cannot take takes no
// sequence slot and no sample index, so it leaves no hole to fill. Each stream
// names the shortage once per one-second window, and br_table and
// call_indirect keep the first refusals as overflow identities and count the
// rest, so the records written depend on the window, not on the loop.

std::vector<NativeProbeEvent> backlog_events;
reb::NativeProbeEmitStatus RecordBacklogEvent(const NativeProbeEvent& event,
                                              std::uint64_t) noexcept {
  backlog_events.push_back(event);
  return reb::NativeProbeEmitStatus::kAdmitted;
}
// The harness plays a browser that has copied nothing out yet: content sent
// as an artifact keeps its credit until the test releases it.
void HoldBacklogArtifact(reb::NativeArtifactKind,
                         reb::NativeArtifactCaptureOrigin,
                         std::uint64_t,
                         std::uint64_t,
                         std::uint64_t,
                         std::string_view,
                         std::span<const std::uint8_t>,
                         const reb::NativeRuntimeScript&,
                         std::uint64_t) noexcept {}
std::uint64_t BacklogFrame() noexcept {
  return 8;
}
struct BacklogRecord final {
  std::uint64_t sequence = 0;
  std::uint32_t sample = 0;
  std::size_t module_size = 0;
};
std::vector<BacklogRecord> backlog_dispatches, backlog_indirects, backlog_executions;
bool BacklogDispatch(const reb::NativeWasmDispatchObservation& observation,
                     std::uint64_t) noexcept {
  backlog_dispatches.push_back({observation.header.sequence_number, observation.sample_index,
                                observation.module_bytes.size()});
  return true;
}
bool BacklogIndirect(const reb::NativeWasmIndirectObservation& observation,
                     std::uint64_t) noexcept {
  backlog_indirects.push_back({observation.header.sequence_number, observation.sample_index,
                               observation.module_bytes.size()});
  return true;
}
bool BacklogExecution(const reb::NativeWasmExecutionObservation& observation,
                      std::uint64_t) noexcept {
  backlog_executions.push_back(
      {observation.header.sequence_number, 0, observation.module_bytes.size()});
  return true;
}
// Takes `bytes` of the renderer credit with one artifact nothing reads. The
// credit takes a charge of any size while nothing else waits.
void HoldArtifactCredit(const std::uint64_t bytes) {
  static const std::unique_ptr<std::uint8_t[]> held(
      new std::uint8_t[reb::kNativeRendererArtifactCreditBytes]);
  assert(bytes <= reb::kNativeRendererArtifactCreditBytes);
  sink.CaptureGeneratedArtifact(
      reb::NativeArtifactKind::kWasm, reb::NativeArtifactCaptureOrigin::kWebAssemblyCompile, 7, 8,
      "https://owned.test/held.wasm", std::span<const std::uint8_t>(held.get(), bytes));
}
std::string_view BacklogGapReason(const NativeProbeEvent& event) {
  assert(event.header.type == reb::NativeProbeType::kGap);
  return PayloadText(event);
}

void NativeWasmModuleBacklogIsCoalesced() {
  // kCredit is the renderer artifact credit (compiled_script_tests.h).
  constexpr unsigned kHotLoop = 100'000;
  constexpr std::size_t kRing = reb::kWasmOverflowRingLimit;
  // Identical bytes at different addresses are different modules to the
  // binding, as two compiled modules are: `bound` is carried first, `waiting`
  // never is until the credit frees.
  constexpr std::array<std::uint8_t, 12> bound{0, 97, 115, 109, 1, 0, 0, 0, 0x0e, 2, 0, 0};
  constexpr std::array<std::uint8_t, 12> waiting = bound;
  constexpr std::array<std::uint8_t, 24> indirect_module{
      0, 97, 115, 109, 1, 0, 0, 0, 0x11, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0};
  const auto saved_now = base::test_now_ns.load();
  base::test_now_ns = 50'000'000'000;
  sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
  sink.SetEmitters(&RecordBacklogEvent, &HoldBacklogArtifact, 48, reb::kAllNativeProbeCategoryMask,
                   kForever, false, &BacklogFrame);
  sink.SetNativeWasmDispatchEmitter(&BacklogDispatch);
  sink.SetNativeWasmIndirectEmitter(&BacklogIndirect);
  sink.SetNativeWasmExecutionEmitter(&BacklogExecution);
  sink.ResetNativeWasmSampleBudgets();
  backlog_events.clear();
  backlog_events.reserve(4096);
  backlog_dispatches.clear();
  backlog_indirects.clear();
  backlog_executions.clear();
  const auto dispatch = [&](std::span<const std::uint8_t> module, std::uint32_t selector) {
    sink.RecordNativeWasmDispatch(7, 8, "https://owned.test/module.wasm", module, 0, 8, selector, 2,
                                  9, 10);
  };
  reb::NativeWasmIndirectObservation indirect;
  indirect.header.frame_id = 8;
  indirect.execution_context_id = 7;
  indirect.document_token_high = 9;
  indirect.document_token_low = 10;
  indirect.source_url = "https://owned.test/indirect.wasm";
  indirect.module_bytes = indirect_module;
  indirect.module_byte_offset = 8;
  indirect.function_index = 1;
  indirect.slot = 1;
  indirect.callee_function_index = 2;
  indirect.resolution = reb::NativeWasmIndirectResolution::kResolved;
  assert(reb::IsValidNativeWasmIndirectInput(indirect));
  const auto trap = [&](std::span<const std::uint8_t> module) {
    sink.NoteWasmHostCallEntered(true, true, 4);
    sink.ReportWasmTrap(reb::NativeWasmExecutionReason::kSignatureMismatch,
                        reb::NativeWasmExecutionBounds::kNone, true, 4, true, 20, 7, 8,
                        "https://owned.test/indirect.wasm", 9, 10, module);
  };

  // One record carries `bound`, then the whole credit is in use.
  dispatch(bound, 1);
  assert(backlog_dispatches.size() == 1 && backlog_dispatches[0].module_size == bound.size() &&
         backlog_dispatches[0].sample == 0 && backlog_events.empty());
  HoldArtifactCredit(kCredit - bound.size());
  // A record of this window that names a module already carried needs no
  // credit and is kept.
  dispatch(bound, 2);
  assert(backlog_dispatches.size() == 2 && backlog_dispatches[1].module_size == 0 &&
         backlog_dispatches[1].sample == 1 && backlog_events.empty());

  // Hot loops on every stream with a module the credit cannot take.
  trap(indirect_module);  // Makes this thread's host call state outside the count.
  const auto gaps_before_loops = backlog_events.size();
  assert(gaps_before_loops == 1 &&
         BacklogGapReason(backlog_events[0]) == "native_wasm_execution_module_backlog");
  const auto allocations_before = allocations.load();
  for (unsigned i = 0; i < kHotLoop; ++i)
    dispatch(waiting, 1000U + i);
  for (unsigned i = 0; i < kHotLoop; ++i)
    sink.RecordNativeWasmIndirect(indirect);
  for (unsigned i = 0; i < kHotLoop; ++i)
    trap(indirect_module);
  // Bounded work per refusal: nothing is allocated, nothing reaches the
  // browser, and no sequence number or sample index is spent.
  assert(allocations.load() == allocations_before);
  assert(backlog_dispatches.size() == 2 && backlog_indirects.empty() && backlog_executions.empty());
  // Per stream one named gap, then the overflow ring for the streams that
  // keep one. The execution stream named its window before the loops.
  assert(backlog_events.size() == gaps_before_loops + 2 * (1 + kRing));
  std::size_t at = gaps_before_loops;
  assert(BacklogGapReason(backlog_events[at++]) == "native_wasm_dispatch_module_backlog");
  for (std::size_t ring = 0; ring < kRing; ++ring) {
    const auto identity = ReadDispatchOverflow(backlog_events[at++]);
    assert(identity.kind == reb::kWasmOverflowKindIdentity && identity.ring_index == ring &&
           identity.selector == 1000U + ring && identity.module_byte_offset == 8 &&
           identity.arm_count == 2 && identity.omitted_count == 0);
  }
  assert(BacklogGapReason(backlog_events[at++]) == "native_wasm_indirect_module_backlog");
  for (std::size_t ring = 0; ring < kRing; ++ring) {
    const auto identity = ReadIndirectOverflow(backlog_events[at++]);
    assert(identity.kind == reb::kWasmOverflowKindIdentity && identity.ring_index == ring &&
           identity.function_index == 1 && identity.slot == 1 && identity.omitted_count == 0);
  }

  // The next window publishes each count, then names the shortage once more:
  // the window's records no longer name a module this window carried.
  base::test_now_ns += static_cast<std::int64_t>(reb::kNativeWasmSampleWindowNs);
  const auto closed_at = backlog_events.size();
  for (unsigned i = 0; i < 1000; ++i)
    dispatch(bound, 3);
  assert(backlog_events.size() == closed_at + 2 + 1 + kRing);
  auto omitted = ReadDispatchOverflow(backlog_events[closed_at]);
  assert(omitted.kind == reb::kWasmOverflowKindOmitted &&
         omitted.omitted_count == kHotLoop - kRing);
  const auto indirect_omitted = ReadIndirectOverflow(backlog_events[closed_at + 1]);
  assert(indirect_omitted.kind == reb::kWasmOverflowKindOmitted &&
         indirect_omitted.omitted_count == kHotLoop - kRing);
  assert(BacklogGapReason(backlog_events[closed_at + 2]) == "native_wasm_dispatch_module_backlog");
  for (unsigned i = 0; i < 1000; ++i)
    sink.RecordNativeWasmIndirect(indirect);
  for (unsigned i = 0; i < 1000; ++i)
    trap(indirect_module);
  at = closed_at + 3 + kRing;
  assert(BacklogGapReason(backlog_events[at++]) == "native_wasm_indirect_module_backlog");
  at += kRing;
  assert(BacklogGapReason(backlog_events[at++]) == "native_wasm_execution_module_backlog");
  assert(backlog_events.size() == at && backlog_dispatches.size() == 2);

  // Credit returned to the byte: a refusal neither charged nor released any.
  // With exactly one module's room the next record carries it and the one
  // after is refused again.
  sink.ReleaseArtifactCredit(kCredit - bound.size());
  HoldArtifactCredit(kCredit - 2 * bound.size());
  dispatch(waiting, 4);
  assert(backlog_dispatches.size() == 3 && backlog_dispatches[2].module_size == waiting.size());
  sink.RecordNativeWasmIndirect(indirect);
  assert(backlog_indirects.empty());
  // The kept samples have no hole in their ordinals.
  assert(backlog_dispatches[2].sample == 2);
  sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
  sink.RecordNativeWasmIndirect(indirect);
  trap(indirect_module);
  assert(backlog_indirects.size() == 1 && backlog_indirects[0].sample == 0 &&
         backlog_indirects[0].module_size == indirect_module.size());
  assert(backlog_executions.size() == 1 && backlog_executions[0].module_size == 0);
  const auto next_window_gaps = backlog_events.size();

  // Every sequence number taken in this configuration is a record: no hole
  // for the broker to count as lost, though no refused record filled a slot.
  std::vector<std::uint64_t> sequences;
  for (const auto& event : backlog_events)
    sequences.push_back(event.header.sequence_number);
  for (const auto* records : {&backlog_dispatches, &backlog_indirects, &backlog_executions})
    for (const auto& record : *records)
      sequences.push_back(record.sequence);
  std::sort(sequences.begin(), sequences.end());
  assert(std::adjacent_find(sequences.begin(), sequences.end()) == sequences.end());
  assert(sequences.back() - sequences.front() + 1 == sequences.size());
  // 300,000 refusals in one window and about 3,000 in the next wrote 136
  // records, the same as a short loop would have.
  assert(next_window_gaps == 1 + 2 * (1 + kRing) + 2 + 2 * (1 + kRing) + 1);

  sink.SetNativeWasmDispatchEmitter(nullptr);
  sink.SetNativeWasmIndirectEmitter(nullptr);
  sink.SetNativeWasmExecutionEmitter(nullptr);
  sink.SetEmitters(nullptr, nullptr, 0, 0, 0);
  base::test_now_ns = saved_now;
  std::cout << "PASS Wasm module backlog: " << kHotLoop
            << " refusals per stream wrote one named gap per stream and window, a "
               "bounded overflow ring and the omitted count; no sequence hole, no sample "
               "hole, no allocation and the credit exact to the byte\n";
}

// A refused site of a module past 16 MiB keeps its real offset in the
// identity. V8's largest module bounds that offset, as it does a full
// observation's; every reader checks the same bound (#572).
void NativeWasmBacklogIdentityKeepsAFarOffset() {
  constexpr std::uint32_t kFar = 16U * 1024U * 1024U;
  std::vector<std::uint8_t> module(kFar + 16, 0);
  constexpr std::array<std::uint8_t, 8> magic{0, 97, 115, 109, 1, 0, 0, 0};
  std::copy(magic.begin(), magic.end(), module.begin());
  // br_table at 16 Mi - 1, whose arm count is the next byte (0x0e, 14 arms);
  // that byte is also a br_table, with 2 arms, at 16 Mi.
  module[kFar - 1] = 0x0e;
  module[kFar] = 0x0e;
  module[kFar + 1] = 2;
  module[kFar + 4] = 0x11;  // call_indirect, type 0, table 0
  sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
  sink.SetEmitters(&RecordBacklogEvent, &HoldBacklogArtifact, 50, reb::kAllNativeProbeCategoryMask,
                   kForever, false, &BacklogFrame);
  sink.SetNativeWasmDispatchEmitter(&BacklogDispatch);
  sink.SetNativeWasmIndirectEmitter(&BacklogIndirect);
  sink.ResetNativeWasmSampleBudgets();
  backlog_events.clear();
  backlog_dispatches.clear();
  backlog_indirects.clear();
  HoldArtifactCredit(kCredit - 1);
  sink.RecordNativeWasmDispatch(7, 8, "https://owned.test/far.wasm", module, 3, kFar - 1, 5, 14, 9,
                                10);
  sink.RecordNativeWasmDispatch(7, 8, "https://owned.test/far.wasm", module, 3, kFar, 6, 2, 9, 10);
  reb::NativeWasmIndirectObservation indirect;
  indirect.header.frame_id = 8;
  indirect.execution_context_id = 7;
  indirect.document_token_high = 9;
  indirect.document_token_low = 10;
  indirect.source_url = "https://owned.test/far.wasm";
  indirect.module_bytes = module;
  indirect.module_byte_offset = kFar + 4;
  indirect.function_index = 3;
  indirect.slot = 1;
  indirect.resolution = reb::NativeWasmIndirectResolution::kNull;
  assert(reb::IsValidNativeWasmIndirectInput(indirect));
  sink.RecordNativeWasmIndirect(indirect);
  assert(backlog_dispatches.empty() && backlog_indirects.empty());
  assert(backlog_events.size() == 5);
  assert(BacklogGapReason(backlog_events[0]) == "native_wasm_dispatch_module_backlog");
  const auto last_in_bound = ReadDispatchOverflow(backlog_events[1]);
  const auto far = ReadDispatchOverflow(backlog_events[2]);
  assert(last_in_bound.kind == reb::kWasmOverflowKindIdentity &&
         last_in_bound.module_byte_offset == kFar - 1 && last_in_bound.selector == 5);
  assert(far.kind == reb::kWasmOverflowKindIdentity && far.module_byte_offset == kFar &&
         far.selector == 6 && far.ring_index == 1 && far.function_index == 3);
  assert(BacklogGapReason(backlog_events[3]) == "native_wasm_indirect_module_backlog");
  const auto far_indirect = ReadIndirectOverflow(backlog_events[4]);
  assert(far_indirect.kind == reb::kWasmOverflowKindIdentity &&
         far_indirect.module_byte_offset == kFar + 4 && far_indirect.function_index == 3 &&
         far_indirect.slot == 1);
  sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
  sink.SetNativeWasmDispatchEmitter(nullptr);
  sink.SetNativeWasmIndirectEmitter(nullptr);
  sink.SetEmitters(nullptr, nullptr, 0, 0, 0);
  std::cout << "PASS a refused site past 16 MiB keeps its real module offset in the identity\n";
}

// A guest capture whose module the credit cannot take spends no sample and
// takes no sequence number, and is named once per configuration.
void NativeGuestModuleBacklogIsCoalesced() {
  const std::array<std::uint8_t, 11> module{0, 97, 115, 109, 1, 0, 0, 0, 0x0e, 0, 0};
  const auto adapter = GuestTestAdapter(module);
  sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
  sink.SetEmitters(&RecordGuestQueue, &HoldBacklogArtifact, 49, reb::kAllNativeProbeCategoryMask,
                   kForever, false, &GuestFrame);
  sink.ConfigureNativeWasmGuest(adapter, &GuestCapture, &GuestHost);
  sink.SetNativeWasmGuestRuntime(&GuestContext, nullptr);
  guest_queue_events.clear();
  guest_dispatches.clear();
  guest_invocations.clear();
  guest_module_sizes.clear();
  guest_pc = 0;
  guest_memory[0] = 0x41;
  reb::NativeWasmGuestStateView view{7, 61, 414, 8, 0, 0, nullptr, &GuestRead, &GuestCopy};
  const auto record = [&] {
    sink.RecordNativeWasmGuest(1, 8, "https://owned.test/module.wasm", module, view, 5, 6);
  };
  HoldArtifactCredit(reb::kNativeRendererArtifactCreditBytes);
  for (int n = 0; n < 10'000; ++n)
    record();
  assert(guest_queue_events.size() == 1 && guest_dispatches.empty());
  assert(
      std::string_view(reinterpret_cast<const char*>(guest_queue_events[0].inline_payload.data()),
                       guest_queue_events[0].header.payload_size) == "native_guest_module_backlog");
  // Once the credit frees, the whole sample limit is still there and the
  // first capture carries the module.
  sink.ReleaseArtifactCredit(reb::kNativeRendererArtifactCreditBytes);
  for (int n = 0; n < 3; ++n)
    record();
  assert(guest_dispatches.size() == 3 && guest_module_sizes.front() == module.size() &&
         !GuestQueueHasGap("native_guest_sample_limit"));
  std::vector<std::uint64_t> sequences{guest_queue_events[0].header.sequence_number,
                                       guest_invocations.front().header.sequence_number};
  for (const auto& dispatch : guest_dispatches)
    sequences.push_back(dispatch.header.sequence_number);
  std::sort(sequences.begin(), sequences.end());
  assert(sequences.back() - sequences.front() + 1 == sequences.size() &&
         std::adjacent_find(sequences.begin(), sequences.end()) == sequences.end());
  record();
  assert(guest_dispatches.size() == 3 && GuestQueueHasGap("native_guest_sample_limit"));
  sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
  sink.SetEmitters(nullptr, nullptr, 0, 0, 0);
  sink.SetNativeWasmGuestRuntime(nullptr, nullptr);
  std::cout << "PASS a guest capture the credit refuses spends no sample or sequence number and "
               "is named once per configuration\n";
}

// A spent sample limit is named as the limit even when the next capture
// would also carry a module the credit cannot take.
void NativeGuestSampleLimitIsNamedBeforeBacklog() {
  const std::array<std::uint8_t, 11> module{0, 97, 115, 109, 1, 0, 0, 0, 0x0e, 0, 0};
  const auto adapter = GuestTestAdapter(module);
  sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
  sink.SetEmitters(&RecordGuestQueue, &HoldBacklogArtifact, 56, reb::kAllNativeProbeCategoryMask,
                   kForever, false, &GuestFrame);
  sink.ConfigureNativeWasmGuest(adapter, &GuestCapture, &GuestHost);
  sink.SetNativeWasmGuestRuntime(&GuestContext, nullptr);
  guest_queue_events.clear();
  guest_dispatches.clear();
  guest_invocations.clear();
  guest_module_sizes.clear();
  guest_pc = 0;
  reb::NativeWasmGuestStateView view{7, 80, 414, 8, 0, 0, nullptr, &GuestRead, &GuestCopy};
  for (int n = 0; n < 3; ++n)
    sink.RecordNativeWasmGuest(1, 8, "https://owned.test/module.wasm", module, view, 5, 6);
  assert(guest_dispatches.size() == 3 && !GuestQueueHasGap("native_guest_sample_limit"));
  // All the credit is in use; a new document's capture would need its module.
  HoldArtifactCredit(kCredit - module.size());
  view.invocation_id = 81;
  sink.RecordNativeWasmGuest(1, 8, "https://owned.test/module.wasm", module, view, 5, 7);
  assert(guest_dispatches.size() == 3 && GuestQueueHasGap("native_guest_sample_limit") &&
         !GuestQueueHasGap("native_guest_module_backlog"));
  sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
  sink.SetEmitters(nullptr, nullptr, 0, 0, 0);
  sink.SetNativeWasmGuestRuntime(nullptr, nullptr);
  std::cout << "PASS a spent guest sample limit is named as the limit, not as a module backlog\n";
}
