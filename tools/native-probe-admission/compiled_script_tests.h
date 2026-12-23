// Compiled-script records: the real sink with capturing emitters, read back
// through the core wire validator.
#pragma once

#include <deque>

#include "brave/components/reverse_engineering_browser/common/native_compiled_script.h"
#include "brave/components/reverse_engineering_browser/renderer/native_compile_report.h"
#include "brave/components/reverse_engineering_browser/renderer/native_compiled_script_scope.h"
#include "reb/compiled_script.hpp"

namespace {
using reb::NativeCompiledScript;
using reb::NativeCompiledScriptKind;
using Retention = reb::CompiledScriptRetention;

struct CapturedScriptSource final {
  reb::NativeArtifactKind kind = reb::NativeArtifactKind::kUnknown;
  reb::NativeArtifactCaptureOrigin origin = reb::NativeArtifactCaptureOrigin::kUnknown;
  std::uint64_t creator_event_id = 0;
  std::uint64_t execution_context_id = 0;
  std::uint64_t frame_id = 0;
  std::string url;
  // Kept only for small sources; large ones are checked by size and credit.
  std::vector<std::uint8_t> bytes;
  std::size_t size = 0;
  std::uint64_t credit = 0;
  // Where the sent bytes were read from, to tell a copy from the caller's own memory.
  const std::uint8_t* address = nullptr;
};

constexpr std::uint64_t kCompiledContext = 77;
constexpr std::uint64_t kSixteenMiB = 16ULL * 1024ULL * 1024ULL;
constexpr std::uint64_t kCredit = reb::kNativeRendererArtifactCreditBytes;

std::vector<NativeProbeEvent> compiled_events;
std::vector<CapturedScriptSource> compiled_sources;
bool refuse_compiled_events = false;
// A ring that takes everything but a failure reason, which finds it full.
bool compiled_reasons_find_it_full = false;
// The transport dropped the text (no host, or the capture changed).
bool refuse_compiled_sources = false;
// The harness plays the browser: it says each text it was sent is stored, as
// the receiver does when it accepts it. A test of the answer turns this off and
// answers by hand.
bool answer_compiled_sources_stored = true;

reb::NativeProbeEmitStatus CaptureCompiledEvent(const NativeProbeEvent& event,
                                                std::uint64_t) noexcept {
  if (refuse_compiled_events)
    return reb::NativeProbeEmitStatus::kRejected;
  if (compiled_reasons_find_it_full &&
      event.header.type == reb::NativeProbeType::kArtifactCaptureFailed)
    return reb::NativeProbeEmitStatus::kQueueFull;
  compiled_events.push_back(event);
  return reb::NativeProbeEmitStatus::kAdmitted;
}
bool CaptureCompiledSource(reb::NativeArtifactKind kind,
                           reb::NativeArtifactCaptureOrigin origin,
                           std::uint64_t creator_event_id,
                           std::uint64_t execution_context_id,
                           std::uint64_t frame_id,
                           std::string_view url,
                           std::span<const std::uint8_t> content,
                           const reb::NativeRuntimeScript&,
                           std::uint64_t credit) noexcept {
  assert(kind == reb::NativeArtifactKind::kJavaScript || kind == reb::NativeArtifactKind::kWasm ||
         kind == reb::NativeArtifactKind::kWasmError);
  if (refuse_compiled_sources) {
    sink.ReleaseArtifactCredit(credit);
    return false;
  }
  compiled_sources.push_back(
      {kind, origin, creator_event_id, execution_context_id, frame_id, std::string(url),
       content.size() <= 4096 ? std::vector<std::uint8_t>(content.begin(), content.end())
                              : std::vector<std::uint8_t>(),
       content.size(), credit, content.data()});
  if (answer_compiled_sources_stored) {
    sink.SourceArtifactSettled(creator_event_id, true);
  }
  return true;
}
// A new configuration alone returns no credit.
void ReconfigureCompiledScripts(bool capture_sources, bool complete_recording = false) {
  reb::NativeNetworkScope scope;
  scope.capture_request_content = capture_sources;
  scope.complete_recording = complete_recording;
  sink.SetEmitters(&CaptureCompiledEvent, &CaptureCompiledSource, 42,
                   reb::kAllNativeProbeCategoryMask, kForever, false, nullptr, scope);
}
void ConfigureCompiledScripts(bool capture_sources, bool complete_recording = false) {
  compiled_events.clear();
  compiled_sources.clear();
  refuse_compiled_events = false;
  refuse_compiled_sources = false;
  answer_compiled_sources_stored = true;
  // The thread that runs the tests is the one that handles the browser's answers.
  sink.SetCreditReceiverThread(1);
  // The harness plays the browser: everything sent before has been copied out.
  sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());
  ReconfigureCompiledScripts(capture_sources, complete_recording);
}
std::vector<std::uint8_t> ScriptBytes(std::uint8_t seed, std::size_t size = 32) {
  std::vector<std::uint8_t> bytes(size, 'x');
  bytes[0] = seed;
  return bytes;
}
// A text that stays "in V8" as UTF-16, decoded from the UTF-8 a test writes: a
// three-byte sequence for a surrogate is that lone code unit, as the sink
// stores it.
class LazyUtf8Source final : public reb::NativeLazyScriptSource {
 public:
  explicit LazyUtf8Source(std::span<const std::uint8_t> bytes) {
    for (std::size_t i = 0; i < bytes.size();) {
      const std::uint8_t lead = bytes[i];
      const std::size_t width = lead < 0x80 ? 1 : lead < 0xE0 ? 2 : lead < 0xF0 ? 3 : 4;
      assert(i + width <= bytes.size());
      std::uint32_t code = width == 1 ? lead : lead & (0xFFU >> (width + 1));
      for (std::size_t k = 1; k < width; ++k) {
        code = (code << 6) | (bytes[i + k] & 0x3FU);
      }
      i += width;
      if (code >= 0x10000) {
        code -= 0x10000;
        units_.push_back(static_cast<char16_t>(0xD800 + (code >> 10)));
        units_.push_back(static_cast<char16_t>(0xDC00 + (code & 0x3FF)));
      } else {
        units_.push_back(static_cast<char16_t>(code));
      }
    }
  }
  std::uint32_t Units() noexcept override { return static_cast<std::uint32_t>(units_.size()); }
  void Read(std::uint32_t offset, std::span<char16_t> out) noexcept override {
    assert(offset + out.size() <= units_.size());
    std::copy_n(units_.begin() + offset, out.size(), out.begin());
  }

