// WebAssembly module records: the real sink with capturing emitters, read back
// through the core wire validator. Every module V8 is handed is a record, with
// the bytes it was handed, whether V8 accepted them, and why not.
#pragma once

#include "compiled_script_tests.h"
#include "refused_compile_tests.h"

namespace {
using reb::NativeArtifactCaptureOrigin;
using reb::NativeArtifactKind;

// A module report as patch 0070 hands it to the sink: V8's values, turned into a
// record by the production fill and nothing else. A record origin that is not
// a module origin is set afterwards, to see what the sink does with one.
NativeCompiledScript WasmReport(NativeCompiledScriptOrigin origin,
                                NativeCompiledScriptOutcome outcome,
                                std::uint32_t script_id,
                                std::span<const std::uint8_t> bytes,
                                std::string_view error = {}) {
  const auto wasm_origin = static_cast<std::uint8_t>(NativeCompiledScriptOrigin::kWasmCompile);
  const std::uint8_t value = static_cast<std::uint8_t>(origin);
  reb::NativeV8WasmReport report;
  report.origin = value >= wasm_origin ? static_cast<std::uint8_t>(value - wasm_origin) : 255;
  report.outcome = static_cast<std::uint8_t>(outcome);
  report.script_id = static_cast<std::int32_t>(script_id);
  report.bytes = bytes.data();
  report.size = bytes.size();
  report.message = error.data();
  report.message_size = error.size();
  NativeCompiledScript script;
  reb::NativeFillWasmModule(script, report, TestCompileFacts());
  if (value < wasm_origin) {
    script.origin = origin;
  }
  return script;
}
const std::vector<std::uint8_t>& ValidModule() {
  static const std::vector<std::uint8_t> bytes = {0, 'a', 's', 'm', 1, 0, 0, 0};
  return bytes;
}
// Not a module: a magic word, a version and then a section that never ends.
const std::vector<std::uint8_t>& MalformedModule() {
  static const std::vector<std::uint8_t> bytes = {0, 'a', 's', 'm', 1, 0, 0, 0, 0x01, 0x80};
  return bytes;
}
std::size_t SourcesOfKind(NativeArtifactKind kind) {
  return static_cast<std::size_t>(
      std::count_if(compiled_sources.begin(), compiled_sources.end(),
                    [kind](const CapturedScriptSource& source) { return source.kind == kind; }));
}
const CapturedScriptSource& SourceOfKind(NativeArtifactKind kind) {
  const auto it = std::find_if(compiled_sources.begin(), compiled_sources.end(),
                               [kind](const CapturedScriptSource& s) { return s.kind == kind; });
  assert(it != compiled_sources.end());
  return *it;
}
}  // namespace

