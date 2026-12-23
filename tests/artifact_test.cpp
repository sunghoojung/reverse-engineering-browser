#include <sys/stat.h>
#include <sys/statvfs.h>
#include <unistd.h>

#include <cerrno>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <sstream>
#include <string>
#include <string_view>
#include <utility>

#include "reb/artifact.hpp"

namespace {

// Commits fsync the manifest; failing those calls drives the rollback paths.
// The test needs ordering, not durability, so every other call succeeds.
ino_t g_failing_inode = 0;
int g_failures_left = 0;
// What fstatvfs reports for the store's volume, so the disk reserve paths run
// against known free space: bytes available, or a failed read.
std::uint64_t g_free_bytes = 1ULL << 40;
bool g_free_space_fails = false;

int failures = 0;

void Expect(const bool condition, const std::string_view message) {
  if (!condition) {
    std::cerr << message << '\n';
    ++failures;
  }
}

std::string Frame(const std::uint64_t artifact_id,
                  const std::string& content,
                  const bool sensitive = false,
                  const std::uint64_t declared_size = 0) {
  reb::ArtifactHeader header;
  header.session_id = 7;
  header.artifact_id = artifact_id;
  const std::string url = "https://fixture.test/" + std::to_string(artifact_id);
  const std::string mime = sensitive ? "text/plain" : "text/javascript";
  if (sensitive) {
    header.kind = reb::ArtifactKind::kCanvasDataUrl;
    header.capture_origin = reb::ArtifactCaptureOrigin::kCanvasToDataUrl;
    header.flags = reb::kArtifactFlagSensitive;
    header.creator_event_id = 3;
  } else {
    header.kind = reb::ArtifactKind::kJavaScript;
  }
  header.content_size = declared_size != 0 ? declared_size : content.size();
  header.url_size = static_cast<std::uint32_t>(url.size());
  header.mime_type_size = static_cast<std::uint32_t>(mime.size());
  std::string frame(reinterpret_cast<const char*>(&header), sizeof(header));
  return frame + url + mime + content;
}

reb::ArtifactReceiverLimits Limits() {
  reb::ArtifactReceiverLimits limits;
  limits.expected_session_id = 7;
  return limits;
}

// Serves exactly one frame. A socket blocks on a read past the frame while the
// sender waits for the acknowledgment, so any such read is recorded.
class FrameBuffer final : public std::streambuf {
 public:
  explicit FrameBuffer(std::string frame) : frame_(std::move(frame)) {
    setg(frame_.data(), frame_.data(), frame_.data() + frame_.size());
  }
  [[nodiscard]] bool ReadPastFrame() const noexcept { return read_past_frame_; }

 protected:
  int_type underflow() override {
    read_past_frame_ = true;
    return traits_type::eof();
  }

