#include "heap_snapshot_internal.hpp"

#include <algorithm>
#include <array>
#include <cctype>
#include <charconv>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <limits>
#include <string>
#include <string_view>
#include <system_error>
#include <utility>
#include <vector>

#include <fcntl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

#include "reb/heap_snapshot.hpp"

namespace reb {
namespace heap_snapshot_detail {
namespace {

constexpr std::size_t kMaxJsonDepth = 64;
constexpr std::size_t kMaxMetadataFields = 64;
constexpr std::size_t kMaxMetadataTextBytes = 256;
constexpr std::size_t kMaxStoredNodeBytes = 128U * 1024U * 1024U;
constexpr std::size_t kMaxStoredEdgeBytes = 192U * 1024U * 1024U;

class ReadOnlyFileMapping final {
 public:
  ReadOnlyFileMapping() = default;
  ReadOnlyFileMapping(const ReadOnlyFileMapping&) = delete;
  ReadOnlyFileMapping& operator=(const ReadOnlyFileMapping&) = delete;

  ~ReadOnlyFileMapping() {
    if (data_ != MAP_FAILED) {
      static_cast<void>(munmap(data_, size_));
    }
  }

  bool Open(const std::filesystem::path& path, std::string& error) noexcept {
    const int descriptor = open(path.c_str(), O_RDONLY | O_CLOEXEC);
    if (descriptor < 0) {
      error = "Heap snapshot file could not be opened";
      return false;
    }
    struct stat metadata {};
    const bool valid_metadata =
        fstat(descriptor, &metadata) == 0 && S_ISREG(metadata.st_mode) && metadata.st_size > 0 &&
        static_cast<std::uintmax_t>(metadata.st_size) <= kHeapSnapshotMaxFileBytes &&
        static_cast<std::uintmax_t>(metadata.st_size) <= std::numeric_limits<std::size_t>::max();
    if (!valid_metadata) {
      static_cast<void>(close(descriptor));
      error = "Heap snapshot file is missing, empty, or exceeds 256 MiB";
      return false;
    }
    size_ = static_cast<std::size_t>(metadata.st_size);
    data_ = mmap(nullptr, size_, PROT_READ, MAP_PRIVATE, descriptor, 0);
    static_cast<void>(close(descriptor));
    if (data_ == MAP_FAILED) {
      size_ = 0;
      error = "Heap snapshot file could not be mapped";
      return false;
    }
    static_cast<void>(madvise(data_, size_, MADV_SEQUENTIAL));
    return true;
  }

  [[nodiscard]] std::string_view View() const noexcept {
    return {static_cast<const char*>(data_), size_};
  }

  [[nodiscard]] std::size_t Size() const noexcept { return size_; }

 private:
  void* data_ = MAP_FAILED;
  std::size_t size_ = 0;
};

class JsonReader final {
 public:
  explicit JsonReader(const std::string_view input) noexcept : input_(input) {}

  [[nodiscard]] std::size_t Position() const noexcept { return position_; }

  [[nodiscard]] bool AtEnd() noexcept {
    SkipWhitespace();
    return position_ == input_.size();
  }

  [[nodiscard]] bool Consume(const char expected) noexcept {
    SkipWhitespace();
    if (position_ >= input_.size() || input_[position_] != expected) {
      return false;
    }
    ++position_;
    return true;
  }

