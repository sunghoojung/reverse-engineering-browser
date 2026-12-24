#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

#include <poll.h>

#include <algorithm>
#include <array>
#include <cerrno>
#include <charconv>
#include <chrono>
#include <csignal>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <limits>
#include <memory>
#include <span>
#include <string>
#include <string_view>
#include <utility>

#include "../local_resources.hpp"
#include "../stop_record.hpp"
#include "../stop_signal.hpp"
#include "reb/capture_stream_end.hpp"
#include "reb/event.hpp"
#include "reb/event_broker.hpp"
#include "reb/evidence_guard.hpp"
#include "reb/local_ipc.hpp"
#include "reb/origin_trace.hpp"
#include "reb/request_signal_profile.hpp"

namespace {

using reb::services::ScopedDescriptor;
using reb::services::ScopedSocketPath;
using reb::services::StopSignal;

constexpr std::size_t kSocketEventBatchCapacity = 256;
// Written events are synced to the medium at least this often while capture
// runs, so a power cut loses at most about a second of an otherwise intact
// store. fsync is cheap against a page cache (0.04 to 0.12 ms for a 4 KiB
// append, measured); F_FULLFSYNC costs milliseconds to seconds, so it runs
// once, at the end.
constexpr std::uint64_t kSyncIntervalNs = 1'000'000'000ULL;
// What a stop signal or the session deadline still reads from a connected
// browser: everything, until the browser closes the connection. The browser
// sends its stream end records while it shuts down, after the signal that
// ends the session has reached the broker, so a pause in the stream proves
// nothing and there is no quiet period: only the browser closing its end shows
// that nothing more is coming. The bound only keeps a browser that never
// closes from holding the broker for good. It is longer than the launcher's
// grace for the browser (kBrowserStopGraceSeconds in
// scripts/live-session/cleanup.sh, 20 s, after which the launcher kills it
// and the connection closes) so a slow Chromium shutdown, which tears down its
// renderers and flushes its profile before it exits, is read to its end. A
// session that is ended by signalling the browser and the broker together is
// bounded by this alone. `--drain-seconds` shortens it for tests.
constexpr std::uint64_t kDefaultDrainSeconds = 30;
// A stop that leaves the browser running (SIGUSR1 from the stop-capture
// request) ends capture without the browser going away, so it has no final
// counts to send and nothing marks the end of its stream. The broker reads
// what the browser had already sent, until the connection closes, 250 ms pass
// with nothing to read or this bound. A browser still connected afterwards is
// a drain that did not complete because the capture was stopped, not the
// browser, and the verdict names it as an exclusion.
constexpr std::uint64_t kCaptureStopBoundNs = 2'000'000'000ULL;
constexpr std::uint64_t kCaptureStopQuietNs = 250'000'000ULL;
// The session deadline is known to the browser too, so it can end its streams
// at the deadline (reason session_expired) and keep the connection. The broker
// waits for those end records for this long after the deadline, the same
// allowance a record's own time gets (SessionPolicy::kExpiryAllowanceNs), and
// stops waiting 250 ms after the last end record it read.
constexpr std::uint64_t kDeadlineEndBoundNs = reb::SessionPolicy::kExpiryAllowanceNs;

struct Options final {
  std::string store_path;
  std::string trace_store_path;
  std::string signal_store_path;
  std::string socket_path;
  std::string token_path;
  std::size_t capacity = 10'000;
  std::uint64_t session_id = 0;
  std::uint64_t category_mask = 0;
  std::uint64_t duration_seconds = 0;
  // 0 means kDefaultDrainSeconds.
  std::uint64_t drain_seconds = 0;
};

void PrintUsage(const char* program) {
  std::cerr << "Usage: " << program
            << " --store PATH [--trace-store PATH] [--signal-store PATH] [--capacity COUNT]\n"
            << "       " << program
            << " --store PATH --socket PATH --token-file PATH --session-id ID"
               " --category-mask MASK --duration-seconds SECONDS"
               " [--trace-store PATH] [--signal-store PATH] [--capacity COUNT]"
               " [--drain-seconds SECONDS]\n";
}

template <typename Integer>
bool ParseInteger(const std::string_view value, Integer& result) {
  const char* const begin = value.data();
  const char* const end = begin + value.size();
  const auto parsed = std::from_chars(begin, end, result);
  return parsed.ec == std::errc{} && parsed.ptr == end && result > 0;
}

bool ParseOptions(const int argc, char* argv[], Options& options) {
  for (int index = 1; index < argc; ++index) {
    const std::string_view argument(argv[index]);
    if (argument == "--store" && index + 1 < argc) {
      options.store_path = argv[++index];
    } else if (argument == "--trace-store" && index + 1 < argc) {
      options.trace_store_path = argv[++index];
    } else if (argument == "--signal-store" && index + 1 < argc) {
      options.signal_store_path = argv[++index];
    } else if (argument == "--socket" && index + 1 < argc) {
      options.socket_path = argv[++index];
    } else if (argument == "--token-file" && index + 1 < argc) {
      options.token_path = argv[++index];
    } else if (argument == "--session-id" && index + 1 < argc) {
      if (!ParseInteger<std::uint64_t>(argv[++index], options.session_id)) {
        return false;
      }
    } else if (argument == "--capacity" && index + 1 < argc) {
      if (!ParseInteger<std::size_t>(argv[++index], options.capacity)) {
        return false;
      }
    } else if (argument == "--category-mask" && index + 1 < argc) {
      if (!ParseInteger<std::uint64_t>(argv[++index], options.category_mask)) {
        return false;
      }
    } else if (argument == "--duration-seconds" && index + 1 < argc) {
      if (!ParseInteger<std::uint64_t>(argv[++index], options.duration_seconds)) {
        return false;
      }
    } else if (argument == "--drain-seconds" && index + 1 < argc) {
      if (!ParseInteger<std::uint64_t>(argv[++index], options.drain_seconds)) {
        return false;
      }
    } else {
      return false;
    }
  }

  std::error_code path_error;
  const std::filesystem::path event_store_path =
      std::filesystem::weakly_canonical(options.store_path, path_error);
  if (path_error) {
    return false;
  }
  const std::filesystem::path trace_store_path =
      options.trace_store_path.empty()
          ? std::filesystem::path{}
          : std::filesystem::weakly_canonical(options.trace_store_path, path_error);
  const std::filesystem::path signal_store_path =
      options.signal_store_path.empty()
          ? std::filesystem::path{}
          : std::filesystem::weakly_canonical(options.signal_store_path, path_error);
  if (options.store_path.empty() || path_error ||
      (!trace_store_path.empty() && trace_store_path == event_store_path) ||
      (!signal_store_path.empty() && signal_store_path == event_store_path) ||
      (!signal_store_path.empty() && signal_store_path == trace_store_path)) {
    return false;
  }
  const bool any_socket_option = !options.socket_path.empty() || !options.token_path.empty() ||
                                 options.session_id != 0 || options.category_mask != 0 ||
                                 options.duration_seconds != 0;
  const bool all_socket_options = !options.socket_path.empty() && !options.token_path.empty() &&
                                  options.session_id != 0 && options.category_mask != 0 &&
                                  options.duration_seconds != 0;
  return (!any_socket_option || all_socket_options) &&
         (options.drain_seconds == 0 || !options.socket_path.empty()) &&
         (options.category_mask & ~reb::kAllEventCategoryMask) == 0 &&
         options.duration_seconds <= std::numeric_limits<std::uint64_t>::max() / 1'000'000'000ULL &&
         options.drain_seconds <= std::numeric_limits<std::uint64_t>::max() / 1'000'000'000ULL;
}

std::uint64_t DrainBoundNs(const Options& options) noexcept {
  return (options.drain_seconds != 0 ? options.drain_seconds : kDefaultDrainSeconds) *
         1'000'000'000ULL;
}

std::uint64_t MonotonicTimeNs() noexcept {
  return static_cast<std::uint64_t>(std::chrono::duration_cast<std::chrono::nanoseconds>(
                                        std::chrono::steady_clock::now().time_since_epoch())
                                        .count());
}

int MillisecondsUntil(const std::uint64_t deadline_ns) noexcept {
  const std::uint64_t now = MonotonicTimeNs();
  if (now >= deadline_ns) {
    return 0;
  }
  const std::uint64_t remaining_ns = deadline_ns - now;
  const std::uint64_t remaining_ms =
      remaining_ns / 1'000'000ULL + (remaining_ns % 1'000'000ULL != 0 ? 1ULL : 0ULL);
  return static_cast<int>(std::min<std::uint64_t>(
      remaining_ms, static_cast<std::uint64_t>(std::numeric_limits<int>::max())));
}

// The session's whole time from now, or never when the clock cannot count it.
std::uint64_t SessionDeadline(const Options& options) noexcept {
  const std::uint64_t duration_ns = options.duration_seconds * 1'000'000'000ULL;
  const std::uint64_t now = MonotonicTimeNs();
  return duration_ns > std::numeric_limits<std::uint64_t>::max() - now
             ? std::numeric_limits<std::uint64_t>::max()
             : now + duration_ns;
}

// Until a browser has connected, the deadline is how long the broker waits for
// one.
bool MakeSessionPolicy(const Options& options, reb::SessionPolicy& policy) noexcept {
  if (options.socket_path.empty()) {
    return true;
  }
  const std::uint64_t deadline_ns = SessionDeadline(options);
  if (deadline_ns == std::numeric_limits<std::uint64_t>::max()) {
    return false;
  }
  policy = {.category_mask = options.category_mask, .expires_at_monotonic_ns = deadline_ns};
  return true;
}

// The three stores, what the broker has written to each, and the first
// failure. The stop record reports these, because a service whose disk filled
// cannot be asked afterwards why it stopped.
struct Outputs final {
  Outputs(reb::EventBroker& event_broker, reb::EvidenceFile& event_store)
      : broker(event_broker), store(event_store) {}

