#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

#include <algorithm>
#include <array>
#include <cerrno>
#include <charconv>
#include <chrono>
#include <csignal>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <iostream>
#include <limits>
#include <span>
#include <stdexcept>
#include <streambuf>
#include <string>
#include <string_view>
#include <utility>

#include "../local_resources.hpp"
#include "../stop_record.hpp"
#include "../stop_signal.hpp"
#include "reb/artifact.hpp"
#include "reb/local_ipc.hpp"

namespace {

using reb::services::ScopedDescriptor;
using reb::services::ScopedSocketPath;
using reb::services::StopSignal;

constexpr int kSocketTimeoutSeconds = 30;
// macOS starts a local stream socket with 8 KiB buffers, so a 64 KiB data
// frame would arrive in eight reads, each waking the browser's writer again.
// Room for a whole frame lets it arrive in one.
constexpr int kSocketBufferBytes = 1024 * 1024;

// A stop is not the end of what the browser already sent. The artifacts it
// sent before it was killed or closed sit in a connection's receive buffer, or
// in a connection nobody accepted yet; the broker counted them as produced, so
// dropping them would lose evidence with a clean stop record. After a stop the
// receiver therefore reads each connection to its end, and takes a connection
// that is waiting to be accepted, until the peer is quiet for kStopQuietMs or
// kStopDrainBoundMs have passed since the stop. The bound sits under the
// launcher's five seconds for stopping the receiver, so a peer that keeps
// sending cannot make the launcher kill it before it writes its stop record.
constexpr int kStopQuietMs = 250;
constexpr int kStopDrainBoundMs = 3000;

using DrainClock = std::chrono::steady_clock;

// Milliseconds the stop drain may still wait for the peer's next bytes: the
// quiet period, cut short by the bound; 0 once the bound has passed. The
// receiver is single threaded and a stop is never withdrawn, so the bound
// starts at the first call.
int StopDrainWaitMs() noexcept {
  static const DrainClock::time_point bound =
      DrainClock::now() + std::chrono::milliseconds(kStopDrainBoundMs);
  const auto remaining =
      std::chrono::duration_cast<std::chrono::milliseconds>(bound - DrainClock::now()).count();
  return remaining <= 0 ? 0 : static_cast<int>(std::min<long long>(remaining, kStopQuietMs));
}

// Sets a timeout on a connection. macOS answers EINVAL to any socket option on
// a connection whose peer has already closed, which is what a browser that
// sent its last artifacts and went away leaves. Every read of such a
// connection returns its buffered bytes and then end of file without waiting,
// so the missing timeout bounds nothing, and refusing the connection would
// drop artifacts the browser sent and counted as produced.
bool SetTimeout(const int descriptor, const int option, const timeval& value) noexcept {
  return setsockopt(descriptor, SOL_SOCKET, option, &value, sizeof(value)) == 0 || errno == EINVAL;
}

// A wait for `descriptor` that a stop does not end, because the drain after a
// stop is a wait too.
StopSignal::Wait PollReadable(const int descriptor, const int timeout_ms) noexcept {
  pollfd wait = {descriptor, static_cast<short>(POLLIN), 0};
  const int ready = poll(&wait, 1, timeout_ms);
  if (ready > 0) {
    return StopSignal::Wait::kReady;
  }
  if (ready == 0) {
    return StopSignal::Wait::kTimedOut;
  }
  return errno == EINTR ? StopSignal::Wait::kInterrupted : StopSignal::Wait::kFailed;
}

bool InstallSignalHandlers() noexcept {
  if (!StopSignal::Install({SIGINT, SIGTERM})) {
    return false;
  }
  struct sigaction pipe_action {};
  pipe_action.sa_handler = SIG_IGN;
  sigemptyset(&pipe_action.sa_mask);
  return sigaction(SIGPIPE, &pipe_action, nullptr) == 0;
}

// How the receiver's input ended, for its stop record.
struct Run final {
  std::uint64_t connections = 0;
  // Connections that closed on a frame the receiver could not resynchronize.
  std::uint64_t unsynchronized_connections = 0;
  const char* reason = "end_of_input";
  std::string detail;
};

struct Options final {
  std::string store_path;
  std::string socket_path;
  std::string token_path;
  std::uint64_t session_id = 0;
  std::uint64_t disk_reserve_bytes = reb::kDefaultArtifactDiskReserveBytes;
  bool allow_sensitive = false;
};

class DescriptorStreamBuffer final : public std::streambuf {
 public:
  explicit DescriptorStreamBuffer(const int descriptor) : descriptor_(descriptor) {
    setg(buffer_.data(), buffer_.data(), buffer_.data());
  }

