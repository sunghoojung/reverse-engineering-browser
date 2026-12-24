// Component regression: real renderer sink, transport and queue. Chromium base,
// frame lookup, mapping and Mojo notification boundaries are narrow test stubs.
#include "chromium_stubs.h"

#include <sys/wait.h>
#include <unistd.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <bit>
#include <cassert>
#include <cerrno>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iostream>
#include <limits>
#include <memory>
#include <new>
#include <optional>
#include <span>
#include <string>
#include <string_view>
#include <thread>
#include <utility>
#include <vector>

#include "brave/components/reverse_engineering_browser/common/native_probe_queue.h"
#include "brave/components/reverse_engineering_browser/common/native_runtime_snapshot_queue.h"
#include "brave/components/reverse_engineering_browser/common/runtime_buffer_frame.h"
#include "brave/components/reverse_engineering_browser/renderer/native_probe_sink.h"
#include "brave/components/reverse_engineering_browser/renderer/native_probe_transport.h"
#include "reb/owned_vm_guest_sampler.hpp"
// clang-format off
// Leave these headers outside the sorted common-header block above.
#include "brave/components/reverse_engineering_browser/common/native_vm_finding.h"
#include "brave/components/reverse_engineering_browser/common/page_guest_dispatch.h"
#include "reb/wasm_dispatch.hpp"
#include "src/execution/isolate.h"
#include "src/wasm/reb-wasm-dispatch-skip.h"
#include "v8/include/v8-native-wasm-dispatch.h"
// clang-format on

std::atomic<std::uint64_t> allocations{0};
// Kept out of line: GCC 15 otherwise inlines free() into std::vector's destructor,
// sees it paired with operator new and fails -Werror=mismatched-new-delete.
[[gnu::noinline]] void* operator new(std::size_t size) {
  ++allocations;
  if (void* value = std::malloc(size)) {
    return value;
  }
  std::abort();
}
// libstdc++ asks for the buffer of a stable sort this way and returns it to the
// plain operator delete, so both must be the test's own.
[[gnu::noinline]] void* operator new(std::size_t size, const std::nothrow_t&) noexcept {
  ++allocations;
  return std::malloc(size);
}
[[gnu::noinline]] void operator delete(void* value) noexcept {
  std::free(value);
}
[[gnu::noinline]] void operator delete(void* value, std::size_t) noexcept {
  std::free(value);
}

namespace {
using reb::NativeProbeEvent;
using reb::NativeProbeQueue;
constexpr auto kRuntime = reb::NativeProbeCategory::kRuntime;
constexpr auto kForever = std::numeric_limits<std::uint64_t>::max();
auto& sink = reb::NativeProbeSink::Get();
auto& transport = reb::NativeProbeTransport::Get();

// The browser makes a new queue for every configuration, and ending a
// configuration ends its queue's numbering; a test that configures the same
// object again begins its numbering again and keeps what the ring holds.
void RenewQueue(NativeProbeQueue& queue) {
  transport.Disable();
  if (queue.SequencesRetired()) {
    queue.ReopenSequencesForTesting();
  }
}

void Configure(NativeProbeQueue& queue,
               std::uint64_t session = 42,
               std::uint64_t expires = kForever,
               std::uint64_t mask = reb::kAllNativeProbeCategoryMask,
               const bool capture_content = true) {
  RenewQueue(queue);
  transport.Configure(session, mask, expires, false, {&queue, sizeof(queue)}, 0, {}, {}, {}, false,
                      capture_content);
}
void Record(std::atomic<std::uint64_t>& observed) {
  sink.RecordApiCallOnce(kRuntime, "Math.acos", observed);
}
void Fill(NativeProbeQueue& queue) {
  for (std::size_t index = 0; index < reb::kNativeProbeQueueCapacity; ++index) {
    assert(queue.TryPush({}));
  }
}
std::size_t Drain(NativeProbeQueue& queue) {
  NativeProbeEvent event;
  std::size_t count = 0;
  while (queue.TryPop(event)) {
    ++count;
  }
  return count;
}
NativeProbeEvent One(NativeProbeQueue& queue) {
  NativeProbeEvent event;
  assert(queue.TryPop(event));
  NativeProbeEvent extra;
  assert(!queue.TryPop(extra));
  return event;
}
NativeProbeEvent Pop(NativeProbeQueue& queue) {
  NativeProbeEvent event;
  assert(queue.TryPop(event));
  return event;
}
std::string_view PayloadText(const NativeProbeEvent& event) {
  return {reinterpret_cast<const char*>(event.inline_payload.data()), event.header.payload_size};
}
reb::WasmDispatchOverflowPayload ReadDispatchOverflow(const NativeProbeEvent& event) {
  assert(event.header.type == reb::NativeProbeType::kWasmDispatchOverflow);
  assert(event.header.artifact_id == 0 && event.header.parent_event_id == 0);
  reb::WasmDispatchOverflowPayload value{};
  assert(reb::DecodeWasmDispatchOverflowPayload(
      std::span(event.inline_payload).first(event.header.payload_size), value));
  assert(reb::IsValidWasmDispatchOverflow(std::bit_cast<reb::EventRecord>(event)));
  return value;
}
reb::WasmIndirectOverflowPayload ReadIndirectOverflow(const NativeProbeEvent& event) {
  assert(event.header.type == reb::NativeProbeType::kWasmIndirectOverflow);
  assert(event.header.artifact_id == 0 && event.header.parent_event_id == 0);
  reb::WasmIndirectOverflowPayload value{};
  assert(reb::DecodeWasmIndirectOverflowPayload(
      std::span(event.inline_payload).first(event.header.payload_size), value));
  assert(reb::IsValidWasmIndirectOverflow(std::bit_cast<reb::EventRecord>(event)));
  return value;
}

void QueueMappingAndCanvasBurst() {
  NativeProbeQueue queue;
  constexpr std::size_t kOldQueueBytes = 393536;
  static_assert(sizeof(NativeProbeQueue) == 3146112);
  static_assert(reb::kNativeProbeQueueCapacity == 8192);
  assert(queue.IsValid());
  for (const std::size_t bytes : {kOldQueueBytes, sizeof(queue) - 1, sizeof(queue) + 64}) {
    RenewQueue(queue);
    transport.Configure(42, reb::kAllNativeProbeCategoryMask, kForever, false, {&queue, bytes});
    sink.RecordApiCall(reb::NativeProbeCategory::kCanvas, "canvas.getImageData");
    assert(Drain(queue) == 0 && queue.DroppedCount() == 0);
  }
  Configure(queue);
  constexpr std::size_t kSyntheticBurst = 4096;
  for (std::size_t index = 0; index < kSyntheticBurst; ++index) {
    sink.RecordApiCall(reb::NativeProbeCategory::kCanvas, "canvas.getImageData");
  }
  assert(queue.DroppedCount() == 0);
  NativeProbeEvent event;
  std::size_t accepted = 0;
  while (queue.TryPop(event)) {
    assert(event.header.category == reb::NativeProbeCategory::kCanvas);
    assert(event.header.type == reb::NativeProbeType::kApiCall);
    ++accepted;
  }
  assert(accepted == kSyntheticBurst);  // Canvas counts are not coalesced.
  transport.Disable();
  std::cout << "PASS exact queue mapping rejects legacy/wrong size; 4096 synthetic canvas calls "
               "retained\n";
}

void RecoveryAndSaturation() {
  NativeProbeQueue queue;
  Configure(queue);
  std::atomic<std::uint64_t> first{0};
  const auto notifications = reb::mojom::NativeProbeHost::notifications.load();
  Record(first);
  assert(reb::mojom::NativeProbeHost::notifications == notifications + 1);
  const auto initial = One(queue).header.sequence_number;
  Fill(queue);
  std::atomic<std::uint64_t> observed{0};
  constexpr unsigned kRejected = 10000;
  for (unsigned index = 0; index < kRejected; ++index) {
    Record(observed);
  }
  assert(queue.DroppedCount() == kRejected);
  assert((observed.load() & 1U) == 1);  // Failure watermark, eligible to retry.
  assert(Drain(queue) == reb::kNativeProbeQueueCapacity);
  Record(observed);
  const auto recovered = One(queue);
  assert(recovered.header.sequence_number == initial + kRejected + 1);
  assert(recovered.header.session_id == 42);
  assert(sink.CanAdmitEvent(recovered, observed.load()));
  auto wrong_session = recovered;
  ++wrong_session.header.session_id;
  assert(!sink.CanAdmitEvent(wrong_session, observed.load()));
  assert(!sink.CanAdmitEvent(recovered, observed.load() - 1));
  assert(!sink.CanAdmitEvent(recovered, observed.load() - 2));
  auto wrong_category = recovered;
  wrong_category.header.category = reb::NativeProbeCategory::kUnknown;
  assert(!sink.CanAdmitEvent(wrong_category, observed.load()));
  for (unsigned index = 0; index < kRejected; ++index) {
    Record(observed);
  }
  assert(Drain(queue) == 0 && queue.DroppedCount() == kRejected);
  // Admission also succeeds with the existing coalesced notification pending.
  std::atomic<std::uint64_t> another{0};
  Record(another);
  Record(another);
  One(queue);
  assert(reb::mojom::NativeProbeHost::notifications == notifications + 1);
  queue.ClearNotificationPending();
  std::atomic<std::uint64_t> after_clear{0};
  Record(after_clear);
  One(queue);
  assert(reb::mojom::NativeProbeHost::notifications == notifications + 2);
  transport.Disable();
  std::cout << "PASS full ring: 10000 counted drops, sequence gap, recovery and dedup\n";
}

void ConcurrentSameSite() {
  NativeProbeQueue queue;
  Configure(queue);
  std::atomic<std::uint64_t> observed{0};
  auto run = [&] {
    std::atomic<bool> start{false};
    std::vector<std::thread> threads;
    for (unsigned index = 0; index < 16; ++index) {
      threads.emplace_back([&] {
        while (!start.load()) {
          std::this_thread::yield();
        }
        for (unsigned call = 0; call < 4000; ++call) {
          Record(observed);
        }
      });
    }
    start = true;
    for (auto& thread : threads) {
      thread.join();
    }
  };
  run();
  One(queue);
  assert(queue.DroppedCount() == 0);
  // New configuration permits a fresh claim, even with the same session ID.
  Configure(queue);
  Fill(queue);
  run();
  assert(queue.DroppedCount() > 0 && queue.DroppedCount() <= 64000);
  assert(Drain(queue) == reb::kNativeProbeQueueCapacity);
  run();
  One(queue);
  transport.Disable();
  std::cout << "PASS 16 concurrent same-site callers, empty/full/recovered rings\n";
}

std::atomic<bool> entered{false};
std::atomic<bool> resume{false};
void PauseAtFrame() {
  entered = true;
  while (!resume.load()) {
    std::this_thread::yield();
  }
}
void ExpireAtFrame() {
  base::test_now_ns = 1000;
}

void ConfigurationRaces() {
  for (unsigned mode = 0; mode < 4; ++mode) {
    NativeProbeQueue old_queue;
    NativeProbeQueue new_queue;
    Configure(old_queue);
    std::atomic<std::uint64_t> observed{0};
    entered = false;
    resume = false;
    std::thread old([&] {
      blink::test_frame_hook = &PauseAtFrame;
      Record(observed);
    });
    while (!entered.load()) {
      std::this_thread::yield();
    }
    transport.Disable();
    const auto old_claim = observed.load();
    std::uint64_t new_claim = 0;
    if (mode != 0) {
      Configure(new_queue, mode == 3 ? 43 : 42);
      if (mode == 2) {
        Fill(new_queue);
      }
      Record(observed);
      new_claim = observed.load();
      assert(new_claim > old_claim);
    }
    resume = true;
    old.join();
    assert(Drain(old_queue) == 0 && old_queue.DroppedCount() == 0);
    if (mode == 0) {
      assert(observed == old_claim - 1);
      Configure(new_queue);
      Record(observed);
      One(new_queue);
    } else {
      // The rejected old call cannot erase a newer accepted or failed claim.
      assert(observed == new_claim);
      if (mode == 2) {
        assert(new_queue.DroppedCount() == 1);
        assert(Drain(new_queue) == reb::kNativeProbeQueueCapacity);
        Record(observed);
      }
      const auto event = One(new_queue);
      assert(event.header.session_id == (mode == 3 ? 43U : 42U));
      Record(observed);
      assert(Drain(new_queue) == 0);
    }
    transport.Disable();
  }
  std::cout << "PASS paused claim races: disable, same/new session, newer failed claim\n";
}

void CanvasCreatorAdmission() {
  NativeProbeQueue queue;
  RenewQueue(queue);
  transport.Configure(42, reb::kAllNativeProbeCategoryMask, kForever, true,
                      {&queue, sizeof(queue)});
  Fill(queue);
  const auto before = reb::mojom::NativeProbeHost::artifacts.load();
  sink.RecordCanvasToDataUrl("data:image/png;base64,AAAA");
  assert(queue.DroppedCount() == 1);
  assert(reb::mojom::NativeProbeHost::artifacts == before);
  assert(Drain(queue) == reb::kNativeProbeQueueCapacity);
  sink.RecordCanvasToDataUrl("data:image/png;base64,AAAA");
  assert(One(queue).header.category == reb::NativeProbeCategory::kCanvas);
  assert(reb::mojom::NativeProbeHost::artifacts == before + 1);
  transport.Disable();
  std::cout << "PASS Canvas artifact requires admitted creator metadata\n";
}

void RuntimeCreatorAdmission() {
  NativeProbeQueue queue;
  Configure(queue);
  std::array<std::uint8_t, 32> bytes{};
  const std::string_view text = "function vm(){while(pc<n){switch(op){case 1:return;}}}";
  const std::vector<std::uint8_t> source(text.begin(), text.end());
  const reb::NativeRuntimeScript script{9, false, source};
  const auto before = reb::mojom::NativeProbeHost::artifacts.load();
  Fill(queue);
  for (unsigned index = 0; index < 32; ++index) {
    sink.CaptureRuntimeTypedArray(7, 8, "fixture://owned/vm.js", bytes, script);
  }
  assert(queue.DroppedCount() == 32);
  assert(reb::mojom::NativeProbeHost::artifacts == before);
  assert(sink.RuntimeScriptSourceNeeded(7, 9));
  assert(Drain(queue) == reb::kNativeProbeQueueCapacity);
  // No refused capture counts as sent, so the first admitted one is. Far more
  // distinct contents than any earlier count limit all go.
  constexpr std::size_t kSnapshots = 2000;
  for (std::size_t index = 0; index < kSnapshots; ++index) {
    bytes[0] = static_cast<std::uint8_t>(index);
    bytes[1] = static_cast<std::uint8_t>(index >> 8U);
    sink.CaptureRuntimeTypedArray(7, 8, "fixture://owned/vm.js", bytes, script);
    assert(One(queue).header.type == reb::NativeProbeType::kApiCall);
  }
  assert(reb::mojom::NativeProbeHost::artifacts == before + kSnapshots);
  assert(!sink.RuntimeScriptSourceNeeded(7, 9));
  // Every one of them is remembered, so no repeat is sent.
  for (std::size_t index = 0; index < kSnapshots; ++index) {
    bytes[0] = static_cast<std::uint8_t>(index);
    bytes[1] = static_cast<std::uint8_t>(index >> 8U);
    sink.CaptureRuntimeTypedArray(7, 8, "fixture://owned/vm.js", bytes, script);
  }
  assert(Drain(queue) == 0);
  assert(reb::mojom::NativeProbeHost::artifacts == before + kSnapshots);
  // A new configuration remembers none of them.
  Configure(queue, 43);
  assert(sink.RuntimeScriptSourceNeeded(7, 9));
  sink.CaptureRuntimeTypedArray(7, 8, "fixture://owned/vm.js", bytes, script);
  assert(One(queue).header.type == reb::NativeProbeType::kApiCall);
  assert(reb::mojom::NativeProbeHost::artifacts == before + kSnapshots + 1);
  transport.Disable();
  std::cout << "PASS runtime artifact requires creator admission; full-ring retries preserve "
               "source; 2000 distinct buffers sent once each and forgotten on reconfiguration\n";
}

void RuntimeScriptProvenance() {
  NativeProbeQueue queue;
  const auto& gate = sink.RuntimeBufferGate();
  Configure(queue, 42, kForever,
            reb::kAllNativeProbeCategoryMask &
                ~reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kVm));
  assert(gate.load() == 0);
  Configure(queue);
  assert(gate.load() == 1);
  std::array<std::uint8_t, 32> bytes{};
  constexpr std::array<std::uint8_t, 4> source{'v', 'm', '(', ')'};
  const auto before = reb::mojom::NativeProbeHost::artifacts.load();
  sink.CaptureRuntimeTypedArray(7, 8, "fixture://owned/script.js", bytes, {});
  const auto failed = One(queue);
  assert(failed.header.type == reb::NativeProbeType::kArtifactCaptureFailed);
  const std::string reason(reinterpret_cast<const char*>(failed.inline_payload.data()),
                           failed.header.payload_size);
  assert(reason == "allocating_script_unavailable");
  assert(reb::mojom::NativeProbeHost::artifacts == before);
  reb::NativeRuntimeScript script{9, true, source};
  assert(sink.RuntimeScriptSourceNeeded(7, 9));
  sink.CaptureRuntimeTypedArray(7, 8, "fixture://owned/script.js", bytes, script);
  assert(One(queue).header.type == reb::NativeProbeType::kApiCall);
  assert(reb::mojom::NativeProbeHost::artifacts == before + 1);
  assert(!sink.RuntimeScriptSourceNeeded(7, 9));
  assert(sink.RuntimeScriptSourceNeeded(10, 9));
  script.source = {};
  bytes[0] = 1;
  sink.CaptureRuntimeTypedArray(7, 8, "fixture://owned/script.js", bytes, script);
  One(queue);
  assert(reb::mojom::NativeProbeHost::artifacts == before + 2);
  Configure(queue, 43);
  assert(sink.RuntimeScriptSourceNeeded(7, 9));
  script.capture_generation = sink.RuntimeCaptureGeneration();
  Configure(queue, 44);
  script.source = source;
  sink.CaptureRuntimeTypedArray(7, 8, "fixture://owned/script.js", bytes, script);
  assert(Drain(queue) == 0);
  transport.Disable();
  assert(gate.load() == 0);
  const auto allocation_count = allocations.load();
  const auto clock_reads = base::test_clock_reads.load();
  assert(sink.RuntimeCaptureGeneration() == 0);
  assert(base::test_clock_reads == clock_reads);
  sink.CaptureRuntimeTypedArray(7, 8, "fixture://owned/script.js", bytes, script);
  assert(allocations == allocation_count && Drain(queue) == 0);
  std::cout << "PASS runtime script provenance, missing source, context/session isolation, "
               "buffer gate and inactive path\n";
}

std::string captured_runtime_url;
bool CaptureRuntimeMetadata(reb::NativeArtifactKind,
                            reb::NativeArtifactCaptureOrigin,
                            std::uint64_t,
                            std::uint64_t,
                            std::uint64_t,
                            std::string_view url,
                            std::span<const std::uint8_t>,
                            const reb::NativeRuntimeScript&,
                            std::uint64_t) noexcept {
  captured_runtime_url = url;
  return true;
}
reb::NativeProbeEmitStatus AcceptRuntimeEvent(const NativeProbeEvent&, std::uint64_t) noexcept {
  return reb::NativeProbeEmitStatus::kAdmitted;
}

