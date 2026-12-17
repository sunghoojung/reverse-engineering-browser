// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_RECORDING_BLINK_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_RECORDING_BLINK_H_

// The three places Blink tells the recording about an isolate (Chromium patch
// 0072). Included by Blink files only: it names ExecutionContext, which the
// renderer sink does not link. It belongs to no GN target, like the other
// *_blink.h headers.

#include "brave/components/reverse_engineering_browser/renderer/native_recording_sink.h"
#include "third_party/blink/renderer/core/execution_context/execution_context.h"
#include "v8/include/v8-isolate.h"

namespace reb::recording_blink {

// V8Initializer::InitializeV8Common: the isolate exists, on its own thread.
// A worker is a dedicated worker until its global scope says otherwise.
inline void AttachIsolate(v8::Isolate* isolate, const bool main_thread) {
  NativeRecording::Get().AttachIsolate(isolate, main_thread
                                                    ? NativeRecordingThreadKind::kMain
                                                    : NativeRecordingThreadKind::kDedicatedWorker);
}

// WorkerThread::InitializeOnWorkerThread: the global scope of this thread's
// isolate exists, so its kind is known.
inline void NoteWorkerScope(blink::ExecutionContext* scope) {
  if (!scope) {
    return;
  }
  NativeRecordingThreadKind kind = NativeRecordingThreadKind::kDedicatedWorker;
  if (scope->IsSharedWorkerGlobalScope()) {
    kind = NativeRecordingThreadKind::kSharedWorker;
  } else if (scope->IsServiceWorkerGlobalScope()) {
    kind = NativeRecordingThreadKind::kServiceWorker;
  } else if (scope->IsAudioWorkletGlobalScope()) {
    kind = NativeRecordingThreadKind::kAudioWorklet;
  } else if (scope->IsWorkletGlobalScope()) {
    kind = NativeRecordingThreadKind::kWorklet;
  }
  NativeRecording::Get().NoteThreadKind(kind);
}

// WorkerBackingThread::ShutdownOnBackingThread, before the isolate is
// destroyed: the sink must be detached before it goes away.
inline void DetachIsolate(v8::Isolate* isolate) {
  NativeRecording::Get().DetachIsolate(isolate);
}

}  // namespace reb::recording_blink

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_RECORDING_BLINK_H_
