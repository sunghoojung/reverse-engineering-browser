// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/renderer/native_recording_sink.h"

#include <array>
#include <atomic>
#include <bit>
#include <memory>
#include <type_traits>
#include <utility>

#include "base/files/memory_mapped_file.h"
#include "base/memory/raw_ptr.h"
#include "base/process/process_handle.h"
#include "base/threading/platform_thread.h"
#include "brave/components/reverse_engineering_browser/common/native_os_process_id.h"
#include "brave/components/reverse_engineering_browser/common/native_recording_ring.h"
#include "brave/components/reverse_engineering_browser/renderer/native_probe_sink.h"
#include "v8/include/v8-native-recording.h"

namespace reb {

namespace recording_internal {
// The ring pool is a fixed array of published pointers, so a thread that
// claims a ring takes no lock and a thread that starts while the main thread
// maps new rings never waits for it.
constexpr std::size_t kMaxRings = 1024;
// A thread that takes a ring while this few remain free asks for more.
constexpr std::uint32_t kLowWaterRings = 4;
constexpr std::uint32_t kRefillRings = 8;
}  // namespace recording_internal

namespace {

using recording::GaveUpReason;
using recording::RingProducer;
using recording::RingView;
using recording::WaitPolicy;

// A ring file mapped into this process. Never freed: a ring outlives the
// thread that claimed it, because the recorder drains it after the thread is
// gone, and the mapping ends with the process.
struct MappedRing final {
  base::MemoryMappedFile mapping;
  RingView view;
};

bool KeepWaiting() noexcept {
  // The one check that lets a page wait (NativeProbeSink::IsCompleteRecording).
  return NativeProbeSink::Get().IsCompleteRecording();
}

static_assert(sizeof(NativeProbeEvent) == 320 && std::is_trivially_copyable_v<NativeProbeEvent>,
              "an event record is the 40 words of one 320-byte native event");
constexpr std::size_t kEventWords = sizeof(NativeProbeEvent) / sizeof(std::uint64_t);
// The reason of a stream_end record written when the isolate goes away
// (protocol/native-recording-stream-v1.md). Reason 2, the session ended, is the
// recorder's to say: it stops the rings, the page's threads do not know.
constexpr std::uint64_t kIsolateGone = 1;

}  // namespace

// One thread's stream: the sink V8 writes through, over the ring the thread
// claimed. V8 calls it on the isolate's thread only.
class NativeRecordingStream final : public v8::NativeRecordingSink {
 public:
  NativeRecordingStream(v8::Isolate* isolate, MappedRing* ring) : isolate_(isolate), ring_(ring) {
    WaitPolicy policy;
    policy.keep_waiting = &KeepWaiting;
    producer_.Start(ring->view, policy);
  }

  // v8::NativeRecordingSink:
  std::atomic<std::uint64_t>* finished_words() override { return producer_.finished_words(); }
  v8::NativeRecordingWords MoreWords(const std::uint64_t word) override {
    const recording::RingWords run = producer_.MoreWords(word);
    return {run.begin, run.end};
  }

  [[nodiscard]] bool Install() {
    installed_ = v8::SetNativeRecordingSink(isolate_, this);
    if (!installed_ && producer_.gave_up() == GaveUpReason::kNone) {
      // V8 refused the sink (nothing recorded, or the beginning was lost
      // already): the stream will not exist, and the recorder should say so.
      producer_.Abandon();
    }
    return installed_;
  }

  void SetKind(const NativeRecordingThreadKind kind) noexcept {
    ring_->view.header().thread_kind.store(static_cast<std::uint32_t>(kind),
                                           std::memory_order_relaxed);
  }

  void AppendEvent(const NativeProbeEvent& event) noexcept {
    if (!installed_ || !v8::IsNativeRecording(isolate_)) {
      return;
    }
    const auto words = std::bit_cast<std::array<std::uint64_t, kEventWords>>(event);
    v8::AppendNativeRecord(isolate_, v8::NativeRecordKind::kEvent, 0, words.data(), kEventWords);
  }

