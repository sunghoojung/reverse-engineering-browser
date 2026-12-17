#ifndef REB_TESTS_RECORDING_PROCESS_SUPPORT_HPP_
#define REB_TESTS_RECORDING_PROCESS_SUPPORT_HPP_

// Processes and files for the recording tests: producers that are separate
// processes (this test binary run again with --child-producer), the recorder
// service binary, and a reader of what a recording stored.

#include <fcntl.h>
#include <signal.h>
#include <spawn.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <string>
#include <thread>
#include <vector>

#include "reb/local_ipc.hpp"
#include "reb/recording_format.hpp"
#include "reb/recording_ipc.hpp"
#include "recording_test_support.hpp"

extern char** environ;

namespace reb::recording::test {

inline std::string self_path;

// The session every test recording belongs to.
inline constexpr std::uint64_t kSessionId = 4242;

// A folder under the temporary directory that is removed with the object.
class TempDirectory final {
 public:
  explicit TempDirectory(const std::string& name) {
    const char* base = std::getenv("TMPDIR");
    std::string pattern = std::string(base != nullptr && *base != '\0' ? base : "/tmp");
    if (pattern.back() != '/') {
      pattern += '/';
    }
    pattern += "reb-" + name + "-XXXXXX";
    std::vector<char> buffer(pattern.begin(), pattern.end());
    buffer.push_back('\0');
    if (mkdtemp(buffer.data()) == nullptr) {
      std::cerr << "cannot make a temporary folder\n";
      std::exit(2);
    }
    path_ = buffer.data();
  }
  TempDirectory(const TempDirectory&) = delete;
  TempDirectory& operator=(const TempDirectory&) = delete;
  ~TempDirectory() {
    std::error_code ignored;
    std::filesystem::remove_all(path_, ignored);
  }
  [[nodiscard]] const std::string& path() const { return path_; }

 private:
  std::string path_;
};

// Shared between a producer process and the test: how far it got. `begun`
// counts items started and `done` items finished, so a kill at any moment
// leaves done <= items stored <= begun.
struct Progress {
  std::atomic<std::uint64_t> begun;
  std::atomic<std::uint64_t> done;
  std::atomic<std::uint64_t> gave_up;      // GaveUpReason, 0 if it did not
  std::atomic<std::uint64_t> items_after;  // items produced after it gave up
};

class ProgressFile final {
 public:
  explicit ProgressFile(const std::string& path, const bool create) {
    descriptor_ = open(path.c_str(), O_RDWR | (create ? O_CREAT : 0), 0600);
    if (descriptor_ < 0 || (create && ftruncate(descriptor_, 4096) != 0)) {
      std::cerr << "cannot open progress file\n";
      std::exit(2);
    }
    void* map = mmap(nullptr, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, descriptor_, 0);
    if (map == MAP_FAILED) {
      std::cerr << "cannot map progress file\n";
      std::exit(2);
    }
    progress_ = static_cast<Progress*>(map);
  }
  ProgressFile(const ProgressFile&) = delete;
  ProgressFile& operator=(const ProgressFile&) = delete;
  ~ProgressFile() {
    munmap(progress_, 4096);
    close(descriptor_);
  }
  [[nodiscard]] Progress& get() const { return *progress_; }

