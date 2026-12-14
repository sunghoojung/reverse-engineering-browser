#include "decoder_internal.hpp"

#include <cctype>
#include <cstddef>
#include <cstdint>
#include <optional>
#include <span>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "reb/decoder.hpp"

namespace reb {
namespace decoder_detail {
namespace {

// Open containers live on an explicit stack, so nesting of any depth costs
// heap rather than the call stack, and the output grows with what it holds.
class JsonFormatter final {
 public:
  JsonFormatter(std::string_view input, const bool pretty) : input_(input), pretty_(pretty) {}

  DecoderResult Run() {
    const auto bytes = std::span<const std::uint8_t>(
        reinterpret_cast<const std::uint8_t*>(input_.data()), input_.size());
    if (!IsValidUtf8(bytes)) {
      return Failure(DecoderStatus::kInvalidInput, "JSON input is not valid UTF-8");
    }
    SkipWhitespace();
    if (!ParseDocument()) {
      return Failure(DecoderStatus::kInvalidInput,
                     error_.empty() ? "JSON input is malformed" : error_);
    }
    SkipWhitespace();
    if (position_ != input_.size()) {
      return Failure(DecoderStatus::kInvalidInput, "JSON input has trailing content");
    }
    return Success(std::vector<std::uint8_t>(output_.begin(), output_.end()));
  }

 private:
  void NewlineAndIndent(const std::size_t depth) {
    if (pretty_) {
      output_.push_back('\n');
      output_.append(depth * 2, ' ');
    }
  }

  void SkipWhitespace() noexcept {
    while (position_ < input_.size() && (input_[position_] == ' ' || input_[position_] == '\n' ||
                                         input_[position_] == '\r' || input_[position_] == '\t')) {
      ++position_;
    }
  }

  // Each pass reads one value, then closes every container that ends after
  // it, or starts the next entry of the innermost one.
  bool ParseDocument() {
    std::vector<bool> objects;
    while (true) {
      SkipWhitespace();
      if (position_ >= input_.size()) {
        if (!objects.empty()) {
          error_ = objects.back() ? "JSON object is not closed" : "JSON array is not closed";
        }
        return false;
      }
      const char open = input_[position_];
      if (open == '{' || open == '[') {
        const char close = open == '{' ? '}' : ']';
        ++position_;
        output_.push_back(open);
        SkipWhitespace();
        if (position_ < input_.size() && input_[position_] == close) {
          ++position_;
          output_.push_back(close);
        } else {
          objects.push_back(open == '{');
          if (!BeginEntry(objects)) {
            return false;
          }
          continue;
        }
      } else if (!ParseScalar()) {
        return false;
      }
      while (true) {
        if (objects.empty()) {
          return true;
        }
        const bool object = objects.back();
        SkipWhitespace();
        if (position_ < input_.size() && input_[position_] == (object ? '}' : ']')) {
          ++position_;
          objects.pop_back();
          NewlineAndIndent(objects.size());
          output_.push_back(object ? '}' : ']');
          continue;
        }
        if (position_ >= input_.size()) {
          error_ = object ? "JSON object is not closed" : "JSON array is not closed";
          return false;
        }
        if (input_[position_] != ',') {
          error_ = object ? "JSON object entry is missing a comma"
                          : "JSON array entry is missing a comma";
          return false;
        }
        ++position_;
        output_.push_back(',');
        if (!BeginEntry(objects)) {
          return false;
        }
        break;
      }
    }
  }

  // Indents an entry of the innermost container and, in an object, copies
  // its key and colon, leaving the value next.
  bool BeginEntry(const std::vector<bool>& objects) {
    NewlineAndIndent(objects.size());
    if (!objects.back()) {
      return true;
    }
    SkipWhitespace();
    if (position_ >= input_.size()) {
      error_ = "JSON object is not closed";
      return false;
    }
    if (input_[position_] != '"' || !ParseString()) {
      if (error_.empty()) {
        error_ = "JSON object keys must be strings";
      }
      return false;
    }
    SkipWhitespace();
    if (position_ >= input_.size() || input_[position_] != ':') {
      error_ = "JSON object key is missing a colon";
      return false;
    }
    ++position_;
    output_.append(pretty_ ? ": " : ":");
    return true;
  }

  bool ParseScalar() {
    switch (input_[position_]) {
      case '"':
        return ParseString();
      case 't':
        return ParseLiteral("true");
      case 'f':
        return ParseLiteral("false");
      case 'n':
        return ParseLiteral("null");
      default:
        return ParseNumber();
    }
  }

