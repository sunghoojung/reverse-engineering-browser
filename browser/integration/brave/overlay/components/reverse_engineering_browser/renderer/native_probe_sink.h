// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_PROBE_SINK_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_PROBE_SINK_H_

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <optional>
#include <span>
#include <string_view>
#include "brave/components/reverse_engineering_browser/common/native_wasm_guest.h"

#include "base/component_export.h"
#include "base/memory/raw_ref.h"
#include "brave/components/reverse_engineering_browser/common/native_artifact_header.h"
#include "brave/components/reverse_engineering_browser/common/native_compiled_script.h"
#include "brave/components/reverse_engineering_browser/common/native_js_dispatch.h"
#include "brave/components/reverse_engineering_browser/common/native_js_invocation.h"
#include "brave/components/reverse_engineering_browser/common/native_network_request.h"
#include "brave/components/reverse_engineering_browser/common/native_network_scope.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"
#include "brave/components/reverse_engineering_browser/common/native_sequence_counter.h"
#include "brave/components/reverse_engineering_browser/common/native_vm_dispatch_emit.h"
#include "brave/components/reverse_engineering_browser/common/native_vm_finding.h"
#include "brave/components/reverse_engineering_browser/common/native_wasm_dispatch.h"
#include "brave/components/reverse_engineering_browser/common/native_wasm_sample_budget.h"
#include "brave/components/reverse_engineering_browser/renderer/native_fetch_owner.h"
#include "brave/components/reverse_engineering_browser/renderer/native_renderer_request.h"
#include "brave/components/reverse_engineering_browser/renderer/native_stored_sources.h"

namespace reb {

class NativeDebuggerWatch;
class NativeRequestStackWalk;
class NativeScriptCookieSink;

// Maximum allocating-script source prefix scanned to admit a runtime buffer.
// The same bound is the renderer classifier's window.
inline constexpr std::size_t kRuntimeScriptNoteBytes = 256U * 1024U;
// What one renderer thread remembers about runtime buffers in one
// configuration, each table bounded to about 32 MiB of entries. Past the first
// a new script is not classified, which is named
// runtime_script_classification_limit. Past the others nothing is lost: a
// repeat of a content, or a script's source, is sent again.
inline constexpr std::size_t kRuntimeObservedScripts = 512U * 1024U;
inline constexpr std::size_t kRuntimeRememberedSnapshots = 256U * 1024U;

// kAdmitted is in the renderer ring, not delivered to the browser or store.
// kQueueFull already contributes its drop weight to the ring's DroppedCount;
// kRejected never reached the ring. Keep this boundary independent of Mojo.
enum class NativeProbeEmitStatus : std::uint8_t {
  kAdmitted = 0,
  kRejected = 1,
  kQueueFull = 2,
};

// The generation identifies the captured policy. Emitters must remain
// non-blocking and non-throwing, including when called from another component.
using NativeRendererProbeEmitter =
    NativeProbeEmitStatus (*)(const NativeProbeEvent& event,
                              std::uint64_t config_generation) noexcept;

using NativeProbeFrameIdProvider = std::uint64_t (*)() noexcept;

// Counts one request or memory-cache reuse the configuration did not record:
// a browser-internal scheme class, kNativeMemoryCacheReuseExclusion or
// kNativeNonOrdinaryPageReuseExclusion.
using NativeProbeExclusionCounter = void (*)(std::uint8_t exclusion_class,
                                             std::uint64_t session_id,
                                             std::uint64_t config_generation) noexcept;

// Sends one request_target child whose whole target does not fit its inline
// prefix to the browser, which emits it with the target as an artifact.
// `origin` is the URL's scheme, host and explicit port; `target` its path and
// query. False when nothing was sent.
using NativeRendererTargetEmitter = bool (*)(const NativeProbeEvent& child,
                                             std::string_view origin,
                                             std::string_view target,
                                             std::uint64_t config_generation) noexcept;

struct NativeServiceWorkerAnswer;

// Hands a service worker's answer to the request `request_id` of this process,
// whose start was recorded in `frame_id`, to the browser. Takes the body.
using NativeServiceWorkerAnswerEmitter = void (*)(std::uint64_t session_id,
                                                  std::uint32_t request_id,
                                                  std::uint64_t frame_id,
                                                  NativeServiceWorkerAnswer& answer) noexcept;

// Network gates of one configuration, published by SetEmitters.
struct NativeNetworkScope final {
  // --reb-capture-request-content: renderer request targets follow it.
  bool capture_request_content = false;
  // --reb-capture-browser-internal: record internal schemes instead of counting.
  bool capture_browser_internal = false;
  NativeProbeExclusionCounter exclusion_counter = nullptr;
  NativeRendererTargetEmitter target_emitter = nullptr;
  NativeServiceWorkerAnswerEmitter answer_emitter = nullptr;
  // --reb-complete-recording, only beside request content.
  bool complete_recording = false;
};

// The configuration that admitted one memory-cache reuse, from
// NativeProbeSink::AdmitMemoryCacheReuse; default: not admitted.
struct NativeMemoryCacheAdmission final {
  std::uint64_t generation = 0;
  // Whether the reuse gets a request_target child, so the caller converts
  // its target (NativeMemoryCacheTargetBytes) and the host for its origin.
  bool capture_request_content = false;
  [[nodiscard]] constexpr bool admitted() const noexcept { return generation != 0; }
};

// One ResourceFetcher::DidLoadResourceFromMemoryCache, as Blink reports it.
// Every view is borrowed for the call; see protocol/native-network-v3.md.
struct NativeMemoryCacheReuse final {
  // A fresh renderer request ID, so the reuse is a Traffic row of its own.
  std::int32_t request_id = 0;
  NativeFetchOwner owner;
  std::string_view scheme;
  // At most kNativeMemoryCacheReuseHostSize + 1 bytes, or in a content
  // capture NativeMemoryCacheHostBytes, so a target artifact names its origin.
  std::string_view host;
  // The URL's path and query: a prefix of target_length bytes, the whole of
  // it when NativeMemoryCacheTargetBytes keeps it.
  std::string_view target;
  std::size_t target_length = 0;
  int port = -1;
  // Blink ResourceType, 1 to 15 at the pin.
  std::uint8_t resource_type = 0;
  bool static_data = false;
  std::int32_t status_code = 0;
  std::int64_t decoded_body_length = 0;
  // ResourceResponse::RequestId() of the reused resource: the GenerateRequestId
  // value of this renderer's request that loaded it, which its
  // request_initiated record carries. 0 when no request set one.
  std::int32_t source_request_id = 0;
};

// The bytes of a memory-cache reuse's path and query Blink converts for a
// content capture: the whole of an http(s) target up to the length the
// browser keeps as an artifact for its own requests, else the inline prefix.
// A data: URL can be megabytes long and has no origin to name an artifact.
[[nodiscard]] constexpr std::size_t NativeMemoryCacheTargetBytes(
    const bool http_family,
    const std::size_t length) noexcept {
  return http_family && length <= kNativeRequestTargetMaxBytes
             ? length
             : (length < kNativeRequestTargetPrefixBytes ? length
                                                         : kNativeRequestTargetPrefixBytes);
}
// The host bytes Blink converts: one past what the record keeps, so the sink
// sees a longer host, or in a content capture one past what an artifact URL
// holds, so a long target's artifact names its whole origin.
[[nodiscard]] constexpr std::size_t NativeMemoryCacheHostBytes(const bool content,
                                                               const std::size_t length) noexcept {
  const std::size_t limit =
      content ? std::size_t{kNativeArtifactMaxUrlBytes} + 1 : kNativeMemoryCacheReuseHostSize + 1;
  return length < limit ? length : limit;
}

// Trusted native detector output only. Registration is not exposed to page JS.
enum class NativeRuntimeScriptObservation : std::uint8_t {
  kCapturedVmCandidate,
  kCapturedLikelyVm,
  kStaticDispatchLoop,
};

// Identities for one opt-in guest shape. Zero is rejected. These are
// researcher-selected reference claims, not proof that a page supplied them.
struct PageGuestSamplePolicy final {
  std::uint64_t finding_id = 0;
  std::uint64_t investigation_id = 0;
  std::uint64_t interpreter_artifact_id = 0;
  std::uint64_t bytecode_artifact_id = 0;
};

// Identities for the owned-register opt-in. Zero is rejected. These are
// researcher-selected reference claims, not proof that a page supplied them.
struct OwnedRegisterSamplePolicy final {
  std::uint64_t finding_id = 0;
  std::uint64_t investigation_id = 0;
  std::uint64_t interpreter_artifact_id = 0;
  std::uint64_t bytecode_artifact_id = 0;
};

enum class NativeWasmGuestModuleDecision : std::uint8_t {
  kNotDispatcher,
  kAdmit,
  kRejectModule,
};

// Every hook on a per-event path calls an inline gate below through Get():
// the address of one exported, constant-initialized object, then a single
// atomic load that returns while capture is inactive. The rest of each check
// is out of line.
class COMPONENT_EXPORT(REB_NATIVE_PROBE_SINK) NativeProbeSink final {
 public:
  static NativeProbeSink& Get() noexcept { return instance_; }

  NativeProbeSink(const NativeProbeSink&) = delete;
  NativeProbeSink& operator=(const NativeProbeSink&) = delete;

  // Takes this process's sequence numbers from `queue`'s shared words from now
  // on (NativeSequenceCounter), so the browser can say how many a process that
  // died had issued. Must be called from the serialized control sequence,
  // before SetEmitters, with a mapping that stays valid.
  void BindSequenceQueue(NativeProbeQueue* queue) noexcept { next_sequence_.Bind(queue); }

  // A record that took a number and was turned away before any queue: the
  // stream that issued the number counts it (transport.cc).
  void NoteSequenceUnadmitted() noexcept { next_sequence_.NoteUnadmitted(); }

  // Ends this process's numbering and detaches it from its queue (Disable).
  void UnbindSequenceQueue() noexcept { next_sequence_.Unbind(); }
  void ForgetSequenceQueueForTesting() noexcept { next_sequence_.ForgetQueueForTesting(); }
  void ResetSequencesForTesting(const std::uint64_t first) noexcept {
    next_sequence_.ResetForTesting(first);
  }

