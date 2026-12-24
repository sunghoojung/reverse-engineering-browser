// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_PROBE_HOST_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_PROBE_HOST_H_

#include <algorithm>
#include <array>
#include <cstdint>
#include <functional>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <unordered_map>
#include <vector>

#include "brave/components/reverse_engineering_browser/common/native_capture_stream_end.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"
#include "brave/components/reverse_engineering_browser/common/native_wasm_sample_budget.h"

#include "base/containers/span.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/raw_ref.h"
#include "base/memory/shared_memory_mapping.h"
#include "base/memory/unsafe_shared_memory_region.h"
#include "base/memory/weak_ptr.h"
#include "brave/components/reverse_engineering_browser/browser/native_artifact_capture_sink.h"
#include "brave/components/reverse_engineering_browser/common/native_network_scope.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_transport.mojom.h"
#include "mojo/public/cpp/base/big_buffer.h"
#include "mojo/public/cpp/bindings/associated_remote.h"
#include "mojo/public/cpp/bindings/pending_associated_remote.h"
#include "mojo/public/cpp/bindings/pending_receiver.h"
#include "mojo/public/cpp/bindings/receiver.h"

namespace reb {

class NativeProbeQueue;
class NativeProbeSession;

class NativeProbeHost final : public mojom::NativeProbeHost {
 public:
  NativeProbeHost(NativeProbeSession& session, int renderer_process_id);
  NativeProbeHost(const NativeProbeHost&) = delete;
  NativeProbeHost& operator=(const NativeProbeHost&) = delete;
  ~NativeProbeHost() override;

  // Takes over the host of a renderer whose process ended. What that renderer
  // queued is published now. Messages it sent first can still be in its pipe,
  // so the host handles them too and goes once the pipe closes.
  static void FinishAfterExit(std::unique_ptr<NativeProbeHost> host);
  // Tells the recorder that this renderer is done, and whether it ever got a
  // page. Said once, when the process or the session ends.
  void ReleaseRecordingRings();

  // The client the session requested on this renderer's IPC channel at
  // launch. Configures the renderer at once while a session is active.
  void BindClient(mojo::PendingAssociatedRemote<mojom::NativeProbeClient> client);
  // The renderer's own connection, which it opens once it runs.
  void BindReceiver(mojo::PendingReceiver<mojom::NativeProbeHost> receiver);

  // mojom::NativeProbeHost:
  void EventsAvailable() override;
  void AwaitStreamEnd(AwaitStreamEndCallback callback) override;
  // Each record in order, through the one-record entry below that matches it.
  void CaptureWasmRecords(std::uint64_t capture_epoch,
                          std::vector<mojom::NativeWasmRecordPtr> records) override;
  void CaptureNativeGuest(std::uint64_t capture_epoch,
                          const std::vector<std::uint8_t>& invocation_record,
                          const std::vector<std::uint8_t>& dispatch_record,
                          std::uint64_t execution_context_id,
                          std::uint64_t document_token_high,
                          std::uint64_t document_token_low,
                          const std::string& source_url,
                          const std::string& adapter_json,
                          mojo_base::BigBuffer wasm_module,
                          mojo_base::BigBuffer bytecode,
                          std::uint64_t credit_bytes) override;
  void CaptureNativeGuestHost(std::uint64_t capture_epoch,
                              const std::vector<std::uint8_t>& event_record) override;
  void CaptureRendererTarget(const std::vector<std::uint8_t>& event_record,
                             const std::string& origin,
                             const std::string& target) override;
  void CaptureServiceWorkerAnswer(std::uint64_t session_id,
                                  std::uint32_t request_id,
                                  std::uint64_t frame_id,
                                  mojom::NativeServiceWorkerAnswerPtr answer) override;
  void RequestRecordingRings(std::uint32_t count) override;
  void CaptureGeneratedArtifact(std::uint16_t kind,
                                std::uint16_t capture_origin,
                                std::uint64_t creator_event_id,
                                std::uint64_t execution_context_id,
                                std::uint64_t frame_id,
                                const std::string& source_url,
                                mojo_base::BigBuffer content,
                                std::uint64_t allocating_script_id,
                                bool allocating_script_is_eval,
                                mojo_base::BigBuffer allocating_script_source,
                                std::uint64_t allocating_script_session_id,
                                std::uint64_t credit_bytes) override;

