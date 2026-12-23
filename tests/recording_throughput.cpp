// The recorder as a launcher uses it, end to end, and what it carries: a real
// reb-recorder process with its socket and token, producer threads that map the
// rings it grants and write the stream the V8 writer's mechanics make as fast
// as they can, the recorder stopped the way the launcher stops it, and the
// recording checked by the real reb-recording-verify. It fails unless every
// stream is whole and holds exactly the words its producer made, and it prints
// how much it carried.
//
//   recording-throughput [--seconds N] [--producers P] [--words-per-producer W]
//                        [--main-ring-words R] [--no-full-sync] [--light]
//                        [--recording-directory D]
//
// --light writes the streams of a light recording (outside inputs, no steps).
// --recording-directory keeps the closed recording in D (which must not hold one), so that
// tools/check-capture-completeness.py can give a recording the real recorder made to the real
// verifier and to the backend; without it the recording goes with the scratch directory.
#include <sys/stat.h>
#include <sys/statvfs.h>

#include <algorithm>
#include <chrono>
#include <cstdint>
#include <cstdlib>
#include <iostream>
#include <string>
#include <thread>
#include <vector>

#include "reb/recording_verify.hpp"
#include "recording_process_support.hpp"

namespace {

using namespace reb::recording;
using namespace reb::recording::test;

struct Config {
  std::uint64_t seconds = 4;
  std::uint32_t producers = 4;
  // A ceiling on what one producer writes, so a fast disk does not fill the
  // volume: 25 million words is 200 MB.
  std::uint64_t words_per_producer = 25'000'000;
  std::uint64_t main_ring_words = std::uint64_t{1} << 22;
  bool full_sync = true;
  // Streams of a light recording: outside inputs and no steps.
  bool light = false;
  std::string recording_directory;
};

struct Outcome {
  std::uint64_t words = 0;
  std::uint64_t waited_ns = 0;
  std::uint64_t gave_up = 0;
  std::uint64_t seconds_ns = 0;
};

std::uint64_t FreeBytesOf(const std::string& path) {
  struct statvfs info {};
  if (statvfs(path.c_str(), &info) != 0) {
    return 0;
  }
  return static_cast<std::uint64_t>(info.f_bavail) * info.f_frsize;
}

// What a page thread writes in a light recording: the place in
// the page a call came from, once for each place, and what the browser answered.
void ApplyLightItem(ModelRecorder<RingProducer>& model, Rng& rng, const std::uint64_t item) {
  if (item == 0) {
    // stream_begin of version 3, which covers outside inputs alone.
    const std::uint64_t begin[] = {static_cast<std::uint64_t>(getpid()), 1, 1, 4};
    model.AppendRecord(0x01, 3, begin, 4);
    return;
  }
  if ((item & 63U) == 1) {
    const std::uint64_t place[] = {7 | std::uint64_t{1} << 32, item << 32, 0};
    model.AppendRecord(0x3e, item, place, 3);
  }
  const std::uint64_t time[] = {rng.Next() | 1};
  model.AppendRecord(0x02, 0, time, 1);
}

// What a page thread under recording writes: mostly decisions, some entries,
// events and records, the mix of the other tests.
Outcome Produce(const ReceivedRing& granted,
                const std::uint32_t id,
                const Config& config,
                const std::uint64_t deadline_ns) {
  Outcome outcome;
  MappedRing ring;
  Check(ring.Map(granted.descriptor), "a producer maps its ring");
  Check(RingProducer::TryClaim(ring.view, static_cast<std::uint32_t>(getpid()), id, kThreadMain),
        "a producer claims its ring");
  RingProducer producer;
  producer.Start(ring.view, WaitPolicy{});
  ModelRecorder<RingProducer> model(producer);
  const std::uint64_t started = RingClockNs();
  model.Begin();
  Rng rng(granted.ring.stream_number);
  std::uint64_t item = 0;
  while (model.position() < config.words_per_producer) {
    if (config.light) {
      ApplyLightItem(model, rng, item++);
    } else {
      ApplyItem(model, rng, item++);
    }
    if ((item & 1023U) == 0 && RingClockNs() >= deadline_ns) {
      break;
    }
  }
  const std::uint64_t end_words[] = {0};
  model.AppendRecord(0x08, 1, end_words, 1);
  model.End();
  outcome.words = model.position();
  producer.SetDiscarded(model.discarded());
  producer.MarkEnded();
  outcome.seconds_ns = RingClockNs() - started;
  outcome.waited_ns = producer.waited_ns();
  outcome.gave_up = static_cast<std::uint64_t>(producer.gave_up());
  return outcome;
}

bool ParseArguments(const int argc, char* argv[], Config& config) {
  for (int index = 1; index < argc; ++index) {
    const std::string argument = argv[index];
    const bool has_value = index + 1 < argc;
    if (argument == "--seconds" && has_value) {
      config.seconds = std::strtoull(argv[++index], nullptr, 10);
    } else if (argument == "--producers" && has_value) {
      config.producers = static_cast<std::uint32_t>(std::strtoul(argv[++index], nullptr, 10));
    } else if (argument == "--words-per-producer" && has_value) {
      config.words_per_producer = std::strtoull(argv[++index], nullptr, 10);
    } else if (argument == "--main-ring-words" && has_value) {
      config.main_ring_words = std::strtoull(argv[++index], nullptr, 10);
    } else if (argument == "--recording-directory" && has_value) {
      config.recording_directory = argv[++index];
    } else if (argument == "--light") {
      config.light = true;
    } else if (argument == "--no-full-sync") {
      config.full_sync = false;
    } else {
      return false;
    }
  }
  return config.producers >= 1 && config.producers <= kMaxRingsPerGrant && config.seconds >= 1;
}

}  // namespace

