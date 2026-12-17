// Renderer records the production NativeProbeHost forwards or answers:
// JavaScript dispatch sites, stack refusals, memory-cache reuse targets,
// artifact credit and browser-internal scope. Included by probe_host_test.h
// after RecordingProbeClient and the guest boundary case.
#pragma once

// Native JavaScript dispatch records use the ordinary renderer ring: the host
// forwards the session's site records and drains type 21 with tab attribution.
void NativeProbeHostJsDispatchForwarding() {
  record_corpus = false;
  auto& session = reb::NativeProbeSession::Get();
  session.active = true;
  session.id = kSession;
  session.mask = kMask;
  session.expires = 200;
  session.adapter_json.clear();
  reb::NativeJsDispatchSite site;
  site.source_sha256.fill(7);
  site.source_length = 300;
  site.anchor_offset = 41;
  site.shape = reb::NativeJsDispatchShape::kIndexedCall;
  const auto site_record = reb::EncodeNativeJsDispatchSite(site);
  session.js_sites.assign(site_record.begin(), site_record.end());
  reb::NativeJsInvocationSite invocation_site;
  invocation_site.source_sha256.fill(8);
  invocation_site.source_length = 900;
  invocation_site.anchor_offset = 41;
  const auto invocation_record = reb::EncodeNativeJsInvocationSite(invocation_site);
  session.invocation_sites.emplace(invocation_record.begin(), invocation_record.end());
  session.invocation_digests = true;
  session.request_content = true;
  session.emitted = [](const NativeProbeEvent& event) { Emit(event); };
  Configure(kSession, kMask);
  events.clear();

  auto& process = content::RenderProcessHost::Instance();
  content::RenderFrameHost frame;
  frame.frame = {3, 5};
  frame.document = {11, 12};
  process.frames = {&frame};
  RecordingProbeClient client;
  reb::NativeProbeHost host(session, 1);
  host.BindClient({&client});
  Check(client.js_sites == session.js_sites && client.region.IsValid(),
        "Renderer configuration carries the session's JS dispatch site records");
  Check(client.has_invocation_sites && session.invocation_sites &&
            client.invocation_sites == *session.invocation_sites && client.invocation_digests,
        "Renderer configuration carries the invocation sites and the digest opt-in");
  // A revision reaches the configured renderer as its own message.
  invocation_site.armed = false;
  const auto disarmed = reb::EncodeNativeJsInvocationSite(invocation_site);
  host.UpdateJsInvocationSites(disarmed);
  Check(client.invocation_revisions.size() == 1 && client.invocation_revisions[0][41] == 1,
        "A site revision reaches the configured renderer with its disarmed flag");
  Check(client.request_content, "Renderer configuration carries the request-content gate");

  reb::NativeJsDispatchObservationPayload payload;
  payload.shape = 2;
  payload.selector_kind = 1;
  payload.script_id = 9;
  payload.anchor_offset = 41;
  payload.source_length = 300;
  payload.selector_low32 = 3;
  payload.activation_id = 1;
  payload.source_sha256 = site.source_sha256;
  NativeProbeEvent record;
  record.header.category = reb::NativeProbeCategory::kVm;
  record.header.type = NativeProbeType::kJsDispatchObservation;
  record.header.payload_size = 128;
  record.header.session_id = kSession;
  record.header.process_id = 123;
  record.header.thread_id = 7;
  record.header.frame_id = std::rotl(std::uint64_t{3}, 17) ^ std::uint64_t{5};
  record.header.sequence_number = 601;
  record.header.monotonic_time_ns = 100;
  const auto bytes = reb::EncodeNativeJsDispatchObservationPayload(payload);
  std::copy(bytes.begin(), bytes.end(), record.inline_payload.begin());
  auto mapping = client.region.Map();
  auto* queue = static_cast<reb::NativeProbeQueue*>(mapping.memory());
  Check(queue->TryPush(record), "Renderer ring admits the JS dispatch record");
  host.EventsAvailable();
  Check(events.size() == 1 && events[0].header.type == NativeProbeType::kJsDispatchObservation &&
            events[0].header.tab_id == 1 && events[0].header.sequence_number == 601 &&
            reb::IsValidNativeJsDispatchHeader(events[0].header) &&
            std::equal(bytes.begin(), bytes.end(), events[0].inline_payload.begin()),
        "Host forwards the JS dispatch record unchanged with its tab");
  // An invocation start rides the same ring and is forwarded unchanged.
  reb::NativeJsInvocationStartPayload start;
  start.argument_count = 1;
  start.argument_kinds[0] = 3;
  start.script_id = 9;
  start.anchor_offset = 41;
  start.source_length = 900;
  start.invocation_id = 4;
  start.source_sha256 = invocation_site.source_sha256;
  start.document_id = 77;
  NativeProbeEvent start_record = record;
  start_record.header.type = NativeProbeType::kJsInvocationStart;
  start_record.header.sequence_number = 602;
  start_record.inline_payload = reb::EncodeNativeJsInvocationStartPayload(start);
  Check(queue->TryPush(start_record), "Renderer ring admits the invocation start");
  host.EventsAvailable();
  Check(events.size() == 2 && events[1].header.type == NativeProbeType::kJsInvocationStart &&
            events[1].header.tab_id == 1 &&
            reb::IsValidNativeJsInvocationStartHeader(events[1].header) &&
            events[1].inline_payload == start_record.inline_payload,
        "Host forwards the invocation start unchanged with its tab");
  start_record.header.sequence_number = 603;
  Check(queue->TryPush(start_record), "Renderer ring admits a record before disable");
  queue->BeginSequences(601);
  Check(queue->TakeSequences(3) == 601, "The renderer issued the numbers 601 to 603");
  host.Disable(reb::NativeStreamEndReason::kCleanStop);
  Check(events.size() == 4 && events[2].header.sequence_number == 603,
        "Disable publishes what the renderer already queued");
  Check(IsStreamEnd(events[3], reb::NativeStreamEndReason::kCleanStop, 601, 603, 0, 0, 0, 123),
        "Disable closes the stream with one end record naming the numbers the renderer issued");
  session.active = false;
  session.js_sites.clear();
  session.invocation_sites.reset();
  session.invocation_digests = false;
  session.emitted = {};
  process.frames.clear();
  std::cout << "PASS production NativeProbeHost forwards JS dispatch site records and type 21 "
               "ring records with tab attribution\n";
}

