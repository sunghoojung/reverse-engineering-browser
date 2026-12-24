#include "reb/artifact.hpp"

#include <dirent.h>
#include <fcntl.h>
#include <sys/statvfs.h>
#include <unistd.h>

#include <array>
#include <cerrno>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <iomanip>
#include <limits>
#include <sstream>
#include <stdexcept>
#include <string>
#include <string_view>
#include <system_error>
#include <utility>

#include "artifact_internal.hpp"

namespace reb {
namespace artifact_detail {

std::string DigestHex(const std::array<std::uint8_t, 32>& digest) {
  constexpr char kHex[] = "0123456789abcdef";
  std::string result;
  result.resize(digest.size() * 2);
  for (std::size_t index = 0; index < digest.size(); ++index) {
    result[index * 2] = kHex[digest[index] >> 4U];
    result[index * 2 + 1] = kHex[digest[index] & 0x0fU];
  }
  return result;
}

}  // namespace artifact_detail

namespace {

using artifact_detail::CompleteManifestBytes;
using artifact_detail::DigestHex;
using artifact_detail::IsZeroDigest;
using artifact_detail::kUnreadableManifest;
using artifact_detail::ParseManifestRecord;
using artifact_detail::RemoveAbandonedStreamFiles;
using artifact_detail::SaturatingAdd;
using artifact_detail::TruncateManifest;

std::string JsonEscape(const std::string_view text) {
  std::ostringstream output;
  for (const char raw_character : text) {
    const auto character = static_cast<unsigned char>(raw_character);
    switch (character) {
      case '"':
        output << "\\\"";
        break;
      case '\\':
        output << "\\\\";
        break;
      case '\b':
        output << "\\b";
        break;
      case '\f':
        output << "\\f";
        break;
      case '\n':
        output << "\\n";
        break;
      case '\r':
        output << "\\r";
        break;
      case '\t':
        output << "\\t";
        break;
      default:
        if (character < 0x20U) {
          output << "\\u" << std::hex << std::setw(4) << std::setfill('0')
                 << static_cast<unsigned int>(character) << std::dec;
        } else {
          output << static_cast<char>(character);
        }
    }
  }
  return output.str();
}

}  // namespace

ArtifactReceiver::ArtifactReceiver(std::filesystem::path store_directory,
                                   ArtifactReceiverLimits limits)
    : store_directory_(std::move(store_directory)), limits_(limits) {
  std::error_code error;
  const bool created_store = std::filesystem::create_directories(store_directory_, error);
  if (error) {
    throw std::runtime_error("Unable to create artifact store: " + error.message());
  }
  if (created_store) {
    std::filesystem::permissions(store_directory_, std::filesystem::perms::owner_all,
                                 std::filesystem::perm_options::replace, error);
  }
  if (error) {
    throw std::runtime_error("Unable to secure artifact store: " + error.message());
  }
  if (!evidence_guard_.Acquire(store_directory_, "evidence.reb-lock-v1")) {
    throw std::runtime_error("Artifact store is busy or has an unsupported evidence guard");
  }
  const int directory = evidence_guard_.Directory();
  if (!RemoveAbandonedStreamFiles(directory, removed_stream_files_)) {
    throw std::runtime_error("Unable to remove partial artifact stream files");
  }
  if (!blob_directory_.Open(directory, "blobs")) {
    throw std::runtime_error("Unable to open safe artifact blob directory");
  }
  const int iterator_descriptor = dup(blob_directory_.Descriptor());
  DIR* const entries = iterator_descriptor < 0 ? nullptr : fdopendir(iterator_descriptor);
  if (!entries) {
    if (iterator_descriptor >= 0) {
      close(iterator_descriptor);
    }
    throw std::runtime_error("Unable to inspect artifact blob directory");
  }
  bool valid_blobs = true;
  while (true) {
    errno = 0;
    const auto* entry = readdir(entries);
    if (!entry) {
      valid_blobs = errno == 0;
      break;
    }
    const std::string name(entry->d_name);
    if (!name.ends_with(".bin")) {
      continue;
    }
    struct stat metadata {};
    if (fstatat(blob_directory_.Descriptor(), name.c_str(), &metadata, AT_SYMLINK_NOFOLLOW) != 0 ||
        !EvidenceGuard::SafeFile(metadata) || metadata.st_size < 0 ||
        static_cast<std::uint64_t>(metadata.st_size) >
            std::numeric_limits<std::uint64_t>::max() - stored_bytes_) {
      valid_blobs = false;
      break;
    }
    stored_bytes_ += static_cast<std::uint64_t>(metadata.st_size);
  }
  closedir(entries);
  if (!valid_blobs) {
    throw std::runtime_error("Existing artifact blobs are unsafe");
  }
  struct stat metadata {};
  if (fstatat(directory, "manifest.jsonl", &metadata, AT_SYMLINK_NOFOLLOW) != 0) {
    if (errno == ENOENT) {
      return;
    }
    throw std::runtime_error("Unable to inspect artifact manifest");
  }
  if (!EvidenceGuard::SafeFile(metadata) || metadata.st_size < 0) {
    throw std::runtime_error("Existing artifact manifest is unsafe");
  }
  manifest_bytes_ = static_cast<std::uint64_t>(metadata.st_size);
  EvidenceFile manifest;
  manifest.Open(EvidenceGuard::OpenFile(directory, "manifest.jsonl", O_RDONLY), false);
  if (!manifest) {
    throw std::runtime_error("Unable to read safe artifact manifest");
  }
  const std::uint64_t complete_bytes =
      CompleteManifestBytes(manifest.Descriptor(), manifest_bytes_);
  if (complete_bytes == kUnreadableManifest) {
    throw std::runtime_error("Unable to inspect the end of the artifact manifest");
  }
  if (complete_bytes != manifest_bytes_) {
    // Only an interrupted append leaves a final record without its newline.
    // That record was never acknowledged, so the browser already reported it
    // as failed; keeping it would claim an artifact the evidence says is
    // missing. Cut it back and report the removed byte count to the caller.
    if (!TruncateManifest(directory, complete_bytes)) {
      throw std::runtime_error("Unable to remove an incomplete final artifact manifest record");
    }
    recovered_manifest_bytes_ = manifest_bytes_ - complete_bytes;
    manifest_bytes_ = complete_bytes;
  }
  std::string line;
  while (std::getline(manifest, line)) {
    std::uint64_t artifact_id = 0;
    std::uint64_t session_id = 0;
    if (!ParseManifestRecord(line, artifact_id, session_id) ||
        (limits_.expected_session_id != 0 && session_id != limits_.expected_session_id) ||
        !artifact_ids_.insert(artifact_id).second) {
      throw std::runtime_error(
          "Artifact manifest contains an invalid, duplicate, or mismatched record");
    }
  }
  if (!manifest.eof() || manifest.Failed()) {
    throw std::runtime_error("Unable to read artifact manifest");
  }
}

ArtifactReceiveStatus ArtifactReceiver::Publish(const ArtifactHeader& header,
                                                const std::string& url,
                                                const std::string& mime_type,
                                                const std::string& temporary_name,
                                                const std::array<std::uint8_t, 32>& digest,
                                                const ArtifactCompletion completion) {
  const int directory = evidence_guard_.Directory();
  const auto remove_temporary = [&] { return unlinkat(directory, temporary_name.c_str(), 0) == 0; };
  if (store_state_ == StoreState::kFailed) {
    remove_temporary();
    return Reject(ArtifactReceiveStatus::kIoError,
                  "Artifact store stopped accepting after an unrecoverable manifest failure");
  }
  const std::string digest_hex = DigestHex(digest);
  const std::string blob_name = digest_hex + ".bin";
  bool blob_created = false;
  if (linkat(directory, temporary_name.c_str(), blob_directory_.Descriptor(), blob_name.c_str(),
             0) != 0) {
    if (errno != EEXIST) {
      remove_temporary();
      return Reject(ArtifactReceiveStatus::kIoError, "Unable to commit artifact blob");
    }
    const int existing = EvidenceGuard::OpenFile(blob_directory_.Descriptor(), blob_name, O_RDONLY);
    if (existing < 0) {
      remove_temporary();
      return Reject(ArtifactReceiveStatus::kIoError, "Existing artifact blob is unsafe");
    }
    close(existing);
  } else {
    // The blob is on disk from here, so it counts until it is retired again.
    blob_created = true;
    stored_bytes_ += header.content_size;
  }
  // Removes a blob this frame created while no manifest record names it. A
  // blob that cannot be removed stays counted, as a restart would count it.
  const auto retire_blob = [&] {
    if (blob_created && unlinkat(blob_directory_.Descriptor(), blob_name.c_str(), 0) == 0) {
      stored_bytes_ -= header.content_size;
      static_cast<void>(fsync(blob_directory_.Descriptor()));
    }
  };
  if (!remove_temporary()) {
    retire_blob();
    return Reject(ArtifactReceiveStatus::kIoError, "Unable to retire temporary artifact link");
  }
  if (fsync(blob_directory_.Descriptor()) != 0 || fsync(directory) != 0) {
    retire_blob();
    return Reject(ArtifactReceiveStatus::kIoError, "Unable to durably commit artifact directories");
  }

  std::ostringstream manifest_entry;
  manifest_entry << "{\"protocol_version\":1,\"artifact_id\":\"" << header.artifact_id
                 << "\",\"session_id\":\"" << header.session_id << "\",\"navigation_id\":\""
                 << header.navigation_id << "\",\"frame_id\":\"" << header.frame_id
                 << "\",\"parent_artifact_id\":\"" << header.parent_artifact_id
                 << "\",\"creator_event_id\":\"" << header.creator_event_id
                 << "\",\"execution_context_id\":\"" << header.execution_context_id
                 << "\",\"capture_origin\":\"" << ArtifactCaptureOriginName(header.capture_origin)
                 << "\",\"kind\":\"" << ArtifactKindName(header.kind) << "\",\"url\":\""
                 << JsonEscape(url) << "\",\"mime_type\":\"" << JsonEscape(mime_type)
                 << "\",\"byte_size\":" << header.content_size << ",\"sha256\":\"" << digest_hex
                 << "\",\"sensitive\":"
                 << ((header.flags & kArtifactFlagSensitive) != 0 ? "true" : "false")
                 << ",\"content_path\":\"blobs/" << digest_hex << ".bin\"";
  if (completion != ArtifactCompletion::kWhole) {
    manifest_entry << ",\"completion\":\"" << ArtifactCompletionName(completion) << '"';
  }
  manifest_entry << "}\n";
  const std::string manifest_line = manifest_entry.str();

  EvidenceFile manifest;
  manifest.Open(EvidenceGuard::OpenFile(directory, "manifest.jsonl", O_WRONLY | O_APPEND | O_CREAT),
                true);
  if (!manifest) {
    retire_blob();
    return Reject(ArtifactReceiveStatus::kIoError, "Unable to open safe artifact manifest");
  }
  struct stat manifest_metadata {};
  if (fstat(manifest.Descriptor(), &manifest_metadata) != 0 ||
      static_cast<std::uint64_t>(manifest_metadata.st_size) != manifest_bytes_) {
    // Appending after bytes this receiver did not write would hide them behind
    // an acknowledged record.
    manifest.close();
    retire_blob();
    store_state_ = StoreState::kFailed;
    return Reject(ArtifactReceiveStatus::kIoError,
                  "Artifact manifest changed outside this receiver; refusing further artifacts");
  }
  manifest << manifest_line;
  manifest.flush();
  bool durable = static_cast<bool>(manifest) && fsync(manifest.Descriptor()) == 0;
  manifest.close();
  durable = durable && static_cast<bool>(manifest) && fsync(directory) == 0;
  if (!durable) {
    // Nothing is acknowledged yet, so remove whatever part of the record
    // reached the file. Only then may the blob it names be retired.
    if (!RestoreManifest()) {
      store_state_ = StoreState::kFailed;
      return Reject(ArtifactReceiveStatus::kIoError,
                    "Unable to durably append or roll back the artifact manifest; refusing "
                    "further artifacts");
    }
    retire_blob();
    return Reject(ArtifactReceiveStatus::kIoError,
                  "Unable to durably append artifact manifest; the record was rolled back");
  }

  manifest_bytes_ += manifest_line.size();
  artifact_ids_.insert(header.artifact_id);
  SaturatingAdd(stats_.accepted, 1);
  SaturatingAdd(stats_.bytes_accepted, header.content_size);
  return ArtifactReceiveStatus::kAccepted;
}

const char* ArtifactReceiver::DiskReserveRefusal(const std::uint64_t bytes,
                                                 ArtifactReceiveStatus& status) const noexcept {
  // Read at every admission rather than cached: fstatvfs costs well under a
  // microsecond, about 1% of hashing and writing one 64 KiB frame, and each
  // reading also counts what other writers on the volume used since the last.
  struct statvfs volume {};
  if (fstatvfs(evidence_guard_.Directory(), &volume) != 0) {
    status = ArtifactReceiveStatus::kIoError;
    return "Unable to read the free space of the artifact store's volume";
  }
  // Blocks available to this user, so a root-only reserve never counts.
  const std::uint64_t blocks = volume.f_bavail;
  const std::uint64_t block_size = volume.f_frsize;
  constexpr std::uint64_t kMax = std::numeric_limits<std::uint64_t>::max();
  const std::uint64_t available =
      block_size != 0 && blocks > kMax / block_size ? kMax : blocks * block_size;
  if (available >= limits_.disk_reserve_bytes && bytes <= available - limits_.disk_reserve_bytes) {
    return nullptr;
  }
  status = ArtifactReceiveStatus::kDiskReserve;
  return "Artifact would leave less free space on the store's volume than its reserve";
}

bool ArtifactReceiver::RestoreManifest() noexcept {
  return TruncateManifest(evidence_guard_.Directory(), manifest_bytes_);
}

}  // namespace reb
