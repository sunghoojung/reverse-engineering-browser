// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_PROBE_TRANSPORT_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_PROBE_TRANSPORT_H_

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <optional>
#include <span>
#include <string_view>
#include <vector>
#include "brave/components/reverse_engineering_browser/common/native_wasm_dispatch.h"

#include "base/files/file.h"
#include "base/memory/raw_ptr_exclusion.h"
#include "base/memory/shared_memory_mapping.h"
#include "base/memory/unsafe_shared_memory_region.h"
#include "base/no_destructor.h"
#include "base/synchronization/lock.h"
#include "base/thread_annotations.h"
#include "base/threading/thread_local.h"
#include "base/time/time.h"
#include "brave/components/reverse_engineering_browser/common/native_artifact_header.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_transport.mojom.h"
#include "brave/components/reverse_engineering_browser/renderer/native_probe_sink.h"
#include "mojo/public/cpp/bindings/associated_receiver.h"
#include "mojo/public/cpp/bindings/pending_associated_receiver.h"
#include "mojo/public/cpp/bindings/shared_remote.h"

namespace reb {

class NativeProbeQueue;

class NativeProbeTransport final : public mojom::NativeProbeClient {
 public:
  static NativeProbeTransport& Get();

  NativeProbeTransport(const NativeProbeTransport&) = delete;
  NativeProbeTransport& operator=(const NativeProbeTransport&) = delete;

  // Called once on the renderer main thread after Mojo is available.
  void Connect(mojo::PendingRemote<mojom::NativeProbeHost> pending_host);
  // Binds the client the browser requested on this process's IPC channel, so
  // configuration is ordered with that channel's navigation commits.
  void BindClient(mojo::PendingAssociatedReceiver<mojom::NativeProbeClient> receiver);

  // mojom::NativeProbeClient:
  void Configure(std::uint64_t session_id,
                 std::uint64_t category_mask,
                 std::uint64_t expires_at_monotonic_ns,
                 bool capture_canvas_images,
                 base::UnsafeSharedMemoryRegion queue_region,
                 std::uint64_t wasm_capture_epoch = 0,
                 const std::string& guest_adapter_json = {},
                 const std::vector<std::uint8_t>& js_dispatch_sites = {},
                 std::optional<mojo_base::BigBuffer> js_invocation_sites = {},
                 bool js_invocation_digests = false,
                 bool capture_request_content = false,
                 bool capture_browser_internal = false,
                 bool complete_recording = false) override;
  void SetWasmSampleBudget(const std::vector<std::uint8_t>& policy) override;
  void ResetWasmSampleBudgets() override;
  void UpdateJsInvocationSites(mojo_base::BigBuffer js_invocation_sites) override;
  void SetDebuggerWatchScope(mojom::NativeWatchScopePtr scope) override;
  void Disable() override;
  void NativeStackArtifactRefused(std::uint64_t creator_event_id) override;
  void ReleaseArtifactCredit(std::uint64_t bytes) override;
  void NativeSourceArtifactSettled(std::uint64_t creator_event_id, bool stored) override;
  void GrantRecordingRings(std::uint64_t session_id, std::vector<base::File> rings) override;
  void NativeGuestModuleStatus(std::uint64_t wasm_capture_epoch,
                               std::uint64_t module_token,
                               bool accepted) override;

  [[nodiscard]] static NativeProbeEmitStatus EmitStatus(const NativeProbeEvent& event,
                                                        std::uint64_t config_generation) noexcept;

 private:
  friend class base::NoDestructor<NativeProbeTransport>;

  NativeProbeTransport();
  ~NativeProbeTransport() override;

  [[nodiscard]] NativeProbeEmitStatus EmitEvent(const NativeProbeEvent& event,
                                                std::uint64_t config_generation) noexcept;
  static void InstallWasmHooks() noexcept;
  // The sink's NativeWasmTimer for the last counts of a configuration that can
  // hold some: `delay_ns` from now, or when the browser ends the capture before.
  static void WriteLastCountsAtTheEnd(std::uint64_t generation, std::uint64_t delay_ns) noexcept;
  // Asks the browser for more recording rings. Any thread; nothing waits.
  static void RequestRecordingRings(std::uint32_t count);
  static void CountExclusion(std::uint8_t exclusion_class,
                             std::uint64_t session_id,
                             std::uint64_t config_generation) noexcept;
  static bool EmitNativeGuest(const NativeGuestCapture& capture, std::uint64_t generation) noexcept;
  static bool EmitNativeGuestHost(const NativeProbeEvent& event, std::uint64_t generation) noexcept;
  static void EmitServiceWorkerAnswer(std::uint64_t session_id,
                                      std::uint32_t request_id,
                                      std::uint64_t frame_id,
                                      NativeServiceWorkerAnswer& answer) noexcept;
  static bool EmitRendererTarget(const NativeProbeEvent& child,
                                 std::string_view origin,
                                 std::string_view target,
                                 std::uint64_t generation) noexcept;
  static bool EmitWasmDispatch(const NativeWasmDispatchObservation& observation,
                               std::uint64_t generation) noexcept;
  static bool EmitWasmIndirect(const NativeWasmIndirectObservation& observation,
                               std::uint64_t generation) noexcept;
  static bool EmitWasmExecution(const NativeWasmExecutionObservation& observation,
                                std::uint64_t generation) noexcept;
  static bool EmitArtifact(NativeArtifactKind kind,
                           NativeArtifactCaptureOrigin capture_origin,
                           std::uint64_t creator_event_id,
                           std::uint64_t execution_context_id,
                           std::uint64_t frame_id,
                           std::string_view source_url,
                           std::span<const std::uint8_t> content,
                           const NativeRuntimeScript& script,
                           std::uint64_t credit_bytes) noexcept;
  bool EmitGeneratedArtifact(NativeArtifactKind kind,
                             NativeArtifactCaptureOrigin capture_origin,
                             std::uint64_t creator_event_id,
                             std::uint64_t execution_context_id,
                             std::uint64_t frame_id,
                             std::string_view source_url,
                             std::span<const std::uint8_t> content,
                             const NativeRuntimeScript& script,
                             std::uint64_t credit_bytes) noexcept;
  mojo::SharedRemote<mojom::NativeProbeHost>* HostForCurrentSequence();

