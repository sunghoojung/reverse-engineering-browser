// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// The V8 side of the recording sink checks: isolates that write their stream
// with the real V8 writer (src/execution/reb-recorder.cc of V8 patch 0028).
#pragma once

#include <cstdint>

namespace v8 {
class Isolate;
}  // namespace v8

namespace reb_test {

// Plays --reb-recording on or off for every isolate (IsNativeRecordingEnabled).
void SetRecordingFlag(bool enabled);

// An isolate that has its writer. `started` is an isolate created while the
// flag was on: it already holds its stream_begin record. Otherwise it records
// nothing and V8 refuses a sink for it.
// `coverage` is the stream_begin coverage word; a recording is only whole with
// bits 0 and 1 (the JavaScript and Wasm lanes of V8 set them once they land).
v8::Isolate* NewIsolate(bool started, std::uint64_t coverage = 0);
void DeleteIsolate(v8::Isolate* isolate);

}  // namespace reb_test
