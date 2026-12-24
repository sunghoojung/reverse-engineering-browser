#ifndef REB_RECORDER_HPP_
#define REB_RECORDER_HPP_

// The recorder: it owns every ring file of a recording, drains them through its
// own mappings into chunk files, seals streams whose producer is gone, and
// writes the manifest (protocol/native-recording-stream-v1.md). Page threads
// store into the rings and never wait for anything but room in them, so the
// recording survives any page process and the browser that started it.
//
// services/recorder wraps this class in a process with a control socket.

#include <atomic>
#include <condition_variable>
#include <cstdint>
#include <functional>
#include <map>
#include <memory>
#include <mutex>
#include <set>
#include <string>
#include <thread>
#include <vector>

#include "components/reverse_engineering_browser/common/native_recording_protocol.h"
#include "reb/artifact.hpp"
#include "reb/recording_format.hpp"

namespace reb::recording {

namespace detail {
struct Stream;
struct SyncFile;
}  // namespace detail

struct RecorderOptions final {
  // The recording folder (`recording/` of the session). Created user-only.
  std::string directory;
  std::uint64_t session_id = 0;
  std::uint64_t main_ring_words = std::uint64_t{1} << 22;    // 32 MiB
  std::uint64_t worker_ring_words = std::uint64_t{1} << 19;  // 4 MiB
  // The recorder stops cleanly, and says so, when storing more would leave less
  // than this free on the volume: the artifact receiver's reserve, so one
  // reserve covers both stores (protocol/native-recording-stream-v1.md).
  std::uint64_t disk_reserve_bytes = kDefaultArtifactDiskReserveBytes;
  std::uint32_t max_rings = 1024;
  std::uint32_t group_commit_ms = 250;
  std::uint32_t heartbeat_ms = 100;
  // The longest the drain sleeps when nothing is waiting. A ring of 4 MiB
  // holds a few milliseconds of a fast producer, so this stays small.
  std::uint32_t idle_sleep_max_us = 4000;
  // How long `Finish` waits for producers that are still alive to end. The wait
  // is over with the last of them. On a busy machine the processes of background
  // tabs, which run at a low priority, outlived their browser by more than three
  // seconds, and their streams read as not whole. The launcher ends a recorder
  // after 60 seconds, which leaves the rest of them for the last words.
  std::uint32_t end_grace_ms = 20000;
  // How long the last manifest keeps trying when the volume refuses it for room
  // after the reserve was handed back: a file system gives the blocks of a
  // removed file back when a later transaction commits (APFS took up to three
  // seconds for it), not at the unlink.
  std::uint32_t room_wait_ms = 10000;
  // F_FULLFSYNC on macOS, which reaches the drive; fsync elsewhere. Off only for
  // tests that measure what the commit costs.
  bool full_sync = true;
  // For tests: told, from the commit thread, of each step whose order is a rule
  // of durability ("before-manifest", "synced:<chunk file>",
  // "manifest-durable", "reserve-released", "ring-unlinked:<stream>"). Empty in
  // service.
  std::function<void(const std::string&)> trace;
  // For tests: called from the drain thread, outside the fault guard, with the
  // stream number, just before a batch of words is read from a ring. A test
  // shortens the ring file here, so the read faults for certain. Empty in service.
  std::function<void(std::uint64_t)> before_read;
  // Stands for rename(2) where the manifest replaces its older self, so that a
  // test can make the volume refuse exactly that step. Null: the real one.
  std::function<int(const char*, const char*)> rename;
};

struct GrantedRing final {
  std::uint64_t stream_number = 0;
  std::uint64_t capacity_words = 0;
  RingRole role{};
  // Read and write, for the caller to send and then close.
  int descriptor = -1;
};

struct RecorderCounters final {
  std::uint64_t rings_granted = 0;
  std::uint64_t rings_claimed = 0;
  std::uint64_t streams_sealed = 0;
  std::uint64_t words_stored = 0;
  bool disk_full = false;
  bool ending = false;
};

struct RecorderResult final {
  // Every stream is sealed and the manifest says so.
  bool closed = false;
  bool disk_full = false;
  std::uint64_t streams = 0;
  std::uint64_t words = 0;
  // Streams in a state a reader cannot call whole, and the list of reasons.
  std::uint64_t streams_not_whole = 0;
  std::vector<std::string> incomplete;
};

class Recorder final {
 public:
  explicit Recorder(RecorderOptions options);
  Recorder(const Recorder&) = delete;
  Recorder& operator=(const Recorder&) = delete;
  ~Recorder();