  // Must be called from one serialized control sequence.
  void SetEmitters(NativeRendererProbeEmitter emitter,
                   NativeGeneratedArtifactEmitter artifact_emitter,
                   std::uint64_t session_id,
                   std::uint64_t category_mask,
                   std::uint64_t expires_at_monotonic_ns,
                   bool capture_canvas_images = false,
                   NativeProbeFrameIdProvider frame_id_provider = nullptr,
                   NativeNetworkScope network_scope = {}) noexcept;
  // Called after acquiring the transport queue pointer. A successful check
  // authorizes an in-flight insertion into that retained mapping; Disable does
  // not wait for producers already past this admission check.
  [[nodiscard]] bool CanAdmitEvent(const NativeProbeEvent& event,
                                   std::uint64_t config_generation) const noexcept;
  [[nodiscard]] bool IsArtifactCaptureEnabled() const noexcept {
    return artifact_emitter_.load(std::memory_order_acquire) != nullptr &&
           IsArtifactCaptureEnabledSlow();
  }
  // Whether this session opted in to retaining request and script content.
  [[nodiscard]] bool IsContentCaptureEnabled() const noexcept {
    return capture_request_content_.load(std::memory_order_relaxed);
  }
  // Whether this session keeps everything and lets the page wait for room. Off
  // by default: every other session counts what it cannot keep and never waits.
  [[nodiscard]] bool IsCompleteRecording() const noexcept {
    return complete_recording_.load(std::memory_order_relaxed);
  }
  [[nodiscard]] bool IsVmCaptureEnabled() const noexcept {
    return artifact_emitter_.load(std::memory_order_acquire) != nullptr && IsVmCaptureEnabledSlow();
  }
  // Nonzero while the published configuration captures VM evidence. V8
  // loads it on each supported runtime buffer construction and makes no
  // runtime call or callback while it is 0. Only SetEmitters writes it.
  [[nodiscard]] const std::atomic<std::uint8_t>& RuntimeBufferGate() const noexcept {
    return runtime_buffer_gate_;
  }
  [[nodiscard]] bool IsCanvasImageCaptureEnabled() const noexcept {
    return artifact_emitter_.load(std::memory_order_acquire) != nullptr &&
           IsCanvasImageCaptureEnabledSlow();
  }
  // One atomic load, for loaders that must convert before they can record.
  [[nodiscard]] bool IsCaptureArmed() const noexcept {
    return emitter_.load(std::memory_order_acquire) != nullptr;
  }
  [[nodiscard]] bool RuntimeScriptSourceNeeded(std::uint64_t execution_context_id,
                                               std::uint64_t script_id) const noexcept;
  [[nodiscard]] std::uint64_t RuntimeCaptureGeneration() const noexcept {
    return artifact_emitter_.load(std::memory_order_acquire) != nullptr
               ? RuntimeCaptureGenerationSlow()
               : 0;
  }
  // Caller must preserve the generation at observation time. No URL matching,
  // cross-thread transfer, or inference of VM classification occurs here.
  [[nodiscard]] bool RegisterRuntimeScriptObservation(
      std::uint64_t generation,
      std::uint64_t execution_context_id,
      std::uint64_t script_id,
      NativeRuntimeScriptObservation observation) noexcept;
  // True while this script's source attempt is remembered in this generation,
  // including a negative classification or an unavailable conversion.
  [[nodiscard]] bool RuntimeScriptSourceNoted(std::uint64_t generation,
                                              std::uint64_t execution_context_id,
                                              std::uint64_t script_id) const noexcept;
  // Check before UTF-8 conversion. Positive observations stay pinned; negative
  // entries rotate within 64 slots. At most 256 attempts (including conversion
  // misses and scan allocation failures) run per generation and thread.
  [[nodiscard]] bool RuntimeScriptNoteAccepts(std::uint64_t generation,
                                              std::uint64_t execution_context_id,
                                              std::uint64_t script_id) const noexcept;
  // Records a bounded structural classification, returning whether it found a
  // signal. Cached entries are not rescanned. Evicted negatives can be retried
  // only within the total attempt budget. Allocation failure is retryable within
  // that budget; a full positive table or exhausted budget refuses the scan.
  // source_truncated is true when source is a prefix of a longer script.
  [[nodiscard]] bool NoteRuntimeScriptSource(std::uint64_t generation,
                                             std::uint64_t execution_context_id,
                                             std::uint64_t script_id,
                                             std::span<const std::uint8_t> source,
                                             bool source_truncated = false) noexcept;
  // Remembers a conversion that produced no bytes, so the caller does not
  // allocate the prefix again. Returns false.
  [[nodiscard]] bool RememberRuntimeScriptMiss(std::uint64_t generation,
                                               std::uint64_t execution_context_id,
                                               std::uint64_t script_id) noexcept;
  [[nodiscard]] bool RuntimeBufferHasSignal(std::uint64_t generation,
                                            std::uint64_t execution_context_id,
                                            std::uint64_t frame_id,
                                            std::size_t bytes,
                                            std::uint64_t script_id,
                                            bool is_eval) noexcept;
  void RecordRuntimeBufferOmission(std::uint64_t generation,
                                   std::uint64_t frame_id,
                                   std::string_view reason) noexcept;
  void CaptureRuntimeTypedArray(std::uint64_t execution_context_id,
                                std::uint64_t frame_id,
                                std::string_view source_url,
                                std::span<const std::uint8_t> content,
                                const NativeRuntimeScript& script) noexcept;
  void CaptureGeneratedArtifact(NativeArtifactKind kind,
                                NativeArtifactCaptureOrigin capture_origin,
                                std::uint64_t creator_event_id,
                                std::uint64_t execution_context_id,
                                std::uint64_t frame_id,
                                std::string_view source_url,
                                std::span<const std::uint8_t> content) noexcept;
  void CaptureGeneratedArtifact(NativeArtifactKind kind,
                                NativeArtifactCaptureOrigin capture_origin,
                                std::uint64_t execution_context_id,
                                std::uint64_t frame_id,
                                std::string_view source_url,
                                std::span<const std::uint8_t> content) noexcept {
    CaptureGeneratedArtifact(kind, capture_origin, 0, execution_context_id, frame_id, source_url,
                             content);
  }
  // False once this thread has recorded the script in this configuration, so
  // an eval compilation cache hit costs one lookup and no string conversion.
  [[nodiscard]] bool CompiledScriptNeedsRecord(std::uint64_t execution_context_id,
                                               std::uint32_t script_id) const noexcept;
  void RecordCompiledScript(const NativeCompiledScript& script) noexcept;
  // The browser copied out bytes this renderer charged against
  // kNativeRendererArtifactCreditBytes. Any thread.
  void ReleaseArtifactCredit(std::uint64_t bytes) noexcept;
  // The browser's answer for the script or module text sent with the record
  // that has this sequence number: the evidence store holds it (`stored`), or
  // the browser or receiver refused or lost it. A text is `duplicate` for later
  // records only once it has been stored. Any thread.
  void SourceArtifactSettled(std::uint64_t sequence, bool stored) noexcept;
  // The thread that handles the browser's messages to this renderer. It is the
  // one thread that must never wait for credit, because credit is returned by
  // a message that thread has to handle. 0 while unknown, which also means no
  // thread waits.
  void SetCreditReceiverThread(std::uint64_t thread_id) noexcept {
    credit_receiver_thread_.store(thread_id, std::memory_order_relaxed);
  }
  void ConfigureNativeWasmGuest(std::shared_ptr<const NativeWasmGuestAdapter> adapter,
                                NativeGuestCaptureEmitter capture,
                                NativeGuestHostEmitter host) noexcept;
  void SetNativeWasmGuestRuntime(NativeWasmGuestContextProvider context,
                                 NativeWasmGuestReset reset) noexcept;
  // Records the browser's verdict for the module bytes sent with the guest
  // dispatch whose sequence number is module_token. Lock-free; may be called
  // from the transport sequence while Wasm runs on another thread.
  void NoteNativeGuestModuleStatus(std::uint64_t module_token, bool accepted) noexcept;
  [[nodiscard]] bool IsNativeWasmGuestEnabled() const noexcept;
  [[nodiscard]] bool IsNativeWasmGuestDispatchSite(std::uint32_t function_index,
                                                   std::uint32_t module_byte_offset) const noexcept;
  // Whether a function is the dispatcher of any configured site. V8's parent
  // walk treats an enclosing frame of such a function without identity as a
  // possible parent, so it reports an unresolved parent instead of none.
  [[nodiscard]] bool IsNativeWasmGuestDispatcherFunction(
      std::uint32_t function_index) const noexcept;
  void InvalidateNativeWasmGuest(const NativeWasmGuestStateView& view) noexcept;
  // kNotDispatcher defers to a later function entry (or a later enabled
  // interval). kRejectModule is final for these exact module bytes under the
  // immutable adapter, so the engine may stop asking (and hashing) for them.
  [[nodiscard]] NativeWasmGuestModuleDecision AdmitNativeWasmGuestModule(
      std::span<const std::uint8_t> module,
      std::uint32_t function_index) const noexcept;
  void RecordNativeWasmGuest(std::uint64_t execution_context_id,
                             std::uint64_t frame_id,
                             std::string_view source_url,
                             std::span<const std::uint8_t> module_bytes,
                             const NativeWasmGuestStateView& view,
                             std::uint64_t document_token_high,
                             std::uint64_t document_token_low) noexcept;
  // Native-only runtime callback; no page JS registration and no inferred guest PC.
  void SetNativeWasmDispatchEmitter(NativeWasmDispatchEmitter emitter) noexcept;
  [[nodiscard]] bool IsNativeWasmDispatchEnabled() const noexcept;
  // caller_observed is true only when the runtime walked this activation.
  // kind 0 with a nonzero index is refused rather than stored as a function.
  void RecordNativeWasmDispatch(std::uint64_t execution_context_id,
                                std::uint64_t frame_id,
                                std::string_view source_url,
                                std::span<const std::uint8_t> module_bytes,
                                std::uint32_t function_index,
                                std::uint32_t module_byte_offset,
                                std::uint32_t selector,
                                std::uint32_t table_count,
                                std::uint64_t document_token_high,
                                std::uint64_t document_token_low,
                                std::uint8_t caller_kind = kWasmDirectCallerUnknown,
                                std::uint32_t caller_function_index = 0,
                                bool caller_observed = false) noexcept;
  // Physical call_indirect observations share the br_table admission rules
  // with their own emitter, window budget and coalesced omission gaps. The
  // caller fills identity, site, slot and resolution; the sink fills the rest.
  void SetNativeWasmIndirectEmitter(NativeWasmIndirectEmitter emitter) noexcept;
  [[nodiscard]] bool IsNativeWasmIndirectEnabled() const noexcept;
  void RecordNativeWasmIndirect(NativeWasmIndirectObservation observation) noexcept;
  // V8's skips of one stream (v8/include/v8-native-wasm-dispatch.h): while a
  // group's window keeps a value other than 0, an instruction that `skip_site`
  // named in that group adds 1 to a count of its isolate in generated code and
  // does not reach this sink. While it is kNativeWasmUnobserved, none does.
  enum class NativeWasmSkipGroup : std::uint8_t { kDocument, kWorker, kWorklet, kUnassigned };
  static constexpr std::size_t kNativeWasmSkipGroupCount = 4;
  static constexpr std::uint64_t kNativeWasmUnobserved = 1;
  struct NativeWasmSkipControl final {
    std::array<std::atomic<std::uint64_t>*, kNativeWasmSkipGroupCount> windows{};
    // Names the instruction whose callback is running on this thread. The
    // isolate's count of this stream, or null when it is not skipped.
    const std::atomic<std::uint64_t>* (*skip_site)(NativeWasmSkipGroup) = nullptr;
  };
  // Each must call its function on another thread after `delay_ns`, however
  // busy this one is: EndNativeWasmSkips(budget_epoch) once, and for
  // `sampling_end` FinishNativeWasmSampling(generation) and
  // WriteHeldCounts(generation) again and again until the queue closes.
  using NativeWasmTimer = void (*)(std::uint64_t argument, std::uint64_t delay_ns) noexcept;
  // Once, before the first session. Without it no instruction is skipped.
  // In a document, only an execution that ends as nothing but one more of its
  // window's omitted count, for a reason that holds until the window closes,
  // asks V8 to skip its instruction. The skipped ones join that count when the
  // window closes, so the records are the ones a call per execution would
  // leave. In a worker or worklet no execution is ever recorded or counted: a
  // named scope gap says so for the whole session, and each instruction is
  // skipped from the first execution after that gap is stored. Between
  // sessions every instruction of every isolate is skipped.
  void SetNativeWasmSkips(const NativeWasmSkipControl& br_table,
                          const NativeWasmSkipControl& call_indirect,
                          NativeWasmTimer window_end,
                          NativeWasmTimer sampling_end) noexcept;
  // The window of `budget_epoch` or its session has ended: executions call
  // again, and the first one turns the window over. Any thread.
  void EndNativeWasmSkips(std::uint64_t budget_epoch) noexcept;
  // Sampling ends this long before a session's time limit, and the last
  // window's omitted counts are sent this long after that: past the limit
  // nothing is admitted, and the last window would have no count at all. A
  // session that records every execution has no such count and no early end.
  static constexpr std::uint64_t kNativeWasmFinalCountLeadNs = 250'000'000;
  static constexpr std::uint64_t kNativeWasmFinalCountSettleNs = 10'000'000;
  void FinishNativeWasmSampling(std::uint64_t generation) noexcept;
  // Ends the sampling that has a count of `generation` now, for a capture that
  // is stopped before its limit: no later execution of a paced Wasm session and
  // no later dispatch sample is kept or counted. Any thread. If steps are
  // counted (HoldsStepCounts), the caller runs the two functions of
  // `sampling_end` kNativeWasmFinalCountSettleNs later, when no thread still
  // adds to the last counts.
  void EndCountedSampling(std::uint64_t generation) noexcept;
  // Whether executions or samples were counted that no record counts yet.
  [[nodiscard]] bool HoldsStepCounts() const noexcept;
  // What is held for `generation` and waits for a later record of the page: the
  // dispatch samples PublishVmDispatchBudgetGap counts, the invocation gaps a
  // full ring refused, and the other records it refused that are held. A page
  // that makes no such record again would take them with it, because its queue
  // closes before the renderer hears of the end. Writes all of them. Any
  // thread; never waits and never asks for a frame.
  enum class HeldCounts : std::uint8_t {
    kWritten,  // Nothing is held now. The page can still make more.
    kHeld,     // The ring had no room, or another thread is still writing.
    kEnded,    // The configuration is over and admits nothing.
  };
  [[nodiscard]] HeldCounts WriteHeldCounts(std::uint64_t generation) noexcept;
  // When to write them again: the settle time from now, or 2 ms before the time
  // limit when that is sooner. What is held after the last time is lost.
  [[nodiscard]] std::uint64_t NextHeldCountsDelayNs() const noexcept;
  // Published by the next SetEmitters. Empty lists and zero caps pace only
  // by the window budgets. Invalid policies are ignored.
  void SetNativeWasmSampleBudgetPolicy(const NativeWasmSampleBudgetPolicy& policy) noexcept;
  // Starts a new sample window now, the same turnover a window reaches after
  // kNativeWasmSampleWindowNs: each stream's pending omitted count for the
  // epoch being closed is published first, then every window budget,
  // per-function and per-site count and overflow ring starts empty. Sample
  // indexes keep counting. It does not change the session, the emitters, the
  // policy, or the capture generation, and it does not invent a sample, a
  // caller, or a parent edge.
  void ResetNativeWasmSampleBudgets() noexcept;
  // Coalesced once per configuration. A notice that arrives is kept after
  // sample budgets are exhausted. The admission predicate stays true past a
  // full window so a later execution can be named; it turns false when the
  // omitted counter saturates or the budget epoch is resetting. Not an
  // observation: no selector, offset, or function index is stored. False
  // means it was not retained and was not already retained, so the caller can
  // retry.
  bool NoteNativeWasmDispatchScope(NativeWasmScopeGap gap) noexcept;
  bool NoteNativeWasmIndirectScope(NativeWasmScopeGap gap) noexcept;
  // Blink's session-start probe for limits V8 can see without a guest
  // execution, such as jitless. It lives here because Blink links the sink,
  // not the transport that runs it after each configuration. Not cleared by
  // Disable: it reads process flags, not the session.
  using NativeWasmLimitProbe = void (*)() noexcept;
  void SetNativeWasmLimitProbe(NativeWasmLimitProbe probe) noexcept;
  void ProbeNativeWasmLimits() const noexcept;
  // Execution outcomes of the Wasm calls from the host. V8 numbers each such
  // call in generated code, recorded or not, and calls nothing for it; this
  // sink keeps what it knows of the one open on a thread, from the first
  // sample it keeps in it. A window's outcome budget only refuses records.
  // These never call the frame-id provider or allocate V8 handles.
  void SetNativeWasmExecutionEmitter(NativeWasmExecutionEmitter emitter) noexcept;
  [[nodiscard]] bool IsNativeWasmExecutionEnabled() const noexcept;
  // The number of the host call this thread is in, or 0 (v8::CurrentWasmHostCall),
  // and the same after starting one if there is none (v8::EnsureWasmHostCall).
  // Without them no outcome is recorded.
  using NativeWasmHostCallNumber = std::uint64_t (*)();
  void SetNativeWasmHostCalls(NativeWasmHostCallNumber current,
                              NativeWasmHostCallNumber ensure) noexcept;
  [[nodiscard]] NativeWasmExecutionHeartbeat PollWasmExecutionHeartbeat() noexcept;
  // Nanoseconds until this thread's open call should be forced into a stack
  // check, or kNativeWasmExecutionNoNudge when it has nothing pending.
  // A due deadline returns 50ms so a check that did not poll can try again.
  // No V8 handles.
  [[nodiscard]] std::uint64_t WasmExecutionNudgeDelayNs() const noexcept;
  // Asks V8 to enter the stack-guard runtime on the main isolate. Null
  // until the renderer installs it. The callback must not terminate the
  // isolate; the stack guard throws only when the poll returns interrupt.
  void SetNativeWasmExecutionNudge(NativeWasmExecutionNudge nudge) noexcept;
  // Any thread may set this for the current even configuration. The nudge,
  // when installed, runs after the store. A stack check with no open host
  // call leaves the request for a thread that has one. Replacing the
  // configuration clears it.
  void RequestWasmExecutionInterrupt() noexcept;
  // Whether this thread is in a host call while outcomes are recorded, the
  // only case ReportWasmTrap records, so a trap without one converts no
  // document URL. Allocates nothing and takes no lock.
  [[nodiscard]] bool IsWasmHostCallOpen() const noexcept;
  // V8 closes the host call after this. Unknown function or offset must be passed
  // with the known flag clear and the integer 0; a nonzero unknown is refused.
  void ReportWasmTrap(NativeWasmExecutionReason reason,
                      NativeWasmExecutionBounds bounds,
                      bool function_known,
                      std::uint32_t function_index,
                      bool offset_known,
                      std::uint32_t module_byte_offset,
                      std::uint64_t execution_context_id,
                      std::uint64_t frame_id,
                      std::string_view source_url,
                      std::uint64_t document_token_high,
                      std::uint64_t document_token_low,
                      std::span<const std::uint8_t> module_bytes) noexcept;
  // Native JavaScript dispatch at armed static sites. The browser keeps the
  // site list immutable for its lifetime; a different list is refused with an
  // input gap. Configure after SetEmitters, which disarms the previous list.
  void ConfigureNativeJsDispatch(std::span<const NativeJsDispatchSite> sites) noexcept;
  // The configuration generation while JS dispatch is configured for it and
  // the session is active with the VM category and unexpired; otherwise 0.
  // V8 pulls it and must not be re-entered: these never call the frame-id
  // provider, allocate or block.
  [[nodiscard]] std::uint64_t NativeJsDispatchEpoch() const noexcept;
  // Copies the armed sites for a still-current epoch; returns 0 otherwise.
  [[nodiscard]] std::size_t CopyNativeJsDispatchSites(
      std::uint64_t epoch,
      std::span<NativeJsDispatchSite> out) const noexcept;
  // True for every configured slot while the configuration is active: every
  // dispatch is recorded.
  [[nodiscard]] bool IsNativeJsDispatchEnabled(std::uint64_t epoch,
                                               std::uint32_t slot) const noexcept;
  // Assigns the site's next ordinal and emits through the ordinary ring. The
  // payload must name the configured site of its slot exactly.
  void RecordNativeJsDispatch(std::uint64_t epoch,
                              std::uint64_t frame_id,
                              NativeJsDispatchObservationPayload payload) noexcept;
  void NoteNativeJsDispatchStatus(std::uint64_t epoch,
                                  std::uint32_t slot,
                                  NativeJsDispatchSiteStatus status) noexcept;
  void NoteNativeJsDispatchInputUnavailable(std::uint64_t epoch, std::uint64_t frame_id) noexcept;
  // Native JavaScript invocation identity, protocol/native-js-invocation-v1.md.
  // Configured after SetEmitters and disarmed by the next one. A slot keeps
  // its site for the renderer lifetime: a list that names another site at a
  // retained slot, or is not `valid`, arms nothing and is the configuration's
  // input gap. A slot the list omits is disarmed. An empty valid list tracks
  // functions a later revision arms. digests is the session's sensitive
  // value-digest opt-in.
  void ConfigureNativeJsInvocation(std::span<const NativeJsInvocationSite> sites,
                                   bool digests,
                                   bool valid = true) noexcept;
  // A revision of the current configuration's sites under the same slot rule.
  // Ordinals, open invocations and digests stay: V8 copies the sites again
  // and calls in flight settle under their IDs.
  void UpdateNativeJsInvocationSites(std::span<const NativeJsInvocationSite> sites,
                                     bool valid) noexcept;
  // V8 pulls these on the isolate thread; none of them calls back into V8,
  // allocates or blocks.
  [[nodiscard]] std::uint64_t NativeJsInvocationEpoch() const noexcept;
  // Changes with every accepted revision of the epoch's sites.
  [[nodiscard]] std::uint64_t NativeJsInvocationRevision(std::uint64_t epoch) const noexcept;
  // Copies slots [first, first + out.size()) that exist, a disarmed one with
  // source length 0, which V8 never arms, and returns the slot count.
  [[nodiscard]] std::size_t CopyNativeJsInvocationSites(
      std::uint64_t epoch,
      std::size_t first,
      std::span<NativeJsInvocationSite> out) const noexcept;
  // True for every armed slot while the configuration is active: every call
  // is wrapped and recorded.
  [[nodiscard]] bool IsNativeJsInvocationEnabled(std::uint64_t epoch,
                                                 std::uint32_t slot) const noexcept;
  [[nodiscard]] bool NativeJsInvocationDigests(std::uint64_t epoch) const noexcept;
  // Assign site ordinals and emit through the ordinary ring. A start must
  // name the configured site of its slot exactly; a settle carries a digest
  // only when the configuration enables digests. Returns whether the start
  // was recorded: V8 settles, and so records the settle of, only those.
  [[nodiscard]] bool RecordNativeJsInvocationStart(std::uint64_t epoch,
                                                   std::uint64_t frame_id,
                                                   NativeJsInvocationStartPayload payload) noexcept;
  void RecordNativeJsInvocationSettle(std::uint64_t epoch,
                                      std::uint64_t frame_id,
                                      NativeJsInvocationSettlePayload payload) noexcept;
  void NoteNativeJsInvocationStatus(std::uint64_t epoch,
                                    std::uint32_t slot,
                                    NativeJsInvocationSiteStatus status) noexcept;
  // Blink refused a start V8 reported because its context is not a live
  // document; V8 then neither wraps nor settles that call.
  void NoteNativeJsInvocationInputUnavailable(std::uint64_t epoch, std::uint64_t frame_id) noexcept;
  // The settle of a recorded start could not be read because its document
  // went away; that start is no longer open.
  void NoteNativeJsInvocationSettleUnavailable(std::uint64_t epoch,
                                               std::uint64_t frame_id,
                                               std::uint32_t invocation_id) noexcept;
  // Blink's reader of the current V8 invocation, set once per renderer.
  void SetNativeJsInvocationContextProvider(NativeJsInvocationContextProvider provider) noexcept;
  // The context for a Wasm or guest record: state 0 (not observed) unless
  // invocation capture is active for the current configuration.
  [[nodiscard]] NativeJsInvocationContext CurrentNativeJsInvocation() const noexcept;
  // Called by the loader right after RecordRequestInitiated. Records only a
  // request started inside an invocation, or one started outside script while
  // an admitted invocation has not settled (unknown).
  // Zero until invocation capture is configured.
  void RecordNativeJsInvocationRequest(const std::int32_t request_id) noexcept {
    if (native_invocation_generation_.load(std::memory_order_acquire) != 0) [[unlikely]] {
      RecordNativeJsInvocationRequestSlow(request_id);
    }
  }
  void RecordApiCall(const NativeProbeCategory category,
                     const std::string_view operation) noexcept {
    if (IsCaptureArmed()) [[unlikely]] {
      static_cast<void>(RecordSurfaceOperation(category, NativeProbeType::kApiCall, operation));
    }
  }
  void RecordPropertyRead(const NativeProbeCategory category,
                          const std::string_view operation) noexcept {
    if (IsCaptureArmed()) [[unlikely]] {
      static_cast<void>(
          RecordSurfaceOperation(category, NativeProbeType::kPropertyRead, operation));
    }
  }
  // Call-site state is an opaque, monotonically ordered configuration claim,
  // not a session ID. Zero initializes an unobserved site. Failed admission
  // leaves generation - 1 so stale callers cannot reclaim a newer generation.
  void RecordApiCallOnce(const NativeProbeCategory category,
                         const std::string_view operation,
                         std::atomic<std::uint64_t>& observed_generation) noexcept {
    if (IsCaptureArmed()) [[unlikely]] {
      static_cast<void>(RecordSurfaceOperation(category, NativeProbeType::kApiCall, operation,
                                               &observed_generation));
    }
  }
  void RecordPropertyReadOnce(const NativeProbeCategory category,
                              const std::string_view operation,
                              std::atomic<std::uint64_t>& observed_generation) noexcept {
    if (IsCaptureArmed()) [[unlikely]] {
      static_cast<void>(RecordSurfaceOperation(category, NativeProbeType::kPropertyRead, operation,
                                               &observed_generation));
    }
  }
  void RecordCanvasToDataUrl() noexcept;
  void RecordCanvasToDataUrl(std::string_view data_url) noexcept;
  void RecordWebAudioCall(const std::string_view operation) noexcept {
    RecordApiCall(NativeProbeCategory::kWebAudio, operation);
  }
  // A browser-internal scheme is counted instead of recorded unless the
  // configuration opts in. The result is what the loader keeps to finish a
  // request the browser proxy never sees; see protocol/native-network-v3.md.
  [[nodiscard]] NativeRendererRequest RecordRequestInitiated(const std::int32_t request_id,
                                                             const std::string_view method,
                                                             const std::string_view scheme,
                                                             const std::string_view host) noexcept {
    if (!IsCaptureArmed()) [[likely]] {
      return {};
    }
    return RecordRequestInitiatedSlow(request_id, method, scheme, host);
  }
  // Only for AnsweredInRenderer() requests of the configuration that recorded
  // them: a content-mode request_target child, then request_completed or
  // request_failed. target starts the URL's path and query of target_length.
  void RecordRendererRequestComplete(const NativeRendererRequest& request,
                                     const std::string_view target,
                                     const std::size_t target_length,
                                     const int port,
                                     const std::int32_t error_code,
                                     const std::int64_t encoded_data_length,
                                     const std::int64_t decoded_body_length) noexcept {
    if (request.AnsweredInRenderer()) [[unlikely]] {
      RecordRendererRequestCompleteSlow(request, {.target = target,
                                                  .target_length = target_length,
                                                  .port = port,
                                                  .error_code = error_code,
                                                  .encoded_data_length = encoded_data_length,
                                                  .decoded_body_length = decoded_body_length});
    }
  }
  // Ends a recorded request the page's own security refused before the browser
  // was asked (protocol/native-websocket-v1.md): the same records, whose
  // payload is `disposition` and names what refused it.
  void RecordRendererRequestRefused(const NativeRendererRequest& request,
                                    const std::string_view target,
                                    const std::size_t target_length,
                                    const int port,
                                    const std::int32_t error_code,
                                    const std::string_view disposition) noexcept {
    if (request.recorded()) [[unlikely]] {
      RecordRendererRequestCompleteSlow(request, {.target = target,
                                                  .target_length = target_length,
                                                  .port = port,
                                                  .error_code = error_code,
                                                  .failure = disposition});
    }
  }
  // The end of a start Blink refused before a loader existed for it: the same
  // records, with the reason in request_failed. target is the whole path and
  // query of an http(s) URL. Callers check IsCaptureArmed first.
  void RecordRequestBlocked(const NativeRendererRequest& request,
                            NativeBlockedReason reason,
                            std::string_view target,
                            std::size_t target_length,
                            std::string_view host,
                            int port) noexcept;
  // A request content::ServiceWorkerSubresourceLoader ended itself
  // (NativeServiceWorkerEndsRequest): the renderer completion, with
  // from_service_worker, of the http(s) start this process recorded under
  // request_id; or a service_worker_end_lost gap naming that request when
  // another start of the same configuration took its slot. A redirect_status
  // is the one the worker answered with when nothing asked for its target. One
  // atomic load while inactive.
  void RecordServiceWorkerRequestEnd(const std::int32_t request_id,
                                     const std::string_view target,
                                     const std::size_t target_length,
                                     const int port,
                                     const std::int32_t error_code,
                                     const std::int32_t redirect_status = 0) noexcept {
    if (IsCaptureArmed()) [[unlikely]] {
      RecordServiceWorkerRequestEndSlow(request_id, target, target_length, port, error_code,
                                        redirect_status);
    }
  }
  // What a service worker answered the recorded start `request_id` with, from
  // renderer/native_service_worker_answer.h. A start that another one of the
  // same configuration has replaced since leaves the answer without a frame.
  void RecordServiceWorkerAnswer(std::int32_t request_id,
                                 NativeServiceWorkerAnswer& answer) noexcept;
  // Admits one memory-cache reuse into the configuration after the Network
  // category, expiry and page checks, so the caller converts nothing for a
  // reuse it will not record. A reuse in a page that is not ordinary is
  // counted as exclusion class 71 instead. Every other reuse is recorded.
  // Callers check IsCaptureArmed first.
  [[nodiscard]] NativeMemoryCacheAdmission AdmitMemoryCacheReuse(bool ordinary_page) noexcept;
  // One memory_cache_reuse record and, in content sessions, its target, into
  // the configuration that admitted it. A browser-internal URL is counted per
  // scheme class instead.
  void RecordMemoryCacheReuse(const NativeMemoryCacheAdmission& admission,
                              const NativeMemoryCacheReuse& reuse) noexcept;
  // Copies one guest step the caller already observed. The instruction
  // pointer, opcode, and handler index are not read from V8, Wasm, canvas,
  // or a static handler table. At most kNativeVmDispatchSampleBudget samples
  // are admitted for one capture configuration. Overflow and rejected emits
  // stay on a generation-scoped counter until PublishVmDispatchBudgetGap
  // writes one vm gap whose decimal payload is the exact unreported count.
  void RecordVmDispatchSample(const NativeVmDispatchSamplePayload& sample) noexcept;
  // Emits one coalesced vm gap for dispatch observations that were not
  // retained. A full probe queue already counts its own drops, so this gap
  // covers budget overflow and emits rejected before the queue. Safe to call
  // when capture is inactive or the counter is caught up. Dispatch sampling
  // ends kNativeWasmFinalCountLeadNs before the time limit, as paced Wasm
  // sampling does, so that the last count can be written.
  void PublishVmDispatchBudgetGap() noexcept;
  // Owned-register sampler. Disabled until EnableOwnedRegisterSampling accepts
  // a VM capture session and nonzero identities. The sample policy is one
  // invocation finding plus every committed instruction of owned-register-v1.
  // Program counters are that fixture's instruction indices. Handler index
  // copies the fixture opcode. The 16-sample budget and a full probe queue
  // both stay visible through the existing dispatch-loss and drop counters.
  // Reconfigure clears the opt-in. This path does not read V8 or Wasm.
  [[nodiscard]] bool EnableOwnedRegisterSampling(const OwnedRegisterSamplePolicy& policy) noexcept;
  void DisableOwnedRegisterSampling() noexcept;
  void IngestOwnedRegisterInvocation(std::uint64_t invocation_id) noexcept;
  void IngestOwnedRegisterStep(std::uint32_t instruction_pointer,
                               std::uint32_t opcode,
                               std::uint8_t operand_count,
                               std::uint32_t sample_index) noexcept;
  // Page guest shapes. Disabled until the matching Enable accepts a VM capture
  // session and nonzero identities. Reconfigure clears both. javascript-switch-
  // dispatch-v1 steps a captured byte program (opcodes 16-19); its program
  // counter is the opcode's byte index. wasm-br-table-dispatch-v1 steps the
  // first function of a captured Wasm module when that body contains br_table
  // and stays inside the supported opcode subset; its program counter is the
  // module byte offset. Neither shape reads Ignition, Liftoff, or TurboFan.
  // The handler index copies the opcode. The 16-sample budget, a full probe
  // queue, and the 32-step walk cap all stay visible.
  [[nodiscard]] bool EnableJavaScriptSwitchSampling(const PageGuestSamplePolicy& policy) noexcept;
  [[nodiscard]] bool EnableWasmBrTableSampling(const PageGuestSamplePolicy& policy) noexcept;
  void DisablePageGuestSampling() noexcept;
  void ObserveCapturedJavaScriptSwitchProgram(std::span<const std::uint8_t> program) noexcept;
  // Whether a module V8 is handed is of interest at all: its bytes are
  // recorded while capture is armed and sampled while br_table sampling is.
  // V8 asks before it reads, copies or builds anything for a report, so a
  // session that records nothing pays two atomic loads per module.
  [[nodiscard]] bool IsWasmModuleObservationEnabled() const noexcept {
    return wasm_br_table_sampling_.load(std::memory_order_acquire) != 0 ||
           IsArtifactCaptureEnabled();
  }
  // Per Wasm compile and instantiation; one atomic load until the br_table
  // shape is enabled.
  void ObserveCapturedWasmModule(const std::span<const std::uint8_t> module) noexcept {
    if (wasm_br_table_sampling_.load(std::memory_order_acquire) != 0) [[unlikely]] {
      ObservePageGuest(false, module);
    }
  }

