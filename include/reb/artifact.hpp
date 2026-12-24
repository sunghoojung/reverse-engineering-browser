#ifndef REB_ARTIFACT_HPP_
#define REB_ARTIFACT_HPP_

#include <array>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <istream>
#include <map>
#include <memory>
#include <string>
#include <type_traits>
#include <unordered_set>
#include <vector>

#include "reb/evidence_guard.hpp"

namespace reb {

inline constexpr std::uint32_t kArtifactMagic = 0x41424552U;
inline constexpr std::uint16_t kArtifactProtocolVersion = 1;
inline constexpr std::size_t kArtifactHeaderSize = 128;
inline constexpr std::uint32_t kArtifactAckMagic = 0x4b414252U;
inline constexpr std::size_t kArtifactAckSize = 32;
// url::kMaxURLChars, the longest URL Chromium carries between processes; the
// overlay's kNativeArtifactMaxUrlBytes. Every URL the browser can name fits.
inline constexpr std::uint32_t kMaxArtifactUrlBytes = 2U * 1024U * 1024U;
inline constexpr std::uint32_t kMaxArtifactMimeTypeBytes = 255;
inline constexpr std::uint16_t kArtifactFlagSensitive = 1U << 0U;
// Free space the store's volume keeps. The store has no byte, artifact count
// or manifest size limit: an admission that would leave less free space than
// this is refused as kDiskReserve, a status of its own that the browser
// records as such (services/artifact-receiver/README.md#disk-reserve).
inline constexpr std::uint64_t kDefaultArtifactDiskReserveBytes =
    4ULL * 1024ULL * 1024ULL * 1024ULL;
// Version 2 streams an artifact: an open header, then stream frames
// (docs/architecture/artifact-transfer-channel.md).
inline constexpr std::uint16_t kArtifactStreamProtocolVersion = 2;
inline constexpr std::uint32_t kArtifactStreamMagic = 0x53424552U;
inline constexpr std::size_t kArtifactStreamFrameSize = 80;
inline constexpr std::uint32_t kMaxArtifactStreamChunkBytes = 64U * 1024U;

enum class ArtifactKind : std::uint16_t {
  kUnknown = 0,
  kJavaScript = 1,
  kWasm = 2,
  kSourceMap = 3,
  kResponseBody = 4,
  kCanvasDataUrl = 5,
  kBytecodeBuffer = 6,
  kWasmGuestAdapter = 7,
  kRequestBody = 8,
  kRequestTarget = 9,
  kRequestHeaders = 10,
  kResponseHeaders = 11,
  kCookieList = 12,
  // Request initiator stack frames, protocol/native-network-v3.md.
  kStack = 13,
  // The text of the error V8 gave for a WebAssembly module it refused, kept
  // beside the module's bytes (protocol/native-compiled-scripts-v3.md).
  kWasmError = 14,
  // One segment of a WebSocket connection's message log
  // (protocol/native-websocket-v1.md).
  kWebSocketMessages = 15,
};

enum class ArtifactCaptureOrigin : std::uint16_t {
  kUnknown = 0,
  kNetworkResponse = 1,
  kDynamicJavaScript = 2,
  kWebAssemblyCompile = 3,
  kWebAssemblyModule = 4,
  kWebAssemblyInstantiate = 5,
  kCanvasToDataUrl = 6,
  kRuntimeTypedArray = 7,
  kRuntimeAllocatingScript = 8,
  kNativeWasmGuest = 9,
  kNetworkRequest = 10,
  kRequestStack = 12,
  // A JavaScript source retained because a request stack named it.
  kStackScript = 13,
  kCompiledScript = 14,
  // Which way the module object was made when none of the three JavaScript
  // API calls above was it (protocol/native-wasm-dispatch-v1.md):
  // compileStreaming and instantiateStreaming, an embedder compile such as an
  // ES module import, a module received through structured clone or IndexedDB,
  // and one rebuilt from V8's code cache.
  kWebAssemblyStreaming = 15,
  kWebAssemblyEmbedderCompile = 16,
  kWebAssemblyImported = 17,
  kWebAssemblyDeserialized = 18,
  // The bytes passed to WebAssembly.validate, which makes no module.
  kWebAssemblyValidate = 19,
  // A script Brave's Shields injected into the page: not the page's own.
  kShieldsInjected = 20,
  kWebSocket = 21,
};

struct ArtifactHeader final {
  std::uint32_t magic = kArtifactMagic;
  std::uint16_t protocol_version = kArtifactProtocolVersion;
  std::uint16_t header_size = static_cast<std::uint16_t>(kArtifactHeaderSize);
  ArtifactKind kind = ArtifactKind::kUnknown;
  std::uint16_t flags = 0;
  std::uint32_t reserved0 = 0;
  std::uint64_t session_id = 0;
  std::uint64_t navigation_id = 0;
  std::uint64_t frame_id = 0;
  std::uint64_t artifact_id = 0;
  std::uint64_t parent_artifact_id = 0;
  std::uint64_t creator_event_id = 0;
  std::uint64_t content_size = 0;
  std::uint32_t url_size = 0;
  std::uint32_t mime_type_size = 0;
  std::array<std::uint8_t, 32> expected_sha256{};
  std::uint64_t execution_context_id = 0;
  ArtifactCaptureOrigin capture_origin = ArtifactCaptureOrigin::kUnknown;
  std::uint16_t reserved1 = 0;
  std::uint32_t reserved2 = 0;
};

static_assert(sizeof(ArtifactHeader) == kArtifactHeaderSize);
static_assert(std::is_standard_layout_v<ArtifactHeader>);
static_assert(std::is_trivially_copyable_v<ArtifactHeader>);
static_assert(offsetof(ArtifactHeader, session_id) == 16);
static_assert(offsetof(ArtifactHeader, content_size) == 64);
static_assert(offsetof(ArtifactHeader, expected_sha256) == 80);
static_assert(offsetof(ArtifactHeader, execution_context_id) == 112);
static_assert(offsetof(ArtifactHeader, capture_origin) == 120);

enum class ArtifactStreamOp : std::uint16_t {
  kData = 1,
  // Publishes the bytes so far under a new artifact ID; the stream stays open.
  kCheckpoint = 2,
  kEnd = 3,
  kAbort = 4,
};

// Why a sender aborts a stream, in an abort frame's value. The receiver checks
// each claim against the stream before it takes it
// (protocol/capture-completeness-v1.md, "Aborted streams").
enum class ArtifactStreamAbortReason : std::uint64_t {
  kUnstated = 0,
  // The bytes to store were empty.
  kNothingToStore = 1,
  // An artifact with these bytes is already stored.
  kAlreadyStored = 2,
};

// How the response that a script or a WebAssembly module is ended, in an end
// frame's completion. The manifest record names each one but kWhole, so that no
// reader takes a part of a program for all of it.
enum class ArtifactCompletion : std::uint16_t {
  // The response ended as it should, or the artifact is no response.
  kWhole = 0,
  // The network failed before the last byte.
  kAborted = 1,
  // The page or the browser stopped the request before its end.
  kCancelled = 2,
  // The bytes ended and no end of the request was seen.
  kUnobserved = 3,
};

struct ArtifactStreamFrame final {
  std::uint32_t magic = kArtifactStreamMagic;
  std::uint16_t protocol_version = kArtifactStreamProtocolVersion;
  std::uint16_t frame_size = static_cast<std::uint16_t>(kArtifactStreamFrameSize);
  ArtifactStreamOp op = ArtifactStreamOp::kData;
  // kEnd: how the response ended. kWhole in every other frame.
  ArtifactCompletion completion = ArtifactCompletion::kWhole;
  std::uint32_t data_size = 0;
  std::uint64_t session_id = 0;
  std::uint64_t artifact_id = 0;
  // kCheckpoint: the snapshot's artifact ID. kEnd: the creator record when the
  // open header left it zero, else zero. kAbort: an ArtifactStreamAbortReason.
  std::uint64_t value = 0;
  // kCheckpoint and kEnd: every byte sent so far.
  std::uint64_t content_size = 0;
  std::array<std::uint8_t, 32> expected_sha256{};
};

static_assert(sizeof(ArtifactStreamFrame) == kArtifactStreamFrameSize);
static_assert(std::is_standard_layout_v<ArtifactStreamFrame>);
static_assert(std::is_trivially_copyable_v<ArtifactStreamFrame>);
static_assert(offsetof(ArtifactStreamFrame, op) == 8);
static_assert(offsetof(ArtifactStreamFrame, completion) == 10);
static_assert(offsetof(ArtifactStreamFrame, data_size) == 12);
static_assert(offsetof(ArtifactStreamFrame, session_id) == 16);
static_assert(offsetof(ArtifactStreamFrame, artifact_id) == 24);
static_assert(offsetof(ArtifactStreamFrame, value) == 32);
static_assert(offsetof(ArtifactStreamFrame, content_size) == 40);
static_assert(offsetof(ArtifactStreamFrame, expected_sha256) == 48);

enum class ArtifactReceiveStatus : std::uint32_t {
  kAccepted,
  kEndOfStream,
  kInvalid,
  // No longer sent: the receiver has no size, count or stream limit. The value
  // keeps its number so later statuses keep theirs.
  kTooLarge,
  kSensitiveCaptureDisabled,
  kConflict,
  kIoError,
  // The store's volume would keep less free space than the receiver's reserve.
  kDiskReserve,
};

// Where ReceiveOne left its input stream. Only a frame boundary can carry
// another frame; an unsynchronized stream must be closed.
enum class ArtifactStreamPosition : std::uint8_t {
  // The whole frame was consumed, whether it was accepted or rejected.
  kFrameBoundary,
  // The header was invalid or the stream ended early, so the next byte's
  // meaning is unknown.
  kUnsynchronized,
};

struct ArtifactAck final {
  std::uint32_t magic = kArtifactAckMagic;
  std::uint16_t protocol_version = kArtifactProtocolVersion;
  std::uint16_t ack_size = static_cast<std::uint16_t>(kArtifactAckSize);
  ArtifactReceiveStatus status = ArtifactReceiveStatus::kInvalid;
  std::uint32_t reserved0 = 0;
  std::uint64_t artifact_id = 0;
  std::array<std::byte, 8> reserved1{};
};

static_assert(sizeof(ArtifactAck) == kArtifactAckSize);
static_assert(std::is_standard_layout_v<ArtifactAck>);
static_assert(std::is_trivially_copyable_v<ArtifactAck>);
static_assert(offsetof(ArtifactAck, status) == 8);
static_assert(offsetof(ArtifactAck, artifact_id) == 16);

struct ArtifactReceiverStats final {
  std::uint64_t accepted = 0;
  std::uint64_t bytes_accepted = 0;
  std::uint64_t invalid = 0;
  std::uint64_t sensitive_rejected = 0;
  std::uint64_t conflicts = 0;
  std::uint64_t io_errors = 0;
  std::uint64_t disk_reserve = 0;
  // Streams still open when their connection closed.
  std::uint64_t streams_abandoned = 0;
  // Every stream the receiver accepted the open header of, and how each one
  // ended: published as an artifact, aborted by its sender, or abandoned. A
  // stream dropped after a refused frame is counted by the refusal and is
  // neither: opened - finished - aborted - abandoned - OpenStreams() of them.
  std::uint64_t streams_opened = 0;
  std::uint64_t streams_finished = 0;
  std::uint64_t streams_aborted = 0;
  // The aborted streams that lost nothing: empty ones the sender called empty,
  // and ones whose bytes are a blob already in the store.
  std::uint64_t streams_aborted_empty = 0;
  std::uint64_t streams_aborted_stored = 0;
};

// An aborted stream that nothing shows to have lost nothing.
struct ArtifactAbortedStream final {
  std::uint64_t artifact_id = 0;
  // Zero when the sender had not named the creator record yet.
  std::uint64_t creator_event_id = 0;
  std::uint64_t bytes = 0;
  ArtifactKind kind = {};
};

// The first ones are named; the stop record is a fixed 4096 bytes.
inline constexpr std::size_t kArtifactAbortedStreamLimit = 16;

struct ArtifactReceiverLimits final {
  std::uint64_t disk_reserve_bytes = kDefaultArtifactDiskReserveBytes;
  std::uint64_t expected_session_id = 0;
  bool allow_sensitive = false;
};

class ArtifactReceiver final {
 public:
  ArtifactReceiver(std::filesystem::path store_directory, ArtifactReceiverLimits limits);