  // Creates the folder, adopts rings a previous recorder left (a recorder that
  // died, or one stopped before its producers), and starts the drain and
  // commit threads. Raises the descriptor limit the streams need, or limits the
  // rings to what it allows and says so in the manifest.
  [[nodiscard]] bool Start(std::string& error);

  // Creates rings for one page process. Thread safe. Never blocks on a page.
  [[nodiscard]] RecorderStatus Grant(std::uint64_t owner,
                                     std::uint32_t main_rings,
                                     std::uint32_t worker_rings,
                                     std::vector<GrantedRing>& granted);
  // The owner is gone: drops its rings that no thread claimed. One that ended
  // with none claimed is a reason the recording is incomplete, unless the browser
  // says it put no page in the process (`unused`).
  void Release(std::uint64_t owner, bool unused);
  // The browser is about to configure the page process `process_id` (0: not
  // known yet) as `owner`. The manifest lists it from now on, and one that is
  // never granted a ring is a reason the recording is incomplete. kStopped once
  // the recorder ends, kLimit when it already lists more processes than it can.
  [[nodiscard]] RecorderStatus Announce(std::uint64_t owner, std::uint32_t process_id);

  [[nodiscard]] RecorderCounters Counters() const;
  [[nodiscard]] bool disk_full() const noexcept { return disk_full_.load(); }

  // Ends the recording: no more grants, every finished word drained, streams
  // whose producers are gone sealed, producers still alive given the grace to
  // end, then the final sync and manifest. Call once.
  [[nodiscard]] RecorderResult Finish();

 private:
  friend struct detail::Stream;

  std::shared_ptr<detail::Stream> CreateRing(std::uint64_t owner,
                                             RingRole role,
                                             std::uint64_t capacity,
                                             std::string& error,
                                             int& descriptor);
  void AdoptRings();
  void DrainLoop();
  void SyncLoop();
  void HeartbeatLoop();
  // One pass over every stream; true when it moved a word or sealed a stream.
  bool DrainPass(bool check_liveness);
  bool DrainStream(detail::Stream& stream, bool check_liveness);
  bool StoreWords(detail::Stream& stream, std::uint64_t to);
  // The batch copied out of a ring under the fault guard, then hashed and written
  // outside it. Drain thread only.
  std::vector<std::uint64_t> staging_;
  void PublishChunks(detail::Stream& stream);
  // Whether `bytes` more can be stored and leave the disk reserve free, asked of
  // the volume each time: another writer can take the space at any moment.
  bool HasSpaceFor(std::uint64_t bytes);
  void SealStream(detail::Stream& stream, StreamState state);
  // Reads or writes the ring of `stream` inside `work`. A page that truncated
  // its ring file faults there: the stream is then sealed as lost, with the
  // reason, and false is returned. See fault_guard.hpp.
  bool Touch(detail::Stream& stream, const std::function<void()>& work);
  // Whether a thread has claimed the ring, as far as the recorder can tell.
  bool HasClaim(detail::Stream& stream);
  void RaiseDescriptorLimit();
  // Keeps a ring nobody has claimed from being claimed later: true when it is
  // closed to claims now. A ring a thread claimed first is a stream, and is
  // left alone.
  bool RetireIfFree(detail::Stream& stream);
  void RetireUnclaimed(const std::vector<std::shared_ptr<detail::Stream>>& streams);
  // "N threads of process P found no free ring": summed from every ring the
  // recorder has mapped, the sealed ones included, because a thread can say so
  // after its process's first stream ended.
  [[nodiscard]] std::vector<std::string> UnservedReasons() const;
  // The processes the browser announced, and the reason for each that was never
  // granted a ring. Neither is kept as a reason of its own: a process that is
  // granted rings later stops being one.
  // `running_only` leaves out the processes that ended: a ringless one that
  // ended keeps its reason as a sticky one (`Release`).
  [[nodiscard]] std::vector<ProcessRecord> ProcessRecords(bool running_only) const;
  // The record of `owner`, made if there is none. A process that ended and is
  // named again is a new one with no rings. mutex_ held.
  ProcessRecord& BeginProcessLocked(std::uint64_t owner);
  [[nodiscard]] static std::vector<std::string> ProcessReasons(
      const std::vector<ProcessRecord>& processes);
  void Trace(const std::string& step) const;
  void StopForDiskFull(const std::string& reason);
  // Tells every producer the recorder stores nothing more (recorder state 1).
  void SayStopped();
  void AddReason(const std::string& reason);
  std::vector<std::shared_ptr<detail::Stream>> Streams() const;
  Manifest BuildManifest(bool closed, std::vector<std::shared_ptr<detail::Stream>>* sealed) const;
  [[nodiscard]] bool WriteManifestFile(const Manifest& manifest, std::string& error);
  void SyncFiles();
  [[nodiscard]] static bool WordsAreFinal(detail::Stream& stream);
  [[nodiscard]] bool StoreOneWord(detail::Stream& stream, std::uint64_t word);
  void RetireStreams(const std::vector<std::shared_ptr<detail::Stream>>& sealed);
  [[nodiscard]] std::uint64_t FreeBytes() const;
  void Log(const std::string& line) const;