 private:
  friend class NativeDebuggerWatch;
  friend class NativeRequestStackWalk;
  friend class NativeScriptCookieSink;
  // Every member is constant-initialized, so the instance needs no
  // constructor to run. Defined beside instance_, its only use; declared
  // inline without a body, the form the Chromium style checker accepts.
  inline constexpr NativeProbeSink() noexcept;

  static NativeProbeSink instance_;

  // The out-of-line rest of each inline gate above, reached only after its
  // first load found capture armed.
  [[nodiscard]] bool IsArtifactCaptureEnabledSlow() const noexcept;
  [[nodiscard]] bool IsVmCaptureEnabledSlow() const noexcept;
  [[nodiscard]] bool IsCanvasImageCaptureEnabledSlow() const noexcept;
  [[nodiscard]] std::uint64_t RuntimeCaptureGenerationSlow() const noexcept;
  void RecordNativeJsInvocationRequestSlow(std::int32_t request_id) noexcept;
  [[nodiscard]] NativeRendererRequest RecordRequestInitiatedSlow(std::int32_t request_id,
                                                                 std::string_view method,
                                                                 std::string_view scheme,
                                                                 std::string_view host) noexcept;
  void RecordRendererRequestCompleteSlow(const NativeRendererRequest& request,
                                         const NativeRendererEnd& end) noexcept;
  void RecordServiceWorkerRequestEndSlow(std::int32_t request_id,
                                         std::string_view target,
                                         std::size_t target_length,
                                         int port,
                                         std::int32_t error_code,
                                         std::int32_t redirect_status) noexcept;