 private:
  std::u16string units_;
};

// The facts patch 0070 reads from Blink for a compile in the test document.
reb::NativeCompileFacts TestCompileFacts() {
  reb::NativeCompileFacts facts;
  facts.execution_context_id = kCompiledContext;
  facts.frame_id = 5;
  facts.context_url = "https://owned.test/page";
  facts.is_document = true;
  facts.isolate_key = 1;
  return facts;
}

// A compile as patch 0070 hands it to the sink: V8's report as plain values,
// turned into a record by the production fill and nothing else, with the text
// still "in V8" as the sink reads it.
NativeCompiledScript CompiledScript(NativeCompiledScriptKind kind,
                                    std::uint32_t script_id,
                                    std::span<const std::uint8_t> source) {
  static std::deque<LazyUtf8Source> texts;
  static std::deque<std::string> attribute_storage;
  reb::NativeV8ScriptReport report;
  report.kind = static_cast<std::uint8_t>(kind);
  report.outcome = 0;
  report.script_id = static_cast<std::int32_t>(script_id);
  if (!source.empty()) {
    report.source = &texts.emplace_back(source);
  }
  NativeCompiledScript script;
  reb::NativeFillCompiledScript(script, report, TestCompileFacts(),
                                reb::NativeCompiledScriptOriginInfo{},
                                attribute_storage.emplace_back());
  return script;
}
reb::CompiledScriptPayload LastCompiledScript() {
  assert(!compiled_events.empty());
  const NativeProbeEvent& event = compiled_events.back();
  assert(event.header.type == reb::NativeProbeType::kScriptCompiled);
  assert(event.header.category == reb::NativeProbeCategory::kArtifact);
  assert(reb::IsValidScriptCompiled(std::bit_cast<reb::EventRecord>(event)));
  reb::CompiledScriptPayload payload;
  assert(reb::DecodeCompiledScriptPayload(event.inline_payload, payload));
  return payload;
}
std::uint8_t RetentionOf(const reb::CompiledScriptPayload& payload) {
  return payload.retention;
}
constexpr std::uint8_t Value(Retention retention) {
  return static_cast<std::uint8_t>(retention);
}
}  // namespace

// An eval carries its creator and its text, and the artifact names its record.
void CompiledScriptEvalIsRetainedWithLineage() {
  ConfigureCompiledScripts(true);
  const auto source = ScriptBytes(1);
  auto script = CompiledScript(NativeCompiledScriptKind::kEval, 9, source);
  script.creator_script_id = 4;
  script.creator_position = 120;
  assert(sink.CompiledScriptNeedsRecord(kCompiledContext, 9));
  sink.RecordCompiledScript(script);
  const auto payload = LastCompiledScript();
  assert(RetentionOf(payload) == Value(Retention::kQueued));
  assert(payload.script_id == 9 && payload.execution_context_id == kCompiledContext);
  assert(payload.creator_script_id == 4 && payload.creator_position == 120);
  assert(compiled_sources.size() == 1);
  const auto& retained = compiled_sources[0];
  assert(retained.origin == reb::NativeArtifactCaptureOrigin::kDynamicJavaScript);
  assert(retained.creator_event_id == compiled_events.back().header.sequence_number);
  assert(retained.url == "https://owned.test/page" && retained.bytes == source);
  assert(retained.credit == source.size());
}

// A cached eval re-reports its script, and only the first report is recorded.
void CompiledScriptRecordsEachScriptOnce() {
  ConfigureCompiledScripts(true);
  const auto source = ScriptBytes(2);
  const auto script = CompiledScript(NativeCompiledScriptKind::kEval, 11, source);
  sink.RecordCompiledScript(script);
  assert(!sink.CompiledScriptNeedsRecord(kCompiledContext, 11));
  sink.RecordCompiledScript(script);
  assert(compiled_events.size() == 1 && compiled_sources.size() == 1);
  // Identity is per realm: the same ID in another context is another script.
  assert(sink.CompiledScriptNeedsRecord(kCompiledContext + 1, 11));
  // A new configuration starts empty.
  ConfigureCompiledScripts(true);
  assert(sink.CompiledScriptNeedsRecord(kCompiledContext, 11));
}

// Identical text from different scripts is recorded twice and stored once.
void CompiledScriptDeduplicatesSource() {
  ConfigureCompiledScripts(true);
  const auto source = ScriptBytes(3);
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, 12, source));
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, 13, source));
  assert(compiled_events.size() == 2 && compiled_sources.size() == 1);
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kDuplicate));
}

