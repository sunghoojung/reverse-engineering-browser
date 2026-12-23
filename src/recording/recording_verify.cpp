#include "reb/recording_verify.hpp"

#include <dirent.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>

#include <algorithm>
#include <array>
#include <cerrno>
#include <cstdio>
#include <cstring>
#include <memory>
#include <set>
#include <string_view>

#include "../evidence/artifact_sha256.hpp"

namespace reb::recording {
namespace {

constexpr std::size_t kMaxFailuresPerStream = 6;
constexpr std::size_t kReadWords = std::size_t{1} << 17;  // 1 MiB

constexpr std::uint64_t kRecordBit = std::uint64_t{1} << 63;
constexpr std::uint64_t kJsEntryBits = std::uint64_t{3} << 62;

constexpr std::uint8_t kKindStreamBegin = 0x01;
constexpr std::uint8_t kKindTime = 0x02;
constexpr std::uint8_t kKindEvent = 0x03;
constexpr std::uint8_t kKindBlobBegin = 0x04;
constexpr std::uint8_t kKindBlobData = 0x05;
constexpr std::uint8_t kKindBlobEnd = 0x06;
constexpr std::uint8_t kKindCheckpoint = 0x07;
constexpr std::uint8_t kKindStreamEnd = 0x08;
constexpr std::uint8_t kKindTaskBegin = 0x09;
constexpr std::uint8_t kKindTaskEnd = 0x0a;

// The words a common record names, or -1 when the kind is not one of them and
// the reader steps over it by its count alone.
int CommonRecordWords(const std::uint8_t kind) noexcept {
  switch (kind) {
    case kKindStreamBegin:
      return 4;
    case kKindTime:
      return 1;
    case kKindEvent:
      return 40;
    case kKindBlobBegin:
      return 2;
    case kKindBlobEnd:
      return 0;
    case kKindCheckpoint:
      return 2;
    case kKindStreamEnd:
      return 1;
    case kKindTaskBegin:
      return 1;
    case kKindTaskEnd:
      return 0;
    default:
      return -1;
  }
}

// What a complete stream must cover (stream_begin's fourth word): bit 0
// JavaScript and bit 1 Wasm. Bit 2, outside inputs, is not required yet.
constexpr std::uint64_t kRequiredCoverage = 3;
// What a light stream covers: the outside inputs and nothing else.
constexpr std::uint64_t kLightCoverage = 4;

constexpr std::uint64_t kStepsVersion = 1;
// The two versions of a light stream. Only the second says which WebAssembly
// module or instance crossed, and so holds wasm_module records.
constexpr std::uint64_t kLightVersion = 2;
constexpr std::uint64_t kLightWasmVersion = 3;

// V8 prepares every word as this one, and it holds no decision.
constexpr std::uint64_t kEmptyBranchWord = 1;

// The records that describe steps, which a light stream cannot hold: tasks,
// js_function to js_uncovered, and wasm_module to wasm_resume. js_script (0x17)
// is not one: a light stream holds the texts a replay runs. Nor is wasm_module
// (0x20) in a version that names the modules that crossed.
bool IsStepKind(const std::uint8_t kind, const std::uint64_t version) noexcept {
  return kind == kKindTaskBegin || kind == kKindTaskEnd || (kind >= 0x10 && kind <= 0x16) ||
         (kind >= 0x20 && kind <= 0x2b && !(kind == 0x20 && version == kLightWasmVersion));
}

// Walks a stream's words in order, across chunk boundaries, and records which
// of conditions 3 and 4 they break.
//
// The last word of a stream whose producer did not end it is the word that was
// in progress when the producer stopped (protocol: "Shared ring"). Only this
// reader can judge it: among a record's words it is not evidence whatever it
// holds, because V8 prepares every word as 1 before it stores the real one, so
// the record is cut; as a branch word, an entry or a header it counts; 0 holds
// nothing.
class RecordScanner final {
 public:
  RecordScanner(StreamVerdict& verdict, const std::uint64_t words, const bool in_progress_last)
      : verdict_(verdict), words_(words), in_progress_last_(in_progress_last) {}