 private:
  std::string frame_;
  bool read_past_frame_ = false;
};

reb::ArtifactReceiveStatus Receive(reb::ArtifactReceiver& receiver, const std::string& frame) {
  std::istringstream stream(frame);
  return receiver.ReceiveOne(stream);
}

std::uintmax_t BlobBytes(const std::filesystem::path& store) {
  std::uintmax_t total = 0;
  for (const auto& entry : std::filesystem::directory_iterator(store / "blobs")) {
    total += entry.file_size();
  }
  return total;
}

std::size_t Lines(const std::filesystem::path& manifest) {
  std::ifstream input(manifest);
  std::size_t count = 0;
  for (std::string line; std::getline(input, line);) {
    ++count;
  }
  return count;
}

bool ContainsText(const std::string& text, const std::string_view needle) {
  return text.find(needle) != std::string::npos;
}

void CheckFraming() {
  const std::filesystem::path store =
      std::filesystem::temp_directory_path() / ("reb-artifact-framing-" + std::to_string(getpid()));
  std::filesystem::remove_all(store);
  {
    reb::ArtifactReceiver receiver(store, Limits());
    std::istringstream stream(Frame(1, std::string(512, 'c'), true) + Frame(2, "two();") +
                              Frame(3, std::string(2048, 'x')) + Frame(2, "again();") +
                              Frame(4, "four();") + std::string(128, '\0'));
    using Status = reb::ArtifactReceiveStatus;
    for (const Status expected : {Status::kSensitiveCaptureDisabled, Status::kAccepted,
                                  Status::kAccepted, Status::kConflict, Status::kAccepted}) {
      Expect(receiver.ReceiveOne(stream) == expected, "valid frame status in a shared stream");
      Expect(receiver.StreamPosition() == reb::ArtifactStreamPosition::kFrameBoundary,
             "a valid rejected frame is consumed to its end");
    }
    Expect(receiver.ReceiveOne(stream) == Status::kInvalid &&
               receiver.StreamPosition() == reb::ArtifactStreamPosition::kUnsynchronized,
           "an invalid header leaves the stream unsynchronized");
    Expect(Receive(receiver, Frame(5, "", false, 32ULL * 1024 * 1024)) == Status::kInvalid &&
               receiver.StreamPosition() == reb::ArtifactStreamPosition::kUnsynchronized,
           "content that ends before its declared size leaves the stream unsynchronized");
    Expect(Lines(store / "manifest.jsonl") == 3,
           "only accepted frames are recorded, with no artifact size limit");
    FrameBuffer rejected(Frame(6, std::string(4096, 'y'), true));
    std::istream rejected_stream(&rejected);
    Expect(receiver.ReceiveOne(rejected_stream) == Status::kSensitiveCaptureDisabled &&
               receiver.StreamPosition() == reb::ArtifactStreamPosition::kFrameBoundary &&
               !rejected.ReadPastFrame(),
           "a discarded frame is consumed without reading past its end");
  }
  std::filesystem::remove_all(store);
}

void CheckManifestRollback() {
  const std::filesystem::path store = std::filesystem::temp_directory_path() /
                                      ("reb-artifact-rollback-" + std::to_string(getpid()));
  const std::filesystem::path manifest = store / "manifest.jsonl";
  std::filesystem::remove_all(store);
  using Status = reb::ArtifactReceiveStatus;
  {
    reb::ArtifactReceiver receiver(store, Limits());
    Expect(Receive(receiver, Frame(1, "one();")) == Status::kAccepted, "first accepted");
    const auto manifest_size = std::filesystem::file_size(manifest);
    struct stat metadata {};
    Expect(stat(manifest.c_str(), &metadata) == 0, "manifest inode");
    g_failing_inode = metadata.st_ino;

    // The record reached the file but was not durable: it is cut back and the
    // blob created for it is removed, so nothing unacknowledged remains.
    g_failures_left = 1;
    Expect(Receive(receiver, Frame(2, "two();")) == Status::kIoError &&
               ContainsText(receiver.LastError(), "rolled back"),
           "a failed manifest fsync is rolled back");
    Expect(receiver.StreamPosition() == reb::ArtifactStreamPosition::kFrameBoundary,
           "a commit failure still consumed the frame");
    Expect(std::filesystem::file_size(manifest) == manifest_size, "no record bytes remain");
    Expect(receiver.StoredBytes() == BlobBytes(store) && BlobBytes(store) == 6,
           "the new blob is retired and uncounted");
    Expect(Receive(receiver, Frame(2, "two();")) == Status::kAccepted,
           "a rolled-back identifier stays available");
    Expect(Lines(manifest) == 2 && receiver.StoredBytes() == BlobBytes(store),
           "bookkeeping matches the store after recovery");

    // The rollback itself cannot be made durable: the store refuses further
    // frames rather than appending after an unknown file.
    g_failures_left = 1000;
    Expect(Receive(receiver, Frame(3, "three();")) == Status::kIoError &&
               ContainsText(receiver.LastError(), "refusing further artifacts"),
           "an unrecoverable manifest failure is reported");
    g_failures_left = 0;
    Expect(receiver.StoredBytes() == BlobBytes(store),
           "a blob that may be referenced stays and stays counted");
    Expect(Receive(receiver, Frame(4, "four();")) == Status::kIoError &&
               receiver.StreamPosition() == reb::ArtifactStreamPosition::kFrameBoundary,
           "a failed store answers every later frame without reading it as evidence");
  }
  g_failing_inode = 0;
  {
    reb::ArtifactReceiver reopened(store, Limits());
    Expect(reopened.StoredBytes() == BlobBytes(store) && reopened.RecoveredManifestBytes() == 0,
           "a restart counts what is on disk");
    Expect(Receive(reopened, Frame(3, "three();")) == Status::kAccepted && Lines(manifest) == 3,
           "capture resumes after a restart");
  }
  std::filesystem::remove_all(store);
}

// A canvas readback names the record that made it and no execution context. A
// receiver that starts again over a store with one reads every record it wrote.
void CheckCanvasReopens() {
  const std::filesystem::path store =
      std::filesystem::temp_directory_path() / ("reb-artifact-canvas-" + std::to_string(getpid()));
  std::filesystem::remove_all(store);
  using Status = reb::ArtifactReceiveStatus;
  auto limits = Limits();
  limits.allow_sensitive = true;
  const std::string image = "data:image/png;base64,AA==";
  {
    reb::ArtifactReceiver receiver(store, limits);
    Expect(Receive(receiver, Frame(1, image, true)) == Status::kAccepted, "canvas accepted");
  }
  try {
    reb::ArtifactReceiver reopened(store, limits);
    Expect(Receive(reopened, Frame(1, image, true)) == Status::kConflict &&
               Receive(reopened, Frame(2, "two();")) == Status::kAccepted,
           "a store with a canvas image goes on after a restart");
  } catch (const std::exception& error) {
    Expect(false, error.what());
  }
  std::filesystem::remove_all(store);
}

std::string Open(const std::uint64_t artifact_id, const bool request_body = false) {
  std::string frame = Frame(artifact_id, "");
  reb::ArtifactHeader header;
  std::memcpy(&header, frame.data(), sizeof(header));
  header.protocol_version = reb::kArtifactStreamProtocolVersion;
  header.content_size = 0;
  if (request_body) {
    header.kind = reb::ArtifactKind::kRequestBody;
    header.capture_origin = reb::ArtifactCaptureOrigin::kNetworkRequest;
    header.flags = reb::kArtifactFlagSensitive;
  }
  std::memcpy(frame.data(), &header, sizeof(header));
  return frame;
}

std::string Chunk(const reb::ArtifactStreamOp op,
                  const std::uint64_t artifact_id,
                  const std::string& data = "",
                  const std::uint64_t value = 0,
                  const std::uint64_t content_size = 0,
                  const std::uint8_t digest_byte = 0) {
  reb::ArtifactStreamFrame frame;
  frame.op = op;
  frame.data_size = static_cast<std::uint32_t>(data.size());
  frame.session_id = 7;
  frame.artifact_id = artifact_id;
  frame.value = value;
  frame.content_size = content_size;
  frame.expected_sha256.fill(digest_byte);
  return std::string(reinterpret_cast<const char*>(&frame), sizeof(frame)) + data;
}

std::string ManifestLine(const std::filesystem::path& manifest, const std::uint64_t artifact_id) {
  std::ifstream input(manifest);
  const std::string needle = "\"artifact_id\":\"" + std::to_string(artifact_id) + "\"";
  for (std::string line; std::getline(input, line);) {
    if (ContainsText(line, needle)) {
      return line;
    }
  }
  return {};
}

std::string Field(const std::string& line, const std::string& name) {
  const std::string key = "\"" + name + "\":";
  const auto at = line.find(key);
  if (at == std::string::npos) {
    return {};
  }
  const auto begin = at + key.size() + (line[at + key.size()] == '"' ? 1 : 0);
  return line.substr(begin, line.find_first_of("\",}", begin) - begin);
}

void CheckStreams() {
  const std::filesystem::path store =
      std::filesystem::temp_directory_path() / ("reb-artifact-streams-" + std::to_string(getpid()));
  const std::filesystem::path manifest = store / "manifest.jsonl";
  std::filesystem::remove_all(store);
  using Op = reb::ArtifactStreamOp;
  using Status = reb::ArtifactReceiveStatus;
  const auto part = [&](const std::uint64_t id) {
    return std::filesystem::exists(store / ("artifact-" + std::to_string(id) + ".part"));
  };
  {
    auto limits = Limits();
    limits.allow_sensitive = true;
    reb::ArtifactReceiver receiver(store, limits);
    // Two interleaved streams, a checkpoint of the first and both ends.
    std::istringstream stream(Open(10) + Open(11) + Chunk(Op::kData, 10, "ab") +
                              Chunk(Op::kData, 11, "xy") + Chunk(Op::kData, 10, "c") +
                              Chunk(Op::kCheckpoint, 10, "", 12, 3) + Chunk(Op::kData, 10, "de") +
                              Chunk(Op::kEnd, 11, "", 0, 2) + Chunk(Op::kEnd, 10, "", 0, 5));
    for (std::size_t frame = 0; frame < 9; ++frame) {
      Expect(receiver.ReceiveOne(stream) == Status::kAccepted &&
                 receiver.StreamPosition() == reb::ArtifactStreamPosition::kFrameBoundary &&
                 receiver.ProtocolVersion() == reb::kArtifactStreamProtocolVersion,
             "interleaved stream frame accepted at a boundary: " + receiver.LastError());
      Expect(frame != 5 || receiver.LastArtifactId() == 12, "a checkpoint names its snapshot");
    }
    Expect(Field(ManifestLine(manifest, 10), "byte_size") == "5" &&
               Field(ManifestLine(manifest, 11), "byte_size") == "2" &&
               Field(ManifestLine(manifest, 12), "byte_size") == "3" && receiver.OpenStreams() == 0,
           "each stream and the snapshot publish their own byte count");
    Expect(Receive(receiver, Frame(13, "abcde")) == Status::kAccepted &&
               receiver.ProtocolVersion() == reb::kArtifactProtocolVersion &&
               Field(ManifestLine(manifest, 13), "sha256") ==
                   Field(ManifestLine(manifest, 10), "sha256"),
           "a streamed body digests exactly like the same whole frame");
    Expect(Receive(receiver, Frame(14, "abc")) == Status::kAccepted &&
               Field(ManifestLine(manifest, 14), "sha256") ==
                   Field(ManifestLine(manifest, 12), "sha256"),
           "a checkpoint digests the bytes it published");

    // A request body's creator record follows in its end frame.
    std::istringstream deferred(Open(20, true) + Chunk(Op::kData, 20, "{}") +
                                Chunk(Op::kEnd, 20, "", 0, 2) + Open(21, true) +
                                Chunk(Op::kData, 21, "{}") + Chunk(Op::kEnd, 21, "", 99, 2));
    Expect(receiver.ReceiveOne(deferred) == Status::kAccepted &&
               receiver.ReceiveOne(deferred) == Status::kAccepted &&
               receiver.ReceiveOne(deferred) == Status::kInvalid && !part(20),
           "an end without the deferred creator is refused");
    Expect(receiver.ReceiveOne(deferred) == Status::kAccepted &&
               receiver.ReceiveOne(deferred) == Status::kAccepted &&
               receiver.ReceiveOne(deferred) == Status::kAccepted &&
               Field(ManifestLine(manifest, 21), "creator_event_id") == "99",
           "the end frame names the request body's creator record");

    // Refusals keep the connection at a frame boundary.
    std::istringstream refusals(
        Open(30) + Chunk(Op::kData, 30, std::string(1000, 'a')) +
        Chunk(Op::kData, 30, std::string(100, 'b')) + Chunk(Op::kCheckpoint, 30, "", 34, 5) +
        Chunk(Op::kData, 30, "c") + Open(31) + Chunk(Op::kData, 31, "d") +
        Chunk(Op::kEnd, 31, "", 0, 1, 0xab) + Open(32) + Chunk(Op::kData, 32, "e") +
        Chunk(Op::kAbort, 32) + Chunk(Op::kData, 32, "f") + Chunk(Op::kEnd, 33, "", 0, 0) +
        Open(10));
    for (const Status expected :
         {Status::kAccepted, Status::kAccepted, Status::kAccepted, Status::kInvalid,
          Status::kInvalid, Status::kAccepted, Status::kAccepted, Status::kInvalid,
          Status::kAccepted, Status::kAccepted, Status::kAccepted, Status::kInvalid,
          Status::kInvalid, Status::kConflict}) {
      Expect(receiver.ReceiveOne(refusals) == expected &&
                 receiver.StreamPosition() == reb::ArtifactStreamPosition::kFrameBoundary,
             "stream refusal keeps the boundary: " + receiver.LastError());
    }
    Expect(!part(30) && !part(31) && !part(32) && ManifestLine(manifest, 30).empty() &&
               ManifestLine(manifest, 31).empty() && ManifestLine(manifest, 32).empty(),
           "refused, mismatched and aborted streams publish nothing and leave no file");

    {
      // An abort says why nothing is lost, and the receiver checks it against
      // the bytes: only an empty stream is empty, and only bytes the store
      // already has are stored. Every other one is named.
      const auto reason = [](const reb::ArtifactStreamAbortReason value) {
        return static_cast<std::uint64_t>(value);
      };
      const std::uint64_t empty = reason(reb::ArtifactStreamAbortReason::kNothingToStore);
      const std::uint64_t stored = reason(reb::ArtifactStreamAbortReason::kAlreadyStored);
      const reb::ArtifactReceiverStats before = receiver.Stats();
      std::istringstream aborts(
          Open(50) + Chunk(Op::kData, 50, "twice") + Chunk(Op::kEnd, 50, "", 0, 5) + Open(51) +
          Chunk(Op::kData, 51, "twice") + Chunk(Op::kAbort, 51, "", stored) + Open(52) +
          Chunk(Op::kAbort, 52, "", empty) + Open(53) + Chunk(Op::kData, 53, "never stored") +
          Chunk(Op::kAbort, 53, "", stored) + Open(54) + Chunk(Op::kData, 54, "not empty") +
          Chunk(Op::kAbort, 54, "", empty) + Open(55) + Chunk(Op::kAbort, 55));
      while (aborts.peek() != std::char_traits<char>::eof()) {
        Expect(receiver.ReceiveOne(aborts) == Status::kAccepted,
               "abort reasons: " + receiver.LastError());
      }
      const reb::ArtifactReceiverStats after = receiver.Stats();
      Expect(after.streams_aborted - before.streams_aborted == 5 &&
                 after.streams_aborted_empty == 1 && after.streams_aborted_stored == 1,
             "only the checked claims are counted as losing nothing");
      const auto& named = receiver.AbortedStreams();
      Expect(named.size() == 4 && named[1].artifact_id == 53 && named[1].bytes == 12 &&
                 named[2].artifact_id == 54 && named[3].artifact_id == 55 && named[3].bytes == 0,
             "every unproven abort is named");
    }

    // An open stream holds its file until it publishes; a closed connection
    // abandons it.
    std::istringstream abandoned(Open(40) + Chunk(Op::kData, 40, std::string(512, 'z')));
    Expect(receiver.ReceiveOne(abandoned) == Status::kAccepted &&
               receiver.ReceiveOne(abandoned) == Status::kAccepted && part(40),
           "an open stream holds its file");
    receiver.AbandonStreams();
    Expect(!part(40) && receiver.OpenStreams() == 0 && receiver.Stats().streams_abandoned == 1,
           "abandoned streams are removed and counted");
    {
      // The stop record's ledger: every opened stream is published, aborted,
      // abandoned, still open, or dropped after a refusal, and the last kind
      // is never negative. Streams 30 and 31 were refused, 32 aborted, 40
      // abandoned, and the deferred and published streams above finished.
      const reb::ArtifactReceiverStats ledger = receiver.Stats();
      const std::uint64_t accounted = ledger.streams_finished + ledger.streams_aborted +
                                      ledger.streams_abandoned + receiver.OpenStreams();
      Expect(ledger.streams_aborted == 6 && ledger.streams_finished >= 4 &&
                 ledger.streams_opened >= accounted + 2,
             "stream counters: aborted, finished and refused-drop streams are counted apart");
    }

    Expect(
        Receive(receiver, Chunk(Op::kData, 41, std::string(70 * 1024, 'q'))) == Status::kInvalid &&
            receiver.StreamPosition() == reb::ArtifactStreamPosition::kUnsynchronized,
        "a chunk past 64 KiB is not read");
    std::string sized = Open(42);
    reinterpret_cast<reb::ArtifactHeader*>(sized.data())->content_size = 1;
    Expect(Receive(receiver, sized) == Status::kInvalid, "an open header declares no size");
  }
  {
    // A store that failed answers a checkpoint under the snapshot's ID, as the
    // writer expects, so the refusal is not mistaken for a lost connection.
    const std::filesystem::path failed_store = store / "failed";
    reb::ArtifactReceiver failed(failed_store, Limits());
    const auto failed_manifest = failed_store / "manifest.jsonl";
    Expect(Receive(failed, Frame(1, "one();")) == Status::kAccepted &&
               Receive(failed, Open(50)) == Status::kAccepted &&
               Receive(failed, Chunk(Op::kData, 50, "ab")) == Status::kAccepted,
           "store with an open stream before its failure");
    struct stat metadata {};
    Expect(stat(failed_manifest.c_str(), &metadata) == 0, "failed store manifest inode");
    g_failing_inode = metadata.st_ino;
    g_failures_left = 1000;
    Expect(Receive(failed, Frame(2, "two();")) == Status::kIoError,
           "the store fails on an unrecoverable manifest append");
    g_failures_left = 0;
    g_failing_inode = 0;
    Expect(Receive(failed, Chunk(Op::kCheckpoint, 50, "", 60, 2)) == Status::kIoError &&
               failed.LastArtifactId() == 60,
           "a failed store refuses a checkpoint under the snapshot's ID");
  }
  {
    auto limits = Limits();
    limits.allow_sensitive = true;
    reb::ArtifactReceiver checkpoints(store / "checkpoints", limits);
    Expect(Receive(checkpoints, Frame(1, "one();")) == Status::kAccepted &&
               Receive(checkpoints, Open(70)) == Status::kAccepted &&
               Receive(checkpoints, Chunk(Op::kData, 70, "ab")) == Status::kAccepted,
           "checkpoint fixture");
    Expect(Receive(checkpoints, Chunk(Op::kCheckpoint, 70, "", 1, 2)) == Status::kConflict &&
               checkpoints.OpenStreams() == 1,
           "a checkpoint naming an existing artifact is refused and the stream stays open");
    Expect(Receive(checkpoints, Chunk(Op::kCheckpoint, 70, "", 71, 2, 0xab)) == Status::kInvalid &&
               checkpoints.LastArtifactId() == 71 && checkpoints.OpenStreams() == 0,
           "a checkpoint with the wrong digest is refused and drops the stream");

    // The store has no byte limit. Each admission reads its volume's free
    // space and refuses what would leave less than the reserve.
    constexpr std::uint64_t kFree = 1ULL << 20;
    auto reserved = Limits();
    reserved.disk_reserve_bytes = kFree - 1000;
    g_free_bytes = kFree;
    const std::filesystem::path reserve_store = store / "disk-reserve";
    reb::ArtifactReceiver tight(reserve_store, reserved);
    Expect(Receive(tight, Frame(74, std::string(1000, 'a'))) == Status::kAccepted,
           "a whole frame that leaves exactly the reserve free is accepted");
    Expect(Receive(tight, Frame(75, std::string(1001, 'b'))) == Status::kDiskReserve &&
               tight.StreamPosition() == reb::ArtifactStreamPosition::kFrameBoundary &&
               ContainsText(tight.LastError(), "reserve") &&
               Lines(reserve_store / "manifest.jsonl") == 1,
           "a whole frame past the reserve is refused at a frame boundary and not recorded");
    Expect(Receive(tight, Open(76)) == Status::kAccepted &&
               Receive(tight, Chunk(Op::kData, 76, std::string(600, 'c'))) == Status::kAccepted,
           "a stream writes while its volume keeps the reserve");
    g_free_bytes = kFree - 4096;
    Expect(Receive(tight, Chunk(Op::kCheckpoint, 76, "", 77, 600)) == Status::kDiskReserve &&
               tight.LastArtifactId() == 77 && tight.OpenStreams() == 1,
           "a checkpoint copy past the reserve is refused and its stream stays open");
    Expect(Receive(tight, Open(78)) == Status::kDiskReserve && tight.OpenStreams() == 1,
           "a stream cannot open while its volume is below the reserve");
    Expect(Receive(tight, Chunk(Op::kData, 76, "d")) == Status::kDiskReserve &&
               tight.StreamPosition() == reb::ArtifactStreamPosition::kFrameBoundary &&
               tight.OpenStreams() == 0 &&
               !std::filesystem::exists(reserve_store / "artifact-76.part"),
           "a data frame past the reserve drops its stream and its file");
    g_free_bytes = kFree;
    Expect(Receive(tight, Open(79)) == Status::kAccepted &&
               Receive(tight, Chunk(Op::kData, 79, std::string(600, 'e'))) == Status::kAccepted &&
               Receive(tight, Chunk(Op::kCheckpoint, 79, "", 80, 600)) == Status::kAccepted,
           "once space returns, streams and checkpoints are accepted again");
    g_free_space_fails = true;
    Expect(Receive(tight, Frame(81, "f")) == Status::kIoError &&
               ContainsText(tight.LastError(), "free space"),
           "a volume whose free space cannot be read refuses as an I/O error");
    g_free_space_fails = false;
    Expect(tight.Stats().disk_reserve == 4 && tight.Stats().io_errors == 1,
           "each reserve refusal is counted as such");
    g_free_bytes = 1ULL << 40;
  }
  {
    // No open-stream cap: more bodies at once than the 128 streams older
    // receivers held all publish.
    constexpr std::uint64_t kStreams = 300;
    reb::ArtifactReceiver many(store / "many-streams", Limits());
    bool opened = true;
    for (std::uint64_t id = 1; id <= kStreams; ++id) {
      opened = opened && Receive(many, Open(id)) == Status::kAccepted;
    }
    Expect(opened && many.OpenStreams() == kStreams, "every concurrent stream opens");
    bool ended = true;
    for (std::uint64_t id = 1; id <= kStreams; ++id) {
      ended = ended && Receive(many, Chunk(Op::kData, id, "x")) == Status::kAccepted &&
              Receive(many, Chunk(Op::kEnd, id, "", 0, 1)) == Status::kAccepted;
    }
    Expect(ended && many.OpenStreams() == 0 &&
               Lines(store / "many-streams" / "manifest.jsonl") == kStreams,
           "every concurrent stream publishes");
  }
  {
    // A sensitive stream needs the receiver started for sensitive capture.
    const std::filesystem::path plain = store / "not-sensitive";
    reb::ArtifactReceiver refusing(plain, Limits());
    Expect(Receive(refusing, Open(80, true)) == Status::kSensitiveCaptureDisabled &&
               refusing.StreamPosition() == reb::ArtifactStreamPosition::kFrameBoundary &&
               refusing.OpenStreams() == 0 && !std::filesystem::exists(plain / "artifact-80.part"),
           "a sensitive stream open is refused and leaves no file");
  }
  {
    // A killed receiver leaves its partial files. Nothing else in the store is
    // removed, including a name that only resembles one.
    const std::filesystem::path killed = store / "killed";
    { const reb::ArtifactReceiver first(killed, Limits()); }
    std::ofstream(killed / "artifact-40.part") << "partial body";
    std::ofstream(killed / "artifact-41.part") << "";
    std::ofstream(killed / "artifact-x.part") << "keep";
    std::ofstream(killed / "note.part") << "keep";
    const reb::ArtifactReceiver restarted(killed, Limits());
    Expect(restarted.RemovedStreamFiles() == 2 &&
               !std::filesystem::exists(killed / "artifact-40.part") &&
               !std::filesystem::exists(killed / "artifact-41.part") &&
               std::filesystem::exists(killed / "artifact-x.part") &&
               std::filesystem::exists(killed / "note.part"),
           "startup removes only partial stream files and counts them");
  }
  std::filesystem::remove_all(store);
}

}  // namespace