  // One record of a CaptureWasmRecords batch.
  void CaptureWasmDispatch(std::uint64_t capture_epoch,
                           std::uint64_t session_id,
                           std::uint64_t sequence_number,
                           std::uint64_t monotonic_time_ns,
                           std::uint32_t process_id,
                           std::uint32_t thread_id,
                           std::uint64_t frame_id,
                           std::uint64_t execution_context_id,
                           std::uint64_t document_token_high,
                           std::uint64_t document_token_low,
                           std::uint32_t function_index,
                           std::uint32_t module_byte_offset,
                           std::uint32_t selector,
                           std::uint32_t table_count,
                           bool caller_observed,
                           std::uint8_t caller_kind,
                           std::uint32_t caller_function_index,
                           std::uint32_t sample_index,
                           std::uint8_t js_invocation_state,
                           std::uint32_t js_invocation_id,
                           const std::string& source_url,
                           std::uint64_t module_token,
                           mojo_base::BigBuffer content,
                           std::uint64_t credit_bytes);
  void CaptureWasmIndirect(std::uint64_t capture_epoch,
                           std::uint64_t session_id,
                           std::uint64_t sequence_number,
                           std::uint64_t monotonic_time_ns,
                           std::uint32_t process_id,
                           std::uint32_t thread_id,
                           std::uint64_t frame_id,
                           std::uint64_t execution_context_id,
                           std::uint64_t document_token_high,
                           std::uint64_t document_token_low,
                           std::uint32_t function_index,
                           std::uint32_t module_byte_offset,
                           std::uint32_t table_index,
                           std::uint32_t slot,
                           std::uint32_t callee_function_index,
                           std::uint32_t resolution,
                           std::uint32_t sample_index,
                           std::uint8_t js_invocation_state,
                           std::uint32_t js_invocation_id,
                           const std::string& source_url,
                           std::uint64_t module_token,
                           mojo_base::BigBuffer content,
                           std::uint64_t credit_bytes);
  void CaptureWasmExecution(std::uint64_t capture_epoch,
                            std::uint64_t session_id,
                            std::uint64_t sequence_number,
                            std::uint64_t monotonic_time_ns,
                            std::uint32_t process_id,
                            std::uint32_t thread_id,
                            std::uint64_t frame_id,
                            std::uint64_t execution_context_id,
                            std::uint64_t document_token_high,
                            std::uint64_t document_token_low,
                            std::uint32_t invocation_id,
                            std::uint32_t function_index,
                            std::uint32_t module_byte_offset,
                            std::uint32_t related_sample_index,
                            std::uint8_t kind,
                            std::uint8_t reason,
                            std::uint8_t bounds,
                            std::uint8_t known,
                            std::uint8_t related_stream,
                            std::uint8_t js_invocation_state,
                            std::uint32_t js_invocation_id,
                            const std::string& source_url,
                            std::uint64_t module_token,
                            mojo_base::BigBuffer content,
                            std::uint64_t credit_bytes);

  void Configure(std::uint64_t session_id,
                 std::uint64_t category_mask,
                 std::uint64_t expires_at_monotonic_ns,
                 bool capture_canvas_images,
                 bool capture_request_content);
  // Ends this renderer's record stream: closes its queue so no later push
  // claims a slot, publishes everything claimed before that, accounts for what
  // was lost, and writes one capture_stream_end record
  // (protocol/native-stream-end-v1.md) naming `reason`, or a process exit when
  // the renderer already exited. Does nothing for a host that has no queue.
  void Disable(NativeStreamEndReason reason = NativeStreamEndReason::kCleanStop);
  // For a stream that is about to end while its renderer runs: a stop by hand,
  // or a process that is not needed any more. Tells the renderer once to write
  // what it still holds, keeps the queue drained, and is true until everything
  // is there. Then it closes the queue, so nothing is held anew. Nothing here
  // waits.
  [[nodiscard]] bool AwaitsLastCounts();
  // Zeros this renderer's window counts and asks the renderer to start a new
  // sample window. The queue, capture epoch and module bindings stay.
  void ResetWasmSampleBudgets();
  // A revision of the session's invocation site records, for a configured
  // renderer; one configured later receives it in Configure.
  void UpdateJsInvocationSites(base::span<const std::uint8_t> records);
  // Sends the session's kept debugger watch scope, or its absence.
  void SendDebuggerWatchScope();

