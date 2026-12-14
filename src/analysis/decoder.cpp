#include "reb/decoder.hpp"

#include <zlib.h>

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <optional>
#include <span>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "decoder_internal.hpp"

namespace reb {
namespace decoder_detail {

DecoderResult Failure(DecoderStatus status, std::string message) {
  return {.status = status, .output = {}, .error = std::move(message)};
}

DecoderResult Success(std::vector<std::uint8_t> output) {
  return {.status = DecoderStatus::kOk, .output = std::move(output), .error = {}};
}

}  // namespace decoder_detail

namespace {

using decoder_detail::Base36ToDecimal;
using decoder_detail::Base64Decode;
using decoder_detail::Base64Encode;
using decoder_detail::DecimalToBase36;
using decoder_detail::Failure;
using decoder_detail::FormatJson;
using decoder_detail::HexDecode;
using decoder_detail::InspectGrpcWeb;
using decoder_detail::InspectGrpcWebText;
using decoder_detail::InspectMagic;
using decoder_detail::InspectProtobuf;
using decoder_detail::Sha2Digest;
using decoder_detail::Success;
using decoder_detail::UrlDecode;
using decoder_detail::UrlEncode;
using decoder_detail::ZlibTransform;

}  // namespace

std::optional<DecoderOperation> DecoderOperationFromName(const std::string_view name) noexcept {
  constexpr std::array<std::pair<std::string_view, DecoderOperation>, 25> kOperations = {{
      {"base64-encode", DecoderOperation::kBase64Encode},
      {"base64-decode", DecoderOperation::kBase64Decode},
      {"base64url-encode", DecoderOperation::kBase64UrlEncode},
      {"base64url-decode", DecoderOperation::kBase64UrlDecode},
      {"hex-encode", DecoderOperation::kHexEncode},
      {"hex-decode", DecoderOperation::kHexDecode},
      {"url-encode", DecoderOperation::kUrlEncode},
      {"url-decode", DecoderOperation::kUrlDecode},
      {"base36-encode", DecoderOperation::kBase36Encode},
      {"base36-decode", DecoderOperation::kBase36Decode},
      {"gzip-compress", DecoderOperation::kGzipCompress},
      {"gzip-decompress", DecoderOperation::kGzipDecompress},
      {"zlib-compress", DecoderOperation::kZlibCompress},
      {"zlib-decompress", DecoderOperation::kZlibDecompress},
      {"deflate-compress", DecoderOperation::kDeflateCompress},
      {"deflate-decompress", DecoderOperation::kDeflateDecompress},
      {"json-pretty", DecoderOperation::kJsonPretty},
      {"json-minify", DecoderOperation::kJsonMinify},
      {"protobuf-inspect", DecoderOperation::kProtobufInspect},
      {"grpc-web-inspect", DecoderOperation::kGrpcWebInspect},
      {"grpc-web-text-inspect", DecoderOperation::kGrpcWebTextInspect},
      {"magic-inspect", DecoderOperation::kMagicInspect},
      {"sha256", DecoderOperation::kSha256},
      {"sha384", DecoderOperation::kSha384},
      {"sha512", DecoderOperation::kSha512},
  }};
  const auto iterator = std::find_if(kOperations.begin(), kOperations.end(),
                                     [name](const auto& item) { return item.first == name; });
  return iterator == kOperations.end() ? std::nullopt
                                       : std::optional<DecoderOperation>(iterator->second);
}

std::string_view DecoderOperationName(const DecoderOperation operation) noexcept {
  switch (operation) {
    case DecoderOperation::kBase64Encode:
      return "base64-encode";
    case DecoderOperation::kBase64Decode:
      return "base64-decode";
    case DecoderOperation::kBase64UrlEncode:
      return "base64url-encode";
    case DecoderOperation::kBase64UrlDecode:
      return "base64url-decode";
    case DecoderOperation::kHexEncode:
      return "hex-encode";
    case DecoderOperation::kHexDecode:
      return "hex-decode";
    case DecoderOperation::kUrlEncode:
      return "url-encode";
    case DecoderOperation::kUrlDecode:
      return "url-decode";
    case DecoderOperation::kBase36Encode:
      return "base36-encode";
    case DecoderOperation::kBase36Decode:
      return "base36-decode";
    case DecoderOperation::kGzipCompress:
      return "gzip-compress";
    case DecoderOperation::kGzipDecompress:
      return "gzip-decompress";
    case DecoderOperation::kZlibCompress:
      return "zlib-compress";
    case DecoderOperation::kZlibDecompress:
      return "zlib-decompress";
    case DecoderOperation::kDeflateCompress:
      return "deflate-compress";
    case DecoderOperation::kDeflateDecompress:
      return "deflate-decompress";
    case DecoderOperation::kJsonPretty:
      return "json-pretty";
    case DecoderOperation::kJsonMinify:
      return "json-minify";
    case DecoderOperation::kProtobufInspect:
      return "protobuf-inspect";
    case DecoderOperation::kGrpcWebInspect:
      return "grpc-web-inspect";
    case DecoderOperation::kGrpcWebTextInspect:
      return "grpc-web-text-inspect";
    case DecoderOperation::kMagicInspect:
      return "magic-inspect";
    case DecoderOperation::kSha256:
      return "sha256";
    case DecoderOperation::kSha384:
      return "sha384";
    case DecoderOperation::kSha512:
      return "sha512";
  }
  return "unsupported";
}

DecoderResult TransformBytes(const DecoderOperation operation,
                             const std::span<const std::uint8_t> input) {
  switch (operation) {
    case DecoderOperation::kBase64Encode:
      return Success(Base64Encode(input, false, true));
    case DecoderOperation::kProtobufInspect:
      return InspectProtobuf(input);
    case DecoderOperation::kGrpcWebInspect:
      return InspectGrpcWeb(input);
    case DecoderOperation::kGrpcWebTextInspect:
      return InspectGrpcWebText(input);
    case DecoderOperation::kMagicInspect:
      return InspectMagic(input);
    case DecoderOperation::kSha256:
      return TransformBytes(DecoderOperation::kHexEncode, Sha2Digest(JwtAlgorithm::kHs256, input));
    case DecoderOperation::kSha384:
      return TransformBytes(DecoderOperation::kHexEncode, Sha2Digest(JwtAlgorithm::kHs384, input));
    case DecoderOperation::kSha512:
      return TransformBytes(DecoderOperation::kHexEncode, Sha2Digest(JwtAlgorithm::kHs512, input));
    case DecoderOperation::kBase64Decode:
      return Base64Decode(input, false);
    case DecoderOperation::kBase64UrlEncode:
      return Success(Base64Encode(input, true, false));
    case DecoderOperation::kBase64UrlDecode:
      return Base64Decode(input, true);
    case DecoderOperation::kHexEncode: {
      constexpr char kHex[] = "0123456789abcdef";
      std::vector<std::uint8_t> output(input.size() * 2);
      for (std::size_t index = 0; index < input.size(); ++index) {
        output[index * 2] = static_cast<std::uint8_t>(kHex[input[index] >> 4U]);
        output[index * 2 + 1] = static_cast<std::uint8_t>(kHex[input[index] & 0x0fU]);
      }
      return Success(std::move(output));
    }
    case DecoderOperation::kHexDecode:
      return HexDecode(input);
    case DecoderOperation::kUrlEncode:
      return UrlEncode(input);
    case DecoderOperation::kUrlDecode:
      return UrlDecode(input);
    case DecoderOperation::kBase36Encode:
      return DecimalToBase36(input);
    case DecoderOperation::kBase36Decode:
      return Base36ToDecimal(input);
    case DecoderOperation::kGzipCompress:
      return ZlibTransform(input, true, MAX_WBITS + 16);
    case DecoderOperation::kGzipDecompress:
      return ZlibTransform(input, false, MAX_WBITS + 16);
    case DecoderOperation::kZlibCompress:
      return ZlibTransform(input, true, MAX_WBITS);
    case DecoderOperation::kZlibDecompress:
      return ZlibTransform(input, false, MAX_WBITS);
    case DecoderOperation::kDeflateCompress:
      return ZlibTransform(input, true, -MAX_WBITS);
    case DecoderOperation::kDeflateDecompress:
      return ZlibTransform(input, false, -MAX_WBITS);
    case DecoderOperation::kJsonPretty:
      return FormatJson(input, true);
    case DecoderOperation::kJsonMinify:
      return FormatJson(input, false);
  }
  return Failure(DecoderStatus::kUnsupported, "Decoder operation is unsupported");
}

}  // namespace reb
