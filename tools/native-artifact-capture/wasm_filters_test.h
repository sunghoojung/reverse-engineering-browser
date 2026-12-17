// Native Wasm dispatch, direct caller, call_indirect and sample budget records
// through the production artifact sink and receiver. Included by main.cc
// inside its anonymous namespace, after the shared helpers it uses.
#pragma once

void NativeWasmDispatch(reb::ArtifactReceiver& receiver) {
  record_corpus = false;
  Configure();
  auto& sink = NativeArtifactCaptureSink::Get();
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  const std::vector<std::uint8_t> module{0, 97, 115, 109, 1, 0, 0, 0, 0x0e, 1, 0, 0};
  reb::NativeWasmDispatchObservation observation;
  observation.header.session_id = kSession;
  observation.header.frame_id = kFrame;
  observation.header.sequence_number = 999;
  observation.header.monotonic_time_ns = 99;
  observation.header.process_id = 123;
  observation.header.thread_id = 7;
  observation.execution_context_id = 81;
  observation.document_token_high = 72;
  observation.document_token_low = 73;
  observation.module_byte_offset = 8;
  observation.selector = 42;
  observation.table_count = 1;
  observation.source_url = "fixture://native-wasm";
  bool current = true;
  const auto count = [] {
    return std::count_if(events.begin(), events.end(), [](const auto& e) {
      return e.header.type == NativeProbeType::kWasmDispatchObservation;
    });
  };
  Check(sink.CaptureGeneratedArtifact(reb::NativeArtifactKind::kWasm,
                                      reb::NativeArtifactCaptureOrigin::kUnknown, 0, 81, kFrame,
                                      observation.source_url, mojo_base::BigBuffer(module)) == 0,
        "Generic unknown origin cannot bypass dedicated validation");
  const auto before = count();
  sink.CaptureWasmDispatch(observation, mojo_base::BigBuffer(module), [&] { return current; });
  Check(transfers.size() == 1 && count() == before,
        "No dispatch record before module acknowledgement");
  const auto id = transfers.begin()->first;
  Receive(receiver, id);
  Check(count() == before + 1, "Accepted exact module emits typed dispatch");
  const auto found = std::find_if(events.rbegin(), events.rend(), [](const auto& e) {
    return e.header.type == NativeProbeType::kWasmDispatchObservation;
  });
  Check(found->header.artifact_id == id && found->header.sequence_number == 999 &&
            found->header.process_id == 123 && found->header.thread_id == 7 &&
            !found->header.navigation_id && !found->header.parent_event_id,
        "Runtime provenance preserved without guest or causal claims");
  reb::WasmDispatchObservationPayload payload;
  Check(reb::DecodeWasmDispatchObservationPayload(found->inline_payload, payload),
        "Payload decodes");
  Check(payload.selector == 42 && payload.module_byte_offset == 8 && payload.table_count == 1,
        "Explicit little endian physical dispatch fields retained");
  observation.header.sequence_number = 1000;
  sink.CaptureWasmDispatch(observation, mojo_base::BigBuffer(module), [&] { return current; });
  Check(transfers.empty() && count() == before + 2 && events.back().header.artifact_id == id,
        "Accepted module is reused, not transferred again, for the same document");
  observation.document_token_low = 74;
  observation.header.sequence_number = 1001;
  sink.CaptureWasmDispatch(observation, mojo_base::BigBuffer(module), [&] { return current; });
  Check(transfers.size() == 1, "Another document gets its own module artifact");
  current = false;
  Receive(receiver, transfers.begin()->first);
  Check(count() == before + 2, "Navigated document cannot emit delayed observation");
  Check(std::any_of(events.begin(), events.end(),
                    [](const auto& e) {
                      return e.header.type == NativeProbeType::kGap &&
                             e.header.sequence_number == 1001 && e.header.process_id == 123;
                    }),
        "Lost observation fills its own sequence slot with a gap");
  current = true;
  observation.document_token_low = 75;
  observation.header.sequence_number = 1002;
  sink.CaptureWasmDispatch(observation, mojo_base::BigBuffer(module), [&] { return current; });
  const auto retired = transfers.begin()->first;
  Configure();
  Receive(receiver, retired);
  Check(count() == before + 2, "Same session reconfiguration retires old acknowledgement");
  observation.table_count = 2;
  sink.CaptureWasmDispatch(observation, mojo_base::BigBuffer(module), [] { return true; });
  Check(transfers.empty(), "Mismatched br_table immediate rejected");
  observation.table_count = 1;
  Configure();
  // The sink keeps what the renderer paced: hundreds of records wait on one
  // module acknowledgement and none is refused for count.
  const auto before_budget = count();
  for (unsigned i = 0; i < 300; ++i) {
    observation.header.sequence_number = 2000 + i;
    observation.sample_index = i;
    sink.CaptureWasmDispatch(observation, mojo_base::BigBuffer(module), [] { return true; });
  }
  Check(transfers.size() == 1 && count() == before_budget,
        "Three hundred observations of one module wait on one artifact");
  while (!transfers.empty())
    Receive(receiver, transfers.begin()->first);
  const auto last_dispatch = std::find_if(events.rbegin(), events.rend(), [](const auto& e) {
    return e.header.type == NativeProbeType::kWasmDispatchObservation;
  });
  Check(count() == before_budget + 300 && last_dispatch != events.rend() &&
            last_dispatch->header.sequence_number == 2299,
        "Every observation is published after one ACK, in order");
  observation.sample_index = 0;
  Configure();
  NativeArtifactSocketClient::Get().connected = false;
  observation.header.sequence_number = 2100;
  sink.CaptureWasmDispatch(observation, mojo_base::BigBuffer(module), [] { return true; });
  NativeArtifactSocketClient::Get().connected = true;
  Check(transfers.empty() &&
            Payload(events.back()) == "native_wasm_dispatch_artifact_unavailable" &&
            events.back().header.sequence_number == 2100,
        "A lost artifact channel fills the observation's own slot");
  // A module larger than one frame streams as the pool drains. When its
  // channel fails partway, every record waiting on it fills its own slot, and
  // a later record can send the module again.
  Configure();
  std::vector<std::uint8_t> streamed(256 * 1024);
  std::ranges::copy(module, streamed.begin());
  const auto slot = [](std::uint64_t sequence) {
    return std::find_if(events.begin(), events.end(), [&](const auto& e) {
      return e.header.sequence_number == sequence && e.header.process_id == 123;
    });
  };
  {
    auto held = reb::NativeArtifactReservation::Acquire(
        sink.memory_pool(), sink.memory_pool().stream_mark(), reb::NativeArtifactPoolUse::kStream);
    for (const std::uint64_t sequence : {2410ULL, 2411ULL}) {
      observation.header.sequence_number = sequence;
      sink.CaptureWasmDispatch(observation, mojo_base::BigBuffer(streamed), [] { return true; });
    }
    Check(transfers.size() == 1 && slot(2410) == events.end() && slot(2411) == events.end(),
          "Records wait on a module the full pool holds back");
    NativeArtifactSocketClient::Get().reject_next = true;
    held.Reset();
    base::SequencedTaskRunner::RunPosted();
  }
  for (const std::uint64_t sequence : {2410ULL, 2411ULL}) {
    Check(slot(sequence) != events.end() &&
              Payload(*slot(sequence)) == "native_wasm_dispatch_artifact_or_document_lost",
          "A module stream that fails partway fills the slot of every record waiting on it");
  }
  observation.header.sequence_number = 2412;
  sink.CaptureWasmDispatch(observation, mojo_base::BigBuffer(streamed), [] { return true; });
  Check(transfers.size() == 1, "A later record sends the failed module again");
  Receive(receiver, transfers.begin()->first);
  Check(slot(2412) != events.end() &&
            slot(2412)->header.type == NativeProbeType::kWasmDispatchObservation,
        "A record is published under the module that was sent again");
  Configure(kSession, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kArtifact));
  sink.CaptureWasmDispatch(observation, mojo_base::BigBuffer(module), [] { return true; });
  Check(transfers.empty(), "Artifact permission alone cannot admit runtime observation");
  std::cout << "PASS native Wasm artifact ACK, physical typed payload, document/generation "
               "retirement and bounds\n";
}