  // A record the ring takes is followed by the ones it refused before and that
  // are held (NativeHeldRecords).
  [[nodiscard]] NativeProbeEmitStatus EmitStatus(const NativeProbeEvent& event,
                                                 std::uint64_t generation) noexcept;
  [[nodiscard]] NativeProbeEmitStatus EmitOne(const NativeProbeEvent& event,
                                              std::uint64_t generation) const noexcept;
  // EmitStatus for a record whose loss the ring's drop count does not explain.
  // One the ring refuses is held until the ring takes another record or
  // WriteHeldCounts runs. It is lost when nothing admits it or no slot is free.
  enum class RecordFate : std::uint8_t { kStored, kHeld, kLost };
  RecordFate EmitOrHold(const NativeProbeEvent& event, std::uint64_t generation) noexcept;
  // The fetch's own document or worker, or the running script's frame
  // (loader kind script_context) when no owner reached the loader.
  void NameRequestOwner(NativeProbeHeader& header, const NativeFetchOwner& owner) const noexcept;
  // The content-mode request_target child of a renderer row's start record.
  // With the row's host and its whole target past the inline prefix, the
  // browser emits it with that target as an artifact (NativeRendererTargetEmitter).
  void EmitRendererTarget(const NativeRendererRequest& start,
                          std::string_view target,
                          std::size_t target_length,
                          int port,
                          std::uint64_t config_generation,
                          std::string_view host = {}) noexcept;

