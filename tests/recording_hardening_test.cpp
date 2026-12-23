// What an independent review of the recorder and the verifier found: ways the
// recording could be called complete when it was not, and ways one hostile or
// damaged ring could take the recorder or other streams down. Each check here
// fails when the fix it names is taken out.
#include <fcntl.h>
#include <signal.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <sys/wait.h>
#include <unistd.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <future>
#include <iostream>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

#include "../src/recording/fault_guard.hpp"
#include "reb/recorder.hpp"
#include "reb/recording_verify.hpp"
#include "recording_process_support.hpp"

namespace {

using namespace reb::recording;
using namespace reb::recording::test;

RecorderOptions Options(const std::string& directory, const std::uint64_t ring_words = 4096) {
  RecorderOptions options;
  options.directory = directory;
  options.session_id = kSessionId;
  options.main_ring_words = ring_words;
  options.worker_ring_words = ring_words;
  options.disk_reserve_bytes = std::uint64_t{16} << 20;
  options.end_grace_ms = 200;
  options.heartbeat_ms = 20;
  options.full_sync = false;
  return options;
}

bool Mentions(const std::vector<std::string>& reasons, const std::string& text) {
  return std::any_of(reasons.begin(), reasons.end(), [&](const std::string& reason) {
    return reason.find(text) != std::string::npos;
  });
}

std::string Describe(const VerifyReport& report) {
  return "\n" + FormatReport(report);
}

const StreamVerdict* Find(const VerifyReport& report, const std::uint64_t stream) {
  for (const StreamVerdict& verdict : report.streams) {
    if (verdict.stream == stream) {
      return &verdict;
    }
  }
  return nullptr;
}

// Writes a stream of `filler` branch words behind its stream_begin, and behind a
// stream_end when `end`, into a ring that holds all of it, and stores the count.
// Returns the number of words.
std::uint64_t PutStream(const RingView& view, const std::uint64_t filler, const bool end) {
  std::uint64_t index = 0;
  const auto put = [&](const std::uint64_t word) {
    view.Slot(index++)->store(word, std::memory_order_relaxed);
  };
  put(Header(0x01, 1, 4));
  put(1234);
  put(5678);
  put(9);
  put(3);
  for (std::uint64_t word = 0; word < filler; ++word) {
    put(0b11);
  }
  if (end) {
    const std::uint64_t header_index = index;
    put(Header(0x08, 1, 1));
    put(header_index);
  }
  view.header().finished.store(index, std::memory_order_release);
  return index;
}

void MarkEnded(const MappedRing& ring) {
  ring.view.header().producer_state.store(kProducerEnded, std::memory_order_release);
}

std::unique_ptr<MappedRing> MapRing(const GrantedRing& granted) {
  auto ring = std::make_unique<MappedRing>();
  Check(ring->Map(granted.descriptor), "a producer maps its ring");
  return ring;
}

std::unique_ptr<MappedRing> ClaimRing(const GrantedRing& granted, const pid_t pid = getpid()) {
  auto ring = MapRing(granted);
  Check(RingProducer::TryClaim(ring->view, static_cast<std::uint32_t>(pid), 1, kThreadMain),
        "a producer claims its ring");
  return ring;
}

std::vector<GrantedRing> GrantRings(Recorder& recorder,
                                    const std::uint64_t owner,
                                    const std::uint32_t count) {
  std::vector<GrantedRing> granted;
  Check(recorder.Grant(owner, count, 0, granted) == RecorderStatus::kOk && granted.size() == count,
        "rings are granted");
  return granted;
}

std::unique_ptr<Recorder> StartRecorder(const RecorderOptions& options) {
  auto recorder = std::make_unique<Recorder>(options);
  std::string error;
  Check(recorder->Start(error), "the recorder starts: " + error);
  return recorder;
}

// What the commit thread reported, in order, for the tests of what it does when.
class Events {
 public:
  void Add(const std::string& step) {
    const std::lock_guard<std::mutex> lock(mutex_);
    steps_.push_back(step);
    changed_.notify_all();
  }
  // Waits for a step that starts with `prefix`; its index, or -1.
  int Wait(const std::string& prefix, const std::uint64_t timeout_ms = 15000) {
    std::unique_lock<std::mutex> lock(mutex_);
    int found = -1;
    changed_.wait_for(lock, std::chrono::milliseconds(timeout_ms), [&] {
      found = IndexOf(prefix);
      return found >= 0;
    });
    return found;
  }
  std::vector<std::string> All() {
    const std::lock_guard<std::mutex> lock(mutex_);
    return steps_;
  }