void NativeWasmDirectCaller(reb::ArtifactReceiver& receiver) {
  using reb::WasmDirectCallerFrame;
  const WasmDirectCallerFrame direct_call[] = {{1, 1, true}, {1, 0, true}};
  const auto caller = reb::ResolveWasmDirectCaller(1, 2, direct_call);
  Check(caller.kind == reb::kWasmDirectCallerSameInstance && caller.function_index == 0,
        "Direct call from function 0 into function 1 names caller 0");
  const WasmDirectCallerFrame function_zero[] = {{1, 4, true}, {1, 0, true}};
  const auto zero = reb::ResolveWasmDirectCaller(1, 5, function_zero);
  Check(zero.kind == reb::kWasmDirectCallerSameInstance && zero.function_index == 0,
        "Function index 0 is a real caller, not the unknown sentinel");
  const WasmDirectCallerFrame host_call[] = {{1, 0, true}, {0, -1, false}};
  const auto host = reb::ResolveWasmDirectCaller(1, 2, host_call);
  Check(host.kind == reb::kWasmDirectCallerUnknown && host.function_index == 0,
        "A host frame is unknown rather than a guessed index");
  const WasmDirectCallerFrame host_between[] = {{1, 2, true}, {0, -1, false}, {1, 9, true}};
  const auto hidden = reb::ResolveWasmDirectCaller(1, 16, host_between);
  Check(hidden.kind == reb::kWasmDirectCallerUnknown && hidden.function_index == 0,
        "An older same-instance frame behind the host is not the caller");
  const WasmDirectCallerFrame foreign[] = {{1, 2, true}, {2, 9, true}};
  const auto other = reb::ResolveWasmDirectCaller(1, 16, foreign);
  Check(other.kind == reb::kWasmDirectCallerUnknown,
        "Another instance is not this module's caller");
  const WasmDirectCallerFrame tier[] = {{1, 2, true}, {1, 3, false}};
  Check(reb::ResolveWasmDirectCaller(1, 16, tier).kind == reb::kWasmDirectCallerUnknown,
        "A non-Liftoff caller is unknown");
  const WasmDirectCallerFrame past[] = {{1, 2, true}, {1, 16, true}};
  Check(reb::ResolveWasmDirectCaller(1, 16, past).kind == reb::kWasmDirectCallerUnknown,
        "An index past the module's function count is unknown");
  const WasmDirectCallerFrame instance_a[] = {{1, 1, true}, {1, 4, true}};
  const WasmDirectCallerFrame instance_b[] = {{2, 1, true}, {2, 7, true}};
  const auto a = reb::ResolveWasmDirectCaller(1, 8, instance_a);
  const auto b = reb::ResolveWasmDirectCaller(2, 8, instance_b);
  Check(a.kind == reb::kWasmDirectCallerSameInstance && a.function_index == 4 &&
            b.kind == reb::kWasmDirectCallerSameInstance && b.function_index == 7,
        "Two instances keep the caller from their own activation");
  const WasmDirectCallerFrame mixed[] = {{1, 1, true}, {2, 7, true}, {1, 4, true}};
  const auto interleaved = reb::ResolveWasmDirectCaller(1, 8, mixed);
  Check(interleaved.kind == reb::kWasmDirectCallerUnknown && interleaved.function_index == 0,
        "A foreign frame between two same-instance frames is not skipped");

  record_corpus = false;
  Configure();
  auto& sink = NativeArtifactCaptureSink::Get();
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  const std::vector<std::uint8_t> module{0, 97, 115, 109, 1, 0, 0, 0, 0x0e, 1, 0, 0};
  reb::NativeWasmDispatchObservation observation;
  observation.header.session_id = kSession;
  observation.header.frame_id = kFrame;
  observation.header.sequence_number = 5000;
  observation.header.monotonic_time_ns = 99;
  observation.header.process_id = 123;
  observation.header.thread_id = 7;
  observation.execution_context_id = 81;
  observation.document_token_high = 72;
  observation.document_token_low = 90;
  observation.function_index = 1;
  observation.module_byte_offset = 8;
  observation.table_count = 1;
  observation.source_url = "fixture://native-wasm-caller";
  observation.caller_observed = true;
  observation.caller_kind = reb::kWasmDirectCallerSameInstance;
  observation.caller_function_index = 0;
  sink.CaptureWasmDispatch(observation, mojo_base::BigBuffer(module), [] { return true; });
  Check(transfers.size() == 1, "Caller-bearing dispatch still transfers its module");
  Receive(receiver, transfers.begin()->first);
  const auto dispatch = [](std::uint64_t sequence) {
    return std::find_if(events.begin(), events.end(), [&](const auto& event) {
      return event.header.type == NativeProbeType::kWasmDispatchObservation &&
             event.header.sequence_number == sequence;
    });
  };
  const auto same = dispatch(5000);
  Check(same != events.end() && !same->header.parent_event_id,
        "Direct caller is not a parent event");
  reb::WasmDispatchObservationPayload payload;
  Check(reb::DecodeWasmDispatchObservationPayload(same->inline_payload, payload),
        "Same-instance caller payload decodes");
  Check(payload.protocol_version == 3 && payload.function_index == 1 &&
            payload.caller_kind == reb::kWasmDirectCallerSameInstance &&
            payload.caller_function_index == 0,
        "Function B's br_table names direct caller A, including function index 0");
  observation.header.sequence_number = 5001;
  observation.caller_kind = reb::kWasmDirectCallerUnknown;
  observation.caller_function_index = 0;
  sink.CaptureWasmDispatch(observation, mojo_base::BigBuffer(module), [] { return true; });
  const auto unknown = dispatch(5001);
  Check(unknown != events.end() &&
            reb::DecodeWasmDispatchObservationPayload(unknown->inline_payload, payload) &&
            payload.protocol_version == 3 && payload.caller_kind == reb::kWasmDirectCallerUnknown &&
            payload.caller_function_index == 0 && payload.function_index == 1,
        "A host caller stays unknown and does not reuse the previous function index");
  observation.header.sequence_number = 5002;
  observation.caller_function_index = 9;
  sink.CaptureWasmDispatch(observation, mojo_base::BigBuffer(module), [] { return true; });
  Check(dispatch(5002) == events.end() &&
            Payload(events.back()) == "native_wasm_dispatch_module_invalid" &&
            events.back().header.sequence_number == 5002,
        "Unknown with a guessed index is a gap, not function 9");
  observation.header.sequence_number = 5003;
  observation.caller_observed = false;
  observation.caller_kind = reb::kWasmDirectCallerUnknown;
  observation.caller_function_index = 0;
  sink.CaptureWasmDispatch(observation, mojo_base::BigBuffer(module), [] { return true; });
  const auto unwalked = dispatch(5003);
  Check(unwalked != events.end() &&
            reb::DecodeWasmDispatchObservationPayload(unwalked->inline_payload, payload) &&
            payload.protocol_version == 2 && payload.caller_kind == 0 &&
            payload.caller_function_index == 0,
        "An unwalked record stays version 2 and is not a host caller");
  std::cout << "PASS direct-call caller on br_table, host unknown, and separate instance walks\n";
}

