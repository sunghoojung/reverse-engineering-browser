// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_PROBE_SESSION_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_PROBE_SESSION_H_

#include <atomic>
#include <cstdint>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "base/memory/scoped_refptr.h"
#include "base/no_destructor.h"
#include "base/scoped_multi_source_observation.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "brave/components/reverse_engineering_browser/common/native_capture_stream_end.h"
#include "brave/components/reverse_engineering_browser/common/native_emit_admission.h"
#include "brave/components/reverse_engineering_browser/common/native_ending_wait.h"
#include "brave/components/reverse_engineering_browser/common/native_js_invocation.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_transport.mojom.h"
#include "brave/components/reverse_engineering_browser/common/native_wasm_sample_budget.h"
#include "content/public/browser/render_process_host_observer.h"

namespace content {
class RenderProcessHost;
}  // namespace content

namespace reb {

// How long after the deadline the browser still admits a record that happened
// before it. A queue holds 8192 records and the browser drains it in
// milliseconds, so this is far more than a backlog needs.
inline constexpr std::uint64_t kNativeExpiryBacklogGraceNs = 5'000'000'000;

class NativeProbeHost;

// Owns browser-process probe activation and fans one immutable session policy
// out to every connected renderer. The authenticated socket client starts the
// session. Without a complete valid policy every probe remains dormant.
class NativeProbeSession final : public content::RenderProcessHostObserver {
 public:
  static NativeProbeSession& Get();

  NativeProbeSession(const NativeProbeSession&) = delete;
  NativeProbeSession& operator=(const NativeProbeSession&) = delete;

  // Creates the host of an admitted renderer before its process starts. Its
  // configuration travels on the process's IPC channel, ahead of any
  // navigation commit, so a new process's first document is captured from
  // its first script. This relies on frames sharing the process channel,
  // which holds while MBI mode is off (the default).
  void RenderProcessWillLaunch(content::RenderProcessHost& process);
  // The renderer's own connection to the host its launch created.
  void BindHost(int renderer_process_id, mojo::PendingReceiver<mojom::NativeProbeHost> receiver);

  [[nodiscard]] bool StartSession(std::uint64_t session_id,
                                  std::uint64_t category_mask,
                                  std::uint64_t expires_at_monotonic_ns,
                                  bool capture_canvas_images,
                                  NativeProbeEmitter downstream,
                                  bool capture_request_content = false) noexcept;
  // Before a capture is stopped by hand: every page process that still holds
  // counts or reasons is asked for them, and this waits until each has queued
  // them, at most `timeout`. It polls, because it runs where the browser's main
  // thread may not block; the queues fill without it
  // (protocol/native-stream-end-v1.md, The last counts).
  void CollectLastCounts(base::TimeDelta timeout) noexcept;
  // Ends the session. `reason` goes into the end record of every page
  // process's stream the hosts close (protocol/native-stream-end-v1.md): a
  // browser that quits says so. The browser's own stream has one end record:
  // this writes it after every other record unless `write_browser_end` is
  // false, which the quit flush uses so the writer can write it last, when the
  // final drops are known.
  void StopSession(NativeStreamEndReason reason = NativeStreamEndReason::kCleanStop,
                   bool write_browser_end = true) noexcept;
  // The session's time is over: ends every stream with reason session_expired
  // (the broker waits for those records, which a session that ends by its
  // deadline otherwise never gets). Does nothing for a session that already
  // ended, or a later one. Run by the timer StartSession arms.
  void ExpireSession(std::uint64_t session_id) noexcept;
  // The browser stream's end record was written, or taken for the writer to
  // send: a stream ends once.
  [[nodiscard]] bool BrowserEndWritten() const noexcept {
    return browser_end_written_.load(std::memory_order_acquire);
  }