  RecorderOptions options_;
  std::string rings_directory_;
  mutable std::mutex mutex_;  // streams_, reasons_, next_stream_
  // `recorder.lock` in the recording folder, locked for as long as this recorder
  // lives: the kernel drops the lock however the recorder ends, so a reader that
  // can take it knows no recorder runs over the folder (capture clear refuses
  // otherwise), and a second recorder over the same folder cannot start.
  int lock_descriptor_ = -1;
  std::vector<std::shared_ptr<detail::Stream>> streams_;
  std::vector<StreamRecord> retired_records_;  // sealed streams whose ring is gone
  // The page processes the browser announced or granted rings to, by owner.
  std::map<std::uint64_t, ProcessRecord> processes_;
  // The owners among them that the browser released: their process is over.
  std::set<std::uint64_t> ended_processes_;
  // Sealed streams whose ring file is gone, or about to go, but whose mapping the
  // recorder keeps, so that what a page writes into it afterwards is still read.
  // Every stream of a process is in this list or in `streams_`, never in neither.
  std::vector<std::shared_ptr<detail::Stream>> retired_streams_;
  // The chunks, with their digests, that an earlier recorder's last manifest
  // listed for each stream it was still storing. A recorder started again
  // trusts the digest of a sealed chunk the manifest lists instead of reading
  // the chunk back: the files can hold tens of GB, and a producer gives up when
  // nothing is drained for 30 seconds. Only the open chunk and the few chunks
  // sealed since that manifest are read, and a chunk damaged in between still
  // fails the verifier, because the digest is the one from when it was written,
  // never one taken from what the drive holds now.
  std::map<std::uint64_t, std::vector<ChunkRecord>> previous_chunks_;
  std::set<std::string> reasons_;
  std::uint64_t next_stream_ = 1;
  // Set when the descriptor limit holds `max_rings` below what was asked.
  std::string limit_note_;

  // Held by every store of words into a chunk file, and taken for a moment by
  // the manifest writer before it gives the reserve back (see WriteManifestFile).
  std::mutex store_mutex_;
  std::mutex sync_mutex_;
  std::vector<std::shared_ptr<detail::SyncFile>> sync_files_;

  std::atomic<bool> ending_{false};
  std::atomic<bool> stop_drain_{false};
  std::atomic<bool> stop_sync_{false};
  std::atomic<bool> stop_heartbeat_{false};
  std::atomic<bool> disk_full_{false};
  // When the manifest stops being retried for room, as steady-clock nanoseconds:
  // set once, by the first write that had to give the reserve back, and shared by
  // every later write, so that the whole stop is bounded and not each attempt
  // of it. Zero until then.
  std::atomic<std::int64_t> room_deadline_ns_{0};
  std::atomic<bool> manifest_dirty_{true};
  std::atomic<std::uint64_t> words_stored_{0};
  std::atomic<std::uint64_t> streams_sealed_{0};
  std::atomic<std::uint64_t> rings_granted_{0};
  std::thread drain_thread_;
  std::thread sync_thread_;
  std::thread heartbeat_thread_;
  std::mutex wake_mutex_;
  std::condition_variable wake_;
  bool started_ = false;
};

}  // namespace reb::recording

#endif  // REB_RECORDER_HPP_