  reb::EventBroker& broker;
  reb::EvidenceFile& store;
  reb::OriginTraceIndex* trace_index = nullptr;
  reb::EvidenceFile* trace_store = nullptr;
  reb::RequestSignalProfileIndex* signal_index = nullptr;
  reb::EvidenceFile* signal_store = nullptr;
  std::string event_json;
  // Lines handed to each store. A line the kernel then refused is counted as
  // well: the stop record also says how long the file really is.
  std::uint64_t event_lines = 0;
  std::uint64_t trace_lines = 0;
  std::uint64_t signal_lines = 0;
  std::uint64_t last_sync_ns = 0;
  bool unsynced = false;
  // The first store that failed and the errno it failed with.
  const char* failed_store = nullptr;
  int failed_errno = 0;

  void Failed(const char* const name, const reb::EvidenceFile& file) {
    if (failed_store == nullptr) {
      failed_store = name;
      failed_errno = file.LastError() != 0 ? file.LastError() : EIO;
    }
  }
};

bool StoreEvent(Outputs& out, const reb::EventRecord& event) {
  reb::EventRecord refusal;
  const reb::IngestStatus status = out.broker.Ingest(event, &refusal);
  if (status == reb::IngestStatus::kRefused) {
    // The refusal is evidence of the loss, not an observation, so it feeds
    // neither cold-path index.
    reb::WriteEventJson(refusal, out.event_json);
    out.store << out.event_json << '\n';
    ++out.event_lines;
    if (!out.store) {
      out.Failed("events", out.store);
      std::cerr << "Unable to write event store\n";
      return false;
    }
    return true;
  }
  if (status != reb::IngestStatus::kAccepted) {
    return true;
  }
  reb::WriteEventJson(event, out.event_json);
  out.store << out.event_json << '\n';
  ++out.event_lines;
  if (!out.store) {
    out.Failed("events", out.store);
    std::cerr << "Unable to write event store\n";
    return false;
  }
  if (out.trace_index && out.trace_store) {
    const reb::OriginTraceEdgeBatch edges = out.trace_index->Ingest(event);
    for (const reb::OriginTraceEdge& edge : edges.edges) {
      *out.trace_store << reb::OriginTraceEdgeToJson(edge) << '\n';
      ++out.trace_lines;
    }
    if (!*out.trace_store) {
      out.Failed("origin_trace", *out.trace_store);
      std::cerr << "Unable to write origin trace store\n";
      return false;
    }
  }
  if (out.signal_index && out.signal_store) {
    const std::optional<reb::RequestSignalProfile> profile = out.signal_index->Ingest(event);
    if (profile) {
      *out.signal_store << reb::RequestSignalProfileToJson(*profile) << '\n';
      ++out.signal_lines;
    }
    if (!*out.signal_store) {
      out.Failed("request_signals", *out.signal_store);
      std::cerr << "Unable to write request signal profile store\n";
      return false;
    }
  }
  return true;
}

bool FlushStores(Outputs& out) {
  out.store.flush();
  if (!out.store) {
    out.Failed("events", out.store);
    std::cerr << "Unable to write event store\n";
    return false;
  }
  if (out.trace_store) {
    out.trace_store->flush();
    if (!*out.trace_store) {
      out.Failed("origin_trace", *out.trace_store);
      std::cerr << "Unable to write origin trace store\n";
      return false;
    }
  }
  if (out.signal_store) {
    out.signal_store->flush();
    if (!*out.signal_store) {
      out.Failed("request_signals", *out.signal_store);
      std::cerr << "Unable to write request signal profile store\n";
      return false;
    }
  }
  out.unsynced = true;
  return true;
}

// fsync of every store, and with `full` the drive's cache too. A failed sync is
// a store failure: the bytes were written but may not be on the medium. The
// result is the weakest level any store reached.
reb::services::SyncLevel SyncStores(Outputs& out, const bool full) {
  using reb::services::SyncLevel;
  SyncLevel level = SyncLevel::kFull;
  const auto sync = [&](reb::EvidenceFile* file, const char* name) {
    if (file == nullptr) {
      return;
    }
    const SyncLevel reached = reb::services::DurableSync(file->Descriptor(), full);
    if (reached == SyncLevel::kFailed && out.failed_store == nullptr) {
      out.failed_store = name;
      out.failed_errno = errno != 0 ? errno : EIO;
    }
    level = std::min(level, reached);
  };
  sync(&out.store, "events");
  sync(out.trace_store, "origin_trace");
  sync(out.signal_store, "request_signals");
  out.last_sync_ns = MonotonicTimeNs();
  out.unsynced = level == SyncLevel::kFailed;
  return level;
}

// The periodic sync: no more than kSyncIntervalNs after data was written.
bool SyncIfDue(Outputs& out) {
  if (!out.unsynced || MonotonicTimeNs() - out.last_sync_ns < kSyncIntervalNs) {
    return true;
  }
  return SyncStores(out, false) != reb::services::SyncLevel::kFailed;
}

// Why ingest ended, in the words of the stop record.
enum class Ending {
  kEndOfStream,
  kStopSignal,
  kSessionExpired,
  kStoreWriteError,
  kReadError,
  kAuthenticationRejected,
  kSessionMismatch,
  kTruncatedInput,
};

const char* EndingName(const Ending ending) noexcept {
  switch (ending) {
    case Ending::kEndOfStream:
      return "end_of_stream";
    case Ending::kStopSignal:
      return "stop_signal";
    case Ending::kSessionExpired:
      return "session_expired";
    case Ending::kStoreWriteError:
      return "store_write_error";
    case Ending::kReadError:
      return "read_error";
    case Ending::kAuthenticationRejected:
      return "authentication_rejected";
    case Ending::kSessionMismatch:
      return "session_mismatch";
    case Ending::kTruncatedInput:
      return "truncated_input";
  }
  return "read_error";
}

// An ending the broker reached by itself, with nothing wrong in it. The others
// leave a store that may be missing what the producer sent.
bool IsCleanEnding(const Ending ending) noexcept {
  return ending == Ending::kEndOfStream || ending == Ending::kStopSignal ||
         ending == Ending::kSessionExpired;
}

// Why a drain ran: the session is ending and the browser goes with it
// (SIGTERM, SIGINT), capture was stopped while the browser carries on
// (SIGUSR1), or the session's deadline passed.
enum class DrainKind { kSessionEnd, kCaptureStop, kDeadline };

const char* DrainKindName(const DrainKind kind) noexcept {
  switch (kind) {
    case DrainKind::kSessionEnd:
      return "session_end";
    case DrainKind::kCaptureStop:
      return "capture_stop";
    case DrainKind::kDeadline:
      return "deadline";
  }
  return "session_end";
}

struct Outcome final {
  Ending ending = Ending::kEndOfStream;
  bool connected = false;
  // Whether a stop or the deadline read the rest of what the browser had sent.
  bool drain_attempted = false;
  bool drain_completed = true;
  DrainKind drain_kind = DrainKind::kSessionEnd;
  // The drain ended because its wait passed with the browser still connected
  // and nothing half read, not because a read failed.
  bool drain_browser_open = false;
  std::uint64_t drained_records = 0;
  // Stream end records read while draining, which the browser sent at the stop.
  std::uint64_t drained_stream_ends = 0;
  // Whether a stream already ended at the browser's own deadline, which lies a
  // moment before the broker's.
  bool ended_at_deadline = false;
  // Records read from the browser's connection, whatever became of them, and
  // the bytes of a record that the connection ended in the middle of. A
  // browser that connected and delivered nothing reads as zero here.
  std::uint64_t records_received = 0;
  std::uint64_t partial_bytes = 0;
  std::string detail;
};

Outcome StoreFailed(Outputs& out, Outcome outcome) {
  outcome.ending = Ending::kStoreWriteError;
  outcome.detail = std::string(out.failed_store ? out.failed_store : "events") + ": " +
                   std::strerror(out.failed_errno != 0 ? out.failed_errno : EIO);
  return outcome;
}

Outcome IngestStandardInput(Outputs& out) {
  Outcome outcome;
  reb::EventRecord event{};
  while (std::cin.read(reinterpret_cast<char*>(&event), sizeof(event))) {
    if (!StoreEvent(out, event)) {
      return StoreFailed(out, outcome);
    }
  }
  if (std::cin.gcount() != 0) {
    std::cerr << "Truncated native event record received\n";
    static_cast<void>(FlushStores(out));
    outcome.ending = Ending::kTruncatedInput;
    outcome.detail = "a record ended before its 320 bytes";
    return outcome;
  }
  if (!FlushStores(out)) {
    return StoreFailed(out, outcome);
  }
  return outcome;
}

enum class TimedReadStatus {
  kComplete,
  kEndOfFile,
  kExpired,
  kStopped,
  kError,
};

// Waits for `descriptor`. With `honor_stop` a stop request ends the wait at
// once, as it does everywhere else; the drain after a stop must not, or it
// would end before it read anything.
StopSignal::Wait WaitReadable(const int descriptor, const int timeout_ms, const bool honor_stop) {
  if (honor_stop) {
    return StopSignal::Readable(descriptor, timeout_ms);
  }
  pollfd wait{descriptor, static_cast<short>(POLLIN), 0};
  const int ready = poll(&wait, 1, timeout_ms);
  if (ready > 0) {
    return StopSignal::Wait::kReady;
  }
  if (ready == 0) {
    return StopSignal::Wait::kTimedOut;
  }
  return errno == EINTR ? StopSignal::Wait::kInterrupted : StopSignal::Wait::kFailed;
}

// Reads exactly `output.size()` bytes. `offset` is the caller's, so a read a
// stop interrupted can be taken up again where it left off.
TimedReadStatus ReadExactUntil(const int descriptor,
                               const std::span<std::byte> output,
                               const std::uint64_t deadline_ns,
                               std::string& error,
                               std::size_t& offset,
                               const bool honor_stop = true) {
  while (offset < output.size()) {
    const StopSignal::Wait wait =
        WaitReadable(descriptor, MillisecondsUntil(deadline_ns), honor_stop);
    if (wait == StopSignal::Wait::kStopped) {
      return TimedReadStatus::kStopped;
    }
    if (wait == StopSignal::Wait::kTimedOut) {
      return TimedReadStatus::kExpired;
    }
    if (wait == StopSignal::Wait::kInterrupted) {
      continue;
    }
    if (wait == StopSignal::Wait::kFailed) {
      error = std::string("socket poll failed: ") + std::strerror(errno);
      return TimedReadStatus::kError;
    }

    const ssize_t count = read(descriptor, output.data() + offset, output.size() - offset);
    if (count > 0) {
      offset += static_cast<std::size_t>(count);
      continue;
    }
    if (count < 0 && errno == EINTR) {
      continue;
    }
    if (count == 0 && offset == 0) {
      return TimedReadStatus::kEndOfFile;
    }
    error = count == 0 ? "unexpected end of stream"
                       : std::string("socket read failed: ") + std::strerror(errno);
    return TimedReadStatus::kError;
  }
  return TimedReadStatus::kComplete;
}

class SocketEventReader final {
 public:
  // `deadline_ns` ends the wait with kExpired, which is a timeout and not
  // always the session's deadline: the caller compares the clock.
  TimedReadStatus ReadBatch(const int descriptor,
                            const std::span<reb::EventRecord> output,
                            const std::uint64_t deadline_ns,
                            std::size_t& event_count,
                            std::string& error,
                            const bool honor_stop = true) {
    event_count = 0;
    while (buffered_bytes_ < sizeof(reb::EventRecord)) {
      const StopSignal::Wait wait =
          WaitReadable(descriptor, MillisecondsUntil(deadline_ns), honor_stop);
      if (wait == StopSignal::Wait::kStopped) {
        return TimedReadStatus::kStopped;
      }
      if (wait == StopSignal::Wait::kTimedOut) {
        return TimedReadStatus::kExpired;
      }
      if (wait == StopSignal::Wait::kInterrupted) {
        continue;
      }
      if (wait == StopSignal::Wait::kFailed) {
        error = std::string("socket poll failed: ") + std::strerror(errno);
        return TimedReadStatus::kError;
      }

      const ssize_t count =
          read(descriptor, bytes_.data() + buffered_bytes_, bytes_.size() - buffered_bytes_);
      if (count > 0) {
        buffered_bytes_ += static_cast<std::size_t>(count);
        continue;
      }
      if (count < 0 && errno == EINTR) {
        continue;
      }
      if (count == 0 && buffered_bytes_ == 0) {
        return TimedReadStatus::kEndOfFile;
      }
      error = count == 0 ? "unexpected end of stream"
                         : std::string("socket read failed: ") + std::strerror(errno);
      return TimedReadStatus::kError;
    }

    event_count = std::min(output.size(), buffered_bytes_ / sizeof(reb::EventRecord));
    const std::size_t consumed_bytes = event_count * sizeof(reb::EventRecord);
    std::memcpy(output.data(), bytes_.data(), consumed_bytes);
    buffered_bytes_ -= consumed_bytes;
    if (buffered_bytes_ != 0) {
      std::memmove(bytes_.data(), bytes_.data() + consumed_bytes, buffered_bytes_);
    }
    return TimedReadStatus::kComplete;
  }