  // A thread's Wasm records travel in batches of up to this many, one Mojo
  // message each: a hot loop that keeps every record would otherwise pay a
  // message, a hop to the IO thread and a browser task per record.
  static constexpr std::size_t kWasmRecordsPerMessage = 512;
  // How long a batch waits for the task that recorded it to end. A page can
  // compute in one task for minutes, and a process that is closed or killed
  // inside it would take the held records with it, without a gap.
  static constexpr base::TimeDelta kWasmRecordHold = base::Milliseconds(20);
  // One thread's Wasm records not yet sent, in sequence order. It goes when it
  // is full, when the task that recorded it ends, when the IO thread finds it
  // past its hold, before any other message of that thread, so the browser
  // still sees each thread's messages in the order they were made, and when
  // the thread exits. The thread and its IO deadline share it.
  struct WasmRecordBatch final {
    WasmRecordBatch();
    WasmRecordBatch(const WasmRecordBatch&) = delete;
    WasmRecordBatch& operator=(const WasmRecordBatch&) = delete;
    ~WasmRecordBatch();
    void Send();
    // The remote posts a message to its own sequence before it returns, so
    // sends under one lock reach the browser in the order they took it.
    void SendLocked() EXCLUSIVE_LOCKS_REQUIRED(lock);

    base::Lock lock;
    mojo::SharedRemote<mojom::NativeProbeHost> host GUARDED_BY(lock);
    std::uint64_t epoch GUARDED_BY(lock) = 0;
    // The queue whose stream numbered these records; it counts them as sent
    // by Mojo when they go (the mapping outlives the batch).
    // It points into shared memory, which PartitionAlloc does not own.
    RAW_PTR_EXCLUSION NativeProbeQueue* queue GUARDED_BY(lock) = nullptr;
    std::vector<mojom::NativeWasmRecordPtr> records GUARDED_BY(lock);
    // The IO thread has a deadline for this batch.
    bool deadline_posted GUARDED_BY(lock) = false;
    // This thread's task has a flush behind it. Only the thread reads it.
    bool flush_posted = false;
  };
  // A thread's share of its batch, which sends what is held as it exits.
  struct WasmRecordBatchOwner final {
    WasmRecordBatchOwner();
    WasmRecordBatchOwner(const WasmRecordBatchOwner&) = delete;
    WasmRecordBatchOwner& operator=(const WasmRecordBatchOwner&) = delete;
    ~WasmRecordBatchOwner();

    const std::shared_ptr<WasmRecordBatch> batch;
  };
  static void SendOverdueWasmRecords(const std::shared_ptr<WasmRecordBatch>& batch);
  void AppendWasmRecord(const mojo::SharedRemote<mojom::NativeProbeHost>& host,
                        std::uint64_t epoch,
                        mojom::NativeWasmRecordPtr record);
  void FlushWasmRecords();

  mojo::SharedRemote<mojom::NativeProbeHost> host_;
  base::ThreadLocalOwnedPointer<mojo::SharedRemote<mojom::NativeProbeHost>> thread_hosts_;
  base::ThreadLocalOwnedPointer<WasmRecordBatchOwner> wasm_batches_;
  mojo::AssociatedReceiver<mojom::NativeProbeClient> receiver_{this};
  // Mappings are retained for process lifetime so Disable cannot unmap a queue
  // after a worker has loaded its pointer but before that worker finishes its
  // non-blocking copy.
  std::vector<base::WritableSharedMemoryMapping> queue_mappings_;
  std::atomic<NativeProbeQueue*> queue_{nullptr};
  std::atomic<std::uint64_t> wasm_capture_epoch_{0};
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_PROBE_TRANSPORT_H_
