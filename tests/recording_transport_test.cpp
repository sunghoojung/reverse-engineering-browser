// Carries recording streams from producers to disk (services/recorder,
// src/recording): a producer that ends, a producer killed at random moments,
// many streams at once, a stalled and a killed recorder, a recorder that
// restarts over what it left, and a disk that fills. Every stream is read back
// from its files and compared with the stream the producer was making.
#include <fcntl.h>
#include <sys/file.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <sys/un.h>

#include <algorithm>
#include <atomic>
#include <cerrno>
#include <chrono>
#include <cstdint>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <memory>
#include <set>
#include <string>
#include <thread>
#include <vector>

#include "reb/local_ipc.hpp"
#include "reb/recorder.hpp"
#include "reb/recording_ipc.hpp"
#include "reb/recording_verify.hpp"
#include "recording_process_support.hpp"

namespace {

using namespace reb::recording;
using namespace reb::recording::test;

RecorderOptions Options(const std::string& directory,
                        const std::uint64_t main_words = 4096,
                        const std::uint64_t worker_words = 4096) {
  RecorderOptions options;
  options.directory = directory;
  options.session_id = kSessionId;
  options.main_ring_words = main_words;
  options.worker_ring_words = worker_words;
  options.disk_reserve_bytes = std::uint64_t{64} << 20;
  options.end_grace_ms = 1500;
  return options;
}

std::uint64_t FreeBytesOf(const std::string& path) {
  struct statvfs info {};
  if (statvfs(path.c_str(), &info) != 0) {
    return 0;
  }
  return static_cast<std::uint64_t>(info.f_bavail) * info.f_frsize;
}

const StreamVerdict* Find(const VerifyReport& report, const std::uint64_t stream) {
  for (const StreamVerdict& verdict : report.streams) {
    if (verdict.stream == stream) {
      return &verdict;
    }
  }
  return nullptr;
}

std::string Describe(const VerifyReport& report) {
  return "\n" + FormatReport(report);
}

// -- The socket a service listens on ---------------------------------------------

// The launcher starts the browser, and a test its client, as soon as a service's
// socket file exists. So the file may not exist before the service listens: a
// client that comes in between is refused, and the browser then leaves the
// recorder alone for ten seconds.
void TestSocketFileAppearsOnlyOnceItListens() {
  const TempDirectory directory("socket");
  const std::string path = directory.path() + "/service.sock";
  sockaddr_un address{};
  address.sun_family = AF_UNIX;
  if (path.size() >= sizeof(address.sun_path)) {
    Check(false, "the test's socket path is short enough");
    return;
  }
  std::copy(path.begin(), path.end(), address.sun_path);
  int refused = 0;
  int unseen = 0;
  for (int round = 0; round < 400; ++round) {
    std::atomic<bool> watching{false};
    std::atomic<int> result{-1};
    std::thread client([&] {
      const int descriptor = socket(AF_UNIX, SOCK_STREAM, 0);
      const std::uint64_t deadline = NowMs() + 10'000;
      watching.store(true);
      while (access(path.c_str(), F_OK) != 0 && NowMs() < deadline) {
      }
      if (connect(descriptor, reinterpret_cast<const sockaddr*>(&address),
                  static_cast<socklen_t>(sizeof(address))) == 0) {
        result.store(0);
      } else {
        result.store(errno);
      }
      close(descriptor);
    });
    while (!watching.load()) {
      std::this_thread::yield();
    }
    std::string error;
    const int listener = reb::ListenOnLocalSocket(path, error);
    client.join();
    Check(listener >= 0, "the service listens: " + error);
    refused += result.load() == ECONNREFUSED ? 1 : 0;
    unseen += result.load() != 0 && result.load() != ECONNREFUSED ? 1 : 0;
    close(listener);
    unlink(path.c_str());
  }
  Check(refused == 0 && unseen == 0,
        "every client that sees the file can connect: " + std::to_string(refused) + " refused, " +
            std::to_string(unseen) + " failed otherwise, of 400");

  std::string error;
  const int listener = reb::ListenOnLocalSocket(path, error);
  struct stat status {};
  Check(listener >= 0 && lstat(path.c_str(), &status) == 0 && S_ISSOCK(status.st_mode) &&
            (status.st_mode & 0777) == 0600,
        "the socket file is there and user-only: " + error);
  const ino_t first = status.st_ino;
  const int second = reb::ListenOnLocalSocket(path, error);
  Check(second < 0 && lstat(path.c_str(), &status) == 0 && status.st_ino == first,
        "a second service is refused and replaces nothing");
  std::size_t entries = 0;
  for ([[maybe_unused]] const auto& entry : std::filesystem::directory_iterator(directory.path())) {
    ++entries;
  }
  Check(entries == 1, "nothing but the socket is left in the folder, found " +
                          std::to_string(entries) + " entries");
  close(listener);
}

// -- A producer that ends --------------------------------------------------------

void TestEndedStream() {
  const TempDirectory directory("ended");
  const std::string recording = directory.path() + "/recording";
  Recorder recorder(Options(recording));
  std::string error;
  Check(recorder.Start(error), "the recorder starts: " + error);
  std::vector<GrantedRing> granted;
  Check(recorder.Grant(1, 1, 0, granted) == RecorderStatus::kOk && granted.size() == 1,
        "a ring is granted");
  const std::string progress_path = directory.path() + "/progress";
  const ProgressFile progress(progress_path, true);
  constexpr std::uint64_t kSeed = 11;
  constexpr std::uint64_t kItems = 300000;
  const pid_t pid = SpawnProducer(granted[0].descriptor, kSeed, progress_path, "finish", kItems);
  close(granted[0].descriptor);
  Check(pid > 0 && Reap(pid) == 0, "the producer ends normally");
  const RecorderResult result = recorder.Finish();
  Check(result.closed && !result.disk_full && result.streams == 1 && result.streams_not_whole == 0,
        "the recorder closes with one whole stream");
  const VerifyReport report = VerifyRecording(recording);
  Check(report.complete(), "the verifier finds the recording complete" + Describe(report));
  const StreamVerdict* verdict = Find(report, granted[0].stream_number);
  Check(verdict != nullptr && verdict->state == StreamState::kEnded, "the stream is ended");
  Check(ReadStreamWords(recording, granted[0].stream_number) == ExpectedWords(kSeed, kItems, true),
        "every word of 300000 items is stored, in order");
  Check(!std::filesystem::exists(recording + "/rings/" + std::to_string(granted[0].stream_number) +
                                 ".ring"),
        "the ring file is removed once its stream is durable in the manifest");
}

// -- A producer killed at a random moment -----------------------------------------

void TestKilledAtRandomMoments() {
  constexpr int kTrials = 24;
  int killed_inside_record = 0;
  int no_claim = 0;
  for (int trial = 0; trial < kTrials; ++trial) {
    const TempDirectory directory("kill");
    const std::string recording = directory.path() + "/recording";
    Recorder recorder(Options(recording));
    std::string error;
    Check(recorder.Start(error), "the recorder starts: " + error);
    std::vector<GrantedRing> granted;
    Check(recorder.Grant(1, 1, 0, granted) == RecorderStatus::kOk, "a ring is granted");
    const std::string progress_path = directory.path() + "/progress";
    const ProgressFile progress(progress_path, true);
    const std::uint64_t seed = 500 + static_cast<std::uint64_t>(trial);
    const pid_t pid = SpawnProducer(granted[0].descriptor, seed, progress_path, "forever", 0);
    close(granted[0].descriptor);
    Rng timing(seed * 7919);
    if (trial % 6 == 0) {
      // Straight after the spawn: before the claim, or in it.
      std::this_thread::sleep_for(std::chrono::microseconds(timing.Below(15000)));
    } else {
      Check(WaitFor(10000, [&] { return progress.get().begun.load() > 0; }),
            "the producer starts making items");
      std::this_thread::sleep_for(std::chrono::microseconds(timing.Below(60000)));
    }
    kill(pid, SIGKILL);
    Check(Reap(pid) == 128 + SIGKILL, "the producer was killed");
    const std::uint64_t begun = progress.get().begun.load();
    const std::uint64_t done = progress.get().done.load();
    const RecorderResult result = recorder.Finish();
    const std::string label = "trial " + std::to_string(trial) + " (killed after " +
                              std::to_string(done) + " of " + std::to_string(begun) + " items): ";
    Check(result.closed, label + "the recorder closes the recording");
    const VerifyReport report = VerifyRecording(recording);
    if (report.streams.empty()) {
      // Killed before it claimed the ring: no thread ever wrote to it, so there
      // is no stream and nothing to lose.
      Check(begun == 0, label + "a ring nobody claimed holds no stream");
      ++no_claim;
      continue;
    }
    const StreamVerdict& verdict = report.streams[0];
    Check(verdict.state == StreamState::kProducerGone, label + "the stream is producer_gone");
    if (verdict.words <= 1) {
      // Killed before it stored a whole first word: all there is of the stream
      // is the word in progress, which holds nothing a reader can use.
      Check(!report.incomplete.empty() && !verdict.whole() && !verdict.condition[3],
            label + "a stream with no first record says the recording lost its start" +
                Describe(report));
      ++no_claim;
      continue;
    }
    const std::vector<std::uint64_t> stored = ReadStreamWords(recording, verdict.stream);
    Check(stored.size() == verdict.words, label + "the manifest counts the stored words");
    // A stream whose first record is cut before its coverage word is not whole,
    // and says so; every other one is.
    Check(verdict.whole() == (JudgeLastWord(stored).size() >= 5),
          label + "the stored stream is whole once stream_begin is" + Describe(report));
    std::string why;
    const bool exact = IsPrefixStream(stored, ExpectedWords(seed, begun, false),
                                      ExpectedWords(seed, done, false), why, true);
    Check(exact, label + why);
    if (exact && stored.size() > ExpectedWords(seed, done, false).size()) {
      ++killed_inside_record;
    }
  }
  std::cout << "  kill test: " << kTrials << " producers killed, " << no_claim
            << " before they wrote a word, " << killed_inside_record
            << " with part of an item stored beyond the last finished one\n";
}

// -- A producer killed after every store -----------------------------------------

// A process that lives until it is killed, to claim a ring with: the recorder
// finds out that the producer is gone the way it does for a real one.
pid_t IdleProcess() {
  pid_t pid = 0;
  const char* const args[] = {"/bin/sleep", "600", nullptr};
  if (posix_spawn(&pid, args[0], nullptr, nullptr, const_cast<char* const*>(args), environ) != 0) {
    return -1;
  }
  return pid;
}

// The writer is stopped after store number 1, 2, 3 ... of a stream, in the
// middle of a record's words, of a branch word, of the first record, wherever
// it falls, by throwing out of it: the ring is left exactly as a producer
// killed there leaves it. What the recorder stores must be a prefix of the
// stream, with every word the producer had finished, and the reader must find
// the stream whole as soon as its first record is, whichever word was in
// progress: the real word of a record not yet released, the 1 V8 prepares, a
// branch word with decisions, or nothing.
void TestKilledAfterEveryStore() {
  struct Killed {};
  std::vector<std::uint64_t> points;
  for (std::uint64_t point = 1; point <= 400; ++point) {
    points.push_back(point);
  }
  Rng spread(2024);
  for (int extra = 0; extra < 240; ++extra) {
    points.push_back(401 + spread.Below(5000));
  }
  constexpr std::size_t kBatch = 64;
  std::uint64_t dropped_prepared = 0;
  std::uint64_t dropped_real = 0;
  std::uint64_t kept_decisions = 0;
  std::uint64_t kept_prepared = 0;
  std::uint64_t kept_header = 0;
  std::uint64_t not_whole = 0;
  std::uint64_t streams = 0;
  for (std::size_t first = 0; first < points.size(); first += kBatch) {
    const TempDirectory directory("every-store");
    const std::string recording = directory.path() + "/recording";
    RecorderOptions options = Options(recording, 1024, 1024);
    options.heartbeat_ms = 5;
    options.full_sync = false;
    Recorder recorder(options);
    std::string error;
    Check(recorder.Start(error), "the recorder starts: " + error);
    const std::size_t count = std::min(kBatch, points.size() - first);
    std::vector<GrantedRing> rings;
    for (std::size_t made = 0; made < count; made += 16) {
      std::vector<GrantedRing> granted;
      Check(recorder.Grant(1 + made,
                           static_cast<std::uint32_t>(std::min<std::size_t>(16, count - made)), 0,
                           granted) == RecorderStatus::kOk,
            "rings are granted");
      rings.insert(rings.end(), granted.begin(), granted.end());
    }
    std::vector<std::uint64_t> begun(count);
    std::vector<std::uint64_t> done(count);
    for (std::size_t index = 0; index < count; ++index) {
      const std::uint64_t point = points[first + index];
      const std::uint64_t seed = 7000 + point;
      MappedRing ring;
      Check(ring.Map(rings[index].descriptor), "a producer maps its ring");
      // It lives, so the recorder drains it, until the store it is killed at. Its
      // process is a real one that this test kills there: the recorder asks about
      // the process it saw claim the ring, and the ring's own word is the page's
      // to write, so a death cannot be told to it by writing a dead id there.
      const pid_t holder = IdleProcess();
      Check(holder > 0, "the producer's process starts");
      Check(RingProducer::TryClaim(ring.view, static_cast<std::uint32_t>(holder), 1, kThreadMain),
            "a producer claims its ring");
      RingProducer producer;
      producer.Start(ring.view, WaitPolicy{});
      ModelRecorder<RingProducer> model(producer);
      std::uint64_t stores = 0;
      model.OnStore([&] {
        if (++stores == point) {
          throw Killed{};
        }
      });
      Rng rng(seed);
      std::uint64_t item = 0;
      try {
        model.Begin();
        for (;; ++item) {
          ApplyItem(model, rng, item);
        }
      } catch (const Killed&) {
        // The process is gone from now on.
        kill(holder, SIGKILL);
        Reap(holder);
      }
      begun[index] = item + 1;
      done[index] = item;
      close(rings[index].descriptor);
    }
    const RecorderResult result = recorder.Finish();
    Check(result.closed && result.streams == count, "the recorder closes with every stream");
    const VerifyReport report = VerifyRecording(recording);
    for (std::size_t index = 0; index < count; ++index) {
      const std::uint64_t point = points[first + index];
      const std::uint64_t seed = 7000 + point;
      const std::string label = "killed after store " + std::to_string(point) + ": ";
      const StreamVerdict* verdict = Find(report, rings[index].stream_number);
      if (verdict == nullptr || verdict->state != StreamState::kProducerGone) {
        Check(false, label + "the stream is producer_gone" + Describe(report));
        continue;
      }
      ++streams;
      const std::vector<std::uint64_t> stored = ReadStreamWords(recording, verdict->stream);
      const std::vector<std::uint64_t> judged = JudgeLastWord(stored);
      std::string why;
      const std::vector<std::uint64_t> floor_words = ExpectedWords(seed, done[index], false);
      Check(
          IsPrefixStream(stored, ExpectedWords(seed, begun[index], false), floor_words, why, true),
          label + "what the recorder kept is a prefix with every finished word: " + why);
      // A stream is whole once its first record, with its coverage word, is.
      const bool first_record_whole = judged.size() >= 5;
      Check(verdict->whole() == first_record_whole,
            label + "whole exactly when stream_begin is" + Describe(report));
      Check(first_record_whole || !verdict->condition[3],
            label + "a stream cut inside stream_begin fails condition 3");
      if (!verdict->whole()) {
        ++not_whole;
      }
      if (!stored.empty()) {
        const std::uint64_t last = stored.back();
        const bool dropped = judged.size() < stored.size();
        if (dropped && last == kEmptyBits) {
          ++dropped_prepared;
        } else if (dropped && last != 0) {
          ++dropped_real;
        } else if (!dropped && last == kEmptyBits) {
          ++kept_prepared;
        } else if (!dropped && (last & kRecordBit) != 0) {
          ++kept_header;
        } else if (!dropped && last > 1) {
          ++kept_decisions;
        }
      }
    }
  }
  Check(dropped_prepared > 20 && dropped_real > 20 && kept_prepared > 20 && kept_header > 20 &&
            kept_decisions > 20,
        "the sweep reached every kind of word in progress");
  std::cout << "  kill after every store: " << points.size() << " kill points, " << streams
            << " streams, in a record: " << dropped_prepared << " prepared 1 and " << dropped_real
            << " real word dropped; between records: " << kept_prepared << " prepared 1, "
            << kept_decisions << " branch word, " << kept_header << " header kept; " << not_whole
            << " cut before stream_begin was whole\n";
}

// -- Many streams at once ---------------------------------------------------------

void TestManyStreams() {
  constexpr std::uint32_t kStreams = 64;
  const TempDirectory directory("many");
  const std::string recording = directory.path() + "/recording";
  Recorder recorder(Options(recording, 4096, 2048));
  std::string error;
  Check(recorder.Start(error), "the recorder starts: " + error);
  std::vector<GrantedRing> rings;
  for (std::uint32_t owner = 1; owner <= kStreams / 16; ++owner) {
    std::vector<GrantedRing> granted;
    Check(recorder.Grant(owner, 4, 12, granted) == RecorderStatus::kOk && granted.size() == 16,
          "sixteen rings are granted");
    rings.insert(rings.end(), granted.begin(), granted.end());
  }
  std::vector<std::thread> threads;
  std::vector<std::uint64_t> items(kStreams);
  for (std::uint32_t index = 0; index < kStreams; ++index) {
    items[index] = 4000 + 997 * index;
    threads.emplace_back([&, index] {
      MappedRing ring;
      Check(ring.Map(rings[index].descriptor), "a thread maps its ring");
      Check(RingProducer::TryClaim(ring.view, static_cast<std::uint32_t>(getpid()), index + 1,
                                   index % 5 == 0 ? kThreadMain : kThreadDedicatedWorker),
            "a thread claims its ring");
      RingProducer producer;
      producer.Start(ring.view, WaitPolicy{});
      ModelRecorder<RingProducer> model(producer);
      model.Begin();
      Rng rng(rings[index].stream_number);
      for (std::uint64_t item = 0; item < items[index]; ++item) {
        ApplyItem(model, rng, item);
      }
      const std::uint64_t end_words[] = {0};
      model.AppendRecord(0x08, 1, end_words, 1);
      model.End();
      producer.SetDiscarded(model.discarded());
      producer.MarkEnded();
      Check(producer.gave_up() == GaveUpReason::kNone,
            "no thread gave up while the recorder drained");
    });
  }
  for (std::thread& thread : threads) {
    thread.join();
  }
  for (const GrantedRing& ring : rings) {
    close(ring.descriptor);
  }
  const RecorderResult result = recorder.Finish();
  Check(result.closed && result.streams == kStreams, "the recorder closes with 64 streams");
  const VerifyReport report = VerifyRecording(recording);
  Check(report.complete() && report.whole_streams() == kStreams,
        "every one of 64 streams is whole" + Describe(report));
  std::uint64_t words = 0;
  for (std::uint32_t index = 0; index < kStreams; ++index) {
    const std::vector<std::uint64_t> stored =
        ReadStreamWords(recording, rings[index].stream_number);
    words += stored.size();
    Check(stored == ExpectedWords(rings[index].stream_number, items[index], true),
          "stream " + std::to_string(rings[index].stream_number) + " holds exactly its words");
  }
  std::cout << "  many streams: " << kStreams << " streams, " << words << " words\n";
}

// -- A recorder that is a process ---------------------------------------------------

void TestRecorderProcessGrantsAndEnds() {
  const TempDirectory directory("process");
  const std::string recording = directory.path() + "/recording";
  RecorderProcess recorder(recording, directory.path());
  RecorderClient client;
  Check(recorder.Connect(client), "the browser connects with the token");
  RecorderStatus status = RecorderStatus::kInvalid;
  std::vector<ReceivedRing> rings;
  std::string error;
  Check(client.Grant(77, 1, 2, status, rings, error) && status == RecorderStatus::kOk &&
            rings.size() == 3,
        "three rings arrive with their descriptors: " + error);
  Check(!rings.empty() && rings[0].ring.role == RingRole::kMain &&
            rings[0].ring.capacity_words == 4096 && rings[2].ring.role == RingRole::kWorker,
        "a main ring comes first, then the worker rings");
  RecorderReply reply;
  Check(client.Status(reply, error) && reply.counters[0] == 3 && reply.counters[1] == 0,
        "the recorder counts three rings granted and none claimed");
  // A thread claims one and ends; the others are never used.
  const std::string progress_path = directory.path() + "/progress";
  const ProgressFile progress(progress_path, true);
  const pid_t pid = SpawnProducer(rings[1].descriptor, 21, progress_path, "finish", 50000);
  Check(pid > 0 && Reap(pid) == 0, "a producer writes through a descriptor it received");
  Check(client.Status(reply, error) && reply.counters[1] == 1, "one ring is now claimed");
  Check(client.Release(77, error), "the browser releases the process: " + error);
  std::this_thread::sleep_for(std::chrono::milliseconds(50));
  for (const ReceivedRing& ring : rings) {
    close(ring.descriptor);
  }
  const int status_code = recorder.Stop();
  Check(status_code == 0, "the recorder ends with status 0, got " + std::to_string(status_code));
  const VerifyReport report = VerifyRecording(recording);
  Check(report.complete() && report.streams.size() == 1,
        "one whole stream remains" + Describe(report));
  Check(ReadStreamWords(recording, rings[1].ring.stream_number) == ExpectedWords(21, 50000, true),
        "its words are all there");
  Check(!std::filesystem::exists(recording + "/rings/" +
                                 std::to_string(rings[0].ring.stream_number) + ".ring"),
        "a ring no thread claimed is removed when its process is released");
}

// The browser announces each page process before it asks for its rings. One that
// is never granted a ring is the trace of a renderer whose grant was lost on the
// way: the recording lists it, and does not read as complete. A release is sent
// and not answered, and the connection stays in step.
void TestAnnouncedProcessWithoutRingsIsNamed() {
  const TempDirectory directory("announce");
  const std::string recording = directory.path() + "/recording";
  RecorderProcess recorder(recording, directory.path());
  RecorderClient client;
  Check(recorder.Connect(client), "the browser connects");
  std::string error;
  RecorderStatus status = RecorderStatus::kInvalid;
  Check(client.Announce(91, 4100, status, error) && status == RecorderStatus::kOk,
        "the first process is announced: " + error);
  Check(client.Announce(92, 4200, status, error) && status == RecorderStatus::kOk,
        "the second process is announced: " + error);
  std::vector<ReceivedRing> rings;
  Check(client.Grant(91, 1, 0, status, rings, error) && rings.size() == 1,
        "only the first process gets its ring: " + error);
  const std::string progress_path = directory.path() + "/progress";
  const ProgressFile progress(progress_path, true);
  const pid_t pid = SpawnProducer(rings[0].descriptor, 41, progress_path, "finish", 20000);
  Check(pid > 0 && Reap(pid) == 0, "its thread writes a stream and ends");
  Check(client.Release(91, error) && client.Release(92, error), "both are released: " + error);
  RecorderReply reply;
  Check(client.Status(reply, error) && reply.counters[0] == 1,
        "a release has no reply, so the answer to the next request is its own: " + error);
  close(rings[0].descriptor);
  const int code = recorder.Stop();
  Check(code == 0, "the recorder closes the recording, status " + std::to_string(code));
  const VerifyReport report = VerifyRecording(recording);
  Check(report.manifest_readable && report.closed && report.streams.size() == 1 &&
            report.streams[0].whole(),
        "the one stream is whole" + Describe(report));
  Check(!report.complete(), "and the recording is not complete");
  const Manifest manifest = ReadManifestFile(recording);
  Check(manifest.processes.size() == 2 && manifest.processes[0].owner == 91 &&
            manifest.processes[0].process_id == 4100 && manifest.processes[0].rings == 1 &&
            manifest.processes[1].owner == 92 && manifest.processes[1].process_id == 4200 &&
            manifest.processes[1].rings == 0,
        "the manifest lists both processes and what each was granted");
  bool named = false;
  for (const std::string& reason : report.incomplete) {
    named = named || (reason.find("4200") != std::string::npos &&
                      reason.find("ended without ever being granted a ring") != std::string::npos);
  }
  Check(named && report.incomplete.size() == 1,
        "the reason names the process that got none and no other" + Describe(report));
}

// The browser names a renderer by its host, and a host that lost its process is
// launched again under the same name. Rings the first process had must not
// stand for the second, and a process that ended without a ring keeps its
// reason after a later process under its name is granted some.
void TestRelaunchedProcessIsJudgedByItsOwnRings() {
  const TempDirectory directory("relaunch");
  const std::string recording = directory.path() + "/recording";
  RecorderProcess recorder(recording, directory.path());
  RecorderClient client;
  Check(recorder.Connect(client), "the browser connects");
  std::string error;
  RecorderStatus status = RecorderStatus::kInvalid;
  std::vector<ReceivedRing> rings;
  // Owner 71: a process with a ring that ends, then a second process with none.
  const std::string progress_path = directory.path() + "/progress";
  const ProgressFile progress(progress_path, true);
  // A thread of the process writes a stream into its ring and ends.
  const auto run_thread = [&](const std::uint64_t id) {
    const pid_t pid = SpawnProducer(rings[0].descriptor, id, progress_path, "finish", 20000);
    Check(pid > 0 && Reap(pid) == 0, "a thread of the process writes a stream and ends");
    close(rings[0].descriptor);
    rings.clear();
  };
  Check(client.Announce(71, 5100, status, error) && client.Grant(71, 1, 0, status, rings, error) &&
            rings.size() == 1,
        "the first process of owner 71 gets a ring: " + error);
  run_thread(51);
  Check(client.Release(71, error), "and ends: " + error);
  Check(client.Announce(71, 5200, status, error) && status == RecorderStatus::kOk,
        "the process launched after it is announced: " + error);
  // Owner 73: a process that ends without a ring, then one that gets a ring.
  Check(client.Announce(73, 7100, status, error), "a process of owner 73 is announced: " + error);
  Check(client.Release(73, error), "and ends without a ring: " + error);
  Check(client.Announce(73, 7200, status, error) && client.Grant(73, 1, 0, status, rings, error) &&
            rings.size() == 1,
        "the process launched after it gets a ring: " + error);
  run_thread(52);
  RecorderReply reply;
  Check(client.Status(reply, error), "the recorder answers: " + error);
  const int code = recorder.Stop();
  Check(code == 0, "the recorder closes the recording, status " + std::to_string(code));
  const Manifest manifest = ReadManifestFile(recording);
  const auto names = [&](const std::string& process_id) {
    for (const std::string& reason : manifest.incomplete) {
      if (reason.find("process " + process_id + " ") != std::string::npos) {
        return true;
      }
    }
    return false;
  };
  Check(names("5200"),
        "the process launched after a process with a ring is named for its own lack");
  Check(!names("5100"), "the one that had a ring is not named");
  Check(names("7100"), "a process that ended without a ring stays named");
  Check(!names("7200"), "the one launched after it, which got a ring, is not");
  std::size_t process_reasons = 0;
  for (const std::string& reason : manifest.incomplete) {
    if (reason.find("page process ") != std::string::npos) {
      ++process_reasons;
    }
  }
  Check(process_reasons == 2,
        "and no other process is named, " + std::to_string(process_reasons) + " are");
}

// A process that holds rings and ends without any of its threads having taken
// one is the trace of rings it could not use (a descriptor it could not map, a
// V8 that was not recording): its main thread always takes the first ring. The
// recorder names it when the process is released, before it removes the rings.
void TestProcessWhoseRingsNobodyClaimedIsNamed() {
  const TempDirectory directory("unclaimed");
  const std::string recording = directory.path() + "/recording";
  RecorderProcess recorder(recording, directory.path());
  RecorderClient client;
  Check(recorder.Connect(client), "the browser connects");
  std::string error;
  RecorderStatus status = RecorderStatus::kInvalid;
  std::vector<ReceivedRing> unused;
  std::vector<ReceivedRing> used;
  Check(client.Announce(81, 8100, status, error) && client.Grant(81, 1, 1, status, unused, error) &&
            unused.size() == 2,
        "the first process is granted two rings: " + error);
  Check(client.Announce(82, 8200, status, error) && client.Grant(82, 1, 0, status, used, error) &&
            used.size() == 1,
        "the second process is granted one: " + error);
  const std::string progress_path = directory.path() + "/progress";
  const ProgressFile progress(progress_path, true);
  const pid_t pid = SpawnProducer(used[0].descriptor, 43, progress_path, "finish", 20000);
  Check(pid > 0 && Reap(pid) == 0, "a thread of the second process writes a stream and ends");
  // A third process whose thread is still running when the browser releases it:
  // its ring is claimed and not sealed, so only the ring itself says so.
  std::vector<ReceivedRing> running;
  Check(client.Announce(83, 8300, status, error) &&
            client.Grant(83, 1, 0, status, running, error) && running.size() == 1,
        "the third process is granted one: " + error);
  const std::string running_path = directory.path() + "/running";
  const ProgressFile running_progress(running_path, true);
  const pid_t running_pid = SpawnProducer(running[0].descriptor, 44, running_path, "forever", 0);
  close(running[0].descriptor);
  Check(WaitFor(10000, [&] { return running_progress.get().begun.load() > 0; }),
        "its thread is running");
  // The browser's spare renderers: one that never got a page and claimed nothing,
  // one that never got a page and whose thread had claimed its ring, and one that
  // was granted no ring at all.
  std::vector<ReceivedRing> spare;
  std::vector<ReceivedRing> started;
  Check(client.Announce(84, 8400, status, error) && client.Grant(84, 1, 1, status, spare, error) &&
            spare.size() == 2 && client.Announce(85, 8500, status, error) &&
            client.Grant(85, 1, 0, status, started, error) && started.size() == 1 &&
            client.Announce(86, 8600, status, error),
        "three spare renderers are announced: " + error);
  const pid_t started_pid =
      SpawnProducer(started[0].descriptor, 45, progress_path, "finish", 20000);
  Check(started_pid > 0 && Reap(started_pid) == 0, "a thread of the second writes a stream");
  Check(client.Release(81, error) && client.Release(82, error) && client.Release(83, error) &&
            client.Release(84, error, true) && client.Release(85, error, true) &&
            client.Release(86, error, true),
        "all are released: " + error);
  RecorderReply reply;
  Check(client.Status(reply, error), "the recorder answers: " + error);
  kill(running_pid, SIGKILL);
  static_cast<void>(Reap(running_pid));
  for (const ReceivedRing& ring : unused) {
    close(ring.descriptor);
  }
  close(used[0].descriptor);
  close(started[0].descriptor);
  for (const ReceivedRing& ring : spare) {
    close(ring.descriptor);
  }
  const int code = recorder.Stop();
  Check(code == 0, "the recorder closes the recording, status " + std::to_string(code));
  const Manifest manifest = ReadManifestFile(recording);
  bool unused_named = false;
  bool used_named = false;
  bool running_named = false;
  for (const std::string& reason : manifest.incomplete) {
    const bool claim_reason = reason.find("no thread of it claimed a ring") != std::string::npos;
    unused_named = unused_named || (claim_reason && reason.find("8100") != std::string::npos);
    used_named = used_named || reason.find("8200") != std::string::npos;
    running_named = running_named || reason.find("8300") != std::string::npos;
  }
  Check(unused_named, "the process none of whose rings was claimed is named");
  Check(!used_named, "the process whose thread claimed a ring and ended is not");
  Check(!running_named, "the process whose thread claimed a ring and still ran is not");
  // What the browser says of a spare renderer is kept in the list of processes,
  // and none of them is a loss.
  std::set<std::uint64_t> unused_owners;
  for (const ProcessRecord& process : manifest.processes) {
    if (process.unused) {
      unused_owners.insert(process.owner);
    }
  }
  Check(unused_owners == std::set<std::uint64_t>{84, 86},
        "the spare renderers that claimed no ring are listed as unused, the one that did is not");
  Check(manifest.processes.size() == 6, "and every process is still listed");
  for (const std::string& reason : manifest.incomplete) {
    Check(reason.find("8100") != std::string::npos, "nothing else is a reason: " + reason);
  }
  Manifest again;
  std::string parse_error;
  Check(ParseManifest(ManifestToJson(manifest), again, parse_error) &&
            again.processes.size() == 6 && again.processes[3].unused && !again.processes[4].unused,
        "the field survives a manifest that is read and written again: " + parse_error);
}

// A reply that does not agree with itself is not acted on: the descriptors that
// came with it would be taken for rings that are not theirs.
void TestReplyIsWholeOnlyWhenItAgreesWithItsDescriptors() {
  RecorderReply reply;
  reply.ring_count = 2;
  Check(ReplyIsWhole(reply, 2), "a reply with as many descriptors as rings is whole");
  Check(!ReplyIsWhole(reply, 1), "fewer descriptors than rings is not");
  Check(!ReplyIsWhole(reply, 3), "more descriptors than rings is not");
  reply.ring_count = 0;
  Check(ReplyIsWhole(reply, 0), "a reply of no rings and no descriptors is whole");
  Check(!ReplyIsWhole(reply, 1), "a descriptor that no ring explains is not");
  reply.ring_count = kMaxRingsPerGrant + 1;
  Check(!ReplyIsWhole(reply, kMaxRingsPerGrant + 1), "more rings than a grant carries is not");
  reply.ring_count = 1;
  reply.magic ^= 1;
  Check(!ReplyIsWhole(reply, 1), "a wrong magic is not");
  reply.magic ^= 1;
  reply.version = static_cast<std::uint16_t>(kRecorderProtocolVersion + 1);
  Check(!ReplyIsWhole(reply, 1), "a wrong version is not");
}

// The launcher is killed while the recorder runs. Nothing is left to stop the
// recorder, so it has to end by itself, after it has stored what its producers
// wrote and closed the manifest. Here the recorder is the child of a middle
// process that is killed, which is what the launcher is to the real one.
void TestRecorderEndsWhenItsParentIsKilled() {
  const TempDirectory directory("orphan");
  const std::string recording = directory.path() + "/recording";
  int pipe_fds[2] = {-1, -1};
  Check(pipe(pipe_fds) == 0, "a pipe tells the test which recorder it is");
  const pid_t middle = fork();
  if (middle == 0) {
    close(pipe_fds[0]);
    RecorderProcess recorder(recording, directory.path());
    const pid_t recorder_pid = recorder.pid();
    if (write(pipe_fds[1], &recorder_pid, sizeof(recorder_pid)) !=
        static_cast<ssize_t>(sizeof(recorder_pid))) {
      _exit(2);
    }
    close(pipe_fds[1]);
    // Never destroyed: the test kills this process, and the recorder with it only
    // if it fails to notice.
    pause();
    _exit(0);
  }
  close(pipe_fds[1]);
  pid_t recorder_pid = -1;
  Check(read(pipe_fds[0], &recorder_pid, sizeof(recorder_pid)) ==
                static_cast<ssize_t>(sizeof(recorder_pid)) &&
            recorder_pid > 0,
        "the middle process started a recorder");
  close(pipe_fds[0]);
  RecorderClient client;
  std::string error;
  Check(client.Connect(directory.path() + "/recorder.sock", directory.path() + "/token", kSessionId,
                       error),
        "the browser connects: " + error);
  RecorderStatus status = RecorderStatus::kInvalid;
  std::vector<ReceivedRing> rings;
  Check(client.Grant(77, 1, 0, status, rings, error) && rings.size() == 1, "a ring is granted");
  const std::string progress_path = directory.path() + "/progress";
  const ProgressFile progress(progress_path, true);
  const pid_t producer = SpawnProducer(rings[0].descriptor, 31, progress_path, "finish", 50000);
  Check(producer > 0 && Reap(producer) == 0, "a producer writes its stream and ends");
  // A recorder with its parent alive goes on. It would not, if the check were
  // wrong about who the parent is.
  std::this_thread::sleep_for(std::chrono::milliseconds(1200));
  Check(kill(recorder_pid, 0) == 0, "the recorder runs while its parent does");
  kill(middle, SIGKILL);
  Reap(middle);
  const bool ended = WaitFor(20000, [&] { return kill(recorder_pid, 0) != 0 && errno == ESRCH; });
  if (!ended) {
    kill(recorder_pid, SIGKILL);
  }
  Check(ended, "the recorder ends by itself once its parent is gone");
  const VerifyReport report = VerifyRecording(recording);
  Check(report.manifest_readable && report.closed && report.streams.size() == 1,
        "and it closed the manifest" + Describe(report));
  Check(ReadStreamWords(recording, rings[0].ring.stream_number) == ExpectedWords(31, 50000, true),
        "with every word the producer wrote");
  close(rings[0].descriptor);
}

void TestRecorderRefusesWrongToken() {
  const TempDirectory directory("token");
  const std::string recording = directory.path() + "/recording";
  RecorderProcess recorder(recording, directory.path());
  const std::string bad_token = directory.path() + "/bad-token";
  reb::LocalIpcToken token{};
  std::string error;
  Check(reb::LoadOrCreateLocalIpcToken(bad_token, token, error), "a second token is made");
  RecorderClient client;
  Check(client.Connect(directory.path() + "/recorder.sock", bad_token, kSessionId, error),
        "a connection is accepted for the handshake");
  RecorderStatus status = RecorderStatus::kOk;
  std::vector<ReceivedRing> rings;
  Check(!client.Grant(1, 1, 0, status, rings, error), "a wrong token gets no ring");
  RecorderClient wrong_session;
  Check(wrong_session.Connect(directory.path() + "/recorder.sock", directory.path() + "/token",
                              kSessionId + 1, error),
        "a connection with another session id connects");
  Check(!wrong_session.Grant(1, 1, 0, status, rings, error),
        "another session's client gets no ring");
  struct stat info {};
  Check(stat((directory.path() + "/recorder.sock").c_str(), &info) == 0 &&
            (info.st_mode & (S_IRWXG | S_IRWXO)) == 0,
        "the socket is the user's alone");
  Check(
      stat((recording + "/rings").c_str(), &info) == 0 && (info.st_mode & (S_IRWXG | S_IRWXO)) == 0,
      "the ring folder is the user's alone");
  Check(recorder.Stop() == 0, "the recorder still ends cleanly");
}

// The recorder stops responding. The producer leaves by the contract's bounds,
// and when the recorder comes back the stream says it gave up.
void TestStalledRecorder() {
  const TempDirectory directory("stall");
  const std::string recording = directory.path() + "/recording";
  RecorderProcess recorder(recording, directory.path());
  RecorderClient client;
  Check(recorder.Connect(client), "the browser connects");
  RecorderStatus status = RecorderStatus::kInvalid;
  std::vector<ReceivedRing> rings;
  std::string error;
  Check(client.Grant(1, 1, 0, status, rings, error) && rings.size() == 1, "a ring arrives");
  MappedRing watch;
  Check(watch.Map(rings[0].descriptor), "the test maps the ring to watch it");
  const std::string progress_path = directory.path() + "/progress";
  const ProgressFile progress(progress_path, true);
  constexpr std::uint64_t kSeed = 31;
  // The contract's 10 seconds of silence are checked by the killed recorder
  // test below; this one shortens them to keep the suite quick.
  setenv("REB_TEST_HEARTBEAT_STALE_MS", "1500", 1);
  const pid_t pid = SpawnProducer(rings[0].descriptor, kSeed, progress_path, "forever", 0);
  unsetenv("REB_TEST_HEARTBEAT_STALE_MS");
  close(rings[0].descriptor);
  Check(WaitFor(10000, [&] { return progress.get().done.load() > 20000; }),
        "the producer is running and the recorder keeps up");
  kill(recorder.pid(), SIGSTOP);
  const std::uint64_t stopped = NowMs();
  Check(
      WaitFor(15000, [&] { return watch.view.header().producer_state.load() == kProducerGaveUp; }),
      "the producer gives up while the recorder is stopped");
  const std::uint64_t left_after = NowMs() - stopped;
  Check(left_after <= 4500, "within its heartbeat bound of 1.5 s plus the ring filling: " +
                                std::to_string(left_after) + " ms");
  const int exit_code = Reap(pid);
  Check(exit_code == 7, "the producer carries on without recording and ends by itself: " +
                            std::to_string(exit_code));
  Check(progress.get().gave_up.load() == static_cast<std::uint64_t>(GaveUpReason::kRecorderSilent),
        "it says the recorder was silent");
  const std::uint64_t final_words = watch.view.header().finished.load();
  Check(watch.view.header().discarded.load() > 0, "it counted the words it could not store");
  kill(recorder.pid(), SIGCONT);
  Check(WaitFor(10000,
                [&] {
                  RecorderReply reply;
                  std::string status_error;
                  return client.Status(reply, status_error) && reply.counters[2] == 1;
                }),
        "the recorder, running again, seals the stream");
  Check(recorder.Stop() == 0, "and ends cleanly");
  const VerifyReport report = VerifyRecording(recording);
  Check(!report.complete(), "a stream that gave up is not called complete");
  const StreamVerdict* verdict = Find(report, rings[0].ring.stream_number);
  Check(
      verdict != nullptr && verdict->state == StreamState::kGaveUp && verdict->words == final_words,
      "the manifest says gave_up with exactly the words stored before it");
  Check(verdict != nullptr && !verdict->condition[1] && verdict->condition[2] &&
            verdict->condition[3] && verdict->condition[4],
        "and only condition 1 fails" + Describe(report));
  std::string why;
  const std::vector<std::uint64_t> stored = ReadStreamWords(recording, rings[0].ring.stream_number);
  const std::uint64_t begun = progress.get().begun.load();
  Check(IsPrefixStream(stored, ExpectedWords(kSeed, begun, false), {}, why),
        "the stored words are a prefix of the stream: " + why);
  Check(stored.size() == final_words, "the files hold the final count");
}

// The recorder is killed and nothing replaces it. The producer waits the
// contract's whole 10 seconds of silence, gives up, and a recorder started
// later over the same folder seals the stream as gave_up.
void TestKilledRecorderAndRestart() {
  const TempDirectory directory("restart");
  const std::string recording = directory.path() + "/recording";
  auto recorder = std::make_unique<RecorderProcess>(recording, directory.path());
  RecorderClient client;
  Check(recorder->Connect(client), "the browser connects");
  RecorderStatus status = RecorderStatus::kInvalid;
  std::vector<ReceivedRing> rings;
  std::string error;
  Check(client.Grant(1, 1, 0, status, rings, error) && rings.size() == 1, "a ring arrives");
  MappedRing watch;
  Check(watch.Map(rings[0].descriptor), "the test maps the ring to watch it");
  const std::string progress_path = directory.path() + "/progress";
  const ProgressFile progress(progress_path, true);
  constexpr std::uint64_t kSeed = 41;
  const pid_t pid = SpawnProducer(rings[0].descriptor, kSeed, progress_path, "forever", 0);
  close(rings[0].descriptor);
  Check(WaitFor(10000, [&] { return progress.get().done.load() > 20000; }),
        "the producer is running");
  const std::uint64_t killed = NowMs();
  recorder->Kill();
  recorder.reset();
  Check(
      WaitFor(25000, [&] { return watch.view.header().producer_state.load() == kProducerGaveUp; }),
      "the producer gives up when the recorder is dead");
  const std::uint64_t left_after = NowMs() - killed;
  Check(left_after >= 9000 && left_after <= 14000,
        "after the 10 second heartbeat bound, not before: " + std::to_string(left_after) + " ms");
  Check(Reap(pid) == 7, "the producer ends by itself, having kept running");
  Check(progress.get().gave_up.load() == static_cast<std::uint64_t>(GaveUpReason::kRecorderSilent),
        "it says the recorder was silent");
  const std::uint64_t final_words = watch.view.header().finished.load();

  RecorderProcess second(RecorderProcess::RecoverOnly{}, recording);
  Check(second.Wait() == 0, "a recorder started with --recover-only seals the stream and ends");
  const VerifyReport report = VerifyRecording(recording);
  const StreamVerdict* verdict = Find(report, rings[0].ring.stream_number);
  Check(report.manifest_readable && report.closed, "the manifest is closed" + Describe(report));
  Check(
      verdict != nullptr && verdict->state == StreamState::kGaveUp && verdict->words == final_words,
      "the stream is gave_up with every word the producer stored before it left");
  Check(verdict != nullptr && !verdict->condition[1] && verdict->condition[2] &&
            verdict->condition[3] && verdict->condition[4],
        "only condition 1 fails" + Describe(report));
  std::string why;
  const std::vector<std::uint64_t> stored = ReadStreamWords(recording, rings[0].ring.stream_number);
  Check(IsPrefixStream(stored, ExpectedWords(kSeed, progress.get().begun.load(), false), {}, why),
        "the stored words are a prefix of the stream: " + why);
}

// The recorder is killed and started again, as the launcher does, well within
// the 10 seconds. It maps the rings it left and goes on: the producer never
// gives up, never stops running, and the stream is whole to the word.
void TestRestartedRecorderKeepsProducer() {
  const TempDirectory directory("restart-same");
  const std::string recording = directory.path() + "/recording";
  auto recorder = std::make_unique<RecorderProcess>(recording, directory.path());
  RecorderClient client;
  Check(recorder->Connect(client), "the browser connects");
  RecorderStatus status = RecorderStatus::kInvalid;
  std::vector<ReceivedRing> rings;
  std::string error;
  Check(client.Grant(1, 1, 1, status, rings, error) && rings.size() == 2, "two rings arrive");
  MappedRing watch;
  Check(watch.Map(rings[0].descriptor), "the test maps the ring to watch it");
  const std::string progress_path = directory.path() + "/progress";
  const ProgressFile progress(progress_path, true);
  constexpr std::uint64_t kSeed = 91;
  const pid_t pid = SpawnProducer(rings[0].descriptor, kSeed, progress_path, "forever", 0);
  close(rings[0].descriptor);
  close(rings[1].descriptor);
  Check(WaitFor(10000, [&] { return progress.get().done.load() > 20000; }),
        "the producer is running");
  recorder->Kill();
  recorder.reset();
  // The producer fills its ring and waits for a recorder that is not there.
  const std::uint64_t before = progress.get().done.load();
  std::this_thread::sleep_for(std::chrono::milliseconds(1500));
  Check(progress.get().done.load() < before + 5000,
        "with the recorder dead the producer waits for room");
  Check(watch.view.header().producer_state.load() == kProducerWriting,
        "and is still waiting, not given up, after 1.5 seconds");
  const std::uint64_t restarted = NowMs();
  auto second = std::make_unique<RecorderProcess>(recording, directory.path());
  Check(WaitFor(8000, [&] { return progress.get().done.load() > before + 50000; }),
        "the producer goes on as soon as the new recorder maps its ring");
  Check(NowMs() - restarted < 5000, "within a few seconds of the restart");
  Check(progress.get().gave_up.load() == 0 &&
            watch.view.header().producer_state.load() == kProducerWriting,
        "it never gave up");
  Check(watch.view.header().recorder_state.load() == kRecorderStoring,
        "the new recorder says it stores");
  kill(pid, SIGKILL);
  Reap(pid);
  // The new recorder ends by SIGTERM, as the launcher stops it.
  Check(second->Stop() == 0, "the restarted recorder ends cleanly");
  const VerifyReport report = VerifyRecording(recording);
  const StreamVerdict* verdict = Find(report, rings[0].ring.stream_number);
  Check(verdict != nullptr && verdict->state == StreamState::kProducerGone && verdict->whole(),
        "the stream is producer_gone and whole across both recorders" + Describe(report));
  std::string why;
  const std::uint64_t begun = progress.get().begun.load();
  const std::uint64_t done = progress.get().done.load();
  Check(IsPrefixStream(ReadStreamWords(recording, rings[0].ring.stream_number),
                       ExpectedWords(kSeed, begun, false), ExpectedWords(kSeed, done, false), why,
                       true),
        "not one word is lost across the restart: " + why);
  // The ring that no thread claimed does not become a stream.
  Check(report.streams.size() == 1, "one stream, the claimed one" + Describe(report));
}

// A recorder started again must not read back the chunks an earlier one sealed:
// a recording can hold tens of GB, and a producer gives up when nothing is
// drained for 30 seconds. The chunk files are never read for their digests, so a
// byte flipped in a sealed chunk while no recorder ran is still found by the
// verifier (a recorder that hashed the file again would have made the damage
// the reference), and the restart goes on within a few seconds.
void TestRestartDoesNotReadSealedChunks() {
  const TempDirectory directory("restart-hash");
  const std::string recording = directory.path() + "/recording";
  auto recorder = std::make_unique<RecorderProcess>(recording, directory.path());
  RecorderClient client;
  Check(recorder->Connect(client), "the browser connects");
  RecorderStatus status = RecorderStatus::kInvalid;
  std::vector<ReceivedRing> rings;
  std::string error;
  Check(client.Grant(1, 1, 1, status, rings, error) && rings.size() == 2, "two rings arrive");
  const std::string progress_path = directory.path() + "/progress";
  const ProgressFile progress(progress_path, true);
  constexpr std::uint64_t kSeed = 17;
  const pid_t pid = SpawnProducer(rings[0].descriptor, kSeed, progress_path, "forever", 0);
  const std::uint64_t stream = rings[0].ring.stream_number;
  close(rings[0].descriptor);
  close(rings[1].descriptor);
  // Three full chunks sealed and listed with their digests in the manifest.
  Check(WaitFor(60000,
                [&] {
                  // The first manifest is written a moment after the recorder starts.
                  std::ifstream file(ManifestPath(recording), std::ios::binary);
                  const std::string text((std::istreambuf_iterator<char>(file)),
                                         std::istreambuf_iterator<char>());
                  Manifest manifest;
                  std::string ignored;
                  if (!ParseManifest(text, manifest, ignored)) {
                    return false;
                  }
                  for (const StreamRecord& record : manifest.streams) {
                    std::size_t with_digest = 0;
                    for (const ChunkRecord& chunk : record.chunks) {
                      if (!chunk.sha256.empty()) {
                        ++with_digest;
                      }
                    }
                    if (record.stream == stream && with_digest >= 3) {
                      return true;
                    }
                  }
                  return false;
                }),
        "three chunks are sealed and listed with their digests");
  recorder->Kill();
  recorder.reset();
  // Damage in the middle of the first sealed chunk, made while no recorder runs.
  {
    const std::string path = ChunkPath(recording, stream, 0);
    const int descriptor = open(path.c_str(), O_RDWR);
    Check(descriptor >= 0, "the first chunk is there");
    std::uint8_t byte = 0;
    const off_t where = static_cast<off_t>(kChunkHeaderBytes + 40000);
    Check(pread(descriptor, &byte, 1, where) == 1, "a byte of it is read");
    byte = static_cast<std::uint8_t>(byte ^ 0x5a);
    Check(pwrite(descriptor, &byte, 1, where) == 1, "and flipped");
    close(descriptor);
  }
  const std::uint64_t before = progress.get().done.load();
  const std::uint64_t restarted = NowMs();
  auto second = std::make_unique<RecorderProcess>(recording, directory.path());
  Check(WaitFor(20000, [&] { return progress.get().done.load() > before + 100000; }),
        "the producer goes on once the new recorder has the rings");
  Check(NowMs() - restarted < 15000, "within a few seconds of the restart");
  Check(progress.get().gave_up.load() == 0, "it never gave up");
  kill(pid, SIGKILL);
  Reap(pid);
  Check(second->Stop() == 0, "the restarted recorder ends cleanly");
  const VerifyReport report = VerifyRecording(recording);
  const StreamVerdict* verdict = Find(report, stream);
  Check(
      verdict != nullptr && !verdict->whole() && !verdict->condition[2],
      "the damaged chunk fails its digest, which the restart did not recompute" + Describe(report));
  Check(!report.complete(), "so the recording is not complete");
  // The manifest names the damaged chunk by the digest it had when it was sealed.
  const Manifest manifest = ReadManifestFile(recording);
  bool listed = false;
  for (const StreamRecord& record : manifest.streams) {
    listed = listed || (record.stream == stream && record.chunks.size() >= 3 &&
                        !record.chunks[0].sha256.empty());
  }
  Check(listed, "and the manifest lists the first chunk, still with a digest");
}

// One recorder at a time runs over a recording, and the lock it holds says so to
// anyone who reads the folder: capture clear refuses while it is held, and the
// kernel releases it however the recorder ends.
void TestOneRecorderAtATime() {
  const TempDirectory directory("lock");
  const std::string recording = directory.path() + "/recording";
  const std::string lock_path = recording + "/" + kRecorderLockName;
  auto held_by_other = [&] {
    const int descriptor = open(lock_path.c_str(), O_RDONLY | O_CLOEXEC);
    if (descriptor < 0) {
      return false;
    }
    const bool held = flock(descriptor, LOCK_EX | LOCK_NB) != 0 && errno == EWOULDBLOCK;
    close(descriptor);
    return held;
  };
  {
    Recorder first(Options(recording));
    std::string error;
    Check(first.Start(error), "the first recorder starts: " + error);
    Check(held_by_other(), "a reader finds the lock held while it runs");
    Recorder second(Options(recording));
    Check(!second.Start(error) && error.find("another recorder") != std::string::npos,
          "a second recorder over the same folder does not start: " + error);
    Check(held_by_other(), "the first still holds it");
    static_cast<void>(first.Finish());
  }
  Check(std::filesystem::exists(lock_path), "the lock file stays in the folder");
  Check(!held_by_other(), "and is free once the recorder is gone");
  // A recorder killed from outside leaves the lock free, as one that ended.
  auto killed = std::make_unique<RecorderProcess>(recording, directory.path());
  Check(WaitFor(5000, [&] { return held_by_other(); }), "a recorder process holds it");
  killed->Kill();
  killed.reset();
  Check(!held_by_other(), "a killed recorder leaves it free");
  auto again = std::make_unique<RecorderProcess>(recording, directory.path());
  Check(WaitFor(5000, [&] { return held_by_other(); }), "and a new one takes it");
  Check(again->Stop() == 0, "and ends cleanly");
}

// The recorder and the producer die together. Recovery keeps what the producer
// stored, to the word.
void TestKilledRecorderAndProducer() {
  constexpr int kTrials = 4;
  for (int trial = 0; trial < kTrials; ++trial) {
    const TempDirectory directory("both");
    const std::string recording = directory.path() + "/recording";
    auto recorder = std::make_unique<RecorderProcess>(recording, directory.path());
    RecorderClient client;
    Check(recorder->Connect(client), "the browser connects");
    RecorderStatus status = RecorderStatus::kInvalid;
    std::vector<ReceivedRing> rings;
    std::string error;
    Check(client.Grant(1, 1, 0, status, rings, error) && rings.size() == 1, "a ring arrives");
    const std::string progress_path = directory.path() + "/progress";
    const ProgressFile progress(progress_path, true);
    const std::uint64_t seed = 61 + static_cast<std::uint64_t>(trial);
    const pid_t pid = SpawnProducer(rings[0].descriptor, seed, progress_path, "forever", 0);
    close(rings[0].descriptor);
    Check(WaitFor(10000, [&] { return progress.get().done.load() > 5000; }), "the producer runs");
    Rng timing(seed);
    std::this_thread::sleep_for(std::chrono::microseconds(timing.Below(40000)));
    // Together, the recorder first so the producer cannot give up.
    recorder->Kill();
    kill(pid, SIGKILL);
    Reap(pid);
    recorder.reset();
    RecorderProcess second(RecorderProcess::RecoverOnly{}, recording);
    Check(second.Wait() == 0, "recovery ends with status 0");
    const VerifyReport report = VerifyRecording(recording);
    const StreamVerdict* verdict = Find(report, rings[0].ring.stream_number);
    const std::string label = "trial " + std::to_string(trial) + ": ";
    Check(verdict != nullptr && verdict->state == StreamState::kProducerGone,
          label + "the stream is producer_gone" + Describe(report));
    Check(verdict != nullptr && verdict->whole(), label + "and whole" + Describe(report));
    const std::uint64_t begun = progress.get().begun.load();
    const std::uint64_t done = progress.get().done.load();
    std::string why;
    Check(IsPrefixStream(ReadStreamWords(recording, rings[0].ring.stream_number),
                         ExpectedWords(seed, begun, false), ExpectedWords(seed, done, false), why,
                         true),
          label + "recovery kept every finished word and nothing else: " + why);
  }
}

// A recorder killed while it makes a chunk file leaves one with no header, or a
// part of it. No word was in it, so recovery makes the chunk again from the ring.
void TestKilledRecorderLeftAChunkWithoutHeader() {
  for (const std::size_t bytes : {std::size_t{0}, std::size_t{40}}) {
    const TempDirectory directory("half-chunk");
    const std::string recording = directory.path() + "/recording";
    auto recorder = std::make_unique<RecorderProcess>(recording, directory.path());
    RecorderClient client;
    Check(recorder->Connect(client), "the browser connects");
    RecorderStatus status = RecorderStatus::kInvalid;
    std::vector<ReceivedRing> rings;
    std::string error;
    Check(client.Grant(1, 1, 0, status, rings, error) && rings.size() == 1, "a ring arrives");
    const std::uint64_t stream = rings[0].ring.stream_number;
    recorder->Kill();
    recorder.reset();
    const std::string progress_path = directory.path() + "/progress";
    const ProgressFile progress(progress_path, true);
    constexpr std::uint64_t kSeed = 71;
    constexpr std::uint64_t kItems = 20;
    const pid_t pid = SpawnProducer(rings[0].descriptor, kSeed, progress_path, "finish", kItems);
    close(rings[0].descriptor);
    Check(Reap(pid) == 0, "the producer ends with its words in the ring");
    std::filesystem::create_directories(StreamDirectoryPath(recording, stream));
    std::ofstream(ChunkPath(recording, stream, 0), std::ios::binary) << std::string(bytes, 'R');
    RecorderProcess second(RecorderProcess::RecoverOnly{}, recording);
    Check(second.Wait() == 0, "recovery ends with status 0");
    const VerifyReport report = VerifyRecording(recording);
    const StreamVerdict* verdict = Find(report, stream);
    const std::string label = "a chunk file of " + std::to_string(bytes) + " bytes: ";
    Check(verdict != nullptr && verdict->state == StreamState::kEnded && verdict->whole(),
          label + "the stream is whole" + Describe(report));
    Check(ReadStreamWords(recording, stream) == ExpectedWords(kSeed, kItems, true),
          label + "with every word of the ring");
  }
}

// The browser dies and takes its control connection with it. Streams already
// claimed keep draining.
void TestBrowserDeathKeepsDraining() {
  const TempDirectory directory("browser");
  const std::string recording = directory.path() + "/recording";
  RecorderProcess recorder(recording, directory.path());
  auto client = std::make_unique<RecorderClient>();
  Check(recorder.Connect(*client), "the browser connects");
  RecorderStatus status = RecorderStatus::kInvalid;
  std::vector<ReceivedRing> rings;
  std::string error;
  Check(client->Grant(9, 2, 0, status, rings, error) && rings.size() == 2, "two rings arrive");
  const std::string progress_path = directory.path() + "/progress";
  const ProgressFile progress(progress_path, true);
  const pid_t pid = SpawnProducer(rings[0].descriptor, 71, progress_path, "forever", 0);
  Check(WaitFor(10000, [&] { return progress.get().done.load() > 1000; }), "a thread runs");
  client.reset();  // the browser is gone
  for (const ReceivedRing& ring : rings) {
    close(ring.descriptor);
  }
  std::this_thread::sleep_for(std::chrono::milliseconds(200));
  RecorderClient other;
  Check(recorder.Connect(other), "the recorder accepts a new connection");
  RecorderReply reply;
  Check(other.Status(reply, error) && reply.counters[1] == 1 && reply.counters[0] == 2,
        "the claimed ring is still held by the recorder");
  const std::uint64_t before = progress.get().done.load();
  Check(WaitFor(10000, [&] { return progress.get().done.load() > before + 5000; }),
        "the producer keeps running and is never made to wait on the dead browser");
  kill(pid, SIGKILL);
  Reap(pid);
  Check(recorder.Stop() == 0, "the recorder ends cleanly");
  const VerifyReport report = VerifyRecording(recording);
  Check(report.streams.size() == 1 && report.streams[0].whole(),
        "the claimed stream is whole and the unclaimed ring left no stream" + Describe(report));
  Check(!std::filesystem::exists(recording + "/rings/" +
                                 std::to_string(rings[1].ring.stream_number) + ".ring"),
        "the unclaimed ring was dropped with the browser's connection");
}

// -- A disk that fills ------------------------------------------------------------

// Producer and recorder; the recorder stops when it reaches `reserve` of free
// space or the volume refuses. Returns the report.
void RunFullDisk(const std::string& volume,
                 const std::string& scratch,
                 const std::string& label,
                 const std::uint64_t reserve_bytes,
                 const bool expect_real_enospc) {
  const std::string recording = volume + "/recording";
  RecorderOptions options = Options(recording, 1u << 14, 1u << 14);
  options.disk_reserve_bytes = reserve_bytes;
  options.end_grace_ms = 800;
  Recorder recorder(options);
  std::string error;
  Check(recorder.Start(error), label + "the recorder starts: " + error);
  std::vector<GrantedRing> granted;
  Check(recorder.Grant(1, 1, 0, granted) == RecorderStatus::kOk && granted.size() == 1,
        label + "a ring is granted");
  const std::string progress_path = scratch + "/progress";
  const ProgressFile progress(progress_path, true);
  constexpr std::uint64_t kSeed = 81;
  const pid_t pid = SpawnProducer(granted[0].descriptor, kSeed, progress_path, "forever", 0);
  close(granted[0].descriptor);
  Check(WaitFor(60000, [&] { return recorder.disk_full(); }),
        label + "the recorder stops for want of space");
  const std::uint64_t stopped = NowMs();
  int exit_code = -1;
  Check(WaitFor(15000,
                [&] {
                  int status = 0;
                  if (waitpid(pid, &status, WNOHANG) != pid) {
                    return false;
                  }
                  exit_code = WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
                  return true;
                }),
        label + "the producer leaves when the recorder has stopped");
  Check(exit_code == 7,
        label + "it gave up and went on running without recording: " + std::to_string(exit_code));
  Check(NowMs() - stopped < 4000, label + "at once, not after the heartbeat bound: " +
                                      std::to_string(NowMs() - stopped) + " ms");
  Check(progress.get().gave_up.load() ==
            static_cast<std::uint64_t>(GaveUpReason::kRecorderSaidStopped),
        label + "it says the recorder stopped, which it read in the ring");
  const RecorderResult result = recorder.Finish();
  Check(result.disk_full && result.closed,
        label + "the recorder says it stopped for the disk and closed");
  Check(std::any_of(result.incomplete.begin(), result.incomplete.end(),
                    [](const std::string& reason) {
                      return reason.find("disk") != std::string::npos ||
                             reason.find("space") != std::string::npos;
                    }),
        label + "the recording names the reason");
  const VerifyReport report = VerifyRecording(recording);
  Check(report.manifest_readable && report.closed,
        label + "the manifest is readable and closed even though the volume is full" +
            Describe(report));
  const StreamVerdict* verdict = Find(report, granted[0].stream_number);
  Check(verdict != nullptr && verdict->state == StreamState::kDiskFull && !report.complete(),
        label + "the stream says disk_full and the recording is not called complete");
  Check(
      verdict != nullptr && verdict->condition[2] && verdict->condition[3] && verdict->condition[4],
      label + "what was stored is whole as far as it goes" + Describe(report));
  std::string why;
  const std::vector<std::uint64_t> stored = ReadStreamWords(recording, granted[0].stream_number);
  Check(IsPrefixStream(stored, ExpectedWords(kSeed, progress.get().begun.load(), false), {}, why),
        label + "the stored words are a prefix of the stream: " + why);
  std::cout << "  " << label << "stopped after " << stored.size() << " words ("
            << (expect_real_enospc ? "the volume refused" : "the reserve was reached") << ")\n";
}

void TestFullDiskByReserve() {
  const TempDirectory directory("reserve");
  std::filesystem::create_directories(directory.path() + "/volume");
  const std::uint64_t free_bytes = FreeBytesOf(directory.path());
  if (free_bytes < (std::uint64_t{256} << 20)) {
    std::cout << "  SKIP full disk by reserve: only " << free_bytes << " bytes are free\n";
    return;
  }
  RunFullDisk(directory.path() + "/volume", directory.path(),
              "reserve: ", free_bytes - (std::uint64_t{14} << 20), false);
}

#if defined(__APPLE__)
// A real volume of 48 MiB: the recorder meets ENOSPC, not its own reserve.
void TestFullDiskOnSmallImage() {
  const TempDirectory directory("image");
  const std::string image = directory.path() + "/small.dmg";
  const std::string mount = directory.path() + "/mount";
  std::filesystem::create_directories(mount);
  const std::string create =
      "hdiutil create -quiet -size 48m -fs APFS -volname rebfull '" + image + "'";
  if (std::system(create.c_str()) != 0) {
    std::cout << "  SKIP full disk on a small image: hdiutil could not create the image\n";
    return;
  }
  const std::string attach =
      "hdiutil attach -quiet -nobrowse -noverify -mountpoint '" + mount + "' '" + image + "'";
  if (std::system(attach.c_str()) != 0) {
    std::cout << "  SKIP full disk on a small image: hdiutil could not mount the image\n";
    return;
  }
  RunFullDisk(mount, directory.path(), "image: ", 0, true);
  const std::string detach = "hdiutil detach -quiet -force '" + mount + "'";
  Check(std::system(detach.c_str()) == 0, "the image is detached");
}
#else
void TestFullDiskOnSmallImage() {
  std::cout << "  SKIP full disk on a small image: it needs hdiutil, which only macOS has; a Linux "
               "runner would need a loop device or tmpfs and root\n";
}
#endif

}  // namespace