// protocol/native-network-v3.md: queue exclusion counters become cumulative
// reports, and a renderer granted WebUI bindings leaves with what it queued.
// A stack artifact the browser refuses reaches the renderer that claimed it.
void NativeProbeHostStackRefusal() {
  auto& session = reb::NativeProbeSession::Get();
  session.active = true;
  session.id = kSession;
  session.mask = kMask;
  session.expires = 200;
  session.emitted = [](const NativeProbeEvent& event) { Emit(event); };
  Configure(kSession, kMask);
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  transfers.clear();
  RecordingProbeClient client;
  reb::NativeProbeHost host(session, 1);
  host.BindClient({&client});
  const auto capture = [&](const std::uint64_t creator) {
    const std::vector<std::uint8_t> bytes{1, 2, 3};
    host.CaptureGeneratedArtifact(
        static_cast<std::uint16_t>(reb::NativeArtifactKind::kStack),
        static_cast<std::uint16_t>(reb::NativeArtifactCaptureOrigin::kRequestStack), creator, 77,
        kFrame, "reb-stack:sha256-00", mojo_base::BigBuffer(std::span<const std::uint8_t>(bytes)),
        0, false, mojo_base::BigBuffer(std::span<const std::uint8_t>()), 0, 0);
  };
  capture(900);
  Check(transfers.size() == 1 && client.refused_stacks.empty(),
        "An artifact in flight is unjudged");
  NativeArtifactCaptureSink::TransferCompleted(transfers.begin()->first,
                                               reb::NativeArtifactReceiveStatus::kAccepted);
  Check(client.refused_stacks.empty(), "An accepted stack artifact sends no refusal");
  transfers.clear();
  capture(901);
  NativeArtifactCaptureSink::TransferCompleted(transfers.begin()->first,
                                               reb::NativeArtifactReceiveStatus::kIoError);
  Check(client.refused_stacks == std::vector<std::uint64_t>{901},
        "A stack artifact lost after queueing is reported to its renderer");
  transfers.clear();
  NativeArtifactSocketClient::Get().reject_next = true;
  capture(902);
  Check(client.refused_stacks.size() == 2 && client.refused_stacks.back() == 902,
        "A stack artifact the queue refuses is reported to its renderer");
  transfers.clear();
  // Admitted at launch, then given a WebUI page: its content never reaches the
  // sink, though no drain has refused the renderer yet.
  auto& security = *content::ChildProcessSecurityPolicy::GetInstance();
  const unsigned excluded = session.webui_excluded;
  security.webui.insert(1);
  capture(903);
  Check(transfers.empty(), "An artifact from a renderer that became browser-internal is refused");
  Check(session.webui_excluded == excluded + 1, "That renderer is counted once");
  security.webui.clear();
  session.active = false;
  session.emitted = {};
  std::cout << "PASS production NativeProbeHost reports refused stack artifacts to the renderer "
               "and refuses content from a renderer that became browser-internal\n";
}

