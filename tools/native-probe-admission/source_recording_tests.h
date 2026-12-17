// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// A complete recording copies every event into the stream of the thread that
// made it, before the queue takes it (recording_sink_tests.h). The records of
// script and Wasm module texts reach the sink's emitter like any other event,
// so the transport copies them too, through the real sink, transport and ring.
#pragma once

#include "compiled_script_tests.h"
#include "recording_sink_tests.h"
#include "wasm_module_record_tests.h"

void SourceRecordsAreCopiedIntoTheRecordingStream() {
  using namespace recording_tests;
  using reb::NativeRecording;
  using reb::NativeRecordingThreadKind;
  reb_test::SetRecordingFlag(true);
  NativeProbeQueue queue;
  ConfigureRecording(queue);
  RingFile ring(8192, 40);
  Grant({&ring});
  v8::Isolate* const isolate = reb_test::NewIsolate(true);
  NativeRecording::Get().AttachIsolate(isolate, NativeRecordingThreadKind::kMain);
  assert(ring.header().process_id.load() != 0);

  // A script, a module V8 compiled and one it refused: each is a record with
  // a number, and each is in the queue and in the stream.
  const auto copied_before = NativeRecording::Get().stats().events_copied;
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 1, ScriptBytes(1)));
  sink.RecordCompiledScript(WasmReport(NativeCompiledScriptOrigin::kWasmCompile,
                                       NativeCompiledScriptOutcome::kCompiled, 30, ValidModule()));
  sink.RecordCompiledScript(WasmReport(NativeCompiledScriptOrigin::kWasmCompile,
                                       NativeCompiledScriptOutcome::kSyntaxError, 0,
                                       MalformedModule(), "bad module"));
  std::vector<NativeProbeEvent> queued;
  NativeProbeEvent event;
  while (queue.TryPop(event)) {
    queued.push_back(event);
  }
  const auto compiled = std::count_if(queued.begin(), queued.end(), [](const NativeProbeEvent& e) {
    return e.header.type == reb::NativeProbeType::kScriptCompiled;
  });
  assert(compiled == 3);
  assert(NativeRecording::Get().stats().events_copied == copied_before + queued.size());

  // The browser ends the stream: the take is refused, so there is no record
  // for the queue and none for the stream.
  static_cast<void>(queue.Close());
  const auto copied = NativeRecording::Get().stats().events_copied;
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 2, ScriptBytes(2)));
  assert(NativeRecording::Get().stats().events_copied == copied);
  assert(!queue.TryPop(event));

  NativeRecording::Get().DetachIsolate(isolate);
  std::vector<StreamRecord> events;
  for (StreamRecord& record : Records(ring.Finished())) {
    if (record.kind == kEventRecord) {
      events.push_back(std::move(record));
    }
  }
  assert(events.size() == queued.size());
  for (std::size_t index = 0; index < queued.size(); ++index) {
    assert(events[index].body == EventWords(queued[index]));
  }
  reb_test::DeleteIsolate(isolate);
  transport.Disable();
  std::cout << "PASS recording events: script and Wasm module records are copied into the "
               "stream in order beside the queue, and a record the closed stream refused is "
               "in neither\n";
}