int main(const int argc, char* argv[]) {
  if (argc >= 2 && std::string(argv[1]) == "--child-producer") {
    return RunChildProducer(argc, argv);
  }
  char resolved[4096];
  self_path = realpath(argv[0], resolved) != nullptr ? resolved : argv[0];
  const std::uint64_t started = NowMs();
  struct Step {
    const char* name;
    void (*run)();
  };
  const Step steps[] = {
      {"socket file appears once it listens", TestSocketFileAppearsOnlyOnceItListens},
      {"ended stream", TestEndedStream},
      {"producers killed at random moments", TestKilledAtRandomMoments},
      {"producers killed after every store", TestKilledAfterEveryStore},
      {"many streams", TestManyStreams},
      {"recorder process grants and ends", TestRecorderProcessGrantsAndEnds},
      {"recorder refuses a wrong token", TestRecorderRefusesWrongToken},
      {"announced process without rings", TestAnnouncedProcessWithoutRingsIsNamed},
      {"relaunched process", TestRelaunchedProcessIsJudgedByItsOwnRings},
      {"rings nobody claimed", TestProcessWhoseRingsNobodyClaimedIsNamed},
      {"reply check", TestReplyIsWholeOnlyWhenItAgreesWithItsDescriptors},
      {"recorder ends with its parent", TestRecorderEndsWhenItsParentIsKilled},
      {"browser death keeps draining", TestBrowserDeathKeepsDraining},
      {"stalled recorder", TestStalledRecorder},
      {"killed recorder, never replaced", TestKilledRecorderAndRestart},
      {"killed recorder, started again", TestRestartedRecorderKeepsProducer},
      {"restart reads no sealed chunk", TestRestartDoesNotReadSealedChunks},
      {"one recorder at a time", TestOneRecorderAtATime},
      {"killed recorder and producer", TestKilledRecorderAndProducer},
      {"chunk file without a header", TestKilledRecorderLeftAChunkWithoutHeader},
      {"full disk by reserve", TestFullDiskByReserve},
      {"full disk on a small image", TestFullDiskOnSmallImage},
  };
  // REB_RECORDING_TEST_ONLY=<part of a name> runs only the steps it names.
  const char* const only = std::getenv("REB_RECORDING_TEST_ONLY");
  for (const Step& step : steps) {
    if (only != nullptr && std::string(step.name).find(only) == std::string::npos) {
      continue;
    }
    const int before = failures;
    const std::uint64_t step_started = NowMs();
    step.run();
    std::cout << (failures == before ? "ok   " : "FAIL ") << step.name << " ("
              << (NowMs() - step_started) << " ms)\n";
  }
  std::cout << "total " << (NowMs() - started) << " ms\n";
  if (failures != 0) {
    std::cerr << failures << " recording transport checks failed\n";
    return 1;
  }
  std::cout << "recording transport checks passed\n";
  return 0;
}
