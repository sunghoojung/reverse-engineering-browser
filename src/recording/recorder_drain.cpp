#include <unistd.h>

#include <algorithm>
#include <cerrno>
#include <cstring>
#include <utility>

#include "fault_guard.hpp"
#include "reb/recorder.hpp"
#include "recorder_internal.hpp"

namespace reb::recording {
namespace {

using detail::Claimed;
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
      if (HasClaim(*stream)) {
        SealStream(*stream, stream->faulted.load() ? StreamState::kLost : StreamState::kDiskFull);
        moved = true;
      }
      continue;
    }
    moved |= DrainStream(*stream, check_liveness);
  }
  return moved;
}

bool Recorder::HasSpaceFor(const std::uint64_t bytes) {
  // Asked of the volume for every batch of at most 8 MiB, not once: another
  // process writing to the same volume takes space the recorder counted on, and
  // the reserve is what the final manifest is written into.
  return FreeBytes() >= options_.disk_reserve_bytes + bytes;
}

bool Recorder::StoreOneWord(Stream& stream, const std::uint64_t word) {
  const std::lock_guard<std::mutex> store_lock(store_mutex_);
  return !disk_full_.load(std::memory_order_acquire) && HasSpaceFor(8) &&
         stream.writer->Append(&word, 1) == 0;
}

bool Recorder::HasClaim(Stream& stream) {
  if (stream.claimed_seen.load(std::memory_order_acquire)) {
    return true;
  }
  std::uint32_t process_id = 0;
  const bool read = Touch(stream, [&] {
    const RingHeader& header = stream.view.header();
    process_id = header.process_id.load(std::memory_order_acquire);
    if (Claimed(process_id)) {
      stream.NoteClaim(header, process_id);
    }
  });
  return read && Claimed(process_id);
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
    // Only the copy out of the ring runs under the fault guard (see fault_guard.hpp
    // for the rule): a page can shorten its ring file at any moment, the guard
    // then jumps out without running a destructor, and a lock, a hash or a file
    // write that was running there would stay held or half done for good.
    // The words are hashed and written, under `store_mutex_`, from the copy.
    if (staging_.empty()) {
      staging_.resize(static_cast<std::size_t>(kBatchWords));
    }
    if (options_.before_read) {
      options_.before_read(stream.number);
    }
    const std::uint64_t* const source = reinterpret_cast<const std::uint64_t*>(run.begin);
    std::uint64_t* const target = staging_.data();
    if (!Touch(stream, [source, target, count] {
          std::memcpy(target, source, static_cast<std::size_t>(count) * 8U);
        })) {
      // The ring was shortened while its words were read. The words before the
      // cut that were written count; the chunk's digest is read from the file.
      stream.stored = stream.writer->words();
      stream.live_words.store(stream.stored, std::memory_order_relaxed);
      PublishChunks(stream);
      SealStream(stream, StreamState::kLost);
      return false;
    }
    int error = 0;
    {
      const std::lock_guard<std::mutex> store_lock(store_mutex_);
      // A full disk was found since the check above; the space the manifest
      // writer is about to free is not for words.
      error = disk_full_.load(std::memory_order_acquire)
                  ? ENOSPC
                  : stream.writer->Append(staging_.data(), count);
    }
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
    const std::uint64_t stored = stream.stored;
    if (!Touch(stream, [&] { consumer.Advance(stored); })) {
      SealStream(stream, StreamState::kLost);
      return false;
    }
  }
  return true;
}

