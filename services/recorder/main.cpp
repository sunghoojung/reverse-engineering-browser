// The recorder service: a process around reb::recording::Recorder with a
// user-only control socket. See services/recorder/README.md.
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <unistd.h>

#include <algorithm>
#include <atomic>
#include <cerrno>
#include <charconv>
#include <csignal>
#include <cstdint>
#include <cstring>
#include <iostream>
#include <list>
#include <memory>
#include <set>
#include <span>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

#include "../local_resources.hpp"
#include "../stop_signal.hpp"
#include "reb/local_ipc.hpp"
#include "reb/recorder.hpp"
#include "reb/recording_ipc.hpp"

namespace {

using reb::services::ScopedDescriptor;
using reb::services::ScopedSocketPath;
using reb::services::StopSignal;
namespace rec = reb::recording;

constexpr int kHandshakeSeconds = 10;
constexpr std::size_t kMaxConnections = 16;

// Exit statuses. The launcher tells a recording that stopped for a full disk
// from one that simply ended.
constexpr int kExitClosed = 0;
constexpr int kExitError = 1;
constexpr int kExitUsage = 2;
constexpr int kExitDiskFull = 3;
constexpr int kExitNotClosed = 4;

struct Options final {
  rec::RecorderOptions recorder;
  std::string socket_path;
  std::string token_path;
  // Adopt and seal what a previous recorder left, then end. For a recorder
  // that died: no producer can be waited for and no socket is opened.
  bool recover_only = false;
  // The process that started this recorder, as it was at the start. A recorder
  // runs for as long as its session does and is stopped by it; one whose parent
  // is gone (the launcher was killed) has nobody left to stop it, and the
  // browser it records would wait for it for good. Zero: no parent to watch.
  pid_t parent_pid = 0;
};

void PrintUsage(const char* program) {
  std::cerr << "Usage: " << program
            << " --directory PATH --session-id ID --socket PATH --token-file PATH\n"
               "       [--main-ring-words N] [--worker-ring-words N] [--max-rings N]\n"
               "       [--disk-reserve-bytes N] [--end-grace-ms N] [--no-full-sync]\n"
               "       "
            << program
            << " --directory PATH --session-id ID --recover-only\n"
               "Ring sizes are powers of two, in 8-byte words. --no-full-sync is for\n"
               "measuring what a commit costs; a recording made with it can lose its\n"
               "tail to a power cut.\n";
}

bool ParseNumber(const std::string_view value, std::uint64_t& result) {
  const char* const begin = value.data();
  const char* const end = begin + value.size();
  const auto parsed = std::from_chars(begin, end, result);
  return parsed.ec == std::errc{} && parsed.ptr == end;
}

bool ParseOptions(const int argc, char* argv[], Options& options) {
  for (int index = 1; index < argc; ++index) {
    const std::string_view argument(argv[index]);
    const bool has_value = index + 1 < argc;
    std::uint64_t number = 0;
    if (argument == "--directory" && has_value) {
      options.recorder.directory = argv[++index];
    } else if (argument == "--socket" && has_value) {
      options.socket_path = argv[++index];
    } else if (argument == "--token-file" && has_value) {
      options.token_path = argv[++index];
    } else if (argument == "--session-id" && has_value) {
      if (!ParseNumber(argv[++index], options.recorder.session_id) ||
          options.recorder.session_id == 0) {
        return false;
      }
    } else if (argument == "--main-ring-words" && has_value) {
      if (!ParseNumber(argv[++index], options.recorder.main_ring_words)) {
        return false;
      }
    } else if (argument == "--worker-ring-words" && has_value) {
      if (!ParseNumber(argv[++index], options.recorder.worker_ring_words)) {
        return false;
      }
    } else if (argument == "--disk-reserve-bytes" && has_value) {
      if (!ParseNumber(argv[++index], options.recorder.disk_reserve_bytes)) {
        return false;
      }
    } else if (argument == "--max-rings" && has_value) {
      if (!ParseNumber(argv[++index], number) || number == 0 || number > 65536) {
        return false;
      }
      options.recorder.max_rings = static_cast<std::uint32_t>(number);
    } else if (argument == "--end-grace-ms" && has_value) {
      if (!ParseNumber(argv[++index], number) || number > 600000) {
        return false;
      }
      options.recorder.end_grace_ms = static_cast<std::uint32_t>(number);
    } else if (argument == "--recover-only") {
      options.recover_only = true;
    } else if (argument == "--no-full-sync") {
      options.recorder.full_sync = false;
    } else {
      return false;
    }
  }
  if (options.recorder.directory.empty() || options.recorder.session_id == 0) {
    return false;
  }
  if (options.recover_only) {
    return options.socket_path.empty() && options.token_path.empty();
  }
  return !options.socket_path.empty() && !options.token_path.empty();
}

bool InstallSignalHandlers() noexcept {
  // The recorder must outlive the browser it records: Ctrl-C reaches every
  // process of the terminal's group, and stopping with the browser would lose
  // the words the page threads still send while they close. The launcher starts
  // it with SIGINT ignored and only its SIGTERM ends it. An ignored SIGINT stays
  // ignored; a recorder run by hand, with the default, stops on it as before.
  struct sigaction inherited {};
  const bool interrupt_ignored =
      sigaction(SIGINT, nullptr, &inherited) == 0 && inherited.sa_handler == SIG_IGN;
  if (!(interrupt_ignored ? StopSignal::Install({SIGTERM})
                          : StopSignal::Install({SIGINT, SIGTERM}))) {
    return false;
  }
  struct sigaction pipe_action {};
  pipe_action.sa_handler = SIG_IGN;
  sigemptyset(&pipe_action.sa_mask);
  return sigaction(SIGPIPE, &pipe_action, nullptr) == 0;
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
    std::cerr << "Recorder connection peer is not the current user\n";
    return false;
  }
  reb::LocalIpcHello hello;
  std::string error;
  if (!reb::ReadExact(descriptor, std::as_writable_bytes(std::span(&hello, 1)), error)) {
    std::cerr << "Unable to read recorder authentication: " << error << '\n';
    return false;
  }
  const bool reserved_clear = std::ranges::all_of(
      hello.reserved, [](const std::byte value) { return value == std::byte{0}; });
  if (hello.magic != reb::kLocalIpcMagic || hello.version != reb::kLocalIpcVersion ||
      hello.size != sizeof(reb::LocalIpcHello) || hello.session_id != session_id ||
      !reserved_clear || !reb::ConstantTimeTokenEquals(hello.token, expected_token)) {
    std::cerr << "Recorder authentication rejected\n";
    return false;
  }
  return true;
}

