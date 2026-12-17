// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_RECORDING_SINK_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_RECORDING_SINK_H_

#include <cstdint>
#include <vector>

#include "base/component_export.h"
#include "base/files/file.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"

namespace v8 {
class Isolate;
}  // namespace v8

namespace reb {

// Which kind of thread an isolate belongs to. The numbers are the contract's
// `thread kind` (protocol/native-recording-stream-v1.md, "Shared ring").
enum class NativeRecordingThreadKind : std::uint32_t {
  kMain = 1,
  kDedicatedWorker = 2,
  kSharedWorker = 3,
  kServiceWorker = 4,
  kWorklet = 5,
  kAudioWorklet = 6,
};

struct NativeRecordingStats final {
  // Ring files this process holds, and how many of them a thread claimed.
  std::uint32_t rings = 0;
  std::uint32_t claimed = 0;
  // Threads that found no free ring, and threads whose stream V8 refused.
  std::uint32_t unserved = 0;
  std::uint32_t refused = 0;
  // Events copied into a thread's stream.
  std::uint64_t events_copied = 0;
};

// The renderer side of the complete recording
// (protocol/native-recording-stream-v1.md, "Shared ring").
//
// The recorder service creates one ring file for each thread that may run
// script and the browser sends them here before the page runs. A thread claims
// a free ring with one compare-and-swap in the file itself and becomes the
// producer of its stream. A thread that finds none says so in a ring its
// process holds and asks the browser for more. No thread waits for a message:
// the only wait is `MoreWords`, which waits on a word in the ring, only while
// `NativeProbeSink::IsCompleteRecording()` says so, and ends by giving up.
//
// Every function but `AddRings` runs on the thread of the isolate it names.
class COMPONENT_EXPORT(REB_NATIVE_PROBE_SINK) NativeRecording final {
 public:
  static NativeRecording& Get();

  NativeRecording(const NativeRecording&) = delete;
  NativeRecording& operator=(const NativeRecording&) = delete;

  // Takes the ring files the browser granted for `session_id` and maps them.
  // A ring that is not a ring of this version, of another session, or smaller
  // than its header says is refused and counted. Renderer main thread only:
  // it also attaches the main isolate, which waits for its ring.
  void AddRings(std::uint64_t session_id, std::vector<base::File> files);

  // Asks the browser for `count` more rings. Called by the thread that took the
  // last free ring below the low-water mark; it sends a message and waits for
  // nothing. Null removes it.
  using RingRequester = void (*)(std::uint32_t count);
  void SetRingRequester(RingRequester requester) noexcept;

  // The isolate of the calling thread exists. Called as early as Blink allows
  // (V8Initializer::InitializeV8Common). V8 keeps what the isolate recorded
  // since its creation and moves it into the stream when the sink is installed.
  // The main isolate attaches as soon as its rings arrive.
  void AttachIsolate(v8::Isolate* isolate, NativeRecordingThreadKind kind);

  // The calling thread's kind is known now (a worker creates its global scope
  // after its isolate). Updates the ring header.
  void NoteThreadKind(NativeRecordingThreadKind kind) noexcept;

  // The isolate of the calling thread goes away. Ends the stream with V8's own
  // stream_end record, detaches the sink before it is freed, and marks the ring
  // ended.
  void DetachIsolate(v8::Isolate* isolate);

  // A native event the calling thread emits, copied into its stream as an
  // `event` record, so the copy survives a dead browser or broker and its
  // place orders the event among the decisions. Does nothing for a thread
  // that has no stream. It does not allocate and never waits for the recorder
  // on its own: appending may need room, and that wait is the sink's.
  static void NoteEvent(const NativeProbeEvent& event) noexcept;

  [[nodiscard]] NativeRecordingStats stats() const noexcept;

  // Whether this process has made the state that holds its rings. It is made
  // when a ring first arrives or an isolate of a recording V8 first attaches,
  // and not before: a renderer that records nothing makes none of it.
  [[nodiscard]] static bool HasState() noexcept;

 private:
  NativeRecording() = default;
  ~NativeRecording() = default;
  friend class NativeRecordingState;
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_RECORDING_SINK_H_
