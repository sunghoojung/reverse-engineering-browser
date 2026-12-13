#include "decoder_internal.hpp"

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <span>
#include <string>
#include <string_view>
#include <vector>

#include "reb/decoder.hpp"

namespace reb {
namespace decoder_detail {
namespace {

// The schema is unknown: preserve wire values and offsets, never infer field names,
// signedness, floating-point types, packed fields, strings or nested messages.
bool ReadWireVarint(const std::span<const std::uint8_t> input,
                    std::size_t& position,
                    std::uint64_t& value) {
  value = 0;
  for (unsigned index = 0; index < 10; ++index) {
    if (position >= input.size())
      return false;
    const std::uint8_t byte = input[position++];
    if (index == 9 && byte > 1U)
      return false;
    value |= static_cast<std::uint64_t>(byte & 0x7fU) << (index * 7U);
    if ((byte & 0x80U) == 0)
      return true;
  }
  return false;
}

}  // namespace

DecoderResult InspectProtobuf(const std::span<const std::uint8_t> input) {
  std::string output = "{\"format\":\"reb-protobuf-wire-v1\",\"schema_known\":false,\"fields\":[";
  std::size_t position = 0;
  bool first = true;
  while (position < input.size()) {
    const std::size_t offset = position;
    std::uint64_t tag = 0;
    if (!ReadWireVarint(input, position, tag) || (tag >> 3U) == 0 || (tag >> 3U) > 0x1fffffffU) {
      return Failure(DecoderStatus::kInvalidInput, "Invalid or truncated protobuf field key");
    }
    const std::uint64_t wire = tag & 7U;
    const std::size_t key_end = position;
    std::string detail;
    if (wire == 0 || wire == 1 || wire == 5) {
      std::uint64_t value = 0;
      if (wire == 0) {
        if (!ReadWireVarint(input, position, value))
          return Failure(DecoderStatus::kInvalidInput, "Invalid or truncated protobuf varint");
      } else {
        const std::size_t width = wire == 1 ? 8 : 4;
        if (input.size() - position < width)
          return Failure(DecoderStatus::kInvalidInput, "Truncated protobuf fixed-width value");
        for (std::size_t index = 0; index < width; ++index)
          value |= static_cast<std::uint64_t>(input[position++]) << (index * 8U);
      }
      detail = ",\"unsigned_decimal\":\"" + std::to_string(value) + "\"";
    } else if (wire == 2) {
      std::uint64_t length = 0;
      if (!ReadWireVarint(input, position, length) || length > input.size() - position)
        return Failure(DecoderStatus::kInvalidInput,
                       "Invalid or truncated protobuf length-delimited field");
      const std::size_t size = static_cast<std::size_t>(length);
      const auto encoded = Base64Encode(input.subspan(position, size), false, true);
      detail = ",\"payload_offset\":" + std::to_string(position) +
               ",\"length\":" + std::to_string(length) + ",\"bytes_base64\":\"" +
               std::string(encoded.begin(), encoded.end()) + "\"";
      position += size;
    } else {
      return Failure(
          wire == 3 || wire == 4 ? DecoderStatus::kUnsupported : DecoderStatus::kInvalidInput,
          "Protobuf groups and unknown wire types are not supported");
    }
    const std::string field =
        std::string(first ? "" : ",") + "{\"offset\":" + std::to_string(offset) +
        ",\"key_end\":" + std::to_string(key_end) + ",\"end\":" + std::to_string(position) +
        ",\"field_number\":" + std::to_string(tag >> 3U) +
        ",\"wire_type\":" + std::to_string(wire) + detail + "}";
    output += field;
    first = false;
  }
  output += "]}";
  return Success({output.begin(), output.end()});
}

DecoderResult InspectGrpcWeb(const std::span<const std::uint8_t> input) {
  std::string output = "{\"format\":\"reb-grpc-web-wire-v1\",\"frames\":[";
  std::size_t position = 0;
  std::size_t count = 0;
  bool trailers = false;
  while (position < input.size()) {
    if (trailers)
      return Failure(DecoderStatus::kInvalidInput, "gRPC-web trailers must be the last frame");
    ++count;
    const std::size_t offset = position;
    if (input.size() - position < 5)
      return Failure(DecoderStatus::kInvalidInput, "Truncated gRPC-web envelope header");
    const std::uint8_t flags = input[position++];
    if (flags != 0 && flags != 0x80U)
      return Failure(DecoderStatus::kUnsupported,
                     "Compressed or reserved gRPC-web flags are unsupported");
    std::uint32_t length = 0;
    for (unsigned index = 0; index < 4; ++index)
      length = (length << 8U) | input[position++];
    if (length > input.size() - position)
      return Failure(DecoderStatus::kInvalidInput, "Truncated gRPC-web envelope payload");
    const auto payload = input.subspan(position, length);
    std::string body;
    if (flags == 0) {
      const auto decoded = InspectProtobuf(payload);
      if (decoded.status != DecoderStatus::kOk)
        return decoded;
      body = "\"kind\":\"message\",\"protobuf\":" +
             std::string(decoded.output.begin(), decoded.output.end());
    } else {
      trailers = true;
      for (const auto byte : payload)
        if (byte != '\r' && byte != '\n' && (byte < 0x20U || byte > 0x7eU))
          return Failure(DecoderStatus::kInvalidInput,
                         "gRPC-web trailers must contain ASCII metadata");
      const std::string text(payload.begin(), payload.end());
      std::size_t cursor = 0;
      std::size_t headers = 0;
      body = "\"kind\":\"trailers\",\"headers\":[";
      while (cursor < text.size()) {
        const auto end = text.find("\r\n", cursor);
        if (end == std::string::npos)
          return Failure(DecoderStatus::kInvalidInput, "Malformed gRPC-web trailer lines");
        ++headers;
        const auto line = std::string_view(text).substr(cursor, end - cursor);
        const auto colon = line.find(':');
        if (colon == std::string_view::npos || colon == 0)
          return Failure(DecoderStatus::kInvalidInput,
                         "gRPC-web trailer field has no name separator");
        for (const char ch : line.substr(0, colon))
          if (!((ch >= 'a' && ch <= 'z') || (ch >= '0' && ch <= '9') || ch == '_' || ch == '-' ||
                ch == '.'))
            return Failure(DecoderStatus::kInvalidInput,
                           "gRPC-web trailer names must be lowercase metadata keys");
        const auto value = line.substr(colon + 1);
        if (value.find_first_of("\r\n") != std::string_view::npos)
          return Failure(DecoderStatus::kInvalidInput, "Malformed gRPC-web trailer value");
        if (headers > 1)
          body += ",";
        body += "{\"name\":\"" + JsonEscape(line.substr(0, colon)) + "\",\"value\":\"" +
                JsonEscape(value) + "\"}";
        cursor = end + 2;
      }
      body += "]";
    }
    position += length;
    const std::string frame = std::string(count == 1 ? "" : ",") +
                              "{\"offset\":" + std::to_string(offset) +
                              ",\"payload_offset\":" + std::to_string(offset + 5) +
                              ",\"length\":" + std::to_string(length) +
                              ",\"end\":" + std::to_string(position) + "," + body + "}";
    output += frame;
  }
  output += std::string("],\"trailers_present\":") + (trailers ? "true" : "false") +
            ",\"rpc_success_verified\":false}";
  return Success({output.begin(), output.end()});
}

DecoderResult InspectGrpcWebText(const std::span<const std::uint8_t> input) {
  if (input.size() % 4 != 0)
    return Failure(DecoderStatus::kInvalidInput, "gRPC-web text requires complete base64 quartets");
  std::vector<std::uint8_t> decoded;
  decoded.reserve(input.size() / 4 * 3);
  // Independently padded chunks may split envelopes at any byte boundary.
  for (std::size_t position = 0; position < input.size(); position += 4) {
    const auto chunk = Base64Decode(input.subspan(position, 4), false);
    if (chunk.status != DecoderStatus::kOk)
      return chunk;
    decoded.insert(decoded.end(), chunk.output.begin(), chunk.output.end());
  }
  return InspectGrpcWeb(decoded);
}

DecoderResult InspectMagic(std::span<const std::uint8_t> input) {
  std::string report =
      "{\"format\":\"reb-decoder-magic-v1\",\"input_bytes\":" + std::to_string(input.size()) +
      ",\"automatic_transforms\":0,\"meaning_verified\":false,\"candidates\":[";
  bool first = true;
  const auto candidate = [&](std::string_view operation, std::string_view evidence,
                             std::string_view confidence) {
    if (!first)
      report += ',';
    first = false;
    report += "{\"operation\":\"";
    report += operation;
    report += "\",\"evidence\":\"";
    report += evidence;
    report += "\",\"confidence\":\"";
    report += confidence;
    report += "\"}";
  };
  const bool hex =
      !input.empty() && input.size() % 2 == 0 &&
      std::all_of(input.begin(), input.end(), [](std::uint8_t c) {
        return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
      });
  if (hex)
    candidate("hex-decode", "even-length ASCII hex digits; meaning unknown", "syntax-only");
  if (!input.empty() && Base64Decode(input, false).status == DecoderStatus::kOk)
    candidate("base64-decode", "canonical base64 alphabet, length and pad bits", "syntax-only");
  if (!input.empty() && Base64Decode(input, true).status == DecoderStatus::kOk)
    candidate("base64url-decode", "base64url alphabet, length and pad bits", "syntax-only");
  if (input.size() >= 10 && input[0] == 0x1f && input[1] == 0x8b && input[2] == 8 &&
      (input[3] & 0xe0U) == 0)
    candidate("gzip-decompress", "gzip fixed header only; body and checksum unverified",
              "signature-only");
  if (input.size() >= 2 && (input[0] & 0x0fU) == 8 && (input[0] >> 4U) <= 7 &&
      (static_cast<unsigned int>(input[0]) * 256U + input[1]) % 31U == 0)
    candidate("zlib-decompress", "zlib CMF/FLG only; dictionary, body and checksum unverified",
              "signature-only");
  if (!input.empty() && FormatJson(input, false).status == DecoderStatus::kOk)
    candidate("json-pretty", "JSON syntax; application semantics unverified", "syntax-only");
  report += "],\"utf8_valid\":";
  report += IsValidUtf8(input) ? "true" : "false";
  report += ",\"digest_shape\":";
  if (hex && (input.size() == 32 || input.size() == 40 || input.size() == 64 ||
              input.size() == 96 || input.size() == 128)) {
    report += "{\"hex_characters\":" + std::to_string(input.size()) +
              ",\"algorithm\":\"unknown\",\"evidence\":\"length only; may not be a digest\"}";
  } else {
    report += "null";
  }
  report += '}';
  return Success(std::vector<std::uint8_t>(report.begin(), report.end()));
}

}  // namespace decoder_detail
}  // namespace reb