 protected:
  // An authenticated connection has no receive timeout, so a stop must end
  // the wait for the next frame even while the browser sends nothing. It ends
  // it after the drain, not at once: bytes the browser already sent are read.
  int_type underflow() override {
    for (;;) {
      StopSignal::Wait wait = StopSignal::Wait::kReady;
      if (StopSignal::Requested()) {
        const int wait_ms = StopDrainWaitMs();
        if (wait_ms == 0) {
          return traits_type::eof();
        }
        wait = PollReadable(descriptor_, wait_ms);
      } else {
        wait = StopSignal::Readable(descriptor_, -1);
      }
      if (wait == StopSignal::Wait::kInterrupted || wait == StopSignal::Wait::kStopped) {
        // A stop that arrived during the wait takes the drain path next turn.
        continue;
      }
      if (wait != StopSignal::Wait::kReady) {
        return traits_type::eof();
      }
      const ssize_t count = read(descriptor_, buffer_.data(), buffer_.size());
      if (count > 0) {
        setg(buffer_.data(), buffer_.data(), buffer_.data() + static_cast<std::ptrdiff_t>(count));
        return traits_type::to_int_type(*gptr());
      }
      if (count < 0 && errno == EINTR) {
        continue;
      }
      return traits_type::eof();
    }
  }

 private:
  int descriptor_;
  std::array<char, 64 * 1024> buffer_{};
};

void PrintUsage(const char* program) {
  std::cerr << "Usage: " << program
            << " --store PATH [--disk-reserve-bytes COUNT] [--allow-sensitive]\n"
            << "       " << program
            << " --store PATH --socket PATH --token-file PATH --session-id ID"
               " [--disk-reserve-bytes COUNT] [--allow-sensitive]\n";
}

bool ParseSize(const std::string_view value, std::uint64_t& result) {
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
    } else if (argument == "--socket" && index + 1 < argc) {
      options.socket_path = argv[++index];
    } else if (argument == "--token-file" && index + 1 < argc) {
      options.token_path = argv[++index];
    } else if (argument == "--session-id" && index + 1 < argc) {
      if (!ParseSize(argv[++index], options.session_id)) {
        return false;
      }
    } else if (argument == "--disk-reserve-bytes" && index + 1 < argc) {
      if (!ParseSize(argv[++index], options.disk_reserve_bytes)) {
        return false;
      }
    } else if (argument == "--allow-sensitive") {
      options.allow_sensitive = true;
    } else {
      return false;
    }
  }
  const bool any_socket_option =
      !options.socket_path.empty() || !options.token_path.empty() || options.session_id != 0;
  const bool all_socket_options =
      !options.socket_path.empty() && !options.token_path.empty() && options.session_id != 0;
  return !options.store_path.empty() && (!any_socket_option || all_socket_options);
}

bool PeerIsCurrentUser(const int descriptor) noexcept {
#if defined(__APPLE__)
  uid_t user_id = 0;
  gid_t group_id = 0;
  return getpeereid(descriptor, &user_id, &group_id) == 0 && user_id == geteuid();
#elif defined(__linux__)
  struct ucred credentials {};
  socklen_t size = sizeof(credentials);
  return getsockopt(descriptor, SOL_SOCKET, SO_PEERCRED, &credentials, &size) == 0 &&
         size == sizeof(credentials) && credentials.uid == geteuid();
#else
  return false;
#endif
}

bool Authenticate(const int descriptor,
                  const std::uint64_t session_id,
                  const reb::LocalIpcToken& expected_token) {
  if (!PeerIsCurrentUser(descriptor)) {
    std::cerr << "Artifact connection peer is not the current user\n";
    return false;
  }
  reb::LocalIpcHello hello;
  std::string error;
  if (!reb::ReadExact(descriptor, std::as_writable_bytes(std::span(&hello, 1)), error)) {
    std::cerr << "Unable to read artifact authentication: " << error << '\n';
    return false;
  }
  const bool reserved_clear = std::ranges::all_of(
      hello.reserved, [](const std::byte value) { return value == std::byte{0}; });
  if (hello.magic != reb::kLocalIpcMagic || hello.version != reb::kLocalIpcVersion ||
      hello.size != sizeof(reb::LocalIpcHello) || hello.session_id != session_id ||
      !reserved_clear || !reb::ConstantTimeTokenEquals(hello.token, expected_token)) {
    std::cerr << "Artifact authentication rejected\n";
    return false;
  }
  return true;
}

