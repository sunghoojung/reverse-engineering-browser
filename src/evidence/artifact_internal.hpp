// Receiver state and helpers shared by the artifact receiver sources. Only
// the artifact receiver implementation includes it.
#ifndef REB_EVIDENCE_ARTIFACT_INTERNAL_HPP_
#define REB_EVIDENCE_ARTIFACT_INTERNAL_HPP_

#include <array>
#include <cstdint>
#include <limits>
#include <string>
#include <string_view>

#include "artifact_sha256.hpp"
#include "reb/artifact.hpp"

namespace reb {
namespace artifact_detail {

std::string DigestHex(const std::array<std::uint8_t, 32>& digest);
bool IsZeroDigest(const std::array<std::uint8_t, 32>& digest) noexcept;
void SaturatingAdd(std::uint64_t& value, std::uint64_t increment) noexcept;

bool ParseManifestRecord(std::string_view line,
                         std::uint64_t& artifact_id,
                         std::uint64_t& session_id);
inline constexpr std::uint64_t kUnreadableManifest = std::numeric_limits<std::uint64_t>::max();
std::uint64_t CompleteManifestBytes(int descriptor, std::uint64_t size) noexcept;
bool TruncateManifest(int directory, std::uint64_t size) noexcept;

std::string StreamFileName(std::uint64_t artifact_id);
[[nodiscard]] bool RemoveAbandonedStreamFiles(int directory, std::uint64_t& removed);

}  // namespace artifact_detail

struct ArtifactReceiver::Stream final {
  ArtifactHeader header;
  std::string url;
  std::string mime_type;
  std::string temporary_name;
  artifact_detail::Sha256 sha256;
  std::uint64_t size = 0;
  // The open header deferred its creator to the end frame.
  bool creator_pending = false;
};

}  // namespace reb

#endif  // REB_EVIDENCE_ARTIFACT_INTERNAL_HPP_