// Only text no response body carries is retained.
void CompiledScriptRetainsOnlyWhatSkippedTheNetwork() {
  ConfigureCompiledScripts(true);
  const auto retained = [&](std::string_view url, bool is_document, std::uint32_t id,
                            reb::NativeCompiledScriptOrigin origin =
                                reb::NativeCompiledScriptOrigin::kUnknown) {
    const auto source = ScriptBytes(static_cast<std::uint8_t>(id));
    auto script = CompiledScript(NativeCompiledScriptKind::kScript, id, source);
    script.script_url = url;
    script.is_document = is_document;
    script.origin = origin;
    sink.RecordCompiledScript(script);
    return RetentionOf(LastCompiledScript()) == Value(Retention::kQueued);
  };
  assert(retained("https://owned.test/page", true, 20));  // Inline.
  assert(compiled_sources.back().origin == reb::NativeArtifactCaptureOrigin::kCompiledScript);
  assert(retained("", true, 21));  // setTimeout(string).
  assert(retained("blob:https://owned.test/id", true, 22));
  assert(retained("data:text/javascript,1", true, 23));
  assert(retained("about:srcdoc", true, 24));
  assert(retained("blob:https://owned.test/worker", false, 25));
  assert(compiled_sources.size() == 6);
  const auto fetched = reb::NativeCompiledScriptOrigin::kFetched;
  assert(!retained("https://owned.test/app.js", true, 26, fetched));
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kNetworkFetched));
  // A worker's entry script carries its context's URL and was still fetched.
  assert(!retained("https://owned.test/page", false, 27, fetched));
  assert(compiled_sources.size() == 6);
  // Of unknown origin, as a worker script read from installed storage is: kept
  // whatever its name, since no response body may hold it.
  assert(retained("https://owned.test/sw.js", false, 28));
  assert(compiled_sources.size() == 7);
}

void CompiledScriptNeedsContentCapture() {
  ConfigureCompiledScripts(false);
  const auto source = ScriptBytes(4);
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, 30, source));
  const auto payload = LastCompiledScript();
  assert(RetentionOf(payload) == Value(Retention::kNotPermitted));
  assert(payload.source_length == source.size());
  assert(compiled_sources.empty());
}

// Version 2 hashes a source of any length; only text V8 could not provide has
// no digest.
void CompiledScriptReportsMissingSource() {
  ConfigureCompiledScripts(true);
  auto unavailable = CompiledScript(NativeCompiledScriptKind::kEval, 40, {});
  unavailable.source_length = kSixteenMiB + 1;
  sink.RecordCompiledScript(unavailable);
  assert(compiled_events.size() == 1);
  const auto payload = LastCompiledScript();
  assert(RetentionOf(payload) == Value(Retention::kUnavailable));
  assert(payload.source_length == kSixteenMiB + 1 && compiled_sources.empty());

  std::vector<std::uint8_t> large(kSixteenMiB + 4096, 'y');
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, 41, large));
  const auto hashed = LastCompiledScript();
  assert(RetentionOf(hashed) == Value(Retention::kQueued));
  assert(hashed.source_length == large.size());
  assert(compiled_sources.size() == 1 && compiled_sources[0].size == large.size());
  assert(compiled_sources[0].credit == large.size());
}

// Sources the browser has not copied out bound what a renderer sends. Past
// the credit each record says so, the configuration gets one named gap, and
// sending resumes as the browser releases.
void CompiledScriptBacklogIsVisible() {
  ConfigureCompiledScripts(true);
  constexpr std::size_t kQuarter = kCredit / 4;
  std::vector<std::uint8_t> source(kQuarter, 'z');
  const auto record = [&](std::uint32_t id) {
    source[0] = static_cast<std::uint8_t>(id);
    sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, id, source));
  };
  for (std::uint32_t i = 0; i < 4; ++i) {
    record(50 + i);
    assert(RetentionOf(LastCompiledScript()) == Value(Retention::kQueued));
  }
  record(60);
  assert(compiled_sources.size() == 4);
  assert(PayloadText(compiled_events.back()) == "compiled_script_source_backlog");
  compiled_events.pop_back();
  const auto refused = LastCompiledScript();
  assert(RetentionOf(refused) == Value(Retention::kTransferBacklog));
  assert(refused.source_length == kQuarter);
  const auto events = compiled_events.size();
  record(61);
  assert(compiled_events.size() == events + 1);
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kTransferBacklog));
  // A new configuration keeps the bytes still in flight and names the backlog
  // again.
  ReconfigureCompiledScripts(true);
  record(62);
  assert(PayloadText(compiled_events.back()) == "compiled_script_source_backlog");
  compiled_events.pop_back();
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kTransferBacklog));
  // Released bytes make room again.
  sink.ReleaseArtifactCredit(kQuarter);
  record(63);
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kQueued));
  assert(compiled_sources.size() == 5 && compiled_sources.back().credit == kQuarter);
}

// One source larger than the whole credit is sent when nothing else waits.
void CompiledScriptLargerThanTheCredit() {
  ConfigureCompiledScripts(true);
  std::vector<std::uint8_t> huge(kCredit + 1, 'h');
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, 68, huge));
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kQueued));
  assert(compiled_sources.size() == 1 && compiled_sources[0].size == huge.size());
  const auto small = ScriptBytes(69);
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, 69, small));
  assert(PayloadText(compiled_events.back()) == "compiled_script_source_backlog");
  compiled_events.pop_back();
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kTransferBacklog));
  sink.ReleaseArtifactCredit(huge.size());
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, 70, small));
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kQueued));
}