  // Bytes read that do not yet make a whole record.
  [[nodiscard]] std::size_t BufferedBytes() const noexcept { return buffered_bytes_; }

 private:
  std::array<std::byte, sizeof(reb::EventRecord) * kSocketEventBatchCapacity> bytes_{};
  std::size_t buffered_bytes_ = 0;
};

// Whether the record ends a stream because the browser reached its deadline.
bool EndedAtDeadline(const reb::EventRecord& event) noexcept {
  reb::CaptureStreamEndPayload end;
  return reb::IsValidCaptureStreamEnd(event) &&
         reb::DecodeCaptureStreamEndPayload(
             std::span(event.inline_payload).first(reb::kCaptureStreamEndPayloadSize), end) &&
         end.reason == reb::CaptureStreamEndReason::kSessionExpired;
}

enum class BatchResult { kStored, kSessionMismatch, kStoreFailed };

BatchResult StoreBatch(Outputs& out,
                       const Options& options,
                       const std::span<const reb::EventRecord> events) {
  for (std::size_t index = 0; index < events.size(); ++index) {
    const reb::EventRecord& event = events[index];
    if (event.header.session_id != options.session_id) {
      std::cerr << "Event session does not match authenticated broker session\n";
      if (index != 0) {
        static_cast<void>(FlushStores(out));
      }
      return BatchResult::kSessionMismatch;
    }
    if (!StoreEvent(out, event)) {
      return BatchResult::kStoreFailed;
    }
  }
  return FlushStores(out) ? BatchResult::kStored : BatchResult::kStoreFailed;
}

// Reads what a connected browser sends after a stop or the deadline, through
// the same validation and store path as any batch, so its last records and its
// stream-end accounting are not lost to the timing of a signal. Ends when the
// browser closes the connection having sent whole records only (complete).
// Anything else is not: the bound passes with the browser still connected, a
// read fails, the connection ends inside a record, or a record cannot be
// stored. A partial record left in the buffer is reported in bytes.
//
// How long it waits depends on why it runs. A session end waits for the
// browser to close, up to the drain bound. A capture stop reads what is
// already there and stops after a quiet moment. A deadline waits for the
// stream end records the browser writes at its own deadline: unless one came
// before the drain, the first can take until the bound, and the drain ends
// 250 ms after the last one.
void Drain(const int descriptor,
           const Options& options,
           const DrainKind kind,
           SocketEventReader& reader,
           Outputs& out,
           Outcome& outcome) {
  outcome.drain_attempted = true;
  outcome.drain_kind = kind;
  const bool until_closed = kind == DrainKind::kSessionEnd;
  const std::uint64_t bound =
      MonotonicTimeNs() + (until_closed                   ? DrainBoundNs(options)
                           : kind == DrainKind::kDeadline ? kDeadlineEndBoundNs
                                                          : kCaptureStopBoundNs);
  std::array<reb::EventRecord, kSocketEventBatchCapacity> events{};
  std::string error;
  for (;;) {
    if (MonotonicTimeNs() >= bound) {
      outcome.drain_completed = false;
      outcome.drain_browser_open = true;
      outcome.detail = until_closed
                           ? "the browser did not close the connection before the drain bound"
                           : "the browser was still connected when capture stopped";
      break;
    }
    std::size_t count = 0;
    const std::uint64_t now = MonotonicTimeNs();
    // A deadline drain that has read no end record yet waits as long as it may.
    const bool waiting_for_first_end = kind == DrainKind::kDeadline &&
                                       outcome.drained_stream_ends == 0 &&
                                       !outcome.ended_at_deadline;
    const TimedReadStatus status = reader.ReadBatch(
        descriptor, events,
        until_closed || waiting_for_first_end ? bound : std::min(bound, now + kCaptureStopQuietNs),
        count, error, false);
    if (status == TimedReadStatus::kEndOfFile) {
      break;
    }
    if (status == TimedReadStatus::kExpired) {
      // The browser is still connected: whatever it sends next is not read.
      outcome.drain_completed = false;
      outcome.drain_browser_open = true;
      outcome.detail = until_closed
                           ? "the browser did not close the connection before the drain bound"
                           : "the browser was still connected when capture stopped";
      break;
    }
    if (status == TimedReadStatus::kError) {
      std::cerr << "Unable to read native event while draining: " << error << '\n';
      outcome.drain_completed = false;
      outcome.detail = error;
      break;
    }
    if (status != TimedReadStatus::kComplete) {
      continue;
    }
    outcome.drained_records += count;
    outcome.records_received += count;
    for (std::size_t index = 0; index < count; ++index) {
      if (events[index].header.type == reb::EventType::kCaptureStreamEnd) {
        ++outcome.drained_stream_ends;
      }
    }
    const BatchResult stored =
        StoreBatch(out, options, std::span<const reb::EventRecord>(events.data(), count));
    if (stored == BatchResult::kSessionMismatch) {
      outcome.ending = Ending::kSessionMismatch;
      outcome.drain_completed = false;
      break;
    }
    if (stored == BatchResult::kStoreFailed) {
      outcome = StoreFailed(out, outcome);
      outcome.drain_completed = false;
      break;
    }
  }
  outcome.partial_bytes = reader.BufferedBytes();
  if (outcome.partial_bytes != 0) {
    outcome.drain_completed = false;
    outcome.drain_browser_open = false;
  }
}

Outcome IngestSocket(const int descriptor,
                     const Options& options,
                     reb::SessionPolicy policy,
                     const reb::LocalIpcToken& expected_token,
                     Outputs& out) {
  Outcome outcome;
  reb::LocalIpcHello hello;
  std::string error;
  const std::span<std::byte> hello_bytes = std::as_writable_bytes(std::span(&hello, 1));
  std::size_t hello_offset = 0;
  TimedReadStatus hello_status =
      ReadExactUntil(descriptor, hello_bytes, policy.expires_at_monotonic_ns, error, hello_offset);
  if (hello_status == TimedReadStatus::kStopped) {
    // A stop wins every wait, even when the browser connected and sent its
    // hello first and the broker had not yet read it. Its records follow the
    // hello, so the hello is read once more for a moment with the stop
    // ignored: what is already in the socket arrives at once, and a browser
    // that is connected and silent still cannot hold the broker for long.
    hello_status = ReadExactUntil(descriptor, hello_bytes, MonotonicTimeNs() + kCaptureStopQuietNs,
                                  error, hello_offset, false);
    if (hello_status == TimedReadStatus::kExpired || hello_status == TimedReadStatus::kEndOfFile) {
      hello_status = TimedReadStatus::kStopped;
    }
  }
  if (hello_status == TimedReadStatus::kExpired) {
    std::cerr << "Capture session expired\n";
    outcome.ending = Ending::kSessionExpired;
    return outcome;
  }
  if (hello_status == TimedReadStatus::kStopped) {
    outcome.ending = Ending::kStopSignal;
    return outcome;
  }
  if (hello_status == TimedReadStatus::kEndOfFile) {
    std::cerr << "Browser connection closed before authentication\n";
    outcome.ending = Ending::kReadError;
    outcome.detail = "the browser closed the connection before it authenticated";
    return outcome;
  }
  if (hello_status != TimedReadStatus::kComplete) {
    std::cerr << "Unable to read broker authentication: " << error << '\n';
    outcome.ending = Ending::kReadError;
    outcome.detail = error;
    return outcome;
  }
  const bool reserved_clear = std::ranges::all_of(
      hello.reserved, [](const std::byte value) { return value == std::byte{0}; });
  if (hello.magic != reb::kLocalIpcMagic || hello.version != reb::kLocalIpcVersion ||
      hello.size != sizeof(reb::LocalIpcHello) || hello.session_id != options.session_id ||
      !reserved_clear || !reb::ConstantTimeTokenEquals(hello.token, expected_token)) {
    std::cerr << "Broker authentication rejected\n";
    outcome.ending = Ending::kAuthenticationRejected;
    outcome.detail = "the connection did not present this session's token";
    return outcome;
  }
  outcome.connected = true;
  // The session's time runs from here. The browser starts its own clock just
  // before it connects, so the two agree however long it took to start.
  policy.expires_at_monotonic_ns = SessionDeadline(options);
  out.broker.SetExpiry(policy.expires_at_monotonic_ns);

  SocketEventReader reader;
  std::array<reb::EventRecord, kSocketEventBatchCapacity> events{};
  for (;;) {
    std::size_t event_count = 0;
    // Unsynced data bounds the wait too, so a store that stops growing is
    // still synced within the interval.
    std::uint64_t wake_ns = policy.expires_at_monotonic_ns;
    if (out.unsynced) {
      wake_ns = std::min(wake_ns, out.last_sync_ns + kSyncIntervalNs);
    }
    const TimedReadStatus event_status =
        reader.ReadBatch(descriptor, events, wake_ns, event_count, error);
    if (event_status == TimedReadStatus::kEndOfFile) {
      return outcome;
    }
    if (event_status == TimedReadStatus::kExpired) {
      if (MonotonicTimeNs() < policy.expires_at_monotonic_ns) {
        if (!SyncIfDue(out)) {
          return StoreFailed(out, outcome);
        }
        continue;
      }
      std::cerr << "Capture session expired\n";
      outcome.ending = Ending::kSessionExpired;
      Drain(descriptor, options, DrainKind::kDeadline, reader, out, outcome);
      return outcome;
    }
    if (event_status == TimedReadStatus::kStopped) {
      outcome.ending = Ending::kStopSignal;
      // SIGTERM and SIGINT end the session, and the browser goes with it: it
      // sends its last records and final counts while it shuts down, so the
      // broker reads until it closes the connection. SIGUSR1 stops capture
      // while the browser carries on.
      const int signal = reb::services::StopSignal::Signal();
      Drain(
          descriptor, options,
          signal == SIGTERM || signal == SIGINT ? DrainKind::kSessionEnd : DrainKind::kCaptureStop,
          reader, out, outcome);
      return outcome;
    }
    if (event_status == TimedReadStatus::kError) {
      std::cerr << "Unable to read native event: " << error << '\n';
      outcome.ending = Ending::kReadError;
      outcome.detail = error;
      outcome.partial_bytes = reader.BufferedBytes();
      return outcome;
    }

    outcome.records_received += event_count;
    outcome.ended_at_deadline |=
        std::ranges::any_of(std::span(events).first(event_count), EndedAtDeadline);
    switch (
        StoreBatch(out, options, std::span<const reb::EventRecord>(events.data(), event_count))) {
      case BatchResult::kStored:
        break;
      case BatchResult::kSessionMismatch:
        outcome.ending = Ending::kSessionMismatch;
        outcome.detail = "a record carried another session id";
        return outcome;
      case BatchResult::kStoreFailed:
        return StoreFailed(out, outcome);
    }
    if (!SyncIfDue(out)) {
      return StoreFailed(out, outcome);
    }
  }
}

constexpr int kAcceptStopped = -2;
constexpr int kAcceptExpired = -3;

int AcceptUntil(const int listener, const std::uint64_t deadline_ns) {
  for (;;) {
    switch (StopSignal::Readable(listener, MillisecondsUntil(deadline_ns))) {
      case StopSignal::Wait::kReady:
        return accept(listener, nullptr, nullptr);
      case StopSignal::Wait::kStopped: {
        // A stop wins every wait, so a browser that connected just before it
        // is still in the backlog. Taking it in lets the broker read what the
        // browser already sent; nothing is waited for.
        pollfd pending{listener, static_cast<short>(POLLIN), 0};
        if (poll(&pending, 1, 0) > 0) {
          const int accepted = accept(listener, nullptr, nullptr);
          if (accepted >= 0) {
            return accepted;
          }
        }
        return kAcceptStopped;
      }
      case StopSignal::Wait::kTimedOut:
        std::cerr << "Capture session expired\n";
        return kAcceptExpired;
      case StopSignal::Wait::kInterrupted:
        continue;
      case StopSignal::Wait::kFailed:
        std::cerr << "Unable to wait for browser connection: " << std::strerror(errno) << '\n';
        return -1;
    }
  }
}

void PrintStats(const reb::BrokerStats& stats) {
  std::cerr << "Broker stopped: accepted=" << stats.accepted << " invalid=" << stats.invalid
            << " refusals_recorded=" << stats.refusals_recorded
            << " category_rejected=" << stats.category_rejected << " expired=" << stats.expired
            << " sequence_gaps=" << stats.sequence_gaps
            << " sequence_gaps_saturated=" << stats.sequence_gaps_saturated
            << " queue_drops=" << stats.queue_drops
            << " queue_drops_saturated=" << stats.queue_drops_saturated
            << " named_gaps=" << stats.named_gaps
            << " sequence_tracking_evictions=" << stats.sequence_tracking_evictions
            << " evicted=" << stats.evicted << " stream_ends=" << stats.stream_ends << '\n';
}

void PrintTraceStats(const reb::OriginTraceIndexStats& stats) {
  std::cerr << "Origin trace stopped: indexed_events=" << stats.indexed_events
            << " emitted_edges=" << stats.emitted_edges
            << " duplicate_events=" << stats.duplicate_events
            << " evicted_events=" << stats.evicted_events << '\n';
}

void PrintSignalStats(const reb::RequestSignalProfileIndexStats& stats) {
  std::cerr << "Request signal profile stopped: indexed_events=" << stats.indexed_events
            << " emitted_profiles=" << stats.emitted_profiles
            << " duplicate_events=" << stats.duplicate_events
            << " evicted_events=" << stats.evicted_events
            << " evicted_contexts=" << stats.evicted_contexts
            << " evicted_profiles=" << stats.evicted_profiles
            << " copied_profiles=" << stats.copied_profiles << '\n';
}

// reb-broker-stop-v2, protocol/capture-completeness-v1.md. Everything the
// broker knows about how and how completely it stopped, in one file a reader
// can find beside the event store. It holds no path, socket or token.
std::string StopRecord(const Options& options,
                       const char* const state,
                       const Outcome& outcome,
                       const bool clean,
                       const std::uint64_t events_bytes,
                       const reb::BrokerStats& stats,
                       const Outputs& out,
                       const reb::services::SyncLevel sync) {
  using reb::services::JsonObject;
  JsonObject record;
  record.String("schema", "reb-broker-stop-v2")
      .String("state", state)
      .Bool("clean", clean)
      .String("reason", EndingName(outcome.ending))
      .String("detail", outcome.detail.substr(0, 200))
      .String("mode", options.socket_path.empty() ? "standard_input" : "socket")
      .String("session_id", std::to_string(options.session_id))
      .Bool("browser_connected", outcome.connected);
  record.Raw("connection", JsonObject()
                               .Bool("authenticated", outcome.connected)
                               .Number("records_received", outcome.records_received)
                               .Finish());
  record.Raw("drain", JsonObject()
                          .Bool("attempted", outcome.drain_attempted)
                          .Bool("completed", outcome.drain_completed)
                          .String("kind", DrainKindName(outcome.drain_kind))
                          .Bool("browser_open", outcome.drain_browser_open)
                          .Number("records", outcome.drained_records)
                          .Number("stream_ends", outcome.drained_stream_ends)
                          .Number("partial_bytes", outcome.partial_bytes)
                          .Finish());
  record.Raw("stores", JsonObject()
                           .Number("events_bytes", events_bytes)
                           .Number("events_lines", out.event_lines)
                           .Number("origin_trace_lines", out.trace_lines)
                           .Number("request_signal_lines", out.signal_lines)
                           .Finish());
  record.Raw("durability", JsonObject()
                               .Bool("synced", sync != reb::services::SyncLevel::kFailed)
                               .Bool("full_sync", sync == reb::services::SyncLevel::kFull)
                               .Finish());
  record.Raw("counters",
             JsonObject()
                 .Number("accepted", stats.accepted)
                 .Number("invalid", stats.invalid)
                 .Number("refusals_recorded", stats.refusals_recorded)
                 .Number("category_rejected", stats.category_rejected)
                 .Number("expired", stats.expired)
                 .Number("sequence_gaps", stats.sequence_gaps)
                 .Bool("sequence_gaps_saturated", stats.sequence_gaps_saturated)
                 .Number("queue_drops", stats.queue_drops)
                 .Bool("queue_drops_saturated", stats.queue_drops_saturated)
                 .Number("named_gaps", stats.named_gaps)
                 .Number("sequence_tracking_evictions", stats.sequence_tracking_evictions)
                 .Number("evicted", stats.evicted)
                 .Number("stream_ends", stats.stream_ends)
                 .Finish());
  if (out.trace_index) {
    const reb::OriginTraceIndexStats trace = out.trace_index->Stats();
    record.Raw("origin_trace_index", JsonObject()
                                         .Number("indexed_events", trace.indexed_events)
                                         .Number("emitted_edges", trace.emitted_edges)
                                         .Number("evicted_events", trace.evicted_events)
                                         .Finish());
  } else {
    record.Null("origin_trace_index");
  }
  if (out.signal_index) {
    const reb::RequestSignalProfileIndexStats signal = out.signal_index->Stats();
    record.Raw("request_signal_index", JsonObject()
                                           .Number("indexed_events", signal.indexed_events)
                                           .Number("emitted_profiles", signal.emitted_profiles)
                                           .Number("evicted_events", signal.evicted_events)
                                           .Number("evicted_contexts", signal.evicted_contexts)
                                           .Number("evicted_profiles", signal.evicted_profiles)
                                           .Finish());
  } else {
    record.Null("request_signal_index");
  }
  return record.Finish();
}

// The running record: what a broker that never finished leaves behind.
std::string RunningRecord(const Options& options) {
  using reb::services::JsonObject;
  return JsonObject()
      .String("schema", "reb-broker-stop-v2")
      .String("state", "running")
      .Bool("clean", false)
      .String("reason", "running")
      .String("mode", options.socket_path.empty() ? "standard_input" : "socket")
      .String("session_id", std::to_string(options.session_id))
      .Finish();
}

std::uint64_t FileSize(const int descriptor) noexcept {
  struct stat metadata {};
  return fstat(descriptor, &metadata) == 0 ? static_cast<std::uint64_t>(metadata.st_size) : 0;
}

}  // namespace

