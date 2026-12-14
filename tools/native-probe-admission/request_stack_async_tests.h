// Async task stacks: the script source backlog, async segments the queue or
// the browser refused, refused stacks sent again, and task chains with
// script-initiated navigations. Included by request_stack_tests.h inside its
// anonymous namespace, after the shared fixture.
#pragma once

reb::NativeAsyncTaskStackPayload TaskPayload(const NativeProbeEvent& event) {
  assert(event.header.type == reb::NativeProbeType::kAsyncTaskStack &&
         event.header.request_id == 0 && event.header.parent_event_id == 0);
  auto value = std::bit_cast<reb::NativeAsyncTaskStackPayload>(event.inline_payload);
  assert(reb::IsValidNativeAsyncTaskStackPayload(value));
  return value;
}

// The scope of the newest generated stack artifact, a version 3 one.
reb::NativeStackArtifactScope GeneratedScope() {
  const auto& bytes = reb::mojom::NativeProbeHost::generated;
  reb::NativeStackArtifactHeader header;
  reb::NativeStackArtifactScope scope;
  assert(bytes.size() >= reb::kNativeStackArtifactScopeHeaderSize);
  std::memcpy(&header, bytes.data(), sizeof(header));
  assert(header.version == reb::kNativeStackArtifactScopeVersion &&
         header.header_size == reb::kNativeStackArtifactScopeHeaderSize);
  std::memcpy(&scope, bytes.data() + sizeof(header), sizeof(scope));
  assert(scope.process_id != 0);
  return scope;
}

// The task chain of the newest generated stack artifact, a version 3 one.
std::vector<reb::NativeTaskSegment> GeneratedChain() {
  const auto& bytes = reb::mojom::NativeProbeHost::generated;
  static_cast<void>(GeneratedScope());
  reb::NativeStackArtifactHeader header;
  std::memcpy(&header, bytes.data(), sizeof(header));
  const std::size_t at =
      reb::kNativeStackArtifactScopeHeaderSize +
      reb::kNativeStackFrameSize * (std::size_t{header.recorded} + header.async_frames);
  assert(bytes.size() == at + reb::kNativeTaskSegmentSize * header.task_segments);
  std::vector<reb::NativeTaskSegment> chain(header.task_segments);
  std::memcpy(chain.data(), bytes.data() + at, bytes.size() - at);
  for (const auto& segment : chain) {
    assert(reb::IsValidNativeTaskSegment(segment, reb::kNativeStackArtifactScopeVersion));
  }
  return chain;
}

std::uint8_t Kind(const reb::NativeAsyncTaskKind kind) {
  return static_cast<std::uint8_t>(kind);
}

// A stack script whose source the renderer's artifact credit cannot take
// says so in its identity, which keeps its length and digest. The
// configuration gets one named gap, and sources are sent again once the
// browser has copied out what it holds.
[[gnu::noinline]] void NativeStackScriptSourceBacklog() {
  // A compiled script the browser has not copied out holds the whole credit.
  ConfigureCompiledScripts(true);
  std::vector<std::uint8_t> held(kCredit, 'c');
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, 95, held));
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kQueued));
  NativeProbeQueue queue;
  Configure(queue, 48);
  scenario = {};
  scenario.depth = 2;
  scenario.scripts = 2;
  scenario.seed = 9100;
  const auto artifacts = reb::mojom::NativeProbeHost::artifacts.load();
  const auto stack = Start(queue, 4200).second;
  for (std::uint32_t id = 10; id < 12; ++id) {
    const auto identity_event = Pop(queue);
    const auto identity = IdentityPayload(identity_event);
    // Script 11 is an eval.
    assert(identity_event.header.parent_event_id == stack.header.sequence_number &&
           identity.protocol_version == reb::kNativeScriptIdentityBacklogVersion &&
           identity.script_id == id &&
           (identity.flags & ~reb::kNativeScriptIdentityEval) ==
               reb::kNativeScriptIdentitySourceBacklog &&
           identity.source_length == kStackSource.size() &&
           identity.sha256 == crypto::hash::Sha256(kStackSource));
    if (id == 10) {
      const auto gap = Pop(queue);
      assert(gap.header.type == reb::NativeProbeType::kArtifactCaptureFailed &&
             gap.header.category == reb::NativeProbeCategory::kArtifact &&
             PayloadText(gap) == "stack_script_source_backlog");
    }
  }
  // Only the stack artifact, which is not charged, was sent.
  assert(Drain(queue) == 0 && reb::mojom::NativeProbeHost::artifacts == artifacts + 1);
  sink.ReleaseArtifactCredit(held.size());
  Configure(queue, 49);
  Start(queue, 4201);
  for (std::uint32_t id = 10; id < 12; ++id) {
    assert((IdentityPayload(Pop(queue)).flags & ~reb::kNativeScriptIdentityEval) ==
           reb::kNativeScriptIdentitySourceQueued);
  }
  assert(Drain(queue) == 0 && reb::mojom::NativeProbeHost::artifacts == artifacts + 4);
  scenario = {};
  transport.Disable();
  std::cout << "PASS a stack script past the artifact credit names its backlog\n";
}