void RuntimeKeepList() {
  using Observation = reb::NativeRuntimeScriptObservation;
  NativeProbeQueue queue;
  Configure(queue);
  const auto generation = sink.RuntimeCaptureGeneration();
  std::array<std::uint8_t, 256> bytes{};
  constexpr std::array<std::uint8_t, 4> source{'v', 'm', '(', ')'};
  reb::NativeRuntimeScript script{11, false, source};
  const auto before = reb::mojom::NativeProbeHost::artifacts.load();
  const auto capture = [&](std::size_t size = 32) {
    sink.CaptureRuntimeTypedArray(7, 8, "fixture://owned/script.js", std::span(bytes).first(size),
                                  script);
  };
  // A large allocation alone is not evidence; rejected values do not use the cap.
  for (unsigned i = 0; i < 32; ++i)
    capture(256);
  const auto rejected = One(queue);
  assert(rejected.header.type == reb::NativeProbeType::kArtifactCaptureFailed);
  assert(std::string(reinterpret_cast<const char*>(rejected.inline_payload.data()),
                     rejected.header.payload_size) == "runtime_buffer_no_vm_signal");
  assert(reb::mojom::NativeProbeHost::artifacts == before);
  assert(
      sink.RegisterRuntimeScriptObservation(generation, 7, 11, Observation::kCapturedVmCandidate));
  capture(31);
  assert(Drain(queue) == 0);
  capture();
  One(queue);
  script.script_id = 12;
  assert(sink.RegisterRuntimeScriptObservation(generation, 7, 12, Observation::kCapturedLikelyVm));
  capture();
  One(queue);
  script.script_id = 13;
  script.is_eval = true;
  capture();
  One(queue);
  script.script_id = 14;
  script.is_eval = false;
  assert(
      sink.RegisterRuntimeScriptObservation(generation, 7, 14, Observation::kStaticDispatchLoop));
  capture(255);
  assert(Drain(queue) == 0);
  capture(256);
  One(queue);
  // A script that fills the same buffer again is represented by the copy this
  // thread sent, however often: it records nothing and spends no snapshot.
  for (unsigned i = 0; i < 1000; ++i)
    capture(256);
  assert(Drain(queue) == 0);
  // Another script's buffer is its own, whatever it holds.
  script.script_id = 12;
  capture(256);
  One(queue);
  script.script_id = 14;
  // Same numeric script in another context is not the observed script.
  sink.CaptureRuntimeTypedArray(99, 8, "fixture://owned/script.js", bytes, script);
  assert(Drain(queue) == 0);
  const std::size_t sent = 5;
  for (std::size_t i = sent; i < 2000; ++i) {
    bytes[0] = static_cast<std::uint8_t>(i);
    bytes[1] = static_cast<std::uint8_t>(i >> 8U);
    capture(256);
  }
  assert(Drain(queue) == 2000 - sent);
  assert(reb::mojom::NativeProbeHost::artifacts == before + 2000);
  Configure(queue, 43);
  assert(
      !sink.RegisterRuntimeScriptObservation(generation, 7, 14, Observation::kStaticDispatchLoop));
  capture(256);
  assert(Drain(queue) == 1);
  script.is_eval = true;
  sink.SetEmitters(&AcceptRuntimeEvent, &CaptureRuntimeMetadata, 44,
                   reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kVm), kForever);
  captured_runtime_url.clear();
  // Each name below labels its own buffer: a repeat would not be sent.
  const auto next = [&] { ++bytes[1]; };
  sink.CaptureRuntimeTypedArray(7, 8, "", bytes, script);
  assert(captured_runtime_url == "script://14");
  next();
  sink.CaptureRuntimeTypedArray(7, 8, "https://user:password@owned.test/vm.js?token=secret#private",
                                bytes, script);
  assert(captured_runtime_url == "https://owned.test/vm.js");
  captured_runtime_url.clear();
  next();
  sink.CaptureRuntimeTypedArray(7, 8, "blob:https://user:password@host/id?token=1#private", bytes,
                                script);
  assert(captured_runtime_url == "blob:https://host/id");
  captured_runtime_url.clear();
  next();
  sink.CaptureRuntimeTypedArray(7, 8, "BLOB:http://host/worker.js", bytes, script);
  assert(captured_runtime_url == "blob:http://host/worker.js");
  // A page can label its script with any text. A label that is not a plain
  // page URL is never stored, and its buffer is named by the script's id.
  for (const std::string_view unsafe :
       {"DATA:text/javascript,secret", "JAVASCRIPT:secret", "//user:password@host/path",
        "https:user:password@host/path", "data://source-code", "blob:file://host/id",
        "blob:blob:https://host/id", "script://source-text", "script://14/extra", "vm.js",
        "webpack-internal:///./vm.js", "two words"}) {
    next();
    captured_runtime_url.clear();
    sink.CaptureRuntimeTypedArray(7, 8, unsafe, bytes, script);
    assert(captured_runtime_url == "script://14");
  }
  // The browser's and extensions' own scripts are not page evidence.
  for (const std::string_view browser_owned :
       {"chrome://newtab/app.js", "CHROME-UNTRUSTED://frame/a.js", "chrome-extension://id/c.js",
        "brave://newtab/app.js", "devtools://devtools/a.js", "extensions::utils", "v8/LoadTimes"}) {
    next();
    captured_runtime_url.clear();
    sink.CaptureRuntimeTypedArray(7, 8, browser_owned, bytes, script);
    assert(captured_runtime_url.empty());
  }
  // However much content a thread has hashed, a repeat is not sent again.
  const std::vector<std::uint8_t> large(64U * 1024U * 1024U);
  const auto sends_large = [&] {
    captured_runtime_url.clear();
    sink.CaptureRuntimeTypedArray(7, 8, "fixture://owned/script.js", large, script);
    return !captured_runtime_url.empty();
  };
  assert(sends_large());
  for (unsigned i = 0; i < 6; ++i)
    assert(!sends_large());
  sink.ReleaseArtifactCredit(large.size());
  const auto active_generation = sink.RuntimeCaptureGeneration();
  transport.Disable();
  assert(sink.RuntimeCaptureGeneration() == 0);
  assert(!sink.RegisterRuntimeScriptObservation(active_generation, 7, 1,
                                                Observation::kCapturedVmCandidate));
  std::cout
      << "PASS runtime keep-list three rows, floor, repeats, no count cap, exact scope, stale "
         "observations and sanitized URL\n";
}

reb::RuntimeBufferFrameFact Fact(const bool builtin,
                                 const bool javascript,
                                 const bool script,
                                 const bool source_is_string,
                                 const int script_id) {
  return {builtin, javascript, script, source_is_string, script_id};
}

void RuntimeBufferFrameSelection() {
  const auto authored = Fact(false, true, true, true, 9);
  const auto builtin = Fact(true, true, true, true, 1);
  const auto wasm = Fact(false, false, false, false, 0);
  const auto bare = Fact(false, true, false, false, 4);
  const auto empty_source = Fact(false, true, true, false, 5);
  const auto zero_id = Fact(false, true, true, true, 0);

  const reb::RuntimeBufferFrameFact constructor_then_caller[] = {builtin, authored};
  const std::uint8_t two_frames[] = {1, 1};
  const auto caller = reb::SelectRuntimeBufferFrame(constructor_then_caller, two_frames);
  assert(caller.found() && caller.frame == 1 && caller.summary == 0);

  const reb::RuntimeBufferFrameFact inlined[] = {builtin, authored};
  const std::uint8_t one_frame[] = {2};
  const auto outer = reb::SelectRuntimeBufferFrame(inlined, one_frame);
  assert(outer.found() && outer.frame == 0 && outer.summary == 1);

  const reb::RuntimeBufferFrameFact skipped[] = {wasm, bare, empty_source, zero_id, authored};
  const std::uint8_t five[] = {1, 1, 1, 1, 1};
  const auto fifth = reb::SelectRuntimeBufferFrame(skipped, five);
  assert(fifth.found() && fifth.frame == 4 && fifth.summary == 0);

  std::array<reb::RuntimeBufferFrameFact, 33> deep{};
  std::array<std::uint8_t, 33> counts{};
  counts.fill(1);
  deep[31] = authored;
  const auto at_limit =
      reb::SelectRuntimeBufferFrame(deep, std::span(counts).first(reb::kRuntimeBufferFrameLimit));
  assert(at_limit.found() && at_limit.frame == 31 && at_limit.summary == 0);
  deep[31] = {};
  deep[32] = authored;
  const auto past_limit = reb::SelectRuntimeBufferFrame(deep, counts);
  assert(!past_limit.found());

  std::array<reb::RuntimeBufferFrameFact, 33> inlines{};
  inlines[32] = authored;
  const std::uint8_t wide[] = {33};
  const auto outermost = reb::SelectRuntimeBufferFrame(inlines, wide);
  assert(outermost.found() && outermost.frame == 0 && outermost.summary == 32);

  const reb::RuntimeBufferFrameFact one[] = {authored};
  const std::uint8_t broken[] = {2};
  assert(!reb::SelectRuntimeBufferFrame(one, broken).found());
  std::cout << "PASS runtime buffer frame selection for builtins, outer summaries and the 32-frame "
               "limit\n";
}

void RuntimeSourceFeed() {
  NativeProbeQueue queue;
  Configure(queue, 77);
  std::array<std::uint8_t, 256> buffer{};
  const auto before = reb::mojom::NativeProbeHost::artifacts.load();
  std::uint64_t script_id = 30;
  const auto capture = [&](const std::string_view source, const std::size_t size) {
    const std::vector<std::uint8_t> owned(source.begin(), source.end());
    const reb::NativeRuntimeScript script{script_id, false, owned};
    sink.CaptureRuntimeTypedArray(7, 8, "fixture://owned/script.js", std::span(buffer).first(size),
                                  script);
    ++script_id;
  };
  const auto payload = [](const NativeProbeEvent& event) {
    return std::string(reinterpret_cast<const char*>(event.inline_payload.data()),
                       event.header.payload_size);
  };

  capture("var hidden=\"while(i<n){switch(op){}}\";", 256);
  const auto rejected = One(queue);
  assert(rejected.header.type == reb::NativeProbeType::kArtifactCaptureFailed);
  assert(payload(rejected) == "runtime_buffer_no_vm_signal");
  assert(reb::mojom::NativeProbeHost::artifacts == before);

  std::string overflow =
      "function vm(){var pc=0;while(pc<program.length){switch(program[pc++]){case "
      "1:stack.push(1);return;}}}";
  for (unsigned index = 0; index < 256; ++index) {
    overflow += "function p(){return 1;}";
  }
  capture(overflow, 32);
  assert(Drain(queue) == 0);
  capture("function broken(){while(i<n){switch(op){}}", 32);
  capture("function add(a,b){return a+b;}", 256);
  capture("function a(){while(false){}} function b(){switch(0){default:break;}}", 256);
  capture("function commented(){/* while(i<n){switch(op){}} */ return 1;}", 256);
  assert(Drain(queue) == 0);
  assert(reb::mojom::NativeProbeHost::artifacts == before);

  capture("instructionPointer++;", 32);
  assert(One(queue).header.type == reb::NativeProbeType::kApiCall);
  capture("while(i<n){switch(op){}}", 32);
  assert(One(queue).header.type == reb::NativeProbeType::kApiCall);
  capture(
      "function vm(){var pc=0;while(pc<program.length){switch(program[pc++]){case "
      "1:stack.push(1);return;}}}",
      32);
  assert(One(queue).header.type == reb::NativeProbeType::kApiCall);
  const auto likely_id = script_id - 1U;
  reb::NativeRuntimeScript again{likely_id, false, {}};
  buffer[0] = 1;
  sink.CaptureRuntimeTypedArray(7, 8, "fixture://owned/script.js", std::span(buffer).first(32),
                                again);
  assert(One(queue).header.type == reb::NativeProbeType::kApiCall);
  capture(
      "var vm=(pc)=>{while(pc<program.length){switch(program[pc++]){case "
      "1:stack.push(1);return;}}};",
      32);
  assert(One(queue).header.type == reb::NativeProbeType::kApiCall);
  capture(
      "var vm=pc=>{while(pc<program.length){switch(program[pc++]){case 1:stack.push(1);return;}}};",
      32);
  assert(One(queue).header.type == reb::NativeProbeType::kApiCall);
  capture(
      "function vm(op){const n=program.length/2;const re=/[{]/;"
      "while(n<op){switch(op){case 1:stack=1;return 1;}}}",
      32);
  assert(One(queue).header.type == reb::NativeProbeType::kApiCall);
  const std::string_view unrelated{"function add(a,b){return a+b;}"};
  const std::vector<std::uint8_t> unrelated_bytes(unrelated.begin(), unrelated.end());
  const reb::NativeRuntimeScript other_context{likely_id, false, unrelated_bytes};
  sink.CaptureRuntimeTypedArray(99, 8, "fixture://owned/script.js", std::span(buffer).first(32),
                                other_context);
  assert(Drain(queue) == 0);
  assert(reb::mojom::NativeProbeHost::artifacts == before + 7);

  const auto generation = sink.RuntimeCaptureGeneration();
  const std::string_view regex_source =
      "function vm(op){const n=program.length/2;const re=/[{]/;"
      "while(n<op){switch(op){case 1:stack=1;return 1;}}}";
  const std::vector<std::uint8_t> regex_bytes(regex_source.begin(), regex_source.end());
  assert(!sink.RuntimeScriptSourceNoted(generation, 7, 90));
  assert(sink.NoteRuntimeScriptSource(generation, 7, 90, regex_bytes));
  assert(sink.RuntimeScriptSourceNoted(generation, 7, 90));
  assert(sink.NoteRuntimeScriptSource(generation, 7, 90, regex_bytes));
  assert(sink.RuntimeBufferHasSignal(generation, 7, 8, 32, 90, false));
  assert(!sink.RuntimeScriptNoteAccepts(generation, 7, 90));
  assert(Drain(queue) == 0);

  const std::string_view plain{"function add(a,b){return a+b;}"};
  const std::vector<std::uint8_t> plain_bytes(plain.begin(), plain.end());
  assert(!sink.NoteRuntimeScriptSource(generation, 7, 91, plain_bytes));
  assert(sink.RuntimeScriptSourceNoted(generation, 7, 91));
  assert(!sink.NoteRuntimeScriptSource(generation, 7, 91, plain_bytes));
  assert(!sink.RuntimeBufferHasSignal(generation, 7, 8, 32, 91, false));
  // This generation already reported the missing signal. A later plain script
  // stays rejected without a second failure event or artifact.
  assert(Drain(queue) == 0);
  assert(reb::mojom::NativeProbeHost::artifacts == before + 7);

  const std::string_view cut_source =
      "function vm(){while(pc<program.length){switch(program[pc++]){case "
      "1:stack.push(1);return;}}} function rest(){";
  const std::vector<std::uint8_t> cut_bytes(cut_source.begin(), cut_source.end());
  assert(!sink.NoteRuntimeScriptSource(generation, 7, 92, cut_bytes, false));
  assert(sink.RuntimeScriptSourceNoted(generation, 7, 92));
  assert(!sink.RuntimeBufferHasSignal(generation, 7, 8, 32, 92, false));
  assert(sink.NoteRuntimeScriptSource(generation, 7, 93, cut_bytes, true));
  assert(sink.RuntimeBufferHasSignal(generation, 7, 8, 32, 93, false));

  const auto admit = [&](const std::uint64_t id, const std::string_view source) {
    const std::vector<std::uint8_t> bytes(source.begin(), source.end());
    assert(sink.NoteRuntimeScriptSource(generation, 7, id, bytes));
    assert(sink.RuntimeBufferHasSignal(generation, 7, 8, 32, id, false));
  };
  admit(94, "function vm(){if(ok)/[{]/;while(pc<n){switch(op){case 1:stack.push(1);return;}}}");
  admit(95, "function vm(){const n=pc++ /2;while(n<op){switch(op){case 1:stack=1;return 1;}}}");
  admit(
      96,
      "function vm(){const n=function(){return 1} /2;while(n<op){switch(op){case 1:stack=1;return "
      "1;}}}");
  admit(98, "function vm(){const n=pc + /[{]/;while(n<op){switch(op){case 1:stack=1;return 1;}}}");
  admit(99, "function vm(){return + /[{]/;while(pc<n){switch(op){case 1:stack.push(1);return;}}}");
  admit(100, "function vm(){const n=(a+b)/2;while(n<op){switch(op){case 1:stack=1;return 1;}}}");
  admit(101,
        "function vm(){const n='8' / 2;while(pc<n){switch(op){case 1:stack.push(1);return;}}}");
  admit(102,
        "function vm(){const n=`8` / 2;while(pc<n){switch(op){case 1:stack.push(1);return;}}}");
  admit(103, "function vm(){if(ok){} /[{]/;while(pc<n){switch(op){case 1:stack.push(1);return;}}}");
  admit(104,
        "function vm(){const n=({value:8}) / 2;while(pc<n){switch(op){case "
        "1:stack.push(1);return;}}}");
  admit(105,
        "function vm(){const n=obj.return / 2;while(pc<n){switch(op){case "
        "1:stack.push(1);return;}}}");
  admit(106,
        "function vm(){const n=/[\\/{}]/.test('x');while(pc<n){switch(op){case "
        "1:stack.push(1);return;}}}");
  admit(107,
        "function vm(){const n=pc - /[{]/;while(pc<n){switch(op){case 1:stack.push(1);return;}}}");
  admit(108,
        "function vm(){const n=8 / /* /[{]/ */ 2;while(pc<n){switch(op){case "
        "1:stack.push(1);return;}}}");
  admit(
      109,
      "function vm(){const n=class {} / 2;while(pc<n){switch(op){case 1:stack.push(1);return;}}}");
  admit(110,
        "function vm(){try{} catch{} /[{]/;while(pc<n){switch(op){case 1:stack.push(1);return;}}}");
  admit(111,
        "function vm(){async function a(){} /[{]/;while(pc<n){switch(op){case "
        "1:stack.push(1);return;}}}");
  admit(112, "function vm(){label:{} /[{]/;while(pc<n){switch(op){case 1:stack.push(1);return;}}}");
  admit(113,
        "function vm(){const n=class extends (class {}){} / 2;while(pc<n){switch(op){case "
        "1:stack.push(1);return;}}}");
  admit(114,
        "function vm(){const n=class extends (function(){return class {}})(){} / "
        "2;while(pc<n){switch(op){case 1:stack.push(1);return;}}}");
  assert(Drain(queue) == 0);
  assert(reb::mojom::NativeProbeHost::artifacts == before + 7);

  // VM-looking text in non-code tokens must not create a signal either.
  const std::array<std::string_view, 4> lexical_negatives = {
      "const re=/instructionPointer/;",
      "function plain(){const n=pc + /instructionPointer/;}",
      "function plain(){if(ok){} /instructionPointer/;}",
      "function plain(){const n=`instructionPointer`;}",
  };
  std::uint64_t negative_id = 200;
  for (const auto source : lexical_negatives) {
    const std::vector<std::uint8_t> bytes(source.begin(), source.end());
    assert(!sink.NoteRuntimeScriptSource(generation, 7, negative_id, bytes));
    assert(!sink.RuntimeBufferHasSignal(generation, 7, 8, 32, negative_id, false));
    ++negative_id;
  }
  assert(Drain(queue) == 0);

  assert(sink.RuntimeScriptNoteAccepts(generation, 7, 97));
  assert(!sink.RememberRuntimeScriptMiss(generation, 7, 97));
  assert(sink.RuntimeScriptSourceNoted(generation, 7, 97));
  assert(!sink.RuntimeScriptNoteAccepts(generation, 7, 97));
  assert(!sink.RuntimeBufferHasSignal(generation, 7, 8, 32, 97, false));

  assert(payload(One(queue)) == "runtime_script_classification_unavailable");

  Configure(queue, 79);
  const auto fresh = sink.RuntimeCaptureGeneration();
  const std::vector<std::uint8_t> closed{'v', 'a', 'r', ' ', 'x', '=', '1', ';'};
  for (std::uint64_t id = 1; id <= 64; ++id) {
    assert(sink.RuntimeScriptNoteAccepts(fresh, 7, id));
    assert(!sink.NoteRuntimeScriptSource(fresh, 7, id, closed));
    assert(sink.RuntimeScriptSourceNoted(fresh, 7, id));
    assert(!sink.RuntimeScriptNoteAccepts(fresh, 7, id));
    // A retained negative never reconverts or rescans.
    for (unsigned repeat = 0; repeat < 8; ++repeat) {
      assert(!sink.NoteRuntimeScriptSource(fresh, 7, id, regex_bytes));
    }
  }
  // A later real VM is classified however many scripts came before it, and no
  // earlier answer is forgotten.
  for (std::uint64_t id = 65; id <= 2000; ++id) {
    assert(sink.RuntimeScriptNoteAccepts(fresh, 7, id));
    assert(!sink.NoteRuntimeScriptSource(fresh, 7, id, closed));
  }
  assert(sink.RuntimeScriptNoteAccepts(fresh, 7, 2001));
  assert(sink.NoteRuntimeScriptSource(fresh, 7, 2001, regex_bytes));
  assert(sink.RuntimeBufferHasSignal(fresh, 7, 8, 32, 2001, false));
  assert(sink.RuntimeScriptSourceNoted(fresh, 7, 1));
  assert(Drain(queue) == 0);
  // The table is bounded by memory. Past it a new script is named, not guessed.
  for (std::uint64_t id = 2002; id <= reb::kRuntimeObservedScripts; ++id) {
    assert(sink.RegisterRuntimeScriptObservation(
        fresh, 7, id, reb::NativeRuntimeScriptObservation::kStaticDispatchLoop));
  }
  const std::uint64_t past = reb::kRuntimeObservedScripts + 1U;
  assert(!sink.RuntimeScriptNoteAccepts(fresh, 7, past));
  assert(!sink.NoteRuntimeScriptSource(fresh, 7, past, regex_bytes));
  assert(!sink.RegisterRuntimeScriptObservation(
      fresh, 7, past, reb::NativeRuntimeScriptObservation::kCapturedVmCandidate));
  Fill(queue);
  assert(!sink.RuntimeBufferHasSignal(fresh, 7, 8, 32, past, false));
  assert(queue.DroppedCount() == 1);
  assert(Drain(queue) == reb::kNativeProbeQueueCapacity);
  assert(!sink.RuntimeBufferHasSignal(fresh, 7, 8, 32, past, false));
  assert(!sink.RuntimeBufferHasSignal(fresh, 7, 8, 32, past + 1U, false));
  assert(Drain(queue) == 0);
  // A known negative is distinct from a script the table had no room for. The
  // reason that met a full ring follows the next record the ring takes.
  assert(!sink.RuntimeBufferHasSignal(fresh, 7, 8, 32, 256, false));
  assert(payload(Pop(queue)) == "runtime_buffer_no_vm_signal");
  const auto missed = One(queue);
  assert(missed.header.type == reb::NativeProbeType::kArtifactCaptureFailed);
  assert(payload(missed) == "runtime_script_classification_limit");

  Configure(queue, 79);  // Reusing a session still replaces the generation.
  const auto reset = sink.RuntimeCaptureGeneration();
  assert(reset != fresh);
  assert(!sink.RuntimeScriptNoteAccepts(fresh, 7, 257));
  assert(!sink.NoteRuntimeScriptSource(fresh, 7, 257, regex_bytes));
  assert(sink.RuntimeScriptNoteAccepts(reset, 7, 257));
  assert(sink.NoteRuntimeScriptSource(reset, 7, 257, regex_bytes));
  assert(!sink.RuntimeScriptSourceNoted(reset, 7, 65));
  assert(!sink.RuntimeBufferHasSignal(reset, 99, 8, 32, 257, false));
  assert(payload(One(queue)) == "runtime_script_classification_unavailable");
  assert(reb::mojom::NativeProbeHost::artifacts == before + 7);
  std::cout << "PASS runtime source feed: valid regex/division, late VM admission, pinned signals, "
               "a byte-bounded script table, generation reset and explicit omissions\n";
}