int main(const int argc, char* argv[]) {
  char resolved[4096];
  self_path = realpath(argv[0], resolved) != nullptr ? resolved : argv[0];
  Config config;
  if (!ParseArguments(argc, argv, config)) {
    std::cerr << "usage: " << argv[0]
              << " [--seconds N] [--producers 1..16] [--words-per-producer W]"
                 " [--main-ring-words R] [--no-full-sync] [--light] [--recording-directory D]\n";
    return 2;
  }
  const TempDirectory directory("throughput");
  const std::uint64_t needed = config.producers * config.words_per_producer * 8U * 2U;
  if (FreeBytesOf(directory.path()) < needed + (std::uint64_t{1} << 30)) {
    std::cout << "SKIP recording throughput: " << FreeBytesOf(directory.path())
              << " bytes are free and the run can write " << needed / 2 << " more than 1 GiB\n";
    return 0;
  }
  const std::string recording = config.recording_directory.empty() ? directory.path() + "/recording"
                                                                   : config.recording_directory;
  std::vector<std::string> extra = {"--main-ring-words", std::to_string(config.main_ring_words)};
  if (!config.full_sync) {
    extra.emplace_back("--no-full-sync");
  }
  auto recorder = std::make_unique<RecorderProcess>(recording, directory.path(), extra);
  RecorderClient client;
  Check(recorder->Connect(client), "the browser connects to the recorder");
  RecorderStatus status = RecorderStatus::kInvalid;
  std::vector<ReceivedRing> rings;
  std::string error;
  Check(client.Grant(1, config.producers, 0, status, rings, error) &&
            rings.size() == config.producers,
        "rings arrive: " + error);
  if (failures != 0) {
    return 1;
  }

  const std::uint64_t deadline_ns = RingClockNs() + config.seconds * 1'000'000'000U;
  const std::uint64_t started_ns = RingClockNs();
  std::vector<Outcome> outcomes(config.producers);
  std::vector<std::thread> threads;
  for (std::uint32_t index = 0; index < config.producers; ++index) {
    threads.emplace_back(
        [&, index] { outcomes[index] = Produce(rings[index], index + 1, config, deadline_ns); });
  }
  for (std::thread& thread : threads) {
    thread.join();
  }
  const std::uint64_t produced_ns = RingClockNs() - started_ns;
  for (const ReceivedRing& ring : rings) {
    close(ring.descriptor);
  }
  // What the launcher does: ask the recorder to stop once the browser is gone,
  // and wait for the closed recording.
  const int exit_status = recorder->Stop();
  const std::uint64_t stored_ns = RingClockNs() - started_ns;
  Check(exit_status == 0, "the recorder ends closed, status " + std::to_string(exit_status));

  const VerifyReport report = VerifyRecording(recording);
  Check((config.light ? report.inputs_only() && report.light_streams() == config.producers
                      : report.complete()) &&
            report.streams.size() == config.producers,
        "the verifier finds every stream whole\n" + FormatReport(report));
  std::uint64_t words = 0;
  std::uint64_t waited_ns = 0;
  for (std::uint32_t index = 0; index < config.producers; ++index) {
    words += outcomes[index].words;
    waited_ns += outcomes[index].waited_ns;
    Check(outcomes[index].gave_up == 0, "no producer gave up");
    const StreamVerdict* verdict = nullptr;
    for (const StreamVerdict& candidate : report.streams) {
      if (candidate.stream == rings[index].ring.stream_number) {
        verdict = &candidate;
      }
    }
    Check(verdict != nullptr && verdict->state == StreamState::kEnded &&
              verdict->words == outcomes[index].words,
          "stream " + std::to_string(rings[index].ring.stream_number) + " holds exactly the " +
              std::to_string(outcomes[index].words) + " words its producer made");
  }
  const double megabytes = static_cast<double>(words) * 8.0 / 1048576.0;
  const double produce_seconds = static_cast<double>(produced_ns) / 1e9;
  const double stored_seconds = static_cast<double>(stored_ns) / 1e9;
  std::cout << "recording throughput: " << config.producers << " producers, " << words << " words ("
            << static_cast<std::uint64_t>(megabytes) << " MiB) in " << produce_seconds
            << " s of producing, " << static_cast<std::uint64_t>(megabytes / produce_seconds)
            << " MiB/s while writing; " << static_cast<std::uint64_t>(megabytes / stored_seconds)
            << " MiB/s until the recording was closed and durable ("
            << (config.full_sync ? "F_FULLFSYNC" : "no sync") << "); producers waited "
            << waited_ns / 1'000'000U << " ms in all for room in rings of "
            << config.main_ring_words * 8U / 1048576U << " MiB\n";
  if (failures != 0) {
    std::cerr << failures << " recording throughput checks failed\n";
    return 1;
  }
  std::cout << "recording throughput checks passed\n";
  return 0;
}
