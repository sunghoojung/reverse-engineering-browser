// Refused compiles: every refusal V8 makes is a record, the creator is part of
// what tells two apart, and a long refused string is hashed in chunks and
// copied at most once. The real sink with capturing emitters, read back through
// the core wire validator.
#pragma once

#include "brave/components/reverse_engineering_browser/common/native_script_source.h"
#include "compiled_script_tests.h"

namespace {

// A text that stays "in V8": the sink reads it a chunk at a time, and the test
// counts what it read.
class CountingText final : public reb::NativeLazyScriptSource {
 public:
  explicit CountingText(std::u16string text) : text_(std::move(text)) {}
  std::uint32_t Units() noexcept override { return static_cast<std::uint32_t>(text_.size()); }
  void Read(std::uint32_t offset, std::span<char16_t> out) noexcept override {
    ++reads;
    units_read += out.size();
    assert(offset + out.size() <= text_.size());
    std::copy_n(text_.begin() + offset, out.size(), out.begin());
  }
  std::uint64_t reads = 0;
  std::uint64_t units_read = 0;
  std::u16string text_;
};

NativeCompiledScript RefusedEvalOf(reb::NativeLazyScriptSource& text,
                                   std::uint32_t creator,
                                   std::uint32_t position) {
  static std::deque<std::string> attribute_storage;
  reb::NativeV8ScriptReport report;
  report.kind = static_cast<std::uint8_t>(NativeCompiledScriptKind::kEval);
  report.outcome = static_cast<std::uint8_t>(reb::NativeCompiledScriptOutcome::kBlocked);
  report.creator_script_id = static_cast<std::int32_t>(creator);
  report.creator_position = static_cast<std::int32_t>(position);
  report.source = &text;
  NativeCompiledScript script;
  reb::NativeFillCompiledScript(script, report, TestCompileFacts(),
                                reb::NativeCompiledScriptOriginInfo{},
                                attribute_storage.emplace_back());
  return script;
}

// The UTF-8 a text is stored as, written the plain way: one unit at a time,
// with each lone surrogate as its own three-byte sequence.
struct ReferenceText final {
  std::vector<std::uint8_t> bytes;
  std::uint32_t lone = 0;
  std::uint32_t first = 0;
};
ReferenceText ReferenceUtf8(const std::u16string& text) {
  ReferenceText out;
  const auto three = [&](char16_t unit) {
    out.bytes.push_back(static_cast<std::uint8_t>(0xE0 | (unit >> 12)));
    out.bytes.push_back(static_cast<std::uint8_t>(0x80 | ((unit >> 6) & 0x3F)));
    out.bytes.push_back(static_cast<std::uint8_t>(0x80 | (unit & 0x3F)));
  };
  for (std::size_t i = 0; i < text.size(); ++i) {
    const char16_t unit = text[i];
    const bool high = unit >= 0xD800 && unit <= 0xDBFF;
    const bool low = unit >= 0xDC00 && unit <= 0xDFFF;
    if (high && i + 1 < text.size() && text[i + 1] >= 0xDC00 && text[i + 1] <= 0xDFFF) {
      const std::uint32_t point = 0x10000U + ((unit - 0xD800U) << 10U) + (text[i + 1] - 0xDC00U);
      out.bytes.push_back(static_cast<std::uint8_t>(0xF0 | (point >> 18)));
      out.bytes.push_back(static_cast<std::uint8_t>(0x80 | ((point >> 12) & 0x3F)));
      out.bytes.push_back(static_cast<std::uint8_t>(0x80 | ((point >> 6) & 0x3F)));
      out.bytes.push_back(static_cast<std::uint8_t>(0x80 | (point & 0x3F)));
      ++i;
    } else if (high || low) {
      if (out.lone++ == 0)
        out.first = static_cast<std::uint32_t>(i);
      three(unit);
    } else if (unit < 0x80) {
      out.bytes.push_back(static_cast<std::uint8_t>(unit));
    } else if (unit < 0x800) {
      out.bytes.push_back(static_cast<std::uint8_t>(0xC0 | (unit >> 6)));
      out.bytes.push_back(static_cast<std::uint8_t>(0x80 | (unit & 0x3F)));
    } else {
      three(unit);
    }
  }
  return out;
}
bool DigestIs(const std::vector<std::uint8_t>& bytes, const auto& recorded) {
  const auto expected = crypto::hash::Sha256(bytes);
  for (std::size_t i = 0; i < expected.size(); ++i)
    if (expected[i] != static_cast<std::uint8_t>(recorded[i]))
      return false;
  return true;
}
}  // namespace