  // Ends the stream before this object goes away. A stream that still has room
  // gets its own end record, reason 1 (the isolate is gone); V8 fills in the
  // index of the record's header. Null then detaches the sink, and what V8
  // discarded since the stream ended or gave up goes into the ring header for
  // the recorder to report.
  void End() {
    if (installed_ && v8::IsNativeRecording(isolate_)) {
      const std::uint64_t own_index = 0;
      v8::AppendNativeRecord(isolate_, v8::NativeRecordKind::kStreamEnd, kIsolateGone, &own_index,
                             1);
    }
    v8::SetNativeRecordingSink(isolate_, nullptr);
    producer_.SetDiscarded(v8::GetNativeRecordingLostWords(isolate_));
    producer_.MarkEnded();
  }

  [[nodiscard]] v8::Isolate* isolate() const noexcept { return isolate_; }
  [[nodiscard]] bool installed() const noexcept { return installed_; }

 private:
  const raw_ptr<v8::Isolate> isolate_;
  const raw_ptr<MappedRing> ring_;
  RingProducer producer_;
  bool installed_ = false;
};

// Everything a process shares about its rings. Constructed on first use and
// never destroyed, so a thread that outlives the main thread's teardown can
// still end its stream.
class NativeRecordingState final {
 public:
  // Made when a ring first arrives or an isolate first asks, and only in a
  // process that records: the state holds a pool of a thousand pointers that a
  // renderer which never records has no use for. A caller that only reports
  // what exists uses `Existing`.
  static NativeRecordingState& Get() {
    static NativeRecordingState* const state = [] {
      auto* const made = new NativeRecordingState();
      existing_.store(made, std::memory_order_release);
      return made;
    }();
    return *state;
  }
  static NativeRecordingState* Existing() noexcept {
    return existing_.load(std::memory_order_acquire);
  }

  void AddRings(const std::uint64_t session_id, std::vector<base::File> files) {
    for (base::File& file : files) {
      auto ring = std::make_unique<MappedRing>();
      if (!file.IsValid() ||
          !ring->mapping.Initialize(std::move(file), base::MemoryMappedFile::READ_WRITE) ||
          !ring->view.Attach(ring->mapping.data(), ring->mapping.length()) ||
          ring->view.header().session_id != session_id) {
        refused_rings_.fetch_add(1, std::memory_order_relaxed);
        continue;
      }
      const std::size_t slot = ring_count_.load(std::memory_order_relaxed);
      if (slot >= recording_internal::kMaxRings) {
        refused_rings_.fetch_add(1, std::memory_order_relaxed);
        continue;
      }
      rings_[slot].store(ring.release(), std::memory_order_release);
      ring_count_.store(slot + 1, std::memory_order_release);
    }
    refill_requested_.store(false, std::memory_order_release);
    AttachPendingMainIsolate();
  }

  void SetRingRequester(const NativeRecording::RingRequester requester) noexcept {
    requester_.store(requester, std::memory_order_release);
  }

  void AttachIsolate(v8::Isolate* isolate, const NativeRecordingThreadKind kind) {
    if (!v8::IsNativeRecordingEnabled()) {
      return;
    }
    if (stream_ != nullptr) {
      // The same isolate again is nothing. Another isolate on a thread that has
      // a stream has none of its own: one stream is one isolate, and the second
      // one's records have no place. Counted, so the recording says a thread ran
      // script it holds no stream for.
      if (stream_->isolate() != isolate) {
        NoteUnserved();
      }
      return;
    }
    if (kind == NativeRecordingThreadKind::kMain) {
      if (main_isolate_ != nullptr && main_isolate_ != isolate) {
        // A second main isolate before the first got its ring replaces it.
        NoteUnserved();
      }
      // The main isolate exists before the browser's first message reaches
      // this process, so it waits for its ring. Page script cannot run before
      // that message: it is dispatched before any navigation commit.
      main_isolate_ = isolate;
      main_thread_ = true;
      AttachPendingMainIsolate();
      return;
    }
    Attach(isolate, kind);
  }

  void NoteThreadKind(const NativeRecordingThreadKind kind) noexcept {
    if (stream_ != nullptr) {
      stream_->SetKind(kind);
    }
  }

  void DetachIsolate(v8::Isolate* isolate) {
    if (isolate == main_isolate_) {
      main_isolate_ = nullptr;
    }
    NativeRecordingStream* const stream = stream_;
    if (stream == nullptr || stream->isolate() != isolate) {
      return;
    }
    stream_ = nullptr;
    stream->End();
    delete stream;
  }

