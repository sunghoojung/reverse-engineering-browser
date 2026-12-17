#ifndef REB_SERVICES_STOP_RECORD_HPP_
#define REB_SERVICES_STOP_RECORD_HPP_

#include <fcntl.h>
#include <unistd.h>

#include <array>
#include <cerrno>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <limits>
#include <string>
#include <string_view>

#include "reb/evidence_guard.hpp"

namespace reb::services {

// How far a sync got.
enum class SyncLevel : std::uint8_t {
  kFailed,
  // fsync: the data left the kernel. On macOS the drive may still hold it in its
  // cache.
  kFsync,
  // F_FULLFSYNC: the drive was asked to write it.
  kFull,
};

// Flushes `descriptor` to the medium. fsync alone leaves the data in the
// drive's cache on macOS, where only F_FULLFSYNC asks the drive to write it, at
// a cost of milliseconds to seconds. `full` is for the end of a session, once;
// the periodic sync during capture uses fsync. A volume or platform without
// F_FULLFSYNC still takes fsync, and the result says which one happened.
[[nodiscard]] inline SyncLevel DurableSync(const int descriptor, const bool full) noexcept {
  if (descriptor < 0) {
    return SyncLevel::kFailed;
  }
#if defined(F_FULLFSYNC)
  if (full && fcntl(descriptor, F_FULLFSYNC) == 0) {
    return SyncLevel::kFull;
  }
#endif
  static_cast<void>(full);
  return fsync(descriptor) == 0 ? SyncLevel::kFsync : SyncLevel::kFailed;
}

// Builds one JSON object a field at a time. Strings are escaped; the callers
// pass fixed vocabulary and a bounded detail, never a path, token or captured
// value.
class JsonObject final {
 public:
  JsonObject() { text_.push_back('{'); }

  JsonObject& String(const std::string_view key, const std::string_view value) {
    Key(key);
    Quote(value);
    return *this;
  }
  JsonObject& Number(const std::string_view key, const std::uint64_t value) {
    Key(key);
    text_ += std::to_string(value);
    return *this;
  }
  JsonObject& Bool(const std::string_view key, const bool value) {
    Key(key);
    text_ += value ? "true" : "false";
    return *this;
  }
  JsonObject& Null(const std::string_view key) {
    Key(key);
    text_ += "null";
    return *this;
  }
  // `object` must be a finished JsonObject text.
  JsonObject& Raw(const std::string_view key, const std::string_view object) {
    Key(key);
    text_.append(object);
    return *this;
  }
  [[nodiscard]] std::string Finish() const { return text_ + "}"; }

 private:
  void Key(const std::string_view key) {
    if (text_.size() > 1) {
      text_.push_back(',');
    }
    Quote(key);
    text_.push_back(':');
  }
  void Quote(const std::string_view value) {
    text_.push_back('"');
    for (const char character : value) {
      const auto byte = static_cast<unsigned char>(character);
      if (character == '"' || character == '\\') {
        text_.push_back('\\');
        text_.push_back(character);
      } else if (byte < 0x20 || byte >= 0x7f) {
        // Anything that is not printable ASCII is replaced, so a detail never
        // carries bytes a reader would have to trust.
        text_.push_back('?');
      } else {
        text_.push_back(character);
      }
    }
    text_.push_back('"');
  }

  std::string text_;
};

// The one small file a service rewrites in place as its last act.
//
// A service that fails because the disk is full cannot create a file to say
// so. This one is created and filled when the service starts, so its blocks
// exist, and the final record overwrites them: an overwrite of allocated
// blocks needs no new space, which is checked on a full APFS volume by
// tools/check-capture-completeness.py. The file is a fixed kSize bytes of one
// JSON object padded with spaces and a final newline, so a reader never sees
// a file whose length changed and a write that tore is not valid JSON.
//
// It is written through a descriptor opened relative to the pinned directory
// that holds the service's evidence guard, with the guard's rules: a regular
// file the current user owns, no link, no write bit for the group or others.
class StopRecordFile final {
 public:
  static constexpr std::size_t kSize = 4096;

  StopRecordFile() = default;
  ~StopRecordFile() {
    if (descriptor_ >= 0) {
      close(descriptor_);
    }
  }
  StopRecordFile(const StopRecordFile&) = delete;
  StopRecordFile& operator=(const StopRecordFile&) = delete;