// V8 refused the same text again, so it is a record again. The text goes out
// once; the repeats say they duplicate what was sent. The old rule turned the
// second and every later refusal into nothing at all.
void RefusedCompileEveryRepeatIsARecord() {
  ConfigureCompiledScripts(true);
  const auto source = ScriptBytes(20);
  auto refused = CompiledScript(NativeCompiledScriptKind::kEval, 0, source);
  refused.outcome = NativeCompiledScriptOutcome::kBlocked;
  refused.creator_script_id = 4;
  refused.creator_position = 120;
  for (int i = 0; i < 5; ++i)
    sink.RecordCompiledScript(refused);
  assert(compiled_events.size() == 5);
  for (std::size_t i = 0; i < compiled_events.size(); ++i) {
    reb::CompiledScriptPayload payload;
    assert(reb::DecodeCompiledScriptPayload(compiled_events[i].inline_payload, payload));
    assert(payload.outcome == 2 && payload.script_id == 0 && payload.creator_script_id == 4);
    assert(payload.retention == Value(i == 0 ? Retention::kQueued : Retention::kDuplicate));
    assert(i == 0 || compiled_events[i].header.sequence_number >
                         compiled_events[i - 1].header.sequence_number);
  }
  assert(compiled_sources.size() == 1 && compiled_sources[0].bytes == source);
}

// Two scripts that call the same refused eval are two records, each with its
// own creator, and so is one script at two positions.
void RefusedCompileCreatorIsInTheIdentity() {
  ConfigureCompiledScripts(true);
  const auto source = ScriptBytes(21);
  auto refused = CompiledScript(NativeCompiledScriptKind::kEval, 0, source);
  refused.outcome = NativeCompiledScriptOutcome::kBlocked;
  refused.creator_script_id = 4;
  refused.creator_position = 10;
  sink.RecordCompiledScript(refused);
  refused.creator_script_id = 7;
  sink.RecordCompiledScript(refused);
  refused.creator_position = 11;
  sink.RecordCompiledScript(refused);
  assert(compiled_events.size() == 3);
  const std::uint32_t creators[] = {4, 7, 7};
  const std::uint32_t positions[] = {10, 10, 11};
  for (std::size_t i = 0; i < 3; ++i) {
    reb::CompiledScriptPayload payload;
    assert(reb::DecodeCompiledScriptPayload(compiled_events[i].inline_payload, payload));
    assert(payload.creator_script_id == creators[i] && payload.creator_position == positions[i]);
  }
  // The creator's record names the text, not the creator: one copy goes out.
  assert(compiled_sources.size() == 1);
}

// A complete recording sends the text of every refusal until the browser says
// it stored it, as it does for every compile, so no copy depends on an earlier
// one that may yet be refused.
void RefusedCompileCompleteRecordingSendsEveryText() {
  ConfigureCompiledScripts(true, true);
  // The browser has not said it stored the text, so each repeat sends it again.
  answer_compiled_sources_stored = false;
  const auto source = ScriptBytes(22);
  auto refused = CompiledScript(NativeCompiledScriptKind::kEval, 0, source);
  refused.outcome = NativeCompiledScriptOutcome::kBlocked;
  for (int i = 0; i < 4; ++i)
    sink.RecordCompiledScript(refused);
  assert(compiled_events.size() == 4 && compiled_sources.size() == 4);
  for (const auto& event : compiled_events) {
    reb::CompiledScriptPayload payload;
    assert(reb::DecodeCompiledScriptPayload(event.inline_payload, payload));
    assert(payload.retention == Value(Retention::kQueued));
  }
  for (const auto& retained : compiled_sources)
    assert(retained.bytes == source);
}

// A refusal in a loop over a very long string. Each refusal is hashed in
// chunks, so no more than one chunk is held at a time, and the text is copied
// out for the first refusal only: the passes are N hashes and one copy, not
// N copies. A converting implementation reads twice per refusal.
void RefusedCompileHashesInChunksAndCopiesOnce() {
  ConfigureCompiledScripts(true);
  constexpr std::size_t kUnits = 1U << 20;
  CountingText text(std::u16string(kUnits, u'a'));
  // The fifth repeat from one thread is recorded without reading the text: see
  // RefusedRepeatedTextIsReadOnlyAFewTimes. These four are read in full.
  constexpr int kRepeats = 4;
  for (int i = 0; i < kRepeats; ++i)
    sink.RecordCompiledScript(RefusedEvalOf(text, 4, 9));
  assert(compiled_events.size() == kRepeats && compiled_sources.size() == 1);
  assert(compiled_sources[0].size == kUnits && compiled_sources[0].credit == kUnits);
  // Each pass is one hash and the first is also the copy; each refusal of a text
  // this long also reads its sample, eight windows of eight units.
  assert(text.units_read == static_cast<std::uint64_t>(kRepeats + 1) * kUnits + kRepeats * 64ULL);
  assert(text.reads ==
         static_cast<std::uint64_t>(kRepeats + 1) * (kUnits / reb::kNativeSourceChunkUnits) +
             kRepeats * 8ULL);
  const auto first = LastCompiledScript();
  assert(first.source_length == kUnits && RetentionOf(first) == Value(Retention::kDuplicate));
  assert(DigestIs(std::vector<std::uint8_t>(kUnits, 'a'), first.source_sha256));
}

