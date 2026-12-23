// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_REQUEST_STACK_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_REQUEST_STACK_H_

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <optional>
#include <span>
#include <string_view>

#include "base/component_export.h"
#include "base/memory/raw_ptr.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"
#include "brave/components/reverse_engineering_browser/common/native_request_stack.h"

namespace reb {

// Request initiator stacks, protocol/native-network-v3.md.
inline constexpr std::size_t kNativeRequestStackFrameCapacity =
    kNativeRequestStackSyncLimit + kNativeRequestStackAsyncLimit;
inline constexpr std::size_t kNativeRequestStackDigestTable = 256;
inline constexpr std::size_t kNativeRequestStackScriptTable = 1024;
inline constexpr std::size_t kNativeAsyncTaskRing = 2048;
inline constexpr std::size_t kNativeTaskAttributionTable = 4096;
inline constexpr std::size_t kNativeFormNavigationTable = 8;
// Promise registrations a thread remembers until their reactions run
// (--reb-promise-stacks).
inline constexpr std::size_t kNativePromiseRegistrationRing = 2048;
// Browser refusals a thread can fall behind on before it forgets every
// digest and stops calling any of its segments captured.
inline constexpr std::size_t kNativeStackRefusalMailbox = 256;
// Stack artifacts whose owning thread a refusal is routed to directly; an
// older one's refusal goes to every attached thread.
inline constexpr std::size_t kNativeStackOwnerRing = 8192;
// Messages a thread remembers having posted, so a receipt on the same
// thread links the posting segment in place instead of copying.
inline constexpr std::size_t kNativeStackRecentPosts = 16;

enum class NativeRequestStackWalkResult : std::uint8_t {
  kWalked,
  kNoScript,
  kUnsupportedThread,
};

// One script a recorded frame names. Every view is borrowed for the call.
struct NativeStackScriptSource final {
  std::uint32_t script_id = 0;
  NativeScriptIdentityKind kind = NativeScriptIdentityKind::kJavaScript;
  bool is_eval = false;
  std::uint32_t start_line = 0;
  std::uint32_t start_column = 0;
  std::uint64_t execution_context_id = 0;
  // UTF-8 JavaScript source or Wasm wire bytes; empty when unavailable.
  std::span<const std::uint8_t> bytes;
  std::string_view url;
};

class NativeProbeSink;
struct NativeRequestStackTables;
class NativeRequestStackWalk;

// Blink's walker. It runs on the calling thread and returns kWalked only on a
// thread with attached tables (the document main thread or a dedicated, shared
// or service worker), after calling FramesReady exactly once.
using NativeRequestStackProvider = NativeRequestStackWalkResult (*)(NativeRequestStackWalk& walk);

// The sink's side of one walk. Methods run on the walking thread inside the
// provider, touch only that thread's tables and never call into V8.
class COMPONENT_EXPORT(REB_NATIVE_PROBE_SINK) NativeRequestStackWalk final {
 public:
  // Installed once per renderer by Blink, only when V8 runs with
  // --reb-request-stacks. `allocate_frames` makes Blink's buffer for V8's
  // frames when a thread's tables are made, and `release_frames` frees it
  // with them; both may be null.
  static void SetProvider(NativeRequestStackProvider provider,
                          void* (*allocate_frames)() = nullptr,
                          void (*release_frames)(void*) = nullptr) noexcept;
  // Names the calling thread's isolate: two thread-local stores, nothing
  // allocated and no lock taken. Blink calls it, with or without
  // --reb-request-stacks, for the document main thread at V8 initialization
  // and for each dedicated, shared and service worker when its global scope
  // starts. The thread's tables and Blink's frame buffer are allocated by its
  // first walk or message receipt while capture is active, never here and
  // never by a schedule or post with no script running. A second call keeps
  // the first scope.
  static void AttachThread(const NativeStackScope& scope) noexcept;
  // Frees the calling worker thread's tables, if any, at its shutdown and
  // forgets its scope; refusals for its artifacts are dropped from then on.
  // The main thread is never detached.
  static void DetachThread() noexcept;
  // The calling thread's scope, or zero when it was never attached (a
  // worklet, or a thread Blink does not run script on).
  [[nodiscard]] static NativeStackScope CurrentScope() noexcept;
  // --reb-promise-stacks: threads attached after this keep a registration ring.
  static void EnablePromiseRegistrations() noexcept;
  // Called by the loader with RecordRequestInitiated's admitted sequence,
  // which is zero while capture is inactive: then nothing is called or loaded.
  static void Record(const std::int32_t request_id,
                     const std::uint64_t initiated_sequence) noexcept {
    if (initiated_sequence != 0) [[unlikely]] {
      RecordAdmitted(request_id, initiated_sequence);
    }
  }
  // The frame request_initiated names for a request this thread starts now.
  [[nodiscard]] static std::uint64_t RequestFrameId() noexcept;
  // One debugger observation, protocol/native-debugger-observation-v1.md:
  // the current stack plus a 48-byte tail. Without a provider the record
  // still goes out with stack state no_script. Main thread only.
  static void RecordObservation(NativeProbeType type,
                                std::int32_t request_id,
                                std::uint64_t parent_sequence,
                                std::uint64_t frame_id,
                                const std::array<std::uint8_t, 48>& tail) noexcept;
  // Walks a cookie write's stack without a stack record; its artifact names `cookie_sequence`.
  static bool RecordCookieStack(std::uint64_t cookie_sequence,
                                std::uint64_t frame_id,
                                std::array<std::uint8_t, 32>& digest,
                                NativeStackFrame& innermost) noexcept;
  // Whether the provider is installed: one atomic load, inline. Every hook on
  // a per-task, per-callback or per-navigation path tests it first.
  [[nodiscard]] static bool Enabled() noexcept {
    return provider_.load(std::memory_order_acquire) != nullptr;
  }
  // A navigation_initiator_stack when script runs: its admitted sequence, else 0.
  [[nodiscard]] static std::uint64_t RecordNavigation(NativeNavigationKind kind,
                                                      std::uint64_t target_frame_id) noexcept;
  // Form submissions navigate from a later task, so their stack waits here.
  static void ScheduleFormNavigation(std::uint64_t target_frame_id) noexcept;
  [[nodiscard]] static std::uint64_t TakeFormNavigation(std::uint64_t target_frame_id) noexcept;
  // An async task scheduled now: its segment handle, or 0 while inactive or on a
  // thread without tables. With no script running nothing is walked or stored:
  // the handle names a no_script segment of that kind, which ends the chain.
  [[nodiscard]] static std::uint64_t RecordAsyncTask(NativeAsyncTaskKind kind,
                                                     bool script_running = true) noexcept;
  // A MessagePort, BroadcastChannel or worker postMessage: walks the posting
  // stack like RecordAsyncTask and writes the message's task origin, the
  // posting segment then the sender's chain, into `out`. Returns its size, or
  // 0 when nothing is carried (inactive, or a thread without tables).
  [[nodiscard]] static std::size_t PostMessageOrigin(
      NativeAsyncTaskKind kind,
      bool script_running,
      std::span<std::uint8_t, kNativeTaskOriginMaxBytes> out) noexcept;
  // The segment a received message's handler runs under: on the thread that
  // posted it, while its chain is unchanged, the posting segment itself;
  // elsewhere copies of the carried segments, stored in this thread's ring.
  // While capture is active,
  // an empty origin cuts the chain there (the sender carried nothing), and
  // one that does not validate ends it with an origin_rejected segment and a
  // message_task_origin_rejected gap. 0 while inactive or without tables.
  [[nodiscard]] static std::uint64_t ReceiveMessageOrigin(
      NativeAsyncTaskKind kind,
      std::span<const std::uint8_t> origin) noexcept;
  // V8's promise registration points (--reb-promise-stacks). Active is one
  // atomic load plus the session checks, with no V8 call.
  [[nodiscard]] static bool PromiseRegistrationActive() noexcept;
  // A user .then, .catch, .finally or await registered the reaction V8 tags
  // with task_id; the registering stack is the current one.
  static void RecordPromiseRegistration(std::uint32_t task_id,
                                        NativePromiseRegistration kind) noexcept;
  // The reaction for task_id runs between these on this thread. Blink runs a
  // microtask checkpoint only with no script on the stack, so reactions do
  // not nest; Finished clears only its own ID.
  static void PromiseReactionStarted(std::uint32_t task_id) noexcept;
  static void PromiseReactionFinished(std::uint32_t task_id) noexcept;
  // A request, or the timer that starts one, that has to wait for a later
  // task: who asks for it now, for NativeLaterRequestScope around its start.
  // Script running now, or the task that runs. One atomic load without a
  // provider.
  [[nodiscard]] static std::uint64_t RequestPutOff() noexcept {
    return Enabled() ? RecordRequestPutOff() : 0;
  }
  // What EnterAsyncTask returns without a provider. No segment handle can
  // equal it: a serial is a per-thread count, and a synthetic handle sets
  // only bits 63 to 60 and a kind byte.
  static constexpr std::uint64_t kAsyncTaskNotEntered = ~std::uint64_t{0};
  // The segment of the async task running on this thread, set around its run.
  // Without a provider Enter is one atomic load and returns
  // kAsyncTaskNotEntered, and Exit of that loads and stores nothing. The
  // provider is never removed, so an Enter that found it pairs with an Exit
  // that restores the thread's segment.
  [[nodiscard]] static std::uint64_t EnterAsyncTask(const std::uint64_t segment) noexcept {
    return Enabled() ? ExchangeAsyncTask(segment) : kAsyncTaskNotEntered;
  }
  static void ExitAsyncTask(const std::uint64_t previous) noexcept {
    if (previous != kAsyncTaskNotEntered) [[unlikely]] {
      static_cast<void>(ExchangeAsyncTask(previous));
    }
  }
  // One atomic load and 0 without a provider.
  [[nodiscard]] static std::uint64_t CurrentAsyncTask() noexcept {
    return Enabled() ? ThreadAsyncTask() : 0;
  }
  // Promise reactions registered under this task attribution ID continue that segment.
  static void AttributeAsyncTask(std::uint32_t task_attribution, std::uint64_t segment) noexcept;

