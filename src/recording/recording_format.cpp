#include "reb/recording_format.hpp"

#include <algorithm>
#include <charconv>
#include <cstdio>
#include <limits>
#include <memory>
#include <set>
#include <string>
#include <utility>

#include "components/reverse_engineering_browser/common/native_recording_protocol.h"

namespace reb::recording {
namespace {

// A reader for the manifest's own JSON: objects, arrays, strings, non-negative
// integers, booleans and null. Anything else is a syntax error, which is what a
// damaged manifest should be.
struct Json final {
  enum class Type : std::uint8_t { kNull, kBool, kNumber, kString, kArray, kObject };
  Type type = Type::kNull;
  bool boolean = false;
  std::uint64_t number = 0;
  std::string text;
  std::vector<Json> items;
  std::vector<std::pair<std::string, Json>> members;

  [[nodiscard]] const Json* Find(const std::string_view key) const {
    const Json* found = nullptr;
    for (const auto& [name, value] : members) {
      if (name == key) {
        found = &value;
      }
    }
    return found;
  }
};

class JsonReader final {
 public:
  explicit JsonReader(const std::string_view text) : text_(text) {}

  [[nodiscard]] bool Parse(Json& value, std::string& error) {
    if (!ParseValue(value, 0) || !SkipSpace() || position_ != text_.size()) {
      if (error_.empty()) {
        error_ = "unexpected text after the manifest";
      }
      error = error_ + " at byte " + std::to_string(position_);
      return false;
    }
    return true;
  }

 private:
  static constexpr int kMaxDepth = 16;

  bool Fail(const char* message) {
    if (error_.empty()) {
      error_ = message;
    }
    return false;
  }

  bool SkipSpace() {
    while (position_ < text_.size() && (text_[position_] == ' ' || text_[position_] == '\n' ||
                                        text_[position_] == '\r' || text_[position_] == '\t')) {
      ++position_;
    }
    return true;
  }

  bool Expect(const char expected) {
    SkipSpace();
    if (position_ >= text_.size() || text_[position_] != expected) {
      return Fail("a different character was expected");
    }
    ++position_;
    return true;
  }

  bool ParseValue(Json& value, const int depth) {
    if (depth > kMaxDepth) {
      return Fail("nested too deeply");
    }
    SkipSpace();
    if (position_ >= text_.size()) {
      return Fail("the text ends early");
    }
    const char first = text_[position_];
    if (first == '{') {
      return ParseObject(value, depth);
    }
    if (first == '[') {
      return ParseArray(value, depth);
    }
    if (first == '"') {
      value.type = Json::Type::kString;
      return ParseString(value.text);
    }
    if (first >= '0' && first <= '9') {
      value.type = Json::Type::kNumber;
      const char* begin = text_.data() + position_;
      const char* end = text_.data() + text_.size();
      const auto parsed = std::from_chars(begin, end, value.number);
      if (parsed.ec != std::errc{}) {
        return Fail("a number is too large");
      }
      position_ = static_cast<std::size_t>(parsed.ptr - text_.data());
      if (position_ < text_.size() &&
          (text_[position_] == '.' || text_[position_] == 'e' || text_[position_] == 'E')) {
        return Fail("only whole numbers are allowed");
      }
      return true;
    }
    if (text_.substr(position_, 4) == "true") {
      value.type = Json::Type::kBool;
      value.boolean = true;
      position_ += 4;
      return true;
    }
    if (text_.substr(position_, 5) == "false") {
      value.type = Json::Type::kBool;
      value.boolean = false;
      position_ += 5;
      return true;
    }
    if (text_.substr(position_, 4) == "null") {
      value.type = Json::Type::kNull;
      position_ += 4;
      return true;
    }
    return Fail("not a JSON value");
  }

  bool ParseString(std::string& out) {
    if (!Expect('"')) {
      return false;
    }
    out.clear();
    while (position_ < text_.size()) {
      const char character = text_[position_++];
      if (character == '"') {
        return true;
      }
      if (static_cast<unsigned char>(character) < 0x20) {
        return Fail("a control character in a string");
      }
      if (character != '\\') {
        out.push_back(character);
        continue;
      }
      if (position_ >= text_.size()) {
        break;
      }
      const char escape = text_[position_++];
      switch (escape) {
        case '"':
        case '\\':
        case '/':
          out.push_back(escape);
          break;
        case 'n':
          out.push_back('\n');
          break;
        case 't':
          out.push_back('\t');
          break;
        case 'r':
          out.push_back('\r');
          break;
        case 'u': {
          if (position_ + 4 > text_.size()) {
            return Fail("a short \\u escape");
          }
          unsigned code = 0;
          const auto parsed =
              std::from_chars(text_.data() + position_, text_.data() + position_ + 4, code, 16);
          if (parsed.ec != std::errc{} || parsed.ptr != text_.data() + position_ + 4 ||
              code > 0x7f) {
            return Fail("a \\u escape the manifest never writes");
          }
          out.push_back(static_cast<char>(code));
          position_ += 4;
          break;
        }
        default:
          return Fail("an unknown escape");
      }
    }
    return Fail("a string is not closed");
  }