  void NoteEvent(const NativeProbeEvent& event) noexcept {
    if (stream_ != nullptr) {
      stream_->AppendEvent(event);
      events_copied_.fetch_add(1, std::memory_order_relaxed);
    }
  }

  [[nodiscard]] NativeRecordingStats stats() const noexcept {
    NativeRecordingStats stats;
    stats.rings = static_cast<std::uint32_t>(ring_count_.load(std::memory_order_acquire));
    stats.claimed = claimed_.load(std::memory_order_relaxed);
    stats.unserved = unserved_.load(std::memory_order_relaxed);
    stats.refused = refused_streams_.load(std::memory_order_relaxed) +
                    refused_rings_.load(std::memory_order_relaxed);
    stats.events_copied = events_copied_.load(std::memory_order_relaxed);
    return stats;
  }

 private:
  NativeRecordingState() = default;

  // The main thread attaches here once it has both its isolate and its rings.
  void AttachPendingMainIsolate() {
    if (main_isolate_ == nullptr || !main_thread_ || stream_ != nullptr ||
        ring_count_.load(std::memory_order_acquire) == 0) {
      return;
    }
    v8::Isolate* const isolate = main_isolate_;
    main_isolate_ = nullptr;
    Attach(isolate, NativeRecordingThreadKind::kMain);
  }

  void Attach(v8::Isolate* isolate, const NativeRecordingThreadKind kind) {
    MappedRing* const ring = Claim(kind);
    if (ring == nullptr) {
      NoteUnserved();
      return;
    }
    auto stream = std::make_unique<NativeRecordingStream>(isolate, ring);
    if (!stream->Install()) {
      refused_streams_.fetch_add(1, std::memory_order_relaxed);
    }
    // Kept even when V8 refused it: V8 may hold the pointer until the null
    // sink, and an ended stream accepts nothing.
    stream_ = stream.release();
  }

  // The main thread takes the largest free ring and every other thread the
  // smallest, so the one big ring the browser asks for goes to the thread that
  // runs most of the page.
  [[nodiscard]] MappedRing* Claim(const NativeRecordingThreadKind kind) {
    const std::size_t count = ring_count_.load(std::memory_order_acquire);
    const bool largest = kind == NativeRecordingThreadKind::kMain;
    const auto process_id = static_cast<std::uint32_t>(NativeOsProcessId());
    const auto thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
    for (std::size_t attempts = 0; attempts < count; ++attempts) {
      MappedRing* best = nullptr;
      for (std::size_t index = 0; index < count; ++index) {
        MappedRing* const ring = rings_[index].load(std::memory_order_acquire);
        if (ring == nullptr ||
            ring->view.header().process_id.load(std::memory_order_acquire) != 0) {
          continue;
        }
        if (best == nullptr || (largest ? ring->view.capacity() > best->view.capacity()
                                        : ring->view.capacity() < best->view.capacity())) {
          best = ring;
        }
      }
      if (best == nullptr) {
        return nullptr;
      }
      // Another thread may take it between the scan and here: then look again.
      if (recording::RingProducer::TryClaim(best->view, process_id, thread_id,
                                            static_cast<std::uint32_t>(kind))) {
        const std::uint32_t claimed = claimed_.fetch_add(1, std::memory_order_relaxed) + 1;
        if (first_claimed_.load() == nullptr) {
          MappedRing* expected = nullptr;
          first_claimed_.compare_exchange_strong(expected, best);
        }
        // Threads that found no ring before this one did are written into the
        // first ring a thread holds, now that there is one.
        FlushUnserved();
        if (count - claimed <= recording_internal::kLowWaterRings) {
          RequestRings();
        }
        return best;
      }
    }
    return nullptr;
  }

  // A thread without a ring leaves no stream, so the only place to say so is a
  // ring its process holds. One that starts before any thread of the process
  // holds a ring (a worker that runs before the browser's first grant arrives)
  // is kept as pending and written into the first ring a thread claims. When the
  // process never holds one, the recorder still lists the process the browser
  // announced and says it was granted none, or that none of its rings was
  // claimed.
  void NoteUnserved() {
    unserved_.fetch_add(1, std::memory_order_relaxed);
    pending_unserved_.fetch_add(1);
    FlushUnserved();
    RequestRings();
  }