// Bytes V8 refused are a record with the bytes, the outcome and V8's error
// text, for every way V8 refuses: malformed, a failure after decoding, a
// policy that blocked compiling, and WebAssembly.validate saying no.
void WasmModuleRecordsEveryOutcomeWithItsBytes() {
  struct Case {
    NativeCompiledScriptOrigin origin;
    NativeCompiledScriptOutcome outcome;
    NativeArtifactCaptureOrigin artifact_origin;
    std::string_view error;
  };
  const Case cases[] = {
      {NativeCompiledScriptOrigin::kWasmCompile, NativeCompiledScriptOutcome::kSyntaxError,
       NativeArtifactCaptureOrigin::kWebAssemblyCompile,
       "WebAssembly.compile(): section (code 1, \"Type\") extends past end of the module"},
      {NativeCompiledScriptOrigin::kWasmModule, NativeCompiledScriptOutcome::kBlocked,
       NativeArtifactCaptureOrigin::kWebAssemblyModule,
       "WebAssembly.Module(): Refused to compile or instantiate WebAssembly module because "
       "'unsafe-eval' is not an allowed source"},
      {NativeCompiledScriptOrigin::kWasmInstantiate, NativeCompiledScriptOutcome::kFailed,
       NativeArtifactCaptureOrigin::kWebAssemblyInstantiate,
       "WebAssembly.instantiate(): Argument 1 must be an object"},
      {NativeCompiledScriptOrigin::kWasmStreaming, NativeCompiledScriptOutcome::kSyntaxError,
       NativeArtifactCaptureOrigin::kWebAssemblyStreaming,
       "WebAssembly.compileStreaming(): expected magic word 00 61 73 6d, found 3c 21 64 6f"},
      {NativeCompiledScriptOrigin::kWasmValidate,
       NativeCompiledScriptOutcome::kSyntaxError,
       NativeArtifactCaptureOrigin::kWebAssemblyValidate,
       {}},
  };
  for (const Case& test : cases) {
    ConfigureCompiledScripts(true);
    sink.RecordCompiledScript(
        WasmReport(test.origin, test.outcome, 0, MalformedModule(), test.error));
    const std::uint64_t record_sequence = compiled_events.back().header.sequence_number;
    const auto payload = LastCompiledScript();
    assert(payload.kind == static_cast<std::uint8_t>(NativeCompiledScriptKind::kWasmModule));
    assert(payload.outcome == static_cast<std::uint8_t>(test.outcome) && payload.script_id == 0);
    assert(payload.origin == static_cast<std::uint8_t>(test.origin));
    assert(payload.source_length == MalformedModule().size());
    assert(DigestIs(MalformedModule(), payload.source_sha256));
    assert(RetentionOf(payload) == Value(Retention::kQueued));
    // The bytes are an artifact of the record, whatever the error was.
    assert(SourcesOfKind(NativeArtifactKind::kWasm) == 1);
    const auto& bytes = SourceOfKind(NativeArtifactKind::kWasm);
    assert(bytes.origin == test.artifact_origin && bytes.creator_event_id == record_sequence);
    assert(bytes.bytes == MalformedModule() && bytes.execution_context_id == kCompiledContext);
    if (test.error.empty()) {
      assert((payload.flags & reb::kCompiledScriptFlagErrorText) == 0);
      assert(SourcesOfKind(NativeArtifactKind::kWasmError) == 0);
      continue;
    }
    // V8's error text is an artifact of the record as well.
    assert(payload.flags == reb::kCompiledScriptFlagErrorText);
    assert(SourcesOfKind(NativeArtifactKind::kWasmError) == 1);
    const auto& error = SourceOfKind(NativeArtifactKind::kWasmError);
    assert(error.origin == test.artifact_origin && error.creator_event_id == record_sequence);
    assert(std::string(error.bytes.begin(), error.bytes.end()) == test.error);
  }
}

// WebAssembly.validate on bytes V8 accepts makes no module, and it is still
// recorded: nothing V8 decoded is missing from the session.
void WasmModuleRecordsAValidatedModule() {
  ConfigureCompiledScripts(true);
  sink.RecordCompiledScript(WasmReport(NativeCompiledScriptOrigin::kWasmValidate,
                                       NativeCompiledScriptOutcome::kValidated, 0, ValidModule()));
  const auto payload = LastCompiledScript();
  assert(payload.outcome == 4 && payload.script_id == 0 && payload.flags == 0);
  assert(payload.origin == static_cast<std::uint8_t>(NativeCompiledScriptOrigin::kWasmValidate));
  assert(SourceOfKind(NativeArtifactKind::kWasm).origin ==
         NativeArtifactCaptureOrigin::kWebAssemblyValidate);
  // Only a module has a "validated" outcome.
  const auto events = compiled_events.size();
  auto js = CompiledScript(NativeCompiledScriptKind::kScript, 50, ScriptBytes(30));
  js.outcome = NativeCompiledScriptOutcome::kValidated;
  sink.RecordCompiledScript(js);
  assert(compiled_events.size() == events);
}