  [[nodiscard]] const std::string& guest_adapter_json() const noexcept {
    return guest_adapter_json_;
  }
  // Fixed 44-byte native JavaScript dispatch site records for this session;
  // empty unless a valid --reb-js-dispatch-sites file was supplied.
  [[nodiscard]] const std::vector<std::uint8_t>& js_dispatch_sites() const noexcept {
    return js_dispatch_sites_;
  }
  // Fixed 44-byte function-entry site records, one per slot; null unless a
  // valid --reb-js-invocation-sites file was supplied, and empty when that
  // file arms no function yet.
  [[nodiscard]] const std::optional<std::vector<std::uint8_t>>& js_invocation_sites()
      const noexcept {
    return js_invocation_sites_;
  }
  // --reb-js-invocation-digests: the session's sensitive opt-in for
  // settled-value digests. Only meaningful with invocation sites.
  [[nodiscard]] bool js_invocation_digests() const noexcept { return js_invocation_digests_; }
  // A revision of the session's --reb-js-invocation-sites file, parsed off
  // this sequence and then sent to every renderer. Every slot keeps its site
  // for the browser lifetime; a revision that renumbers one, or that cannot be
  // read or parsed, changes nothing and is the
  // `native_js_invocation_sites_revision_refused` gap.
  void UpdateJsInvocationSites(const std::string& json) noexcept;
  // samples_per_function is kNativeWasmDefaultSamplesPerFunction unless the
  // session sets it. Empty lists do not filter.
  [[nodiscard]] const NativeWasmSampleBudgetPolicy& wasm_sample_budget() const noexcept {
    return wasm_sample_budget_;
  }
  // Starts a new sample window in every renderer now, as each one does every
  // kNativeWasmSampleWindowNs. The profile, the session id, the capture
  // configuration and sample indexes stay.
  void ResetWasmSampleBudgets() noexcept;
  // The Console's kept debugger watch scope, sent to every renderer now and to
  // each one configured later; null clears it. The Console session owns it, so
  // a capture session ending leaves it for the next configuration.
  void SetDebuggerWatchScope(mojom::NativeWatchScopePtr scope);
  [[nodiscard]] const mojom::NativeWatchScopePtr& debugger_watch_scope() const noexcept {
    return debugger_watch_scope_;
  }
  [[nodiscard]] bool IsActive() const noexcept;
  [[nodiscard]] std::uint64_t session_id() const noexcept;
  [[nodiscard]] std::uint64_t category_mask() const noexcept;
  [[nodiscard]] std::uint64_t expires_at_monotonic_ns() const noexcept;
  // Whether a record that happened at `record_time_ns` is past the deadline,
  // judged at `now_ns`. A record is judged by when it happened, so a backlog
  // drained after the deadline keeps what was recorded before it. The time is
  // the renderer's claim, so arrival still ends admission once the backlog
  // grace has passed.
  [[nodiscard]] bool IsExpiredAt(std::uint64_t record_time_ns, std::uint64_t now_ns) const noexcept;
  [[nodiscard]] bool capture_canvas_images() const noexcept;
  [[nodiscard]] bool capture_request_content() const noexcept;
  // --reb-capture-browser-internal: admit WebUI renderers and record internal
  // schemes instead of counting them.
  [[nodiscard]] bool capture_browser_internal() const noexcept;
  // --reb-complete-recording in a session that also keeps request content.
  [[nodiscard]] bool complete_recording() const noexcept;
  // --reb-capture-extension-traffic: record extension worker traffic under its
  // extension id instead of counting it.
  [[nodiscard]] bool capture_extension_traffic() const noexcept;
  // One more browser-internal renderer process this session does not admit.
  void NoteWebUiRendererExcluded() noexcept;
  // One more request the proxy counts instead of recording. UI sequence.
  void NoteBrowserRequestExcluded(std::uint8_t exclusion_class) noexcept;
  // Cumulative count of one exclusion class; protocol/native-network-v3.md.
  void EmitExclusion(std::uint32_t excluded_process_id,
                     std::uint8_t exclusion_class,
                     std::uint64_t count) noexcept;
  // One named loss in the browser's own sequence: a gap record whose payload
  // is `reason`, a lowercase identifier.
  void EmitNamedGap(NativeProbeCategory category, std::string_view reason) noexcept;
  [[nodiscard]] std::uint64_t NextBrowserSequence() noexcept;
  void Emit(const NativeProbeEvent& event) const noexcept;
  // Events of `process_id`'s stream that Emit turned away (another session,
  // a category outside the mask, past expiry) since the last call. Each took a
  // sequence number and is in no store, so the stream's end record counts
  // them as refused; they are not drops of a queue.
  [[nodiscard]] std::uint64_t TakeRefusedEvents(std::uint32_t process_id) noexcept;