  [[nodiscard]] bool ReadString(std::string& output,
                                const std::size_t maximum_bytes,
                                bool& truncated) {
    SkipWhitespace();
    if (position_ >= input_.size() || input_[position_] != '"') {
      return false;
    }
    ++position_;
    output.clear();
    truncated = false;
    while (position_ < input_.size()) {
      const auto character = static_cast<unsigned char>(input_[position_++]);
      if (character == '"') {
        return true;
      }
      if (character < 0x20U) {
        return false;
      }
      if (character != '\\') {
        AppendByte(character, output, maximum_bytes, truncated);
        continue;
      }
      if (position_ >= input_.size()) {
        return false;
      }
      const char escape = input_[position_++];
      switch (escape) {
        case '"':
        case '\\':
        case '/':
          AppendByte(static_cast<unsigned char>(escape), output, maximum_bytes, truncated);
          break;
        case 'b':
          AppendByte('\b', output, maximum_bytes, truncated);
          break;
        case 'f':
          AppendByte('\f', output, maximum_bytes, truncated);
          break;
        case 'n':
          AppendByte('\n', output, maximum_bytes, truncated);
          break;
        case 'r':
          AppendByte('\r', output, maximum_bytes, truncated);
          break;
        case 't':
          AppendByte('\t', output, maximum_bytes, truncated);
          break;
        case 'u': {
          std::uint32_t code_point = 0;
          if (!ReadHexQuad(code_point)) {
            return false;
          }
          if (code_point >= 0xd800U && code_point <= 0xdbffU) {
            // JSON permits unpaired UTF-16 code units and V8 strings can
            // contain them. Keep valid pairs; normalize an isolated unit for
            // UTF-8 display and make the lost string fidelity visible.
            const std::size_t saved = position_;
            std::uint32_t low = 0;
            if (position_ + 2 <= input_.size() && input_[position_] == '\\' &&
                input_[position_ + 1] == 'u') {
              position_ += 2;
              if (!ReadHexQuad(low)) {
                return false;
              }
            }
            if (low >= 0xdc00U && low <= 0xdfffU) {
              code_point = 0x10000U + ((code_point - 0xd800U) << 10U) + (low - 0xdc00U);
            } else {
              position_ = saved;
              code_point = 0xfffdU;
              truncated = true;
            }
          } else if (code_point >= 0xdc00U && code_point <= 0xdfffU) {
            code_point = 0xfffdU;
            truncated = true;
          }
          AppendCodePoint(code_point, output, maximum_bytes, truncated);
          break;
        }
        default:
          return false;
      }
    }
    return false;
  }

  [[nodiscard]] bool ReadUnsigned(std::uint64_t& value) noexcept {
    SkipWhitespace();
    const std::size_t start = position_;
    while (position_ < input_.size() && input_[position_] >= '0' && input_[position_] <= '9') {
      ++position_;
    }
    if (start == position_ || (position_ - start > 1 && input_[start] == '0')) {
      return false;
    }
    const char* first = input_.data() + start;
    const char* last = input_.data() + position_;
    const auto parsed = std::from_chars(first, last, value);
    return parsed.ec == std::errc{} && parsed.ptr == last;
  }

  [[nodiscard]] bool SkipValue(const std::size_t depth = 0) {
    if (depth > kMaxJsonDepth) {
      return false;
    }
    SkipWhitespace();
    if (position_ >= input_.size()) {
      return false;
    }
    if (input_[position_] == '"') {
      std::string ignored;
      bool truncated = false;
      return ReadString(ignored, 0, truncated);
    }
    if (input_[position_] == '{') {
      ++position_;
      SkipWhitespace();
      if (position_ < input_.size() && input_[position_] == '}') {
        ++position_;
        return true;
      }
      while (position_ < input_.size()) {
        std::string ignored;
        bool truncated = false;
        if (!ReadString(ignored, 0, truncated) || !Consume(':') || !SkipValue(depth + 1)) {
          return false;
        }
        SkipWhitespace();
        if (position_ < input_.size() && input_[position_] == '}') {
          ++position_;
          return true;
        }
        if (!Consume(',')) {
          return false;
        }
      }
      return false;
    }
    if (input_[position_] == '[') {
      ++position_;
      SkipWhitespace();
      if (position_ < input_.size() && input_[position_] == ']') {
        ++position_;
        return true;
      }
      while (position_ < input_.size()) {
        if (!SkipValue(depth + 1)) {
          return false;
        }
        SkipWhitespace();
        if (position_ < input_.size() && input_[position_] == ']') {
          ++position_;
          return true;
        }
        if (!Consume(',')) {
          return false;
        }
      }
      return false;
    }
    if (input_.substr(position_).starts_with("true")) {
      position_ += 4;
      return true;
    }
    if (input_.substr(position_).starts_with("false")) {
      position_ += 5;
      return true;
    }
    if (input_.substr(position_).starts_with("null")) {
      position_ += 4;
      return true;
    }
    return SkipNumber();
  }

 private:
  void SkipWhitespace() noexcept {
    while (position_ < input_.size() &&
           std::isspace(static_cast<unsigned char>(input_[position_])) != 0) {
      ++position_;
    }
  }

