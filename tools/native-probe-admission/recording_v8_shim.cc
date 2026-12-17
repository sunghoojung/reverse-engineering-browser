// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// The public functions of include/v8-native-recording.h over the real V8
// stream writer, one writer per test isolate. They do what src/api/api.cc of
// V8 patch 0028 does; only the isolate object around the writer is a stand-in.
#include "recording_v8_shim.h"

#include <atomic>

#include "src/execution/reb-recorder.h"

namespace v8 {

class Isolate {
 public:
  internal::RebRecordingCursor cursor;
  internal::RebRecorder recorder{&cursor};
};

namespace {
std::atomic<bool> recording_flag{false};
}  // namespace

bool IsNativeRecordingEnabled() {
  return recording_flag.load();
}

bool SetNativeRecordingSink(Isolate* isolate, NativeRecordingSink* sink) {
  return isolate->recorder.SetSink(sink);
}

bool IsNativeRecording(Isolate* isolate) {
  return isolate->recorder.recording();
}

void AppendNativeRecord(Isolate* isolate,
                        NativeRecordKind kind,
                        uint64_t payload,
                        const uint64_t* words,
                        size_t count) {
  if (isolate->recorder.active()) {
    isolate->recorder.AppendRecord(kind, payload, words, count);
  }
}

uint64_t AppendNativeRecordingBlob(Isolate* isolate,
                                   NativeBlobKind kind,
                                   const uint8_t* bytes,
                                   size_t size) {
  return isolate->recorder.AppendBlob(kind, bytes, size);
}

NativeRecordingPosition GetNativeRecordingPosition(Isolate* isolate) {
  return isolate->recorder.position();
}

uint64_t GetNativeRecordingLostWords(Isolate* isolate) {
  return isolate->recorder.lost_words();
}

}  // namespace v8

namespace reb_test {

void SetRecordingFlag(const bool enabled) {
  v8::recording_flag.store(enabled);
}

v8::Isolate* NewIsolate(const bool started, const std::uint64_t coverage) {
  auto* const isolate = new v8::Isolate();
  if (started) {
    // The isolate's version, flag hash and coverage, as Isolate::Init gives them.
    isolate->recorder.Start(1, (uint64_t{15} << 48) | (uint64_t{7} << 32), 0x5eb0, coverage);
  }
  return isolate;
}

void DeleteIsolate(v8::Isolate* isolate) {
  delete isolate;
}

}  // namespace reb_test