 private:
  int descriptor_ = -1;
  Progress* progress_ = nullptr;
};

// The producer process: `--child-producer FD SEED PROGRESS MODE ITEMS`.
//   finish   makes ITEMS items, ends the stream like a normal teardown, exits 0
//   forever  makes items until killed; if it gives up it makes 20000 more and
//            exits 7, which shows the thread went on running
inline int RunChildProducer(const int argc, char* argv[]) {
  if (argc < 7) {
    return 2;
  }
  const int descriptor = std::atoi(argv[2]);
  const std::uint64_t seed = std::strtoull(argv[3], nullptr, 10);
  const ProgressFile progress_file(argv[4], false);
  Progress& progress = progress_file.get();
  const std::string mode = argv[5];
  const std::uint64_t items = std::strtoull(argv[6], nullptr, 10);
  MappedRing ring;
  if (!ring.Map(descriptor)) {
    return 3;
  }
  if (!RingProducer::TryClaim(ring.view, static_cast<std::uint32_t>(getpid()), 1, kThreadMain)) {
    return 4;
  }
  RingProducer producer;
  WaitPolicy policy;
  // A test that cannot wait out the contract's 10 seconds of silence shortens
  // it here. The default is the contract's.
  if (const char* stale_ms = std::getenv("REB_TEST_HEARTBEAT_STALE_MS")) {
    policy.heartbeat_stale_ns = std::strtoull(stale_ms, nullptr, 10) * 1'000'000U;
  }
  producer.Start(ring.view, policy);
  ModelRecorder<RingProducer> recorder(producer);
  recorder.Begin();
  Rng rng(seed);
  std::uint64_t index = 0;
  for (;; ++index) {
    if (mode == "finish" && index == items) {
      break;
    }
    progress.begun.store(index + 1, std::memory_order_release);
    ApplyItem(recorder, rng, index);
    progress.done.store(index + 1, std::memory_order_release);
    if (recorder.ended()) {
      progress.gave_up.store(static_cast<std::uint64_t>(producer.gave_up()),
                             std::memory_order_release);
      for (std::uint64_t more = 0; more < 20000; ++more) {
        ApplyItem(recorder, rng, ++index);
        progress.items_after.store(more + 1, std::memory_order_release);
      }
      producer.SetDiscarded(recorder.discarded());
      producer.MarkEnded();
      return 7;
    }
  }
  const std::uint64_t end_words[] = {0};
  recorder.AppendRecord(0x08, 1, end_words, 1);
  recorder.End();
  producer.SetDiscarded(recorder.discarded());
  producer.MarkEnded();
  return 0;
}

// Starts a producer process that inherits `descriptor`.
inline pid_t SpawnProducer(const int descriptor,
                           const std::uint64_t seed,
                           const std::string& progress_path,
                           const std::string& mode,
                           const std::uint64_t items) {
  fcntl(descriptor, F_SETFD, 0);
  const std::string fd = std::to_string(descriptor);
  const std::string seed_text = std::to_string(seed);
  const std::string items_text = std::to_string(items);
  std::vector<const char*> args = {
      self_path.c_str(),     "--child-producer", fd.c_str(),         seed_text.c_str(),
      progress_path.c_str(), mode.c_str(),       items_text.c_str(), nullptr};
  pid_t pid = 0;
  if (posix_spawn(&pid, self_path.c_str(), nullptr, nullptr, const_cast<char* const*>(args.data()),
                  environ) != 0) {
    return -1;
  }
  return pid;
}

// Waits for a process; its exit code, or 128 + the signal that ended it.
inline int Reap(const pid_t pid) {
  int status = 0;
  while (waitpid(pid, &status, 0) < 0) {
    if (errno != EINTR) {
      return -1;
    }
  }
  return WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
}

inline std::string DirectoryOf(const std::string& path) {
  const std::size_t slash = path.rfind('/');
  return slash == std::string::npos ? "." : path.substr(0, slash);
}

// A sibling program of this test in the build folder.
inline std::string SiblingBinary(const std::string& name) {
  return DirectoryOf(DirectoryOf(self_path)) + "/" + name;
}

// Every stored word of a stream, from its chunk files, in order. Reads what the
// files hold, whatever the manifest says.
inline std::vector<std::uint64_t> ReadStreamWords(const std::string& directory,
                                                  const std::uint64_t stream) {
  std::vector<std::uint64_t> words;
  for (std::uint64_t chunk = 0;; ++chunk) {
    std::ifstream file(ChunkPath(directory, stream, chunk), std::ios::binary);
    if (!file) {
      break;
    }
    ChunkHeader header{};
    file.read(reinterpret_cast<char*>(&header), sizeof(header));
    std::vector<std::uint64_t> block(std::size_t{1} << 16);
    while (file) {
      file.read(reinterpret_cast<char*>(block.data()),
                static_cast<std::streamsize>(block.size() * sizeof(std::uint64_t)));
      const auto got = static_cast<std::size_t>(file.gcount()) / sizeof(std::uint64_t);
      words.insert(words.end(), block.begin(), block.begin() + static_cast<std::ptrdiff_t>(got));
    }
  }
  return words;
}

inline Manifest ReadManifestFile(const std::string& directory) {
  std::ifstream file(ManifestPath(directory), std::ios::binary);
  const std::string text((std::istreambuf_iterator<char>(file)), std::istreambuf_iterator<char>());
  Manifest manifest;
  std::string error;
  if (!ParseManifest(text, manifest, error)) {
    std::cerr << "manifest: " << error << '\n';
  }
  return manifest;
}

// What a reader makes of the last word of a stream whose producer was killed:
// the word that was in progress (protocol: "Shared ring"). Among a record's
// words it is not evidence, whatever it holds, because the writer prepares each
// word as 1 before it stores the real one, so the record is cut and the word
// goes; 0 holds nothing and goes too; anywhere else it counts.
inline std::vector<std::uint64_t> JudgeLastWord(std::vector<std::uint64_t> words) {
  std::uint64_t owed = 0;
  for (std::size_t index = 0; index < words.size(); ++index) {
    const std::uint64_t word = words[index];
    const bool last = index + 1 == words.size();
    if (owed > 0) {
      if (last) {
        words.pop_back();
      }
      --owed;
    } else if (last && word == 0) {
      words.pop_back();
    } else if ((word & kRecordBit) != 0 && (word & kJsEntryBit) == 0) {
      owed = (word >> 48) & 0xff;
    }
  }
  return words;
}

// True when `stored` decodes to a prefix of what `expected` decodes to and is
// at least as long as `at_least`. With `killed_producer`, `stored` ends with the
// word in progress, which is judged first.
inline bool IsPrefixStream(std::vector<std::uint64_t> stored,
                           const std::vector<std::uint64_t>& expected,
                           const std::vector<std::uint64_t>& at_least,
                           std::string& why,
                           const bool killed_producer = false) {
  if (killed_producer) {
    stored = JudgeLastWord(std::move(stored));
  }
  const std::vector<Atom> have = Decode(stored);
  const std::vector<Atom> full = Decode(expected);
  const std::vector<Atom> floor = Decode(at_least);
  if (have.size() > full.size()) {
    why = "the stored stream holds " + std::to_string(have.size()) +
          " things and the stream the producer was making holds only " +
          std::to_string(full.size());
    return false;
  }
  for (std::size_t index = 0; index < have.size(); ++index) {
    if (!(have[index] == full[index])) {
      why = "the stored stream differs from the producer's at thing " + std::to_string(index) +
            " of " + std::to_string(have.size());
      return false;
    }
  }
  if (have.size() < floor.size()) {
    why = "the stored stream holds " + std::to_string(have.size()) + " things and the producer " +
          "had finished " + std::to_string(floor.size());
    return false;
  }
  return true;
}

inline std::uint64_t NowMs() {
  return static_cast<std::uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
                                        std::chrono::steady_clock::now().time_since_epoch())
                                        .count());
}