class DescriptorList final {
 public:
  DescriptorList() = default;
  DescriptorList(const DescriptorList&) = delete;
  DescriptorList& operator=(const DescriptorList&) = delete;
  ~DescriptorList() {
    for (const int descriptor : descriptors_) {
      close(descriptor);
    }
  }
  void Add(const int descriptor) { descriptors_.push_back(descriptor); }
  [[nodiscard]] const std::vector<int>& get() const noexcept { return descriptors_; }

 private:
  std::vector<int> descriptors_;
};

rec::RecorderReply Handle(rec::Recorder& recorder,
                          const rec::RecorderRequest& request,
                          std::set<std::uint64_t>& owners,
                          DescriptorList& descriptors) {
  rec::RecorderReply reply;
  switch (request.kind) {
    case rec::RecorderRequestKind::kGrant: {
      const std::uint64_t wanted =
          static_cast<std::uint64_t>(request.main_rings) + request.worker_rings;
      if (request.owner == 0 || wanted == 0 || wanted > rec::kMaxRingsPerGrant) {
        reply.status = rec::RecorderStatus::kInvalid;
        break;
      }
      std::vector<rec::GrantedRing> granted;
      reply.status =
          recorder.Grant(request.owner, request.main_rings, request.worker_rings, granted);
      owners.insert(request.owner);
      for (const rec::GrantedRing& ring : granted) {
        reply.rings[reply.ring_count].stream_number = ring.stream_number;
        reply.rings[reply.ring_count].capacity_words = ring.capacity_words;
        reply.rings[reply.ring_count].role = ring.role;
        ++reply.ring_count;
        descriptors.Add(ring.descriptor);
      }
      break;
    }
    case rec::RecorderRequestKind::kRelease:
      recorder.Release(request.owner, request.unused == 1);
      owners.erase(request.owner);
      break;
    case rec::RecorderRequestKind::kAnnounce:
      reply.status = recorder.Announce(request.owner, request.process_id);
      // A connection that announced an owner releases it when it closes, like
      // one that was granted rings.
      if (reply.status == rec::RecorderStatus::kOk) {
        owners.insert(request.owner);
      }
      break;
    case rec::RecorderRequestKind::kStatus: {
      const rec::RecorderCounters counters = recorder.Counters();
      reply.counters[0] = counters.rings_granted;
      reply.counters[1] = counters.rings_claimed;
      reply.counters[2] = counters.streams_sealed;
      reply.counters[3] = counters.disk_full ? 1 : 0;
      reply.counters[4] = counters.ending ? 1 : 0;
      break;
    }
    default:
      reply.status = rec::RecorderStatus::kInvalid;
      break;
  }
  return reply;
}