  [[nodiscard]] bool ReadHexQuad(std::uint32_t& value) noexcept {
    if (position_ + 4 > input_.size()) {
      return false;
    }
    value = 0;
    for (std::size_t index = 0; index < 4; ++index) {
      const char digit = input_[position_++];
      value <<= 4U;
      if (digit >= '0' && digit <= '9') {
        value |= static_cast<std::uint32_t>(digit - '0');
      } else if (digit >= 'a' && digit <= 'f') {
        value |= static_cast<std::uint32_t>(digit - 'a' + 10);
      } else if (digit >= 'A' && digit <= 'F') {
        value |= static_cast<std::uint32_t>(digit - 'A' + 10);
      } else {
        return false;
      }
    }
    return true;
  }

  static void AppendByte(const unsigned char byte,
                         std::string& output,
                         const std::size_t maximum_bytes,
                         bool& truncated) {
    if (output.size() < maximum_bytes) {
      output.push_back(static_cast<char>(byte));
    } else {
      truncated = true;
    }
  }

  static void AppendCodePoint(const std::uint32_t code_point,
                              std::string& output,
                              const std::size_t maximum_bytes,
                              bool& truncated) {
    std::array<unsigned char, 4> encoded{};
    std::size_t size = 0;
    if (code_point <= 0x7fU) {
      encoded[0] = static_cast<unsigned char>(code_point);
      size = 1;
    } else if (code_point <= 0x7ffU) {
      encoded[0] = static_cast<unsigned char>(0xc0U | (code_point >> 6U));
      encoded[1] = static_cast<unsigned char>(0x80U | (code_point & 0x3fU));
      size = 2;
    } else if (code_point <= 0xffffU) {
      encoded[0] = static_cast<unsigned char>(0xe0U | (code_point >> 12U));
      encoded[1] = static_cast<unsigned char>(0x80U | ((code_point >> 6U) & 0x3fU));
      encoded[2] = static_cast<unsigned char>(0x80U | (code_point & 0x3fU));
      size = 3;
    } else {
      encoded[0] = static_cast<unsigned char>(0xf0U | (code_point >> 18U));
      encoded[1] = static_cast<unsigned char>(0x80U | ((code_point >> 12U) & 0x3fU));
      encoded[2] = static_cast<unsigned char>(0x80U | ((code_point >> 6U) & 0x3fU));
      encoded[3] = static_cast<unsigned char>(0x80U | (code_point & 0x3fU));
      size = 4;
    }
    if (size <= maximum_bytes - std::min(maximum_bytes, output.size())) {
      for (std::size_t index = 0; index < size; ++index) {
        output.push_back(static_cast<char>(encoded[index]));
      }
    } else {
      truncated = true;
    }
  }

  [[nodiscard]] bool SkipNumber() noexcept {
    const std::size_t start = position_;
    if (position_ < input_.size() && input_[position_] == '-') {
      ++position_;
    }
    if (position_ >= input_.size()) {
      return false;
    }
    if (input_[position_] == '0') {
      ++position_;
    } else {
      if (input_[position_] < '1' || input_[position_] > '9') {
        return false;
      }
      while (position_ < input_.size() && input_[position_] >= '0' && input_[position_] <= '9') {
        ++position_;
      }
    }
    if (position_ < input_.size() && input_[position_] == '.') {
      ++position_;
      const std::size_t fraction = position_;
      while (position_ < input_.size() && input_[position_] >= '0' && input_[position_] <= '9') {
        ++position_;
      }
      if (fraction == position_) {
        return false;
      }
    }
    if (position_ < input_.size() && (input_[position_] == 'e' || input_[position_] == 'E')) {
      ++position_;
      if (position_ < input_.size() && (input_[position_] == '+' || input_[position_] == '-')) {
        ++position_;
      }
      const std::size_t exponent = position_;
      while (position_ < input_.size() && input_[position_] >= '0' && input_[position_] <= '9') {
        ++position_;
      }
      if (exponent == position_) {
        return false;
      }
    }
    return position_ > start;
  }

