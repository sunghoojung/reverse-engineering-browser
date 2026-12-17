// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// The complete recording from the browser to the disk, end to end: the real
// recorder service as a separate process, the browser's relay
// (browser/native_recording_relay.cc) asking it for rings over its socket, the
// renderer's sink claiming them, V8's own stream writer filling them, and the
// real verifier reading what reached the disk. Chromium's process model, Mojo
// and the sandbox are the only parts that are not real here.

#pragma once

#ifdef NDEBUG
#error "These checks run their effects inside assert: build without NDEBUG."
#endif

#include <netinet/in.h>
#include <sys/un.h>

#include <condition_variable>

#include "brave/components/reverse_engineering_browser/browser/native_recording_relay.h"
#include "reb/local_ipc.hpp"
#include "reb/recording_verify.hpp"
#include "recording_process_support.hpp"
#include "recording_sink_tests.h"

namespace {
namespace recording_tests {

namespace rt = reb::recording::test;
using reb::NativeRecordingRelay;

void SetSwitches(const std::string& socket, const std::string& token) {
  base::CommandLine::ForCurrentProcess()->Set(
      {{"reb-recorder-socket", socket}, {"reb-broker-token-file", token}});
}

// Where the recorder binary is: a sibling of the folder the test binary would
// sit in (tests/recording_process_support.hpp finds programs that way).
void LocateRecorder() {
  const char* const path = std::getenv("REB_RECORDER_BINARY");
  assert(path != nullptr && "set REB_RECORDER_BINARY to the built reb-recorder");
  rt::self_path = rt::DirectoryOf(path) + "/tests/native-probe-admission";
  assert(rt::SiblingBinary("reb-recorder") == path);
}

// The relay starts a complete recording only with both switches the launcher
// passes, answers an invalid request without asking anyone, and never grants
// when it did not start.
void RecordingRelayNeedsItsSwitches() {
  NativeRecordingRelay& relay = NativeRecordingRelay::Get();
  base::CommandLine::ForCurrentProcess()->Set({});
  assert(!relay.StartSession(7) && !relay.active());
  base::CommandLine::ForCurrentProcess()->Set({{"reb-recorder-socket", "/nonexistent"}});
  assert(!relay.StartSession(7) && !relay.active());
  base::CommandLine::ForCurrentProcess()->Set({{"reb-broker-token-file", "/nonexistent"}});
  assert(!relay.StartSession(7) && !relay.active());

  const auto grant = relay.GrantRings(1, 1, 1);
  assert(grant.rings.empty() && grant.requested == 2);
  assert(relay.counters().grants_failed == 1 && relay.counters().grants == 0);

  // A recorder that is not there fails at once and is not asked again at once.
  SetSwitches("/nonexistent/recorder.sock", "/nonexistent/token");
  assert(relay.StartSession(7) && relay.active());
  const auto start = std::chrono::steady_clock::now();
  assert(relay.GrantRings(1, 1, 1).rings.empty());
  assert(relay.GrantRings(1, 1, 1).rings.empty());
  assert(std::chrono::steady_clock::now() - start < std::chrono::seconds(1));
  assert(relay.counters().grants_failed == 2);
  assert(relay.GrantRings(1, 0, 0).status == reb::recording::RecorderStatus::kInvalid);
  assert(relay.GrantRings(1, reb::recording::kMaxRingsPerGrant, 1).status ==
         reb::recording::RecorderStatus::kInvalid);
  relay.StopSession();
  assert(!relay.active() && relay.GrantRings(1, 1, 0).rings.empty());
  std::cout << "PASS recording relay: starts only with both switches, refuses an invalid request, "
               "and fails at once, once, when the recorder is not there\n";
}

// A recorder that takes the request and never answers costs the browser thread
// one bounded wait, then the relay stops asking until the session is started
// again; it never hangs the thread for good.
void RecordingRelayDoesNotWaitForeverForAStalledRecorder() {
  const rt::TempDirectory directory("stall");
  const std::string socket_path = directory.path() + "/stall.sock";
  const std::string token_path = directory.path() + "/token";
  reb::LocalIpcToken token{};
  std::string error;
  assert(reb::LoadOrCreateLocalIpcToken(token_path, token, error));
  const int listener = ::socket(AF_UNIX, SOCK_STREAM, 0);
  sockaddr_un address{};
  address.sun_family = AF_UNIX;
  std::copy(socket_path.begin(), socket_path.end(), address.sun_path);
  assert(::bind(listener, reinterpret_cast<const sockaddr*>(&address),
                static_cast<socklen_t>(sizeof(address))) == 0);
  assert(::listen(listener, 4) == 0);
  std::atomic<int> accepted{-1};
  std::thread server([&] { accepted = ::accept(listener, nullptr, nullptr); });

  NativeRecordingRelay& relay = NativeRecordingRelay::Get();
  SetSwitches(socket_path, token_path);
  assert(relay.StartSession(rt::kSessionId));
  auto start = std::chrono::steady_clock::now();
  assert(relay.GrantRings(1, 1, 1).rings.empty());
  const auto waited = std::chrono::steady_clock::now() - start;
  assert(waited > std::chrono::milliseconds(4000) && waited < std::chrono::seconds(8));
  start = std::chrono::steady_clock::now();
  assert(relay.GrantRings(1, 1, 1).rings.empty());
  assert(std::chrono::steady_clock::now() - start < std::chrono::milliseconds(500));
  assert(relay.counters().grants_failed == 2);
  server.join();
  if (accepted.load() >= 0) {
    ::close(accepted.load());
  }
  ::close(listener);
  relay.StopSession();
  std::cout << "PASS recording relay: a recorder that never answers costs one bounded wait\n";
}

// Two threads of one renderer record through rings the relay brought from the
// real recorder; the recorder stops; the verifier finds the recording whole.
void RecordingChainReachesTheDisk() {
  LocateRecorder();
  reb_test::SetRecordingFlag(true);
  const rt::TempDirectory directory("chain");
  const std::string recording = directory.path() + "/recording";
  rt::RecorderProcess recorder(recording, directory.path());
  NativeRecordingRelay& relay = NativeRecordingRelay::Get();
  SetSwitches(directory.path() + "/recorder.sock", directory.path() + "/token");
  assert(relay.StartSession(rt::kSessionId));

  NativeRecordingRelay::Grant grant = relay.GrantRings(7, 1, 1);
  assert(grant.status == reb::recording::RecorderStatus::kOk && grant.rings.size() == 2);
  assert(relay.counters().grants == 1 && relay.counters().rings_granted == 2);

  // The renderer is configured for the session the rings belong to.
  NativeProbeQueue queue;
  transport.Configure(rt::kSessionId, reb::kAllNativeProbeCategoryMask, kForever, false,
                      {&queue, sizeof(queue)}, 0, {}, {}, {}, false, true, false, true);
  transport.GrantRecordingRings(rt::kSessionId, std::move(grant.rings));

  // The main thread records events through the real sink. Its stream holds
  // the isolate's own words (the stream_begin and the entries below), the
  // copies of the events, and its end.
  constexpr int kMainEvents = 40;
  constexpr int kWorkerEvents = 25;
  v8::Isolate* const isolate = reb_test::NewIsolate(true, /*coverage=*/3);
  NativeRecording::Get().AttachIsolate(isolate, NativeRecordingThreadKind::kMain);
  assert(v8::IsNativeRecording(isolate));
  std::thread worker([&] {
    v8::Isolate* const worker_isolate = reb_test::NewIsolate(true, /*coverage=*/3);
    NativeRecording::Get().AttachIsolate(worker_isolate,
                                         NativeRecordingThreadKind::kDedicatedWorker);
    std::atomic<std::uint64_t> observed{0};
    for (int index = 0; index < kWorkerEvents; ++index) {
      observed = 0;
      Record(observed);
      const std::uint64_t entry[] = {static_cast<std::uint64_t>(index)};
      v8::AppendNativeRecord(worker_isolate, v8::NativeRecordKind::kJsFunction, 2, entry, 1);
    }
    NativeRecording::Get().DetachIsolate(worker_isolate);
    reb_test::DeleteIsolate(worker_isolate);
  });
  std::atomic<std::uint64_t> observed{0};
  std::vector<NativeProbeEvent> emitted;
  for (int index = 0; index < kMainEvents; ++index) {
    observed = 0;
    Record(observed);
    const std::uint64_t entry[] = {static_cast<std::uint64_t>(index), 1, 2, 3};
    v8::AppendNativeRecord(isolate, v8::NativeRecordKind::kJsFunction, 1, entry, 4);
    NativeProbeEvent event;
    while (queue.TryPop(event)) {
      // The worker's events come through the same queue; the main thread's carry
      // its own thread id in the real browser. Here keep every event in order.
      emitted.push_back(event);
    }
  }
  worker.join();
  NativeRecording::Get().DetachIsolate(isolate);
  reb_test::DeleteIsolate(isolate);
  NativeProbeEvent rest;
  while (queue.TryPop(rest)) {
    emitted.push_back(rest);
  }
  assert(emitted.size() == kMainEvents + kWorkerEvents);

  relay.ReleaseRings(7);
  relay.StopSession();
  transport.Disable();
  const int status = recorder.Stop();
  assert(status == 0);

  const reb::recording::VerifyReport report = reb::recording::VerifyRecording(recording);
  if (!report.complete()) {
    std::cerr << reb::recording::FormatReport(report);
  }
  assert(report.complete() && report.streams.size() == 2);
  const reb::recording::Manifest manifest = rt::ReadManifestFile(recording);
  assert(manifest.closed && manifest.streams.size() == 2);
  std::size_t main_events = 0;
  std::size_t worker_events = 0;
  for (const auto& stream : manifest.streams) {
    assert(stream.state == reb::recording::StreamState::kEnded && stream.discarded_words == 0);
    const Words words = rt::ReadStreamWords(recording, stream.stream);
    assert(words.size() == stream.words);
    std::size_t events = 0;
    std::size_t entries = 0;
    const std::vector<StreamRecord> records = Records(words);
    assert(!records.empty() && records.front().kind == kStreamBeginRecord &&
           records.back().kind == kStreamEndRecord);
    for (const StreamRecord& record : records) {
      if (record.kind == kEventRecord) {
        ++events;
        // Each copy is one of the events the queue carried, whole.
        bool found = false;
        for (const NativeProbeEvent& event : emitted) {
          found = found || record.body == EventWords(event);
        }
        assert(found);
      } else if (record.kind == kJsFunctionRecord) {
        ++entries;
      }
    }
    if (stream.thread_kind == static_cast<std::uint32_t>(rec::kThreadMain)) {
      main_events = events;
      assert(entries == kMainEvents);
    } else {
      assert(stream.thread_kind == static_cast<std::uint32_t>(rec::kThreadDedicatedWorker));
      worker_events = events;
      assert(entries == kWorkerEvents);
    }
  }
  assert(main_events == kMainEvents && worker_events == kWorkerEvents);
  std::cout << "PASS recording chain: relay, recorder process, sink, V8's writer and the verifier "
               "agree on two whole streams and every event\n";
}

}  // namespace recording_tests
}  // namespace