  void Word(const std::uint64_t word) {
    const std::uint64_t index = index_++;
    const bool in_progress = in_progress_last_ && index + 1 == words_;
    if (owed_ > 0) {
      --owed_;
      if (in_progress) {
        // Not evidence: the record is cut here, whatever the word holds and
        // even when it is the last word the record names.
        owed_ = std::max<std::uint64_t>(owed_, 1);
        return;
      }
      // A zero among a record's words is data: an event has many, a blob pads
      // with them, and V8 stores each word before it counts it as finished.
      // Only a word outside a record cannot be zero.
      if (position_ == 0 && (kind_ == kKindCheckpoint || kind_ == kKindStreamEnd) &&
          word != header_index_) {
        Fail(3, std::string(kind_ == kKindCheckpoint ? "a checkpoint" : "a stream_end") +
                    " at index " + std::to_string(header_index_) + " names index " +
                    std::to_string(word) + " instead of its own");
      }
      if (kind_ == kKindStreamBegin && header_index_ == 0 && position_ == 3) {
        coverage_seen_ = true;
        if (verdict_.light) {
          if (word != kLightCoverage) {
            Fail(3, "stream_begin of a light stream covers " + CoverageName(word) +
                        ", and such a stream covers outside inputs (bit 2) alone");
          }
        } else if ((word & kRequiredCoverage) != kRequiredCoverage) {
          Fail(3, "stream_begin covers " + CoverageName(word) +
                      " only, and a whole stream covers JavaScript (bit 0) and Wasm (bit 1)");
        }
      }
      ++position_;
      if (const char* wrong = inputs_.Word(word, index)) {
        Fail(4, std::string(wrong) + " at index " + std::to_string(index));
      }
      return;
    }
    if (word == 0) {
      if (in_progress && index > 0) {
        return;  // holds nothing
      }
      if (index == 0) {
        Fail(3, "the stream's only word is 0, so its thread died before its first");
      } else {
        Fail(4, "a word is zero at index " + std::to_string(index) + ", and no word may be");
      }
      return;
    }
    if ((word & kRecordBit) == 0 || (word & kJsEntryBits) == kJsEntryBits) {
      // A branch word or a JavaScript entry word: one word, no header.
      if (index == 0) {
        Fail(3, "the first record is not stream_begin");
      }
      if (verdict_.light && word != kEmptyBranchWord) {
        FailStep("a decision or an entry", index);
      }
      // An empty branch word can stand anywhere.
      if (word != kEmptyBranchWord) {
        inputs_.Loose();
      }
      return;
    }
    const auto kind = static_cast<std::uint8_t>((word >> 56) & 0x3f);
    const auto count = static_cast<std::uint8_t>((word >> 48) & 0xff);
    const std::uint64_t payload = word & ((std::uint64_t{1} << 48) - 1);
    ++verdict_.records;
    if (index == 0) {
      const bool light = payload == kLightVersion || payload == kLightWasmVersion;
      if (kind != kKindStreamBegin || (payload != kStepsVersion && !light)) {
        Fail(3, "the first record is not stream_begin of version 1, 2 or 3");
      } else {
        version_ = payload;
        verdict_.light = light;
      }
    }
    if (verdict_.light && IsStepKind(kind, version_)) {
      FailStep("a record of kind " + std::to_string(kind), index);
    }
    const int expected = CommonRecordWords(kind);
    if (expected >= 0 && count != expected) {
      Fail(4, "record of kind " + std::to_string(kind) + " at index " + std::to_string(index) +
                  " names " + std::to_string(count) + " words, and that kind has " +
                  std::to_string(expected));
    }
    if (kind == kKindBlobData && (payload < 1 || payload > 2040 || count != (payload + 7) / 8)) {
      Fail(4, "blob_data at index " + std::to_string(index) + " names " + std::to_string(payload) +
                  " bytes in " + std::to_string(count) + " words");
    }
    if (const char* cut = inputs_.Header(kind, count, payload, index)) {
      Fail(4, std::string(cut) + " at index " + std::to_string(index));
    }
    kind_ = kind;
    header_index_ = index;
    owed_ = count;
    position_ = 0;
    cut_header_ = index;
    cut_words_ = count;
  }