struct Snapshot {
  std::uint64_t generation;
  std::uint64_t allocator_script;
  std::shared_ptr<std::array<std::uint8_t, 32>> bytes;
  bool detached = false;
};

void RuntimeCheckpointBytes(NativeProbeQueue& events, const std::uint64_t current) {
  using Queue = reb::NativeRuntimeSnapshotQueue<Snapshot>;
  constexpr std::size_t kBound = Queue::kMaxRetainedBytes;
  constexpr std::size_t kEntry = Queue::kEntryChargeBytes;
  const auto before = allocations.load();
  Queue pending;
  assert(!pending.Contains(1, [](const Snapshot&) { return true; }));
  assert(pending.CanRetain({1, kBound, 1, 1}) && allocations == before);
  const auto live = std::make_shared<std::array<std::uint8_t, 32>>();
  const auto push = [&](const std::uint64_t script, const reb::NativeRuntimeSnapshotCharge& charge,
                        const bool detached = false) {
    return pending.Push({current, script, live, detached}, charge, script);
  };
  // A buffer and a source that many entries keep alive are charged once.
  assert(push(1, {0x1000, 4096, 9, 100}));
  assert(push(2, {0x1000, 4096, 9, 100}));
  assert(pending.retained_bytes() == 2 * kEntry + 4096 + 100);
  assert(pending.Contains(2, [](const Snapshot& item) { return item.allocator_script == 2; }));
  assert(!pending.Contains(3, [](const Snapshot&) { return true; }));
  pending.Drain([](Snapshot) {});
  assert(!pending.Contains(2, [](const Snapshot&) { return true; }));
  // Tiny buffers are bounded by the charge of each entry.
  std::uint64_t tiny = 0;
  while (push(tiny + 1, {0, 32, 0, 0}))
    ++tiny;
  assert(tiny == kBound / (kEntry + 32) && pending.retained_bytes() <= kBound);
  pending.Drain([](Snapshot) {});
  // Large buffers reach the bound first. The refusal is named, and room comes
  // back once entries are read or dropped.
  constexpr std::size_t kQuarter = kBound / 4;
  for (std::uintptr_t i = 1; i <= 3; ++i)
    assert(push(i, {i, kQuarter, 9, 100}, i == 1));
  assert(!push(4, {4, kQuarter, 9, 100}));
  sink.RecordRuntimeBufferOmission(current, 8, "runtime_buffer_checkpoint_limit");
  const auto refused = One(events);
  assert(refused.header.type == reb::NativeProbeType::kArtifactCaptureFailed);
  assert(std::string_view(reinterpret_cast<const char*>(refused.inline_payload.data()),
                          refused.header.payload_size) == "runtime_buffer_checkpoint_limit");
  // Another view of a held buffer still fits.
  assert(push(5, {2, kQuarter, 9, 100}));
  // Growing a Wasm memory empties every earlier view of it. They give back what
  // they were charged, and only they do.
  std::size_t dead = 0;
  pending.DrainIf([](const Snapshot& item) { return item.detached; },
                  [&](Snapshot item) {
                    assert(item.detached);
                    ++dead;
                  });
  assert(dead == 1 && pending.size() == 3);
  assert(pending.retained_bytes() == 3 * kEntry + 2 * kQuarter + 100);
  assert(pending.Contains(5, [](const Snapshot& item) { return item.allocator_script == 5; }));
  assert(push(4, {4, kQuarter, 9, 100}));
  std::vector<std::uint64_t> kept;
  pending.Drain([&](Snapshot item) { kept.push_back(item.allocator_script); });
  assert((kept == std::vector<std::uint64_t>{2, 3, 5, 4}));
  // An empty queue holds one buffer of any size, as the artifact credit does,
  // and other views of it; the bound applies to what else waits.
  assert(push(1, {1, 2 * kBound, 9, 100}));
  assert(push(2, {1, 2 * kBound, 9, 100}));
  assert(!push(3, {2, 2 * kBound, 9, 100}));
  // The walk for dead entries is asked for at the first refusal, then once for
  // every size() refusals.
  unsigned turns = 0;
  for (unsigned i = 0; i < 10; ++i)
    turns += pending.TakeReclaimTurn() ? 1U : 0U;
  assert(turns == 5);
  pending.Drain([](Snapshot) {});
  assert(pending.retained_bytes() == 0 && pending.CanRetain({2, 2 * kBound, 9, 100}));
}

void RuntimeCheckpointQueue() {
  reb::NativeRuntimeSnapshotQueue<Snapshot> pending;
  NativeProbeQueue events;
  Configure(events);
  const auto generation = sink.RuntimeCaptureGeneration();
  auto bytes = std::make_shared<std::array<std::uint8_t, 32>>();
  std::weak_ptr<std::array<std::uint8_t, 32>> retained = bytes;
  assert(pending.Push({generation, 100, bytes}, {}));
  // Script A allocated the zero-filled array. Script B writes synchronously;
  // the queued native payload retains A and observes the later byte contents.
  for (std::size_t i = 0; i < bytes->size(); ++i)
    (*bytes)[i] = static_cast<std::uint8_t>(i ^ 0x5a);
  unsigned copies = 0;
  pending.Drain([&](Snapshot item) {
    assert(item.allocator_script == 100);
    assert(item.generation == sink.RuntimeCaptureGeneration());
    assert((*item.bytes)[1] == (1 ^ 0x5a));
    ++copies;
  });
  assert(copies == 1 && pending.size() == 0);
  assert(pending.Push({generation, 100, bytes}, {}));
  transport.Disable();
  pending.Drain([&](Snapshot item) {
    if (item.generation == sink.RuntimeCaptureGeneration())
      ++copies;
  });
  assert(copies == 1);
  Configure(events, 98, 200);
  const auto expiring = sink.RuntimeCaptureGeneration();
  assert(pending.Push({expiring, 100, bytes}, {}));
  base::test_now_ns = 200;
  pending.Drain([&](Snapshot item) {
    if (item.generation == sink.RuntimeCaptureGeneration())
      ++copies;
  });
  base::test_now_ns = 100;
  assert(copies == 1);
  Configure(events, 99);
  assert(pending.Push({generation, 100, bytes}, {}));
  pending.Drain([&](Snapshot item) {
    if (item.generation == sink.RuntimeCaptureGeneration())
      ++copies;
  });
  assert(copies == 1);
  const auto current = sink.RuntimeCaptureGeneration();
  assert(pending.Push({current, 100, bytes, true}, {}));
  pending.Drain([&](Snapshot item) {
    if (item.detached) {
      sink.RecordRuntimeBufferOmission(item.generation, 8, "runtime_buffer_checkpoint_invalid");
      return;
    }
    ++copies;
  });
  assert(One(events).header.type == reb::NativeProbeType::kArtifactCaptureFailed && copies == 1);
  // Far more than any count limit waits in one task and drains in order.
  constexpr std::size_t kMany = 2000;
  for (std::size_t i = 0; i < kMany; ++i)
    assert(pending.Push({current, i, bytes}, {}));
  std::size_t next = 0;
  pending.Drain([&](Snapshot item) { assert(item.allocator_script == next++); });
  assert(next == kMany && pending.size() == 0 && pending.retained_bytes() == 0);
  // No checkpoint before teardown: omit, release all retained owners, no copy.
  for (std::size_t i = 0; i < 100; ++i)
    assert(pending.Push({current, 100, bytes}, {}));
  bytes.reset();
  pending.Drain([&](Snapshot item) {
    sink.RecordRuntimeBufferOmission(item.generation, 8, "runtime_buffer_checkpoint_unavailable");
  });
  assert(Drain(events) == 100 && retained.expired() && copies == 1);
  RuntimeCheckpointBytes(events, current);
  transport.Disable();
  std::cout << "PASS native checkpoint queue: later writes, allocator identity, disable/session, "
               "detach, teardown, 2000 entries, the byte bound and room dead entries give back\n";
}

void DisabledExpiredAndMalformed() {
  transport.Disable();
  std::atomic<std::uint64_t> observed{0};
  const auto before = allocations.load();
  for (unsigned index = 0; index < 10000; ++index) {
    Record(observed);
    static_cast<void>(sink.RecordRequestInitiated(1, "GET", "https", "example.test"));
  }
  assert(allocations == before && observed == 0);
  NativeProbeQueue queue;
  Configure(queue, 42, 100);  // Expired at Configure.
  Record(observed);
  assert(observed == 0 && Drain(queue) == 0);
  Configure(queue, 42, kForever, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kCanvas));
  Record(observed);
  assert(observed == 0 && Drain(queue) == 0);
  Configure(queue, 42, 1000);
  sink.RecordApiCallOnce(kRuntime, "", observed);
  sink.RecordApiCallOnce(reb::NativeProbeCategory::kUnknown, "invalid", observed);
  assert(observed == 0);
  blink::test_frame_hook = &ExpireAtFrame;
  Record(observed);  // Valid in sink, expired before transport admission.
  blink::test_frame_hook = nullptr;
  assert((observed.load() & 1U) == 1);
  assert(Drain(queue) == 0 && queue.DroppedCount() == 0);
  base::test_now_ns = 100;
  Configure(queue);
  Record(observed);
  const auto event = One(queue);
  // Test an expired admission policy directly, independently of the sink guard.
  Configure(queue, 42, 1000);
  Record(observed);
  const auto expiring = One(queue);
  base::test_now_ns = 1000;
  assert(!sink.CanAdmitEvent(expiring, observed.load()));
  base::test_now_ns = 100;
  Configure(queue);
  assert(!sink.CanAdmitEvent(event, observed.load()));
  // Property and network paths use the same explicit admission contract.
  std::atomic<std::uint64_t> property{0};
  sink.RecordPropertyReadOnce(kRuntime, "Intl.locale", property);
  sink.RecordPropertyReadOnce(kRuntime, "Intl.locale", property);
  assert(One(queue).header.type == reb::NativeProbeType::kPropertyRead);
  static_cast<void>(sink.RecordRequestInitiated(1, "GET", "https", "example.test"));
  assert(One(queue).header.type == reb::NativeProbeType::kRequestInitiated);
  transport.Disable();
  std::cout << "PASS disabled allocation-free, expired/masked/malformed and other emit paths\n";
}

// A renderer request record is the initiator endpoint of a request chain. The
// browser bridge resolves its tab from frame_id alone, so an unset frame costs
// both the frame join and the tab attribution of every later lifecycle event.
void RequestInitiatedFrameAttribution() {
  NativeProbeQueue queue;
  Configure(queue);
  blink::test_frame_present = true;
  sink.RecordApiCall(reb::NativeProbeCategory::kCanvas, "canvas.getImageData");
  const std::uint64_t sibling_frame_id = One(queue).header.frame_id;
  assert(sibling_frame_id != 0);
  static_cast<void>(sink.RecordRequestInitiated(7, "GET", "https", "example.test"));
  const auto initiated = One(queue);
  assert(initiated.header.type == reb::NativeProbeType::kRequestInitiated);
  assert(initiated.header.category == reb::NativeProbeCategory::kNetwork);
  assert(initiated.header.request_id == 7);
  // The network path must agree with its sibling collectors, not zero the join.
  assert(initiated.header.frame_id == sibling_frame_id);
  // tab_id stays renderer-unknown; only the browser bridge may assign it.
  assert(initiated.header.tab_id == 0);
  blink::test_frame_present = false;
  static_cast<void>(sink.RecordRequestInitiated(8, "GET", "https", "example.test"));
  const auto unattributed = One(queue);
  // No entered script context is an explicit unknown frame, never a guess.
  assert(unattributed.header.request_id == 8 && unattributed.header.frame_id == 0);
  transport.Disable();
  std::cout << "PASS request_initiated carries its sibling frame attribution and an explicit "
               "unknown frame without a script context\n";
}
}  // namespace

void DispatchSampleAdmission() {
  NativeProbeQueue queue;
  reb::NativeVmDispatchSamplePayload sample;
  sample.finding_id = 1;
  sample.investigation_id = 2;
  sample.interpreter_artifact_id = 3;
  Configure(queue, 70, kForever, reb::NativeProbeCategoryMask(kRuntime));
  sink.RecordVmDispatchSample(sample);
  assert(Drain(queue) == 0);
  for (std::uint64_t session : {71U, 72U}) {
    Configure(queue, session);
    auto invalid = sample;
    invalid.finding_id = 0;
    sink.RecordVmDispatchSample(invalid);
    for (std::uint32_t index = 0; index < 32; ++index) {
      sink.RecordVmDispatchSample(sample);
    }
    sink.PublishVmDispatchBudgetGap();
    NativeProbeEvent event;
    std::size_t samples = 0;
    std::size_t gaps = 0;
    std::uint64_t omitted = 0;
    while (queue.TryPop(event)) {
      assert(event.header.session_id == session);
      assert(event.header.category == reb::NativeProbeCategory::kVm);
      if (event.header.type == reb::NativeProbeType::kVmDispatchSample) {
        ++samples;
        continue;
      }
      assert(event.header.type == reb::NativeProbeType::kGap);
      assert(event.header.artifact_id == sample.interpreter_artifact_id);
      omitted += reb::NativeProbeDropWeight(event);
      ++gaps;
    }
    assert(samples == reb::kNativeVmDispatchSampleBudget);
    assert(gaps == 1);
    assert(omitted == 32 - reb::kNativeVmDispatchSampleBudget);
  }
  std::cout << "PASS dispatch sink/transport quota, category rejection, malformed rejection, "
               "visible budget gap and replacement configuration\n";
}

void DispatchEmitFailureReleasesBudget() {
  NativeProbeQueue queue;
  Configure(queue, 73);
  Fill(queue);
  reb::NativeVmDispatchSamplePayload sample;
  sample.finding_id = 1;
  sample.investigation_id = 2;
  sample.interpreter_artifact_id = 3;
  for (std::uint32_t index = 0; index < reb::kNativeVmDispatchSampleBudget; ++index) {
    sink.RecordVmDispatchSample(sample);
  }
  assert(queue.DroppedCount() == reb::kNativeVmDispatchSampleBudget);
  assert(Drain(queue) == reb::kNativeProbeQueueCapacity);
  for (std::uint32_t index = 0; index < reb::kNativeVmDispatchSampleBudget; ++index) {
    sink.RecordVmDispatchSample(sample);
  }
  NativeProbeEvent event;
  std::size_t samples = 0;
  while (queue.TryPop(event)) {
    assert(event.header.type == reb::NativeProbeType::kVmDispatchSample);
    assert(event.header.session_id == 73);
    ++samples;
  }
  assert(samples == reb::kNativeVmDispatchSampleBudget);
  assert(queue.DroppedCount() == reb::kNativeVmDispatchSampleBudget);
  sink.PublishVmDispatchBudgetGap();
  assert(Drain(queue) == 0);
  std::cout << "PASS failed dispatch emit returns the budget slot and keeps the queue drop\n";
}

