// Production NativeProbeHost guest boundary against the production sink.
// Content, Mojo and shared memory are narrow adapters, not a Brave runtime.
struct RecordingProbeClient final : reb::mojom::NativeProbeClient {
  void Configure(std::uint64_t,
                 std::uint64_t,
                 std::uint64_t,
                 bool,
                 base::UnsafeSharedMemoryRegion queue_region,
                 std::uint64_t epoch,
                 const std::string&,
                 const std::vector<std::uint8_t>& js_dispatch_sites,
                 std::optional<mojo_base::BigBuffer> js_invocation_sites,
                 bool js_invocation_digests,
                 bool capture_request_content,
                 bool capture_browser_internal,
                 bool complete_recording) override {
    ++configured;
    request_content = capture_request_content;
    browser_internal = capture_browser_internal;
    recording = complete_recording;
    configured_epoch = epoch;
    region = std::move(queue_region);
    js_sites = js_dispatch_sites;
    // A flag and a plain vector, not an optional: GCC 15 reports the
    // optional's reassignment from a BigBuffer as maybe-uninitialized.
    has_invocation_sites = js_invocation_sites.has_value();
    invocation_sites.clear();
    if (js_invocation_sites)
      invocation_sites.assign(js_invocation_sites->begin(), js_invocation_sites->end());
    invocation_digests = js_invocation_digests;
  }
  void SetWasmSampleBudget(const std::vector<std::uint8_t>&) override {}
  void ResetWasmSampleBudgets() override {}
  void UpdateJsInvocationSites(mojo_base::BigBuffer records) override {
    invocation_revisions.emplace_back(records.begin(), records.end());
  }
  void SetDebuggerWatchScope(reb::mojom::NativeWatchScopePtr) override { ++watch_scopes; }
  void Disable() override { ++disabled; }
  void NativeGuestModuleStatus(std::uint64_t epoch, std::uint64_t token, bool accepted) override {
    verdicts.push_back({epoch, token, accepted});
  }
  void NativeStackArtifactRefused(std::uint64_t creator) override {
    refused_stacks.push_back(creator);
  }
  void ReleaseArtifactCredit(std::uint64_t bytes) override { released_credit.push_back(bytes); }
  void NativeSourceArtifactSettled(std::uint64_t creator, bool stored) override {
    settled_sources.emplace_back(creator, stored);
  }
  std::vector<std::pair<std::uint64_t, bool>> settled_sources;
  void GrantRecordingRings(std::uint64_t session_id, std::vector<base::File> rings) override {
    ring_grants.push_back({session_id, rings.size()});
  }
  struct RingGrant {
    std::uint64_t session_id;
    std::size_t rings;
  };
  std::vector<RingGrant> ring_grants;
  std::vector<std::uint64_t> refused_stacks;
  std::vector<std::uint64_t> released_credit;
  struct Verdict {
    std::uint64_t epoch, token;
    bool accepted;
  };
  std::uint64_t configured_epoch = 0;
  unsigned configured = 0, disabled = 0, watch_scopes = 0;
  bool request_content = false, browser_internal = false, recording = false;
  std::vector<Verdict> verdicts;
  base::UnsafeSharedMemoryRegion region;
  std::vector<std::uint8_t> js_sites;
  bool has_invocation_sites = false;
  std::vector<std::uint8_t> invocation_sites;
  std::vector<std::vector<std::uint8_t>> invocation_revisions;
  bool invocation_digests = false;
};