// A queue that refused the async record means no artifact left this renderer
// either, so a later chain must not call that segment captured.
[[gnu::noinline]] void NativeAsyncSegmentNotAdmitted() {
  using reb::NativeAsyncTaskKind;
  NativeProbeQueue queue;
  Configure(queue, 66);
  scenario = {};
  scenario.depth = 4;
  scenario.scripts = 1;
  scenario.seed = 300;
  scenario.task_seed = 9000;
  for (std::size_t index = 0; index < 2 * reb::kNativeProbeQueueCapacity; ++index) {
    static_cast<void>(sink.RecordRequestInitiated(1, "GET", "https", "fill.example.test"));
  }
  const auto artifacts_before = reb::mojom::NativeProbeHost::artifacts.load();
  scenario.described = 0;
  const auto dropped = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout);
  assert(dropped != 0 && reb::mojom::NativeProbeHost::artifacts == artifacts_before &&
         scenario.described == 0);
  Drain(queue);
  const auto inside = NativeRequestStackWalk::EnterAsyncTask(dropped);
  StackPayload(Start(queue, 6000).second);
  const auto chain = GeneratedChain();
  assert(chain[0].kind == Kind(NativeAsyncTaskKind::kSetTimeout) &&
         chain[0].state == static_cast<std::uint8_t>(
                               reb::NativeTaskSegmentState::kNotRetainedArtifactUnavailable));
  Drain(queue);
  NativeRequestStackWalk::ExitAsyncTask(inside);
  scenario = {};
  transport.Disable();
  std::cout << "PASS an async segment whose record was refused is not called captured\n";
}

