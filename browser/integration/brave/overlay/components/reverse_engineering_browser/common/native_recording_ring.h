// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_RECORDING_RING_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_RECORDING_RING_H_

// The shared ring of a recording stream (protocol/native-recording-stream-v1.md,
// "Shared ring"). One file per stream holds a 4096-byte header and then
// `capacity` 64-bit words. A producer thread stores into it through its mapping
// and the recorder service drains it through its own, so what a thread has
// stored survives that thread's process, and the recorder survives the browser.
//
// This header is the one definition of that layout. The recorder service, its
// tests and the browser overlay all compile it. It depends on the C++ standard
// library and the C library only, so a host build needs no Chromium.
//
// The producer waits for room on a word in shared memory and never for a
// message. Every wait is timed and ends by giving up, which marks the stream.

#include <algorithm>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <iterator>
#include <limits>
#include <type_traits>

#if defined(__linux__)
#include <linux/futex.h>
#include <sys/syscall.h>
#endif
#include <time.h>
#include <unistd.h>

// Chromium treats raw pointer arithmetic as an error in brave/. The ring is a
// mapped file, so its few offsets are bounded by `capacity` and checked once in
// `RingView::Attach`; they are marked here. Outside Chromium the macro is empty.
#if defined(__has_include)
#if __has_include("base/compiler_specific.h")
#include "base/compiler_specific.h"
#endif
#endif
#if defined(UNSAFE_BUFFERS)
#define REB_RING_UNSAFE_BUFFERS(...) UNSAFE_BUFFERS(__VA_ARGS__)
#else
#define REB_RING_UNSAFE_BUFFERS(...) __VA_ARGS__
#endif

// The ring's pointers address the mapped file, which PartitionAlloc does not
// own, so raw_ptr could not protect them, and the producer follows them for
// every word it appends. Chromium's plugin is told so; outside Chromium the
// macro is empty.
#if defined(__has_include)
#if __has_include("base/memory/raw_ptr_exclusion.h")
#include "base/memory/raw_ptr_exclusion.h"
#endif
#endif
#if defined(RAW_PTR_EXCLUSION)
#define REB_RING_RAW_PTR_EXCLUSION RAW_PTR_EXCLUSION
#else
#define REB_RING_RAW_PTR_EXCLUSION
#endif

#if defined(__APPLE__)
extern "C" {
// The shared compare-and-wait operations behind os_sync_wait_on_address, which
// exists only from macOS 14.4. These are in libSystem since macOS 10.12 and are
// what libc++ itself waits with, so the ring works on every supported macOS.
int __ulock_wait(uint32_t operation, void* address, uint64_t value, uint32_t timeout_us);
int __ulock_wake(uint32_t operation, void* address, uint64_t wake_value);
}
#endif