  ~ArtifactReceiver();
  ArtifactReceiver(const ArtifactReceiver&) = delete;
  ArtifactReceiver& operator=(const ArtifactReceiver&) = delete;

  // One whole frame, stream open header or stream frame. Its acknowledgment
  // carries ProtocolVersion() and, for a checkpoint, the snapshot's ID.
  [[nodiscard]] ArtifactReceiveStatus ReceiveOne(std::istream& stream);
  // Discards every open stream; a closed connection cannot finish them.
  void AbandonStreams() noexcept;
  [[nodiscard]] std::uint16_t ProtocolVersion() const noexcept;
  [[nodiscard]] std::size_t OpenStreams() const noexcept;
  [[nodiscard]] ArtifactReceiverStats Stats() const noexcept;
  // At most kArtifactAbortedStreamLimit of them, in the order they ended.
  [[nodiscard]] const std::vector<ArtifactAbortedStream>& AbortedStreams() const noexcept;
  [[nodiscard]] std::uint64_t StoredBytes() const noexcept;
  // The manifest's size, which mirrors the file on disk.
  [[nodiscard]] std::uint64_t ManifestBytes() const noexcept;
  // The descriptor of the pinned store directory that holds the evidence guard:
  // where the service keeps its own stop record. Valid for the receiver's life.
  [[nodiscard]] int StoreDirectoryDescriptor() const noexcept;
  // Writes the manifest, the store directory and the blobs directory to the
  // medium, with the drive's cache asked where the platform has F_FULLFSYNC.
  // For the end of a session, once. False when a sync failed.
  [[nodiscard]] bool SyncStore(bool full) noexcept;
  [[nodiscard]] std::uint64_t LastArtifactId() const noexcept;
  [[nodiscard]] const std::string& LastError() const noexcept;
  // Set by every ReceiveOne call.
  [[nodiscard]] ArtifactStreamPosition StreamPosition() const noexcept;
  // Bytes of an unacknowledged final manifest record that construction cut
  // away; nonzero only after an interrupted append.
  // Partial stream files a killed receiver left, removed at startup.
  [[nodiscard]] std::uint64_t RemovedStreamFiles() const noexcept;
  [[nodiscard]] std::uint64_t RecoveredManifestBytes() const noexcept;