  NativeRequestStackWalk(const NativeRequestStackWalk&) = delete;
  NativeRequestStackWalk& operator=(const NativeRequestStackWalk&) = delete;

  // kNativeRequestStackSyncLimit synchronous frames, then the async frames.
  [[nodiscard]] std::span<NativeStackFrame> frames() noexcept;
  // Blink's frame buffer for this thread, or null on a thread without tables.
  [[nodiscard]] void* embedder_frames() const noexcept;
  // The scope of the walking thread's isolate; zero without tables.
  [[nodiscard]] NativeStackScope scope() const noexcept;
  // The realm the request started in; the stack artifact's execution context.
  void SetExecutionContext(std::uint64_t execution_context_id) noexcept;
  // Whether a microtask is running, and the current task attribution ID or 0.
  void SetAsyncContext(bool in_microtask, std::uint32_t task_attribution) noexcept;
  // A scheduling-time walk: the innermost task_frame_limit() frames, no await chain.
  [[nodiscard]] bool async_task_walk() const noexcept;
  // kNativeAsyncTaskFrameLimit, or kNativePromiseRegistrationFrameLimit for a
  // promise registration.
  [[nodiscard]] std::uint32_t task_frame_limit() const noexcept;
  // Whether a frame's script still needs a description in this configuration.
  [[nodiscard]] bool ScriptNeeded(std::uint32_t script_id) const noexcept;
  // The browser refused the stack artifact this record created: the owning
  // thread forgets its digest at its next walk, so an identical later stack is
  // sent again. Called on the transport's sequence only (one producer). The
  // ordering that keeps every refusal applied or covered is in the .cc.
  static void StackArtifactRefused(std::uint64_t creator_sequence) noexcept;
  // Whether this walk's record was admitted. A walk with none keeps nothing, so
  // Blink skips the UTF-8 conversion of the scripts it would otherwise describe.
  [[nodiscard]] bool has_admitted_record() const noexcept { return stack_sequence_ != 0; }
  // Emits the stack record, and the stack artifact when it is new.
  void FramesReady(std::uint32_t total_depth,
                   std::uint32_t recorded,
                   std::uint32_t omitted,
                   std::uint32_t async_frames,
                   bool async_truncated,
                   bool bounded = false) noexcept;
  // Emits one script_identity child of the stack record and retains the source.
  void DescribeScript(const NativeStackScriptSource& script) noexcept;