void NativeWasmIndirect(reb::ArtifactReceiver& receiver) {
  record_corpus = false;
  Configure();
  auto& sink = NativeArtifactCaptureSink::Get();
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  // br_table with one arm at 8, then call_indirect type 0 table 0 at 12.
  const std::vector<std::uint8_t> module{0, 97, 115, 109, 1, 0, 0, 0, 0x0e, 1, 0, 0, 0x11, 0, 0};
  reb::NativeWasmIndirectObservation observation;
  observation.header.session_id = kSession;
  observation.header.frame_id = kFrame;
  observation.header.sequence_number = 3000;
  observation.header.monotonic_time_ns = 99;
  observation.header.process_id = 123;
  observation.header.thread_id = 7;
  observation.execution_context_id = 81;
  observation.document_token_high = 72;
  observation.document_token_low = 73;
  observation.function_index = 1;
  observation.module_byte_offset = 12;
  observation.slot = 3;
  observation.callee_function_index = 2;
  observation.resolution = reb::NativeWasmIndirectResolution::kResolved;
  observation.source_url = "fixture://native-wasm-indirect";
  reb::NativeWasmDispatchObservation physical;
  physical.header = observation.header;
  physical.header.sequence_number = 3001;
  physical.execution_context_id = 81;
  physical.document_token_high = 72;
  physical.document_token_low = 73;
  physical.module_byte_offset = 8;
  physical.table_count = 1;
  physical.source_url = observation.source_url;
  bool current = true;
  const auto count = [](NativeProbeType type) {
    return std::count_if(events.begin(), events.end(),
                         [type](const auto& e) { return e.header.type == type; });
  };
  const auto indirect = [&] { return count(NativeProbeType::kWasmIndirectObservation); };
  const auto before = indirect();
  const auto before_physical = count(NativeProbeType::kWasmDispatchObservation);
  sink.CaptureWasmIndirect(observation, mojo_base::BigBuffer(module), [&] { return current; });
  Check(transfers.size() == 1 && indirect() == before,
        "No call_indirect record before module acknowledgement");
  sink.CaptureWasmDispatch(physical, mojo_base::BigBuffer(module), [&] { return current; });
  Check(transfers.size() == 1, "br_table and call_indirect share one module artifact");
  const auto id = transfers.begin()->first;
  Receive(receiver, id);
  Check(indirect() == before + 1 &&
            count(NativeProbeType::kWasmDispatchObservation) == before_physical + 1,
        "Accepted module publishes both physical streams");
  const auto found = std::find_if(events.rbegin(), events.rend(), [](const auto& e) {
    return e.header.type == NativeProbeType::kWasmIndirectObservation;
  });
  Check(found->header.artifact_id == id && found->header.sequence_number == 3000 &&
            found->header.category == reb::NativeProbeCategory::kVm &&
            !found->header.navigation_id && !found->header.parent_event_id,
        "call_indirect provenance preserved without causal claims");
  reb::WasmIndirectObservationPayload payload;
  Check(reb::DecodeWasmIndirectObservationPayload(found->inline_payload, payload),
        "Indirect payload decodes");
  Check(payload.protocol_version == 2 && payload.function_index == 1 &&
            payload.module_byte_offset == 12 && payload.table_index == 0 && payload.slot == 3 &&
            payload.callee_function_index == 2 && payload.resolution == 0 &&
            payload.sample_index == 0,
        "Explicit little endian call_indirect fields retained");
  Check(reb::IsValidWasmIndirectObservation(std::bit_cast<reb::EventRecord>(*found)),
        "Broker accepts the produced record");
  observation.header.sequence_number = 3002;
  observation.table_index = 1;
  sink.CaptureWasmIndirect(observation, mojo_base::BigBuffer(module), [] { return true; });
  Check(transfers.empty() && Payload(events.back()) == "native_wasm_indirect_module_invalid",
        "Mismatched table immediate is an explicit omission");
  observation.table_index = 0;
  observation.document_token_low = 74;
  observation.header.sequence_number = 3003;
  sink.CaptureWasmIndirect(observation, mojo_base::BigBuffer(module), [&] { return current; });
  Check(transfers.size() == 1, "Another document gets its own module artifact");
  current = false;
  Receive(receiver, transfers.begin()->first);
  Check(std::any_of(events.begin(), events.end(),
                    [](const auto& e) {
                      return e.header.type == NativeProbeType::kGap &&
                             e.header.sequence_number == 3003 && e.header.process_id == 123;
                    }),
        "A navigated document's observation fills its sequence slot with a gap");
  current = true;
  observation.document_token_low = 73;
  Configure();
  const auto before_budget = indirect();
  for (unsigned i = 0; i < 300; ++i) {
    observation.header.sequence_number = 4000 + i;
    sink.CaptureWasmIndirect(observation, mojo_base::BigBuffer(module), [] { return true; });
  }
  Check(transfers.size() == 1, "Three hundred observations of one module share one artifact");
  physical.header.sequence_number = 4400;
  sink.CaptureWasmDispatch(physical, mojo_base::BigBuffer(module), [] { return true; });
  while (!transfers.empty())
    Receive(receiver, transfers.begin()->first);
  Check(indirect() == before_budget + 300, "Every observation is published after one ACK");
  Check(std::any_of(events.begin(), events.end(),
                    [](const auto& e) {
                      return e.header.type == NativeProbeType::kWasmDispatchObservation &&
                             e.header.sequence_number == 4400;
                    }),
        "br_table observation of the same module shares the pending artifact");
  // A record still waiting for its module ACK becomes a gap before expiry.
  auto& runner = *base::SequencedTaskRunner::GetCurrentDefault();
  runner.tasks.clear();
  Configure();
  observation.header.sequence_number = 4200;
  sink.CaptureWasmIndirect(observation, mojo_base::BigBuffer(module), [] { return true; });
  Check(transfers.size() == 1 && runner.tasks.size() == 1, "Pending record and flush scheduled");
  runner.tasks.back().second();
  Check(std::any_of(events.begin(), events.end(),
                    [](const auto& e) {
                      return e.header.type == NativeProbeType::kGap &&
                             e.header.sequence_number == 4200 &&
                             Payload(e) == "native_wasm_dispatch_pending_at_expiry";
                    }),
        "A held call_indirect record is an explicit gap at expiry");
  Receive(receiver, transfers.begin()->first);
  observation.header.sequence_number = 4201;
  sink.CaptureWasmIndirect(observation, mojo_base::BigBuffer(module), [] { return true; });
  Check(transfers.empty() &&
            events.back().header.type == NativeProbeType::kWasmIndirectObservation &&
            events.back().header.sequence_number == 4201,
        "A module accepted after its observations were flushed is reused, not resent");
  runner.tasks.clear();
  transfers.clear();
  Configure(kSession, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kArtifact));
  sink.CaptureWasmIndirect(observation, mojo_base::BigBuffer(module), [] { return true; });
  Check(transfers.empty(), "Artifact permission alone cannot admit call_indirect observation");
  // Canvas images follow the session's opt-in, whatever the renderer sends.
  Configure(kSession, kMask);
  const std::string image = "data:image/png;base64,AAAA";
  const auto canvas = [&] {
    return sink.CaptureGeneratedArtifact(
        reb::NativeArtifactKind::kCanvasDataUrl, reb::NativeArtifactCaptureOrigin::kCanvasToDataUrl,
        5, 0, kFrame, "canvas://readback",
        mojo_base::BigBuffer(
            std::span(reinterpret_cast<const std::uint8_t*>(image.data()), image.size())));
  };
  Check(canvas() == 0 && transfers.empty() &&
            Payload(events.back()) == "canvas_image_capture_disabled",
        "A Canvas image without the session opt-in is refused explicitly");
  reb::NativeProbeSession::Get().canvas_images = true;
  Check(canvas() != 0 && transfers.size() == 1, "A Canvas image with the session opt-in is kept");
  reb::NativeProbeSession::Get().canvas_images = false;
  transfers.clear();
  // Stack script source follows the session's content mode, whatever the renderer sends.
  const std::string script = "function wrapper(){ return fetch('/x'); }";
  const auto stack_script = [&] {
    return sink.CaptureGeneratedArtifact(
        reb::NativeArtifactKind::kJavaScript, reb::NativeArtifactCaptureOrigin::kStackScript, 5, 7,
        kFrame, "https://app.fixture.test/page.js",
        mojo_base::BigBuffer(
            std::span(reinterpret_cast<const std::uint8_t*>(script.data()), script.size())));
  };
  reb::NativeProbeSession::Get().request_content = false;
  Check(stack_script() == 0 && transfers.empty() &&
            Payload(events.back()) == "stack_script_content_capture_disabled",
        "Stack script source in a Metadata only session is refused explicitly");
  reb::NativeProbeSession::Get().request_content = true;
  Check(stack_script() != 0 && transfers.size() == 1,
        "Stack script source in a content session is kept");
  transfers.clear();
  std::cout << "PASS native Wasm call_indirect artifact ACK, shared module artifact, typed "
               "payload, document retirement, pre-expiry flush and separate budget\n";
}

