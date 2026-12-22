#ifndef REB_RECORDING_FORMAT_HPP_
#define REB_RECORDING_FORMAT_HPP_

// The files a recording keeps (protocol/native-recording-stream-v1.md,
// "Stored files"): chunk files of 64-bit words per stream, and one manifest.
// The recorder service writes them and the verifier reads them; neither trusts
// anything the other holds in memory.

#include <array>
#include <cstddef>
#include <cstdint>
#include <string>
#include <string_view>
#include <type_traits>
#include <vector>

namespace reb::recording {

inline constexpr char kChunkMagic[8] = {'R', 'E', 'B', 'C', 'H', 'N', 'K', '1'};
inline constexpr std::uint32_t kChunkVersion = 1;
inline constexpr std::uint32_t kChunkCodecPlain = 0;
inline constexpr std::uint64_t kChunkHeaderBytes = 64;
// The file in the recording folder a running recorder holds a lock on.
inline constexpr char kRecorderLockName[] = "recorder.lock";
// 16 MiB of words. Every chunk of a stream but its last holds exactly this many.
inline constexpr std::uint64_t kChunkWords = 2'097'152;
inline constexpr char kManifestSchema[] = "reb-recording-manifest-v1";

struct ChunkHeader final {
  char magic[8];
  std::uint32_t version;
  std::uint32_t codec;
  std::uint64_t stream;
  std::uint64_t chunk;
  std::uint64_t first_word;
  // 0 while the chunk is still written; the file size says how many then.
  std::uint64_t words;
  std::uint8_t reserved[16];
};
static_assert(std::is_standard_layout_v<ChunkHeader> && std::is_trivially_copyable_v<ChunkHeader>);
static_assert(sizeof(ChunkHeader) == kChunkHeaderBytes);
static_assert(offsetof(ChunkHeader, magic) == 0);
static_assert(offsetof(ChunkHeader, version) == 8);
static_assert(offsetof(ChunkHeader, codec) == 12);
static_assert(offsetof(ChunkHeader, stream) == 16);
static_assert(offsetof(ChunkHeader, chunk) == 24);
static_assert(offsetof(ChunkHeader, first_word) == 32);
static_assert(offsetof(ChunkHeader, words) == 40);

// How a stream ended, or where it stands.
enum class StreamState : std::uint8_t {
  kWriting,       // the recorder is still taking words, or stopped before it was sure
  kEnded,         // the producer finished the stream
  kProducerGone,  // the process died and every word it stored was kept
  kGaveUp,        // the producer stopped waiting for room; whole up to `words`
  kDiskFull,      // the recorder stopped for want of space; whole up to `words`
  // A file or ring the recorder needed was damaged or missing when it
  // recovered, so the stream is whole up to `words` and no further.
  kLost,
};

[[nodiscard]] const char* StreamStateName(StreamState state) noexcept;
[[nodiscard]] bool ParseStreamState(std::string_view name, StreamState& state) noexcept;
// What a stream in this state means, for a report.
[[nodiscard]] const char* StreamStateMeaning(StreamState state) noexcept;

struct ChunkRecord final {
  std::uint64_t words = 0;
  // Lowercase hex of the SHA-256 of the chunk's words. Empty while the chunk is
  // still written, which only a manifest that is not closed can show.
  std::string sha256;
};

struct StreamRecord final {
  std::uint64_t stream = 0;
  std::uint32_t process_id = 0;
  std::uint32_t thread_id = 0;
  std::uint32_t thread_kind = 0;
  StreamState state = StreamState::kWriting;
  std::uint64_t words = 0;
  std::uint64_t discarded_words = 0;
  std::vector<ChunkRecord> chunks;
};

// A page process the browser announced before it could run a script, and how
// many rings it was granted in all. A process with none is a reason the
// recording is incomplete: its threads have no stream.
struct ProcessRecord final {
  std::uint64_t owner = 0;
  std::uint32_t process_id = 0;
  std::uint64_t rings = 0;
  // The browser put no page in it and no thread of it claimed a ring: a spare
  // renderer that ended before it was needed. Not a loss.
  bool unused = false;
};

struct Manifest final {
  std::uint64_t session_id = 0;
  bool closed = false;
  // Reasons that concern the whole recording: a refused grant, a full disk, a
  // thread that found no ring. Plain text for a person.
  std::vector<std::string> incomplete;
  std::vector<ProcessRecord> processes;
  std::vector<StreamRecord> streams;
};

[[nodiscard]] std::string ManifestToJson(const Manifest& manifest);
// Strict: anything but the schema above, with every key it needs, is refused
// and `error` says where.
[[nodiscard]] bool ParseManifest(std::string_view text, Manifest& manifest, std::string& error);

// What the browser process says of its own dealings with the recorder, in the
// file `<recorder socket>.browser-status` (the browser writes it, native_recording_protocol.h
// builds its text): the counts of what went wrong that the recorder cannot know,
// since the recorder never saw the request. A recorder that cannot be reached
// cannot be asked, so this is a second path to the same question: did every page
// process get its rings.
struct BrowserStatus final {
  // A page process the browser could not tell the recorder about.
  std::uint64_t announces_failed = 0;
  // A request for rings the recorder did not answer, or answered wrongly.
  std::uint64_t grants_failed = 0;
  // A grant of fewer rings than the browser asked for.
  std::uint64_t grants_short = 0;
};

[[nodiscard]] std::string BrowserStatusToJson(const BrowserStatus& status);
[[nodiscard]] bool ParseBrowserStatus(std::string_view text,
                                      BrowserStatus& status,
                                      std::string& error);

[[nodiscard]] std::string HexDigest(const std::array<std::uint8_t, 32>& digest);

// recording/streams/<stream>/<chunk>.rebr under `directory`.
[[nodiscard]] std::string StreamDirectoryPath(const std::string& directory, std::uint64_t stream);
[[nodiscard]] std::string ChunkPath(const std::string& directory,
                                    std::uint64_t stream,
                                    std::uint64_t chunk);
[[nodiscard]] std::string ManifestPath(const std::string& directory);

}  // namespace reb::recording

#endif  // REB_RECORDING_FORMAT_HPP_