 private:
  // Whether something goes with this renderer's process if it ends now
  // (NativeProbeQueue::Held).
  [[nodiscard]] bool HoldsLastCounts() const;
  // Answers the renderer's open AwaitStreamEnd, if it has one.
  void AnswerStreamEnd(bool write_counts);
  void Drain();
  // The next published record, or false once the queue is empty. While the
  // stream is closing it also steps over a slot whose producer never
  // published it, once the producer has had a bounded number of yields to do
  // so, and counts the slot.
  [[nodiscard]] bool PopNext(NativeProbeEvent& event);
  [[nodiscard]] bool PopFromQueue(NativeProbeEvent& event);
  // Reads the words a page process wrote that the stream end record is made
  // from, and keeps the browser's own record of what they said: the lowest
  // first number and the highest next number it has seen. A page that lowers
  // them later hides only what it issued since the last reading.
  void ReadQueueClaims();
  // Whether a popped record names this renderer's own process. A record that
  // names another one is refused and counted: a page cannot fill a hole in
  // the stream of any other process, the browser's included.
  [[nodiscard]] bool IsOwnRecord(const NativeProbeEvent& event);
  // What a gap that the browser puts into this stream repeats: the last record
  // the stream retained, or a place in the browser's own sequence when it has
  // none.
  [[nodiscard]] NativeProbeEvent GapReference();
  // One drop gap for `weight` records.
  void EmitQueueDropGap(std::uint64_t weight);
  // After the closing drain: one named gap for each kind of thing the renderer
  // still held, which went with it.
  void NameHeldCounts();
  // Reports the records that fell between this stream's previous span and its
  // new one (the producer's takes the closed queue refused), then lets the old
  // mapping go. See ReconfiguredAway.
  void ReportClosedTakes(bool final);
  void NoteNumberReceived(const NativeProbeEvent& event);
  void NoteMojoNumbersReceived(std::uint64_t capture_epoch, std::uint64_t count);
  // A record this host popped and left out on purpose; it is the stream's
  // refusal, not a loss the renderer caused.
  void CountExcluded(const NativeProbeEvent& event);
  // Reports the queue's drops, and its unpublished slots, that no gap has
  // carried yet. Runs after every pass, including one that popped nothing:
  // drops are counted by producers that wake no one.
  void ReportQueueDrops();
  // Closes the queue and publishes what it held. Idempotent.
  void CloseStream();
  void EmitStreamEnd(NativeStreamEndReason reason);
  // This host's one process, by the pid it had: a process that ended has none
  // to compare with the records it sent.
  [[nodiscard]] std::uint32_t RendererOsPid();
  // The process whose stream this host's records are: the renderer's pid, or
  // the pid its first record carried when the pid was never known. The end
  // record and every exclusion record name the stream by this one id.
  [[nodiscard]] std::uint32_t StreamProcessId();
  // WebUI bindings can be granted after the renderer bound.
  [[nodiscard]] bool IsBrowserInternal();
  // The document a physical Wasm record names.
  struct WasmRecordDocument final {
    std::uint32_t tab_id = 0;
    // Asked again once the record's module is stored.
    std::function<bool()> is_current;
  };
  // Nullopt unless the document is shown now. A closing page's frames go with
  // its process, so after the exit a document this host already took records
  // from still owns what its renderer sent first.
  [[nodiscard]] std::optional<WasmRecordDocument> FindWasmRecordDocument(
      std::uint64_t frame_id,
      std::uint64_t document_token_high,
      std::uint64_t document_token_low) const;
  // Asks the recorder for rings for this renderer and sends them. The
  // thread that configures a renderer waits for the recorder's answer, which
  // is bounded; a renderer without rings runs and says so in a gap.
  void SendRecordingRings(std::uint32_t main_rings, std::uint32_t worker_rings);
  // Tells the recorder, once, that this renderer exists, before its first ask
  // for rings: a renderer that never gets one is then still listed by the
  // recorder, and the browser's own count says so when the recorder cannot be
  // reached.
  void AnnounceRecordingProcess();
  // One gap in the browser's own events per renderer and per reason, so that the
  // evidence timeline names what the recording's list names.
  void NoteRecordingGap(std::string_view reason, bool& emitted);
  // A renderer's later asks for rings come no faster than the interval below;
  // asks that come sooner are joined and answered by one request, never
  // dropped.
  void RunPendingRecordingRequest();
  void ReportExclusions();
  [[nodiscard]] std::uint32_t FrameTab(const std::unordered_map<std::uint64_t, std::uint32_t>& live,
                                       std::uint64_t frame_id) const;
  [[nodiscard]] static bool IsWorkerRequestStart(const NativeProbeEvent& event);
  void ReportUnsharedDecisions();
  [[nodiscard]] bool IsExcludedRequestRecord(const NativeProbeEvent& event) const;
  void EmitWorkerRequest(NativeProbeEvent& event);
  // The renderer's end of a request its service worker answered completes the
  // copy the browser holds of that answer, or will hold.
  void NoteServiceWorkerEnd(const NativeProbeEvent& event);
  // Reports the browser verdict for module bytes sent with the guest dispatch
  // whose sequence number is module_token, if that configuration is current.
  void SendNativeStackArtifactRefused(std::uint64_t creator_event_id);
  void SendNativeSourceArtifactSettled(std::uint64_t creator_event_id, bool stored);
  // Sends ReleaseArtifactCredit(bytes) when run; null for 0 bytes.
  base::OnceClosure ArtifactCreditRelease(std::uint64_t bytes);
  void SendReleaseArtifactCredit(std::uint64_t bytes);
  void SendNativeGuestModuleStatus(std::uint64_t capture_epoch,
                                   std::uint64_t module_token,
                                   bool accepted);
  // Starts this host's next window once the current one is
  // kNativeWasmSampleWindowNs old.
  void AdvanceWasmWindow(std::uint64_t now);
  // A record's module: a private copy of the bytes it carried, the module an
  // earlier record of the same document bound to module_token, or unknown
  // for an empty record without a token. Nullopt refuses the record.
  [[nodiscard]] std::optional<NativeWasmModuleTransfer> ResolveWasmModule(
      std::uint64_t module_token,
      mojo_base::BigBuffer& content,
      std::uint64_t frame_id,
      std::uint64_t execution_context_id,
      std::uint64_t document_token_high,
      std::uint64_t document_token_low) const;
  // Lets this renderer's later records name the bytes this accepted record
  // carried by its sequence number.
  void BindWasmModule(std::uint64_t token,
                      const NativeWasmModuleTransfer& module,
                      std::uint64_t frame_id,
                      std::uint64_t execution_context_id,
                      std::uint64_t document_token_high,
                      std::uint64_t document_token_low,
                      std::uint32_t tab_id);