  // Writes a gap into the renderer sequence slot a record already took but
  // could not deliver, so the broker sees an explicit omission there. A full
  // ring counts it as a drop like any other record.
  void FillSequenceGap(const NativeProbeHeader& source,
                       std::string_view reason,
                       std::uint64_t generation) noexcept;

  [[nodiscard]] bool TryChargeArtifactCredit(std::uint64_t bytes) noexcept;
  // The credit for a script or module text. In a complete recording a thread
  // that may wait waits for credit, for a bounded time, instead of dropping the
  // text; every other thread and every other session charges or refuses.
  [[nodiscard]] bool ChargeSourceCredit(std::uint64_t bytes, std::uint64_t generation) noexcept;
  // CaptureGeneratedArtifact for content whose credit the caller already
  // charged: the content is sent, or its credit is returned.
  void CaptureChargedArtifact(NativeArtifactKind kind,
                              NativeArtifactCaptureOrigin capture_origin,
                              std::uint64_t creator_event_id,
                              std::uint64_t execution_context_id,
                              std::uint64_t frame_id,
                              std::string_view source_url,
                              std::span<const std::uint8_t> content) noexcept;
  void SendGeneratedArtifact(NativeArtifactKind kind,
                             NativeArtifactCaptureOrigin capture_origin,
                             std::uint64_t creator_event_id,
                             std::uint64_t execution_context_id,
                             std::uint64_t frame_id,
                             std::string_view source_url,
                             std::span<const std::uint8_t> content,
                             bool charged) noexcept;
  // Charges the module copy a Wasm record or guest capture carries, of any
  // size, to the artifact credit; the browser releases it once it has copied
  // the bytes out. False when the credit cannot take it. The caller asks
  // before the record takes a sample index or a sequence slot and counts a
  // refusal with its window's other refusals, so a credit shortage under a hot
  // loop writes a bounded number of records, not one gap per execution.
  [[nodiscard]] bool ChargeWasmModule(std::span<const std::uint8_t> module_bytes) noexcept;
  // The credit ChargeWasmModule took for one record, held while the record is
  // still in the renderer. Every path that refuses the record after the
  // charge returns it when the hold ends, so no refusal can keep credit for
  // the renderer's lifetime. Once the emitter takes the record the browser
  // returns it after copying the bytes out.
  class WasmModuleCredit final {
   public:
    WasmModuleCredit(NativeProbeSink& sink, std::size_t bytes) noexcept
        : sink_(sink), bytes_(bytes) {}
    ~WasmModuleCredit() { sink_->ReleaseArtifactCredit(bytes_); }
    WasmModuleCredit(const WasmModuleCredit&) = delete;
    WasmModuleCredit& operator=(const WasmModuleCredit&) = delete;
    void HandToBrowser() noexcept { bytes_ = 0; }

   private:
    const raw_ref<NativeProbeSink> sink_;
    std::size_t bytes_;
  };
  // Sends one Wasm record or guest capture whose module credit the caller
  // holds. A retired caller sends nothing. A record sent hands its credit to
  // the browser; the result is then empty. Otherwise the credit returns with
  // the caller's hold, and the result is the reason for the gap the caller
  // fills in the slot the record took.
  template <typename Emitter, typename Observation>
  std::string_view SendWasmObservation(bool retired,
                                       Emitter emitter,
                                       const Observation& observation,
                                       std::uint64_t generation,
                                       std::string_view unavailable,
                                       WasmModuleCredit& credit) noexcept;
  // A record of the calling thread, now, with the next number.
  [[nodiscard]] NativeProbeEvent MakeRuntimeBufferEvent(NativeProbeType type,
                                                        std::uint64_t frame_id,
                                                        std::string_view reason,
                                                        NativeProbeCategory category) noexcept;
  std::uint64_t RecordRuntimeBufferEvent(NativeProbeType type,
                                         std::uint64_t frame_id,
                                         std::string_view reason,
                                         std::uint64_t generation,
                                         NativeProbeCategory category = NativeProbeCategory::kVm,
                                         std::uint64_t parent_event_id = 0) noexcept;
  // A runtime buffer event whose reason is given once. The caller gives it
  // again at its next occasion only if this one is lost.
  RecordFate RecordReasonOnce(NativeProbeType type,
                              std::uint64_t frame_id,
                              std::string_view reason,
                              std::uint64_t generation,
                              NativeProbeCategory category = NativeProbeCategory::kVm) noexcept;