 private:
  // kFailed once a manifest append could not be rolled back. The file may
  // then hold an unacknowledged record, so bookkeeping no longer matches the
  // disk and every later frame is refused rather than appended after it.
  enum class StoreState : std::uint8_t { kConsistent, kFailed };
  struct Stream;

  [[nodiscard]] ArtifactReceiveStatus ReceiveWhole(std::istream& stream,
                                                   const ArtifactHeader& header);
  [[nodiscard]] ArtifactReceiveStatus ReceiveStreamFrame(std::istream& stream,
                                                         const ArtifactStreamFrame& frame);
  [[nodiscard]] ArtifactReceiveStatus Checkpoint(Stream& stream, const ArtifactStreamFrame& frame);
  [[nodiscard]] ArtifactReceiveStatus End(std::uint64_t artifact_id,
                                          const ArtifactStreamFrame& frame);
  // Null when the store's volume keeps its reserve after `bytes` more are
  // written. Otherwise the refusal message, with `status` kDiskReserve, or
  // kIoError when the volume's free space cannot be read.
  [[nodiscard]] const char* DiskReserveRefusal(std::uint64_t bytes,
                                               ArtifactReceiveStatus& status) const noexcept;
  // Moves a durable temporary file into blobs/ and appends its manifest record.
  [[nodiscard]] ArtifactReceiveStatus Publish(const ArtifactHeader& header,
                                              const std::string& url,
                                              const std::string& mime_type,
                                              const std::string& temporary_name,
                                              const std::array<std::uint8_t, 32>& digest,
                                              ArtifactCompletion completion);
  void DropStream(std::uint64_t artifact_id) noexcept;
  void AbortStream(std::uint64_t artifact_id, ArtifactStreamAbortReason reason);
  [[nodiscard]] ArtifactReceiveStatus Reject(ArtifactReceiveStatus status, std::string message);
  [[nodiscard]] ArtifactReceiveStatus RejectFrame(std::istream& stream,
                                                  std::uint64_t unread_metadata,
                                                  std::uint64_t unread_content,
                                                  ArtifactReceiveStatus status,
                                                  std::string message);
  [[nodiscard]] bool RestoreManifest() noexcept;