// A module is a record for each context and creator that loads it. V8 hands
// the same module to a second frame, to a second `new Module` of the same
// bytes and to compileStreaming of them again, and each is reported; the
// bytes go out once and every record keeps its own origin, frame and creator.
void WasmModuleSecondLoadIsAnotherRecord() {
  ConfigureCompiledScripts(true);
  auto first = WasmReport(NativeCompiledScriptOrigin::kWasmCompile,
                          NativeCompiledScriptOutcome::kCompiled, 10, ValidModule());
  first.creator_script_id = 4;
  first.creator_position = 33;
  sink.RecordCompiledScript(first);
  assert(compiled_events.size() == 1 &&
         RetentionOf(LastCompiledScript()) == Value(Retention::kQueued));
  // The same module, the same context, another creator and another feature.
  auto second = WasmReport(NativeCompiledScriptOrigin::kWasmStreaming,
                           NativeCompiledScriptOutcome::kCompiled, 10, ValidModule());
  second.creator_script_id = 9;
  second.creator_position = 5;
  sink.RecordCompiledScript(second);
  assert(compiled_events.size() == 2);
  auto payload = LastCompiledScript();
  assert(payload.creator_script_id == 9 && payload.script_id == 10);
  assert(payload.origin == static_cast<std::uint8_t>(NativeCompiledScriptOrigin::kWasmStreaming));
  assert(RetentionOf(payload) == Value(Retention::kDuplicate));
  // Another frame of the same isolate: another context, its own record.
  auto third = second;
  third.execution_context_id = kCompiledContext + 1;
  third.frame_id = 6;
  third.context_url = "https://other.test/frame";
  sink.RecordCompiledScript(third);
  assert(compiled_events.size() == 3);
  payload = LastCompiledScript();
  assert(payload.execution_context_id == kCompiledContext + 1);
  assert(compiled_events.back().header.frame_id == 6);
  assert(RetentionOf(payload) == Value(Retention::kDuplicate));
  // The same report again is a record again: the same creator loading the
  // same bytes a second time is a second load.
  sink.RecordCompiledScript(third);
  assert(compiled_events.size() == 4);
  // Bytes went out once, with the first record as their creator.
  assert(compiled_sources.size() == 1);
  assert(compiled_sources[0].creator_event_id == compiled_events[0].header.sequence_number);
  assert(compiled_sources[0].origin == NativeArtifactCaptureOrigin::kWebAssemblyCompile);
}

// The digest of a module V8 reports again is remembered, and the memory names
// the module by its isolate, its script ID and its length. Two modules of one
// length whose IDs fall in one slot of the memory, or one ID in two isolates,
// are two modules with two digests: a digest taken from the wrong one would
// name bytes that were never stored.
void WasmModuleDigestMemoNamesTheModule() {
  ConfigureCompiledScripts(true);
  const std::vector<std::uint8_t> a = {0, 'a', 's', 'm', 1, 0, 0, 0, 0x01, 0x01};
  const std::vector<std::uint8_t> b = {0, 'a', 's', 'm', 1, 0, 0, 0, 0x02, 0x02};
  auto digest_of = [](const std::vector<std::uint8_t>& bytes) {
    return reb::NativeGuestDigest(bytes);
  };
  auto report = [](std::uint32_t script_id, std::uint64_t isolate,
                   const std::vector<std::uint8_t>& bytes) {
    auto script = WasmReport(NativeCompiledScriptOrigin::kWasmCompile,
                             NativeCompiledScriptOutcome::kCompiled, script_id, bytes);
    script.isolate_key = isolate;
    return script;
  };
  auto expect = [&](const std::vector<std::uint8_t>& bytes) {
    const auto want = digest_of(bytes);
    const auto payload = LastCompiledScript();
    assert(std::memcmp(want.data(), payload.source_sha256.data(), want.size()) == 0);
  };
  sink.RecordCompiledScript(report(5, 1, a));
  expect(a);
  // Slot 5 holds id 5; id 1029 uses the same slot and has the same length.
  sink.RecordCompiledScript(report(1029, 1, b));
  expect(b);
  // The same ID in another isolate is another module.
  sink.RecordCompiledScript(report(1029, 2, a));
  expect(a);
  // The same module again, from the memory, is the same digest.
  sink.RecordCompiledScript(report(1029, 2, a));
  expect(a);
}