  // The stream's words have ended. A record still owed words is cut short. A
  // stream its producer ended (`cut_allowed` false) says so with a stream_end
  // record, whole, as its last: what a page that only set the state says is not
  // taken for an end.
  void Finish(const bool cut_allowed) {
    verdict_.not_held = inputs_.marks();
    verdict_.ended_in_page_code =
        verdict_.state == StreamState::kProducerGone && inputs_.entries_open() > 0;
    if (index_ == 0) {
      Fail(3, "the stream holds no words, so there is no stream_begin");
      return;
    }
    if (owed_ > 0 && !cut_allowed) {
      Fail(4, "the record at index " + std::to_string(cut_header_) + " names " +
                  std::to_string(cut_words_) + " words and the stream ends " +
                  std::to_string(owed_) + " short of them");
    }
    if (!cut_allowed && !(kind_ == kKindStreamEnd && owed_ == 0 && header_index_ > 0 &&
                          index_ == header_index_ + 1 + cut_words_)) {
      Fail(3, "the stream is marked ended but its last record is not a whole stream_end");
    }
    if (!coverage_seen_ && header_index_ == 0 && kind_ == kKindStreamBegin &&
        verdict_.condition[3]) {
      Fail(3, "the stream ends inside stream_begin, before its coverage word");
    }
  }

  [[nodiscard]] std::uint64_t index() const noexcept { return index_; }

 private:
  static std::string CoverageName(const std::uint64_t coverage) {
    std::string name;
    for (const auto& [bit, text] : {std::pair<std::uint64_t, const char*>{1, "JavaScript"},
                                    {2, "Wasm"},
                                    {4, "outside inputs"}}) {
      if ((coverage & bit) != 0) {
        name += (name.empty() ? "" : " and ") + std::string(text);
      }
    }
    return name.empty() ? "nothing" : name;
  }

  void FailStep(const std::string& what, const std::uint64_t index) {
    Fail(4, what + " stands at index " + std::to_string(index) +
                " of a light stream, which says that it holds no step");
  }

  void Fail(const int condition, const std::string& message) {
    verdict_.condition[condition] = false;
    if (verdict_.failures.size() < kMaxFailuresPerStream) {
      verdict_.failures.push_back("condition " + std::to_string(condition) + ": " + message);
    }
  }

  StreamVerdict& verdict_;
  std::uint64_t words_;
  bool in_progress_last_;
  std::uint64_t index_ = 0;
  std::uint64_t owed_ = 0;
  std::uint64_t position_ = 0;
  std::uint64_t header_index_ = 0;
  std::uint64_t cut_header_ = 0;
  std::uint64_t cut_words_ = 0;
  std::uint8_t kind_ = 0;
  bool coverage_seen_ = false;
  std::uint64_t version_ = kStepsVersion;
  InputScan inputs_;
};

class FileDescriptor final {
 public:
  explicit FileDescriptor(const int descriptor) : descriptor_(descriptor) {}
  FileDescriptor(const FileDescriptor&) = delete;
  FileDescriptor& operator=(const FileDescriptor&) = delete;
  ~FileDescriptor() {
    if (descriptor_ >= 0) {
      close(descriptor_);
    }
  }
  [[nodiscard]] int get() const noexcept { return descriptor_; }