 private:
  friend class NativeLaterRequestScope;
  friend class NativeNavigationKindScope;
  friend class NativeRequestStarterScope;

  // Set once by SetProvider, never cleared. A static member rather than a
  // function-local static, so the inline gates above load it with no guard.
  static std::atomic<NativeRequestStackProvider> provider_;

  static void RecordAdmitted(std::int32_t request_id, std::uint64_t initiated_sequence) noexcept;
  // The calling thread's current segment: the thread-local access behind the
  // inline gates, made only with a provider.
  [[nodiscard]] static std::uint64_t ExchangeAsyncTask(std::uint64_t segment) noexcept;
  [[nodiscard]] static std::uint64_t ThreadAsyncTask() noexcept;
  [[nodiscard]] static std::uint64_t RecordRequestPutOff() noexcept;
  [[nodiscard]] static NativeRequestStarter ExchangeStarter(NativeRequestStarter starter) noexcept;
  [[nodiscard]] static bool ExchangePutOff(bool put_off) noexcept;
  [[nodiscard]] static NativeNavigationKind ExchangeNavigationKind(
      NativeNavigationKind kind) noexcept;
  [[nodiscard]] static NativeNavigationKind CurrentNavigationKind() noexcept;

  NativeRequestStackWalk(NativeRequestStackTables* state,
                         std::uint64_t generation,
                         std::int32_t request_id,
                         std::uint64_t parent_sequence,
                         std::uint64_t frame_id,
                         NativeProbeType type = NativeProbeType::kRequestInitiatorStack,
                         const std::array<std::uint8_t, 48>& tail = {}) noexcept;
  // The checks RecordRequestInitiated makes before admitting a network record.
  [[nodiscard]] static bool NetworkActive(const NativeProbeSink& sink) noexcept;
  // The calling thread's tables with its routed refusals applied, made by
  // its first walk or message receipt while capture is active when `make`;
  // null without. A refusal mailbox overflow emits its gap.
  [[nodiscard]] static NativeRequestStackTables* Tables(std::uint64_t generation,
                                                        bool make) noexcept;
  static void EmitGap(std::string_view reason,
                      std::uint64_t frame_id,
                      std::uint64_t generation) noexcept;
  void Emit(const NativeRequestStackPayload& payload) noexcept;
  // Finishes the stack artifact of `size` bytes in the thread's buffer, whose
  // header `payload` describes, and sends it, when it is new, after the record.
  void EmitStack(NativeRequestStackPayload& payload, std::size_t size) noexcept;
  // The record of a request that started with no script running: the script
  // that asked for it earlier, or what else asked.
  void StartedWithNoScript() noexcept;
  void EmitMalformed() noexcept;
  void AsyncTaskFramesReady(std::uint32_t recorded, bool bounded) noexcept;
  [[nodiscard]] std::size_t AppendTaskChain(std::uint8_t* out,
                                            std::uint16_t& count,
                                            std::uint8_t& flags) const noexcept;
  // The kind 9 segment of the reaction running now: its registration stack
  // when recorded, else not_recorded.
  [[nodiscard]] NativeTaskSegment MicrotaskSegment() const noexcept;
  void QueueStackArtifact(NativeProbeSink& sink,
                          NativeRequestStackTables& state,
                          std::size_t hash,
                          const std::array<std::uint8_t, 32>& digest,
                          std::span<const std::uint8_t> content) noexcept;