bool SendAck(const int descriptor,
             const reb::ArtifactReceiveStatus status,
             const std::uint64_t artifact_id,
             const std::uint16_t protocol_version) {
  reb::ArtifactAck ack;
  ack.protocol_version = protocol_version;
  ack.status = status;
  ack.artifact_id = artifact_id;
  std::string error;
  if (!reb::WriteExact(descriptor, std::as_bytes(std::span(&ack, 1)), error)) {
    std::cerr << "Unable to acknowledge artifact: " << error << '\n';
    return false;
  }
  return true;
}

// A socket connection survives a rejection that left the stream at a frame
// boundary: the sender has its acknowledgment and the next frame is intact.
// Standard input has no acknowledgment, so any rejection stops it and the exit
// status is the only signal its producer gets.
//
// A sender that closed or was killed after it wrote its frames can no longer
// read acknowledgments, but the frames are in this socket and the broker has
// counted their artifacts as produced. A failed acknowledgment therefore stops
// the acknowledging, never the reading: the connection is read to its end and
// then reported as not clean, which the stop record counts.
bool ReceiveStream(std::istream& stream,
                   reb::ArtifactReceiver& receiver,
                   const int acknowledgment_descriptor) {
  bool acknowledging = acknowledgment_descriptor >= 0;
  bool acknowledgment_lost = false;
  for (;;) {
    const reb::ArtifactReceiveStatus status = receiver.ReceiveOne(stream);
    if (status == reb::ArtifactReceiveStatus::kEndOfStream) {
      return !acknowledgment_lost;
    }
    if (acknowledging && !SendAck(acknowledgment_descriptor, status, receiver.LastArtifactId(),
                                  receiver.ProtocolVersion())) {
      acknowledging = false;
      acknowledgment_lost = true;
    }
    if (status == reb::ArtifactReceiveStatus::kAccepted) {
      continue;
    }
    if (acknowledgment_descriptor < 0 ||
        receiver.StreamPosition() != reb::ArtifactStreamPosition::kFrameBoundary) {
      std::cerr << "Artifact receiver stopped: " << receiver.LastError() << '\n';
      return false;
    }
    std::cerr << "Artifact " << receiver.LastArtifactId()
              << " rejected; connection kept: " << receiver.LastError() << '\n';
  }
}

bool ReceiveSocketConnections(const int listener,
                              const Options& options,
                              const reb::LocalIpcToken& token,
                              reb::ArtifactReceiver& receiver,
                              Run& run) {
  run.reason = "stop_signal";
  for (;;) {
    // After a stop, a browser that connected before it and was never accepted
    // is still served: it holds artifacts the capture produced. The wait is
    // a poll that returns at once, so the loop ends when none is pending.
    const bool stopping = StopSignal::Requested();
    StopSignal::Wait wait = StopSignal::Wait::kReady;
    if (stopping) {
      wait = StopDrainWaitMs() == 0 ? StopSignal::Wait::kTimedOut : PollReadable(listener, 0);
      if (wait == StopSignal::Wait::kTimedOut || wait == StopSignal::Wait::kFailed) {
        return true;
      }
    } else {
      wait = StopSignal::Readable(listener, -1);
      if (wait == StopSignal::Wait::kStopped) {
        continue;
      }
    }
    if (wait == StopSignal::Wait::kInterrupted) {
      continue;
    }
    const int raw_connection =
        wait == StopSignal::Wait::kReady ? accept(listener, nullptr, nullptr) : -1;
    if (raw_connection < 0 && errno == EINTR) {
      continue;
    }
    if (raw_connection < 0) {
      std::cerr << "Unable to accept artifact connection: " << std::strerror(errno) << '\n';
      run.reason = "accept_error";
      run.detail = std::strerror(errno);
      return false;
    }

    const ScopedDescriptor connection(raw_connection);
    // The handshake of a connection taken after a stop waits only as long as
    // the drain's quiet period: the browser sends its hello as it connects.
    const timeval timeout =
        stopping ? timeval{0, kStopQuietMs * 1000} : timeval{kSocketTimeoutSeconds, 0};
    if (!SetTimeout(connection.get(), SO_RCVTIMEO, timeout) ||
        !SetTimeout(connection.get(), SO_SNDTIMEO, timeout)) {
      std::cerr << "Unable to bound artifact connection I/O: " << std::strerror(errno)
                << "; waiting for reconnect\n";
      continue;
    }
    // Only throughput depends on it, so a refusal keeps the default buffer.
    static_cast<void>(setsockopt(connection.get(), SOL_SOCKET, SO_RCVBUF, &kSocketBufferBytes,
                                 sizeof(kSocketBufferBytes)));
    if (!Authenticate(connection.get(), options.session_id, token)) {
      std::cerr
          << "Artifact connection closed after authentication failure; waiting for reconnect\n";
      continue;
    }
    // The browser keeps one authenticated connection for the whole capture
    // session. Bound the unauthenticated handshake, then allow that trusted
    // local connection to remain idle between artifacts. Leaving SO_RCVTIMEO
    // enabled disconnects the browser after 30 seconds without an artifact and
    // makes the next Canvas readback fail even though the session is healthy.
    const timeval no_receive_timeout{};
    if (!SetTimeout(connection.get(), SO_RCVTIMEO, no_receive_timeout)) {
      std::cerr << "Unable to configure authenticated artifact connection: " << std::strerror(errno)
                << "; waiting for reconnect\n";
      continue;
    }
    std::cerr << "Artifact receiver accepted authenticated connection\n";
    ++run.connections;
    DescriptorStreamBuffer buffer(connection.get());
    std::istream stream(&buffer);
    const bool received = ReceiveStream(stream, receiver, connection.get());
    // A reconnecting browser reports its open streams as lost.
    receiver.AbandonStreams();
    if (!received) {
      ++run.unsynchronized_connections;
      std::cerr << "Artifact connection closed after an unsynchronized frame or a lost "
                   "acknowledgment; waiting for reconnect\n";
    } else {
      std::cerr << "Artifact connection closed; waiting for reconnect\n";
    }
  }
}