void OwnedRegisterSamplerAdmission() {
  NativeProbeQueue queue;
  Configure(queue, 90);
  const auto before = allocations.load();
  sink.IngestOwnedRegisterInvocation(1);
  sink.IngestOwnedRegisterStep(0, 1, 1, 0);
  const auto disabled = reb::SampleOwnedRegisterInvocation(1, nullptr);
  assert(disabled.halted && disabled.executed == 9 && disabled.submitted == 0);
  assert(allocations == before);
  assert(Drain(queue) == 0);
  reb::OwnedRegisterSamplePolicy missing{};
  assert(!sink.EnableOwnedRegisterSampling(missing));
  Configure(queue, 90, kForever, reb::NativeProbeCategoryMask(kRuntime));
  reb::OwnedRegisterSamplePolicy policy{105, 106, 107, 108};
  assert(!sink.EnableOwnedRegisterSampling(policy));
  Configure(queue, 90);
  assert(sink.EnableOwnedRegisterSampling(policy));
  Configure(queue, 90);
  const reb::OwnedRegisterSamplerBinding binding{&reb::IngestOwnedRegisterInvocationThunk,
                                                 &reb::IngestOwnedRegisterStepThunk, &sink};
  const auto cleared = reb::SampleOwnedRegisterInvocation(201, &binding);
  assert(cleared.halted && cleared.submitted == 9);
  assert(Drain(queue) == 0);

  assert(sink.EnableOwnedRegisterSampling(policy));
  constexpr std::uint32_t kPcs[] = {0, 1, 2, 3, 4, 5, 6, 8, 10};
  constexpr std::uint32_t kOpcodes[] = {1, 1, 2, 3, 4, 5, 6, 7, 8};
  for (const std::uint64_t invocation : {201U, 202U}) {
    const auto run = reb::SampleOwnedRegisterInvocation(invocation, &binding);
    assert(run.halted && run.executed == 9 && run.submitted == 9);
  }
  sink.PublishVmDispatchBudgetGap();
  constexpr std::uint32_t kProgramSteps = 9;
  constexpr std::uint32_t kRetained = reb::kNativeVmDispatchSampleBudget;
  std::uint32_t samples = 0;
  std::uint32_t findings = 0;
  std::uint32_t gaps = 0;
  std::uint64_t omitted = 0;
  std::uint64_t invocations[2]{};
  NativeProbeEvent event;
  while (queue.TryPop(event)) {
    assert(event.header.session_id == 90);
    assert(event.header.category == reb::NativeProbeCategory::kVm);
    assert(event.header.artifact_id == policy.interpreter_artifact_id);
    if (event.header.type == reb::NativeProbeType::kVmFinding) {
      const auto finding = std::bit_cast<reb::NativeVmFindingPayload>(event.inline_payload);
      assert(finding.kind == reb::NativeVmFindingKind::kInvocation);
      assert(finding.confidence == reb::NativeVmFindingConfidence::kObserved);
      assert(finding.flags == static_cast<std::uint8_t>(reb::NativeVmFindingFlag::kDynamic));
      assert(finding.finding_id == policy.finding_id);
      assert(finding.investigation_id == policy.investigation_id);
      assert(finding.related_subject_id == policy.bytecode_artifact_id);
      constexpr char kLabel[] = "owned-register-v1";
      assert(finding.label_size == sizeof(kLabel) - 1);
      assert(std::memcmp(finding.label.data(), kLabel, finding.label_size) == 0);
      assert(findings < 2);
      invocations[findings] = finding.subject_id;
      ++findings;
      continue;
    }
    if (event.header.type == reb::NativeProbeType::kGap) {
      omitted += reb::NativeProbeDropWeight(event);
      ++gaps;
      continue;
    }
    assert(event.header.type == reb::NativeProbeType::kVmDispatchSample);
    const auto sample = std::bit_cast<reb::NativeVmDispatchSamplePayload>(event.inline_payload);
    const std::uint32_t program_index = samples < kProgramSteps ? samples : samples - kProgramSteps;
    assert(program_index < kProgramSteps);
    assert(sample.instruction_pointer == kPcs[program_index]);
    assert(sample.opcode == kOpcodes[program_index]);
    assert(sample.handler_index == kOpcodes[program_index]);
    assert(sample.sample_index == program_index);
    assert(sample.interpreter_artifact_id == policy.interpreter_artifact_id);
    assert(sample.bytecode_artifact_id == policy.bytecode_artifact_id);
    ++samples;
  }
  assert(findings == 2);
  assert(invocations[0] == 201 && invocations[1] == 202);
  assert(samples == kRetained);
  assert(gaps == 1);
  assert(omitted == (2 * kProgramSteps) - kRetained);

  Configure(queue, 91);
  assert(sink.EnableOwnedRegisterSampling(policy));
  Fill(queue);
  const auto dropped = reb::SampleOwnedRegisterInvocation(301, &binding);
  assert(dropped.submitted == kProgramSteps);
  assert(queue.DroppedCount() == kProgramSteps + 1);
  assert(Drain(queue) == reb::kNativeProbeQueueCapacity);
  const auto recovered = reb::SampleOwnedRegisterInvocation(302, &binding);
  assert(recovered.submitted == kProgramSteps);
  std::uint32_t recovered_samples = 0;
  std::uint32_t recovered_findings = 0;
  while (queue.TryPop(event)) {
    if (event.header.type == reb::NativeProbeType::kVmFinding) {
      const auto finding = std::bit_cast<reb::NativeVmFindingPayload>(event.inline_payload);
      assert(finding.subject_id == 302);
      ++recovered_findings;
      continue;
    }
    assert(event.header.type == reb::NativeProbeType::kVmDispatchSample);
    const auto sample = std::bit_cast<reb::NativeVmDispatchSamplePayload>(event.inline_payload);
    assert(sample.instruction_pointer == kPcs[recovered_samples]);
    assert(sample.opcode == kOpcodes[recovered_samples]);
    ++recovered_samples;
  }
  assert(recovered_findings == 1);
  assert(recovered_samples == kProgramSteps);
  assert(queue.DroppedCount() == kProgramSteps + 1);
  sink.PublishVmDispatchBudgetGap();
  assert(Drain(queue) == 0);
  std::cout << "PASS owned register sampler opt-in, invocation markers, budget gap and queue "
               "drops\n";
}

std::vector<std::uint8_t> JavaScriptSwitchProgram() {
  std::vector<std::uint8_t> program;
  for (int step = 0; step < 17; ++step) {
    program.insert(program.end(), {16, 0, static_cast<std::uint8_t>(step)});
  }
  program.push_back(19);
  return program;
}

std::vector<std::uint8_t> WasmBrTableModule() {
  // No locals, sixteen nops, then i32.const 0, br_table and end. Spelled out:
  // GCC 15 with ThreadSanitizer reports a false out-of-bounds write when a
  // one-byte vector grows by sixteen.
  constexpr std::array<std::uint8_t, 23> body{0x00, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
                                              0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
                                              0x01, 0x41, 0x00, 0x0E, 0x00, 0x00, 0x0B};
  std::vector<std::uint8_t> module{0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00, 0x01, 0x04,
                                   0x01, 0x60, 0x00, 0x00, 0x03, 0x02, 0x01, 0x00, 0x0A};
  module.push_back(static_cast<std::uint8_t>(body.size() + 2));
  module.push_back(0x01);
  module.push_back(static_cast<std::uint8_t>(body.size()));
  module.insert(module.end(), body.begin(), body.end());
  return module;
}

void ExpectGuestTrace(NativeProbeQueue& queue,
                      const reb::PageGuestSamplePolicy& policy,
                      const reb::PageGuestWalk& walk,
                      const std::string_view label,
                      const reb::NativeVmHostRuntime host) {
  sink.PublishVmDispatchBudgetGap();
  std::size_t findings = 0;
  std::size_t samples = 0;
  std::size_t gaps = 0;
  std::uint64_t gap_weight = 0;
  NativeProbeEvent event;
  while (queue.TryPop(event)) {
    assert(event.header.category == reb::NativeProbeCategory::kVm);
    assert(event.header.session_id != 0);
    assert(event.header.artifact_id == policy.interpreter_artifact_id);
    if (event.header.type == reb::NativeProbeType::kVmFinding) {
      const auto finding = std::bit_cast<reb::NativeVmFindingPayload>(event.inline_payload);
      assert(finding.kind == reb::NativeVmFindingKind::kInvocation);
      assert(finding.host_runtime == host);
      assert(finding.confidence == reb::NativeVmFindingConfidence::kObserved);
      assert(finding.flags == static_cast<std::uint8_t>(reb::NativeVmFindingFlag::kDynamic));
      assert(finding.finding_id == policy.finding_id);
      assert(finding.investigation_id == policy.investigation_id);
      assert(finding.related_subject_id == policy.bytecode_artifact_id);
      assert(finding.subject_id != 0);
      assert(finding.label_size == label.size());
      assert(std::memcmp(finding.label.data(), label.data(), label.size()) == 0);
      ++findings;
    } else if (event.header.type == reb::NativeProbeType::kVmDispatchSample) {
      const auto sample = std::bit_cast<reb::NativeVmDispatchSamplePayload>(event.inline_payload);
      assert(samples < reb::kNativeVmDispatchSampleBudget);
      assert(sample.instruction_pointer == walk.steps[samples].instruction_pointer);
      assert(sample.opcode == walk.steps[samples].opcode);
      assert(sample.handler_index == walk.steps[samples].opcode);
      assert(sample.operand_count == walk.steps[samples].operand_count);
      assert(sample.sample_index == static_cast<std::uint32_t>(samples));
      assert(sample.interpreter_artifact_id == policy.interpreter_artifact_id);
      assert(sample.bytecode_artifact_id == policy.bytecode_artifact_id);
      ++samples;
    } else if (event.header.type == reb::NativeProbeType::kGap) {
      ++gaps;
      gap_weight += reb::NativeProbeDropWeight(event);
    } else {
      assert(false);
    }
  }
  const auto retained = std::min(walk.submitted, reb::kNativeVmDispatchSampleBudget);
  const std::uint32_t omitted = walk.submitted - retained + (walk.truncated ? 1U : 0U);
  assert(findings == 1);
  assert(samples == retained);
  assert(gaps == (omitted == 0 ? 0U : 1U));
  assert(gap_weight == omitted);
}

void PageGuestSamplerAdmission() {
  NativeProbeQueue queue;
  Configure(queue, 92);
  const auto before = allocations.load();
  const std::array<std::uint8_t, 4> short_program{16, 0, 1, 19};
  sink.ObserveCapturedJavaScriptSwitchProgram(short_program);
  sink.ObserveCapturedWasmModule({});
  sink.CaptureRuntimeTypedArray(1, 1, "https://owned.example/guest", short_program, {});
  assert(allocations == before);
  assert(Drain(queue) == 0);
  reb::PageGuestSamplePolicy missing{};
  assert(!sink.EnableJavaScriptSwitchSampling(missing));
  assert(!sink.EnableWasmBrTableSampling(missing));
  Configure(queue, 92, kForever, reb::NativeProbeCategoryMask(kRuntime));
  const reb::PageGuestSamplePolicy javascript_policy{211, 212, 213, 214};
  const reb::PageGuestSamplePolicy wasm_policy{311, 312, 313, 314};
  assert(!sink.EnableJavaScriptSwitchSampling(javascript_policy));
  assert(!sink.EnableWasmBrTableSampling(wasm_policy));

  Configure(queue, 92);
  assert(sink.EnableJavaScriptSwitchSampling(javascript_policy));
  Configure(queue, 92);
  const auto program = JavaScriptSwitchProgram();
  sink.ObserveCapturedJavaScriptSwitchProgram(program);
  assert(Drain(queue) == 0);
  assert(sink.EnableJavaScriptSwitchSampling(javascript_policy));
  const std::array<std::uint8_t, 1> unsupported{0x02};
  sink.ObserveCapturedJavaScriptSwitchProgram(unsupported);
  assert(Drain(queue) == 0);
  const auto short_walk = reb::WalkJavaScriptSwitchDispatch(short_program);
  sink.CaptureRuntimeTypedArray(7, 8, "https://owned.example/switch", short_program, {});
  ExpectGuestTrace(queue, javascript_policy, short_walk, "javascript-switch-dispatch-v1",
                   reb::NativeVmHostRuntime::kJavaScript);
  Configure(queue, 92);
  assert(sink.EnableJavaScriptSwitchSampling(javascript_policy));
  const auto javascript = reb::WalkJavaScriptSwitchDispatch(program);
  sink.ObserveCapturedJavaScriptSwitchProgram(program);
  ExpectGuestTrace(queue, javascript_policy, javascript, "javascript-switch-dispatch-v1",
                   reb::NativeVmHostRuntime::kJavaScript);

  Configure(queue, 93);
  assert(sink.EnableJavaScriptSwitchSampling(javascript_policy));
  Fill(queue);
  sink.ObserveCapturedJavaScriptSwitchProgram(program);
  assert(queue.DroppedCount() == javascript.submitted + 1);
  assert(Drain(queue) == reb::kNativeProbeQueueCapacity);
  sink.ObserveCapturedJavaScriptSwitchProgram(program);
  std::size_t recovered_findings = 0;
  std::size_t recovered_samples = 0;
  NativeProbeEvent event;
  while (queue.TryPop(event)) {
    if (event.header.type == reb::NativeProbeType::kVmFinding) {
      ++recovered_findings;
    } else if (event.header.type == reb::NativeProbeType::kVmDispatchSample) {
      const auto sample = std::bit_cast<reb::NativeVmDispatchSamplePayload>(event.inline_payload);
      assert(sample.instruction_pointer == javascript.steps[recovered_samples].instruction_pointer);
      assert(sample.opcode == javascript.steps[recovered_samples].opcode);
      ++recovered_samples;
    }
  }
  assert(recovered_findings == 1);
  assert(recovered_samples == reb::kNativeVmDispatchSampleBudget);
  assert(queue.DroppedCount() == javascript.submitted + 1);
  sink.PublishVmDispatchBudgetGap();
  assert(Drain(queue) == 1);

  Configure(queue, 94);
  assert(sink.EnableWasmBrTableSampling(wasm_policy));
  const std::array<std::uint8_t, 4> not_wasm{0x00, 0x61, 0x73, 0x6D};
  sink.ObserveCapturedWasmModule(not_wasm);
  assert(Drain(queue) == 0);
  const auto module = WasmBrTableModule();
  const auto wasm = reb::WalkWasmBrTableDispatch(module);
  sink.ObserveCapturedWasmModule(module);
  ExpectGuestTrace(queue, wasm_policy, wasm, "wasm-br-table-dispatch-v1",
                   reb::NativeVmHostRuntime::kWebAssembly);
  std::cout
      << "PASS page javascript and wasm opt-in, program counters, budget gap and queue drops\n";
}

