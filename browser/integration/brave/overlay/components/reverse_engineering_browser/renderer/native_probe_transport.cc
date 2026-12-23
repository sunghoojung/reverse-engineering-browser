// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/renderer/native_probe_transport.h"

#include <array>
#include <atomic>
#include <bit>
#include <limits>
#include <memory>
#include <optional>
#include <utility>
#include <vector>
#include "brave/components/reverse_engineering_browser/common/native_wasm_guest_adapter.h"
#include "brave/components/reverse_engineering_browser/renderer/native_request_stack.h"

#include "base/functional/bind.h"
#include "base/location.h"
#include "base/task/sequenced_task_runner.h"
#include "base/task/single_thread_task_runner.h"
#include "base/threading/platform_thread.h"
#include "base/time/time.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_queue.h"
#include "brave/components/reverse_engineering_browser/common/native_session_expiry.h"
#include "brave/components/reverse_engineering_browser/renderer/native_debugger_observation.h"
#include "brave/components/reverse_engineering_browser/renderer/native_probe_sink.h"
#include "brave/components/reverse_engineering_browser/renderer/native_recording_sink.h"
#include "brave/components/reverse_engineering_browser/renderer/native_script_cookie_sink.h"
#include "brave/components/reverse_engineering_browser/renderer/native_script_position.h"
#include "brave/components/reverse_engineering_browser/renderer/native_service_worker_answer.h"
#include "mojo/public/cpp/base/big_buffer.h"
#include "third_party/blink/public/platform/platform.h"
#include "third_party/blink/public/web/web_local_frame.h"
#include "v8/include/v8-callbacks.h"
#include "v8/include/v8-native-wasm-dispatch.h"