// A script or module text is answered once the receiver settles it: stored when
// the receiver accepted it, not stored when it refused it, lost it or the queue
// turned it away. The renderer calls a repeat `duplicate` only after `stored`.
void NativeProbeHostSourceSettled() {
  auto& session = reb::NativeProbeSession::Get();
  session.active = true;
  session.id = kSession;
  session.mask = kMask;
  session.expires = 200;
  session.emitted = [](const NativeProbeEvent& event) { Emit(event); };
  Configure(kSession, kMask);
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  transfers.clear();
  RecordingProbeClient client;
  reb::NativeProbeHost host(session, 1);
  host.BindClient({&client});
  const auto capture = [&](reb::NativeArtifactKind kind, reb::NativeArtifactCaptureOrigin origin,
                           const std::uint64_t creator) {
    const std::vector<std::uint8_t> bytes{1, 2, 3};
    host.CaptureGeneratedArtifact(
        static_cast<std::uint16_t>(kind), static_cast<std::uint16_t>(origin), creator, 77, kFrame,
        "https://example.test/a.js", mojo_base::BigBuffer(std::span<const std::uint8_t>(bytes)), 0,
        false, mojo_base::BigBuffer(std::span<const std::uint8_t>()), 0, 0);
  };
  using Settled = std::pair<std::uint64_t, bool>;
  capture(reb::NativeArtifactKind::kJavaScript, reb::NativeArtifactCaptureOrigin::kCompiledScript,
          910);
  Check(transfers.size() == 1 && client.settled_sources.empty(),
        "A text in flight is not answered");
  NativeArtifactCaptureSink::TransferCompleted(transfers.begin()->first,
                                               reb::NativeArtifactReceiveStatus::kAccepted);
  Check(client.settled_sources == std::vector<Settled>{{910, true}},
        "A stored script text is answered stored, once");
  transfers.clear();
  capture(reb::NativeArtifactKind::kWasm, reb::NativeArtifactCaptureOrigin::kWebAssemblyCompile,
          911);
  NativeArtifactCaptureSink::TransferCompleted(transfers.begin()->first,
                                               reb::NativeArtifactReceiveStatus::kIoError);
  Check(client.settled_sources.size() == 2 && client.settled_sources.back() == Settled{911, false},
        "A module the receiver could not store is answered not stored");
  transfers.clear();
  capture(reb::NativeArtifactKind::kJavaScript,
          reb::NativeArtifactCaptureOrigin::kDynamicJavaScript, 912);
  NativeArtifactCaptureSink::TransferCompleted(transfers.begin()->first,
                                               reb::NativeArtifactReceiveStatus::kInvalid);
  Check(client.settled_sources.size() == 3 && client.settled_sources.back() == Settled{912, false},
        "A rejected eval text is answered not stored");
  transfers.clear();
  NativeArtifactSocketClient::Get().reject_next = true;
  capture(reb::NativeArtifactKind::kJavaScript, reb::NativeArtifactCaptureOrigin::kCompiledScript,
          913);
  Check(client.settled_sources.size() == 4 && client.settled_sources.back() == Settled{913, false},
        "A text the queue turns away is answered not stored");
  transfers.clear();
  // Artifacts that are not source texts have no such answer.
  capture(reb::NativeArtifactKind::kWasmError,
          reb::NativeArtifactCaptureOrigin::kWebAssemblyCompile, 914);
  NativeArtifactCaptureSink::TransferCompleted(transfers.begin()->first,
                                               reb::NativeArtifactReceiveStatus::kAccepted);
  Check(client.settled_sources.size() == 4, "Error text is not answered as a source");
  transfers.clear();
  session.active = false;
  session.emitted = {};
  std::cout << "PASS production NativeProbeHost answers a script or module text stored or not "
               "stored, and no other artifact\n";
}