void PrintStats(const reb::ArtifactReceiver& receiver) {
  const reb::ArtifactReceiverStats stats = receiver.Stats();
  std::cerr << "Artifact receiver stopped: accepted=" << stats.accepted
            << " bytes_accepted=" << stats.bytes_accepted << " invalid=" << stats.invalid
            << " sensitive_rejected=" << stats.sensitive_rejected
            << " conflicts=" << stats.conflicts << " io_errors=" << stats.io_errors
            << " disk_reserve=" << stats.disk_reserve
            << " streams_abandoned=" << stats.streams_abandoned
            << " streams_opened=" << stats.streams_opened
            << " streams_finished=" << stats.streams_finished
            << " streams_aborted=" << stats.streams_aborted
            << " streams_aborted_empty=" << stats.streams_aborted_empty
            << " streams_aborted_stored=" << stats.streams_aborted_stored
            << " stored_bytes=" << receiver.StoredBytes() << '\n';
}

// What this receiver and the ones before it in the same store recovered at
// start. A receiver that was killed leaves half-written streams and a stop
// record that still says it was running; the next one removes the streams and
// counts them. It also reads the record it is about to replace, so a third
// start, which finds nothing left to remove, does not erase what the second
// one counted.
struct Recovery final {
  std::uint64_t removed_stream_files = 0;
  std::uint64_t recovered_manifest_bytes = 0;
  // Earlier receivers of this session whose stop record still said "running".
  std::uint64_t earlier_runs_killed = 0;
};

std::uint64_t SaturatingAdd(const std::uint64_t left, const std::uint64_t right) noexcept {
  return left > std::numeric_limits<std::uint64_t>::max() - right
             ? std::numeric_limits<std::uint64_t>::max()
             : left + right;
}

// `earlier` is the text of the stop record this run replaces, empty when there
// is none. A record of another session is not carried: it is not this
// session's evidence.
Recovery CarryRecovery(const Options& options,
                       const reb::ArtifactReceiver& receiver,
                       const std::string_view earlier) {
  using reb::services::StopRecordFile;
  Recovery recovery{receiver.RemovedStreamFiles(), receiver.RecoveredManifestBytes(), 0};
  const std::string session = "\"session_id\":\"" + std::to_string(options.session_id) + "\"";
  if (earlier.find("\"schema\":\"reb-receiver-stop-v1\"") == std::string_view::npos ||
      earlier.find(session) == std::string_view::npos) {
    return recovery;
  }
  std::uint64_t value = 0;
  if (StopRecordFile::FindCount(earlier, "recovery", "removed_stream_files", value)) {
    recovery.removed_stream_files = SaturatingAdd(recovery.removed_stream_files, value);
  }
  if (StopRecordFile::FindCount(earlier, "recovery", "recovered_manifest_bytes", value)) {
    recovery.recovered_manifest_bytes = SaturatingAdd(recovery.recovered_manifest_bytes, value);
  }
  if (StopRecordFile::FindCount(earlier, "recovery", "earlier_runs_killed", value)) {
    recovery.earlier_runs_killed = value;
  }
  if (earlier.find("\"state\":\"running\"") != std::string_view::npos) {
    recovery.earlier_runs_killed = SaturatingAdd(recovery.earlier_runs_killed, 1);
  }
  return recovery;
}

