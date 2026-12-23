// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/browser/native_probe_socket_client.h"

#include "build/build_config.h"

#if BUILDFLAG(IS_POSIX)
#include <poll.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <unistd.h>

#include <algorithm>
#include <array>
#include <bit>
#include <cerrno>
#include <limits>
#include <new>
#include <string>
#include <string_view>
#include <utility>

#include "base/command_line.h"
#include "base/containers/span.h"
#include "base/files/file_path.h"
#include "base/files/file_util.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/process/process_handle.h"
#include "base/strings/string_number_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "base/threading/platform_thread.h"
#include "base/time/time.h"
#include "brave/components/reverse_engineering_browser/browser/native_artifact_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_artifact_socket_client.h"
#include "brave/components/reverse_engineering_browser/browser/native_local_ipc_client.h"
#include "brave/components/reverse_engineering_browser/browser/native_network_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_probe_session.h"
#include "brave/components/reverse_engineering_browser/common/native_capture_stream_end.h"
#include "brave/components/reverse_engineering_browser/common/native_factory_owner_hook.h"
#include "brave/components/reverse_engineering_browser/common/native_wasm_sample_budget.h"

namespace reb {

namespace {

constexpr char kBrokerSocketSwitch[] = "reb-broker-socket";
constexpr char kBrokerTokenFileSwitch[] = "reb-broker-token-file";
constexpr char kSessionIdSwitch[] = "reb-session-id";
constexpr char kCategoryMaskSwitch[] = "reb-category-mask";
constexpr char kDurationSecondsSwitch[] = "reb-duration-seconds";
constexpr char kArtifactSocketSwitch[] = "reb-artifact-socket";
constexpr char kCaptureCanvasImagesSwitch[] = "reb-capture-canvas-images";
constexpr char kCaptureRequestContentSwitch[] = "reb-capture-request-content";
constexpr std::size_t kSocketBatchCapacity = 32;
// Passes of SendQueued a flush makes before it calls the transport busy. A
// pass sends the ring up to its fence and one spill, and nothing new arrives
// after the session stopped, so a few suffice.
constexpr int kFlushPasses = 64;
// Yields to a browser thread that claimed a ring slot and is still filling it,
// before the tally counts the slot and goes on.
constexpr std::uint32_t kClosedSlotYields = 256;
// How often a quit that waits for the writer or the artifact channel looks at
// them again. Short against the quit's bound, and one sleep is the whole cost.
constexpr base::TimeDelta kQuitPollInterval = base::Milliseconds(2);
// How long a quit waits for the page processes' last counts. They need about
// 10 ms; a process that cannot answer in this time loses only what it held.
constexpr base::TimeDelta kLastCountsTimeout = base::Milliseconds(250);
// A burst wakes the writer thousands of times a second; the control files
// change a few times a session.
constexpr base::TimeDelta kControlFilePollInterval = base::Milliseconds(100);

// `sent` receives how many bytes the socket took, whole or not.
bool SendAll(const int descriptor,
             base::span<const std::uint8_t> bytes,
             const bool non_blocking,
             std::size_t* const sent = nullptr) {
  while (!bytes.empty()) {
    ssize_t count = -1;
#if defined(MSG_NOSIGNAL)
    count = send(descriptor, bytes.data(), bytes.size(), MSG_NOSIGNAL);
#else
    count = send(descriptor, bytes.data(), bytes.size(), 0);
#endif
    if (count > 0) {
      bytes = bytes.subspan(static_cast<std::size_t>(count));
      if (sent) {
        *sent += static_cast<std::size_t>(count);
      }
      continue;
    }
    if (count < 0 && errno == EINTR) {
      continue;
    }
    if (non_blocking && count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
      pollfd writable{descriptor, static_cast<short>(POLLOUT), 0};
      const int poll_result = poll(&writable, 1, 250);
      if (poll_result > 0 && (writable.revents & POLLOUT) != 0) {
        continue;
      }
      if (poll_result < 0 && errno == EINTR) {
        continue;
      }
      if (poll_result == 0) {
        continue;
      }
    }
    return false;
  }
  return true;
}

// A direct write, not LOG(): the launcher reads this line from the browser's
// stderr, and release builds do not send LOG(ERROR) there.
void WriteStderrLine(const std::string& line) {
  const std::string text = line + '\n';
  std::string_view rest = text;
  while (!rest.empty()) {
    const ssize_t count = write(STDERR_FILENO, rest.data(), rest.size());
    if (count > 0) {
      rest.remove_prefix(static_cast<std::size_t>(count));
    } else if (count < 0 && errno == EINTR) {
      continue;
    } else {
      return;
    }
  }
}

}  // namespace

NativeProbeSocketClient& NativeProbeSocketClient::Get() {
  static base::NoDestructor<NativeProbeSocketClient> client;
  return *client;
}

NativeProbeSocketClient::NativeProbeSocketClient() = default;

NativeProbeSocketClient::~NativeProbeSocketClient() = default;

bool NativeProbeSocketClient::StartFromCommandLine() {
  if (connected_.load(std::memory_order_acquire)) {
    return true;
  }

  const base::CommandLine& command_line = *base::CommandLine::ForCurrentProcess();
  const bool has_socket = command_line.HasSwitch(kBrokerSocketSwitch);
  const bool has_token = command_line.HasSwitch(kBrokerTokenFileSwitch);
  const bool has_session = command_line.HasSwitch(kSessionIdSwitch);
  const bool has_category_mask = command_line.HasSwitch(kCategoryMaskSwitch);
  const bool has_duration = command_line.HasSwitch(kDurationSecondsSwitch);
  if (!has_socket && !has_token && !has_session && !has_category_mask && !has_duration) {
    return false;
  }
  if (!has_socket || !has_token || !has_session || !has_category_mask || !has_duration) {
    LOG(ERROR) << "All native probe session switches are required";
    return false;
  }

  std::uint64_t session_id = 0;
  if (!base::StringToUint64(command_line.GetSwitchValueASCII(kSessionIdSwitch), &session_id) ||
      session_id == 0) {
    LOG(ERROR) << "Invalid native probe session ID";
    return false;
  }

  std::uint64_t category_mask = 0;
  if (!base::StringToUint64(command_line.GetSwitchValueASCII(kCategoryMaskSwitch),
                            &category_mask) ||
      !IsValidNativeProbeCategoryMask(category_mask)) {
    LOG(ERROR) << "Invalid native probe category mask";
    return false;
  }

  std::uint64_t duration_seconds = 0;
  if (!base::StringToUint64(command_line.GetSwitchValueASCII(kDurationSecondsSwitch),
                            &duration_seconds) ||
      duration_seconds == 0 ||
      duration_seconds > std::numeric_limits<std::uint64_t>::max() / 1'000'000'000ULL) {
    LOG(ERROR) << "Invalid native probe session duration";
    return false;
  }
  const std::uint64_t duration_ns = duration_seconds * 1'000'000'000ULL;
  const std::uint64_t now =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  if (duration_ns > std::numeric_limits<std::uint64_t>::max() - now) {
    LOG(ERROR) << "Native probe session duration overflows the monotonic clock";
    return false;
  }
  const std::uint64_t expires_at_monotonic_ns = now + duration_ns;
  const bool capture_canvas_images = command_line.HasSwitch(kCaptureCanvasImagesSwitch);
  const bool capture_request_content = command_line.HasSwitch(kCaptureRequestContentSwitch);

  const base::FilePath user_data_root =
      command_line.HasSwitch("user-data-dir")
          ? base::MakeAbsoluteFilePath(command_line.GetSwitchValuePath("user-data-dir"))
          : base::FilePath();
  if (user_data_root.empty()) {
    LOG(ERROR) << "Native capture requires an explicit existing user-data-dir";
    return false;
  }
  NativeNetworkCaptureSink::Get().SetOwnedProfilePath(user_data_root.AppendASCII("Default"));
  // Before the profile exists, so its first frameless factory names its owner.
  ScopedNativeFactoryOwner::Arm();

  const base::FilePath token_path = command_line.GetSwitchValuePath(kBrokerTokenFileSwitch);
  socket_descriptor_ = ConnectNativeLocalIpc(command_line.GetSwitchValueASCII(kBrokerSocketSwitch),
                                             token_path, session_id, true);
  if (socket_descriptor_ < 0) {
    LOG(ERROR) << "Unable to connect to native probe broker";
    return false;
  }

  const bool artifact_capture_enabled =
      (category_mask & (NativeProbeCategoryMask(NativeProbeCategory::kArtifact) |
                        NativeProbeCategoryMask(NativeProbeCategory::kVm))) != 0;
  const bool has_artifact_socket = command_line.HasSwitch(kArtifactSocketSwitch);
  if (artifact_capture_enabled &&
      (!has_artifact_socket || !NativeArtifactSocketClient::Get().StartFromCommandLine(
                                   session_id, &NativeArtifactCaptureSink::TransferCompleted,
                                   &NativeProbeSocketClient::ArtifactChannelLost))) {
    close(socket_descriptor_);
    socket_descriptor_ = -1;
    return false;
  }

  browser_task_runner_ = base::SequencedTaskRunner::GetCurrentDefault();
  session_id_ = session_id;
  wasm_budget_reset_file_ = command_line.GetSwitchValueASCII("reb-wasm-budget-reset-file");
  applied_wasm_budget_reset_ = 0;
  js_invocation_sites_file_ = command_line.GetSwitchValueASCII("reb-js-invocation-sites");
  js_invocation_generation_file_ =
      js_invocation_sites_file_.empty()
          ? std::string()
          : command_line.GetSwitchValueASCII("reb-js-invocation-sites-generation");
  applied_js_invocation_generation_ = 0;
  // Every drop records its category, but a gap can be built before that store
  // is visible; the session's lowest admitted category covers that window.
  last_dropped_category_.store(
      static_cast<NativeProbeCategory>(std::countr_zero(category_mask) + 1),
      std::memory_order_relaxed);
  const auto refuse = [this] {
    connected_.store(false, std::memory_order_release);
    close(socket_descriptor_);
    socket_descriptor_ = -1;
    NativeArtifactSocketClient::Get().Stop();
    return false;
  };
  // Admit records before the session can emit them; they wait in the queue
  // until the writer starts. The writer starts last, so a refused session
  // never leaves a thread polling a descriptor this sequence closes.
  connected_.store(true, std::memory_order_release);
  if (!NativeProbeSession::Get().StartSession(session_id, category_mask, expires_at_monotonic_ns,
                                              capture_canvas_images, &NativeProbeSocketClient::Emit,
                                              capture_request_content)) {
    return refuse();
  }
  if (!writer_thread_.Start()) {
    NativeProbeSession::Get().StopSession();
    return refuse();
  }
  writer_thread_.task_runner()->PostTask(
      FROM_HERE, base::BindOnce(&NativeProbeSocketClient::Run, base::Unretained(this)));
  // Renderers record what the proxy never sees once they bind; see
  // protocol/native-network-v3.md "Requests answered in the renderer".
  LOG(INFO) << "Native capture armed before profile startup; renderers finish service-worker, "
               "data: and memory-cache answers once they bind; request path and body content "
            << (NativeProbeSession::Get().capture_request_content() ? "enabled" : "disabled");
  return true;
}

void NativeProbeSocketClient::Emit(const NativeProbeEvent& event) noexcept {
  Get().Enqueue(event);
}

void NativeProbeSocketClient::ArtifactChannelLost() noexcept {
  // From here every artifact capture is refused at admission without a
  // per-capture record, so one named gap marks where artifacts stop.
  static constexpr std::string_view kReason = "artifact_channel_lost";
  NativeProbeSession& session = NativeProbeSession::Get();
  NativeProbeEvent gap;
  gap.header.category =
      (session.category_mask() & NativeProbeCategoryMask(NativeProbeCategory::kArtifact)) != 0
          ? NativeProbeCategory::kArtifact
          : NativeProbeCategory::kVm;
  gap.header.type = NativeProbeType::kGap;
  gap.header.session_id = session.session_id();
  gap.header.process_id = static_cast<std::uint32_t>(base::GetCurrentProcId());
  gap.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  gap.header.sequence_number = session.NextBrowserSequence();
  gap.header.monotonic_time_ns =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  static_assert(kReason.size() <= kNativeProbeInlinePayloadSize);
  std::ranges::transform(kReason, gap.inline_payload.begin(), [](const char value) {
    return static_cast<std::byte>(static_cast<unsigned char>(value));
  });
  gap.header.payload_size = static_cast<std::uint32_t>(kReason.size());
  // Emit applies the session, category and expiry filters.
  session.Emit(gap);
}

std::size_t NativeProbeSocketClient::SetSpillChunkLimitForTesting(const std::size_t chunks) {
  base::AutoLock lock(spill_lock_);
  return std::exchange(spill_chunk_limit_, chunks);
}

std::size_t NativeProbeSocketClient::SpillChunkCountForTesting() {
  base::AutoLock lock(spill_lock_);
  return spill_chunks_;
}

void NativeProbeSocketClient::HoldWriterForTesting(const WriterHoldPoint point) {
  hold_point_for_testing_.store(point, std::memory_order_release);
  if (point == WriterHoldPoint::kNone) {
    wakeup_.Signal();
  }
}

NativeProbeSocketClient::WriterHoldPoint NativeProbeSocketClient::WriterWaitingForTesting() const {
  return waiting_point_for_testing_.load(std::memory_order_acquire);
}

void NativeProbeSocketClient::WaitWhileHeldForTesting(const WriterHoldPoint point) {
  if (hold_point_for_testing_.load(std::memory_order_acquire) != point) {
    return;
  }
  waiting_point_for_testing_.store(point, std::memory_order_release);
  while (hold_point_for_testing_.load(std::memory_order_acquire) == point &&
         connected_.load(std::memory_order_acquire)) {
    base::PlatformThread::Sleep(base::Milliseconds(1));
  }
  waiting_point_for_testing_.store(WriterHoldPoint::kNone, std::memory_order_release);
}

void NativeProbeSocketClient::CountLostAfterClose(const NativeProbeEvent& event) noexcept {
  const std::uint64_t weight = NativeProbeDropWeight(event);
  std::uint64_t lost = lost_after_close_.load(std::memory_order_relaxed);
  while (!lost_after_close_.compare_exchange_weak(
      lost,
      weight > std::numeric_limits<std::uint64_t>::max() - lost
          ? std::numeric_limits<std::uint64_t>::max()
          : lost + weight,
      std::memory_order_relaxed, std::memory_order_relaxed)) {
  }
  last_dropped_category_.store(event.header.category, std::memory_order_relaxed);
}

void NativeProbeSocketClient::Enqueue(const NativeProbeEvent& event) noexcept {
  // A record offered once the connection ended has nowhere to go. It is
  // counted, because the session's final drains arrive here after it.
  if (!connected_.load(std::memory_order_acquire)) {
    CountLostAfterClose(event);
    return;
  }
  // A thread reads its own spilled flag, or the writer's later clear, so once
  // one of its records spills the rest follow it until the spill is sent.
  if (spilling_.load(std::memory_order_relaxed) || !queue_.TryPushUncounted(event)) {
    SpillRecord(event);
    return;
  }
  if (queue_.MarkNotificationPending()) {
    wakeup_.Signal();
  }
}

void NativeProbeSocketClient::SpillRecord(const NativeProbeEvent& event) noexcept {
  bool started = false;
  {
    base::AutoLock lock(spill_lock_);
    if (spill_closed_) {
      CountLostAfterClose(event);
      return;
    }
    spilling_.store(true, std::memory_order_relaxed);
    if (spill_.empty() || spill_.back()->size == kSpillChunkRecords) {
      SpillChunkPointer chunk;
      if (spill_chunks_ < spill_chunk_limit_) {
        chunk = MapSpillChunk();
      }
      if (!chunk) {
        const std::uint64_t weight = NativeProbeDropWeight(event);
        spill_dropped_ = weight > std::numeric_limits<std::uint64_t>::max() - spill_dropped_
                             ? std::numeric_limits<std::uint64_t>::max()
                             : spill_dropped_ + weight;
        if (event.header.process_id == static_cast<std::uint32_t>(base::GetCurrentProcId())) {
          // One number the browser stream's end record counts, whatever
          // weight the record stands for.
          NativeProbeSession::Get().NoteBrowserRecordDropped();
        }
        last_dropped_category_.store(event.header.category, std::memory_order_relaxed);
        return;
      }
      started = spill_.empty();
      spill_.push_back(std::move(chunk));
      ++spill_chunks_;
    }
    SpillChunk& tail = *spill_.back();
    tail.records[tail.size++] = event;
  }
  // The writer takes the whole spill at once, so only the record that starts
  // a new spill has to wake it.
  if (started) {
    wakeup_.Signal();
  }
}

NativeProbeSocketClient::SpillChunkPointer NativeProbeSocketClient::MapSpillChunk() noexcept {
  void* const pages =
      mmap(nullptr, kSpillChunkBytes, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  if (pages == MAP_FAILED) {
    return nullptr;
  }
  return SpillChunkPointer(new (pages) SpillChunk);
}

void NativeProbeSocketClient::SpillChunkUnmapper::operator()(
    SpillChunk* const chunk) const noexcept {
  chunk->~SpillChunk();
  munmap(chunk, kSpillChunkBytes);
}

NativeProbeEvent NativeProbeSocketClient::MakeTransportGap(
    const std::uint64_t dropped) const noexcept {
  // This queue mixes every process's records, so its drops cannot be charged
  // to one renderer stream. The gap is the browser's own record: it takes the
  // next browser sequence instead of repeating another stream's number.
  NativeProbeEvent reference;
  reference.header.category = last_dropped_category_.load(std::memory_order_relaxed);
  reference.header.session_id = session_id_;
  reference.header.process_id = static_cast<std::uint32_t>(base::GetCurrentProcId());
  reference.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  reference.header.sequence_number = NativeProbeSession::Get().NextBrowserSequence();
  reference.header.monotonic_time_ns =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  return MakeNativeProbeGapEvent(reference, dropped);
}

void NativeProbeSocketClient::Run() {
  base::TimeTicks next_file_poll;
  while (connected_.load(std::memory_order_acquire)) {
    WaitWhileHeldForTesting(WriterHoldPoint::kBeforePass);
    wakeup_.TimedWait(base::Milliseconds(250));
    pollfd connection{socket_descriptor_, static_cast<short>(POLLIN), 0};
    const int connection_status = poll(&connection, 1, 0);
    std::uint8_t control_byte = 0;
    const bool peer_closed =
        connection_status > 0 && ((connection.revents & (POLLHUP | POLLERR | POLLNVAL)) != 0 ||
                                  ((connection.revents & POLLIN) != 0 &&
                                   recv(socket_descriptor_, &control_byte, 1, MSG_PEEK) == 0));
    if (const base::TimeTicks now = base::TimeTicks::Now(); now >= next_file_poll) {
      PollWasmBudgetReset();
      PollJsInvocationSites();
      next_file_poll = now + kControlFilePollInterval;
    }
    // Both ways out of the loop set writer_finished_ first, so a quit that is
    // waiting on the writer sees it at its next poll instead of waiting out
    // its bound for a thread that has already gone.
    const auto lost_connection = [this] {
      writer_finished_.store(true, std::memory_order_release);
      browser_task_runner_->PostTask(
          FROM_HERE,
          base::BindOnce(&NativeProbeSocketClient::HandleDisconnect, base::Unretained(this)));
    };
    if (peer_closed || !SendQueued()) {
      lost_connection();
      return;
    }

    // Reported on the next wake-up even if nothing else is queued, so drops
    // in a final burst are not held back waiting for a later record.
    if (!ReportSpillDrops()) {
      lost_connection();
      return;
    }
    if (flush_requested_.load(std::memory_order_acquire)) {
      FinishFlush();
      return;
    }

    queue_.ClearNotificationPending();
    if (!queue_.Empty() && queue_.MarkNotificationPending()) {
      wakeup_.Signal();
    }
  }
}

// Sends the spill's drops since the last gap as one transport gap.
bool NativeProbeSocketClient::ReportSpillDrops() {
  std::uint64_t dropped = 0;
  {
    base::AutoLock lock(spill_lock_);
    dropped = spill_dropped_;
  }
  const std::uint64_t reported = reported_spill_dropped_.load(std::memory_order_relaxed);
  if (dropped <= reported) {
    return true;
  }
  const NativeProbeEvent gap = MakeTransportGap(dropped - reported);
  // It took a browser number and bypasses Emit.
  NativeProbeSession::Get().NoteBrowserRecordSent();
  if (!SendAll(socket_descriptor_, base::byte_span_from_ref(gap), true)) {
    return false;
  }
  ++sent_records_;
  // Together, so a loss line never names drops without the record that told
  // them.
  base::AutoLock lock(spill_lock_);
  reported_spill_dropped_.store(dropped, std::memory_order_relaxed);
  ++gap_records_;
  return true;
}

bool NativeProbeSocketClient::RingAndSpillEmpty() {
  base::AutoLock lock(spill_lock_);
  return spill_.empty() && queue_.DequeuePosition() == queue_.EnqueuePosition();
}

// Counts the records of a batch the connection failed on and the socket did
// not take whole.
void NativeProbeSocketClient::NoteUnsent(
    const base::span<const NativeProbeEvent> records) noexcept {
  for (const NativeProbeEvent& record : records) {
    const std::uint64_t weight = NativeProbeDropWeight(record);
    unsent_in_flight_ = weight > std::numeric_limits<std::uint64_t>::max() - unsent_in_flight_
                            ? std::numeric_limits<std::uint64_t>::max()
                            : unsent_in_flight_ + weight;
  }
}

// The ring up to the spill's fence, then the spill. A thread's record spills
// only after its earlier records claimed their ring slots, and its later
// records spill until the writer clears the flag, so each thread's records
// reach the broker in its order. One spill a pass, so a page that floods
// for longer still has its drops reported and the control files read.
bool NativeProbeSocketClient::SendQueued() {
  Spill spill;
  std::uint64_t fence = 0;
  {
    base::AutoLock lock(spill_lock_);
    spill.swap(spill_);
    // The records leave the spill and enter the writer's hands in one step
    // under the lock, so a quit that gives up while the ring send below is
    // blocked counts them (CollectUnsent reads the spill under this lock, the
    // holds after it): a record is never in neither.
    std::uint64_t taken = 0;
    for (const SpillChunkPointer& chunk : spill) {
      taken += chunk->size;
    }
    writer_holds_.fetch_add(taken, std::memory_order_release);
    // Each spilled record's producer released this lock after claiming its
    // earlier ring slots, so the position read here lies past all of them.
    fence = queue_.EnqueuePosition();
  }
  WaitWhileHeldForTesting(WriterHoldPoint::kAfterSpillTaken);
  if (!SendRing(fence)) {
    // The spill taken above was not sent either, and this pass owns it now:
    // count it, or the records in it would vanish with the connection.
    for (const SpillChunkPointer& chunk : spill) {
      NoteUnsent(base::span(chunk->records).first(chunk->size));
    }
    return false;
  }
  for (std::size_t index = 0; index < spill.size(); ++index) {
    const SpillChunk& chunk = *spill[index];
    std::size_t sent_bytes = 0;
    if (!SendAll(socket_descriptor_, base::as_bytes(base::span(chunk.records).first(chunk.size)),
                 true, &sent_bytes)) {
      // The records the socket took whole were sent; the rest of this chunk
      // and every chunk behind it were not, and the spill is dropped with the
      // connection.
      const std::size_t whole = sent_bytes / sizeof(NativeProbeEvent);
      sent_records_ += whole;
      NoteUnsent(base::span(chunk.records).first(chunk.size).subspan(whole));
      for (std::size_t later = index + 1; later < spill.size(); ++later) {
        NoteUnsent(base::span(spill[later]->records).first(spill[later]->size));
      }
      return false;
    }
    sent_records_ += chunk.size;
    writer_holds_.fetch_sub(chunk.size, std::memory_order_relaxed);
  }
  const std::size_t sent = spill.size();
  spill.clear();
  base::AutoLock lock(spill_lock_);
  spill_chunks_ -= sent;
  if (spill_.empty()) {
    spilling_.store(false, std::memory_order_relaxed);
  } else {
    wakeup_.Signal();
  }
  return true;
}

// Sends ring records through `fence`, waiting for any slot below it that a
// producer has claimed but not yet filled, and what else is published, up to
// one ring's worth, so a steady stream still lets the pass end.
bool NativeProbeSocketClient::SendRing(const std::uint64_t fence) {
  const std::uint64_t limit = std::max(fence, queue_.DequeuePosition() + kNativeProbeQueueCapacity);
  std::array<NativeProbeEvent, kSocketBatchCapacity> batch;
  for (;;) {
    // The holds are raised for a whole batch before any slot is popped and cut
    // back to what was popped, so a quit that gives up reads every popped
    // record either in the ring (before the pop) or in the holds (after it),
    // never in neither. It may read a batch twice for a moment, and never
    // too few. The fence orders the raise before every pop's position store
    // that CollectUnsent reads.
    writer_holds_.fetch_add(kSocketBatchCapacity, std::memory_order_relaxed);
    std::atomic_thread_fence(std::memory_order_release);
    std::size_t batch_size = 0;
    while (batch_size < batch.size() && queue_.DequeuePosition() < limit &&
           queue_.TryPop(batch[batch_size])) {
      ++batch_size;
    }
    WaitWhileHeldForTesting(WriterHoldPoint::kAfterBatchTaken);
    writer_holds_.fetch_sub(kSocketBatchCapacity - batch_size, std::memory_order_relaxed);
    if (batch_size == 0) {
      if (queue_.DequeuePosition() >= fence) {
        return true;
      }
      // The producer is copying its record into the claimed slot.
      base::PlatformThread::YieldCurrentThread();
      continue;
    }
    std::size_t sent_bytes = 0;
    if (!SendAll(socket_descriptor_, base::as_bytes(base::span(batch).first(batch_size)), true,
                 &sent_bytes)) {
      const std::size_t whole = sent_bytes / sizeof(NativeProbeEvent);
      sent_records_ += whole;
      NoteUnsent(base::span(batch).first(batch_size).subspan(whole));
      return false;
    }
    sent_records_ += batch_size;
    writer_holds_.fetch_sub(batch_size, std::memory_order_relaxed);
  }
}

void NativeProbeSocketClient::PollWasmBudgetReset() {
  if (wasm_budget_reset_file_.empty())
    return;
  const auto generation = ReadNativeWasmBudgetResetGeneration(wasm_budget_reset_file_);
  if (!generation || *generation <= applied_wasm_budget_reset_)
    return;
  applied_wasm_budget_reset_ = *generation;
  // The writer must not touch session hosts. The browser sequence applies a
  // strictly newer generation within this poll, about 250ms after the file
  // changes.
  browser_task_runner_->PostTask(
      FROM_HERE, base::BindOnce([] { NativeProbeSession::Get().ResetWasmSampleBudgets(); }));
}

void NativeProbeSocketClient::PollJsInvocationSites() {
  if (js_invocation_generation_file_.empty())
    return;
  // The generation file has the Wasm reset file's format.
  const auto generation = ReadNativeWasmBudgetResetGeneration(js_invocation_generation_file_);
  if (!generation || *generation <= applied_js_invocation_generation_)
    return;
  applied_js_invocation_generation_ = *generation;
  // The backend replaces the site file before it advances the generation, so
  // this read sees that revision or a newer one. Each revision is a whole slot
  // table, so a newer one applied twice changes nothing. An unreadable file
  // reaches the session as a refused revision and its gap. The file has no
  // size limit; the session parses it off the browser sequence.
  std::string json;
  if (!base::ReadFileToString(base::FilePath(js_invocation_sites_file_), &json)) {
    json.clear();
  }
  browser_task_runner_->PostTask(FROM_HERE,
                                 base::BindOnce(
                                     [](const std::string& sites) {
                                       NativeProbeSession::Get().UpdateJsInvocationSites(sites);
                                     },
                                     std::move(json)));
}

void NativeProbeSocketClient::HandleDisconnect() {
  if (!connected_.exchange(false, std::memory_order_acq_rel)) {
    return;
  }
  // The session's final drains reach Enqueue after this and are counted in
  // lost_after_close_, so the tally below comes after them.
  NativeProbeSession::Get().StopSession();
  NativeArtifactSocketClient::Get().Stop();
  if (socket_descriptor_ >= 0) {
    close(socket_descriptor_);
    socket_descriptor_ = -1;
  }
  // The writer has returned, so nothing will send what is still held: count it
  // and tell the launcher, instead of leaving one log line.
  ReportTransportLoss("broker_disconnected", CollectUnsent(true));
}

NativeProbeSocketClient::TransportLoss NativeProbeSocketClient::CollectUnsent(
    const bool writer_stopped) {
  TransportLoss loss;
  const auto add = [](std::uint64_t& total, const std::uint64_t weight) {
    total = weight > std::numeric_limits<std::uint64_t>::max() - total
                ? std::numeric_limits<std::uint64_t>::max()
                : total + weight;
  };
  {
    base::AutoLock lock(spill_lock_);
    for (const SpillChunkPointer& chunk : spill_) {
      for (const NativeProbeEvent& record : base::span(chunk->records).first(chunk->size)) {
        add(loss.spill, NativeProbeDropWeight(record));
      }
    }
    if (writer_stopped) {
      // After this a record that spills is counted instead of kept.
      spill_closed_ = true;
      spill_.clear();
      spill_chunks_ = 0;
    }
    const std::uint64_t reported = reported_spill_dropped_.load(std::memory_order_relaxed);
    loss.unreported_drops = spill_dropped_ > reported ? spill_dropped_ - reported : 0;
    loss.reported_drops = reported;
    loss.gap_records = gap_records_;
  }
  if (writer_stopped) {
    // The ring closes so no producer claims a slot after the tally. A slot a
    // producer claimed and is still filling is waited for a bounded number of
    // yields, then counted: every claimed slot ends up in the total.
    queue_.Close();
    NativeProbeEvent record;
    std::uint32_t waited = 0;
    for (bool done = false; !done;) {
      switch (queue_.TryPopClosed(record)) {
        case NativeProbeQueue::ClosedPop::kPopped:
          add(loss.ring, NativeProbeDropWeight(record));
          break;
        case NativeProbeQueue::ClosedPop::kDone:
          done = true;
          break;
        case NativeProbeQueue::ClosedPop::kUnpublished:
          if (waited++ < kClosedSlotYields) {
            base::PlatformThread::YieldCurrentThread();
            break;
          }
          queue_.SkipUnpublished();
          add(loss.ring, 1);
          waited = 0;
          break;
      }
    }
    loss.in_flight = unsent_in_flight_;
    loss.sent = sent_records_;
  } else {
    // The writer may still be running, so only the sizes are read; each record
    // counts once.
    const std::uint64_t enqueued = queue_.EnqueuePosition();
    const std::uint64_t dequeued = queue_.DequeuePosition();
    loss.ring = enqueued > dequeued ? enqueued - dequeued : 0;
    // After the position: a record popped before it was read had its batch
    // added to the holds first (SendRing), so none falls between the two.
    std::atomic_thread_fence(std::memory_order_acquire);
    loss.in_flight = writer_holds_.load(std::memory_order_acquire);
  }
  loss.after_close = lost_after_close_.load(std::memory_order_relaxed);
  return loss;
}

void NativeProbeSocketClient::ReportTransportLoss(const std::string_view reason,
                                                  const TransportLoss& loss) const {
  std::string line = "REB_TRANSPORT_LOSS session=" + std::to_string(session_id_) +
                     " reason=" + std::string(reason) + " lost=" + std::to_string(loss.total()) +
                     " ring=" + std::to_string(loss.ring) + " spill=" + std::to_string(loss.spill) +
                     " sent=" + (loss.sent ? std::to_string(*loss.sent) : "unknown") +
                     " in_flight=" + std::to_string(loss.in_flight) +
                     " after_close=" + std::to_string(loss.after_close) +
                     " unreported_drops=" + std::to_string(loss.unreported_drops) +
                     " unsent_artifacts=" + std::to_string(loss.artifacts) +
                     " reported_drops=" + std::to_string(loss.reported_drops) +
                     " gap_records=" + std::to_string(loss.gap_records);
  // Nothing unsent is not a loss: the broker ended the session as the launcher
  // does when it stops it, and the log line alone says so.
  if (loss.total() != 0 || loss.artifacts != 0) {
    WriteStderrLine(line);
  }
  LOG(ERROR) << "Native capture transport ended (" << reason << "); " << line;
}

void NativeProbeSocketClient::FinishFlush() {
  // The session stopped before the flush was requested, so nothing new is
  // admitted and a bounded number of passes empties the ring and the spill:
  // each pass sends the ring up to its fence and the spill once.
  bool ok = true;
  for (int pass = 0; ok && pass < kFlushPasses && !RingAndSpillEmpty(); ++pass) {
    ok = SendQueued();
  }
  ok = ok && ReportSpillDrops() && RingAndSpillEmpty() && SendStreamEnd();
  if (ok) {
    // The broker reads to the end of the stream.
    shutdown(socket_descriptor_, SHUT_WR);
  }
  flush_succeeded_.store(ok, std::memory_order_release);
  writer_finished_.store(true, std::memory_order_release);
}

// The browser stream's own end record (protocol/native-stream-end-v1.md), sent
// last, after the spill's final drop is known. A session that was stopped
// before the quit already wrote it, and a stream ends once.
bool NativeProbeSocketClient::SendStreamEnd() {
  if (NativeProbeSession::Get().BrowserEndWritten()) {
    return true;
  }
  const NativeProbeEvent end = NativeProbeSession::Get().MakeBrowserStreamEnd(
      session_id_, NativeStreamEndReason::kBrowserShutdown);
  if (!SendAll(socket_descriptor_, base::byte_span_from_ref(end), true)) {
    return false;
  }
  ++sent_records_;
  return true;
}

void NativeProbeSocketClient::FlushAtQuit(const base::TimeDelta timeout) {
  if (!connected_.load(std::memory_order_acquire) ||
      flush_started_.exchange(true, std::memory_order_acq_rel)) {
    return;
  }
  const base::TimeTicks deadline = base::TimeTicks::Now() + timeout;
  // While the queues are open: a closed one refuses them.
  NativeProbeSession::Get().CollectLastCounts(std::min(timeout, kLastCountsTimeout));
  // Then every page process's queue is closed and drained, each stream ends
  // with its record, and in-flight artifact work is failed with a reason, all
  // before the writer is asked to finish. Their records reach the ring through
  // Emit.
  NativeProbeSession::Get().StopSession(NativeStreamEndReason::kBrowserShutdown,
                                        /*write_browser_end=*/false);
  flush_requested_.store(true, std::memory_order_release);
  wakeup_.Signal();
  // The wait polls. The browser's main thread may not block on a
  // synchronization primitive between BrowserMainLoop::PreMainMessageLoopRun
  // and ShutdownThreadsAndCleanUp, which is where this runs, and a plain sleep
  // is not one. The writer sets writer_finished_ however it ends.
  while (!writer_finished_.load(std::memory_order_acquire) && base::TimeTicks::Now() < deadline) {
    base::PlatformThread::Sleep(kQuitPollInterval);
  }
  const bool writer_done = writer_finished_.load(std::memory_order_acquire);
  const bool delivered = writer_done && flush_succeeded_.load(std::memory_order_acquire);
  const base::TimeDelta remaining = deadline - base::TimeTicks::Now();
  const std::size_t artifacts = NativeArtifactSocketClient::Get().WaitUntilDrained(
      remaining.is_positive() ? remaining : base::TimeDelta());
  connected_.store(false, std::memory_order_release);
  if (writer_done && socket_descriptor_ >= 0) {
    // The writer has returned, so nothing else uses the descriptor.
    close(socket_descriptor_);
    socket_descriptor_ = -1;
  }
  if (delivered && artifacts == 0) {
    std::uint64_t dropped = 0;
    {
      base::AutoLock lock(spill_lock_);
      dropped = spill_dropped_;
    }
    WriteStderrLine("REB_TRANSPORT_FLUSH session=" + std::to_string(session_id_) + " sent=" +
                    std::to_string(sent_records_) + " spill_dropped=" + std::to_string(dropped) +
                    " after_close=" + std::to_string(lost_after_close_.load()));
    return;
  }
  TransportLoss loss = CollectUnsent(writer_done);
  loss.artifacts = artifacts;
  ReportTransportLoss(!writer_done ? "quit_flush_timeout"
                      : !delivered ? "quit_flush_failed"
                                   : "quit_artifacts_pending",
                      loss);
}

}  // namespace reb

#else

namespace reb {

NativeProbeSocketClient& NativeProbeSocketClient::Get() {
  static base::NoDestructor<NativeProbeSocketClient> client;
  return *client;
}

NativeProbeSocketClient::NativeProbeSocketClient() = default;
NativeProbeSocketClient::~NativeProbeSocketClient() = default;
bool NativeProbeSocketClient::StartFromCommandLine() {
  return false;
}
void NativeProbeSocketClient::FlushAtQuit(base::TimeDelta) {}
std::size_t NativeProbeSocketClient::SetSpillChunkLimitForTesting(std::size_t) {
  return 0;
}
std::size_t NativeProbeSocketClient::SpillChunkCountForTesting() {
  return 0;
}
void NativeProbeSocketClient::HoldWriterForTesting(WriterHoldPoint) {}
NativeProbeSocketClient::WriterHoldPoint NativeProbeSocketClient::WriterWaitingForTesting() const {
  return WriterHoldPoint::kNone;
}
void NativeProbeSocketClient::WaitWhileHeldForTesting(WriterHoldPoint) {}
void NativeProbeSocketClient::Emit(const NativeProbeEvent&) noexcept {}
void NativeProbeSocketClient::ArtifactChannelLost() noexcept {}
void NativeProbeSocketClient::Enqueue(const NativeProbeEvent&) noexcept {}
void NativeProbeSocketClient::CountLostAfterClose(const NativeProbeEvent&) noexcept {}
NativeProbeSocketClient::TransportLoss NativeProbeSocketClient::CollectUnsent(bool) {
  return {};
}
void NativeProbeSocketClient::ReportTransportLoss(std::string_view, const TransportLoss&) const {}
void NativeProbeSocketClient::FinishFlush() {}
bool NativeProbeSocketClient::SendStreamEnd() {
  return false;
}
bool NativeProbeSocketClient::RingAndSpillEmpty() {
  return true;
}
bool NativeProbeSocketClient::ReportSpillDrops() {
  return false;
}
void NativeProbeSocketClient::NoteUnsent(base::span<const NativeProbeEvent>) noexcept {}
void NativeProbeSocketClient::SpillRecord(const NativeProbeEvent&) noexcept {}
NativeProbeSocketClient::SpillChunkPointer NativeProbeSocketClient::MapSpillChunk() noexcept {
  return nullptr;
}
// Nothing maps a chunk here.
void NativeProbeSocketClient::SpillChunkUnmapper::operator()(SpillChunk*) const noexcept {}
NativeProbeEvent NativeProbeSocketClient::MakeTransportGap(std::uint64_t) const noexcept {
  return {};
}
void NativeProbeSocketClient::Run() {}
bool NativeProbeSocketClient::SendQueued() {
  return false;
}
bool NativeProbeSocketClient::SendRing(std::uint64_t) {
  return false;
}
void NativeProbeSocketClient::PollWasmBudgetReset() {}
void NativeProbeSocketClient::PollJsInvocationSites() {}
void NativeProbeSocketClient::HandleDisconnect() {}

}  // namespace reb

#endif
