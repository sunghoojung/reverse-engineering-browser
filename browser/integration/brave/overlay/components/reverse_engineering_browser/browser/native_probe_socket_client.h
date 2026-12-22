// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_PROBE_SOCKET_CLIENT_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_PROBE_SOCKET_CLIENT_H_

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

#include "base/memory/scoped_refptr.h"
#include "base/no_destructor.h"
#include "base/synchronization/lock.h"
#include "base/synchronization/waitable_event.h"
#include "base/thread_annotations.h"
#include "base/threading/thread.h"
#include "base/time/time.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_queue.h"

namespace base {
class SequencedTaskRunner;
}

namespace reb {

class NativeProbeSocketClient final {
 public:
  static NativeProbeSocketClient& Get();

  NativeProbeSocketClient(const NativeProbeSocketClient&) = delete;
  NativeProbeSocketClient& operator=(const NativeProbeSocketClient&) = delete;

  // Does nothing and returns false when no broker switches are present. A
  // partial or invalid configuration also returns false and leaves probes off.
  [[nodiscard]] bool StartFromCommandLine();

  // Ends the capture at a clean browser quit, from the browser sequence
  // (patches/0025-flush-native-capture-at-quit.patch calls it from the quit
  // path). It stops the session, which drains every page process's queue and
  // writes each stream's end record, has the writer send the ring and the
  // spill and then the browser stream's own end record, waits for the
  // artifact channel to drain, and closes the connection. Each wait is bounded
  // by `timeout` in all, and none is on a page's path: pages never call this
  // and nothing here waits on a message the calling thread must handle. What
  // could not be sent is counted and written to stderr as REB_TRANSPORT_LOSS;
  // a complete flush writes one REB_TRANSPORT_FLUSH line instead. Does nothing
  // when the capture is not connected, so a second call or a call after the
  // broker was lost is harmless.
  void FlushAtQuit(base::TimeDelta timeout = base::Milliseconds(3000));

  // Tests lower the spill's bound to reach it, restore the bound it returns,
  // and read how many chunks the spill holds.
  [[nodiscard]] std::size_t SetSpillChunkLimitForTesting(std::size_t chunks);
  [[nodiscard]] std::size_t SpillChunkCountForTesting();
  // Where a test holds the writer thread: before its next pass, right after a
  // pass took the spill out, or right after it popped a batch of the ring, in
  // each case before anything is sent. A test fills the ring and the spill
  // while the writer waits at the first, ends the connection or asks the quit
  // for its count at the others, so each moment it reasons about is one it
  // chose and not one the scheduler happened to give.
  enum class WriterHoldPoint : int {
    kNone = 0,
    kBeforePass = 1,
    kAfterSpillTaken = 2,
    kAfterBatchTaken = 3
  };
  void HoldWriterForTesting(WriterHoldPoint point);
  // The point the writer is waiting at now, kNone if it is not waiting.
  [[nodiscard]] WriterHoldPoint WriterWaitingForTesting() const;

 private:
  friend class base::NoDestructor<NativeProbeSocketClient>;

  // Each chunk is its own mapping of ten 16 KiB pages, unmapped as soon as
  // the writer has sent it, so a burst's memory goes back to the system when
  // the burst ends instead of staying with the allocator. It holds 511
  // records and their count, sent in one write.
  static constexpr std::size_t kSpillChunkBytes = 160 * 1024;
  static constexpr std::size_t kSpillChunkRecords =
      (kSpillChunkBytes - sizeof(std::size_t)) / sizeof(NativeProbeEvent);
  // The spill holds what the broker has not taken yet, up to this many
  // chunks (1 GiB of mapped pages, about 3.3 million records). A broker that
  // stalls cannot take the browser's memory with it: past the bound a record
  // is counted in spill_dropped_ and reported as a transport gap.
  static constexpr std::size_t kSpillChunkLimit = (std::size_t{1} << 30) / kSpillChunkBytes;
  struct SpillChunk final {
    std::size_t size = 0;
    std::array<NativeProbeEvent, kSpillChunkRecords> records;
  };
  static_assert(sizeof(SpillChunk) <= kSpillChunkBytes);
  struct SpillChunkUnmapper final {
    void operator()(SpillChunk* chunk) const noexcept;
  };
  using SpillChunkPointer = std::unique_ptr<SpillChunk, SpillChunkUnmapper>;
  using Spill = std::vector<SpillChunkPointer>;

