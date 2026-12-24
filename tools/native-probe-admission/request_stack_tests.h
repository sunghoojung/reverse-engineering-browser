// Request initiator stacks: the real sink, transport and ring with a fixture
// provider in place of Blink and V8. The provider is process-global, so the
// disabled case runs before it is installed.
#pragma once

#include <condition_variable>
#include <functional>
#include <map>
#include <memory>
#include <mutex>
#include <string>
#include <thread>

#include "brave/components/reverse_engineering_browser/common/native_request_stack.h"
#include "brave/components/reverse_engineering_browser/renderer/native_fetch_owner.h"
#include "brave/components/reverse_engineering_browser/renderer/native_request_stack.h"

namespace {
using reb::NativeRequestStackPayload;
using reb::NativeRequestStackWalk;
using reb::NativeScriptIdentityPayload;
using reb::NativeStackFrame;

struct StackScenario {
  reb::NativeRequestStackWalkResult result = reb::NativeRequestStackWalkResult::kWalked;
  std::uint32_t depth = 0;
  std::uint32_t scripts = 3;
  std::uint32_t seed = 0;
  std::uint32_t wasm = 0;
  std::uint32_t async = 0;
  std::uint64_t context = 77;
  bool microtask = false;
  std::uint32_t attribution = 0;
  // A scheduling-time walk's depth; 0 means no script was running.
  std::uint32_t task_depth = 3;
  std::uint32_t task_seed = 0;
  unsigned walks = 0;
  unsigned described = 0;
};
StackScenario scenario;
const std::string kStackSource = "function wrapper(){ return fetch('/x'); }";

NativeStackFrame ScenarioFrame(const std::uint32_t index) {
  NativeStackFrame frame;
  if (index < scenario.wasm) {
    frame.kind = static_cast<std::uint8_t>(reb::NativeStackFrameKind::kWasm);
    frame.script_id = 900;
    frame.position = 0x100 + index;
    frame.detail = index;
    return frame;
  }
  frame.kind = static_cast<std::uint8_t>(reb::NativeStackFrameKind::kJavaScript);
  frame.script_id = 10 + index % scenario.scripts;
  frame.position = scenario.seed + index;
  frame.detail = scenario.seed;
  return frame;
}

// Writes what V8's NativeStackBuilder writes: the innermost and outermost
// halves of a deep stack, then the await chain at the async offset.
void DescribeFixtureScripts(NativeRequestStackWalk& walk, const std::vector<std::uint32_t>& ids) {
  // Mirrors the check patch 0029 adds to Blink's NativeStackScriptDescribed. It
  // tests has_admitted_record(), which the overlay owns; the patch line itself
  // needs a Chromium build, so removing it does not fail this fixture.
  if (!walk.has_admitted_record()) {
    return;
  }
  for (const auto id : ids) {
    ++scenario.described;
    reb::NativeStackScriptSource source;
    source.script_id = id;
    source.kind = id == 900 ? reb::NativeScriptIdentityKind::kWasm
                            : reb::NativeScriptIdentityKind::kJavaScript;
    source.is_eval = id == 11;
    source.start_line = id == 10 ? 41 : 0;
    source.start_column = id == 10 ? 12 : 0;
    source.execution_context_id = scenario.context;
    source.bytes =
        std::span(reinterpret_cast<const std::uint8_t*>(kStackSource.data()), kStackSource.size());
    source.url = "https://app.example.test/page";
    walk.DescribeScript(source);
  }
}

// What Blink's walker does at an async task's scheduling: at most 256
// innermost frames, then the scripts they name.
reb::NativeRequestStackWalkResult FixtureTaskWalk(NativeRequestStackWalk& walk) {
  if (scenario.task_depth == 0) {
    return reb::NativeRequestStackWalkResult::kNoScript;
  }
  const auto frames = walk.frames();
  const std::uint32_t limit = walk.task_frame_limit();
  const std::uint32_t recorded = std::min(scenario.task_depth, limit);
  std::vector<std::uint32_t> needed;
  for (std::uint32_t i = 0; i < recorded; ++i) {
    frames[i] = NativeStackFrame{};
    frames[i].kind = static_cast<std::uint8_t>(reb::NativeStackFrameKind::kJavaScript);
    frames[i].script_id = 20 + i % 2;
    frames[i].position = scenario.task_seed + i;
    frames[i].detail = scenario.task_seed;
    const auto id = frames[i].script_id;
    if (std::find(needed.begin(), needed.end(), id) == needed.end() && walk.ScriptNeeded(id))
      needed.push_back(id);
  }
  walk.FramesReady(recorded, recorded, 0, 0, false, scenario.task_depth > limit);
  DescribeFixtureScripts(walk, needed);
  return reb::NativeRequestStackWalkResult::kWalked;
}

reb::NativeRequestStackWalkResult FixtureWalk(NativeRequestStackWalk& walk) {
  ++scenario.walks;
  // Blink walks only on a thread whose tables and frame buffer exist.
  if (walk.scope().thread == 0 || !walk.embedder_frames()) {
    return reb::NativeRequestStackWalkResult::kUnsupportedThread;
  }
  if (scenario.result != reb::NativeRequestStackWalkResult::kWalked) {
    return scenario.result;
  }
  walk.SetExecutionContext(scenario.context);
  walk.SetAsyncContext(scenario.microtask, scenario.attribution);
  if (walk.async_task_walk()) {
    return FixtureTaskWalk(walk);
  }
  const auto frames = walk.frames();
  assert(frames.size() == reb::kNativeRequestStackFrameCapacity);
  const std::uint32_t limit = reb::kNativeRequestStackSyncLimit;
  const std::uint32_t recorded = std::min(scenario.depth, limit);
  for (std::uint32_t i = 0; i < recorded; ++i) {
    const std::uint32_t index = i < limit / 2 ? i : scenario.depth - (recorded - i);
    frames[i] = ScenarioFrame(index);
  }
  for (std::uint32_t i = 0; i < std::min(scenario.async, reb::kNativeRequestStackAsyncLimit); ++i) {
    NativeStackFrame frame;
    frame.kind = static_cast<std::uint8_t>(reb::NativeStackFrameKind::kAwait);
    frame.script_id = 10;
    frame.position = 500 + i;
    frame.detail = 480;
    frames[limit + i] = frame;
  }
  std::vector<std::uint32_t> needed;
  for (std::uint32_t i = 0; i < recorded; ++i) {
    const auto id = frames[i].script_id;
    if (std::find(needed.begin(), needed.end(), id) == needed.end() && walk.ScriptNeeded(id))
      needed.push_back(id);
  }
  walk.FramesReady(scenario.depth, recorded, scenario.depth - recorded,
                   std::min(scenario.async, reb::kNativeRequestStackAsyncLimit),
                   scenario.async >= reb::kNativeRequestStackAsyncLimit);
  DescribeFixtureScripts(walk, needed);
  return reb::NativeRequestStackWalkResult::kWalked;
}

NativeRequestStackPayload StackPayload(const NativeProbeEvent& event) {
  assert(event.header.type == reb::NativeProbeType::kRequestInitiatorStack &&
         event.header.category == reb::NativeProbeCategory::kNetwork);
  auto value = std::bit_cast<NativeRequestStackPayload>(event.inline_payload);
  assert(reb::IsValidNativeRequestStackPayload(value));
  return value;
}

NativeScriptIdentityPayload IdentityPayload(const NativeProbeEvent& event) {
  assert(event.header.type == reb::NativeProbeType::kScriptIdentity &&
         event.header.request_id == 0);
  auto value = std::bit_cast<NativeScriptIdentityPayload>(event.inline_payload);
  assert(reb::IsValidNativeScriptIdentityPayload(value));
  return value;
}

// Stands in for Blink's V8 frame buffer: counted and static, so the
// allocation checks see only the sink's own.
std::atomic<int> fixture_frames_made{0};
std::atomic<int> fixture_frames_freed{0};
int fixture_frames = 0;
void* AllocateFixtureFrames() {
  ++fixture_frames_made;
  return &fixture_frames;
}
void ReleaseFixtureFrames(void* frames) {
  assert(frames == &fixture_frames);
  ++fixture_frames_freed;
}

std::string GapReason(const NativeProbeEvent& event) {
  assert(event.header.type == reb::NativeProbeType::kGap);
  return {reinterpret_cast<const char*>(event.inline_payload.data()), event.header.payload_size};
}

// One request start: the request_initiated record, then its stack child.
std::pair<NativeProbeEvent, NativeProbeEvent> Start(NativeProbeQueue& queue,
                                                    const std::int32_t request) {
  const auto initiated =
      sink.RecordRequestInitiated(request, "POST", "https", "api.example.test").initiated_sequence;
  assert(initiated != 0);
  NativeRequestStackWalk::Record(request, initiated);
  const auto parent = Pop(queue);
  assert(parent.header.type == reb::NativeProbeType::kRequestInitiated &&
         parent.header.sequence_number == initiated);
  const auto stack = Pop(queue);
  assert(stack.header.parent_event_id == initiated &&
         stack.header.request_id == static_cast<std::uint64_t>(request) &&
         stack.header.process_id == parent.header.process_id);
  return {parent, stack};
}

[[gnu::noinline]] void NativeRequestStacks() {
  NativeProbeQueue queue;
  Configure(queue);
  // Flag off: no provider, so a request start walks nothing and allocates
  // nothing beyond its request_initiated record. Async task and navigation
  // hooks are one atomic load each.
  {
    const auto before = allocations.load();
    const auto initiated =
        sink.RecordRequestInitiated(1, "GET", "https", "a.example.test").initiated_sequence;
    NativeRequestStackWalk::Record(1, initiated);
    NativeRequestStackWalk::Record(1, 0);
    assert(!NativeRequestStackWalk::Enabled() &&
           NativeRequestStackWalk::RecordAsyncTask(reb::NativeAsyncTaskKind::kSetTimeout) == 0 &&
           NativeRequestStackWalk::CurrentAsyncTask() == 0 &&
           NativeRequestStackWalk::RecordNavigation(reb::NativeNavigationKind::kLocation, 9) == 0);
    // Without a provider a task run enters nothing, and its exit restores nothing.
    const auto not_entered = NativeRequestStackWalk::EnterAsyncTask(5);
    assert(not_entered == NativeRequestStackWalk::kAsyncTaskNotEntered &&
           NativeRequestStackWalk::CurrentAsyncTask() == 0);
    NativeRequestStackWalk::ExitAsyncTask(not_entered);
    {
      const reb::NativeNavigationKindScope kind(reb::NativeNavigationKind::kLocation);
      assert(reb::NativeNavigationKindScope::Current() == reb::NativeNavigationKind::kOtherScript);
    }
    NativeRequestStackWalk::AttributeAsyncTask(3, 5);
    NativeRequestStackWalk::ScheduleFormNavigation(9);
    assert(NativeRequestStackWalk::TakeFormNavigation(9) == 0);
    assert(allocations.load() == before && scenario.walks == 0 && Drain(queue) == 1);
  }
  // Blink names the main thread's isolate, then installs the provider with
  // its frame buffer allocator. Neither allocates: the tables and buffer
  // wait for the first walk while capture is active.
  reb::NativeStackScope document;
  document.thread = static_cast<std::uint8_t>(reb::NativeStackThread::kDocument);
  {
    const auto before = allocations.load();
    NativeRequestStackWalk::AttachThread(document);
    NativeRequestStackWalk::SetProvider(&FixtureWalk, &AllocateFixtureFrames,
                                        &ReleaseFixtureFrames);
    assert(allocations.load() == before && fixture_frames_made == 0 &&
           NativeRequestStackWalk::CurrentScope() == document);
    // With the provider, a navigation scope names the kind its navigation
    // starts with, and the scope it nests in again once it ends.
    {
      const reb::NativeNavigationKindScope open(reb::NativeNavigationKind::kWindowOpen);
      {
        const reb::NativeNavigationKindScope location(reb::NativeNavigationKind::kLocation);
        assert(reb::NativeNavigationKindScope::Current() == reb::NativeNavigationKind::kLocation);
      }
      assert(reb::NativeNavigationKindScope::Current() == reb::NativeNavigationKind::kWindowOpen);
    }
    assert(reb::NativeNavigationKindScope::Current() == reb::NativeNavigationKind::kOtherScript);
  }
  transport.Disable();
  {
    // Inactive session: RecordRequestInitiated admits nothing, so no walk.
    const auto before = allocations.load();
    NativeRequestStackWalk::Record(
        2, sink.RecordRequestInitiated(2, "GET", "https", "a.example.test").initiated_sequence);
    assert(allocations.load() == before && scenario.walks == 0 && Drain(queue) == 0 &&
           fixture_frames_made == 0);
  }

  Configure(queue);
  const auto artifacts = reb::mojom::NativeProbeHost::artifacts.load();
  // 150 frames through three scripts: the whole stack, its artifact once,
  // and one identity per script with its retained source.
  scenario.depth = 150;
  auto [parent, stack] = Start(queue, 3);
  // The first active walk made the main thread's tables and Blink's buffer.
  assert(fixture_frames_made == 1);
  auto payload = StackPayload(stack);
  assert(payload.protocol_version == reb::kNativeRequestStackStarterPayloadVersion &&
         reb::NativeStackScopeOf(payload.reserved1).thread == 1 && payload.state == 1 &&
         payload.recorded == 150 && payload.total_depth == 150 && payload.omitted == 0 &&
         payload.scripts == 3 && payload.task_segments == 0 &&
         (payload.flags & reb::kNativeRequestStackArtifactQueued) != 0 &&
         (payload.flags & reb::kNativeRequestStackTaskChainCut) == 0 &&
         payload.innermost.script_id == 10 && payload.innermost.position == 0);
  for (std::uint32_t id = 10; id < 13; ++id) {
    const auto identity_event = Pop(queue);
    assert(identity_event.header.parent_event_id == stack.header.sequence_number);
    const auto identity = IdentityPayload(identity_event);
    assert(identity.protocol_version == reb::kNativeScriptIdentityBacklogVersion &&
           reb::NativeStackScopeOf(identity.reserved2).thread == 1 && identity.script_id == id &&
           identity.execution_context_id == 77 && identity.source_length == kStackSource.size() &&
           identity.sha256 == crypto::hash::Sha256(kStackSource) &&
           (identity.flags & reb::kNativeScriptIdentitySourceQueued) != 0 &&
           ((identity.flags & reb::kNativeScriptIdentityEval) != 0) == (id == 11) &&
           identity.start_line == (id == 10 ? 41U : 0U));
  }
  assert(Drain(queue) == 0 && reb::mojom::NativeProbeHost::artifacts == artifacts + 4);

  // The same call site again: the record names the digest, nothing is re-sent.
  const auto digest = payload.digest;
  auto repeat = StackPayload(Start(queue, 4).second);
  assert(repeat.digest == digest && repeat.state == 1 &&
         (repeat.flags & reb::kNativeRequestStackArtifactQueued) == 0);
  assert(Drain(queue) == 0 && reb::mojom::NativeProbeHost::artifacts == artifacts + 4);

  // A refused stack artifact is forgotten, so its repeat is sent again rather
  // than claiming the artifact was captured.
  scenario.seed = 8101;
  const auto [refused_parent, refused_event] = Start(queue, 4100);
  static_cast<void>(refused_parent);
  const auto refused_first = StackPayload(refused_event);
  assert((refused_first.flags & reb::kNativeRequestStackArtifactQueued) != 0);
  Drain(queue);
  transport.NativeStackArtifactRefused(refused_event.header.sequence_number);
  const auto resent_payload = StackPayload(Start(queue, 4101).second);
  assert(resent_payload.state == 1 &&
         (resent_payload.flags & reb::kNativeRequestStackArtifactQueued) != 0 &&
         resent_payload.digest == refused_first.digest);
  Drain(queue);
  const auto repeated = StackPayload(Start(queue, 4102).second);
  assert((repeated.flags & reb::kNativeRequestStackArtifactQueued) == 0);
  Drain(queue);

  // Runaway recursion keeps the innermost and outermost 512 frames.
  scenario.depth = 5000;
  scenario.scripts = 1;
  payload = StackPayload(Start(queue, 5).second);
  assert(payload.total_depth == 5000 && payload.recorded == 1024 && payload.omitted == 3976 &&
         (payload.flags & reb::kNativeRequestStackFramesOmitted) != 0);
  assert(Drain(queue) == 0);

  // Wasm frames from an import and an await chain, with the Wasm module's
  // identity joined by digest and never re-sent.
  scenario.depth = 6;
  scenario.scripts = 2;
  scenario.wasm = 2;
  scenario.async = 2;
  payload = StackPayload(Start(queue, 6).second);
  assert(payload.wasm_frames == 2 && payload.async_frames == 2 && payload.async_segments == 2 &&
         payload.innermost.kind == static_cast<std::uint8_t>(reb::NativeStackFrameKind::kWasm));
  const auto wasm_identity = IdentityPayload(Pop(queue));
  assert(wasm_identity.kind == static_cast<std::uint8_t>(reb::NativeScriptIdentityKind::kWasm) &&
         wasm_identity.flags == 0);
  assert(Drain(queue) == 0);
  scenario.wasm = 0;
  scenario.async = 40;
  payload = StackPayload(Start(queue, 7).second);
  assert(payload.async_frames == 32 && (payload.flags & reb::kNativeRequestStackAsyncTruncated));
  scenario.async = 0;
  assert(Drain(queue) == 0);

  // No script on the stack, and a worker loader thread.
  scenario.result = reb::NativeRequestStackWalkResult::kNoScript;
  assert(StackPayload(Start(queue, 8).second).state == 2);
  scenario.result = reb::NativeRequestStackWalkResult::kUnsupportedThread;
  assert(StackPayload(Start(queue, 9).second).state == 3);
  scenario.result = reb::NativeRequestStackWalkResult::kWalked;

  // 256 remembered digests: an evicted stack is sent again, never dropped.
  scenario.depth = 3;
  scenario.scripts = 1;
  const auto before_eviction = reb::mojom::NativeProbeHost::artifacts.load();
  for (std::uint32_t seed = 1; seed <= 300; ++seed) {
    scenario.seed = seed * 7;
    StackPayload(Start(queue, static_cast<std::int32_t>(100 + seed)).second);
    Drain(queue);
  }
  // At most 256 of those 300 are still remembered, so replaying them re-sends
  // at least 44, each as one more artifact.
  std::uint32_t resent = 0;
  for (std::uint32_t seed = 1; seed <= 300; ++seed) {
    scenario.seed = seed * 7;
    const auto value = StackPayload(Start(queue, static_cast<std::int32_t>(1000 + seed)).second);
    resent += (value.flags & reb::kNativeRequestStackArtifactQueued) != 0;
    Drain(queue);
  }
  assert(resent >= 300 - reb::kNativeRequestStackDigestTable &&
         reb::mojom::NativeProbeHost::artifacts == before_eviction + 300 + resent);

  // No per-configuration artifact budget: thousands of distinct stacks on
  // one thread are each captured and sent.
  const auto before_many = reb::mojom::NativeProbeHost::artifacts.load();
  for (std::uint32_t seed = 301; seed <= 5300; ++seed) {
    scenario.seed = seed * 7;
    const auto value = StackPayload(Start(queue, static_cast<std::int32_t>(2000 + seed)).second);
    Drain(queue);
    assert(value.state == 1 && (value.flags & reb::kNativeRequestStackArtifactQueued) != 0);
  }
  assert(reb::mojom::NativeProbeHost::artifacts == before_many + 5000);

  // A new configuration forgets digests and scripts.
  Configure(queue, 43);
  scenario.seed = 7;
  const auto fresh = StackPayload(Start(queue, 4000).second);
  assert(fresh.state == 1 && (fresh.flags & reb::kNativeRequestStackArtifactQueued) != 0);
  assert(IdentityPayload(Pop(queue)).script_id == 10);
  Drain(queue);

  // Without the Artifact category frames are walked but not retained.
  Configure(queue, 44, kForever, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kNetwork));
  const auto no_artifacts = reb::mojom::NativeProbeHost::artifacts.load();
  const auto unretained = StackPayload(Start(queue, 4001).second);
  assert(unretained.state == 4);
  const auto identity = IdentityPayload(Pop(queue));
  assert((identity.flags & reb::kNativeScriptIdentityNotRetained) != 0);
  assert(Drain(queue) == 0 && reb::mojom::NativeProbeHost::artifacts == no_artifacts);