// A refused record queues no source and returns its credit, so text identical
// to it is still retained when a later script's record is admitted.
void CompiledScriptRefusedRecordKeepsNothing() {
  ConfigureCompiledScripts(true);
  std::vector<std::uint8_t> source(kCredit / 4, 'r');
  refuse_compiled_events = true;
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, 71, source));
  assert(compiled_events.empty() && compiled_sources.empty());
  // The refusal is not remembered: the same script is recorded when V8 reports
  // it again, as it does for an eval compilation cache hit.
  assert(sink.CompiledScriptNeedsRecord(kCompiledContext, 71));
  refuse_compiled_events = false;
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, 71, source));
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kQueued));
  assert(compiled_sources.size() == 1);
  assert(!sink.CompiledScriptNeedsRecord(kCompiledContext, 71));
  for (std::uint32_t i = 0; i < 3; ++i) {
    source[0] = static_cast<std::uint8_t>(80 + i);
    sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, 80 + i, source));
    assert(RetentionOf(LastCompiledScript()) == Value(Retention::kQueued));
  }
}

void CompiledScriptDisabledRecordsNothing() {
  sink.SetEmitters(nullptr, nullptr, 0, 0, 0);
  compiled_events.clear();
  compiled_sources.clear();
  assert(!sink.IsArtifactCaptureEnabled());
  const auto source = ScriptBytes(6);
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, 90, source));
  assert(compiled_events.empty() && compiled_sources.empty());
  // Without the Artifact category nothing is recorded either.
  sink.SetEmitters(&CaptureCompiledEvent, &CaptureCompiledSource, 42,
                   reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kVm), kForever, false,
                   nullptr,
                   {.capture_request_content = true,
                    .capture_browser_internal = false,
                    .exclusion_counter = nullptr});
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, 91, source));
  assert(compiled_events.empty() && compiled_sources.empty());
}

namespace {
using reb::NativeCompiledScriptOrigin;
using reb::NativeCompiledScriptOutcome;

NativeCompiledScript FetchedScript(std::uint32_t id,
                                   std::span<const std::uint8_t> source,
                                   std::string_view url) {
  auto script = CompiledScript(NativeCompiledScriptKind::kScript, id, source);
  script.origin = NativeCompiledScriptOrigin::kFetched;
  script.script_url = url;
  return script;
}
}  // namespace

// A complete recording keeps the text of every compile. What a network body, a
// duplicate or the retention class would have claimed is a reason to skip a
// copy, and the mode exists so no copy depends on one.
void CompiledScriptCompleteRecordingSendsEveryText() {
  ConfigureCompiledScripts(true, true);
  // No answer yet: a text the browser has not said it stored is sent again.
  answer_compiled_sources_stored = false;
  assert(sink.IsCompleteRecording());
  const auto source = ScriptBytes(7);
  // A fetched script: a response body carries it, and the text is sent anyway.
  sink.RecordCompiledScript(FetchedScript(100, source, "https://owned.test/app.js"));
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kQueued));
  // The same text under another script: a passive session says duplicate.
  sink.RecordCompiledScript(FetchedScript(101, source, "https://owned.test/copy.js"));
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kQueued));
  // Inline text under the document's own URL, with and without an origin.
  auto inline_script = CompiledScript(NativeCompiledScriptKind::kScript, 102, source);
  inline_script.script_url = "https://owned.test/page";
  sink.RecordCompiledScript(inline_script);
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kQueued));
  // A script whose name is the page's own URL but with a fragment: the name no
  // longer matches, which fooled the old rule into calling it fetched.
  auto module = CompiledScript(NativeCompiledScriptKind::kModule, 103, source);
  module.origin = NativeCompiledScriptOrigin::kInline;
  module.script_url = "https://owned.test/page#section";
  sink.RecordCompiledScript(module);
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kQueued));
  assert(compiled_sources.size() == 4);
  for (const auto& retained : compiled_sources) {
    assert(retained.bytes == source && retained.credit == source.size());
  }
  // Only a source V8 could not provide, or one past the credit, goes unsent.
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 104, {}));
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kUnavailable));
  std::vector<std::uint8_t> huge(kCredit, 'h');
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, 105, huge));
  assert(PayloadText(compiled_events.back()) == "compiled_script_source_backlog");
  compiled_events.pop_back();
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kTransferBacklog));

  // The same four records in a passive session skip the copies.
  ConfigureCompiledScripts(true, false);
  assert(!sink.IsCompleteRecording());
  sink.RecordCompiledScript(FetchedScript(100, source, "https://owned.test/app.js"));
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kNetworkFetched));
  // Complete recording is only ever beside content capture.
  ConfigureCompiledScripts(false, true);
  assert(!sink.IsCompleteRecording());
  sink.RecordCompiledScript(FetchedScript(100, source, "https://owned.test/blob.js"));
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kNetworkFetched));
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, 106, source));
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kNotPermitted));
}

// In a passive session the origin, not the name, says whether a response body
// carries the source.
void CompiledScriptOriginDecidesTheNetworkJoin() {
  ConfigureCompiledScripts(true);
  const auto retained = [&](NativeCompiledScriptKind kind, NativeCompiledScriptOrigin origin,
                            std::string_view url, std::uint32_t id) {
    const auto source = ScriptBytes(static_cast<std::uint8_t>(id));
    auto script = CompiledScript(kind, id, source);
    script.origin = origin;
    script.script_url = url;
    sink.RecordCompiledScript(script);
    return RetentionOf(LastCompiledScript()) == Value(Retention::kQueued);
  };
  using Kind = NativeCompiledScriptKind;
  using Origin = NativeCompiledScriptOrigin;
  // An inline module under a URL with a fragment, and a handler compiled after
  // pushState changed the document's URL, are not on the network.
  assert(retained(Kind::kModule, Origin::kInline, "https://owned.test/page#a", 110));
  assert(retained(Kind::kFunction, Origin::kHandlerAttribute, "https://owned.test/other", 111));
  assert(retained(Kind::kScript, Origin::kScheduledString, "https://owned.test/page", 112));
  assert(retained(Kind::kScript, Origin::kJavascriptUrl, "https://owned.test/page", 113));
  assert(retained(Kind::kScript, Origin::kEmbedder, "chrome-extension://id/content.js", 114));
  // A fetched script is, unless its scheme never reaches the network service.
  assert(!retained(Kind::kScript, Origin::kFetched, "https://owned.test/page", 115));
  assert(!retained(Kind::kModule, Origin::kFetched, "https://owned.test/m.js", 116));
  assert(retained(Kind::kScript, Origin::kFetched, "blob:https://owned.test/x", 117));
  assert(retained(Kind::kScript, Origin::kFetched, "data:text/javascript,1", 118));
  // Without an origin nothing says a request carried it, so it is kept.
  assert(retained(Kind::kScript, Origin::kUnknown, "https://owned.test/page", 119));
  assert(retained(Kind::kScript, Origin::kUnknown, "https://owned.test/app.js", 120));
}

