// The verifier (reb-recording-verify, src/recording/recording_verify.cpp): a
// recording made by the real recorder is found whole, and every kind of damage
// to its files is found, by the condition it breaks, and never reported whole.
// Conditions 3 and 4 are exercised with hand-built streams whose digests match,
// so that only the records are wrong.
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>

#include <cstdint>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <functional>
#include <iostream>
#include <string>
#include <thread>
#include <vector>

#include "../src/evidence/artifact_sha256.hpp"
#include "reb/recorder.hpp"
#include "reb/recording_verify.hpp"
#include "recording_process_support.hpp"

namespace {

using namespace reb::recording;
using namespace reb::recording::test;

std::string ReadFile(const std::string& path) {
  std::ifstream file(path, std::ios::binary);
  return std::string((std::istreambuf_iterator<char>(file)), std::istreambuf_iterator<char>());
}

void WriteFile(const std::string& path, const std::string& content) {
  std::ofstream file(path, std::ios::binary | std::ios::trunc);
  file.write(content.data(), static_cast<std::streamsize>(content.size()));
}

std::string Replace(std::string text, const std::string& from, const std::string& to) {
  const std::size_t at = text.find(from);
  if (at == std::string::npos) {
    std::cerr << "the manifest has no \"" << from << "\"\n";
    ++failures;
    return text;
  }
  return text.replace(at, from.size(), to);
}

// -- Hand-built recordings ------------------------------------------------------

struct Spec {
  std::uint64_t stream;
  StreamState state;
  std::vector<std::uint64_t> words;
  std::uint64_t discarded = 0;  // what the producer says it threw away after giving up
};

// stream_begin of version 1: t, V8 version, flag hash, coverage (JavaScript and
// Wasm, bits 0 and 1).
std::vector<std::uint64_t> Begin(const std::uint64_t coverage = 3) {
  return {Header(0x01, 1, 4), 1234, 5678, 9, coverage};
}

void Append(std::vector<std::uint64_t>& words, const std::vector<std::uint64_t>& more) {
  words.insert(words.end(), more.begin(), more.end());
}

// The words with the stream_end a producer writes before it says it ended: its
// header, and the index of that header as the one payload word.
std::vector<std::uint64_t> WithEnd(std::vector<std::uint64_t> words) {
  const std::uint64_t index = words.size();
  Append(words, {Header(0x08, 1, 1), index});
  return words;
}

// Chunk file `number` of a stream, holding `words` that start at word
// `first_word` of the stream, and the entry the manifest gives it.
ChunkRecord WriteChunkFile(const std::string& directory,
                           const std::uint64_t stream,
                           const std::uint64_t number,
                           const std::uint64_t first_word,
                           const std::vector<std::uint64_t>& words) {
  ChunkHeader header{};
  std::memcpy(header.magic, kChunkMagic, sizeof(kChunkMagic));
  header.version = kChunkVersion;
  header.codec = kChunkCodecPlain;
  header.stream = stream;
  header.chunk = number;
  header.first_word = first_word;
  header.words = words.size();
  std::string bytes(reinterpret_cast<const char*>(&header), sizeof(header));
  bytes.append(reinterpret_cast<const char*>(words.data()), words.size() * sizeof(std::uint64_t));
  WriteFile(ChunkPath(directory, stream, number), bytes);
  reb::artifact_detail::Sha256 digest;
  digest.Update(reinterpret_cast<const std::uint8_t*>(words.data()),
                words.size() * sizeof(std::uint64_t));
  ChunkRecord chunk;
  chunk.words = words.size();
  chunk.sha256 = HexDigest(digest.Final());
  return chunk;
}

// Writes a manifest and chunk files whose digests are right for these words.
void WriteRecording(const std::string& directory,
                    const bool closed,
                    const std::vector<std::string>& incomplete,
                    const std::vector<Spec>& specs) {
  std::filesystem::create_directories(directory + "/streams");
  Manifest manifest;
  manifest.session_id = 4242;
  manifest.closed = closed;
  manifest.incomplete = incomplete;
  for (const Spec& spec : specs) {
    std::filesystem::create_directories(StreamDirectoryPath(directory, spec.stream));
    StreamRecord record;
    record.stream = spec.stream;
    record.process_id = 100;
    record.thread_id = 1;
    record.thread_kind = kThreadMain;
    record.state = spec.state;
    record.words = spec.words.size();
    record.discarded_words = spec.discarded;
    if (!spec.words.empty()) {
      record.chunks.push_back(WriteChunkFile(directory, spec.stream, 0, 0, spec.words));
    }
    manifest.streams.push_back(record);
  }
  WriteFile(ManifestPath(directory), ManifestToJson(manifest));
}

// What one hand-built stream makes of the verifier: which conditions hold.
struct Outcome {
  bool condition[5];
  bool whole;
};

Outcome Judge(const std::string& name,
              const StreamState state,
              const std::vector<std::uint64_t>& words) {
  const TempDirectory directory("verify-hand");
  WriteRecording(directory.path(), true, {}, {{1, state, words}});
  const VerifyReport report = VerifyRecording(directory.path());
  Outcome outcome{};
  if (report.streams.size() != 1) {
    Check(false, name + ": the verifier lists the stream");
    return outcome;
  }
  for (int condition = 1; condition <= 4; ++condition) {
    outcome.condition[condition] = report.streams[0].condition[condition];
  }
  outcome.whole = report.streams[0].whole();
  return outcome;
}

void ExpectFails(const std::string& name,
                 const StreamState state,
                 const std::vector<std::uint64_t>& words,
                 const int condition) {
  const Outcome outcome = Judge(name, state, words);
  Check(!outcome.whole && !outcome.condition[condition],
        name + ": condition " + std::to_string(condition) + " fails and the stream is not whole");
  // The chunk files themselves are sound in every hand-built case.
  Check(outcome.condition[2], name + ": the chunk checks still hold, only the records are wrong");
}

void ExpectWhole(const std::string& name,
                 const StreamState state,
                 const std::vector<std::uint64_t>& words) {
  const Outcome outcome = Judge(name, state, words);
  Check(outcome.whole, name + ": whole");
}

// The last word of a stream whose producer was killed is the word that was in
// progress. It is judged here, by the contract's rules: among a record's words
// it is not evidence whatever it holds, since V8 prepares each word as 1 before
// it stores the real one; as a branch word, an entry or a header naming no words
// it counts; 0 holds nothing and is the only word of a thread killed before its
// first.
void TestInProgressWord(const std::vector<std::uint64_t>& good) {
  const StreamState gone = StreamState::kProducerGone;
  // `good` ends with its stream_end; a stream the producer ended has the extra
  // word before it.
  const std::vector<std::uint64_t> body(good.begin(), good.end() - 2);
  // After whole records.
  std::vector<std::uint64_t> prepared = good;
  Append(prepared, {kEmptyBits});
  ExpectWhole("a killed producer's prepared 1 after whole records", gone, prepared);
  // A branch word of 1 holds no decision, and the grammar allows it anywhere.
  std::vector<std::uint64_t> prepared_body = body;
  Append(prepared_body, {kEmptyBits});
  ExpectWhole("the same 1 in a stream the producer ended", StreamState::kEnded,
              WithEnd(prepared_body));
  std::vector<std::uint64_t> nothing = good;
  Append(nothing, {0});
  ExpectWhole("a killed producer's 0 after whole records holds nothing", gone, nothing);
  std::vector<std::uint64_t> nothing_body = body;
  Append(nothing_body, {0});
  ExpectFails("the same 0 in a stream the producer ended", StreamState::kEnded,
              WithEnd(nothing_body), 4);
  std::vector<std::uint64_t> decisions = good;
  Append(decisions, {0b1011});
  ExpectWhole("a branch word with decisions as the last word", gone, decisions);
  std::vector<std::uint64_t> entry = good;
  Append(entry, {kRecordBit | kJsEntryBit | 9});
  ExpectWhole("a function entry as the last word", gone, entry);
  std::vector<std::uint64_t> bare_header = good;
  Append(bare_header, {Header(0x0a, 1, 0)});
  ExpectWhole("a header that names no words as the last word", gone, bare_header);
  std::vector<std::uint64_t> naming = good;
  Append(naming, {Header(0x03, 0, 40)});
  ExpectWhole("a header that names words as the last word starts a cut record", gone, naming);

  // Inside a record's words it is not evidence, whatever it holds.
  for (const std::uint64_t word : {std::uint64_t{1}, std::uint64_t{0}, std::uint64_t{0xdead},
                                   kRecordBit | 3, kRecordBit | kJsEntryBit | 1}) {
    std::vector<std::uint64_t> inside = good;
    Append(inside, {Header(0x03, 0, 40), 7, 7, word});
    ExpectWhole("a record cut at a word of " + std::to_string(word), gone, inside);
  }
  // The last word a record names is not evidence either: it may be the 1.
  std::vector<std::uint64_t> last_named = good;
  Append(last_named, {Header(0x02, 0, 1), kEmptyBits});
  ExpectWhole("a killed producer's prepared 1 where a time record's word belongs", gone,
              last_named);
  std::vector<std::uint64_t> last_named_body = body;
  Append(last_named_body, {Header(0x02, 0, 1), kEmptyBits});
  ExpectWhole("the same words in a stream the producer ended", StreamState::kEnded,
              WithEnd(last_named_body));
  // So a wrong own index there is not held against a killed producer's stream.
  std::vector<std::uint64_t> checkpoint = good;
  Append(checkpoint, {Header(0x07, 0, 2), 99});
  ExpectWhole("a checkpoint cut at its index word", gone, checkpoint);
  ExpectFails("the same checkpoint in a stream the producer ended", StreamState::kEnded, checkpoint,
              4);

  // Only the last word is spared.
  std::vector<std::uint64_t> zero_inside = good;
  Append(zero_inside, {0, 0b11, 0b1});
  ExpectFails("a 0 that is not the last word", gone, zero_inside, 4);
  std::vector<std::uint64_t> bad_inside = Begin();  // an event holding 37 zero words
  Append(bad_inside, {Header(0x03, 0, 40), 7, 7, 7});
  bad_inside.resize(bad_inside.size() + 37, 0);
  Append(bad_inside, {kEmptyBits});
  // Zero words among a record's own words are its data: an event has many.
  ExpectWhole("zero words inside a record before the last word", gone, bad_inside);
  std::vector<std::uint64_t> sparse_event = Begin();
  Append(sparse_event, {Header(0x03, 0, 40), 7, 7, 7});
  sparse_event.resize(sparse_event.size() + 37, 0);
  ExpectWhole("an event of mostly zero words in an ended stream", StreamState::kEnded,
              WithEnd(sparse_event));
  std::vector<std::uint64_t> wrong_index = Begin();
  Append(wrong_index, {Header(0x07, 0, 2), 99, 5, 0b1});
  ExpectFails("a checkpoint with a wrong index before the last word", gone, wrong_index, 3);

  // A thread killed before its first word leaves the one word, 0.
  ExpectFails("a killed producer's only word, 0", gone, {0}, 3);
  ExpectFails("a killed producer's only word, 1", gone, {kEmptyBits}, 3);
  // A stream_begin cut anywhere cannot say what it covers.
  for (std::size_t words = 1; words <= 4; ++words) {
    std::vector<std::uint64_t> head = Begin();
    head.resize(words);
    ExpectFails("stream_begin cut after " + std::to_string(words) + " words", gone, head, 3);
  }
  std::vector<std::uint64_t> head_with_one = Begin();
  head_with_one.back() = kEmptyBits;
  ExpectFails("stream_begin whose coverage word is the prepared 1", gone, head_with_one, 3);
}

void TestRecordRules() {
  std::vector<std::uint64_t> good = Begin();
  Append(good, {0b1101});
  Append(good, {Header(0x02, 0, 1), 777});
  Append(good, {kRecordBit | kJsEntryBit | 55});
  Append(good, {Header(0x07, 0, 2), good.size(), 888});
  Append(good, {0b11});
  Append(good, {Header(0x08, 1, 1), good.size()});
  ExpectWhole("a well formed stream", StreamState::kEnded, good);

  std::vector<std::uint64_t> coverage_all = Begin(7);
  ExpectWhole("a stream that also covers outside inputs", StreamState::kEnded,
              WithEnd(coverage_all));
  std::vector<std::uint64_t> unknown = Begin();
  Append(unknown, {Header(0x1f, 3, 5), 1, 2, 3, 4, 5, 0b1});
  ExpectWhole("a kind this reader does not know is stepped over", StreamState::kEnded,
              WithEnd(unknown));

  ExpectFails("an empty stream", StreamState::kEnded, {}, 3);
  ExpectFails("a stream whose first word is a branch word", StreamState::kEnded, {0b101}, 3);
  std::vector<std::uint64_t> not_begin = {Header(0x02, 0, 1), 5};
  ExpectFails("a stream whose first record is time", StreamState::kEnded, not_begin, 3);
  std::vector<std::uint64_t> wrong_version = {Header(0x01, 2, 4), 1, 2, 3, 3};
  ExpectFails("a stream_begin of version 2 with the coverage of version 1", StreamState::kEnded,
              wrong_version, 3);
  wrong_version.front() = Header(0x01, 3, 4);
  ExpectFails("a stream_begin of version 3 with the coverage of version 1", StreamState::kEnded,
              WithEnd(wrong_version), 3);
  for (const std::uint64_t version : {0U, 4U}) {
    std::vector<std::uint64_t> unknown_version = Begin(4);
    unknown_version.front() = Header(0x01, version, 4);
    ExpectFails("a stream_begin of version " + std::to_string(version), StreamState::kEnded,
                WithEnd(unknown_version), 3);
  }
  std::vector<std::uint64_t> short_begin = {Header(0x01, 1, 2), 1, 2};
  ExpectFails("a stream_begin with two words", StreamState::kEnded, short_begin, 3);
  std::vector<std::uint64_t> three_word_begin = {Header(0x01, 1, 3), 1, 2, 3};
  ExpectFails("a stream_begin without its coverage word", StreamState::kEnded, three_word_begin, 4);
  std::vector<std::uint64_t> five_word_begin = {Header(0x01, 1, 5), 1, 2, 3, 3, 4};
  ExpectFails("a stream_begin of five words", StreamState::kEnded, five_word_begin, 4);
  // Coverage: JavaScript is bit 0 and Wasm bit 1, and a whole stream has both.
  ExpectFails("coverage of nothing", StreamState::kEnded, Begin(0), 3);
  ExpectFails("coverage of JavaScript only", StreamState::kEnded, Begin(1), 3);
  ExpectFails("coverage of Wasm only", StreamState::kEnded, Begin(2), 3);
  ExpectFails("coverage of outside inputs only", StreamState::kEnded, Begin(4), 3);

  std::vector<std::uint64_t> wrong_checkpoint = Begin();
  Append(wrong_checkpoint, {Header(0x07, 0, 2), 99, 1});
  ExpectFails("a checkpoint that names another index", StreamState::kEnded, wrong_checkpoint, 3);
  std::vector<std::uint64_t> wrong_end = Begin();
  Append(wrong_end, {Header(0x08, 1, 1), 99});
  ExpectFails("a stream_end that names another index", StreamState::kEnded, wrong_end, 3);

  std::vector<std::uint64_t> zero = Begin();
  Append(zero, {0b1, 0, 0b11});
  ExpectFails("a zero word", StreamState::kEnded, zero, 4);
  std::vector<std::uint64_t> wrong_count = Begin();
  Append(wrong_count, {Header(0x02, 0, 2), 1, 2});
  ExpectFails("a time record that names two words", StreamState::kEnded, wrong_count, 4);
  std::vector<std::uint64_t> wrong_event = Begin();
  Append(wrong_event, {Header(0x03, 0, 39)});
  wrong_event.resize(wrong_event.size() + 39, 7);
  ExpectFails("an event record of 39 words", StreamState::kEnded, wrong_event, 4);
  std::vector<std::uint64_t> empty_blob = Begin();
  Append(empty_blob, {Header(0x05, 0, 0)});
  ExpectFails("a blob_data of no bytes", StreamState::kEnded, empty_blob, 4);
  std::vector<std::uint64_t> blob_mismatch = Begin();
  Append(blob_mismatch, {Header(0x05, 9, 1), 1});
  ExpectFails("a blob_data of 9 bytes in one word", StreamState::kEnded, blob_mismatch, 4);

  std::vector<std::uint64_t> cut = Begin();
  Append(cut, {Header(0x03, 0, 40), 1, 2, 3});
  ExpectFails("an ended stream that ends inside a record", StreamState::kEnded, cut, 4);
  ExpectWhole("a producer_gone stream that ends inside a record", StreamState::kProducerGone, cut);
  TestInProgressWord(good);
  const Outcome gave_up = Judge("a gave_up stream", StreamState::kGaveUp, cut);
  Check(!gave_up.whole && !gave_up.condition[1] && gave_up.condition[2] && gave_up.condition[3] &&
            gave_up.condition[4],
        "a gave_up stream fails condition 1 only, even when it ends inside a record");
  for (const StreamState state :
       {StreamState::kWriting, StreamState::kDiskFull, StreamState::kLost}) {
    const Outcome outcome = Judge(StreamStateName(state), state, good);
    Check(!outcome.whole && !outcome.condition[1],
          std::string("a ") + StreamStateName(state) + " stream is never whole: condition 1");
  }
  // The same words, in a stream the producer ended or left, are whole.
  ExpectWhole("producer_gone with the same words", StreamState::kProducerGone, good);
}

// A light stream: stream_begin of version 2 or 3 that covers outside inputs
// alone.
std::vector<std::uint64_t> LightBegin(const std::uint64_t coverage = 4,
                                      const std::uint64_t version = 2) {
  std::vector<std::uint64_t> words = Begin(coverage);
  words.front() = Header(0x01, version, 4);
  return words;
}

std::string RunVerifier(const std::string& arguments, int& status);

// What a light stream says it did not keep, and the place of it.
void TestLightInputs() {
  const auto judge = [](const std::vector<std::uint64_t>& words) {
    const TempDirectory directory("verify-inputs");
    WriteRecording(directory.path(), true, {}, {{1, StreamState::kEnded, WithEnd(words)}});
    return VerifyRecording(directory.path());
  };
  const auto marks = [&](const std::vector<std::uint64_t>& records) {
    std::vector<std::uint64_t> words = LightBegin();
    Append(words, records);
    const VerifyReport report = judge(words);
    Check(report.streams.size() == 1 && report.streams[0].sound(), "the marked stream is sound");
    return report.streams[0].not_held;
  };
  const auto not_kept = [](const std::uint64_t reason) {
    return std::uint64_t{0x0d} << 56 | reason << 48 | 1;
  };
  constexpr std::uint64_t kDouble = std::uint64_t{0x05} << 56;
  // Raw words that only look like marks: a descriptor, a function's position,
  // an argument count, a double's bits and a clock reading.
  const std::uint64_t looks = not_kept(4);
  NotHeldMarks held =
      marks({Header(0x30, 1, 3), std::uint64_t{2} << 56, 0, looks, Header(0x32, 1, 5), kDouble,
             looks, 0, looks, 0, Header(0x39, 1, 1), looks});
  Check(held.empty(), "a raw word is not a mark");
  // The result of the call that starts at word 5.
  held = marks({Header(0x33, 1, 1), not_kept(4)});
  Check(held.size() == 1 &&
            held.begin()->first == std::pair{NotHeld::kAccessor, std::uint8_t{0x33}} &&
            held.begin()->second.count == 1 && held.begin()->second.first_word == 6,
        "a not kept cell is named with its reason, record and word");
  Check(marks({Header(0x30, 1, 2), std::uint64_t{10} << 56 | std::uint64_t{0x40} << 48, 0})
            .contains({NotHeld::kContentNotDescribed, 0x30}),
        "content the contract does not describe");
  held = marks({Header(0x30, 1, 2), std::uint64_t{4} << 56 | std::uint64_t{0x20} << 48, 0});
  Check(held.size() == 1 && held.contains({NotHeld::kOwnPropertiesNotKept, 0x30}),
        "own properties the stream does not have");
  Check(marks({Header(0x36, std::uint64_t{2} << 42 | 1, 3), 0, 8, 10})
            .contains({NotHeld::kNotWatched, 0x36}),
        "a range of a buffer that is not watched");
  Check(marks({Header(0x39, 7, 2), std::uint64_t{0x0c} << 56 | 1, 0})
            .contains({NotHeld::kSharedMemory, 0x39}),
        "memory shared with a second agent");
  // The data of an embedder's microtask callback: name, no target, the callback.
  constexpr std::uint64_t kShortName = std::uint64_t{0x11} << 56 | 'n';
  constexpr std::uint64_t kCallback = std::uint64_t{0x04} << 56 | 1;
  Check(marks({Header(0x3b, 14, 4), kShortName, 0, kCallback, not_kept(6)}).empty(),
        "what the embedder gave itself is nothing the page was given");
  for (const std::vector<std::uint64_t>& given : std::initializer_list<std::vector<std::uint64_t>>{
           {Header(0x3b, 14, 4), kShortName, 0, kCallback, not_kept(4)},
           {Header(0x3b, 14, 3), kShortName, 0, not_kept(6)},
           {Header(0x3b, 14, 4), kShortName, std::uint64_t{0x0c} << 56 | 1, kCallback, not_kept(6)},
           {Header(0x3b, 1, 4), kShortName, 0, kCallback, not_kept(6)}}) {
    held = marks(given);
    Check(held.size() == 1 && held.begin()->first.second == 0x3b,
          "every other value of a host_write that is not kept is a mark");
  }
  held = marks({Header(0x39, 11, 1), 3});
  Check(held.size() == 1 && held.begin()->second.count == 3, "dropped crossings are counted");
  // A record of 255 words goes on in a host_more, past a time record.
  std::vector<std::uint64_t> items = {Header(0x31, 1, 255), 0};
  items.resize(1 + 254, 0);
  items.push_back(kDouble);
  Append(items, {Header(0x02, 0, 1), 7, Header(0x3d, 0x31, 2), looks, not_kept(5)});
  held = marks(items);
  Check(held.size() == 1 && held.contains({NotHeld::kProxy, 0x31}),
        "a continued record is read on, and a double's bits across the pieces are not a cell");

  // Which records can stand between the two in a stream of steps: a function, a
  // realm, an instance and a grown memory, and none that decides control.
  for (const int kind : {0x10, 0x11, 0x14, 0x15, 0x21, 0x22, 0x28, 0x29, 0x2a, 0x2b}) {
    const bool ends = kind != 0x10 && kind != 0x15 && kind != 0x21 && kind != 0x29;
    std::vector<std::uint64_t> steps = Begin(7);
    Append(steps, {Header(0x31, 1, 255)});
    steps.resize(steps.size() + 255, 0);
    Append(steps, {Header(static_cast<std::uint8_t>(kind), 0, 0), Header(0x3d, 0x31, 1), 0});
    const std::string name = "kind " + std::to_string(kind) + " before a host_more";
    if (ends) {
      ExpectFails(name, StreamState::kEnded, WithEnd(steps), 4);
    } else {
      ExpectWhole(name, StreamState::kEnded, WithEnd(steps));
    }
  }

  std::vector<std::uint64_t> words = LightBegin();
  Append(words, {Header(0x33, 1, 1), not_kept(4)});
  const VerifyReport report = judge(words);
  Check(!report.inputs_only() && !report.complete(), "a light recording that lost an input");
  Check(ReportToJson(report).find("\"not_held\":[{\"what\":\"accessor\",\"record\":\"host_return\","
                                  "\"count\":1,\"first_word\":6}]") != std::string::npos,
        "the JSON report names what was not kept and where");
  const std::string text = FormatReport(report);
  Check(text.find("not held: 1 accessor in host_return, first at word 6") != std::string::npos &&
            text.find("result: NOT COMPLETE") != std::string::npos,
        "the text report names it and is not complete");
  // The same mark in a stream of steps decides nothing.
  std::vector<std::uint64_t> full = Begin(7);
  Append(full, {Header(0x33, 1, 1), not_kept(4)});
  const VerifyReport steps = judge(full);
  Check(steps.complete(), "a full stream is judged by its steps");
  // Its report still names the value that is not in the recording.
  const std::string said = FormatReport(steps);
  Check(said.find("whole, conditions 1 to 4 hold, NOT every input held\n"
                  "    not held: 1 accessor in host_return, first at word") != std::string::npos &&
            said.find("  1 of 1 streams are whole\n") != std::string::npos &&
            said.find("inputs not held in 1 of the streams with steps") != std::string::npos &&
            said.find("result: COMPLETE (conditions 1 to 4 hold;") != std::string::npos,
        "the text report of a whole stream names what it does not hold");

  for (const auto& [name, records] :
       std::initializer_list<std::pair<const char*, std::vector<std::uint64_t>>>{
           {"a host_more with no record before it", {Header(0x3d, 0x31, 1), 0}},
           {"a host_more after a record of one word",
            {Header(0x33, 1, 1), 0, Header(0x3d, 0x33, 1), 0}},
           {"a reason no cell has", {Header(0x33, 1, 1), not_kept(10)}}}) {
    std::vector<std::uint64_t> cut = LightBegin();
    Append(cut, records);
    ExpectFails(std::string("a light stream with ") + name, StreamState::kEnded, WithEnd(cut), 4);
  }
}

// A page's process that went away inside the page's own code is told apart from
// one that did between two tasks.
void TestProcessGoneInPageCode() {
  const auto judge = [](const StreamState state, const std::vector<std::uint64_t>& words) {
    const TempDirectory directory("verify-gone");
    WriteRecording(directory.path(), true, {}, {{1, state, words}});
    return VerifyRecording(directory.path());
  };
  const std::string said = "\"ended_in_page_code\":true";
  const std::string words = "its process went away while the page's code ran";
  for (const bool light : {false, true}) {
    const std::string kind = light ? "a light stream" : "a stream of steps";
    // The browser runs a script, whose call of the embedder has not come back.
    std::vector<std::uint64_t> inside = light ? LightBegin() : Begin(7);
    Append(inside, {Header(0x34, 1, 3), 0, 0, 0, Header(0x35, 0, 1), 0});
    Append(inside, {Header(0x34, 1, 3), 0, 0, 0, Header(0x32, 1, 3), 0, 0, 0});
    VerifyReport report = judge(StreamState::kProducerGone, inside);
    Check(report.streams[0].sound() && report.streams[0].ended_in_page_code,
          kind + " whose process went away in a call of the page's");
    Check(ReportToJson(report).find(said) != std::string::npos &&
              FormatReport(report).find(words) != std::string::npos,
          kind + ": both reports say so");
    Check(report.complete() != light && report.inputs_only() == light,
          kind + " is as whole as any other");
    std::vector<std::uint64_t> between = inside;
    Append(between, {Header(0x33, 1, 1), 0, Header(0x35, 0, 1), 0});
    report = judge(StreamState::kProducerGone, between);
    Check(!report.streams[0].ended_in_page_code &&
              ReportToJson(report).find(said) == std::string::npos &&
              FormatReport(report).find(words) == std::string::npos,
          kind + " whose process went away between two tasks");
    // The process of this one lives, or ended it itself.
    Check(!judge(StreamState::kGaveUp, inside).streams[0].ended_in_page_code &&
              !judge(StreamState::kEnded, WithEnd(inside)).streams[0].ended_in_page_code,
          kind + " whose process did not go away");
  }
}

void TestLightRecordings() {
  const auto judge = [](const std::vector<Spec>& specs) {
    const TempDirectory directory("verify-light");
    WriteRecording(directory.path(), true, {}, specs);
    return VerifyRecording(directory.path());
  };
  // A script, a call of the embedder with its place, and its return.
  std::vector<std::uint64_t> light = LightBegin();
  Append(light, {Header(0x17, 7, 5), 1, 9, 0, 0, 0});
  Append(light, {Header(0x3e, 1, 3), 7 | std::uint64_t{1} << 32, 0, 0});
  Append(light, {Header(0x32, 1, 3), 0, 0, 0, Header(0x33, 1, 1), 0});
  const std::vector<std::uint64_t> ended = WithEnd(light);
  VerifyReport report = judge({{1, StreamState::kEnded, ended}, {2, StreamState::kEnded, ended}});
  Check(report.inputs_only() && !report.complete(), "a light recording is inputs only");
  Check(report.light_streams() == 2 && report.whole_streams() == 0,
        "no light stream is counted as whole");
  Check(report.streams[0].sound() && !report.streams[0].whole(),
        "a light stream is sound and not whole");
  Check(ReportToJson(report).find("\"complete\":false,\"inputs_only\":true}") != std::string::npos,
        "the JSON report says inputs_only and not complete");
  Check(FormatReport(report).find("INPUTS ONLY, STEPS NOT RECORDED") != std::string::npos,
        "the text report says the steps are not recorded");
  // A full stream beside it does not make the recording complete.
  report = judge({{1, StreamState::kEnded, ended}, {2, StreamState::kEnded, WithEnd(Begin(7))}});
  Check(report.inputs_only() && !report.complete() && report.whole_streams() == 1,
        "one light stream among full ones");
  report = judge({{1, StreamState::kEnded, WithEnd(Begin(7))}});
  Check(!report.inputs_only() && report.complete(), "a full recording is not inputs only");
  report = judge({{1, StreamState::kEnded, ended}, {2, StreamState::kGaveUp, light}});
  Check(!report.inputs_only() && !report.complete(), "a light stream that gave up");
  std::vector<std::uint64_t> killed = light;
  Append(killed, {kEmptyBits});
  report = judge({{1, StreamState::kProducerGone, killed}});
  Check(report.inputs_only(), "a killed producer's light stream ends in a prepared 1");

  for (const std::uint64_t coverage : {0U, 1U, 2U, 3U, 5U, 6U, 7U, 12U}) {
    for (const std::uint64_t version : {2U, 3U}) {
      ExpectFails("a light stream of coverage " + std::to_string(coverage) + ", version " +
                      std::to_string(version),
                  StreamState::kEnded, WithEnd(LightBegin(coverage, version)), 3);
    }
  }
  // The page compiled a module, whose bytes the stream leaves out, and the
  // number of the page's call is no cell, whatever it looks like.
  const std::uint64_t kModule = std::uint64_t{10} << 56 | std::uint64_t{8} << 48;
  const std::uint64_t kInt = std::uint64_t{0x04} << 56;
  std::vector<std::uint64_t> named = LightBegin(4, 3);
  Append(named, {Header(0x39, 12, 1), std::uint64_t{0x0d} << 56 | std::uint64_t{4} << 48});
  Append(named, {Header(0x20, 1, 6), 1, 2, 3, 4, 8, 0});
  Append(named, {Header(0x30, 1, 5), kModule, 0, kInt | 1, kInt | 1, kInt | 1});
  Append(named, {Header(0x37, 0, 2), 0, std::uint64_t{0x0c} << 56 | std::uint64_t{10} << 48 | 1});
  report = judge({{1, StreamState::kEnded, WithEnd(named)}});
  Check(report.inputs_only() && report.streams[0].not_held.empty(),
        "a light stream of version 3 names a WebAssembly module");

  for (const auto& [name, step] :
       std::initializer_list<std::pair<const char*, std::vector<std::uint64_t>>>{
           {"a decision", {0b10}},
           {"an entry", {kRecordBit | kJsEntryBit | 9}},
           {"a task", {Header(0x09, 0, 1), 5}},
           {"a JavaScript function", {Header(0x10, 1, 1), 5}},
           {"js_uncovered", {Header(0x16, 1, 0)}},
           {"a Wasm module", {Header(0x20, 1, 1), 5}},
           {"a Wasm instance", {Header(0x21, 1, 1), 5}},
           {"a Wasm entry", {Header(0x22, 1, 1), 5}}}) {
    for (const std::uint64_t version : {2U, 3U}) {
      if (version == 3 && step.front() == Header(0x20, 1, 1)) {
        continue;
      }
      std::vector<std::uint64_t> words = LightBegin(4, version);
      Append(words, step);
      ExpectFails(
          std::string("a light stream with ") + name + ", version " + std::to_string(version),
          StreamState::kEnded, WithEnd(words), 4);
    }
    std::vector<std::uint64_t> full = Begin(7);
    Append(full, step);
    ExpectWhole(std::string("a full stream with ") + name, StreamState::kEnded, WithEnd(full));
  }

  TestLightInputs();
  TestProcessGoneInPageCode();

  const TempDirectory directory("verify-light-exit");
  WriteRecording(directory.path(), true, {}, {{1, StreamState::kEnded, ended}});
  int status = 0;
  const std::string output = RunVerifier(directory.path(), status);
  Check(status == 3,
        "the verifier's exit status for a light recording is 3, not " + std::to_string(status));
  Check(output.find("result: INPUTS ONLY") != std::string::npos, "and its result says so");
}

void TestSessionRules() {
  {
    const TempDirectory directory("verify-open");
    std::vector<std::uint64_t> words = Begin();
    WriteRecording(directory.path(), false, {}, {{1, StreamState::kEnded, words}});
    const VerifyReport report = VerifyRecording(directory.path());
    Check(!report.complete() && report.streams.size() == 1 && !report.streams[0].condition[1],
          "a manifest that is not closed fails condition 1 for every stream");
  }
  {
    const TempDirectory directory("verify-reasons");
    WriteRecording(directory.path(), true, {"a ring was refused"},
                   {{1, StreamState::kEnded, WithEnd(Begin())}});
    const VerifyReport report = VerifyRecording(directory.path());
    Check(report.streams[0].whole() && !report.complete(),
          "a recording whose manifest lists a reason is not complete though its stream is whole");
    Check(FormatReport(report).find("a ring was refused") != std::string::npos,
          "and the report says why");
  }
  {
    const TempDirectory directory("verify-unlisted");
    WriteRecording(directory.path(), true, {},
                   {{1, StreamState::kEnded, Begin()}, {2, StreamState::kEnded, Begin()}});
    // The manifest forgets stream 2.
    Manifest manifest = ReadManifestFile(directory.path());
    manifest.streams.pop_back();
    WriteFile(ManifestPath(directory.path()), ManifestToJson(manifest));
    const VerifyReport report = VerifyRecording(directory.path());
    Check(!report.complete() && report.unlisted_streams.size() == 1 &&
              report.unlisted_streams[0] == "2",
          "a stream folder the manifest does not list makes the recording incomplete");
  }
  {
    const TempDirectory directory("verify-none");
    VerifyReport report = VerifyRecording(directory.path());
    Check(!report.manifest_readable && !report.complete(),
          "a folder with no manifest is not complete");
    WriteFile(ManifestPath(directory.path()), "this is not a manifest");
    report = VerifyRecording(directory.path());
    Check(!report.manifest_readable && !report.complete() &&
              FormatReport(report).find("nothing can be said") != std::string::npos,
          "a garbage manifest is refused and the report says so");
    WriteFile(ManifestPath(directory.path()), "{\"schema\":\"reb-recording-manifest-v1\"}");
    report = VerifyRecording(directory.path());
    Check(!report.manifest_readable, "a manifest without its keys is refused");
  }
}

// What a review of the verdict found: it said COMPLETE where it should not.
void TestWhatIsNotComplete() {
  {
    const TempDirectory directory("verify-empty");
    WriteRecording(directory.path(), true, {}, {});
    const VerifyReport report = VerifyRecording(directory.path());
    Check(report.manifest_readable && report.closed && report.incomplete.empty() &&
              report.streams.empty() && report.unlisted_streams.empty(),
          "a closed manifest of no stream has nothing wrong in it");
    Check(!report.complete(), "a recording that holds no stream is not complete");
    Check(FormatReport(report).find("holds no stream") != std::string::npos,
          "and the report says why");
    Check(ReportToJson(report).find("\"complete\":false") != std::string::npos, "the JSON agrees");
  }
  // An ended stream ends with its stream_end, whole, as its last record.
  ExpectWhole("an ended stream with its stream_end", StreamState::kEnded, WithEnd(Begin()));
  ExpectFails("an ended stream without a stream_end", StreamState::kEnded, Begin(), 3);
  {
    // Words the producer discarded were never given to the recorder, so nothing
    // else about the stream can make up for them: not an ended stream, not a
    // producer that went away, not a stream with a whole stream_end.
    for (const StreamState state : {StreamState::kEnded, StreamState::kProducerGone}) {
      const std::string kind = state == StreamState::kEnded ? "an ended" : "a producer_gone";
      const TempDirectory directory("verify-discarded");
      WriteRecording(directory.path(), true, {}, {{1, state, WithEnd(Begin()), 0}});
      Check(VerifyRecording(directory.path()).complete(), kind + " stream that discarded nothing");
      const TempDirectory lossy("verify-discarded-some");
      WriteRecording(lossy.path(), true, {}, {{1, state, WithEnd(Begin()), 7}});
      const VerifyReport report = VerifyRecording(lossy.path());
      Check(report.manifest_readable && !report.complete() && !report.streams[0].condition[1] &&
                !report.streams[0].whole(),
            kind + " stream with 7 discarded words is not whole (condition 1)");
      Check(FormatReport(report).find("7 words") != std::string::npos,
            "and the report says how many words the producer discarded");
    }
  }
  std::vector<std::uint64_t> after_end = WithEnd(Begin());
  Append(after_end, {0b11});
  ExpectFails("an ended stream with a word after its stream_end", StreamState::kEnded, after_end,
              3);
  std::vector<std::uint64_t> cut_end = Begin();
  Append(cut_end, {Header(0x08, 1, 1)});
  ExpectFails("an ended stream whose stream_end is cut short", StreamState::kEnded, cut_end, 4);
  std::vector<std::uint64_t> early_end = WithEnd(Begin());
  Append(early_end, {Header(0x02, 0, 1), 5});
  ExpectFails("an ended stream that goes on after a stream_end", StreamState::kEnded, early_end, 3);
  {
    const TempDirectory directory("verify-duplicate");
    WriteRecording(
        directory.path(), true, {},
        {{1, StreamState::kEnded, WithEnd(Begin())}, {1, StreamState::kEnded, WithEnd(Begin())}});
    const VerifyReport report = VerifyRecording(directory.path());
    Check(!report.manifest_readable && !report.complete() &&
              report.manifest_error.find("more than once") != std::string::npos,
          "a manifest that lists a stream twice is refused, not counted twice");
  }
  {
    // Names that are no stream folder and no chunk file are not the recording's.
    const TempDirectory directory("verify-strays");
    WriteRecording(directory.path(), true, {}, {{1, StreamState::kEnded, WithEnd(Begin())}});
    WriteFile(directory.path() + "/streams/.DS_Store", "x");
    WriteFile(directory.path() + "/streams/1/.DS_Store", "x");
    WriteFile(directory.path() + "/streams/1/._0.rebr", "x");
    WriteFile(directory.path() + "/streams/1/notes.txt", "x");
    VerifyReport report = VerifyRecording(directory.path());
    Check(report.complete() && report.unlisted_streams.empty(),
          "stray files that look like neither a stream nor a chunk do not spoil a recording");
    // What looks like one is never ignored.
    std::filesystem::create_directories(directory.path() + "/streams/7");
    report = VerifyRecording(directory.path());
    Check(!report.complete() && report.unlisted_streams.size() == 1 &&
              report.unlisted_streams[0] == "7",
          "a stream folder the manifest lacks is still found among the strays");
    std::filesystem::remove(directory.path() + "/streams/7");
    WriteFile(directory.path() + "/streams/1/1.rebr", "x");
    report = VerifyRecording(directory.path());
    Check(!report.complete() && !report.streams[0].condition[2],
          "a chunk file the manifest lacks is still found among the strays");
    std::filesystem::remove(directory.path() + "/streams/1/1.rebr");
    WriteFile(directory.path() + "/streams/1/00.rebr", "x");
    report = VerifyRecording(directory.path());
    Check(!report.complete() && !report.streams[0].condition[2],
          "a name of digits and .rebr that is not a listed chunk is found too");
  }
  {
    // Every chunk but the last is full. One that is not shifts every word after
    // it from where the chunk numbers say it is.
    const TempDirectory directory("verify-short");
    const std::vector<std::uint64_t> words = WithEnd(Begin());
    std::filesystem::create_directories(StreamDirectoryPath(directory.path(), 1));
    Manifest manifest;
    manifest.session_id = 4242;
    manifest.closed = true;
    StreamRecord record;
    record.stream = 1;
    record.process_id = 100;
    record.thread_id = 1;
    record.thread_kind = kThreadMain;
    record.state = StreamState::kEnded;
    record.words = words.size();
    const std::vector<std::uint64_t> head(words.begin(), words.begin() + 3);
    const std::vector<std::uint64_t> tail(words.begin() + 3, words.end());
    record.chunks.push_back(WriteChunkFile(directory.path(), 1, 0, 0, head));
    record.chunks.push_back(WriteChunkFile(directory.path(), 1, 1, head.size(), tail));
    manifest.streams.push_back(record);
    WriteFile(ManifestPath(directory.path()), ManifestToJson(manifest));
    const VerifyReport report = VerifyRecording(directory.path());
    Check(!report.complete() && !report.streams[0].condition[2],
          "a chunk that is not the last and not full is a break of condition 2");
  }
}

// What the browser says about its own dealings with the recorder is a second
// path to "did every page process get its rings": a recorder that was never
// reached cannot say, and a recording whose browser says it was not reached is
// not complete, whatever the recorder's files look like.
void TestBrowserStatus() {
  const TempDirectory directory("verify-browser");
  WriteRecording(directory.path(), true, {}, {{1, StreamState::kEnded, WithEnd(Begin())}});
  const std::string status_path = directory.path() + "/browser-status.json";
  Check(VerifyRecording(directory.path()).complete(),
        "a whole recording, asked nothing of the browser");
  Check(VerifyRecording(directory.path(), status_path).complete(),
        "a status file that does not exist says the browser reported nothing wrong");
  BrowserStatus status;
  WriteFile(status_path, BrowserStatusToJson(status));
  Check(VerifyRecording(directory.path(), status_path).complete(),
        "a status file that counts nothing wrong changes nothing");
  struct Case {
    const char* name;
    BrowserStatus status;
    const char* said;
  };
  BrowserStatus announce;
  announce.announces_failed = 2;
  BrowserStatus grant;
  grant.grants_failed = 3;
  BrowserStatus shortfall;
  shortfall.grants_short = 1;
  for (const Case& failure : {Case{"an announce that failed", announce, "2 page process"},
                              Case{"a grant nobody answered", grant, "3 request"},
                              Case{"a grant that was short", shortfall, "1 time"}}) {
    WriteFile(status_path, BrowserStatusToJson(failure.status));
    const VerifyReport report = VerifyRecording(directory.path(), status_path);
    Check(!report.complete() && report.manifest_readable && report.closed &&
              report.streams[0].whole(),
          std::string(failure.name) +
              " makes the recording not complete, though its files are whole");
    Check(FormatReport(report).find(failure.said) != std::string::npos,
          std::string(failure.name) + " is said in the report");
    Check(ReportToJson(report).find("\"complete\":false") != std::string::npos,
          std::string(failure.name) + " is in the JSON's verdict");
  }
  for (const char* damaged : {"", "{", "[]", "{\"schema\": \"other\"}",
                              "{\"schema\": \"reb-recording-browser-status-v1\"}"}) {
    WriteFile(status_path, damaged);
    const VerifyReport report = VerifyRecording(directory.path(), status_path);
    Check(!report.complete() && FormatReport(report).find("damaged") != std::string::npos,
          std::string("a damaged status file (") + damaged + ") is not taken for a good one");
  }
  // Even a recording whose manifest cannot be read says what the browser said.
  std::filesystem::remove(ManifestPath(directory.path()));
  BrowserStatus lost;
  lost.grants_failed = 1;
  WriteFile(status_path, BrowserStatusToJson(lost));
  const VerifyReport nothing = VerifyRecording(directory.path(), status_path);
  Check(!nothing.complete() && FormatReport(nothing).find("1 request") != std::string::npos,
        "a recording with no manifest still reports the browser's account");
  // The manifest lists processes, and one that is listed twice is refused.
  Manifest manifest;
  manifest.session_id = 4242;
  manifest.closed = true;
  manifest.processes = {{5, 500, 3}, {6, 0, 0}};
  Manifest again;
  std::string error;
  Check(ParseManifest(ManifestToJson(manifest), again, error) && again.processes.size() == 2 &&
            again.processes[1].owner == 6 && again.processes[0].rings == 3,
        "the processes of a manifest survive a round trip: " + error);
  manifest.processes.push_back({5, 501, 1});
  Check(!ParseManifest(ManifestToJson(manifest), again, error) &&
            error.find("more than once") != std::string::npos,
        "a process listed twice is refused");
  Check(ParseManifest("{\"schema\": \"reb-recording-manifest-v1\", \"session_id\": \"1\", "
                      "\"closed\": true, \"incomplete\": [], \"streams\": []}",
                      again, error) &&
            again.processes.empty(),
        "a manifest of a recorder that listed no processes is still read");
}

// -- A recording the real recorder made -----------------------------------------

struct Baseline {
  std::string recording;
  std::uint64_t big = 0;
  std::uint64_t small = 0;
};

std::uint64_t ProduceInto(const GrantedRing& granted,
                          const std::uint64_t seed,
                          const std::uint64_t words) {
  MappedRing ring;
  Check(ring.Map(granted.descriptor), "the producer maps its ring");
  Check(RingProducer::TryClaim(ring.view, static_cast<std::uint32_t>(getpid()), 1, kThreadMain),
        "the producer claims its ring");
  RingProducer producer;
  producer.Start(ring.view, WaitPolicy{});
  ModelRecorder<RingProducer> model(producer);
  model.Begin();
  Rng rng(seed);
  std::uint64_t index = 0;
  while (model.position() < words) {
    ApplyItem(model, rng, index++);
  }
  const std::uint64_t end_words[] = {0};
  model.AppendRecord(0x08, 1, end_words, 1);
  model.End();
  producer.SetDiscarded(model.discarded());
  producer.MarkEnded();
  return model.position();
}

Baseline MakeBaseline(const std::string& directory) {
  Baseline baseline;
  baseline.recording = directory + "/recording";
  RecorderOptions options;
  options.directory = baseline.recording;
  options.session_id = 4242;
  options.main_ring_words = 1 << 16;
  options.worker_ring_words = 1 << 12;
  options.disk_reserve_bytes = std::uint64_t{64} << 20;
  Recorder recorder(options);
  std::string error;
  Check(recorder.Start(error), "the recorder starts: " + error);
  std::vector<GrantedRing> granted;
  Check(recorder.Grant(1, 1, 1, granted) == RecorderStatus::kOk && granted.size() == 2,
        "two rings are granted");
  baseline.big = granted[0].stream_number;
  baseline.small = granted[1].stream_number;
  // 4.3 million words: two full chunks and part of a third.
  std::thread big([&] { ProduceInto(granted[0], 1, 4'300'000); });
  std::thread small([&] { ProduceInto(granted[1], 2, 5'000); });
  big.join();
  small.join();
  close(granted[0].descriptor);
  close(granted[1].descriptor);
  const RecorderResult result = recorder.Finish();
  Check(result.closed && result.streams == 2, "the baseline recorder closes with two streams");
  return baseline;
}

struct Damage {
  std::string name;
  int condition;  // the condition of the big stream that must fail; 0: the manifest itself
  std::function<void()> apply;
  std::function<void()> undo;
};

// Runs the verifier program; its output and exit status.
std::string RunVerifier(const std::string& arguments, int& status) {
  const std::string command = SiblingBinary("reb-recording-verify") + " " + arguments + " 2>&1";
  FILE* pipe = popen(command.c_str(), "r");
  std::string output;
  if (pipe == nullptr) {
    status = -1;
    return output;
  }
  char buffer[4096];
  while (const std::size_t got = fread(buffer, 1, sizeof(buffer), pipe)) {
    output.append(buffer, got);
  }
  const int raw = pclose(pipe);
  status = WIFEXITED(raw) ? WEXITSTATUS(raw) : -2;
  return output;
}

void TestDamageMatrix() {
  const TempDirectory directory("verify-matrix");
  const Baseline baseline = MakeBaseline(directory.path());
  const std::string recording = baseline.recording;
  VerifyReport report = VerifyRecording(recording);
  Check(report.complete() && report.streams.size() == 2,
        "the recorder's own recording is whole" + FormatReport(report));
  const StreamVerdict* big = nullptr;
  for (const StreamVerdict& verdict : report.streams) {
    if (verdict.stream == baseline.big) {
      big = &verdict;
    }
  }
  Check(big != nullptr && big->words > 2 * kChunkWords + 1000, "the big stream has three chunks");
  // Kept by value: `report` is replaced after each damage.
  const std::uint64_t big_words = big != nullptr ? big->words : 0;
  const std::string chunk0 = ChunkPath(recording, baseline.big, 0);
  const std::string chunk1 = ChunkPath(recording, baseline.big, 1);
  const std::string chunk2 = ChunkPath(recording, baseline.big, 2);
  const std::string manifest_path = ManifestPath(recording);
  const std::string manifest = ReadFile(manifest_path);
  const std::string saved_chunk1_path = recording + "/chunk1.saved";

  auto flip = [](const std::string& path, const off_t offset) {
    const int descriptor = open(path.c_str(), O_RDWR);
    std::uint8_t byte = 0;
    if (pread(descriptor, &byte, 1, offset) != 1) {
      std::cerr << "cannot read " << path << '\n';
    }
    byte ^= 0x10;
    if (pwrite(descriptor, &byte, 1, offset) != 1) {
      std::cerr << "cannot write " << path << '\n';
    }
    close(descriptor);
  };
  auto truncate_by = [](const std::string& path, const off_t bytes) {
    struct stat info {};
    if (stat(path.c_str(), &info) != 0 || truncate(path.c_str(), info.st_size - bytes) != 0) {
      std::cerr << "cannot truncate " << path << '\n';
    }
  };
  auto copy_to = [](const std::string& from, const std::string& to) {
    std::error_code ignored;
    std::filesystem::copy_file(from, to, std::filesystem::copy_options::overwrite_existing,
                               ignored);
  };
  auto restore_file = [&](const std::string& path, const std::string& saved) {
    std::error_code ignored;
    std::filesystem::copy_file(saved, path, std::filesystem::copy_options::overwrite_existing,
                               ignored);
  };
  const std::string manifest_digest0 = [&] {
    const std::size_t at = manifest.find("\"sha256\": \"");
    return manifest.substr(at + 11, 8);
  }();

  const std::vector<Damage> damages = {
      {"a bit flipped in the middle of a chunk", 2, [&] { flip(chunk1, 64 + 8 * 100000 + 3); },
       [&] { flip(chunk1, 64 + 8 * 100000 + 3); }},
      {"a bit flipped in the last word of the last chunk", 2,
       [&] {
         struct stat info {};
         stat(chunk2.c_str(), &info);
         flip(chunk2, info.st_size - 1);
       },
       [&] {
         struct stat info {};
         stat(chunk2.c_str(), &info);
         flip(chunk2, info.st_size - 1);
       }},
      {"a chunk cut by one word", 2,
       [&] {
         copy_to(chunk1, saved_chunk1_path);
         truncate_by(chunk1, 8);
       },
       [&] { restore_file(chunk1, saved_chunk1_path); }},
      {"a chunk cut inside a word", 2,
       [&] {
         copy_to(chunk1, saved_chunk1_path);
         truncate_by(chunk1, 3);
       },
       [&] { restore_file(chunk1, saved_chunk1_path); }},
      {"a chunk with a word more", 2,
       [&] {
         copy_to(chunk0, saved_chunk1_path);
         std::ofstream(chunk0, std::ios::binary | std::ios::app).write("12345678", 8);
       },
       [&] { restore_file(chunk0, saved_chunk1_path); }},
      {"the last chunk missing", 2,
       [&] {
         copy_to(chunk2, saved_chunk1_path);
         std::filesystem::remove(chunk2);
       },
       [&] { restore_file(chunk2, saved_chunk1_path); }},
      {"a middle chunk missing", 2,
       [&] {
         copy_to(chunk1, saved_chunk1_path);
         std::filesystem::remove(chunk1);
       },
       [&] { restore_file(chunk1, saved_chunk1_path); }},
      {"two chunks swapped", 2,
       [&] {
         std::filesystem::rename(chunk0, recording + "/swap.tmp");
         std::filesystem::rename(chunk1, chunk0);
         std::filesystem::rename(recording + "/swap.tmp", chunk1);
       },
       [&] {
         std::filesystem::rename(chunk0, recording + "/swap.tmp");
         std::filesystem::rename(chunk1, chunk0);
         std::filesystem::rename(recording + "/swap.tmp", chunk1);
       }},
      {"a chunk whose magic is damaged", 2, [&] { flip(chunk0, 2); }, [&] { flip(chunk0, 2); }},
      {"a chunk that names another stream", 2, [&] { flip(chunk1, 16); },
       [&] { flip(chunk1, 16); }},
      {"a chunk that names another chunk number", 2, [&] { flip(chunk1, 24); },
       [&] { flip(chunk1, 24); }},
      {"a chunk that starts at another word", 2, [&] { flip(chunk1, 32); },
       [&] { flip(chunk1, 32); }},
      {"a chunk header with another word count", 2, [&] { flip(chunk0, 40); },
       [&] { flip(chunk0, 40); }},
      {"a chunk header with a wrong version", 2, [&] { flip(chunk0, 8); },
       [&] { flip(chunk0, 8); }},
      {"a chunk file nobody listed", 2,
       [&] { copy_to(chunk0, recording + "/streams/" + std::to_string(baseline.big) + "/3.rebr"); },
       [&] {
         std::filesystem::remove(recording + "/streams/" + std::to_string(baseline.big) +
                                 "/3.rebr");
       }},
      {"a digest in the manifest that is wrong", 2,
       [&] {
         WriteFile(manifest_path, Replace(manifest, "\"sha256\": \"" + manifest_digest0,
                                          "\"sha256\": \"00000000"));
       },
       [&] { WriteFile(manifest_path, manifest); }},
      {"a word count in the manifest that is one too many", 2,
       [&] {
         const std::string words = std::to_string(big_words);
         WriteFile(manifest_path, Replace(manifest, "\"words\": " + words + ",",
                                          "\"words\": " + std::to_string(big_words + 1) + ","));
       },
       [&] { WriteFile(manifest_path, manifest); }},
      {"a manifest that says closed is false", 1,
       [&] {
         WriteFile(manifest_path, Replace(manifest, "\"closed\": true", "\"closed\": false"));
       },
       [&] { WriteFile(manifest_path, manifest); }},
      {"a stream the manifest calls writing", 1,
       [&] {
         WriteFile(manifest_path,
                   Replace(manifest, "\"state\": \"ended\"", "\"state\": \"writing\""));
       },
       [&] { WriteFile(manifest_path, manifest); }},
      {"a stream the manifest calls gave_up", 1,
       [&] {
         WriteFile(manifest_path,
                   Replace(manifest, "\"state\": \"ended\"", "\"state\": \"gave_up\""));
       },
       [&] { WriteFile(manifest_path, manifest); }},
      {"a stream the manifest calls disk_full", 1,
       [&] {
         WriteFile(manifest_path,
                   Replace(manifest, "\"state\": \"ended\"", "\"state\": \"disk_full\""));
       },
       [&] { WriteFile(manifest_path, manifest); }},
      {"a stream the manifest calls lost", 1,
       [&] {
         WriteFile(manifest_path, Replace(manifest, "\"state\": \"ended\"", "\"state\": \"lost\""));
       },
       [&] { WriteFile(manifest_path, manifest); }},
      {"a manifest that is gone", 0, [&] { std::filesystem::remove(manifest_path); },
       [&] { WriteFile(manifest_path, manifest); }},
      {"a manifest of garbage", 0,
       [&] { WriteFile(manifest_path, manifest.substr(0, manifest.size() / 2)); },
       [&] { WriteFile(manifest_path, manifest); }},
  };

  for (const Damage& damage : damages) {
    damage.apply();
    report = VerifyRecording(recording);
    if (damage.condition == 0) {
      Check(!report.manifest_readable && !report.complete(),
            damage.name + ": the manifest is refused");
    } else {
      const StreamVerdict* hurt = nullptr;
      for (const StreamVerdict& verdict : report.streams) {
        if (verdict.stream == baseline.big) {
          hurt = &verdict;
        }
      }
      // A manifest that is not closed fails every stream; damage to one stream's
      // files fails that stream only.
      Check(hurt != nullptr && !hurt->whole() && !hurt->condition[damage.condition] &&
                !report.complete(),
            damage.name + ": condition " + std::to_string(damage.condition) +
                " fails, never whole" + FormatReport(report));
      if (damage.condition == 2) {
        for (const StreamVerdict& verdict : report.streams) {
          if (verdict.stream == baseline.small) {
            Check(verdict.whole(), damage.name + ": the other stream is still whole");
          }
        }
      }
    }
    int status = 0;
    const std::string output = RunVerifier("'" + recording + "'", status);
    Check(status == 1 && output.find("NOT COMPLETE") != std::string::npos,
          damage.name + ": the program exits 1 and says NOT COMPLETE");
    damage.undo();
    report = VerifyRecording(recording);
    Check(report.complete(),
          damage.name + ": undone, the recording is whole again" + FormatReport(report));
  }
  std::filesystem::remove(saved_chunk1_path);

  int status = 0;
  std::string output = RunVerifier("'" + recording + "'", status);
  Check(status == 0 && output.find("condition 5") != std::string::npos &&
            output.find("result: COMPLETE (conditions 1 to 4 hold; condition 5, the decoder, was "
                        "not run)") != std::string::npos,
        "the program exits 0 on a whole recording and its verdict says what was checked");
  output = RunVerifier("--json '" + recording + "'", status);
  Check(status == 0 && output.find("\"complete\":true") != std::string::npos &&
            output.find("\"condition_5_checked\":false") != std::string::npos,
        "--json gives the same verdict as data");
  flip(chunk1, 64 + 800);
  output = RunVerifier("--json '" + recording + "'", status);
  Check(status == 1 && output.find("\"complete\":false") != std::string::npos &&
            output.find("\"conditions\":[true,false") != std::string::npos,
        "--json names the condition that failed");
  flip(chunk1, 64 + 800);
  output = RunVerifier("'" + directory.path() + "/missing'", status);
  Check(status == 1 && output.find("cannot open") != std::string::npos,
        "a missing folder is reported");
  output = RunVerifier("", status);
  Check(status == 2, "no folder is a usage error");
  output = RunVerifier("--nonsense x", status);
  Check(status == 2, "an unknown option is a usage error");
}

}  // namespace

int main(const int, char* argv[]) {
  char resolved[4096];
  self_path = realpath(argv[0], resolved) != nullptr ? resolved : argv[0];
  const std::uint64_t started = NowMs();
  TestRecordRules();
  TestLightRecordings();
  TestSessionRules();
  TestWhatIsNotComplete();
  TestBrowserStatus();
  TestDamageMatrix();
  std::cout << "verifier checks took " << (NowMs() - started) << " ms\n";
  if (failures != 0) {
    std::cerr << failures << " recording verifier checks failed\n";
    return 1;
  }
  std::cout << "recording verifier checks passed\n";
  return 0;
}