  // Lives through all receiver-owned scans, writes, flushes and closes.
  EvidenceGuard evidence_guard_;
  std::filesystem::path store_directory_;
  EvidenceDirectory blob_directory_;
  ArtifactReceiverLimits limits_;
  // Both mirror the files on disk: blob bytes in blobs/ and the manifest's
  // size, whatever the outcome of the frame that changed them.
  std::uint64_t stored_bytes_ = 0;
  std::uint64_t manifest_bytes_ = 0;
  std::uint64_t removed_stream_files_ = 0;
  std::uint64_t recovered_manifest_bytes_ = 0;
  std::uint64_t last_artifact_id_ = 0;
  std::unordered_set<std::uint64_t> artifact_ids_;
  ArtifactReceiverStats stats_;
  std::vector<ArtifactAbortedStream> aborted_streams_;
  std::string last_error_;
  ArtifactStreamPosition stream_position_ = ArtifactStreamPosition::kFrameBoundary;
  StoreState store_state_ = StoreState::kConsistent;
  std::uint16_t protocol_version_ = kArtifactProtocolVersion;
  std::map<std::uint64_t, std::unique_ptr<Stream>> streams_;
};

[[nodiscard]] bool IsValidArtifactHeader(const ArtifactHeader& header) noexcept;
[[nodiscard]] const char* ArtifactKindName(ArtifactKind kind) noexcept;
[[nodiscard]] const char* ArtifactCaptureOriginName(ArtifactCaptureOrigin origin) noexcept;
// The manifest's word for it; empty for kWhole, which the manifest leaves out,
// and for an unknown value.
[[nodiscard]] const char* ArtifactCompletionName(ArtifactCompletion completion) noexcept;

}  // namespace reb

#endif  // REB_ARTIFACT_HPP_