  bool ParseArray(Json& value, const int depth) {
    value.type = Json::Type::kArray;
    if (!Expect('[')) {
      return false;
    }
    SkipSpace();
    if (position_ < text_.size() && text_[position_] == ']') {
      ++position_;
      return true;
    }
    for (;;) {
      Json item;
      if (!ParseValue(item, depth + 1)) {
        return false;
      }
      value.items.push_back(std::move(item));
      SkipSpace();
      if (position_ < text_.size() && text_[position_] == ',') {
        ++position_;
        continue;
      }
      return Expect(']');
    }
  }

  bool ParseObject(Json& value, const int depth) {
    value.type = Json::Type::kObject;
    if (!Expect('{')) {
      return false;
    }
    SkipSpace();
    if (position_ < text_.size() && text_[position_] == '}') {
      ++position_;
      return true;
    }
    for (;;) {
      std::string key;
      SkipSpace();
      if (!ParseString(key) || !Expect(':')) {
        return false;
      }
      Json member;
      if (!ParseValue(member, depth + 1)) {
        return false;
      }
      if (value.Find(key) != nullptr) {
        return Fail("a key appears twice");
      }
      value.members.emplace_back(std::move(key), std::move(member));
      SkipSpace();
      if (position_ < text_.size() && text_[position_] == ',') {
        ++position_;
        continue;
      }
      return Expect('}');
    }
  }