// Actual callback-input admission only; this does not execute V8.
std::size_t native_wasm_frame_lookups = 0;
std::uint64_t NativeWasmFrameLookup() noexcept {
  ++native_wasm_frame_lookups;
  return 8;
}
std::size_t native_wasm_retained = 0;
// Sample indexes are a configuration's ordinals: each claimed sample takes
// the next one, so they only increase. A refused emit leaves a hole that its
// sequence gap explains.
std::uint64_t native_wasm_next_index = 0;
// A thread sends a module's bytes once per window. Later records of that
// window name the accepted record that carried them.
std::uint64_t native_wasm_carried = 0;
bool native_wasm_accept = true;
std::uint64_t native_wasm_attempted = 0, native_indirect_attempted = 0;
std::uint8_t expect_caller_kind = reb::kWasmDirectCallerUnknown;
std::uint32_t expect_caller_index = 0;
bool expect_caller_observed = false;
std::vector<std::pair<std::uint8_t, std::uint32_t>> seen_callers;
bool record_callers = false;
bool CaptureNativeWasm(const reb::NativeWasmDispatchObservation& observation,
                       std::uint64_t generation) noexcept {
  native_wasm_attempted = observation.header.sequence_number;
  assert(generation != 0);
  assert(observation.header.type == reb::NativeProbeType::kWasmDispatchObservation);
  assert(observation.header.artifact_id == 0 && observation.header.parent_event_id == 0);
  assert(observation.execution_context_id == 7 && observation.header.frame_id == 8);
  assert(observation.document_token_high == 9 && observation.document_token_low == 10);
  assert(observation.module_byte_offset == 8 && observation.selector == UINT32_MAX);
  assert(observation.table_count == 2 && observation.sample_index >= native_wasm_next_index);
  native_wasm_next_index = observation.sample_index + std::uint64_t{1};
  if (observation.module_token) {
    assert(observation.module_bytes.empty() && observation.module_token == native_wasm_carried);
  } else {
    assert(observation.module_bytes.size() == 12);
  }
  assert(observation.caller_observed == expect_caller_observed);
  assert(observation.caller_kind == expect_caller_kind);
  assert(observation.caller_function_index == expect_caller_index);
  assert(observation.header.parent_event_id == 0);
  if (record_callers)
    seen_callers.emplace_back(observation.caller_kind, observation.caller_function_index);
  if (!native_wasm_accept)
    return false;
  if (!observation.module_token)
    native_wasm_carried = observation.header.sequence_number;
  ++native_wasm_retained;
  return true;
}
void NativeWasmRuntimeAdmission() {
  NativeProbeQueue queue;
  constexpr std::array<std::uint8_t, 12> module{0, 97, 115, 109, 1, 0, 0, 0, 0x0e, 2, 0, 0};
  reb::NativeWasmDispatchObservation input;
  input.header.frame_id = 8;
  input.execution_context_id = 7;
  input.document_token_high = 9;
  input.source_url = "https://owned.test/module.wasm";
  input.module_bytes = module;
  input.module_byte_offset = 8;
  input.table_count = 2;
  assert(reb::IsValidNativeWasmDispatchInput(input));
  input.table_count = 3;
  assert(!reb::IsValidNativeWasmDispatchInput(input));
  input.table_count = 2;
  input.module_byte_offset = UINT32_MAX;
  assert(!reb::IsValidNativeWasmDispatchInput(input));
  input.module_byte_offset = 8;
  input.source_url = "";
  assert(!reb::IsValidNativeWasmDispatchInput(input));
  input.source_url = "https://owned.test/module.wasm";
  // A module of any size, with its br_table past the first 16 MiB.
  std::vector<std::uint8_t> large(16U * 1024U * 1024U + 16U);
  std::copy(module.begin(), module.begin() + 8, large.begin());
  std::copy(module.begin() + 8, module.end(), large.end() - 4);
  input.module_bytes = large;
  input.module_byte_offset = static_cast<std::uint32_t>(large.size() - 4);
  assert(reb::IsValidNativeWasmDispatchInput(input));
  input.module_byte_offset = 8;
  assert(!reb::IsValidNativeWasmDispatchInput(input));
  input.module_bytes = std::span(module).first(9);
  assert(!reb::IsValidNativeWasmDispatchInput(input));
  input.module_bytes = module;
  input.caller_observed = true;
  input.caller_function_index = 5;
  assert(!reb::IsValidNativeWasmDispatchInput(input));
  input.caller_function_index = 0;
  input.caller_kind = reb::kWasmDirectCallerSameInstance;
  input.caller_function_index = 4;
  assert(reb::IsValidNativeWasmDispatchInput(input));
  input.caller_kind = 2;
  assert(!reb::IsValidNativeWasmDispatchInput(input));
  input.caller_observed = false;
  input.caller_kind = reb::kWasmDirectCallerSameInstance;
  input.caller_function_index = 4;
  assert(!reb::IsValidNativeWasmDispatchInput(input));
  input.caller_kind = reb::kWasmDirectCallerUnknown;
  input.caller_function_index = 0;
  assert(reb::IsValidNativeWasmDispatchInput(input));
  const auto record = [&] {
    sink.RecordNativeWasmDispatch(7, 8, "https://owned.test/module.wasm", module, 0, 8, UINT32_MAX,
                                  2, 9, 10);
  };
  transport.Disable();
  sink.SetNativeWasmDispatchEmitter(&CaptureNativeWasm);
  const auto before = allocations.load();
  assert(!sink.IsNativeWasmDispatchEnabled());
  record();
  assert(allocations.load() == before && native_wasm_retained == 0);
  Configure(queue, 42, kForever, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kVm));
  assert(!sink.IsNativeWasmDispatchEnabled());
  Configure(queue, 42, 0);
  assert(!sink.IsNativeWasmDispatchEnabled());
  Configure(queue);
  sink.SetNativeWasmDispatchEmitter(&CaptureNativeWasm);
  assert(sink.IsNativeWasmDispatchEnabled());
  sink.RecordNativeWasmDispatch(7, 8, "https://owned.test/module.wasm", module, 0, 8, 0, 2, 0, 0);
  assert(One(queue).header.type == reb::NativeProbeType::kGap);
  assert(native_wasm_retained == 0);
  native_wasm_accept = false;
  record();
  const auto refused = One(queue);  // Fills the refused record's own slot.
  assert(refused.header.type == reb::NativeProbeType::kGap &&
         refused.header.sequence_number == native_wasm_attempted &&
         std::string_view(reinterpret_cast<const char*>(refused.inline_payload.data()),
                          refused.header.payload_size) ==
             "native_wasm_dispatch_transport_unavailable");
  native_wasm_accept = true;
  const auto carried_before = native_wasm_carried;
  for (unsigned i = 0; i < reb::kNativeWasmDispatchSampleBudget; ++i)
    record();
  const auto initial_drain = Drain(queue);
  // One record carried the module; the other 1023 named it.
  assert(native_wasm_retained == reb::kNativeWasmDispatchSampleBudget && initial_drain == 0 &&
         native_wasm_carried != carried_before);
  Fill(queue);
  const auto drops_before = queue.DroppedCount();
  record();  // A full ring must NOT permanently suppress the cap omission.
  assert(sink.IsNativeWasmDispatchEnabled());
  // The refused budget gap is the one drop. The identity is not pushed too.
  assert(queue.DroppedCount() == drops_before + 1);
  assert(Drain(queue) == reb::kNativeProbeQueueCapacity);
  record();
  const auto gap = Pop(queue);
  assert(PayloadText(gap) == "native_wasm_dispatch_budget_incomplete");
  auto identity = ReadDispatchOverflow(Pop(queue));
  assert(identity.kind == reb::kWasmOverflowKindIdentity && identity.ring_index == 0 &&
         identity.function_index == 0 && identity.module_byte_offset == 8 &&
         identity.selector == UINT32_MAX && identity.arm_count == 2 && identity.omitted_count == 0);
  assert(sink.IsNativeWasmDispatchEnabled());
  assert(native_wasm_retained == reb::kNativeWasmDispatchSampleBudget && Drain(queue) == 0);
  for (unsigned index = 1; index < reb::kWasmOverflowRingLimit; ++index) {
    sink.RecordNativeWasmDispatch(7, 8, "https://owned.test/module.wasm", module, index, 8,
                                  1000U + index, 2, 9, 10);
    identity = ReadDispatchOverflow(One(queue));
    assert(identity.kind == reb::kWasmOverflowKindIdentity && identity.ring_index == index &&
           identity.function_index == index && identity.selector == 1000U + index &&
           identity.arm_count == 2 && identity.module_byte_offset == 8);
  }
  for (unsigned extra = 0; extra < 3; ++extra) {
    sink.RecordNativeWasmDispatch(7, 8, "https://owned.test/module.wasm", module, 40U + extra, 8,
                                  2000U + extra, 2, 9, 10);
  }
  assert(native_wasm_retained == reb::kNativeWasmDispatchSampleBudget && Drain(queue) == 0);
  // The window closes after a second of the thread's own clock. The closed
  // window's omitted count is published first, then the new window records
  // again: the stream never stops for the session.
  const auto carried_full = native_wasm_carried;
  base::test_now_ns += static_cast<std::int64_t>(reb::kNativeWasmSampleWindowNs);
  record();
  identity = ReadDispatchOverflow(One(queue));
  assert(identity.kind == reb::kWasmOverflowKindOmitted && identity.omitted_count == 3 &&
         identity.ring_index == 0 && identity.function_index == 0 &&
         identity.module_byte_offset == 0 && identity.selector == 0 && identity.arm_count == 0);
  assert(native_wasm_retained == reb::kNativeWasmDispatchSampleBudget + 1 &&
         native_wasm_carried != carried_full);
  // The new window has its own overflow ring.
  for (unsigned i = 1; i < reb::kNativeWasmDispatchSampleBudget; ++i)
    record();
  record();
  assert(PayloadText(Pop(queue)) == "native_wasm_dispatch_budget_incomplete");
  identity = ReadDispatchOverflow(Pop(queue));
  assert(identity.kind == reb::kWasmOverflowKindIdentity && identity.ring_index == 0);
  assert(Drain(queue) == 0);
  // An explicit reset opens a new window at once.
  sink.ResetNativeWasmSampleBudgets();
  record();
  assert(native_wasm_retained == 2 * reb::kNativeWasmDispatchSampleBudget + 1 && Drain(queue) == 0);
  transport.Disable();
  base::test_now_ns = 100;
  assert(Drain(queue) == 0);
  Configure(queue);
  // Retirement already took the count. The next configuration must not emit it again.
  assert(Drain(queue) == 0);
  sink.SetNativeWasmDispatchEmitter(&CaptureNativeWasm);  // Same session, fresh policy generation.
  native_wasm_retained = 0;
  native_wasm_next_index = 0;  // A replacement configuration restarts its ordinals.
  assert(sink.IsNativeWasmDispatchEnabled());
  record();
  assert(native_wasm_retained == 1);
  // Each observation carries the caller stored on that record. The sink does
  // not reuse a previous index. This does not walk a V8 stack.
  record_callers = true;
  expect_caller_observed = true;
  expect_caller_kind = reb::kWasmDirectCallerSameInstance;
  expect_caller_index = 4;
  sink.RecordNativeWasmDispatch(7, 8, "https://owned.test/module.wasm", module, 1, 8, UINT32_MAX, 2,
                                9, 10, reb::kWasmDirectCallerSameInstance, 4, true);
  expect_caller_index = 7;
  sink.RecordNativeWasmDispatch(7, 8, "https://owned.test/module.wasm", module, 3, 8, UINT32_MAX, 2,
                                9, 10, reb::kWasmDirectCallerSameInstance, 7, true);
  expect_caller_kind = reb::kWasmDirectCallerUnknown;
  expect_caller_index = 0;
  sink.RecordNativeWasmDispatch(7, 8, "https://owned.test/module.wasm", module, 3, 8, UINT32_MAX, 2,
                                9, 10, reb::kWasmDirectCallerUnknown, 0, true);
  assert(seen_callers.size() == 3);
  assert((seen_callers[0] ==
          std::pair<std::uint8_t, std::uint32_t>{reb::kWasmDirectCallerSameInstance, 4}));
  assert((seen_callers[1] ==
          std::pair<std::uint8_t, std::uint32_t>{reb::kWasmDirectCallerSameInstance, 7}));
  assert((seen_callers[2] ==
          std::pair<std::uint8_t, std::uint32_t>{reb::kWasmDirectCallerUnknown, 0}));
  const auto retained_after_callers = native_wasm_retained;
  sink.RecordNativeWasmDispatch(7, 8, "https://owned.test/module.wasm", module, 3, 8, UINT32_MAX, 2,
                                9, 10, reb::kWasmDirectCallerUnknown, 5, true);
  const auto guessed = One(queue);
  assert(guessed.header.type == reb::NativeProbeType::kGap &&
         std::string_view(reinterpret_cast<const char*>(guessed.inline_payload.data()),
                          guessed.header.payload_size) == "native_wasm_dispatch_input_unavailable");
  assert(native_wasm_retained == retained_after_callers);
  record_callers = false;
  expect_caller_observed = false;
  expect_caller_kind = reb::kWasmDirectCallerUnknown;
  expect_caller_index = 0;
  sink.SetEmitters(&AcceptRuntimeEvent, &CaptureRuntimeMetadata, 42,
                   reb::kAllNativeProbeCategoryMask, kForever, false, &NativeWasmFrameLookup);
  assert(sink.IsNativeWasmDispatchEnabled());
  assert(native_wasm_frame_lookups == 0);  // Enabled callback must not re-enter V8.
  sink.SetNativeWasmDispatchEmitter(nullptr);
  assert(!sink.IsNativeWasmDispatchEnabled());
  transport.Disable();
  std::cout << "PASS native Wasm runtime-input admission; scoped bounds, unsigned selector, "
               "transport retry, module once per window, full-ring cap retry, per-second windows "
               "and br_table overflow identities\n";
}

std::size_t native_indirect_retained = 0;
std::uint64_t native_indirect_next_index = 0;
std::uint64_t native_indirect_carried = 0;
bool native_indirect_accept = true;
bool CaptureNativeIndirect(const reb::NativeWasmIndirectObservation& observation,
                           std::uint64_t generation) noexcept {
  native_indirect_attempted = observation.header.sequence_number;
  assert(generation != 0);
  assert(observation.header.type == reb::NativeProbeType::kWasmIndirectObservation);
  assert(observation.header.artifact_id == 0 && observation.header.parent_event_id == 0);
  assert(observation.execution_context_id == 7 && observation.header.frame_id == 8);
  assert(observation.document_token_high == 9 && observation.document_token_low == 10);
  assert(observation.module_byte_offset == 8 && observation.table_index == 0);
  assert(observation.slot == UINT32_MAX && observation.callee_function_index == 0);
  assert(observation.resolution == reb::NativeWasmIndirectResolution::kOutOfBounds);
  assert(observation.sample_index >= native_indirect_next_index);
  native_indirect_next_index = observation.sample_index + std::uint64_t{1};
  if (observation.module_token) {
    assert(observation.module_bytes.empty() && observation.module_token == native_indirect_carried);
  } else {
    assert(observation.module_bytes.size() == 14);
  }
  if (!native_indirect_accept)
    return false;
  if (!observation.module_token)
    native_indirect_carried = observation.header.sequence_number;
  ++native_indirect_retained;
  return true;
}
void NativeWasmIndirectAdmission() {
  // Heap-held: main inlines each test, and two rings would overflow its stack.
  const auto owned_queue = std::make_unique<NativeProbeQueue>();
  NativeProbeQueue& queue = *owned_queue;
  // call_indirect type 0, table 0, then return_call_indirect type 0, table 1.
  constexpr std::array<std::uint8_t, 14> module{0, 97,   115, 109, 1,    0, 0,
                                                0, 0x11, 0,   0,   0x13, 0, 1};
  reb::NativeWasmIndirectObservation input;
  input.header.frame_id = 8;
  input.execution_context_id = 7;
  input.document_token_high = 9;
  input.document_token_low = 10;
  input.source_url = "https://owned.test/module.wasm";
  input.module_bytes = module;
  input.module_byte_offset = 8;
  input.slot = UINT32_MAX;
  input.resolution = reb::NativeWasmIndirectResolution::kOutOfBounds;
  assert(reb::IsValidNativeWasmIndirectInput(input));
  input.table_index = 1;
  assert(!reb::IsValidNativeWasmIndirectInput(input));
  input.module_byte_offset = 11;
  assert(reb::IsValidNativeWasmIndirectInput(input));
  input.module_byte_offset = 9;
  assert(!reb::IsValidNativeWasmIndirectInput(input));
  input.module_byte_offset = 8;
  input.table_index = 0;
  input.callee_function_index = 3;
  assert(!reb::IsValidNativeWasmIndirectInput(input));
  input.resolution = reb::NativeWasmIndirectResolution::kResolved;
  assert(reb::IsValidNativeWasmIndirectInput(input));
  input.resolution = static_cast<reb::NativeWasmIndirectResolution>(5);
  input.callee_function_index = 0;
  assert(!reb::IsValidNativeWasmIndirectInput(input));
  input.resolution = reb::NativeWasmIndirectResolution::kOutOfBounds;
  input.module_bytes = std::span(module).first(10);
  assert(!reb::IsValidNativeWasmIndirectInput(input));
  input.module_bytes = module;
  input.sample_index = reb::kNativeWasmLastSampleIndex;
  assert(reb::IsValidNativeWasmIndirectInput(input));
  input.sample_index = reb::kNativeWasmExecutionNoSample;
  assert(!reb::IsValidNativeWasmIndirectInput(input));
  input.sample_index = 0;
  const auto record = [&] { sink.RecordNativeWasmIndirect(input); };
  transport.Disable();
  sink.SetNativeWasmIndirectEmitter(&CaptureNativeIndirect);
  const auto before = allocations.load();
  assert(!sink.IsNativeWasmIndirectEnabled());
  record();
  assert(allocations.load() == before && native_indirect_retained == 0);
  Configure(queue, 42, kForever, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kVm));
  assert(!sink.IsNativeWasmIndirectEnabled());
  Configure(queue, 42, 0);  // Expired.
  assert(!sink.IsNativeWasmIndirectEnabled());
  record();
  assert(native_indirect_retained == 0 && Drain(queue) == 0);
  Configure(queue);
  sink.SetNativeWasmIndirectEmitter(&CaptureNativeIndirect);
  assert(sink.IsNativeWasmIndirectEnabled());
  auto malformed = input;
  malformed.module_byte_offset = 9;
  sink.RecordNativeWasmIndirect(malformed);
  auto gap = One(queue);
  assert(gap.header.type == reb::NativeProbeType::kGap);
  assert(std::string_view(reinterpret_cast<const char*>(gap.inline_payload.data()),
                          gap.header.payload_size) == "native_wasm_indirect_input_unavailable");
  assert(native_indirect_retained == 0);
  native_indirect_accept = false;
  record();
  gap = One(queue);
  assert(std::string_view(reinterpret_cast<const char*>(gap.inline_payload.data()),
                          gap.header.payload_size) == "native_wasm_indirect_transport_unavailable");
  assert(gap.header.sequence_number == native_indirect_attempted);  // Its own slot.
  native_indirect_accept = true;
  // The br_table budget is independent: exhausting it leaves this stream open.
  for (unsigned i = 0; i < reb::kNativeWasmIndirectSampleBudget; ++i)
    record();
  const auto initial_drain = Drain(queue);
  assert(native_indirect_retained == reb::kNativeWasmIndirectSampleBudget && initial_drain == 0);
  Fill(queue);
  const auto drops_before = queue.DroppedCount();
  record();  // A full ring must NOT permanently suppress the cap omission.
  assert(sink.IsNativeWasmIndirectEnabled());
  assert(queue.DroppedCount() == drops_before + 1);
  assert(Drain(queue) == reb::kNativeProbeQueueCapacity);
  record();
  gap = Pop(queue);
  assert(PayloadText(gap) == "native_wasm_indirect_budget_incomplete");
  auto identity = ReadIndirectOverflow(Pop(queue));
  assert(identity.kind == reb::kWasmOverflowKindIdentity && identity.ring_index == 0 &&
         identity.function_index == 0 && identity.module_byte_offset == 8 &&
         identity.table_index == 0 && identity.slot == UINT32_MAX &&
         identity.resolution ==
             static_cast<std::uint32_t>(reb::WasmIndirectResolution::kOutOfBounds) &&
         identity.omitted_count == 0);
  assert(sink.IsNativeWasmIndirectEnabled());
  assert(native_indirect_retained == reb::kNativeWasmIndirectSampleBudget && Drain(queue) == 0);
  for (unsigned index = 1; index < reb::kWasmOverflowRingLimit; ++index) {
    auto call = input;
    call.function_index = index;
    call.slot = 3000U + index;
    const bool resolved = index % 5U == 0U;
    call.resolution = resolved ? reb::NativeWasmIndirectResolution::kResolved
                               : reb::NativeWasmIndirectResolution::kOutOfBounds;
    call.callee_function_index = resolved ? 4U : 0U;
    sink.RecordNativeWasmIndirect(call);
    identity = ReadIndirectOverflow(One(queue));
    assert(identity.kind == reb::kWasmOverflowKindIdentity && identity.ring_index == index &&
           identity.function_index == index && identity.slot == 3000U + index &&
           identity.table_index == 0 && identity.module_byte_offset == 8 &&
           identity.resolution ==
               static_cast<std::uint32_t>(resolved ? reb::WasmIndirectResolution::kResolved
                                                   : reb::WasmIndirectResolution::kOutOfBounds) &&
           identity.omitted_count == 0);
  }
  for (unsigned extra = 0; extra < 3; ++extra) {
    auto call = input;
    call.function_index = 40U + extra;
    call.slot = 4000U + extra;
    sink.RecordNativeWasmIndirect(call);
  }
  assert(native_indirect_retained == reb::kNativeWasmIndirectSampleBudget && Drain(queue) == 0);
  // The next window publishes the closed one's omitted count and records again.
  base::test_now_ns += static_cast<std::int64_t>(reb::kNativeWasmSampleWindowNs);
  record();
  identity = ReadIndirectOverflow(One(queue));
  assert(identity.kind == reb::kWasmOverflowKindOmitted && identity.omitted_count == 3 &&
         identity.ring_index == 0 && identity.function_index == 0 &&
         identity.module_byte_offset == 0 && identity.table_index == 0 && identity.slot == 0 &&
         identity.resolution == 0);
  assert(native_indirect_retained == reb::kNativeWasmIndirectSampleBudget + 1);
  transport.Disable();
  base::test_now_ns = 100;
  Configure(queue);
  assert(Drain(queue) == 0);
  sink.SetNativeWasmIndirectEmitter(&CaptureNativeIndirect);  // Fresh policy generation.
  native_indirect_retained = 0;
  native_indirect_next_index = 0;
  assert(sink.IsNativeWasmIndirectEnabled());
  record();
  assert(native_indirect_retained == 1);
  sink.SetEmitters(&AcceptRuntimeEvent, &CaptureRuntimeMetadata, 42,
                   reb::kAllNativeProbeCategoryMask, kForever, false, &NativeWasmFrameLookup);
  native_wasm_frame_lookups = 0;
  assert(sink.IsNativeWasmIndirectEnabled());
  assert(native_wasm_frame_lookups == 0);  // Enabled callback must not re-enter V8.
  sink.SetNativeWasmIndirectEmitter(nullptr);
  assert(!sink.IsNativeWasmIndirectEnabled());
  transport.Disable();
  std::cout << "PASS native Wasm call_indirect admission; disabled, expired, input, transport, "
               "separate per-second window, full-ring cap retry and overflow identities\n";
}