std::string RecoveryJson(const Recovery& recovery) {
  return reb::services::JsonObject()
      .Number("removed_stream_files", recovery.removed_stream_files)
      .Number("recovered_manifest_bytes", recovery.recovered_manifest_bytes)
      .Number("earlier_runs_killed", recovery.earlier_runs_killed)
      .Finish();
}

// reb-receiver-stop-v1, protocol/capture-completeness-v1.md: what the receiver
// accepted and refused, how every stream it opened ended, and whether the
// store is on the medium. It holds no path, socket or token.
std::string StopRecord(const Options& options,
                       const char* const state,
                       const Run& run,
                       const bool clean,
                       const reb::ArtifactReceiver& receiver,
                       const Recovery& recovery,
                       const reb::services::SyncLevel sync) {
  using reb::services::JsonObject;
  const reb::ArtifactReceiverStats stats = receiver.Stats();
  const std::uint64_t refused = stats.invalid + stats.sensitive_rejected + stats.conflicts +
                                stats.io_errors + stats.disk_reserve;
  const std::uint64_t resolved = stats.streams_finished + stats.streams_aborted +
                                 stats.streams_abandoned + receiver.OpenStreams();
  JsonObject record;
  record.String("schema", "reb-receiver-stop-v1")
      .String("state", state)
      .Bool("clean", clean)
      .String("reason", run.reason)
      .String("detail", run.detail.substr(0, 200))
      .String("mode", options.socket_path.empty() ? "standard_input" : "socket")
      .String("session_id", std::to_string(options.session_id))
      .Number("connections", run.connections)
      .Number("unsynchronized_connections", run.unsynchronized_connections);
  record.Raw("streams",
             JsonObject()
                 .Number("opened", stats.streams_opened)
                 .Number("finished", stats.streams_finished)
                 .Number("aborted", stats.streams_aborted)
                 .Number("aborted_empty", stats.streams_aborted_empty)
                 .Number("aborted_stored", stats.streams_aborted_stored)
                 .Number("abandoned", stats.streams_abandoned)
                 .Number("open_at_stop", receiver.OpenStreams())
                 .Number("dropped_after_refusal",
                         stats.streams_opened > resolved ? stats.streams_opened - resolved : 0)
                 .Finish());
  std::string aborted = "[";
  for (const reb::ArtifactAbortedStream& stream : receiver.AbortedStreams()) {
    aborted += (aborted.size() > 1 ? "," : "") +
               JsonObject()
                   .String("artifact_id", std::to_string(stream.artifact_id))
                   .String("creator_event_id", std::to_string(stream.creator_event_id))
                   .String("kind", reb::ArtifactKindName(stream.kind))
                   .Number("bytes", stream.bytes)
                   .Finish();
  }
  record.Raw("aborted_streams", aborted + "]");
  record.Raw("artifacts", JsonObject()
                              .Number("accepted", stats.accepted)
                              .Number("bytes_accepted", stats.bytes_accepted)
                              .Number("stored_bytes", receiver.StoredBytes())
                              .Number("manifest_bytes", receiver.ManifestBytes())
                              .Finish());
  record.Raw("refusals", JsonObject()
                             .Number("total", refused)
                             .Number("invalid", stats.invalid)
                             .Number("sensitive_rejected", stats.sensitive_rejected)
                             .Number("conflicts", stats.conflicts)
                             .Number("io_errors", stats.io_errors)
                             .Number("disk_reserve", stats.disk_reserve)
                             .Finish());
  record.Raw("recovery", RecoveryJson(recovery));
  record.Raw("durability", JsonObject()
                               .Bool("synced", sync != reb::services::SyncLevel::kFailed)
                               .Bool("full_sync", sync == reb::services::SyncLevel::kFull)
                               .Finish());
  return record.Finish();
}