// Version 3's facts reach the record, and the sink refuses to send a pairing
// the wire validator would reject.
void CompiledScriptRecordsOriginWorldAndFlags() {
  ConfigureCompiledScripts(true);
  const auto source = ScriptBytes(8);
  auto script = FetchedScript(130, source, "https://owned.test/app.js");
  script.world_id = 3;
  script.fetch_request_id = 0x1122334455667788ULL;
  sink.RecordCompiledScript(script);
  auto payload = LastCompiledScript();
  assert(payload.origin == static_cast<std::uint8_t>(NativeCompiledScriptOrigin::kFetched));
  assert(payload.outcome == 0 && payload.world_id == 3 &&
         payload.fetch_request_id == 0x1122334455667788ULL && payload.flags == 0);

  // A request names a fetched script only.
  auto inline_script = CompiledScript(NativeCompiledScriptKind::kScript, 131, source);
  inline_script.origin = NativeCompiledScriptOrigin::kInline;
  inline_script.fetch_request_id = 9;
  sink.RecordCompiledScript(inline_script);
  payload = LastCompiledScript();
  assert(payload.origin == static_cast<std::uint8_t>(NativeCompiledScriptOrigin::kInline) &&
         payload.fetch_request_id == 0);
  assert(payload.world_id == reb::kCompiledScriptUnknownWorld);

  // A handler names its attribute and what it could see.
  auto handler = CompiledScript(NativeCompiledScriptKind::kFunction, 132, source);
  handler.origin = NativeCompiledScriptOrigin::kHandlerAttribute;
  handler.handler_attribute = "onclick";
  handler.handler_flags = reb::kNativeCompiledScriptFlagHandlerElementScope |
                          reb::kNativeCompiledScriptFlagHandlerFormOwnerScope;
  sink.RecordCompiledScript(handler);
  payload = LastCompiledScript();
  assert(payload.origin ==
         static_cast<std::uint8_t>(NativeCompiledScriptOrigin::kHandlerAttribute));
  assert(reb::CompiledScriptHandlerNameLength(payload.handler_attribute) == 7 &&
         payload.handler_attribute[0] == std::byte{'o'});
  assert(payload.flags == (reb::kCompiledScriptFlagHandlerElementScope |
                           reb::kCompiledScriptFlagHandlerFormOwnerScope));
  // A handler with no attribute name has no origin: the record stays valid.
  handler.script_id = 133;
  handler.handler_attribute = {};
  sink.RecordCompiledScript(handler);
  payload = LastCompiledScript();
  assert(payload.origin == 0 && payload.flags == 0);
  // Handler flags do not outlive a handler.
  auto not_handler = CompiledScript(NativeCompiledScriptKind::kScript, 134, source);
  not_handler.origin = NativeCompiledScriptOrigin::kInline;
  not_handler.handler_flags = reb::kNativeCompiledScriptFlagHandlerSvgAlias;
  sink.RecordCompiledScript(not_handler);
  assert(LastCompiledScript().flags == 0);
  // A name over 28 bytes is cut at a whole character and says so.
  const std::string long_name = "on" + std::string(24, 'a') + "\xC3\xA9\xC3\xA9\xC3\xA9";
  handler.script_id = 135;
  handler.handler_attribute = long_name;
  sink.RecordCompiledScript(handler);
  payload = LastCompiledScript();
  assert(payload.flags & reb::kCompiledScriptFlagHandlerNameTruncated);
  assert(reb::CompiledScriptHandlerNameLength(payload.handler_attribute) == 28);
  // Origins that do not fit the kind are dropped, and eval and Function text
  // never have one.
  auto mismatch = CompiledScript(NativeCompiledScriptKind::kFunction, 136, source);
  mismatch.origin = NativeCompiledScriptOrigin::kFetched;
  sink.RecordCompiledScript(mismatch);
  assert(LastCompiledScript().origin == 0);
  auto eval = CompiledScript(NativeCompiledScriptKind::kEval, 137, source);
  eval.origin = NativeCompiledScriptOrigin::kInline;
  sink.RecordCompiledScript(eval);
  assert(LastCompiledScript().origin == 0);
  // A creator is kept for any kind, and with its position.
  auto creator = CompiledScript(NativeCompiledScriptKind::kScript, 138, source);
  creator.creator_script_id = 130;
  creator.creator_position = 44;
  sink.RecordCompiledScript(creator);
  payload = LastCompiledScript();
  assert(payload.creator_script_id == 130 && payload.creator_position == 44);
}