int main(const int argc, char* argv[]) {
  umask(S_IRWXG | S_IRWXO);
  Options options;
  if (!ParseOptions(argc, argv, options)) {
    PrintUsage(argv[0]);
    return 2;
  }
  // SIGTERM and SIGINT stop it as SIGUSR1 does, so a session the launcher or
  // the app ends still gets its drain, its final sync and its stop record
  // instead of a process that simply vanished.
  if (!options.socket_path.empty() && !StopSignal::Install({SIGUSR1, SIGTERM, SIGINT})) {
    std::cerr << "Unable to install the broker stop signal: " << std::strerror(errno) << '\n';
    return 1;
  }

  reb::SessionPolicy policy;
  if (!MakeSessionPolicy(options, policy)) {
    std::cerr << "Session duration overflows the monotonic clock\n";
    return 2;
  }

  // Acquire every output's lifetime guard before any truncation. Sidecars can
  // otherwise be configured to name another broker's main event store.
  std::array<reb::EvidenceGuard, 3> guards;
  const std::array<std::string, 3> paths = {options.store_path, options.trace_store_path,
                                            options.signal_store_path};
  std::array<std::string, 3> names;
  for (std::size_t index = 0; index < paths.size(); ++index) {
    if (paths[index].empty()) {
      continue;
    }
    const std::filesystem::path path(paths[index]);
    names[index] = path.filename().string();
    const auto parent = path.has_parent_path() ? path.parent_path() : std::filesystem::path(".");
    // Guard files and artifact-owned manifest/blob names are reserved. A
    // different store role must never acquire an unrelated guard for them.
    std::error_code path_error;
    const auto resolved_parent = std::filesystem::weakly_canonical(parent, path_error);
    const bool artifact_root =
        !path_error &&
        std::filesystem::exists(resolved_parent / "evidence.reb-lock-v1", path_error);
    if (path_error || artifact_root || names[index].ends_with(".reb-lock-v1") ||
        names[index] == "manifest.jsonl" ||
        (resolved_parent.filename() == "blobs" && names[index].ends_with(".bin")) ||
        !guards[index].Acquire(parent, names[index] + ".reb-lock-v1")) {
      std::cerr << "Event output is busy or has an unsupported evidence path or guard\n";
      return 1;
    }
  }
  std::array<reb::EvidenceFile, 3> files;
  // Open without truncating, reject aliases, and pin all output descriptors.
  for (std::size_t index = 0; index < paths.size(); ++index) {
    if (paths[index].empty()) {
      continue;
    }
    files[index].Open(
        reb::EvidenceGuard::OpenFile(guards[index].Directory(), names[index], O_WRONLY | O_CREAT),
        true);
    if (!files[index]) {
      std::cerr << "Unable to open safe event output\n";
      return 1;
    }
  }
  for (std::size_t index = 0; index < paths.size(); ++index) {
    if (!paths[index].empty() && ftruncate(files[index].Descriptor(), 0) != 0) {
      std::cerr << "Unable to truncate event output\n";
      return 1;
    }
  }
  // The stop record beside the event store: created now, with its blocks
  // allocated, and rewritten in place as the last act. Anything that ends this
  // process earlier, a kill or a crash, leaves the running record, which a
  // reader takes as an unclean end. See reb::services::StopRecordFile.
  reb::services::StopRecordFile stop_record;
  if (!stop_record.Open(guards[0].Directory(), names[0] + ".broker-stop-v1.json",
                        RunningRecord(options))) {
    std::cerr << "Unable to open the broker stop record\n";
    return 1;
  }
  auto& store = files[0];
  auto& trace_store = files[1];
  auto& signal_store = files[2];
  std::unique_ptr<reb::OriginTraceIndex> trace_index;
  if (!options.trace_store_path.empty()) {
    trace_index = std::make_unique<reb::OriginTraceIndex>(options.capacity);
  }
  std::unique_ptr<reb::RequestSignalProfileIndex> signal_index;
  if (!options.signal_store_path.empty()) {
    signal_index = std::make_unique<reb::RequestSignalProfileIndex>(options.capacity);
  }

  std::cerr << "Event store ready\n";
  reb::EventBroker broker(options.capacity, policy);
  Outputs out(broker, store);
  out.trace_index = trace_index.get();
  out.trace_store = trace_index ? &trace_store : nullptr;
  out.signal_index = signal_index.get();
  out.signal_store = signal_index ? &signal_store : nullptr;
  out.last_sync_ns = MonotonicTimeNs();
  Outcome outcome;
  if (options.socket_path.empty()) {
    outcome = IngestStandardInput(out);
  } else {
    reb::LocalIpcToken token{};
    std::string error;
    if (!reb::LoadOrCreateLocalIpcToken(options.token_path, token, error)) {
      std::cerr << error << '\n';
      return 1;
    }

    const ScopedDescriptor listener(reb::ListenOnLocalSocket(options.socket_path, error));
    if (!listener.is_valid()) {
      std::cerr << error << '\n';
      return 1;
    }
    const ScopedSocketPath socket_path(options.socket_path);
    std::cerr << "Broker listening on " << options.socket_path << '\n';
    const int accepted_descriptor = AcceptUntil(listener.get(), policy.expires_at_monotonic_ns);
    if (accepted_descriptor == kAcceptStopped || accepted_descriptor == kAcceptExpired) {
      outcome.ending =
          accepted_descriptor == kAcceptStopped ? Ending::kStopSignal : Ending::kSessionExpired;
      outcome.detail = "the browser never connected";
    } else {
      const ScopedDescriptor connection(accepted_descriptor);
      if (!connection.is_valid()) {
        std::cerr << "Unable to accept browser connection: " << std::strerror(errno) << '\n';
        return 1;
      }
      outcome = IngestSocket(connection.get(), options, policy, token, out);
    }
  }

  const reb::BrokerStats stats = broker.Stats();
  PrintStats(stats);
  if (trace_index) {
    PrintTraceStats(trace_index->Stats());
  }
  if (signal_index) {
    PrintSignalStats(signal_index->Stats());
  }
  // The last writes. A flush that failed mid-session already named its store;
  // the sync here makes what was written durable, once, with the drive's cache
  // asked on macOS, before the record that says the store is whole.
  const bool flushed = outcome.ending == Ending::kStoreWriteError || FlushStores(out);
  const reb::services::SyncLevel sync = SyncStores(out, true);
  const bool synced = sync != reb::services::SyncLevel::kFailed;
  Outcome final_outcome = outcome;
  if (final_outcome.ending != Ending::kStoreWriteError && (!flushed || !synced)) {
    final_outcome = StoreFailed(out, outcome);
  }
  const bool clean = IsCleanEnding(final_outcome.ending) && synced;
  const std::uint64_t events_bytes = FileSize(store.Descriptor());
  const bool recorded =
      stop_record.Finish(StopRecord(options, clean ? "stopped" : "failed", final_outcome, clean,
                                    events_bytes, stats, out, sync),
                         true);
  if (!recorded) {
    std::cerr << "Unable to write the broker stop record: " << std::strerror(errno) << '\n';
  }
  return clean && recorded && stats.invalid == 0 ? 0 : 1;
}