// A cheap key (length, creator, position, a prefix) does not tell two texts
// apart: two refused texts equal in all of it and different in the tail have
// two digests, and the second is sent, not called a duplicate.
void RefusedCompileTextsThatDifferOnlyInTheTailAreNotEqual() {
  ConfigureCompiledScripts(true);
  std::u16string left(9000, u'p');
  std::u16string right = left;
  right.back() = u'q';
  CountingText first(left);
  CountingText second(right);
  CountingText again(left);
  sink.RecordCompiledScript(RefusedEvalOf(first, 4, 9));
  const auto a = LastCompiledScript();
  sink.RecordCompiledScript(RefusedEvalOf(second, 4, 9));
  const auto b = LastCompiledScript();
  assert(RetentionOf(a) == Value(Retention::kQueued) &&
         RetentionOf(b) == Value(Retention::kQueued));
  assert(a.source_sha256 != b.source_sha256 && a.source_length == b.source_length);
  assert(compiled_sources.size() == 2);
  sink.RecordCompiledScript(RefusedEvalOf(again, 4, 9));
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kDuplicate));
  assert(compiled_sources.size() == 2);
}

// The exact encoder does not depend on where a chunk is cut: a pair that
// straddles the boundary is one four-byte sequence, a high surrogate at the
// end of one chunk before a plain unit is lone, and the digest, the length,
// the count and the first index are those of the whole text written at once.
void RefusedCompileEncodesExactTextAcrossChunks() {
  constexpr std::size_t kChunk = reb::kNativeSourceChunkUnits;
  std::u16string text(kChunk - 1, u'a');
  text += u"\xD83D\xDE00";  // A pair across the first boundary.
  text += std::u16string(kChunk - 2, u'é');
  text += u"\xD800";  // Lone high, last unit of the second chunk.
  text += u"b";
  text += u"\xDC00";  // Lone low after a plain unit.
  text += std::u16string(kChunk, u'中');
  text += u"\xD83D\xDE00\xD83D";  // A pair, then a lone high at the very end.
  const ReferenceText reference = ReferenceUtf8(text);
  assert(reference.lone == 3 && reference.first == 2 * kChunk - 1);

  CountingText lazy(text);
  const reb::NativeSourceSummary summary = reb::NativeSummarizeUtf16(
      lazy.Units(), [&](std::uint32_t offset, std::span<char16_t> out) { lazy.Read(offset, out); });
  assert(summary.length == reference.bytes.size());
  assert(summary.lone_surrogate_count == reference.lone);
  assert(summary.first_lone_surrogate_index == reference.first);
  assert(DigestIs(reference.bytes, summary.digest));
  std::string copied;
  reb::NativeAppendUtf16AsUtf8(
      lazy.Units(), [&](std::uint32_t offset, std::span<char16_t> out) { lazy.Read(offset, out); },
      copied);
  assert(copied.size() == reference.bytes.size() &&
         std::equal(copied.begin(), copied.end(), reference.bytes.begin(),
                    [](char a, std::uint8_t b) { return static_cast<std::uint8_t>(a) == b; }));

  // Through the sink: the record carries the same facts, the flag, and the
  // exact bytes the artifact holds.
  ConfigureCompiledScripts(true);
  sink.RecordCompiledScript(RefusedEvalOf(lazy, 4, 9));
  const auto payload = LastCompiledScript();
  assert(payload.flags == reb::kCompiledScriptFlagLoneSurrogates);
  assert(payload.lone_surrogate_count == reference.lone);
  assert(payload.first_lone_surrogate_index == reference.first);
  assert(payload.source_length == reference.bytes.size());
  assert(DigestIs(reference.bytes, payload.source_sha256));
  assert(compiled_sources.size() == 1 && compiled_sources[0].size == reference.bytes.size());
}