// V8 writes a lone surrogate as its own three-byte sequence, so the stored text
// is exactly what it compiled and is not valid UTF-8, and the digest is over
// those bytes. The count and the first index say where the surrogates are.
void CompiledScriptReportsLoneSurrogates() {
  using reb::NativeFindLoneSurrogates;
  assert(NativeFindLoneSurrogates(u"").count == 0);
  assert(NativeFindLoneSurrogates(u"plain é中 text").count == 0);
  // A pair is not lone, wherever it falls.
  assert(NativeFindLoneSurrogates(u"\U0001F600 and \U0001F4A9").count == 0);
  auto found = NativeFindLoneSurrogates(
      u"ab\xD800"
      u"c");
  assert(found.count == 1 && found.first_index == 2);
  found = NativeFindLoneSurrogates(u"\xDC00\xD800\xDC00\xD800");
  assert(found.count == 2 && found.first_index == 0);
  // A high surrogate at the end, and a low one after a high one's pair.
  found = NativeFindLoneSurrogates(u"x\U0001F600\xDC00 y\xD83D");
  assert(found.count == 2 && found.first_index == 3);

  ConfigureCompiledScripts(true);
  // The harness's text is what V8 wrote: ED A0 80 for the lone U+D800.
  const std::vector<std::uint8_t> source = {'a', 0xED, 0xA0, 0x80, 'b'};
  // The sink reads the surrogate from the text, as it does in a real build:
  // nothing here says where it is.
  auto script = CompiledScript(NativeCompiledScriptKind::kScript, 140, source);
  sink.RecordCompiledScript(script);
  const auto payload = LastCompiledScript();
  assert(payload.flags == reb::kCompiledScriptFlagLoneSurrogates);
  assert(payload.lone_surrogate_count == 1 && payload.first_lone_surrogate_index == 1);
  // The stored text is those exact bytes, and the digest is over them: a text
  // with U+FFFD in its place has another digest.
  assert(payload.source_length == source.size() && compiled_sources.back().bytes == source);
  const auto digest_of = [](const std::vector<std::uint8_t>& bytes) {
    return crypto::hash::Sha256(
        std::string_view(reinterpret_cast<const char*>(bytes.data()), bytes.size()));
  };
  const auto same = [](const auto& expected, const auto& recorded) {
    for (std::size_t i = 0; i < expected.size(); ++i)
      if (expected[i] != static_cast<std::uint8_t>(recorded[i]))
        return false;
    return true;
  };
  assert(same(digest_of(source), payload.source_sha256));
  assert(!same(digest_of({'a', 0xEF, 0xBF, 0xBD, 'b'}), payload.source_sha256));
  // A lone low surrogate is found at its own index, not the next one, and is
  // stored as its own three bytes (ED B0 80 for U+DC00).
  const std::vector<std::uint8_t> low = {'x', 'y', 0xED, 0xB0, 0x80, 'z'};
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 142, low));
  const auto low_payload = LastCompiledScript();
  assert(low_payload.flags == reb::kCompiledScriptFlagLoneSurrogates);
  assert(low_payload.lone_surrogate_count == 1 && low_payload.first_lone_surrogate_index == 2);
  assert(compiled_sources.back().bytes == low);
  // A pair split by a chunk boundary is a pair, and no surrogate is lone.
  const std::vector<std::uint8_t> pair = {'a', 0xF0, 0x9F, 0x98, 0x80, 'b'};
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 143, pair));
  assert(LastCompiledScript().flags == 0 && compiled_sources.back().bytes == pair);
  // A text without one carries no flag.
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 141, ScriptBytes(7)));
  assert(LastCompiledScript().flags == 0);
}

// A compile that produced no script is a record of its own: no script ID, the
// text V8 refused, and a record for every repeat (refused_compile_tests.h).
void CompiledScriptRecordsFailedCompiles() {
  ConfigureCompiledScripts(true);
  const auto source = ScriptBytes(9);
  auto failed = FetchedScript(0, source, "https://owned.test/app.js");
  failed.outcome = NativeCompiledScriptOutcome::kSyntaxError;
  failed.start_line = 12;
  sink.RecordCompiledScript(failed);
  auto payload = LastCompiledScript();
  assert(payload.outcome == 1 && payload.script_id == 0 && payload.start_line == 12);
  assert(payload.origin == static_cast<std::uint8_t>(NativeCompiledScriptOrigin::kFetched));
  assert(RetentionOf(payload) == Value(Retention::kNetworkFetched));
  assert(compiled_sources.empty());
  // The same failure again is a record again: V8 refused it again.
  sink.RecordCompiledScript(failed);
  assert(compiled_events.size() == 2);
  failed.start_line = 13;
  sink.RecordCompiledScript(failed);
  assert(compiled_events.size() == 3);
  failed.outcome = NativeCompiledScriptOutcome::kFailed;
  sink.RecordCompiledScript(failed);
  assert(compiled_events.size() == 4 && LastCompiledScript().outcome == 3);
  // A failed compile never takes the slot of a script ID.
  assert(sink.CompiledScriptNeedsRecord(kCompiledContext, 1));

  // Eval refused by CSP: the text is V8's own and has no origin. In a complete
  // recording it is sent.
  ConfigureCompiledScripts(true, true);
  auto blocked = CompiledScript(NativeCompiledScriptKind::kEval, 0, source);
  blocked.outcome = NativeCompiledScriptOutcome::kBlocked;
  blocked.creator_script_id = 130;
  blocked.creator_position = 7;
  sink.RecordCompiledScript(blocked);
  payload = LastCompiledScript();
  assert(payload.outcome == 2 && payload.script_id == 0);
  assert(RetentionOf(payload) == Value(Retention::kQueued) && compiled_sources.size() == 1);
  assert(compiled_sources[0].origin == reb::NativeArtifactCaptureOrigin::kDynamicJavaScript);
  assert(payload.creator_script_id == 130 && payload.creator_position == 7);
  // A string the policy refused that was not a string has no text at all.
  auto no_text = CompiledScript(NativeCompiledScriptKind::kFunctionConstructor, 0, {});
  no_text.outcome = NativeCompiledScriptOutcome::kBlocked;
  no_text.source_length = 0;
  sink.RecordCompiledScript(no_text);
  payload = LastCompiledScript();
  assert(RetentionOf(payload) == Value(Retention::kUnavailable) && payload.source_length == 0);
  // A script V8 reports as failed with an ID is still no script.
  auto odd = CompiledScript(NativeCompiledScriptKind::kScript, 55, source);
  odd.outcome = NativeCompiledScriptOutcome::kSyntaxError;
  sink.RecordCompiledScript(odd);
  assert(LastCompiledScript().script_id == 0);
  assert(sink.CompiledScriptNeedsRecord(kCompiledContext, 55));
}