std::vector<std::uint32_t> budget_dispatch_indexes;
std::vector<std::uint32_t> budget_indirect_indexes;
bool CaptureBudgetDispatch(const reb::NativeWasmDispatchObservation& observation,
                           std::uint64_t) noexcept {
  budget_dispatch_indexes.push_back(observation.sample_index);
  return true;
}
bool CaptureBudgetIndirect(const reb::NativeWasmIndirectObservation& observation,
                           std::uint64_t) noexcept {
  budget_indirect_indexes.push_back(observation.sample_index);
  return true;
}
std::string_view BudgetGap(const NativeProbeEvent& event) {
  return {reinterpret_cast<const char*>(event.inline_payload.data()), event.header.payload_size};
}
void NativeWasmSampleBudgetControls() {
  std::array<reb::NativeWasmBudgetKeySlot, reb::kNativeWasmBudgetKeySlots> reused{};
  const auto first =
      reb::RetainWasmBudgetKey(reused, 2, reb::NativeWasmBudgetKeyKind::kFunction, 7, 0, 1);
  assert(first.status == reb::NativeWasmBudgetRetain::kRetained);
  reb::ReleaseWasmBudgetKey(reused[first.slot], 2, first.incarnation);
  const auto other =
      reb::RetainWasmBudgetKey(reused, 2, reb::NativeWasmBudgetKeyKind::kFunction, 8, 0, 1);
  assert(other.status == reb::NativeWasmBudgetRetain::kRetained);
  const auto again =
      reb::RetainWasmBudgetKey(reused, 2, reb::NativeWasmBudgetKeyKind::kFunction, 7, 0, 1);
  assert(again.status == reb::NativeWasmBudgetRetain::kRetained);
  const auto capped =
      reb::RetainWasmBudgetKey(reused, 2, reb::NativeWasmBudgetKeyKind::kFunction, 7, 0, 1);
  assert(capped.status == reb::NativeWasmBudgetRetain::kCapped);

  std::array<std::uint32_t, reb::kNativeWasmFunctionFilterLimit> functions{};
  std::uint8_t count = 0;
  assert(reb::ParseNativeWasmFunctionList("1,2,15", functions, count) && count == 3 &&
         functions[0] == 1 && functions[1] == 2 && functions[2] == 15);
  assert(!reb::ParseNativeWasmFunctionList("1,1", functions, count));
  assert(!reb::ParseNativeWasmFunctionList("16777216", functions, count));
  reb::NativeWasmSampleBudgetPolicy parsed;
  assert(reb::ParseNativeWasmModuleAllowlist(std::string("# note\n") + std::string(64, 'a') + "\n",
                                             parsed) &&
         parsed.module_allow_count == 1 && parsed.module_allow[0][0] == 0xaa);
  assert(!reb::ParseNativeWasmModuleAllowlist(std::string(64, 'a') + "\n" + std::string(64, 'a'),
                                              parsed));
  assert(reb::ParseNativeWasmBudgetResetGeneration("0\n") == 0);
  assert(reb::ParseNativeWasmBudgetResetGeneration("1\n") == 1);
  assert(!reb::ParseNativeWasmBudgetResetGeneration("x"));

  const auto owned_queue = std::make_unique<NativeProbeQueue>();
  NativeProbeQueue& queue = *owned_queue;
  constexpr std::array<std::uint8_t, 16> allowed{0,    97, 115,  109, 1, 0,    0, 0,
                                                 0x0e, 2,  0x11, 0,   0, 0x11, 0, 0};
  constexpr std::array<std::uint8_t, 17> blocked{0, 97,   115, 109, 1,    0, 0, 0,   0x0e,
                                                 2, 0x11, 0,   0,   0x11, 0, 0, 0x7f};
  constexpr std::string_view url = "https://owned.test/module.wasm";
  reb::NativeWasmSampleBudgetPolicy policy;
  policy.samples_per_function = 2;
  policy.module_allow_count = 1;
  policy.module_allow[0] = reb::NativeGuestDigest(allowed);
  sink.SetNativeWasmSampleBudgetPolicy(policy);
  Configure(queue);
  sink.SetNativeWasmDispatchEmitter(&CaptureBudgetDispatch);
  sink.SetNativeWasmIndirectEmitter(&CaptureBudgetIndirect);
  budget_dispatch_indexes.clear();
  budget_indirect_indexes.clear();
  const auto dispatch = [&](std::span<const std::uint8_t> module, std::uint32_t function) {
    sink.RecordNativeWasmDispatch(7, 8, url, module, function, 8, 0, 2, 9, 10);
  };
  reb::NativeWasmIndirectObservation indirect;
  indirect.header.frame_id = 8;
  indirect.execution_context_id = 7;
  indirect.document_token_high = 9;
  indirect.document_token_low = 10;
  indirect.source_url = url;
  indirect.table_index = 0;
  indirect.resolution = reb::NativeWasmIndirectResolution::kOutOfBounds;
  indirect.module_bytes = blocked;
  indirect.module_byte_offset = 10;
  indirect.function_index = 4;
  const auto pop = [&] {
    NativeProbeEvent event;
    assert(queue.TryPop(event));
    return event;
  };
  sink.RecordNativeWasmIndirect(indirect);
  dispatch(blocked, 0);
  assert(budget_dispatch_indexes.empty() && budget_indirect_indexes.empty());
  assert(BudgetGap(pop()) == "native_wasm_indirect_filtered");
  auto indirect_filtered = ReadIndirectOverflow(pop());
  assert(indirect_filtered.kind == reb::kWasmOverflowKindIdentity &&
         indirect_filtered.function_index == 4 && indirect_filtered.ring_index == 0 &&
         indirect_filtered.module_byte_offset == 10);
  assert(BudgetGap(pop()) == "native_wasm_dispatch_filtered");
  auto dispatch_filtered = ReadDispatchOverflow(pop());
  assert(dispatch_filtered.kind == reb::kWasmOverflowKindIdentity &&
         dispatch_filtered.function_index == 0 && dispatch_filtered.ring_index == 0);
  assert(Drain(queue) == 0);
  assert(sink.IsNativeWasmDispatchEnabled() && sink.IsNativeWasmIndirectEnabled());
  dispatch(allowed, 0);
  dispatch(allowed, 0);
  dispatch(allowed, 0);
  dispatch(allowed, 1);
  indirect.module_bytes = allowed;
  indirect.function_index = 3;
  sink.RecordNativeWasmIndirect(indirect);
  assert((budget_dispatch_indexes == std::vector<std::uint32_t>{0, 1, 2}));
  assert((budget_indirect_indexes == std::vector<std::uint32_t>{0}));
  assert(BudgetGap(pop()) == "native_wasm_dispatch_function_budget_incomplete");
  // The filtered identity already took ring slot 0 in this epoch.
  auto function_capped = ReadDispatchOverflow(pop());
  assert(function_capped.kind == reb::kWasmOverflowKindIdentity &&
         function_capped.ring_index == 1 && function_capped.function_index == 0);
  assert(Drain(queue) == 0);
  assert(sink.IsNativeWasmDispatchEnabled());
  sink.ResetNativeWasmSampleBudgets();
  dispatch(allowed, 0);
  sink.RecordNativeWasmIndirect(indirect);
  // A reset opens a new window. Indexes stay the configuration's ordinals.
  assert(budget_dispatch_indexes.back() == 3 && budget_indirect_indexes.back() == 1);
  // Reset published no omitted count (the ring was not full) and freed it.
  dispatch(allowed, 0);
  dispatch(allowed, 0);
  assert(BudgetGap(pop()) == "native_wasm_dispatch_function_budget_incomplete");
  auto reset_identity = ReadDispatchOverflow(pop());
  assert(reset_identity.kind == reb::kWasmOverflowKindIdentity && reset_identity.ring_index == 0 &&
         reset_identity.function_index == 0);
  assert(Drain(queue) == 0);
  assert(sink.IsNativeWasmDispatchEnabled());
  // A function's allowance is per window: a second later the hot function
  // records again without a reset.
  base::test_now_ns += static_cast<std::int64_t>(reb::kNativeWasmSampleWindowNs);
  dispatch(allowed, 0);
  dispatch(allowed, 0);
  assert(budget_dispatch_indexes.size() == 7 && budget_dispatch_indexes.back() == 6);
  dispatch(allowed, 0);
  assert(BudgetGap(pop()) == "native_wasm_dispatch_function_budget_incomplete");
  assert(ReadDispatchOverflow(pop()).ring_index == 0);
  assert(Drain(queue) == 0);
  base::test_now_ns = 100;

  Configure(queue);
  sink.SetNativeWasmDispatchEmitter(&CaptureBudgetDispatch);
  sink.SetNativeWasmIndirectEmitter(&CaptureBudgetIndirect);
  budget_dispatch_indexes.clear();
  budget_indirect_indexes.clear();
  constexpr std::uint32_t kFunctions = reb::kNativeWasmDispatchSampleBudget / 2;
  for (std::uint32_t function = 0; function < kFunctions; ++function) {
    dispatch(allowed, function);
    dispatch(allowed, function);
  }
  assert(budget_dispatch_indexes.size() == reb::kNativeWasmDispatchSampleBudget);
  dispatch(allowed, kFunctions);
  // A full window refuses a full observation and keeps the hook enabled so
  // the refused execution can be named. Other streams stay open.
  assert(sink.IsNativeWasmDispatchEnabled());
  assert(BudgetGap(pop()) == "native_wasm_dispatch_budget_incomplete");
  auto stream_identity = ReadDispatchOverflow(pop());
  assert(stream_identity.kind == reb::kWasmOverflowKindIdentity &&
         stream_identity.function_index == kFunctions && stream_identity.ring_index == 0);
  indirect.function_index = 9;
  sink.RecordNativeWasmIndirect(indirect);
  assert(sink.IsNativeWasmIndirectEnabled() &&
         budget_indirect_indexes == std::vector<std::uint32_t>{0});
  sink.ResetNativeWasmSampleBudgets();
  assert(sink.IsNativeWasmDispatchEnabled() && sink.IsNativeWasmIndirectEnabled());
  dispatch(allowed, 0);
  sink.RecordNativeWasmIndirect(indirect);
  assert(budget_dispatch_indexes.back() == reb::kNativeWasmDispatchSampleBudget &&
         budget_indirect_indexes.back() == 1);

  policy = {};
  policy.samples_per_indirect_site = 1;
  sink.SetNativeWasmSampleBudgetPolicy(policy);
  Configure(queue);
  sink.SetNativeWasmDispatchEmitter(&CaptureBudgetDispatch);
  sink.SetNativeWasmIndirectEmitter(&CaptureBudgetIndirect);
  budget_dispatch_indexes.clear();
  budget_indirect_indexes.clear();
  indirect.module_bytes = allowed;
  indirect.function_index = 1;
  indirect.module_byte_offset = 10;
  sink.RecordNativeWasmIndirect(indirect);
  sink.RecordNativeWasmIndirect(indirect);
  indirect.module_byte_offset = 13;
  sink.RecordNativeWasmIndirect(indirect);
  dispatch(allowed, 1);
  assert((budget_indirect_indexes == std::vector<std::uint32_t>{0, 1}));
  assert((budget_dispatch_indexes == std::vector<std::uint32_t>{0}));
  assert(BudgetGap(pop()) == "native_wasm_indirect_site_budget_incomplete");
  auto site_identity = ReadIndirectOverflow(pop());
  assert(site_identity.kind == reb::kWasmOverflowKindIdentity && site_identity.ring_index == 0 &&
         site_identity.function_index == 1 && site_identity.module_byte_offset == 10);
  assert(Drain(queue) == 0);
  assert(sink.IsNativeWasmIndirectEnabled());

  policy = {};
  policy.function_allow_count = 1;
  policy.function_allow[0] = 1;
  policy.function_deny_count = 1;
  policy.function_deny[0] = 1;
  sink.SetNativeWasmSampleBudgetPolicy(policy);
  Configure(queue);
  sink.SetNativeWasmDispatchEmitter(&CaptureBudgetDispatch);
  budget_dispatch_indexes.clear();
  dispatch(allowed, 1);
  assert(budget_dispatch_indexes.empty());
  assert(BudgetGap(pop()) == "native_wasm_dispatch_filtered");
  auto denied = ReadDispatchOverflow(pop());
  assert(denied.kind == reb::kWasmOverflowKindIdentity && denied.function_index == 1 &&
         denied.ring_index == 0);
  assert(Drain(queue) == 0);
  policy.function_deny_count = 0;
  policy.function_deny[0] = 0;
  sink.SetNativeWasmSampleBudgetPolicy(policy);
  Configure(queue);
  sink.SetNativeWasmDispatchEmitter(&CaptureBudgetDispatch);
  budget_dispatch_indexes.clear();
  dispatch(allowed, 2);
  dispatch(allowed, 1);
  assert((budget_dispatch_indexes == std::vector<std::uint32_t>{0}));
  assert(BudgetGap(pop()) == "native_wasm_dispatch_filtered");
  auto excluded = ReadDispatchOverflow(pop());
  assert(excluded.kind == reb::kWasmOverflowKindIdentity && excluded.function_index == 2 &&
         excluded.ring_index == 0);
  assert(Drain(queue) == 0);

  sink.SetNativeWasmSampleBudgetPolicy({});
  transport.Disable();
  std::cout << "PASS native Wasm sample budgets; per function per window, per call site, module "
               "allowlist, deny-wins, window turnover and reset\n";
}

// Every record claims no window and keeps no per-function count: each
// admitted execution is a full record with the next ordinal, past both the
// 1024 a window and the 64 a function of the default policy, while the filters
// still apply. Policy byte 11 carries it; earlier browsers required 0 there.
void NativeWasmEveryRecord() {
  reb::NativeWasmSampleBudgetPolicy policy;
  policy.every_record = true;
  assert(reb::IsValidNativeWasmSampleBudgetPolicy(policy));
  auto bytes = reb::EncodeNativeWasmSampleBudgetPolicy(policy);
  assert(bytes[11] == 1);
  reb::NativeWasmSampleBudgetPolicy decoded;
  assert(reb::DecodeNativeWasmSampleBudgetPolicy(bytes, decoded) && decoded.every_record &&
         decoded.samples_per_function == 0);
  bytes[11] = 2;
  assert(!reb::DecodeNativeWasmSampleBudgetPolicy(bytes, decoded));
  auto counted = policy;
  counted.samples_per_function = 1;
  assert(!reb::IsValidNativeWasmSampleBudgetPolicy(counted));
  counted.samples_per_function = 0;
  counted.samples_per_indirect_site = 1;
  assert(!reb::IsValidNativeWasmSampleBudgetPolicy(counted));
  assert(!reb::EncodeNativeWasmSampleBudgetPolicy(reb::NativeWasmSampleBudgetPolicy{})[11]);

  const auto owned_queue = std::make_unique<NativeProbeQueue>();
  NativeProbeQueue& queue = *owned_queue;
  constexpr std::array<std::uint8_t, 16> module{0,    97, 115,  109, 1, 0,    0, 0,
                                                0x0e, 2,  0x11, 0,   0, 0x11, 0, 0};
  constexpr std::string_view url = "https://owned.test/module.wasm";
  policy.function_deny_count = 1;
  policy.function_deny[0] = 5;
  sink.SetNativeWasmSampleBudgetPolicy(policy);
  Configure(queue);
  sink.SetNativeWasmDispatchEmitter(&CaptureBudgetDispatch);
  sink.SetNativeWasmIndirectEmitter(&CaptureBudgetIndirect);
  budget_dispatch_indexes.clear();
  budget_indirect_indexes.clear();
  reb::NativeWasmIndirectObservation indirect;
  indirect.header.frame_id = 8;
  indirect.execution_context_id = 7;
  indirect.document_token_high = 9;
  indirect.document_token_low = 10;
  indirect.source_url = url;
  indirect.table_index = 0;
  indirect.resolution = reb::NativeWasmIndirectResolution::kOutOfBounds;
  indirect.module_bytes = module;
  indirect.module_byte_offset = 10;
  indirect.function_index = 3;
  constexpr std::uint32_t kRecords = 3 * reb::kNativeWasmDispatchSampleBudget;
  for (std::uint32_t index = 0; index < kRecords; ++index) {
    sink.RecordNativeWasmDispatch(7, 8, url, module, 0, 8, 0, 2, 9, 10);
    sink.RecordNativeWasmIndirect(indirect);
  }
  // A second window of the thread's clock changes nothing.
  base::test_now_ns += static_cast<std::int64_t>(reb::kNativeWasmSampleWindowNs);
  sink.RecordNativeWasmDispatch(7, 8, url, module, 0, 8, 0, 2, 9, 10);
  assert(budget_dispatch_indexes.size() == kRecords + 1 &&
         budget_indirect_indexes.size() == kRecords);
  for (std::uint32_t index = 0; index < kRecords; ++index)
    assert(budget_dispatch_indexes[index] == index && budget_indirect_indexes[index] == index);
  assert(budget_dispatch_indexes.back() == kRecords);
  // Nothing was paced, so no budget gap or overflow identity was queued.
  assert(Drain(queue) == 0);
  // The filters still apply: a denied function takes no ordinal.
  sink.RecordNativeWasmDispatch(7, 8, url, module, 5, 8, 0, 2, 9, 10);
  assert(budget_dispatch_indexes.size() == kRecords + 1);
  NativeProbeEvent filtered;
  assert(queue.TryPop(filtered) && BudgetGap(filtered) == "native_wasm_dispatch_filtered");
  sink.SetNativeWasmSampleBudgetPolicy({});
  transport.Disable();
  base::test_now_ns = 100;
  std::cout << "PASS native Wasm every record: no window or per-function count on either stream, "
               "unbroken ordinals, filters kept, and policy byte 11 round trips\n";
}

// The transport sends a thread's Wasm records in batches: a full one at once,
// the rest when the task that recorded them ends or after a short hold if it
// does not, and all of them before any other message of that thread, so each
// thread's messages keep their order. A thread that exits sends what it holds.
void NativeWasmRecordBatches() {
  using Host = reb::mojom::NativeProbeHost;
  const auto owned_queue = std::make_unique<NativeProbeQueue>();
  NativeProbeQueue& queue = *owned_queue;
  constexpr std::array<std::uint8_t, 16> module{0,    97, 115,  109, 1, 0,    0, 0,
                                                0x0e, 2,  0x11, 0,   0, 0x11, 0, 0};
  constexpr std::string_view url = "https://owned.test/module.wasm";
  reb::NativeWasmSampleBudgetPolicy policy;
  policy.every_record = true;
  sink.SetNativeWasmSampleBudgetPolicy(policy);
  RenewQueue(queue);
  transport.Configure(42, reb::kAllNativeProbeCategoryMask, kForever, false,
                      {&queue, sizeof(queue)}, 7, {}, {}, {}, false, true);
  const auto record = [&] { sink.RecordNativeWasmDispatch(7, 8, url, module, 0, 8, 0, 2, 9, 10); };
  const auto sent = [] {
    const std::lock_guard<std::mutex> hold(Host::sent_lock);
    return Host::sent;
  };
  const auto sizes = [&] {
    std::vector<std::size_t> found;
    for (const auto& batch : sent())
      found.push_back(batch.size());
    return found;
  };
  {
    const std::lock_guard<std::mutex> hold(Host::sent_lock);
    Host::sent.clear();
  }
  base::test_posted_tasks.clear();
  constexpr std::size_t kRecords = 2 * 512 + 76;
  for (std::size_t index = 0; index < kRecords; ++index)
    record();
  assert((sizes() == std::vector<std::size_t>{512, 512}));
  // One flush is posted for the whole task, not one per record.
  assert(base::test_posted_tasks.size() == 1);
  base::RunPostedTasks();
  assert((sizes() == std::vector<std::size_t>{512, 512, 76}));
  std::uint64_t previous = 0;
  for (const auto& batch : sent()) {
    for (const auto sequence : batch) {
      assert(sequence > previous);
      previous = sequence;
    }
  }
  // Another message of the thread sends the batch before it.
  record();
  record();
  std::array<std::uint8_t, 32> bytes{};
  const std::string_view text = "function vm(){while(pc<n){switch(op){case 1:return;}}}";
  const std::vector<std::uint8_t> source(text.begin(), text.end());
  const reb::NativeRuntimeScript script{9, false, source};
  sink.CaptureRuntimeTypedArray(7, 8, "fixture://owned/vm.js", bytes, script);
  assert(One(queue).header.type == reb::NativeProbeType::kApiCall);
  assert((sizes() == std::vector<std::size_t>{512, 512, 76, 2, 0}));
  base::RunPostedTasks();
  assert(sent().size() == 5);
  // A thread with records still held sends them as it exits.
  std::thread([&] {
    for (int index = 0; index < 3; ++index)
      record();
  }).join();
  assert((sizes() == std::vector<std::size_t>{512, 512, 76, 2, 0, 3}));
  // A task that never ends still hands its records over: the IO thread sends
  // what the batch holds after a short hold, whatever the page is doing.
  static_cast<void>(base::RunIoTasks());
  assert(sent().size() == 6);
  base::test_posted_tasks.clear();
  for (int index = 0; index < 94; ++index)
    record();
  assert(sent().size() == 6);
  // One deadline for the batch, not one per record.
  assert((base::RunIoTasks() == std::vector<std::int64_t>{20}));
  assert((sizes() == std::vector<std::size_t>{512, 512, 76, 2, 0, 3, 94}));
  // The same task's later records get a deadline of their own.
  record();
  assert(base::RunIoTasks().size() == 1);
  assert((sizes() == std::vector<std::size_t>{512, 512, 76, 2, 0, 3, 94, 1}));
  // Nothing held, nothing sent: the task's own flush finds the batch empty.
  base::RunPostedTasks();
  assert(sent().size() == 8);
  // A thread without a task runner has no task end, so it has the deadline.
  std::thread([&] {
    base::test_has_task_runner = false;
    record();
    record();
    assert(sent().size() == 8);
    static_cast<void>(base::RunIoTasks());
    assert(sizes().back() == 2);
  }).join();
  assert(sent().size() == 9);
  // A deadline can outlive the thread whose records it was set for.
  std::thread(record).join();
  assert(sizes().back() == 1);
  static_cast<void>(base::RunIoTasks());
  assert(sent().size() == 10);
  // Both threads send while the page records: none lost, none out of order.
  {
    const std::lock_guard<std::mutex> hold(Host::sent_lock);
    Host::sent.clear();
  }
  std::atomic<bool> recording{true};
  std::thread io([&] {
    while (recording.load())
      static_cast<void>(base::RunIoTasks());
  });
  constexpr std::size_t kConcurrent = 20'000;
  for (std::size_t index = 0; index < kConcurrent; ++index)
    record();
  recording = false;
  io.join();
  static_cast<void>(base::RunIoTasks());
  std::size_t arrived = 0;
  previous = 0;
  for (const auto& batch : sent()) {
    for (const auto sequence : batch) {
      assert(sequence > previous);
      previous = sequence;
      ++arrived;
    }
  }
  assert(arrived == kConcurrent);
  Drain(queue);
  sink.SetNativeWasmSampleBudgetPolicy({});
  transport.Disable();
  base::test_posted_tasks.clear();
  std::cout << "PASS native Wasm record batches: full batches at once, the rest when the task "
               "ends or the hold passes, before any other message of the thread, and on thread "
               "exit\n";
}