// The bytes of a call that failed are the page's own buffer, which another
// thread may write while the sink reads it. They are read once, into the sink's
// own copy: the digest, the length and the stored bytes are all of the copy.
void WasmModuleFailedCallBytesAreReadOnce() {
  ConfigureCompiledScripts(true);
  auto bytes = MalformedModule();
  sink.RecordCompiledScript(WasmReport(NativeCompiledScriptOrigin::kWasmCompile,
                                       NativeCompiledScriptOutcome::kSyntaxError, 0, bytes,
                                       "expected a section"));
  assert(compiled_events.size() == 1 && SourcesOfKind(NativeArtifactKind::kWasm) == 1);
  const auto& stored = SourceOfKind(NativeArtifactKind::kWasm);
  assert(stored.address != bytes.data() && stored.bytes == bytes);
  // A module V8 compiled is V8's own copy and is read in place.
  ConfigureCompiledScripts(true);
  const auto valid = ValidModule();
  sink.RecordCompiledScript(WasmReport(NativeCompiledScriptOrigin::kWasmCompile,
                                       NativeCompiledScriptOutcome::kCompiled, 30, valid));
  assert(SourceOfKind(NativeArtifactKind::kWasm).address == valid.data());
}

// A buffer past V8's own module limit is neither copied, hashed nor stored,
// and says so twice: the record has its length with retention 7 and a zero
// digest, and a named gap puts the reason in the session's failure counts. The
// bytes are never dereferenced: the pointer here points at nothing.
void WasmModuleBytesPastTheLimitAreARecordAndAGap() {
  ConfigureCompiledScripts(true);
  const std::size_t size = (std::size_t{1} << 30) + 1;
  const auto* nothing = reinterpret_cast<const std::uint8_t*>(std::uintptr_t{0x1000});
  const std::span<const std::uint8_t> bytes(nothing, size);
  sink.RecordCompiledScript(WasmReport(NativeCompiledScriptOrigin::kWasmCompile,
                                       NativeCompiledScriptOutcome::kSyntaxError, 0, bytes,
                                       "too large"));
  // The record comes first; the gap is emitted after it, so it is not the last.
  const NativeProbeEvent& record = compiled_events.front();
  assert(record.header.type == reb::NativeProbeType::kScriptCompiled);
  assert(reb::IsValidScriptCompiled(std::bit_cast<reb::EventRecord>(record)));
  reb::CompiledScriptPayload script;
  assert(reb::DecodeCompiledScriptPayload(record.inline_payload, script));
  assert(RetentionOf(script) == Value(Retention::kUnavailable));
  assert(script.source_length == size);
  assert(std::all_of(script.source_sha256.begin(), script.source_sha256.end(),
                     [](std::byte b) { return b == std::byte{0}; }));
  assert(SourcesOfKind(NativeArtifactKind::kWasm) == 0);
  std::size_t gaps = 0;
  for (const auto& event : compiled_events) {
    if (event.header.type == reb::NativeProbeType::kArtifactCaptureFailed &&
        PayloadText(event) == "wasm_bytes_too_large_to_copy") {
      ++gaps;
      assert(event.header.parent_event_id == record.header.sequence_number);
    }
  }
  assert(gaps == 1);
  // The limit itself is still copied and read: one byte less than the limit
  // is the largest buffer a call can hand over.
}

// A refusal by the sink or the transport is not a record that the bytes were
// offered: the next report of the same module sends them again, and the one
// that failed says so.
void WasmModuleRefusedBytesAreOfferedAgain() {
  ConfigureCompiledScripts(true);
  const auto report = WasmReport(NativeCompiledScriptOrigin::kWasmCompile,
                                 NativeCompiledScriptOutcome::kCompiled, 20, ValidModule());
  refuse_compiled_sources = true;
  sink.RecordCompiledScript(report);
  assert(compiled_sources.empty() && compiled_events.size() == 2);
  assert(PayloadText(compiled_events[1]) == "compiled_script_source_not_delivered");
  assert(compiled_events[1].header.parent_event_id == compiled_events[0].header.sequence_number);
  refuse_compiled_sources = false;
  sink.RecordCompiledScript(report);
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kQueued));
  assert(compiled_sources.size() == 1);
  sink.RecordCompiledScript(report);
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kDuplicate));
  assert(compiled_sources.size() == 1);
}