  // Moves the pending count into the first claimed ring. Every increase of the
  // count is followed by a flush and every claim of the first ring by one, so a
  // count is written by whichever came second. Sequentially consistent: each
  // side stores and then reads what the other stores.
  void FlushUnserved() {
    MappedRing* const first = first_claimed_.load();
    if (first == nullptr) {
      return;
    }
    const std::uint32_t pending = pending_unserved_.exchange(0);
    if (pending != 0) {
      recording::RingProducer::RecordUnserved(first->view, pending);
    }
  }

  void RequestRings() {
    const NativeRecording::RingRequester requester = requester_.load(std::memory_order_acquire);
    bool expected = false;
    if (requester != nullptr &&
        refill_requested_.compare_exchange_strong(expected, true, std::memory_order_acq_rel)) {
      requester(recording_internal::kRefillRings);
    }
  }

  std::array<std::atomic<MappedRing*>, recording_internal::kMaxRings> rings_{};
  std::atomic<std::size_t> ring_count_{0};
  std::atomic<MappedRing*> first_claimed_{nullptr};
  std::atomic<std::uint32_t> claimed_{0};
  std::atomic<std::uint32_t> unserved_{0};
  // Threads that found no ring and have not been written into one yet.
  std::atomic<std::uint32_t> pending_unserved_{0};
  std::atomic<std::uint32_t> refused_rings_{0};
  std::atomic<std::uint32_t> refused_streams_{0};
  std::atomic<std::uint64_t> events_copied_{0};
  std::atomic<bool> refill_requested_{false};
  std::atomic<NativeRecording::RingRequester> requester_{nullptr};

  static inline std::atomic<NativeRecordingState*> existing_{nullptr};

  // Per thread. The pool above is shared; each thread owns its stream.
  static thread_local NativeRecordingStream* stream_;
  static thread_local v8::Isolate* main_isolate_;
  static thread_local bool main_thread_;
};

thread_local NativeRecordingStream* NativeRecordingState::stream_ = nullptr;
thread_local v8::Isolate* NativeRecordingState::main_isolate_ = nullptr;
thread_local bool NativeRecordingState::main_thread_ = false;

// static
NativeRecording& NativeRecording::Get() {
  static NativeRecording* const recording = new NativeRecording();
  return *recording;
}

void NativeRecording::AddRings(const std::uint64_t session_id, std::vector<base::File> files) {
  NativeRecordingState::Get().AddRings(session_id, std::move(files));
}

void NativeRecording::SetRingRequester(const RingRequester requester) noexcept {
  NativeRecordingState::Get().SetRingRequester(requester);
}

void NativeRecording::AttachIsolate(v8::Isolate* isolate, const NativeRecordingThreadKind kind) {
  // A process whose V8 is not recording has nothing to attach, and creates none
  // of the state: this runs in every renderer, for every worker.
  if (!v8::IsNativeRecordingEnabled()) {
    return;
  }
  NativeRecordingState::Get().AttachIsolate(isolate, kind);
}

void NativeRecording::NoteThreadKind(const NativeRecordingThreadKind kind) noexcept {
  if (NativeRecordingState* const state = NativeRecordingState::Existing()) {
    state->NoteThreadKind(kind);
  }
}

void NativeRecording::DetachIsolate(v8::Isolate* isolate) {
  if (NativeRecordingState* const state = NativeRecordingState::Existing()) {
    state->DetachIsolate(isolate);
  }
}

// static
void NativeRecording::NoteEvent(const NativeProbeEvent& event) noexcept {
  if (NativeRecordingState* const state = NativeRecordingState::Existing()) {
    state->NoteEvent(event);
  }
}

// static
bool NativeRecording::HasState() noexcept {
  return NativeRecordingState::Existing() != nullptr;
}

NativeRecordingStats NativeRecording::stats() const noexcept {
  const NativeRecordingState* const state = NativeRecordingState::Existing();
  return state != nullptr ? state->stats() : NativeRecordingStats{};
}

}  // namespace reb