  // The browser's own stream: the numbers NextBrowserSequence issued, 1 to the
  // number before its end record's. A record that reaches the transport
  // without passing through Emit, and a record the transport's spill refused,
  // tell the session here, so the end record can say how many numbers were
  // not records that went out.
  void NoteBrowserRecordSent() const noexcept;
  void NoteBrowserRecordDropped() noexcept;
  // The browser stream's end record, taking the next number (it ends the
  // numbers before it). A stream ends once, so this is made once per session:
  // by StopSession, or by the quit's writer when StopSession left it to it.
  // burned_sequences is every number taken that no record and no refusal
  // explains, so it is 0 unless a path took a number it did not use.
  [[nodiscard]] NativeProbeEvent MakeBrowserStreamEnd(std::uint64_t session_id,
                                                      NativeStreamEndReason reason) noexcept;

  void AddHost(NativeProbeHost& host);
  void RemoveHost(NativeProbeHost& host);

 private:
  friend class base::NoDestructor<NativeProbeSession>;

  NativeProbeSession();
  ~NativeProbeSession() override;

  // content::RenderProcessHostObserver:
  // Of a process that the browser is about to end: a closed tab, a page left for
  // another site, a quit. The same for that one process, within
  // NativeEndingWait.
  void RenderProcessWillEnd(content::RenderProcessHost* process) override;
  void RenderProcessExited(content::RenderProcessHost* process,
                           const content::ChildProcessTerminationInfo& info) override;
  void RenderProcessHostDestroyed(content::RenderProcessHost* process) override;
  // Hands over the host of a process that ended; it goes once everything its
  // renderer sent was handled.
  void FinishHost(int renderer_process_id);

  static void EmitBrowserEvent(const NativeProbeEvent& event) noexcept;
  // Whether sites keeps the site of every slot this browser has sent.
  [[nodiscard]] bool KeepsJsInvocationSlots(
      const std::vector<NativeJsInvocationSite>& sites) const noexcept;
  void AdoptJsInvocationSlots(const std::vector<NativeJsInvocationSite>& sites) noexcept;
  // A parsed revision, applied only to the session that asked for it.
  void ApplyJsInvocationSites(std::uint64_t session_id,
                              std::optional<std::vector<NativeJsInvocationSite>> sites) noexcept;

  std::string guest_adapter_json_, guest_startup_adapter_json_;
  std::string js_dispatch_startup_sites_json_;
  std::vector<std::uint8_t> js_dispatch_sites_;
  // Every slot's site that this browser has sent a renderer. Renderers keep
  // their slots across sessions, so no later file may renumber one.
  std::vector<NativeJsInvocationSite> js_invocation_slots_;
  std::optional<std::vector<std::uint8_t>> js_invocation_sites_;
  // Parses revisions in order. A site list has no fixed size, so a long one
  // never blocks the browser sequence.
  scoped_refptr<base::SequencedTaskRunner> js_invocation_parser_;
  bool js_invocation_digests_ = false;
  NativeWasmSampleBudgetPolicy wasm_sample_budget_{};
  mojom::NativeWatchScopePtr debugger_watch_scope_;
  std::vector<raw_ptr<NativeProbeHost>> hosts_;
  std::atomic<NativeProbeEmitter> downstream_{nullptr};
  std::atomic<std::uint64_t> session_id_{0};
  std::atomic<std::uint64_t> category_mask_{0};
  std::atomic<std::uint64_t> expires_at_monotonic_ns_{0};
  std::atomic<bool> capture_canvas_images_{false};
  std::atomic<bool> capture_request_content_{false};
  std::atomic<bool> capture_browser_internal_{false};
  std::atomic<bool> complete_recording_{false};
  std::atomic<bool> capture_extension_traffic_{false};
  std::uint64_t webui_renderers_excluded_ = 0;
  std::map<std::uint8_t, std::uint64_t> browser_requests_excluded_;
  std::atomic<std::uint64_t> next_browser_sequence_{1};
  // The browser stream's end record was made; see MakeBrowserStreamEnd.
  std::atomic<bool> browser_end_written_{false};
  // The browser's records that went to the transport, and those the transport
  // then dropped; see MakeBrowserStreamEnd.
  mutable std::atomic<std::uint64_t> browser_sent_{0};
  std::atomic<std::uint64_t> browser_dropped_{0};
  // What Emit turned away, by stream, until that stream's end record reports it.
  mutable NativeRefusalLedger refused_;
  // Each admitted renderer's host, from its process launch until that process
  // exits. A relaunch of the same process host gets a new one.
  std::map<int, std::unique_ptr<NativeProbeHost>> launched_hosts_;
  NativeEndingWait ending_wait_;
  base::ScopedMultiSourceObservation<content::RenderProcessHost, content::RenderProcessHostObserver>
      observed_processes_{this};
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_PROBE_SESSION_H_