// A browser refusal arrives after the segment was stored, so it has to reach the
// ring: the segment that queued the artifact and one that found its digest known.
[[gnu::noinline]] void NativeAsyncSegmentArtifactRefused() {
  using reb::NativeAsyncTaskKind;
  NativeProbeQueue queue;
  Configure(queue, 67);
  scenario = {};
  scenario.depth = 4;
  scenario.scripts = 1;
  scenario.seed = 310;
  scenario.task_seed = 9100;
  const auto segment_state = [&](const std::uint64_t segment) {
    const auto inside = NativeRequestStackWalk::EnterAsyncTask(segment);
    StackPayload(Start(queue, 6010).second);
    const auto chain = GeneratedChain();
    Drain(queue);
    NativeRequestStackWalk::ExitAsyncTask(inside);
    assert(chain.size() == 1 && chain[0].kind == Kind(NativeAsyncTaskKind::kSetTimeout));
    // Each call names a fresh top frame, so its stack artifact is sent again.
    ++scenario.seed;
    return chain[0];
  };
  const auto captured = static_cast<std::uint8_t>(reb::NativeTaskSegmentState::kCaptured);
  const auto refused_state =
      static_cast<std::uint8_t>(reb::NativeTaskSegmentState::kNotRetainedArtifactUnavailable);

  const auto queued = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout);
  const auto record = Pop(queue);
  const auto digest = TaskPayload(record).digest;
  Drain(queue);
  const auto known = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout);
  assert(known != 0 && known != queued && Drain(queue) == 0);
  assert(segment_state(queued).state == captured && segment_state(known).state == captured);

  transport.NativeStackArtifactRefused(record.header.sequence_number);
  const auto queued_chain = segment_state(queued);
  const auto known_chain = segment_state(known);
  assert(queued_chain.state == refused_state && queued_chain.digest == digest &&
         known_chain.state == refused_state && known_chain.digest == digest);

  // A segment recorded after the refusal resends the stack and owns that attempt.
  const auto artifacts_before = reb::mojom::NativeProbeHost::artifacts.load();
  const auto resent = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout);
  assert(TaskPayload(Pop(queue)).digest == digest &&
         reb::mojom::NativeProbeHost::artifacts == artifacts_before + 1);
  Drain(queue);
  assert(segment_state(resent).state == captured && segment_state(queued).state == refused_state);

  // A refusal naming no stack this renderer queued changes nothing.
  transport.NativeStackArtifactRefused(record.header.sequence_number + 100000);
  assert(segment_state(resent).state == captured);
  scenario = {};
  transport.Disable();
  std::cout << "PASS a refused async stack artifact stops every segment on its digest claiming "
               "capture, and a later resend owns its own state\n";
}

// A refused attempt stored nothing: the next identical walk sends it again,
// however often the browser refuses it.
[[gnu::noinline]] void NativeRefusedStacksResend() {
  using reb::NativeAsyncTaskKind;
  NativeProbeQueue queue;
  Configure(queue, 68);
  scenario = {};
  scenario.depth = 4;
  scenario.scripts = 1;
  scenario.seed = 320;
  scenario.task_seed = 9200;
  const auto before = reb::mojom::NativeProbeHost::artifacts.load();
  constexpr std::uint32_t kAttempts = 2048;
  for (std::uint32_t attempt = 0; attempt < kAttempts; ++attempt) {
    const auto stack = Start(queue, 7000).second;
    const auto value = StackPayload(stack);
    assert(value.state == 1 && (value.flags & reb::kNativeRequestStackArtifactQueued) != 0);
    Drain(queue);
    transport.NativeStackArtifactRefused(stack.header.sequence_number);
  }
  for (std::uint32_t attempt = 0; attempt < kAttempts; ++attempt) {
    assert(NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout) != 0);
    const auto record = Pop(queue);
    assert(record.header.type == reb::NativeProbeType::kAsyncTaskStack);
    Drain(queue);
    transport.NativeStackArtifactRefused(record.header.sequence_number);
  }
  // One artifact per attempt, plus the stack's script described once.
  assert(reb::mojom::NativeProbeHost::artifacts >= before + 2 * kAttempts);
  scenario = {};
  transport.Disable();
  std::cout << "PASS a refused stack or async task artifact is sent again by its next walk, "
               "with no per-configuration budget\n";
}