namespace reb {

namespace {

std::uint64_t CurrentFrameId() noexcept {
  const blink::WebLocalFrame* const frame = blink::WebLocalFrame::FrameForCurrentContext();
  if (!frame) {
    return 0;
  }
  // GetLocalFrameToken() returns by value; a reference into it would dangle.
  const base::UnguessableToken token = frame->GetLocalFrameToken().value();
  return NativeFrameIdOf(token.GetHighForSerialization(), token.GetLowForSerialization());
}

// Fixed-layout probe records cross Mojo as their exact bytes.
std::vector<std::uint8_t> EventRecordBytes(const NativeProbeEvent& event) {
  const auto bytes = std::bit_cast<std::array<std::uint8_t, sizeof(NativeProbeEvent)>>(event);
  return {bytes.begin(), bytes.end()};
}

// On the IO thread, so a main thread that never leaves its Wasm loop still has
// its sample window closed.
void EndWasmSkipsAfter(const std::uint64_t budget_epoch, const std::uint64_t delay_ns) noexcept {
  blink::Platform::Current()->GetIOTaskRunner()->PostDelayedTask(
      FROM_HERE,
      base::BindOnce(
          [](const std::uint64_t epoch) { NativeProbeSink::Get().EndNativeWasmSkips(epoch); },
          budget_epoch),
      base::Nanoseconds(static_cast<std::int64_t>(delay_ns)));
}

// How long a stop tries to read the cookie table while a page thread holds it.
// The gap that names the loss after that must still reach the queue: the browser
// closes it 250 ms after it asked.
constexpr std::uint64_t kNameUnwrittenReadsAfterNs = 150'000'000;

// On the IO thread. Writes what the sinks hold for `generation` now and again
// every settle time, because the page runs on and a full ring refuses, until
// the browser closes `queue` or the time limit passes. The queue is in a mapping
// that is kept for the life of the process.
void WriteHeldCountsUntilClosed(const std::uint64_t generation,
                                NativeProbeQueue* const queue,
                                const bool browser_waits,
                                const std::uint64_t name_reads_after_ns) {
  const auto held = NativeProbeSink::Get().WriteHeldCounts(generation);
  if (held == NativeProbeSink::HeldCounts::kEnded || !queue || queue->IsClosed())
    return;
  const bool reads_written =
      NativeScriptCookieSink::Get().WriteRemainders(generation, name_reads_after_ns);
  if (browser_waits && reads_written && held == NativeProbeSink::HeldCounts::kWritten)
    queue->NoteLastCountsWritten();
  blink::Platform::Current()->GetIOTaskRunner()->PostDelayedTask(
      FROM_HERE,
      base::BindOnce(&WriteHeldCountsUntilClosed, generation, base::Unretained(queue),
                     browser_waits, name_reads_after_ns),
      base::Nanoseconds(static_cast<std::int64_t>(NativeProbeSink::kNativeWasmFinalCountSettleNs)));
}

// `delay_ns` from now, which is when the counted sampling has settled.
void WriteLastCountsAfter(const std::uint64_t delay_ns,
                          const std::uint64_t generation,
                          NativeProbeQueue* const queue,
                          const bool browser_waits) {
  blink::Platform::Current()->GetIOTaskRunner()->PostDelayedTask(
      FROM_HERE,
      base::BindOnce(
          [](const std::uint64_t ended, NativeProbeQueue* const open, const bool waits) {
            NativeProbeSink::Get().FinishNativeWasmSampling(ended);
            // Before the time limit there is one last pass instead.
            WriteHeldCountsUntilClosed(
                ended, open, waits,
                waits ? static_cast<std::uint64_t>(
                            base::TimeTicks::Now().since_origin().InNanoseconds()) +
                            kNameUnwrittenReadsAfterNs
                      : std::numeric_limits<std::uint64_t>::max());
          },
          generation, base::Unretained(queue), browser_waits),
      base::Nanoseconds(static_cast<std::int64_t>(delay_ns)));
}

// The answer to AwaitStreamEnd.
void AnswerLastCounts(const std::uint64_t generation,
                      NativeProbeQueue* const queue,
                      const bool write_counts) {
  if (!write_counts)
    return;
  NativeProbeSink::Get().EndCountedSampling(generation);
  WriteLastCountsAfter(NativeProbeSink::kNativeWasmFinalCountSettleNs, generation, queue,
                       /*browser_waits=*/true);
}

template <std::atomic<std::uint64_t> v8::WasmDispatchSkipCounts::*kCount>
const std::atomic<std::uint64_t>* SkipWasmSite(const NativeProbeSink::NativeWasmSkipGroup group) {
  const auto* const counts = v8::SkipWasmDispatchSite(static_cast<v8::WasmDispatchGroup>(group));
  return counts ? &(counts->*kCount) : nullptr;
}

// The sites of a table, or nullopt for a malformed one or one the browser
// could not place in shared memory.
std::optional<std::vector<NativeJsInvocationSite>> DecodeInvocationSites(
    const mojo_base::BigBuffer& records) {
  if (records.storage_type() == mojo_base::BigBuffer::StorageType::kInvalidBuffer)
    return std::nullopt;
  return DecodeNativeJsInvocationSites(std::span<const std::uint8_t>(records));
}

}  // namespace

NativeProbeTransport& NativeProbeTransport::Get() {
  static base::NoDestructor<NativeProbeTransport> transport;
  return *transport;
}

NativeProbeTransport::NativeProbeTransport() = default;

NativeProbeTransport::~NativeProbeTransport() = default;

// static
void NativeProbeTransport::WriteLastCountsAtTheEnd(const std::uint64_t generation,
                                                   const std::uint64_t delay_ns) noexcept {
  // Configure stored this configuration's queue before it gave the sink its
  // emitters, which is what calls this.
  auto* const queue = Get().queue_.load(std::memory_order_acquire);
  // A session without a time limit has nothing to be before, and its delay is
  // past what a timer takes.
  if (delay_ns <= kNativeLongestExpiryTimerNs)
    WriteLastCountsAfter(delay_ns, generation, queue, /*browser_waits=*/false);
  if (!queue || !Get().host_.is_bound())
    return;
  // A SharedRemote answers on the sequence that asked, so the IO thread asks.
  blink::Platform::Current()->GetIOTaskRunner()->PostTask(
      FROM_HERE,
      base::BindOnce(
          [](const mojo::SharedRemote<mojom::NativeProbeHost>& host, const std::uint64_t asked,
             NativeProbeQueue* const open) {
            host->AwaitStreamEnd(base::BindOnce(&AnswerLastCounts, asked, base::Unretained(open)));
          },
          Get().host_, generation, base::Unretained(queue)));
}

// The first call in the process sets them; later ones change nothing.
// static
void NativeProbeTransport::InstallWasmHooks() noexcept {
  using Group = NativeProbeSink::NativeWasmSkipGroup;
  static_assert(NativeProbeSink::kNativeWasmSkipGroupCount == v8::kWasmDispatchGroupCount);
  static_assert(NativeProbeSink::kNativeWasmUnobserved == v8::kWasmDispatchUnobserved);
  static_assert(static_cast<int>(Group::kDocument) ==
                static_cast<int>(v8::WasmDispatchGroup::kDocument));
  static_assert(static_cast<int>(Group::kWorker) ==
                static_cast<int>(v8::WasmDispatchGroup::kWorker));
  static_assert(static_cast<int>(Group::kWorklet) ==
                static_cast<int>(v8::WasmDispatchGroup::kWorklet));
  NativeProbeSink::NativeWasmSkipControl br_table;
  NativeProbeSink::NativeWasmSkipControl call_indirect;
  for (std::size_t group = 0; group < br_table.windows.size(); ++group) {
    auto* const windows = v8::GetWasmDispatchWindows(static_cast<v8::WasmDispatchGroup>(group));
    br_table.windows.at(group) = &windows->br_table;
    call_indirect.windows.at(group) = &windows->call_indirect;
  }
  br_table.skip_site = &SkipWasmSite<&v8::WasmDispatchSkipCounts::br_table>;
  call_indirect.skip_site = &SkipWasmSite<&v8::WasmDispatchSkipCounts::call_indirect>;
  NativeProbeSink::Get().SetNativeWasmHostCalls(&v8::CurrentWasmHostCall, &v8::EnsureWasmHostCall);
  NativeProbeSink::Get().SetNativeWasmSkips(br_table, call_indirect, &EndWasmSkipsAfter,
                                            &NativeProbeTransport::WriteLastCountsAtTheEnd);
}

void NativeProbeTransport::Connect(mojo::PendingRemote<mojom::NativeProbeHost> pending_host) {
  // A browser with capture flags compiles every module with the hooks. Until a
  // session starts, they call nothing.
  InstallWasmHooks();
  if (host_.is_bound() || !pending_host.is_valid()) {
    return;
  }

  // A SharedRemote sends every message, EventsAvailable among them, from the
  // sequence it is bound to. The IO thread keeps running while a main-thread
  // task runs page script, so the browser hears that the ring is filling and
  // drains it during a synchronous burst, not after the task ends.
  host_.Bind(std::move(pending_host), blink::Platform::Current()->GetIOTaskRunner());
  host_.set_disconnect_handler(
      base::BindOnce(&NativeProbeTransport::Disable, base::Unretained(this)),
      base::SequencedTaskRunner::GetCurrentDefault());
}

void NativeProbeTransport::BindClient(
    mojo::PendingAssociatedReceiver<mojom::NativeProbeClient> receiver) {
  receiver_.reset();
  receiver_.Bind(std::move(receiver));
  // The renderer's main thread handles the browser's answers, among them the
  // return of artifact credit, so it is the one thread that never waits for
  // credit (NativeProbeSink::SetCreditReceiverThread).
  NativeProbeSink::Get().SetCreditReceiverThread(
      static_cast<std::uint64_t>(base::PlatformThread::CurrentId().raw()));
}

void NativeProbeTransport::Configure(const std::uint64_t session_id,
                                     const std::uint64_t category_mask,
                                     const std::uint64_t expires_at_monotonic_ns,
                                     const bool capture_canvas_images,
                                     base::UnsafeSharedMemoryRegion queue_region,
                                     const std::uint64_t wasm_capture_epoch,
                                     const std::string& guest_adapter_json,
                                     const std::vector<std::uint8_t>& js_dispatch_sites,
                                     std::optional<mojo_base::BigBuffer> js_invocation_sites,
                                     const bool js_invocation_digests,
                                     const bool capture_request_content,
                                     const bool capture_browser_internal,
                                     const bool complete_recording) {
  Disable();
  const std::uint64_t now =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  if (session_id == 0 || !IsValidNativeProbeCategoryMask(category_mask) ||
      expires_at_monotonic_ns <= now || !queue_region.IsValid() ||
      queue_region.GetSize() != sizeof(NativeProbeQueue)) {
    return;
  }

  base::WritableSharedMemoryMapping mapping = queue_region.Map();
  if (!mapping.IsValid() || mapping.size() != sizeof(NativeProbeQueue)) {
    return;
  }

  auto* const queue = static_cast<NativeProbeQueue*>(mapping.memory());
  if (!queue->IsValid()) {
    return;
  }

  queue_mappings_.push_back(std::move(mapping));
  queue_.store(queue, std::memory_order_release);
  // Before the emitters, so every number a record of this configuration takes
  // is published; the mapping is kept for the life of the process.
  NativeProbeSink::Get().BindSequenceQueue(queue);
  wasm_capture_epoch_.store(wasm_capture_epoch, std::memory_order_release);
  InstallWasmHooks();
  NativeProbeSink::Get().SetNativeWasmDispatchEmitter(&EmitWasmDispatch);
  NativeProbeSink::Get().SetNativeWasmIndirectEmitter(&EmitWasmIndirect);
  NativeProbeSink::Get().SetNativeWasmExecutionEmitter(&EmitWasmExecution);
  NativeProbeSink::Get().SetEmitters(
      &NativeProbeTransport::EmitStatus, &NativeProbeTransport::EmitArtifact, session_id,
      category_mask, expires_at_monotonic_ns, capture_canvas_images, &CurrentFrameId,
      {.capture_request_content = capture_request_content,
       .capture_browser_internal = capture_browser_internal,
       .exclusion_counter = &NativeProbeTransport::CountExclusion,
       .target_emitter = &NativeProbeTransport::EmitRendererTarget,
       .answer_emitter = &NativeProbeTransport::EmitServiceWorkerAnswer,
       .complete_recording = complete_recording});
  NativeScriptCookieSink::Get().Configure(capture_request_content, &CurrentNativeScriptFrame);
  if (!guest_adapter_json.empty())
    NativeProbeSink::Get().ConfigureNativeWasmGuest(ParseNativeWasmGuestAdapter(guest_adapter_json),
                                                    &EmitNativeGuest, &EmitNativeGuestHost);
  if (!js_dispatch_sites.empty()) {
    // A malformed list arms nothing. Its zero-length placeholder site is
    // refused by the sink, which reports the configuration's input gap.
    std::array<NativeJsDispatchSite, kNativeJsDispatchSiteLimit> sites{};
    const std::size_t count = DecodeNativeJsDispatchSites(js_dispatch_sites, sites);
    NativeProbeSink::Get().ConfigureNativeJsDispatch(
        std::span<const NativeJsDispatchSite>(sites.data(), count ? count : 1));
  }
  if (js_invocation_sites) {
    // A malformed list, or one the browser could not place in shared memory,
    // arms nothing and is the configuration's input gap. An empty one tracks
    // functions that later revisions arm.
    const auto sites = DecodeInvocationSites(*js_invocation_sites);
    NativeProbeSink::Get().ConfigureNativeJsInvocation(
        sites ? std::span<const NativeJsInvocationSite>(*sites)
              : std::span<const NativeJsInvocationSite>(),
        js_invocation_digests, sites.has_value());
  }
  // After the sink holds the sites, and after the emitters: every isolate of
  // the process, a worker's included, reads them now on its own thread, so that
  // one which compiles nothing more still reports the sites it compiled before.
  if (!js_dispatch_sites.empty() || js_invocation_sites)
    v8::JsSitesChanged();
  // After emitters, so a jitless notice can be admitted.
  NativeProbeSink::Get().ProbeNativeWasmLimits();
}

void NativeProbeTransport::SetWasmSampleBudget(const std::vector<std::uint8_t>& policy) {
  NativeWasmSampleBudgetPolicy decoded;
  if (!DecodeNativeWasmSampleBudgetPolicy(policy, decoded))
    return;
  NativeProbeSink::Get().SetNativeWasmSampleBudgetPolicy(decoded);
}

void NativeProbeTransport::ResetWasmSampleBudgets() {
  NativeProbeSink::Get().ResetNativeWasmSampleBudgets();
}

void NativeProbeTransport::UpdateJsInvocationSites(mojo_base::BigBuffer js_invocation_sites) {
  const auto sites = DecodeInvocationSites(js_invocation_sites);
  NativeProbeSink::Get().UpdateNativeJsInvocationSites(
      sites ? std::span<const NativeJsInvocationSite>(*sites)
            : std::span<const NativeJsInvocationSite>(),
      sites.has_value());
  v8::JsSitesChanged();
}

void NativeProbeTransport::SetDebuggerWatchScope(mojom::NativeWatchScopePtr scope) {
  std::optional<NativeWatchScope> kept;
  if (scope) {
    NativeWatchScope rebuilt;
    rebuilt.serial = scope->serial;
    rebuilt.origin = scope->origin;
    rebuilt.top_frame = scope->top_frame;
    // A rule this renderer cannot hold exactly refuses the whole scope.
    bool held = true;
    for (const auto& rule : scope->requests) {
      held = held && rule && rebuilt.rules.AddRequest(rule->url_contains, rule->method);
    }
    for (const auto& type : scope->events) {
      held = held && rebuilt.rules.AddEvent(type);
    }
    rebuilt.rules.timers = scope->timers;
    rebuilt.rules.csp = scope->csp;
    rebuilt.rules.uncaught = scope->uncaught || scope->caught;
    rebuilt.rules.caught = scope->caught;
    if (held) {
      kept = std::move(rebuilt);
    }
  }
  NativeDebuggerWatch::SetScope(std::move(kept));
}

void NativeProbeTransport::Disable() {
  NativeScriptCookieSink::Get().Flush();
  wasm_capture_epoch_.store(0, std::memory_order_release);
  // Wasm callbacks then fail their first enabled check, not a later one.
  NativeProbeSink::Get().SetNativeWasmDispatchEmitter(nullptr);
  NativeProbeSink::Get().SetNativeWasmIndirectEmitter(nullptr);
  NativeProbeSink::Get().SetNativeWasmExecutionEmitter(nullptr);
  NativeProbeSink::Get().SetEmitters(nullptr, nullptr, 0, 0, 0, false);
  // After the emitters: a probe that is still running takes its last number
  // from the queue, and every number after this one is refused.
  NativeProbeSink::Get().UnbindSequenceQueue();
  queue_.store(nullptr, std::memory_order_release);
}

void NativeProbeTransport::NativeStackArtifactRefused(const std::uint64_t creator_event_id) {
  NativeRequestStackWalk::StackArtifactRefused(creator_event_id);
}

void NativeProbeTransport::ReleaseArtifactCredit(const std::uint64_t bytes) {
  NativeProbeSink::Get().ReleaseArtifactCredit(bytes);
}

void NativeProbeTransport::NativeSourceArtifactSettled(const std::uint64_t creator_event_id,
                                                       const bool stored) {
  NativeProbeSink::Get().SourceArtifactSettled(creator_event_id, stored);
}

void NativeProbeTransport::GrantRecordingRings(const std::uint64_t session_id,
                                               std::vector<base::File> rings) {
  // Only a session that keeps a complete recording has rings, and a ring of
  // another session is refused by the sink. Refused here too when this
  // configuration is not a complete recording: nothing could wait for them.
  if (!NativeProbeSink::Get().IsCompleteRecording()) {
    return;
  }
  NativeRecording& recording = NativeRecording::Get();
  recording.SetRingRequester(&NativeProbeTransport::RequestRecordingRings);
  recording.AddRings(session_id, std::move(rings));
}

// static
void NativeProbeTransport::RequestRecordingRings(const std::uint32_t count) {
  // Any thread may ask: the message goes out on that thread's own connection
  // and nothing waits for the answer, which arrives on the main thread.
  auto* const host = Get().HostForCurrentSequence();
  if (*host) {
    (*host)->RequestRecordingRings(count);
  }
}

void NativeProbeTransport::NativeGuestModuleStatus(const std::uint64_t wasm_capture_epoch,
                                                   const std::uint64_t module_token,
                                                   const bool accepted) {
  // A verdict for a retired configuration must not release a newer binding.
  const auto epoch = wasm_capture_epoch_.load(std::memory_order_acquire);
  if (!epoch || epoch != wasm_capture_epoch || !module_token)
    return;
  NativeProbeSink::Get().NoteNativeGuestModuleStatus(module_token, accepted);
}

NativeProbeEmitStatus NativeProbeTransport::EmitStatus(
    const NativeProbeEvent& event,
    const std::uint64_t config_generation) noexcept {
  return Get().EmitEvent(event, config_generation);
}

bool NativeProbeTransport::EmitWasmDispatch(const NativeWasmDispatchObservation& observation,
                                            const std::uint64_t generation) noexcept {
  auto& transport = Get();
  const auto epoch = transport.wasm_capture_epoch_.load(std::memory_order_acquire);
  NativeProbeEvent event;
  event.header = observation.header;
  // Number 0 is a take the retired word refused: the stream ended and no
  // successor is bound, so the record is in no stream (the sequence counter
  // counted it). Sending it would make the browser store an unnumbered record.
  if (!epoch || event.header.sequence_number == 0 ||
      !NativeProbeSink::Get().CanAdmitEvent(event, generation))
    return false;
  auto* host = transport.HostForCurrentSequence();
  if (!*host || !NativeProbeSink::Get().CanAdmitEvent(event, generation) ||
      epoch != transport.wasm_capture_epoch_.load(std::memory_order_acquire))
    return false;
  // Header only: the Wasm records of the stream hold the rest.
  NativeRecording::NoteEvent(event);
  transport.AppendWasmRecord(
      *host, epoch,
      mojom::NativeWasmRecord::NewDispatch(mojom::NativeWasmDispatchRecord::New(
          event.header.session_id, event.header.sequence_number, event.header.monotonic_time_ns,
          event.header.process_id, event.header.thread_id, event.header.frame_id,
          observation.execution_context_id, observation.document_token_high,
          observation.document_token_low, observation.function_index,
          observation.module_byte_offset, observation.selector, observation.table_count,
          observation.caller_observed, observation.caller_kind, observation.caller_function_index,
          observation.sample_index, observation.js_invocation_state, observation.js_invocation_id,
          std::string(observation.source_url), observation.module_token,
          mojo_base::BigBuffer(observation.module_bytes), observation.module_bytes.size())));
  return true;
}

bool NativeProbeTransport::EmitWasmIndirect(const NativeWasmIndirectObservation& observation,
                                            const std::uint64_t generation) noexcept {
  auto& transport = Get();
  const auto epoch = transport.wasm_capture_epoch_.load(std::memory_order_acquire);
  NativeProbeEvent event;
  event.header = observation.header;
  // Number 0 is a take the retired word refused: the stream ended and no
  // successor is bound, so the record is in no stream (the sequence counter
  // counted it). Sending it would make the browser store an unnumbered record.
  if (!epoch || event.header.sequence_number == 0 ||
      !NativeProbeSink::Get().CanAdmitEvent(event, generation))
    return false;
  auto* host = transport.HostForCurrentSequence();
  if (!*host || !NativeProbeSink::Get().CanAdmitEvent(event, generation) ||
      epoch != transport.wasm_capture_epoch_.load(std::memory_order_acquire))
    return false;
  // Header only: the Wasm records of the stream hold the rest.
  NativeRecording::NoteEvent(event);
  transport.AppendWasmRecord(
      *host, epoch,
      mojom::NativeWasmRecord::NewIndirect(mojom::NativeWasmIndirectRecord::New(
          event.header.session_id, event.header.sequence_number, event.header.monotonic_time_ns,
          event.header.process_id, event.header.thread_id, event.header.frame_id,
          observation.execution_context_id, observation.document_token_high,
          observation.document_token_low, observation.function_index,
          observation.module_byte_offset, observation.table_index, observation.slot,
          observation.callee_function_index, static_cast<std::uint32_t>(observation.resolution),
          observation.sample_index, observation.js_invocation_state, observation.js_invocation_id,
          std::string(observation.source_url), observation.module_token,
          mojo_base::BigBuffer(observation.module_bytes), observation.module_bytes.size())));
  return true;
}

bool NativeProbeTransport::EmitWasmExecution(const NativeWasmExecutionObservation& observation,
                                             const std::uint64_t generation) noexcept {
  auto& transport = Get();
  const auto epoch = transport.wasm_capture_epoch_.load(std::memory_order_acquire);
  NativeProbeEvent event;
  event.header = observation.header;
  // Number 0 is a take the retired word refused: the stream ended and no
  // successor is bound, so the record is in no stream (the sequence counter
  // counted it). Sending it would make the browser store an unnumbered record.
  if (!epoch || event.header.sequence_number == 0 ||
      !NativeProbeSink::Get().CanAdmitEvent(event, generation))
    return false;
  auto* host = transport.HostForCurrentSequence();
  if (!*host || !NativeProbeSink::Get().CanAdmitEvent(event, generation) ||
      epoch != transport.wasm_capture_epoch_.load(std::memory_order_acquire))
    return false;
  // Header only: the Wasm records of the stream hold the rest.
  NativeRecording::NoteEvent(event);
  transport.AppendWasmRecord(
      *host, epoch,
      mojom::NativeWasmRecord::NewExecution(mojom::NativeWasmExecutionRecord::New(
          event.header.session_id, event.header.sequence_number, event.header.monotonic_time_ns,
          event.header.process_id, event.header.thread_id, event.header.frame_id,
          observation.execution_context_id, observation.document_token_high,
          observation.document_token_low, observation.invocation_id, observation.function_index,
          observation.module_byte_offset, observation.related_sample_index,
          static_cast<std::uint8_t>(observation.kind),
          static_cast<std::uint8_t>(observation.reason),
          static_cast<std::uint8_t>(observation.bounds), observation.known,
          static_cast<std::uint8_t>(observation.related_stream), observation.js_invocation_state,
          observation.js_invocation_id, std::string(observation.source_url),
          observation.module_token, mojo_base::BigBuffer(observation.module_bytes),
          observation.module_bytes.size())));
  return true;
}

bool NativeProbeTransport::EmitNativeGuest(const NativeGuestCapture& capture,
                                           std::uint64_t generation) noexcept {
  auto& transport = Get();
  const auto epoch = transport.wasm_capture_epoch_.load(std::memory_order_acquire);
  if (!epoch || capture.dispatch.header.sequence_number == 0 ||
      capture.invocation.header.sequence_number == 0 ||
      !NativeProbeSink::Get().CanAdmitEvent(capture.dispatch, generation) ||
      capture.bytecode_bytes.size() > kNativeGuestSnapshotLimit ||
      capture.adapter_json.size() > kNativeGuestAdapterLimit)
    return false;
  auto* host = transport.HostForCurrentSequence();
  if (!*host || epoch != transport.wasm_capture_epoch_.load(std::memory_order_acquire) ||
      !NativeProbeSink::Get().CanAdmitEvent(capture.dispatch, generation))
    return false;
  NativeRecording::NoteEvent(capture.invocation);
  NativeRecording::NoteEvent(capture.dispatch);
  const auto invocation = EventRecordBytes(capture.invocation);
  const auto dispatch = EventRecordBytes(capture.dispatch);
  transport.FlushWasmRecords();
  // The invocation marker repeats its number in each sample of an activation:
  // only its first send is a new number.
  if (NativeProbeQueue* const queue = transport.queue_.load(std::memory_order_acquire))
    queue->NoteNumbersSentByMojo(capture.invocation_is_new ? 2 : 1);
  (*host)->CaptureNativeGuest(
      epoch, invocation, dispatch, capture.execution_context_id, capture.document_token_high,
      capture.document_token_low, std::string(capture.source_url),
      std::string(capture.adapter_json), mojo_base::BigBuffer(capture.module_bytes),
      mojo_base::BigBuffer(capture.bytecode_bytes), capture.module_bytes.size());
  return true;
}
bool NativeProbeTransport::EmitNativeGuestHost(const NativeProbeEvent& event,
                                               std::uint64_t generation) noexcept {
  auto& transport = Get();
  const auto epoch = transport.wasm_capture_epoch_.load(std::memory_order_acquire);
  if (!epoch || !event.header.parent_event_id || event.header.sequence_number == 0 ||
      !NativeProbeSink::Get().CanAdmitEvent(event, generation))
    return false;
  auto* host = transport.HostForCurrentSequence();
  if (!*host || epoch != transport.wasm_capture_epoch_.load(std::memory_order_acquire) ||
      !NativeProbeSink::Get().CanAdmitEvent(event, generation))
    return false;
  NativeRecording::NoteEvent(event);
  transport.FlushWasmRecords();
  if (NativeProbeQueue* const queue = transport.queue_.load(std::memory_order_acquire))
    queue->NoteNumbersSentByMojo(1);
  (*host)->CaptureNativeGuestHost(epoch, EventRecordBytes(event));
  return true;
}

// The renderer took the child's sequence; the browser emits the record with
// its target artifact after draining the parent from the ring.
bool NativeProbeTransport::EmitRendererTarget(const NativeProbeEvent& child,
                                              const std::string_view origin,
                                              const std::string_view target,
                                              const std::uint64_t generation) noexcept {
  auto& transport = Get();
  if (!transport.queue_.load(std::memory_order_acquire) || child.header.sequence_number == 0 ||
      !NativeProbeSink::Get().CanAdmitEvent(child, generation)) {
    return false;
  }
  auto* host = transport.HostForCurrentSequence();
  if (!*host) {
    return false;
  }
  NativeRecording::NoteEvent(child);
  transport.FlushWasmRecords();
  if (NativeProbeQueue* const queue = transport.queue_.load(std::memory_order_acquire))
    queue->NoteNumbersSentByMojo(1);
  (*host)->CaptureRendererTarget(EventRecordBytes(child), std::string(origin), std::string(target));
  return true;
}

// The answer has no number of this stream: the browser records it.
void NativeProbeTransport::EmitServiceWorkerAnswer(const std::uint64_t session_id,
                                                   const std::uint32_t request_id,
                                                   const std::uint64_t frame_id,
                                                   NativeServiceWorkerAnswer& answer) noexcept {
  auto& transport = Get();
  auto* const host = transport.HostForCurrentSequence();
  if (!transport.queue_.load(std::memory_order_acquire) || !*host) {
    return;
  }
  (*host)->CaptureServiceWorkerAnswer(
      session_id, request_id, frame_id,
      mojom::NativeServiceWorkerAnswer::New(
          answer.url, answer.resource_type, answer.mime_type,
          std::vector<std::uint8_t>(answer.raw_headers.begin(), answer.raw_headers.end()),
          answer.has_body, std::move(answer.body)));
}

bool NativeProbeTransport::EmitArtifact(const NativeArtifactKind kind,
                                        const NativeArtifactCaptureOrigin capture_origin,
                                        const std::uint64_t creator_event_id,
                                        const std::uint64_t execution_context_id,
                                        const std::uint64_t frame_id,
                                        const std::string_view source_url,
                                        const std::span<const std::uint8_t> content,
                                        const NativeRuntimeScript& script,
                                        const std::uint64_t credit_bytes) noexcept {
  return Get().EmitGeneratedArtifact(kind, capture_origin, creator_event_id, execution_context_id,
                                     frame_id, source_url, content, script, credit_bytes);
}

NativeProbeEmitStatus NativeProbeTransport::EmitEvent(
    const NativeProbeEvent& event,
    const std::uint64_t config_generation) noexcept {
  NativeProbeQueue* const queue = queue_.load(std::memory_order_acquire);
  // Acquire the mapping before validating its policy generation. Configure
  // clears the old sink generation before publishing a replacement queue, and
  // publishes that queue before enabling its new sink generation. A stale
  // producer can therefore finish only in the retained old mapping, never in
  // a replacement mapping (including reconfiguration with the same session ID).
  // Number 0: the stream ended and no successor is bound yet, so the record is
  // in no stream and nothing counts it.
  if (event.header.sequence_number == 0) {
    return NativeProbeEmitStatus::kRejected;
  }
  if (!queue || !NativeProbeSink::Get().CanAdmitEvent(event, config_generation)) {
    NativeProbeSink::Get().NoteSequenceUnadmitted();
    return NativeProbeEmitStatus::kRejected;
  }
  // Before the queue, which may refuse it: a complete recording keeps the copy
  // either way (protocol/native-recording-stream-v1.md, `event` records). A
  // record that was refused above, or that has no number, is in no stream and
  // is not copied.
  NativeRecording::NoteEvent(event);
  // A full or closed queue counts the refusal itself, in records and in
  // numbers (NativeProbeQueue::TryPush).
  if (!queue->TryPush(event, NativeProbeDropWeight(event))) {
    return NativeProbeEmitStatus::kQueueFull;
  }

  if (!queue->MarkNotificationPending()) {
    return NativeProbeEmitStatus::kAdmitted;
  }

  auto* const thread_host = HostForCurrentSequence();
  if (*thread_host) {
    (*thread_host)->EventsAvailable();
  }
  return NativeProbeEmitStatus::kAdmitted;
}

void NativeProbeTransport::CountExclusion(const std::uint8_t exclusion_class,
                                          const std::uint64_t session_id,
                                          const std::uint64_t config_generation) noexcept {
  auto& transport = Get();
  NativeProbeQueue* const queue = transport.queue_.load(std::memory_order_acquire);
  NativeProbeEvent scope;
  scope.header.category = NativeProbeCategory::kNetwork;
  scope.header.session_id = session_id;
  // Same retained-mapping rule as EmitEvent; the browser reports the count
  // at its next drain, so the wake-up is shared with ordinary records.
  if (!queue || !NativeProbeSink::Get().CanAdmitEvent(scope, config_generation)) {
    return;
  }
  queue->CountExclusion(exclusion_class);
  if (!queue->MarkNotificationPending()) {
    return;
  }
  auto* const thread_host = transport.HostForCurrentSequence();
  if (*thread_host) {
    (*thread_host)->EventsAvailable();
  }
}

bool NativeProbeTransport::EmitGeneratedArtifact(const NativeArtifactKind kind,
                                                 const NativeArtifactCaptureOrigin capture_origin,
                                                 const std::uint64_t creator_event_id,
                                                 const std::uint64_t execution_context_id,
                                                 const std::uint64_t frame_id,
                                                 const std::string_view source_url,
                                                 const std::span<const std::uint8_t> content,
                                                 const NativeRuntimeScript& script,
                                                 const std::uint64_t credit_bytes) noexcept {
  auto* const thread_host = HostForCurrentSequence();
  if ((script.capture_generation != 0 &&
       script.capture_generation != NativeProbeSink::Get().RuntimeCaptureGeneration()) ||
      !*thread_host) {
    NativeProbeSink::Get().ReleaseArtifactCredit(credit_bytes);
    return false;
  }
  // The browser releases credit_bytes once it has copied the content out, on
  // every path, including a buffer it could not map.
  FlushWasmRecords();
  (*thread_host)
      ->CaptureGeneratedArtifact(
          static_cast<std::uint16_t>(kind), static_cast<std::uint16_t>(capture_origin),
          creator_event_id, execution_context_id, frame_id, std::string(source_url),
          mojo_base::BigBuffer(content), script.script_id, script.is_eval,
          mojo_base::BigBuffer(script.source), script.session_id, credit_bytes);
  return true;
}

NativeProbeTransport::WasmRecordBatch::WasmRecordBatch() = default;
NativeProbeTransport::WasmRecordBatch::~WasmRecordBatch() = default;

void NativeProbeTransport::WasmRecordBatch::Send() {
  base::AutoLock hold(lock);
  SendLocked();
}

void NativeProbeTransport::WasmRecordBatch::SendLocked() {
  if (records.empty())
    return;
  // Before the send, so a number is never both in the browser's hands and
  // missing from this count; a process killed between the two leaves a
  // number the browser reads as missing and reports.
  if (host) {
    if (queue)
      queue->NoteNumbersSentByMojo(records.size());
    host->CaptureWasmRecords(epoch, std::move(records));
  }
  records.clear();
}

NativeProbeTransport::WasmRecordBatchOwner::WasmRecordBatchOwner()
    : batch(std::make_shared<WasmRecordBatch>()) {}

NativeProbeTransport::WasmRecordBatchOwner::~WasmRecordBatchOwner() {
  batch->Send();
}

// Runs on the IO thread, which keeps running while a page computes.
void NativeProbeTransport::SendOverdueWasmRecords(const std::shared_ptr<WasmRecordBatch>& batch) {
  WasmRecordBatch& overdue = *batch;
  base::AutoLock hold(overdue.lock);
  overdue.deadline_posted = false;
  overdue.SendLocked();
}

void NativeProbeTransport::AppendWasmRecord(const mojo::SharedRemote<mojom::NativeProbeHost>& host,
                                            const std::uint64_t epoch,
                                            mojom::NativeWasmRecordPtr record) {
  auto* owner = wasm_batches_.Get();
  if (!owner) {
    wasm_batches_.Set(std::make_unique<WasmRecordBatchOwner>());
    owner = wasm_batches_.Get();
  }
  WasmRecordBatch& batch = *owner->batch;
  bool post_deadline = false;
  {
    base::AutoLock hold(batch.lock);
    // A batch carries one configuration: an older one's records go first, and
    // the browser refuses them as it refuses any stale record.
    if (batch.epoch != epoch)
      batch.SendLocked();
    // A batch goes to the remote its first record was recorded with.
    if (batch.records.empty()) {
      batch.host = host;
      batch.queue = queue_.load(std::memory_order_acquire);
    }
    batch.epoch = epoch;
    batch.records.push_back(std::move(record));
    if (batch.records.size() >= kWasmRecordsPerMessage) {
      batch.SendLocked();
      return;
    }
    post_deadline = !batch.deadline_posted;
    batch.deadline_posted = true;
  }
  if (post_deadline) {
    blink::Platform::Current()->GetIOTaskRunner()->PostDelayedTask(
        FROM_HERE, base::BindOnce(&NativeProbeTransport::SendOverdueWasmRecords, owner->batch),
        kWasmRecordHold);
  }
  // The rest go when the task that recorded them ends, well within the hold
  // for an ordinary task. The flush runs on this thread, whose batch it sends;
  // a thread without a task runner of its own has the deadline.
  if (batch.flush_posted || !base::SingleThreadTaskRunner::HasCurrentDefault())
    return;
  batch.flush_posted = true;
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(FROM_HERE, base::BindOnce([] {
                                                                auto* const posted =
                                                                    Get().wasm_batches_.Get();
                                                                if (!posted)
                                                                  return;
                                                                posted->batch->flush_posted = false;
                                                                posted->batch->Send();
                                                              }));
}

void NativeProbeTransport::FlushWasmRecords() {
  if (auto* const owner = wasm_batches_.Get())
    owner->batch->Send();
}

mojo::SharedRemote<mojom::NativeProbeHost>* NativeProbeTransport::HostForCurrentSequence() {
  auto* thread_host = thread_hosts_.Get();
  if (!thread_host) {
    thread_hosts_.Set(std::make_unique<mojo::SharedRemote<mojom::NativeProbeHost>>(host_));
    thread_host = thread_hosts_.Get();
  }
  return thread_host;
}

}  // namespace reb