// protocol/native-network-v3.md "Memory-cache reuse": a reuse's target past
// the inline prefix arrives over Mojo after its parent entered the ring. The
// host drains the parent first, then emits the child in the slot the renderer
// took, with the whole target as its request_target artifact.
void NativeProbeHostRendererTargets() {
  auto& session = reb::NativeProbeSession::Get();
  session.active = true;
  session.id = kSession;
  session.mask = kMask;
  session.expires = 200;
  session.request_content = true;
  session.emitted = [](const NativeProbeEvent& event) { Emit(event); };
  Configure(kSession, kMask);
  events.clear();
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  transfers.clear();
  RecordingProbeClient client;
  reb::NativeProbeHost host(session, 1);
  host.BindClient({&client});
  auto mapping = client.region.Map();
  auto* queue = static_cast<reb::NativeProbeQueue*>(mapping.memory());
  const std::string target = "/" + std::string(299, 'q') + "?x=1";
  const auto reuse = [&](const std::uint64_t sequence) {
    NativeProbeEvent parent;
    parent.header.category = reb::NativeProbeCategory::kNetwork;
    parent.header.type = NativeProbeType::kMemoryCacheReuse;
    parent.header.session_id = kSession;
    parent.header.process_id = 123;
    parent.header.sequence_number = sequence;
    parent.header.monotonic_time_ns = 100;
    parent.header.frame_id = kFrame;
    parent.header.request_id = 55;
    Check(queue->TryPush(parent), "The ring admits the reuse");
    NativeProbeEvent child = parent;
    child.header.type = NativeProbeType::kRequestTarget;
    child.header.sequence_number = sequence + 1;
    child.header.parent_event_id = sequence;
    child.header.payload_size = reb::kNativeRequestPayloadSize;
    reb::NativeRequestTarget sent;
    sent.target_length = static_cast<std::uint32_t>(target.size());
    sent.scheme = reb::NativeRequestScheme::kHttps;
    sent.port = 8443;
    std::copy_n(target.begin(), sent.prefix.size(), sent.prefix.begin());
    child.inline_payload = reb::EncodeNativeRequestTargetPayload(sent);
    return child;
  };
  const auto bytes = [](const NativeProbeEvent& event) {
    std::vector<std::uint8_t> record(sizeof(event));
    std::memcpy(record.data(), &event, sizeof(event));
    return record;
  };
  const auto retention = [](const NativeProbeEvent& event) {
    return static_cast<reb::NativeRequestTargetRetention>(event.inline_payload[9]);
  };
  host.CaptureRendererTarget(bytes(reuse(800)), "https://cdn.example.test:8443", target);
  Check(events.size() == 2 && events[0].header.sequence_number == 800 &&
            events[1].header.sequence_number == 801 &&
            events[1].header.type == NativeProbeType::kRequestTarget &&
            retention(events[1]) == reb::NativeRequestTargetRetention::kRetained &&
            events[1].header.artifact_id != 0 && transfers.size() == 1,
        "The parent is drained first, then the child names its retained target");
  const auto& artifact = *transfers.begin()->second;
  Check(artifact.header.kind == reb::NativeArtifactKind::kRequestTarget &&
            artifact.header.capture_origin == reb::NativeArtifactCaptureOrigin::kNetworkRequest &&
            (artifact.header.flags & reb::kNativeArtifactFlagSensitive) != 0 &&
            artifact.op == reb::NativeArtifactTransferOp::kWhole &&
            artifact.url == "https://cdn.example.test:8443" && artifact.mime_type == "text/plain" &&
            std::string(artifact.content.begin(), artifact.content.end()) == target &&
            artifact.header.artifact_id == events[1].header.artifact_id &&
            artifact.header.creator_event_id == 801,
        "One whole transfer holds the target, named by its origin and created by the child");
  events.clear();
  transfers.clear();
  // A prefix that is not the target's, or an origin of another scheme, is
  // not this renderer's record: an explicit gap takes its slot.
  auto forged = reuse(810);
  forged.inline_payload[12] = std::byte{'x'};
  host.CaptureRendererTarget(bytes(forged), "https://cdn.example.test", target);
  host.CaptureRendererTarget(bytes(reuse(820)), "http://cdn.example.test", target);
  Check(events.size() == 4 && events[1].header.type == NativeProbeType::kGap &&
            events[1].header.sequence_number == 811 &&
            Payload(events[1]) == "renderer_target_malformed" &&
            events[3].header.type == NativeProbeType::kGap &&
            events[3].header.sequence_number == 821 && transfers.empty(),
        "A malformed child leaves a gap in its slot and keeps nothing");
  events.clear();
  // Another process's identity is not this renderer's slot to fill.
  auto foreign = reuse(830);
  foreign.header.process_id = 999;
  host.CaptureRendererTarget(bytes(foreign), "https://cdn.example.test", target);
  Check(events.size() == 1 && events[0].header.sequence_number == 830 && transfers.empty(),
        "A child naming another process is dropped");
  events.clear();
  // Outside a content capture no renderer sends one.
  session.request_content = false;
  host.CaptureRendererTarget(bytes(reuse(840)), "https://cdn.example.test", target);
  Check(events.size() == 2 && events[1].header.type == NativeProbeType::kGap && transfers.empty(),
        "A child outside a content capture keeps nothing");
  events.clear();
  session.active = false;
  session.emitted = {};
  std::cout << "PASS production NativeProbeHost emits a renderer's long target after its parent "
               "with the whole target as its artifact, and gaps a malformed one\n";
}