  NativeProbeSocketClient();
  ~NativeProbeSocketClient();

  // What a transport that ended did not deliver, by where it was held. Every
  // field counts records by their drop weight, so a lost gap record counts the
  // drops it stood for.
  struct TransportLoss final {
    // Still in the ring when the transport ended.
    std::uint64_t ring = 0;
    // Still in the spill.
    std::uint64_t spill = 0;
    // In the batch the writer was sending when the connection failed, past the
    // last whole record the socket took.
    std::uint64_t in_flight = 0;
    // Offered after the connection ended: the final drains of a stopping
    // session, and anything a thread emitted late.
    std::uint64_t after_close = 0;
    // Refused by the spill and not yet reported to the broker as a gap.
    std::uint64_t unreported_drops = 0;
    // Artifact transfers still queued or being sent when the quit gave up on
    // them. Not part of total(): a transfer is not an event record.
    std::uint64_t artifacts = 0;
    // Records the writer's socket took whole, its gap records among them.
    // Unknown while the writer may still be running.
    std::optional<std::uint64_t> sent;
    // Refused by the spill and already told to the broker, and the gap records
    // that told it. Not part of total(). Every record offered is accounted as
    // sent - gap_records + reported_drops + total().
    std::uint64_t reported_drops = 0;
    std::uint64_t gap_records = 0;
    [[nodiscard]] std::uint64_t total() const noexcept {
      return ring + spill + in_flight + after_close + unreported_drops;
    }
  };

  static void Emit(const NativeProbeEvent& event) noexcept;
  static void ArtifactChannelLost() noexcept;
  void Enqueue(const NativeProbeEvent& event) noexcept;
  void CountLostAfterClose(const NativeProbeEvent& event) noexcept;
  // The unsent counts. With the writer stopped it takes everything: it closes
  // the ring and the spill so nothing more is accepted, and pops the ring.
  // With the writer possibly running it only reads sizes.
  [[nodiscard]] TransportLoss CollectUnsent(bool writer_stopped);
  // One line on stderr, which the launcher reads from the browser log, and the
  // log. `reason` is a lowercase identifier.
  void ReportTransportLoss(std::string_view reason, const TransportLoss& loss) const;
  // Writer thread: what is left after a flush was requested.
  void FinishFlush();
  [[nodiscard]] bool SendStreamEnd();
  [[nodiscard]] bool RingAndSpillEmpty();
  [[nodiscard]] bool ReportSpillDrops();
  void NoteUnsent(base::span<const NativeProbeEvent> records) noexcept;
  void SpillRecord(const NativeProbeEvent& event) noexcept;
  // Null when the system has no pages to give.
  [[nodiscard]] static SpillChunkPointer MapSpillChunk() noexcept;
  [[nodiscard]] NativeProbeEvent MakeTransportGap(std::uint64_t dropped) const noexcept;
  void Run();
  [[nodiscard]] bool SendQueued();
  void WaitWhileHeldForTesting(WriterHoldPoint point);
  [[nodiscard]] bool SendRing(std::uint64_t fence);
  void PollWasmBudgetReset();
  void PollJsInvocationSites();
  void HandleDisconnect();