void NativeProbeHostGuestBoundary(reb::ArtifactReceiver& receiver) {
  record_corpus = false;
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  transfers.clear();
  const std::vector<std::uint8_t> module{0, 97, 115, 109, 1, 0, 0, 0, 14, 1, 0, 0}, code{7, 8, 9};
  const std::string recipe = "{\"host\":1}";
  auto adapter = std::make_shared<reb::NativeWasmGuestAdapter>();
  adapter->json = recipe;
  adapter->module_sha256 = reb::NativeGuestDigest(module);
  adapter->recipe_sha256 = reb::NativeGuestDigest(
      std::span(reinterpret_cast<const std::uint8_t*>(recipe.data()), recipe.size()));
  adapter->sites[0].function_index = 1;
  adapter->sites[0].dispatch_module_offset = 8;
  adapter->sites[1].function_index = 2;  // A second dispatcher of the same module.
  adapter->sites[1].dispatch_module_offset = 9;
  adapter->site_count = 2;
  adapter->sample_limit = 16;
  reb::test_guest_adapter = adapter;

  const auto mask = kMask | reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kCanvas);
  auto& session = reb::NativeProbeSession::Get();
  session.active = true;
  session.id = kSession;
  session.mask = mask;
  session.expires = 200;
  session.adapter_json = recipe;
  session.emitted = [](const NativeProbeEvent& event) { Emit(event); };
  Configure(kSession, mask);
  events.clear();

  auto& process = content::RenderProcessHost::Instance();
  content::RenderFrameHost frame;
  frame.frame = {3, 5};
  frame.document = {11, 12};
  process.frames = {&frame};
  const std::uint64_t frame_id = std::rotl(std::uint64_t{3}, 17) ^ std::uint64_t{5};

  RecordingProbeClient client;
  reb::NativeProbeHost host(session, 1);
  host.BindClient({&client});
  Check(client.configured_epoch != 0, "Binding an active session configures the renderer");
  const auto epoch = client.configured_epoch;

  NativeProbeEvent invocation, dispatch;
  auto& d = dispatch.header;
  d.category = reb::NativeProbeCategory::kVm;
  d.type = NativeProbeType::kWasmGuestDispatch;
  d.session_id = kSession;
  d.process_id = 123;
  d.thread_id = 7;
  d.frame_id = frame_id;
  d.sequence_number = 501;
  d.parent_event_id = 500;
  d.monotonic_time_ns = 100;
  d.payload_size = 128;
  invocation.header = d;
  invocation.header.type = NativeProbeType::kWasmGuestInvocation;
  invocation.header.sequence_number = 500;
  invocation.header.parent_event_id = 0;
  reb::NativeGuestPut(dispatch.inline_payload, 0, 1, 2);
  reb::NativeGuestPut(dispatch.inline_payload, 2, 128, 2);
  reb::NativeGuestPut(dispatch.inline_payload, 4, 1, 4);
  reb::NativeGuestPut(dispatch.inline_payload, 8, 8, 4);
  reb::NativeGuestPut(dispatch.inline_payload, 24, 20, 8);
  reb::NativeGuestPut(dispatch.inline_payload, 32, 30, 8);
  reb::NativeGuestPut(dispatch.inline_payload, 72, code.size(), 4);
  reb::NativeGuestPut(dispatch.inline_payload, 92, 7, 4);
  reb::NativeGuestPut(invocation.inline_payload, 0, reb::kNativeWasmGuestInvocationVersion, 2);
  reb::NativeGuestPut(invocation.inline_payload, 2, 128, 2);
  reb::NativeGuestPut(invocation.inline_payload, 4, 1, 4);
  reb::NativeGuestPut(invocation.inline_payload, 8, 20, 8);
  reb::NativeGuestPut(invocation.inline_payload, 16, 30, 8);
  for (std::size_t n = 0; n < 32; ++n) {
    dispatch.inline_payload[96 + n] = static_cast<std::byte>(adapter->recipe_sha256[n]);
    invocation.inline_payload[32 + n] = static_cast<std::byte>(adapter->recipe_sha256[n]);
  }
  const auto record = [](const NativeProbeEvent& event) {
    std::vector<std::uint8_t> bytes(sizeof(event));
    std::memcpy(bytes.data(), &event, sizeof(event));
    return bytes;
  };
  const auto send = [&](std::span<const std::uint8_t> module_bytes, const std::string& json) {
    host.CaptureNativeGuest(epoch, record(invocation), record(dispatch), 10, 11, 12,
                            "fixture://host-guest", json, mojo_base::BigBuffer(module_bytes),
                            mojo_base::BigBuffer(code), module_bytes.size());
  };
  const auto released = [&] { return std::exchange(client.released_credit, {}); };
  const auto gap_for = [&](std::uint64_t sequence, std::string_view reason) {
    return std::any_of(events.begin(), events.end(), [&](const auto& e) {
      return e.header.type == NativeProbeType::kGap && e.header.process_id == 123 &&
             e.header.sequence_number == sequence && Payload(e) == reason;
    });
  };

  send(module, "{\"other\":1}");
  Check(transfers.empty() && gap_for(501, "native_guest_adapter_mismatch") &&
            client.verdicts.size() == 1 && !client.verdicts.back().accepted &&
            client.verdicts.back().token == 501,
        "Adapter mismatch is an explicit gap and a module rejection");
  Check(released() == std::vector<std::uint64_t>{module.size()},
        "A refused guest module returns its credit");
  frame.document = {11, 99};
  d.sequence_number = 502;
  send(module, recipe);
  Check(transfers.empty() && gap_for(502, "native_guest_document_unavailable") &&
            client.verdicts.size() == 2 && client.verdicts.back().token == 502,
        "Missing owning document is an explicit gap and a module rejection");
  frame.document = {11, 12};
  d.sequence_number = 503;
  auto corrupt = module;
  corrupt[11] = 9;
  send(corrupt, recipe);
  Check(transfers.empty() && gap_for(503, "native_guest_module_mismatch"),
        "Module digest mismatch is explicit");
  d.sequence_number = 504;
  send({}, recipe);
  Check(transfers.empty() && gap_for(504, "native_guest_module_unbound") &&
            client.verdicts.size() == 3,
        "An empty module never produces a verdict");
  Check(released() == std::vector<std::uint64_t>{module.size(), corrupt.size()},
        "Every refused guest module returns its credit; an empty one was charged none");
  d.sequence_number = 505;
  send(module, recipe);
  Check(transfers.size() == 3, "A valid capture reaches the production sink");
  Check(released() == std::vector<std::uint64_t>{module.size()},
        "A captured guest module returns its credit once the browser copied it");
  while (!transfers.empty())
    Receive(receiver, transfers.begin()->first);
  Check(client.verdicts.size() == 4 && client.verdicts.back().accepted &&
            client.verdicts.back().token == 505 && client.verdicts.back().epoch == epoch,
        "Accepted module binding is reported back to the renderer");

  auto api = dispatch;
  api.header.category = reb::NativeProbeCategory::kCanvas;
  api.header.type = NativeProbeType::kApiCall;
  api.header.sequence_number = 506;
  api.header.parent_event_id = 505;
  api.header.payload_size = 0;
  api.inline_payload = {};
  host.CaptureNativeGuestHost(epoch, record(api));
  Check(events.back().header.sequence_number == 506 &&
            events.back().header.parent_event_id == 505 && events.back().header.tab_id == 1,
        "Host keeps its exact parent and tab");
  const auto before_malformed = events.size();
  api.header.process_id = 999;
  api.header.sequence_number = 507;
  host.CaptureNativeGuestHost(epoch, record(api));
  api.header.sequence_number = 508;
  host.CaptureNativeGuestHost(epoch, record(api));
  Check(events.size() == before_malformed + 1 &&
            Payload(events.back()) == "native_guest_host_malformed",
        "Foreign host identity has one bounded marker");

  // A dispatch at site 1 is admitted only from an activation whose marker
  // names site 1; both sites count against the one browser sample budget.
  invocation.header.sequence_number = 510;
  d.sequence_number = 511;
  d.parent_event_id = 510;
  reb::NativeGuestPut(invocation.inline_payload, 4, 2, 4);
  reb::NativeGuestPut(invocation.inline_payload, 16, 31, 8);
  reb::NativeGuestPut(dispatch.inline_payload, 4, 2, 4);
  reb::NativeGuestPut(dispatch.inline_payload, 8, 9, 4);
  reb::NativeGuestPut(dispatch.inline_payload, 32, 31, 8);
  send({}, recipe);
  Check(transfers.empty() && gap_for(511, "native_guest_capture_invalid"),
        "A site 1 dispatch under a site 0 marker is an explicit gap");
  reb::NativeGuestPut(invocation.inline_payload, 80, 1, 4);
  d.sequence_number = 512;
  send({}, recipe);
  Check(transfers.size() == 1 && !gap_for(512, "native_guest_capture_invalid"),
        "A site 1 dispatch under its own marker reaches the production sink");
  while (!transfers.empty())
    Receive(receiver, transfers.begin()->first);
  Check(std::any_of(events.begin(), events.end(),
                    [](const auto& e) {
                      return e.header.sequence_number == 510 &&
                             e.inline_payload[80] == std::byte{1};
                    }),
        "The published marker keeps its site");
  const auto stale = events.size();
  d.sequence_number = 509;
  host.CaptureNativeGuest(epoch + 1, record(invocation), record(dispatch), 10, 11, 12,
                          "fixture://host-guest", recipe, mojo_base::BigBuffer(module),
                          mojo_base::BigBuffer(code), module.size());
  Check(events.size() == stale && transfers.empty(),
        "A retired configuration's capture is discarded like its queue records");
  released();
  Check(released().empty(), "Nothing else returned credit");

  // Physical call_indirect through the production host: stale epochs and
  // invalid resolutions are discarded, a missing document is one bounded gap.
  const std::vector<std::uint8_t> indirect_module{0, 97, 115, 109, 1, 0, 0, 0, 0x11, 0, 0};
  const auto indirect = [&](std::uint64_t capture_epoch, std::uint64_t sequence,
                            std::uint32_t resolution, std::uint32_t callee) {
    host.CaptureWasmIndirect(capture_epoch, kSession, sequence, 100, 123, 7, frame_id, 10, 11, 12,
                             1, 8, 0, 4, callee, resolution, 0, 0, 0, "fixture://host-indirect", 0,
                             mojo_base::BigBuffer(indirect_module), indirect_module.size());
  };
  const auto before_indirect = events.size();
  indirect(epoch + 1, 600, 0, 2);
  indirect(epoch, 601, 5, 0);
  Check(events.size() == before_indirect + 1 &&
            gap_for(601, "native_wasm_indirect_limit_or_invalid") && transfers.empty(),
        "A retired epoch is discarded; an unknown resolution fills its own slot");
  Check(released() == std::vector<std::uint64_t>(2, indirect_module.size()),
        "A discarded or refused call_indirect module returns its credit");
  frame.document = {11, 99};
  indirect(epoch, 602, 0, 2);
  indirect(epoch, 603, 0, 2);
  Check(gap_for(602, "native_wasm_indirect_document_unavailable") &&
            gap_for(603, "native_wasm_indirect_document_unavailable") &&
            events.size() == before_indirect + 3 && transfers.empty(),
        "Each observation without its owning document fills its own slot");
  frame.document = {11, 12};
  indirect(epoch, 604, 0, 2);
  Check(transfers.size() == 1, "A valid call_indirect observation reaches the production sink");
  Check(released() == std::vector<std::uint64_t>(3, indirect_module.size()),
        "A captured call_indirect module returns its credit like the refused ones");
  Receive(receiver, transfers.begin()->first);
  Check(std::any_of(events.begin(), events.end(),
                    [](const auto& e) {
                      return e.header.type == NativeProbeType::kWasmIndirectObservation &&
                             e.header.sequence_number == 604 && e.header.tab_id == 1;
                    }),
        "The host keeps the observation's own sequence and tab");
  // The renderer paces each function; the host only filters. A missing
  // document, a module that is not a call_indirect, and a denied function
  // are each refused in their own slot.
  const auto capture_indirect = [&](std::uint64_t sequence,
                                    const std::vector<std::uint8_t>& bytes) {
    host.CaptureWasmIndirect(epoch, kSession, sequence, 100, 123, 7, frame_id, 10, 11, 12, 9, 8, 0,
                             4, 2, 0, 0, 0, 0, "fixture://host-indirect", 0,
                             mojo_base::BigBuffer(bytes), bytes.size());
  };
  frame.document = {11, 99};
  capture_indirect(605, indirect_module);
  Check(gap_for(605, "native_wasm_indirect_document_unavailable") && transfers.empty(),
        "A missing document is refused");
  frame.document = {11, 12};
  capture_indirect(606, std::vector<std::uint8_t>{1, 2, 3, 4});
  Check(gap_for(606, "native_wasm_indirect_module_invalid") && transfers.empty(),
        "An invalid module is refused");
  session.wasm_budget = {};
  session.wasm_budget.function_deny_count = 1;
  session.wasm_budget.function_deny[0] = 9;
  capture_indirect(607, indirect_module);
  Check(gap_for(607, "native_wasm_indirect_browser_filtered") && transfers.empty(),
        "A denied function is filtered by the host whatever the renderer sent");
  session.wasm_budget = {};
  capture_indirect(608, indirect_module);
  Check(std::any_of(events.begin(), events.end(),
                    [](const auto& e) {
                      return e.header.type == NativeProbeType::kWasmIndirectObservation &&
                             e.header.sequence_number == 608;
                    }),
        "Refusals spend nothing a later valid record needs");
  host.CaptureWasmExecution(epoch, kSession, 610, 100, 123, 7, frame_id, 10, 11, 12, 4, 9, 8, 0, 0,
                            1, 0, 3, 2, 0, 0, "fixture://host-indirect", 0,
                            mojo_base::BigBuffer(indirect_module), indirect_module.size());
  const auto trap = std::find_if(events.begin(), events.end(), [](const auto& event) {
    return event.header.type == reb::NativeProbeType::kWasmExecutionOutcome &&
           event.header.sequence_number == 610;
  });
  reb::WasmExecutionOutcomePayload trap_payload;
  Check(trap != events.end() &&
            reb::DecodeWasmExecutionOutcomePayload(trap->inline_payload, trap_payload) &&
            trap_payload.reason ==
                static_cast<std::uint8_t>(reb::WasmExecutionReason::kSignatureMismatch) &&
            trap_payload.function_index == 9,
        "The host publishes a signature-mismatch trap for a resolved entry");
  host.CaptureWasmExecution(epoch, kSession, 611, 100, 123, 7, frame_id, 10, 11, 12, 5, 1, 8, 0, 1,
                            0, 0, 3, 2, 0, 0, "fixture://host-indirect", 0,
                            mojo_base::BigBuffer(std::span<const std::uint8_t>{}), 0);
  const auto still = std::find_if(events.begin(), events.end(), [](const auto& event) {
    return event.header.sequence_number == 611;
  });
  reb::WasmExecutionOutcomePayload still_payload;
  Check(still != events.end() && still->header.artifact_id == trap->header.artifact_id &&
            reb::DecodeWasmExecutionOutcomePayload(still->inline_payload, still_payload) &&
            still_payload.kind ==
                static_cast<std::uint8_t>(reb::WasmExecutionKind::kStillExecuting) &&
            still_payload.reason == 0,
        "An empty still-executing record binds the document's one module");
  released();

  // caller_observed crosses the host. An unwalked record stays version 2.
  // Zero caller bytes are not an observed host, and a named index on an
  // unwalked record is refused instead of being dropped or published.
  const std::vector<std::uint8_t> dispatch_module{0, 97, 115, 109, 1, 0, 0, 0, 0x0e, 1, 0, 0};
  const auto wasm_dispatch = [&](std::uint64_t sequence, bool observed, std::uint8_t kind,
                                 std::uint32_t caller_index) {
    host.CaptureWasmDispatch(epoch, kSession, sequence, 100, 123, 7, frame_id, 10, 11, 12, 1, 8, 0,
                             1, observed, kind, caller_index, 0, 0, 0, "fixture://host-dispatch", 0,
                             mojo_base::BigBuffer(dispatch_module), dispatch_module.size());
  };
  const auto published = [&](std::uint64_t sequence) {
    return std::find_if(events.begin(), events.end(), [&](const auto& event) {
      return event.header.type == NativeProbeType::kWasmDispatchObservation &&
             event.header.sequence_number == sequence;
    });
  };
  wasm_dispatch(700, false, reb::kWasmDirectCallerUnknown, 0);
  Check(transfers.size() == 1, "An unwalked dispatch still transfers its module");
  Receive(receiver, transfers.begin()->first);
  reb::WasmDispatchObservationPayload host_payload;
  const auto unwalked = published(700);
  Check(unwalked != events.end() &&
            reb::DecodeWasmDispatchObservationPayload(unwalked->inline_payload, host_payload) &&
            host_payload.protocol_version == 2 && host_payload.caller_kind == 0 &&
            host_payload.caller_function_index == 0,
        "The host keeps an unwalked record at version 2");
  wasm_dispatch(701, true, reb::kWasmDirectCallerUnknown, 0);
  // The module artifact is already bound, so this observation is published
  // without a second transfer.
  if (!transfers.empty())
    Receive(receiver, transfers.begin()->first);
  const auto host_unknown = published(701);
  Check(host_unknown != events.end() &&
            reb::DecodeWasmDispatchObservationPayload(host_unknown->inline_payload, host_payload) &&
            host_payload.protocol_version == 3 &&
            host_payload.caller_kind == reb::kWasmDirectCallerUnknown &&
            host_payload.caller_function_index == 0,
        "An observed host caller is version 3 unknown, not function 0");
  const auto before_unwalked_index = events.size();
  wasm_dispatch(702, false, reb::kWasmDirectCallerSameInstance, 4);
  Check(transfers.empty() && gap_for(702, "native_wasm_dispatch_limit_or_invalid") &&
            events.size() == before_unwalked_index + 1,
        "A function index on an unwalked record is a gap, not a dropped caller");
  Check(released() == std::vector<std::uint64_t>(3, dispatch_module.size()),
        "Every br_table module, captured, bound or refused, returns its credit");

  // A record that names an earlier record's module carries no bytes. The
  // host resolves the token against the module that record sent in the same
  // document, and the sink joins that artifact without a second transfer.
  const auto module_artifact = published(700)->header.artifact_id;
  const auto bound_dispatch = [&](std::uint64_t sequence, std::uint64_t context,
                                  std::uint64_t token, const std::vector<std::uint8_t>& bytes) {
    host.CaptureWasmDispatch(epoch, kSession, sequence, 100, 123, 7, frame_id, context, 11, 12, 1,
                             8, 0, 1, false, 0, 0, 0, 0, 0, "fixture://host-dispatch", token,
                             mojo_base::BigBuffer(bytes), bytes.size());
  };
  bound_dispatch(703, 10, 700, {});
  Check(transfers.empty() && published(703) != events.end() &&
            published(703)->header.artifact_id == module_artifact,
        "A module token resolves to the bytes its record carried");
  bound_dispatch(704, 10, 999, {});
  bound_dispatch(705, 10, 700, dispatch_module);
  bound_dispatch(706, 14, 700, {});
  Check(transfers.empty() && gap_for(704, "native_wasm_dispatch_module_unbound") &&
            gap_for(705, "native_wasm_dispatch_module_unbound") &&
            gap_for(706, "native_wasm_dispatch_module_unbound"),
        "An unknown token, a token with bytes, and another context's token are explicit gaps");
  Check(released() == std::vector<std::uint64_t>{dispatch_module.size()},
        "A refused token with bytes returns their credit, and a bare token has none to return");

  // The host counts each stream per second on its own clock, as a ceiling a
  // renderer that ignores its own pacing cannot pass. A new window reopens it.
  const auto saved_expires = session.expires;
  constexpr std::int64_t kWindow = 1'000'000'000;
  base::test_now_ns += kWindow;
  const auto far_expiry = static_cast<std::uint64_t>(base::test_now_ns) + 10 * kWindow;
  session.expires = far_expiry;
  NativeArtifactCaptureSink::Get().SetEmitter(Emit, kSession, mask, far_expiry);
  bound_dispatch(9'999, 10, 0, dispatch_module);
  Receive(receiver, transfers.begin()->first);
  const auto before_window = events.size();
  for (std::uint64_t index = 1; index < 2048; ++index)
    bound_dispatch(10'000 + index, 10, 9'999, {});
  Check(published(9'999) != events.end() && events.size() == before_window + 2047 &&
            published(12'047) != events.end(),
        "A window admits twice the renderer's dispatch budget");
  bound_dispatch(12'048, 10, 9'999, {});
  Check(gap_for(12'048, "native_wasm_dispatch_browser_budget_incomplete"),
        "A record past the browser window ceiling fills its own slot");
  base::test_now_ns += kWindow;
  bound_dispatch(12'049, 10, 9'999, {});
  Check(published(12'049) != events.end(), "The next window admits records again");
  Check(released() == std::vector<std::uint64_t>{dispatch_module.size()},
        "Only the window's one module transfer charged credit");
  // Every record removes the ceiling with the renderer's pacing.
  session.wasm_budget = {};
  session.wasm_budget.every_record = true;
  const auto before_every = events.size();
  for (std::uint64_t index = 0; index < 3 * 2048; ++index)
    bound_dispatch(13'000 + index, 10, 9'999, {});
  Check(
      events.size() == before_every + 3 * 2048 && published(13'000 + 3 * 2048 - 1) != events.end(),
      "Every record admits three windows' worth in one window, each published");

  // A renderer thread's batch: each record is handled as its own message
  // was, in the batch's order, under the batch's epoch.
  const auto dispatch_record = [&](std::uint64_t sequence) {
    return reb::mojom::NativeWasmRecord::NewDispatch(reb::mojom::NativeWasmDispatchRecord::New(
        kSession, sequence, 100, 123, 7, frame_id, 10, 11, 12, 1, 8, 0, 1, false, 0, 0, 0, 0, 0,
        "fixture://host-dispatch", 9'999, mojo_base::BigBuffer(std::span<const std::uint8_t>{}),
        0));
  };
  std::vector<reb::mojom::NativeWasmRecordPtr> batch;
  batch.push_back(dispatch_record(20'000));
  batch.push_back(
      reb::mojom::NativeWasmRecord::NewExecution(reb::mojom::NativeWasmExecutionRecord::New(
          kSession, 20'001, 100, 123, 7, frame_id, 10, 11, 12, 5, 1, 8, 0, 1, 0, 0, 3, 2, 0, 0,
          "fixture://host-indirect", 0, mojo_base::BigBuffer(std::span<const std::uint8_t>{}), 0)));
  batch.push_back(dispatch_record(20'002));
  batch.push_back(dispatch_record(20'003));
  const auto before_batch = events.size();
  host.CaptureWasmRecords(epoch, std::move(batch));
  const auto position = [&](std::uint64_t sequence) {
    return std::find_if(events.begin() + static_cast<std::ptrdiff_t>(before_batch), events.end(),
                        [&](const auto& e) { return e.header.sequence_number == sequence; }) -
           events.begin();
  };
  Check(events.size() == before_batch + 4 && position(20'000) < position(20'001) &&
            position(20'001) < position(20'002) && position(20'002) < position(20'003) &&
            events[static_cast<std::size_t>(position(20'001))].header.type ==
                reb::NativeProbeType::kWasmExecutionOutcome,
        "A batch publishes each record in its order");
  std::vector<reb::mojom::NativeWasmRecordPtr> retired;
  retired.push_back(dispatch_record(20'004));
  host.CaptureWasmRecords(epoch + 1, std::move(retired));
  Check(events.size() == before_batch + 4,
        "A retired configuration's batch is discarded like its single records");
  session.wasm_budget = {};
  session.expires = saved_expires;
  Configure(kSession, mask);
  host.Disable();
  session.active = false;
  session.emitted = {};
  reb::test_guest_adapter = nullptr;
  process.frames.clear();
  std::cout << "PASS production NativeProbeHost guest refusals as explicit gaps, module verdicts "
               "to the renderer, exact host parents and bounded malformed markers\n";
}

#include "probe_host_exit_test.h"
#include "probe_host_hostile_test.h"
#include "probe_host_last_counts_test.h"
#include "probe_host_recording_test.h"
#include "probe_host_renderer_test.h"
#include "probe_host_stream_end_test.h"
#include "probe_host_tab_links_test.h"
#include "session_expiry_test.h"