void ServeConnection(const int raw_descriptor, rec::Recorder& recorder) {
  const ScopedDescriptor connection(raw_descriptor);
  std::set<std::uint64_t> owners;
  for (;;) {
    const StopSignal::Wait wait = StopSignal::Readable(connection.get(), -1);
    if (wait == StopSignal::Wait::kInterrupted) {
      continue;
    }
    if (wait != StopSignal::Wait::kReady) {
      break;
    }
    rec::RecorderRequest request;
    bool closed = false;
    std::string error;
    if (!rec::ReceiveRequest(connection.get(), request, closed, error)) {
      if (!closed) {
        std::cerr << "Recorder connection closed: " << error << '\n';
      }
      break;
    }
    DescriptorList descriptors;
    const rec::RecorderReply reply = Handle(recorder, request, owners, descriptors);
    if (request.kind == rec::RecorderRequestKind::kRelease) {
      continue;  // the browser thread that sent it does not wait for an answer
    }
    if (!rec::SendReply(connection.get(), reply, descriptors.get(), error)) {
      std::cerr << "Unable to answer the browser: " << error << '\n';
      break;
    }
  }
  // The browser is gone or finished: rings no thread claimed are of no use.
  // Rings a thread claimed stay, and the recorder seals them from the ring.
  // Nobody said of these processes that they never got a page.
  for (const std::uint64_t owner : owners) {
    recorder.Release(owner, false);
  }
}

struct Connection final {
  std::thread thread;
  std::atomic<bool> done{false};
};

void ReapConnections(std::list<std::unique_ptr<Connection>>& connections, const bool all) {
  for (auto it = connections.begin(); it != connections.end();) {
    if (all || (*it)->done.load(std::memory_order_acquire)) {
      if ((*it)->thread.joinable()) {
        (*it)->thread.join();
      }
      it = connections.erase(it);
    } else {
      ++it;
    }
  }
}

