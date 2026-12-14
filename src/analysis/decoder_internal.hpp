// Codecs, JSON helpers, digests and wire inspectors shared by the decoder
// sources. Only the decoder implementation includes it.
#ifndef REB_ANALYSIS_DECODER_INTERNAL_HPP_
#define REB_ANALYSIS_DECODER_INTERNAL_HPP_

#include <cstdint>
#include <optional>
#include <span>
#include <string>
#include <string_view>
#include <vector>

#include "reb/decoder.hpp"

namespace reb {
namespace decoder_detail {

DecoderResult Failure(DecoderStatus status, std::string message);
DecoderResult Success(std::vector<std::uint8_t> output);

bool IsValidUtf8(std::span<const std::uint8_t> input) noexcept;
std::vector<std::uint8_t> Base64Encode(std::span<const std::uint8_t> input,
                                       bool url_safe,
                                       bool include_padding);
DecoderResult Base64Decode(std::span<const std::uint8_t> input, bool url_safe);

// Called per digit by the hex, URL and JSON escape decoders.
inline int HexValue(const std::uint8_t byte) noexcept {
  if (byte >= '0' && byte <= '9') {
    return byte - '0';
  }
  if (byte >= 'a' && byte <= 'f') {
    return byte - 'a' + 10;
  }
  if (byte >= 'A' && byte <= 'F') {
    return byte - 'A' + 10;
  }
  return -1;
}

DecoderResult HexDecode(std::span<const std::uint8_t> input);
DecoderResult UrlEncode(std::span<const std::uint8_t> input);
DecoderResult UrlDecode(std::span<const std::uint8_t> input);
DecoderResult DecimalToBase36(std::span<const std::uint8_t> input);
DecoderResult Base36ToDecimal(std::span<const std::uint8_t> input);
DecoderResult ZlibTransform(std::span<const std::uint8_t> input, bool compress, int window_bits);

DecoderResult FormatJson(std::span<const std::uint8_t> input, bool pretty);
std::optional<std::string> TopLevelStringProperty(std::string_view object,
                                                  std::string_view property,
                                                  bool& duplicate,
                                                  bool& present);
std::string JsonEscape(std::string_view input);

std::vector<std::uint8_t> Sha2Digest(JwtAlgorithm algorithm, std::span<const std::uint8_t> input);
std::vector<std::uint8_t> HmacSha2(JwtAlgorithm algorithm,
                                   std::span<const std::uint8_t> key,
                                   std::span<const std::uint8_t> input);

DecoderResult InspectProtobuf(std::span<const std::uint8_t> input);
DecoderResult InspectGrpcWeb(std::span<const std::uint8_t> input);
DecoderResult InspectGrpcWebText(std::span<const std::uint8_t> input);
DecoderResult InspectMagic(std::span<const std::uint8_t> input);

}  // namespace decoder_detail
}  // namespace reb

#endif  // REB_ANALYSIS_DECODER_INTERNAL_HPP_