std::string ScopeGapReason(const NativeProbeEvent& event) {
  assert(event.header.type == reb::NativeProbeType::kGap);
  assert(event.header.type != reb::NativeProbeType::kWasmDispatchObservation);
  return std::string(reinterpret_cast<const char*>(event.inline_payload.data()),
                     event.header.payload_size);
}
int native_wasm_limit_probes = 0;
void ProbeNativeWasmLimits() noexcept {
  ++native_wasm_limit_probes;
  sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kJitless);
  sink.NoteNativeWasmIndirectScope(reb::NativeWasmScopeGap::kJitless);
}
void NativeWasmScopeGaps() {
  NativeProbeQueue queue;
  const auto retained_before = native_wasm_retained;
  sink.SetNativeWasmLimitProbe(nullptr);
  Configure(queue);
  assert(sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kWorker));
  assert(ScopeGapReason(One(queue)) == "native_wasm_dispatch_worker_unsupported");
  assert(sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kWorker));
  assert(Drain(queue) == 0);
  assert(sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kWorklet));
  assert(ScopeGapReason(One(queue)) == "native_wasm_dispatch_worklet_unsupported");
  assert(sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kWorklet));
  assert(Drain(queue) == 0);
  sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kJitless);
  assert(ScopeGapReason(One(queue)) == "native_wasm_dispatch_jitless_unsupported");
  sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kLeftLiftoff);
  assert(ScopeGapReason(One(queue)) == "native_wasm_dispatch_left_liftoff");
  assert(sink.NoteNativeWasmIndirectScope(reb::NativeWasmScopeGap::kWorker));
  assert(ScopeGapReason(One(queue)) == "native_wasm_indirect_worker_unsupported");
  assert(sink.NoteNativeWasmIndirectScope(reb::NativeWasmScopeGap::kWorklet));
  assert(ScopeGapReason(One(queue)) == "native_wasm_indirect_worklet_unsupported");
  assert(sink.NoteNativeWasmIndirectScope(reb::NativeWasmScopeGap::kWorklet));
  assert(Drain(queue) == 0);
  sink.NoteNativeWasmIndirectScope(reb::NativeWasmScopeGap::kJitless);
  assert(ScopeGapReason(One(queue)) == "native_wasm_indirect_jitless_unsupported");
  sink.NoteNativeWasmIndirectScope(reb::NativeWasmScopeGap::kLeftLiftoff);
  assert(ScopeGapReason(One(queue)) == "native_wasm_indirect_left_liftoff");
  sink.NoteNativeWasmIndirectScope(reb::NativeWasmScopeGap::kLeftLiftoff);
  assert(Drain(queue) == 0);
  assert(native_wasm_retained == retained_before);

  // The sink still accepts a scope notice after the sample budget. The
  // admission predicate stays true so later executions can be named; this
  // checks the sink, not that a later worker execution is visited.
  Configure(queue, 43);
  sink.SetNativeWasmDispatchEmitter(&CaptureNativeWasm);
  native_wasm_retained = 0;
  native_wasm_next_index = 0;
  native_wasm_accept = true;
  constexpr std::array<std::uint8_t, 12> module{0, 97, 115, 109, 1, 0, 0, 0, 0x0e, 2, 0, 0};
  for (unsigned index = 0; index <= reb::kNativeWasmDispatchSampleBudget; ++index) {
    sink.RecordNativeWasmDispatch(7, 8, "https://owned.test/module.wasm", module, 0, 8, UINT32_MAX,
                                  2, 9, 10);
  }
  assert(native_wasm_retained == reb::kNativeWasmDispatchSampleBudget);
  assert(sink.IsNativeWasmDispatchEnabled());
  assert(ScopeGapReason(Pop(queue)) == "native_wasm_dispatch_budget_incomplete");
  auto budget_identity = ReadDispatchOverflow(Pop(queue));
  assert(budget_identity.kind == reb::kWasmOverflowKindIdentity && budget_identity.ring_index == 0);
  sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kLeftLiftoff);
  assert(ScopeGapReason(One(queue)) == "native_wasm_dispatch_left_liftoff");
  assert(sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kWorker));
  assert(ScopeGapReason(One(queue)) == "native_wasm_dispatch_worker_unsupported");
  assert(sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kWorklet));
  assert(ScopeGapReason(One(queue)) == "native_wasm_dispatch_worklet_unsupported");
  assert(Drain(queue) == 0);
  native_wasm_retained = 0;

  sink.SetNativeWasmDispatchEmitter(nullptr);
  assert(!sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kWorker));
  assert(!sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kWorklet));
  assert(Drain(queue) == 0);
  sink.NoteNativeWasmIndirectScope(reb::NativeWasmScopeGap::kWorker);
  assert(ScopeGapReason(One(queue)) == "native_wasm_indirect_worker_unsupported");
  sink.SetNativeWasmIndirectEmitter(nullptr);
  assert(!sink.NoteNativeWasmIndirectScope(reb::NativeWasmScopeGap::kJitless));
  assert(!sink.NoteNativeWasmIndirectScope(reb::NativeWasmScopeGap::kWorklet));
  assert(Drain(queue) == 0);

  Configure(queue, 44, kForever, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kVm));
  sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kJitless);
  sink.NoteNativeWasmIndirectScope(reb::NativeWasmScopeGap::kLeftLiftoff);
  assert(Drain(queue) == 0);

  sink.SetNativeWasmLimitProbe(&ProbeNativeWasmLimits);
  Configure(queue, 45);
  assert(native_wasm_limit_probes == 1);
  NativeProbeEvent first;
  NativeProbeEvent second;
  assert(queue.TryPop(first) && queue.TryPop(second));
  assert(ScopeGapReason(first) == "native_wasm_dispatch_jitless_unsupported");
  assert(ScopeGapReason(second) == "native_wasm_indirect_jitless_unsupported");
  assert(Drain(queue) == 0);
  Configure(queue, 46);
  assert(native_wasm_limit_probes == 2);
  assert(Drain(queue) == 2);
  sink.SetNativeWasmLimitProbe(nullptr);
  Configure(queue, 47);
  assert(native_wasm_limit_probes == 2);
  assert(Drain(queue) == 0);
  // A full ring refuses the gap and must not mark it sent.
  Configure(queue, 48);
  Fill(queue);
  assert(!sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kWorklet));
  assert(Drain(queue) == reb::kNativeProbeQueueCapacity);
  assert(sink.NoteNativeWasmDispatchScope(reb::NativeWasmScopeGap::kWorklet));
  assert(ScopeGapReason(One(queue)) == "native_wasm_dispatch_worklet_unsupported");
  Fill(queue);
  assert(!sink.NoteNativeWasmIndirectScope(reb::NativeWasmScopeGap::kWorklet));
  assert(Drain(queue) == reb::kNativeProbeQueueCapacity);
  assert(sink.NoteNativeWasmIndirectScope(reb::NativeWasmScopeGap::kWorklet));
  assert(ScopeGapReason(One(queue)) == "native_wasm_indirect_worklet_unsupported");
  transport.Disable();
  std::cout << "PASS native Wasm scope gaps; worker, worklet, jitless, left Liftoff, cap, "
               "full ring, and session probe\n";
}

struct ExecutionSeen {
  std::uint8_t kind = 0;
  std::uint8_t reason = 0;
  std::uint8_t known = 0;
  std::uint8_t stream = 0;
  std::uint32_t function = 0;
  std::uint32_t offset = 0;
  std::uint32_t invocation = 0;
  std::uint32_t sample = 0;
  bool module_empty = true;
  std::uint64_t module_token = 0;
};
std::vector<ExecutionSeen> execution_seen;
unsigned execution_indirect_records = 0;
std::uint32_t execution_resolution = 99;
// The last call_indirect record that carried the module's bytes.
std::uint64_t execution_module_carrier = 0;

bool CaptureExecutionIndirect(const reb::NativeWasmIndirectObservation& observation,
                              std::uint64_t) noexcept {
  execution_resolution = static_cast<std::uint32_t>(observation.resolution);
  assert(observation.callee_function_index == 2);
  if (!observation.module_token)
    execution_module_carrier = observation.header.sequence_number;
  ++execution_indirect_records;
  return true;
}
unsigned execution_nudges = 0;
void CountExecutionNudge() noexcept {
  ++execution_nudges;
}
bool CaptureExecutionOutcome(const reb::NativeWasmExecutionObservation& observation,
                             std::uint64_t) noexcept {
  execution_seen.push_back({static_cast<std::uint8_t>(observation.kind),
                            static_cast<std::uint8_t>(observation.reason), observation.known,
                            static_cast<std::uint8_t>(observation.related_stream),
                            observation.function_index, observation.module_byte_offset,
                            observation.invocation_id, observation.related_sample_index,
                            observation.module_bytes.empty(), observation.module_token});
  return true;
}
std::string_view GapText(const NativeProbeEvent& event) {
  return {reinterpret_cast<const char*>(event.inline_payload.data()), event.header.payload_size};
}
// What generated code does where a function enters and returns, and V8 around
// the two callbacks of the outcomes (V8 patch 0041).
v8::internal::RebWasmHooks& WasmHooks() {
  return v8::internal::Isolate::TryGetCurrent()->reb_wasm_hooks();
}
void EnterWasm(const bool from_wasm = false) {
  using Hooks = v8::internal::RebWasmHooks;
  auto& word = WasmHooks().host_call;
  if (from_wasm)
    return;
  if ((word & Hooks::kHostCallTail) != 0)
    word &= ~Hooks::kHostCallTail;
  else
    word = (word + (1U << Hooks::kHostCallShift)) | Hooks::kHostCallOpen;
}
void LeaveWasm(const bool from_wasm = false) {
  if (!from_wasm)
    WasmHooks().EndHostCall();
}
reb::NativeWasmExecutionHeartbeat PollWasm() {
  const auto result = sink.PollWasmExecutionHeartbeat();
  if (result == reb::NativeWasmExecutionHeartbeat::kInterrupt)
    WasmHooks().EndHostCall();
  return result;
}
void NativeWasmExecutionOutcomes() {
  const auto owned_queue = std::make_unique<NativeProbeQueue>();
  NativeProbeQueue& queue = *owned_queue;
  const auto saved_now = base::test_now_ns.load();
  constexpr std::array<std::uint8_t, 24> module{0, 97, 115, 109, 1, 0, 0, 0, 0x11, 0, 0, 0,
                                                0, 0,  0,   0,   0, 0, 0, 0, 0,    0, 0, 0};
  reb::NativeWasmIndirectObservation input;
  input.header.frame_id = 8;
  input.execution_context_id = 7;
  input.document_token_high = 9;
  input.document_token_low = 10;
  input.source_url = "https://owned.test/module.wasm";
  input.module_bytes = module;
  input.module_byte_offset = 8;
  input.function_index = 1;
  input.slot = 1;
  input.callee_function_index = 2;
  input.resolution = reb::NativeWasmIndirectResolution::kResolved;
  const auto deadline = reb::kNativeWasmExecutionDeadlineNs;
  const auto trap = [&](bool function_known, std::uint32_t function, bool offset_known,
                        std::uint32_t offset) {
    sink.ReportWasmTrap(reb::NativeWasmExecutionReason::kSignatureMismatch,
                        reb::NativeWasmExecutionBounds::kNone, function_known, function,
                        offset_known, offset, input.execution_context_id, input.header.frame_id,
                        input.source_url, input.document_token_high, input.document_token_low,
                        module);
    WasmHooks().EndHostCall();
  };
  Configure(queue);
  sink.SetNativeWasmIndirectEmitter(&CaptureExecutionIndirect);
  sink.SetNativeWasmExecutionEmitter(&CaptureExecutionOutcome);
  sink.SetNativeWasmExecutionNudge(&CountExecutionNudge);
  execution_nudges = 0;
  execution_seen.clear();
  WasmHooks().EndHostCall();  // The samples above were taken without an entry.
  trap(true, 4, true, 20);
  assert(execution_seen.empty());  // No host call, so no invented invocation.
  base::test_now_ns = 1000;
  EnterWasm();
  EnterWasm(true);
  LeaveWasm(true);
  sink.RecordNativeWasmIndirect(input);
  assert(execution_resolution ==
         static_cast<std::uint32_t>(reb::NativeWasmIndirectResolution::kResolved));
  assert(execution_resolution !=
         static_cast<std::uint32_t>(reb::NativeWasmIndirectResolution::kNull));
  assert(execution_seen.empty());
  trap(true, 4, true, 20);
  assert(execution_seen.size() == 1);
  const auto& mismatch = execution_seen[0];
  assert(mismatch.kind == static_cast<std::uint8_t>(reb::NativeWasmExecutionKind::kTrap));
  assert(mismatch.reason ==
         static_cast<std::uint8_t>(reb::NativeWasmExecutionReason::kSignatureMismatch));
  assert(mismatch.function == 4 && mismatch.offset == 20 &&
         mismatch.offset != input.module_byte_offset);
  assert((mismatch.known & reb::kNativeWasmExecutionFunctionKnown) != 0);
  assert((mismatch.known & reb::kNativeWasmExecutionOffsetKnown) != 0);
  assert(mismatch.stream ==
         static_cast<std::uint8_t>(reb::NativeWasmExecutionStream::kCallIndirect));
  // The call_indirect record of this window already carried the module, so
  // the trap names that record instead of sending the bytes again.
  assert(mismatch.sample == 0 && mismatch.invocation != 0 && mismatch.module_empty &&
         mismatch.module_token != 0 && mismatch.module_token == execution_module_carrier);
  base::test_now_ns = static_cast<std::int64_t>(1000 + deadline + 5);
  assert(PollWasm() == reb::NativeWasmExecutionHeartbeat::kContinue);
  assert(execution_seen.size() == 1);  // The trap closed the call.
  // A nonzero function with the known bit clear is refused, not stored as unknown.
  Drain(queue);
  execution_seen.clear();
  EnterWasm();
  sink.RecordNativeWasmIndirect(input);
  trap(false, 9, false, 0);
  assert(execution_seen.empty());
  const auto refused = One(queue);
  assert(refused.header.type == reb::NativeProbeType::kGap);
  assert(GapText(refused) == "native_wasm_execution_input_unavailable");
  base::test_now_ns = 2000;
  execution_seen.clear();
  EnterWasm();
  const auto indirect_before_hang = execution_indirect_records;
  sink.RecordNativeWasmIndirect(input);
  assert(sink.WasmExecutionNudgeDelayNs() == deadline);
  base::test_now_ns = static_cast<std::int64_t>(2000 + deadline - 1);
  assert(sink.WasmExecutionNudgeDelayNs() == 1);
  assert(PollWasm() == reb::NativeWasmExecutionHeartbeat::kContinue);
  assert(execution_seen.empty());
  base::test_now_ns = static_cast<std::int64_t>(2000 + deadline);
  assert(sink.WasmExecutionNudgeDelayNs() == 50'000'000ULL);
  assert(PollWasm() == reb::NativeWasmExecutionHeartbeat::kContinue);
  assert(sink.WasmExecutionNudgeDelayNs() == reb::kNativeWasmExecutionNoNudge);
  assert(execution_seen.size() == 1);
  assert(execution_seen[0].kind ==
         static_cast<std::uint8_t>(reb::NativeWasmExecutionKind::kStillExecuting));
  assert(execution_seen[0].reason ==
         static_cast<std::uint8_t>(reb::NativeWasmExecutionReason::kUnknown));
  assert(execution_seen[0].function == input.function_index);
  assert(execution_seen[0].offset == input.module_byte_offset);
  assert(execution_seen[0].module_empty);
  assert(PollWasm() == reb::NativeWasmExecutionHeartbeat::kContinue);
  assert(execution_seen.size() == 1);  // Still inside; one event.
  LeaveWasm();
  base::test_now_ns = static_cast<std::int64_t>(2000 + deadline * 2);
  assert(PollWasm() == reb::NativeWasmExecutionHeartbeat::kContinue);
  assert(execution_seen.size() == 1);
  static_cast<void>(indirect_before_hang);
  execution_seen.clear();
  base::test_now_ns = 3000;
  EnterWasm();
  sink.RecordNativeWasmIndirect(input);
  const auto records_before_later = execution_indirect_records;
  execution_nudges = 0;
  sink.RequestWasmExecutionInterrupt();
  assert(execution_nudges == 1);
  assert(PollWasm() == reb::NativeWasmExecutionHeartbeat::kInterrupt);
  assert(execution_seen.size() == 1);
  assert(execution_seen[0].kind == static_cast<std::uint8_t>(reb::NativeWasmExecutionKind::kTrap));
  assert(execution_seen[0].reason ==
         static_cast<std::uint8_t>(reb::NativeWasmExecutionReason::kInterrupt));
  assert(execution_seen[0].function == input.function_index);
  assert(execution_seen[0].offset == input.module_byte_offset);
  EnterWasm();
  sink.RecordNativeWasmIndirect(input);
  assert(execution_indirect_records == records_before_later + 1);
  assert(PollWasm() == reb::NativeWasmExecutionHeartbeat::kContinue);
  assert(execution_seen.size() == 1);  // The flag was consumed.
  LeaveWasm();
  execution_seen.clear();
  base::test_now_ns = 4000;
  EnterWasm();
  sink.RecordNativeWasmIndirect(input);
  LeaveWasm();
  base::test_now_ns = static_cast<std::int64_t>(4000 + deadline * 2);
  assert(PollWasm() == reb::NativeWasmExecutionHeartbeat::kContinue);
  assert(execution_seen.empty());
  // A return does not consume the request. The next tracked call does.
  base::test_now_ns = 4500;
  EnterWasm();
  sink.RecordNativeWasmIndirect(input);
  sink.RequestWasmExecutionInterrupt();
  LeaveWasm();
  assert(PollWasm() == reb::NativeWasmExecutionHeartbeat::kContinue);
  assert(execution_seen.empty());
  EnterWasm();
  sink.RecordNativeWasmIndirect(input);
  assert(PollWasm() == reb::NativeWasmExecutionHeartbeat::kInterrupt);
  assert(execution_seen.size() == 1);
  assert(execution_seen[0].reason ==
         static_cast<std::uint8_t>(reb::NativeWasmExecutionReason::kInterrupt));
  EnterWasm();
  sink.RecordNativeWasmIndirect(input);
  assert(PollWasm() == reb::NativeWasmExecutionHeartbeat::kContinue);
  assert(execution_seen.size() == 1);
  LeaveWasm();
  execution_seen.clear();
  // The next call has nothing of the last one, which ended without a word to
  // this sink. The deadline starts at the first sample, not at the entry, and
  // the record carries V8's number of the call, whatever came between.
  base::test_now_ns = 4550;
  EnterWasm();
  sink.RecordNativeWasmIndirect(input);
  LeaveWasm();
  for (int call = 0; call < 1000; ++call) {
    EnterWasm();
    LeaveWasm();
  }
  EnterWasm();
  assert(sink.WasmExecutionNudgeDelayNs() == reb::kNativeWasmExecutionNoNudge);
  base::test_now_ns = static_cast<std::int64_t>(4550 + deadline);
  assert(PollWasm() == reb::NativeWasmExecutionHeartbeat::kContinue);
  assert(execution_seen.empty());
  sink.RecordNativeWasmIndirect(input);
  assert(sink.WasmExecutionNudgeDelayNs() == deadline);
  const auto number = v8::CurrentWasmHostCall();
  base::test_now_ns = static_cast<std::int64_t>(4550 + 2 * deadline);
  assert(PollWasm() == reb::NativeWasmExecutionHeartbeat::kContinue);
  assert(execution_seen.size() == 1 && execution_seen[0].invocation == number);
  // Wasm that JavaScript called from inside this one ends it; what runs on
  // after that is a call of its own, begun by its first sample.
  EnterWasm();
  LeaveWasm();
  assert(!sink.IsWasmHostCallOpen());
  sink.RecordNativeWasmIndirect(input);
  assert(v8::CurrentWasmHostCall() == number + 2);
  trap(true, 4, true, 20);
  assert(execution_seen.size() == 2 && execution_seen[1].invocation == number + 2);
  execution_seen.clear();
  // Replacing the configuration drops a request aimed at the previous one.
  base::test_now_ns = 4600;
  EnterWasm();
  sink.RecordNativeWasmIndirect(input);
  sink.RequestWasmExecutionInterrupt();
  sink.SetEmitters(&AcceptRuntimeEvent, &CaptureRuntimeMetadata, 42,
                   reb::kAllNativeProbeCategoryMask, kForever, false, &NativeWasmFrameLookup);
  sink.SetNativeWasmIndirectEmitter(&CaptureExecutionIndirect);
  sink.SetNativeWasmExecutionEmitter(&CaptureExecutionOutcome);
  assert(PollWasm() == reb::NativeWasmExecutionHeartbeat::kContinue);
  assert(execution_seen.empty());
  EnterWasm();
  sink.RecordNativeWasmIndirect(input);
  assert(PollWasm() == reb::NativeWasmExecutionHeartbeat::kContinue);
  assert(execution_seen.empty());
  LeaveWasm();
  sink.SetEmitters(&AcceptRuntimeEvent, &CaptureRuntimeMetadata, 42,
                   reb::kAllNativeProbeCategoryMask, kForever, false, &NativeWasmFrameLookup);
  native_wasm_frame_lookups = 0;
  assert(sink.IsNativeWasmExecutionEnabled());
  EnterWasm();
  assert(PollWasm() == reb::NativeWasmExecutionHeartbeat::kContinue);
  assert(native_wasm_frame_lookups == 0);
  LeaveWasm();
  transport.Disable();
  EnterWasm();
  const auto nudges_while_disabled = execution_nudges;
  sink.RequestWasmExecutionInterrupt();
  assert(execution_nudges == nudges_while_disabled);
  assert(PollWasm() == reb::NativeWasmExecutionHeartbeat::kContinue);
  assert(execution_seen.empty());
  sink.SetNativeWasmExecutionNudge(nullptr);
  base::test_now_ns = saved_now;
  std::cout << "PASS native Wasm execution outcomes; signature trap distinct from null, "
               "still-executing while inside, interrupt then a later call, quiet return\n";
}

