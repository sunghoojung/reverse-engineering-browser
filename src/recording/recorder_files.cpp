#include <dirent.h>
#include <fcntl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <unistd.h>

#include <algorithm>
#include <cerrno>
#include <csignal>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <iterator>
#include <string>
#include <utility>

#if defined(__APPLE__)
#include <libproc.h>
#endif

#include "recorder_internal.hpp"

namespace reb::recording::detail {
namespace {

// A failure of either is found when the chunk is read back and judged, so
// neither needs an answer here. GCC rejects a cast to void for a result marked
// warn_unused_result, so the result is returned and the caller drops it.
bool BestEffortTruncate(const int descriptor, const off_t size) {
  return ftruncate(descriptor, size) == 0;
}
bool BestEffortWriteAt(const int descriptor,
                       const void* const data,
                       const std::size_t size,
                       const off_t offset) {
  return pwrite(descriptor, data, size, offset) == static_cast<ssize_t>(size);
}

constexpr std::size_t kReadBufferBytes = 1 << 20;

bool WriteAll(const int descriptor, const void* data, std::size_t size, int& error) {
  const auto* bytes = static_cast<const std::uint8_t*>(data);
  while (size > 0) {
    const ssize_t written = write(descriptor, bytes, size);
    if (written < 0) {
      if (errno == EINTR) {
        continue;
      }
      error = errno;
      return false;
    }
    bytes += written;
    size -= static_cast<std::size_t>(written);
  }
  return true;
}

// Reads `count` bytes at `offset`, feeding each piece to `consume`.
template <typename Consume>
bool ReadRange(const int descriptor, std::uint64_t offset, std::uint64_t count, Consume consume) {
  std::vector<std::uint8_t> buffer(kReadBufferBytes);
  while (count > 0) {
    const std::size_t want =
        static_cast<std::size_t>(std::min<std::uint64_t>(count, buffer.size()));
    const ssize_t got = pread(descriptor, buffer.data(), want, static_cast<off_t>(offset));
    if (got < 0 && errno == EINTR) {
      continue;
    }
    if (got <= 0) {
      return false;
    }
    consume(buffer.data(), static_cast<std::size_t>(got));
    offset += static_cast<std::uint64_t>(got);
    count -= static_cast<std::uint64_t>(got);
  }
  return true;
}

ChunkHeader MakeChunkHeader(const std::uint64_t stream,
                            const std::uint64_t chunk,
                            const std::uint64_t first_word,
                            const std::uint64_t words) {
  ChunkHeader header{};
  std::memcpy(header.magic, kChunkMagic, sizeof(kChunkMagic));
  header.version = kChunkVersion;
  header.codec = kChunkCodecPlain;
  header.stream = stream;
  header.chunk = chunk;
  header.first_word = first_word;
  header.words = words;
  return header;
}

}  // namespace

SyncFile::~SyncFile() {
  if (descriptor >= 0) {
    close(descriptor);
  }
}

int FullSync(const int descriptor, const bool full) noexcept {
#if defined(__APPLE__)
  if (full && fcntl(descriptor, F_FULLFSYNC) == 0) {
    return 0;
  }
  // Some volumes cannot flush the drive's cache; fsync is the most they offer.
#else
  static_cast<void>(full);
#endif
  return fsync(descriptor) == 0 ? 0 : errno;
}

int Preallocate(const int descriptor, const std::uint64_t bytes) noexcept {
#if defined(__APPLE__)
  fstore_t request{};
  request.fst_flags = F_ALLOCATEALL;
  request.fst_posmode = F_PEOFPOSMODE;
  request.fst_offset = 0;
  request.fst_length = static_cast<off_t>(bytes);
  if (fcntl(descriptor, F_PREALLOCATE, &request) != 0) {
    return errno;
  }
  return ftruncate(descriptor, static_cast<off_t>(bytes)) == 0 ? 0 : errno;
#else
  const int error = posix_fallocate(descriptor, 0, static_cast<off_t>(bytes));
  return error;
#endif
}

bool ProcessGone(const std::uint32_t pid) noexcept {
  if (pid == 0) {
    return false;
  }
  if (kill(static_cast<pid_t>(pid), 0) != 0) {
    return errno == ESRCH;
  }
  // A process that exited and was not yet reaped still answers kill, but it
  // stores nothing more.
#if defined(__APPLE__)
  proc_bsdshortinfo info{};
  const int size = proc_pidinfo(static_cast<int>(pid), PROC_PIDT_SHORTBSDINFO, 0, &info,
                                static_cast<int>(sizeof(info)));
  constexpr std::uint32_t kZombieStatus = 5;  // SZOMB in <sys/proc.h>
  return size == static_cast<int>(sizeof(info)) && info.pbsi_status == kZombieStatus;
#elif defined(__linux__)
  std::ifstream stat("/proc/" + std::to_string(pid) + "/stat");
  std::string line;
  if (!std::getline(stat, line)) {
    return false;
  }
  const std::size_t close_paren = line.rfind(')');
  return close_paren != std::string::npos && close_paren + 2 < line.size() &&
         (line[close_paren + 2] == 'Z' || line[close_paren + 2] == 'X');
#else
  return false;
#endif
}

std::uint64_t FreeBytesOf(const std::string& path) {
  struct statvfs volume {};
  if (statvfs(path.c_str(), &volume) != 0) {
    return 0;
  }
  return static_cast<std::uint64_t>(volume.f_bavail) * static_cast<std::uint64_t>(volume.f_frsize);
}

Stream::~Stream() {
  Unmap();
}

void Stream::Unmap() {
  if (map != nullptr) {
    munmap(map, map_bytes);
    map = nullptr;
  }
}

void Stream::KeepHeaderOnly() {
  const auto page = static_cast<std::size_t>(sysconf(_SC_PAGESIZE));
  const std::size_t keep = (kRingHeaderBytes + page - 1) / page * page;
  if (map != nullptr && map_bytes > keep) {
    munmap(static_cast<char*>(map) + keep, map_bytes - keep);
    // What stays is the one page; the rest of the range is not mapped any more.
    map_bytes = keep;
  }
}

ChunkWriter::ChunkWriter(std::string directory, const std::uint64_t stream)
    : directory_(std::move(directory)), stream_(stream) {}

ChunkWriter::~ChunkWriter() {
  if (descriptor_ >= 0) {
    close(descriptor_);
  }
}

int ChunkWriter::OpenChunk() {
  const std::string path = ChunkPath(directory_, stream_, chunk_number_);
  const int descriptor = open(path.c_str(), O_CREAT | O_EXCL | O_RDWR | O_CLOEXEC, 0600);
  if (descriptor < 0) {
    return errno;
  }
  const ChunkHeader header = MakeChunkHeader(stream_, chunk_number_, words_, 0);
  int error = 0;
  if (!WriteAll(descriptor, &header, sizeof(header), error)) {
    close(descriptor);
    unlink(path.c_str());
    return error;
  }
  const int duplicate = dup(descriptor);
  if (duplicate < 0) {
    error = errno;
    close(descriptor);
    unlink(path.c_str());
    return error;
  }
  descriptor_ = descriptor;
  chunk_words_ = 0;
  digest_ = reb::artifact_detail::Sha256();
  sync_file_ = std::make_shared<SyncFile>(duplicate, path);
  new_sync_files_.push_back(sync_file_);
  return 0;
}

int ChunkWriter::CloseChunk() {
  int error = 0;
  ChunkHeader header = MakeChunkHeader(stream_, chunk_number_, words_ - chunk_words_, chunk_words_);
  if (pwrite(descriptor_, &header, sizeof(header), 0) != static_cast<ssize_t>(sizeof(header))) {
    error = errno;
  }
  ChunkRecord record;
  record.words = chunk_words_;
  record.sha256 = HexDigest(digest_.Final());
  done_.push_back(std::move(record));
  sync_file_->dirty.store(true, std::memory_order_release);
  sync_file_->finished.store(true, std::memory_order_release);
  sync_file_.reset();
  close(descriptor_);
  descriptor_ = -1;
  ++chunk_number_;
  chunk_words_ = 0;
  return error;
}

int ChunkWriter::Append(const std::uint64_t* words, std::uint64_t count) {
  while (count > 0) {
    if (descriptor_ < 0) {
      const int error = OpenChunk();
      if (error != 0) {
        return error;
      }
    }
    const std::uint64_t take = std::min(count, kChunkWords - chunk_words_);
    const auto* bytes = reinterpret_cast<const std::uint8_t*>(words);
    std::uint64_t remaining = take * 8U;
    std::uint64_t done = 0;
    while (remaining > 0) {
      const ssize_t written = write(descriptor_, bytes + done, static_cast<std::size_t>(remaining));
      if (written < 0) {
        if (errno == EINTR) {
          continue;
        }
        const int error = errno;
        // Keep whole words only, and hash what the file really holds.
        const std::uint64_t whole = done / 8U;
        words_ += whole;
        chunk_words_ += whole;
        dirty_digest_ = true;
        return error;
      }
      done += static_cast<std::uint64_t>(written);
      remaining -= static_cast<std::uint64_t>(written);
    }
    // Reading the words again can fault when a page truncated the ring file under
    // the mapping. The fault ends the call at once (fault_guard.hpp); the digest
    // is then not trusted and the chunk is hashed from the file when it closes.
    const bool trusted_before = !dirty_digest_;
    dirty_digest_ = true;
    digest_.Update(bytes, static_cast<std::size_t>(take * 8U));
    dirty_digest_ = !trusted_before;
    sync_file_->dirty.store(true, std::memory_order_relaxed);
    words_ += take;
    chunk_words_ += take;
    words += take;
    count -= take;
    if (chunk_words_ == kChunkWords) {
      const int error = CloseChunk();
      if (error != 0) {
        return error;
      }
    }
  }
  return 0;
}

int ChunkWriter::Finish() {
  if (descriptor_ < 0) {
    return 0;
  }
  const off_t exact = static_cast<off_t>(kChunkHeaderBytes + chunk_words_ * 8U);
  static_cast<void>(BestEffortTruncate(descriptor_, exact));
  if (dirty_digest_) {
    digest_ = reb::artifact_detail::Sha256();
    ReadRange(
        descriptor_, kChunkHeaderBytes, chunk_words_ * 8U,
        [this](const std::uint8_t* data, const std::size_t size) { digest_.Update(data, size); });
    dirty_digest_ = false;
  }
  return CloseChunk();
}

std::vector<std::shared_ptr<SyncFile>> ChunkWriter::TakeSyncFiles() {
  return std::exchange(new_sync_files_, {});
}

std::vector<ChunkRecord> ChunkWriter::Chunks(const bool include_open) const {
  std::vector<ChunkRecord> chunks = done_;
  if (include_open && descriptor_ >= 0) {
    ChunkRecord open_chunk;
    open_chunk.words = chunk_words_;
    chunks.push_back(std::move(open_chunk));
  }
  return chunks;
}

std::uint64_t ChunkWriter::Resume(std::string& damage, const std::vector<ChunkRecord>& listed) {
  const std::string stream_directory = StreamDirectoryPath(directory_, stream_);
  std::vector<std::uint64_t> numbers;
  if (DIR* directory = opendir(stream_directory.c_str())) {
    while (const dirent* entry = readdir(directory)) {
      const std::string name = entry->d_name;
      if (name.size() > 5 && name.ends_with(".rebr") &&
          std::all_of(name.begin(), name.end() - 5,
                      [](const char c) { return c >= '0' && c <= '9'; })) {
        numbers.push_back(std::stoull(name.substr(0, name.size() - 5)));
      }
    }
    closedir(directory);
  }
  std::sort(numbers.begin(), numbers.end());
  for (std::size_t index = 0; index < numbers.size(); ++index) {
    const bool last = index + 1 == numbers.size();
    if (numbers[index] != index) {
      damage = "chunk " + std::to_string(index) + " is missing";
      return words_;
    }
    const std::string path = ChunkPath(directory_, stream_, index);
    const int descriptor = open(path.c_str(), O_RDWR | O_CLOEXEC);
    ChunkHeader header{};
    struct stat info {};
    // A recorder killed between making a chunk file and writing its header
    // leaves a file that holds no word. Every word it was made for is still in
    // the ring, because the ring counts a word as stored only after the write,
    // so the file goes and the chunk is made again.
    if (last && descriptor >= 0 && fstat(descriptor, &info) == 0 &&
        info.st_size < static_cast<off_t>(kChunkHeaderBytes) && unlink(path.c_str()) == 0) {
      close(descriptor);
      break;
    }
    if (descriptor < 0 || fstat(descriptor, &info) != 0 ||
        pread(descriptor, &header, sizeof(header), 0) != static_cast<ssize_t>(sizeof(header)) ||
        std::memcmp(header.magic, kChunkMagic, sizeof(kChunkMagic)) != 0 ||
        header.version != kChunkVersion || header.stream != stream_ || header.chunk != index ||
        header.first_word != words_) {
      damage = "chunk " + std::to_string(index) + " has a damaged header";
      if (descriptor >= 0) {
        close(descriptor);
      }
      return words_;
    }
    const std::uint64_t size = static_cast<std::uint64_t>(info.st_size);
    const std::uint64_t in_file = size < kChunkHeaderBytes ? 0 : (size - kChunkHeaderBytes) / 8U;
    if (in_file > kChunkWords || (!last && in_file != kChunkWords)) {
      damage = "chunk " + std::to_string(index) + " holds " + std::to_string(in_file) +
               " words where " + std::to_string(kChunkWords) + " belong";
      close(descriptor);
      words_ += std::min(in_file, kChunkWords);
      return words_;
    }
    // A full chunk the earlier recorder's manifest lists with its digest was
    // sealed and hashed when it was written. That digest stays the reference,
    // and is never replaced by one taken from what the drive holds now: hashing
    // the file would make the damage of the time no recorder ran the new
    // reference, and the verifier would call it whole. Keeping the old digest
    // leaves the damage for the verifier to find, and a restart does not read
    // tens of GB back while producers wait.
    const bool full = in_file == kChunkWords || !last;
    const bool was_listed = full && index < listed.size() && !listed[index].sha256.empty();
    if (was_listed && listed[index].words != in_file) {
      damage = "chunk " + std::to_string(index) + " holds " + std::to_string(in_file) +
               " words and the manifest sealed it with " + std::to_string(listed[index].words);
      close(descriptor);
      return words_;
    }
    const bool trusted = was_listed;
    reb::artifact_detail::Sha256 digest;
    if (!trusted && !ReadRange(descriptor, kChunkHeaderBytes, in_file * 8U,
                               [&digest](const std::uint8_t* data, const std::size_t bytes) {
                                 digest.Update(data, bytes);
                               })) {
      damage = "chunk " + std::to_string(index) + " cannot be read";
      close(descriptor);
      return words_;
    }
    if (full) {
      ChunkRecord record;
      record.words = in_file;
      record.sha256 = trusted ? listed[index].sha256 : HexDigest(digest.Final());
      done_.push_back(std::move(record));
      if (header.words != in_file) {
        const ChunkHeader finished = MakeChunkHeader(stream_, index, words_, in_file);
        static_cast<void>(BestEffortWriteAt(descriptor, &finished, sizeof(finished), 0));
      }
      close(descriptor);
      words_ += in_file;
      chunk_number_ = index + 1;
      continue;
    }
    // The chunk an earlier recorder was still writing. A torn word at its end
    // was never counted as stored, so it goes.
    static_cast<void>(
        BestEffortTruncate(descriptor, static_cast<off_t>(kChunkHeaderBytes + in_file * 8U)));
    // Appends continue at the end, and the header says the chunk is being
    // written again.
    static_cast<void>(lseek(descriptor, 0, SEEK_END));
    if (header.words != 0) {
      const ChunkHeader reopened = MakeChunkHeader(stream_, index, words_, 0);
      static_cast<void>(BestEffortWriteAt(descriptor, &reopened, sizeof(reopened), 0));
    }
    descriptor_ = descriptor;
    chunk_number_ = index;
    chunk_words_ = in_file;
    digest_ = digest;
    const int duplicate = dup(descriptor);
    if (duplicate >= 0) {
      sync_file_ = std::make_shared<SyncFile>(duplicate, path);
      new_sync_files_.push_back(sync_file_);
    }
    words_ += in_file;
  }
  return words_;
}

}  // namespace reb::recording::detail