// A Wasm module or compiled script source the renderer sent counts against
// its artifact credit until the browser no longer holds the buffer, whatever
// becomes of the content: copied whole, streamed, refused or ended.
void NativeProbeHostArtifactCredit() {
  auto& session = reb::NativeProbeSession::Get();
  session.active = true;
  session.id = kSession;
  session.mask = kMask;
  session.expires = 200;
  session.emitted = [](const NativeProbeEvent& event) { Emit(event); };
  Configure(kSession, kMask);
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  transfers.clear();
  RecordingProbeClient client;
  auto host = std::make_unique<reb::NativeProbeHost>(session, 1);
  host->BindClient({&client});
  const auto capture = [&](const std::size_t size, const std::uint64_t credit) {
    const std::vector<std::uint8_t> bytes(size, 0x61);
    host->CaptureGeneratedArtifact(
        static_cast<std::uint16_t>(reb::NativeArtifactKind::kWasm),
        static_cast<std::uint16_t>(reb::NativeArtifactCaptureOrigin::kWebAssemblyCompile), 0, 77,
        kFrame, "https://example.test/module.wasm",
        mojo_base::BigBuffer(std::span<const std::uint8_t>(bytes)), 0, false,
        mojo_base::BigBuffer(std::span<const std::uint8_t>()), 0, credit);
  };
  const auto released = [&] { return std::exchange(client.released_credit, {}); };
  capture(4096, 4096);
  Check(transfers.size() == 1 && released() == std::vector<std::uint64_t>{4096},
        "A module copied whole returns its credit once the copy is queued");
  transfers.clear();
  // Larger than the pool: the browser streams from the renderer's buffer and
  // holds it until the last frame is queued.
  constexpr std::size_t kLarge =
      reb::kNativeArtifactInFlightBytes + reb::kNativeArtifactStreamChunkBytes;
  capture(kLarge, kLarge);
  Check(transfers.size() == 1 && released().empty(),
        "A module waiting for pool space keeps its credit");
  DrainQueued();
  Check(released() == std::vector<std::uint64_t>{kLarge},
        "A module returns its credit once its last frame is queued");
  Check(
      transfers.begin()->second->ended && transfers.begin()->second->header.content_size == kLarge,
      "That module's stream ended whole");
  transfers.clear();
  capture(kLarge, kLarge);
  NativeArtifactCaptureSink::TransferCompleted(transfers.begin()->first,
                                               reb::NativeArtifactReceiveStatus::kDiskReserve);
  Check(released() == std::vector<std::uint64_t>{kLarge},
        "A stream the receiver refuses returns its credit");
  transfers.clear();
  capture(kLarge, kLarge);
  Configure(kSession, kMask);
  Check(released() == std::vector<std::uint64_t>{kLarge},
        "A stream a configuration change ends returns its credit");
  transfers.clear();
  capture(4096, 0);
  Check(transfers.size() == 1 && released().empty(), "Content without credit returns none");
  transfers.clear();
  // A renderer found browser-internal stays refused.
  auto& security = *content::ChildProcessSecurityPolicy::GetInstance();
  security.webui.insert(1);
  capture(4096, 4096);
  Check(transfers.empty() && released() == std::vector<std::uint64_t>{4096},
        "Content from a browser-internal renderer is refused and returns its credit");
  security.webui.clear();
  // A host gone before its stream ends has no renderer to tell.
  host = std::make_unique<reb::NativeProbeHost>(session, 2);
  host->BindClient({&client});
  capture(kLarge, kLarge);
  host.reset();
  DrainQueued();
  Check(released().empty(), "A stream outliving its host sends nothing");
  transfers.clear();
  Configure(kSession, kMask);
  session.active = false;
  session.emitted = {};
  std::cout << "PASS production NativeProbeHost returns a renderer's artifact credit once the "
               "browser no longer holds its content, on every path\n";
}