// A recorder that is a separate process.
class RecorderProcess final {
 public:
  RecorderProcess(const std::string& directory,
                  const std::string& scratch,
                  std::vector<std::string> extra = {})
      : directory_(directory), socket_(scratch + "/recorder.sock"), token_(scratch + "/token") {
    std::string error;
    reb::LocalIpcToken token{};
    if (!reb::LoadOrCreateLocalIpcToken(token_, token, error)) {
      std::cerr << "token: " << error << '\n';
      std::exit(2);
    }
    // What the launcher does before it starts a recorder again: a dead
    // recorder's socket file would pass for a ready one.
    unlink(socket_.c_str());
    std::vector<std::string> args = {SiblingBinary("reb-recorder"),
                                     "--directory",
                                     directory,
                                     "--session-id",
                                     std::to_string(kSessionId),
                                     "--socket",
                                     socket_,
                                     "--token-file",
                                     token_,
                                     "--main-ring-words",
                                     "4096",
                                     "--worker-ring-words",
                                     "4096",
                                     "--disk-reserve-bytes",
                                     std::to_string(std::uint64_t{64} << 20),
                                     "--end-grace-ms",
                                     "1500"};
    args.insert(args.end(), extra.begin(), extra.end());
    Spawn(args);
    for (int wait = 0; wait < 500 && access(socket_.c_str(), F_OK) != 0; ++wait) {
      std::this_thread::sleep_for(std::chrono::milliseconds(10));
    }
  }
  // `--recover-only`: seals what an earlier recorder left, opens no socket.
  struct RecoverOnly {};
  RecorderProcess(RecoverOnly, const std::string& directory) : directory_(directory) {
    Spawn({SiblingBinary("reb-recorder"), "--directory", directory, "--session-id",
           std::to_string(kSessionId), "--recover-only"});
  }
  RecorderProcess(const RecorderProcess&) = delete;
  RecorderProcess& operator=(const RecorderProcess&) = delete;
  ~RecorderProcess() {
    if (pid_ > 0) {
      kill(pid_, SIGKILL);
      Reap(pid_);
    }
  }

  [[nodiscard]] bool Connect(RecorderClient& client) const {
    std::string error;
    if (!client.Connect(socket_, token_, kSessionId, error)) {
      std::cerr << "connect: " << error << '\n';
      return false;
    }
    return true;
  }
  [[nodiscard]] pid_t pid() const { return pid_; }
  // SIGTERM and the exit status.
  int Stop() {
    kill(pid_, SIGTERM);
    const int status = Reap(pid_);
    pid_ = -1;
    return status;
  }
  int Kill() {
    kill(pid_, SIGKILL);
    const int status = Reap(pid_);
    pid_ = -1;
    return status;
  }
  int Wait() {
    const int status = Reap(pid_);
    pid_ = -1;
    return status;
  }

 private:
  void Spawn(const std::vector<std::string>& args) {
    std::vector<const char*> argv;
    for (const std::string& argument : args) {
      argv.push_back(argument.c_str());
    }
    argv.push_back(nullptr);
    if (posix_spawn(&pid_, argv[0], nullptr, nullptr, const_cast<char* const*>(argv.data()),
                    environ) != 0) {
      std::cerr << "cannot start " << args[0] << '\n';
      std::exit(2);
    }
  }

  std::string directory_;
  std::string socket_;
  std::string token_;
  pid_t pid_ = -1;
};

// Waits until `condition()` or `timeout_ms` pass.
template <typename Condition>
bool WaitFor(const std::uint64_t timeout_ms, Condition condition) {
  const std::uint64_t started = NowMs();
  while (NowMs() - started < timeout_ms) {
    if (condition()) {
      return true;
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(2));
  }
  return condition();
}

}  // namespace reb::recording::test

#endif  // REB_TESTS_RECORDING_PROCESS_SUPPORT_HPP_