  [[nodiscard]] std::uint64_t RecordSurfaceOperation(
      NativeProbeCategory category,
      NativeProbeType type,
      std::string_view operation,
      std::atomic<std::uint64_t>* observed_generation = nullptr) noexcept;

  struct VmAdmission final {
    std::uint64_t generation = 0;
    std::uint64_t session_id = 0;
    std::uint64_t monotonic_time_ns = 0;
    std::uint64_t frame_id = 0;
    std::uint32_t process_id = 0;
    std::uint32_t thread_id = 0;
  };
  [[nodiscard]] bool SnapshotVmAdmission(VmAdmission& admission) const noexcept;

  void NoteVmDispatchLoss(std::uint64_t generation,
                          std::uint64_t session_id,
                          std::uint64_t monotonic_time_ns,
                          std::uint64_t frame_id,
                          std::uint32_t process_id,
                          std::uint32_t thread_id,
                          std::uint64_t interpreter_artifact_id) noexcept;

  // Coalesced per budget epoch, so once per sample window. A refused
  // transport emit is not: it fills the sequence slot its record took. A
  // filter, per-function cap, per-site cap, a full window, or a module the
  // artifact credit cannot take records an overflow identity and does not
  // stop the rest of the stream. The hook stays enabled until the omitted
  // counter saturates.
  enum class NativeWasmOmission : std::size_t {
    kInput,
    kBudget,
    kFiltered,
    kFunctionBudget,
    kSiteBudget,
    kModuleBacklog
  };
  static constexpr std::size_t kNativeWasmOmissionCount =
      static_cast<std::size_t>(NativeWasmOmission::kModuleBacklog) + 1;
  // kRecorded: this epoch's gap is already in the queue, or this call just
  // enqueued it. kBusy: another thread holds the in-flight claim, or is writing
  // a held record. kRefused: the emit was refused, or a newer budget epoch
  // already owns the slot. A refused emit already took one sequence, so the
  // caller must not also push an overflow identity for that execution.
  enum class NativeWasmGapClaim : std::uint8_t { kRecorded, kBusy, kRefused };
  // Gives `reason` as a gap once per `wanted`, an even configuration generation
  // or budget epoch of the caller. `slot` belongs to the reason: `wanted` once
  // the gap is stored or held, `wanted` - 1 while a thread writes it.
  NativeWasmGapClaim WriteGapOnce(std::atomic<std::uint64_t>& slot,
                                  std::uint64_t wanted,
                                  std::uint64_t frame_id,
                                  std::string_view reason,
                                  std::uint64_t generation) noexcept;
  // Writes the held records of `generation` and forgets those of earlier ones.
  // One load while nothing is held.
  NativeWasmGapClaim PublishHeldRecords(std::uint64_t generation) noexcept;
  // Whether a record or an invocation gap that a full ring refused is held.
  [[nodiscard]] bool HoldsReasons() const noexcept;
  // Keep the queue's word of what is held (NativeProbeQueue::SayHeld): each
  // runs after its counts or reasons were added to, written or forgotten.
  void SayStepsHeld() const noexcept;
  void SayReasonsHeld() const noexcept;
  // Before the time limit of the configuration.
  [[nodiscard]] bool IsStillRecording() const noexcept;
  NativeWasmGapClaim NoteNativeWasmDispatchOmission(const VmAdmission& admission,
                                                    NativeWasmOmission reason,
                                                    std::uint64_t budget_epoch) noexcept;
  // One admission's scope, not a mix of frames or threads. writing is 1 while
  // a thread owns the snapshot. scope_sequence is a seqlock: odd while fields
  // are changing, even once generation, budget epoch and the fields are one
  // snapshot. omitted is one word: the high 32 bits are the low 32 bits of
  // that admission's budget epoch, and the low 32 bits are the count. An
  // increment commits to that epoch. Installing a later scope stores a new
  // tag and count 0, so a late increment cannot join the next epoch. The tag
  // repeats only after 2^31 budget-epoch steps.
  struct NativeWasmOverflowAccount {
    std::atomic<std::uint64_t> writing{0};
    std::atomic<std::uint64_t> scope_sequence{0};
    std::atomic<std::uint64_t> generation{0};
    std::atomic<std::uint64_t> epoch{0};
    std::atomic<std::uint64_t> session_id{0};
    std::atomic<std::uint64_t> monotonic_time_ns{0};
    std::atomic<std::uint64_t> frame_id{0};
    std::atomic<std::uint32_t> process_id{0};
    std::atomic<std::uint32_t> thread_id{0};
    std::atomic<std::uint64_t> omitted{0};
  };
  enum class WasmOverflowStore : std::uint8_t { kStored, kRingFull, kRejected };
  void RememberNativeWasmOverflowScope(NativeWasmOverflowAccount& account,
                                       const VmAdmission& admission,
                                       std::uint64_t budget_epoch) noexcept;
  // True when the execution is in the count.
  bool NoteNativeWasmOverflowOmitted(NativeWasmOverflowAccount& account,
                                     const VmAdmission& admission,
                                     std::uint64_t budget_epoch,
                                     std::atomic<std::uint64_t>& capped) noexcept;
  // One stream's use of V8's skips. The control is set once, before
  // native_wasm_window_end_ publishes it.
  struct NativeWasmSkips {
    NativeWasmSkipControl control{};
    // The count of the isolate that runs the document; null before its first
    // skip. It lives as long as the process.
    std::atomic<const std::atomic<std::uint64_t>*> skipped{nullptr};
    // The budget epoch whose skips are open or were last open.
    std::atomic<std::uint64_t> epoch{0};
    // The part of *skipped already in an omitted count.
    std::atomic<std::uint64_t> counted{0};
  };
  void SkipNativeWasmSite(NativeWasmSkips& skips,
                          const VmAdmission& admission,
                          std::uint64_t budget_epoch,
                          NativeWasmOmission reason) noexcept;
  // An execution in a worker or worklet whose scope gap is stored.
  void SkipNativeWasmScope(bool call_indirect,
                           NativeWasmScopeGap gap,
                           std::uint64_t generation) noexcept;
  // Every window of both streams: 0, or kNativeWasmUnobserved.
  void SetNativeWasmObserved(bool observed) noexcept;
  void CloseNativeWasmSkips() noexcept;
  static void CloseNativeWasmSkips(NativeWasmSkips& skips) noexcept;
  // The skips of `budget_epoch` not counted yet.
  [[nodiscard]] static std::uint64_t TakeNativeWasmSkipped(NativeWasmSkips& skips,
                                                           std::uint64_t budget_epoch) noexcept;
  void PublishNativeWasmOverflow(NativeWasmOverflowAccount& account,
                                 NativeWasmSkips& skips,
                                 NativeProbeType type) noexcept;
  [[nodiscard]] WasmOverflowStore StoreNativeWasmDispatchOverflow(
      const VmAdmission& admission,
      std::uint64_t budget_epoch,
      const NativeWasmDispatchObservation& observation) noexcept;
  [[nodiscard]] WasmOverflowStore StoreNativeWasmIndirectOverflow(
      const VmAdmission& admission,
      std::uint64_t budget_epoch,
      const NativeWasmIndirectObservation& observation) noexcept;
  void RecordDispatchBudgetOverflow(const VmAdmission& admission,
                                    std::uint64_t budget_epoch,
                                    NativeWasmOmission reason,
                                    const NativeWasmDispatchObservation& observation) noexcept;
  void RecordIndirectBudgetOverflow(const VmAdmission& admission,
                                    std::uint64_t budget_epoch,
                                    NativeWasmOmission reason,
                                    const NativeWasmIndirectObservation& observation) noexcept;
  // JS dispatch gaps, each reported once per thread and configuration:
  // transport, input, activation IDs exhausted, then one
  // compiled-before-arming reason per site slot.
  static constexpr std::size_t kNativeJsTransportGap = 0, kNativeJsInputGap = 1,
                               kNativeJsIdsGap = 2, kNativeJsCompiledBeforeArmingGap = 3;
  [[nodiscard]] bool NativeJsDispatchActive(std::uint64_t generation) const noexcept;
  void NoteNativeJsDispatchOmission(std::uint64_t generation,
                                    std::uint64_t frame_id,
                                    std::size_t gap) noexcept;
  // Written once before native_js_site_count_ is release-published and never
  // rewritten, so V8-thread readers need no lock.
  std::array<NativeJsDispatchSite, kNativeJsDispatchSiteLimit> native_js_sites_{};
  std::atomic<std::size_t> native_js_site_count_{0};
  std::atomic<std::uint64_t> native_js_generation_{0};
  // Coalesced invocation gaps: transport, input, settle unavailable and IDs
  // exhausted, then a compiled-before-arming and an unsupported-function
  // reason per site slot, gap kInvocationSlotGap + 2 * slot + reason.
  static constexpr std::size_t kInvocationTransportGap = 0, kInvocationInputGap = 1,
                               kInvocationSettleGap = 2, kInvocationIdsGap = 3,
                               kInvocationSlotGap = 4, kInvocationCompiledReason = 0,
                               kInvocationUnsupportedReason = 1;
  // One coalesced gap. retained is the generation whose record was written,
  // generation - 1 while a writer holds the claim. wanted is the latest
  // generation whose record the full ring refused; it is nonzero exactly
  // while the gap is on the held stack, where next_held links the next held
  // gap's index plus one.
  struct NativeJsInvocationGapState final {
    std::atomic<std::uint64_t> retained{0};
    std::atomic<std::uint64_t> wanted{0};
    std::atomic<std::uint64_t> next_held{0};
  };
  struct NativeJsInvocationSlot final {
    // Written once before native_invocation_site_count_ is release-published
    // and never rewritten, as for dispatch sites. Only armed changes, and
    // each change advances the revision.
    NativeJsInvocationSite site;
    std::atomic<bool> armed{false};
    // The next start ordinal, zeroed before a configuration is published.
    std::atomic<std::uint32_t> ordinal{0};
    std::array<NativeJsInvocationGapState, 2> gaps{};
  };
  // Segment k holds kInvocationFirstSegment << k slots, so 18 segments hold
  // the longest site list and a slot's segment is computed, not searched. A
  // segment is allocated on the main thread before the count that reaches it
  // is published, and is never moved or freed, so a reader on any thread
  // needs no lock. Doubling keeps the table within twice the list.
  static constexpr std::size_t kInvocationFirstSegment = 256, kInvocationSegments = 18;
  static_assert(kInvocationFirstSegment * ((std::size_t{1} << kInvocationSegments) - 1) >=
                kNativeJsInvocationSiteListLimit);
  // slot is below the published count.
  [[nodiscard]] NativeJsInvocationSlot& InvocationSlot(std::size_t slot) const noexcept;
  // A fixed gap, or the gap of a slot below the published count.
  [[nodiscard]] NativeJsInvocationGapState& InvocationGap(std::size_t gap) noexcept;
  // Allocates the segments that slots below count need. False when memory
  // is unavailable or count passes the list limit; nothing is published.
  [[nodiscard]] bool ReserveNativeJsInvocationSlots(std::size_t count) noexcept;
  // Puts a gap the full ring refused on the held stack, once per hold.
  void HoldNativeJsInvocationGap(std::size_t gap, std::uint64_t generation) noexcept;
  [[nodiscard]] bool NativeJsInvocationActive(std::uint64_t generation) const noexcept;
  // Returns whether the gap is retained. One the ring cannot take is held
  // until PublishNativeJsInvocationGaps retains it. A slot gap names a slot
  // below the published count.
  bool NoteNativeJsInvocationOmission(std::uint64_t generation,
                                      std::uint64_t frame_id,
                                      std::size_t gap) noexcept;
  // Writes the held gaps of generation and forgets those of earlier ones.
  // Called before an invocation record takes its sequence, by WriteHeldCounts
  // and before the configuration changes; one load while nothing is held, and
  // otherwise work in the held gaps only.
  void PublishNativeJsInvocationGaps(std::uint64_t generation) noexcept;
  // One recorded start of generation settled or can no longer settle.
  void CloseNativeJsInvocation(std::uint64_t generation) noexcept;
  // Applies the slot rule; false changes nothing.
  [[nodiscard]] bool MergeNativeJsInvocationSites(
      std::span<const NativeJsInvocationSite> sites) noexcept;
  // The site table. Configuration and revisions arrive on the renderer main
  // thread; slots only grow, for the renderer's lifetime.
  std::array<std::atomic<NativeJsInvocationSlot*>, kInvocationSegments>
      native_invocation_segments_{};
  std::atomic<std::size_t> native_invocation_site_count_{0};
  std::atomic<std::uint64_t> native_invocation_revision_{0};
  std::atomic<std::uint64_t> native_invocation_generation_{0};
  std::atomic<std::uint64_t> native_invocation_digest_generation_{0};
  // The next request ordinal, zeroed before a configuration is published.
  std::atomic<std::uint32_t> native_invocation_request_ordinal_{0};
  std::array<NativeJsInvocationGapState, kInvocationSlotGap> native_invocation_gaps_{};
  // The held stack's top gap index plus one, or 0 when nothing is held.
  std::atomic<std::uint64_t> native_invocation_held_{0};
  // The threads that took the held stack and are not done with it.
  std::atomic<std::uint32_t> native_invocation_held_writers_{0};
  // The recorded starts of the current configuration that have not settled,
  // so an unattributable loader start is reported only while one may be
  // open. V8 settles each recorded start at most once.
  std::atomic<std::uint64_t> native_invocation_open_generation_{0};
  std::atomic<std::int64_t> native_invocation_open_{0};
  std::atomic<NativeJsInvocationContextProvider> native_invocation_context_provider_{nullptr};
  std::atomic<NativeWasmDispatchEmitter> native_wasm_emitter_{nullptr};
  // Closes the current budget epoch: publishes each stream's omitted count,
  // then advances the epoch. One caller of several closes it.
  void CloseNativeWasmBudgetEpoch() noexcept;
  // Closes the epoch once the current sample window is
  // kNativeWasmSampleWindowNs old. The renderer keeps the time itself, so a
  // busy main thread cannot hold a window open.
  void AdvanceNativeWasmWindow(std::uint64_t now) noexcept;
  [[nodiscard]] bool NativeWasmWindowElapsed() const noexcept;
  // The current window's retained count of each stream, tagged with its
  // budget epoch (ClaimNativeWasmWindow), and each stream's next sample index
  // in this configuration.
  std::atomic<std::uint64_t> native_wasm_window_claims_{0};
  std::atomic<std::uint64_t> native_wasm_next_sample_{0};
  std::atomic<std::uint64_t> native_wasm_window_started_ns_{0};
  std::array<std::atomic<std::uint64_t>, kNativeWasmOmissionCount> native_wasm_gap_epochs_{};
  // Saturation of the overflow omitted count, not a full window and not a
  // per-function, per-module, or per-site refusal. The hook stays enabled
  // after those refusals so later executions can be named. The next window
  // advances the budget epoch, so a saturated epoch does not keep the next
  // one disabled.
  std::atomic<std::uint64_t> native_wasm_capped_epoch_{0};
  // Even values are stable. SetEmitters and each window turnover advance it by
  // two so every window count, key and overflow ring slot starts empty. Odd
  // is the in-flight turnover.
  std::atomic<std::uint64_t> native_wasm_budget_epoch_{2};
  NativeWasmSampleBudgetPolicy native_wasm_budget_policy_{};
  NativeWasmSampleBudgetPolicy native_wasm_budget_policy_pending_{};
  // native_wasm_budget_policy_.every_record, published with it by
  // SetEmitters: no stream window is claimed or counted, so every execution
  // the filters admit takes the next sample index.
  std::atomic<bool> native_wasm_every_record_{false};
  std::array<NativeWasmBudgetKeySlot, kNativeWasmBudgetKeySlots> native_wasm_function_keys_{};
  std::array<std::atomic<std::uint64_t>, kNativeWasmOverflowRingLimit>
      native_wasm_overflow_slots_{};
  NativeWasmOverflowAccount native_wasm_overflow_{};
  std::array<NativeWasmBudgetKeySlot, kNativeWasmBudgetKeySlots>
      native_wasm_indirect_function_keys_{};
  std::array<NativeWasmBudgetKeySlot, kNativeWasmBudgetKeySlots> native_wasm_indirect_site_keys_{};
  bool NoteNativeWasmScopeGap(bool call_indirect, NativeWasmScopeGap gap) noexcept;
  static constexpr std::size_t kNativeWasmScopeGapCount = 4;
  std::array<std::atomic<std::uint64_t>, kNativeWasmScopeGapCount>
      native_wasm_scope_gap_generations_{};
  std::array<std::atomic<std::uint64_t>, kNativeWasmScopeGapCount>
      native_wasm_indirect_scope_gap_generations_{};
  NativeWasmGapClaim NoteNativeWasmIndirectOmission(const VmAdmission& admission,
                                                    NativeWasmOmission reason,
                                                    std::uint64_t budget_epoch) noexcept;
  std::atomic<NativeWasmIndirectEmitter> native_wasm_indirect_emitter_{nullptr};
  std::atomic<std::uint64_t> native_wasm_indirect_window_claims_{0};
  std::atomic<std::uint64_t> native_wasm_indirect_next_sample_{0};
  std::array<std::atomic<std::uint64_t>, kNativeWasmOmissionCount>
      native_wasm_indirect_gap_epochs_{};
  // Same saturation rule as native_wasm_capped_epoch_.
  std::atomic<std::uint64_t> native_wasm_indirect_capped_epoch_{0};
  std::array<std::atomic<std::uint64_t>, kNativeWasmOverflowRingLimit>
      native_wasm_indirect_overflow_slots_{};
  NativeWasmOverflowAccount native_wasm_indirect_overflow_{};
  NativeWasmSkips native_wasm_skips_{};
  NativeWasmSkips native_wasm_indirect_skips_{};
  std::atomic<NativeWasmTimer> native_wasm_window_end_{nullptr};
  std::atomic<NativeWasmTimer> native_wasm_sampling_end_{nullptr};
  // When br_table and call_indirect sampling ends in this configuration.
  std::atomic<std::uint64_t> native_wasm_sampling_ends_ns_{0};
  // The newest budget epoch that has a deadline, and the newest whose
  // deadline has passed. Skips open only between the two.
  std::atomic<std::uint64_t> native_wasm_skip_armed_epoch_{0};
  std::atomic<std::uint64_t> native_wasm_skip_ended_epoch_{0};
  // The high half of the next `window` value; never used twice.
  std::atomic<std::uint64_t> native_wasm_skip_next_window_{1};
  [[nodiscard]] bool SnapshotWasmExecutionAdmission(VmAdmission& admission) const noexcept;
  void NoteNativeWasmExecutionOmission(const VmAdmission& admission,
                                       std::size_t reason,
                                       std::uint64_t budget_epoch) noexcept;
  void NoteWasmInstrumentedSite(std::uint64_t generation,
                                std::uint64_t execution_context_id,
                                std::uint64_t frame_id,
                                std::string_view source_url,
                                std::uint64_t document_token_high,
                                std::uint64_t document_token_low,
                                std::uint32_t function_index,
                                std::uint32_t module_byte_offset,
                                std::uint32_t sample_index,
                                NativeWasmExecutionStream stream,
                                std::uint8_t js_state,
                                std::uint32_t js_id) noexcept;
  bool EmitWasmExecution(NativeWasmExecutionKind kind,
                         NativeWasmExecutionReason reason,
                         NativeWasmExecutionBounds bounds,
                         bool function_known,
                         std::uint32_t function_index,
                         bool offset_known,
                         std::uint32_t module_byte_offset,
                         NativeWasmExecutionStream stream,
                         std::uint32_t related_sample,
                         std::uint64_t execution_context_id,
                         std::uint64_t frame_id,
                         std::string_view source_url,
                         std::uint64_t document_token_high,
                         std::uint64_t document_token_low,
                         std::uint8_t js_state,
                         std::uint32_t js_id,
                         std::span<const std::uint8_t> module_bytes) noexcept;
  std::atomic<NativeWasmExecutionEmitter> native_wasm_execution_emitter_{nullptr};
  std::atomic<NativeWasmExecutionNudge> native_wasm_execution_nudge_{nullptr};
  std::atomic<NativeWasmHostCallNumber> native_wasm_current_host_call_{nullptr};
  std::atomic<NativeWasmHostCallNumber> native_wasm_ensure_host_call_{nullptr};
  std::atomic<std::uint64_t> native_wasm_execution_window_claims_{0};
  // Per budget epoch, like native_wasm_gap_epochs_: input, a full window, and
  // a module the artifact credit cannot take.
  static constexpr std::size_t kNativeWasmExecutionInputGap = 0, kNativeWasmExecutionBudgetGap = 1,
                               kNativeWasmExecutionModuleBacklogGap = 2,
                               kNativeWasmExecutionGapCount = 3;
  std::array<std::atomic<std::uint64_t>, kNativeWasmExecutionGapCount>
      native_wasm_execution_gap_epochs_{};
  // Configuration generation to interrupt, or 0 when no request is waiting.
  // A stack check consumes it only when that thread has an open host call
  // for the same generation.
  std::atomic<std::uint64_t> wasm_execution_interrupt_generation_{0};
  std::atomic<NativeRendererProbeEmitter> emitter_{nullptr};
  std::atomic<NativeProbeFrameIdProvider> frame_id_provider_{nullptr};
  std::atomic<NativeGeneratedArtifactEmitter> artifact_emitter_{nullptr};
  std::atomic<std::uint8_t> runtime_buffer_gate_{0};
  NativeSequenceCounter next_sequence_;
  // Even generations are stable. SetEmitters transitions through the next odd
  // generation while replacing the independently atomic policy fields.
  std::atomic<std::uint64_t> config_generation_{0};
  std::atomic<std::uint64_t> session_id_{0};
  std::atomic<std::uint64_t> category_mask_{0};
  std::atomic<std::uint64_t> expires_at_monotonic_ns_{0};
  std::atomic<bool> capture_canvas_images_{false};
  // The session's --reb-capture-request-content opt-in. It also decides
  // whether compiled script source no response body carries is retained.
  std::atomic<bool> capture_request_content_{false};
  std::atomic<bool> capture_browser_internal_{false};
  std::atomic<bool> complete_recording_{false};
  std::atomic<NativeProbeExclusionCounter> exclusion_counter_{nullptr};
  std::atomic<NativeRendererTargetEmitter> target_emitter_{nullptr};
  std::atomic<NativeServiceWorkerAnswerEmitter> answer_emitter_{nullptr};
  // Bytes sent to the browser and not yet released, across every thread and
  // configuration: a buffer of a replaced configuration still pins memory.
  std::atomic<std::uint64_t> artifact_credit_used_{0};
  // Script and module texts the browser confirmed it stored, and the thread
  // that handles the confirmations (see SetCreditReceiverThread).
  NativeStoredSources stored_sources_;
  std::atomic<std::uint64_t> credit_receiver_thread_{0};
  // The configuration generation in which a wait for credit ran out. No thread
  // waits again in it: a browser that has not returned credit in that time is
  // not going to, and a renderer that is exiting must not be held up.
  std::atomic<std::uint64_t> credit_wait_expired_generation_{0};
  NativeVmDispatchBudget dispatch_sample_budget_;
  // Cumulative dispatch losses for the active capture. reported_ trails
  // dropped_ until a vm gap is admitted. Identity fields describe the losses
  // still waiting to be published. The counters are not reset: a generation
  // bump publishes the remainder first, forgets what its queue no longer took,
  // and then new losses append.
  // Known limitation: these are independent atomics, not one snapshot, so a
  // loss racing a publish can pair a count with another loss's identity. No
  // production probe records dispatch samples today.
  std::atomic<std::uint64_t> dispatch_loss_generation_{0};
  std::atomic<std::uint64_t> dispatch_loss_dropped_{0};
  std::atomic<std::uint64_t> dispatch_loss_reported_{0};
  std::atomic<std::uint64_t> dispatch_loss_artifact_id_{0};
  std::atomic<std::uint64_t> dispatch_loss_session_id_{0};
  std::atomic<std::uint64_t> dispatch_loss_time_ns_{0};
  std::atomic<std::uint64_t> dispatch_loss_frame_id_{0};
  std::atomic<std::uint32_t> dispatch_loss_process_id_{0};
  std::atomic<std::uint32_t> dispatch_loss_thread_id_{0};
  // When dispatch sampling ends in this configuration.
  std::atomic<std::uint64_t> dispatch_sampling_ends_ns_{0};
  // Release-published with the enabled flag. Inactive reads return before
  // these fields are consulted. Known limitation: like the page guest
  // opt-ins below, the flag is cleared by SetEmitters but not tagged with a
  // generation, so an Enable racing a reconfiguration can survive into it.
  // No production caller enables these samplers today.
  std::atomic<std::uint8_t> owned_register_sampling_{0};
  std::atomic<std::uint64_t> owned_register_finding_id_{0};
  std::atomic<std::uint64_t> owned_register_investigation_id_{0};
  std::atomic<std::uint64_t> owned_register_interpreter_id_{0};
  std::atomic<std::uint64_t> owned_register_bytecode_id_{0};
  // Release-published with each shape's enabled flag. Inactive reads return
  // before the identity fields are consulted. The invocation counter is not a
  // guest program counter.
  std::atomic<std::uint8_t> javascript_switch_sampling_{0};
  std::atomic<std::uint64_t> javascript_switch_finding_id_{0};
  std::atomic<std::uint64_t> javascript_switch_investigation_id_{0};
  std::atomic<std::uint64_t> javascript_switch_interpreter_id_{0};
  std::atomic<std::uint64_t> javascript_switch_bytecode_id_{0};
  std::atomic<std::uint8_t> wasm_br_table_sampling_{0};
  std::atomic<std::uint64_t> wasm_br_table_finding_id_{0};
  std::atomic<std::uint64_t> wasm_br_table_investigation_id_{0};
  std::atomic<std::uint64_t> wasm_br_table_interpreter_id_{0};
  std::atomic<std::uint64_t> wasm_br_table_bytecode_id_{0};
  std::atomic<std::uint64_t> page_guest_invocation_{1};
  // ConfigureNativeWasmGuest's process-lifetime copy; that serialized
  // control sequence is its only reader and writer.
  std::atomic<const NativeWasmGuestAdapter*> native_guest_retained_adapter_{nullptr};
  std::atomic<const NativeWasmGuestAdapter*> native_guest_adapter_{nullptr};
  std::atomic<NativeGuestCaptureEmitter> native_guest_capture_{nullptr};
  std::atomic<NativeGuestHostEmitter> native_guest_host_{nullptr};
  std::atomic<NativeWasmGuestContextProvider> native_guest_context_{nullptr};
  std::atomic<NativeWasmGuestReset> native_guest_reset_{nullptr};
  std::atomic<NativeWasmLimitProbe> native_wasm_limit_probe_{nullptr};
  // The sample budget: the low 32 bits of the configuration generation that
  // owns it, then the count of indexes it has claimed. A claim moves it only
  // forward, so stale in-flight work never consumes a replacement's budget;
  // configurations in flight together differ by far less than 2^31.
  std::atomic<std::uint64_t> native_guest_samples_{0};
  std::atomic<std::uint64_t> native_guest_capped_generation_{0};
  [[nodiscard]] std::optional<std::uint32_t> ClaimNativeGuestSample(std::uint64_t generation,
                                                                    std::uint32_t limit) noexcept;
  // Whether a claim now would be refused, without claiming. A capture that
  // must also charge a module checks this first, so a full budget is named
  // as the sample limit and not as a module backlog.
  [[nodiscard]] bool NativeGuestSampleLimitReached(std::uint64_t generation,
                                                   std::uint32_t limit) const noexcept;
  void ReleaseNativeGuestSample(std::uint64_t generation, std::uint32_t index) noexcept;
  // Coalesced guest gaps, at most one of each per configuration. A refused
  // capture emit is not coalesced: it fills its own slots. A module the
  // artifact credit cannot take is refused before any slot is taken.
  static constexpr std::size_t kGuestSampleLimitGap = 0, kGuestInvocationLimitGap = 1,
                               kGuestSnapshotGap = 2, kGuestHostTransportGap = 3,
                               kGuestAdapterRestartGap = 4, kGuestRuntimeIdentityGap = 5,
                               kGuestModuleUnavailableGap = 6, kGuestParentUnresolvedGap = 7,
                               kGuestModuleBacklogGap = 8, kGuestGapCount = 9;
  std::array<std::atomic<std::uint64_t>, kGuestGapCount> native_guest_gap_generations_{};
  // Recent module verdicts, (token << 1) | accepted. Tokens are process-unique
  // renderer sequence numbers, so a stale verdict can never match a new send.
  // next_ counts writes: a binding that finds no verdict after a full ring of
  // writes since its send reads kLost, because its verdict may have been
  // overwritten (see kNativeGuestModuleVerdictRing).
  std::array<std::atomic<std::uint64_t>, kNativeGuestModuleVerdictRing>
      native_guest_module_status_{};
  std::atomic<std::uint64_t> native_guest_module_status_next_{0};
  enum class GuestModuleVerdict : std::uint8_t { kPending, kAccepted, kRejected, kLost };
  // writes_before_send is native_guest_module_status_next_ read before the
  // capture carrying token was sent.
  [[nodiscard]] GuestModuleVerdict NativeGuestModuleVerdict(
      std::uint64_t token,
      std::uint64_t writes_before_send) const noexcept;
  void NoteNativeGuestOmission(std::uint64_t generation,
                               std::uint64_t frame,
                               std::size_t kind,
                               std::string_view reason) noexcept;
  bool TryRecordNativeGuestHost(NativeProbeEvent& event, std::uint64_t generation) noexcept;

