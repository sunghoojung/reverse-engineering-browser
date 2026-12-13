#include "decoder_internal.hpp"

#include <zlib.h>

#include <algorithm>
#include <array>
#include <cctype>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <span>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "reb/decoder.hpp"

namespace reb {
namespace decoder_detail {
namespace {

constexpr std::string_view kBase64Alphabet =
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
constexpr std::string_view kBase64UrlAlphabet =
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

int Base64Value(const std::uint8_t byte, const bool url_safe) noexcept {
  if (byte >= 'A' && byte <= 'Z') {
    return byte - 'A';
  }
  if (byte >= 'a' && byte <= 'z') {
    return byte - 'a' + 26;
  }
  if (byte >= '0' && byte <= '9') {
    return byte - '0' + 52;
  }
  if ((!url_safe && byte == '+') || (url_safe && byte == '-')) {
    return 62;
  }
  if ((!url_safe && byte == '/') || (url_safe && byte == '_')) {
    return 63;
  }
  return -1;
}

bool IsUrlUnreserved(const std::uint8_t byte) noexcept {
  return (byte >= 'A' && byte <= 'Z') || (byte >= 'a' && byte <= 'z') ||
         (byte >= '0' && byte <= '9') || byte == '-' || byte == '.' || byte == '_' || byte == '~';
}

// Both directions convert word-sized limbs, nine decimal or six base36 digits
// at a time, so an integer of any length costs about 1/54 of the digit-wise
// quadratic work.
constexpr std::uint64_t kDecimalLimb = 1'000'000'000;
constexpr std::size_t kDecimalLimbDigits = 9;
constexpr std::uint64_t kBase36Limb = 2'176'782'336;  // 36^6
constexpr std::size_t kBase36LimbDigits = 6;

}  // namespace

bool IsValidUtf8(std::span<const std::uint8_t> input) noexcept {
  std::size_t index = 0;
  while (index < input.size()) {
    const std::uint8_t first = input[index];
    if (first <= 0x7fU) {
      ++index;
      continue;
    }
    std::size_t continuation_count = 0;
    std::uint32_t code_point = 0;
    if ((first & 0xe0U) == 0xc0U) {
      continuation_count = 1;
      code_point = first & 0x1fU;
    } else if ((first & 0xf0U) == 0xe0U) {
      continuation_count = 2;
      code_point = first & 0x0fU;
    } else if ((first & 0xf8U) == 0xf0U) {
      continuation_count = 3;
      code_point = first & 0x07U;
    } else {
      return false;
    }
    if (index + continuation_count >= input.size()) {
      return false;
    }
    for (std::size_t offset = 1; offset <= continuation_count; ++offset) {
      const std::uint8_t continuation = input[index + offset];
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

std::vector<std::uint8_t> Base64Encode(std::span<const std::uint8_t> input,
                                       bool url_safe,
                                       bool include_padding) {
  const std::string_view alphabet = url_safe ? kBase64UrlAlphabet : kBase64Alphabet;
  std::vector<std::uint8_t> output;
  output.reserve(((input.size() + 2) / 3) * 4);
  for (std::size_t index = 0; index < input.size(); index += 3) {
    const std::uint32_t first = input[index];
    const std::uint32_t second = index + 1 < input.size() ? input[index + 1] : 0;
    const std::uint32_t third = index + 2 < input.size() ? input[index + 2] : 0;
    const std::uint32_t value = (first << 16U) | (second << 8U) | third;
    output.push_back(static_cast<std::uint8_t>(alphabet[(value >> 18U) & 0x3fU]));
    output.push_back(static_cast<std::uint8_t>(alphabet[(value >> 12U) & 0x3fU]));
    if (index + 1 < input.size()) {
      output.push_back(static_cast<std::uint8_t>(alphabet[(value >> 6U) & 0x3fU]));
    } else if (include_padding) {
      output.push_back(static_cast<std::uint8_t>('='));
    }
    if (index + 2 < input.size()) {
      output.push_back(static_cast<std::uint8_t>(alphabet[value & 0x3fU]));
    } else if (include_padding) {
      output.push_back(static_cast<std::uint8_t>('='));
    }
  }
  return output;
}

DecoderResult Base64Decode(std::span<const std::uint8_t> input, const bool url_safe) {
  if (input.empty()) {
    return Success({});
  }
  std::size_t meaningful_size = input.size();
  std::size_t padding = 0;
  while (meaningful_size > 0 && input[meaningful_size - 1] == '=') {
    --meaningful_size;
    ++padding;
  }
  if (padding > 2 || (!url_safe && input.size() % 4 != 0) || meaningful_size % 4 == 1) {
    return Failure(DecoderStatus::kInvalidInput, "Base64 padding is invalid");
  }
  if (url_safe && padding != 0 && input.size() % 4 != 0) {
    return Failure(DecoderStatus::kInvalidInput, "Base64URL padding is invalid");
  }
  std::vector<std::uint8_t> output;
  output.reserve((meaningful_size * 6) / 8);
  std::uint32_t accumulator = 0;
  unsigned int bit_count = 0;
  for (std::size_t index = 0; index < meaningful_size; ++index) {
    const int value = Base64Value(input[index], url_safe);
    if (value < 0) {
      return Failure(DecoderStatus::kInvalidInput,
                     url_safe ? "Base64URL input contains an invalid character"
                              : "Base64 input contains an invalid character");
    }
    accumulator = (accumulator << 6U) | static_cast<std::uint32_t>(value);
    bit_count += 6;
    if (bit_count >= 8) {
      bit_count -= 8;
      output.push_back(static_cast<std::uint8_t>(accumulator >> bit_count));
      if (bit_count == 0) {
        accumulator = 0;
      } else {
        accumulator &= (1U << bit_count) - 1U;
      }
    }
  }
  if (accumulator != 0) {
    return Failure(DecoderStatus::kInvalidInput, "Base64 trailing bits are not canonical");
  }
  return Success(std::move(output));
}

int HexValue(const std::uint8_t byte) noexcept {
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

DecoderResult HexDecode(std::span<const std::uint8_t> input) {
  std::vector<std::uint8_t> digits;
  digits.reserve(input.size());
  for (std::size_t index = 0; index < input.size(); ++index) {
    const std::uint8_t byte = input[index];
    if (std::isspace(static_cast<unsigned char>(byte)) != 0 || byte == ':' || byte == '-') {
      continue;
    }
    if (byte == '0' && index + 1 < input.size() &&
        (input[index + 1] == 'x' || input[index + 1] == 'X')) {
      ++index;
      continue;
    }
    if (HexValue(byte) < 0) {
      return Failure(DecoderStatus::kInvalidInput, "Hex input contains an invalid character");
    }
    digits.push_back(byte);
  }
  if (digits.size() % 2 != 0) {
    return Failure(DecoderStatus::kInvalidInput, "Hex input must contain complete byte pairs");
  }
  std::vector<std::uint8_t> output;
  output.reserve(digits.size() / 2);
  for (std::size_t index = 0; index < digits.size(); index += 2) {
    output.push_back(
        static_cast<std::uint8_t>((HexValue(digits[index]) << 4) | HexValue(digits[index + 1])));
  }
  return Success(std::move(output));
}

DecoderResult UrlEncode(std::span<const std::uint8_t> input) {
  constexpr char kHex[] = "0123456789ABCDEF";
  std::size_t encoded_size = 0;
  for (const std::uint8_t byte : input) {
    encoded_size += IsUrlUnreserved(byte) ? std::size_t{1} : std::size_t{3};
  }
  std::vector<std::uint8_t> output;
  output.reserve(encoded_size);
  for (const std::uint8_t byte : input) {
    if (IsUrlUnreserved(byte)) {
      output.push_back(byte);
      continue;
    }
    output.push_back('%');
    output.push_back(static_cast<std::uint8_t>(kHex[byte >> 4U]));
    output.push_back(static_cast<std::uint8_t>(kHex[byte & 0x0fU]));
  }
  return Success(std::move(output));
}

DecoderResult UrlDecode(std::span<const std::uint8_t> input) {
  std::vector<std::uint8_t> output;
  output.reserve(input.size());
  for (std::size_t index = 0; index < input.size(); ++index) {
    if (input[index] != '%') {
      output.push_back(input[index]);
      continue;
    }
    if (index + 2 >= input.size()) {
      return Failure(DecoderStatus::kInvalidInput, "URL input ends inside a percent escape");
    }
    const int high = HexValue(input[index + 1]);
    const int low = HexValue(input[index + 2]);
    if (high < 0 || low < 0) {
      return Failure(DecoderStatus::kInvalidInput, "URL input contains an invalid percent escape");
    }
    output.push_back(static_cast<std::uint8_t>((high << 4) | low));
    index += 2;
  }
  return Success(std::move(output));
}

DecoderResult DecimalToBase36(std::span<const std::uint8_t> input) {
  if (input.empty() || !IsValidUtf8(input)) {
    return Failure(DecoderStatus::kInvalidInput, "Base36 encoding requires a decimal integer");
  }
  std::size_t start = 0;
  bool negative = false;
  if (input[0] == '-' || input[0] == '+') {
    negative = input[0] == '-';
    start = 1;
  }
  if (start == input.size()) {
    return Failure(DecoderStatus::kInvalidInput, "Base36 encoding requires a decimal integer");
  }
  for (std::size_t index = start; index < input.size(); ++index) {
    if (input[index] < '0' || input[index] > '9') {
      return Failure(DecoderStatus::kInvalidInput, "Base36 encoding requires a decimal integer");
    }
  }
  while (start + 1 < input.size() && input[start] == '0') {
    ++start;
  }
  if (input[start] == '0') {
    return Success({'0'});
  }
  // Most significant limb first; the first holds the digits left over from nine.
  const std::size_t digits = input.size() - start;
  std::vector<std::uint32_t> limbs;
  limbs.reserve(digits / kDecimalLimbDigits + 1);
  std::size_t position = start;
  std::size_t width = digits % kDecimalLimbDigits;
  if (width == 0) {
    width = kDecimalLimbDigits;
  }
  while (position < input.size()) {
    std::uint32_t limb = 0;
    for (std::size_t index = 0; index < width; ++index) {
      limb = limb * 10U + static_cast<std::uint32_t>(input[position++] - '0');
    }
    limbs.push_back(limb);
    width = kDecimalLimbDigits;
  }
  constexpr char kDigits[] = "0123456789abcdefghijklmnopqrstuvwxyz";
  std::vector<std::uint8_t> reversed;
  std::size_t first = 0;
  while (first < limbs.size()) {
    std::uint64_t remainder = 0;
    for (std::size_t index = first; index < limbs.size(); ++index) {
      const std::uint64_t value = remainder * kDecimalLimb + limbs[index];
      limbs[index] = static_cast<std::uint32_t>(value / kBase36Limb);
      remainder = value % kBase36Limb;
    }
    while (first < limbs.size() && limbs[first] == 0) {
      ++first;
    }
    for (std::size_t index = 0; index < kBase36LimbDigits; ++index) {
      reversed.push_back(static_cast<std::uint8_t>(kDigits[remainder % 36U]));
      remainder /= 36U;
    }
  }
  while (reversed.size() > 1 && reversed.back() == '0') {
    reversed.pop_back();
  }
  std::vector<std::uint8_t> output;
  output.reserve(reversed.size() + static_cast<std::size_t>(negative));
  if (negative) {
    output.push_back('-');
  }
  output.insert(output.end(), reversed.rbegin(), reversed.rend());
  return Success(std::move(output));
}

DecoderResult Base36ToDecimal(std::span<const std::uint8_t> input) {
  if (input.empty() || !IsValidUtf8(input)) {
    return Failure(DecoderStatus::kInvalidInput, "Base36 decoding requires an integer");
  }
  std::size_t start = 0;
  bool negative = false;
  if (input[0] == '-' || input[0] == '+') {
    negative = input[0] == '-';
    start = 1;
  }
  if (start == input.size()) {
    return Failure(DecoderStatus::kInvalidInput, "Base36 decoding requires an integer");
  }
  // Least significant limb first.
  std::vector<std::uint32_t> limbs = {0};
  std::size_t position = start;
  while (position < input.size()) {
    std::uint64_t value = 0;
    std::uint64_t multiplier = 1;
    for (std::size_t index = 0; index < kBase36LimbDigits && position < input.size(); ++index) {
      const std::uint8_t byte = input[position++];
      std::uint64_t digit = 0;
      if (byte >= '0' && byte <= '9') {
        digit = byte - '0';
      } else if (byte >= 'a' && byte <= 'z') {
        digit = byte - 'a' + 10U;
      } else if (byte >= 'A' && byte <= 'Z') {
        digit = byte - 'A' + 10U;
      } else {
        return Failure(DecoderStatus::kInvalidInput, "Base36 input contains an invalid character");
      }
      value = value * 36U + digit;
      multiplier *= 36U;
    }
    std::uint64_t carry = value;
    for (auto& limb : limbs) {
      const std::uint64_t product = static_cast<std::uint64_t>(limb) * multiplier + carry;
      limb = static_cast<std::uint32_t>(product % kDecimalLimb);
      carry = product / kDecimalLimb;
    }
    while (carry > 0) {
      limbs.push_back(static_cast<std::uint32_t>(carry % kDecimalLimb));
      carry /= kDecimalLimb;
    }
  }
  while (limbs.size() > 1 && limbs.back() == 0) {
    limbs.pop_back();
  }
  if (limbs.size() == 1 && limbs[0] == 0) {
    return Success({'0'});
  }
  std::vector<std::uint8_t> output;
  output.reserve(limbs.size() * kDecimalLimbDigits + static_cast<std::size_t>(negative));
  if (negative) {
    output.push_back('-');
  }
  const std::string leading = std::to_string(limbs.back());
  output.insert(output.end(), leading.begin(), leading.end());
  for (auto limb = limbs.rbegin() + 1; limb != limbs.rend(); ++limb) {
    std::array<std::uint8_t, kDecimalLimbDigits> digits{};
    std::uint32_t value = *limb;
    for (std::size_t index = kDecimalLimbDigits; index > 0; --index) {
      digits[index - 1] = static_cast<std::uint8_t>('0' + value % 10U);
      value /= 10U;
    }
    output.insert(output.end(), digits.begin(), digits.end());
  }
  return Success(std::move(output));
}

DecoderResult ZlibTransform(std::span<const std::uint8_t> input,
                            const bool compress,
                            const int window_bits) {
  z_stream stream{};
  int status =
      compress ? deflateInit2(&stream, Z_BEST_SPEED, Z_DEFLATED, window_bits, 8, Z_DEFAULT_STRATEGY)
               : inflateInit2(&stream, window_bits);
  if (status != Z_OK) {
    return Failure(DecoderStatus::kInternalError, "Compression engine initialization failed");
  }
  const auto end = [&] {
    if (compress) {
      deflateEnd(&stream);
    } else {
      inflateEnd(&stream);
    }
  };
  // zlib counts input in uInt, so input larger than that is handed over in
  // pieces; compression finishes only once the last piece is in.
  std::size_t offered = 0;
  const auto refill = [&] {
    if (stream.avail_in == 0 && offered < input.size()) {
      const std::size_t piece =
          std::min<std::size_t>(input.size() - offered, std::numeric_limits<uInt>::max());
      stream.next_in = const_cast<Bytef*>(reinterpret_cast<const Bytef*>(input.data() + offered));
      stream.avail_in = static_cast<uInt>(piece);
      offered += piece;
    }
  };
  std::vector<std::uint8_t> output;
  constexpr std::size_t kChunkBytes = 32U << 10U;
  std::array<std::uint8_t, kChunkBytes> chunk{};
  do {
    refill();
    stream.next_out = chunk.data();
    stream.avail_out = static_cast<uInt>(chunk.size());
    status = compress ? deflate(&stream, offered == input.size() ? Z_FINISH : Z_NO_FLUSH)
                      : inflate(&stream, Z_NO_FLUSH);
    if (status != Z_OK && status != Z_STREAM_END && !(compress && status == Z_BUF_ERROR)) {
      end();
      return Failure(
          DecoderStatus::kInvalidInput,
          compress ? "Compression failed" : "Compressed input is malformed or truncated");
    }
    const std::size_t produced = chunk.size() - stream.avail_out;
    output.insert(output.end(), chunk.begin(),
                  chunk.begin() + static_cast<std::ptrdiff_t>(produced));
    if (!compress && status == Z_STREAM_END && (stream.avail_in != 0 || offered < input.size())) {
      if (window_bits != MAX_WBITS + 16) {
        end();
        return Failure(DecoderStatus::kInvalidInput, "Compressed input contains trailing data");
      }
      // Gzip permits concatenated members. Reuse the inflater's allocation,
      // retaining unread input across members.
      status = inflateReset(&stream);
      if (status != Z_OK) {
        end();
        return Failure(DecoderStatus::kInternalError,
                       "Compression engine could not reset for the next gzip member");
      }
    }
    if (status == Z_BUF_ERROR && produced == 0 && stream.avail_in == 0 && offered == input.size()) {
      break;
    }
  } while (status != Z_STREAM_END);
  end();
  if (status != Z_STREAM_END) {
    return Failure(DecoderStatus::kInvalidInput,
                   compress ? "Compression did not finish" : "Compressed input is truncated");
  }
  return Success(std::move(output));
}

}  // namespace decoder_detail
}  // namespace reb