void NativeProbeHostBrowserInternalScope() {
  auto& session = reb::NativeProbeSession::Get();
  session.active = true;
  session.id = kSession;
  session.mask = kMask;
  session.expires = 200;
  session.request_content = true;
  session.exclusions.clear();
  session.webui_excluded = 0;
  session.emitted = [](const NativeProbeEvent& event) { Emit(event); };
  Configure(kSession, kMask);
  events.clear();
  auto& security = *content::ChildProcessSecurityPolicy::GetInstance();
  RecordingProbeClient client;
  reb::NativeProbeHost host(session, 1);
  host.BindClient({&client});
  Check(client.configured == 1 && client.request_content && !client.browser_internal,
        "Renderer configuration carries the request content and browser-internal gates");
  auto mapping = client.region.Map();
  auto* queue = static_cast<reb::NativeProbeQueue*>(mapping.memory());
  const auto count = [&](const reb::NativeSchemeClass scheme_class) {
    queue->CountExclusion(static_cast<std::uint8_t>(scheme_class));
  };
  count(reb::NativeSchemeClass::kChrome);
  count(reb::NativeSchemeClass::kChrome);
  count(reb::NativeSchemeClass::kDevTools);
  count(reb::NativeSchemeClass::kHttps);
  host.EventsAvailable();
  host.EventsAvailable();
  Check(session.exclusions.size() == 2 && session.exclusions[0].process == 123 &&
            session.exclusions[0].exclusion_class == 16 && session.exclusions[0].count == 2 &&
            session.exclusions[1].exclusion_class == 19 && session.exclusions[1].count == 1 &&
            events.empty(),
        "Each changed class is reported once with its cumulative count, without records");
  count(reb::NativeSchemeClass::kChrome);
  host.EventsAvailable();
  Check(session.exclusions.size() == 3 && session.exclusions[2].count == 3,
        "A later count supersedes the earlier report");
  queue->CountExclusion(reb::kNativeMemoryCacheReuseExclusion);
  queue->CountExclusion(reb::kNativeMemoryCacheReuseExclusion);
  host.EventsAvailable();
  Check(session.exclusions.size() == 4 && session.exclusions[3].process == 123 &&
            session.exclusions[3].exclusion_class == 70 && session.exclusions[3].count == 2 &&
            events.empty(),
        "Class 70 counts, from an earlier renderer's memory-cache budget, are still reported");
  queue->CountExclusion(reb::kNativeNonOrdinaryPageReuseExclusion);
  host.EventsAvailable();
  Check(session.exclusions.size() == 5 && session.exclusions[4].exclusion_class == 71 &&
            session.exclusions[4].count == 1 && events.empty(),
        "Reuses in pages that are not ordinary are reported apart, as class 71");

  NativeProbeEvent record;
  record.header.category = reb::NativeProbeCategory::kNetwork;
  record.header.type = NativeProbeType::kRequestInitiated;
  record.header.session_id = kSession;
  record.header.process_id = 123;
  record.header.sequence_number = 700;
  record.header.monotonic_time_ns = 100;
  Check(queue->TryPush(record), "Renderer ring admits a record before the WebUI grant");
  security.webui.insert(1);
  host.EventsAvailable();
  Check(events.empty() && session.webui_excluded == 1 && client.disabled != 0,
        "A renderer granted WebUI bindings is detached and its queued records are discarded");
  host.BindClient({&client});
  Check(client.configured == 1 && session.webui_excluded == 1,
        "A detached WebUI renderer is never configured again and counts once");
  security.webui.clear();

  // chrome-untrusted: and devtools: renderers have no WebUI bindings; their
  // process lock names the scheme.
  security.locks[1] = "chrome-untrusted";
  RecordingProbeClient untrusted;
  reb::NativeProbeHost locked(session, 1);
  locked.BindClient({&untrusted});
  Check(untrusted.configured == 0 && session.webui_excluded == 2,
        "A renderer locked to an internal scheme is never configured and counts once");
  security.locks[1] = "https";
  RecordingProbeClient web;
  reb::NativeProbeHost site(session, 1);
  site.BindClient({&web});
  Check(web.configured == 1 && session.webui_excluded == 2,
        "A renderer locked to a web site is admitted");
  security.locks.clear();

  session.browser_internal = true;
  security.webui.insert(1);
  RecordingProbeClient opted;
  reb::NativeProbeHost admitted(session, 1);
  admitted.BindClient({&opted});
  Check(opted.configured == 1 && opted.browser_internal && session.webui_excluded == 2,
        "--reb-capture-browser-internal keeps WebUI renderers");
  security.webui.clear();
  session.browser_internal = false;

  session.recording = true;
  RecordingProbeClient recorded;
  reb::NativeProbeHost recorder(session, 1);
  recorder.BindClient({&recorded});
  Check(!web.recording && recorded.configured == 1 && recorded.recording,
        "--reb-complete-recording reaches the renderer, and no other session sets it");
  session.recording = false;
  session.active = false;
  session.emitted = {};
  std::cout << "PASS production NativeProbeHost reports cumulative exclusions and detaches "
               "renderers granted WebUI bindings\n";
}