  struct PageGuestIds final {
    std::uint64_t finding_id = 0;
    std::uint64_t investigation_id = 0;
    std::uint64_t interpreter_artifact_id = 0;
    std::uint64_t bytecode_artifact_id = 0;
  };
  void EmitPageGuestInvocation(std::string_view label,
                               NativeVmHostRuntime host_runtime,
                               PageGuestIds ids,
                               std::uint64_t invocation_id,
                               const VmAdmission& admission) noexcept;
  void EmitPageGuestStep(PageGuestIds ids,
                         std::uint32_t instruction_pointer,
                         std::uint32_t opcode,
                         std::uint8_t operand_count,
                         std::uint32_t sample_index) noexcept;
  void ObservePageGuest(bool javascript, std::span<const std::uint8_t> bytes) noexcept;
};

// Function-pointer entries for the owned-register runner. They call the sink
// methods above and do not invent a program counter.
void IngestOwnedRegisterInvocationThunk(std::uint64_t invocation_id, void* sink) noexcept;
void IngestOwnedRegisterStepThunk(std::uint32_t instruction_pointer,
                                  std::uint32_t opcode,
                                  std::uint8_t operand_count,
                                  std::uint32_t sample_index,
                                  void* sink) noexcept;

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_PROBE_SINK_H_