  // Creates or reuses `name` in `directory`, and replaces its content with
  // `running`, the record that stands until the service says otherwise. A
  // service that dies before Finish leaves exactly this record behind. False
  // when the file cannot be opened, written or synced.
  [[nodiscard]] bool Open(const int directory,
                          const std::string& name,
                          const std::string& running) {
    if (descriptor_ >= 0) {
      return false;
    }
    descriptor_ = EvidenceGuard::OpenFile(directory, name, O_WRONLY | O_CREAT);
    if (descriptor_ < 0) {
      return false;
    }
    if (ftruncate(descriptor_, static_cast<off_t>(kSize)) != 0 || !Write(running) ||
        DurableSync(descriptor_, false) == SyncLevel::kFailed) {
      close(descriptor_);
      descriptor_ = -1;
      return false;
    }
    // The directory entry too: a record nobody can find says nothing.
    return fsync(directory) == 0;
  }

  // Replaces the content with `record` and flushes it. `full` asks the drive,
  // once, at the end. False when the record is too large or a write or sync
  // failed; errno then names the failure.
  [[nodiscard]] bool Finish(const std::string& record, const bool full) noexcept {
    return descriptor_ >= 0 && Write(record) &&
           DurableSync(descriptor_, full) != SyncLevel::kFailed;
  }

  [[nodiscard]] bool IsOpen() const noexcept { return descriptor_ >= 0; }

  // What an earlier run left in `name`, read before Open replaces it: the text
  // of one regular file the current user owns, at most kSize bytes, never
  // through a link. Empty when there is none or it is not safe to read. A
  // restarted service reads it so the evidence an earlier run left (streams it
  // was killed holding) is carried into the new record instead of erased.
  [[nodiscard]] static std::string ReadEarlier(const int directory, const std::string& name) {
    const int descriptor = EvidenceGuard::OpenFile(directory, name, O_RDONLY);
    if (descriptor < 0) {
      return {};
    }
    std::string text(kSize, '\0');
    std::size_t length = 0;
    while (length < text.size()) {
      const ssize_t count = read(descriptor, text.data() + length, text.size() - length);
      if (count < 0 && errno == EINTR) {
        continue;
      }
      if (count <= 0) {
        break;
      }
      length += static_cast<std::size_t>(count);
    }
    close(descriptor);
    text.resize(length);
    return text;
  }

  // The whole number after `"key":` inside the object named `group` of a
  // record this writer made. False when the group or the key is absent or the
  // value is not digits: a reader never invents a zero for a count it cannot
  // find.
  [[nodiscard]] static bool FindCount(const std::string_view record,
                                      const std::string_view group,
                                      const std::string_view key,
                                      std::uint64_t& value) {
    const std::string opening = "\"" + std::string(group) + "\":{";
    const std::size_t inside = record.find(opening);
    if (inside == std::string_view::npos) {
      return false;
    }
    const std::size_t closing = record.find('}', inside);
    const std::string_view body =
        record.substr(inside + opening.size(), closing == std::string_view::npos
                                                   ? std::string_view::npos
                                                   : closing - inside - opening.size());
    const std::string wanted = "\"" + std::string(key) + "\":";
    const std::size_t at = body.find(wanted);
    if (at == std::string_view::npos) {
      return false;
    }
    const std::string_view digits = body.substr(at + wanted.size());
    std::size_t used = 0;
    std::uint64_t parsed = 0;
    while (used < digits.size() && digits[used] >= '0' && digits[used] <= '9') {
      const std::uint64_t digit = static_cast<std::uint64_t>(digits[used] - '0');
      if (parsed > (std::numeric_limits<std::uint64_t>::max() - digit) / 10) {
        parsed = std::numeric_limits<std::uint64_t>::max();
      } else {
        parsed = parsed * 10 + digit;
      }
      ++used;
    }
    if (used == 0) {
      return false;
    }
    value = parsed;
    return true;
  }

 private:
  [[nodiscard]] bool Write(const std::string& record) noexcept {
    if (record.size() >= kSize) {
      errno = EFBIG;
      return false;
    }
    std::array<char, kSize> block;
    block.fill(' ');
    std::memcpy(block.data(), record.data(), record.size());
    block[kSize - 1] = '\n';
    std::size_t written = 0;
    while (written < block.size()) {
      const ssize_t count = pwrite(descriptor_, block.data() + written, block.size() - written,
                                   static_cast<off_t>(written));
      if (count < 0 && errno == EINTR) {
        continue;
      }
      if (count <= 0) {
        return false;
      }
      written += static_cast<std::size_t>(count);
    }
    return true;
  }

  int descriptor_ = -1;
};

}  // namespace reb::services

#endif  // REB_SERVICES_STOP_RECORD_HPP_