namespace reb::recording {

inline constexpr char kRingMagic[8] = {'R', 'E', 'B', 'R', 'I', 'N', 'G', '1'};
inline constexpr std::uint32_t kRingVersion = 1;
inline constexpr std::uint32_t kRingHeaderBytes = 4096;
// A ring smaller than this cannot hold a whole record (at most 256 words) and
// leave the producer room to continue.
inline constexpr std::uint64_t kMinRingWords = 512;

// `producer_state`. Only the producer writes it.
inline constexpr std::uint32_t kProducerFree = 0;
inline constexpr std::uint32_t kProducerWriting = 1;
inline constexpr std::uint32_t kProducerEnded = 2;
inline constexpr std::uint32_t kProducerGaveUp = 3;

// What the recorder stores in `process_id` of a ring nobody claimed when it
// stopped keeping that ring. It is the recorder's own compare-and-swap from 0, so
// a thread that still holds the descriptor and claims later loses the swap and
// finds no ring, instead of writing into a file the recording has forgotten. No
// process has this id.
inline constexpr std::uint32_t kProcessRetired = 0xFFFFFFFFU;

// `thread_kind`.
inline constexpr std::uint32_t kThreadMain = 1;
inline constexpr std::uint32_t kThreadDedicatedWorker = 2;
inline constexpr std::uint32_t kThreadSharedWorker = 3;
inline constexpr std::uint32_t kThreadServiceWorker = 4;
inline constexpr std::uint32_t kThreadWorklet = 5;
inline constexpr std::uint32_t kThreadAudioWorklet = 6;

// `recorder_state`. Only the recorder writes it.
inline constexpr std::uint32_t kRecorderStoring = 0;
inline constexpr std::uint32_t kRecorderStopped = 1;

// The waiting rules of the contract. Every thread that runs scripts waits by
// them, an audio worklet included. Ten seconds of silence let a crashed
// recorder be started again, map the same rings and go on without a loss.
inline constexpr std::uint64_t kHeartbeatStaleNs = 10'000'000'000;
inline constexpr std::uint64_t kStallBudgetNs = 30'000'000'000;
// How long one wait sleeps before the producer rechecks everything above.
inline constexpr std::uint64_t kWaitSliceNs = 50'000'000;

// The 4096-byte header. Fields sit where the contract puts them; the recorder
// writes the first part before it hands the file out, the producer writes the
// fields marked so, and the recorder writes the rest while the ring is in use.
// Each writer's fields sit on cache lines of their own.
struct RingHeader final {
  char magic[8];                                // 0     recorder
  std::uint32_t version;                        // 8     recorder
  std::uint32_t header_bytes;                   // 12    recorder
  std::uint64_t capacity_words;                 // 16    recorder
  std::uint64_t stream_number;                  // 24    recorder
  std::uint64_t session_id;                     // 32    recorder
  std::atomic<std::uint32_t> process_id;        // 40    producer; 0 while free
  std::atomic<std::uint32_t> thread_id;         // 44    producer
  std::atomic<std::uint32_t> thread_kind;       // 48    producer
  std::uint8_t reserved_a[12];                  // 52
  std::atomic<std::uint64_t> finished;          // 64    producer
  std::atomic<std::uint32_t> producer_state;    // 72    producer
  std::atomic<std::uint32_t> producer_waiting;  // 76    producer
  std::uint8_t reserved_b[48];                  // 80
  std::atomic<std::uint64_t> drained;           // 128   recorder
  std::atomic<std::uint32_t> wake;              // 136   recorder
  std::uint8_t reserved_c[4];                   // 140
  std::atomic<std::uint64_t> heartbeat;         // 144   recorder
  std::atomic<std::uint32_t> recorder_state;    // 152   recorder
  std::uint8_t reserved_d[36];                  // 156
  std::atomic<std::uint64_t> discarded;         // 192   producer
  // Threads of this stream's process that found no free ring. Written, with
  // fetch_add, into the ring the process claimed first (a contract addition:
  // a thread without a ring has nowhere of its own to leave that fact).
  std::atomic<std::uint32_t> unserved_threads;  // 200   producer
  std::uint8_t reserved_e[3892];                // 204
};

static_assert(std::atomic<std::uint32_t>::is_always_lock_free &&
              std::atomic<std::uint64_t>::is_always_lock_free);
static_assert(sizeof(std::atomic<std::uint32_t>) == 4 && sizeof(std::atomic<std::uint64_t>) == 8);
static_assert(std::is_standard_layout_v<RingHeader>);
static_assert(sizeof(RingHeader) == kRingHeaderBytes);
static_assert(offsetof(RingHeader, magic) == 0);
static_assert(offsetof(RingHeader, version) == 8);
static_assert(offsetof(RingHeader, header_bytes) == 12);
static_assert(offsetof(RingHeader, capacity_words) == 16);
static_assert(offsetof(RingHeader, stream_number) == 24);
static_assert(offsetof(RingHeader, session_id) == 32);
static_assert(offsetof(RingHeader, process_id) == 40);
static_assert(offsetof(RingHeader, thread_id) == 44);
static_assert(offsetof(RingHeader, thread_kind) == 48);
static_assert(offsetof(RingHeader, reserved_a) == 52);
static_assert(offsetof(RingHeader, finished) == 64);
static_assert(offsetof(RingHeader, producer_state) == 72);
static_assert(offsetof(RingHeader, producer_waiting) == 76);
static_assert(offsetof(RingHeader, reserved_b) == 80);
static_assert(offsetof(RingHeader, drained) == 128);
static_assert(offsetof(RingHeader, wake) == 136);
static_assert(offsetof(RingHeader, reserved_c) == 140);
static_assert(offsetof(RingHeader, heartbeat) == 144);
static_assert(offsetof(RingHeader, recorder_state) == 152);
static_assert(offsetof(RingHeader, reserved_d) == 156);
static_assert(offsetof(RingHeader, discarded) == 192);
static_assert(offsetof(RingHeader, unserved_threads) == 200);
static_assert(offsetof(RingHeader, reserved_e) == 204);

// -- Time ---------------------------------------------------------------------

// The session's event clock: base::TimeTicks in nanoseconds, which is
// CLOCK_UPTIME_RAW on macOS and CLOCK_MONOTONIC on Linux. The heartbeat and
// every wait deadline use it, so a producer and the recorder agree on its age.
[[nodiscard]] inline std::uint64_t RingClockNs() noexcept {
#if defined(__APPLE__)
  return clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
#else
  timespec now{};
  clock_gettime(CLOCK_MONOTONIC, &now);
  return static_cast<std::uint64_t>(now.tv_sec) * 1'000'000'000U +
         static_cast<std::uint64_t>(now.tv_nsec);
#endif
}

// -- Waiting on a word in shared memory --------------------------------------

// Sleeps while `*word == expected`, for at most `timeout_ns` and never less
// than one microsecond. It may return early for any reason: callers recheck
// what they wait for. The word may live in a mapping shared with another
// process. No message and no lock is involved, so a thread that handles
// messages for others can wait here without blocking them.
inline void WaitOnRingWord(std::atomic<std::uint32_t>* word,
                           const std::uint32_t expected,
                           const std::uint64_t timeout_ns) noexcept {
  if (word->load(std::memory_order_acquire) != expected) {
    return;
  }
#if defined(__APPLE__)
  constexpr std::uint32_t kCompareAndWaitShared = 3;
  constexpr std::uint32_t kNoErrno = 0x01000000;
  std::uint64_t microseconds = timeout_ns / 1000U;
  if (microseconds == 0) {
    microseconds = 1;
  }
  if (microseconds > std::numeric_limits<std::uint32_t>::max()) {
    microseconds = std::numeric_limits<std::uint32_t>::max();
  }
  static_cast<void>(__ulock_wait(kCompareAndWaitShared | kNoErrno, word, expected,
                                 static_cast<std::uint32_t>(microseconds)));
#elif defined(__linux__)
  timespec relative{};
  relative.tv_sec = static_cast<time_t>(timeout_ns / 1'000'000'000U);
  relative.tv_nsec = static_cast<long>(timeout_ns % 1'000'000'000U);
  static_cast<void>(syscall(SYS_futex, word, FUTEX_WAIT, expected, &relative, nullptr, 0));
#else
  // No shared wait on this platform: sleep a slice and let the caller recheck.
  timespec relative{0, 200'000};
  nanosleep(&relative, nullptr);
#endif
}

inline void WakeRingWord(std::atomic<std::uint32_t>* word) noexcept {
#if defined(__APPLE__)
  constexpr std::uint32_t kCompareAndWaitShared = 3;
  constexpr std::uint32_t kWakeAll = 0x100;
  constexpr std::uint32_t kNoErrno = 0x01000000;
  static_cast<void>(__ulock_wake(kCompareAndWaitShared | kWakeAll | kNoErrno, word, 0));
#elif defined(__linux__)
  static_cast<void>(
      syscall(SYS_futex, word, FUTEX_WAKE, std::numeric_limits<int>::max(), nullptr, nullptr, 0));
#else
  static_cast<void>(word);
#endif
}

// -- A mapped ring -----------------------------------------------------------

struct RingWords final {
  REB_RING_RAW_PTR_EXCLUSION std::atomic<std::uint64_t>* begin = nullptr;
  REB_RING_RAW_PTR_EXCLUSION std::atomic<std::uint64_t>* end = nullptr;
};

// Where one ring's words are, in a mapping of the whole file. Does not own the
// mapping. Both sides use it.
class RingView final {
 public:
  RingView() = default;

  // False, and nothing attached, unless `base` is a ring of this version whose
  // mapping holds its header and every word.
  [[nodiscard]] bool Attach(void* base, const std::size_t bytes) noexcept {
    header_ = nullptr;
    if (base == nullptr || bytes < kRingHeaderBytes ||
        reinterpret_cast<std::uintptr_t>(base) % alignof(std::uint64_t) != 0) {
      return false;
    }
    auto* header = static_cast<RingHeader*>(base);
    if (!std::equal(std::begin(header->magic), std::end(header->magic), std::begin(kRingMagic)) ||
        header->version != kRingVersion || header->header_bytes != kRingHeaderBytes) {
      return false;
    }
    const std::uint64_t capacity = header->capacity_words;
    if (capacity < kMinRingWords || (capacity & (capacity - 1)) != 0 ||
        capacity > (std::numeric_limits<std::uint64_t>::max() - kRingHeaderBytes) / 8U ||
        bytes < kRingHeaderBytes + capacity * 8U) {
      return false;
    }
    header_ = header;
    capacity_ = capacity;
    words_ = REB_RING_UNSAFE_BUFFERS(reinterpret_cast<std::atomic<std::uint64_t>*>(
        static_cast<std::uint8_t*>(base) + kRingHeaderBytes));
    return true;
  }

  [[nodiscard]] bool attached() const noexcept { return header_ != nullptr; }
  [[nodiscard]] RingHeader& header() const noexcept { return *header_; }
  [[nodiscard]] std::uint64_t capacity() const noexcept { return capacity_; }
  // The slot of absolute word index `word`.
  [[nodiscard]] std::atomic<std::uint64_t>* Slot(const std::uint64_t word) const noexcept {
    return REB_RING_UNSAFE_BUFFERS(words_ + (word & (capacity_ - 1)));
  }
  // The words from `word` to the end of the ring or to `count` words, whichever
  // is first: one contiguous run in the mapping.
  [[nodiscard]] RingWords Run(const std::uint64_t word, const std::uint64_t count) const noexcept {
    std::atomic<std::uint64_t>* const begin = Slot(word);
    const std::uint64_t to_end = capacity_ - (word & (capacity_ - 1));
    const std::uint64_t length = count < to_end ? count : to_end;
    return {begin, REB_RING_UNSAFE_BUFFERS(begin + length)};
  }

  // The file size of a ring of `capacity` words.
  [[nodiscard]] static constexpr std::uint64_t FileBytes(const std::uint64_t capacity) noexcept {
    return kRingHeaderBytes + capacity * 8U;
  }

  // Fills in the recorder-written fields of a zeroed header.
  static void Initialize(void* base,
                         const std::uint64_t capacity,
                         const std::uint64_t stream_number,
                         const std::uint64_t session_id,
                         const std::uint64_t now_ns) noexcept {
    auto* header = static_cast<RingHeader*>(base);
    std::copy(std::begin(kRingMagic), std::end(kRingMagic), header->magic);
    header->version = kRingVersion;
    header->header_bytes = kRingHeaderBytes;
    header->capacity_words = capacity;
    header->stream_number = stream_number;
    header->session_id = session_id;
    header->heartbeat.store(now_ns, std::memory_order_release);
  }

 private:
  REB_RING_RAW_PTR_EXCLUSION RingHeader* header_ = nullptr;
  std::uint64_t capacity_ = 0;
  REB_RING_RAW_PTR_EXCLUSION std::atomic<std::uint64_t>* words_ = nullptr;
};

// -- The producer side --------------------------------------------------------

// Why a producer stopped waiting for room.
enum class GaveUpReason : std::uint32_t {
  kNone = 0,
  kRecorderSilent = 1,       // the recorder's heartbeat is older than 10 seconds
  kNoProgress = 2,           // 30 seconds passed and the recorder drained nothing
  kRecorderSaidStopped = 3,  // the recorder says it stopped for good
  kNotRecording = 4,         // the embedder says waiting is no longer allowed
};

struct WaitPolicy final {
  std::uint64_t heartbeat_stale_ns = kHeartbeatStaleNs;
  std::uint64_t stall_budget_ns = kStallBudgetNs;
  std::uint64_t slice_ns = kWaitSliceNs;
  // A grant of room is at least this many words (or all the room a smaller
  // ring has), so the recorder's drain of a few words does not wake the
  // producer for each of them. 0 chooses a sixteenth of the ring.
  std::uint64_t minimum_grant_words = 0;
  // Asked before each wait slice. False ends the wait by giving up, so a thread
  // waits only while the embedder still allows it: the renderer passes the
  // complete recording check, and the stream gives up the moment that mode ends.
  bool (*keep_waiting)() noexcept = nullptr;
};

// The writing end of one ring, shaped like v8::NativeRecordingSink
// (include/v8-native-recording.h): V8 release-stores the count of finished
// words into `finished_words()` and asks `MoreWords` for room. The word at
// index `finished` is always readable and holds the decisions taken since.
class RingProducer final {
 public:
  RingProducer() = default;

  // Takes a free ring for the calling thread: the one compare-and-swap that
  // lets threads of one process share a pool of pre-granted rings with no
  // message. The process id is the claim: 0 means free. A thread killed after
  // it and before `producer_state` is set leaves a stream with no words, which
  // the recorder reports as a lost start rather than as nothing.
  [[nodiscard]] static bool TryClaim(const RingView& ring,
                                     const std::uint32_t process_id,
                                     const std::uint32_t thread_id,
                                     const std::uint32_t thread_kind) noexcept {
    RingHeader& header = ring.header();
    std::uint32_t expected = 0;
    if (!header.process_id.compare_exchange_strong(expected, process_id, std::memory_order_acq_rel,
                                                   std::memory_order_acquire)) {
      return false;
    }
    header.thread_id.store(thread_id, std::memory_order_relaxed);
    header.thread_kind.store(thread_kind, std::memory_order_relaxed);
    header.producer_state.store(kProducerWriting, std::memory_order_release);
    return true;
  }

  // Threads that found no free ring say so in a ring their process holds.
  // `count` is more than one when threads were counted before the process held
  // a ring at all.
  static void RecordUnserved(const RingView& claimed_ring, const std::uint32_t count = 1) noexcept {
    claimed_ring.header().unserved_threads.fetch_add(count, std::memory_order_release);
  }

  // Starts producing into a ring this thread claimed.
  void Start(const RingView& ring, const WaitPolicy& policy) noexcept {
    ring_ = ring;
    policy_ = policy;
    if (policy_.minimum_grant_words == 0) {
      policy_.minimum_grant_words = ring_.capacity() / 16U;
    }
    if (policy_.minimum_grant_words < 1) {
      policy_.minimum_grant_words = 1;
    }
    if (policy_.minimum_grant_words > ring_.capacity()) {
      policy_.minimum_grant_words = ring_.capacity();
    }
    waited_ns_ = 0;
    gave_up_ = GaveUpReason::kNone;
  }

  [[nodiscard]] std::atomic<std::uint64_t>* finished_words() const noexcept {
    return &ring_.header().finished;
  }

  // Room for the words from absolute index `word` on, as one run in the ring.
  // The producer may write word `i` only while `i < drained + capacity`, so
  // this waits until at least the minimum grant is free. An empty answer means
  // the producer gave up: it has stored `finished = word` and state 3, so the
  // stream is exactly `word` words long, and `gave_up()` says why.
  [[nodiscard]] RingWords MoreWords(const std::uint64_t word) noexcept {
    RingHeader& header = ring_.header();
    // A recorder that stopped for good drains nothing more, so words stored now
    // would only be lost: the stream ends here and says so.
    if (header.recorder_state.load(std::memory_order_acquire) != kRecorderStoring) {
      return GiveUp(word, GaveUpReason::kRecorderSaidStopped);
    }
    std::uint64_t drained = header.drained.load(std::memory_order_acquire);
    const std::uint64_t capacity = ring_.capacity();
    // A run must hold the word that is about to become the one in progress, so
    // it is never granted less than one word. The recorder never advances
    // `drained` past `finished`, so `word >= drained` holds.
    if (word - drained < capacity && capacity - (word - drained) >= policy_.minimum_grant_words) {
      return Grant(word, drained);
    }
    return Wait(word);
  }

  // The stream ended normally: V8 has finished it and stored the final count.
  void MarkEnded() noexcept {
    // A producer that gave up stays in state 3: the stream is whole only up to
    // the words it stored before it stopped waiting.
    if (gave_up_ != GaveUpReason::kNone) {
      return;
    }
    ring_.header().producer_state.store(kProducerEnded, std::memory_order_release);
    ring_.header().producer_waiting.store(0, std::memory_order_relaxed);
  }

  // The stream could not start (V8 refused the sink): says so as a stream that
  // gave up, so the recorder reports the loss at once instead of when this
  // process ends.
  void Abandon() noexcept {
    static_cast<void>(GiveUp(ring_.header().finished.load(std::memory_order_acquire),
                             GaveUpReason::kNotRecording));
  }

  // Words the isolate produced after the stream ended, or after it gave up.
  void SetDiscarded(const std::uint64_t words) noexcept {
    ring_.header().discarded.store(words, std::memory_order_release);
  }

  [[nodiscard]] GaveUpReason gave_up() const noexcept { return gave_up_; }
  [[nodiscard]] std::uint64_t waited_ns() const noexcept { return waited_ns_; }
  [[nodiscard]] const RingView& ring() const noexcept { return ring_; }

 private:
  [[nodiscard]] RingWords Grant(const std::uint64_t word,
                                const std::uint64_t drained) const noexcept {
    return ring_.Run(word, drained + ring_.capacity() - word);
  }

  [[nodiscard]] RingWords GiveUp(const std::uint64_t word, const GaveUpReason reason) noexcept {
    RingHeader& header = ring_.header();
    // V8 stores the same count right after it sees the empty answer. Storing it
    // first keeps the order the recorder relies on: when it reads state 3, the
    // count it reads next is the final one.
    header.finished.store(word, std::memory_order_release);
    header.producer_waiting.store(0, std::memory_order_relaxed);
    header.producer_state.store(kProducerGaveUp, std::memory_order_release);
    gave_up_ = reason;
    return {};
  }

  [[nodiscard]] RingWords Wait(const std::uint64_t word) noexcept {
    RingHeader& header = ring_.header();
    const std::uint64_t capacity = ring_.capacity();
    const std::uint64_t started = RingClockNs();
    std::uint64_t progress_at = started;
    std::uint64_t last_drained = header.drained.load(std::memory_order_acquire);
    for (;;) {
      const std::uint32_t wake = header.wake.load(std::memory_order_acquire);
      header.producer_waiting.store(1, std::memory_order_seq_cst);
      const std::uint64_t drained = header.drained.load(std::memory_order_seq_cst);
      if (word - drained < capacity && capacity - (word - drained) >= policy_.minimum_grant_words) {
        header.producer_waiting.store(0, std::memory_order_relaxed);
        waited_ns_ += RingClockNs() - started;
        return Grant(word, drained);
      }
      const std::uint64_t now = RingClockNs();
      if (drained != last_drained) {
        last_drained = drained;
        progress_at = now;
      }
      const std::uint64_t spent = waited_ns_ + (now - started);
      if (header.recorder_state.load(std::memory_order_acquire) != kRecorderStoring) {
        waited_ns_ = spent;
        return GiveUp(word, GaveUpReason::kRecorderSaidStopped);
      }
      if (now - progress_at >= policy_.stall_budget_ns) {
        waited_ns_ = spent;
        return GiveUp(word, GaveUpReason::kNoProgress);
      }
      if (policy_.keep_waiting != nullptr && !policy_.keep_waiting()) {
        waited_ns_ = spent;
        return GiveUp(word, GaveUpReason::kNotRecording);
      }
      const std::uint64_t beat = header.heartbeat.load(std::memory_order_acquire);
      if (now > beat && now - beat >= policy_.heartbeat_stale_ns) {
        waited_ns_ = spent;
        return GiveUp(word, GaveUpReason::kRecorderSilent);
      }
      std::uint64_t slice = policy_.slice_ns;
      if (policy_.stall_budget_ns - (now - progress_at) < slice) {
        slice = policy_.stall_budget_ns - (now - progress_at);
      }
      WaitOnRingWord(&header.wake, wake, slice);
    }
  }

  RingView ring_;
  WaitPolicy policy_;
  std::uint64_t waited_ns_ = 0;
  GaveUpReason gave_up_ = GaveUpReason::kNone;
};

// -- The recorder side --------------------------------------------------------

// What the recorder reads of a ring in one look. The state is read before the
// count: a producer stores the final count before it stores state 2 or 3, so a
// reader that sees one of those states sees the final count.
struct RingObservation final {
  std::uint32_t producer_state = kProducerFree;
  std::uint64_t finished = 0;
  std::uint64_t drained = 0;
};

class RingConsumer final {
 public:
  explicit RingConsumer(const RingView& ring) : ring_(ring) {}

  [[nodiscard]] RingObservation Observe() const noexcept {
    RingHeader& header = ring_.header();
    RingObservation seen;
    seen.drained = header.drained.load(std::memory_order_relaxed);
    seen.producer_state = header.producer_state.load(std::memory_order_acquire);
    seen.finished = header.finished.load(std::memory_order_acquire);
    return seen;
  }

  // Frees the words below `drained` for the producer and wakes it if it waits.
  // `drained` only grows and never passes `finished`.
  void Advance(const std::uint64_t drained) const noexcept {
    RingHeader& header = ring_.header();
    header.drained.store(drained, std::memory_order_release);
    header.wake.fetch_add(1, std::memory_order_seq_cst);
    if (header.producer_waiting.load(std::memory_order_seq_cst) != 0) {
      WakeRingWord(&header.wake);
    }
  }

  void Beat(const std::uint64_t now_ns) const noexcept {
    ring_.header().heartbeat.store(now_ns, std::memory_order_release);
  }

  // Says the recorder stopped for good (the session ended or the disk is
  // full), so a producer waiting for room gives up at once instead of after the
  // heartbeat goes stale. A recorder that starts again for the same rings says
  // `kRecorderStoring`.
  void SetRecorderState(const std::uint32_t state) const noexcept {
    RingHeader& header = ring_.header();
    header.recorder_state.store(state, std::memory_order_release);
    if (state != kRecorderStoring) {
      header.wake.fetch_add(1, std::memory_order_seq_cst);
      WakeRingWord(&header.wake);
    }
  }

  // The word in progress of a producer that can store nothing more, for the
  // recorder to keep as the last word of the stream. Always the word, whatever
  // it holds: the recorder does not read records, and only a reader can judge
  // it (the contract's "Shared ring"). It is the real word, a branch word with
  // decisions or a header, or the 1 V8 prepares in each slot before the real
  // word, or 0 when the producer was killed before its first.
  [[nodiscard]] std::uint64_t InProgressWord(const std::uint64_t finished) const noexcept {
    return ring_.Slot(finished)->load(std::memory_order_acquire);
  }

 private:
  RingView ring_;
};

}  // namespace reb::recording

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_RECORDING_RING_H_