  const raw_ptr<NativeRequestStackTables> state_;
  const std::uint64_t generation_;
  const NativeProbeType type_;
  const std::array<std::uint8_t, 48> tail_;
  const std::int32_t request_id_;
  const std::uint64_t parent_sequence_;
  std::uint64_t frame_id_;
  std::uint64_t execution_context_id_ = 0;
  // The admitted stack record, parent of every script_identity of this walk.
  std::uint64_t stack_sequence_ = 0;
  std::array<std::uint8_t, 32> digest_{};
  NativeStackFrame innermost_;
  bool frames_ready_ = false;
  bool in_microtask_ = false;
  std::uint32_t task_attribution_ = 0;
  NativeAsyncTaskKind task_kind_ = NativeAsyncTaskKind::kEvent;
  // A promise registration walk: its call and V8's async task ID.
  NativePromiseRegistration registration_ = NativePromiseRegistration::kThen;
  std::uint32_t task_id_ = 0;
  std::uint64_t segment_ = 0;
};

// The kind a Location setter or window.open gives the navigation it starts.
// NavigationStack reads it only with a provider, so without one the scope is
// one atomic load and touches no thread-local.
class NativeNavigationKindScope final {
 public:
  explicit NativeNavigationKindScope(const NativeNavigationKind kind) noexcept
      : active_(NativeRequestStackWalk::Enabled()) {
    if (active_) [[unlikely]] {
      previous_ = NativeRequestStackWalk::ExchangeNavigationKind(kind);
    }
  }
  ~NativeNavigationKindScope() {
    if (active_) [[unlikely]] {
      static_cast<void>(NativeRequestStackWalk::ExchangeNavigationKind(previous_));
    }
  }
  NativeNavigationKindScope(const NativeNavigationKindScope&) = delete;
  NativeNavigationKindScope& operator=(const NativeNavigationKindScope&) = delete;
  // The innermost scope's kind, or kOtherScript outside every scope.
  [[nodiscard]] static NativeNavigationKind Current() noexcept {
    return NativeRequestStackWalk::Enabled() ? NativeRequestStackWalk::CurrentNavigationKind()
                                             : NativeNavigationKind::kOtherScript;
  }