// A record the queue refused is not remembered as stored, and a source the
// transport dropped is not remembered as sent: the next compile sends it, and
// the drop is named with the record as its parent.
void CompiledScriptUndeliveredTextIsMarkedAndSentAgain() {
  ConfigureCompiledScripts(true);
  const auto source = ScriptBytes(10);
  refuse_compiled_sources = true;
  const auto eval = CompiledScript(NativeCompiledScriptKind::kEval, 150, source);
  sink.RecordCompiledScript(eval);
  assert(compiled_sources.empty() && compiled_events.size() == 2);
  const auto record_sequence = compiled_events[0].header.sequence_number;
  assert(compiled_events[1].header.type == reb::NativeProbeType::kArtifactCaptureFailed);
  assert(PayloadText(compiled_events[1]) == "compiled_script_source_not_delivered");
  assert(compiled_events[1].header.parent_event_id == record_sequence);
  // The credit came back with the drop, so nothing is left charged.
  refuse_compiled_sources = false;
  // The same text under another script is queued, not a duplicate of nothing.
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, 151, source));
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kQueued));
  assert(compiled_sources.size() == 1);
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kEval, 152, source));
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kDuplicate));
}

// Whether the fake V8 is draining microtasks, for the Shields scope tests.
bool shields_in_microtasks = false;
bool ShieldsInMicrotasks() {
  return shields_in_microtasks;
}

// What Brave's Shields injected is named on its record and its artifact, and
// the page's own compiles beside it are not.
void CompiledScriptShieldsInjectionIsNamed() {
  using reb::NativeShieldsScope;
  ConfigureCompiledScripts(true);
  shields_in_microtasks = false;
  const auto source = ScriptBytes(20);
  std::uint32_t id = 900;
  const auto record = [&](NativeCompiledScriptKind kind, std::uint32_t world,
                          NativeCompiledScriptOrigin origin, std::span<const std::uint8_t> text) {
    auto script = CompiledScript(kind, ++id, text);
    script.world_id = world;
    script.origin = origin;
    sink.RecordCompiledScript(script);
    return LastCompiledScript();
  };
  const auto injected = [](const reb::CompiledScriptPayload& payload) {
    const bool flagged = (payload.flags & reb::kCompiledScriptFlagShieldsInjected) != 0;
    assert(payload.protocol_version == (flagged ? reb::kCompiledScriptShieldsPayloadVersion
                                                : reb::kCompiledScriptPayloadVersion));
    return flagged;
  };
  constexpr std::uint32_t kIsolated = 1002;
  using Kind = NativeCompiledScriptKind;
  using Origin = NativeCompiledScriptOrigin;

  // Without the scope nothing is Shields', whatever its world.
  assert(!injected(record(Kind::kScript, kIsolated, Origin::kUnknown, source)));
  assert(!injected(record(Kind::kScript, 0, Origin::kInline, source)));

  // The page's copy of a text is stored before Shields compiles the same one:
  // each gets an artifact of its own origin.
  ConfigureCompiledScripts(true);
  assert(!injected(record(Kind::kScript, 0, Origin::kInline, source)));
  assert(compiled_sources.back().origin == reb::NativeArtifactCaptureOrigin::kCompiledScript);
  {
    const NativeShieldsScope shields(&ShieldsInMicrotasks);
    const auto isolated = record(Kind::kScript, kIsolated, Origin::kUnknown, source);
    assert(injected(isolated) && RetentionOf(isolated) == Value(Retention::kQueued));
    assert(compiled_sources.back().origin == reb::NativeArtifactCaptureOrigin::kShieldsInjected);
    const auto inline_script = record(Kind::kScript, 0, Origin::kInline, source);
    assert(injected(inline_script) && RetentionOf(inline_script) == Value(Retention::kDuplicate));
    // An eval Shields' own isolated script made.
    assert(injected(record(Kind::kEval, kIsolated, Origin::kUnknown, ScriptBytes(21))));
    assert(compiled_sources.back().origin == reb::NativeArtifactCaptureOrigin::kShieldsInjected);
    // What a change to the page can make the page run stays the page's.
    assert(!injected(record(Kind::kEval, 0, Origin::kUnknown, ScriptBytes(22))));
    assert(!injected(record(Kind::kScript, reb::kNativeCompiledScriptUnknownWorld, Origin::kInline,
                            ScriptBytes(24))));
    shields_in_microtasks = true;
    assert(!injected(record(Kind::kScript, 0, Origin::kInline, ScriptBytes(25))));
    shields_in_microtasks = false;
    { const NativeShieldsScope nested(&ShieldsInMicrotasks); }
    assert(injected(record(Kind::kScript, kIsolated, Origin::kUnknown, ScriptBytes(26))));
    // Another thread holds no scope.
    std::thread other([] {
      NativeCompiledScript script;
      script.world_id = kIsolated;
      assert(!NativeShieldsScope::Injected(script));
    });
    other.join();
  }
  // The scope ended; the page's next compile of the text Shields injected is
  // still a duplicate only of the page's own copy.
  const auto after = record(Kind::kScript, 0, Origin::kInline, source);
  assert(!injected(after) && RetentionOf(after) == Value(Retention::kDuplicate));
}