  // The fast path. Records are copied here without a lock or an allocation
  // while the writer keeps up with the browser's forwarding.
  NativeProbeQueue queue_;
  // A burst that outruns the broker waits here once queue_ is full, so a page
  // that floods the renderer rings keeps every record the browser could
  // forward. Chunks are mapped only while a burst outruns the writer and
  // unmapped once it has sent them. A record the system has no pages for is
  // counted in spill_dropped_ and reported as a transport gap.
  base::Lock spill_lock_;
  Spill spill_ GUARDED_BY(spill_lock_);
  // Chunks alive in spill_ and in the batch the writer is sending; the memory
  // bound applies to both.
  std::size_t spill_chunks_ GUARDED_BY(spill_lock_) = 0;
  // Tests lower it to reach the refusal path.
  std::size_t spill_chunk_limit_ GUARDED_BY(spill_lock_) = kSpillChunkLimit;
  std::uint64_t spill_dropped_ GUARDED_BY(spill_lock_) = 0;
  // Set when the transport has ended and CollectUnsent took the spill: a
  // record that arrives after it is counted in lost_after_close_ instead of
  // waiting for a writer that is gone.
  bool spill_closed_ GUARDED_BY(spill_lock_) = false;
  // Set by every record that spills and cleared by the writer only after it
  // has sent everything spilled. While it is set, every record spills, so a
  // thread's later record never overtakes its spilled one through queue_.
  std::atomic<bool> spilling_{false};
  base::WaitableEvent wakeup_{base::WaitableEvent::ResetPolicy::AUTOMATIC,
                              base::WaitableEvent::InitialState::NOT_SIGNALED};
  base::Thread writer_thread_{"REB broker writer"};
  scoped_refptr<base::SequencedTaskRunner> browser_task_runner_;
  std::atomic<bool> connected_{false};
  // Records offered after the connection ended, by weight. See TransportLoss.
  std::atomic<std::uint64_t> lost_after_close_{0};
  // Written by the writer before it posts HandleDisconnect() or finishes a
  // flush, and read after that post or after writer_finished_: records of the batch
  // the connection failed on, and the drops already sent as a gap.
  std::uint64_t unsent_in_flight_ = 0;
  // Records the writer has taken out of the ring or the spill and the socket
  // has not accepted whole yet. While the writer may still be running, a quit
  // that gives up counts these as unsent. They are raised before the ring
  // slots or the spill are taken (SendRing, SendQueued), so a record is always
  // in the ring, the spill or here: the count can read a batch twice, or one
  // the socket already took, and never too few.
  std::atomic<std::uint64_t> writer_holds_{0};
  std::atomic<WriterHoldPoint> hold_point_for_testing_{WriterHoldPoint::kNone};
  std::atomic<WriterHoldPoint> waiting_point_for_testing_{WriterHoldPoint::kNone};
  std::atomic<std::uint64_t> reported_spill_dropped_{0};
  // The gap records that carried those drops. Guarded by spill_lock_.
  std::uint64_t gap_records_ = 0;
  // Records the writer wrote to the broker, the browser stream's own count.
  std::uint64_t sent_records_ = 0;
  std::atomic<bool> flush_requested_{false};
  std::atomic<bool> flush_started_{false};
  // Set by the writer when it returns, whichever way it ends.
  std::atomic<bool> writer_finished_{false};
  std::atomic<bool> flush_succeeded_{false};
  // Written on the starting sequence before the writer starts. Only the
  // writer reads it until it posts HandleDisconnect() and returns, so the
  // descriptor is closed only after the writer has stopped using it.
  int socket_descriptor_ = -1;
  // Written before the writer starts. Only the writer reads and advances it.
  // Empty means this launch has no reset file.
  std::string wasm_budget_reset_file_;
  std::uint64_t applied_wasm_budget_reset_ = 0;
  // Written before the writer starts. Only the writer reads and advances
  // them. An empty generation file means the startup sites stay for the
  // session.
  std::string js_invocation_sites_file_;
  std::string js_invocation_generation_file_;
  std::uint64_t applied_js_invocation_generation_ = 0;
  std::uint64_t session_id_ = 0;
  // Category of the most recent record the spill refused. Every queued record
  // passed the session's category filter, so a gap that names it is admitted.
  std::atomic<NativeProbeCategory> last_dropped_category_{NativeProbeCategory::kUnknown};
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_PROBE_SOCKET_CLIENT_H_