 private:
  NativeNavigationKind previous_ = NativeNavigationKind::kOtherScript;
  const bool active_;
};

// Around code that starts requests for another reason than script: the parser,
// or the loader for a request that names a style rule or a module's import.
// kNotKnown leaves the reason that is set. Without a provider it is one atomic
// load.
class NativeRequestStarterScope final {
 public:
  explicit NativeRequestStarterScope(const NativeRequestStarter starter) noexcept
      : active_(starter != NativeRequestStarter::kNotKnown && NativeRequestStackWalk::Enabled()) {
    if (active_) [[unlikely]] {
      previous_ = NativeRequestStackWalk::ExchangeStarter(starter);
    }
  }
  ~NativeRequestStarterScope() {
    if (active_) [[unlikely]] {
      static_cast<void>(NativeRequestStackWalk::ExchangeStarter(previous_));
    }
  }
  NativeRequestStarterScope(const NativeRequestStarterScope&) = delete;
  NativeRequestStarterScope& operator=(const NativeRequestStarterScope&) = delete;

 private:
  NativeRequestStarter previous_ = NativeRequestStarter::kNotKnown;
  const bool active_;
};

// Who asked for a load from what Blink's initiator information says of it.
[[nodiscard]] constexpr NativeRequestStarter NativeStarterOfInitiator(const bool imported_module,
                                                                      const bool style) noexcept {
  return imported_module ? NativeRequestStarter::kModuleImport
         : style         ? NativeRequestStarter::kStyle
                         : NativeRequestStarter::kNotKnown;
}

// Around the start of a request that was put off, with what RequestPutOff
// returned then: the first request that starts inside it was asked for there.
// Nothing for a request that never waited.
class NativeLaterRequestScope final {
 public:
  explicit NativeLaterRequestScope(const std::optional<std::uint64_t> asked) noexcept
      : active_(asked.has_value() && NativeRequestStackWalk::Enabled()) {
    if (active_) [[unlikely]] {
      previous_ = NativeRequestStackWalk::ExchangeAsyncTask(*asked);
      starter_ = NativeRequestStackWalk::ExchangeStarter(NativeRequestStarter::kNotKnown);
      put_off_ = NativeRequestStackWalk::ExchangePutOff(true);
    }
  }
  ~NativeLaterRequestScope() {
    if (active_) [[unlikely]] {
      static_cast<void>(NativeRequestStackWalk::ExchangePutOff(put_off_));
      static_cast<void>(NativeRequestStackWalk::ExchangeStarter(starter_));
      static_cast<void>(NativeRequestStackWalk::ExchangeAsyncTask(previous_));
    }
  }
  NativeLaterRequestScope(const NativeLaterRequestScope&) = delete;
  NativeLaterRequestScope& operator=(const NativeLaterRequestScope&) = delete;

 private:
  std::uint64_t previous_ = 0;
  NativeRequestStarter starter_ = NativeRequestStarter::kNotKnown;
  bool put_off_ = false;
  const bool active_;
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_REQUEST_STACK_H_