  // A metadata session keeps frames, positions and digests, never script source.
  Configure(queue, 46, kForever, reb::kAllNativeProbeCategoryMask, false);
  scenario.seed = 7;
  const auto metadata_before = reb::mojom::NativeProbeHost::artifacts.load();
  const auto metadata = StackPayload(Start(queue, 4003).second);
  assert(metadata.state == 1 && (metadata.flags & reb::kNativeRequestStackArtifactQueued) != 0);
  const auto metadata_identity = IdentityPayload(Pop(queue));
  assert((metadata_identity.flags & reb::kNativeScriptIdentityNotRetained) != 0 &&
         (metadata_identity.flags & reb::kNativeScriptIdentitySourceQueued) == 0);
  assert(Drain(queue) == 0 && reb::mojom::NativeProbeHost::artifacts == metadata_before + 1);

  // Every frame from its own script: counting distinct scripts always ends.
  Configure(queue, 45);
  scenario.depth = reb::kNativeRequestStackSyncLimit;
  scenario.scripts = reb::kNativeRequestStackSyncLimit;
  const auto before_sources = reb::mojom::NativeProbeHost::artifacts.load();
  assert(StackPayload(Start(queue, 4002).second).scripts == reb::kNativeRequestStackSyncLimit);
  Drain(queue);
  // Sources are bounded by bytes, not by a small count: every script is sent.
  assert(reb::mojom::NativeProbeHost::artifacts - before_sources > 513);
  scenario.scripts = 3;
  transport.Disable();
  std::cout << "PASS request stacks: disabled, depth bounds, Wasm, await, dedupe, "
               "eviction, 5,000 distinct stacks with no budget and script identity\n";
}

#include "request_stack_async_tests.h"
#include "request_stack_dedicated_worker_tests.h"
#include "request_stack_message_tests.h"
#include "request_stack_starter_tests.h"
#include "request_stack_worker_refusal_tests.h"
}  // namespace
