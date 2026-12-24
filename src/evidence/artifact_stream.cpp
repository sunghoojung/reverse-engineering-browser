#include "reb/artifact.hpp"

#include <dirent.h>
#include <fcntl.h>
#include <unistd.h>

#include <algorithm>
#include <array>
#include <cerrno>
#include <cstddef>
#include <cstdint>
#include <istream>
#include <memory>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "artifact_internal.hpp"

namespace reb {
namespace artifact_detail {

std::string StreamFileName(const std::uint64_t artifact_id) {
  return "artifact-" + std::to_string(artifact_id) + ".part";
}

namespace {

// Whether `name` is a file StreamFileName produced.
[[nodiscard]] bool IsStreamFileName(const std::string_view name) noexcept {
  constexpr std::string_view kPrefix = "artifact-";
  constexpr std::string_view kSuffix = ".part";
  if (!name.starts_with(kPrefix) || !name.ends_with(kSuffix) ||
      name.size() <= kPrefix.size() + kSuffix.size()) {
    return false;
  }
  const std::string_view digits =
      name.substr(kPrefix.size(), name.size() - kPrefix.size() - kSuffix.size());
  return std::all_of(digits.begin(), digits.end(),
                     [](const char value) { return value >= '0' && value <= '9'; });
}

}  // namespace

// Unlinks the partial stream files a killed receiver left. The evidence guard
// is exclusive, so none can belong to a live stream. They sit outside the
// manifest and the byte limit, and a request or response body is sensitive, so
// they must not outlive the session that wrote them.
[[nodiscard]] bool RemoveAbandonedStreamFiles(const int directory, std::uint64_t& removed) {
  const int iterator_descriptor = dup(directory);
  DIR* const entries = iterator_descriptor < 0 ? nullptr : fdopendir(iterator_descriptor);
  if (!entries) {
    if (iterator_descriptor >= 0) {
      close(iterator_descriptor);
    }
    return false;
  }
  rewinddir(entries);
  std::vector<std::string> names;
  bool valid = true;
  while (true) {
    errno = 0;
    const auto* entry = readdir(entries);
    if (!entry) {
      valid = errno == 0;
      break;
    }
    if (IsStreamFileName(entry->d_name)) {
      names.emplace_back(entry->d_name);
    }
  }
  rewinddir(entries);
  closedir(entries);
  for (const std::string& name : names) {
    if (unlinkat(directory, name.c_str(), 0) != 0) {
      valid = false;
      break;
    }
    ++removed;
  }
  return valid;
}

}  // namespace artifact_detail

namespace {

using artifact_detail::DigestHex;
using artifact_detail::IsZeroDigest;
using artifact_detail::SaturatingAdd;
using artifact_detail::Sha256;
using artifact_detail::StreamFileName;

}  // namespace

ArtifactReceiver::~ArtifactReceiver() {
  AbandonStreams();
}

ArtifactReceiveStatus ArtifactReceiver::ReceiveStreamFrame(std::istream& stream,
                                                           const ArtifactStreamFrame& frame) {
  const bool data = frame.op == ArtifactStreamOp::kData;
  const bool control = frame.op == ArtifactStreamOp::kCheckpoint ||
                       frame.op == ArtifactStreamOp::kEnd || frame.op == ArtifactStreamOp::kAbort;
  if (frame.protocol_version != kArtifactStreamProtocolVersion ||
      frame.frame_size != kArtifactStreamFrameSize ||
      (frame.completion != ArtifactCompletion::kWhole &&
       (frame.op != ArtifactStreamOp::kEnd || *ArtifactCompletionName(frame.completion) == '\0')) ||
      frame.session_id == 0 || frame.artifact_id == 0 || (!data && !control) ||
      (data ? frame.data_size == 0 || frame.data_size > kMaxArtifactStreamChunkBytes
            : frame.data_size != 0) ||
      (data && frame.value != 0) ||
      (frame.op == ArtifactStreamOp::kAbort &&
       frame.value > static_cast<std::uint64_t>(ArtifactStreamAbortReason::kAlreadyStored)) ||
      ((data || frame.op == ArtifactStreamOp::kAbort) &&
       (frame.content_size != 0 || !IsZeroDigest(frame.expected_sha256)))) {
    return Reject(ArtifactReceiveStatus::kInvalid, "Invalid artifact stream frame");
  }
  if (limits_.expected_session_id != 0 && frame.session_id != limits_.expected_session_id) {
    return Reject(ArtifactReceiveStatus::kInvalid,
                  "Artifact stream does not match the authenticated connection");
  }
  // Every answer to a checkpoint names its snapshot, refusals included.
  if (frame.op == ArtifactStreamOp::kCheckpoint) {
    last_artifact_id_ = frame.value;
  }
  const auto found = streams_.find(frame.artifact_id);
  if (found == streams_.end() || found->second->header.session_id != frame.session_id) {
    return RejectFrame(stream, 0, frame.data_size, ArtifactReceiveStatus::kInvalid,
                       "Unknown artifact stream");
  }
  Stream& open = *found->second;
  if (store_state_ == StoreState::kFailed) {
    DropStream(frame.artifact_id);
    return RejectFrame(stream, 0, frame.data_size, ArtifactReceiveStatus::kIoError,
                       "Artifact store stopped accepting after an unrecoverable manifest failure");
  }
  if (!data) {
    stream_position_ = ArtifactStreamPosition::kFrameBoundary;
    if (frame.op == ArtifactStreamOp::kAbort) {
      AbortStream(frame.artifact_id, static_cast<ArtifactStreamAbortReason>(frame.value));
      return ArtifactReceiveStatus::kAccepted;
    }
    return frame.op == ArtifactStreamOp::kCheckpoint ? Checkpoint(open, frame)
                                                     : End(frame.artifact_id, frame);
  }
  ArtifactReceiveStatus refusal = ArtifactReceiveStatus::kAccepted;
  if (const char* const why = DiskReserveRefusal(frame.data_size, refusal)) {
    DropStream(frame.artifact_id);
    return RejectFrame(stream, 0, frame.data_size, refusal, why);
  }
  std::array<std::uint8_t, kMaxArtifactStreamChunkBytes> buffer{};
  stream.read(reinterpret_cast<char*>(buffer.data()),
              static_cast<std::streamsize>(frame.data_size));
  if (stream.gcount() != static_cast<std::streamsize>(frame.data_size)) {
    DropStream(frame.artifact_id);
    return Reject(ArtifactReceiveStatus::kInvalid, "Truncated artifact stream data");
  }
  stream_position_ = ArtifactStreamPosition::kFrameBoundary;
  const int descriptor = EvidenceGuard::OpenFile(evidence_guard_.Directory(), open.temporary_name,
                                                 O_WRONLY | O_APPEND);
  std::size_t written = 0;
  while (descriptor >= 0 && written < frame.data_size) {
    const ssize_t count = write(descriptor, buffer.data() + written, frame.data_size - written);
    if (count <= 0 && errno != EINTR) {
      break;
    }
    written += count > 0 ? static_cast<std::size_t>(count) : 0;
  }
  if (descriptor < 0 || close(descriptor) != 0 || written != frame.data_size) {
    DropStream(frame.artifact_id);
    return Reject(ArtifactReceiveStatus::kIoError, "Unable to write artifact stream data");
  }
  open.sha256.Update(buffer.data(), frame.data_size);
  open.size += frame.data_size;
  return ArtifactReceiveStatus::kAccepted;
}

ArtifactReceiveStatus ArtifactReceiver::Checkpoint(Stream& open, const ArtifactStreamFrame& frame) {
  const std::uint64_t snapshot_id = frame.value;
  if (snapshot_id == 0 || open.creator_pending || frame.content_size != open.size) {
    DropStream(frame.artifact_id);
    return Reject(ArtifactReceiveStatus::kInvalid, "Invalid artifact stream checkpoint");
  }
  if (artifact_ids_.contains(snapshot_id) || streams_.contains(snapshot_id)) {
    return Reject(ArtifactReceiveStatus::kConflict, "Artifact identifier already exists");
  }
  // The copy writes every byte the stream holds; the stream stays open.
  ArtifactReceiveStatus refusal = ArtifactReceiveStatus::kAccepted;
  if (const char* const why = DiskReserveRefusal(open.size, refusal)) {
    return Reject(refusal, why);
  }
  Sha256 prefix = open.sha256;
  const std::array<std::uint8_t, 32> digest = prefix.Final();
  if (!IsZeroDigest(frame.expected_sha256) && digest != frame.expected_sha256) {
    DropStream(frame.artifact_id);
    return Reject(ArtifactReceiveStatus::kInvalid, "Artifact checkpoint SHA-256 mismatch");
  }
  const int directory = evidence_guard_.Directory();
  const std::string snapshot_name = StreamFileName(snapshot_id);
  EvidenceFile source;
  source.Open(EvidenceGuard::OpenFile(directory, open.temporary_name, O_RDONLY), false);
  EvidenceFile copy;
  copy.Open(EvidenceGuard::OpenFile(directory, snapshot_name, O_WRONLY | O_CREAT | O_EXCL), true);
  bool copied = static_cast<bool>(source) && static_cast<bool>(copy);
  std::array<char, 64 * 1024> buffer{};
  for (std::uint64_t remaining = open.size; copied && remaining > 0;) {
    const auto requested = static_cast<std::streamsize>(
        std::min<std::uint64_t>(remaining, static_cast<std::uint64_t>(buffer.size())));
    source.read(buffer.data(), requested);
    copied = source.gcount() == requested;
    copy.write(buffer.data(), requested);
    copied = copied && static_cast<bool>(copy);
    remaining -= static_cast<std::uint64_t>(requested);
  }
  copy.flush();
  copied = copied && static_cast<bool>(copy) && fsync(copy.Descriptor()) == 0;
  copy.close();
  source.close();
  if (!copied || !copy) {
    static_cast<void>(unlinkat(directory, snapshot_name.c_str(), 0));
    return Reject(ArtifactReceiveStatus::kIoError, "Unable to copy artifact checkpoint");
  }
  ArtifactHeader header = open.header;
  header.artifact_id = snapshot_id;
  header.content_size = open.size;
  return Publish(header, open.url, open.mime_type, snapshot_name, digest,
                 ArtifactCompletion::kWhole);
}

ArtifactReceiveStatus ArtifactReceiver::End(const std::uint64_t artifact_id,
                                            const ArtifactStreamFrame& frame) {
  const auto found = streams_.find(artifact_id);
  Stream& open = *found->second;
  ArtifactHeader header = open.header;
  header.content_size = open.size;
  if (open.creator_pending) {
    header.creator_event_id = frame.value;
  }
  const bool creator_valid = open.creator_pending ? frame.value != 0 : frame.value == 0;
  // Only a script or a module the network sent has an end of its own to name: a
  // body's is in its response_body record.
  const bool completion_valid =
      frame.completion == ArtifactCompletion::kWhole ||
      (header.capture_origin == ArtifactCaptureOrigin::kNetworkResponse &&
       (header.kind == ArtifactKind::kJavaScript || header.kind == ArtifactKind::kWasm));
  const std::array<std::uint8_t, 32> digest = open.sha256.Final();
  if (!creator_valid || !completion_valid || frame.content_size != open.size ||
      !IsValidArtifactHeader(header) ||
      (!IsZeroDigest(frame.expected_sha256) && digest != frame.expected_sha256)) {
    DropStream(artifact_id);
    return Reject(ArtifactReceiveStatus::kInvalid, "Invalid artifact stream end");
  }
  const int directory = evidence_guard_.Directory();
  const int descriptor = EvidenceGuard::OpenFile(directory, open.temporary_name, O_RDONLY);
  const bool durable = descriptor >= 0 && fsync(descriptor) == 0;
  if (descriptor >= 0) {
    close(descriptor);
  }
  if (!durable) {
    DropStream(artifact_id);
    return Reject(ArtifactReceiveStatus::kIoError, "Unable to durably flush artifact stream");
  }
  const std::unique_ptr<Stream> ended = std::move(found->second);
  streams_.erase(found);
  const ArtifactReceiveStatus published = Publish(header, ended->url, ended->mime_type,
                                                  ended->temporary_name, digest, frame.completion);
  if (published == ArtifactReceiveStatus::kAccepted) {
    SaturatingAdd(stats_.streams_finished, 1);
  }
  return published;
}

void ArtifactReceiver::DropStream(const std::uint64_t artifact_id) noexcept {
  const auto found = streams_.find(artifact_id);
  if (found == streams_.end()) {
    return;
  }
  static_cast<void>(
      unlinkat(evidence_guard_.Directory(), found->second->temporary_name.c_str(), 0));
  streams_.erase(found);
}

// Counts an abort, and whether the sender's reason for it holds. The stream's
// own bytes decide: an empty one holds nothing, and one whose digest names a
// blob on disk holds nothing that is not stored.
void ArtifactReceiver::AbortStream(const std::uint64_t artifact_id,
                                   const ArtifactStreamAbortReason reason) {
  Stream& open = *streams_.find(artifact_id)->second;
  SaturatingAdd(stats_.streams_aborted, 1);
  bool stored = false;
  if (reason == ArtifactStreamAbortReason::kAlreadyStored && open.size != 0) {
    Sha256 bytes = open.sha256;
    const int blob = EvidenceGuard::OpenFile(blob_directory_.Descriptor(),
                                             DigestHex(bytes.Final()) + ".bin", O_RDONLY);
    stored = blob >= 0;
    if (stored) {
      close(blob);
    }
  }
  if (stored) {
    SaturatingAdd(stats_.streams_aborted_stored, 1);
  } else if (reason == ArtifactStreamAbortReason::kNothingToStore && open.size == 0) {
    SaturatingAdd(stats_.streams_aborted_empty, 1);
  } else if (aborted_streams_.size() < kArtifactAbortedStreamLimit) {
    aborted_streams_.push_back({artifact_id,
                                open.creator_pending ? 0 : open.header.creator_event_id, open.size,
                                open.header.kind});
  }
  DropStream(artifact_id);
}

void ArtifactReceiver::AbandonStreams() noexcept {
  while (!streams_.empty()) {
    DropStream(streams_.begin()->first);
    SaturatingAdd(stats_.streams_abandoned, 1);
  }
}

}  // namespace reb
