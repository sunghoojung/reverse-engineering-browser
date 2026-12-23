#include "reb/recorder.hpp"

#include <dirent.h>
#include <fcntl.h>
#include <sys/file.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <unistd.h>
#if defined(__APPLE__)
#include <sys/syslimits.h>
#endif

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

#include "fault_guard.hpp"
#include "recorder_internal.hpp"

namespace reb::recording {
namespace {

using detail::ChunkWriter;
using detail::Claimed;
using detail::Stream;
using detail::SyncFile;

constexpr std::uint64_t kReserveFileBytes = 2 * 1024 * 1024;
// Page processes the manifest lists. A session has a handful at a time and some
// hundreds over a long one; more than this is a browser that has lost count.
constexpr std::size_t kMaxProcesses = 1 << 16;
// What every reason about a process without a ring ends with. A manifest holds
// these as reasons, but they are worked out again from the list of processes,
// since a process that is granted rings later stops being one.
constexpr char kNoRingReasonEnd[] =
    " was announced for recording and was granted no ring, so its threads have no stream";
// Whether a thread claimed this ring: the recorder has seen the claim, or the
// header says so now. A page may truncate its ring, so the read is guarded.
bool RingWasClaimed(Stream& stream) {
  if (stream.claimed_seen.load(std::memory_order_acquire)) {
    return true;
  }
  std::uint32_t process_id = 0;
  return !stream.faulted.load() && stream.view.attached() && detail::FaultGuard::Run([&] {
    process_id = stream.view.header().process_id.load(std::memory_order_acquire);
  }) && Claimed(process_id);
}

// How a reason names a page process: the operating system's id when the browser
// gave it, and the browser's own name for it always.
std::string ProcessName(const std::uint64_t owner, const std::uint32_t process_id) {
  return "page process " +
         (process_id != 0 ? std::to_string(process_id) : std::string("(not known yet)")) +
         " (the browser's owner " + std::to_string(owner) + ")";
}

// What a process that ended without a ring is named with, for good: the record
// of a process that is running can still be granted rings, this one cannot.
constexpr char kEndedWithoutRingReasonEnd[] =
    " ended without ever being granted a ring, so its threads had no stream";
// What a process is named with when it ended holding rings and no thread of it
// ever claimed one: its main thread would have, so its rings were not usable.
constexpr char kNoThreadClaimedReasonEnd[] =
    " ended and no thread of it claimed a ring, so whatever it ran has no stream";
// A file system gives back the blocks of a removed file when a later transaction
// commits, not at the unlink. APFS took up to three seconds for it in a test that
// removed a 2 MiB file from a full 48 MiB volume, and a manifest written at once
// after the reserve was handed back was refused for room until then. It is tried
// again, this far apart, until `room_wait_ms` (ten seconds) after the first
// refusal has passed, by a recorder that has already stopped storing and has
// nothing else to do. The limit is a time and not a number of attempts: an
// attempt that writes and syncs a file on a struggling volume takes as long as
// it takes (21 seconds were seen for ten counted).
constexpr std::chrono::milliseconds kRoomRetryWait{100};

std::int64_t SteadyNowNs() noexcept {
  return std::chrono::duration_cast<std::chrono::nanoseconds>(
             std::chrono::steady_clock::now().time_since_epoch())
      .count();
}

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
  RaiseDescriptorLimit();
#if REB_FAULT_GUARD_ENABLED
  detail::FaultGuard::Install();
#endif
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
        if (!reason.ends_with(kNoRingReasonEnd)) {
          reasons_.insert(reason);
        }
      }
      for (const ProcessRecord& process : manifest.processes) {
        processes_[process.owner] = process;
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
    const RingConsumer consumer(stream->view);
    // A recorder that stopped said so in every ring it kept; this one stores.
    if (!detail::FaultGuard::Run([&] {
          const RingHeader& header = stream->view.header();
          const std::uint32_t process_id = header.process_id.load(std::memory_order_acquire);
          if (Claimed(process_id)) {
            stream->NoteClaim(header, process_id);
          }
          consumer.SetRecorderState(kRecorderStoring);
          consumer.Beat(RingClockNs());
        })) {
      AddReason("ring " + std::to_string(number) + " could not be read when the recorder started");
      continue;
    }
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
    std::uint64_t drained = 0;
    if (!detail::FaultGuard::Run([&] { drained = stream->view.header().drained.load(); })) {
      damage = "its ring file was truncated";
    }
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
      Touch(*stream, [&] { RingConsumer(stream->view).Advance(stream->stored); });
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
  // Summed wide: two requests of 2^31 rings each must not wrap to a small one.
  const std::uint64_t asked = std::uint64_t{main_rings} + worker_rings;
  if (asked == 0 || asked > kMaxRingsPerGrant) {
    return RecorderStatus::kInvalid;
  }
  if (ending_.load()) {
    return RecorderStatus::kStopped;
  }
  if (disk_full_.load()) {
    return RecorderStatus::kDiskFull;
  }
  const auto wanted = static_cast<std::uint32_t>(asked);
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
        reason = "the recorder holds " + std::to_string(options_.max_rings) + " rings" +
                 limit_note_ + " and granted no more, so threads started later have no stream";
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
  {
    // The process is listed even when it got no ring: that is the reason.
    const std::lock_guard<std::mutex> lock(mutex_);
    ProcessRecord& process = BeginProcessLocked(owner);
    process.rings += granted.size();
  }
  manifest_dirty_.store(true, std::memory_order_relaxed);
  if (!reason.empty()) {
    AddReason(reason);
    // Rings that were made are still good; the caller learns how many.
    if (!granted.empty()) {
      status = RecorderStatus::kPartial;
    }
  }
  return status;
}

bool Recorder::RetireIfFree(Stream& stream) {
  if (stream.claimed_seen.load(std::memory_order_acquire)) {
    return false;
  }
  // One compare-and-swap decides between the page and the recorder: a thread
  // that claims the ring first has a stream, and one that claims it after this
  // finds the ring taken and goes on without a stream, which it counts. Reading
  // the ring as free and unlinking it afterwards would let a page that holds the
  // descriptor claim a ring nobody reads.
  bool retired = false;
  if (!Touch(stream, [&] {
        std::uint32_t expected = 0;
        retired =
            stream.view.header().process_id.compare_exchange_strong(
                expected, kProcessRetired, std::memory_order_acq_rel, std::memory_order_acquire) ||
            expected == kProcessRetired;
      })) {
    return false;
  }
  if (retired) {
    stream.sealed.store(true);
    stream.retired.store(true);
  }
  return retired;
}

RecorderStatus Recorder::Announce(const std::uint64_t owner, const std::uint32_t process_id) {
  if (owner == 0) {
    return RecorderStatus::kInvalid;
  }
  if (ending_.load()) {
    return RecorderStatus::kStopped;
  }
  {
    const std::lock_guard<std::mutex> lock(mutex_);
    const auto found = processes_.find(owner);
    if (found == processes_.end() && processes_.size() >= kMaxProcesses) {
      // The browser is the only one that announces, and it has no reason to name
      // this many: say so, and let the manifest say it too.
      reasons_.insert("the recorder was told of more than " + std::to_string(kMaxProcesses) +
                      " page processes and lists no more");
      return RecorderStatus::kLimit;
    }
    ProcessRecord& process = BeginProcessLocked(owner);
    if (process_id != 0) {
      process.process_id = process_id;
    }
  }
  manifest_dirty_.store(true, std::memory_order_relaxed);
  return RecorderStatus::kOk;
}

ProcessRecord& Recorder::BeginProcessLocked(const std::uint64_t owner) {
  ProcessRecord& process = processes_[owner];
  process.owner = owner;
  if (ended_processes_.erase(owner) != 0) {
    // The browser names a renderer by its host, and a host that lost its
    // process is launched again under the same name. The new process is
    // judged by its own rings, not by those of the one that ended.
    process.rings = 0;
    process.process_id = 0;
    process.unused = false;
  }
  return process;
}

void Recorder::Release(const std::uint64_t owner, const bool unused) {
  if (owner == 0) {
    return;
  }
  std::vector<std::shared_ptr<Stream>> candidates;
  std::vector<std::shared_ptr<Stream>> owned;
  std::uint64_t granted = 0;
  std::uint32_t process_id = 0;
  bool first_release = false;
  {
    const std::lock_guard<std::mutex> lock(mutex_);
    // The process is over. One that never got a ring keeps its reason for good:
    // the process launched under its name next has rings of its own, and they
    // must not hide that this one had none.
    const auto process = processes_.find(owner);
    if (process != processes_.end()) {
      first_release = ended_processes_.insert(owner).second;
      granted = process->second.rings;
      process_id = process->second.process_id;
      if (first_release && unused && granted == 0) {
        process->second.unused = true;
      }
    }
    if (first_release && granted == 0 && !unused) {
      reasons_.insert(ProcessName(owner, process_id) + kEndedWithoutRingReasonEnd);
    }
    manifest_dirty_.store(true, std::memory_order_relaxed);
    for (const auto* list : {&streams_, &retired_streams_}) {
      for (const auto& stream : *list) {
        if (stream->owner == owner) {
          owned.push_back(stream);
        }
      }
    }
  }
  for (const auto& stream : owned) {
    if (!stream->sealed.load()) {
      candidates.push_back(stream);
    }
  }
  if (first_release && granted != 0) {
    // Rings were granted and none was ever taken: the process's threads, the main
    // one first, could not use them, and whatever they ran has no stream. Judged
    // before the unclaimed rings are removed, since a claim is read from the ring.
    const bool any_claimed =
        std::any_of(owned.begin(), owned.end(), [](const std::shared_ptr<Stream>& stream) {
          return stream->sealed.load() || RingWasClaimed(*stream);
        });
    if (!any_claimed && unused) {
      // The browser's spare renderer: it never got a page, so nothing of a page
      // ran in it, and its main thread had not reached V8 yet.
      const std::lock_guard<std::mutex> lock(mutex_);
      processes_[owner].unused = true;
    } else if (!any_claimed) {
      AddReason(ProcessName(owner, process_id) + kNoThreadClaimedReasonEnd);
    }
  }
  std::vector<std::shared_ptr<Stream>> dropped;
  for (const auto& stream : candidates) {
    if (RetireIfFree(*stream)) {
      dropped.push_back(stream);
    }
  }
  if (dropped.empty()) {
    return;
  }
  {
    const std::lock_guard<std::mutex> lock(mutex_);
    streams_.erase(std::remove_if(streams_.begin(), streams_.end(),
                                  [&](const std::shared_ptr<Stream>& stream) {
                                    return std::find(dropped.begin(), dropped.end(), stream) !=
                                           dropped.end();
                                  }),
                   streams_.end());
  }
  for (const auto& stream : dropped) {
    unlink(stream->ring_path.c_str());
    rmdir(StreamDirectoryPath(options_.directory, stream->number).c_str());
  }
}

void Recorder::RetireUnclaimed(const std::vector<std::shared_ptr<Stream>>& streams) {
  for (const auto& stream : streams) {
    if (!stream->sealed.load() && RetireIfFree(*stream)) {
      unlink(stream->ring_path.c_str());
      rmdir(StreamDirectoryPath(options_.directory, stream->number).c_str());
    }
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
    if (RingWasClaimed(*stream)) {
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
      static_cast<void>(
          Touch(*stream, [&] { RingConsumer(stream->view).SetRecorderState(kRecorderStopped); }));
    }
  }
}

void Recorder::Trace(const std::string& step) const {
  if (options_.trace) {
    options_.trace(step);
  }
}

bool Recorder::Touch(Stream& stream, const std::function<void()>& work) {
  if (stream.faulted.load(std::memory_order_acquire)) {
    return false;
  }
  if (detail::FaultGuard::Run(work)) {
    return true;
  }
  // Only marked here: the drain thread owns the stream's files and seals it, as
  // lost, when it next looks at it.
  if (!stream.faulted.exchange(true)) {
    AddReason("stream " + std::to_string(stream.number) +
              ": its ring file was shortened under the recorder's mapping, so the words after the "
              "last ones stored are lost");
  }
  return false;
}

void Recorder::RaiseDescriptorLimit() {
  // Two descriptors for each stream (the chunk being written and the copy the
  // commit thread syncs) and the files of the recorder itself.
  constexpr rlim_t kOwnDescriptors = 128;
  const rlim_t wanted = rlim_t{options_.max_rings} * 2 + kOwnDescriptors;
  struct rlimit limit {};
  if (getrlimit(RLIMIT_NOFILE, &limit) != 0) {
    return;
  }
  if (limit.rlim_cur < wanted) {
    rlim_t ceiling = limit.rlim_max;
#ifdef OPEN_MAX
    // macOS refuses a soft limit above OPEN_MAX, whatever the hard limit says.
    ceiling = std::min<rlim_t>(ceiling, OPEN_MAX);
#endif
    if (ceiling > limit.rlim_cur) {
      struct rlimit raised = limit;
      raised.rlim_cur = std::min(wanted, ceiling);
      if (setrlimit(RLIMIT_NOFILE, &raised) == 0) {
        limit = raised;
      }
    }
  }
  if (limit.rlim_cur >= wanted) {
    return;
  }
  const rlim_t usable =
      limit.rlim_cur > kOwnDescriptors + 2 ? (limit.rlim_cur - kOwnDescriptors) / 2 : 1;
  limit_note_ = " (the limit of " + std::to_string(limit.rlim_cur) +
                " open files lets the recorder keep " + std::to_string(usable) + ")";
  options_.max_rings = static_cast<std::uint32_t>(std::min<rlim_t>(options_.max_rings, usable));
  Log("limited to " + std::to_string(options_.max_rings) + " rings" + limit_note_);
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
  for (std::string& reason : UnservedReasons()) {
    manifest.incomplete.push_back(std::move(reason));
  }
  manifest.processes = ProcessRecords(false);
  for (std::string& reason : ProcessReasons(ProcessRecords(true))) {
    manifest.incomplete.push_back(std::move(reason));
  }
  std::sort(manifest.incomplete.begin(), manifest.incomplete.end());
  manifest.incomplete.erase(std::unique(manifest.incomplete.begin(), manifest.incomplete.end()),
                            manifest.incomplete.end());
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
      if (!stream->claimed_seen.load(std::memory_order_acquire)) {
        continue;  // never claimed: not a stream
      }
      // The ids the recorder saw when the thread claimed the ring: a page can
      // write to its header afterwards, and the manifest does not follow it.
      record.stream = stream->number;
      record.process_id = stream->seen_process_id.load();
      record.thread_id = stream->seen_thread_id.load();
      record.thread_kind = stream->seen_thread_kind.load();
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

std::vector<ProcessRecord> Recorder::ProcessRecords(const bool running_only) const {
  const std::lock_guard<std::mutex> lock(mutex_);
  std::vector<ProcessRecord> records;
  records.reserve(processes_.size());
  for (const auto& [owner, process] : processes_) {
    if (!running_only || ended_processes_.count(owner) == 0) {
      records.push_back(process);
    }
  }
  return records;
}

std::vector<std::string> Recorder::ProcessReasons(const std::vector<ProcessRecord>& processes) {
  std::vector<std::string> reasons;
  for (const ProcessRecord& process : processes) {
    if (process.rings == 0 && !process.unused) {
      reasons.push_back(ProcessName(process.owner, process.process_id) + kNoRingReasonEnd);
    }
  }
  return reasons;
}

std::vector<std::string> Recorder::UnservedReasons() const {
  std::vector<std::shared_ptr<Stream>> rings;
  {
    const std::lock_guard<std::mutex> lock(mutex_);
    rings = streams_;
    rings.insert(rings.end(), retired_streams_.begin(), retired_streams_.end());
  }
  // A thread says it found no ring in a ring its process claimed, whenever that
  // happens: after the stream it chose has ended and was sealed, too. So the
  // count is read from every ring the recorder has mapped, at the end, and not
  // once when each stream is sealed.
  std::map<std::uint32_t, std::uint64_t> by_process;
  std::vector<std::string> reasons;
  for (const auto& stream : rings) {
    if (!stream->claimed_seen.load(std::memory_order_acquire) || !stream->view.attached()) {
      continue;
    }
    std::uint32_t unserved = 0;
    if (stream->faulted.load() || !detail::FaultGuard::Run([&] {
          unserved = stream->view.header().unserved_threads.load(std::memory_order_acquire);
        })) {
      reasons.push_back("stream " + std::to_string(stream->number) +
                        ": its ring could not be read at the end, so threads of its process that "
                        "found no ring cannot be counted");
      continue;
    }
    by_process[stream->seen_process_id.load()] += unserved;
  }
  for (const auto& [process, count] : by_process) {
    if (count != 0) {
      reasons.push_back("process " + std::to_string(process) + ": " + std::to_string(count) +
                        " thread" + (count == 1 ? " found" : "s found") + " no free ring, so " +
                        (count == 1 ? "it has" : "they have") + " no stream");
    }
  }
  return reasons;
}

bool Recorder::WriteManifestFile(const Manifest& manifest, std::string& error) {
  std::string text = ManifestToJson(manifest);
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
    // The replace needs room too: a volume with a megabyte free can refuse it
    // after the temporary file was written. It is retried like a write.
    const char* failed_step = "cannot write the manifest: ";
    if (failure == 0) {
      failure = (options_.rename ? options_.rename(temporary.c_str(), final_path.c_str())
                                 : rename(temporary.c_str(), final_path.c_str())) == 0
                    ? 0
                    : errno;
      failed_step = "cannot replace the manifest: ";
    }
    if (failure == 0) {
      break;
    }
    unlink(temporary.c_str());
    if ((failure == ENOSPC || failure == EDQUOT) && !released_reserve) {
      // The one use of the space kept back for this: the manifest that says the
      // disk is full has to be written onto a full disk. Nothing else may take
      // it: the recorder stops storing first, and a store that is already
      // running ends before the space comes back.
      released_reserve = true;
      std::int64_t unset = 0;
      room_deadline_ns_.compare_exchange_strong(
          unset, SteadyNowNs() + static_cast<std::int64_t>(options_.room_wait_ms) * 1'000'000);
      const std::string reason =
          "the disk is full, so the manifest is written into the space kept back for it";
      StopForDiskFull(reason);
      { const std::lock_guard<std::mutex> store_lock(store_mutex_); }
      // This manifest was built before the reason existed, and it may be the last.
      Manifest amended = manifest;
      if (std::find(amended.incomplete.begin(), amended.incomplete.end(), reason) ==
          amended.incomplete.end()) {
        amended.incomplete.push_back(reason);
      }
      text = ManifestToJson(amended);
      unlink((options_.directory + "/reserve.bin").c_str());
      Trace("reserve-released");
      continue;
    }
    if ((failure == ENOSPC || failure == EDQUOT) && released_reserve &&
        SteadyNowNs() < room_deadline_ns_.load()) {
      std::this_thread::sleep_for(kRoomRetryWait);
      continue;
    }
    error = std::string(failed_step) + std::strerror(failure);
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
  std::vector<std::shared_ptr<Stream>> gone;
  {
    const std::lock_guard<std::mutex> lock(mutex_);
    for (const auto& stream : sealed) {
      if (stream->retired.exchange(true)) {
        continue;
      }
      {
        const std::lock_guard<std::mutex> record_lock(stream->mutex);
        retired_records_.push_back(stream->final_record);
      }
      // From one list to the other under one lock: `Release` looks for the
      // streams of a process in both, and one it finds in neither would be a
      // process that never claimed a ring.
      streams_.erase(std::remove(streams_.begin(), streams_.end(), stream), streams_.end());
      retired_streams_.push_back(stream);
      gone.push_back(stream);
    }
  }
  for (const auto& stream : gone) {
    // The mapping stays, header only, for `unserved_threads` (see
    // UnservedReasons). A file that is still mapped keeps its blocks after the
    // unlink, and on a volume that has just filled up those are the blocks the
    // last manifest needs.
    stream->KeepHeaderOnly();
    if (WordsAreFinal(*stream)) {
      // Best effort: a ring that stays whole costs only the volume's blocks. The
      // result is kept because GCC does not take a void cast of `truncate`.
      [[maybe_unused]] const int cut =
          truncate(stream->ring_path.c_str(), static_cast<off_t>(kRingHeaderBytes));
    }
    unlink(stream->ring_path.c_str());
    Trace("ring-unlinked:" + std::to_string(stream->number));
  }
}

// True when no thread writes a word of this ring any more, so that the words
// can be given back to the volume. A thread that ended, gave up waiting or whose
// process is gone writes none; one that is still running when its stream was
// sealed for a full disk or a damaged ring may, and a store into a block that
// is gone would end its page.
bool Recorder::WordsAreFinal(Stream& stream) {
  const std::lock_guard<std::mutex> lock(stream.mutex);
  const StreamState state = stream.final_record.state;
  return state == StreamState::kEnded || state == StreamState::kProducerGone ||
         state == StreamState::kGaveUp;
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
      } else {
        Trace("synced:" + file->path);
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
      Trace("before-manifest");
      const Manifest manifest = BuildManifest(false, &sealed);
      std::string error;
      if (WriteManifestFile(manifest, error)) {
        Trace("manifest-durable");
        // A stream sealed since the sync above has chunks the manifest lists, and
        // the ring that still holds their words goes next: the chunks reach the
        // drive first, so a power cut finds the words in one place or the other.
        SyncFiles();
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
      if (!stream->view.attached() || stream->sealed.load() || stream->faulted.load()) {
        continue;
      }
      // A page can shorten its own ring file; the ring is then no longer one the
      // recorder can read, and finding out here is cheaper than by the fault.
      struct stat info {};
      if (stat(stream->ring_path.c_str(), &info) == 0 &&
          static_cast<std::size_t>(info.st_size) < stream->map_bytes) {
        if (!stream->faulted.exchange(true)) {
          AddReason("stream " + std::to_string(stream->number) +
                    ": its ring file was shortened, so the words after the last ones stored are "
                    "lost");
        }
        continue;
      }
      static_cast<void>(Touch(*stream, [&] { RingConsumer(stream->view).Beat(now); }));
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
      if (!stream->sealed.load() && HasClaim(*stream)) {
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
  // Rings nobody claimed are closed to a late claim first, so that what is left
  // is the streams, and the pass below stores every finished word of them.
  RetireUnclaimed(Streams());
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
  const bool any_stream =
      !retired_streams_.empty() || !retired_records_.empty() ||
      std::any_of(streams.begin(), streams.end(), [](const std::shared_ptr<Stream>& stream) {
        return stream->claimed_seen.load();
      });
  if (!any_stream) {
    AddReason(
        "no page thread claimed a ring, so the recording holds no stream: nothing was recorded");
  }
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
    Trace("manifest-durable");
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
