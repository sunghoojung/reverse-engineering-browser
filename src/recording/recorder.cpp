#include "reb/recorder.hpp"

#include <dirent.h>
#include <fcntl.h>
#include <sys/file.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

#include <algorithm>
#include <cerrno>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <iostream>
#include <iterator>
#include <sstream>
#include <utility>

#include "recorder_internal.hpp"

namespace reb::recording {
namespace {

using detail::ChunkWriter;
using detail::Stream;
using detail::SyncFile;

constexpr std::uint64_t kReserveFileBytes = 2 * 1024 * 1024;

bool MakeDirectory(const std::string& path, std::string& error) {
  if (mkdir(path.c_str(), 0700) == 0) {
    return true;
  }
  struct stat info {};
  if (errno == EEXIST && stat(path.c_str(), &info) == 0 && S_ISDIR(info.st_mode)) {
    // A folder someone else made, or an older one, is as private as the rest.
    if (info.st_uid == geteuid() && (info.st_mode & 0077) != 0) {
      static_cast<void>(chmod(path.c_str(), 0700));
    }
    return true;
  }
  error = "cannot create " + path + ": " + std::strerror(errno);
  return false;
}

std::string ReadWholeFile(const std::string& path, bool& found) {
  std::ifstream file(path, std::ios::binary);
  found = file.good();
  if (!found) {
    return {};
  }
  return {std::istreambuf_iterator<char>(file), std::istreambuf_iterator<char>()};
}

// `<number>.ring` -> number.
bool RingFileNumber(const std::string& name, std::uint64_t& number) {
  if (name.size() <= 5 || !name.ends_with(".ring")) {
    return false;
  }
  const std::string digits = name.substr(0, name.size() - 5);
  if (!std::all_of(digits.begin(), digits.end(),
                   [](const char c) { return c >= '0' && c <= '9'; }) ||
      digits.size() > 18) {
    return false;
  }
  number = std::stoull(digits);
  return true;
}

}  // namespace

Recorder::Recorder(RecorderOptions options) : options_(std::move(options)) {}

Recorder::~Recorder() {
  struct CloseLock final {
    int& descriptor;
    ~CloseLock() {
      if (descriptor >= 0) {
        close(descriptor);
        descriptor = -1;
      }
    }
  } close_lock{lock_descriptor_};
  stop_drain_.store(true);
  stop_sync_.store(true);
  stop_heartbeat_.store(true);
  wake_.notify_all();
  if (drain_thread_.joinable()) {
    drain_thread_.join();
  }
  if (sync_thread_.joinable()) {
    sync_thread_.join();
  }
  if (heartbeat_thread_.joinable()) {
    heartbeat_thread_.join();
  }
}

void Recorder::Log(const std::string& line) const {
  std::cerr << "Recorder: " << line << '\n';
}

void Recorder::AddReason(const std::string& reason) {
  const std::lock_guard<std::mutex> lock(mutex_);
  if (reasons_.insert(reason).second) {
    manifest_dirty_.store(true);
    Log(reason);
  }
}

std::uint64_t Recorder::FreeBytes() const {
  return detail::FreeBytesOf(options_.directory);
}

std::vector<std::shared_ptr<Stream>> Recorder::Streams() const {
  const std::lock_guard<std::mutex> lock(mutex_);
  return streams_;
}

bool Recorder::Start(std::string& error) {
  if (options_.main_ring_words < kMinRingWords || options_.worker_ring_words < kMinRingWords ||
      (options_.main_ring_words & (options_.main_ring_words - 1)) != 0 ||
      (options_.worker_ring_words & (options_.worker_ring_words - 1)) != 0) {
    error =
        "ring sizes must be powers of two of at least " + std::to_string(kMinRingWords) + " words";
    return false;
  }
  rings_directory_ = options_.directory + "/rings";
  if (!MakeDirectory(options_.directory, error) || !MakeDirectory(rings_directory_, error) ||
      !MakeDirectory(options_.directory + "/streams", error)) {
    return false;
  }
  // One recorder at a time over a recording. Two would drain the same rings.
  lock_descriptor_ = open((options_.directory + "/" + kRecorderLockName).c_str(),
                          O_CREAT | O_RDWR | O_CLOEXEC | O_NOFOLLOW, 0600);
  if (lock_descriptor_ < 0) {
    error = std::string("cannot open the recorder lock: ") + std::strerror(errno);
    return false;
  }
  if (flock(lock_descriptor_, LOCK_EX | LOCK_NB) != 0) {
    error = errno == EWOULDBLOCK
                ? "another recorder is storing into " + options_.directory
                : std::string("cannot lock the recorder lock: ") + std::strerror(errno);
    close(lock_descriptor_);
    lock_descriptor_ = -1;
    return false;
  }
  // Space that the final manifest can always be written into, even on a full
  // volume. Released only for that.
  {
    const std::string path = options_.directory + "/reserve.bin";
    const int descriptor = open(path.c_str(), O_CREAT | O_RDWR | O_CLOEXEC, 0600);
    if (descriptor >= 0) {
      static_cast<void>(detail::Preallocate(descriptor, kReserveFileBytes));
      close(descriptor);
    }
  }
  // What an earlier recorder of this recording had already sealed.
  bool found = false;
  const std::string previous = ReadWholeFile(ManifestPath(options_.directory), found);
  std::uint64_t highest = 0;
  if (found) {
    Manifest manifest;
    std::string parse_error;
    if (!ParseManifest(previous, manifest, parse_error)) {
      AddReason("the manifest an earlier recorder left is damaged (" + parse_error +
                "), so streams it sealed may be missing");
    } else {
      for (const std::string& reason : manifest.incomplete) {
        reasons_.insert(reason);
      }
      for (StreamRecord& record : manifest.streams) {
        highest = std::max(highest, record.stream);
        if (record.state != StreamState::kWriting) {
          retired_records_.push_back(std::move(record));
        } else {
          previous_chunks_[record.stream] = std::move(record.chunks);
        }
      }
    }
  }
  if (DIR* directory = opendir(rings_directory_.c_str())) {
    while (const dirent* entry = readdir(directory)) {
      std::uint64_t number = 0;
      if (RingFileNumber(entry->d_name, number)) {
        highest = std::max(highest, number);
      }
    }
    closedir(directory);
  }
  next_stream_ = highest + 1;
  started_ = true;
  // The heartbeat runs before the rings are adopted, so the rings of a recorder
  // that died are heard from as each is mapped, not after the last.
  heartbeat_thread_ = std::thread([this] { HeartbeatLoop(); });
  AdoptRings();
  drain_thread_ = std::thread([this] { DrainLoop(); });
  sync_thread_ = std::thread([this] { SyncLoop(); });
  return true;
}

void Recorder::AdoptRings() {
  DIR* directory = opendir(rings_directory_.c_str());
  if (directory == nullptr) {
    return;
  }
  std::vector<std::uint64_t> numbers;
  while (const dirent* entry = readdir(directory)) {
    std::uint64_t number = 0;
    if (RingFileNumber(entry->d_name, number)) {
      numbers.push_back(number);
    }
  }
  closedir(directory);
  std::sort(numbers.begin(), numbers.end());
  // Producers read the heartbeat and the state of their ring, and give up when
  // a recorder that died stays silent for 10 seconds. A recorder started again
  // must be heard from in every ring at once, before it spends any time on
  // the files of a stream, which can take long: so every ring is mapped and
  // marked alive first, and only then is each stream's chunk files resumed.
  std::vector<std::shared_ptr<Stream>> adopted;
  for (const std::uint64_t number : numbers) {
    const std::string path = rings_directory_ + "/" + std::to_string(number) + ".ring";
    const bool sealed_before =
        std::any_of(retired_records_.begin(), retired_records_.end(),
                    [number](const StreamRecord& record) { return record.stream == number; });
    if (sealed_before) {
      // Sealed and listed, but the recorder died before it removed the file.
      unlink(path.c_str());
      continue;
    }
    const int descriptor = open(path.c_str(), O_RDWR | O_CLOEXEC);
    struct stat info {};
    if (descriptor < 0 || fstat(descriptor, &info) != 0) {
      if (descriptor >= 0) {
        close(descriptor);
      }
      AddReason("ring " + std::to_string(number) +
                " could not be opened when the recorder started");
      continue;
    }
    const auto bytes = static_cast<std::size_t>(info.st_size);
    void* map = bytes >= kRingHeaderBytes
                    ? mmap(nullptr, bytes, PROT_READ | PROT_WRITE, MAP_SHARED, descriptor, 0)
                    : MAP_FAILED;
    close(descriptor);
    auto stream = std::make_shared<Stream>();
    stream->number = number;
    stream->ring_path = path;
    if (map == MAP_FAILED) {
      AddReason("ring " + std::to_string(number) + " is too short to be a ring");
      continue;
    }
    stream->map = map;
    stream->map_bytes = bytes;
    if (!stream->view.Attach(map, bytes) || stream->view.header().stream_number != number ||
        stream->view.header().session_id != options_.session_id) {
      AddReason("ring " + std::to_string(number) +
                " is not a ring of this recording, so the stream it held may be missing");
      continue;
    }
    stream->claimed_seen = stream->view.header().process_id.load() != 0;
    const RingConsumer consumer(stream->view);
    consumer.SetRecorderState(kRecorderStoring);
    consumer.Beat(RingClockNs());
    {
      const std::lock_guard<std::mutex> lock(mutex_);
      streams_.push_back(stream);
    }
    adopted.push_back(std::move(stream));
  }
  for (const std::shared_ptr<Stream>& stream : adopted) {
    const std::uint64_t number = stream->number;
    stream->writer = std::make_unique<ChunkWriter>(options_.directory, number);
    std::string damage;
    const auto earlier = previous_chunks_.find(number);
    stream->stored = earlier == previous_chunks_.end()
                         ? stream->writer->Resume(damage)
                         : stream->writer->Resume(damage, earlier->second);
    const std::uint64_t drained = stream->view.header().drained.load();
    if (damage.empty() && stream->stored < drained) {
      damage = "its chunk files end at word " + std::to_string(stream->stored) +
               " but the ring says " + std::to_string(drained) + " were stored";
    }
    for (std::size_t chunk = 0; chunk < stream->writer->done_count(); ++chunk) {
      stream->live_chunks.push_back(stream->writer->done_chunk(chunk));
    }
    stream->live_words.store(stream->stored);
    if (!damage.empty()) {
      AddReason("stream " + std::to_string(number) + ": " + damage);
      SealStream(*stream, StreamState::kLost);
      continue;
    }
    // Words an earlier recorder wrote but did not yet free in the ring.
    if (stream->stored > drained) {
      RingConsumer(stream->view).Advance(stream->stored);
    }
    for (auto& file : stream->writer->TakeSyncFiles()) {
      const std::lock_guard<std::mutex> lock(sync_mutex_);
      sync_files_.push_back(std::move(file));
    }
    Log("adopted stream " + std::to_string(number) + " at word " + std::to_string(stream->stored));
  }
}

std::shared_ptr<Stream> Recorder::CreateRing(const std::uint64_t owner,
                                             const RingRole role,
                                             const std::uint64_t capacity,
                                             std::string& error,
                                             int& descriptor_out) {
  std::uint64_t number = 0;
  {
    const std::lock_guard<std::mutex> lock(mutex_);
    number = next_stream_++;
  }
  const std::string path = rings_directory_ + "/" + std::to_string(number) + ".ring";
  const std::uint64_t bytes = RingView::FileBytes(capacity);
  const int descriptor = open(path.c_str(), O_CREAT | O_EXCL | O_RDWR | O_CLOEXEC, 0600);
  if (descriptor < 0) {
    error = "cannot create " + path + ": " + std::strerror(errno);
    return nullptr;
  }
  // The file is fully allocated now, so a page storing into it later can never
  // fault for want of space: that failure shows up here, where it is handled.
  const int allocated = detail::Preallocate(descriptor, bytes);
  if (allocated != 0) {
    error = "cannot allocate " + std::to_string(bytes) + " bytes for " + path + ": " +
            std::strerror(allocated);
    close(descriptor);
    unlink(path.c_str());
    if (allocated == ENOSPC || allocated == EDQUOT) {
      error = "no space left: " + error;
    }
    return nullptr;
  }
  void* map = mmap(nullptr, static_cast<std::size_t>(bytes), PROT_READ | PROT_WRITE, MAP_SHARED,
                   descriptor, 0);
  if (map == MAP_FAILED) {
    error = "cannot map " + path + ": " + std::strerror(errno);
    close(descriptor);
    unlink(path.c_str());
    return nullptr;
  }
  RingView::Initialize(map, capacity, number, options_.session_id, RingClockNs());
  auto stream = std::make_shared<Stream>();
  stream->number = number;
  stream->owner = owner;
  stream->role = role;
  stream->ring_path = path;
  stream->map = map;
  stream->map_bytes = static_cast<std::size_t>(bytes);
  if (!stream->view.Attach(map, static_cast<std::size_t>(bytes))) {
    error = "a ring this recorder just made does not validate";
    close(descriptor);
    unlink(path.c_str());
    return nullptr;
  }
  std::string directory_error;
  if (!MakeDirectory(StreamDirectoryPath(options_.directory, number), directory_error)) {
    error = directory_error;
    close(descriptor);
    unlink(path.c_str());
    return nullptr;
  }
  stream->writer = std::make_unique<ChunkWriter>(options_.directory, number);
  descriptor_out = descriptor;
  return stream;
}

RecorderStatus Recorder::Grant(const std::uint64_t owner,
                               const std::uint32_t main_rings,
                               const std::uint32_t worker_rings,
                               std::vector<GrantedRing>& granted) {
  granted.clear();
  if (main_rings + worker_rings == 0 || main_rings + worker_rings > kMaxRingsPerGrant) {
    return RecorderStatus::kInvalid;
  }
  if (ending_.load()) {
    return RecorderStatus::kStopped;
  }
  if (disk_full_.load()) {
    return RecorderStatus::kDiskFull;
  }
  const std::uint32_t wanted = main_rings + worker_rings;
  RecorderStatus status = RecorderStatus::kOk;
  std::string reason;
  for (std::uint32_t index = 0; index < wanted; ++index) {
    const RingRole role = index < main_rings ? RingRole::kMain : RingRole::kWorker;
    const std::uint64_t capacity =
        role == RingRole::kMain ? options_.main_ring_words : options_.worker_ring_words;
    {
      const std::lock_guard<std::mutex> lock(mutex_);
      if (streams_.size() >= options_.max_rings) {
        status = RecorderStatus::kLimit;
        reason = "the recorder holds " + std::to_string(options_.max_rings) +
                 " rings and granted no more, so threads started later have no stream";
        break;
      }
    }
    if (FreeBytes() < RingView::FileBytes(capacity) + options_.disk_reserve_bytes) {
      status = RecorderStatus::kDiskFull;
      reason = "a ring was refused because it would leave less than the disk reserve of " +
               std::to_string(options_.disk_reserve_bytes) + " bytes free";
      break;
    }
    std::string error;
    int descriptor = -1;
    std::shared_ptr<Stream> stream = CreateRing(owner, role, capacity, error, descriptor);
    if (stream == nullptr) {
      status =
          error.starts_with("no space left") ? RecorderStatus::kDiskFull : RecorderStatus::kIoError;
      reason = "a ring could not be created: " + error;
      break;
    }
    GrantedRing ring;
    ring.stream_number = stream->number;
    ring.capacity_words = capacity;
    ring.role = role;
    ring.descriptor = descriptor;
    granted.push_back(ring);
    {
      const std::lock_guard<std::mutex> lock(mutex_);
      streams_.push_back(std::move(stream));
    }
    rings_granted_.fetch_add(1);
  }
  if (!reason.empty()) {
    AddReason(reason);
    // Rings that were made are still good; the caller learns how many.
    if (!granted.empty()) {
      status = RecorderStatus::kPartial;
    }
  }
  return status;
}

void Recorder::Release(const std::uint64_t owner) {
  std::vector<std::shared_ptr<Stream>> dropped;
  {
    const std::lock_guard<std::mutex> lock(mutex_);
    auto it = streams_.begin();
    while (it != streams_.end()) {
      Stream& stream = **it;
      if (stream.owner == owner && owner != 0 && !stream.sealed.load() &&
          stream.view.header().process_id.load(std::memory_order_acquire) == 0) {
        stream.sealed.store(true);
        stream.retired.store(true);
        dropped.push_back(std::move(*it));
        it = streams_.erase(it);
      } else {
        ++it;
      }
    }
  }
  for (const auto& stream : dropped) {
    unlink(stream->ring_path.c_str());
    rmdir(StreamDirectoryPath(options_.directory, stream->number).c_str());
  }
}

RecorderCounters Recorder::Counters() const {
  RecorderCounters counters;
  counters.rings_granted = rings_granted_.load();
  counters.streams_sealed = streams_sealed_.load();
  counters.words_stored = words_stored_.load();
  counters.disk_full = disk_full_.load();
  counters.ending = ending_.load();
  for (const auto& stream : Streams()) {
    if (stream->view.attached() &&
        stream->view.header().process_id.load(std::memory_order_acquire) != 0) {
      ++counters.rings_claimed;
    }
  }
  return counters;
}

void Recorder::StopForDiskFull(const std::string& reason) {
  if (!disk_full_.exchange(true)) {
    AddReason(reason);
    Log("stopping: " + reason);
    SayStopped();
  }
}

void Recorder::SayStopped() {
  for (const auto& stream : Streams()) {
    if (stream->view.attached()) {
      RingConsumer(stream->view).SetRecorderState(kRecorderStopped);
    }
  }
}

Manifest Recorder::BuildManifest(const bool closed,
                                 std::vector<std::shared_ptr<Stream>>* sealed) const {
  Manifest manifest;
  manifest.session_id = options_.session_id;
  manifest.closed = closed;
  std::vector<std::shared_ptr<Stream>> streams;
  {
    const std::lock_guard<std::mutex> lock(mutex_);
    manifest.incomplete.assign(reasons_.begin(), reasons_.end());
    manifest.streams = retired_records_;
    streams = streams_;
  }
  for (const auto& stream : streams) {
    if (stream->retired.load()) {
      continue;
    }
    StreamRecord record;
    if (stream->sealed.load(std::memory_order_acquire)) {
      const std::lock_guard<std::mutex> lock(stream->mutex);
      record = stream->final_record;
      if (sealed != nullptr) {
        sealed->push_back(stream);
      }
    } else {
      RingHeader& header = stream->view.header();
      if (header.process_id.load(std::memory_order_acquire) == 0) {
        continue;  // never claimed: not a stream
      }
      record.stream = stream->number;
      record.process_id = header.process_id.load();
      record.thread_id = header.thread_id.load();
      record.thread_kind = header.thread_kind.load();
      record.state = StreamState::kWriting;
      record.words = stream->live_words.load();
      {
        const std::lock_guard<std::mutex> lock(stream->mutex);
        record.chunks = stream->live_chunks;
      }
      std::uint64_t in_chunks = 0;
      for (const ChunkRecord& chunk : record.chunks) {
        in_chunks += chunk.words;
      }
      if (record.words > in_chunks) {
        ChunkRecord open_chunk;
        open_chunk.words = record.words - in_chunks;
        record.chunks.push_back(std::move(open_chunk));
      }
    }
    manifest.streams.push_back(std::move(record));
  }
  std::sort(manifest.streams.begin(), manifest.streams.end(),
            [](const StreamRecord& left, const StreamRecord& right) {
              return left.stream < right.stream;
            });
  return manifest;
}

bool Recorder::WriteManifestFile(const Manifest& manifest, std::string& error) {
  const std::string text = ManifestToJson(manifest);
  const std::string final_path = ManifestPath(options_.directory);
  const std::string temporary = final_path + ".tmp";
  bool released_reserve = false;
  for (;;) {
    const int descriptor = open(temporary.c_str(), O_CREAT | O_TRUNC | O_WRONLY | O_CLOEXEC, 0600);
    int failure = descriptor < 0 ? errno : 0;
    if (descriptor >= 0) {
      std::size_t done = 0;
      while (done < text.size()) {
        const ssize_t written = write(descriptor, text.data() + done, text.size() - done);
        if (written < 0) {
          if (errno == EINTR) {
            continue;
          }
          failure = errno;
          break;
        }
        done += static_cast<std::size_t>(written);
      }
      if (failure == 0) {
        failure = detail::FullSync(descriptor, options_.full_sync);
      }
      close(descriptor);
    }
    if (failure == 0) {
      break;
    }
    unlink(temporary.c_str());
    if ((failure == ENOSPC || failure == EDQUOT) && !released_reserve) {
      // The one use of the space kept back for this: the manifest that says the
      // disk is full has to be written onto a full disk.
      released_reserve = true;
      unlink((options_.directory + "/reserve.bin").c_str());
      continue;
    }
    error = std::string("cannot write the manifest: ") + std::strerror(failure);
    return false;
  }
  if (rename(temporary.c_str(), final_path.c_str()) != 0) {
    error = std::string("cannot replace the manifest: ") + std::strerror(errno);
    return false;
  }
  const int directory = open(options_.directory.c_str(), O_RDONLY | O_DIRECTORY | O_CLOEXEC);
  if (directory >= 0) {
    static_cast<void>(detail::FullSync(directory, options_.full_sync));
    close(directory);
  }
  return true;
}

void Recorder::RetireStreams(const std::vector<std::shared_ptr<Stream>>& sealed) {
  const std::lock_guard<std::mutex> lock(mutex_);
  for (const auto& stream : sealed) {
    if (stream->retired.exchange(true)) {
      continue;
    }
    {
      const std::lock_guard<std::mutex> record_lock(stream->mutex);
      retired_records_.push_back(stream->final_record);
    }
    unlink(stream->ring_path.c_str());
    streams_.erase(std::remove(streams_.begin(), streams_.end(), stream), streams_.end());
  }
}

void Recorder::SyncFiles() {
  std::vector<std::shared_ptr<SyncFile>> files;
  {
    const std::lock_guard<std::mutex> lock(sync_mutex_);
    files = sync_files_;
  }
  for (const auto& file : files) {
    if (file->dirty.exchange(false, std::memory_order_acq_rel)) {
      const int error = detail::FullSync(file->descriptor, options_.full_sync);
      if (error != 0) {
        AddReason(std::string("a chunk file could not be synced to the drive: ") +
                  std::strerror(error));
      }
    }
  }
  const std::lock_guard<std::mutex> lock(sync_mutex_);
  sync_files_.erase(std::remove_if(sync_files_.begin(), sync_files_.end(),
                                   [](const std::shared_ptr<SyncFile>& file) {
                                     return file->finished.load() && !file->dirty.load();
                                   }),
                    sync_files_.end());
}

void Recorder::SyncLoop() {
  auto last_manifest = std::chrono::steady_clock::now();
  std::unique_lock<std::mutex> wait_lock(wake_mutex_);
  while (!stop_sync_.load()) {
    wake_.wait_for(wait_lock, std::chrono::milliseconds(options_.group_commit_ms));
    if (stop_sync_.load()) {
      break;
    }
    wait_lock.unlock();
    SyncFiles();
    const auto now = std::chrono::steady_clock::now();
    if (manifest_dirty_.load() || now - last_manifest > std::chrono::seconds(2)) {
      std::vector<std::shared_ptr<Stream>> sealed;
      manifest_dirty_.store(false);
      const Manifest manifest = BuildManifest(false, &sealed);
      std::string error;
      if (WriteManifestFile(manifest, error)) {
        RetireStreams(sealed);
      } else {
        manifest_dirty_.store(true);
        Log(error);
      }
      last_manifest = now;
    }
    wait_lock.lock();
  }
}

void Recorder::HeartbeatLoop() {
  std::unique_lock<std::mutex> wait_lock(wake_mutex_);
  while (!stop_heartbeat_.load()) {
    wake_.wait_for(wait_lock, std::chrono::milliseconds(options_.heartbeat_ms));
    if (stop_heartbeat_.load()) {
      break;
    }
    const std::uint64_t now = RingClockNs();
    for (const auto& stream : Streams()) {
      if (stream->view.attached() && !stream->sealed.load()) {
        RingConsumer(stream->view).Beat(now);
      }
    }
  }
}

RecorderResult Recorder::Finish() {
  ending_.store(true);
  const auto deadline =
      std::chrono::steady_clock::now() + std::chrono::milliseconds(options_.end_grace_ms);
  // Producers that are alive get the grace to end; the ones that died are
  // sealed by the drain thread as it passes over them.
  for (;;) {
    bool open_streams = false;
    for (const auto& stream : Streams()) {
      if (!stream->sealed.load() &&
          stream->view.header().process_id.load(std::memory_order_acquire) != 0) {
        open_streams = true;
      }
    }
    if (!open_streams || std::chrono::steady_clock::now() >= deadline) {
      break;
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(10));
  }
  // A producer still waiting for room gives up now rather than after the
  // heartbeat goes stale; the pass below stores what it finished.
  SayStopped();
  stop_drain_.store(true);
  if (drain_thread_.joinable()) {
    drain_thread_.join();
  }
  // One more pass with the drain thread gone: every finished word is stored.
  DrainPass(true);
  stop_heartbeat_.store(true);
  stop_sync_.store(true);
  wake_.notify_all();
  if (heartbeat_thread_.joinable()) {
    heartbeat_thread_.join();
  }
  if (sync_thread_.joinable()) {
    sync_thread_.join();
  }

  RecorderResult result;
  std::vector<std::shared_ptr<Stream>> streams = Streams();
  for (const auto& stream : streams) {
    if (stream->sealed.load()) {
      continue;
    }
    if (stream->view.header().process_id.load(std::memory_order_acquire) == 0) {
      stream->sealed.store(true);
      stream->retired.store(true);  // never claimed: nothing to list
      unlink(stream->ring_path.c_str());
      rmdir(StreamDirectoryPath(options_.directory, stream->number).c_str());
      continue;
    }
    // Still being written by a live thread: its files stay consistent so that a
    // later recorder can go on, and the manifest says it is not final.
    if (stream->writer != nullptr) {
      static_cast<void>(stream->writer->Finish());
      std::vector<ChunkRecord> chunks = stream->writer->Chunks(false);
      const std::lock_guard<std::mutex> lock(stream->mutex);
      stream->live_chunks = std::move(chunks);
    }
    AddReason(
        "stream " + std::to_string(stream->number) +
        ": its thread was still running when the recorder stopped, so the stream is not final");
  }
  SyncFiles();
  streams = Streams();
  bool all_sealed = true;
  for (const auto& stream : streams) {
    if (!stream->retired.load() && !stream->sealed.load()) {
      all_sealed = false;
    }
  }
  std::vector<std::shared_ptr<Stream>> sealed;
  Manifest manifest = BuildManifest(all_sealed, &sealed);
  std::string error;
  if (WriteManifestFile(manifest, error)) {
    RetireStreams(sealed);
    result.closed = all_sealed;
    unlink((options_.directory + "/reserve.bin").c_str());
  } else {
    Log(error);
    manifest.closed = false;
  }
  result.disk_full = disk_full_.load();
  result.incomplete = manifest.incomplete;
  result.streams = manifest.streams.size();
  for (const StreamRecord& record : manifest.streams) {
    result.words += record.words;
    if (record.state != StreamState::kEnded && record.state != StreamState::kProducerGone) {
      ++result.streams_not_whole;
    }
  }
  return result;
}

}  // namespace reb::recording