// Module bytes are the module V8 loaded, not data of the page: they go out
// with the content opt-in off, as they always have.
void WasmModuleBytesNeedNoContentCapture() {
  ConfigureCompiledScripts(false);
  sink.RecordCompiledScript(WasmReport(NativeCompiledScriptOrigin::kWasmModule,
                                       NativeCompiledScriptOutcome::kSyntaxError, 0,
                                       MalformedModule(), "bad module"));
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kQueued));
  assert(SourcesOfKind(NativeArtifactKind::kWasm) == 1);
  // The same bytes loaded again are still a record.
  sink.RecordCompiledScript(WasmReport(NativeCompiledScriptOrigin::kWasmModule,
                                       NativeCompiledScriptOutcome::kSyntaxError, 0,
                                       MalformedModule(), "bad module"));
  assert(compiled_events.size() == 2);
}

// The error text has a credit of its own to charge: past it a gap names the
// missing text with the record as its parent, and the record still stands.
void WasmModuleErrorTextBacklogIsVisible() {
  ConfigureCompiledScripts(true);
  std::vector<std::uint8_t> huge(kCredit, 'w');
  sink.RecordCompiledScript(WasmReport(NativeCompiledScriptOrigin::kWasmCompile,
                                       NativeCompiledScriptOutcome::kCompiled, 30, huge));
  assert(RetentionOf(LastCompiledScript()) == Value(Retention::kQueued));
  const auto events = compiled_events.size();
  sink.RecordCompiledScript(WasmReport(NativeCompiledScriptOrigin::kWasmModule,
                                       NativeCompiledScriptOutcome::kSyntaxError, 0,
                                       MalformedModule(), "bad module"));
  assert(compiled_events.size() >= events + 2);
  bool named = false;
  for (const auto& event : compiled_events)
    named = named || (event.header.type == reb::NativeProbeType::kArtifactCaptureFailed &&
                      PayloadText(event) == "wasm_error_text_backlog");
  assert(named);
  assert(SourcesOfKind(NativeArtifactKind::kWasmError) == 0);
}

// Origins fit their kind both ways: a Wasm origin on a script, and a script
// origin on a module, never reach the wire.
void WasmModuleOriginsFitOnlyModules() {
  ConfigureCompiledScripts(true);
  auto script = CompiledScript(NativeCompiledScriptKind::kScript, 40, ScriptBytes(31));
  script.origin = NativeCompiledScriptOrigin::kWasmCompile;
  sink.RecordCompiledScript(script);
  assert(LastCompiledScript().origin == 0);
  sink.RecordCompiledScript(WasmReport(NativeCompiledScriptOrigin::kFetched,
                                       NativeCompiledScriptOutcome::kCompiled, 41, ValidModule()));
  assert(LastCompiledScript().origin ==
         static_cast<std::uint8_t>(NativeCompiledScriptOrigin::kWasmEmbedderCompile));
  assert(SourceOfKind(NativeArtifactKind::kWasm).origin ==
         NativeArtifactCaptureOrigin::kWebAssemblyEmbedderCompile);
}

// With capture off a report records nothing and charges nothing.
void WasmModuleReportWhileDisabledRecordsNothing() {
  sink.SetEmitters(nullptr, nullptr, 0, 0, 0);
  compiled_events.clear();
  compiled_sources.clear();
  sink.RecordCompiledScript(WasmReport(NativeCompiledScriptOrigin::kWasmCompile,
                                       NativeCompiledScriptOutcome::kSyntaxError, 0,
                                       MalformedModule(), "bad module"));
  assert(compiled_events.empty() && compiled_sources.empty());
}
