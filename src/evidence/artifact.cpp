#include "reb/artifact.hpp"

#include <fcntl.h>
#include <unistd.h>

#include <algorithm>
#include <array>
#include <cerrno>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <istream>
#include <limits>
#include <memory>
#include <string>
#include <string_view>
#include <utility>

#include "artifact_internal.hpp"

namespace reb {
namespace artifact_detail {

bool IsZeroDigest(const std::array<std::uint8_t, 32>& digest) noexcept {
  return std::all_of(digest.begin(), digest.end(),
                     [](const std::uint8_t byte) { return byte == 0; });
}

void SaturatingAdd(std::uint64_t& value, const std::uint64_t increment) noexcept {
  value = increment > std::numeric_limits<std::uint64_t>::max() - value
              ? std::numeric_limits<std::uint64_t>::max()
              : value + increment;
}

}  // namespace artifact_detail

namespace {

using artifact_detail::IsZeroDigest;
using artifact_detail::SaturatingAdd;
using artifact_detail::Sha256;
using artifact_detail::StreamFileName;

bool IsValidUtf8(const std::string_view text) noexcept {
  std::size_t index = 0;
  while (index < text.size()) {
    const auto byte = static_cast<std::uint8_t>(text[index]);
    std::size_t continuation_count = 0;
    std::uint32_t code_point = 0;
    if (byte <= 0x7fU) {
      if (byte < 0x20U || byte == 0x7fU) {
        return false;
      }
      ++index;
      continue;
    }
    if ((byte & 0xe0U) == 0xc0U) {
      continuation_count = 1;
      code_point = byte & 0x1fU;
    } else if ((byte & 0xf0U) == 0xe0U) {
      continuation_count = 2;
      code_point = byte & 0x0fU;
    } else if ((byte & 0xf8U) == 0xf0U) {
      continuation_count = 3;
      code_point = byte & 0x07U;
    } else {
      return false;
    }
    if (index + continuation_count >= text.size()) {
      return false;
    }
    for (std::size_t offset = 1; offset <= continuation_count; ++offset) {
      const auto continuation = static_cast<std::uint8_t>(text[index + offset]);
      if ((continuation & 0xc0U) != 0x80U) {
        return false;
      }
      code_point = (code_point << 6U) | (continuation & 0x3fU);
    }
    const bool overlong = (continuation_count == 1 && code_point < 0x80U) ||
                          (continuation_count == 2 && code_point < 0x800U) ||
                          (continuation_count == 3 && code_point < 0x10000U);
    if (overlong || code_point > 0x10ffffU || (code_point >= 0xd800U && code_point <= 0xdfffU)) {
      return false;
    }
    index += continuation_count + 1;
  }
  return true;
}

// Request content, header blocks and cookie lists: sensitive network evidence
// created by one browser network record (protocol/native-network-v2.md and v3).
bool IsNetworkRequestArtifact(const ArtifactKind kind) noexcept {
  return kind == ArtifactKind::kRequestBody || kind == ArtifactKind::kRequestTarget ||
         kind == ArtifactKind::kRequestHeaders || kind == ArtifactKind::kResponseHeaders ||
         kind == ArtifactKind::kCookieList;
}

}  // namespace

bool IsValidArtifactHeader(const ArtifactHeader& stream_header) noexcept {
  // A stream's open header has no size or digest yet, and a request body's
  // creator record may follow in its end frame.
  ArtifactHeader header = stream_header;
  if (header.protocol_version == kArtifactStreamProtocolVersion) {
    if (header.content_size != 0 || !IsZeroDigest(header.expected_sha256)) {
      return false;
    }
    if (header.creator_event_id == 0 && header.kind == ArtifactKind::kRequestBody) {
      header.creator_event_id = 1;
    }
    header.protocol_version = kArtifactProtocolVersion;
  }
  if (header.magic != kArtifactMagic || header.protocol_version != kArtifactProtocolVersion ||
      header.header_size != kArtifactHeaderSize || header.session_id == 0 ||
      header.artifact_id == 0 || header.url_size == 0 || header.url_size > kMaxArtifactUrlBytes ||
      header.mime_type_size == 0 || header.mime_type_size > kMaxArtifactMimeTypeBytes ||
      (header.flags & ~kArtifactFlagSensitive) != 0 || header.reserved0 != 0 ||
      header.reserved1 != 0 || header.reserved2 != 0) {
    return false;
  }
  if ((header.kind == ArtifactKind::kWasmGuestAdapter &&
       header.capture_origin != ArtifactCaptureOrigin::kNativeWasmGuest) ||
      (header.capture_origin == ArtifactCaptureOrigin::kNativeWasmGuest &&
       (!header.frame_id || !header.parent_artifact_id || !header.creator_event_id)))
    return false;
  const bool sensitive = (header.flags & kArtifactFlagSensitive) != 0;
  // A log of WebSocket messages holds what they said only in a content session,
  // so its flag says which it is instead of following from its kind.
  const bool websocket = header.kind == ArtifactKind::kWebSocketMessages;
  if (websocket != (header.capture_origin == ArtifactCaptureOrigin::kWebSocket) ||
      (websocket && (header.execution_context_id != 0 || header.creator_event_id == 0))) {
    return false;
  }
  if (!websocket &&
      (header.kind == ArtifactKind::kResponseBody || header.kind == ArtifactKind::kCanvasDataUrl ||
       IsNetworkRequestArtifact(header.kind)) != sensitive) {
    return false;
  }
  if (IsNetworkRequestArtifact(header.kind) !=
          (header.capture_origin == ArtifactCaptureOrigin::kNetworkRequest) ||
      (header.capture_origin == ArtifactCaptureOrigin::kNetworkRequest &&
       (header.execution_context_id != 0 || header.creator_event_id == 0))) {
    return false;
  }
  if ((header.kind == ArtifactKind::kStack) !=
          (header.capture_origin == ArtifactCaptureOrigin::kRequestStack) ||
      ((header.capture_origin == ArtifactCaptureOrigin::kRequestStack ||
        header.capture_origin == ArtifactCaptureOrigin::kStackScript) &&
       header.creator_event_id == 0)) {
    return false;
  }
  // The error text of a refused module belongs to the compiled script record
  // that names it.
  if (header.kind == ArtifactKind::kWasmError && header.creator_event_id == 0) {
    return false;
  }
  const bool valid_kind =
      header.kind == ArtifactKind::kJavaScript || header.kind == ArtifactKind::kWasm ||
      header.kind == ArtifactKind::kWasmError || header.kind == ArtifactKind::kSourceMap ||
      header.kind == ArtifactKind::kResponseBody || header.kind == ArtifactKind::kCanvasDataUrl ||
      header.kind == ArtifactKind::kBytecodeBuffer ||
      header.kind == ArtifactKind::kWasmGuestAdapter || IsNetworkRequestArtifact(header.kind) ||
      header.kind == ArtifactKind::kStack || websocket;
  const bool valid_origin =
      header.capture_origin == ArtifactCaptureOrigin::kUnknown ||
      header.capture_origin == ArtifactCaptureOrigin::kNetworkResponse ||
      header.capture_origin == ArtifactCaptureOrigin::kDynamicJavaScript ||
      header.capture_origin == ArtifactCaptureOrigin::kWebAssemblyCompile ||
      header.capture_origin == ArtifactCaptureOrigin::kWebAssemblyModule ||
      header.capture_origin == ArtifactCaptureOrigin::kWebAssemblyInstantiate ||
      header.capture_origin == ArtifactCaptureOrigin::kCanvasToDataUrl ||
      header.capture_origin == ArtifactCaptureOrigin::kRuntimeTypedArray ||
      header.capture_origin == ArtifactCaptureOrigin::kRuntimeAllocatingScript ||
      header.capture_origin == ArtifactCaptureOrigin::kNativeWasmGuest ||
      header.capture_origin == ArtifactCaptureOrigin::kNetworkRequest ||
      header.capture_origin == ArtifactCaptureOrigin::kRequestStack ||
      header.capture_origin == ArtifactCaptureOrigin::kStackScript ||
      header.capture_origin == ArtifactCaptureOrigin::kCompiledScript ||
      header.capture_origin == ArtifactCaptureOrigin::kWebAssemblyStreaming ||
      header.capture_origin == ArtifactCaptureOrigin::kWebAssemblyEmbedderCompile ||
      header.capture_origin == ArtifactCaptureOrigin::kWebAssemblyImported ||
      header.capture_origin == ArtifactCaptureOrigin::kWebAssemblyDeserialized ||
      header.capture_origin == ArtifactCaptureOrigin::kWebAssemblyValidate ||
      header.capture_origin == ArtifactCaptureOrigin::kShieldsInjected || websocket;
  const bool compatible_origin =
      websocket || header.capture_origin == ArtifactCaptureOrigin::kNetworkRequest ||
      header.capture_origin == ArtifactCaptureOrigin::kUnknown ||
      header.capture_origin == ArtifactCaptureOrigin::kNetworkResponse ||
      (header.kind == ArtifactKind::kJavaScript &&
       (header.capture_origin == ArtifactCaptureOrigin::kDynamicJavaScript ||
        header.capture_origin == ArtifactCaptureOrigin::kRuntimeAllocatingScript ||
        header.capture_origin == ArtifactCaptureOrigin::kStackScript ||
        header.capture_origin == ArtifactCaptureOrigin::kCompiledScript ||
        header.capture_origin == ArtifactCaptureOrigin::kShieldsInjected)) ||
      (header.kind == ArtifactKind::kStack &&
       header.capture_origin == ArtifactCaptureOrigin::kRequestStack) ||
      ((header.kind == ArtifactKind::kWasm || header.kind == ArtifactKind::kWasmError) &&
       (header.capture_origin == ArtifactCaptureOrigin::kWebAssemblyCompile ||
        header.capture_origin == ArtifactCaptureOrigin::kWebAssemblyModule ||
        header.capture_origin == ArtifactCaptureOrigin::kWebAssemblyInstantiate ||
        header.capture_origin == ArtifactCaptureOrigin::kWebAssemblyStreaming ||
        header.capture_origin == ArtifactCaptureOrigin::kWebAssemblyEmbedderCompile ||
        header.capture_origin == ArtifactCaptureOrigin::kWebAssemblyImported ||
        header.capture_origin == ArtifactCaptureOrigin::kWebAssemblyDeserialized ||
        header.capture_origin == ArtifactCaptureOrigin::kWebAssemblyValidate)) ||
      (header.kind == ArtifactKind::kCanvasDataUrl &&
       header.capture_origin == ArtifactCaptureOrigin::kCanvasToDataUrl) ||
      (header.kind == ArtifactKind::kBytecodeBuffer &&
       header.capture_origin == ArtifactCaptureOrigin::kRuntimeTypedArray) ||
      ((header.kind == ArtifactKind::kBytecodeBuffer ||
        header.kind == ArtifactKind::kWasmGuestAdapter) &&
       header.capture_origin == ArtifactCaptureOrigin::kNativeWasmGuest);
  const bool runtime_has_context =
      websocket || header.capture_origin == ArtifactCaptureOrigin::kUnknown ||
      header.capture_origin == ArtifactCaptureOrigin::kNetworkResponse ||
      header.capture_origin == ArtifactCaptureOrigin::kCanvasToDataUrl ||
      header.capture_origin == ArtifactCaptureOrigin::kNetworkRequest ||
      header.execution_context_id != 0;
  return valid_kind && valid_origin && compatible_origin && runtime_has_context;
}

const char* ArtifactKindName(const ArtifactKind kind) noexcept {
  switch (kind) {
    case ArtifactKind::kJavaScript:
      return "javascript";
    case ArtifactKind::kWasm:
      return "wasm";
    case ArtifactKind::kSourceMap:
      return "source_map";
    case ArtifactKind::kResponseBody:
      return "response_body";
    case ArtifactKind::kCanvasDataUrl:
      return "canvas_data_url";
    case ArtifactKind::kBytecodeBuffer:
      return "bytecode_buffer";
    case ArtifactKind::kWasmGuestAdapter:
      return "wasm_guest_adapter";
    case ArtifactKind::kRequestBody:
      return "request_body";
    case ArtifactKind::kRequestTarget:
      return "request_target";
    case ArtifactKind::kRequestHeaders:
      return "request_headers";
    case ArtifactKind::kResponseHeaders:
      return "response_headers";
    case ArtifactKind::kCookieList:
      return "cookie_list";
    case ArtifactKind::kStack:
      return "stack";
    case ArtifactKind::kWasmError:
      return "wasm_error";
    case ArtifactKind::kWebSocketMessages:
      return "websocket_messages";
    case ArtifactKind::kUnknown:
      return "unknown";
  }
  return "unknown";
}

const char* ArtifactCaptureOriginName(const ArtifactCaptureOrigin origin) noexcept {
  switch (origin) {
    case ArtifactCaptureOrigin::kNetworkResponse:
      return "network_response";
    case ArtifactCaptureOrigin::kDynamicJavaScript:
      return "dynamic_javascript";
    case ArtifactCaptureOrigin::kWebAssemblyCompile:
      return "webassembly_compile";
    case ArtifactCaptureOrigin::kWebAssemblyModule:
      return "webassembly_module";
    case ArtifactCaptureOrigin::kWebAssemblyInstantiate:
      return "webassembly_instantiate";
    case ArtifactCaptureOrigin::kCanvasToDataUrl:
      return "canvas_to_data_url";
    case ArtifactCaptureOrigin::kRuntimeTypedArray:
      return "runtime_typed_array";
    case ArtifactCaptureOrigin::kRuntimeAllocatingScript:
      return "runtime_allocating_script";
    case ArtifactCaptureOrigin::kCompiledScript:
      return "compiled_script";
    case ArtifactCaptureOrigin::kShieldsInjected:
      return "shields_injected";
    case ArtifactCaptureOrigin::kWebSocket:
      return "websocket";
    case ArtifactCaptureOrigin::kNativeWasmGuest:
      return "native_wasm_guest";
    case ArtifactCaptureOrigin::kNetworkRequest:
      return "network_request";
    case ArtifactCaptureOrigin::kRequestStack:
      return "request_stack";
    case ArtifactCaptureOrigin::kStackScript:
      return "stack_script";
    case ArtifactCaptureOrigin::kWebAssemblyStreaming:
      return "webassembly_streaming";
    case ArtifactCaptureOrigin::kWebAssemblyEmbedderCompile:
      return "webassembly_embedder_compile";
    case ArtifactCaptureOrigin::kWebAssemblyImported:
      return "webassembly_imported";
    case ArtifactCaptureOrigin::kWebAssemblyDeserialized:
      return "webassembly_deserialized";
    case ArtifactCaptureOrigin::kWebAssemblyValidate:
      return "webassembly_validate";
    case ArtifactCaptureOrigin::kUnknown:
      return "unknown";
  }
  return "unknown";
}

const char* ArtifactCompletionName(const ArtifactCompletion completion) noexcept {
  switch (completion) {
    case ArtifactCompletion::kAborted:
      return "aborted";
    case ArtifactCompletion::kCancelled:
      return "cancelled";
    case ArtifactCompletion::kUnobserved:
      return "unobserved";
    case ArtifactCompletion::kWhole:
      break;
  }
  return "";
}

ArtifactReceiveStatus ArtifactReceiver::ReceiveOne(std::istream& stream) {
  last_error_.clear();
  last_artifact_id_ = 0;
  protocol_version_ = kArtifactProtocolVersion;
  stream_position_ = ArtifactStreamPosition::kUnsynchronized;
  // Both frame kinds start with magic, version and size; reading only those
  // first never blocks a socket on bytes past a shorter frame.
  std::array<char, 8> prefix{};
  stream.read(prefix.data(), static_cast<std::streamsize>(prefix.size()));
  if (stream.gcount() == 0 && stream.eof()) {
    stream_position_ = ArtifactStreamPosition::kFrameBoundary;
    return ArtifactReceiveStatus::kEndOfStream;
  }
  if (stream.gcount() != static_cast<std::streamsize>(prefix.size())) {
    return Reject(ArtifactReceiveStatus::kInvalid, "Truncated artifact header");
  }
  std::uint32_t magic = 0;
  std::memcpy(&magic, prefix.data(), sizeof(magic));
  if (magic == kArtifactStreamMagic) {
    ArtifactStreamFrame frame;
    std::memcpy(reinterpret_cast<char*>(&frame), prefix.data(), prefix.size());
    stream.read(reinterpret_cast<char*>(&frame) + prefix.size(),
                static_cast<std::streamsize>(sizeof(frame) - prefix.size()));
    if (stream.gcount() != static_cast<std::streamsize>(sizeof(frame) - prefix.size())) {
      return Reject(ArtifactReceiveStatus::kInvalid, "Truncated artifact stream frame");
    }
    protocol_version_ = kArtifactStreamProtocolVersion;
    last_artifact_id_ = frame.artifact_id;
    return ReceiveStreamFrame(stream, frame);
  }
  ArtifactHeader header{};
  std::memcpy(reinterpret_cast<char*>(&header), prefix.data(), prefix.size());
  stream.read(reinterpret_cast<char*>(&header) + prefix.size(),
              static_cast<std::streamsize>(sizeof(header) - prefix.size()));
  if (stream.gcount() != static_cast<std::streamsize>(sizeof(header) - prefix.size())) {
    return Reject(ArtifactReceiveStatus::kInvalid, "Truncated artifact header");
  }
  last_artifact_id_ = header.artifact_id;
  if (header.protocol_version == kArtifactStreamProtocolVersion) {
    protocol_version_ = kArtifactStreamProtocolVersion;
  }
  return ReceiveWhole(stream, header);
}

ArtifactReceiveStatus ArtifactReceiver::ReceiveWhole(std::istream& stream,
                                                     const ArtifactHeader& header) {
  if (!IsValidArtifactHeader(header)) {
    return Reject(ArtifactReceiveStatus::kInvalid, "Invalid artifact header");
  }
  if (limits_.expected_session_id != 0 && header.session_id != limits_.expected_session_id) {
    return Reject(ArtifactReceiveStatus::kInvalid,
                  "Artifact session does not match the authenticated connection");
  }
  const bool open = header.protocol_version == kArtifactStreamProtocolVersion;
  // The header is valid and bounds both metadata lengths, so the remaining
  // frame length is trusted from here: a rejection consumes it, keeping the
  // stream at a frame boundary.
  const std::uint64_t metadata_size =
      static_cast<std::uint64_t>(header.url_size) + header.mime_type_size;
  if (store_state_ == StoreState::kFailed) {
    return RejectFrame(stream, metadata_size, header.content_size, ArtifactReceiveStatus::kIoError,
                       "Artifact store stopped accepting after an unrecoverable manifest failure");
  }
  if ((header.flags & kArtifactFlagSensitive) != 0 && !limits_.allow_sensitive) {
    return RejectFrame(stream, metadata_size, header.content_size,
                       ArtifactReceiveStatus::kSensitiveCaptureDisabled,
                       "Sensitive content capture is disabled");
  }
  if (artifact_ids_.contains(header.artifact_id) || streams_.contains(header.artifact_id)) {
    return RejectFrame(stream, metadata_size, header.content_size, ArtifactReceiveStatus::kConflict,
                       "Artifact identifier already exists");
  }
  // An open header declares no size; its data frames are checked as they come.
  ArtifactReceiveStatus refusal = ArtifactReceiveStatus::kAccepted;
  if (const char* const why = DiskReserveRefusal(header.content_size, refusal)) {
    return RejectFrame(stream, metadata_size, header.content_size, refusal, why);
  }

  std::string url(header.url_size, '\0');
  std::string mime_type(header.mime_type_size, '\0');
  stream.read(url.data(), static_cast<std::streamsize>(url.size()));
  if (stream.gcount() != static_cast<std::streamsize>(url.size())) {
    return Reject(ArtifactReceiveStatus::kInvalid, "Truncated artifact URL");
  }
  stream.read(mime_type.data(), static_cast<std::streamsize>(mime_type.size()));
  if (stream.gcount() != static_cast<std::streamsize>(mime_type.size())) {
    return Reject(ArtifactReceiveStatus::kInvalid, "Truncated artifact MIME type");
  }
  if (!IsValidUtf8(url) || !IsValidUtf8(mime_type)) {
    return RejectFrame(stream, 0, header.content_size, ArtifactReceiveStatus::kInvalid,
                       "Artifact metadata is not valid printable UTF-8");
  }

  const int directory = evidence_guard_.Directory();
  const std::string temporary_name = StreamFileName(header.artifact_id);
  EvidenceFile temporary;
  temporary.Open(EvidenceGuard::OpenFile(directory, temporary_name, O_WRONLY | O_CREAT | O_EXCL),
                 true);
  if (!temporary) {
    return RejectFrame(stream, 0, header.content_size, ArtifactReceiveStatus::kIoError,
                       "Unable to create safe temporary artifact file");
  }
  const auto remove_temporary = [&] { return unlinkat(directory, temporary_name.c_str(), 0) == 0; };
  if (open) {
    stream_position_ = ArtifactStreamPosition::kFrameBoundary;
    temporary.close();
    if (!temporary) {
      remove_temporary();
      return Reject(ArtifactReceiveStatus::kIoError, "Unable to create artifact stream file");
    }
    auto opened = std::make_unique<Stream>();
    opened->header = header;
    opened->header.protocol_version = kArtifactProtocolVersion;
    opened->creator_pending =
        header.creator_event_id == 0 && header.kind == ArtifactKind::kRequestBody;
    opened->url = std::move(url);
    opened->mime_type = std::move(mime_type);
    opened->temporary_name = temporary_name;
    streams_.emplace(header.artifact_id, std::move(opened));
    SaturatingAdd(stats_.streams_opened, 1);
    return ArtifactReceiveStatus::kAccepted;
  }

  Sha256 sha256;
  std::array<std::uint8_t, 64 * 1024> buffer{};
  std::uint64_t remaining = header.content_size;
  while (remaining > 0) {
    const std::size_t requested = static_cast<std::size_t>(
        std::min<std::uint64_t>(remaining, static_cast<std::uint64_t>(buffer.size())));
    stream.read(reinterpret_cast<char*>(buffer.data()), static_cast<std::streamsize>(requested));
    const std::streamsize received = stream.gcount();
    if (received <= 0) {
      temporary.close();
      remove_temporary();
      return Reject(ArtifactReceiveStatus::kInvalid, "Truncated artifact content");
    }
    const auto received_size = static_cast<std::size_t>(received);
    remaining -= static_cast<std::uint64_t>(received_size);
    temporary.write(reinterpret_cast<const char*>(buffer.data()), received);
    if (!temporary) {
      temporary.close();
      remove_temporary();
      return RejectFrame(stream, 0, remaining, ArtifactReceiveStatus::kIoError,
                         "Unable to write artifact content");
    }
    sha256.Update(buffer.data(), received_size);
  }
  // Every declared byte has been read; whatever follows, the next frame
  // starts here.
  stream_position_ = ArtifactStreamPosition::kFrameBoundary;
  temporary.flush();
  if (!temporary || fsync(temporary.Descriptor()) != 0) {
    temporary.close();
    remove_temporary();
    return Reject(ArtifactReceiveStatus::kIoError, "Unable to durably flush artifact content");
  }
  temporary.close();
  if (!temporary) {
    remove_temporary();
    return Reject(ArtifactReceiveStatus::kIoError, "Unable to close artifact content");
  }

  const std::array<std::uint8_t, 32> digest = sha256.Final();
  if (!IsZeroDigest(header.expected_sha256) && digest != header.expected_sha256) {
    remove_temporary();
    return Reject(ArtifactReceiveStatus::kInvalid, "Artifact SHA-256 mismatch");
  }
  return Publish(header, url, mime_type, temporary_name, digest, ArtifactCompletion::kWhole);
}

ArtifactReceiverStats ArtifactReceiver::Stats() const noexcept {
  return stats_;
}

const std::vector<ArtifactAbortedStream>& ArtifactReceiver::AbortedStreams() const noexcept {
  return aborted_streams_;
}

std::uint64_t ArtifactReceiver::StoredBytes() const noexcept {
  return stored_bytes_;
}

std::uint64_t ArtifactReceiver::ManifestBytes() const noexcept {
  return manifest_bytes_;
}

int ArtifactReceiver::StoreDirectoryDescriptor() const noexcept {
  return evidence_guard_.Directory();
}

bool ArtifactReceiver::SyncStore(const bool full) noexcept {
  const auto sync = [full](const int descriptor) {
#if defined(F_FULLFSYNC)
    if (full && fcntl(descriptor, F_FULLFSYNC) == 0) {
      return true;
    }
#endif
    static_cast<void>(full);
    return fsync(descriptor) == 0;
  };
  const int manifest =
      EvidenceGuard::OpenFile(evidence_guard_.Directory(), "manifest.jsonl", O_RDONLY);
  bool synced = manifest < 0 ? errno == ENOENT : sync(manifest);
  if (manifest >= 0) {
    close(manifest);
  }
  synced = sync(evidence_guard_.Directory()) && synced;
  return sync(blob_directory_.Descriptor()) && synced;
}

std::uint64_t ArtifactReceiver::LastArtifactId() const noexcept {
  return last_artifact_id_;
}

const std::string& ArtifactReceiver::LastError() const noexcept {
  return last_error_;
}

ArtifactStreamPosition ArtifactReceiver::StreamPosition() const noexcept {
  return stream_position_;
}

std::uint16_t ArtifactReceiver::ProtocolVersion() const noexcept {
  return protocol_version_;
}

std::size_t ArtifactReceiver::OpenStreams() const noexcept {
  return streams_.size();
}

std::uint64_t ArtifactReceiver::RemovedStreamFiles() const noexcept {
  return removed_stream_files_;
}

std::uint64_t ArtifactReceiver::RecoveredManifestBytes() const noexcept {
  return recovered_manifest_bytes_;
}

ArtifactReceiveStatus ArtifactReceiver::Reject(const ArtifactReceiveStatus status,
                                               std::string message) {
  last_error_ = std::move(message);
  switch (status) {
    case ArtifactReceiveStatus::kInvalid:
      SaturatingAdd(stats_.invalid, 1);
      break;
    case ArtifactReceiveStatus::kSensitiveCaptureDisabled:
      SaturatingAdd(stats_.sensitive_rejected, 1);
      break;
    case ArtifactReceiveStatus::kConflict:
      SaturatingAdd(stats_.conflicts, 1);
      break;
    case ArtifactReceiveStatus::kIoError:
      SaturatingAdd(stats_.io_errors, 1);
      break;
    case ArtifactReceiveStatus::kDiskReserve:
      SaturatingAdd(stats_.disk_reserve, 1);
      break;
    case ArtifactReceiveStatus::kAccepted:
    case ArtifactReceiveStatus::kEndOfStream:
    case ArtifactReceiveStatus::kTooLarge:
      break;
  }
  return status;
}

ArtifactReceiveStatus ArtifactReceiver::RejectFrame(std::istream& stream,
                                                    const std::uint64_t unread_metadata,
                                                    const std::uint64_t unread_content,
                                                    const ArtifactReceiveStatus status,
                                                    std::string message) {
  // Reading the rest of the frame before the acknowledgment also lets a
  // sender that is still writing finish and read this status, rather than
  // fail on a closed connection and record an I/O error instead. Discarding
  // costs no memory, so every size is read through.
  std::uint64_t remaining = unread_metadata + unread_content;
  // read(), not ignore(): libstdc++'s ignore(n) peeks one byte past n, which
  // blocks on a socket whose sender is waiting for this acknowledgment.
  std::array<char, 64 * 1024> discarded{};
  while (remaining > 0) {
    const auto requested = static_cast<std::streamsize>(
        std::min(remaining, static_cast<std::uint64_t>(discarded.size())));
    stream.read(discarded.data(), requested);
    if (stream.gcount() != requested) {
      break;
    }
    remaining -= static_cast<std::uint64_t>(requested);
  }
  if (remaining == 0) {
    stream_position_ = ArtifactStreamPosition::kFrameBoundary;
  }
  return Reject(status, std::move(message));
}

}  // namespace reb