  const raw_ref<NativeProbeSession> session_;
  const int renderer_process_id_;
  mojo::AssociatedRemote<mojom::NativeProbeClient> client_;
  // The renderer's open AwaitStreamEnd, and whether it was told to write its
  // last counts. Mojo wants an answer or a closed pipe before a callback goes,
  // so this outlives the receiver below.
  AwaitStreamEndCallback stream_end_waiter_;
  bool last_counts_requested_ = false;
  mojo::Receiver<mojom::NativeProbeHost> receiver_{this};
  base::UnsafeSharedMemoryRegion queue_region_;
  base::WritableSharedMemoryMapping queue_mapping_;
  raw_ptr<NativeProbeQueue> queue_ = nullptr;
  std::uint64_t reported_dropped_events_ = 0;
  // A closed queue's mapping, kept after a reconfiguration until the renderer
  // binds the new queue: the producer's takes between the two spans have no
  // number, and only this queue's header counts them (ClosedTakes).
  base::WritableSharedMemoryMapping retired_mapping_;
  raw_ptr<NativeProbeQueue> retired_queue_ = nullptr;
  // The number the stream's next span starts at, the final number of the queue
  // this host closed last; it is written into the next queue's start hint.
  std::uint64_t next_span_start_ = 0;
  // The last record this queue's stream delivered, kept across drain passes.
  // A drop gap names it, so it sits in the same stream as the records it
  // follows and never takes a sequence number a record could hold
  // (protocol/README.md, "Capture queue drops").
  struct StreamAnchor final {
    bool valid = false;
    NativeProbeCategory category = NativeProbeCategory::kUnknown;
    std::uint64_t sequence_number = 0;
    std::uint64_t monotonic_time_ns = 0;
    std::uint32_t process_id = 0;
    std::uint32_t thread_id = 0;
  };
  StreamAnchor anchor_;
  // Slots a producer claimed and never published, skipped after the close.
  std::uint64_t unpublished_total_ = 0;
  // What this stream's end record is computed from (EmitStreamEnd): records
  // popped from the queue, records popped and then left out by this host's own
  // policy, and the lowest and highest number a record carried. All the
  // browser's own counts, so a page process cannot change them.
  std::uint64_t popped_records_ = 0;
  std::uint64_t mojo_received_ = 0;
  std::uint64_t excluded_records_ = 0;
  // Popped records that named another process (IsOwnRecord).
  std::uint64_t foreign_records_ = 0;
  std::uint64_t lowest_number_seen_ = 0;
  std::uint64_t highest_number_seen_ = 0;
  // The browser's own readings of the page's sequence words (ReadQueueClaims)
  // and the final number Close() returned.
  std::uint64_t first_sequence_seen_ = 0;
  std::uint64_t next_sequence_seen_ = 0;
  std::uint64_t closed_next_ = 0;
  // How many more slots a closed stream's drain may look at: the slots the
  // page claimed before the close, at most the queue's capacity, whatever the
  // page's own words say. Zero outside a closing drain.
  std::uint64_t closed_slots_left_ = 0;
  // The yields a closing drain has left for slots whose producers have not
  // published (kClosedDrainYieldBudget).
  std::uint32_t closed_yields_left_ = 0;
  // Set by CloseStream until Disable unmaps the queue.
  bool closing_ = false;
  std::array<std::uint64_t, kNativeRendererExclusionSlots> reported_exclusions_{};
  std::uint32_t renderer_os_pid_ = 0;
  // Set by FinishAfterExit and shared with records that outlive the host.
  const std::shared_ptr<bool> renderer_exited_ = std::make_shared<bool>(false);
  // Requests of extension workers and of service workers no page used; their
  // later renderer records are dropped too.
  std::array<std::uint64_t, 64> excluded_requests_{};
  std::size_t excluded_next_ = 0;
  std::uint64_t extension_requests_excluded_ = 0;
  std::uint64_t no_page_requests_excluded_ = 0;
  bool browser_internal_ = false;
  bool disabling_ = false;
  std::uint64_t wasm_capture_epoch_ = 0;
  // Records of each Wasm stream this renderer delivered in the host's current
  // window. The renderer paces itself; this bound only stops one that does
  // not. Host windows are not the renderer's, so one overlaps at most two of
  // them, and the limit is twice the renderer's budget. A session that keeps
  // every record has no window, and no limit here.
  static constexpr std::uint32_t kWasmBrowserWindowLimit = 2 * kNativeWasmDispatchSampleBudget;
  static_assert(kNativeWasmIndirectSampleBudget == kNativeWasmDispatchSampleBudget &&
                kNativeWasmExecutionBudget == kNativeWasmDispatchSampleBudget);
  std::uint64_t wasm_window_started_ns_ = 0;
  std::uint32_t wasm_capture_count_ = 0;
  std::uint32_t wasm_indirect_capture_count_ = 0;
  std::uint32_t wasm_execution_capture_count_ = 0;
  // The modules this renderer's accepted records carried, by token, so a later
  // record of the same document can name one. The newest
  // kWasmModuleBindingLimit stay; a renderer thread sends each module again
  // every window.
  struct WasmModuleBinding final {
    std::uint64_t frame_id = 0;
    std::uint64_t execution_context_id = 0;
    std::uint64_t document_token_high = 0;
    std::uint64_t document_token_low = 0;
    std::uint32_t tab_id = 0;
    std::size_t size = 0;
    std::array<std::uint8_t, 32> digest{};
  };
  static constexpr std::size_t kWasmModuleBindingLimit = 256;
  std::map<std::uint64_t, WasmModuleBinding> wasm_modules_;
  std::uint64_t guest_capture_count_ = 0;
  std::shared_ptr<const NativeWasmGuestAdapter> guest_adapter_;
  // One marker for host records naming another identity, whose sequence
  // slots are not this renderer's to fill. Every other refusal fills its own.
  bool guest_host_malformed_gap_emitted_ = false;
  // Recording rings the recorder granted this renderer, in total, and whether
  // any are held. A renderer's rings are released when its process ends.
  bool recording_rings_held_ = false;
  std::uint32_t recording_rings_total_ = 0;
  // The recorder was told of this renderer (the announce is made once, whether
  // or not the recorder answered).
  bool recording_announced_ = false;
  bool recording_gap_emitted_ = false;
  bool recording_limit_gap_emitted_ = false;
  // Rings a renderer asked for sooner than the interval allows, and whether a
  // task is waiting to ask for them.
  std::uint32_t recording_request_pending_ = 0;
  bool recording_request_scheduled_ = false;
  // Monotonic nanoseconds when this renderer last had a request sent to the
  // recorder, 0 before the first.
  std::int64_t last_recording_request_ns_ = 0;
  std::shared_ptr<const std::uint64_t> wasm_epoch_lifetime_;
  base::WeakPtrFactory<NativeProbeHost> weak_factory_{this};
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_PROBE_HOST_H_
