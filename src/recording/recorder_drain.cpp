#include <unistd.h>

#include <algorithm>
#include <cerrno>
#include <cstring>
#include <utility>

#include "reb/recorder.hpp"
#include "recorder_internal.hpp"

namespace reb::recording {
namespace {

using detail::Stream;

// Words stored in one write. A ring wraps at most once inside a batch.
constexpr std::uint64_t kBatchWords = std::uint64_t{1} << 20;

}  // namespace

void Recorder::DrainLoop() {
  std::uint64_t sleep_us = 0;
  std::uint64_t last_liveness_ns = 0;
  while (!stop_drain_.load(std::memory_order_acquire)) {
    const std::uint64_t now = RingClockNs();
    // Whether a producer's process is gone is asked once per heartbeat, which
    // costs a system call for each stream.
    const bool check_liveness =
        now - last_liveness_ns >= std::uint64_t{options_.heartbeat_ms} * 1'000'000U;
    if (check_liveness) {
      last_liveness_ns = now;
    }
    if (DrainPass(check_liveness)) {
      sleep_us = 0;
      continue;
    }
    // Nothing waits: back off, but never so far that a ring would fill first.
    sleep_us =
        sleep_us == 0 ? 50 : std::min<std::uint64_t>(sleep_us * 2, options_.idle_sleep_max_us);
    usleep(static_cast<useconds_t>(sleep_us));
  }
}

bool Recorder::DrainPass(const bool check_liveness) {
  bool moved = false;
  const bool stop = disk_full_.load(std::memory_order_acquire);
  for (const std::shared_ptr<Stream>& stream : Streams()) {
    if (stream->sealed.load(std::memory_order_acquire) || !stream->view.attached()) {
      continue;
    }
    if (stop) {
      if (stream->view.header().process_id.load(std::memory_order_acquire) != 0) {
        SealStream(*stream, StreamState::kDiskFull);
        moved = true;
      }
      continue;
    }
    moved |= DrainStream(*stream, check_liveness);
  }
  return moved;
}

bool Recorder::HasSpaceFor(const std::uint64_t bytes) {
  if (space_budget_ >= bytes) {
    space_budget_ -= bytes;
    return true;
  }
  const std::uint64_t free = FreeBytes();
  if (free < options_.disk_reserve_bytes + bytes) {
    space_budget_ = 0;
    return false;
  }
  space_budget_ = free - options_.disk_reserve_bytes - bytes;
  return true;
}

void Recorder::PublishChunks(Stream& stream) {
  if (stream.live_chunks.size() < stream.writer->done_count()) {
    const std::lock_guard<std::mutex> lock(stream.mutex);
    while (stream.live_chunks.size() < stream.writer->done_count()) {
      stream.live_chunks.push_back(stream.writer->done_chunk(stream.live_chunks.size()));
    }
    manifest_dirty_.store(true, std::memory_order_relaxed);
  }
  std::vector<std::shared_ptr<detail::SyncFile>> files = stream.writer->TakeSyncFiles();
  if (!files.empty()) {
    const std::lock_guard<std::mutex> lock(sync_mutex_);
    for (auto& file : files) {
      sync_files_.push_back(std::move(file));
    }
  }
}

// Stores the words from `stream.stored` up to `to` from the ring. False when
// storing stopped, for want of space or for a file error; the cause is then
// recorded.
bool Recorder::StoreWords(Stream& stream, const std::uint64_t to) {
  const RingConsumer consumer(stream.view);
  while (stream.stored < to) {
    const RingWords run = stream.view.Run(stream.stored, std::min(to - stream.stored, kBatchWords));
    const auto count = static_cast<std::uint64_t>(run.end - run.begin);
    if (!HasSpaceFor(count * 8U)) {
      StopForDiskFull(
          "the recorder stopped: storing more would leave less than the disk reserve of " +
          std::to_string(options_.disk_reserve_bytes) + " bytes free");
      return false;
    }
    const int error =
        stream.writer->Append(reinterpret_cast<const std::uint64_t*>(run.begin), count);
    stream.stored = stream.writer->words();
    stream.live_words.store(stream.stored, std::memory_order_relaxed);
    words_stored_.fetch_add(count, std::memory_order_relaxed);
    PublishChunks(stream);
    if (error != 0) {
      if (error == ENOSPC || error == EDQUOT || error == EFBIG) {
        StopForDiskFull(std::string("the recorder stopped: the disk is full (") +
                        std::strerror(error) + ")");
      } else {
        AddReason("stream " + std::to_string(stream.number) +
                  " could not be stored: " + std::strerror(error));
        SealStream(stream, StreamState::kLost);
      }
      return false;
    }
    consumer.Advance(stream.stored);
  }
  return true;
}

bool Recorder::DrainStream(Stream& stream, const bool check_liveness) {
  RingHeader& header = stream.view.header();
  const std::uint32_t pid = header.process_id.load(std::memory_order_acquire);
  if (pid == 0) {
    return false;  // free: no thread has claimed this ring
  }
  const RingConsumer consumer(stream.view);
  const RingObservation seen = consumer.Observe();
  bool moved = false;
  if (seen.finished > stream.stored) {
    if (!StoreWords(stream, seen.finished)) {
      return true;
    }
    moved = true;
  }
  if (seen.producer_state == kProducerEnded || seen.producer_state == kProducerGaveUp) {
    // The final count was stored before the state, so every word is stored now.
    if (stream.stored >= seen.finished) {
      SealStream(stream, seen.producer_state == kProducerEnded ? StreamState::kEnded
                                                               : StreamState::kGaveUp);
      return true;
    }
    return moved;
  }
  if (!check_liveness || !detail::ProcessGone(pid)) {
    return moved;
  }
  // The process is gone and stores nothing more. The word in progress is part
  // of the stream: that is what makes a killed thread lose nothing it stored.
  const RingObservation last = consumer.Observe();
  if (last.finished > stream.stored && !StoreWords(stream, last.finished)) {
    return true;
  }
  if (last.producer_state == kProducerEnded || last.producer_state == kProducerGaveUp) {
    SealStream(stream,
               last.producer_state == kProducerEnded ? StreamState::kEnded : StreamState::kGaveUp);
    return true;
  }
  // Whatever the slot holds is stored, without a look at the records: only a
  // reader can tell whether it is a word of the stream or the 1 V8 prepares in
  // every slot before the real word. A producer killed before its first word
  // leaves the stream that 0, which holds nothing.
  const std::uint64_t pending = consumer.InProgressWord(last.finished);
  if (stream.stored == last.finished) {
    if (!HasSpaceFor(8) || stream.writer->Append(&pending, 1) != 0) {
      StopForDiskFull("the recorder stopped: the last word of a stream could not be stored");
      return true;
    }
    stream.stored = stream.writer->words();
    stream.live_words.store(stream.stored, std::memory_order_relaxed);
    words_stored_.fetch_add(1, std::memory_order_relaxed);
    PublishChunks(stream);
  }
  if (last.finished == 0) {
    AddReason("stream " + std::to_string(stream.number) + " (process " + std::to_string(pid) +
              "): its thread died before it finished a word, so the stream has no first record");
  }
  SealStream(stream, StreamState::kProducerGone);
  return true;
}

void Recorder::SealStream(Stream& stream, StreamState state) {
  int error = stream.writer != nullptr ? stream.writer->Finish() : 0;
  if (error != 0) {
    AddReason("stream " + std::to_string(stream.number) + ": its last chunk could not be closed (" +
              std::strerror(error) + ")");
    if (state != StreamState::kDiskFull) {
      state = StreamState::kLost;
    }
  }
  RingHeader& header = stream.view.header();
  StreamRecord record;
  record.stream = stream.number;
  record.process_id = header.process_id.load(std::memory_order_acquire);
  record.thread_id = header.thread_id.load(std::memory_order_acquire);
  record.thread_kind = header.thread_kind.load(std::memory_order_acquire);
  record.state = state;
  record.words = stream.stored;
  record.discarded_words = header.discarded.load(std::memory_order_acquire);
  if (stream.writer != nullptr) {
    record.chunks = stream.writer->Chunks(false);
  }
  {
    const std::lock_guard<std::mutex> lock(stream.mutex);
    stream.final_record = record;
    stream.live_chunks = record.chunks;
  }
  stream.live_words.store(stream.stored, std::memory_order_relaxed);
  stream.sealed.store(true, std::memory_order_release);
  streams_sealed_.fetch_add(1, std::memory_order_relaxed);
  manifest_dirty_.store(true, std::memory_order_relaxed);
  const std::string name = "stream " + std::to_string(stream.number) + " (process " +
                           std::to_string(record.process_id) + ", thread " +
                           std::to_string(record.thread_id) + ")";
  const std::uint32_t unserved = header.unserved_threads.load(std::memory_order_acquire);
  if (unserved != 0) {
    AddReason("process " + std::to_string(record.process_id) + ": " + std::to_string(unserved) +
              " thread" + (unserved == 1 ? " found" : "s found") + " no free ring, so " +
              (unserved == 1 ? "it has" : "they have") + " no stream");
  }
  if (state == StreamState::kGaveUp) {
    AddReason(name + " gave up waiting for room, so what its thread did afterwards is missing");
  } else if (state == StreamState::kDiskFull) {
    AddReason(name + " stopped at word " + std::to_string(record.words) +
              " because the disk filled");
  }
}

}  // namespace reb::recording