void NativeWasmSampleBudget(reb::ArtifactReceiver& receiver) {
  record_corpus = false;
  Configure();
  auto& sink = NativeArtifactCaptureSink::Get();
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  const std::vector<std::uint8_t> allowed{0,    97, 115,  109, 1, 0,    0, 0,
                                          0x0e, 2,  0x11, 0,   0, 0x11, 0, 0};
  auto blocked = allowed;
  blocked.push_back(0x7f);
  reb::NativeWasmSampleBudgetPolicy policy;
  policy.samples_per_function = 2;
  policy.module_allow_count = 1;
  policy.module_allow[0] = reb::NativeGuestDigest(allowed);
  sink.SetWasmSampleBudgetPolicy(policy);
  reb::NativeWasmDispatchObservation dispatch;
  dispatch.header.session_id = kSession;
  dispatch.header.frame_id = kFrame;
  dispatch.header.monotonic_time_ns = 99;
  dispatch.header.process_id = 123;
  dispatch.header.thread_id = 7;
  dispatch.execution_context_id = 81;
  dispatch.document_token_high = 72;
  dispatch.document_token_low = 73;
  dispatch.module_byte_offset = 8;
  dispatch.table_count = 2;
  dispatch.selector = 1;
  dispatch.source_url = "fixture://wasm-budget";
  reb::NativeWasmIndirectObservation indirect;
  indirect.header = dispatch.header;
  indirect.execution_context_id = dispatch.execution_context_id;
  indirect.document_token_high = dispatch.document_token_high;
  indirect.document_token_low = dispatch.document_token_low;
  indirect.module_byte_offset = 10;
  indirect.resolution = reb::NativeWasmIndirectResolution::kOutOfBounds;
  indirect.source_url = dispatch.source_url;
  const auto observations = [](NativeProbeType type) {
    return std::count_if(events.begin(), events.end(),
                         [type](const auto& event) { return event.header.type == type; });
  };
  const auto dispatch_count = [&] {
    return observations(NativeProbeType::kWasmDispatchObservation);
  };
  const auto indirect_count = [&] {
    return observations(NativeProbeType::kWasmIndirectObservation);
  };
  const auto before_dispatch = dispatch_count();
  const auto before_indirect = indirect_count();
  dispatch.header.sequence_number = 6000;
  sink.CaptureWasmDispatch(dispatch, mojo_base::BigBuffer(blocked), [] { return true; });
  Check(transfers.empty() && Payload(events.back()) == "native_wasm_dispatch_browser_filtered",
        "A module outside the allowlist does not transfer");
  indirect.header.sequence_number = 6001;
  sink.CaptureWasmIndirect(indirect, mojo_base::BigBuffer(blocked), [] { return true; });
  Check(transfers.empty() && Payload(events.back()) == "native_wasm_indirect_browser_filtered",
        "A module outside the allowlist is filtered on call_indirect too");
  dispatch.header.sequence_number = 6002;
  sink.CaptureWasmDispatch(dispatch, mojo_base::BigBuffer(allowed), [] { return true; });
  Check(transfers.size() == 1, "The allowed module transfers once");
  Receive(receiver, transfers.begin()->first);
  const auto module_artifact = events.back().header.artifact_id;
  Check(dispatch_count() == before_dispatch + 1 && module_artifact != 0,
        "First sample of a function is retained");
  // The renderer paces each function per window. The sink keeps every
  // sample it is sent, well past the policy's samples_per_function.
  for (unsigned index = 0; index < 40; ++index) {
    dispatch.header.sequence_number = 6003 + index;
    dispatch.sample_index = 1 + index;
    sink.CaptureWasmDispatch(dispatch, mojo_base::BigBuffer(allowed), [] { return true; });
  }
  Check(transfers.empty() && dispatch_count() == before_dispatch + 41 &&
            events.back().header.artifact_id == module_artifact,
        "The sink adds no per-function or session cap to paced samples");

  // A record that names an earlier record's module carries only its size
  // and digest. It joins that module's artifact without a second transfer.
  reb::NativeWasmModuleTransfer bound;
  bound.known = true;
  bound.size = allowed.size();
  bound.digest = reb::NativeGuestDigest(allowed);
  dispatch.header.sequence_number = 6050;
  sink.CaptureWasmDispatch(dispatch, bound, [] { return true; });
  Check(transfers.empty() && dispatch_count() == before_dispatch + 42 &&
            events.back().header.artifact_id == module_artifact,
        "A bound br_table record joins the module artifact without bytes");
  indirect.header.sequence_number = 6051;
  sink.CaptureWasmIndirect(indirect, bound, [] { return true; });
  Check(transfers.empty() && indirect_count() == before_indirect + 1 &&
            events.back().header.artifact_id == module_artifact,
        "A bound call_indirect record joins the same artifact");
  // Another document never saw these bytes, so the binding is a gap.
  dispatch.document_token_low = 74;
  dispatch.header.sequence_number = 6052;
  sink.CaptureWasmDispatch(dispatch, bound, [] { return true; });
  Check(transfers.empty() && Payload(events.back()) == "native_wasm_dispatch_module_unbound",
        "A bound record with no artifact in its document is an explicit gap");
  dispatch.document_token_low = 73;
  // Filters apply to a bound record's digest exactly as to its bytes.
  auto bound_blocked = bound;
  bound_blocked.digest = reb::NativeGuestDigest(blocked);
  dispatch.header.sequence_number = 6053;
  sink.CaptureWasmDispatch(dispatch, bound_blocked, [] { return true; });
  Check(transfers.empty() && Payload(events.back()) == "native_wasm_dispatch_browser_filtered",
        "A bound record of a module outside the allowlist is filtered");
  // A bound record must still fit the module it names.
  auto bound_short = bound;
  bound_short.size = 8;
  dispatch.header.sequence_number = 6054;
  sink.CaptureWasmDispatch(dispatch, bound_short, [] { return true; });
  Check(transfers.empty() && Payload(events.back()) == "native_wasm_dispatch_module_invalid",
        "A bound offset past the module's end is refused");

  Configure();
  policy = {};
  policy.function_deny_count = 1;
  policy.function_deny[0] = 3;
  sink.SetWasmSampleBudgetPolicy(policy);
  const auto invalid_dispatch = dispatch_count();
  const auto invalid_indirect = indirect_count();
  dispatch.function_index = 3;
  dispatch.header.sequence_number = 6400;
  sink.CaptureWasmDispatch(dispatch, mojo_base::BigBuffer(allowed), [] { return true; });
  Check(transfers.empty() && Payload(events.back()) == "native_wasm_dispatch_browser_filtered",
        "A denied function is filtered by the browser whatever the renderer sent");
  dispatch.function_index = 4;
  dispatch.header.sequence_number = 6500;
  const std::vector<std::uint8_t> invalid_module{1, 2, 3, 4};
  sink.CaptureWasmDispatch(dispatch, mojo_base::BigBuffer(invalid_module), [] { return true; });
  Check(transfers.empty() && Payload(events.back()) == "native_wasm_dispatch_limit_or_invalid",
        "A short module is an explicit br_table limit gap and does not transfer");
  dispatch.header.sequence_number = 6501;
  sink.CaptureWasmDispatch(dispatch, mojo_base::BigBuffer(allowed), [] { return true; });
  Check(transfers.size() == 1, "The valid module still transfers after the invalid one");
  Receive(receiver, transfers.begin()->first);
  Check(dispatch_count() == invalid_dispatch + 1, "A valid sample follows the refusals");
  indirect.function_index = 4;
  indirect.header.sequence_number = 6502;
  sink.CaptureWasmIndirect(indirect, mojo_base::BigBuffer(invalid_module), [] { return true; });
  Check(transfers.empty() && Payload(events.back()) == "native_wasm_indirect_limit_or_invalid",
        "A short module is an explicit call_indirect limit gap and does not transfer");
  indirect.header.sequence_number = 6503;
  sink.CaptureWasmIndirect(indirect, mojo_base::BigBuffer(allowed), [] { return true; });
  Check(indirect_count() == invalid_indirect + 1 && transfers.empty(),
        "call_indirect shares the module artifact br_table started");
  std::cout << "PASS native Wasm browser filters; module allowlist, function denylist, no "
               "browser sample cap and module tokens bound per document\n";
}