  bool ParseString() {
    const std::size_t start = position_++;
    while (position_ < input_.size()) {
      const auto byte = static_cast<unsigned char>(input_[position_]);
      if (byte == '"') {
        ++position_;
        output_.append(input_.substr(start, position_ - start));
        return true;
      }
      if (byte < 0x20U) {
        error_ = "JSON string contains an unescaped control character";
        return false;
      }
      if (byte != '\\') {
        ++position_;
        continue;
      }
      ++position_;
      if (position_ >= input_.size()) {
        error_ = "JSON string ends inside an escape";
        return false;
      }
      const char escaped = input_[position_++];
      if (std::string_view("\"\\/bfnrt").find(escaped) != std::string_view::npos) {
        continue;
      }
      if (escaped != 'u' || position_ + 4 > input_.size()) {
        error_ = "JSON string contains an invalid escape";
        return false;
      }
      for (std::size_t offset = 0; offset < 4; ++offset) {
        if (HexValue(static_cast<std::uint8_t>(input_[position_ + offset])) < 0) {
          error_ = "JSON string contains an invalid Unicode escape";
          return false;
        }
      }
      position_ += 4;
    }
    error_ = "JSON string is not closed";
    return false;
  }

  bool ParseNumber() {
    const std::size_t start = position_;
    if (position_ < input_.size() && input_[position_] == '-') {
      ++position_;
    }
    if (position_ >= input_.size()) {
      error_ = "JSON number is incomplete";
      return false;
    }
    if (input_[position_] == '0') {
      ++position_;
      if (position_ < input_.size() &&
          std::isdigit(static_cast<unsigned char>(input_[position_])) != 0) {
        error_ = "JSON number has a leading zero";
        return false;
      }
    } else if (input_[position_] >= '1' && input_[position_] <= '9') {
      while (position_ < input_.size() &&
             std::isdigit(static_cast<unsigned char>(input_[position_])) != 0) {
        ++position_;
      }
    } else {
      error_ = "JSON value is invalid";
      return false;
    }
    if (position_ < input_.size() && input_[position_] == '.') {
      ++position_;
      const std::size_t digits = position_;
      while (position_ < input_.size() &&
             std::isdigit(static_cast<unsigned char>(input_[position_])) != 0) {
        ++position_;
      }
      if (position_ == digits) {
        error_ = "JSON number fraction is incomplete";
        return false;
      }
    }
    if (position_ < input_.size() && (input_[position_] == 'e' || input_[position_] == 'E')) {
      ++position_;
      if (position_ < input_.size() && (input_[position_] == '+' || input_[position_] == '-')) {
        ++position_;
      }
      const std::size_t digits = position_;
      while (position_ < input_.size() &&
             std::isdigit(static_cast<unsigned char>(input_[position_])) != 0) {
        ++position_;
      }
      if (position_ == digits) {
        error_ = "JSON number exponent is incomplete";
        return false;
      }
    }
    output_.append(input_.substr(start, position_ - start));
    return true;
  }

  bool ParseLiteral(const std::string_view literal) {
    if (input_.substr(position_, literal.size()) != literal) {
      error_ = "JSON literal is invalid";
      return false;
    }
    position_ += literal.size();
    output_.append(literal);
    return true;
  }