#include "compiled_script_tests.h"
#include "debugger_observation_tests.h"
#include "guest_sampler_tests.h"
#include "held_record_tests.h"
#include "held_word_tests.h"
#include "js_dispatch_stress_tests.h"
#include "js_dispatch_tests.h"
#include "js_invocation_tests.h"
#include "network_scope_tests.h"
#include "recording_relay_tests.h"
#include "recording_sink_tests.h"
#include "refused_compile_tests.h"
#include "request_stack_tests.h"
#include "script_cookie_tests.h"
#include "sequence_publish_tests.h"
#include "service_worker_answer_tests.h"
#include "source_recording_tests.h"
#include "source_storage_tests.h"
#include "stream_end_tests.h"
#include "wasm_backlog_tests.h"
#include "wasm_module_record_tests.h"
#include "wasm_skip_tests.h"

// With no session the per-event hooks a renderer thread reaches make no
// thread state: nothing is allocated on a thread that never saw capture.
void InactiveHooksAllocateNothing() {
  transport.Disable();
  std::atomic<std::uint64_t> observed{0};
  std::thread([&] {
    constexpr std::array<std::uint8_t, 8> module{0, 97, 115, 109, 1, 0, 0, 0};
    const reb::NativeWasmGuestStateView view{7, 11, 414, 8, 0, 0, nullptr, nullptr, nullptr};
    // V8 makes a thread's isolate before any hook can run on it.
    static_cast<void>(v8::internal::Isolate::TryGetCurrent());
    const auto before = allocations.load();
    sink.RecordApiCall(kRuntime, "Math.acos");
    sink.RecordApiCallOnce(kRuntime, "Math.acos", observed);
    sink.RecordPropertyRead(kRuntime, "navigator.userAgent");
    sink.RecordWebAudioCall("AudioContext.createOscillator");
    sink.RecordNativeJsInvocationRequest(1);
    sink.ObserveCapturedWasmModule(module);
    sink.PublishVmDispatchBudgetGap();
    assert(!sink.IsCaptureArmed() && !sink.IsArtifactCaptureEnabled() &&
           !sink.IsVmCaptureEnabled() && !sink.IsCanvasImageCaptureEnabled() &&
           sink.RuntimeCaptureGeneration() == 0 && sink.RuntimeScriptSourceNeeded(1, 2) &&
           !sink.RecordRequestInitiated(1, "GET", "https", "a.example.test").recorded() &&
           !reb::NativeScriptCookieSink::IsEnabled() && sink.RuntimeBufferGate().load() == 0);
    EnterWasm();
    assert(!sink.IsWasmHostCallOpen());
    sink.ReportWasmTrap(reb::NativeWasmExecutionReason::kSignatureMismatch,
                        reb::NativeWasmExecutionBounds::kNone, true, 4, true, 8, 7, 8,
                        "https://owned.test/module.wasm", 9, 10, module);
    assert(sink.WasmExecutionNudgeDelayNs() == reb::kNativeWasmExecutionNoNudge &&
           PollWasm() == reb::NativeWasmExecutionHeartbeat::kContinue);
    sink.InvalidateNativeWasmGuest(view);
    sink.RecordNativeWasmGuest(7, 8, "https://owned.test/module.wasm", module, view, 9, 10);
    assert(allocations.load() == before);
  }).join();
  std::puts("PASS inactive hooks on a fresh thread allocate nothing and make no thread state");
}

// One counter for every test: a template's static is one per test.
std::uint64_t NextTestNumberBase() {
  static std::uint64_t first_number = 1;
  first_number += 1'000'000'000'000;
  return first_number;
}

// Each test keeps a multi-megabyte ring on its own stack. Inlining every test
// into main can exceed the default 8 MiB main-thread stack, so each runs in
// its own frame.
template <auto Test>
[[gnu::noinline]] void Run() {
  // The earlier test's queue lived in this frame and is gone; a queue that
  // replaces it can sit at the same address. Production queues stay mapped.
  // Tests that set emitters without a transport number from a process-local
  // word; each test's numbers stay above every earlier test's, by more than
  // any offset a test adds to a module token it reasons about.
  sink.ResetSequencesForTesting(NextTestNumberBase());
  Test();
}

// The recording sink keeps one state for the process, and the thread count of an
// isolate that found no ring goes into the first ring any thread of the process
// claimed. A case that reads that count back from its own recording must be the
// first to claim a ring, so it runs in a process of its own before any other
// test claims one. A failed check in it aborts the child, and this fails.
template <auto Test>
void RunInFreshProcess() {
  std::cout.flush();
  std::fflush(nullptr);
  const pid_t child = fork();
  assert(child >= 0);
  if (child == 0) {
    Test();
    std::cout.flush();
    std::fflush(nullptr);
    _exit(0);
  }
  int status = 0;
  while (waitpid(child, &status, 0) < 0 && errno == EINTR) {
  }
  if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) {
    std::cerr << "A test run in a process of its own failed, wait status " << status << "\n";
    std::abort();
  }
}

int main(int argc, char** argv) {
  reb::mojom::NativeProbeHost host;
  transport.Connect(mojo::PendingRemote<reb::mojom::NativeProbeHost>(&host));
  // ThreadSanitizer wants only the case whose threads really overlap.
  if (argc == 2 && std::string_view(argv[1]) == "--js-dispatch-threads") {
    Run<&NativeJsDispatchThreads>();
    return 0;
  }
  assert(argc == 1);
  RunInFreshProcess<&recording_tests::RecordingChainNamesASecondIsolate>();
  Run<&InactiveHooksAllocateNothing>();
  Run<&NativeGuestAdmission>();
  Run<&NativeGuestModuleVerdictsAndHostRoutes>();
  Run<&NativeGuestParentDispatch>();
  Run<&NativeGuestTwoSiteNesting>();
  Run<&NativeGuestBindingReclaim>();
  Run<&NativeGuestTransportFailureCoversSlots>();
  Run<&NativeGuestModuleVerdictOverflow>();
  Run<&NativeWasmRuntimeAdmission>();
  Run<&NativeWasmIndirectAdmission>();
  Run<&NativeWasmSampleBudgetControls>();
  Run<&NativeWasmEveryRecord>();
  Run<&NativeWasmRecordBatches>();
  Run<&NativeWasmScopeGaps>();
  Run<&NativeWasmExecutionOutcomes>();
  Run<&NativeWasmModuleBacklogIsCoalesced>();
  Run<&NativeWasmBacklogIdentityKeepsAFarOffset>();
  Run<&NativeWasmSkipsLeaveTheSameRecords>();
  Run<&NativeWasmSkipsEndFromAnotherThread>();
  Run<&NativeWasmFinalWindowIsCounted>();
  Run<&NativeWasmStoppedWindowIsCounted>();
  Run<&NativeWasmSkipNeedsARecordedGap>();
  Run<&NativeWasmLateSkipsJoinNoWindow>();
  Run<&NativeWasmUnobservedStepsNeverCall>();
  Run<&NativeGuestModuleBacklogIsCoalesced>();
  Run<&NativeWasmCreditReturnsOnEveryRefusal>();
  Run<&NativeGuestCreditReturnsOnEveryRefusal>();
  Run<&NativeGuestSampleLimitIsNamedBeforeBacklog>();
  Run<&NativeJsDispatchWire>();
  Run<&NativeJsSitesAreAnnounced>();
  Run<&NativeJsDispatchAdmission>();
  Run<&NativeJsDispatchThreads>();
  Run<&NativeJsInvocationRevisions>();
  Run<&NativeJsInvocationAdmission>();
  Run<&NativeJsInvocationOpenStarts>();
  Run<&NativeJsInvocationHeldGaps>();
  Run<&HeldCountsReachAStoppedQueue>();
  Run<&HeldCountsWaitForRoom>();
  Run<&HeldCountsAreWrittenBeforeTheTimeLimit>();
  Run<&HeldCountsOfARunningPage>();
  Run<&NativeRequestStacks>();
  Run<&NativeStackScriptSourceBacklog>();
  Run<&NativeTaskChainsAndNavigations>();
  Run<&NativeRequestStarters>();
  Run<&NativeAsyncSegmentNotAdmitted>();
  Run<&NativeAsyncSegmentArtifactRefused>();
  Run<&NativeRefusedStacksResend>();
  Run<&NativeWorkerRequestStacks>();
  Run<&NativeMessageOrigins>();
  Run<&NativePromiseRegistrations>();
  Run<&NativeStackManyWorkers>();
  Run<&NativeRefusalRouting>();
  Run<&NativeRefusalConcurrency>();
  Run<&NativeDebuggerObservations>();
  Run<&DispatchSampleAdmission>();
  Run<&DispatchEmitFailureReleasesBudget>();
  Run<&OwnedRegisterSamplerAdmission>();
  Run<&PageGuestSamplerAdmission>();
  Run<&QueueMappingAndCanvasBurst>();
  Run<&RecoveryAndSaturation>();
  Run<&ConcurrentSameSite>();
  Run<&ConfigurationRaces>();
  Run<&DisabledExpiredAndMalformed>();
  Run<&RequestInitiatedFrameAttribution>();
  Run<&CompleteRecordingSwitch>();
  Run<&SequenceWordsFollowIssuedNumbers>();
  Run<&BrowserInternalExclusion>();
  Run<&RendererAnsweredRequests>();
  Run<&RequestsBlockedBeforeTheNetwork>();
  Run<&RendererFetchOwners>();
  Run<&ServiceWorkerRequestEnds>();
  Run<&ServiceWorkerStartSequenceLock>();
  Run<&ServiceWorkerAnswers>();
  Run<&RequestTargetRanges>();
  Run<&MemoryCacheReuses>();
  Run<&ScriptCookieAccess>();
  Run<&ScriptCookieReadNames>();
  Run<&CookieRemaindersReachAStoppedQueue>();
  Run<&CookieRemaindersAreWrittenBeforeTheTimeLimit>();
  Run<&CookieRemaindersNeverWaitForThePage>();
  Run<&CookieRemaindersWaitForRoom>();
  Run<&CookiesAreRecordedWhileAnythingIsHeld>();
  Run<&CookieRemaindersOfARunningPage>();
  Run<&TheHeldWordFollowsWhatIsHeld>();
  Run<&TheHeldWordIsOfItsOwnStream>();
  Run<&TheHeldWordOfAnOvertakenThread>();
  Run<&TheHeldWordOfManyThreads>();
  Run<&TheHeldWordOfOneReasonOfManyThreads>();
  Run<&HeldReasonsOfAnEndedThreadAreWritten>();
  Run<&HeldReasonsFollowTheNextRecord>();
  Run<&HeldReasonsThatAreBeingWritten>();
  Run<&HeldReasonsBelongToOneSession>();
  Run<&HeldReasonsPastTheirSlots>();
  Run<&EveryReasonGivenOnceIsHeld>();
  Run<&TheLastOmittedCountIsHeld>();
  Run<&CanvasCreatorAdmission>();
  Run<&RuntimeCreatorAdmission>();
  Run<&RuntimeScriptProvenance>();
  Run<&RuntimeKeepList>();
  Run<&RuntimeBufferFrameSelection>();
  Run<&RuntimeSourceFeed>();
  Run<&RuntimeCheckpointQueue>();
  Run<&CompiledScriptEvalIsRetainedWithLineage>();
  Run<&CompiledScriptRecordsEachScriptOnce>();
  Run<&CompiledScriptDeduplicatesSource>();
  Run<&CompiledScriptRetainsOnlyWhatSkippedTheNetwork>();
  Run<&CompiledScriptNeedsContentCapture>();
  Run<&CompiledScriptReportsMissingSource>();
  Run<&CompiledScriptBacklogIsVisible>();
  Run<&CompiledScriptLargerThanTheCredit>();
  Run<&CompiledScriptRefusedRecordKeepsNothing>();
  Run<&CompiledScriptCompleteRecordingSendsEveryText>();
  Run<&SourceDuplicateNeedsTheBrowsersAnswer>();
  Run<&SourceCompleteRecordingSendsAStoredTextOnce>();
  Run<&SourceStoredTableComparesTheWholeDigest>();
  Run<&SourceStoredTableNeverClaimsAnUnstoredDigest>();
  Run<&SourceCompleteRecordingWaitsForCredit>();
  Run<&SourceNoWaitWhereItCouldNotEnd>();
  Run<&SourceCreditWaitEndsAndSaysSo>();
  Run<&SourceRecordsTakeTheNumbersOfTheirStream>();
  Run<&RefusedRepeatedTextIsReadOnlyAFewTimes>();
  Run<&OversizedScriptAndModuleAreRecords>();
  Run<&CompiledScriptOriginDecidesTheNetworkJoin>();
  Run<&CompiledScriptRecordsOriginWorldAndFlags>();
  Run<&CompiledScriptReportsLoneSurrogates>();
  Run<&CompiledScriptRecordsFailedCompiles>();
  Run<&RefusedCompileEveryRepeatIsARecord>();
  Run<&RefusedCompileCreatorIsInTheIdentity>();
  Run<&RefusedCompileCompleteRecordingSendsEveryText>();
  Run<&RefusedCompileHashesInChunksAndCopiesOnce>();
  Run<&RefusedCompileTextsThatDifferOnlyInTheTailAreNotEqual>();
  Run<&RefusedCompileEncodesExactTextAcrossChunks>();
  Run<&WasmModuleRecordsEveryOutcomeWithItsBytes>();
  Run<&WasmModuleRecordsAValidatedModule>();
  Run<&WasmModuleSecondLoadIsAnotherRecord>();
  Run<&WasmModuleDigestMemoNamesTheModule>();
  Run<&WasmModuleFailedCallBytesAreReadOnce>();
  Run<&WasmModuleBytesPastTheLimitAreARecordAndAGap>();
  Run<&WasmModuleRefusedBytesAreOfferedAgain>();
  Run<&WasmModuleBytesNeedNoContentCapture>();
  Run<&WasmModuleErrorTextBacklogIsVisible>();
  Run<&WasmModuleOriginsFitOnlyModules>();
  Run<&WasmModuleReportWhileDisabledRecordsNothing>();
  Run<&CompiledScriptUndeliveredTextIsMarkedAndSentAgain>();
  Run<&CompiledScriptShieldsInjectionIsNamed>();
  Run<&CompiledScriptScopeNamesTheOrigin>();
  Run<&CompiledScriptCallbackCopiesTheScope>();
  Run<&CompiledScriptDisabledRecordsNothing>();
  Run<&recording_tests::RecordingStateIsNotMadeWhereNothingRecords>();
  Run<&recording_tests::RecordingRingsAreRefusedUnlessWhole>();
  Run<&recording_tests::RecordingStreamReachesItsRing>();
  Run<&recording_tests::RecordingRingsGoToTheirThreads>();
  Run<&recording_tests::RecordingRetiredRingIsNotClaimed>();
  Run<&recording_tests::RecordingSecondIsolateOnAThreadIsCounted>();
  Run<&recording_tests::RecordingWaitEndsWithTheRecording>();
  Run<&recording_tests::RecordingCopiesEventsBeforeTheQueue>();
  Run<&recording_tests::RecordingRefusalsAreVisible>();
  Run<&SourceRecordsAreCopiedIntoTheRecordingStream>();
  Run<&recording_tests::RecordingRelayAnnouncesAndSaysWhenItCannot>();
  Run<&recording_tests::RecordingRelayRefusesAReplyThatDisagreesWithItself>();
  Run<&recording_tests::RecordingRelayNeedsItsSwitches>();
  Run<&recording_tests::RecordingRelayDoesNotWaitForeverForAStalledRecorder>();
  Run<&recording_tests::RecordingRelayReleaseNeverWaits>();
  Run<&recording_tests::RecordingChainReachesTheDisk>();
  std::cout << "Renderer ring admission only; no full Chromium/Mojo/runtime validation.\n";
}