 private:
  int descriptor_;
};

bool ReadAll(const int descriptor, void* buffer, const std::size_t size, std::size_t& got) {
  auto* bytes = static_cast<std::uint8_t*>(buffer);
  got = 0;
  while (got < size) {
    const ssize_t count = read(descriptor, bytes + got, size - got);
    if (count < 0 && errno == EINTR) {
      continue;
    }
    if (count < 0) {
      return false;
    }
    if (count == 0) {
      break;
    }
    got += static_cast<std::size_t>(count);
  }
  return true;
}

std::string ReadWholeFile(const std::string& path, std::string& error) {
  const FileDescriptor file(open(path.c_str(), O_RDONLY | O_CLOEXEC));
  if (file.get() < 0) {
    error = std::string("cannot open ") + path + ": " + std::strerror(errno);
    return {};
  }
  struct stat info {};
  if (fstat(file.get(), &info) != 0 || !S_ISREG(info.st_mode) || info.st_size > (64 << 20)) {
    error = path + " is not a regular file of a size a manifest can have";
    return {};
  }
  std::string text(static_cast<std::size_t>(info.st_size), '\0');
  std::size_t got = 0;
  if (!ReadAll(file.get(), text.data(), text.size(), got) || got != text.size()) {
    error = "cannot read " + path;
    return {};
  }
  return text;
}

// Whether `name` is what the recorder names a stream's folder: decimal digits.
// Anything else in `streams/` (a Finder's .DS_Store, a backup tool's file) is not
// a stream, and is left out of what is checked. A name made of digits is always
// taken for one, so that a stream folder the manifest lacks is never ignored.
bool LooksLikeStreamFolder(const std::string_view name) {
  return !name.empty() &&
         std::all_of(name.begin(), name.end(), [](const char c) { return c >= '0' && c <= '9'; });
}

// The same for a chunk file: digits and ".rebr".
bool LooksLikeChunkFile(const std::string_view name) {
  return name.size() > 5 && name.ends_with(".rebr") &&
         LooksLikeStreamFolder(name.substr(0, name.size() - 5));
}

std::set<std::string> ListDirectory(const std::string& path,
                                    bool& found,
                                    bool (*const keep)(std::string_view)) {
  std::set<std::string> names;
  found = false;
  DIR* const directory = opendir(path.c_str());
  if (directory == nullptr) {
    return names;
  }
  found = true;
  while (const dirent* entry = readdir(directory)) {
    const std::string_view name(entry->d_name);
    if (name != "." && name != ".." && keep(name)) {
      names.emplace(name);
    }
  }
  closedir(directory);
  return names;
}

void Fail(StreamVerdict& verdict, const int condition, const std::string& message) {
  verdict.condition[condition] = false;
  if (verdict.failures.size() < kMaxFailuresPerStream) {
    verdict.failures.push_back("condition " + std::to_string(condition) + ": " + message);
  }
}

// Reads a chunk file, checks it against the manifest and its place in the
// stream, and feeds its words to the scanner. False when the stream cannot be
// followed any further.
bool CheckChunk(const std::string& directory,
                const StreamRecord& stream,
                const std::size_t number,
                const ChunkRecord& chunk,
                const std::uint64_t first_word,
                const bool last,
                StreamVerdict& verdict,
                RecordScanner& scanner) {
  const std::string path = ChunkPath(directory, stream.stream, number);
  const std::string label = "chunk " + std::to_string(number);
  const FileDescriptor file(open(path.c_str(), O_RDONLY | O_CLOEXEC));
  if (file.get() < 0) {
    Fail(verdict, 2, label + " is listed and cannot be opened: " + std::strerror(errno));
    return false;
  }
  struct stat info {};
  if (fstat(file.get(), &info) != 0) {
    Fail(verdict, 2, label + " cannot be examined");
    return false;
  }
  ChunkHeader header{};
  std::size_t got = 0;
  if (!ReadAll(file.get(), &header, sizeof(header), got) || got != sizeof(header)) {
    Fail(verdict, 2, label + " is shorter than its header");
    return false;
  }
  if (std::memcmp(header.magic, kChunkMagic, sizeof(kChunkMagic)) != 0 ||
      header.version != kChunkVersion || header.codec != kChunkCodecPlain) {
    Fail(verdict, 2, label + " has a wrong magic, version or codec");
    return false;
  }
  if (header.stream != stream.stream || header.chunk != number) {
    Fail(verdict, 2,
         label + " says it is chunk " + std::to_string(header.chunk) + " of stream " +
             std::to_string(header.stream));
    return false;
  }
  if (header.first_word != first_word) {
    Fail(verdict, 2,
         label + " says it starts at word " + std::to_string(header.first_word) +
             " and the chunks before it end at " + std::to_string(first_word));
  }
  if (header.words != chunk.words) {
    Fail(verdict, 2,
         label + " says it holds " + std::to_string(header.words) +
             " words and the manifest says " + std::to_string(chunk.words));
  }
  if (!last && chunk.words != kChunkWords) {
    Fail(verdict, 2,
         label + " is not the last chunk and holds " + std::to_string(chunk.words) +
             " words instead of " + std::to_string(kChunkWords));
  }
  const std::uint64_t expected_size = kChunkHeaderBytes + chunk.words * sizeof(std::uint64_t);
  if (static_cast<std::uint64_t>(info.st_size) != expected_size) {
    Fail(verdict, 2,
         label + " is " + std::to_string(info.st_size) + " bytes and " +
             std::to_string(chunk.words) + " words take " + std::to_string(expected_size));
    return false;
  }
  artifact_detail::Sha256 digest;
  auto buffer = std::make_unique<std::array<std::uint64_t, kReadWords>>();
  std::uint64_t remaining = chunk.words;
  while (remaining > 0) {
    const std::size_t want =
        static_cast<std::size_t>(std::min<std::uint64_t>(remaining, kReadWords));
    if (!ReadAll(file.get(), buffer->data(), want * sizeof(std::uint64_t), got) ||
        got != want * sizeof(std::uint64_t)) {
      Fail(verdict, 2, label + " ends before its words do");
      return false;
    }
    digest.Update(reinterpret_cast<const std::uint8_t*>(buffer->data()),
                  want * sizeof(std::uint64_t));
    for (std::size_t index = 0; index < want; ++index) {
      scanner.Word((*buffer)[index]);
    }
    remaining -= want;
  }
  if (chunk.sha256.empty()) {
    Fail(verdict, 2, label + " has no digest in the manifest");
  } else if (HexDigest(digest.Final()) != chunk.sha256) {
    Fail(verdict, 2, label + " does not match its digest");
  }
  return true;
}

StreamVerdict VerifyStream(const std::string& directory,
                           const StreamRecord& stream,
                           const bool closed) {
  StreamVerdict verdict;
  verdict.stream = stream.stream;
  verdict.process_id = stream.process_id;
  verdict.thread_id = stream.thread_id;
  verdict.thread_kind = stream.thread_kind;
  verdict.state = stream.state;
  verdict.words = stream.words;

  // Condition 1.
  if (!closed) {
    Fail(verdict, 1, "the manifest is not closed, so the recorder had not stored every stream");
  }
  if (stream.state != StreamState::kEnded && stream.state != StreamState::kProducerGone) {
    Fail(verdict, 1,
         std::string("the stream is ") + StreamStateName(stream.state) + ": " +
             StreamStateMeaning(stream.state));
  }

  // Words the producer discarded after it gave up never reached the recorder,
  // whatever state the stream ends in.
  if (stream.discarded_words != 0) {
    Fail(verdict, 1,
         "the producer discarded " + std::to_string(stream.discarded_words) +
             " words after it gave up");
  }

  // Condition 2: the chunks the manifest lists, and no others.
  std::uint64_t listed_words = 0;
  for (const ChunkRecord& chunk : stream.chunks) {
    listed_words += chunk.words;
  }
  if (listed_words != stream.words) {
    Fail(verdict, 2,
         "the chunks hold " + std::to_string(listed_words) + " words and the stream says " +
             std::to_string(stream.words));
  }
  bool found = false;
  std::set<std::string> files =
      ListDirectory(StreamDirectoryPath(directory, stream.stream), found, &LooksLikeChunkFile);
  if (!found && !stream.chunks.empty()) {
    Fail(verdict, 2, "the stream's folder is missing");
  }
  // Only a stream its producer ended is certain to stop between records and
  // to hold only real words. One whose producer died ends with the word that
  // was in progress; one that gave up waiting or whose recorder stopped ends at
  // a word, which can be inside a record. Neither is whole (condition 1), but
  // each is still read, so that the report says what else is wrong.
  RecordScanner scanner(verdict, stream.words, stream.state != StreamState::kEnded);
  std::uint64_t first_word = 0;
  bool followable = true;
  for (std::size_t number = 0; number < stream.chunks.size() && followable; ++number) {
    files.erase(std::to_string(number) + ".rebr");
    followable = CheckChunk(directory, stream, number, stream.chunks[number], first_word,
                            number + 1 == stream.chunks.size(), verdict, scanner);
    first_word += stream.chunks[number].words;
  }
  for (std::size_t number = followable ? stream.chunks.size() : 0; number < stream.chunks.size();
       ++number) {
    files.erase(std::to_string(number) + ".rebr");
  }
  for (const std::string& name : files) {
    Fail(verdict, 2, "the folder holds " + name + ", which the manifest does not list");
  }

  // Conditions 3 and 4 need every word, so they are decided only for a stream
  // whose chunks could all be read.
  if (followable) {
    scanner.Finish(stream.state != StreamState::kEnded);
  } else {
    verdict.condition[3] = false;
    verdict.condition[4] = false;
    if (verdict.failures.size() < kMaxFailuresPerStream) {
      verdict.failures.push_back(
          "conditions 3 and 4: not checked, because the words could not all be read");
    }
  }
  return verdict;
}

std::string Escape(const std::string& text) {
  std::string out;
  out.reserve(text.size() + 2);
  for (const char character : text) {
    switch (character) {
      case '"':
        out += "\\\"";
        break;
      case '\\':
        out += "\\\\";
        break;
      case '\n':
        out += "\\n";
        break;
      case '\t':
        out += "\\t";
        break;
      default:
        if (static_cast<unsigned char>(character) < 0x20) {
          char buffer[8];
          std::snprintf(buffer, sizeof(buffer), "\\u%04x", static_cast<unsigned>(character));
          out += buffer;
        } else {
          out += character;
        }
        break;
    }
  }
  return out;
}

const char* ThreadKindName(const std::uint32_t kind) noexcept {
  switch (kind) {
    case 1:
      return "main thread";
    case 2:
      return "dedicated worker";
    case 3:
      return "shared worker";
    case 4:
      return "service worker";
    case 5:
      return "worklet";
    case 6:
      return "audio worklet";
    default:
      return "unknown thread";
  }
}

}  // namespace

std::uint64_t VerifyReport::whole_streams() const noexcept {
  return static_cast<std::uint64_t>(
      std::count_if(streams.begin(), streams.end(),
                    [](const StreamVerdict& verdict) { return verdict.whole(); }));
}

bool VerifyReport::nothing_missing() const noexcept {
  // A recording that holds no stream holds nothing: all of no streams being
  // whole is not a whole recording.
  return manifest_readable && closed && incomplete.empty() && unlisted_streams.empty() &&
         browser_reasons.empty() && !streams.empty();
}

bool VerifyReport::complete() const noexcept {
  return nothing_missing() && whole_streams() == streams.size();
}

std::uint64_t VerifyReport::light_streams() const noexcept {
  return static_cast<std::uint64_t>(std::count_if(
      streams.begin(), streams.end(), [](const StreamVerdict& verdict) { return verdict.light; }));
}

bool VerifyReport::inputs_only() const noexcept {
  return nothing_missing() && light_streams() > 0 &&
         std::all_of(streams.begin(), streams.end(), [](const StreamVerdict& verdict) {
           return verdict.sound() && verdict.inputs_held();
         });
}

namespace {

// What the browser says went wrong, as reasons a person can read.
std::vector<std::string> BrowserReasons(const std::string& path) {
  std::vector<std::string> reasons;
  struct stat info {};
  if (path.empty() || (stat(path.c_str(), &info) != 0 && errno == ENOENT)) {
    return reasons;
  }
  std::string error;
  const std::string text = ReadWholeFile(path, error);
  BrowserStatus status;
  if (!error.empty() || !ParseBrowserStatus(text, status, error)) {
    reasons.push_back("the file in which the browser says how it fared with the recorder is " +
                      std::string(error.empty() ? "unreadable" : "damaged: " + error));
    return reasons;
  }
  if (status.announces_failed != 0) {
    reasons.push_back("the browser could not tell the recorder about " +
                      std::to_string(status.announces_failed) +
                      " page process(es), so they may run without a ring");
  }
  if (status.grants_failed != 0) {
    reasons.push_back("the recorder did not answer " + std::to_string(status.grants_failed) +
                      " request(s) of the browser for rings, so those page processes may run "
                      "without a ring");
  }
  if (status.grants_short != 0) {
    reasons.push_back("the recorder granted fewer rings than the browser asked for " +
                      std::to_string(status.grants_short) + " time(s)");
  }
  return reasons;
}

}  // namespace

VerifyReport VerifyRecording(const std::string& directory, const std::string& browser_status_path) {
  VerifyReport report;
  report.directory = directory;
  report.browser_reasons = BrowserReasons(browser_status_path);
  std::string error;
  const std::string text = ReadWholeFile(ManifestPath(directory), error);
  Manifest manifest;
  if (!error.empty() || !ParseManifest(text, manifest, error)) {
    report.manifest_error = error;
    return report;
  }
  report.manifest_readable = true;
  report.closed = manifest.closed;
  report.session_id = manifest.session_id;
  report.incomplete = manifest.incomplete;

  std::set<std::string> listed;
  for (const StreamRecord& stream : manifest.streams) {
    listed.insert(std::to_string(stream.stream));
    report.streams.push_back(VerifyStream(directory, stream, manifest.closed));
    report.words += stream.words;
  }
  bool found = false;
  for (const std::string& name :
       ListDirectory(directory + "/streams", found, &LooksLikeStreamFolder)) {
    if (!listed.contains(name)) {
      report.unlisted_streams.push_back(name);
    }
  }
  return report;
}

std::string FormatReport(const VerifyReport& report) {
  std::string out = "Recording " + report.directory + "\n";
  for (const std::string& reason : report.browser_reasons) {
    out += "  recording is incomplete: " + reason + "\n";
  }
  if (!report.manifest_readable) {
    out += "  manifest: " + report.manifest_error + "\n";
    out += "  nothing can be said to be whole without a manifest\n";
    out += "  result: NOT COMPLETE\n";
    return out;
  }
  out += "  manifest: " + std::string(report.closed ? "closed" : "NOT closed") + ", session " +
         std::to_string(report.session_id) + ", " + std::to_string(report.streams.size()) +
         " streams, " + std::to_string(report.words) + " words\n";
  for (const std::string& reason : report.incomplete) {
    out += "  recording is incomplete: " + reason + "\n";
  }
  for (const std::string& name : report.unlisted_streams) {
    out += "  recording is incomplete: stream folder " + name + " is not in the manifest\n";
  }
  if (report.streams.empty()) {
    out += "  recording is incomplete: it holds no stream, so nothing was recorded\n";
  }
  std::size_t with_marks = 0;
  for (const StreamVerdict& verdict : report.streams) {
    out += "  stream " + std::to_string(verdict.stream) + " (" +
           ThreadKindName(verdict.thread_kind) + ", process " + std::to_string(verdict.process_id) +
           ", thread " + std::to_string(verdict.thread_id) +
           "): " + StreamStateName(verdict.state) + ", " + std::to_string(verdict.words) +
           " words, " + std::to_string(verdict.records) + " records: ";
    const char* const ended =
        verdict.ended_in_page_code ? "    its process went away while the page's code ran\n" : "";
    if (verdict.whole()) {
      out += "whole, conditions 1 to 4 hold";
      out += verdict.not_held.empty() ? "\n" : ", NOT every input held\n";
    } else if (!verdict.sound()) {
      out += "NOT whole\n";
    } else if (verdict.inputs_held()) {
      out += "light, conditions 1 to 4 hold, every input held, steps not recorded\n";
    } else {
      out += "light, conditions 1 to 4 hold, NOT every input held\n";
    }
    out += ended;
    for (const std::string& failure : verdict.failures) {
      out += "    " + failure + "\n";
    }
    // Only a light stream's verdict turns on its inputs: a stream of steps
    // holds what its page did whatever it marks. The marks are said for both.
    if (!verdict.light && !verdict.not_held.empty()) {
      ++with_marks;
    }
    for (const auto& [mark, held] : verdict.not_held) {
      out += "    not held: " + std::to_string(held.count) + " " + NotHeldName(mark.first) +
             " in " + InputRecordName(mark.second) + ", first at word " +
             std::to_string(held.first_word) + "\n";
    }
  }
  out += "  " + std::to_string(report.whole_streams()) + " of " +
         std::to_string(report.streams.size()) + " streams are whole\n";
  if (report.light_streams() > 0) {
    out += "  " + std::to_string(report.light_streams()) +
           " are light: they record the outside inputs, and the steps need a replay\n";
  }
  if (with_marks > 0) {
    out += "  inputs not held in " + std::to_string(with_marks) +
           " of the streams with steps, listed above: the steps are recorded, those values are "
           "not\n";
  }
  out +=
      "  condition 5, that the decoder consumes every word and finds every function, module\n"
      "  and blob, is not checked here\n";
  // What was checked goes in the verdict itself: the decoder did not run, so
  // COMPLETE here says conditions 1 to 4 hold and nothing more.
  out += std::string("  result: ") +
         (report.complete()
              ? "COMPLETE (conditions 1 to 4 hold; condition 5, the decoder, was not run)"
          : report.inputs_only()
              ? "INPUTS ONLY, STEPS NOT RECORDED (conditions 1 to 4 hold and no input is "
                "marked as not held; condition 5, the decoder, was not run)"
              : "NOT COMPLETE") +
         "\n";
  return out;
}

std::string ReportToJson(const VerifyReport& report) {
  std::string out = "{\"schema\":\"reb-recording-verification-v1\",\"directory\":\"" +
                    Escape(report.directory) + "\",\"browser_reasons\":[";
  for (std::size_t index = 0; index < report.browser_reasons.size(); ++index) {
    out += (index == 0 ? "\"" : ",\"") + Escape(report.browser_reasons[index]) + "\"";
  }
  out += "],\"manifest_readable\":" + std::string(report.manifest_readable ? "true" : "false");
  if (!report.manifest_readable) {
    out += ",\"manifest_error\":\"" + Escape(report.manifest_error) + "\"";
  } else {
    out += ",\"closed\":" + std::string(report.closed ? "true" : "false") + ",\"session_id\":\"" +
           std::to_string(report.session_id) + "\",\"words\":" + std::to_string(report.words) +
           ",\"incomplete\":[";
    for (std::size_t index = 0; index < report.incomplete.size(); ++index) {
      out += (index == 0 ? "\"" : ",\"") + Escape(report.incomplete[index]) + "\"";
    }
    out += "],\"unlisted_streams\":[";
    for (std::size_t index = 0; index < report.unlisted_streams.size(); ++index) {
      out += (index == 0 ? "\"" : ",\"") + Escape(report.unlisted_streams[index]) + "\"";
    }
    out += "],\"streams\":[";
    for (std::size_t index = 0; index < report.streams.size(); ++index) {
      const StreamVerdict& verdict = report.streams[index];
      out += index == 0 ? "{" : ",{";
      out += "\"stream\":" + std::to_string(verdict.stream) +
             ",\"process_id\":" + std::to_string(verdict.process_id) +
             ",\"thread_id\":" + std::to_string(verdict.thread_id) +
             ",\"thread_kind\":" + std::to_string(verdict.thread_kind) + ",\"state\":\"" +
             StreamStateName(verdict.state) + "\",\"words\":" + std::to_string(verdict.words) +
             ",\"records\":" + std::to_string(verdict.records) +
             ",\"light\":" + (verdict.light ? "true" : "false") +
             ",\"whole\":" + (verdict.whole() ? "true" : "false") + ",\"conditions\":[" +
             (verdict.condition[1] ? "true" : "false") + "," +
             (verdict.condition[2] ? "true" : "false") + "," +
             (verdict.condition[3] ? "true" : "false") + "," +
             (verdict.condition[4] ? "true" : "false") +
             "],\"ended_in_page_code\":" + (verdict.ended_in_page_code ? "true" : "false") +
             ",\"failures\":[";
      for (std::size_t failure = 0; failure < verdict.failures.size(); ++failure) {
        out += (failure == 0 ? "\"" : ",\"") + Escape(verdict.failures[failure]) + "\"";
      }
      out += "],\"not_held\":[";
      bool first_mark = true;
      for (const auto& [mark, held] : verdict.not_held) {
        out += std::string(first_mark ? "" : ",") + "{\"what\":\"" + NotHeldName(mark.first) +
               "\",\"record\":\"" + InputRecordName(mark.second) +
               "\",\"count\":" + std::to_string(held.count) +
               ",\"first_word\":" + std::to_string(held.first_word) + "}";
        first_mark = false;
      }
      out += "]}";
    }
    out += "],\"whole_streams\":" + std::to_string(report.whole_streams()) +
           ",\"light_streams\":" + std::to_string(report.light_streams());
  }
  out += ",\"inputs_checked\":true,\"condition_5_checked\":false,\"complete\":" +
         std::string(report.complete() ? "true" : "false") +
         ",\"inputs_only\":" + (report.inputs_only() ? "true" : "false") + "}\n";
  return out;
}

}  // namespace reb::recording