// What a receiver that never finished leaves behind. The recovery it did at
// start is kept, because a receiver killed after it would otherwise erase the
// evidence that an earlier one was killed with streams open.
std::string RunningRecord(const Options& options, const Recovery& recovery) {
  using reb::services::JsonObject;
  return JsonObject()
      .String("schema", "reb-receiver-stop-v1")
      .String("state", "running")
      .Bool("clean", false)
      .String("reason", "running")
      .String("mode", options.socket_path.empty() ? "standard_input" : "socket")
      .String("session_id", std::to_string(options.session_id))
      .Raw("recovery", RecoveryJson(recovery))
      .Finish();
}

}  // namespace

int main(const int argc, char* argv[]) {
  umask(S_IRWXG | S_IRWXO);
  Options options;
  if (!ParseOptions(argc, argv, options)) {
    PrintUsage(argv[0]);
    return 2;
  }

  try {
    reb::ArtifactReceiverLimits limits;
    limits.disk_reserve_bytes = options.disk_reserve_bytes;
    limits.expected_session_id = options.session_id;
    limits.allow_sensitive = options.allow_sensitive;
    reb::ArtifactReceiver receiver(options.store_path, limits);
    std::cerr << "Artifact store ready\n";
    std::cerr << "Artifact store: disk reserve " << options.disk_reserve_bytes
              << " bytes; an artifact that would leave less free space on its volume is "
                 "refused\n";
    if (receiver.RemovedStreamFiles() != 0) {
      std::cerr << "Artifact store: removed " << receiver.RemovedStreamFiles()
                << " partial stream files left by an interrupted receiver\n";
    }
    if (receiver.RecoveredManifestBytes() != 0) {
      std::cerr << "Artifact manifest: removed an unacknowledged final record of "
                << receiver.RecoveredManifestBytes() << " bytes left by an interrupted append\n";
    }
    // Created now, with its blocks allocated, and rewritten in place as the
    // last act: a receiver that is killed leaves this running record, which a
    // reader takes as an unclean end, and a full disk cannot stop the final one.
    reb::services::StopRecordFile stop_record;
    const Recovery recovery =
        CarryRecovery(options, receiver,
                      reb::services::StopRecordFile::ReadEarlier(
                          receiver.StoreDirectoryDescriptor(), "receiver-stop-v1.json"));
    if (!stop_record.Open(receiver.StoreDirectoryDescriptor(), "receiver-stop-v1.json",
                          RunningRecord(options, recovery))) {
      std::cerr << "Unable to open the artifact receiver stop record: " << std::strerror(errno)
                << '\n';
      return 1;
    }
    Run run;
    bool received = false;
    if (options.socket_path.empty()) {
      received = ReceiveStream(std::cin, receiver, -1);
      receiver.AbandonStreams();
      if (!received) {
        run.reason = "invalid_input";
        run.detail = receiver.LastError();
      }
    } else {
      if (!InstallSignalHandlers()) {
        std::cerr << "Unable to install artifact receiver signal handlers: " << std::strerror(errno)
                  << '\n';
        return 1;
      }
      reb::LocalIpcToken token{};
      std::string error;
      if (!reb::LoadLocalIpcToken(options.token_path, token, error)) {
        std::cerr << error << '\n';
        return 1;
      }
      const ScopedDescriptor listener(reb::ListenOnLocalSocket(options.socket_path, error));
      if (!listener.is_valid()) {
        std::cerr << error << '\n';
        return 1;
      }
      const ScopedSocketPath socket_path(options.socket_path);
      std::cerr << "Artifact receiver listening on " << options.socket_path << '\n';
      received = ReceiveSocketConnections(listener.get(), options, token, receiver, run);
    }
    PrintStats(receiver);
    const bool store_synced = receiver.SyncStore(true);
    const bool clean = received && store_synced;
    const bool recorded = stop_record.Finish(
        StopRecord(
            options, clean ? "stopped" : "failed", run, clean, receiver, recovery,
            store_synced ? reb::services::SyncLevel::kFull : reb::services::SyncLevel::kFailed),
        true);
    if (!recorded) {
      std::cerr << "Unable to write the artifact receiver stop record: " << std::strerror(errno)
                << '\n';
    }
    return clean && recorded ? 0 : 1;
  } catch (const std::exception& exception) {
    std::cerr << "Unable to start artifact receiver: " << exception.what() << '\n';
    return 1;
  }
}