  std::string_view text_;
  std::size_t position_ = 0;
  std::string error_;
};

void AppendString(std::string& out, const std::string_view text) {
  out.push_back('"');
  for (const char character : text) {
    const auto byte = static_cast<unsigned char>(character);
    if (character == '"' || character == '\\') {
      out.push_back('\\');
      out.push_back(character);
    } else if (byte < 0x20 || byte == 0x7f) {
      char escaped[8];
      std::snprintf(escaped, sizeof(escaped), "\\u%04x", static_cast<unsigned>(byte));
      out += escaped;
    } else {
      out.push_back(character);
    }
  }
  out.push_back('"');
}

bool ReadNumber(const Json& object, const char* key, std::uint64_t& out, std::string& error) {
  const Json* value = object.Find(key);
  if (value == nullptr || value->type != Json::Type::kNumber) {
    error = std::string("the key \"") + key + "\" is missing or not a whole number";
    return false;
  }
  out = value->number;
  return true;
}

bool ReadNumber32(const Json& object, const char* key, std::uint32_t& out, std::string& error) {
  std::uint64_t wide = 0;
  if (!ReadNumber(object, key, wide, error)) {
    return false;
  }
  if (wide > std::numeric_limits<std::uint32_t>::max()) {
    error = std::string("the key \"") + key + "\" does not fit 32 bits";
    return false;
  }
  out = static_cast<std::uint32_t>(wide);
  return true;
}

}  // namespace

const char* StreamStateName(const StreamState state) noexcept {
  switch (state) {
    case StreamState::kWriting:
      return "writing";
    case StreamState::kEnded:
      return "ended";
    case StreamState::kProducerGone:
      return "producer_gone";
    case StreamState::kGaveUp:
      return "gave_up";
    case StreamState::kDiskFull:
      return "disk_full";
    case StreamState::kLost:
      return "lost";
  }
  return "writing";
}

bool ParseStreamState(const std::string_view name, StreamState& state) noexcept {
  for (const StreamState candidate :
       {StreamState::kWriting, StreamState::kEnded, StreamState::kProducerGone,
        StreamState::kGaveUp, StreamState::kDiskFull, StreamState::kLost}) {
    if (name == StreamStateName(candidate)) {
      state = candidate;
      return true;
    }
  }
  return false;
}

const char* StreamStateMeaning(const StreamState state) noexcept {
  switch (state) {
    case StreamState::kWriting:
      return "the stream was not finished when the recording closed";
    case StreamState::kEnded:
      return "the producer finished the stream";
    case StreamState::kProducerGone:
      return "the process died and the recorder kept every word it stored";
    case StreamState::kGaveUp:
      return "the producer stopped waiting for room, so what it did afterwards is missing";
    case StreamState::kDiskFull:
      return "the recorder stopped for want of disk space, so what came later is missing";
    case StreamState::kLost:
      return "the recorder could not keep or trust part of the stream";
  }
  return "";
}

std::string HexDigest(const std::array<std::uint8_t, 32>& digest) {
  static constexpr char kDigits[] = "0123456789abcdef";
  std::string text;
  text.reserve(64);
  for (const std::uint8_t byte : digest) {
    text.push_back(kDigits[byte >> 4U]);
    text.push_back(kDigits[byte & 15U]);
  }
  return text;
}

std::string ManifestToJson(const Manifest& manifest) {
  std::string out;
  out.reserve(256 + manifest.streams.size() * 192);
  out += "{\"schema\": ";
  AppendString(out, kManifestSchema);
  out += ", \"session_id\": \"" + std::to_string(manifest.session_id) + "\", \"closed\": ";
  out += manifest.closed ? "true" : "false";
  out += ", \"incomplete\": [";
  for (std::size_t index = 0; index < manifest.incomplete.size(); ++index) {
    if (index != 0) {
      out += ", ";
    }
    AppendString(out, manifest.incomplete[index]);
  }
  out += "],\n \"processes\": [";
  for (std::size_t index = 0; index < manifest.processes.size(); ++index) {
    const ProcessRecord& process = manifest.processes[index];
    if (index != 0) {
      out += ", ";
    }
    out += "{\"owner\": " + std::to_string(process.owner) +
           ", \"process_id\": " + std::to_string(process.process_id) +
           ", \"rings\": " + std::to_string(process.rings) +
           (process.unused ? ", \"unused\": true}" : "}");
  }
  out += "],\n \"streams\": [";
  for (std::size_t index = 0; index < manifest.streams.size(); ++index) {
    const StreamRecord& stream = manifest.streams[index];
    out += index == 0 ? "\n  " : ",\n  ";
    out += "{\"stream\": " + std::to_string(stream.stream);
    out += ", \"process_id\": " + std::to_string(stream.process_id);
    out += ", \"thread_id\": " + std::to_string(stream.thread_id);
    out += ", \"thread_kind\": " + std::to_string(stream.thread_kind);
    out += ", \"state\": \"";
    out += StreamStateName(stream.state);
    out += "\", \"words\": " + std::to_string(stream.words);
    out += ", \"discarded_words\": " + std::to_string(stream.discarded_words);
    out += ", \"chunks\": [";
    for (std::size_t chunk = 0; chunk < stream.chunks.size(); ++chunk) {
      if (chunk != 0) {
        out += ", ";
      }
      out += "{\"words\": " + std::to_string(stream.chunks[chunk].words) + ", \"sha256\": ";
      if (stream.chunks[chunk].sha256.empty()) {
        out += "null";
      } else {
        AppendString(out, stream.chunks[chunk].sha256);
      }
      out += "}";
    }
    out += "]}";
  }
  out += manifest.streams.empty() ? "]}\n" : "\n ]}\n";
  return out;
}

bool ParseManifest(const std::string_view text, Manifest& manifest, std::string& error) {
  Json root;
  JsonReader reader(text);
  if (!reader.Parse(root, error)) {
    return false;
  }
  if (root.type != Json::Type::kObject) {
    error = "the manifest is not a JSON object";
    return false;
  }
  const Json* schema = root.Find("schema");
  if (schema == nullptr || schema->type != Json::Type::kString || schema->text != kManifestSchema) {
    error = std::string("the schema is not ") + kManifestSchema;
    return false;
  }
  Manifest parsed;
  const Json* session = root.Find("session_id");
  if (session == nullptr || session->type != Json::Type::kString || session->text.empty() ||
      std::from_chars(session->text.data(), session->text.data() + session->text.size(),
                      parsed.session_id)
              .ptr != session->text.data() + session->text.size()) {
    error = "the key \"session_id\" is missing or not a decimal string";
    return false;
  }
  const Json* closed = root.Find("closed");
  if (closed == nullptr || closed->type != Json::Type::kBool) {
    error = "the key \"closed\" is missing or not true or false";
    return false;
  }
  parsed.closed = closed->boolean;
  const Json* incomplete = root.Find("incomplete");
  if (incomplete == nullptr || incomplete->type != Json::Type::kArray) {
    error = "the key \"incomplete\" is missing or not a list";
    return false;
  }
  for (const Json& reason : incomplete->items) {
    if (reason.type != Json::Type::kString) {
      error = "an entry of \"incomplete\" is not text";
      return false;
    }
    parsed.incomplete.push_back(reason.text);
  }
  // Absent in a manifest of a recorder that did not list processes.
  if (const Json* processes = root.Find("processes")) {
    if (processes->type != Json::Type::kArray) {
      error = "the key \"processes\" is not a list";
      return false;
    }
    std::set<std::uint64_t> announced;
    for (const Json& entry : processes->items) {
      ProcessRecord process;
      if (entry.type != Json::Type::kObject || !ReadNumber(entry, "owner", process.owner, error) ||
          !ReadNumber32(entry, "process_id", process.process_id, error) ||
          !ReadNumber(entry, "rings", process.rings, error)) {
        error = "process entry: " + error;
        return false;
      }
      // Absent for every process that got a page.
      if (const Json* unused = entry.Find("unused")) {
        if (unused->type != Json::Type::kBool) {
          error = "process entry: the key \"unused\" is not true or false";
          return false;
        }
        process.unused = unused->boolean;
      }
      if (!announced.insert(process.owner).second) {
        error = "process owner " + std::to_string(process.owner) + " is listed more than once";
        return false;
      }
      parsed.processes.push_back(process);
    }
  }
  const Json* streams = root.Find("streams");
  if (streams == nullptr || streams->type != Json::Type::kArray) {
    error = "the key \"streams\" is missing or not a list";
    return false;
  }
  std::set<std::uint64_t> listed;
  for (const Json& entry : streams->items) {
    if (entry.type != Json::Type::kObject) {
      error = "an entry of \"streams\" is not an object";
      return false;
    }
    StreamRecord stream;
    if (!ReadNumber(entry, "stream", stream.stream, error) ||
        !ReadNumber32(entry, "process_id", stream.process_id, error) ||
        !ReadNumber32(entry, "thread_id", stream.thread_id, error) ||
        !ReadNumber32(entry, "thread_kind", stream.thread_kind, error) ||
        !ReadNumber(entry, "words", stream.words, error) ||
        !ReadNumber(entry, "discarded_words", stream.discarded_words, error)) {
      error = "stream entry: " + error;
      return false;
    }
    // A stream is listed once: a second entry would count its words twice, or
    // name chunks a stream folder cannot hold.
    if (!listed.insert(stream.stream).second) {
      error = "stream " + std::to_string(stream.stream) + " is listed more than once";
      return false;
    }
    const Json* state = entry.Find("state");
    if (state == nullptr || state->type != Json::Type::kString ||
        !ParseStreamState(state->text, stream.state)) {
      error = "stream " + std::to_string(stream.stream) + ": \"state\" is missing or unknown";
      return false;
    }
    const Json* chunks = entry.Find("chunks");
    if (chunks == nullptr || chunks->type != Json::Type::kArray) {
      error = "stream " + std::to_string(stream.stream) + ": \"chunks\" is missing or not a list";
      return false;
    }
    for (const Json& chunk_entry : chunks->items) {
      ChunkRecord chunk;
      if (chunk_entry.type != Json::Type::kObject ||
          !ReadNumber(chunk_entry, "words", chunk.words, error)) {
        error = "stream " + std::to_string(stream.stream) + ": a chunk entry is malformed";
        return false;
      }
      const Json* digest = chunk_entry.Find("sha256");
      if (digest == nullptr ||
          (digest->type != Json::Type::kString && digest->type != Json::Type::kNull)) {
        error = "stream " + std::to_string(stream.stream) + ": a chunk has no \"sha256\"";
        return false;
      }
      chunk.sha256 = digest->type == Json::Type::kString ? digest->text : std::string();
      stream.chunks.push_back(std::move(chunk));
    }
    parsed.streams.push_back(std::move(stream));
  }
  manifest = std::move(parsed);
  return true;
}

std::string BrowserStatusToJson(const BrowserStatus& status) {
  return BrowserStatusJson(status.announces_failed, status.grants_failed, status.grants_short);
}

bool ParseBrowserStatus(const std::string_view text, BrowserStatus& status, std::string& error) {
  Json root;
  JsonReader reader(text);
  if (!reader.Parse(root, error)) {
    return false;
  }
  const Json* schema = root.type == Json::Type::kObject ? root.Find("schema") : nullptr;
  if (schema == nullptr || schema->type != Json::Type::kString ||
      schema->text != kBrowserStatusSchema) {
    error = std::string("the schema is not ") + kBrowserStatusSchema;
    return false;
  }
  BrowserStatus parsed;
  if (!ReadNumber(root, "announces_failed", parsed.announces_failed, error) ||
      !ReadNumber(root, "grants_failed", parsed.grants_failed, error) ||
      !ReadNumber(root, "grants_short", parsed.grants_short, error)) {
    return false;
  }
  status = parsed;
  return true;
}

std::string StreamDirectoryPath(const std::string& directory, const std::uint64_t stream) {
  return directory + "/streams/" + std::to_string(stream);
}

std::string ChunkPath(const std::string& directory,
                      const std::uint64_t stream,
                      const std::uint64_t chunk) {
  return StreamDirectoryPath(directory, stream) + "/" + std::to_string(chunk) + ".rebr";
}

std::string ManifestPath(const std::string& directory) {
  return directory + "/manifest.json";
}

}  // namespace reb::recording