// glibc declares fstatvfs noexcept; Apple's SDK does not.
#if defined(__GLIBC__)
#define REB_TEST_LIBC_NOEXCEPT noexcept
#else
#define REB_TEST_LIBC_NOEXCEPT
#endif

extern "C" int fstatvfs(const int, struct statvfs* const volume) REB_TEST_LIBC_NOEXCEPT {
  if (g_free_space_fails) {
    errno = EIO;
    return -1;
  }
  *volume = {};
  volume->f_bsize = 4096;
  volume->f_frsize = 4096;
  volume->f_bavail = static_cast<fsblkcnt_t>(g_free_bytes / 4096);
  volume->f_bfree = volume->f_bavail;
  return 0;
}

extern "C" int fsync(const int descriptor) {
  struct stat metadata {};
  if (g_failures_left > 0 && g_failing_inode != 0 && fstat(descriptor, &metadata) == 0 &&
      metadata.st_ino == g_failing_inode) {
    --g_failures_left;
    errno = EIO;
    return -1;
  }
  return 0;
}

// The end of the response that a script or a module is, from the end frame to the
// manifest and back.
void CheckCompletions() {
  const auto store = std::filesystem::temp_directory_path() /
                     ("reb-artifact-completions-" + std::to_string(getpid()));
  std::filesystem::remove_all(store);
  using Completion = reb::ArtifactCompletion;
  using Kind = reb::ArtifactKind;
  using Op = reb::ArtifactStreamOp;
  using Origin = reb::ArtifactCaptureOrigin;
  using Status = reb::ArtifactReceiveStatus;
  const auto send = [](reb::ArtifactReceiver& receiver, const std::uint64_t id, const Kind kind,
                       const Origin origin, const Completion completion, const Op op = Op::kEnd) {
    std::string open = Open(id);
    reb::ArtifactHeader header;
    std::memcpy(&header, open.data(), sizeof(header));
    header.kind = kind;
    header.capture_origin = origin;
    header.creator_event_id = 5;
    header.flags = kind == Kind::kResponseBody ? reb::kArtifactFlagSensitive : 0;
    std::memcpy(open.data(), &header, sizeof(header));
    std::string end = Chunk(op, id, "", 0, op == Op::kEnd ? 4 : 0);
    reb::ArtifactStreamFrame frame;
    std::memcpy(&frame, end.data(), sizeof(frame));
    frame.completion = completion;
    std::memcpy(end.data(), &frame, sizeof(frame));
    Expect(Receive(receiver, open) == Status::kAccepted &&
               Receive(receiver, Chunk(Op::kData, id, "half")) == Status::kAccepted,
           "a stream of a response is taken");
    return Receive(receiver, end);
  };
  {
    reb::ArtifactReceiver receiver(store, {.allow_sensitive = true});
    Expect(send(receiver, 1, Kind::kJavaScript, Origin::kNetworkResponse, Completion::kWhole) ==
                   Status::kAccepted &&
               send(receiver, 2, Kind::kJavaScript, Origin::kNetworkResponse,
                    Completion::kAborted) == Status::kAccepted &&
               send(receiver, 3, Kind::kWasm, Origin::kNetworkResponse, Completion::kCancelled) ==
                   Status::kAccepted &&
               send(receiver, 4, Kind::kJavaScript, Origin::kNetworkResponse,
                    Completion::kUnobserved) == Status::kAccepted,
           "a script or a module is stored with how its response ended");
    const auto manifest = store / "manifest.jsonl";
    Expect(!ContainsText(ManifestLine(manifest, 1), "completion") &&
               ManifestLine(manifest, 2).ends_with(".bin\",\"completion\":\"aborted\"}") &&
               ManifestLine(manifest, 3).ends_with(".bin\",\"completion\":\"cancelled\"}") &&
               ManifestLine(manifest, 4).ends_with(".bin\",\"completion\":\"unobserved\"}"),
           "its manifest record names every end but a whole one");
    // One blob for the same bytes, and each record says what is true of its own.
    Expect(receiver.StoredBytes() == 4, "the same bytes are stored once");
    Expect(send(receiver, 5, Kind::kJavaScript, Origin::kNetworkResponse,
                static_cast<Completion>(4)) == Status::kInvalid &&
               send(receiver, 6, Kind::kResponseBody, Origin::kNetworkResponse,
                    Completion::kAborted) == Status::kInvalid &&
               send(receiver, 7, Kind::kJavaScript, Origin::kUnknown, Completion::kAborted) ==
                   Status::kInvalid &&
               send(receiver, 8, Kind::kJavaScript, Origin::kNetworkResponse, Completion::kAborted,
                    Op::kAbort) == Status::kInvalid &&
               Lines(manifest) == 4,
           "an unknown end, and one of anything but a script or a module, is refused");
  }
  {
    const reb::ArtifactReceiver reopened(store, {});
    Expect(reopened.RecoveredManifestBytes() == 0, "a store with those records opens again");
  }
  const auto refused = [&](const std::string& line) {
    std::ofstream(store / "manifest.jsonl", std::ios::binary | std::ios::trunc) << line << '\n';
    try {
      const reb::ArtifactReceiver receiver(store, {});
      return false;
    } catch (const std::runtime_error&) {
      return true;
    }
  };
  const std::string marked = ManifestLine(store / "manifest.jsonl", 2);
  const auto changed = [&](const std::string_view from, const std::string_view to) {
    std::string line = marked;
    return line.replace(line.find(from), from.size(), to);
  };
  Expect(!refused(marked) && refused(changed("\"aborted\"", "\"whole\"")) &&
             refused(changed("\"aborted\"}", "\"aborted}")) &&
             refused(changed("\"javascript\"", "\"source_map\"")) &&
             refused(changed("\"network_response\"", "\"unknown\"")),
         "a record that claims another end, or one it cannot have, is refused");
  std::filesystem::remove_all(store);
}