 private:
  int IndexOf(const std::string& prefix) const {
    for (std::size_t index = 0; index < steps_.size(); ++index) {
      if (steps_[index].starts_with(prefix)) {
        return static_cast<int>(index);
      }
    }
    return -1;
  }
  std::mutex mutex_;
  std::condition_variable changed_;
  std::vector<std::string> steps_;
};

// -- A recording of nothing is not a whole recording ---------------------------------

void TestNothingRecorded() {
  const TempDirectory directory("hard-empty");
  const std::string recording = directory.path() + "/recording";
  const std::unique_ptr<Recorder> recorder = StartRecorder(Options(recording));
  const RecorderResult result = recorder->Finish();
  Check(result.closed && result.streams == 0, "a recorder no thread used closes with no stream");
  Check(Mentions(result.incomplete, "no stream"),
        "and says why that is not a recording: it holds no stream");
  const VerifyReport report = VerifyRecording(recording);
  Check(report.manifest_readable && report.closed && !report.complete(),
        "the verifier does not find it complete" + Describe(report));
}

// -- A ring is claimed, or it is taken from the pages, never both ---------------------

void TestLateClaimFindsNoRing() {
  const TempDirectory directory("hard-claim");
  const std::string recording = directory.path() + "/recording";
  const std::unique_ptr<Recorder> recorder = StartRecorder(Options(recording));
  // Owner 1 holds two rings: the page claims one and never the other.
  const std::vector<GrantedRing> first = GrantRings(*recorder, 1, 2);
  const std::unique_ptr<MappedRing> unclaimed = MapRing(first[0]);
  const std::unique_ptr<MappedRing> claimed = ClaimRing(first[1]);
  PutStream(claimed->view, 40, true);
  MarkEnded(*claimed);
  recorder->Release(1, false);
  Check(!RingProducer::TryClaim(unclaimed->view, static_cast<std::uint32_t>(getpid()), 2,
                                kThreadMain),
        "a ring released unclaimed cannot be claimed any more, though its page holds the file");
  // Owner 3's ring is still unclaimed when the recorder finishes.
  const std::vector<GrantedRing> second = GrantRings(*recorder, 3, 1);
  const std::unique_ptr<MappedRing> late = MapRing(second[0]);
  const RecorderResult result = recorder->Finish();
  Check(!RingProducer::TryClaim(late->view, static_cast<std::uint32_t>(getpid()), 3, kThreadMain),
        "a ring nobody claimed by the end cannot be claimed after it");
  Check(result.closed && result.streams == 1 && result.streams_not_whole == 0,
        "the ring that was claimed before the release is a stream, whole");
  const VerifyReport report = VerifyRecording(recording);
  Check(report.complete(), "and the recording is complete" + Describe(report));
}

// -- What a thread says after its stream is sealed -------------------------------------

void TestUnservedThreadsCountedAtTheEnd() {
  const TempDirectory directory("hard-unserved");
  const std::string recording = directory.path() + "/recording";
  Events events;
  RecorderOptions options = Options(recording);
  options.trace = [&](const std::string& step) { events.Add(step); };
  const std::unique_ptr<Recorder> recorder = StartRecorder(options);
  const std::vector<GrantedRing> rings = GrantRings(*recorder, 1, 2);
  // One stream is counted while it lives.
  const std::unique_ptr<MappedRing> live = ClaimRing(rings[0]);
  PutStream(live->view, 10, false);
  RingProducer::RecordUnserved(live->view);
  // The other ends, is sealed and its ring is gone; its process then finds one
  // more thread without a ring and says so in the mapping it still holds.
  const std::unique_ptr<MappedRing> ended = ClaimRing(rings[1]);
  PutStream(ended->view, 10, true);
  MarkEnded(*ended);
  Check(events.Wait("ring-unlinked:" + std::to_string(rings[1].stream_number)) >= 0,
        "the sealed stream's ring is removed once the manifest lists it");
  RingProducer::RecordUnserved(ended->view);
  RingProducer::RecordUnserved(ended->view);
  MarkEnded(*live);
  const RecorderResult result = recorder->Finish();
  Check(Mentions(result.incomplete, "3 threads found no free ring"),
        "every thread without a ring is counted, those said after the seal too");
  const VerifyReport report = VerifyRecording(recording);
  Check(!report.complete() && Mentions(report.incomplete, "3 threads found no free ring"),
        "and the manifest carries it, so the recording is not complete");
}

// -- A page writes into its own ring --------------------------------------------------

void TestHostileCounters() {
  const TempDirectory directory("hard-hostile");
  const std::string recording = directory.path() + "/recording";
  const std::unique_ptr<Recorder> recorder = StartRecorder(Options(recording));
  const std::vector<GrantedRing> rings = GrantRings(*recorder, 1, 4);
  std::vector<std::unique_ptr<MappedRing>> mapped;
  std::uint64_t stored_words = 0;
  for (std::size_t index = 0; index < rings.size(); ++index) {
    mapped.push_back(ClaimRing(rings[index]));
    stored_words += PutStream(mapped[index]->view, 600, index == 3);
  }
  MarkEnded(*mapped[3]);
  Check(WaitFor(10000, [&] { return recorder->Counters().words_stored >= stored_words; }),
        "the recorder stores the words the four threads wrote");
  // 0: the count says 2^36 words are finished, and the recorder must not write the
  // ring's slots over and over to catch up. 1: the count goes back by a hundred.
  // 2: the page clears its claim, which would remove its stream from the answer.
  mapped[0]->view.header().finished.store(std::uint64_t{1} << 36);
  mapped[1]->view.header().finished.store(500);
  mapped[2]->view.header().process_id.store(0);
  Check(WaitFor(10000, [&] { return recorder->Counters().streams_sealed >= 4; }),
        "all four streams are sealed");
  std::this_thread::sleep_for(std::chrono::milliseconds(300));
  Check(recorder->Counters().words_stored < stored_words + 4096,
        "the recorder did not go on storing words that were never written: " +
            std::to_string(recorder->Counters().words_stored) + " stored for " +
            std::to_string(stored_words) + " written");
  const RecorderResult result = recorder->Finish();
  Check(Mentions(result.incomplete, "counters are not believed"),
        "the manifest says a ring's counters were not believed");
  Check(Mentions(result.incomplete, "claimed and later said nobody owns it"),
        "and that a ring's claim was taken back");
  const VerifyReport report = VerifyRecording(recording);
  Check(!report.complete(), "the recording is not complete");
  for (std::size_t index = 0; index < 3; ++index) {
    const StreamVerdict* verdict = Find(report, rings[index].stream_number);
    Check(verdict != nullptr && verdict->state == StreamState::kLost && !verdict->whole(),
          "stream " + std::to_string(index) + " is lost, not whole" + Describe(report));
  }
  const StreamVerdict* healthy = Find(report, rings[3].stream_number);
  Check(healthy != nullptr && healthy->whole(),
        "the ring that was left alone is whole next to them" + Describe(report));
}

// -- A page shortens its ring file ------------------------------------------------------

#if REB_FAULT_GUARD_ENABLED
void RunTruncation(const std::uint32_t heartbeat_ms, const std::string& label) {
  const TempDirectory directory("hard-truncate");
  const std::string recording = directory.path() + "/recording";
  RecorderOptions options = Options(recording);
  // Slow beats leave the fault itself to find the shortened file; fast ones find it
  // by the size first.
  options.heartbeat_ms = heartbeat_ms;
  const std::unique_ptr<Recorder> recorder = StartRecorder(options);
  const std::vector<GrantedRing> rings = GrantRings(*recorder, 1, 3);
  std::vector<std::unique_ptr<MappedRing>> mapped;
  std::uint64_t written = 0;
  for (std::size_t index = 0; index < rings.size(); ++index) {
    mapped.push_back(ClaimRing(rings[index]));
    written += PutStream(mapped[index]->view, 300, index == 2);
  }
  MarkEnded(*mapped[2]);
  Check(WaitFor(10000, [&] { return recorder->Counters().words_stored >= written; }),
        label + ": the recorder stores what the three wrote");
  // The first ring is cut to nothing. The second keeps its header and is told more
  // words are finished than the kept page holds, so the recorder reads past the end.
  Check(ftruncate(rings[0].descriptor, 0) == 0, label + ": the first ring is cut to nothing");
  Check(ftruncate(rings[1].descriptor, static_cast<off_t>(kRingHeaderBytes)) == 0,
        label + ": the second ring is cut to its header");
  mapped[1]->view.header().finished.store(3000);
  Check(WaitFor(10000, [&] { return recorder->Counters().streams_sealed >= 3; }),
        label + ": the recorder is alive and seals the three streams");
  const RecorderResult result = recorder->Finish();
  Check(result.streams == 3 && result.streams_not_whole == 2,
        label + ": two streams are not whole and the recorder finishes");
  const VerifyReport report = VerifyRecording(recording);
  Check(!report.complete(), label + ": the recording is not complete");
  for (std::size_t index = 0; index < 2; ++index) {
    const StreamVerdict* verdict = Find(report, rings[index].stream_number);
    Check(verdict != nullptr && verdict->state == StreamState::kLost,
          label + ": stream " + std::to_string(index) + " is lost" + Describe(report));
  }
  const StreamVerdict* healthy = Find(report, rings[2].stream_number);
  Check(healthy != nullptr && healthy->whole(),
        label + ": the thread that was left alone has its whole stream" + Describe(report));
  Check(Mentions(result.incomplete, "shortened"), label + ": the manifest says a ring was cut");
  // The cut rings are never touched again by this process.
  mapped[0]->Unmap();
  mapped[1]->Unmap();
}

void TestTruncatedRing() {
  RunTruncation(20, "found by size");
  RunTruncation(600000, "found by the fault");
}
#endif  // REB_FAULT_GUARD_ENABLED

// A worker learns that it is a worker after it has claimed its ring, so the kind
// in the manifest follows the header while the stream is live, and only to a
// kind the contract defines.
std::uint32_t ListedKind(const std::string& recording, const std::uint64_t stream) {
  std::ifstream file(ManifestPath(recording), std::ios::binary);
  const std::string text((std::istreambuf_iterator<char>(file)), std::istreambuf_iterator<char>());
  Manifest manifest;
  std::string error;
  if (!ParseManifest(text, manifest, error)) {
    return 0;
  }
  for (const StreamRecord& record : manifest.streams) {
    if (record.stream == stream) {
      return record.thread_kind;
    }
  }
  return 0;
}

void TestThreadKindIsReadAgain() {
  const TempDirectory directory("hard-kind");
  const std::string recording = directory.path() + "/recording";
  RecorderOptions options = Options(recording);
  options.group_commit_ms = 20;
  const std::unique_ptr<Recorder> recorder = StartRecorder(options);
  const std::vector<GrantedRing> rings = GrantRings(*recorder, 1, 1);
  const std::unique_ptr<MappedRing> ring = ClaimRing(rings[0]);
  const std::uint64_t stream = rings[0].stream_number;
  PutStream(ring->view, 50, false);
  Check(WaitFor(10000, [&] { return ListedKind(recording, stream) == kThreadMain; }),
        "the live manifest lists the kind the claim stored");
  // The thread learns its global scope: a dedicated worker.
  ring->view.header().thread_kind.store(kThreadDedicatedWorker, std::memory_order_release);
  Check(WaitFor(10000, [&] { return ListedKind(recording, stream) == kThreadDedicatedWorker; }),
        "the live manifest follows the kind the thread sets after its claim");
  ring->view.header().thread_kind.store(kThreadAudioWorklet, std::memory_order_release);
  Check(WaitFor(10000, [&] { return ListedKind(recording, stream) == kThreadAudioWorklet; }),
        "the highest defined kind is taken");
  // Values the contract does not define are not kinds. The manifest of a live
  // stream is rewritten only now and then, so what a recorder made of them is
  // read from the sealed one: the last kind it took is the one it keeps.
  for (const std::uint32_t value :
       {std::uint32_t{0}, kThreadAudioWorklet + 1, std::uint32_t{900}}) {
    ring->view.header().thread_kind.store(value, std::memory_order_release);
    std::this_thread::sleep_for(std::chrono::milliseconds(300));
  }
  PutStream(ring->view, 50, true);
  MarkEnded(*ring);
  static_cast<void>(recorder->Finish());
  const VerifyReport report = VerifyRecording(recording);
  Check(report.streams.size() == 1 && report.streams[0].thread_kind == kThreadAudioWorklet,
        "the sealed stream keeps the last kind the contract defines: " +
            std::to_string(report.streams.empty() ? 0U : report.streams[0].thread_kind));
}

#if REB_FAULT_GUARD_ENABLED
// A page shortens its ring while the recorder is reading it to store words, the
// moment the first version of the store held a lock in the guard: the jump out
// of the fault left the lock held, every later store and the end of the recording
// blocked, and other pages stalled for 30 seconds. `before_read` shortens the
// file just before a batch is read, so the read faults for certain.
void TestTruncatedWhileTheRecorderStores() {
  const TempDirectory directory("hard-truncate-busy");
  const std::string recording = directory.path() + "/recording";
  std::atomic<std::uint64_t> victim{0};
  std::atomic<int> victim_descriptor{-1};
  std::atomic<int> cuts{0};
  std::atomic<bool> cut_failed{false};
  RecorderOptions options = Options(recording);
  // A beat that looks at the file's size would find the cut first; the fault must.
  options.heartbeat_ms = 600000;
  options.before_read = [&](const std::uint64_t stream) {
    if (stream == victim.load() && cuts.fetch_add(1) == 0) {
      // To nothing: a page keeps the part of the last page of a file that lies
      // beyond its end, so a cut inside the first page would not fault.
      cut_failed.store(ftruncate(victim_descriptor.load(), 0) != 0);
    }
  };
  const std::unique_ptr<Recorder> recorder = StartRecorder(options);
  const std::vector<GrantedRing> rings = GrantRings(*recorder, 1, 2);
  std::vector<std::unique_ptr<MappedRing>> mapped;
  mapped.push_back(ClaimRing(rings[0]));
  mapped.push_back(ClaimRing(rings[1]));
  // The first thread's words are written before the recorder is told to look at
  // the second's, so the cut comes first.
  victim = rings[0].stream_number;
  victim_descriptor = rings[0].descriptor;
  PutStream(mapped[0]->view, 300, false);
  Check(WaitFor(10000, [&] { return cuts.load() > 0; }),
        "the first ring is shortened just before the recorder reads it");
  Check(!cut_failed.load(), "and the shortening itself worked");
  const std::uint64_t written = PutStream(mapped[1]->view, 300, true);
  MarkEnded(*mapped[1]);
  Check(WaitFor(10000, [&] { return recorder->Counters().words_stored >= written; }),
        "the recorder goes on and stores the second thread's words");
  auto finishing = std::async(std::launch::async, [&] { return recorder->Finish(); });
  if (finishing.wait_for(std::chrono::seconds(30)) != std::future_status::ready) {
    std::cout << "FAIL the recorder does not finish: a lock is held for good\n" << std::flush;
    _exit(1);
  }
  const RecorderResult result = finishing.get();
  Check(result.streams == 2 && result.streams_not_whole == 1,
        "the recording ends with one stream lost: " + std::to_string(result.streams_not_whole));
  const VerifyReport report = VerifyRecording(recording);
  const StreamVerdict* cut = Find(report, rings[0].stream_number);
  const StreamVerdict* healthy = Find(report, rings[1].stream_number);
  Check(cut != nullptr && cut->state == StreamState::kLost, "the cut stream is lost");
  Check(healthy != nullptr && healthy->whole(), "the other thread's stream is whole");
  Check(Mentions(result.incomplete, "shortened"), "and the manifest says a ring was cut");
  mapped[0]->Unmap();
}

// The same while the recorder hashes and writes a batch of 8 MiB, which is where
// the first version held its lock: a page shortens its ring at a moment the
// recorder does not choose, from just before the read to after it. The write
// itself fails with a bad address when the pages are gone, but the hash of the
// words that follows reads them again in user space and faults. Forty cuts,
// spread over the time a batch takes (0 to 60 ms after the read starts).
void TestTruncatedWhileTheRecorderHashes() {
  constexpr int kTrials = 40;
  int hung_or_wrong = 0;
  for (int trial = 0; trial < kTrials; ++trial) {
    const TempDirectory directory("hard-truncate-hash");
    const std::string recording = directory.path() + "/recording";
    std::atomic<std::uint64_t> victim{0};
    std::atomic<int> victim_descriptor{-1};
    std::atomic<int> reads{0};
    // The cutter exists before the read, and the hook only tells it to begin: a
    // thread made in the hook would be a thread object two threads touch.
    std::atomic<bool> begin{false};
    std::atomic<bool> give_up{false};
    std::atomic<bool> cut_failed{false};
    std::thread cutter([&, trial] {
      while (!begin.load() && !give_up.load()) {
        std::this_thread::sleep_for(std::chrono::microseconds(20));
      }
      if (begin.load()) {
        std::this_thread::sleep_for(std::chrono::microseconds(1500 * trial));
        if (ftruncate(victim_descriptor.load(), 0) != 0) {
          cut_failed.store(true);
        }
      }
    });
    RecorderOptions options = Options(recording, 1U << 20);
    options.heartbeat_ms = 600000;
    options.before_read = [&](const std::uint64_t stream) {
      if (stream == victim.load() && reads.fetch_add(1) == 0) {
        begin = true;
      }
    };
    const std::unique_ptr<Recorder> recorder = StartRecorder(options);
    const std::vector<GrantedRing> rings = GrantRings(*recorder, 1, 2);
    std::vector<std::unique_ptr<MappedRing>> mapped;
    mapped.push_back(ClaimRing(rings[0]));
    mapped.push_back(ClaimRing(rings[1]));
    victim = rings[0].stream_number;
    victim_descriptor = rings[0].descriptor;
    PutStream(mapped[0]->view, 1'000'000, false);
    Check(WaitFor(10000, [&] { return reads.load() > 0; }), "the recorder reads the big ring");
    give_up = true;
    cutter.join();
    Check(!cut_failed.load(), "the shortening itself worked");
    // The other thread's words come after the cut, so storing them needs the lock
    // that the fault must not have left held.
    const std::uint64_t other = PutStream(mapped[1]->view, 300, true);
    MarkEnded(*mapped[1]);
    Check(WaitFor(10000, [&] { return recorder->Counters().words_stored >= other; }),
          "the recorder stores the other thread's words after the cut");
    auto finishing = std::async(std::launch::async, [&] { return recorder->Finish(); });
    if (finishing.wait_for(std::chrono::seconds(30)) != std::future_status::ready) {
      std::cout << "FAIL the recorder does not finish after a cut " << trial
                << ": a lock is held for good\n"
                << std::flush;
      _exit(1);
    }
    const RecorderResult result = finishing.get();
    const VerifyReport report = VerifyRecording(recording);
    const StreamVerdict* cut = Find(report, rings[0].stream_number);
    const StreamVerdict* healthy = Find(report, rings[1].stream_number);
    const bool right = cut != nullptr && cut->state == StreamState::kLost && healthy != nullptr &&
                       healthy->whole() && result.words >= other;
    if (!right) {
      ++hung_or_wrong;
    }
    mapped[0]->Unmap();
  }
  Check(hung_or_wrong == 0,
        "in every cut the big stream is lost, the other is whole and the recorder finishes: " +
            std::to_string(hung_or_wrong) + " of " + std::to_string(kTrials) + " were not");
}
#endif

// -- Descriptors ----------------------------------------------------------------------

void TestDescriptorLimitRaised() {
  struct rlimit original {};
  getrlimit(RLIMIT_NOFILE, &original);
  constexpr std::uint32_t kRings = 144;
  if (original.rlim_max < 600) {
    std::cout << "  SKIP descriptor limit raised: the hard limit is " << original.rlim_max << "\n";
    return;
  }
  struct rlimit low = original;
  low.rlim_cur = 256;
  Check(setrlimit(RLIMIT_NOFILE, &low) == 0, "the soft limit is lowered to 256");
  {
    const TempDirectory directory("hard-descriptors");
    const std::string recording = directory.path() + "/recording";
    RecorderOptions options = Options(recording, 512);
    options.max_rings = kRings;
    const std::unique_ptr<Recorder> recorder = StartRecorder(options);
    struct rlimit raised {};
    getrlimit(RLIMIT_NOFILE, &raised);
    Check(raised.rlim_cur >= kRings * 2 + 128,
          "the recorder raises the soft limit to what its streams need, from 256 to " +
              std::to_string(raised.rlim_cur));
    std::vector<std::unique_ptr<MappedRing>> mapped;
    for (std::uint32_t made = 0; made < kRings; made += 16) {
      std::vector<GrantedRing> granted;
      Check(recorder->Grant(1 + made, 16, 0, granted) == RecorderStatus::kOk, "rings are granted");
      for (const GrantedRing& ring : granted) {
        mapped.push_back(ClaimRing(ring));
        close(ring.descriptor);
        PutStream(mapped.back()->view, 20, true);
        MarkEnded(*mapped.back());
      }
    }
    const RecorderResult result = recorder->Finish();
    Check(result.closed && result.streams == kRings && result.streams_not_whole == 0,
          "144 streams are stored whole, two descriptors each: " +
              std::to_string(result.streams_not_whole) + " were not");
    const VerifyReport report = VerifyRecording(recording);
    Check(report.complete(), "and the recording is complete");
  }
  setrlimit(RLIMIT_NOFILE, &original);
}

// Run in a child process, since it lowers the hard limit for good.
int TestDescriptorLimitClamped() {
  struct rlimit limit {};
  getrlimit(RLIMIT_NOFILE, &limit);
  limit.rlim_cur = 200;
  limit.rlim_max = 200;
  if (setrlimit(RLIMIT_NOFILE, &limit) != 0) {
    std::cout << "  SKIP descriptor limit clamped: the limit cannot be lowered\n";
    return 0;
  }
  const TempDirectory directory("hard-clamp");
  const std::string recording = directory.path() + "/recording";
  RecorderOptions options = Options(recording, 512);
  options.max_rings = 1024;
  const std::unique_ptr<Recorder> recorder = StartRecorder(options);
  // 200 open files leave room for 36 streams of two descriptors each.
  std::vector<GrantedRing> granted;
  std::vector<GrantedRing> more;
  Check(recorder->Grant(1, 16, 0, granted) == RecorderStatus::kOk && granted.size() == 16,
        "the first 16 rings are granted");
  std::vector<GrantedRing> second;
  Check(recorder->Grant(2, 16, 0, second) == RecorderStatus::kOk && second.size() == 16,
        "the next 16 rings are granted");
  const RecorderStatus status = recorder->Grant(3, 16, 0, more);
  Check(status == RecorderStatus::kPartial && more.size() == 4,
        "a recorder that cannot hold 1024 rings grants what it can hold, 36 in all: " +
            std::to_string(more.size()) + " more");
  for (const GrantedRing& ring : granted) {
    close(ring.descriptor);
  }
  for (const GrantedRing& ring : second) {
    close(ring.descriptor);
  }
  for (const GrantedRing& ring : more) {
    close(ring.descriptor);
  }
  const RecorderResult result = recorder->Finish();
  Check(Mentions(result.incomplete, "open files"),
        "and the manifest says the limit on open files is why");
  return failures == 0 ? 0 : 1;
}

// -- Ctrl-C --------------------------------------------------------------------------

bool Exited(const pid_t pid, int& status) {
  return waitpid(pid, &status, WNOHANG) == pid;
}

void TestInterruptIsIgnoredWhenTheLauncherSaysSo() {
  const TempDirectory directory("hard-interrupt");
  {
    // As the launcher starts it: SIGINT ignored, which an exec keeps.
    signal(SIGINT, SIG_IGN);
    RecorderProcess recorder(directory.path() + "/recording", directory.path());
    signal(SIGINT, SIG_DFL);
    kill(recorder.pid(), SIGINT);
    std::this_thread::sleep_for(std::chrono::milliseconds(500));
    int status = 0;
    Check(!Exited(recorder.pid(), status),
          "a recorder started with SIGINT ignored outlives the terminal's Ctrl-C");
    Check(recorder.Stop() == 0, "and SIGTERM still ends it, closed");
  }
  {
    const TempDirectory second("hard-interrupt2");
    RecorderProcess recorder(second.path() + "/recording", second.path());
    kill(recorder.pid(), SIGINT);
    int status = -1;
    const bool exited = WaitFor(5000, [&] { return Exited(recorder.pid(), status); });
    Check(exited && WIFEXITED(status) && WEXITSTATUS(status) == 0,
          "a recorder run by hand stops on SIGINT, as before");
    static_cast<void>(recorder.Wait());
  }
}

// -- Durability order -----------------------------------------------------------------

void TestRingGoesAfterManifestAndChunks() {
  const TempDirectory directory("hard-order");
  const std::string recording = directory.path() + "/recording";
  Events events;
  std::mutex gate_mutex;
  std::condition_variable gate_changed;
  bool gate_open = false;
  bool gate_used = false;
  RecorderOptions options = Options(recording);
  options.trace = [&](const std::string& step) {
    events.Add(step);
    // The first manifest waits, so that a stream can seal after the sync before it.
    if (step == "before-manifest") {
      std::unique_lock<std::mutex> lock(gate_mutex);
      if (!gate_used) {
        gate_used = true;
        gate_changed.wait_for(lock, std::chrono::seconds(20), [&] { return gate_open; });
      }
    }
  };
  const std::unique_ptr<Recorder> recorder = StartRecorder(options);
  const std::vector<GrantedRing> rings = GrantRings(*recorder, 1, 2);
  const std::unique_ptr<MappedRing> first = ClaimRing(rings[0]);
  PutStream(first->view, 30, true);
  MarkEnded(*first);
  Check(events.Wait("before-manifest") >= 0, "the commit thread builds its first manifest");
  // The commit thread is held where it has synced and not yet looked at the streams.
  const std::unique_ptr<MappedRing> second = ClaimRing(rings[1]);
  PutStream(second->view, 3000, true);
  MarkEnded(*second);
  Check(WaitFor(10000, [&] { return recorder->Counters().streams_sealed >= 2; }),
        "the second stream is sealed while the commit thread waits");
  {
    const std::lock_guard<std::mutex> lock(gate_mutex);
    gate_open = true;
  }
  gate_changed.notify_all();
  const std::string unlinked = "ring-unlinked:" + std::to_string(rings[1].stream_number);
  Check(events.Wait(unlinked) >= 0, "the second stream's ring is removed");
  const std::vector<std::string> steps = events.All();
  const auto index_of = [&](const std::string& prefix, const std::size_t from = 0) {
    for (std::size_t index = from; index < steps.size(); ++index) {
      if (steps[index].starts_with(prefix)) {
        return static_cast<int>(index);
      }
    }
    return -1;
  };
  const int before = index_of("before-manifest");
  const int durable = index_of("manifest-durable", static_cast<std::size_t>(std::max(before, 0)));
  const int gone = index_of(unlinked);
  const std::string chunk = "/streams/" + std::to_string(rings[1].stream_number) + "/0.rebr";
  // The first sync of the second stream's chunk after the commit thread was held.
  int synced = -1;
  for (std::size_t index = static_cast<std::size_t>(std::max(before, 0));
       index < steps.size() && synced < 0; ++index) {
    if (steps[index].starts_with("synced:") && steps[index].find(chunk) != std::string::npos) {
      synced = static_cast<int>(index);
    }
  }
  Check(before >= 0 && durable > before, "the manifest is durable after it was begun");
  Check(gone > durable, "the ring goes after the manifest that lists its stream is durable");
  Check(synced > durable && synced < gone,
        "and after the stream's chunk, sealed since the last sync, reached the drive too");
  const RecorderResult result = recorder->Finish();
  Check(result.closed && VerifyRecording(recording).complete(), "the recording is complete");
}

// -- A process released while its stream's ring is removed ------------------------------

// A page process ends and the browser releases it, often while the commit thread
// is removing the rings of the streams it has just listed: with many tabs one
// batch holds many rings. The process claimed its ring the whole time.
void TestReleaseWhileARingIsRemoved() {
  const TempDirectory directory("hard-release");
  const std::string recording = directory.path() + "/recording";
  Events events;
  std::mutex gate_mutex;
  std::condition_variable gate_changed;
  bool gate_open = false;
  RecorderOptions options = Options(recording);
  options.trace = [&](const std::string& step) {
    events.Add(step);
    // The commit thread waits where the ring is gone and its work is not done.
    if (step.starts_with("ring-unlinked:")) {
      std::unique_lock<std::mutex> lock(gate_mutex);
      gate_changed.wait_for(lock, std::chrono::seconds(20), [&] { return gate_open; });
    }
  };
  const std::unique_ptr<Recorder> recorder = StartRecorder(options);
  const std::vector<GrantedRing> rings = GrantRings(*recorder, 7, 2);
  const std::unique_ptr<MappedRing> claimed = ClaimRing(rings[0]);
  PutStream(claimed->view, 40, true);
  MarkEnded(*claimed);
  Check(events.Wait("ring-unlinked:" + std::to_string(rings[0].stream_number)) >= 0,
        "the ring of the ended stream is removed");
  recorder->Release(7, false);
  {
    const std::lock_guard<std::mutex> lock(gate_mutex);
    gate_open = true;
  }
  gate_changed.notify_all();
  const RecorderResult result = recorder->Finish();
  Check(!Mentions(result.incomplete, "no thread of it claimed a ring"),
        "a process whose stream was just listed is not said to have claimed no ring");
  const VerifyReport report = VerifyRecording(recording);
  Check(result.closed && result.streams == 1 && report.complete(),
        "the recording is complete" + Describe(report));
}

// -- A removed ring does not keep the volume's blocks ------------------------------------

// The recorder keeps the header page of a removed ring mapped, to go on counting
// the threads that found no ring, and a file that is mapped keeps its blocks
// after the unlink. On a volume that has just filled, those are the blocks the
// last manifest needs. So the words go back when no thread writes them, and stay
// when one still may: a store into a block that is gone would end its page.
void TestRemovedRingGivesItsBlocksBack() {
  const TempDirectory directory("hard-blocks");
  const std::string recording = directory.path() + "/recording";
  Events events;
  RecorderOptions options = Options(recording);
  options.trace = [&](const std::string& step) { events.Add(step); };
  const std::unique_ptr<Recorder> recorder = StartRecorder(options);
  const std::vector<GrantedRing> rings = GrantRings(*recorder, 1, 3);
  std::vector<std::unique_ptr<MappedRing>> mapped;
  std::uint64_t stored_words = 0;
  for (std::size_t index = 0; index < rings.size(); ++index) {
    mapped.push_back(ClaimRing(rings[index]));
    stored_words += PutStream(mapped[index]->view, 600, index != 2);
  }
  MarkEnded(*mapped[0]);
  // 1 stopped waiting for room.
  mapped[1]->view.header().producer_state.store(kProducerGaveUp, std::memory_order_release);
  Check(WaitFor(10000, [&] { return recorder->Counters().words_stored >= stored_words; }),
        "the recorder stores the words of the three threads");
  // 2 is still running, and its count says what it cannot have written.
  mapped[2]->view.header().finished.store(std::uint64_t{1} << 36);
  for (const GrantedRing& ring : rings) {
    Check(events.Wait("ring-unlinked:" + std::to_string(ring.stream_number)) >= 0,
          "the ring of stream " + std::to_string(ring.stream_number) + " is removed");
  }
  const auto size_of = [](const int descriptor) {
    struct stat info {};
    return fstat(descriptor, &info) == 0 ? static_cast<std::uint64_t>(info.st_size) : 0;
  };
  Check(size_of(rings[0].descriptor) == kRingHeaderBytes,
        "the ring of a thread that ended keeps its header and no words: " +
            std::to_string(size_of(rings[0].descriptor)));
  Check(size_of(rings[1].descriptor) == kRingHeaderBytes,
        "nor does the ring of a thread that gave up waiting: " +
            std::to_string(size_of(rings[1].descriptor)));
  Check(size_of(rings[2].descriptor) == kRingHeaderBytes + rings[2].capacity_words * 8,
        "the ring of a thread that may still write keeps its size: " +
            std::to_string(size_of(rings[2].descriptor)));
  // A thread without a ring adds to the ring its process holds, which is gone
  // now; the recorder still reads the count.
  RingProducer::RecordUnserved(mapped[0]->view);
  const RecorderResult result = recorder->Finish();
  Check(Mentions(result.incomplete, "found no free ring"),
        "the count added to a removed ring reaches the manifest");
}

// -- The volume refuses the replace of the manifest -----------------------------------

// A volume with a megabyte left can write the temporary manifest and still refuse
// to replace the old one: the replace needs room too. The reserve is for that. A
// file system also gives the blocks of the removed reserve back only when a later
// transaction commits (APFS took up to three seconds), so the replace is refused
// again after the reserve was handed back, and the last manifest, which is written
// once, tries again until it is let through. The group commit is set far off so
// that no periodic manifest can take a refusal and try again for the last one.
void TestManifestReplaceRefusedForRoom() {
  const TempDirectory directory("hard-replace");
  const std::string recording = directory.path() + "/recording";
  Events events;
  std::atomic<bool> armed{false};
  std::atomic<int> calls{0};
  RecorderOptions options = Options(recording);
  options.group_commit_ms = 600000;
  options.trace = [&](const std::string& step) { events.Add(step); };
  options.rename = [&](const char* from, const char* to) {
    if (armed.load() && calls.fetch_add(1) < 3) {
      errno = ENOSPC;
      return -1;
    }
    return std::rename(from, to);
  };
  const std::unique_ptr<Recorder> recorder = StartRecorder(options);
  const std::vector<GrantedRing> rings = GrantRings(*recorder, 1, 1);
  const std::unique_ptr<MappedRing> ring = ClaimRing(rings[0]);
  const std::uint64_t words = PutStream(ring->view, 500, true);
  MarkEnded(*ring);
  Check(WaitFor(10000, [&] { return recorder->Counters().words_stored >= words; }),
        "the recorder stores the stream");
  armed = true;
  const RecorderResult result = recorder->Finish();
  Check(result.closed && result.disk_full,
        "a last manifest refused three times for room still closes the recording, and says why");
  Check(calls.load() >= 4,
        "it was tried until it was let through: " + std::to_string(calls.load()) + " replaces");
  Check(events.Wait("reserve-released", 1) >= 0, "the reserve was handed back for it");
  Check(events.Wait("manifest-durable", 1) >= 0, "and the manifest is durable");
  Check(!std::filesystem::exists(recording + "/reserve.bin"), "the reserve is used up");
  const VerifyReport report = VerifyRecording(recording);
  Check(report.manifest_readable && report.closed && Mentions(report.incomplete, "disk is full"),
        "a reader finds the closed manifest with the reason" + Describe(report));
}

// A volume that never gives room back ends the stop at the deadline of the whole
// stop, however long one attempt takes, and the recording does not read as
// complete. Each replace here takes 200 ms, as a write and sync can on a
// struggling volume; counting ten attempts of them would take over three seconds.
void TestManifestRetryEndsAtItsDeadline() {
  const TempDirectory directory("hard-deadline");
  const std::string recording = directory.path() + "/recording";
  std::atomic<bool> armed{false};
  std::atomic<int> calls{0};
  RecorderOptions options = Options(recording);
  options.group_commit_ms = 600000;
  options.room_wait_ms = 1000;
  options.rename = [&](const char* from, const char* to) {
    if (armed.load()) {
      calls.fetch_add(1);
      std::this_thread::sleep_for(std::chrono::milliseconds(200));
      errno = ENOSPC;
      return -1;
    }
    return std::rename(from, to);
  };
  const std::unique_ptr<Recorder> recorder = StartRecorder(options);
  const std::vector<GrantedRing> rings = GrantRings(*recorder, 1, 1);
  const std::unique_ptr<MappedRing> ring = ClaimRing(rings[0]);
  const std::uint64_t words = PutStream(ring->view, 500, true);
  MarkEnded(*ring);
  Check(WaitFor(10000, [&] { return recorder->Counters().words_stored >= words; }),
        "the recorder stores the stream");
  armed = true;
  const std::uint64_t started = NowMs();
  auto finishing = std::async(std::launch::async, [&] { return recorder->Finish(); });
  if (finishing.wait_for(std::chrono::seconds(30)) != std::future_status::ready) {
    std::cout << "FAIL the stop does not end when the volume never gives room back\n" << std::flush;
    _exit(1);
  }
  const RecorderResult result = finishing.get();
  const std::uint64_t took = NowMs() - started;
  Check(took >= 900, "the manifest was tried until the deadline: " + std::to_string(took) + " ms");
  Check(took < 2200, "and not for longer: " + std::to_string(took) + " ms, " +
                         std::to_string(calls.load()) + " replaces");
  Check(!result.closed, "the recording is not closed, since its last manifest was never written");
  const VerifyReport report = VerifyRecording(recording);
  Check(!report.complete(), "and a reader does not find it complete" + Describe(report));
}

// -- The reserve is blocks, not a length --------------------------------------------

// The space kept back for the last manifest has to be blocks the volume has given,
// not a length: a file that is only made longer holds none, so removing it frees
// nothing, and on a full volume the manifest cannot be written.
void TestReserveHoldsBlocks() {
  const TempDirectory directory("hard-blocks");
  const std::string recording = directory.path() + "/recording";
  const std::unique_ptr<Recorder> recorder = StartRecorder(Options(recording));
  struct stat info {};
  Check(stat((recording + "/reserve.bin").c_str(), &info) == 0, "the recorder keeps a reserve");
  Check(static_cast<std::uint64_t>(info.st_blocks) * 512U >= 2U * 1024U * 1024U,
        "and it holds blocks: " + std::to_string(info.st_blocks) + " of 512 bytes");
  static_cast<void>(recorder->Finish());
}

// -- A request of two billion rings ---------------------------------------------------

void TestGrantSumDoesNotWrap() {
  const TempDirectory directory("hard-grant");
  const std::unique_ptr<Recorder> recorder = StartRecorder(Options(directory.path() + "/rec"));
  std::vector<GrantedRing> granted;
  const RecorderStatus status = recorder->Grant(1, 0x80000000U, 0x80000001U, granted);
  Check(status == RecorderStatus::kInvalid && granted.empty(),
        "two counts that add up to 1 modulo 2^32 are refused");
  Check(recorder->Counters().rings_granted == 0, "and no ring was made");
  static_cast<void>(recorder->Finish());
}

// -- The recorder starts again --------------------------------------------------------

// The recorder a stream's producer outlives: finishes with the producer still
// running, which leaves the stream open for the next one to take up.
struct OpenStream {
  std::unique_ptr<MappedRing> ring;
  std::uint64_t stream = 0;
  std::uint64_t words = 0;
};

OpenStream LeaveOpenStream(const std::string& recording, const std::uint64_t filler) {
  OpenStream open;
  const std::unique_ptr<Recorder> recorder = StartRecorder(Options(recording));
  const std::vector<GrantedRing> rings = GrantRings(*recorder, 1, 1);
  open.stream = rings[0].stream_number;
  open.ring = ClaimRing(rings[0]);
  open.words = PutStream(open.ring->view, filler, false);
  Check(WaitFor(10000, [&] { return recorder->Counters().words_stored >= open.words; }),
        "the recorder stores the words");
  const RecorderResult result = recorder->Finish();
  Check(!result.closed, "a recorder that finishes before its producer does not close");
  return open;
}

void TestAdoptionFreesWhatWasStored() {
  const TempDirectory directory("hard-free");
  const std::string recording = directory.path() + "/recording";
  // The ring is full: the producer can write nothing until room is freed.
  OpenStream open = LeaveOpenStream(recording, 4096 - 5);
  RingHeader& header = open.ring->view.header();
  Check(header.drained.load() == 4096, "the first recorder freed what it stored");
  // It died before it freed them: the files hold the words, the ring says nothing.
  header.drained.store(0);
  const std::unique_ptr<Recorder> second = StartRecorder(Options(recording));
  Check(WaitFor(5000, [&] { return header.drained.load() == 4096; }),
        "a recorder that adopts the ring frees the words the files already hold");
  RingProducer producer;
  producer.Start(open.ring->view, WaitPolicy{});
  Check(producer.MoreWords(4096).begin != nullptr, "and the producer has room again");
  static_cast<void>(second->Finish());
}

// A recorder that died leaves no reason of its own: the one the stopped recorder
// wrote about its running producer is dropped, to see what the second one adds.
void ForgetReasons(const std::string& recording) {
  Manifest manifest = ReadManifestFile(recording);
  manifest.incomplete.clear();
  std::ofstream file(ManifestPath(recording), std::ios::binary | std::ios::trunc);
  file << ManifestToJson(manifest);
}

// The processes the browser announced are the recorder's memory of who was
// configured, so a recorder started over the same folder keeps them, and a
// process still without a ring is still named.
void TestAdoptionKeepsAnnouncedProcesses() {
  const TempDirectory directory("hard-processes");
  const std::string recording = directory.path() + "/recording";
  {
    const std::unique_ptr<Recorder> first = StartRecorder(Options(recording));
    Check(first->Announce(7, 700) == RecorderStatus::kOk &&
              first->Announce(8, 800) == RecorderStatus::kOk,
          "two processes are announced");
    std::vector<GrantedRing> granted;
    Check(first->Grant(7, 0, 1, granted) == RecorderStatus::kOk && granted.size() == 1,
          "the first gets a ring");
    for (const GrantedRing& ring : granted) {
      close(ring.descriptor);
    }
    const RecorderResult result = first->Finish();
    Check(Mentions(result.incomplete, "800") && !Mentions(result.incomplete, "700"),
          "the process without a ring is named, the other is not");
  }
  {
    const std::unique_ptr<Recorder> second = StartRecorder(Options(recording));
    const RecorderResult result = second->Finish();
    const Manifest manifest = ReadManifestFile(recording);
    Check(manifest.processes.size() == 2 && manifest.processes[0].process_id == 700 &&
              manifest.processes[0].rings == 1 && manifest.processes[1].process_id == 800 &&
              manifest.processes[1].rings == 0,
          "a recorder that adopts the folder lists the same processes with the same rings");
    Check(Mentions(result.incomplete, "800"), "and still names the one that got no ring");
  }
  {
    const std::unique_ptr<Recorder> third = StartRecorder(Options(recording));
    std::vector<GrantedRing> granted;
    Check(third->Grant(8, 0, 1, granted) == RecorderStatus::kOk && granted.size() == 1,
          "the process that had none is granted a ring later");
    for (const GrantedRing& ring : granted) {
      close(ring.descriptor);
    }
    const RecorderResult result = third->Finish();
    Check(!Mentions(result.incomplete, "800"), "and is no longer named");
  }
}

void TestAdoptionDropsATornWord() {
  const TempDirectory directory("hard-torn");
  const std::string recording = directory.path() + "/recording";
  OpenStream open = LeaveOpenStream(recording, 200);
  ForgetReasons(recording);
  // The chunk ends in half a word, as after a crash in the middle of a write, and
  // the producer went on and ended the stream.
  {
    std::ofstream chunk(recording + "/streams/" + std::to_string(open.stream) + "/0.rebr",
                        std::ios::binary | std::ios::app);
    chunk << "TORN!";
  }
  RingHeader& header = open.ring->view.header();
  for (std::uint64_t word = 0; word < 40; ++word) {
    open.ring->view.Slot(open.words + word)->store(0b101, std::memory_order_relaxed);
  }
  const std::uint64_t end_index = open.words + 40;
  open.ring->view.Slot(end_index)->store(Header(0x08, 1, 1), std::memory_order_relaxed);
  open.ring->view.Slot(end_index + 1)->store(end_index, std::memory_order_relaxed);
  header.finished.store(end_index + 2, std::memory_order_release);
  MarkEnded(*open.ring);
  const std::unique_ptr<Recorder> second = StartRecorder(Options(recording));
  const RecorderResult result = second->Finish();
  Check(result.closed && result.streams == 1, "the second recorder closes the stream");
  const VerifyReport report = VerifyRecording(recording);
  Check(report.complete(),
        "and the words after the torn one are where they belong" + Describe(report));
}

// What a recorder that was stopped found: the digest of a chunk it sealed is the
// one the manifest gave it, whatever the file says now. A recorder started again
// does not read the chunk back (a recording can hold tens of GB), and does not
// take a new digest from the damaged file either, so the verifier still finds it.
void TestAdoptionKeepsSealedChunkDigests() {
  const TempDirectory directory("hard-digest");
  const std::string recording = directory.path() + "/recording";
  std::unique_ptr<Recorder> first = StartRecorder(Options(recording));
  const std::vector<GrantedRing> rings = GrantRings(*first, 1, 1);
  const std::unique_ptr<MappedRing> ring = ClaimRing(rings[0]);
  const std::uint64_t stream = rings[0].stream_number;
  // 2.2 million words: one chunk of 2^21 words is sealed with a digest.
  {
    RingProducer producer;
    producer.Start(ring->view, WaitPolicy{});
    ModelRecorder<RingProducer> model(producer);
    model.Begin();
    Rng rng(5);
    std::uint64_t index = 0;
    while (model.position() < 2'200'000) {
      ApplyItem(model, rng, index++);
    }
  }
  Check(WaitFor(60000, [&] { return first->Counters().words_stored >= 2'200'000 - 4096; }),
        "the first recorder stores the words");
  const RecorderResult stopped = first->Finish();
  Check(!stopped.closed, "and stops before the producer does");
  first.reset();
  const std::string chunk = recording + "/streams/" + std::to_string(stream) + "/0.rebr";
  Check(std::filesystem::exists(chunk), "the first chunk is sealed");
  std::filesystem::copy(recording, directory.path() + "/untouched",
                        std::filesystem::copy_options::recursive);
  // While no recorder ran, one byte of the sealed chunk changed.
  {
    std::fstream file(chunk, std::ios::in | std::ios::out | std::ios::binary);
    file.seekp(5000);
    char byte = 0;
    file.seekg(5000);
    file.get(byte);
    file.seekp(5000);
    file.put(static_cast<char>(byte ^ 0x40));
  }
  {
    const std::unique_ptr<Recorder> control =
        StartRecorder(Options(directory.path() + "/untouched"));
    const RecorderResult control_result = control->Finish();
    Check(!Mentions(control_result.incomplete, "holds"),
          "a chunk nobody touched is taken up without a word of complaint");
    const VerifyReport untouched = VerifyRecording(directory.path() + "/untouched");
    const StreamVerdict* kept = Find(untouched, stream);
    Check(kept != nullptr && kept->condition[2],
          "and the verifier finds its words as they were written" + Describe(untouched));
  }
  {
    // The recorder neither reads the sealed chunk nor reports it: what the file
    // holds now is for the verifier to judge against the digest of the time.
    const std::unique_ptr<Recorder> second = StartRecorder(Options(recording));
    const RecorderResult result = second->Finish();
    Check(!Mentions(result.incomplete, "holds"),
          "a restart does not give the damaged sealed chunk a new digest by hashing it");
  }
  const VerifyReport report = VerifyRecording(recording);
  const StreamVerdict* damaged = Find(report, stream);
  Check(damaged != nullptr && !damaged->condition[2],
        "the changed byte fails the digest the manifest gave the chunk" + Describe(report));
  Check(!report.complete(), "and the recording is not complete");
}

// -- Finishing with a thread still writing ----------------------------------------------

void TestLiveProducerAtTheEnd() {
  const TempDirectory directory("hard-live");
  const std::string recording = directory.path() + "/recording";
  const std::unique_ptr<Recorder> recorder = StartRecorder(Options(recording));
  const std::vector<GrantedRing> rings = GrantRings(*recorder, 1, 1);
  const std::unique_ptr<MappedRing> ring = ClaimRing(rings[0]);
  const std::uint64_t words = PutStream(ring->view, 100, false);
  Check(WaitFor(10000, [&] { return recorder->Counters().words_stored >= words; }),
        "the recorder stores the words");
  const RecorderResult result = recorder->Finish();
  Check(!result.closed, "a recorder that finishes while a thread still writes is not closed");
  Check(Mentions(result.incomplete, "still running"), "and says which stream is not final");
  const VerifyReport report = VerifyRecording(recording);
  Check(!report.closed && !report.complete(), "the manifest says it is not closed");
  // The thread asks for room of a recorder that has stopped: it gives up at once
  // instead of waiting out the heartbeat.
  Check(ring->view.header().recorder_state.load() == kRecorderStopped,
        "the recorder said it stopped, in the ring of the thread it left running");
  RingProducer producer;
  producer.Start(ring->view, WaitPolicy{});
  static_cast<void>(producer.MoreWords(words));
  Check(producer.gave_up() == GaveUpReason::kRecorderSaidStopped,
        "so that the thread's next ask for room ends its stream with the reason");
}

// -- Another writer on the volume -----------------------------------------------------

#if defined(__APPLE__)
void TestReserveHeldAgainstAnotherWriter() {
  const TempDirectory directory("hard-volume");
  const std::string image = directory.path() + "/small.dmg";
  const std::string mount = directory.path() + "/mount";
  std::filesystem::create_directories(mount);
  const int created = std::system(
      ("hdiutil create -quiet -size 64m -fs APFS -volname rebhard '" + image + "'").c_str());
  const int attached =
      created != 0 ? created
                   : std::system(("hdiutil attach -quiet -nobrowse -noverify -mountpoint '" +
                                  mount + "' '" + image + "'")
                                     .c_str());
  if (attached != 0) {
    std::cout << "  SKIP reserve held against another writer: hdiutil could not make a volume\n";
    return;
  }
  {
    RecorderOptions options = Options(mount + "/recording", 1 << 16);
    options.disk_reserve_bytes = std::uint64_t{8} << 20;
    const std::unique_ptr<Recorder> recorder = StartRecorder(options);
    const std::vector<GrantedRing> rings = GrantRings(*recorder, 1, 1);
    const std::unique_ptr<MappedRing> ring = ClaimRing(rings[0]);
    std::atomic<bool> stop{false};
    std::atomic<bool> paused{false};
    std::atomic<bool> proceed{false};
    std::thread producer_thread([&] {
      RingProducer producer;
      producer.Start(ring->view, WaitPolicy{});
      ModelRecorder<RingProducer> model(producer);
      model.Begin();
      Rng rng(9);
      std::uint64_t index = 0;
      bool waited = false;
      while (!stop.load() && !model.ended() && model.position() < 8'000'000) {
        ApplyItem(model, rng, index++);
        if (!waited && model.position() >= 3000) {
          // The recorder has stored the first words and looked at the volume. The
          // thread rests while the other writer takes its space, and goes on after.
          waited = true;
          paused = true;
          while (!proceed.load() && !stop.load()) {
            std::this_thread::sleep_for(std::chrono::milliseconds(1));
          }
        }
      }
    });
    Check(WaitFor(20000, [&] { return paused.load(); }), "the producer wrote its first words");
    Check(WaitFor(20000, [&] { return recorder->Counters().words_stored >= 2900; }),
          "the recorder stores them");
    // Another process takes most of what is left, after the recorder looked: all
    // but 12 MiB, which is more than the reserve and less than the reserve and one
    // batch of words.
    {
      struct statvfs before {};
      statvfs(mount.c_str(), &before);
      const std::uint64_t room =
          static_cast<std::uint64_t>(before.f_bavail) * static_cast<std::uint64_t>(before.f_frsize);
      std::ofstream filler(mount + "/filler.bin", std::ios::binary);
      const std::string block(1 << 20, 'x');
      for (std::uint64_t megabyte = 0; megabyte + 12 < room >> 20; ++megabyte) {
        filler << block;
        filler.flush();
      }
    }
    proceed = true;
    Check(WaitFor(60000, [&] { return recorder->Counters().disk_full; }),
          "the recorder stops when the volume has less than its reserve left");
    struct statvfs volume {};
    statvfs(mount.c_str(), &volume);
    const std::uint64_t free_bytes =
        static_cast<std::uint64_t>(volume.f_bavail) * static_cast<std::uint64_t>(volume.f_frsize);
    Check(free_bytes >= (std::uint64_t{7} << 20),
          "and the reserve is still free for its last manifest: " + std::to_string(free_bytes) +
              " bytes");
    stop = true;
    producer_thread.join();
    const RecorderResult result = recorder->Finish();
    Check(result.disk_full && Mentions(result.incomplete, "disk reserve"),
          "the manifest names the reserve as the reason, not a write that failed");
    Check(!Mentions(result.incomplete, "No space left"), "no write ran into a full volume");
  }
  const int detached = std::system(("hdiutil detach -quiet -force '" + mount + "'").c_str());
  Check(detached == 0, "the volume is detached");
}

std::uint64_t FreeOnVolume(const std::string& path) {
  struct statvfs volume {};
  return statvfs(path.c_str(), &volume) == 0
             ? static_cast<std::uint64_t>(volume.f_bavail) * volume.f_frsize
             : 0;
}

// The space the reserve gives back is for the manifest. A volume that fills up
// while a thread still has words to store is the case: the commit thread's write
// fails, it hands the reserve back, and the drain thread, which had not met the
// full volume yet, would store those words into it and leave the manifest with
// nothing. Here the volume is full when the commit thread writes, and a thread
// adds words just after the reserve was handed back.
void TestReserveIsNotTakenByWords() {
  const TempDirectory directory("hard-reserve");
  const std::string image = directory.path() + "/small.dmg";
  const std::string mount = directory.path() + "/mount";
  std::filesystem::create_directories(mount);
  const int created = std::system(
      ("hdiutil create -quiet -size 48m -fs APFS -volname rebres '" + image + "'").c_str());
  const int attached =
      created != 0 ? created
                   : std::system(("hdiutil attach -quiet -nobrowse -noverify -mountpoint '" +
                                  mount + "' '" + image + "'")
                                     .c_str());
  if (attached != 0) {
    std::cout << "  SKIP reserve is not taken by words: hdiutil could not make a volume\n";
    return;
  }
  {
    std::atomic<Recorder*> live{nullptr};
    std::atomic<const MappedRing*> ring_in_use{nullptr};
    std::atomic<std::uint64_t> written{0};
    std::atomic<int> fired{0};
    std::atomic<std::uint64_t> stored_at_release{0};
    std::atomic<std::uint64_t> stored_later{0};
    RecorderOptions options = Options(mount + "/recording", 1 << 16);
    options.disk_reserve_bytes = 0;
    options.room_wait_ms = 500;
    options.trace = [&](const std::string& step) {
      if (step != "reserve-released" || fired.fetch_add(1) != 0) {
        return;
      }
      Recorder* const recorder = live.load();
      const MappedRing* const ring = ring_in_use.load();
      if (recorder == nullptr || ring == nullptr) {
        return;
      }
      // A thread that goes on writing: filler words behind the ones stored.
      const std::uint64_t from = written.load();
      for (std::uint64_t index = 0; index < 4000; ++index) {
        ring->view.Slot(from + index)->store(0b11, std::memory_order_relaxed);
      }
      ring->view.header().finished.store(from + 4000, std::memory_order_release);
      stored_at_release = recorder->Counters().words_stored;
      std::this_thread::sleep_for(std::chrono::milliseconds(400));
      stored_later = recorder->Counters().words_stored;
    };
    const std::unique_ptr<Recorder> recorder = StartRecorder(options);
    live = recorder.get();
    const std::vector<GrantedRing> rings = GrantRings(*recorder, 1, 1);
    const std::unique_ptr<MappedRing> ring = ClaimRing(rings[0]);
    written = PutStream(ring->view, 3000, false);
    ring_in_use = ring.get();
    Check(WaitFor(10000, [&] { return recorder->Counters().words_stored >= written.load(); }),
          "the recorder stores the first words");
    // Nothing else is left on the volume: the next write of the commit thread meets it.
    {
      const int filler = open((mount + "/filler.bin").c_str(), O_CREAT | O_WRONLY, 0600);
      std::vector<char> block(1 << 20, 'x');
      for (std::size_t size = block.size(); size >= 4096; size /= 2) {
        while (write(filler, block.data(), size) == static_cast<ssize_t>(size)) {
        }
        fsync(filler);
      }
      close(filler);
    }
    const std::uint64_t free_when_full = FreeOnVolume(mount);
    Check(WaitFor(30000, [&] { return fired.load() > 0; }),
          "the commit thread meets the full volume and hands the reserve back");
    Check(WaitFor(5000, [&] { return stored_later.load() != 0; }), "the words were added");
    Check(stored_later.load() == stored_at_release.load(),
          "no word is stored into the space the manifest was given: " +
              std::to_string(stored_later.load() - stored_at_release.load()) + " words were");
    const RecorderResult result = recorder->Finish();
    Check(!std::filesystem::exists(mount + "/recording/reserve.bin"),
          "the reserve file was removed, whatever the volume did with its blocks");
    // APFS gives the blocks of a removed file back when a later transaction
    // commits: that took up to three seconds in a plain test of create, fill and
    // remove, and in this one it often did not within the wait the recorder is
    // given here. A recorder cannot write onto a volume that refuses it, so the
    // last manifest is held to what it says only when it was written. The words
    // are held in every run. The last manifest on a full volume is held in every
    // run by "full disk by reserve" and "full disk on a small image" of the
    // transport test, which stop before the volume refuses anything.
    if (!result.closed) {
      // The volume refused it, so the recording is open, and no reader may read
      // it as complete.
      const VerifyReport refused = VerifyRecording(mount + "/recording");
      Check(!refused.complete(), "a recording whose last manifest was refused is not complete");
      std::cout << "  SKIP the last manifest on a full volume: the volume refused it ("
                << FreeOnVolume(mount) << " bytes free, " << free_when_full << " when it filled)\n";
    } else {
      Check(result.disk_full, "the last manifest says the disk was full");
      const VerifyReport report = VerifyRecording(mount + "/recording");
      Check(report.manifest_readable && report.closed,
            "and a reader finds it closed even though the volume is full" + Describe(report));
      Check(Mentions(report.incomplete, "disk is full"), "and it says the disk was full");
    }
  }
  const int detached = std::system(("hdiutil detach -quiet -force '" + mount + "'").c_str());
  Check(detached == 0, "the volume is detached");
}
#endif

}  // namespace