void AcceptConnections(const int listener,
                       const Options& options,
                       const reb::LocalIpcToken& token,
                       rec::Recorder& recorder) {
  std::list<std::unique_ptr<Connection>> connections;
  // A recorder whose disk is full has told every page thread to stop waiting
  // for it and stores nothing more, so it ends by itself and says why in its
  // exit status (3) instead of idling until the session notices.
  while (!StopSignal::Requested() && !recorder.disk_full()) {
    const StopSignal::Wait wait = StopSignal::Readable(listener, 500);
    ReapConnections(connections, false);
    // A process that loses its parent is adopted by another (launchd, or a
    // subreaper), so a changed parent is how it knows. It stops as a SIGTERM
    // would stop it, sent to itself so that the connection threads, which wait on
    // the same stop, end too: the streams are drained and the manifest closed.
    if (options.parent_pid > 1 && getppid() != options.parent_pid) {
      std::cerr << "Recorder: the process that started it is gone, so it stops and closes the "
                   "recording\n";
      raise(SIGTERM);
      break;
    }
    if (wait == StopSignal::Wait::kStopped) {
      break;
    }
    if (wait != StopSignal::Wait::kReady) {
      continue;
    }
    const int raw = accept(listener, nullptr, nullptr);
    if (raw < 0) {
      if (errno != EINTR && errno != EAGAIN) {
        std::cerr << "Unable to accept a recorder connection: " << std::strerror(errno) << '\n';
      }
      continue;
    }
    const timeval handshake{kHandshakeSeconds, 0};
    static_cast<void>(setsockopt(raw, SOL_SOCKET, SO_RCVTIMEO, &handshake, sizeof(handshake)));
    if (connections.size() >= kMaxConnections ||
        !Authenticate(raw, options.recorder.session_id, token)) {
      close(raw);
      continue;
    }
    // A trusted connection stays idle for as long as no page process starts.
    const timeval none{};
    static_cast<void>(setsockopt(raw, SOL_SOCKET, SO_RCVTIMEO, &none, sizeof(none)));
    auto entry = std::make_unique<Connection>();
    Connection* const raw_entry = entry.get();
    // The thread owns the descriptor from here.
    raw_entry->thread = std::thread([raw, raw_entry, &recorder] {
      ServeConnection(raw, recorder);
      raw_entry->done.store(true, std::memory_order_release);
    });
    connections.push_back(std::move(entry));
  }
  ReapConnections(connections, true);
}

// Listens until a stop is requested. False when the socket could not be set up.
bool Serve(const Options& options, rec::Recorder& recorder) {
  reb::LocalIpcToken token{};
  std::string error;
  if (!reb::LoadLocalIpcToken(options.token_path, token, error)) {
    std::cerr << error << '\n';
    return false;
  }
  const ScopedDescriptor listener(reb::ListenOnLocalSocket(options.socket_path, error));
  if (!listener.is_valid()) {
    std::cerr << error << '\n';
    return false;
  }
  const ScopedSocketPath socket_path(options.socket_path);
  std::cerr << "Recorder listening on " << options.socket_path << '\n';
  AcceptConnections(listener.get(), options, token, recorder);
  return true;
}

int Report(const rec::RecorderResult& result) {
  std::cerr << "Recorder result: closed=" << (result.closed ? 1 : 0)
            << " disk_full=" << (result.disk_full ? 1 : 0) << " streams=" << result.streams
            << " words=" << result.words << " streams_not_whole=" << result.streams_not_whole
            << '\n';
  for (const std::string& reason : result.incomplete) {
    std::cerr << "Recorder incomplete: " << reason << '\n';
  }
  if (!result.closed) {
    return kExitNotClosed;
  }
  return result.disk_full ? kExitDiskFull : kExitClosed;
}

}  // namespace

int main(const int argc, char* argv[]) {
  umask(S_IRWXG | S_IRWXO);
  Options options;
  if (!ParseOptions(argc, argv, options)) {
    PrintUsage(argv[0]);
    return kExitUsage;
  }
  if (!InstallSignalHandlers()) {
    std::cerr << "Unable to install recorder signal handlers: " << std::strerror(errno) << '\n';
    return kExitError;
  }
  if (options.recover_only) {
    options.recorder.end_grace_ms = 0;
  } else {
    options.parent_pid = getppid();
  }

  std::string error;
  rec::Recorder recorder(options.recorder);
  if (!recorder.Start(error)) {
    std::cerr << "Unable to start the recorder: " << error << '\n';
    return kExitError;
  }
  if (!options.recover_only && !Serve(options, recorder)) {
    static_cast<void>(recorder.Finish());
    return kExitError;
  }
  return Report(recorder.Finish());
}