bool Recorder::DrainStream(Stream& stream, const bool check_liveness) {
  if (stream.faulted.load(std::memory_order_acquire)) {
    // Another thread found the ring shortened (the reason is recorded). This
    // thread owns the stream's files, so it seals the stream.
    SealStream(stream, StreamState::kLost);
    return true;
  }
  const RingConsumer consumer(stream.view);
  std::uint32_t pid = 0;
  RingObservation seen;
  if (!Touch(stream, [&] {
        const RingHeader& header = stream.view.header();
        pid = header.process_id.load(std::memory_order_acquire);
        if (Claimed(pid)) {
          stream.NoteClaim(header, pid);
        }
        if (stream.claimed_seen.load(std::memory_order_relaxed)) {
          seen = consumer.Observe();
        }
      })) {
    SealStream(stream, StreamState::kLost);
    return true;
  }
  if (!stream.claimed_seen.load(std::memory_order_acquire)) {
    return false;  // free: no thread has claimed this ring
  }
  const std::string name = "stream " + std::to_string(stream.number);
  // The counters are the page's to write, so none of them is believed beyond
  // what a producer can have done. A producer has finished no fewer words than
  // the recorder stored, but for the one in progress of a process that died, and
  // no more than a ring holds beyond what was freed. Anything else is a page
  // writing into its own ring, and nothing it says about the stream is trusted.
  const bool behind = stream.stored > seen.finished && stream.stored - seen.finished > 1;
  const bool ahead =
      seen.finished > stream.stored && seen.finished - stream.stored > stream.view.capacity();
  if (behind || ahead) {
    AddReason(name + ": its ring says " + std::to_string(seen.finished) + " words are finished" +
              " while " + std::to_string(stream.stored) + " are stored and the ring holds " +
              std::to_string(stream.view.capacity()) + ", so its counters are not believed");
    SealStream(stream, StreamState::kLost);
    return true;
  }
  bool moved = false;
  if (seen.finished > stream.stored) {
    if (!StoreWords(stream, seen.finished)) {
      return true;
    }
    moved = true;
  }
  if (!Claimed(pid)) {
    // The ring was claimed and now says nobody did: a page removing its own
    // stream. What it had finished is stored; the stream is not a whole one.
    AddReason(name + " (process " + std::to_string(stream.seen_process_id.load()) +
              "): its ring was claimed and later said nobody owns it, so the stream is not "
              "believed to be whole");
    SealStream(stream, StreamState::kLost);
    return true;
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
  // Whether the process is gone is asked of the id the recorder saw at the
  // claim: the header is the page's to write.
  if (!check_liveness || !detail::ProcessGone(stream.seen_process_id.load())) {
    return moved;
  }
  // The process is gone and stores nothing more. The word in progress is part
  // of the stream: that is what makes a killed thread lose nothing it stored.
  RingObservation last;
  if (!Touch(stream, [&] { last = consumer.Observe(); })) {
    SealStream(stream, StreamState::kLost);
    return true;
  }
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
  std::uint64_t pending = 0;
  if (!Touch(stream, [&] { pending = consumer.InProgressWord(last.finished); })) {
    SealStream(stream, StreamState::kLost);
    return true;
  }
  if (stream.stored == last.finished) {
    if (!StoreOneWord(stream, pending)) {
      StopForDiskFull("the recorder stopped: the last word of a stream could not be stored");
      return true;
    }
    stream.stored = stream.writer->words();
    stream.live_words.store(stream.stored, std::memory_order_relaxed);
    words_stored_.fetch_add(1, std::memory_order_relaxed);
    PublishChunks(stream);
  }
  if (last.finished == 0) {
    AddReason(name + " (process " + std::to_string(stream.seen_process_id.load()) +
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
  StreamRecord record;
  record.stream = stream.number;
  record.process_id = stream.seen_process_id.load(std::memory_order_acquire);
  record.thread_id = stream.seen_thread_id.load(std::memory_order_acquire);
  record.thread_kind = stream.seen_thread_kind.load(std::memory_order_acquire);
  record.words = stream.stored;
  // The one ring field kept in the record, read where a shortened ring cannot
  // end the recorder. A faulted ring is not read again.
  std::uint64_t discarded = 0;
  if (!Touch(stream,
             [&] { discarded = stream.view.header().discarded.load(std::memory_order_acquire); })) {
    state = StreamState::kLost;
  }
  record.state = state;
  record.discarded_words = discarded;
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
  if (state == StreamState::kGaveUp) {
    AddReason(name + " gave up waiting for room, so what its thread did afterwards is missing");
  } else if (state == StreamState::kDiskFull) {
    AddReason(name + " stopped at word " + std::to_string(record.words) +
              " because the disk filled");
  }
}

}  // namespace reb::recording
