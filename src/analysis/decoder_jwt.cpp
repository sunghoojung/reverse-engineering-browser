#include "reb/decoder.hpp"

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <optional>
#include <span>
#include <sstream>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "decoder_internal.hpp"

namespace reb {
namespace {

using decoder_detail::Base64Decode;
using decoder_detail::Base64Encode;
using decoder_detail::FormatJson;
using decoder_detail::HmacSha2;
using decoder_detail::JsonEscape;
using decoder_detail::TopLevelStringProperty;

bool ConstantTimeEqual(std::span<const std::uint8_t> left,
                       std::span<const std::uint8_t> right) noexcept {
  std::size_t difference = left.size() ^ right.size();
  const std::size_t maximum = std::max(left.size(), right.size());
  for (std::size_t index = 0; index < maximum; ++index) {
    const std::uint8_t left_byte = index < left.size() ? left[index] : 0;
    const std::uint8_t right_byte = index < right.size() ? right[index] : 0;
    difference |= static_cast<std::size_t>(left_byte ^ right_byte);
  }
  return difference == 0;
}

std::string ByteVectorToString(const std::vector<std::uint8_t>& input) {
  return std::string(reinterpret_cast<const char*>(input.data()), input.size());
}

std::string SignatureStatusName(const JwtSignatureStatus status) {
  switch (status) {
    case JwtSignatureStatus::kNotChecked:
      return "not_checked";
    case JwtSignatureStatus::kVerified:
      return "verified";
    case JwtSignatureStatus::kInvalid:
      return "invalid";
    case JwtSignatureStatus::kUnsigned:
      return "unsigned";
    case JwtSignatureStatus::kUnsupported:
      return "unsupported";
  }
  return "unsupported";
}

JwtAlgorithm JwtAlgorithmFromName(const std::string_view name) noexcept {
  if (name == "none") {
    return JwtAlgorithm::kNone;
  }
  if (name == "HS256") {
    return JwtAlgorithm::kHs256;
  }
  if (name == "HS384") {
    return JwtAlgorithm::kHs384;
  }
  if (name == "HS512") {
    return JwtAlgorithm::kHs512;
  }
  return JwtAlgorithm::kUnsupported;
}

std::string_view JwtAlgorithmName(const JwtAlgorithm algorithm) noexcept {
  switch (algorithm) {
    case JwtAlgorithm::kNone:
      return "none";
    case JwtAlgorithm::kHs256:
      return "HS256";
    case JwtAlgorithm::kHs384:
      return "HS384";
    case JwtAlgorithm::kHs512:
      return "HS512";
    case JwtAlgorithm::kUnsupported:
      return "unsupported";
  }
  return "unsupported";
}

JwtInspection JwtFailure(std::string message) {
  JwtInspection inspection;
  inspection.status = DecoderStatus::kInvalidInput;
  inspection.error = std::move(message);
  return inspection;
}

}  // namespace

JwtInspection InspectJwt(const std::string_view token) {
  if (token.empty()) {
    return JwtFailure("JWT is empty");
  }
  const std::size_t first_dot = token.find('.');
  const std::size_t second_dot =
      first_dot == std::string_view::npos ? std::string_view::npos : token.find('.', first_dot + 1);
  if (first_dot == std::string_view::npos || second_dot == std::string_view::npos ||
      token.find('.', second_dot + 1) != std::string_view::npos || first_dot == 0 ||
      second_dot == first_dot + 1) {
    return JwtFailure("JWT compact serialization must contain exactly three segments");
  }
  const auto decode_segment = [](const std::string_view segment) {
    return Base64Decode(std::span<const std::uint8_t>(
                            reinterpret_cast<const std::uint8_t*>(segment.data()), segment.size()),
                        true);
  };
  DecoderResult header = decode_segment(token.substr(0, first_dot));
  DecoderResult payload = decode_segment(token.substr(first_dot + 1, second_dot - first_dot - 1));
  DecoderResult signature = decode_segment(token.substr(second_dot + 1));
  if (header.status != DecoderStatus::kOk) {
    return JwtFailure("JWT header is not canonical Base64URL: " + header.error);
  }
  if (payload.status != DecoderStatus::kOk) {
    return JwtFailure("JWT payload is not canonical Base64URL: " + payload.error);
  }
  if (signature.status != DecoderStatus::kOk) {
    return JwtFailure("JWT signature is not canonical Base64URL: " + signature.error);
  }
  DecoderResult header_minified = FormatJson(header.output, false);
  DecoderResult payload_minified = FormatJson(payload.output, false);
  if (header_minified.status != DecoderStatus::kOk || header_minified.output.size() < 2 ||
      header_minified.output.front() != '{' || header_minified.output.back() != '}') {
    return JwtFailure("JWT header must be a JSON object");
  }
  if (payload_minified.status != DecoderStatus::kOk || payload_minified.output.size() < 2 ||
      payload_minified.output.front() != '{' || payload_minified.output.back() != '}') {
    return JwtFailure("JWT payload must be a JSON object");
  }
  const std::string header_compact = ByteVectorToString(header_minified.output);
  bool duplicate = false;
  bool present = false;
  const std::optional<std::string> algorithm =
      TopLevelStringProperty(header_compact, "alg", duplicate, present);
  if (!present || duplicate || !algorithm.has_value() || algorithm->empty()) {
    return JwtFailure("JWT header must contain one string algorithm");
  }
  DecoderResult header_pretty = FormatJson(header.output, true);
  DecoderResult payload_pretty = FormatJson(payload.output, true);
  if (header_pretty.status != DecoderStatus::kOk || payload_pretty.status != DecoderStatus::kOk) {
    return JwtFailure("JWT JSON could not be formatted");
  }
  const JwtAlgorithm algorithm_kind = JwtAlgorithmFromName(*algorithm);
  JwtSignatureStatus signature_status = JwtSignatureStatus::kNotChecked;
  if (algorithm_kind == JwtAlgorithm::kNone) {
    signature_status =
        signature.output.empty() ? JwtSignatureStatus::kUnsigned : JwtSignatureStatus::kInvalid;
  } else if (algorithm_kind == JwtAlgorithm::kUnsupported) {
    signature_status = JwtSignatureStatus::kUnsupported;
  }
  return {
      .status = DecoderStatus::kOk,
      .error = {},
      .algorithm = *algorithm,
      .algorithm_kind = algorithm_kind,
      .signature_status = signature_status,
      .header_json = ByteVectorToString(header_pretty.output),
      .payload_json = ByteVectorToString(payload_pretty.output),
      .token_bytes = token.size(),
      .signature_bytes = signature.output.size(),
  };
}

JwtInspection VerifyJwt(const std::string_view token, const std::span<const std::uint8_t> secret) {
  JwtInspection inspection = InspectJwt(token);
  if (inspection.status != DecoderStatus::kOk) {
    return inspection;
  }
  if (inspection.algorithm_kind == JwtAlgorithm::kNone) {
    inspection.error = "Unsigned JWTs do not have a verifiable signature";
    return inspection;
  }
  if (inspection.algorithm_kind == JwtAlgorithm::kUnsupported) {
    inspection.error = "Only HS256, HS384, and HS512 signatures can be verified locally";
    return inspection;
  }
  if (secret.empty()) {
    inspection.status = DecoderStatus::kInvalidInput;
    inspection.error = "JWT HMAC secret is empty";
    return inspection;
  }
  const std::size_t second_dot = token.find('.', token.find('.') + 1);
  DecoderResult signature =
      Base64Decode(std::span<const std::uint8_t>(
                       reinterpret_cast<const std::uint8_t*>(token.data() + second_dot + 1),
                       token.size() - second_dot - 1),
                   true);
  const auto signing_input = std::span<const std::uint8_t>(
      reinterpret_cast<const std::uint8_t*>(token.data()), second_dot);
  const std::vector<std::uint8_t> expected =
      HmacSha2(inspection.algorithm_kind, secret, signing_input);
  inspection.signature_status =
      signature.status == DecoderStatus::kOk && ConstantTimeEqual(expected, signature.output)
          ? JwtSignatureStatus::kVerified
          : JwtSignatureStatus::kInvalid;
  return inspection;
}

JwtCreation CreateJwt(const std::string_view payload_json,
                      const JwtAlgorithm algorithm,
                      const std::span<const std::uint8_t> secret,
                      const std::optional<std::uint64_t> expires_at) {
  if (payload_json.empty()) {
    return {.status = DecoderStatus::kInvalidInput, .error = "JWT payload is empty", .token = {}};
  }
  if (algorithm == JwtAlgorithm::kUnsupported ||
      (algorithm == JwtAlgorithm::kNone && !secret.empty()) ||
      (algorithm != JwtAlgorithm::kNone && secret.empty())) {
    return {.status = DecoderStatus::kInvalidInput,
            .error = "JWT creation algorithm or HMAC secret is invalid",
            .token = {}};
  }
  const auto payload_bytes = std::span<const std::uint8_t>(
      reinterpret_cast<const std::uint8_t*>(payload_json.data()), payload_json.size());
  DecoderResult compact_result = FormatJson(payload_bytes, false);
  if (compact_result.status != DecoderStatus::kOk || compact_result.output.size() < 2 ||
      compact_result.output.front() != '{' || compact_result.output.back() != '}') {
    return {.status = DecoderStatus::kInvalidInput,
            .error = "JWT payload must be a JSON object",
            .token = {}};
  }
  std::string payload = ByteVectorToString(compact_result.output);
  if (expires_at.has_value()) {
    bool duplicate = false;
    bool present = false;
    static_cast<void>(TopLevelStringProperty(payload, "exp", duplicate, present));
    if (present) {
      return {.status = DecoderStatus::kInvalidInput,
              .error = "Set either payload exp or expires-in, not both",
              .token = {}};
    }
    const std::string member = "\"exp\":" + std::to_string(*expires_at);
    payload.insert(payload.size() - 1, payload.size() == 2 ? member : "," + member);
  }
  const std::string header =
      "{\"alg\":\"" + std::string(JwtAlgorithmName(algorithm)) + "\",\"typ\":\"JWT\"}";
  const auto header_encoded =
      Base64Encode(std::span<const std::uint8_t>(
                       reinterpret_cast<const std::uint8_t*>(header.data()), header.size()),
                   true, false);
  const auto payload_encoded =
      Base64Encode(std::span<const std::uint8_t>(
                       reinterpret_cast<const std::uint8_t*>(payload.data()), payload.size()),
                   true, false);
  std::string signing_input(reinterpret_cast<const char*>(header_encoded.data()),
                            header_encoded.size());
  signing_input.push_back('.');
  signing_input.append(reinterpret_cast<const char*>(payload_encoded.data()),
                       payload_encoded.size());
  std::vector<std::uint8_t> signature;
  if (algorithm != JwtAlgorithm::kNone) {
    signature = HmacSha2(
        algorithm, secret,
        std::span<const std::uint8_t>(reinterpret_cast<const std::uint8_t*>(signing_input.data()),
                                      signing_input.size()));
  }
  const auto signature_encoded = Base64Encode(signature, true, false);
  std::string token = signing_input + "." +
                      std::string(reinterpret_cast<const char*>(signature_encoded.data()),
                                  signature_encoded.size());
  return {.status = DecoderStatus::kOk, .error = {}, .token = std::move(token)};
}

std::string JwtInspectionToJson(const JwtInspection& inspection) {
  std::ostringstream output;
  output << "{\"protocol_version\":1,\"ok\":"
         << (inspection.status == DecoderStatus::kOk ? "true" : "false") << ",\"algorithm\":\""
         << JsonEscape(inspection.algorithm) << "\",\"signature_status\":\""
         << SignatureStatusName(inspection.signature_status) << "\",\"header_json\":\""
         << JsonEscape(inspection.header_json) << "\",\"payload_json\":\""
         << JsonEscape(inspection.payload_json) << "\",\"token_bytes\":" << inspection.token_bytes
         << ",\"signature_bytes\":" << inspection.signature_bytes << ",\"error\":";
  if (inspection.error.empty()) {
    output << "null";
  } else {
    output << "\"" << JsonEscape(inspection.error) << "\"";
  }
  output << '}';
  return output.str();
}

std::string JwtCreationToJson(const JwtCreation& creation) {
  std::ostringstream output;
  output << "{\"protocol_version\":1,\"ok\":"
         << (creation.status == DecoderStatus::kOk ? "true" : "false") << ",\"token\":\""
         << JsonEscape(creation.token) << "\",\"error\":";
  if (creation.error.empty()) {
    output << "null";
  } else {
    output << "\"" << JsonEscape(creation.error) << "\"";
  }
  output << '}';
  return output.str();
}

}  // namespace reb