// Blink names the origin around each compile; nesting restores the outer one.
void CompiledScriptScopeNamesTheOrigin() {
  using reb::NativeCompiledScriptScope;
  assert(NativeCompiledScriptScope::Current().origin == NativeCompiledScriptOrigin::kUnknown);
  {
    NativeCompiledScriptScope outer(NativeCompiledScriptOrigin::kFetched, 77);
    assert(NativeCompiledScriptScope::Current().origin == NativeCompiledScriptOrigin::kFetched);
    assert(NativeCompiledScriptScope::Current().fetch_request_id == 77);
    {
      // An unknown origin leaves the thread untouched.
      NativeCompiledScriptScope none(NativeCompiledScriptOrigin::kUnknown);
      assert(NativeCompiledScriptScope::Current().fetch_request_id == 77);
    }
    {
      NativeCompiledScriptScope handler("onerror",
                                        reb::kNativeCompiledScriptFlagHandlerOnerrorSignature);
      const auto current = NativeCompiledScriptScope::Current();
      assert(current.origin == NativeCompiledScriptOrigin::kHandlerAttribute);
      assert(current.fetch_request_id == 0 && current.handler_attribute[0] == 'o' &&
             current.handler_attribute[6] == 'r' && current.handler_attribute[7] == 0);
      assert(current.handler_flags == reb::kNativeCompiledScriptFlagHandlerOnerrorSignature);
    }
    assert(NativeCompiledScriptScope::Current().fetch_request_id == 77);
    assert(NativeCompiledScriptScope::Current().handler_attribute[0] == 0);
    // A request ID belongs to a fetched script only.
    NativeCompiledScriptScope inline_text(NativeCompiledScriptOrigin::kInline, 5);
    assert(NativeCompiledScriptScope::Current().fetch_request_id == 0);
  }
  assert(NativeCompiledScriptScope::Current().origin == NativeCompiledScriptOrigin::kUnknown);
  // A thread that never entered a scope sees none.
  std::thread other([] {
    assert(NativeCompiledScriptScope::Current().origin == NativeCompiledScriptOrigin::kUnknown);
  });
  other.join();
}

// What the compile callback does with the scope: copy it onto the record, so a
// handler's attribute, flags and request reach the payload.
void CompiledScriptCallbackCopiesTheScope() {
  using reb::NativeCompiledScriptScope;
  ConfigureCompiledScripts(true);
  const auto source = ScriptBytes(9);
  std::string attribute;
  {
    NativeCompiledScriptScope fetched(NativeCompiledScriptOrigin::kFetched, 0xABCDEF);
    auto script = FetchedScript(160, source, "https://owned.test/app.js");
    const auto info = NativeCompiledScriptScope::Current();
    reb::NativeApplyCompiledScriptOrigin(script, info, attribute);
    assert(script.origin == NativeCompiledScriptOrigin::kFetched);
    assert(script.fetch_request_id == 0xABCDEF && script.handler_attribute.empty());
    sink.RecordCompiledScript(script);
    const auto payload = LastCompiledScript();
    assert(payload.origin == static_cast<std::uint8_t>(NativeCompiledScriptOrigin::kFetched));
    assert(payload.fetch_request_id == 0xABCDEF);
  }
  {
    // A name that does not fit is cut, and the scope carries the flag the sink
    // cannot recompute from the cut name.
    const std::string long_name = "on" + std::string(24, 'a') + "\xC3\xA9\xC3\xA9";
    NativeCompiledScriptScope handler(long_name, reb::kNativeCompiledScriptFlagHandlerElementScope |
                                                     reb::kNativeCompiledScriptFlagHandlerSvgAlias);
    auto script = CompiledScript(NativeCompiledScriptKind::kFunction, 161, source);
    const auto info = NativeCompiledScriptScope::Current();
    reb::NativeApplyCompiledScriptOrigin(script, info, attribute);
    assert(script.origin == NativeCompiledScriptOrigin::kHandlerAttribute);
    assert(script.handler_attribute.size() == 28 && script.handler_attribute.starts_with("onaaaa"));
    sink.RecordCompiledScript(script);
    const auto payload = LastCompiledScript();
    assert(payload.origin ==
           static_cast<std::uint8_t>(NativeCompiledScriptOrigin::kHandlerAttribute));
    assert(reb::CompiledScriptHandlerNameLength(payload.handler_attribute) == 28);
    assert(payload.flags ==
           (reb::kCompiledScriptFlagHandlerElementScope | reb::kCompiledScriptFlagHandlerSvgAlias |
            reb::kCompiledScriptFlagHandlerNameTruncated));
  }
  {
    // No scope: the record keeps no origin, and a name from an earlier record
    // does not leak into it.
    auto script = CompiledScript(NativeCompiledScriptKind::kScript, 162, source);
    const auto info = NativeCompiledScriptScope::Current();
    reb::NativeApplyCompiledScriptOrigin(script, info, attribute);
    assert(script.origin == NativeCompiledScriptOrigin::kUnknown && attribute.empty());
    assert(script.handler_attribute.empty() && script.fetch_request_id == 0);
  }
}