int main() {
  CheckFraming();
  CheckManifestRollback();
  CheckCanvasReopens();
  CheckStreams();
  CheckCompletions();
  if (failures != 0) {
    return 1;
  }
  reb::ArtifactHeader header;
  header.kind = reb::ArtifactKind::kBytecodeBuffer;
  header.session_id = 1;
  header.artifact_id = 2;
  header.content_size = 32;
  header.url_size = 24;
  header.mime_type_size = 24;
  header.execution_context_id = 3;
  header.capture_origin = reb::ArtifactCaptureOrigin::kRuntimeTypedArray;
  if (!reb::IsValidArtifactHeader(header) ||
      std::string_view(reb::ArtifactKindName(header.kind)) != "bytecode_buffer" ||
      std::string_view(reb::ArtifactCaptureOriginName(header.capture_origin)) !=
          "runtime_typed_array") {
    std::cerr << "runtime typed-array artifact contract failed\n";
    return 1;
  }
  header.kind = reb::ArtifactKind::kJavaScript;
  if (reb::IsValidArtifactHeader(header)) {
    std::cerr << "mismatched runtime typed-array origin accepted\n";
    return 1;
  }
  header.capture_origin = reb::ArtifactCaptureOrigin::kRuntimeAllocatingScript;
  if (!reb::IsValidArtifactHeader(header) ||
      std::string_view(reb::ArtifactCaptureOriginName(header.capture_origin)) !=
          "runtime_allocating_script") {
    std::cerr << "allocating-script origin rejected\n";
    return 1;
  }
  header.execution_context_id = 0;
  if (reb::IsValidArtifactHeader(header)) {
    std::cerr << "allocating-script origin accepted without execution context\n";
    return 1;
  }
  header.execution_context_id = 3;
  header.capture_origin = reb::ArtifactCaptureOrigin::kNativeWasmGuest;
  header.frame_id = 4;
  header.parent_artifact_id = 5;
  header.creator_event_id = 6;
  for (const auto kind :
       {reb::ArtifactKind::kBytecodeBuffer, reb::ArtifactKind::kWasmGuestAdapter}) {
    header.kind = kind;
    if (!reb::IsValidArtifactHeader(header))
      return 1;
  }
  if (std::string_view(reb::ArtifactKindName(header.kind)) != "wasm_guest_adapter" ||
      std::string_view(reb::ArtifactCaptureOriginName(header.capture_origin)) !=
          "native_wasm_guest")
    return 1;
  header.execution_context_id = 0;
  if (reb::IsValidArtifactHeader(header))
    return 1;
  header.execution_context_id = 3;
  for (const auto kind :
       {reb::ArtifactKind::kJavaScript, reb::ArtifactKind::kWasm, reb::ArtifactKind::kSourceMap}) {
    header.kind = kind;
    if (reb::IsValidArtifactHeader(header))
      return 1;
  }
  // A module V8 loaded or refused, and the error text it gave: every module
  // origin carries the bytes, the error text names the record it explains,
  // and WebAssembly.validate has an origin of its own.
  reb::ArtifactHeader module;
  module.kind = reb::ArtifactKind::kWasm;
  module.session_id = 1;
  module.artifact_id = 2;
  module.content_size = 8;
  module.url_size = 24;
  module.mime_type_size = 24;
  module.execution_context_id = 3;
  module.creator_event_id = 9;
  for (const auto origin : {reb::ArtifactCaptureOrigin::kWebAssemblyCompile,
                            reb::ArtifactCaptureOrigin::kWebAssemblyModule,
                            reb::ArtifactCaptureOrigin::kWebAssemblyInstantiate,
                            reb::ArtifactCaptureOrigin::kWebAssemblyStreaming,
                            reb::ArtifactCaptureOrigin::kWebAssemblyEmbedderCompile,
                            reb::ArtifactCaptureOrigin::kWebAssemblyImported,
                            reb::ArtifactCaptureOrigin::kWebAssemblyDeserialized,
                            reb::ArtifactCaptureOrigin::kWebAssemblyValidate}) {
    module.capture_origin = origin;
    for (const auto kind : {reb::ArtifactKind::kWasm, reb::ArtifactKind::kWasmError}) {
      module.kind = kind;
      if (!reb::IsValidArtifactHeader(module)) {
        std::cerr << "Wasm module artifact rejected\n";
        return 1;
      }
    }
    module.kind = reb::ArtifactKind::kJavaScript;
    if (reb::IsValidArtifactHeader(module)) {
      std::cerr << "JavaScript artifact accepted with a Wasm origin\n";
      return 1;
    }
  }
  module.capture_origin = reb::ArtifactCaptureOrigin::kWebAssemblyValidate;
  module.kind = reb::ArtifactKind::kWasmError;
  if (std::string_view(reb::ArtifactKindName(module.kind)) != "wasm_error" ||
      std::string_view(reb::ArtifactCaptureOriginName(module.capture_origin)) !=
          "webassembly_validate") {
    std::cerr << "Wasm error artifact names changed\n";
    return 1;
  }
  module.creator_event_id = 0;
  if (reb::IsValidArtifactHeader(module)) {
    std::cerr << "Wasm error text accepted without its record\n";
    return 1;
  }
  module.creator_event_id = 9;
  module.capture_origin = reb::ArtifactCaptureOrigin::kCompiledScript;
  if (reb::IsValidArtifactHeader(module)) {
    std::cerr << "Wasm error text accepted with a script origin\n";
    return 1;
  }
  // A segment of a WebSocket's message log names the connection it belongs to
  // and no script context; it holds payloads only when it is sensitive.
  reb::ArtifactHeader log;
  log.kind = reb::ArtifactKind::kWebSocketMessages;
  log.capture_origin = reb::ArtifactCaptureOrigin::kWebSocket;
  log.session_id = 1;
  log.artifact_id = 2;
  log.content_size = 64;
  log.url_size = 18;
  log.mime_type_size = 31;
  log.creator_event_id = 9;
  for (const std::uint16_t flags : {std::uint16_t{0}, reb::kArtifactFlagSensitive}) {
    log.flags = flags;
    if (!reb::IsValidArtifactHeader(log)) {
      std::cerr << "WebSocket log rejected\n";
      return 1;
    }
  }
  if (std::string_view(reb::ArtifactKindName(log.kind)) != "websocket_messages" ||
      std::string_view(reb::ArtifactCaptureOriginName(log.capture_origin)) != "websocket") {
    std::cerr << "WebSocket log names changed\n";
    return 1;
  }
  auto stray = log;
  stray.creator_event_id = 0;
  auto scripted = log;
  scripted.execution_context_id = 3;
  auto foreign = log;
  foreign.capture_origin = reb::ArtifactCaptureOrigin::kNetworkResponse;
  auto body = log;
  body.kind = reb::ArtifactKind::kResponseBody;
  for (const auto& refused : {stray, scripted, foreign, body}) {
    if (reb::IsValidArtifactHeader(refused)) {
      std::cerr << "WebSocket log accepted with a foreign field\n";
      return 1;
    }
  }
  return 0;
}