int main(const int, char* argv[]) {
  char resolved[4096];
  self_path = realpath(argv[0], resolved) != nullptr ? resolved : argv[0];
  const std::uint64_t started = NowMs();
  // The one test that lowers the hard limit runs apart, before any thread exists.
  {
    const pid_t child = fork();
    if (child == 0) {
      _exit(TestDescriptorLimitClamped());
    }
    int status = 0;
    waitpid(child, &status, 0);
    Check(child > 0 && WIFEXITED(status) && WEXITSTATUS(status) == 0,
          "the descriptor limit is clamped with a reason (in a child process)");
  }
  struct Step {
    const char* name;
    void (*run)();
  };
  std::vector<Step> steps = {
      {"nothing recorded", TestNothingRecorded},
      {"late claim", TestLateClaimFindsNoRing},
      {"unserved threads", TestUnservedThreadsCountedAtTheEnd},
      {"hostile counters", TestHostileCounters},
      {"thread kind", TestThreadKindIsReadAgain},
#if REB_FAULT_GUARD_ENABLED
      {"truncated ring", TestTruncatedRing},
      {"truncated while storing", TestTruncatedWhileTheRecorderStores},
      {"truncated while hashing", TestTruncatedWhileTheRecorderHashes},
#endif
      {"descriptor limit", TestDescriptorLimitRaised},
      {"interrupt", TestInterruptIsIgnoredWhenTheLauncherSaysSo},
      {"durability order", TestRingGoesAfterManifestAndChunks},
      {"release while a ring is removed", TestReleaseWhileARingIsRemoved},
      {"removed ring blocks", TestRemovedRingGivesItsBlocksBack},
      {"reserve holds blocks", TestReserveHoldsBlocks},
      {"manifest replace refused", TestManifestReplaceRefusedForRoom},
      {"manifest retry deadline", TestManifestRetryEndsAtItsDeadline},
      {"grant sum", TestGrantSumDoesNotWrap},
      {"adoption frees", TestAdoptionFreesWhatWasStored},
      {"adoption processes", TestAdoptionKeepsAnnouncedProcesses},
      {"adoption torn word", TestAdoptionDropsATornWord},
      {"adoption digests", TestAdoptionKeepsSealedChunkDigests},
      {"live producer at the end", TestLiveProducerAtTheEnd},
#if defined(__APPLE__)
      {"reserve against another writer", TestReserveHeldAgainstAnotherWriter},
      {"reserve is not taken by words", TestReserveIsNotTakenByWords},
#endif
  };
#if !REB_FAULT_GUARD_ENABLED
  std::cout << "  SKIP truncated ring: a sanitizer owns SIGSEGV and SIGBUS\n";
#endif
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
    std::cerr << failures << " recording hardening checks failed\n";
    return 1;
  }
  std::cout << "recording hardening checks passed\n";
  return 0;
}