// Scheduling-time segments linked through async task runs and task
// attribution, and script-initiated navigations.
[[gnu::noinline]] void NativeTaskChainsAndNavigations() {
  using reb::NativeAsyncTaskKind;
  NativeProbeQueue queue;
  Configure(queue, 61);
  scenario = {};
  scenario.depth = 4;
  scenario.scripts = 1;
  scenario.seed = 300;

  // A setTimeout scheduled with script on the stack: its stack goes out once
  // as an async_task_stack record and artifact, with its scripts described.
  const auto artifacts = reb::mojom::NativeProbeHost::artifacts.load();
  const auto timeout = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout);
  assert(timeout != 0);
  const auto scheduled = Pop(queue);
  const auto task = TaskPayload(scheduled);
  assert(task.kind == Kind(NativeAsyncTaskKind::kSetTimeout) && task.recorded == 3 &&
         task.scripts == 2 && task.flags == 0 &&
         reb::mojom::NativeProbeHost::generated_creator == scheduled.header.sequence_number &&
         reb::mojom::NativeProbeHost::generated.size() == 48 + 3 * 16 &&
         task.protocol_version == reb::kNativeAsyncTaskStackScopeVersion &&
         reb::NativeStackScopeOf(task.reserved2).thread == 1);
  assert(IdentityPayload(Pop(queue)).script_id == 20 &&
         IdentityPayload(Pop(queue)).script_id == 21);
  assert(Drain(queue) == 0 && reb::mojom::NativeProbeHost::artifacts == artifacts + 3);
  // The same call site again: a new segment, nothing re-sent.
  const auto again = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout);
  assert(again != 0 && again != timeout && Drain(queue) == 0);
  // No script running: nothing walked or stored, and a request in that task
  // ends its chain there with the reason instead of silently.
  scenario.task_depth = 0;
  const auto parser = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kEvent);
  assert(parser != 0 && Drain(queue) == 0);
  scenario.task_depth = 3;
  const auto unscripted =
      NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kXmlHttpRequest,
                                              /*script_running=*/false);
  assert(unscripted != 0 && Drain(queue) == 0 && scenario.walks != 0);
  {
    const auto walks_before = scenario.walks;
    static_cast<void>(NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kEvent, false));
    assert(scenario.walks == walks_before);
  }
  auto outside = NativeRequestStackWalk::EnterAsyncTask(parser);
  auto ended = StackPayload(Start(queue, 6000).second);
  auto ended_chain = GeneratedChain();
  assert(ended.task_segments == 1 && (ended.flags & reb::kNativeRequestStackTaskChainCut) == 0 &&
         ended_chain[0].kind == Kind(NativeAsyncTaskKind::kEvent) &&
         ended_chain[0].state == static_cast<std::uint8_t>(reb::NativeTaskSegmentState::kNoScript));
  Drain(queue);
  NativeRequestStackWalk::ExitAsyncTask(outside);

  // A request inside the timer names the timer segment by its digest.
  const auto outer = NativeRequestStackWalk::EnterAsyncTask(timeout);
  assert(outer == 0 && NativeRequestStackWalk::CurrentAsyncTask() == timeout);
  auto stack = StackPayload(Start(queue, 6001).second);
  assert(stack.task_segments == 1 && stack.async_segments == 1 &&
         (stack.flags & reb::kNativeRequestStackTaskChainCut) == 0);
  auto chain = GeneratedChain();
  assert(chain[0].kind == Kind(NativeAsyncTaskKind::kSetTimeout) && chain[0].state == 1 &&
         chain[0].recorded == 3 && chain[0].digest == task.digest);
  Drain(queue);

  // A postMessage scheduled inside the timer: its run reaches back through it.
  scenario.task_seed = 50;
  const auto message = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kPostMessage);
  Drain(queue);
  NativeRequestStackWalk::ExitAsyncTask(outer);
  assert(NativeRequestStackWalk::CurrentAsyncTask() == 0);
  const auto previous = NativeRequestStackWalk::EnterAsyncTask(message);
  StackPayload(Start(queue, 6002).second);
  chain = GeneratedChain();
  assert(chain.size() == 2 && chain[0].kind == Kind(NativeAsyncTaskKind::kPostMessage) &&
         chain[1].kind == Kind(NativeAsyncTaskKind::kSetTimeout));
  Drain(queue);
  // Promise reactions registered while this task ran carry its attribution.
  NativeRequestStackWalk::AttributeAsyncTask(77, message);
  NativeRequestStackWalk::ExitAsyncTask(previous);

  // A microtask names the segment its task attribution was registered under,
  // after a microtask hop whose registering stack is not recorded.
  scenario.microtask = true;
  scenario.attribution = 77;
  stack = StackPayload(Start(queue, 6003).second);
  chain = GeneratedChain();
  assert(stack.task_segments == 3 && chain[0].kind == Kind(NativeAsyncTaskKind::kMicrotask) &&
         chain[0].state == static_cast<std::uint8_t>(reb::NativeTaskSegmentState::kNotRecorded) &&
         chain[1].kind == Kind(NativeAsyncTaskKind::kPostMessage) &&
         (stack.flags & reb::kNativeRequestStackTaskChainCut) == 0);
  Drain(queue);
  // An attribution no segment was registered under cuts the chain visibly.
  scenario.attribution = 78;
  stack = StackPayload(Start(queue, 6004).second);
  assert(stack.task_segments == 1 && (stack.flags & reb::kNativeRequestStackTaskChainCut) != 0);
  Drain(queue);
  // A task scheduled in that microtask keeps the hop and the cut.
  const auto orphan = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetInterval);
  Drain(queue);
  scenario.microtask = false;
  scenario.attribution = 0;
  NativeRequestStackWalk::ExitAsyncTask(NativeRequestStackWalk::EnterAsyncTask(orphan));
  const auto inside_orphan = NativeRequestStackWalk::EnterAsyncTask(orphan);
  stack = StackPayload(Start(queue, 6005).second);
  chain = GeneratedChain();
  assert(chain.size() == 2 && chain[0].kind == Kind(NativeAsyncTaskKind::kSetInterval) &&
         chain[1].kind == Kind(NativeAsyncTaskKind::kMicrotask) &&
         (stack.flags & reb::kNativeRequestStackTaskChainCut) != 0);
  Drain(queue);
  NativeRequestStackWalk::ExitAsyncTask(inside_orphan);

  // 40 nested timers: 32 segments and the truncation flag.
  std::uint64_t nested = 0;
  for (std::uint32_t i = 0; i < 40; ++i) {
    const auto saved = NativeRequestStackWalk::EnterAsyncTask(nested);
    scenario.task_seed = 1000 + i;
    nested = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout);
    NativeRequestStackWalk::ExitAsyncTask(saved);
    Drain(queue);
  }
  auto saved = NativeRequestStackWalk::EnterAsyncTask(nested);
  stack = StackPayload(Start(queue, 6006).second);
  assert(stack.task_segments == 32 && stack.async_segments == 32 &&
         (stack.flags & reb::kNativeRequestStackTaskChainTruncated) != 0 &&
         GeneratedChain().size() == 32);
  Drain(queue);
  NativeRequestStackWalk::ExitAsyncTask(saved);

  // A deep scheduling stack keeps its innermost 256 frames and says so.
  scenario.task_depth = 500;
  scenario.task_seed = 7000;
  const auto deep = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kEvent);
  const auto bounded = TaskPayload(Pop(queue));
  assert(bounded.recorded == 256 && (bounded.flags & reb::kNativeTaskSegmentBounded) != 0);
  Drain(queue);
  scenario.task_depth = 3;

  // 2,048 later segments overwrite it: its chain is cut, never guessed.
  for (std::uint32_t i = 0; i < reb::kNativeAsyncTaskRing; ++i) {
    scenario.task_seed = 20000 + i % 8;
    static_cast<void>(NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout));
    Drain(queue);
  }
  saved = NativeRequestStackWalk::EnterAsyncTask(deep);
  stack = StackPayload(Start(queue, 6007).second);
  assert(stack.task_segments == 0 && (stack.flags & reb::kNativeRequestStackTaskChainCut) != 0);
  Drain(queue);
  NativeRequestStackWalk::ExitAsyncTask(saved);

  // Without the Artifact category a segment is hashed but not retained.
  Configure(queue, 62, kForever, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kNetwork));
  scenario.task_seed = 9;
  const auto unretained = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kPostTask);
  assert(unretained != 0 && Drain(queue) == 0);
  saved = NativeRequestStackWalk::EnterAsyncTask(unretained);
  stack = StackPayload(Start(queue, 6008).second);
  assert(stack.state == 4 && stack.task_segments == 1);
  Drain(queue);
  NativeRequestStackWalk::ExitAsyncTask(saved);
  // Network off: nothing walks.
  Configure(queue, 63, kForever, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kRuntime));
  const auto walks = scenario.walks;
  assert(NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout) == 0 &&
         NativeRequestStackWalk::RecordNavigation(reb::NativeNavigationKind::kLocation, 9) == 0 &&
         scenario.walks == walks && Drain(queue) == 0);

  // A location assignment from a timer: a navigation_initiator_stack with the
  // navigation kind, the target frame and the task chain.
  Configure(queue, 64);
  scenario.task_seed = 40;
  const auto timer = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout);
  Drain(queue);
  saved = NativeRequestStackWalk::EnterAsyncTask(timer);
  assert(reb::NativeNavigationKindScope::Current() == reb::NativeNavigationKind::kOtherScript);
  std::uint64_t navigation = 0;
  {
    const reb::NativeNavigationKindScope kind(reb::NativeNavigationKind::kLocation);
    navigation =
        NativeRequestStackWalk::RecordNavigation(reb::NativeNavigationKindScope::Current(), 0x5151);
  }
  assert(reb::NativeNavigationKindScope::Current() == reb::NativeNavigationKind::kOtherScript);
  NativeRequestStackWalk::ExitAsyncTask(saved);
  const auto record = Pop(queue);
  assert(navigation == record.header.sequence_number &&
         record.header.type == reb::NativeProbeType::kNavigationInitiatorStack &&
         record.header.request_id == 0 && record.header.parent_event_id == 0);
  const auto value = std::bit_cast<NativeRequestStackPayload>(record.inline_payload);
  const auto tail = std::bit_cast<reb::NativeNavigationStackTail>(value.reserved1);
  assert(reb::IsValidNativeNavigationStackPayload(value) && value.task_segments == 1 &&
         tail.kind == 1 && tail.target_frame_id == 0x5151 &&
         reb::mojom::NativeProbeHost::generated_creator == navigation &&
         GeneratedChain()[0].kind == Kind(NativeAsyncTaskKind::kSetTimeout));
  Drain(queue);
  // No script on the stack: no navigation record.
  scenario.result = reb::NativeRequestStackWalkResult::kNoScript;
  assert(NativeRequestStackWalk::RecordNavigation(reb::NativeNavigationKind::kOtherScript, 7) ==
             0 &&
         Drain(queue) == 0);
  // form.submit(): recorded when scheduled, taken once by its navigation, and
  // replaced by a later submission even without script.
  scenario.result = reb::NativeRequestStackWalkResult::kWalked;
  NativeRequestStackWalk::ScheduleFormNavigation(0x77);
  const auto form = Pop(queue);
  assert(std::bit_cast<reb::NativeNavigationStackTail>(
             std::bit_cast<NativeRequestStackPayload>(form.inline_payload).reserved1)
             .kind == 2);
  Drain(queue);
  assert(NativeRequestStackWalk::TakeFormNavigation(0x78) == 0 &&
         NativeRequestStackWalk::TakeFormNavigation(0x77) == form.header.sequence_number &&
         NativeRequestStackWalk::TakeFormNavigation(0x77) == 0);
  NativeRequestStackWalk::ScheduleFormNavigation(0x77);
  Drain(queue);
  scenario.result = reb::NativeRequestStackWalkResult::kNoScript;
  NativeRequestStackWalk::ScheduleFormNavigation(0x77);
  assert(NativeRequestStackWalk::TakeFormNavigation(0x77) == 0 && Drain(queue) == 0);
  scenario = {};
  transport.Disable();
  std::cout << "PASS async task chains and navigation stacks: disabled, scheduling-time segments "
               "sent once, nested and microtask links, cut, 32-segment bound, 256-frame bound, "
               "ring eviction, retention, location kind and form submission\n";
}
