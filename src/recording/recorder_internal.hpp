#ifndef REB_RECORDING_RECORDER_INTERNAL_HPP_
#define REB_RECORDING_RECORDER_INTERNAL_HPP_

// Types the recorder's sources share: the open chunk of a stream, the files the
// commit thread syncs, and one stream's state. Not part of the public interface.

#include <sys/types.h>

#include <atomic>
#include <cstdint>
#include <memory>
#include <mutex>
#include <string>
#include <vector>

#include "../evidence/artifact_sha256.hpp"
#include "components/reverse_engineering_browser/common/native_recording_ring.h"
#include "reb/recorder.hpp"
#include "reb/recording_format.hpp"

namespace reb::recording::detail {

// A file the commit thread syncs. The drain thread opens and closes its own
// descriptor and hands this one over, so a sync that takes milliseconds never
// holds up a chunk rotation.
struct SyncFile final {
  explicit SyncFile(const int descriptor_in) : descriptor(descriptor_in) {}
  SyncFile(const SyncFile&) = delete;
  SyncFile& operator=(const SyncFile&) = delete;
  ~SyncFile();
  int descriptor;
  std::atomic<bool> dirty{true};
  std::atomic<bool> finished{false};
};

// Flushes a file to the drive: F_FULLFSYNC on macOS, which fsync does not do,
// and fsync elsewhere. Returns an errno value or 0.
[[nodiscard]] int FullSync(int descriptor, bool full) noexcept;
// Reserves `bytes` for a file so that storing into it later cannot fail for
// want of space. Returns an errno value or 0.
[[nodiscard]] int Preallocate(int descriptor, std::uint64_t bytes) noexcept;
// Whether the process behind `pid` has exited, a zombie included.
[[nodiscard]] bool ProcessGone(std::uint32_t pid) noexcept;
[[nodiscard]] std::uint64_t FreeBytesOf(const std::string& path);

// The chunk files of one stream, written in order. One thread uses it.
class ChunkWriter final {
 public:
  ChunkWriter(std::string directory, std::uint64_t stream);
  ChunkWriter(const ChunkWriter&) = delete;
  ChunkWriter& operator=(const ChunkWriter&) = delete;
  ~ChunkWriter();

  // Takes up what an earlier recorder left: finds the stream's chunk files,
  // checks they are contiguous and rebuilds the digest of the open one.
  // `damage` says why the stream is not whole up to the words it returns.
  // `sealed_before` is what the earlier recorder's manifest listed for the
  // stream. A full chunk it lists with a digest keeps that digest and is not
  // read back, so a restart costs the open chunk and the chunks sealed after
  // that manifest, not the whole recording. A chunk it does not list, or lists
  // with another size, is read and hashed.
  [[nodiscard]] std::uint64_t Resume(std::string& damage,
                                     const std::vector<ChunkRecord>& sealed_before = {});

  // Appends words. 0 or an errno value; words before the failure are stored.
  [[nodiscard]] int Append(const std::uint64_t* words, std::uint64_t count);
  // Closes the open chunk, writing its word count into its header.
  [[nodiscard]] int Finish();

  // Handles the commit thread syncs, one per chunk file opened since the last call.
  std::vector<std::shared_ptr<SyncFile>> TakeSyncFiles();

  [[nodiscard]] std::uint64_t words() const noexcept { return words_; }
  // Chunks complete so far, and the open one when `include_open`.
  [[nodiscard]] std::vector<ChunkRecord> Chunks(bool include_open) const;
  [[nodiscard]] std::size_t done_count() const noexcept { return done_.size(); }
  [[nodiscard]] const ChunkRecord& done_chunk(const std::size_t index) const {
    return done_[index];
  }

 private:
  [[nodiscard]] int OpenChunk();
  [[nodiscard]] int CloseChunk();

  std::string directory_;
  std::uint64_t stream_;
  std::uint64_t words_ = 0;
  std::vector<ChunkRecord> done_;
  // The open chunk.
  int descriptor_ = -1;
  std::uint64_t chunk_number_ = 0;
  std::uint64_t chunk_words_ = 0;
  reb::artifact_detail::Sha256 digest_;
  // A write failed part way, so the digest may not match the file.
  bool dirty_digest_ = false;
  std::shared_ptr<SyncFile> sync_file_;
  std::vector<std::shared_ptr<SyncFile>> new_sync_files_;
};

// One ring and what the recorder has done with it.
struct Stream final {
  Stream() = default;
  Stream(const Stream&) = delete;
  Stream& operator=(const Stream&) = delete;
  ~Stream();

  void Unmap();

  std::uint64_t number = 0;
  std::uint64_t owner = 0;
  RingRole role = RingRole::kWorker;
  std::string ring_path;
  void* map = nullptr;
  std::size_t map_bytes = 0;
  RingView view;

  // Drain thread only.
  std::unique_ptr<ChunkWriter> writer;
  std::uint64_t stored = 0;
  std::uint64_t last_progress_ns = 0;
  bool claimed_seen = false;

  // What the commit thread reads for the manifest. The drain thread updates
  // them; `final_record` is complete once `sealed` is set.
  std::mutex mutex;  // guards final_record and live_chunks
  StreamRecord final_record;
  std::vector<ChunkRecord> live_chunks;  // complete chunks only
  std::atomic<std::uint64_t> live_words{0};
  std::atomic<bool> sealed{false};
  // Set once the manifest that lists the sealed stream is on the drive.
  std::atomic<bool> retired{false};
};

}  // namespace reb::recording::detail

#endif  // REB_RECORDING_RECORDER_INTERNAL_HPP_