  std::string_view input_;
  bool pretty_ = false;
  std::size_t position_ = 0;
  std::string output_;
  std::string error_;
};

bool DecodeJsonString(const std::string_view input, std::size_t& position, std::string& output) {
  if (position >= input.size() || input[position] != '"') {
    return false;
  }
  ++position;
  while (position < input.size()) {
    const unsigned char byte = static_cast<unsigned char>(input[position++]);
    if (byte == '"') {
      return true;
    }
    if (byte != '\\') {
      output.push_back(static_cast<char>(byte));
      continue;
    }
    if (position >= input.size()) {
      return false;
    }
    const char escaped = input[position++];
    switch (escaped) {
      case '"':
      case '\\':
      case '/':
        output.push_back(escaped);
        break;
      case 'b':
        output.push_back('\b');
        break;
      case 'f':
        output.push_back('\f');
        break;
      case 'n':
        output.push_back('\n');
        break;
      case 'r':
        output.push_back('\r');
        break;
      case 't':
        output.push_back('\t');
        break;
      case 'u': {
        if (position + 4 > input.size()) {
          return false;
        }
        std::uint32_t code_point = 0;
        for (std::size_t offset = 0; offset < 4; ++offset) {
          const int value = HexValue(static_cast<std::uint8_t>(input[position + offset]));
          if (value < 0) {
            return false;
          }
          code_point = (code_point << 4U) | static_cast<std::uint32_t>(value);
        }
        position += 4;
        if (code_point >= 0xd800U && code_point <= 0xdbffU) {
          if (position + 6 > input.size() || input[position] != '\\' ||
              input[position + 1] != 'u') {
            return false;
          }
          position += 2;
          std::uint32_t low = 0;
          for (std::size_t offset = 0; offset < 4; ++offset) {
            const int value = HexValue(static_cast<std::uint8_t>(input[position + offset]));
            if (value < 0) {
              return false;
            }
            low = (low << 4U) | static_cast<std::uint32_t>(value);
          }
          position += 4;
          if (low < 0xdc00U || low > 0xdfffU) {
            return false;
          }
          code_point = 0x10000U + ((code_point - 0xd800U) << 10U) + (low - 0xdc00U);
        } else if (code_point >= 0xdc00U && code_point <= 0xdfffU) {
          return false;
        }
        if (code_point <= 0x7fU) {
          output.push_back(static_cast<char>(code_point));
        } else if (code_point <= 0x7ffU) {
          output.push_back(static_cast<char>(0xc0U | (code_point >> 6U)));
          output.push_back(static_cast<char>(0x80U | (code_point & 0x3fU)));
        } else if (code_point <= 0xffffU) {
          output.push_back(static_cast<char>(0xe0U | (code_point >> 12U)));
          output.push_back(static_cast<char>(0x80U | ((code_point >> 6U) & 0x3fU)));
          output.push_back(static_cast<char>(0x80U | (code_point & 0x3fU)));
        } else {
          output.push_back(static_cast<char>(0xf0U | (code_point >> 18U)));
          output.push_back(static_cast<char>(0x80U | ((code_point >> 12U) & 0x3fU)));
          output.push_back(static_cast<char>(0x80U | ((code_point >> 6U) & 0x3fU)));
          output.push_back(static_cast<char>(0x80U | (code_point & 0x3fU)));
        }
        break;
      }
      default:
        return false;
    }
  }
  return false;
}

// Skips one value of minified JSON, keeping open containers on an explicit
// stack as the formatter does.
bool SkipMinifiedJsonValue(const std::string_view input, std::size_t& position) {
  const auto key = [&] {
    std::string ignored;
    return DecodeJsonString(input, position, ignored) && position < input.size() &&
           input[position++] == ':';
  };
  std::vector<char> closes;
  while (true) {
    if (position >= input.size()) {
      return false;
    }
    if (input[position] == '"') {
      std::string ignored;
      if (!DecodeJsonString(input, position, ignored)) {
        return false;
      }
    } else if (input[position] == '{' || input[position] == '[') {
      const char close = input[position++] == '{' ? '}' : ']';
      if (position < input.size() && input[position] == close) {
        ++position;
      } else {
        closes.push_back(close);
        if (close == '}' && !key()) {
          return false;
        }
        continue;
      }
    } else {
      while (position < input.size() && input[position] != ',' && input[position] != '}' &&
             input[position] != ']') {
        ++position;
      }
    }
    while (true) {
      if (closes.empty()) {
        return true;
      }
      if (position < input.size() && input[position] == closes.back()) {
        ++position;
        closes.pop_back();
        continue;
      }
      if (position >= input.size() || input[position++] != ',') {
        return false;
      }
      if (closes.back() == '}' && !key()) {
        return false;
      }
      break;
    }
  }
}

}  // namespace

DecoderResult FormatJson(std::span<const std::uint8_t> input, const bool pretty) {
  const std::string_view text(reinterpret_cast<const char*>(input.data()), input.size());
  return JsonFormatter(text, pretty).Run();
}

std::optional<std::string> TopLevelStringProperty(const std::string_view object,
                                                  const std::string_view property,
                                                  bool& duplicate,
                                                  bool& present) {
  duplicate = false;
  present = false;
  if (object.size() < 2 || object.front() != '{' || object.back() != '}') {
    return std::nullopt;
  }
  std::optional<std::string> result;
  std::size_t position = 1;
  if (position < object.size() && object[position] == '}') {
    return result;
  }
  while (position < object.size() - 1) {
    std::string key;
    if (!DecodeJsonString(object, position, key) || position >= object.size() ||
        object[position++] != ':') {
      return std::nullopt;
    }
    if (key == property) {
      if (present) {
        duplicate = true;
      }
      present = true;
      std::string value;
      const std::size_t value_start = position;
      if (DecodeJsonString(object, position, value)) {
        result = std::move(value);
      } else {
        position = value_start;
        if (!SkipMinifiedJsonValue(object, position)) {
          return std::nullopt;
        }
        result.reset();
      }
    } else if (!SkipMinifiedJsonValue(object, position)) {
      return std::nullopt;
    }
    if (position < object.size() && object[position] == '}') {
      return result;
    }
    if (position >= object.size() || object[position++] != ',') {
      return std::nullopt;
    }
  }
  return std::nullopt;
}

std::string JsonEscape(const std::string_view input) {
  std::string output;
  output.reserve(input.size() + 8);
  constexpr char kHex[] = "0123456789abcdef";
  for (const char raw_byte : input) {
    const auto byte = static_cast<unsigned char>(raw_byte);
    switch (byte) {
      case '"':
        output += "\\\"";
        break;
      case '\\':
        output += "\\\\";
        break;
      case '\b':
        output += "\\b";
        break;
      case '\f':
        output += "\\f";
        break;
      case '\n':
        output += "\\n";
        break;
      case '\r':
        output += "\\r";
        break;
      case '\t':
        output += "\\t";
        break;
      default:
        if (byte < 0x20U) {
          output += "\\u00";
          output.push_back(kHex[byte >> 4U]);
          output.push_back(kHex[byte & 0x0fU]);
        } else {
          output.push_back(static_cast<char>(byte));
        }
        break;
    }
  }
  return output;
}

}  // namespace decoder_detail
}  // namespace reb