  std::string_view input_;
  std::size_t position_ = 0;
};

bool ParseStringArray(JsonReader& reader,
                      std::vector<std::string>& output,
                      const std::size_t maximum_count,
                      const std::size_t maximum_text_bytes,
                      bool& truncated) {
  if (!reader.Consume('[')) {
    return false;
  }
  if (reader.Consume(']')) {
    return true;
  }
  while (true) {
    std::string value;
    bool value_truncated = false;
    if (!reader.ReadString(value, maximum_text_bytes, value_truncated)) {
      return false;
    }
    if (output.size() < maximum_count) {
      output.push_back(std::move(value));
    } else {
      truncated = true;
    }
    truncated = truncated || value_truncated;
    if (reader.Consume(']')) {
      return true;
    }
    if (!reader.Consume(',')) {
      return false;
    }
  }
}

bool ParseTypeTable(JsonReader& reader, std::vector<std::string>& types, bool& truncated) {
  if (!reader.Consume('[')) {
    return false;
  }
  if (reader.Consume(']')) {
    return true;
  }
  if (!ParseStringArray(reader, types, kMaxMetadataFields, kMaxMetadataTextBytes, truncated)) {
    return false;
  }
  while (!reader.Consume(']')) {
    if (!reader.Consume(',') || !reader.SkipValue()) {
      return false;
    }
  }
  return true;
}

bool ParseMeta(JsonReader& reader, SnapshotData& data) {
  if (!reader.Consume('{')) {
    return false;
  }
  if (reader.Consume('}')) {
    return true;
  }
  while (true) {
    std::string key;
    bool key_truncated = false;
    if (!reader.ReadString(key, kMaxMetadataTextBytes, key_truncated) || key_truncated ||
        !reader.Consume(':')) {
      return false;
    }
    bool truncated = false;
    if (key == "node_fields") {
      if (!ParseStringArray(reader, data.node_fields, kMaxMetadataFields, kMaxMetadataTextBytes,
                            truncated) ||
          truncated) {
        return false;
      }
    } else if (key == "node_types") {
      if (!ParseTypeTable(reader, data.node_types, truncated) || truncated) {
        return false;
      }
    } else if (key == "edge_fields") {
      if (!ParseStringArray(reader, data.edge_fields, kMaxMetadataFields, kMaxMetadataTextBytes,
                            truncated) ||
          truncated) {
        return false;
      }
    } else if (key == "edge_types") {
      if (!ParseTypeTable(reader, data.edge_types, truncated) || truncated) {
        return false;
      }
    } else if (!reader.SkipValue()) {
      return false;
    }
    if (reader.Consume('}')) {
      return true;
    }
    if (!reader.Consume(',')) {
      return false;
    }
  }
}

bool ParseSnapshotHeader(JsonReader& reader, SnapshotData& data) {
  if (!reader.Consume('{')) {
    return false;
  }
  if (reader.Consume('}')) {
    return true;
  }
  while (true) {
    std::string key;
    bool truncated = false;
    if (!reader.ReadString(key, kMaxMetadataTextBytes, truncated) || truncated ||
        !reader.Consume(':')) {
      return false;
    }
    if (key == "meta") {
      if (!ParseMeta(reader, data)) {
        return false;
      }
    } else if (key == "node_count") {
      if (!reader.ReadUnsigned(data.declared_nodes)) {
        return false;
      }
    } else if (key == "edge_count") {
      if (!reader.ReadUnsigned(data.declared_edges)) {
        return false;
      }
    } else if (!reader.SkipValue()) {
      return false;
    }
    if (reader.Consume('}')) {
      return true;
    }
    if (!reader.Consume(',')) {
      return false;
    }
  }
}

bool ParseUnsignedArray(JsonReader& reader,
                        std::vector<std::uint64_t>& output,
                        const std::size_t maximum_values,
                        std::size_t& values_seen,
                        bool& truncated) {
  if (!reader.Consume('[')) {
    return false;
  }
  if (reader.Consume(']')) {
    return true;
  }
  while (true) {
    std::uint64_t value = 0;
    if (!reader.ReadUnsigned(value)) {
      return false;
    }
    if (values_seen == std::numeric_limits<std::size_t>::max()) {
      return false;
    }
    ++values_seen;
    if (output.size() < maximum_values) {
      output.push_back(value);
    } else {
      truncated = true;
    }
    if (reader.Consume(']')) {
      return true;
    }
    if (!reader.Consume(',')) {
      return false;
    }
  }
}

bool ParseSnapshotStrings(JsonReader& reader, SnapshotData& data) {
  if (!reader.Consume('[')) {
    return false;
  }
  if (reader.Consume(']')) {
    return true;
  }
  while (true) {
    std::string value;
    bool value_truncated = false;
    const bool count_available = data.strings.size() < kHeapSnapshotMaxStrings;
    const bool bytes_available = data.stored_string_bytes < kHeapSnapshotMaxStringBytes;
    const std::size_t per_string_limit =
        count_available && bytes_available
            ? std::min(kHeapSnapshotMaxStoredStringBytes,
                       kHeapSnapshotMaxStringBytes - data.stored_string_bytes)
            : 0;
    if (!reader.ReadString(value, per_string_limit, value_truncated)) {
      return false;
    }
    if (data.strings_seen == std::numeric_limits<std::size_t>::max()) {
      return false;
    }
    ++data.strings_seen;
    if (count_available && bytes_available) {
      data.stored_string_bytes += value.size();
      data.strings.push_back(std::move(value));
    } else {
      data.strings_truncated = true;
    }
    data.strings_truncated = data.strings_truncated || value_truncated;
    if (reader.Consume(']')) {
      return true;
    }
    if (!reader.Consume(',')) {
      return false;
    }
  }
}

bool ParseSnapshotDocument(const std::string_view document,
                           SnapshotData& data,
                           std::string& error) {
  JsonReader header(document);
  // Object member order is not a schema/version signal. Discover bounded
  // metadata first without retaining arrays, then parse data with its layout.
  if (!header.Consume('{') || header.Consume('}')) {
    error = "Heap snapshot must be a nonempty V8 JSON object";
    return false;
  }
  bool found_header = false;
  while (true) {
    std::string key;
    bool truncated = false;
    if (!header.ReadString(key, kMaxMetadataTextBytes, truncated) || truncated ||
        !header.Consume(':')) {
      error =
          "Heap snapshot JSON has an invalid member near byte " + std::to_string(header.Position());
      return false;
    }
    bool valid = false;
    if (key == "snapshot") {
      valid = !found_header && ParseSnapshotHeader(header, data);
      found_header = true;
    } else {
      valid = header.SkipValue();
    }
    if (!valid) {
      error = "Heap snapshot JSON or V8 metadata is invalid near byte " +
              std::to_string(header.Position()) +
              "; verify a complete HeapProfiler snapshot (metadata limit: 64 fields, depth: 64)";
      return false;
    }
    if (header.Consume('}')) {
      if (!header.AtEnd() || !found_header) {
        error =
            "Heap snapshot requires exactly one V8 snapshot metadata object and no trailing data";
        return false;
      }
      break;
    }
    if (!header.Consume(',')) {
      error = "Heap snapshot JSON is incomplete near byte " + std::to_string(header.Position());
      return false;
    }
  }
  JsonReader reader(document);
  unsigned seen = 0;
  error = "Heap snapshot V8 data arrays are malformed or exceed the supported metadata layout";
  if (!reader.Consume('{') || reader.Consume('}')) {
    return false;
  }
  while (true) {
    std::string key;
    bool truncated = false;
    if (!reader.ReadString(key, kMaxMetadataTextBytes, truncated) || truncated ||
        !reader.Consume(':')) {
      return false;
    }
    const unsigned section = key == "snapshot"  ? 1U
                             : key == "nodes"   ? 2U
                             : key == "edges"   ? 4U
                             : key == "strings" ? 8U
                                                : 0U;
    if ((seen & section) != 0) {
      error = "Heap snapshot repeats a required V8 section";
      return false;
    }
    seen |= section;
    if (key == "snapshot") {
      if (!reader.SkipValue()) {
        return false;
      }
    } else if (key == "nodes") {
      if (data.node_fields.empty() ||
          data.node_fields.size() >
              std::numeric_limits<std::size_t>::max() / kHeapSnapshotMaxNodes) {
        return false;
      }
      const std::size_t maximum_records =
          std::min(kHeapSnapshotMaxNodes,
                   kMaxStoredNodeBytes / sizeof(std::uint64_t) / data.node_fields.size());
      const std::size_t maximum_values = data.node_fields.size() * maximum_records;
      const std::uint64_t reserved_nodes =
          std::min<std::uint64_t>(data.declared_nodes, maximum_records);
      const std::size_t reserved_values =
          static_cast<std::size_t>(reserved_nodes) * data.node_fields.size();
      data.nodes.reserve(std::min(reserved_values, document.size() / 2 + 1));
      if (!ParseUnsignedArray(reader, data.nodes, maximum_values, data.node_values_seen,
                              data.node_values_truncated)) {
        return false;
      }
    } else if (key == "edges") {
      if (data.edge_fields.empty() ||
          data.edge_fields.size() >
              std::numeric_limits<std::size_t>::max() / kHeapSnapshotMaxEdges) {
        return false;
      }
      const std::size_t maximum_records =
          std::min(kHeapSnapshotMaxEdges,
                   kMaxStoredEdgeBytes / sizeof(std::uint64_t) / data.edge_fields.size());
      const std::size_t maximum_values = data.edge_fields.size() * maximum_records;
      const std::uint64_t reserved_edges =
          std::min<std::uint64_t>(data.declared_edges, maximum_records);
      const std::size_t reserved_values =
          static_cast<std::size_t>(reserved_edges) * data.edge_fields.size();
      data.edges.reserve(std::min(reserved_values, document.size() / 2 + 1));
      if (!ParseUnsignedArray(reader, data.edges, maximum_values, data.edge_values_seen,
                              data.edge_values_truncated)) {
        return false;
      }
    } else if (key == "strings") {
      if (!ParseSnapshotStrings(reader, data)) {
        return false;
      }
    } else if (!reader.SkipValue()) {
      return false;
    }
    if (reader.Consume('}')) {
      if (seen != 15U) {
        error = "Heap snapshot requires snapshot, nodes, edges, and strings sections";
        return false;
      }
      return reader.AtEnd();
    }
    if (!reader.Consume(',')) {
      return false;
    }
  }
}

std::size_t FieldIndex(const std::vector<std::string>& fields, const std::string_view name) {
  const auto iterator = std::find(fields.begin(), fields.end(), name);
  return iterator == fields.end() ? kNoNode : static_cast<std::size_t>(iterator - fields.begin());
}

}  // namespace

bool LoadSnapshot(const std::filesystem::path& snapshot_path,
                  SnapshotData& data,
                  SnapshotLayout& layout,
                  SnapshotStats& stats,
                  std::string& error) {
  ReadOnlyFileMapping document;
  if (!document.Open(snapshot_path, error)) {
    return false;
  }
  if (!ParseSnapshotDocument(document.View(), data, error)) {
    return false;
  }

  layout.node_width = data.node_fields.size();
  layout.edge_width = data.edge_fields.size();
  layout.node_type_field = FieldIndex(data.node_fields, "type");
  layout.node_name_field = FieldIndex(data.node_fields, "name");
  layout.node_id_field = FieldIndex(data.node_fields, "id");
  layout.node_size_field = FieldIndex(data.node_fields, "self_size");
  layout.node_edge_count_field = FieldIndex(data.node_fields, "edge_count");
  layout.edge_type_field = FieldIndex(data.edge_fields, "type");
  layout.edge_name_field = FieldIndex(data.edge_fields, "name_or_index");
  layout.edge_target_field = FieldIndex(data.edge_fields, "to_node");
  if (layout.node_width == 0 || layout.edge_width == 0 || layout.node_type_field == kNoNode ||
      layout.node_name_field == kNoNode || layout.node_id_field == kNoNode ||
      layout.node_size_field == kNoNode || layout.node_edge_count_field == kNoNode ||
      layout.edge_type_field == kNoNode || layout.edge_name_field == kNoNode ||
      layout.edge_target_field == kNoNode || data.node_types.empty() || data.edge_types.empty() ||
      data.node_values_seen % layout.node_width != 0 ||
      data.edge_values_seen % layout.edge_width != 0) {
    error =
        "Unsupported V8 heap snapshot layout: expected type/name/id/self_size/edge_count nodes and "
        "type/name_or_index/to_node edges with aligned data arrays";
    return false;
  }
  const std::size_t actual_nodes = data.node_values_seen / layout.node_width;
  const std::size_t actual_edges = data.edge_values_seen / layout.edge_width;
  if (data.declared_nodes != actual_nodes || data.declared_edges != actual_edges) {
    error = "Heap snapshot counts do not match its data arrays";
    return false;
  }

  layout.stored_nodes = data.nodes.size() / layout.node_width;
  layout.stored_edges = data.edges.size() / layout.edge_width;
  stats.file_bytes = static_cast<std::uint64_t>(document.Size());
  stats.total_nodes = data.declared_nodes;
  stats.total_edges = data.declared_edges;
  stats.total_strings = data.strings_seen;
  stats.node_limit_reached = data.node_values_truncated;
  stats.edge_limit_reached = data.edge_values_truncated;
  stats.string_limit_reached = data.strings_truncated;
  return true;
}

}  // namespace heap_snapshot_detail
}  // namespace reb
