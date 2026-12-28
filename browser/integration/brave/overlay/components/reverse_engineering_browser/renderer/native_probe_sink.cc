// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/renderer/native_probe_sink.h"
#include "brave/components/reverse_engineering_browser/common/native_wasm_guest_wire.h"

#include "brave/components/reverse_engineering_browser/common/native_network_request.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_queue.h"
#include "brave/components/reverse_engineering_browser/common/native_script_source.h"
#include "brave/components/reverse_engineering_browser/common/page_guest_dispatch.h"
#include "brave/components/reverse_engineering_browser/renderer/native_compiled_script_scope.h"
#include "brave/components/reverse_engineering_browser/renderer/native_fetch_owner.h"
#include "brave/components/reverse_engineering_browser/renderer/native_held_records.h"
#include "brave/components/reverse_engineering_browser/renderer/native_service_worker_starts.h"

#include <algorithm>
#include <array>
#include <bit>
#include <bitset>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <memory>
#include <new>
#include <optional>
#include <span>
#include <string>
#include <string_view>
#include <type_traits>
#include <unordered_map>
#include <unordered_set>
#include <utility>
#include <vector>

#include "base/compiler_specific.h"
#include "base/memory/raw_ref.h"
#include "base/no_destructor.h"
#include "base/process/process_handle.h"
#include "base/threading/platform_thread.h"
#include "base/threading/thread_local.h"
#include "base/time/time.h"
#include "brave/components/reverse_engineering_browser/common/native_os_process_id.h"

namespace reb {

namespace {

// prefix, the decimal slot and suffix in buffer: the per-site reason of a
// JavaScript dispatch or invocation gap.
std::string_view NativeJsSiteReason(std::array<char, 64>& buffer,
                                    const std::string_view prefix,
                                    const std::size_t slot,
                                    const std::string_view suffix) noexcept {
  std::array<char, 20> digits{};
  std::size_t count = 0;
  for (std::size_t value = slot; count == 0 || value != 0; value /= 10)
    digits[count++] = static_cast<char>('0' + value % 10);
  if (prefix.size() + count + suffix.size() > buffer.size())
    return {};
  std::size_t length = 0;
  for (const char c : prefix)
    buffer[length++] = c;
  while (count != 0)
    buffer[length++] = digits[--count];
  for (const char c : suffix)
    buffer[length++] = c;
  return {buffer.data(), length};
}

// The next ordinal of a site's records, saturating rather than wrapping.
std::uint32_t NextNativeJsOrdinal(std::atomic<std::uint32_t>& next) noexcept {
  std::uint32_t ordinal = next.load(std::memory_order_relaxed);
  while (ordinal != std::numeric_limits<std::uint32_t>::max() &&
         !next.compare_exchange_weak(ordinal, ordinal + 1, std::memory_order_relaxed)) {
  }
  return ordinal;
}

std::uint64_t MonotonicTimeNs() noexcept {
  return static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
}

bool IsFingerprintSurfaceCategory(const NativeProbeCategory category) noexcept {
  switch (category) {
    case NativeProbeCategory::kCanvas:
    case NativeProbeCategory::kWebGl:
    case NativeProbeCategory::kWebAudio:
    case NativeProbeCategory::kNavigator:
    case NativeProbeCategory::kPermissions:
    case NativeProbeCategory::kStorage:
    case NativeProbeCategory::kWebRtc:
    case NativeProbeCategory::kRuntime:
      return true;
    case NativeProbeCategory::kUnknown:
    case NativeProbeCategory::kWasm:
    case NativeProbeCategory::kNetwork:
    case NativeProbeCategory::kVm:
    case NativeProbeCategory::kArtifact:
      return false;
  }
  return false;
}

constexpr std::size_t kRuntimeTypedArrayMinBytes = 32;

// One script of one execution context.
struct RuntimeScriptKey final {
  std::uint64_t execution_context_id = 0;
  std::uint64_t script_id = 0;
  bool operator==(const RuntimeScriptKey&) const = default;
};
struct RuntimeScriptKeyHash final {
  std::size_t operator()(const RuntimeScriptKey& key) const noexcept {
    return static_cast<std::size_t>(key.execution_context_id ^
                                    (key.script_id * 0x9E3779B97F4A7C15ULL));
  }
};

// The scripts whose source this thread sent in one configuration.
struct RuntimeScriptCache final {
  std::uint64_t generation = 0;
  std::unordered_set<RuntimeScriptKey, RuntimeScriptKeyHash> keys;
};

// The snapshots this thread sent: one copy of each content of each script.
struct RuntimeSentSnapshots final {
  struct Snapshot final {
    std::uint64_t execution_context_id = 0;
    std::uint64_t script_id = 0;
    std::size_t size = 0;
    std::array<std::uint8_t, 32> sha256{};
    bool operator==(const Snapshot&) const = default;
  };
  // The digest is already uniform, so part of it is the hash.
  struct Hash final {
    std::size_t operator()(const Snapshot& snapshot) const noexcept {
      return static_cast<std::size_t>(
          std::bit_cast<std::array<std::uint64_t, 4>>(snapshot.sha256)[0] ^ snapshot.script_id);
    }
  };
  std::uint64_t generation = 0;
  std::unordered_set<Snapshot, Hash> snapshots;
};

struct RuntimeObservation final {
  bool candidate = false;
  bool dispatch = false;
  bool examined = false;
  bool unavailable = false;
};
struct RuntimeObservationCache final {
  std::uint64_t generation = 0;
  std::unordered_map<RuntimeScriptKey, RuntimeObservation, RuntimeScriptKeyHash> observations;
  bool no_signal_reported = false;
  bool classification_limit_reported = false;
  bool classification_unavailable_reported = false;
};

struct RuntimeThreadState final {
  RuntimeScriptCache scripts;
  RuntimeObservationCache observations;
  RuntimeSentSnapshots sent;
};
struct WasmHostCall;
struct WasmModuleBindings;
struct GuestThreadState;
struct JsDispatchThreadState;

// A thread's sink state beyond a few words. Each part is made by the first
// active-path use that writes it and freed when the thread exits; a read
// finds null on a thread no active path reached. Darwin's dyld mallocs and
// fills an image's whole thread_local block on a thread's first touch of any
// thread_local in it, so state this size never lives in that block.
struct SinkThreadState final {
  SinkThreadState();
  ~SinkThreadState();
  SinkThreadState(const SinkThreadState&) = delete;
  SinkThreadState& operator=(const SinkThreadState&) = delete;
  std::unique_ptr<RuntimeThreadState> runtime;
  std::unique_ptr<WasmHostCall> wasm;
  std::unique_ptr<WasmModuleBindings> wasm_modules;
  std::unique_ptr<GuestThreadState> guest;
  std::unique_ptr<JsDispatchThreadState> js_dispatch;
};

// A thread_local unique_ptr would need an exit-time destructor, which
// Chromium refuses; the slot frees each thread's state at its exit.
base::ThreadLocalOwnedPointer<SinkThreadState>& SinkThreadStates() {
  static base::NoDestructor<base::ThreadLocalOwnedPointer<SinkThreadState>> states;
  return *states;
}

// Never allocates: null on a thread without state.
SinkThreadState* FindSinkThreadState() noexcept {
  return SinkThreadStates().Get();
}

SinkThreadState& EnsureSinkThreadState() {
  SinkThreadState* state = SinkThreadStates().Get();
  if (!state) {
    auto fresh = std::make_unique<SinkThreadState>();
    state = fresh.get();
    SinkThreadStates().Set(std::move(fresh));
  }
  return *state;
}

// What one thread of a configuration counted at the armed JavaScript sites.
// Each worker runs its own isolate on its own thread, so counts shared by the
// process could not say which thread lost a record, and one thread's gap would
// hide another's.
struct JsDispatchThreadState final {
  std::uint64_t generation = 0;
  // Each site's next dispatch ordinal.
  std::array<std::uint32_t, kNativeJsDispatchSiteLimit> ordinals{};
  // The gaps already stored or held: transport, input, IDs exhausted, then one
  // per site slot.
  std::bitset<3 + kNativeJsDispatchSiteLimit> gaps;
};
// This thread's counts of `generation`; an older configuration's are cleared.
// Only an active configuration's path may call it: it allocates once a thread.
JsDispatchThreadState& EnsureJsDispatchThread(const std::uint64_t generation) {
  SinkThreadState& state = EnsureSinkThreadState();
  if (!state.js_dispatch) {
    state.js_dispatch = std::make_unique<JsDispatchThreadState>();
  }
  if (state.js_dispatch->generation != generation) {
    state.js_dispatch->generation = generation;
    state.js_dispatch->ordinals.fill(0);
    state.js_dispatch->gaps.reset();
  }
  return *state.js_dispatch;
}

const RuntimeThreadState* FindRuntimeThreadState() noexcept {
  const SinkThreadState* const state = FindSinkThreadState();
  return state ? state->runtime.get() : nullptr;
}

// A Wasm window budget claim word: the budget epoch above kWasmWindowCountBits
// and that epoch's retained count below. A word tagged with an older epoch is
// an empty window, so a turnover never clears it. A newer tag means the
// caller's epoch has closed.
constexpr unsigned kWasmWindowCountBits = 24;
constexpr std::uint64_t kWasmWindowCountMask = (std::uint64_t{1} << kWasmWindowCountBits) - 1;
static_assert(kNativeWasmDispatchSampleBudget < kWasmWindowCountMask);
static_assert(kNativeWasmIndirectSampleBudget < kWasmWindowCountMask);
static_assert(kNativeWasmExecutionBudget < kWasmWindowCountMask);
enum class WasmWindowClaim : std::uint8_t { kClaimed, kFull, kClosed };

WasmWindowClaim ClaimWasmWindow(std::atomic<std::uint64_t>& claims,
                                const std::uint64_t epoch,
                                const std::size_t budget) noexcept {
  // An epoch past the tag fails closed, after far more windows than a
  // renderer lives through.
  if (epoch >= (std::uint64_t{1} << (64 - kWasmWindowCountBits)))
    return WasmWindowClaim::kClosed;
  auto word = claims.load(std::memory_order_acquire);
  for (;;) {
    const auto tag = word >> kWasmWindowCountBits;
    if (tag > epoch)
      return WasmWindowClaim::kClosed;
    const auto count = tag == epoch ? word & kWasmWindowCountMask : 0;
    if (count >= budget)
      return WasmWindowClaim::kFull;
    if (claims.compare_exchange_weak(word, (epoch << kWasmWindowCountBits) | (count + 1),
                                     std::memory_order_acq_rel, std::memory_order_acquire))
      return WasmWindowClaim::kClaimed;
  }
}

bool WasmWindowFull(const std::atomic<std::uint64_t>& claims,
                    const std::uint64_t epoch,
                    const std::size_t budget) noexcept {
  const auto word = claims.load(std::memory_order_acquire);
  return (word >> kWasmWindowCountBits) == epoch && (word & kWasmWindowCountMask) >= budget;
}

// Returns a claim whose record never reached the browser, while its window is
// still open, so a later execution of the window can be kept instead.
void ReleaseWasmWindow(std::atomic<std::uint64_t>& claims, const std::uint64_t epoch) noexcept {
  auto word = claims.load(std::memory_order_acquire);
  while ((word >> kWasmWindowCountBits) == epoch && (word & kWasmWindowCountMask) != 0) {
    if (claims.compare_exchange_weak(word, word - 1, std::memory_order_acq_rel,
                                     std::memory_order_acquire))
      return;
  }
}

// A module this thread sent in one budget epoch. A later Wasm record of the
// same epoch names the record that carried the bytes instead of copying them
// again. Both records go through this thread's host remote, so the browser
// reads the bytes first. The next window sends each module once more, which
// also replaces a binding the browser refused.
struct WasmModuleBinding final {
  std::uint64_t generation = 0;
  std::uint64_t budget_epoch = 0;
  std::uint64_t frame_id = 0;
  std::uint64_t execution_context_id = 0;
  std::uint64_t document_token_high = 0;
  std::uint64_t document_token_low = 0;
  // V8 keeps a module's wire bytes at one address for its lifetime. The
  // fingerprint tells it from a module freed and replaced at that address.
  const std::uint8_t* data = nullptr;
  std::size_t size = 0;
  std::uint64_t fingerprint = 0;
  // The sequence number of the record that carried the bytes; 0 is unused.
  std::uint64_t token = 0;
  std::uint64_t last_use = 0;
};
struct WasmModuleBindings final {
  std::array<WasmModuleBinding, 16> entries{};
  std::uint64_t use_clock = 0;
};

// FNV-1a over the size and at most the first and last 64 bytes.
std::uint64_t WasmModuleFingerprint(const std::span<const std::uint8_t> bytes) noexcept {
  std::uint64_t hash = 0xcbf29ce484222325ULL ^ bytes.size();
  const auto mix = [&hash](const std::uint8_t byte) { hash = (hash ^ byte) * 0x100000001b3ULL; };
  const std::size_t head = std::min<std::size_t>(64, bytes.size());
  for (std::size_t i = 0; i < head; ++i)
    mix(bytes[i]);
  for (std::size_t i = std::max(head, bytes.size() - std::min<std::size_t>(64, bytes.size()));
       i < bytes.size(); ++i)
    mix(bytes[i]);
  return hash;
}

WasmModuleBinding DescribeWasmModule(const std::uint64_t generation,
                                     const std::uint64_t budget_epoch,
                                     const std::uint64_t frame_id,
                                     const std::uint64_t execution_context_id,
                                     const std::uint64_t document_token_high,
                                     const std::uint64_t document_token_low,
                                     const std::span<const std::uint8_t> bytes) noexcept {
  return {.generation = generation,
          .budget_epoch = budget_epoch,
          .frame_id = frame_id,
          .execution_context_id = execution_context_id,
          .document_token_high = document_token_high,
          .document_token_low = document_token_low,
          .data = bytes.data(),
          .size = bytes.size(),
          .fingerprint = WasmModuleFingerprint(bytes)};
}

// The token of this thread's earlier record that sent the same module in the
// same epoch, or 0 when this record must carry the bytes.
std::uint64_t BoundWasmModuleToken(const WasmModuleBinding& wanted) noexcept {
  SinkThreadState* const state = FindSinkThreadState();
  if (!state || !state->wasm_modules || !wanted.data || !wanted.size)
    return 0;
  WasmModuleBindings& modules = *state->wasm_modules;
  for (WasmModuleBinding& entry : modules.entries) {
    if (entry.token && entry.generation == wanted.generation &&
        entry.budget_epoch == wanted.budget_epoch && entry.frame_id == wanted.frame_id &&
        entry.execution_context_id == wanted.execution_context_id &&
        entry.document_token_high == wanted.document_token_high &&
        entry.document_token_low == wanted.document_token_low && entry.data == wanted.data &&
        entry.size == wanted.size && entry.fingerprint == wanted.fingerprint) {
      entry.last_use = ++modules.use_clock;
      return entry.token;
    }
  }
  return 0;
}

// After a record carried this module's bytes to the browser. An entry of an
// older epoch is free; otherwise the least recently named one is replaced.
void BindWasmModule(WasmModuleBinding sent, const std::uint64_t token) {
  SinkThreadState& state = EnsureSinkThreadState();
  if (!state.wasm_modules)
    state.wasm_modules = std::make_unique<WasmModuleBindings>();
  WasmModuleBindings& modules = *state.wasm_modules;
  WasmModuleBinding* victim = &modules.entries.front();
  for (WasmModuleBinding& entry : modules.entries) {
    if (!entry.token || entry.generation != sent.generation ||
        entry.budget_epoch != sent.budget_epoch) {
      victim = &entry;
      break;
    }
    if (entry.last_use < victim->last_use)
      victim = &entry;
  }
  sent.token = token;
  sent.last_use = ++modules.use_clock;
  *victim = sent;
}

RuntimeThreadState& EnsureRuntimeThreadState() {
  SinkThreadState& state = EnsureSinkThreadState();
  if (!state.runtime) {
    state.runtime = std::make_unique<RuntimeThreadState>();
  }
  return *state.runtime;
}

// This thread's observations of `generation`, emptied when it changes.
RuntimeObservationCache& RuntimeObservationsFor(const std::uint64_t generation) {
  RuntimeObservationCache& observations = EnsureRuntimeThreadState().observations;
  if (observations.generation != generation) {
    observations = {};
    observations.generation = generation;
  }
  return observations;
}

// The snapshots this thread sent in `generation`, emptied when it changes.
RuntimeSentSnapshots& RuntimeSentSnapshotsFor(const std::uint64_t generation) {
  RuntimeSentSnapshots& sent = EnsureRuntimeThreadState().sent;
  if (sent.generation != generation) {
    sent = {};
    sent.generation = generation;
  }
  return sent;
}

// This thread's observations of `generation`, or null without any.
const RuntimeObservationCache* FindRuntimeObservations(const std::uint64_t generation) noexcept {
  const RuntimeThreadState* const state = FindRuntimeThreadState();
  return state && state->observations.generation == generation ? &state->observations : nullptr;
}

inline constexpr std::size_t kCompiledScriptTableSlots = 4096;

struct CompiledScriptKey final {
  std::uint64_t execution_context_id = 0;
  std::uint64_t script_id = 0;
  bool operator==(const CompiledScriptKey&) const = default;
};

// One thread's memory of one configuration. Both tables are direct-mapped: a
// collision forgets the older entry, which costs a repeated record and never
// a lost one. Heap-allocated so idle threads pay nothing.
// The digest of a Wasm module's bytes, kept by the V8 script ID the isolate
// gives the module for as long as it holds it. Direct-mapped like the rest: a
// collision hashes the module again.
struct WasmDigestEntry final {
  // A script ID is unique only inside one isolate, so the isolate is part of
  // the key. A module's bytes never change under their script ID.
  std::uint64_t isolate_key = 0;
  std::uint32_t script_id = 0;
  std::uint64_t length = 0;
  std::array<std::uint8_t, 32> digest{};
};

// A text this thread refused to compile, known by its length and a sample of
// its units. Direct-mapped: a collision restarts the count, which reads the
// text in full once more and loses nothing.
struct RefusedTextSample final {
  std::uint64_t sample = 0;
  std::uint32_t units = 0;
  std::uint32_t count = 0;
};
// A refused text shorter than this is read in full every time: it costs less
// than the table lookup is worth.
inline constexpr std::uint32_t kRefusedTextMinUnits = 32768;
// Refusals of one text read in full before the rest are recorded unread.
inline constexpr std::uint32_t kRefusedTextFullReads = 4;

// Eight windows of eight units spread over the text, first to last: enough to
// tell a repeat of one text from another of the same length, at the cost of
// eight small reads. It never decides that two texts are equal, only that
// reading the second again is not worth its price.
std::uint64_t SampleLazyText(NativeLazyScriptSource& lazy) noexcept {
  constexpr std::uint32_t kWindows = 8;
  constexpr std::uint32_t kWindowUnits = 8;
  const std::uint32_t units = lazy.Units();
  std::uint64_t hash = 1469598103934665603ULL;
  std::array<char16_t, kWindowUnits> window;
  for (std::uint32_t w = 0; w < kWindows; ++w) {
    const auto offset = static_cast<std::uint32_t>(
        (static_cast<std::uint64_t>(units - kWindowUnits) * w) / (kWindows - 1));
    lazy.Read(offset, window);
    for (const char16_t unit : window) {
      hash = (hash ^ unit) * 1099511628211ULL;
    }
  }
  return hash;
}

struct CompiledScriptThreadState final {
  std::uint64_t generation = 0;
  std::array<RefusedTextSample, 64> refused_texts{};
  std::array<CompiledScriptKey, kCompiledScriptTableSlots> recorded{};
  std::array<WasmDigestEntry, 1024> wasm_digests{};
  bool backlog_reported = false;
};

// Frees each thread's state when that thread exits. A thread_local
// unique_ptr would need an exit-time destructor, which Chromium refuses.
base::ThreadLocalOwnedPointer<CompiledScriptThreadState>& CompiledScriptStates() {
  static base::NoDestructor<base::ThreadLocalOwnedPointer<CompiledScriptThreadState>> states;
  return *states;
}

CompiledScriptThreadState& CompiledScriptStateFor(const std::uint64_t generation) {
  CompiledScriptThreadState* state = CompiledScriptStates().Get();
  if (!state || state->generation != generation) {
    auto fresh = std::make_unique<CompiledScriptThreadState>();
    fresh->generation = generation;
    state = fresh.get();
    CompiledScriptStates().Set(std::move(fresh));
  }
  return *state;
}

std::size_t CompiledScriptSlot(const CompiledScriptKey& key) noexcept {
  return static_cast<std::size_t>((key.execution_context_id ^ (key.script_id * 0x9E3779B1U)) %
                                  kCompiledScriptTableSlots);
}

const RuntimeObservation* FindRuntimeObservation(
    const RuntimeObservationCache& runtime_observations,
    const std::uint64_t context,
    const std::uint64_t script) noexcept {
  const auto found = runtime_observations.observations.find({context, script});
  return found == runtime_observations.observations.end() ? nullptr : &found->second;
}

bool RuntimeObservationHasCapacity(const RuntimeObservationCache& runtime_observations) noexcept {
  return runtime_observations.observations.size() < kRuntimeObservedScripts;
}

// The script's observation, added when the table has room for it. A script is
// examined once, so its source is converted and scanned once.
RuntimeObservation* ClaimRuntimeObservation(RuntimeObservationCache& runtime_observations,
                                            const std::uint64_t context,
                                            const std::uint64_t script) noexcept {
  const RuntimeScriptKey key{context, script};
  if (const auto found = runtime_observations.observations.find(key);
      found != runtime_observations.observations.end()) {
    return &found->second;
  }
  if (!RuntimeObservationHasCapacity(runtime_observations)) {
    return nullptr;
  }
  return &runtime_observations.observations[key];
}

constexpr char AsciiLower(unsigned char c) noexcept;

[[nodiscard]] bool StartsWithAscii(const std::string_view text,
                                   const std::string_view prefix) noexcept {
  if (text.size() < prefix.size()) {
    return false;
  }
  for (std::size_t index = 0; index < prefix.size(); ++index) {
    if (AsciiLower(static_cast<unsigned char>(text[index])) != prefix[index]) {
      return false;
    }
  }
  return true;
}

// Metadata sanitization. Ambiguous or control-containing URLs are unavailable
// (empty). data and javascript URLs must never become source metadata.
// allow_blob is false while decoding the inner origin of a blob URL. A URL may
// be as long as kNativeArtifactMaxUrlBytes, so the result is a heap string.
std::string SanitizeRuntimeSourceUrl(std::string_view input, const bool allow_blob) noexcept {
  if (input.empty() || input.size() > kNativeArtifactMaxUrlBytes) {
    return {};
  }
  for (const char character : input) {
    const auto ch = static_cast<unsigned char>(character);
    if (ch <= 0x20 || ch == 0x7f || ch == '\\') {
      return {};
    }
  }
  input = input.substr(0, input.find_first_of("?#"));
  if (allow_blob && StartsWithAscii(input, "blob:")) {
    const std::string inner = SanitizeRuntimeSourceUrl(input.substr(5), false);
    if (inner.empty() ||
        (!StartsWithAscii(inner, "https://") && !StartsWithAscii(inner, "http://"))) {
      return {};
    }
    return "blob:" + inner;
  }
  const auto scheme = input.find("://");
  if (scheme == std::string_view::npos || scheme > 7) {
    return {};
  }
  std::array<char, 8> scheme_storage{};
  for (std::size_t index = 0; index < scheme; ++index) {
    const auto ch = input[index];
    scheme_storage[index] = ch >= 'A' && ch <= 'Z' ? static_cast<char>(ch + ('a' - 'A')) : ch;
  }
  const std::string_view scheme_name(scheme_storage.data(), scheme);
  const bool script_label = scheme_name == "script";
  if (scheme_name != "http" && scheme_name != "https" && scheme_name != "fixture" &&
      !script_label) {
    return {};
  }
  const std::size_t cut_begin = scheme + 3;
  const auto authority_end = input.find('/', cut_begin);
  const auto authority = input.substr(cut_begin, authority_end - cut_begin);
  std::size_t cut_end = 0;
  const auto at = authority.rfind('@');
  if (at != std::string_view::npos) {
    cut_end = cut_begin + at + 1;
  }
  if (authority.empty() || cut_end == cut_begin + authority.size()) {
    return {};
  }
  if (script_label) {
    if (at != std::string_view::npos || authority_end != std::string_view::npos) {
      return {};
    }
    for (const char character : authority) {
      if (character < '0' || character > '9') {
        return {};
      }
    }
  }
  std::string output;
  output.reserve(input.size());
  for (std::size_t index = 0; index < input.size(); ++index) {
    if (cut_end != 0 && index >= cut_begin && index < cut_end) {
      continue;
    }
    output.push_back(input[index]);
  }
  return output;
}

// A script with no name is still the allocating script. The label is the id
// only, so the page cannot put source text into the URL field.
std::string RuntimeScriptIdentityLabel(const std::uint64_t script_id) noexcept {
  return "script://" + std::to_string(script_id);
}

// Names Chromium gives its own pages' scripts and those of extensions.
bool IsBrowserScriptName(const std::string_view name) noexcept {
  for (const std::string_view prefix :
       {"chrome:", "chrome-untrusted:", "chrome-extension:", "chrome-search:", "chrome-error:",
        "brave:", "devtools:", "extensions::", "v8/"}) {
    if (StartsWithAscii(name, prefix)) {
      return true;
    }
  }
  return false;
}

// Same structural weights as the offline JavaScript detector. Anti-bot lexical
// rules are relevance only and do not admit a buffer. The scan never executes
// source. One malloc/free pair keeps this path noexcept under -fno-exceptions.
constexpr std::size_t kRuntimeSourceScanBytes = kRuntimeScriptNoteBytes;
constexpr std::size_t kRuntimeSourceMaxFunctions = 256;
constexpr int kRuntimeCandidateScore = 20;
constexpr int kRuntimeLikelyScore = 60;
constexpr int kRuntimeLikelyFamilies = 3;

struct RuntimeSourceTier final {
  bool likely = false;
  bool candidate = false;
  bool dispatch = false;
  // False only when the scan did not run, so the caller can try again.
  bool scanned = false;
};

struct RuntimeRegion final {
  std::size_t start = 0;
  std::size_t end = 0;
  std::uint16_t id = 0;
};

constexpr bool IsAsciiWord(const unsigned char c) noexcept {
  return (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '_';
}

constexpr bool IsIdentStart(const unsigned char c) noexcept {
  return (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || c == '_' || c == '$';
}

constexpr bool IsIdentCont(const unsigned char c) noexcept {
  return IsIdentStart(c) || (c >= '0' && c <= '9');
}

constexpr bool IsAsciiSpace(const unsigned char c) noexcept {
  return c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '\f' || c == '\v';
}

constexpr char AsciiLower(const unsigned char c) noexcept {
  return c >= 'A' && c <= 'Z' ? static_cast<char>(c - 'A' + 'a') : static_cast<char>(c);
}

constexpr std::size_t AlignUp(const std::size_t value, const std::size_t alignment) noexcept {
  return (value + alignment - 1U) & ~(alignment - 1U);
}

// The mask is a forward lexer, not a parser. Retain token context separately
// from the bytes being blanked: a string, template or regex is still an operand
// when deciding whether the next slash is division. Reuse the classifier's
// bounded scratch stack for delimiter context instead of rescanning backwards.
enum class ScriptDelimiter : std::size_t {
  kGroup,
  kControl,
  kFunctionExpression,
  kFunctionDeclaration,
  kObject,
  kExpressionBody,
  kStatementBody,
  kBracket,
  kPendingClassExpression,
  kPendingClassDeclaration,
};

void MaskScriptSource(const std::span<char> text,
                      const std::span<std::size_t> delimiters) noexcept {
  std::size_t depth = 0;
  bool operand_expected = true;
  bool statement_start = true;
  bool property_name = false;
  bool control_paren = false;
  bool label_pending = false;
  ScriptDelimiter function_paren = ScriptDelimiter::kGroup;
  ScriptDelimiter function_body = ScriptDelimiter::kGroup;
  for (std::size_t index = 0; index < text.size(); ++index) {
    const char current = text[index];
    const char next = index + 1U < text.size() ? text[index + 1U] : '\0';
    if (IsAsciiSpace(static_cast<unsigned char>(current))) {
      continue;
    }
    if (current == '/' && (next == '/' || next == '*')) {
      const bool line = next == '/';
      text[index++] = ' ';
      text[index] = ' ';
      while (index + 1U < text.size()) {
        ++index;
        const char ch = text[index];
        text[index] = ' ';
        if (line && (ch == '\n' || ch == '\r')) {
          text[index] = ch;
          break;
        }
        if (!line && ch == '*' && index + 1U < text.size() && text[index + 1U] == '/') {
          text[++index] = ' ';
          break;
        }
      }
      continue;
    }
    if (current == '\'' || current == '"' || current == '`' ||
        (current == '/' && operand_expected)) {
      const bool regex = current == '/';
      bool escaped = false;
      bool character_class = false;
      text[index] = ' ';
      while (index + 1U < text.size()) {
        ++index;
        const char ch = text[index];
        text[index] = ' ';
        if (escaped) {
          escaped = false;
        } else if (ch == '\\') {
          escaped = true;
        } else if (regex && ch == '[') {
          character_class = true;
        } else if (regex && ch == ']') {
          character_class = false;
        } else if (ch == current && !character_class) {
          if (regex) {
            while (index + 1U < text.size() &&
                   IsIdentCont(static_cast<unsigned char>(text[index + 1U]))) {
              text[++index] = ' ';
            }
          }
          break;
        }
      }
      operand_expected = false;
      statement_start = false;
      property_name = false;
      control_paren = false;
      function_body = ScriptDelimiter::kGroup;
      continue;
    }
    if (IsIdentStart(static_cast<unsigned char>(current))) {
      const std::size_t start = index;
      while (index + 1U < text.size() &&
             IsIdentCont(static_cast<unsigned char>(text[index + 1U]))) {
        ++index;
      }
      const auto word_bytes = text.subspan(start, index - start + 1U);
      const std::string_view word(word_bytes.data(), word_bytes.size());
      if (!property_name && word == "class") {
        // Pending classes are stack entries too: an extends expression can
        // contain another class or function without losing the outer body.
        delimiters[depth++] =
            static_cast<std::size_t>(statement_start ? ScriptDelimiter::kPendingClassDeclaration
                                                     : ScriptDelimiter::kPendingClassExpression);
      }
      const bool starts_statement = statement_start;
      label_pending = !property_name && starts_statement;
      if (!property_name && word == "function") {
        function_paren = statement_start ? ScriptDelimiter::kFunctionDeclaration
                                         : ScriptDelimiter::kFunctionExpression;
      }
      control_paren = !property_name && (word == "if" || word == "while" || word == "for" ||
                                         word == "with" || word == "switch" || word == "catch");
      operand_expected = !property_name && (control_paren || word == "return" || word == "throw" ||
                                            word == "typeof" || word == "case" || word == "void" ||
                                            word == "delete" || word == "in" || word == "of" ||
                                            word == "yield" || word == "await" || word == "new" ||
                                            word == "instanceof" || word == "else" || word == "do");
      statement_start =
          !property_name && (word == "else" || word == "do" || word == "try" || word == "finally" ||
                             word == "catch" || (word == "async" && starts_statement));
      property_name = false;
      function_body = ScriptDelimiter::kGroup;
      continue;
    }
    if (current >= '0' && current <= '9') {
      while (index + 1U < text.size()) {
        const char ch = text[index + 1U];
        if (!IsIdentCont(static_cast<unsigned char>(ch)) && ch != '.' &&
            !((ch == '+' || ch == '-') && (text[index] == 'e' || text[index] == 'E'))) {
          break;
        }
        ++index;
      }
      operand_expected = false;
      statement_start = false;
    } else if (current == '(') {
      const auto kind = function_paren != ScriptDelimiter::kGroup
                            ? function_paren
                            : (control_paren ? ScriptDelimiter::kControl : ScriptDelimiter::kGroup);
      delimiters[depth++] = static_cast<std::size_t>(kind);
      function_paren = ScriptDelimiter::kGroup;
      operand_expected = true;
      statement_start = false;
    } else if (current == '{' || current == '[') {
      auto class_body = ScriptDelimiter::kGroup;
      if (current == '{' && depth > 0) {
        const auto pending = static_cast<ScriptDelimiter>(delimiters[depth - 1U]);
        if (pending == ScriptDelimiter::kPendingClassExpression ||
            pending == ScriptDelimiter::kPendingClassDeclaration) {
          --depth;
          class_body = pending == ScriptDelimiter::kPendingClassDeclaration
                           ? ScriptDelimiter::kStatementBody
                           : ScriptDelimiter::kExpressionBody;
        }
      }
      const auto kind = current == '['                             ? ScriptDelimiter::kBracket
                        : class_body != ScriptDelimiter::kGroup    ? class_body
                        : function_body != ScriptDelimiter::kGroup ? function_body
                        : statement_start || !operand_expected     ? ScriptDelimiter::kStatementBody
                                                                   : ScriptDelimiter::kObject;
      delimiters[depth++] = static_cast<std::size_t>(kind);
      operand_expected = true;
      statement_start =
          kind == ScriptDelimiter::kStatementBody || kind == ScriptDelimiter::kExpressionBody;
    } else if (current == ')' || current == '}' || current == ']') {
      const auto kind =
          depth == 0 ? ScriptDelimiter::kGroup : static_cast<ScriptDelimiter>(delimiters[--depth]);
      operand_expected =
          kind == ScriptDelimiter::kControl || kind == ScriptDelimiter::kStatementBody;
      statement_start = operand_expected;
      function_body =
          kind == ScriptDelimiter::kFunctionDeclaration  ? ScriptDelimiter::kStatementBody
          : kind == ScriptDelimiter::kFunctionExpression ? ScriptDelimiter::kExpressionBody
                                                         : ScriptDelimiter::kGroup;
      control_paren = false;
      property_name = false;
      continue;
    } else if (current == '=' && next == '>') {
      ++index;
      function_body = ScriptDelimiter::kExpressionBody;
      operand_expected = true;
      statement_start = false;
      continue;
    } else if ((current == '+' || current == '-') && next == current) {
      // Prefix ++/-- still needs an operand; postfix ++/-- has one.
      ++index;
      statement_start = false;
    } else {
      operand_expected = current != '.';
      statement_start = current == ';' || (current == ':' && label_pending);
    }
    label_pending = false;
    property_name = current == '.';
    control_paren = false;
    function_body = ScriptDelimiter::kGroup;
  }
}

std::size_t MatchFunctionBrace(const std::span<const char> text,
                               const std::size_t length,
                               const std::size_t index) noexcept {
  constexpr std::string_view kWord = "function";
  constexpr std::size_t kLen = kWord.size();
  if (index + kLen > length ||
      (index > 0 && IsAsciiWord(static_cast<unsigned char>(text[index - 1]))) ||
      !std::ranges::equal(text.subspan(index, kLen), kWord) ||
      (index + kLen < length && IsAsciiWord(static_cast<unsigned char>(text[index + kLen])))) {
    return length;
  }
  std::size_t cursor = index + kLen;
  const std::size_t limit = std::min(length, index + kLen + 1024U + 1U);
  while (cursor < limit && text[cursor] != '{' && text[cursor] != '}') {
    ++cursor;
  }
  if (cursor <= index + kLen + 1024U && cursor < length && text[cursor] == '{') {
    return cursor;
  }
  return length;
}

std::size_t MatchParenArrowBrace(const std::span<const char> text,
                                 const std::size_t length,
                                 const std::size_t index) noexcept {
  if (index >= length || text[index] != '(') {
    return length;
  }
  std::size_t cursor = index + 1U;
  const std::size_t limit = std::min(length, index + 1U + 1024U);
  while (cursor < limit && text[cursor] != '(' && text[cursor] != ')' && text[cursor] != '{' &&
         text[cursor] != '}') {
    ++cursor;
  }
  if (cursor >= length || text[cursor] != ')') {
    return length;
  }
  ++cursor;
  while (cursor < length && IsAsciiSpace(static_cast<unsigned char>(text[cursor]))) {
    ++cursor;
  }
  if (cursor + 1U >= length || text[cursor] != '=' || text[cursor + 1U] != '>') {
    return length;
  }
  cursor += 2U;
  while (cursor < length && IsAsciiSpace(static_cast<unsigned char>(text[cursor]))) {
    ++cursor;
  }
  return cursor < length && text[cursor] == '{' ? cursor : length;
}

std::size_t MatchIdentArrowBrace(const std::span<const char> text,
                                 const std::size_t length,
                                 const std::size_t index) noexcept {
  if (index >= length || !IsIdentStart(static_cast<unsigned char>(text[index])) ||
      (index > 0 && IsIdentCont(static_cast<unsigned char>(text[index - 1])))) {
    return length;
  }
  std::size_t cursor = index + 1U;
  while (cursor < length && IsIdentCont(static_cast<unsigned char>(text[cursor]))) {
    ++cursor;
  }
  while (cursor < length && IsAsciiSpace(static_cast<unsigned char>(text[cursor]))) {
    ++cursor;
  }
  if (cursor + 1U >= length || text[cursor] != '=' || text[cursor + 1U] != '>') {
    return length;
  }
  cursor += 2U;
  while (cursor < length && IsAsciiSpace(static_cast<unsigned char>(text[cursor]))) {
    ++cursor;
  }
  return cursor < length && text[cursor] == '{' ? cursor : length;
}

std::size_t MatchSignatureBrace(const std::span<const char> text,
                                const std::size_t length,
                                const std::size_t index) noexcept {
  const std::size_t function_brace = MatchFunctionBrace(text, length, index);
  if (function_brace < length) {
    return function_brace;
  }
  const std::size_t paren_brace = MatchParenArrowBrace(text, length, index);
  if (paren_brace < length) {
    return paren_brace;
  }
  return MatchIdentArrowBrace(text, length, index);
}

struct RegionScan final {
  std::span<const char> text;
  std::span<const std::uint16_t> owner;
  std::uint16_t id = 0;
  std::size_t begin = 0;
  std::size_t end = 0;

  [[nodiscard]] char At(const std::size_t index) const noexcept {
    if (index >= end || owner[index] != id) {
      return ' ';
    }
    return text[index];
  }

  [[nodiscard]] bool WordBefore(const std::size_t index) const noexcept {
    return index > begin && IsAsciiWord(static_cast<unsigned char>(At(index - 1U)));
  }

  [[nodiscard]] bool WordAfter(const std::size_t index) const noexcept {
    return index < end && IsAsciiWord(static_cast<unsigned char>(At(index)));
  }
};

bool EqualsAt(const RegionScan& scan,
              const std::size_t index,
              const std::string_view word,
              const bool ignore_case) noexcept {
  const std::size_t length = word.size();
  if (index + length > scan.end) {
    return false;
  }
  for (std::size_t offset = 0; offset < length; ++offset) {
    const char current = scan.At(index + offset);
    const char expected =
        ignore_case ? AsciiLower(static_cast<unsigned char>(word[offset])) : word[offset];
    const char actual = ignore_case ? AsciiLower(static_cast<unsigned char>(current)) : current;
    if (actual != expected) {
      return false;
    }
  }
  return true;
}

bool ContainsBoundedWord(const RegionScan& scan,
                         const std::string_view word,
                         const bool ignore_case) noexcept {
  const std::size_t length = word.size();
  if (length == 0 || scan.end - scan.begin < length) {
    return false;
  }
  for (std::size_t index = scan.begin; index + length <= scan.end; ++index) {
    if (!scan.WordBefore(index) && EqualsAt(scan, index, word, ignore_case) &&
        !scan.WordAfter(index + length)) {
      return true;
    }
  }
  return false;
}

bool ContainsLoop(const RegionScan& scan) noexcept {
  constexpr char kWhile[] = "while";
  constexpr char kFor[] = "for";
  constexpr std::size_t kWhileLen = sizeof(kWhile) - 1U;
  constexpr std::size_t kForLen = sizeof(kFor) - 1U;
  for (std::size_t index = scan.begin; index < scan.end; ++index) {
    const std::size_t length = EqualsAt(scan, index, kWhile, false) ? kWhileLen
                               : EqualsAt(scan, index, kFor, false) ? kForLen
                                                                    : 0U;
    if (length == 0 || scan.WordBefore(index) || scan.WordAfter(index + length)) {
      continue;
    }
    std::size_t cursor = index + length;
    while (cursor < scan.end && IsAsciiSpace(static_cast<unsigned char>(scan.At(cursor)))) {
      ++cursor;
    }
    if (cursor < scan.end && scan.At(cursor) == '(') {
      return true;
    }
  }
  return false;
}

bool ContainsIndexedCall(const RegionScan& scan) noexcept {
  for (std::size_t index = scan.begin; index < scan.end; ++index) {
    if (scan.WordBefore(index) || !IsIdentStart(static_cast<unsigned char>(scan.At(index)))) {
      continue;
    }
    std::size_t cursor = index + 1U;
    while (cursor < scan.end && IsIdentCont(static_cast<unsigned char>(scan.At(cursor)))) {
      ++cursor;
    }
    while (cursor < scan.end && IsAsciiSpace(static_cast<unsigned char>(scan.At(cursor)))) {
      ++cursor;
    }
    if (cursor >= scan.end || scan.At(cursor) != '[') {
      continue;
    }
    ++cursor;
    bool any = false;
    bool bad = false;
    while (cursor < scan.end && scan.At(cursor) != ']') {
      any = true;
      if (scan.At(cursor) == '[') {
        ++cursor;
        while (cursor < scan.end && scan.At(cursor) != ']' && scan.At(cursor) != '[') {
          ++cursor;
        }
        if (cursor >= scan.end || scan.At(cursor) != ']') {
          bad = true;
          break;
        }
      }
      ++cursor;
    }
    if (bad || !any || cursor >= scan.end || scan.At(cursor) != ']') {
      continue;
    }
    ++cursor;
    while (cursor < scan.end && IsAsciiSpace(static_cast<unsigned char>(scan.At(cursor)))) {
      ++cursor;
    }
    if (cursor < scan.end && scan.At(cursor) == '(') {
      return true;
    }
  }
  return false;
}

bool ContainsSwitch(const RegionScan& scan) noexcept {
  constexpr char kSwitch[] = "switch";
  constexpr std::size_t kLen = sizeof(kSwitch) - 1U;
  for (std::size_t index = scan.begin; index + kLen <= scan.end; ++index) {
    if (scan.WordBefore(index) || !EqualsAt(scan, index, kSwitch, false) ||
        scan.WordAfter(index + kLen)) {
      continue;
    }
    std::size_t cursor = index + kLen;
    while (cursor < scan.end && IsAsciiSpace(static_cast<unsigned char>(scan.At(cursor)))) {
      ++cursor;
    }
    if (cursor < scan.end && scan.At(cursor) == '(') {
      return true;
    }
  }
  return false;
}

bool ContainsIpUpdate(const RegionScan& scan) noexcept {
  constexpr std::array<std::string_view, 5> kWords = {"instructionPointer", "offset", "cursor",
                                                      "pc", "ip"};
  for (std::size_t index = scan.begin; index < scan.end; ++index) {
    if (scan.WordBefore(index)) {
      continue;
    }
    std::size_t matched = 0;
    for (std::size_t word = 0; word < 5U; ++word) {
      if (EqualsAt(scan, index, kWords[word], false) &&
          !scan.WordAfter(index + kWords[word].size())) {
        matched = kWords[word].size();
        break;
      }
    }
    if (matched == 0) {
      continue;
    }
    std::size_t cursor = index + matched;
    while (cursor < scan.end && IsAsciiSpace(static_cast<unsigned char>(scan.At(cursor)))) {
      ++cursor;
    }
    if (cursor + 1U < scan.end && ((scan.At(cursor) == '+' && scan.At(cursor + 1U) == '+') ||
                                   (scan.At(cursor) == '-' && scan.At(cursor + 1U) == '-'))) {
      return true;
    }
    if (cursor < scan.end && (scan.At(cursor) == '+' || scan.At(cursor) == '-')) {
      ++cursor;
    }
    if (cursor < scan.end && scan.At(cursor) == '=') {
      return true;
    }
  }
  return false;
}

bool ContainsNamedBracket(const RegionScan& scan,
                          const std::span<const std::string_view> words) noexcept {
  for (std::size_t index = scan.begin; index < scan.end; ++index) {
    if (scan.WordBefore(index)) {
      continue;
    }
    for (std::size_t word = 0; word < words.size(); ++word) {
      if (!EqualsAt(scan, index, words[word], true) || scan.WordAfter(index + words[word].size())) {
        continue;
      }
      std::size_t cursor = index + words[word].size();
      while (cursor < scan.end && IsAsciiSpace(static_cast<unsigned char>(scan.At(cursor)))) {
        ++cursor;
      }
      if (cursor >= scan.end || scan.At(cursor) != '[') {
        continue;
      }
      ++cursor;
      const std::size_t content = cursor;
      while (cursor < scan.end && scan.At(cursor) != ']') {
        ++cursor;
      }
      if (cursor > content && cursor < scan.end && scan.At(cursor) == ']') {
        return true;
      }
    }
  }
  return false;
}

bool ContainsBytecodeRead(const RegionScan& scan) noexcept {
  constexpr std::array<std::string_view, 6> kWords = {"instructions", "bytecode", "opcodes",
                                                      "program",      "bytes",    "code"};
  if (ContainsNamedBracket(scan, kWords) || ContainsBoundedWord(scan, "Uint8Array", false) ||
      ContainsBoundedWord(scan, "DataView", false)) {
    return true;
  }
  return false;
}

bool ContainsDotMutation(const RegionScan& scan) noexcept {
  constexpr std::array<std::string_view, 4> kNames = {".unshift", ".shift", ".push", ".pop"};
  for (std::size_t index = scan.begin; index < scan.end; ++index) {
    for (std::size_t name = 0; name < 4U; ++name) {
      if (!EqualsAt(scan, index, kNames[name], false)) {
        continue;
      }
      std::size_t cursor = index + kNames[name].size();
      while (cursor < scan.end && IsAsciiSpace(static_cast<unsigned char>(scan.At(cursor)))) {
        ++cursor;
      }
      if (cursor < scan.end && scan.At(cursor) == '(') {
        return true;
      }
    }
  }
  return false;
}

bool ContainsStateWord(const RegionScan& scan) noexcept {
  constexpr std::array<std::string_view, 5> kWords = {"accumulator", "registers", "register",
                                                      "memory", "stack"};
  for (std::size_t index = scan.begin; index < scan.end; ++index) {
    if (scan.WordBefore(index)) {
      continue;
    }
    std::size_t matched = 0;
    for (std::size_t word = 0; word < 5U; ++word) {
      if (EqualsAt(scan, index, kWords[word], true) &&
          !scan.WordAfter(index + kWords[word].size())) {
        matched = kWords[word].size();
        break;
      }
    }
    if (matched == 0) {
      continue;
    }
    std::size_t cursor = index + matched;
    while (cursor < scan.end && IsAsciiSpace(static_cast<unsigned char>(scan.At(cursor)))) {
      ++cursor;
    }
    if (cursor < scan.end && scan.At(cursor) == '[') {
      return true;
    }
    if (cursor < scan.end &&
        (scan.At(cursor) == '+' || scan.At(cursor) == '-' || scan.At(cursor) == '^' ||
         scan.At(cursor) == '|' || scan.At(cursor) == '&')) {
      ++cursor;
    }
    if (cursor < scan.end && scan.At(cursor) == '=') {
      return true;
    }
  }
  return false;
}

bool ContainsCaseLabel(const RegionScan& scan) noexcept {
  constexpr char kCase[] = "case";
  constexpr std::size_t kLen = sizeof(kCase) - 1U;
  for (std::size_t index = scan.begin; index + kLen <= scan.end; ++index) {
    if (scan.WordBefore(index) || !EqualsAt(scan, index, kCase, true) ||
        scan.WordAfter(index + kLen)) {
      continue;
    }
    std::size_t cursor = index + kLen;
    if (cursor >= scan.end || !IsAsciiSpace(static_cast<unsigned char>(scan.At(cursor)))) {
      continue;
    }
    while (cursor < scan.end && IsAsciiSpace(static_cast<unsigned char>(scan.At(cursor)))) {
      ++cursor;
    }
    if (cursor + 1U < scan.end && scan.At(cursor) == '0' &&
        (scan.At(cursor + 1U) == 'x' || scan.At(cursor + 1U) == 'X')) {
      std::size_t hex = cursor + 2U;
      const auto hex_digit = [](const char character) noexcept {
        const auto value = static_cast<unsigned char>(character);
        return (value >= '0' && value <= '9') || (value >= 'a' && value <= 'f') ||
               (value >= 'A' && value <= 'F');
      };
      if (hex < scan.end && hex_digit(scan.At(hex))) {
        while (hex < scan.end && hex_digit(scan.At(hex))) {
          ++hex;
        }
        cursor = hex;
      }
    } else {
      const auto digit = [](const char character) noexcept {
        const auto value = static_cast<unsigned char>(character);
        return value >= '0' && value <= '9';
      };
      if (cursor < scan.end && digit(scan.At(cursor))) {
        while (cursor < scan.end && digit(scan.At(cursor))) {
          ++cursor;
        }
      }
    }
    while (cursor < scan.end && IsAsciiSpace(static_cast<unsigned char>(scan.At(cursor)))) {
      ++cursor;
    }
    if (cursor < scan.end && scan.At(cursor) == ':') {
      return true;
    }
  }
  return false;
}

bool ContainsHandler(const RegionScan& scan) noexcept {
  constexpr std::array<std::string_view, 4> kWords = {"handlers", "handler", "opcodes", "opcode"};
  return ContainsCaseLabel(scan) || ContainsNamedBracket(scan, kWords);
}

bool ContainsExit(const RegionScan& scan) noexcept {
  return ContainsBoundedWord(scan, "return", false) || ContainsBoundedWord(scan, "break", false) ||
         ContainsBoundedWord(scan, "throw", false);
}

struct RegionScore final {
  int score = 0;
  int families = 0;
  bool dispatch = false;
};

RegionScore ScoreRegion(const RegionScan& scan) noexcept {
  const bool dispatch = ContainsLoop(scan) && (ContainsSwitch(scan) || ContainsIndexedCall(scan));
  const bool ip = ContainsIpUpdate(scan);
  const bool bytecode = ContainsBytecodeRead(scan);
  const bool state = ContainsDotMutation(scan) || ContainsStateWord(scan);
  const bool handler = ContainsHandler(scan);
  const bool exit = ContainsExit(scan);
  RegionScore scored;
  scored.dispatch = dispatch;
  if (dispatch) {
    scored.score += 20;
    ++scored.families;
  }
  if (ip) {
    scored.score += 20;
    ++scored.families;
  }
  if (bytecode) {
    scored.score += 20;
    ++scored.families;
  }
  if (state) {
    scored.score += 15;
    ++scored.families;
  }
  if (handler) {
    scored.score += 15;
    ++scored.families;
  }
  if (exit) {
    scored.score += 5;
    ++scored.families;
  }
  return scored;
}

[[nodiscard]] RuntimeSourceTier ScannedNone() noexcept {
  RuntimeSourceTier tier;
  tier.scanned = true;
  return tier;
}

[[nodiscard]] RuntimeSourceTier ClassifyRuntimeSource(
    const std::span<const std::uint8_t> source,
    const bool source_truncated = false) noexcept {
  if (source.empty()) {
    return ScannedNone();
  }
  // A caller that already cut the script to the scan window must say so.
  // Otherwise an unclosed brace at the cut erases a complete function inside it.
  // length never exceeds the bytes actually passed in.
  const bool truncated = source_truncated || source.size() > kRuntimeSourceScanBytes;
  const std::size_t length = std::min(source.size(), kRuntimeSourceScanBytes);
  const std::size_t owner_off = AlignUp(length, alignof(std::uint16_t));
  const std::size_t marks_off = owner_off + length * sizeof(std::uint16_t);
  const std::size_t stack_off = AlignUp(marks_off + length, alignof(std::size_t));
  const std::size_t total = stack_off + length * sizeof(std::size_t);
  void* const block = std::malloc(total);
  if (block == nullptr) {
    return {};
  }
  // SAFETY: malloc returned exactly total bytes. All subsequent partitions
  // are bounded subspans; owner/stack offsets are aligned for their value type.
  const auto storage = UNSAFE_BUFFERS(std::span(static_cast<std::byte*>(block), total));
  std::ranges::fill(storage, std::byte{0});
  const auto typed = []<typename T>(const std::span<std::byte> bytes) {
    // SAFETY: callers supply an aligned partition containing whole T objects
    // in this malloc allocation. No unbounded pointer escapes the partition.
    return UNSAFE_BUFFERS(std::span(reinterpret_cast<T*>(bytes.data()), bytes.size() / sizeof(T)));
  };
  const auto text = typed.template operator()<char>(storage.first(length));
  const auto owner = typed.template operator()<std::uint16_t>(
      storage.subspan(owner_off, length * sizeof(std::uint16_t)));
  const auto marks = typed.template operator()<unsigned char>(storage.subspan(marks_off, length));
  const auto brace_stack = typed.template operator()<std::size_t>(
      storage.subspan(stack_off, length * sizeof(std::size_t)));
  std::ranges::copy(std::as_bytes(source.first(length)), std::as_writable_bytes(text).begin());
  MaskScriptSource(text, brace_stack);

  std::size_t opening_count = 0;
  std::size_t cursor = 0;
  bool too_many_functions = false;
  while (cursor < length) {
    const std::size_t brace = [&]() {
      for (std::size_t index = cursor; index < length; ++index) {
        const std::size_t found = MatchSignatureBrace(text, length, index);
        if (found < length) {
          return found;
        }
      }
      return length;
    }();
    if (brace >= length) {
      break;
    }
    if (opening_count == kRuntimeSourceMaxFunctions) {
      too_many_functions = true;
      break;
    }
    marks[brace] = 1U;
    ++opening_count;
    cursor = brace + 1U;
  }
  if (too_many_functions) {
    std::free(block);
    return ScannedNone();
  }

  std::array<RuntimeRegion, kRuntimeSourceMaxFunctions + 1U> regions{};
  regions[0] = {0U, length, 0U};
  std::size_t region_count = 1;
  std::size_t depth = 0;
  std::size_t closed = 0;
  std::size_t earliest_unclosed = length;
  for (std::size_t index = 0; index < length; ++index) {
    if (text[index] == '{') {
      brace_stack[depth++] = index;
    } else if (text[index] == '}' && depth > 0) {
      const std::size_t start = brace_stack[--depth];
      if (marks[start] != 0U) {
        const auto id = static_cast<std::uint16_t>(region_count);
        regions[region_count] = {start + 1U, index, id};
        ++region_count;
        ++closed;
      }
    }
  }
  if (closed != opening_count) {
    if (!truncated) {
      std::free(block);
      return ScannedNone();
    }
    for (std::size_t index = 0; index < depth; ++index) {
      if (marks[brace_stack[index]] != 0U && brace_stack[index] < earliest_unclosed) {
        earliest_unclosed = brace_stack[index];
      }
    }
  }

  // Larger function bodies first so an inner function overwrites its parent.
  for (std::size_t start = 1; start < region_count; ++start) {
    std::size_t largest = start;
    for (std::size_t index = start + 1U; index < region_count; ++index) {
      const std::size_t largest_size = regions[largest].end - regions[largest].start;
      const std::size_t index_size = regions[index].end - regions[index].start;
      if (index_size > largest_size) {
        largest = index;
      }
    }
    const RuntimeRegion swap = regions[start];
    regions[start] = regions[largest];
    regions[largest] = swap;
  }
  for (std::size_t index = 1; index < region_count; ++index) {
    const RuntimeRegion& region = regions[index];
    for (std::size_t byte = region.start; byte < region.end; ++byte) {
      owner[byte] = region.id;
    }
  }
  if (earliest_unclosed < length) {
    for (std::size_t byte = earliest_unclosed; byte < length; ++byte) {
      owner[byte] = static_cast<std::uint16_t>(0xFFFFU);
    }
  }

  RuntimeSourceTier best_tier;
  best_tier.scanned = true;
  int best_score = -1;
  int best_families = -1;
  std::size_t best_start = 0;
  for (std::size_t index = 0; index < region_count; ++index) {
    const RegionScan scan{text, owner, regions[index].id, regions[index].start, regions[index].end};
    const RegionScore scored = ScoreRegion(scan);
    if (scored.score > best_score ||
        (scored.score == best_score &&
         (scored.families > best_families ||
          (scored.families == best_families && regions[index].start < best_start)))) {
      best_score = scored.score;
      best_families = scored.families;
      best_start = regions[index].start;
      best_tier.dispatch = scored.dispatch;
      best_tier.candidate = scored.score >= kRuntimeCandidateScore;
      best_tier.likely = scored.dispatch && scored.score >= kRuntimeLikelyScore &&
                         scored.families >= kRuntimeLikelyFamilies;
    }
  }
  std::free(block);
  return best_tier;
}

void SetPayload(NativeProbeEvent& event,
                const std::string_view first,
                const std::string_view second = {},
                const std::string_view third = {},
                const std::string_view fourth = {},
                const std::string_view fifth = {}) noexcept {
  std::size_t written = 0;
  const auto append = [&event, &written](const std::string_view value) {
    const std::size_t available = event.inline_payload.size() - written;
    const std::size_t size = std::min(value.size(), available);
    std::transform(value.begin(), value.begin() + static_cast<std::ptrdiff_t>(size),
                   event.inline_payload.begin() + static_cast<std::ptrdiff_t>(written),
                   [](const char character) {
                     return static_cast<std::byte>(static_cast<unsigned char>(character));
                   });
    written += size;
    return size == value.size();
  };

  const bool complete =
      append(first) && append(second) && append(third) && append(fourth) && append(fifth);
  event.header.payload_size = static_cast<std::uint32_t>(written);
  if (!complete) {
    event.header.flags |= static_cast<std::uint16_t>(NativeProbeFlag::kPayloadTruncated);
  }
}

}  // namespace

namespace {
constinit thread_local NativeFetchOwner g_fetch_owner;

// Zero-initialized storage: no constructor runs and no page is touched until a
// start is kept.
constinit NativeServiceWorkerStarts g_service_worker_starts;

// The same for what a full ring refused.
constinit NativeHeldRecords g_held_records;
}  // namespace

NativeFetchOwnerScope::NativeFetchOwnerScope(const NativeFetchOwner& owner) noexcept
    : active_(owner.kind != NativeLoaderKind::kNotRecorded) {
  if (active_) {
    previous_ = g_fetch_owner;
    g_fetch_owner = owner;
  }
}

NativeFetchOwnerScope::~NativeFetchOwnerScope() {
  if (active_) {
    g_fetch_owner = previous_;
  }
}

NativeFetchOwner NativeFetchOwnerScope::Current() noexcept {
  return g_fetch_owner;
}

namespace {
// Constant-initialized and trivially destructible, like g_fetch_owner: Blink
// compiles scripts on worker threads that can be torn down while a compile
// is still reporting.
constinit thread_local NativeCompiledScriptOriginInfo g_compiled_script_origin;
}  // namespace

NativeCompiledScriptScope::NativeCompiledScriptScope(const NativeCompiledScriptOrigin origin,
                                                     const std::uint64_t fetch_request_id) noexcept
    : active_(origin != NativeCompiledScriptOrigin::kUnknown) {
  if (active_) {
    previous_ = g_compiled_script_origin;
    g_compiled_script_origin = {};
    g_compiled_script_origin.origin = origin;
    g_compiled_script_origin.fetch_request_id =
        origin == NativeCompiledScriptOrigin::kFetched ? fetch_request_id : 0;
  }
}

NativeCompiledScriptScope::NativeCompiledScriptScope(const std::string_view handler_attribute,
                                                     const std::uint32_t handler_flags) noexcept
    : active_(true) {
  previous_ = g_compiled_script_origin;
  g_compiled_script_origin = {};
  g_compiled_script_origin.origin = NativeCompiledScriptOrigin::kHandlerAttribute;
  const NativeCompiledScriptHandlerName name = NativeHandlerAttributeName(handler_attribute);
  g_compiled_script_origin.handler_attribute = name.bytes;
  g_compiled_script_origin.handler_flags =
      (handler_flags & kNativeCompiledScriptHandlerFlags) |
      (name.truncated ? kNativeCompiledScriptFlagHandlerNameTruncated : 0U);
}

NativeCompiledScriptScope::~NativeCompiledScriptScope() {
  if (active_) {
    g_compiled_script_origin = previous_;
  }
}

NativeCompiledScriptOriginInfo NativeCompiledScriptScope::Current() noexcept {
  return g_compiled_script_origin;
}

namespace {
// Set while a Shields scope is held; constant-initialized like the above.
constinit thread_local NativeShieldsScope::RunningMicrotasks g_shields_scope = nullptr;
}  // namespace

NativeShieldsScope::NativeShieldsScope(const RunningMicrotasks running_microtasks) noexcept
    : active_(running_microtasks != nullptr && NativeProbeSink::Get().IsArtifactCaptureEnabled()) {
  if (active_) {
    previous_ = g_shields_scope;
    g_shields_scope = running_microtasks;
  }
}

NativeShieldsScope::~NativeShieldsScope() {
  if (active_) {
    g_shields_scope = previous_;
  }
}

bool NativeShieldsScope::Injected(const NativeCompiledScript& script) noexcept {
  const RunningMicrotasks running_microtasks = g_shields_scope;
  if (running_microtasks == nullptr || script.kind == NativeCompiledScriptKind::kWasmModule ||
      script.world_id == kNativeCompiledScriptUnknownWorld) {
    return false;
  }
  // World 0 is the page's own.
  return (script.world_id != 0 || script.origin == NativeCompiledScriptOrigin::kInline) &&
         !running_microtasks();
}

// Constant-initialized, so no constructor runs before a hook can reach it,
// and trivially destructible, so hooks still running during process exit
// find it intact.
constexpr NativeProbeSink::NativeProbeSink() noexcept = default;
constinit NativeProbeSink NativeProbeSink::instance_;
static_assert(std::is_trivially_destructible_v<NativeProbeSink>);

void NativeProbeSink::SetEmitters(const NativeRendererProbeEmitter emitter,
                                  const NativeGeneratedArtifactEmitter artifact_emitter,
                                  const std::uint64_t session_id,
                                  const std::uint64_t category_mask,
                                  const std::uint64_t expires_at_monotonic_ns,
                                  const bool capture_canvas_images,
                                  const NativeProbeFrameIdProvider frame_id_provider,
                                  const NativeNetworkScope network_scope) noexcept {
  // Flush dispatch losses and held records into the configuration that
  // observed them before the emitter and generation change. A replacement
  // session must opt in again.
  CloseNativeWasmSkips();
  PublishVmDispatchBudgetGap();
  PublishNativeJsInvocationGaps(config_generation_.load(std::memory_order_acquire));
  PublishNativeWasmOverflow(native_wasm_overflow_, native_wasm_skips_,
                            NativeProbeType::kWasmDispatchOverflow);
  PublishNativeWasmOverflow(native_wasm_indirect_overflow_, native_wasm_indirect_skips_,
                            NativeProbeType::kWasmIndirectOverflow);
  PublishHeldRecords(config_generation_.load(std::memory_order_acquire));
  DisableOwnedRegisterSampling();
  DisablePageGuestSampling();
  // SetEmitters is serialized by NativeProbeTransport's bound sequence. Stop
  // new readers before marking the independently atomic configuration fields
  // unstable. The completed even generation release-publishes the relaxed
  // policy fields and emitter together. Active readers acquire an even
  // generation, snapshot those fields, and accept only an unchanged final
  // generation.
  emitter_.store(nullptr, std::memory_order_release);
  artifact_emitter_.store(nullptr, std::memory_order_release);
  runtime_buffer_gate_.store(0, std::memory_order_relaxed);
  // A request belongs to one configuration. The next session must not
  // inherit an interrupt aimed at the one being replaced.
  wasm_execution_interrupt_generation_.store(0, std::memory_order_release);
  // Claims rely on generation ordering. Fail closed instead of ever reusing a
  // generation if the serialized control sequence exhausts the counter.
  if (config_generation_.load(std::memory_order_relaxed) >=
      std::numeric_limits<std::uint64_t>::max() - 1) {
    config_generation_.store(std::numeric_limits<std::uint64_t>::max(), std::memory_order_release);
    return;
  }
  config_generation_.fetch_add(1, std::memory_order_seq_cst);
  // What this thread remembered about runtime buffers belongs to the ending
  // configuration. Another thread's is emptied at its next use of the new one,
  // or freed when it exits. Never allocates.
  if (SinkThreadState* const state = FindSinkThreadState()) {
    state->runtime.reset();
  }
  // An execution may have opened them again before the generation turned odd.
  CloseNativeWasmSkips();
  // A dispatch loss the ending queue did not take, because the browser closed it
  // first, is not one of the next configuration.
  dispatch_loss_reported_.store(dispatch_loss_dropped_.load(std::memory_order_relaxed),
                                std::memory_order_relaxed);
  // If a reader sees any replacement policy field, its acquire fence also
  // observes the preceding odd generation and rejects the mixed snapshot.
  std::atomic_thread_fence(std::memory_order_release);
  native_guest_adapter_.store(nullptr, std::memory_order_release);
  native_guest_capture_.store(nullptr, std::memory_order_release);
  native_guest_host_.store(nullptr, std::memory_order_release);
  // Disarm JavaScript dispatch until the replacement configuration opts in.
  native_js_generation_.store(0, std::memory_order_release);
  native_invocation_generation_.store(0, std::memory_order_release);
  native_invocation_digest_generation_.store(0, std::memory_order_release);
  if (const auto reset = native_guest_reset_.load(std::memory_order_acquire))
    reset();
  const bool active = emitter && artifact_emitter;
  session_id_.store(active ? session_id : 0, std::memory_order_relaxed);
  category_mask_.store(active ? category_mask : 0, std::memory_order_relaxed);
  expires_at_monotonic_ns_.store(active ? expires_at_monotonic_ns : 0, std::memory_order_relaxed);
  capture_canvas_images_.store(active && capture_canvas_images, std::memory_order_relaxed);
  frame_id_provider_.store(active ? frame_id_provider : nullptr, std::memory_order_relaxed);
  capture_request_content_.store(active && network_scope.capture_request_content,
                                 std::memory_order_relaxed);
  capture_browser_internal_.store(active && network_scope.capture_browser_internal,
                                  std::memory_order_relaxed);
  complete_recording_.store(
      active && network_scope.complete_recording && network_scope.capture_request_content,
      std::memory_order_relaxed);
  exclusion_counter_.store(active ? network_scope.exclusion_counter : nullptr,
                           std::memory_order_relaxed);
  target_emitter_.store(active ? network_scope.target_emitter : nullptr, std::memory_order_relaxed);
  answer_emitter_.store(active ? network_scope.answer_emitter : nullptr, std::memory_order_relaxed);
  emitter_.store(emitter, std::memory_order_relaxed);
  artifact_emitter_.store(artifact_emitter, std::memory_order_relaxed);
  // A replacement configuration starts both Wasm sample indexes at 0 and
  // opens its first sample window. The pending policy is the one
  // SetNativeWasmSampleBudgetPolicy last accepted.
  native_wasm_budget_policy_ = native_wasm_budget_policy_pending_;
  native_wasm_every_record_.store(native_wasm_budget_policy_.every_record,
                                  std::memory_order_relaxed);
  native_wasm_next_sample_.store(0, std::memory_order_relaxed);
  native_wasm_indirect_next_sample_.store(0, std::memory_order_relaxed);
  native_wasm_window_started_ns_.store(MonotonicTimeNs(), std::memory_order_relaxed);
  const auto wasm_budget_epoch = native_wasm_budget_epoch_.load(std::memory_order_relaxed);
  if ((wasm_budget_epoch & 1U) == 0 &&
      wasm_budget_epoch <= std::numeric_limits<std::uint64_t>::max() - 2) {
    native_wasm_budget_epoch_.store(wasm_budget_epoch + 2, std::memory_order_relaxed);
  }
  // A filter in front of the runtime buffer callback, which still checks the
  // whole configuration. It opens before the release below, so a thread that
  // acquires the new generation also sees it open: no construction after the
  // session's first recorded event is skipped. Until that release the
  // generation is odd and the callback rejects.
  runtime_buffer_gate_.store(
      active && (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kVm)) != 0 ? 1 : 0,
      std::memory_order_relaxed);
  // Steps are observed again before the generation that admits them is even.
  constexpr auto wasm_categories = NativeProbeCategoryMask(NativeProbeCategory::kVm) |
                                   NativeProbeCategoryMask(NativeProbeCategory::kArtifact);
  const bool samples_wasm = active && (category_mask & wasm_categories) == wasm_categories;
  SetNativeWasmObserved(samples_wasm);
  const auto now = MonotonicTimeNs();
  const auto remaining = expires_at_monotonic_ns > now ? expires_at_monotonic_ns - now : 0;
  const auto sampling_end = native_wasm_sampling_end_.load(std::memory_order_acquire);
  // Every session can hold something: a VM one its counts, one with content
  // capture its cookie reads, and any one a record that a full ring refused.
  const bool counts_last = active && sampling_end && remaining != 0;
  const auto lead = counts_last ? std::min(kNativeWasmFinalCountLeadNs, remaining / 2) : 0;
  const auto wasm_lead = native_wasm_budget_policy_.every_record ? 0 : lead;
  native_wasm_sampling_ends_ns_.store(active ? expires_at_monotonic_ns - wasm_lead : 0,
                                      std::memory_order_relaxed);
  dispatch_sampling_ends_ns_.store(active ? expires_at_monotonic_ns - lead : 0,
                                   std::memory_order_relaxed);
  const auto generation = config_generation_.fetch_add(1, std::memory_order_release) + 1;
  if (counts_last)
    sampling_end(generation, remaining - lead + std::min(kNativeWasmFinalCountSettleNs, lead / 2));
}

bool NativeProbeSink::CanAdmitEvent(const NativeProbeEvent& event,
                                    const std::uint64_t config_generation) const noexcept {
  if ((config_generation & 1U) != 0 ||
      config_generation_.load(std::memory_order_acquire) != config_generation) {
    return false;
  }
  const std::uint64_t session_id = session_id_.load(std::memory_order_relaxed);
  const std::uint64_t category_mask = category_mask_.load(std::memory_order_relaxed);
  const std::uint64_t expires_at = expires_at_monotonic_ns_.load(std::memory_order_relaxed);
  const NativeRendererProbeEmitter emitter = emitter_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  return config_generation_.load(std::memory_order_acquire) == config_generation && emitter &&
         session_id != 0 && event.header.session_id == session_id &&
         (category_mask & NativeProbeCategoryMask(event.header.category)) != 0 &&
         MonotonicTimeNs() < expires_at;
}

bool NativeProbeSink::IsCanvasImageCaptureEnabledSlow() const noexcept {
  // The opt-in is read inside the same stable generation as the policy it
  // belongs to, never paired with a replacement configuration's.
  const std::uint64_t generation = config_generation_.load(std::memory_order_acquire);
  if ((generation & 1U) != 0) {
    return false;
  }
  const bool capture_canvas_images = capture_canvas_images_.load(std::memory_order_relaxed);
  const std::uint64_t category_mask = category_mask_.load(std::memory_order_relaxed);
  const std::uint64_t expires_at = expires_at_monotonic_ns_.load(std::memory_order_relaxed);
  const NativeGeneratedArtifactEmitter artifact_emitter =
      artifact_emitter_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  return config_generation_.load(std::memory_order_acquire) == generation &&
         capture_canvas_images && artifact_emitter &&
         (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kArtifact)) != 0 &&
         MonotonicTimeNs() < expires_at;
}

bool NativeProbeSink::IsArtifactCaptureEnabledSlow() const noexcept {
  const std::uint64_t generation = config_generation_.load(std::memory_order_acquire);
  if ((generation & 1U) != 0) {
    return false;
  }
  const std::uint64_t category_mask = category_mask_.load(std::memory_order_relaxed);
  const std::uint64_t expires_at = expires_at_monotonic_ns_.load(std::memory_order_relaxed);
  const NativeGeneratedArtifactEmitter artifact_emitter =
      artifact_emitter_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  return config_generation_.load(std::memory_order_acquire) == generation && artifact_emitter &&
         (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kArtifact)) != 0 &&
         MonotonicTimeNs() < expires_at;
}

bool NativeProbeSink::IsVmCaptureEnabledSlow() const noexcept {
  const std::uint64_t generation = config_generation_.load(std::memory_order_acquire);
  if ((generation & 1U) != 0) {
    return false;
  }
  const std::uint64_t category_mask = category_mask_.load(std::memory_order_relaxed);
  const std::uint64_t expires_at = expires_at_monotonic_ns_.load(std::memory_order_relaxed);
  const NativeGeneratedArtifactEmitter artifact_emitter =
      artifact_emitter_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  return config_generation_.load(std::memory_order_acquire) == generation && artifact_emitter &&
         (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kVm)) != 0 &&
         MonotonicTimeNs() < expires_at;
}

bool NativeProbeSink::RuntimeScriptSourceNeeded(const std::uint64_t execution_context_id,
                                                const std::uint64_t script_id) const noexcept {
  // A cache of another generation, or none, holds no script of this one.
  const RuntimeThreadState* const state = FindRuntimeThreadState();
  if (!state || state->scripts.generation != config_generation_.load(std::memory_order_acquire)) {
    return true;
  }
  return !state->scripts.keys.contains({execution_context_id, script_id});
}

std::uint64_t NativeProbeSink::RuntimeCaptureGenerationSlow() const noexcept {
  const auto generation = config_generation_.load(std::memory_order_acquire);
  return IsVmCaptureEnabled() && config_generation_.load(std::memory_order_acquire) == generation
             ? generation
             : 0;
}

bool NativeProbeSink::RegisterRuntimeScriptObservation(
    const std::uint64_t generation,
    const std::uint64_t execution_context_id,
    const std::uint64_t script_id,
    const NativeRuntimeScriptObservation observation) noexcept {
  if (generation == 0 || generation != RuntimeCaptureGeneration() || execution_context_id == 0 ||
      script_id == 0)
    return false;
  if (observation != NativeRuntimeScriptObservation::kCapturedVmCandidate &&
      observation != NativeRuntimeScriptObservation::kCapturedLikelyVm &&
      observation != NativeRuntimeScriptObservation::kStaticDispatchLoop)
    return false;
  auto* entry =
      ClaimRuntimeObservation(RuntimeObservationsFor(generation), execution_context_id, script_id);
  if (!entry)
    return false;
  if (observation == NativeRuntimeScriptObservation::kStaticDispatchLoop)
    entry->dispatch = true;
  else
    entry->candidate = true;
  entry->examined = true;
  entry->unavailable = false;
  return true;
}

bool NativeProbeSink::RuntimeScriptSourceNoted(const std::uint64_t generation,
                                               const std::uint64_t execution_context_id,
                                               const std::uint64_t script_id) const noexcept {
  if (generation == 0 || execution_context_id == 0 || script_id == 0)
    return false;
  const RuntimeObservationCache* const observations = FindRuntimeObservations(generation);
  const auto* entry = observations
                          ? FindRuntimeObservation(*observations, execution_context_id, script_id)
                          : nullptr;
  return entry && entry->examined;
}

bool NativeProbeSink::RuntimeScriptNoteAccepts(const std::uint64_t generation,
                                               const std::uint64_t execution_context_id,
                                               const std::uint64_t script_id) const noexcept {
  if (generation == 0 || generation != RuntimeCaptureGeneration() || execution_context_id == 0 ||
      script_id == 0) {
    return false;
  }
  const RuntimeObservationCache* const runtime_observations = FindRuntimeObservations(generation);
  if (!runtime_observations) {
    return true;
  }
  const auto* entry =
      FindRuntimeObservation(*runtime_observations, execution_context_id, script_id);
  return entry ? !entry->examined : RuntimeObservationHasCapacity(*runtime_observations);
}

bool NativeProbeSink::RememberRuntimeScriptMiss(const std::uint64_t generation,
                                                const std::uint64_t execution_context_id,
                                                const std::uint64_t script_id) noexcept {
  if (generation == 0 || generation != RuntimeCaptureGeneration() || execution_context_id == 0 ||
      script_id == 0) {
    return false;
  }
  RuntimeObservationCache& runtime_observations = RuntimeObservationsFor(generation);
  if (!RuntimeScriptNoteAccepts(generation, execution_context_id, script_id)) {
    return false;
  }
  auto* entry = ClaimRuntimeObservation(runtime_observations, execution_context_id, script_id);
  if (entry) {
    entry->examined = true;
    entry->unavailable = true;
  }
  return false;
}

bool NativeProbeSink::NoteRuntimeScriptSource(const std::uint64_t generation,
                                              const std::uint64_t execution_context_id,
                                              const std::uint64_t script_id,
                                              const std::span<const std::uint8_t> source,
                                              const bool source_truncated) noexcept {
  if (generation == 0 || generation != RuntimeCaptureGeneration() || execution_context_id == 0 ||
      script_id == 0 || source.empty())
    return false;
  RuntimeObservationCache& runtime_observations = RuntimeObservationsFor(generation);
  const auto* existing =
      FindRuntimeObservation(runtime_observations, execution_context_id, script_id);
  if (existing && existing->examined)
    return existing->candidate || existing->dispatch;
  if (!RuntimeScriptNoteAccepts(generation, execution_context_id, script_id)) {
    return false;
  }
  const RuntimeSourceTier tier = ClassifyRuntimeSource(source, source_truncated);
  if (!tier.scanned) {
    // The scan could not run. Do not convert this script again.
    return RememberRuntimeScriptMiss(generation, execution_context_id, script_id);
  }
  auto* entry = ClaimRuntimeObservation(runtime_observations, execution_context_id, script_id);
  if (!entry) {
    return false;
  }
  entry->examined = true;
  if (tier.likely || tier.candidate)
    entry->candidate = true;
  if (tier.dispatch)
    entry->dispatch = true;
  return entry->candidate || entry->dispatch;
}

bool NativeProbeSink::RuntimeBufferHasSignal(const std::uint64_t generation,
                                             const std::uint64_t execution_context_id,
                                             const std::uint64_t frame_id,
                                             const std::size_t bytes,
                                             const std::uint64_t script_id,
                                             const bool is_eval) noexcept {
  if (generation == 0 || generation != RuntimeCaptureGeneration() || bytes < 32 ||
      execution_context_id == 0 || script_id == 0)
    return false;
  RuntimeObservationCache& runtime_observations = RuntimeObservationsFor(generation);
  const auto* observation =
      FindRuntimeObservation(runtime_observations, execution_context_id, script_id);
  const bool candidate = observation && observation->candidate;
  const bool dispatch = observation && observation->dispatch;
  if (candidate || is_eval || (bytes >= 256 && dispatch))
    return true;
  // Each omission is reported once. The emit can end this configuration, so no
  // reference into the table is held across it.
  bool RuntimeObservationCache::*reported = &RuntimeObservationCache::no_signal_reported;
  std::string_view reason = "runtime_buffer_no_vm_signal";
  if (!observation || !observation->examined || observation->unavailable) {
    const bool limited = !observation && !RuntimeObservationHasCapacity(runtime_observations);
    reported = limited ? &RuntimeObservationCache::classification_limit_reported
                       : &RuntimeObservationCache::classification_unavailable_reported;
    reason = limited ? "runtime_script_classification_limit"
                     : "runtime_script_classification_unavailable";
  }
  if (!(runtime_observations.*reported) &&
      RecordReasonOnce(NativeProbeType::kArtifactCaptureFailed, frame_id, reason, generation) !=
          RecordFate::kLost &&
      generation == RuntimeCaptureGeneration()) {
    RuntimeObservationsFor(generation).*reported = true;
  }
  return false;
}

void NativeProbeSink::RecordRuntimeBufferOmission(const std::uint64_t generation,
                                                  const std::uint64_t frame_id,
                                                  const std::string_view reason) noexcept {
  if (generation != 0 && generation == RuntimeCaptureGeneration()) {
    RecordRuntimeBufferEvent(NativeProbeType::kArtifactCaptureFailed, frame_id, reason, generation);
  }
}

void NativeProbeSink::CaptureRuntimeTypedArray(const std::uint64_t execution_context_id,
                                               const std::uint64_t frame_id,
                                               const std::string_view source_url,
                                               const std::span<const std::uint8_t> content,
                                               const NativeRuntimeScript& script) noexcept {
  ObserveCapturedJavaScriptSwitchProgram(content);
  if (!artifact_emitter_.load(std::memory_order_acquire)) [[likely]] {
    return;
  }
  if (content.size() < kRuntimeTypedArrayMinBytes) {
    return;
  }
  const std::uint64_t generation = config_generation_.load(std::memory_order_acquire);
  if ((generation & 1U) != 0 ||
      (script.capture_generation != 0 && script.capture_generation != generation)) {
    return;
  }
  const std::uint64_t category_mask = category_mask_.load(std::memory_order_relaxed);
  const std::uint64_t expires_at = expires_at_monotonic_ns_.load(std::memory_order_relaxed);
  const NativeGeneratedArtifactEmitter artifact_emitter =
      artifact_emitter_.load(std::memory_order_relaxed);
  const NativeRendererProbeEmitter emitter = emitter_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  if (config_generation_.load(std::memory_order_acquire) != generation || !artifact_emitter ||
      !emitter || (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kVm)) == 0 ||
      MonotonicTimeNs() >= expires_at) {
    return;
  }
  if (script.script_id == 0 ||
      (script.source.empty() &&
       RuntimeScriptSourceNeeded(execution_context_id, script.script_id))) {
    RecordRuntimeBufferEvent(NativeProbeType::kArtifactCaptureFailed, frame_id,
                             "allocating_script_unavailable", generation);
    return;
  }
  // A page can label its script with any text, source and secrets included. A
  // name that is not a plain page URL is never stored; the buffer is named by
  // its script's id, as one with no name is. The browser's own scripts and
  // those of extensions are not page evidence.
  std::string sanitized_url = SanitizeRuntimeSourceUrl(source_url, true);
  if (sanitized_url.empty() && !IsBrowserScriptName(source_url)) {
    sanitized_url = SanitizeRuntimeSourceUrl(RuntimeScriptIdentityLabel(script.script_id), true);
  }
  if (execution_context_id == 0 || sanitized_url.empty()) {
    RecordRuntimeBufferEvent(NativeProbeType::kArtifactCaptureFailed, frame_id,
                             "allocating_script_url_unavailable", generation);
    return;
  }
  // Both the allocation hook and direct captures share the same bounded cache.
  // Repeated sources must not bypass negative caching or the total scan budget.
  if (!script.source.empty()) {
    (void)NoteRuntimeScriptSource(generation, execution_context_id, script.script_id,
                                  script.source);
  }
  if (!RuntimeBufferHasSignal(generation, execution_context_id, frame_id, content.size(),
                              script.script_id, script.is_eval))
    return;
  NativeRuntimeScript scoped_script = script;
  scoped_script.session_id = session_id_.load(std::memory_order_relaxed);
  if (config_generation_.load(std::memory_order_acquire) != generation) {
    return;
  }
  // A script that fills a buffer with what this thread already sent for it is
  // represented by that copy. Hashing the bytes costs less than the copy and
  // the second hash that sending them again would.
  const RuntimeSentSnapshots::Snapshot snapshot{execution_context_id, script.script_id,
                                                content.size(), NativeGuestDigest(content)};
  if (RuntimeSentSnapshotsFor(generation).snapshots.contains(snapshot)) {
    return;
  }
  // The buffer and the allocating script source it carries, of any size, are
  // kept against the renderer's credit.
  const std::uint64_t credit_bytes = content.size() + script.source.size();
  if (!TryChargeArtifactCredit(credit_bytes)) {
    RecordRuntimeBufferOmission(generation, frame_id, "runtime_typed_array_backlog");
    return;
  }
  const std::uint64_t creator_event_id =
      RecordRuntimeBufferEvent(NativeProbeType::kApiCall, frame_id,
                               "runtime_typed_array_task_checkpoint_snapshot", generation);
  // Rejected creator metadata cannot produce an artifact.
  if (creator_event_id == 0 || RuntimeCaptureGeneration() != generation) {
    ReleaseArtifactCredit(credit_bytes);
    return;
  }
  scoped_script.capture_generation = generation;
  artifact_emitter(NativeArtifactKind::kBytecodeBuffer,
                   NativeArtifactCaptureOrigin::kRuntimeTypedArray, creator_event_id,
                   execution_context_id, frame_id, sanitized_url, content, scoped_script,
                   credit_bytes);
  if (RuntimeCaptureGeneration() != generation) {
    return;
  }
  if (RuntimeSentSnapshots& sent = RuntimeSentSnapshotsFor(generation);
      sent.snapshots.size() < kRuntimeRememberedSnapshots) {
    sent.snapshots.insert(snapshot);
  }
  if (!script.source.empty() && RuntimeScriptSourceNeeded(execution_context_id, script.script_id)) {
    RuntimeScriptCache& cache = EnsureRuntimeThreadState().scripts;
    // RuntimeScriptSourceNeeded read every other generation's cache as empty.
    if (const auto current = config_generation_.load(std::memory_order_acquire);
        cache.generation != current) {
      cache = {};
      cache.generation = current;
    }
    if (cache.keys.size() < kRuntimeObservedScripts) {
      cache.keys.insert({execution_context_id, script.script_id});
    }
  }
}

void NativeProbeSink::FillSequenceGap(const NativeProbeHeader& source,
                                      const std::string_view reason,
                                      const std::uint64_t generation) noexcept {
  NativeProbeEvent gap;
  gap.header.category = NativeProbeCategory::kVm;
  gap.header.type = NativeProbeType::kGap;
  gap.header.sequence_number = source.sequence_number;
  gap.header.monotonic_time_ns = source.monotonic_time_ns;
  gap.header.session_id = source.session_id;
  gap.header.process_id = source.process_id;
  gap.header.thread_id = source.thread_id;
  gap.header.frame_id = source.frame_id;
  SetPayload(gap, reason);
  static_cast<void>(EmitStatus(gap, generation));
}

bool NativeProbeSink::CompiledScriptNeedsRecord(const std::uint64_t execution_context_id,
                                                const std::uint32_t script_id) const noexcept {
  const CompiledScriptThreadState* state = CompiledScriptStates().Get();
  if (!state || state->generation != config_generation_.load(std::memory_order_acquire)) {
    return true;
  }
  const CompiledScriptKey key{execution_context_id, script_id};
  return state->recorded[CompiledScriptSlot(key)] != key;
}

// Relaxed: the counter publishes no other memory.
bool NativeProbeSink::TryChargeArtifactCredit(const std::uint64_t bytes) noexcept {
  std::uint64_t used = artifact_credit_used_.load(std::memory_order_relaxed);
  do {
    if (used != 0 && (used > kNativeRendererArtifactCreditBytes ||
                      bytes > kNativeRendererArtifactCreditBytes - used)) {
      return false;
    }
  } while (
      !artifact_credit_used_.compare_exchange_weak(used, used + bytes, std::memory_order_relaxed));
  return true;
}

bool NativeProbeSink::ChargeWasmModule(const std::span<const std::uint8_t> module_bytes) noexcept {
  return module_bytes.empty() || TryChargeArtifactCredit(module_bytes.size());
}

template <typename Emitter, typename Observation>
std::string_view NativeProbeSink::SendWasmObservation(const bool retired,
                                                      const Emitter emitter,
                                                      const Observation& observation,
                                                      const std::uint64_t generation,
                                                      const std::string_view unavailable,
                                                      WasmModuleCredit& credit) noexcept {
  if (retired || !emitter || !emitter(observation, generation))
    return unavailable;
  credit.HandToBrowser();
  return {};
}

bool NativeProbeSink::ChargeSourceCredit(const std::uint64_t bytes,
                                         const std::uint64_t generation) noexcept {
  if (TryChargeArtifactCredit(bytes)) {
    return true;
  }
  // Only a complete recording waits, and only a thread that is not the one
  // that handles the browser's answers: those return the credit, so that
  // thread waiting for credit would wait for itself.
  const std::uint64_t receiver = credit_receiver_thread_.load(std::memory_order_relaxed);
  const std::uint64_t self = static_cast<std::uint64_t>(base::PlatformThread::CurrentId().raw());
  if (!IsCompleteRecording() || receiver == 0 || receiver == self ||
      credit_wait_expired_generation_.load(std::memory_order_relaxed) == generation + 1) {
    return false;
  }
  const std::uint64_t deadline = MonotonicTimeNs() + kNativeCompleteRecordingCreditWaitNs;
  while (MonotonicTimeNs() < deadline) {
    // A new configuration or the end of capture ends the wait: the credit this
    // text would use belongs to a session that is over.
    if (config_generation_.load(std::memory_order_acquire) != generation ||
        !IsCompleteRecording()) {
      return false;
    }
    base::PlatformThread::Sleep(base::Milliseconds(1));
    if (TryChargeArtifactCredit(bytes)) {
      return true;
    }
  }
  credit_wait_expired_generation_.store(generation + 1, std::memory_order_relaxed);
  RecordReasonOnce(NativeProbeType::kArtifactCaptureFailed, 0,
                   "complete_recording_credit_wait_expired", generation,
                   NativeProbeCategory::kArtifact);
  return false;
}

void NativeProbeSink::SourceArtifactSettled(const std::uint64_t sequence,
                                            const bool stored) noexcept {
  const std::uint64_t generation = config_generation_.load(std::memory_order_acquire);
  if ((generation & 1U) != 0) {
    return;
  }
  if (stored) {
    stored_sources_.Stored(generation, sequence);
  } else {
    stored_sources_.Forget(generation, sequence);
  }
}

void NativeProbeSink::ReleaseArtifactCredit(const std::uint64_t bytes) noexcept {
  // Saturating, so a release this renderer never charged cannot wrap.
  std::uint64_t used = artifact_credit_used_.load(std::memory_order_relaxed);
  while (!artifact_credit_used_.compare_exchange_weak(used, used - std::min(used, bytes),
                                                      std::memory_order_relaxed)) {
  }
}

namespace {
// V8 reads no module of more than this, so a failed call's buffer up to it is
// copied once and read from the copy; a larger one is not stored.
constexpr std::size_t kWasmPrivateCopyMaxBytes = std::size_t{1} << 30;

// Which capture origin carries a Wasm module's bytes: the way V8 came by them.
NativeArtifactCaptureOrigin WasmCaptureOriginOf(const NativeCompiledScriptOrigin origin) noexcept {
  switch (origin) {
    case NativeCompiledScriptOrigin::kWasmCompile:
      return NativeArtifactCaptureOrigin::kWebAssemblyCompile;
    case NativeCompiledScriptOrigin::kWasmModule:
      return NativeArtifactCaptureOrigin::kWebAssemblyModule;
    case NativeCompiledScriptOrigin::kWasmInstantiate:
      return NativeArtifactCaptureOrigin::kWebAssemblyInstantiate;
    case NativeCompiledScriptOrigin::kWasmStreaming:
      return NativeArtifactCaptureOrigin::kWebAssemblyStreaming;
    case NativeCompiledScriptOrigin::kWasmImported:
      return NativeArtifactCaptureOrigin::kWebAssemblyImported;
    case NativeCompiledScriptOrigin::kWasmDeserialized:
      return NativeArtifactCaptureOrigin::kWebAssemblyDeserialized;
    case NativeCompiledScriptOrigin::kWasmValidate:
      return NativeArtifactCaptureOrigin::kWebAssemblyValidate;
    case NativeCompiledScriptOrigin::kWasmEmbedderCompile:
    default:
      return NativeArtifactCaptureOrigin::kWebAssemblyEmbedderCompile;
  }
}
}  // namespace

void NativeProbeSink::RecordCompiledScript(const NativeCompiledScript& script) noexcept {
  const std::uint64_t generation = config_generation_.load(std::memory_order_acquire);
  const bool wasm = script.kind == NativeCompiledScriptKind::kWasmModule;
  const bool compiled = script.outcome == NativeCompiledScriptOutcome::kCompiled;
  // Only WebAssembly.validate has the outcome "validated": no module is made.
  const NativeCompiledScriptOutcome last_outcome =
      wasm ? NativeCompiledScriptOutcome::kValidated : NativeCompiledScriptOutcome::kFailed;
  if ((generation & 1U) != 0 || !IsArtifactCaptureEnabled() || script.execution_context_id == 0 ||
      script.outcome > last_outcome || (compiled && script.script_id == 0)) {
    return;
  }
  // Workers record on their own threads, so capture can end during this call.
  // Hold the emitter that belongs to this generation.
  const NativeGeneratedArtifactEmitter artifact_emitter =
      artifact_emitter_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  if (config_generation_.load(std::memory_order_acquire) != generation || !artifact_emitter) {
    return;
  }
  CompiledScriptThreadState& state = CompiledScriptStateFor(generation);
  const CompiledScriptKey key{script.execution_context_id, script.script_id};
  // A script is told apart by its ID before any text is hashed, so a compile
  // V8 repeats (an eval cache hit) costs one lookup. A refused compile has no
  // script, and nothing about it is remembered: every one is a record, and the
  // repeat of a text already sent says so with its retention. A Wasm module
  // object is a record each time V8 makes one, so a second frame or creator
  // that loads the same module is not lost.
  if (!wasm && compiled && state.recorded[CompiledScriptSlot(key)] == key) {
    return;
  }

  // The text is summarized without a copy when the caller still holds it in
  // V8, and copied only if it is going to be sent.
  NativeLazyScriptSource* const lazy = script.lazy_source;
  std::span<const std::uint8_t> source = script.source;
  std::uint64_t source_length = script.source_length;
  std::uint32_t lone_surrogate_count = script.lone_surrogate_count;
  std::uint32_t first_lone_surrogate_index = script.first_lone_surrogate_index;
  std::array<std::uint8_t, 32> digest{};
  std::string lazy_copy;
  std::vector<std::uint8_t> wasm_copy;
  bool unstorable = false;
  bool text_not_read = false;
  if (lazy && !compiled && !wasm && !IsCompleteRecording() &&
      lazy->Units() >= kRefusedTextMinUnits) {
    // The same thread refusing the same text again and again (a page that
    // retries a blocked eval in a loop) is read in full a few times and then
    // recorded unread, so it cannot cost a full read each. A complete
    // recording never skips: it reads every text.
    const std::uint64_t sample = SampleLazyText(*lazy);
    RefusedTextSample& seen = state.refused_texts[static_cast<std::size_t>(
        (sample ^ lazy->Units()) % state.refused_texts.size())];
    if (seen.sample == sample && seen.units == lazy->Units()) {
      seen.count = std::min(seen.count + 1, kRefusedTextFullReads + 1);
    } else {
      seen = {sample, lazy->Units(), 1};
    }
    text_not_read = seen.count > kRefusedTextFullReads;
  }
  if (text_not_read) {
    // Nothing is read, so the length is the one thing known: UTF-16 units.
    source_length = lazy->Units();
  } else if (lazy) {
    const NativeSourceSummary summary = NativeSummarizeUtf16(
        lazy->Units(), [lazy](const std::uint32_t offset, const std::span<char16_t> out) {
          lazy->Read(offset, out);
        });
    source = {};
    source_length = summary.length;
    lone_surrogate_count = summary.lone_surrogate_count;
    first_lone_surrogate_index = summary.first_lone_surrogate_index;
    if (summary.length != 0) {
      digest = summary.digest;
    }
  } else if (!source.empty()) {
    // The bytes of a call that failed are the page's own buffer, which another
    // thread can write while this one reads it (a SharedArrayBuffer). They are
    // read once, into a copy of the sink's, and the digest, the length and the
    // stored bytes are all of that copy. A module V8 compiled is V8's own copy
    // and is read in place. A buffer past V8's own module limit is neither
    // copied nor hashed: its record has its length and says unavailable.
    if (wasm && !compiled) {
      if (source.size() <= kWasmPrivateCopyMaxBytes) {
        wasm_copy.assign(source.begin(), source.end());
        source = wasm_copy;
      } else {
        unstorable = true;
      }
    }
    // The length is the bytes the sink holds, whatever the caller said: a
    // record that claims a digest of no bytes is refused by every reader.
    source_length = source.size();
    if (wasm && compiled) {
      // V8 gives a module the same script ID for as long as the isolate holds
      // it, so a module it reports again is not hashed again.
      WasmDigestEntry& known = state.wasm_digests[script.script_id % state.wasm_digests.size()];
      if (known.isolate_key != script.isolate_key || known.script_id != script.script_id ||
          known.length != source.size()) {
        known = {script.isolate_key, script.script_id, source.size(), NativeGuestDigest(source)};
      }
      digest = known.digest;
    } else if (!unstorable) {
      digest = NativeGuestDigest(source);
    }
  }

  const bool generated = script.kind == NativeCompiledScriptKind::kEval ||
                         script.kind == NativeCompiledScriptKind::kFunctionConstructor;
  NativeCompiledScriptPayload payload;
  payload.kind = script.kind;
  payload.outcome = script.outcome;
  payload.script_id = compiled ? script.script_id : 0;
  payload.start_line = script.start_line;
  payload.start_column = script.start_column;
  payload.creator_script_id = script.creator_script_id;
  payload.creator_position = script.creator_script_id != 0 ? script.creator_position : 0;
  payload.execution_context_id = script.execution_context_id;
  payload.source_length = source_length;
  payload.source_sha256 = digest;
  payload.world_id = script.world_id;
  const bool shields = NativeShieldsScope::Injected(script);
  // A text Shields injected and the same text from the page are kept apart, so
  // neither artifact carries the other's origin.
  std::array<std::uint8_t, 32> stored_key = digest;
  if (shields) {
    payload.flags |= kNativeCompiledScriptFlagShieldsInjected;
    stored_key[0] ^= 0xA5U;
  }
  if (wasm) {
    // A module's origin is how V8 came by its bytes, which the caller always
    // names; the catch-all is the one a caller without a name would be.
    payload.origin = NativeCompiledScriptOriginFitsKind(script.kind, script.origin)
                         ? script.origin
                         : NativeCompiledScriptOrigin::kWasmEmbedderCompile;
    if (!script.error_message.empty()) {
      payload.flags |= kNativeCompiledScriptFlagErrorText;
    }
  } else {
    // Eval and Function text are V8's own; any other origin must fit the kind.
    // A handler is named by its attribute, which it cannot be without.
    const NativeCompiledScriptHandlerName handler_name =
        NativeHandlerAttributeName(script.handler_attribute);
    const bool handler = script.origin == NativeCompiledScriptOrigin::kHandlerAttribute;
    const bool has_origin = !generated &&
                            NativeCompiledScriptOriginFitsKind(script.kind, script.origin) &&
                            (!handler || handler_name.bytes[0] != 0);
    payload.origin = has_origin ? script.origin : NativeCompiledScriptOrigin::kUnknown;
    if (payload.origin == NativeCompiledScriptOrigin::kFetched) {
      payload.fetch_request_id = script.fetch_request_id;
    }
    if (handler && has_origin) {
      payload.handler_attribute = handler_name.bytes;
      payload.flags |=
          (script.handler_flags & kNativeCompiledScriptHandlerFlags) |
          (handler_name.truncated ? kNativeCompiledScriptFlagHandlerNameTruncated : 0U);
    }
    if (text_not_read) {
      payload.flags |= kNativeCompiledScriptFlagTextNotRead;
    }
    if (lone_surrogate_count != 0) {
      payload.flags |= kNativeCompiledScriptFlagLoneSurrogates;
      payload.lone_surrogate_count = lone_surrogate_count;
      payload.first_lone_surrogate_index = first_lone_surrogate_index;
    }
  }

  // In a complete recording the text of every compile is kept, whatever a
  // network response, an earlier compile on this thread or the retention
  // class would have claimed: those are reasons to skip a copy, and the point
  // of the mode is that no copy depends on one. A Wasm module's bytes are
  // kept without the content opt-in, as they always were: they are the module
  // V8 loaded, not a page's data.
  const bool complete = IsCompleteRecording();
  using Retention = NativeCompiledScriptRetention;
  const bool no_text = text_not_read || (lazy ? source_length == 0 : source.empty() || unstorable);
  if (no_text) {
    payload.retention = Retention::kUnavailable;
  } else if (!complete && !NativeCompiledScriptSkipsNetwork(script)) {
    payload.retention = Retention::kNetworkFetched;
  } else if (!wasm && !capture_request_content_.load(std::memory_order_relaxed)) {
    payload.retention = Retention::kNotPermitted;
  } else if (stored_sources_.IsStored(generation, stored_key)) {
    // The browser said it stored these bytes, in this session. A text sent and
    // not yet answered is sent again: it may yet be refused, and `duplicate`
    // must never name bytes the store does not hold.
    payload.retention = Retention::kDuplicate;
  } else if (!ChargeSourceCredit(lazy ? source_length : source.size(), generation)) {
    payload.retention = Retention::kTransferBacklog;
  } else {
    payload.retention = Retention::kQueued;
    if (lazy) {
      // The one copy of the text this record sends, made now that it is sent.
      lazy_copy.reserve(static_cast<std::size_t>(source_length));
      NativeAppendUtf16AsUtf8(
          lazy->Units(),
          [lazy](const std::uint32_t offset, const std::span<char16_t> out) {
            lazy->Read(offset, out);
          },
          lazy_copy);
      source = {reinterpret_cast<const std::uint8_t*>(lazy_copy.data()), lazy_copy.size()};
      if (source.size() != source_length) {
        ReleaseArtifactCredit(source_length);
        source = {};
        payload.retention = Retention::kUnavailable;
        payload.source_sha256 = {};
      }
    }
  }
  const std::uint64_t charged = payload.retention == Retention::kQueued ? source.size() : 0;

  NativeProbeEvent event;
  event.header.category = NativeProbeCategory::kArtifact;
  event.header.type = NativeProbeType::kScriptCompiled;
  event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  event.header.monotonic_time_ns = MonotonicTimeNs();
  event.header.session_id = session_id_.load(std::memory_order_relaxed);
  event.header.process_id = static_cast<std::uint32_t>(NativeOsProcessId());
  event.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  event.header.frame_id = script.frame_id;
  event.header.payload_size = 128;
  event.inline_payload = EncodeNativeCompiledScriptPayload(payload);
  if (EmitStatus(event, generation) != NativeProbeEmitStatus::kAdmitted) {
    // Not remembered: the queue counted the drop, and the next compile of this
    // script records it again. Remembering it would turn the drop into a
    // script the session never learns about.
    if (payload.retention == Retention::kQueued) {
      ReleaseArtifactCredit(charged);
    }
    return;
  }
  if (!wasm && compiled) {
    state.recorded[CompiledScriptSlot(key)] = key;
  }

  // Each record names its own backlog; the gap puts the reason in the
  // session's failure counts.
  if (payload.retention == Retention::kTransferBacklog && !state.backlog_reported) {
    state.backlog_reported =
        RecordReasonOnce(NativeProbeType::kArtifactCaptureFailed, script.frame_id,
                         "compiled_script_source_backlog", generation,
                         NativeProbeCategory::kArtifact) != RecordFate::kLost;
  }
  // The error text of a refused module goes beside its record, whatever became
  // of the bytes: it is V8's own, so it holds nothing of the page's.
  const std::string_view source_url =
      !script.script_url.empty()
          ? script.script_url
          : (!script.context_url.empty() ? script.context_url : "about:blank");
  const NativeArtifactCaptureOrigin wasm_origin = WasmCaptureOriginOf(payload.origin);
  if (wasm && !script.error_message.empty()) {
    const std::span<const std::uint8_t> text(
        reinterpret_cast<const std::uint8_t*>(script.error_message.data()),
        script.error_message.size());
    if (!TryChargeArtifactCredit(text.size())) {
      static_cast<void>(RecordRuntimeBufferEvent(
          NativeProbeType::kArtifactCaptureFailed, script.frame_id, "wasm_error_text_backlog",
          generation, NativeProbeCategory::kArtifact, event.header.sequence_number));
    } else if (!artifact_emitter(NativeArtifactKind::kWasmError, wasm_origin,
                                 event.header.sequence_number, script.execution_context_id,
                                 script.frame_id, source_url, text, {}, text.size())) {
      static_cast<void>(RecordRuntimeBufferEvent(
          NativeProbeType::kArtifactCaptureFailed, script.frame_id, "wasm_error_text_not_delivered",
          generation, NativeProbeCategory::kArtifact, event.header.sequence_number));
    }
  }
  if (unstorable) {
    // The buffer of a failed call, past V8's own module limit: the record has
    // its length and says unavailable, and the gap puts the reason in the
    // session's failure counts instead of leaving it a quiet retention value.
    static_cast<void>(RecordRuntimeBufferEvent(
        NativeProbeType::kArtifactCaptureFailed, script.frame_id, "wasm_bytes_too_large_to_copy",
        generation, NativeProbeCategory::kArtifact, event.header.sequence_number));
  }
  if (payload.retention != Retention::kQueued) {
    return;
  }
  // Named before the text leaves: the browser's answer can arrive first.
  stored_sources_.Sent(generation, event.header.sequence_number, stored_key);
  const bool delivered =
      artifact_emitter(wasm ? NativeArtifactKind::kWasm : NativeArtifactKind::kJavaScript,
                       wasm        ? wasm_origin
                       : shields   ? NativeArtifactCaptureOrigin::kShieldsInjected
                       : generated ? NativeArtifactCaptureOrigin::kDynamicJavaScript
                                   : NativeArtifactCaptureOrigin::kCompiledScript,
                       event.header.sequence_number, script.execution_context_id, script.frame_id,
                       source_url, source, {}, source.size());
  if (delivered) {
    return;
  }
  // Nothing was sent, so nothing will be answered.
  stored_sources_.Forget(generation, event.header.sequence_number);
  // The credit went back with the drop. The record said queued, so the session
  // is told, with the record as the parent, that the text never left.
  static_cast<void>(
      RecordRuntimeBufferEvent(NativeProbeType::kArtifactCaptureFailed, script.frame_id,
                               "compiled_script_source_not_delivered", generation,
                               NativeProbeCategory::kArtifact, event.header.sequence_number));
}

NativeProbeEvent NativeProbeSink::MakeRuntimeBufferEvent(
    const NativeProbeType type,
    const std::uint64_t frame_id,
    const std::string_view reason,
    const NativeProbeCategory category) noexcept {
  NativeProbeEvent event;
  event.header.category = category;
  event.header.type = type;
  event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  event.header.monotonic_time_ns = MonotonicTimeNs();
  event.header.session_id = session_id_.load(std::memory_order_relaxed);
  event.header.process_id = static_cast<std::uint32_t>(NativeOsProcessId());
  event.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  event.header.frame_id = frame_id;
  SetPayload(event, reason);
  return event;
}

std::uint64_t NativeProbeSink::RecordRuntimeBufferEvent(
    const NativeProbeType type,
    const std::uint64_t frame_id,
    const std::string_view reason,
    const std::uint64_t generation,
    const NativeProbeCategory category,
    const std::uint64_t parent_event_id) noexcept {
  NativeProbeEvent event = MakeRuntimeBufferEvent(type, frame_id, reason, category);
  event.header.parent_event_id = parent_event_id;
  return EmitStatus(event, generation) == NativeProbeEmitStatus::kAdmitted
             ? event.header.sequence_number
             : 0;
}

NativeProbeSink::RecordFate NativeProbeSink::RecordReasonOnce(
    const NativeProbeType type,
    const std::uint64_t frame_id,
    const std::string_view reason,
    const std::uint64_t generation,
    const NativeProbeCategory category) noexcept {
  return EmitOrHold(MakeRuntimeBufferEvent(type, frame_id, reason, category), generation);
}

NativeProbeSink::NativeWasmGapClaim NativeProbeSink::WriteGapOnce(
    std::atomic<std::uint64_t>& slot,
    const std::uint64_t wanted,
    const std::uint64_t frame_id,
    const std::string_view reason,
    const std::uint64_t generation) noexcept {
  if (wanted < 2 || (wanted & 1U) != 0)
    return NativeWasmGapClaim::kRefused;
  auto previous = slot.load(std::memory_order_acquire);
  // The odd value is an in-flight claim; a newer one is left alone.
  while (previous < wanted - 1) {
    if (slot.compare_exchange_weak(previous, wanted - 1, std::memory_order_acq_rel)) {
      const auto fate = RecordReasonOnce(NativeProbeType::kGap, frame_id, reason, generation);
      auto claimed = wanted - 1;
      slot.compare_exchange_strong(claimed, fate == RecordFate::kLost ? previous : wanted,
                                   std::memory_order_acq_rel);
      return fate == RecordFate::kStored ? NativeWasmGapClaim::kRecorded
                                         : NativeWasmGapClaim::kRefused;
    }
  }
  // The gap may still be held, and nothing is skipped before it is stored.
  if (previous == wanted)
    return PublishHeldRecords(generation);
  return previous == wanted - 1 ? NativeWasmGapClaim::kBusy : NativeWasmGapClaim::kRefused;
}

NativeProbeSink::NativeWasmGapClaim NativeProbeSink::PublishHeldRecords(
    const std::uint64_t generation) noexcept {
  if (!g_held_records.Any())
    return NativeWasmGapClaim::kRecorded;
  const auto left = g_held_records.Write(generation, [&](NativeProbeEvent event) {
    event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
    return EmitOne(event, generation) == NativeProbeEmitStatus::kAdmitted;
  });
  SayReasonsHeld();
  switch (left) {
    case NativeHeldRecords::Left::kNone:
      return NativeWasmGapClaim::kRecorded;
    case NativeHeldRecords::Left::kRefused:
      return NativeWasmGapClaim::kRefused;
    case NativeHeldRecords::Left::kBusy:
      break;
  }
  return NativeWasmGapClaim::kBusy;
}

void NativeProbeSink::CaptureGeneratedArtifact(
    const NativeArtifactKind kind,
    const NativeArtifactCaptureOrigin capture_origin,
    const std::uint64_t creator_event_id,
    const std::uint64_t execution_context_id,
    const std::uint64_t frame_id,
    const std::string_view source_url,
    const std::span<const std::uint8_t> content) noexcept {
  SendGeneratedArtifact(kind, capture_origin, creator_event_id, execution_context_id, frame_id,
                        source_url, content, false);
}

void NativeProbeSink::CaptureChargedArtifact(const NativeArtifactKind kind,
                                             const NativeArtifactCaptureOrigin capture_origin,
                                             const std::uint64_t creator_event_id,
                                             const std::uint64_t execution_context_id,
                                             const std::uint64_t frame_id,
                                             const std::string_view source_url,
                                             const std::span<const std::uint8_t> content) noexcept {
  SendGeneratedArtifact(kind, capture_origin, creator_event_id, execution_context_id, frame_id,
                        source_url, content, true);
}

void NativeProbeSink::SendGeneratedArtifact(const NativeArtifactKind kind,
                                            const NativeArtifactCaptureOrigin capture_origin,
                                            const std::uint64_t creator_event_id,
                                            const std::uint64_t execution_context_id,
                                            const std::uint64_t frame_id,
                                            const std::string_view source_url,
                                            const std::span<const std::uint8_t> content,
                                            const bool charged) noexcept {
  // Content of any size is kept against the renderer's credit. A stack
  // artifact is at most kNativeStackArtifactMaxBytes, and its refusal has a
  // path of its own, so it is not charged.
  const std::uint64_t credit_bytes = kind == NativeArtifactKind::kStack ? 0 : content.size();
  // Content the caller already charged returns its credit when it is not sent.
  const auto refuse = [&] {
    if (charged) {
      ReleaseArtifactCredit(credit_bytes);
    }
  };
  if (!artifact_emitter_.load(std::memory_order_acquire) || source_url.empty() ||
      source_url.size() > kNativeArtifactMaxUrlBytes || content.empty()) [[likely]] {
    refuse();
    return;
  }
  const bool valid_kind_and_origin =
      (kind == NativeArtifactKind::kWasm &&
       (capture_origin == NativeArtifactCaptureOrigin::kWebAssemblyCompile ||
        capture_origin == NativeArtifactCaptureOrigin::kWebAssemblyModule ||
        capture_origin == NativeArtifactCaptureOrigin::kWebAssemblyInstantiate ||
        capture_origin == NativeArtifactCaptureOrigin::kWebAssemblyStreaming ||
        capture_origin == NativeArtifactCaptureOrigin::kWebAssemblyEmbedderCompile ||
        capture_origin == NativeArtifactCaptureOrigin::kWebAssemblyImported ||
        capture_origin == NativeArtifactCaptureOrigin::kWebAssemblyDeserialized)) ||
      (kind == NativeArtifactKind::kCanvasDataUrl &&
       capture_origin == NativeArtifactCaptureOrigin::kCanvasToDataUrl && creator_event_id != 0 &&
       execution_context_id == 0) ||
      (kind == NativeArtifactKind::kBytecodeBuffer &&
       capture_origin == NativeArtifactCaptureOrigin::kRuntimeTypedArray) ||
      (kind == NativeArtifactKind::kStack &&
       capture_origin == NativeArtifactCaptureOrigin::kRequestStack && creator_event_id != 0) ||
      (kind == NativeArtifactKind::kJavaScript &&
       capture_origin == NativeArtifactCaptureOrigin::kStackScript && creator_event_id != 0);
  if (!valid_kind_and_origin ||
      (kind != NativeArtifactKind::kCanvasDataUrl && execution_context_id == 0)) {
    refuse();
    return;
  }
  const std::uint64_t generation = config_generation_.load(std::memory_order_acquire);
  if ((generation & 1U) != 0) {
    refuse();
    return;
  }
  const std::uint64_t category_mask = category_mask_.load(std::memory_order_relaxed);
  const std::uint64_t expires_at = expires_at_monotonic_ns_.load(std::memory_order_relaxed);
  const NativeGeneratedArtifactEmitter artifact_emitter =
      artifact_emitter_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  if (config_generation_.load(std::memory_order_acquire) != generation || !artifact_emitter ||
      (category_mask & NativeProbeCategoryMask(kind == NativeArtifactKind::kBytecodeBuffer
                                                   ? NativeProbeCategory::kVm
                                                   : NativeProbeCategory::kArtifact)) == 0 ||
      MonotonicTimeNs() >= expires_at) {
    refuse();
    return;
  }
  if (!charged && credit_bytes != 0 && !TryChargeArtifactCredit(credit_bytes)) {
    RecordRuntimeBufferEvent(NativeProbeType::kArtifactCaptureFailed, frame_id,
                             kind == NativeArtifactKind::kWasm ? "wasm_module_backlog"
                             : kind == NativeArtifactKind::kCanvasDataUrl
                                 ? "canvas_data_url_backlog"
                                 : "generated_artifact_backlog",
                             generation, NativeProbeCategory::kArtifact);
    return;
  }
  artifact_emitter(kind, capture_origin, creator_event_id, execution_context_id, frame_id,
                   source_url, content, {}, credit_bytes);
}

std::uint64_t NativeProbeSink::RecordSurfaceOperation(
    const NativeProbeCategory category,
    const NativeProbeType type,
    const std::string_view operation,
    std::atomic<std::uint64_t>* const observed_generation) noexcept {
  if (!emitter_.load(std::memory_order_acquire)) [[likely]] {
    return 0;
  }
  if (!IsFingerprintSurfaceCategory(category) ||
      (type != NativeProbeType::kApiCall && type != NativeProbeType::kPropertyRead) ||
      operation.empty()) {
    return 0;
  }
  const std::uint64_t config_generation = config_generation_.load(std::memory_order_acquire);
  if ((config_generation & 1U) != 0) {
    return 0;
  }
  const std::uint64_t monotonic_time_ns = MonotonicTimeNs();
  const std::uint64_t category_mask = category_mask_.load(std::memory_order_relaxed);
  const std::uint64_t expires_at_monotonic_ns =
      expires_at_monotonic_ns_.load(std::memory_order_relaxed);
  const std::uint64_t session_id = session_id_.load(std::memory_order_relaxed);
  const NativeRendererProbeEmitter emitter = emitter_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  if (config_generation_.load(std::memory_order_acquire) != config_generation || !emitter ||
      (category_mask & NativeProbeCategoryMask(category)) == 0 ||
      monotonic_time_ns >= expires_at_monotonic_ns) {
    return 0;
  }

  if (observed_generation) {
    std::uint64_t observed = observed_generation->load(std::memory_order_relaxed);
    // Even values claim an in-flight or accepted observation. A failed claim
    // releases to generation - 1, preserving a watermark above every older
    // configuration. One CAS bounds work under competing same-site callers.
    if (observed >= config_generation ||
        !observed_generation->compare_exchange_strong(observed, config_generation,
                                                      std::memory_order_relaxed)) {
      return 0;
    }
  }

  NativeProbeEvent event;
  event.header.category = category;
  event.header.type = type;
  event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  event.header.session_id = session_id;
  event.header.monotonic_time_ns = monotonic_time_ns;
  event.header.process_id = static_cast<std::uint32_t>(NativeOsProcessId());
  event.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  const NativeProbeFrameIdProvider frame_id_provider =
      frame_id_provider_.load(std::memory_order_relaxed);
  event.header.frame_id = frame_id_provider ? frame_id_provider() : 0;
  SetPayload(event, operation);
  if (TryRecordNativeGuestHost(event, config_generation))
    return event.header.sequence_number;
  if (EmitStatus(event, config_generation) != NativeProbeEmitStatus::kAdmitted) {
    if (observed_generation) {
      std::uint64_t claimed = config_generation;
      // Never erase a newer configuration's claim or its failure watermark.
      observed_generation->compare_exchange_strong(claimed, config_generation - 1,
                                                   std::memory_order_relaxed);
    }
    return 0;
  }
  return event.header.sequence_number;
}

void NativeProbeSink::RecordCanvasToDataUrl() noexcept {
  RecordApiCall(NativeProbeCategory::kCanvas, "canvas.toDataURL");
}

void NativeProbeSink::RecordCanvasToDataUrl(const std::string_view data_url) noexcept {
  constexpr std::string_view kImageDataUrlPrefix = "data:image/";
  if (!IsCanvasImageCaptureEnabled() || !data_url.starts_with(kImageDataUrlPrefix) ||
      data_url.find(";base64,") == std::string_view::npos) {
    RecordCanvasToDataUrl();
    return;
  }
  const std::uint64_t creator_event_id = RecordSurfaceOperation(
      NativeProbeCategory::kCanvas, NativeProbeType::kApiCall, "canvas.toDataURL");
  if (creator_event_id == 0) {
    return;
  }
  CaptureGeneratedArtifact(
      NativeArtifactKind::kCanvasDataUrl, NativeArtifactCaptureOrigin::kCanvasToDataUrl,
      creator_event_id, 0, 0, "canvas://readback",
      // SAFETY: both pointer and byte count come from the same retained view;
      // uint8_t aliases its char storage without changing length or ownership.
      UNSAFE_BUFFERS(
          std::span(reinterpret_cast<const std::uint8_t*>(data_url.data()), data_url.size())));
}

NativeRendererRequest NativeProbeSink::RecordRequestInitiatedSlow(
    const std::int32_t request_id,
    const std::string_view method,
    const std::string_view scheme,
    const std::string_view host) noexcept {
  const std::uint64_t config_generation = config_generation_.load(std::memory_order_acquire);
  if ((config_generation & 1U) != 0) {
    return {};
  }
  const std::uint64_t monotonic_time_ns = MonotonicTimeNs();
  const std::uint64_t category_mask = category_mask_.load(std::memory_order_relaxed);
  const std::uint64_t expires_at_monotonic_ns =
      expires_at_monotonic_ns_.load(std::memory_order_relaxed);
  const std::uint64_t session_id = session_id_.load(std::memory_order_relaxed);
  const bool capture_browser_internal = capture_browser_internal_.load(std::memory_order_relaxed);
  const NativeProbeExclusionCounter exclusion_counter =
      exclusion_counter_.load(std::memory_order_relaxed);
  const NativeRendererProbeEmitter emitter = emitter_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  if (config_generation_.load(std::memory_order_acquire) != config_generation || !emitter ||
      (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kNetwork)) == 0 ||
      monotonic_time_ns >= expires_at_monotonic_ns) {
    return {};
  }
  const NativeSchemeClass scheme_class = ClassifyNativeScheme(scheme);
  if (IsBrowserInternalSchemeClass(scheme_class) && !capture_browser_internal) {
    if (exclusion_counter) {
      exclusion_counter(static_cast<std::uint8_t>(scheme_class), session_id, config_generation);
    }
    return {};
  }

  NativeProbeEvent event;
  event.header.category = NativeProbeCategory::kNetwork;
  event.header.type = NativeProbeType::kRequestInitiated;
  event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  event.header.monotonic_time_ns = monotonic_time_ns;
  event.header.session_id = session_id;
  event.header.process_id = static_cast<std::uint32_t>(NativeOsProcessId());
  event.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  NameRequestOwner(event.header, NativeFetchOwnerScope::Current());
  event.header.request_id = static_cast<std::uint64_t>(static_cast<std::uint32_t>(request_id));
  event.header.scheme_class = static_cast<std::uint8_t>(scheme_class);
  const NativeSpelledScheme spelled = SpellNativeStartScheme(scheme, host);
  SetPayload(event, method, " ", spelled.scheme, spelled.separator, host);
  // A start the ring refused has no record for its completion to join; the
  // queue's drop count already reports it.
  if (EmitStatus(event, config_generation) != NativeProbeEmitStatus::kAdmitted) {
    return {};
  }
  NativeRendererRequest request;
  request.generation = config_generation;
  request.session_id = session_id;
  request.initiated_sequence = event.header.sequence_number;
  request.initiated_time_ns = monotonic_time_ns;
  request.frame_id = event.header.frame_id;
  request.thread_id = event.header.thread_id;
  request.request_id = static_cast<std::uint32_t>(event.header.request_id);
  request.scheme_class = scheme_class;
  if (scheme_class == NativeSchemeClass::kHttp || scheme_class == NativeSchemeClass::kHttps) {
    g_service_worker_starts.Keep(request);
  }
  return request;
}

void NativeProbeSink::NameRequestOwner(NativeProbeHeader& header,
                                       const NativeFetchOwner& owner) const noexcept {
  // The fetch's own context when the loader named it; otherwise the running
  // script's frame, which a parser or worker load does not have.
  if (owner.kind != NativeLoaderKind::kNotRecorded) {
    header.frame_id = owner.context_id;
    header.loader_kind = static_cast<std::uint8_t>(owner.kind);
    return;
  }
  const NativeProbeFrameIdProvider frame_id_provider =
      frame_id_provider_.load(std::memory_order_relaxed);
  header.frame_id = frame_id_provider ? frame_id_provider() : 0;
  header.loader_kind = static_cast<std::uint8_t>(NativeLoaderKind::kScriptContext);
}

void NativeProbeSink::EmitRendererTarget(const NativeRendererRequest& start,
                                         const std::string_view target_text,
                                         const std::size_t target_length,
                                         const int port,
                                         const std::uint64_t config_generation,
                                         const std::string_view host) noexcept {
  // The same child the browser records after request_started, here of the
  // renderer's own start record.
  NativeRequestTarget target;
  target.scheme = start.scheme_class == NativeSchemeClass::kHttps  ? NativeRequestScheme::kHttps
                  : start.scheme_class == NativeSchemeClass::kHttp ? NativeRequestScheme::kHttp
                  : start.scheme_class == NativeSchemeClass::kWss  ? NativeRequestScheme::kWss
                  : start.scheme_class == NativeSchemeClass::kWs   ? NativeRequestScheme::kWs
                                                                   : NativeRequestScheme::kOther;
  target.port = port > 0 && port <= 65535 ? static_cast<std::uint16_t>(port) : 0;
  target.target_length = static_cast<std::uint32_t>(
      std::min<std::size_t>(target_length, std::numeric_limits<std::uint32_t>::max()));
  std::copy_n(target_text.begin(),
              std::min({target_text.size(), target_length, target.prefix.size()}),
              target.prefix.begin());
  // The scheme, host and explicit port that name a long target's artifact,
  // as the browser names its own (an origin, never user info). It can be as
  // long as kNativeArtifactMaxUrlBytes, so it is a heap string, built only for
  // a target the record's prefix does not hold.
  std::string origin;
  if (target_length > target.prefix.size()) {
    // As the browser decides for its own requests: no origin or a target past
    // what an artifact keeps is not retained.
    const std::string_view scheme = target.scheme == NativeRequestScheme::kHttps  ? "https://"
                                    : target.scheme == NativeRequestScheme::kHttp ? "http://"
                                    : target.scheme == NativeRequestScheme::kWss  ? "wss://"
                                    : target.scheme == NativeRequestScheme::kWs   ? "ws://"
                                                                                  : "";
    std::array<char, 8> port_text{};
    std::size_t port_length = 0;
    if (target.port != 0) {
      port_text[0] = ':';
      std::array<char, 5> digits{};
      std::size_t count = 0;
      for (std::uint16_t value = target.port; value != 0; value /= 10) {
        digits[count++] = static_cast<char>('0' + value % 10);
      }
      for (port_length = 1; count != 0; ++port_length) {
        port_text[port_length] = digits[--count];
      }
    }
    if (scheme.empty() || target_length > kNativeRequestTargetMaxBytes ||
        scheme.size() + host.size() + port_length > kNativeArtifactMaxUrlBytes) {
      target.retention = NativeRequestTargetRetention::kNotRetainedUrl;
    } else if (host.empty() || target_text.size() != target_length) {
      // A row whose caller converted only the prefix.
      target.retention = NativeRequestTargetRetention::kNotRetainedArtifactUnavailable;
    } else {
      origin.reserve(scheme.size() + host.size() + port_length);
      origin.append(scheme).append(host).append(port_text.data(), port_length);
    }
  }
  NativeProbeEvent child;
  child.header.category = NativeProbeCategory::kNetwork;
  child.header.type = NativeProbeType::kRequestTarget;
  child.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  child.header.monotonic_time_ns = start.initiated_time_ns;
  child.header.session_id = start.session_id;
  child.header.process_id = static_cast<std::uint32_t>(NativeOsProcessId());
  child.header.thread_id = start.thread_id;
  child.header.frame_id = start.frame_id;
  child.header.request_id = start.request_id;
  child.header.parent_event_id = start.initiated_sequence;
  child.header.payload_size = static_cast<std::uint32_t>(kNativeRequestPayloadSize);
  if (!origin.empty()) {
    // The browser fills in the retention and artifact it keeps.
    child.inline_payload = EncodeNativeRequestTargetPayload(target);
    const NativeRendererTargetEmitter target_emitter =
        target_emitter_.load(std::memory_order_relaxed);
    if (target_emitter && target_emitter(child, origin, target_text, config_generation)) {
      return;
    }
    target.retention = NativeRequestTargetRetention::kNotRetainedArtifactUnavailable;
  }
  child.inline_payload = EncodeNativeRequestTargetPayload(target);
  static_cast<void>(EmitStatus(child, config_generation));
}

void NativeProbeSink::RecordRequestBlocked(const NativeRendererRequest& request,
                                           const NativeBlockedReason reason,
                                           const std::string_view target,
                                           const std::size_t target_length,
                                           const std::string_view host,
                                           const int port) noexcept {
  if (!request.recorded()) {
    return;
  }
  RecordRendererRequestCompleteSlow(request, {.target = target,
                                              .target_length = target_length,
                                              .port = port,
                                              .host = host,
                                              .error_code = NativeBlockedError(reason),
                                              .failure = NativeBlockedPayload(reason)});
}

void NativeProbeSink::RecordRendererRequestCompleteSlow(const NativeRendererRequest& request,
                                                        const NativeRendererEnd& end) noexcept {
  if (!emitter_.load(std::memory_order_acquire)) {
    return;
  }
  // A request belongs to the configuration that recorded its start.
  const std::uint64_t config_generation = config_generation_.load(std::memory_order_acquire);
  if (config_generation != request.generation) {
    return;
  }
  const std::uint64_t monotonic_time_ns = MonotonicTimeNs();
  const std::uint64_t category_mask = category_mask_.load(std::memory_order_relaxed);
  const std::uint64_t expires_at_monotonic_ns =
      expires_at_monotonic_ns_.load(std::memory_order_relaxed);
  const bool capture_request_content = capture_request_content_.load(std::memory_order_relaxed);
  const NativeRendererProbeEmitter emitter = emitter_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  if (config_generation_.load(std::memory_order_acquire) != config_generation || !emitter ||
      (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kNetwork)) == 0 ||
      monotonic_time_ns >= expires_at_monotonic_ns) {
    return;
  }
  if (capture_request_content) {
    EmitRendererTarget(request, end.target, end.target_length, end.port, config_generation,
                       end.host);
  }
  NativeProbeEvent event;
  event.header.category = NativeProbeCategory::kNetwork;
  event.header.type =
      end.error_code == 0 ? NativeProbeType::kRequestCompleted : NativeProbeType::kRequestFailed;
  event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  event.header.monotonic_time_ns = monotonic_time_ns;
  event.header.session_id = request.session_id;
  event.header.process_id = static_cast<std::uint32_t>(NativeOsProcessId());
  event.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  // The start's frame and request id give this record the start's row.
  event.header.frame_id = request.frame_id;
  event.header.request_id = request.request_id;
  event.header.status_code = request.status_code;
  event.header.error_code = end.error_code;
  event.header.encoded_data_length = end.encoded_data_length;
  event.header.decoded_body_length = end.decoded_body_length;
  event.header.flags = request.flags;
  event.header.scheme_class = static_cast<std::uint8_t>(request.scheme_class);
  SetPayload(event, end.error_code == 0 ? "completed" : end.failure);
  static_cast<void>(EmitStatus(event, config_generation));
}

void NativeProbeSink::RecordServiceWorkerRequestEndSlow(
    const std::int32_t request_id,
    const std::string_view target,
    const std::size_t target_length,
    const int port,
    const std::int32_t error_code,
    const std::int32_t redirect_status) noexcept {
  const std::uint64_t config_generation = config_generation_.load(std::memory_order_acquire);
  if ((config_generation & 1U) != 0) {
    return;
  }
  const auto id = static_cast<std::uint32_t>(request_id);
  NativeRendererRequest start;
  // One retry covers a writer that was filling the slot when the read began.
  const bool read =
      g_service_worker_starts.Read(id, start) || g_service_worker_starts.Read(id, start);
  if (read && start.generation != config_generation) {
    // Not recorded in this configuration, so this one has no row to finish.
    return;
  }
  if (read && start.request_id == id) {
    start.session_id = session_id_.load(std::memory_order_relaxed);
    start.flags = static_cast<std::uint16_t>(NativeProbeFlag::kFromServiceWorker);
    start.status_code = redirect_status;
    // Drops it if the configuration changed.
    RecordRendererRequestCompleteSlow(
        start, {.target = target,
                .target_length = target_length,
                .port = port,
                .error_code = error_code,
                .failure = redirect_status == 0 ? "failed" : "failed; redirect_not_followed"});
    return;
  }
  // Another start of this configuration took the slot, so this end has no
  // start to join. The gap names the row it leaves unfinished the way a
  // request_tab_link names a renderer record; protocol/native-network-v3.md.
  NativeProbeEvent gap;
  gap.header.category = NativeProbeCategory::kNetwork;
  gap.header.type = NativeProbeType::kGap;
  gap.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  gap.header.monotonic_time_ns = MonotonicTimeNs();
  gap.header.session_id = session_id_.load(std::memory_order_relaxed);
  gap.header.process_id = static_cast<std::uint32_t>(NativeOsProcessId());
  gap.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  gap.header.initiator_process_id = gap.header.process_id;
  gap.header.initiator_request_id = id;
  SetPayload(gap, "service_worker_end_lost");
  static_cast<void>(EmitStatus(gap, config_generation));
}

void NativeProbeSink::RecordServiceWorkerAnswer(const std::int32_t request_id,
                                                NativeServiceWorkerAnswer& answer) noexcept {
  const std::uint64_t config_generation = config_generation_.load(std::memory_order_acquire);
  if ((config_generation & 1U) != 0) {
    return;
  }
  const auto id = static_cast<std::uint32_t>(request_id);
  NativeRendererRequest start;
  const bool read =
      g_service_worker_starts.Read(id, start) || g_service_worker_starts.Read(id, start);
  if (read && start.generation != config_generation) {
    return;
  }
  const bool named = read && start.request_id == id;
  const NativeServiceWorkerAnswerEmitter emitter = answer_emitter_.load(std::memory_order_relaxed);
  const std::uint64_t session_id = session_id_.load(std::memory_order_relaxed);
  const std::uint64_t category_mask = category_mask_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  if (config_generation_.load(std::memory_order_acquire) != config_generation || !emitter ||
      (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kNetwork)) == 0) {
    return;
  }
  emitter(session_id, id, named ? start.frame_id : 0, answer);
}

NativeMemoryCacheAdmission NativeProbeSink::AdmitMemoryCacheReuse(
    const bool ordinary_page) noexcept {
  if (!emitter_.load(std::memory_order_acquire)) [[likely]] {
    return {};
  }
  const std::uint64_t config_generation = config_generation_.load(std::memory_order_acquire);
  if ((config_generation & 1U) != 0) {
    return {};
  }
  const std::uint64_t monotonic_time_ns = MonotonicTimeNs();
  const std::uint64_t category_mask = category_mask_.load(std::memory_order_relaxed);
  const std::uint64_t expires_at_monotonic_ns =
      expires_at_monotonic_ns_.load(std::memory_order_relaxed);
  const std::uint64_t session_id = session_id_.load(std::memory_order_relaxed);
  const bool capture_request_content = capture_request_content_.load(std::memory_order_relaxed);
  const NativeProbeExclusionCounter exclusion_counter =
      exclusion_counter_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  if (config_generation_.load(std::memory_order_acquire) != config_generation ||
      (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kNetwork)) == 0 ||
      monotonic_time_ns >= expires_at_monotonic_ns) {
    return {};
  }
  // An SVG image's own document or a page popup belongs to no tab, so it is
  // counted instead of recorded.
  if (!ordinary_page) {
    if (exclusion_counter) {
      exclusion_counter(kNativeNonOrdinaryPageReuseExclusion, session_id, config_generation);
    }
    return {};
  }
  return {.generation = config_generation, .capture_request_content = capture_request_content};
}

void NativeProbeSink::RecordMemoryCacheReuse(const NativeMemoryCacheAdmission& admission,
                                             const NativeMemoryCacheReuse& reuse) noexcept {
  if (!admission.admitted() || !emitter_.load(std::memory_order_acquire)) {
    return;
  }
  const std::uint64_t config_generation = config_generation_.load(std::memory_order_acquire);
  if (config_generation != admission.generation) {
    return;
  }
  const std::uint64_t monotonic_time_ns = MonotonicTimeNs();
  const std::uint64_t session_id = session_id_.load(std::memory_order_relaxed);
  const bool capture_browser_internal = capture_browser_internal_.load(std::memory_order_relaxed);
  const NativeProbeExclusionCounter exclusion_counter =
      exclusion_counter_.load(std::memory_order_relaxed);
  const NativeRendererProbeEmitter emitter = emitter_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  if (config_generation_.load(std::memory_order_acquire) != config_generation || !emitter) {
    return;
  }
  const NativeSchemeClass scheme_class = ClassifyNativeScheme(reuse.scheme);
  if (IsBrowserInternalSchemeClass(scheme_class) && !capture_browser_internal) {
    // Counted as the scheme class a request would be.
    if (exclusion_counter) {
      exclusion_counter(static_cast<std::uint8_t>(scheme_class), session_id, config_generation);
    }
    return;
  }

  NativeProbeEvent event;
  event.header.category = NativeProbeCategory::kNetwork;
  event.header.type = NativeProbeType::kMemoryCacheReuse;
  event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  event.header.monotonic_time_ns = monotonic_time_ns;
  event.header.session_id = session_id;
  event.header.process_id = static_cast<std::uint32_t>(NativeOsProcessId());
  event.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  NameRequestOwner(event.header, reuse.owner);
  event.header.request_id =
      static_cast<std::uint64_t>(static_cast<std::uint32_t>(reuse.request_id));
  event.header.status_code = std::max(reuse.status_code, 0);
  event.header.decoded_body_length = std::max<std::int64_t>(reuse.decoded_body_length, 0);
  event.header.scheme_class = static_cast<std::uint8_t>(scheme_class);
  // The loaded resource names the request that filled it. Static data had
  // none, and ID 0 is also what a response no request set carries.
  const bool source_named = !reuse.static_data && reuse.source_request_id > 0;
  if (source_named) {
    event.header.initiator_process_id = event.header.process_id;
    event.header.initiator_request_id = static_cast<std::uint32_t>(reuse.source_request_id);
  }
  event.header.payload_size = kNativeMemoryCacheReusePayloadSize;
  event.inline_payload = EncodeNativeMemoryCacheReusePayload(reuse.resource_type, reuse.static_data,
                                                             reuse.host, source_named);
  if (EmitStatus(event, config_generation) != NativeProbeEmitStatus::kAdmitted ||
      !admission.capture_request_content) {
    return;
  }
  NativeRendererRequest row;
  row.session_id = session_id;
  row.initiated_sequence = event.header.sequence_number;
  row.initiated_time_ns = monotonic_time_ns;
  row.frame_id = event.header.frame_id;
  row.thread_id = event.header.thread_id;
  row.request_id = static_cast<std::uint32_t>(event.header.request_id);
  row.scheme_class = scheme_class;
  EmitRendererTarget(row, reuse.target, reuse.target_length, reuse.port, config_generation,
                     reuse.host);
}

void NativeProbeSink::NoteVmDispatchLoss(const std::uint64_t generation,
                                         const std::uint64_t session_id,
                                         const std::uint64_t monotonic_time_ns,
                                         const std::uint64_t frame_id,
                                         const std::uint32_t process_id,
                                         const std::uint32_t thread_id,
                                         const std::uint64_t interpreter_artifact_id) noexcept {
  const std::uint64_t previous_artifact =
      dispatch_loss_artifact_id_.load(std::memory_order_relaxed);
  if (previous_artifact != 0 && previous_artifact != interpreter_artifact_id &&
      dispatch_loss_dropped_.load(std::memory_order_relaxed) >
          dispatch_loss_reported_.load(std::memory_order_relaxed)) {
    PublishVmDispatchBudgetGap();
  }
  dispatch_loss_generation_.store(generation, std::memory_order_relaxed);
  dispatch_loss_session_id_.store(session_id, std::memory_order_relaxed);
  dispatch_loss_time_ns_.store(monotonic_time_ns, std::memory_order_relaxed);
  dispatch_loss_frame_id_.store(frame_id, std::memory_order_relaxed);
  dispatch_loss_process_id_.store(process_id, std::memory_order_relaxed);
  dispatch_loss_thread_id_.store(thread_id, std::memory_order_relaxed);
  dispatch_loss_artifact_id_.store(interpreter_artifact_id, std::memory_order_relaxed);
  std::uint64_t dropped = dispatch_loss_dropped_.load(std::memory_order_relaxed);
  while (dropped != std::numeric_limits<std::uint64_t>::max() &&
         !dispatch_loss_dropped_.compare_exchange_weak(dropped, dropped + 1,
                                                       std::memory_order_relaxed)) {
  }
  SayStepsHeld();
}

NativeProbeEmitStatus NativeProbeSink::EmitStatus(const NativeProbeEvent& event,
                                                  const std::uint64_t generation) noexcept {
  const auto status = EmitOne(event, generation);
  if (status == NativeProbeEmitStatus::kAdmitted && g_held_records.Any()) [[unlikely]] {
    PublishHeldRecords(generation);
  }
  return status;
}

NativeProbeSink::RecordFate NativeProbeSink::EmitOrHold(const NativeProbeEvent& event,
                                                        const std::uint64_t generation) noexcept {
  switch (EmitStatus(event, generation)) {
    case NativeProbeEmitStatus::kAdmitted:
      return RecordFate::kStored;
    case NativeProbeEmitStatus::kQueueFull:
      if (!g_held_records.Hold(event, generation))
        return RecordFate::kLost;
      SayReasonsHeld();
      return RecordFate::kHeld;
    case NativeProbeEmitStatus::kRejected:
      break;
  }
  return RecordFate::kLost;
}

NativeProbeEmitStatus NativeProbeSink::EmitOne(const NativeProbeEvent& event,
                                               const std::uint64_t generation) const noexcept {
  // Number 0 is a record the numbering refused (the stream ended and no
  // successor is bound yet): it is in no stream, so nothing counts it.
  if (event.header.sequence_number == 0) {
    return NativeProbeEmitStatus::kRejected;
  }
  const auto emitter = emitter_.load(std::memory_order_acquire);
  if (emitter && CanAdmitEvent(event, generation)) {
    return emitter(event, generation);
  }
  // It took a number and goes no further: its stream counts it.
  next_sequence_.NoteUnadmitted();
  return NativeProbeEmitStatus::kRejected;
}

void NativeProbeSink::PublishVmDispatchBudgetGap() noexcept {
  if (!emitter_.load(std::memory_order_acquire)) {
    return;
  }
  // EmitEvent publishes pending losses before a normal event. The gap emit
  // re-enters EmitEvent, which must not publish again on this thread.
  thread_local bool publishing = false;
  if (publishing) {
    return;
  }
  publishing = true;
  struct ClearPublish {
    ~ClearPublish() { publishing = false; }
  } clear;
  const NativeSayHeldAfter say([this] { SayStepsHeld(); });

  for (int attempt = 0; attempt < 4; ++attempt) {
    const std::uint64_t generation = dispatch_loss_generation_.load(std::memory_order_relaxed);
    const std::uint64_t dropped = dispatch_loss_dropped_.load(std::memory_order_relaxed);
    std::uint64_t reported = dispatch_loss_reported_.load(std::memory_order_relaxed);
    if (generation == 0 || (generation & 1U) != 0 || dropped <= reported) {
      return;
    }
    if (!dispatch_loss_reported_.compare_exchange_strong(reported, dropped,
                                                         std::memory_order_relaxed)) {
      continue;
    }
    const std::uint64_t weight = dropped - reported;
    NativeProbeEvent reference{};
    reference.header.category = NativeProbeCategory::kVm;
    reference.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
    reference.header.monotonic_time_ns = dispatch_loss_time_ns_.load(std::memory_order_relaxed);
    reference.header.session_id = dispatch_loss_session_id_.load(std::memory_order_relaxed);
    reference.header.process_id = dispatch_loss_process_id_.load(std::memory_order_relaxed);
    reference.header.thread_id = dispatch_loss_thread_id_.load(std::memory_order_relaxed);
    reference.header.frame_id = dispatch_loss_frame_id_.load(std::memory_order_relaxed);
    NativeProbeEvent gap = MakeNativeProbeGapEvent(reference, weight);
    gap.header.frame_id = reference.header.frame_id;
    gap.header.artifact_id = dispatch_loss_artifact_id_.load(std::memory_order_relaxed);
    const NativeProbeEmitStatus status = EmitStatus(gap, generation);
    if (status == NativeProbeEmitStatus::kAdmitted) {
      continue;
    }
    if (status == NativeProbeEmitStatus::kQueueFull) {
      // TryPush already added this weight to DroppedCount. Keeping the claim
      // avoids a second budget gap for the same observations.
      return;
    }
    std::uint64_t claimed = dropped;
    static_cast<void>(dispatch_loss_reported_.compare_exchange_strong(claimed, reported,
                                                                      std::memory_order_relaxed));
    return;
  }
}

void NativeProbeSink::RecordVmDispatchSample(const NativeVmDispatchSamplePayload& sample) noexcept {
  if (!IsEmittableVmDispatchSample(sample) || !emitter_.load(std::memory_order_acquire)) {
    return;
  }
  const std::uint64_t config_generation = config_generation_.load(std::memory_order_acquire);
  if ((config_generation & 1U) != 0) {
    return;
  }
  const std::uint64_t monotonic_time_ns = MonotonicTimeNs();
  const std::uint64_t category_mask = category_mask_.load(std::memory_order_relaxed);
  const std::uint64_t sampling_ends_ns = dispatch_sampling_ends_ns_.load(std::memory_order_relaxed);
  const std::uint64_t session_id = session_id_.load(std::memory_order_relaxed);
  const NativeRendererProbeEmitter emitter = emitter_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  if (config_generation_.load(std::memory_order_acquire) != config_generation || !emitter ||
      session_id == 0 || (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kVm)) == 0 ||
      monotonic_time_ns >= sampling_ends_ns) {
    return;
  }

  const NativeProbeFrameIdProvider frame_id_provider =
      frame_id_provider_.load(std::memory_order_relaxed);
  const std::uint64_t frame_id = frame_id_provider ? frame_id_provider() : 0;
  const auto process_id = static_cast<std::uint32_t>(NativeOsProcessId());
  const auto thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  const auto note_loss = [&]() {
    NoteVmDispatchLoss(config_generation, session_id, monotonic_time_ns, frame_id, process_id,
                       thread_id, sample.interpreter_artifact_id);
  };

  const std::uint32_t recorded = dispatch_sample_budget_.TryReserve(config_generation);
  if (recorded >= kNativeVmDispatchSampleBudget) {
    note_loss();
    return;
  }

  NativeProbeEvent event;
  if (PrepareVmDispatchProbeEvent(sample, recorded, 0, monotonic_time_ns, session_id, process_id,
                                  thread_id, frame_id,
                                  event) != NativeVmDispatchPrepareStatus::kReady) {
    dispatch_sample_budget_.Release(recorded, config_generation);
    return;
  }
  // Flush an earlier rejected emit before this sample takes a sequence, so the
  // gap is queued first and its sequence stays below this sample.
  PublishVmDispatchBudgetGap();
  event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  switch (EmitStatus(event, config_generation)) {
    case NativeProbeEmitStatus::kAdmitted:
      return;
    case NativeProbeEmitStatus::kQueueFull:
      // The ring counted this sample. Return the budget slot so a later
      // observation can use it after the queue drains.
      dispatch_sample_budget_.Release(recorded, config_generation);
      return;
    case NativeProbeEmitStatus::kRejected:
      dispatch_sample_budget_.Release(recorded, config_generation);
      note_loss();
      return;
  }
}

bool NativeProbeSink::SnapshotVmAdmission(VmAdmission& admission) const noexcept {
  admission = {};
  const std::uint64_t generation = config_generation_.load(std::memory_order_acquire);
  if (generation == 0 || (generation & 1U) != 0 || !emitter_.load(std::memory_order_acquire)) {
    return false;
  }
  const std::uint64_t monotonic_time_ns = MonotonicTimeNs();
  const std::uint64_t category_mask = category_mask_.load(std::memory_order_relaxed);
  const std::uint64_t expires_at_monotonic_ns =
      expires_at_monotonic_ns_.load(std::memory_order_relaxed);
  const std::uint64_t session_id = session_id_.load(std::memory_order_relaxed);
  const NativeRendererProbeEmitter emitter = emitter_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  if (config_generation_.load(std::memory_order_acquire) != generation || emitter == nullptr ||
      session_id == 0 || (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kVm)) == 0 ||
      monotonic_time_ns >= expires_at_monotonic_ns) {
    return false;
  }
  const NativeProbeFrameIdProvider frame_id_provider =
      frame_id_provider_.load(std::memory_order_relaxed);
  admission.generation = generation;
  admission.session_id = session_id;
  admission.monotonic_time_ns = monotonic_time_ns;
  admission.frame_id = frame_id_provider ? frame_id_provider() : 0;
  admission.process_id = static_cast<std::uint32_t>(NativeOsProcessId());
  admission.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  return true;
}

void NativeProbeSink::DisableOwnedRegisterSampling() noexcept {
  owned_register_sampling_.store(0, std::memory_order_release);
}

bool NativeProbeSink::EnableOwnedRegisterSampling(
    const OwnedRegisterSamplePolicy& policy) noexcept {
  if (policy.finding_id == 0 || policy.investigation_id == 0 ||
      policy.interpreter_artifact_id == 0 || policy.bytecode_artifact_id == 0) {
    return false;
  }
  VmAdmission admission;
  if (!SnapshotVmAdmission(admission)) {
    return false;
  }
  owned_register_finding_id_.store(policy.finding_id, std::memory_order_relaxed);
  owned_register_investigation_id_.store(policy.investigation_id, std::memory_order_relaxed);
  owned_register_interpreter_id_.store(policy.interpreter_artifact_id, std::memory_order_relaxed);
  owned_register_bytecode_id_.store(policy.bytecode_artifact_id, std::memory_order_relaxed);
  owned_register_sampling_.store(1, std::memory_order_release);
  return true;
}

void NativeProbeSink::IngestOwnedRegisterInvocation(const std::uint64_t invocation_id) noexcept {
  if (owned_register_sampling_.load(std::memory_order_acquire) == 0 || invocation_id == 0) {
    return;
  }
  VmAdmission admission;
  if (!SnapshotVmAdmission(admission)) {
    return;
  }
  constexpr std::string_view kLabel = "owned-register-v1";
  constexpr std::uint16_t kLabelSize = kLabel.size();
  static_assert(kLabelSize <= kNativeVmFindingLabelCapacity);
  NativeVmFindingPayload payload{};
  payload.kind = NativeVmFindingKind::kInvocation;
  payload.host_runtime = NativeVmHostRuntime::kUnknown;
  payload.confidence = NativeVmFindingConfidence::kObserved;
  payload.flags = static_cast<std::uint8_t>(NativeVmFindingFlag::kDynamic);
  payload.label_size = kLabelSize;
  payload.finding_id = owned_register_finding_id_.load(std::memory_order_relaxed);
  payload.investigation_id = owned_register_investigation_id_.load(std::memory_order_relaxed);
  payload.subject_id = invocation_id;
  payload.related_subject_id = owned_register_bytecode_id_.load(std::memory_order_relaxed);
  for (std::uint16_t index = 0; index < kLabelSize; ++index) {
    payload.label[index] = kLabel[index];
  }
  NativeProbeEvent event{};
  event.header.protocol_version = kNativeProbeProtocolVersion;
  event.header.header_size = sizeof(NativeProbeHeader);
  event.header.category = NativeProbeCategory::kVm;
  event.header.type = NativeProbeType::kVmFinding;
  event.header.payload_size = sizeof(NativeVmFindingPayload);
  event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  event.header.monotonic_time_ns = admission.monotonic_time_ns;
  event.header.session_id = admission.session_id;
  event.header.process_id = admission.process_id;
  event.header.thread_id = admission.thread_id;
  event.header.frame_id = admission.frame_id;
  event.header.artifact_id = owned_register_interpreter_id_.load(std::memory_order_relaxed);
  static_assert(sizeof(payload) <= kNativeProbeInlinePayloadSize);
  const auto payload_bytes = std::bit_cast<std::array<std::byte, sizeof(payload)>>(payload);
  std::ranges::copy(payload_bytes, event.inline_payload.begin());
  static_cast<void>(EmitStatus(event, admission.generation));
}

void NativeProbeSink::IngestOwnedRegisterStep(const std::uint32_t instruction_pointer,
                                              const std::uint32_t opcode,
                                              const std::uint8_t operand_count,
                                              const std::uint32_t sample_index) noexcept {
  if (owned_register_sampling_.load(std::memory_order_acquire) == 0) {
    return;
  }
  NativeVmDispatchSamplePayload sample{};
  sample.instruction_pointer = instruction_pointer;
  sample.opcode = opcode;
  sample.handler_index = opcode;
  sample.sample_index = sample_index;
  sample.operand_count = operand_count;
  sample.finding_id = owned_register_finding_id_.load(std::memory_order_relaxed);
  sample.investigation_id = owned_register_investigation_id_.load(std::memory_order_relaxed);
  sample.interpreter_artifact_id = owned_register_interpreter_id_.load(std::memory_order_relaxed);
  sample.bytecode_artifact_id = owned_register_bytecode_id_.load(std::memory_order_relaxed);
  RecordVmDispatchSample(sample);
}

void NativeProbeSink::DisablePageGuestSampling() noexcept {
  javascript_switch_sampling_.store(0, std::memory_order_release);
  wasm_br_table_sampling_.store(0, std::memory_order_release);
}

bool NativeProbeSink::EnableJavaScriptSwitchSampling(const PageGuestSamplePolicy& policy) noexcept {
  if (policy.finding_id == 0 || policy.investigation_id == 0 ||
      policy.interpreter_artifact_id == 0 || policy.bytecode_artifact_id == 0) {
    return false;
  }
  VmAdmission admission;
  if (!SnapshotVmAdmission(admission)) {
    return false;
  }
  javascript_switch_finding_id_.store(policy.finding_id, std::memory_order_relaxed);
  javascript_switch_investigation_id_.store(policy.investigation_id, std::memory_order_relaxed);
  javascript_switch_interpreter_id_.store(policy.interpreter_artifact_id,
                                          std::memory_order_relaxed);
  javascript_switch_bytecode_id_.store(policy.bytecode_artifact_id, std::memory_order_relaxed);
  javascript_switch_sampling_.store(1, std::memory_order_release);
  return true;
}

bool NativeProbeSink::EnableWasmBrTableSampling(const PageGuestSamplePolicy& policy) noexcept {
  if (policy.finding_id == 0 || policy.investigation_id == 0 ||
      policy.interpreter_artifact_id == 0 || policy.bytecode_artifact_id == 0) {
    return false;
  }
  VmAdmission admission;
  if (!SnapshotVmAdmission(admission)) {
    return false;
  }
  wasm_br_table_finding_id_.store(policy.finding_id, std::memory_order_relaxed);
  wasm_br_table_investigation_id_.store(policy.investigation_id, std::memory_order_relaxed);
  wasm_br_table_interpreter_id_.store(policy.interpreter_artifact_id, std::memory_order_relaxed);
  wasm_br_table_bytecode_id_.store(policy.bytecode_artifact_id, std::memory_order_relaxed);
  wasm_br_table_sampling_.store(1, std::memory_order_release);
  return true;
}

void NativeProbeSink::EmitPageGuestInvocation(const std::string_view label,
                                              const NativeVmHostRuntime host_runtime,
                                              const PageGuestIds ids,
                                              const std::uint64_t invocation_id,
                                              const VmAdmission& admission) noexcept {
  NativeVmFindingPayload payload{};
  payload.kind = NativeVmFindingKind::kInvocation;
  payload.host_runtime = host_runtime;
  payload.confidence = NativeVmFindingConfidence::kObserved;
  payload.flags = static_cast<std::uint8_t>(NativeVmFindingFlag::kDynamic);
  payload.label_size = static_cast<std::uint16_t>(label.size());
  payload.finding_id = ids.finding_id;
  payload.investigation_id = ids.investigation_id;
  payload.subject_id = invocation_id;
  payload.related_subject_id = ids.bytecode_artifact_id;
  for (std::size_t index = 0; index < label.size(); ++index) {
    payload.label[index] = label[index];
  }
  NativeProbeEvent event{};
  event.header.protocol_version = kNativeProbeProtocolVersion;
  event.header.header_size = sizeof(NativeProbeHeader);
  event.header.category = NativeProbeCategory::kVm;
  event.header.type = NativeProbeType::kVmFinding;
  event.header.payload_size = sizeof(NativeVmFindingPayload);
  event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  event.header.monotonic_time_ns = admission.monotonic_time_ns;
  event.header.session_id = admission.session_id;
  event.header.process_id = admission.process_id;
  event.header.thread_id = admission.thread_id;
  event.header.frame_id = admission.frame_id;
  event.header.artifact_id = ids.interpreter_artifact_id;
  static_assert(sizeof(payload) <= kNativeProbeInlinePayloadSize);
  const auto payload_bytes = std::bit_cast<std::array<std::byte, sizeof(payload)>>(payload);
  std::ranges::copy(payload_bytes, event.inline_payload.begin());
  static_cast<void>(EmitStatus(event, admission.generation));
}

void NativeProbeSink::EmitPageGuestStep(const PageGuestIds ids,
                                        const std::uint32_t instruction_pointer,
                                        const std::uint32_t opcode,
                                        const std::uint8_t operand_count,
                                        const std::uint32_t sample_index) noexcept {
  NativeVmDispatchSamplePayload sample{};
  sample.instruction_pointer = instruction_pointer;
  sample.opcode = opcode;
  sample.handler_index = opcode;
  sample.sample_index = sample_index;
  sample.operand_count = operand_count;
  sample.finding_id = ids.finding_id;
  sample.investigation_id = ids.investigation_id;
  sample.interpreter_artifact_id = ids.interpreter_artifact_id;
  sample.bytecode_artifact_id = ids.bytecode_artifact_id;
  RecordVmDispatchSample(sample);
}

void NativeProbeSink::ObservePageGuest(const bool javascript,
                                       const std::span<const std::uint8_t> bytes) noexcept {
  const std::uint8_t enabled = (javascript ? javascript_switch_sampling_ : wasm_br_table_sampling_)
                                   .load(std::memory_order_acquire);
  if (enabled == 0) {
    return;
  }
  VmAdmission admission;
  if (!SnapshotVmAdmission(admission) ||
      admission.monotonic_time_ns >= dispatch_sampling_ends_ns_.load(std::memory_order_relaxed)) {
    return;
  }
  const PageGuestWalk walk =
      javascript ? WalkJavaScriptSwitchDispatch(bytes) : WalkWasmBrTableDispatch(bytes);
  if (walk.submitted == 0) {
    return;
  }
  const std::uint64_t invocation_id =
      page_guest_invocation_.fetch_add(1, std::memory_order_relaxed);
  if (invocation_id == 0) {
    return;
  }
  const PageGuestIds ids =
      javascript ? PageGuestIds{javascript_switch_finding_id_.load(std::memory_order_relaxed),
                                javascript_switch_investigation_id_.load(std::memory_order_relaxed),
                                javascript_switch_interpreter_id_.load(std::memory_order_relaxed),
                                javascript_switch_bytecode_id_.load(std::memory_order_relaxed)}
                 : PageGuestIds{wasm_br_table_finding_id_.load(std::memory_order_relaxed),
                                wasm_br_table_investigation_id_.load(std::memory_order_relaxed),
                                wasm_br_table_interpreter_id_.load(std::memory_order_relaxed),
                                wasm_br_table_bytecode_id_.load(std::memory_order_relaxed)};
  constexpr std::string_view kJavaScriptLabel = "javascript-switch-dispatch-v1";
  constexpr std::string_view kWasmLabel = "wasm-br-table-dispatch-v1";
  static_assert(kJavaScriptLabel.size() <= kNativeVmFindingLabelCapacity);
  static_assert(kWasmLabel.size() <= kNativeVmFindingLabelCapacity);
  EmitPageGuestInvocation(
      javascript ? kJavaScriptLabel : kWasmLabel,
      javascript ? NativeVmHostRuntime::kJavaScript : NativeVmHostRuntime::kWebAssembly, ids,
      invocation_id, admission);
  for (std::uint32_t index = 0; index < walk.submitted; ++index) {
    const PageGuestStep& step = walk.steps[index];
    EmitPageGuestStep(ids, step.instruction_pointer, step.opcode, step.operand_count, index);
  }
  if (walk.truncated) {
    NoteVmDispatchLoss(admission.generation, admission.session_id, admission.monotonic_time_ns,
                       admission.frame_id, admission.process_id, admission.thread_id,
                       ids.interpreter_artifact_id);
  }
}

void NativeProbeSink::ObserveCapturedJavaScriptSwitchProgram(
    const std::span<const std::uint8_t> program) noexcept {
  ObservePageGuest(true, program);
}

void IngestOwnedRegisterInvocationThunk(const std::uint64_t invocation_id,
                                        void* const sink) noexcept {
  if (sink == nullptr) {
    return;
  }
  static_cast<NativeProbeSink*>(sink)->IngestOwnedRegisterInvocation(invocation_id);
}

void IngestOwnedRegisterStepThunk(const std::uint32_t instruction_pointer,
                                  const std::uint32_t opcode,
                                  const std::uint8_t operand_count,
                                  const std::uint32_t sample_index,
                                  void* const sink) noexcept {
  if (sink == nullptr) {
    return;
  }
  static_cast<NativeProbeSink*>(sink)->IngestOwnedRegisterStep(instruction_pointer, opcode,
                                                               operand_count, sample_index);
}

// High half is the admission tag. Low half is the count. One CAS commits both.
constexpr std::uint64_t WasmOverflowOmittedWord(const std::uint64_t generation,
                                                const std::uint32_t count) noexcept {
  return (static_cast<std::uint64_t>(static_cast<std::uint32_t>(generation)) << 32) | count;
}

// Generations and budget epochs only grow, so a scope installed for a later
// one belongs to a newer window. Wasm records can come from more than one
// thread (the sink does not require the main thread), and a producer can
// stop between its epoch check and the scope installation while another
// thread turns the window over and counts refusals. That stale producer must
// not replace the newer scope: its zero count would erase the newer window's.
constexpr bool IsNewerWasmOverflowScope(const std::uint64_t installed_generation,
                                        const std::uint64_t installed_epoch,
                                        const std::uint64_t generation,
                                        const std::uint64_t epoch) noexcept {
  return installed_generation > generation ||
         (installed_generation == generation && installed_epoch > epoch);
}

void NativeProbeSink::RememberNativeWasmOverflowScope(NativeWasmOverflowAccount& account,
                                                      const VmAdmission& admission,
                                                      const std::uint64_t budget_epoch) noexcept {
  const auto published = account.scope_sequence.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  if ((published & 1U) == 0 &&
      account.generation.load(std::memory_order_relaxed) == admission.generation &&
      account.epoch.load(std::memory_order_relaxed) == budget_epoch) {
    std::atomic_thread_fence(std::memory_order_acquire);
    if (account.scope_sequence.load(std::memory_order_relaxed) == published)
      return;
  }
  // One writer fills every field. A newer admission waits rather than
  // storing into the same snapshot. The even sequence publishes that writer's
  // frame, thread, and time together with a zero count tagged for its epoch.
  std::uint64_t held = 0;
  if (!account.writing.compare_exchange_strong(held, 1, std::memory_order_acq_rel)) {
    return;
  }
  const auto current = account.scope_sequence.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  const auto installed_generation = account.generation.load(std::memory_order_relaxed);
  const auto installed_epoch = account.epoch.load(std::memory_order_relaxed);
  // Only writers change the scope and this one holds `writing`, so an even
  // sequence here is a complete scope: a newer one stays.
  if ((current & 1U) == 0 && IsNewerWasmOverflowScope(installed_generation, installed_epoch,
                                                      admission.generation, budget_epoch)) {
    account.writing.store(0, std::memory_order_release);
    return;
  }
  if ((current & 1U) != 0 || installed_generation != admission.generation ||
      installed_epoch != budget_epoch) {
    const auto sequence = account.scope_sequence.load(std::memory_order_relaxed);
    // An odd sequence here means a previous writer stopped before publishing.
    // Step from the last even value so this publish ends even.
    const auto even = sequence & ~std::uint64_t{1};
    account.scope_sequence.store(even + 1, std::memory_order_relaxed);
    std::atomic_thread_fence(std::memory_order_release);
    account.session_id.store(admission.session_id, std::memory_order_relaxed);
    account.monotonic_time_ns.store(admission.monotonic_time_ns, std::memory_order_relaxed);
    account.frame_id.store(admission.frame_id, std::memory_order_relaxed);
    account.process_id.store(admission.process_id, std::memory_order_relaxed);
    account.thread_id.store(admission.thread_id, std::memory_order_relaxed);
    account.omitted.store(WasmOverflowOmittedWord(budget_epoch, 0), std::memory_order_relaxed);
    std::atomic_thread_fence(std::memory_order_release);
    account.epoch.store(budget_epoch, std::memory_order_relaxed);
    account.generation.store(admission.generation, std::memory_order_relaxed);
    std::atomic_thread_fence(std::memory_order_release);
    account.scope_sequence.store(even + 2, std::memory_order_relaxed);
  }
  account.writing.store(0, std::memory_order_release);
}

bool NativeProbeSink::NoteNativeWasmOverflowOmitted(NativeWasmOverflowAccount& account,
                                                    const VmAdmission& admission,
                                                    const std::uint64_t budget_epoch,
                                                    std::atomic<std::uint64_t>& capped) noexcept {
  // The count is not incremented until this admission's scope is visible and
  // the counter word is tagged with its budget epoch. A torn or older tag is
  // left alone, so a reset cannot add this execution to the next epoch.
  const auto tag = static_cast<std::uint32_t>(budget_epoch);
  for (int attempt = 0; attempt < 64; ++attempt) {
    const auto sequence = account.scope_sequence.load(std::memory_order_relaxed);
    std::atomic_thread_fence(std::memory_order_acquire);
    const auto installed_generation = account.generation.load(std::memory_order_relaxed);
    const auto installed_epoch = account.epoch.load(std::memory_order_relaxed);
    if ((sequence & 1U) != 0 || installed_generation != admission.generation ||
        installed_epoch != budget_epoch) {
      // A newer window owns the account: this execution raced the turnover
      // and stays uncounted, which the omitted count, a lower bound, allows.
      if ((sequence & 1U) == 0 && IsNewerWasmOverflowScope(installed_generation, installed_epoch,
                                                           admission.generation, budget_epoch)) {
        std::atomic_thread_fence(std::memory_order_acquire);
        if (account.scope_sequence.load(std::memory_order_relaxed) == sequence)
          return false;
        continue;
      }
      RememberNativeWasmOverflowScope(account, admission, budget_epoch);
      continue;
    }
    auto word = account.omitted.load(std::memory_order_acquire);
    std::atomic_thread_fence(std::memory_order_acquire);
    if (account.scope_sequence.load(std::memory_order_relaxed) != sequence)
      continue;
    if (static_cast<std::uint32_t>(word >> 32) != tag)
      continue;
    const auto count = static_cast<std::uint32_t>(word);
    if (count == std::numeric_limits<std::uint32_t>::max()) {
      auto previous = capped.load(std::memory_order_acquire);
      while (previous < budget_epoch &&
             !capped.compare_exchange_weak(previous, budget_epoch, std::memory_order_acq_rel)) {
      }
      return false;
    }
    const auto next = WasmOverflowOmittedWord(budget_epoch, count + 1);
    if (!account.omitted.compare_exchange_weak(word, next, std::memory_order_acq_rel))
      continue;
    if (count == 0)
      SayStepsHeld();
    // Saturation stops the hook so the count cannot wrap to zero. The stored
    // value is the budget epoch, so a later reset re-enables the stream.
    if (count + 1 == std::numeric_limits<std::uint32_t>::max()) {
      auto previous = capped.load(std::memory_order_acquire);
      while (previous < budget_epoch &&
             !capped.compare_exchange_weak(previous, budget_epoch, std::memory_order_acq_rel)) {
      }
    }
    return true;
  }
  return false;
}

void NativeProbeSink::SetNativeWasmSkips(const NativeWasmSkipControl& br_table,
                                         const NativeWasmSkipControl& call_indirect,
                                         const NativeWasmTimer window_end,
                                         const NativeWasmTimer sampling_end) noexcept {
  const auto complete = [](const NativeWasmSkipControl& control) {
    return control.skip_site && std::ranges::all_of(control.windows, [](const auto* const window) {
             return window != nullptr;
           });
  };
  if (!complete(br_table) || !complete(call_indirect) || !window_end || !sampling_end ||
      native_wasm_window_end_.load(std::memory_order_acquire))
    return;
  native_wasm_skips_.control = br_table;
  native_wasm_indirect_skips_.control = call_indirect;
  native_wasm_sampling_end_.store(sampling_end, std::memory_order_relaxed);
  native_wasm_window_end_.store(window_end, std::memory_order_release);
  // Set before the first session: until it starts nobody observes.
  if (session_id_.load(std::memory_order_acquire) == 0)
    SetNativeWasmObserved(false);
}

void NativeProbeSink::SkipNativeWasmSite(NativeWasmSkips& skips,
                                         const VmAdmission& admission,
                                         const std::uint64_t budget_epoch,
                                         const NativeWasmOmission reason) noexcept {
  const auto window_end = native_wasm_window_end_.load(std::memory_order_acquire);
  if (!window_end)
    return;
  switch (reason) {
    case NativeWasmOmission::kBudget:
    case NativeWasmOmission::kFiltered:
    case NativeWasmOmission::kFunctionBudget:
      break;
    case NativeWasmOmission::kSiteBudget:
      // The function's own cap can fill later in the window, and its gap has
      // another name.
      if (native_wasm_budget_policy_.samples_per_function != 0)
        return;
      break;
    case NativeWasmOmission::kInput:
    case NativeWasmOmission::kModuleBacklog:
      return;  // The next execution of the site may be kept.
  }
  constexpr auto kGroup = NativeWasmSkipGroup::kDocument;
  auto* const shared = skips.control.windows[static_cast<std::size_t>(kGroup)];
  if (shared->load(std::memory_order_acquire) == 0) {
    auto armed = native_wasm_skip_armed_epoch_.load(std::memory_order_acquire);
    if (armed > budget_epoch)
      return;
    if (armed < budget_epoch && native_wasm_skip_armed_epoch_.compare_exchange_strong(
                                    armed, budget_epoch, std::memory_order_acq_rel)) {
      const auto now = MonotonicTimeNs();
      const auto ends = std::min(native_wasm_window_started_ns_.load(std::memory_order_acquire) +
                                     kNativeWasmSampleWindowNs,
                                 native_wasm_sampling_ends_ns_.load(std::memory_order_relaxed));
      window_end(budget_epoch, ends > now ? ends - now : 0);
    }
    if (skips.epoch.load(std::memory_order_acquire) != budget_epoch) {
      // Skips that arrived after their own window closed belong to none, and so
      // do those of the time between two sessions.
      if (const auto* const skipped = skips.skipped.load(std::memory_order_acquire))
        skips.counted.store(skipped->load(std::memory_order_relaxed), std::memory_order_relaxed);
      skips.epoch.store(budget_epoch, std::memory_order_release);
    }
    const auto window = native_wasm_skip_next_window_.fetch_add(1, std::memory_order_relaxed);
    if (window > std::numeric_limits<std::uint32_t>::max())
      return;
    shared->store(window << 32, std::memory_order_seq_cst);
    // Whoever ends the window or the configuration changes one of these before
    // it stores 0, so either the change is seen here or that 0 comes later.
    if (native_wasm_skip_ended_epoch_.load(std::memory_order_seq_cst) >= budget_epoch ||
        native_wasm_budget_epoch_.load(std::memory_order_seq_cst) != budget_epoch ||
        config_generation_.load(std::memory_order_seq_cst) != admission.generation) {
      CloseNativeWasmSkips(skips);
      return;
    }
  }
  const auto* const skipped = skips.control.skip_site(kGroup);
  // The first skip of the document's isolate. What it counted before is none
  // of this window's.
  if (skipped && skips.skipped.load(std::memory_order_acquire) != skipped) {
    skips.counted.store(skipped->load(std::memory_order_relaxed), std::memory_order_relaxed);
    skips.skipped.store(skipped, std::memory_order_release);
  }
}

void NativeProbeSink::SkipNativeWasmScope(const bool call_indirect,
                                          const NativeWasmScopeGap gap,
                                          const std::uint64_t generation) noexcept {
  if (!native_wasm_window_end_.load(std::memory_order_acquire) ||
      (gap != NativeWasmScopeGap::kWorker && gap != NativeWasmScopeGap::kWorklet))
    return;
  // One gap covers every worker of this process for this configuration, so
  // one window does too. A worklet has its own gap.
  const auto group = gap == NativeWasmScopeGap::kWorker ? NativeWasmSkipGroup::kWorker
                                                        : NativeWasmSkipGroup::kWorklet;
  const auto& control = (call_indirect ? native_wasm_indirect_skips_ : native_wasm_skips_).control;
  auto* const shared = control.windows[static_cast<std::size_t>(group)];
  std::uint64_t seen = shared->load(std::memory_order_acquire);
  if (seen == 0) {
    const auto next = native_wasm_skip_next_window_.fetch_add(1, std::memory_order_relaxed);
    if (next > std::numeric_limits<std::uint32_t>::max())
      return;
    std::uint64_t window = next << 32;
    // Another worker may open it first.
    shared->compare_exchange_strong(seen, window, std::memory_order_seq_cst);
    // SetEmitters turns the generation odd before it closes every window, so
    // either that is seen here or its store comes later.
    if (config_generation_.load(std::memory_order_seq_cst) != generation) {
      shared->compare_exchange_strong(window, 0, std::memory_order_seq_cst);
      return;
    }
  }
  static_cast<void>(control.skip_site(group));
}

void NativeProbeSink::SetNativeWasmObserved(const bool observed) noexcept {
  if (!native_wasm_window_end_.load(std::memory_order_acquire))
    return;
  for (const NativeWasmSkips* const skips : {&native_wasm_skips_, &native_wasm_indirect_skips_}) {
    for (auto* const window : skips->control.windows)
      window->store(observed ? 0 : kNativeWasmUnobserved, std::memory_order_seq_cst);
  }
}

// static
void NativeProbeSink::CloseNativeWasmSkips(NativeWasmSkips& skips) noexcept {
  auto* const window =
      skips.control.windows[static_cast<std::size_t>(NativeWasmSkipGroup::kDocument)];
  if (!window)
    return;
  // Between sessions the timer of the last one has nothing to end.
  auto open = window->load(std::memory_order_seq_cst);
  while (open != 0 && open != kNativeWasmUnobserved &&
         !window->compare_exchange_weak(open, 0, std::memory_order_seq_cst)) {
  }
}

void NativeProbeSink::CloseNativeWasmSkips() noexcept {
  if (!native_wasm_window_end_.load(std::memory_order_acquire))
    return;
  CloseNativeWasmSkips(native_wasm_skips_);
  CloseNativeWasmSkips(native_wasm_indirect_skips_);
}

void NativeProbeSink::EndNativeWasmSkips(const std::uint64_t budget_epoch) noexcept {
  auto ended = native_wasm_skip_ended_epoch_.load(std::memory_order_seq_cst);
  while (ended < budget_epoch && !native_wasm_skip_ended_epoch_.compare_exchange_weak(
                                     ended, budget_epoch, std::memory_order_seq_cst)) {
  }
  // Ending a newer window's skips too costs its instructions one call each.
  CloseNativeWasmSkips();
}

void NativeProbeSink::EndCountedSampling(const std::uint64_t generation) noexcept {
  const auto now = MonotonicTimeNs();
  const auto end = [&](std::atomic<std::uint64_t>& sampling_ends_ns) {
    auto ends = sampling_ends_ns.load(std::memory_order_acquire);
    // The exchange fails if another configuration stored its own end since. The
    // browser asks this only of a session that has none after it.
    return config_generation_.load(std::memory_order_acquire) == generation && now < ends &&
           sampling_ends_ns.compare_exchange_strong(ends, now, std::memory_order_acq_rel);
  };
  static_cast<void>(end(dispatch_sampling_ends_ns_));
  // A session that keeps every Wasm record counts none, so it goes on until its
  // queue closes. Instructions that skip add to the count until they call again.
  if (!native_wasm_every_record_.load(std::memory_order_acquire) &&
      end(native_wasm_sampling_ends_ns_))
    CloseNativeWasmSkips();
}

NativeProbeSink::HeldCounts NativeProbeSink::WriteHeldCounts(
    const std::uint64_t generation) noexcept {
  if (config_generation_.load(std::memory_order_acquire) != generation ||
      MonotonicTimeNs() >= expires_at_monotonic_ns_.load(std::memory_order_relaxed))
    return HeldCounts::kEnded;
  PublishVmDispatchBudgetGap();
  PublishNativeJsInvocationGaps(generation);
  static_cast<void>(PublishHeldRecords(generation));
  return HoldsStepCounts() || HoldsReasons() ? HeldCounts::kHeld : HeldCounts::kWritten;
}

std::uint64_t NativeProbeSink::NextHeldCountsDelayNs() const noexcept {
  constexpr std::uint64_t kLastBeforeLimitNs = 2'000'000;
  const auto now = MonotonicTimeNs();
  const auto expires = expires_at_monotonic_ns_.load(std::memory_order_relaxed);
  const auto left = expires > now ? expires - now : 0;
  return left > kLastBeforeLimitNs
             ? std::min(kNativeWasmFinalCountSettleNs, left - kLastBeforeLimitNs)
             : kNativeWasmFinalCountSettleNs;
}

bool NativeProbeSink::HoldsStepCounts() const noexcept {
  const auto generation = config_generation_.load(std::memory_order_acquire);
  const auto omitted = [&](const NativeWasmOverflowAccount& account) {
    return account.generation.load(std::memory_order_relaxed) == generation &&
           static_cast<std::uint32_t>(account.omitted.load(std::memory_order_acquire)) != 0;
  };
  // A dispatch count that a full ring refused is in the ring's own drop count
  // and is not held any more.
  return omitted(native_wasm_overflow_) || omitted(native_wasm_indirect_overflow_) ||
         (dispatch_loss_generation_.load(std::memory_order_relaxed) == generation &&
          dispatch_loss_dropped_.load(std::memory_order_relaxed) >
              dispatch_loss_reported_.load(std::memory_order_relaxed));
}

bool NativeProbeSink::HoldsReasons() const noexcept {
  // Another thread that writes the gaps has taken the whole stack, and puts back
  // what the ring refused before it is done, so the stack is read again after.
  return g_held_records.Any() || native_invocation_held_.load(std::memory_order_acquire) != 0 ||
         native_invocation_held_writers_.load(std::memory_order_acquire) != 0 ||
         native_invocation_held_.load(std::memory_order_acquire) != 0;
}

void NativeProbeSink::SayStepsHeld() const noexcept {
  next_sequence_.SayHeld(
      NativeHeld::kSteps, [this] { return HoldsStepCounts(); },
      [this] { return IsStillRecording(); });
}

void NativeProbeSink::SayReasonsHeld() const noexcept {
  next_sequence_.SayHeld(
      NativeHeld::kReasons, [this] { return HoldsReasons(); },
      [this] { return IsStillRecording(); });
}

bool NativeProbeSink::IsStillRecording() const noexcept {
  return MonotonicTimeNs() < expires_at_monotonic_ns_.load(std::memory_order_relaxed);
}

void NativeProbeSink::FinishNativeWasmSampling(const std::uint64_t generation) noexcept {
  // Sampling ended a moment ago, so no thread adds to these counts any more.
  if (config_generation_.load(std::memory_order_acquire) != generation ||
      MonotonicTimeNs() < native_wasm_sampling_ends_ns_.load(std::memory_order_relaxed))
    return;
  CloseNativeWasmSkips();
  PublishNativeWasmOverflow(native_wasm_overflow_, native_wasm_skips_,
                            NativeProbeType::kWasmDispatchOverflow);
  PublishNativeWasmOverflow(native_wasm_indirect_overflow_, native_wasm_indirect_skips_,
                            NativeProbeType::kWasmIndirectOverflow);
}

// static
std::uint64_t NativeProbeSink::TakeNativeWasmSkipped(NativeWasmSkips& skips,
                                                     const std::uint64_t budget_epoch) noexcept {
  const auto* const count = skips.skipped.load(std::memory_order_acquire);
  if (!count || skips.epoch.load(std::memory_order_acquire) != budget_epoch)
    return 0;
  const auto skipped = count->load(std::memory_order_relaxed);
  auto counted = skips.counted.load(std::memory_order_relaxed);
  while (counted < skipped) {
    if (skips.counted.compare_exchange_weak(counted, skipped, std::memory_order_relaxed))
      return skipped - counted;
  }
  return 0;
}

void NativeProbeSink::PublishNativeWasmOverflow(NativeWasmOverflowAccount& account,
                                                NativeWasmSkips& skips,
                                                const NativeProbeType type) noexcept {
  // After the record of the count is in the ring, held as one, or refused.
  const NativeSayHeldAfter say([this] { SayStepsHeld(); });
  // One cumulative snapshot of one admission. A record the queue cannot take is
  // held. A late increment after the exchange can be missed. An unstable
  // snapshot stays in place; the next scope installation clears it rather than
  // retagging it. Several snapshots, if a race emits more than one, are not a
  // sum.
  std::uint64_t generation = 0;
  std::uint64_t epoch = 0;
  std::uint64_t session = 0;
  std::uint64_t time = 0;
  std::uint64_t frame = 0;
  std::uint32_t process = 0;
  std::uint32_t thread = 0;
  bool stable = false;
  for (int attempt = 0; attempt < 8 && !stable; ++attempt) {
    const auto sequence = account.scope_sequence.load(std::memory_order_relaxed);
    std::atomic_thread_fence(std::memory_order_acquire);
    if ((sequence & 1U) != 0) {
      continue;
    }
    generation = account.generation.load(std::memory_order_relaxed);
    epoch = account.epoch.load(std::memory_order_relaxed);
    session = account.session_id.load(std::memory_order_relaxed);
    time = account.monotonic_time_ns.load(std::memory_order_relaxed);
    frame = account.frame_id.load(std::memory_order_relaxed);
    process = account.process_id.load(std::memory_order_relaxed);
    thread = account.thread_id.load(std::memory_order_relaxed);
    std::atomic_thread_fence(std::memory_order_acquire);
    stable = account.scope_sequence.load(std::memory_order_relaxed) == sequence;
  }
  if (!stable) {
    // Same scope may be published by a later retirement. The next admission's
    // scope installation clears the word, so this count is not retagged.
    return;
  }
  if (generation == 0 || (generation & 1U) != 0 || epoch < 2 || (epoch & 1U) != 0 || session == 0 ||
      time == 0 || frame == 0 || process == 0 || thread == 0) {
    // No usable scope. Drop the count so a later session cannot claim it.
    account.omitted.store(0, std::memory_order_release);
    return;
  }
  const auto word =
      account.omitted.exchange(WasmOverflowOmittedWord(epoch, 0), std::memory_order_acq_rel);
  if (static_cast<std::uint32_t>(word >> 32) != static_cast<std::uint32_t>(epoch)) {
    // The word names another budget epoch. Put it back unless a newer increment
    // already replaced the zero word this exchange wrote.
    auto restored = WasmOverflowOmittedWord(epoch, 0);
    account.omitted.compare_exchange_strong(restored, word, std::memory_order_acq_rel);
    return;
  }
  // Skipped executions of this epoch were refused for the reason the first
  // one was, so they are part of its count.
  const auto omitted = static_cast<std::uint32_t>(std::min<std::uint64_t>(
      static_cast<std::uint32_t>(word) + TakeNativeWasmSkipped(skips, epoch),
      std::numeric_limits<std::uint32_t>::max()));
  if (omitted == 0) {
    return;
  }
  NativeProbeEvent event{};
  event.header.category = NativeProbeCategory::kVm;
  event.header.type = type;
  event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  event.header.monotonic_time_ns = time;
  event.header.session_id = session;
  event.header.process_id = process;
  event.header.thread_id = thread;
  event.header.frame_id = frame;
  if (type == NativeProbeType::kWasmIndirectOverflow) {
    NativeWasmIndirectOverflowPayload payload;
    payload.kind = kNativeWasmOverflowKindOmitted;
    payload.omitted_count = omitted;
    const auto bytes = EncodeNativeWasmIndirectOverflowPayload(payload);
    event.header.payload_size = static_cast<std::uint32_t>(bytes.size());
    std::copy(bytes.begin(), bytes.end(), event.inline_payload.begin());
  } else {
    NativeWasmDispatchOverflowPayload payload;
    payload.kind = kNativeWasmOverflowKindOmitted;
    payload.omitted_count = omitted;
    const auto bytes = EncodeNativeWasmDispatchOverflowPayload(payload);
    event.header.payload_size = static_cast<std::uint32_t>(bytes.size());
    std::copy(bytes.begin(), bytes.end(), event.inline_payload.begin());
  }
  EmitOrHold(event, generation);
}

NativeProbeSink::WasmOverflowStore NativeProbeSink::StoreNativeWasmDispatchOverflow(
    const VmAdmission& admission,
    const std::uint64_t budget_epoch,
    const NativeWasmDispatchObservation& observation) noexcept {
  for (std::size_t index = 0; index < native_wasm_overflow_slots_.size(); ++index) {
    auto& slot = native_wasm_overflow_slots_[index];
    auto previous = slot.load(std::memory_order_acquire);
    while (previous < budget_epoch) {
      if (slot.compare_exchange_weak(previous, budget_epoch, std::memory_order_acq_rel)) {
        if (native_wasm_budget_epoch_.load(std::memory_order_acquire) != budget_epoch ||
            config_generation_.load(std::memory_order_acquire) != admission.generation) {
          auto claimed = budget_epoch;
          slot.compare_exchange_strong(claimed, previous, std::memory_order_acq_rel);
          return WasmOverflowStore::kRejected;
        }
        NativeWasmDispatchOverflowPayload payload;
        payload.ring_index = static_cast<std::uint16_t>(index);
        payload.function_index = observation.function_index;
        payload.module_byte_offset = observation.module_byte_offset;
        payload.selector = observation.selector;
        payload.arm_count = observation.table_count;
        const auto bytes = EncodeNativeWasmDispatchOverflowPayload(payload);
        NativeProbeEvent event{};
        event.header.category = NativeProbeCategory::kVm;
        event.header.type = NativeProbeType::kWasmDispatchOverflow;
        event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
        event.header.monotonic_time_ns = admission.monotonic_time_ns;
        event.header.session_id = admission.session_id;
        event.header.process_id = admission.process_id;
        event.header.thread_id = admission.thread_id;
        event.header.frame_id = admission.frame_id;
        event.header.payload_size = static_cast<std::uint32_t>(bytes.size());
        std::copy(bytes.begin(), bytes.end(), event.inline_payload.begin());
        if (EmitStatus(event, admission.generation) != NativeProbeEmitStatus::kAdmitted) {
          auto claimed = budget_epoch;
          slot.compare_exchange_strong(claimed, previous, std::memory_order_acq_rel);
          return WasmOverflowStore::kRejected;
        }
        return WasmOverflowStore::kStored;
      }
    }
  }
  return WasmOverflowStore::kRingFull;
}

NativeProbeSink::WasmOverflowStore NativeProbeSink::StoreNativeWasmIndirectOverflow(
    const VmAdmission& admission,
    const std::uint64_t budget_epoch,
    const NativeWasmIndirectObservation& observation) noexcept {
  for (std::size_t index = 0; index < native_wasm_indirect_overflow_slots_.size(); ++index) {
    auto& slot = native_wasm_indirect_overflow_slots_[index];
    auto previous = slot.load(std::memory_order_acquire);
    while (previous < budget_epoch) {
      if (slot.compare_exchange_weak(previous, budget_epoch, std::memory_order_acq_rel)) {
        if (native_wasm_budget_epoch_.load(std::memory_order_acquire) != budget_epoch ||
            config_generation_.load(std::memory_order_acquire) != admission.generation) {
          auto claimed = budget_epoch;
          slot.compare_exchange_strong(claimed, previous, std::memory_order_acq_rel);
          return WasmOverflowStore::kRejected;
        }
        NativeWasmIndirectOverflowPayload payload;
        payload.ring_index = static_cast<std::uint16_t>(index);
        payload.function_index = observation.function_index;
        payload.module_byte_offset = observation.module_byte_offset;
        payload.table_index = observation.table_index;
        payload.slot = observation.slot;
        payload.resolution = static_cast<std::uint32_t>(observation.resolution);
        const auto bytes = EncodeNativeWasmIndirectOverflowPayload(payload);
        NativeProbeEvent event{};
        event.header.category = NativeProbeCategory::kVm;
        event.header.type = NativeProbeType::kWasmIndirectOverflow;
        event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
        event.header.monotonic_time_ns = admission.monotonic_time_ns;
        event.header.session_id = admission.session_id;
        event.header.process_id = admission.process_id;
        event.header.thread_id = admission.thread_id;
        event.header.frame_id = admission.frame_id;
        event.header.payload_size = static_cast<std::uint32_t>(bytes.size());
        std::copy(bytes.begin(), bytes.end(), event.inline_payload.begin());
        if (EmitStatus(event, admission.generation) != NativeProbeEmitStatus::kAdmitted) {
          auto claimed = budget_epoch;
          slot.compare_exchange_strong(claimed, previous, std::memory_order_acq_rel);
          return WasmOverflowStore::kRejected;
        }
        return WasmOverflowStore::kStored;
      }
    }
  }
  return WasmOverflowStore::kRingFull;
}

void NativeProbeSink::RecordDispatchBudgetOverflow(
    const VmAdmission& admission,
    const std::uint64_t budget_epoch,
    const NativeWasmOmission reason,
    const NativeWasmDispatchObservation& observation) noexcept {
  // A refused gap already consumed this execution's sequence. An identity
  // beside it would count the same execution twice.
  if (native_wasm_budget_epoch_.load(std::memory_order_acquire) != budget_epoch)
    return;
  const auto gap = NoteNativeWasmDispatchOmission(admission, reason, budget_epoch);
  if (gap == NativeWasmGapClaim::kRefused ||
      native_wasm_budget_epoch_.load(std::memory_order_acquire) != budget_epoch)
    return;
  RememberNativeWasmOverflowScope(native_wasm_overflow_, admission, budget_epoch);
  if (StoreNativeWasmDispatchOverflow(admission, budget_epoch, observation) ==
          WasmOverflowStore::kRingFull &&
      NoteNativeWasmOverflowOmitted(native_wasm_overflow_, admission, budget_epoch,
                                    native_wasm_capped_epoch_) &&
      gap == NativeWasmGapClaim::kRecorded) {
    SkipNativeWasmSite(native_wasm_skips_, admission, budget_epoch, reason);
  }
}

void NativeProbeSink::RecordIndirectBudgetOverflow(
    const VmAdmission& admission,
    const std::uint64_t budget_epoch,
    const NativeWasmOmission reason,
    const NativeWasmIndirectObservation& observation) noexcept {
  if (native_wasm_budget_epoch_.load(std::memory_order_acquire) != budget_epoch)
    return;
  const auto gap = NoteNativeWasmIndirectOmission(admission, reason, budget_epoch);
  if (gap == NativeWasmGapClaim::kRefused ||
      native_wasm_budget_epoch_.load(std::memory_order_acquire) != budget_epoch)
    return;
  RememberNativeWasmOverflowScope(native_wasm_indirect_overflow_, admission, budget_epoch);
  if (StoreNativeWasmIndirectOverflow(admission, budget_epoch, observation) ==
          WasmOverflowStore::kRingFull &&
      NoteNativeWasmOverflowOmitted(native_wasm_indirect_overflow_, admission, budget_epoch,
                                    native_wasm_indirect_capped_epoch_) &&
      gap == NativeWasmGapClaim::kRecorded) {
    SkipNativeWasmSite(native_wasm_indirect_skips_, admission, budget_epoch, reason);
  }
}

void NativeProbeSink::SetNativeWasmDispatchEmitter(NativeWasmDispatchEmitter emitter) noexcept {
  native_wasm_emitter_.store(emitter, std::memory_order_release);
}
bool NativeProbeSink::IsNativeWasmDispatchEnabled() const noexcept {
  // Called by V8 before handle allocation/frame walking. Do not invoke the
  // frame-id provider here: its Blink implementation re-enters V8. A full
  // window does not clear this; later executions are identified until the
  // omitted counter saturates, and the next window samples again.
  const auto generation = config_generation_.load(std::memory_order_acquire);
  const auto epoch = native_wasm_budget_epoch_.load(std::memory_order_acquire);
  if (generation == 0 || (generation & 1U) != 0 || epoch < 2 || (epoch & 1U) != 0 ||
      (native_wasm_capped_epoch_.load(std::memory_order_acquire) >= epoch &&
       !NativeWasmWindowElapsed()) ||
      !native_wasm_emitter_.load(std::memory_order_acquire))
    return false;
  const auto categories = category_mask_.load(std::memory_order_relaxed);
  constexpr auto required = NativeProbeCategoryMask(NativeProbeCategory::kVm) |
                            NativeProbeCategoryMask(NativeProbeCategory::kArtifact);
  const bool active =
      (categories & required) == required && session_id_.load(std::memory_order_relaxed) != 0 &&
      emitter_.load(std::memory_order_relaxed) != nullptr &&
      MonotonicTimeNs() < native_wasm_sampling_ends_ns_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  return active && config_generation_.load(std::memory_order_acquire) == generation &&
         native_wasm_budget_epoch_.load(std::memory_order_acquire) == epoch;
}
NativeProbeSink::NativeWasmGapClaim NativeProbeSink::NoteNativeWasmDispatchOmission(
    const VmAdmission& admission,
    const NativeWasmOmission reason,
    const std::uint64_t budget_epoch) noexcept {
  constexpr std::array<std::string_view, kNativeWasmOmissionCount> kReasons{
      "native_wasm_dispatch_input_unavailable",
      "native_wasm_dispatch_budget_incomplete",
      "native_wasm_dispatch_filtered",
      "native_wasm_dispatch_function_budget_incomplete",
      "native_wasm_dispatch_site_budget_incomplete",
      "native_wasm_dispatch_module_backlog"};
  const auto index = static_cast<std::size_t>(reason);
  if (index >= native_wasm_gap_epochs_.size())
    return NativeWasmGapClaim::kRefused;
  return WriteGapOnce(native_wasm_gap_epochs_[index], budget_epoch, admission.frame_id,
                      kReasons[index], admission.generation);
}
void NativeProbeSink::RecordNativeWasmDispatch(std::uint64_t execution_context_id,
                                               std::uint64_t frame_id,
                                               std::string_view source_url,
                                               std::span<const std::uint8_t> module_bytes,
                                               std::uint32_t function_index,
                                               std::uint32_t module_byte_offset,
                                               std::uint32_t selector,
                                               std::uint32_t table_count,
                                               std::uint64_t document_token_high,
                                               std::uint64_t document_token_low,
                                               std::uint8_t caller_kind,
                                               std::uint32_t caller_function_index,
                                               bool caller_observed) noexcept {
  if (!IsNativeWasmDispatchEnabled())
    return;
  VmAdmission admission;
  if (!SnapshotVmAdmission(admission) || !(category_mask_.load(std::memory_order_relaxed) &
                                           NativeProbeCategoryMask(NativeProbeCategory::kArtifact)))
    return;
  admission.frame_id = frame_id;
  NativeWasmDispatchObservation observation;
  observation.header.category = NativeProbeCategory::kVm;
  observation.header.type = NativeProbeType::kWasmDispatchObservation;
  observation.header.payload_size = 128;
  observation.header.session_id = admission.session_id;
  observation.header.monotonic_time_ns = admission.monotonic_time_ns;
  observation.header.process_id = admission.process_id;
  observation.header.thread_id = admission.thread_id;
  observation.header.frame_id = frame_id;
  observation.execution_context_id = execution_context_id;
  observation.document_token_high = document_token_high;
  observation.document_token_low = document_token_low;
  observation.function_index = function_index;
  observation.module_byte_offset = module_byte_offset;
  observation.selector = selector;
  observation.table_count = table_count;
  observation.caller_observed = caller_observed;
  observation.caller_kind = caller_kind;
  observation.caller_function_index = caller_function_index;
  observation.source_url = source_url;
  observation.module_bytes = module_bytes;
  // The JavaScript invocation this instruction ran in, or not observed.
  const NativeJsInvocationContext invocation = CurrentNativeJsInvocation();
  observation.js_invocation_state = invocation.state;
  observation.js_invocation_id = invocation.invocation_id;
  AdvanceNativeWasmWindow(admission.monotonic_time_ns);
  const auto epoch = native_wasm_budget_epoch_.load(std::memory_order_acquire);
  if (epoch < 2 || (epoch & 1U) != 0 ||
      config_generation_.load(std::memory_order_acquire) != admission.generation)
    return;
  if (!IsValidNativeWasmDispatchInput(observation)) {
    NoteNativeWasmDispatchOmission(admission, NativeWasmOmission::kInput, epoch);
    return;
  }
  // Every record claims no window: each admitted execution is a full record.
  const bool every_record = native_wasm_every_record_.load(std::memory_order_relaxed);
  // A full window needs no key scan: every later execution of it is an
  // overflow identity or the omitted count.
  if (!every_record &&
      WasmWindowFull(native_wasm_window_claims_, epoch, kNativeWasmDispatchSampleBudget)) {
    RecordDispatchBudgetOverflow(admission, epoch, NativeWasmOmission::kBudget, observation);
    return;
  }
  const auto policy = native_wasm_budget_policy_;
  std::atomic_thread_fence(std::memory_order_acquire);
  if (native_wasm_budget_epoch_.load(std::memory_order_acquire) != epoch ||
      config_generation_.load(std::memory_order_acquire) != admission.generation)
    return;
  std::array<std::uint8_t, 32> digest{};
  const std::uint8_t* digest_bytes = nullptr;
  if (policy.module_allow_count != 0) {
    digest = NativeGuestDigest(module_bytes);
    digest_bytes = digest.data();
  }
  const auto keys = AdmitNativeWasmBudgetKeys(policy, native_wasm_function_keys_, {}, epoch,
                                              function_index, 0, digest_bytes);
  if (keys.status != NativeWasmBudgetAdmission::Status::kAdmit) {
    const auto reason = keys.status == NativeWasmBudgetAdmission::Status::kFunctionBudget
                            ? NativeWasmOmission::kFunctionBudget
                            : NativeWasmOmission::kFiltered;
    RecordDispatchBudgetOverflow(admission, epoch, reason, observation);
    return;
  }
  const auto release_keys = [&] {
    ReleaseNativeWasmBudgetAdmission(keys, native_wasm_function_keys_, {}, epoch);
  };
  const auto release_window = [&] {
    if (!every_record)
      ReleaseWasmWindow(native_wasm_window_claims_, epoch);
  };
  const auto claim = every_record ? WasmWindowClaim::kClaimed
                                  : ClaimWasmWindow(native_wasm_window_claims_, epoch,
                                                    kNativeWasmDispatchSampleBudget);
  if (claim != WasmWindowClaim::kClaimed) {
    // A full window keeps this execution as a compact identity, or, past the
    // ring, the omitted count. The per-function key is released: an overflow
    // identity is not a retained sample. The stream stays enabled so later
    // executions can still be named.
    release_keys();
    if (claim != WasmWindowClaim::kClosed)
      RecordDispatchBudgetOverflow(admission, epoch, NativeWasmOmission::kBudget, observation);
    return;
  }
  // A full window refuses every instruction, the skipped ones too, and its
  // gap has its own name: each calls once more to say so.
  if (!every_record &&
      WasmWindowFull(native_wasm_window_claims_, epoch, kNativeWasmDispatchSampleBudget))
    CloseNativeWasmSkips(native_wasm_skips_);
  const auto module =
      DescribeWasmModule(admission.generation, epoch, frame_id, execution_context_id,
                         document_token_high, document_token_low, module_bytes);
  observation.module_token = BoundWasmModuleToken(module);
  if (observation.module_token)
    observation.module_bytes = {};
  // A record whose module the credit cannot take is refused before it takes
  // a sample index or a sequence slot, so it leaves no hole to fill. It is
  // counted like a full window: one named gap per window, then an overflow
  // identity or the omitted count. Its claim and key go back for a record
  // whose module this window already carried, and the module stays unbound,
  // so the thread's next record that names it offers the bytes again.
  if (!ChargeWasmModule(observation.module_bytes)) {
    release_window();
    release_keys();
    RecordDispatchBudgetOverflow(admission, epoch, NativeWasmOmission::kModuleBacklog, observation);
    return;
  }
  WasmModuleCredit credit(*this, observation.module_bytes.size());
  const auto ordinal = native_wasm_next_sample_.fetch_add(1, std::memory_order_relaxed);
  if (ordinal > kNativeWasmLastSampleIndex) {
    release_window();
    release_keys();
    RecordDispatchBudgetOverflow(admission, epoch, NativeWasmOmission::kBudget, observation);
    return;
  }
  // A window that turns over from here keeps this claim: the sample index
  // and the module binding stay valid. A retired configuration does not.
  if (config_generation_.load(std::memory_order_acquire) != admission.generation) {
    release_window();
    release_keys();
    return;
  }
  observation.sample_index = static_cast<std::uint32_t>(ordinal);
  observation.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  constexpr std::string_view kUnavailable = "native_wasm_dispatch_transport_unavailable";
  const std::string_view refused = SendWasmObservation(
      config_generation_.load(std::memory_order_acquire) != admission.generation,
      native_wasm_emitter_.load(std::memory_order_acquire), observation, admission.generation,
      kUnavailable, credit);
  if (!refused.empty()) {
    release_window();
    release_keys();
    FillSequenceGap(observation.header, refused, admission.generation);
    return;
  }
  if (!observation.module_token)
    BindWasmModule(module, observation.header.sequence_number);
  NoteWasmInstrumentedSite(admission.generation, execution_context_id, frame_id, source_url,
                           document_token_high, document_token_low, function_index,
                           module_byte_offset, observation.sample_index,
                           NativeWasmExecutionStream::kBrTable, observation.js_invocation_state,
                           observation.js_invocation_id);
}

void NativeProbeSink::SetNativeWasmSampleBudgetPolicy(
    const NativeWasmSampleBudgetPolicy& policy) noexcept {
  if (!IsValidNativeWasmSampleBudgetPolicy(policy))
    return;
  native_wasm_budget_policy_pending_ = policy;
}

void NativeProbeSink::CloseNativeWasmBudgetEpoch() noexcept {
  auto epoch = native_wasm_budget_epoch_.load(std::memory_order_acquire);
  if (epoch < 2 || (epoch & 1U) != 0 || epoch > std::numeric_limits<std::uint64_t>::max() - 2)
    return;
  CloseNativeWasmSkips();
  // Publish the epoch being closed before its ring slots become reusable.
  // An omitted count must not be retagged onto the next epoch. Two closers
  // may both publish; the second finds nothing left to count.
  PublishNativeWasmOverflow(native_wasm_overflow_, native_wasm_skips_,
                            NativeProbeType::kWasmDispatchOverflow);
  PublishNativeWasmOverflow(native_wasm_indirect_overflow_, native_wasm_indirect_skips_,
                            NativeProbeType::kWasmIndirectOverflow);
  // Odd stops admission. The following even value makes every window count,
  // key and overflow ring slot of the closed epoch reusable. A closer that
  // lost the exchange leaves the turnover to the one that won it.
  if (!native_wasm_budget_epoch_.compare_exchange_strong(epoch, epoch + 1,
                                                         std::memory_order_seq_cst))
    return;
  // Another thread may have opened them again while the count was published.
  CloseNativeWasmSkips();
  native_wasm_budget_epoch_.store(epoch + 2, std::memory_order_release);
}

void NativeProbeSink::AdvanceNativeWasmWindow(const std::uint64_t now) noexcept {
  auto started = native_wasm_window_started_ns_.load(std::memory_order_acquire);
  if (now < started || now - started < kNativeWasmSampleWindowNs ||
      !native_wasm_window_started_ns_.compare_exchange_strong(started, now,
                                                              std::memory_order_acq_rel))
    return;
  CloseNativeWasmBudgetEpoch();
}

bool NativeProbeSink::NativeWasmWindowElapsed() const noexcept {
  // A saturated stream stops its hook for the rest of the window only. The
  // first execution after the window's second turns the window over.
  const auto started = native_wasm_window_started_ns_.load(std::memory_order_acquire);
  const auto now = MonotonicTimeNs();
  return now >= started && now - started >= kNativeWasmSampleWindowNs;
}

void NativeProbeSink::ResetNativeWasmSampleBudgets() noexcept {
  native_wasm_window_started_ns_.store(MonotonicTimeNs(), std::memory_order_release);
  CloseNativeWasmBudgetEpoch();
}

void NativeProbeSink::SetNativeWasmIndirectEmitter(NativeWasmIndirectEmitter emitter) noexcept {
  native_wasm_indirect_emitter_.store(emitter, std::memory_order_release);
}
bool NativeProbeSink::IsNativeWasmIndirectEnabled() const noexcept {
  // Called by V8 before handle allocation/frame walking, like the br_table
  // predicate. Do not invoke the frame-id provider here. A full window does
  // not clear this; later calls are identified until saturation.
  const auto generation = config_generation_.load(std::memory_order_acquire);
  const auto epoch = native_wasm_budget_epoch_.load(std::memory_order_acquire);
  if (generation == 0 || (generation & 1U) != 0 || epoch < 2 || (epoch & 1U) != 0 ||
      (native_wasm_indirect_capped_epoch_.load(std::memory_order_acquire) >= epoch &&
       !NativeWasmWindowElapsed()) ||
      !native_wasm_indirect_emitter_.load(std::memory_order_acquire))
    return false;
  const auto categories = category_mask_.load(std::memory_order_relaxed);
  constexpr auto required = NativeProbeCategoryMask(NativeProbeCategory::kVm) |
                            NativeProbeCategoryMask(NativeProbeCategory::kArtifact);
  const bool active =
      (categories & required) == required && session_id_.load(std::memory_order_relaxed) != 0 &&
      emitter_.load(std::memory_order_relaxed) != nullptr &&
      MonotonicTimeNs() < native_wasm_sampling_ends_ns_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  return active && config_generation_.load(std::memory_order_acquire) == generation &&
         native_wasm_budget_epoch_.load(std::memory_order_acquire) == epoch;
}
NativeProbeSink::NativeWasmGapClaim NativeProbeSink::NoteNativeWasmIndirectOmission(
    const VmAdmission& admission,
    const NativeWasmOmission reason,
    const std::uint64_t budget_epoch) noexcept {
  constexpr std::array<std::string_view, kNativeWasmOmissionCount> kReasons{
      "native_wasm_indirect_input_unavailable",
      "native_wasm_indirect_budget_incomplete",
      "native_wasm_indirect_filtered",
      "native_wasm_indirect_function_budget_incomplete",
      "native_wasm_indirect_site_budget_incomplete",
      "native_wasm_indirect_module_backlog"};
  const auto index = static_cast<std::size_t>(reason);
  if (index >= native_wasm_indirect_gap_epochs_.size())
    return NativeWasmGapClaim::kRefused;
  return WriteGapOnce(native_wasm_indirect_gap_epochs_[index], budget_epoch, admission.frame_id,
                      kReasons[index], admission.generation);
}
bool NativeProbeSink::NoteNativeWasmDispatchScope(const NativeWasmScopeGap gap) noexcept {
  return NoteNativeWasmScopeGap(false, gap);
}
bool NativeProbeSink::NoteNativeWasmIndirectScope(const NativeWasmScopeGap gap) noexcept {
  return NoteNativeWasmScopeGap(true, gap);
}
bool NativeProbeSink::NoteNativeWasmScopeGap(const bool call_indirect,
                                             const NativeWasmScopeGap gap) noexcept {
  const auto index = static_cast<std::size_t>(gap);
  if (index >= kNativeWasmScopeGapCount) {
    return false;
  }
  const bool emitter_installed =
      call_indirect ? native_wasm_indirect_emitter_.load(std::memory_order_acquire) != nullptr
                    : native_wasm_emitter_.load(std::memory_order_acquire) != nullptr;
  if (!emitter_installed) {
    return false;
  }
  VmAdmission admission;
  if (!SnapshotVmAdmission(admission) ||
      (category_mask_.load(std::memory_order_relaxed) &
       NativeProbeCategoryMask(NativeProbeCategory::kArtifact)) == 0) {
    return false;
  }
  static constexpr std::array<std::string_view, kNativeWasmScopeGapCount> kDispatch{
      "native_wasm_dispatch_worker_unsupported", "native_wasm_dispatch_jitless_unsupported",
      "native_wasm_dispatch_left_liftoff", "native_wasm_dispatch_worklet_unsupported"};
  static constexpr std::array<std::string_view, kNativeWasmScopeGapCount> kIndirect{
      "native_wasm_indirect_worker_unsupported", "native_wasm_indirect_jitless_unsupported",
      "native_wasm_indirect_left_liftoff", "native_wasm_indirect_worklet_unsupported"};
  static_assert(static_cast<std::size_t>(NativeWasmScopeGap::kWorker) == 0);
  static_assert(static_cast<std::size_t>(NativeWasmScopeGap::kJitless) == 1);
  static_assert(static_cast<std::size_t>(NativeWasmScopeGap::kLeftLiftoff) == 2);
  static_assert(static_cast<std::size_t>(NativeWasmScopeGap::kWorklet) == 3);
  // Same claim as an input/budget omission. The 16-sample cap does not apply: a
  // scope the hooks did not cover must stay visible after the observation budget
  // is full.
  auto& slots = call_indirect ? native_wasm_indirect_scope_gap_generations_
                              : native_wasm_scope_gap_generations_;
  if (WriteGapOnce(slots[index], admission.generation, admission.frame_id,
                   (call_indirect ? kIndirect : kDispatch)[index],
                   admission.generation) != NativeWasmGapClaim::kRecorded)
    return false;
  SkipNativeWasmScope(call_indirect, gap, admission.generation);
  return true;
}
void NativeProbeSink::RecordNativeWasmIndirect(NativeWasmIndirectObservation observation) noexcept {
  if (!IsNativeWasmIndirectEnabled())
    return;
  VmAdmission admission;
  if (!SnapshotVmAdmission(admission) || !(category_mask_.load(std::memory_order_relaxed) &
                                           NativeProbeCategoryMask(NativeProbeCategory::kArtifact)))
    return;
  admission.frame_id = observation.header.frame_id;
  const auto frame_id = observation.header.frame_id;
  observation.header = NativeProbeHeader{};
  observation.header.category = NativeProbeCategory::kVm;
  observation.header.type = NativeProbeType::kWasmIndirectObservation;
  observation.header.payload_size = 128;
  observation.header.session_id = admission.session_id;
  observation.header.monotonic_time_ns = admission.monotonic_time_ns;
  observation.header.process_id = admission.process_id;
  observation.header.thread_id = admission.thread_id;
  observation.header.frame_id = frame_id;
  observation.sample_index = 0;
  observation.module_token = 0;
  const NativeJsInvocationContext invocation = CurrentNativeJsInvocation();
  observation.js_invocation_state = invocation.state;
  observation.js_invocation_id = invocation.invocation_id;
  AdvanceNativeWasmWindow(admission.monotonic_time_ns);
  const auto epoch = native_wasm_budget_epoch_.load(std::memory_order_acquire);
  if (epoch < 2 || (epoch & 1U) != 0 ||
      config_generation_.load(std::memory_order_acquire) != admission.generation)
    return;
  if (!IsValidNativeWasmIndirectInput(observation)) {
    NoteNativeWasmIndirectOmission(admission, NativeWasmOmission::kInput, epoch);
    return;
  }
  const bool every_record = native_wasm_every_record_.load(std::memory_order_relaxed);
  if (!every_record &&
      WasmWindowFull(native_wasm_indirect_window_claims_, epoch, kNativeWasmIndirectSampleBudget)) {
    RecordIndirectBudgetOverflow(admission, epoch, NativeWasmOmission::kBudget, observation);
    return;
  }
  const auto policy = native_wasm_budget_policy_;
  std::atomic_thread_fence(std::memory_order_acquire);
  if (native_wasm_budget_epoch_.load(std::memory_order_acquire) != epoch ||
      config_generation_.load(std::memory_order_acquire) != admission.generation)
    return;
  std::array<std::uint8_t, 32> digest{};
  const std::uint8_t* digest_bytes = nullptr;
  if (policy.module_allow_count != 0) {
    digest = NativeGuestDigest(observation.module_bytes);
    digest_bytes = digest.data();
  }
  const auto keys = AdmitNativeWasmBudgetKeys(
      policy, native_wasm_indirect_function_keys_, native_wasm_indirect_site_keys_, epoch,
      observation.function_index, observation.module_byte_offset, digest_bytes);
  if (keys.status != NativeWasmBudgetAdmission::Status::kAdmit) {
    const auto reason = keys.status == NativeWasmBudgetAdmission::Status::kFunctionBudget
                            ? NativeWasmOmission::kFunctionBudget
                        : keys.status == NativeWasmBudgetAdmission::Status::kSiteBudget
                            ? NativeWasmOmission::kSiteBudget
                            : NativeWasmOmission::kFiltered;
    RecordIndirectBudgetOverflow(admission, epoch, reason, observation);
    return;
  }
  const auto release_keys = [&] {
    ReleaseNativeWasmBudgetAdmission(keys, native_wasm_indirect_function_keys_,
                                     native_wasm_indirect_site_keys_, epoch);
  };
  const auto release_window = [&] {
    if (!every_record)
      ReleaseWasmWindow(native_wasm_indirect_window_claims_, epoch);
  };
  const auto claim = every_record ? WasmWindowClaim::kClaimed
                                  : ClaimWasmWindow(native_wasm_indirect_window_claims_, epoch,
                                                    kNativeWasmIndirectSampleBudget);
  if (claim != WasmWindowClaim::kClaimed) {
    release_keys();
    if (claim != WasmWindowClaim::kClosed)
      RecordIndirectBudgetOverflow(admission, epoch, NativeWasmOmission::kBudget, observation);
    return;
  }
  if (!every_record &&
      WasmWindowFull(native_wasm_indirect_window_claims_, epoch, kNativeWasmIndirectSampleBudget))
    CloseNativeWasmSkips(native_wasm_indirect_skips_);
  const auto module = DescribeWasmModule(
      admission.generation, epoch, frame_id, observation.execution_context_id,
      observation.document_token_high, observation.document_token_low, observation.module_bytes);
  observation.module_token = BoundWasmModuleToken(module);
  if (observation.module_token)
    observation.module_bytes = {};
  // Refused before a sample index or a sequence slot, as on br_table.
  if (!ChargeWasmModule(observation.module_bytes)) {
    release_window();
    release_keys();
    RecordIndirectBudgetOverflow(admission, epoch, NativeWasmOmission::kModuleBacklog, observation);
    return;
  }
  WasmModuleCredit credit(*this, observation.module_bytes.size());
  const auto ordinal = native_wasm_indirect_next_sample_.fetch_add(1, std::memory_order_relaxed);
  if (ordinal > kNativeWasmLastSampleIndex) {
    release_window();
    release_keys();
    RecordIndirectBudgetOverflow(admission, epoch, NativeWasmOmission::kBudget, observation);
    return;
  }
  if (config_generation_.load(std::memory_order_acquire) != admission.generation) {
    release_window();
    release_keys();
    return;
  }
  observation.sample_index = static_cast<std::uint32_t>(ordinal);
  observation.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  constexpr std::string_view kUnavailable = "native_wasm_indirect_transport_unavailable";
  const std::string_view refused = SendWasmObservation(
      config_generation_.load(std::memory_order_acquire) != admission.generation,
      native_wasm_indirect_emitter_.load(std::memory_order_acquire), observation,
      admission.generation, kUnavailable, credit);
  if (!refused.empty()) {
    release_window();
    release_keys();
    FillSequenceGap(observation.header, refused, admission.generation);
    return;
  }
  if (!observation.module_token)
    BindWasmModule(module, observation.header.sequence_number);
  NoteWasmInstrumentedSite(admission.generation, observation.execution_context_id, frame_id,
                           observation.source_url, observation.document_token_high,
                           observation.document_token_low, observation.function_index,
                           observation.module_byte_offset, observation.sample_index,
                           NativeWasmExecutionStream::kCallIndirect,
                           observation.js_invocation_state, observation.js_invocation_id);
}

namespace {

// What this sink knows of one host call: from the first sample it keeps in it.
struct WasmHostCall {
  std::uint64_t generation = 0;
  // V8's number of the call; 0 when this holds none.
  std::uint64_t number = 0;
  std::uint64_t first_noted_ns = 0;
  bool still_emitted = false;
  bool has_site = false;
  std::uint32_t site_function = 0;
  std::uint32_t site_offset = 0;
  std::uint32_t site_sample = 0;
  NativeWasmExecutionStream site_stream = NativeWasmExecutionStream::kNone;
  std::uint8_t js_state = 0;
  std::uint32_t js_id = 0;
  std::uint64_t execution_context_id = 0;
  std::uint64_t frame_id = 0;
  std::uint64_t document_token_high = 0;
  std::uint64_t document_token_low = 0;
  // The site's document URL; empty when none. Cleared, not freed, so its
  // capacity serves the thread's later calls.
  std::string url;
};

// Null on a thread that noted no host call while capture was active.
WasmHostCall* FindHostCall() noexcept {
  SinkThreadState* const state = FindSinkThreadState();
  return state ? state->wasm.get() : nullptr;
}

void ForgetHostCall(WasmHostCall& call) noexcept {
  // Field clears, not a value assignment: this runs on the Wasm thread.
  call.number = 0;
  call.still_emitted = false;
  call.has_site = false;
  call.url.clear();
}

// This thread's notes on the host call `number`, begun now unless it already
// holds that call. A call that ended without a trap leaves its notes to the
// next one, whose number is another.
WasmHostCall& EnsureHostCall(const std::uint64_t generation,
                             const std::uint64_t number,
                             const std::uint64_t now) {
  SinkThreadState& state = EnsureSinkThreadState();
  if (!state.wasm)
    state.wasm = std::make_unique<WasmHostCall>();
  WasmHostCall& call = *state.wasm;
  if (call.number != number || call.generation != generation) {
    ForgetHostCall(call);
    call.generation = generation;
    call.number = number;
    call.first_noted_ns = now;
  }
  return call;
}

// The record has 32 bits, and 0 is no call.
std::uint32_t WasmInvocationId(const std::uint64_t number) noexcept {
  return static_cast<std::uint32_t>((number - 1) % 0xffffffffULL) + 1;
}

}  // namespace

void NativeProbeSink::SetNativeWasmExecutionEmitter(NativeWasmExecutionEmitter emitter) noexcept {
  native_wasm_execution_emitter_.store(emitter, std::memory_order_release);
}

bool NativeProbeSink::IsNativeWasmExecutionEnabled() const noexcept {
  // Do not call the frame-id provider: Blink's implementation re-enters V8.
  const auto generation = config_generation_.load(std::memory_order_acquire);
  if (generation == 0 || (generation & 1U) != 0 ||
      !native_wasm_execution_emitter_.load(std::memory_order_acquire))
    return false;
  const auto categories = category_mask_.load(std::memory_order_relaxed);
  constexpr auto required = NativeProbeCategoryMask(NativeProbeCategory::kVm) |
                            NativeProbeCategoryMask(NativeProbeCategory::kArtifact);
  const bool active = (categories & required) == required &&
                      session_id_.load(std::memory_order_relaxed) != 0 &&
                      emitter_.load(std::memory_order_relaxed) != nullptr &&
                      MonotonicTimeNs() < expires_at_monotonic_ns_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  return active && config_generation_.load(std::memory_order_acquire) == generation;
}

bool NativeProbeSink::SnapshotWasmExecutionAdmission(VmAdmission& admission) const noexcept {
  admission = {};
  const std::uint64_t generation = config_generation_.load(std::memory_order_acquire);
  if (generation == 0 || (generation & 1U) != 0 || !emitter_.load(std::memory_order_acquire) ||
      !native_wasm_execution_emitter_.load(std::memory_order_acquire))
    return false;
  const std::uint64_t monotonic_time_ns = MonotonicTimeNs();
  const std::uint64_t category_mask = category_mask_.load(std::memory_order_relaxed);
  const std::uint64_t expires_at = expires_at_monotonic_ns_.load(std::memory_order_relaxed);
  const std::uint64_t session_id = session_id_.load(std::memory_order_relaxed);
  const NativeRendererProbeEmitter emitter = emitter_.load(std::memory_order_relaxed);
  constexpr auto required = NativeProbeCategoryMask(NativeProbeCategory::kVm) |
                            NativeProbeCategoryMask(NativeProbeCategory::kArtifact);
  std::atomic_thread_fence(std::memory_order_acquire);
  if (config_generation_.load(std::memory_order_acquire) != generation || emitter == nullptr ||
      session_id == 0 || (category_mask & required) != required || monotonic_time_ns >= expires_at)
    return false;
  admission.generation = generation;
  admission.session_id = session_id;
  admission.monotonic_time_ns = monotonic_time_ns;
  admission.process_id = static_cast<std::uint32_t>(NativeOsProcessId());
  admission.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  return true;
}

void NativeProbeSink::NoteNativeWasmExecutionOmission(const VmAdmission& admission,
                                                      const std::size_t reason,
                                                      const std::uint64_t budget_epoch) noexcept {
  constexpr std::array<std::string_view, kNativeWasmExecutionGapCount> kReasons{
      "native_wasm_execution_input_unavailable", "native_wasm_execution_budget_incomplete",
      "native_wasm_execution_module_backlog"};
  // Once per reason and budget epoch.
  if (reason < native_wasm_execution_gap_epochs_.size())
    WriteGapOnce(native_wasm_execution_gap_epochs_[reason], budget_epoch, admission.frame_id,
                 kReasons[reason], admission.generation);
}

void NativeProbeSink::SetNativeWasmHostCalls(const NativeWasmHostCallNumber current,
                                             const NativeWasmHostCallNumber ensure) noexcept {
  native_wasm_current_host_call_.store(current, std::memory_order_release);
  native_wasm_ensure_host_call_.store(ensure, std::memory_order_release);
}

void NativeProbeSink::NoteWasmInstrumentedSite(const std::uint64_t generation,
                                               const std::uint64_t execution_context_id,
                                               const std::uint64_t frame_id,
                                               const std::string_view source_url,
                                               const std::uint64_t document_token_high,
                                               const std::uint64_t document_token_low,
                                               const std::uint32_t function_index,
                                               const std::uint32_t module_byte_offset,
                                               const std::uint32_t sample_index,
                                               const NativeWasmExecutionStream stream,
                                               const std::uint8_t js_state,
                                               const std::uint32_t js_id) noexcept {
  if (!IsNativeWasmExecutionEnabled() || source_url.empty() ||
      source_url.size() > kNativeArtifactMaxUrlBytes)
    return;
  // One that ran on after a call from inside it had ended has no number yet.
  const auto ensure = native_wasm_ensure_host_call_.load(std::memory_order_acquire);
  const std::uint64_t number = ensure ? ensure() : 0;
  if (number == 0)
    return;
  auto& call = EnsureHostCall(generation, number, MonotonicTimeNs());
  call.has_site = true;
  call.site_function = function_index;
  call.site_offset = module_byte_offset;
  call.site_sample = sample_index;
  call.site_stream = stream;
  call.js_state = js_state;
  call.js_id = js_id;
  call.execution_context_id = execution_context_id;
  call.frame_id = frame_id;
  call.document_token_high = document_token_high;
  call.document_token_low = document_token_low;
  call.url.assign(source_url);
}

bool NativeProbeSink::EmitWasmExecution(const NativeWasmExecutionKind kind,
                                        const NativeWasmExecutionReason reason,
                                        const NativeWasmExecutionBounds bounds,
                                        const bool function_known,
                                        const std::uint32_t function_index,
                                        const bool offset_known,
                                        const std::uint32_t module_byte_offset,
                                        const NativeWasmExecutionStream stream,
                                        const std::uint32_t related_sample,
                                        const std::uint64_t execution_context_id,
                                        const std::uint64_t frame_id,
                                        const std::string_view source_url,
                                        const std::uint64_t document_token_high,
                                        const std::uint64_t document_token_low,
                                        const std::uint8_t js_state,
                                        const std::uint32_t js_id,
                                        const std::span<const std::uint8_t> module_bytes) noexcept {
  VmAdmission admission;
  if (!SnapshotWasmExecutionAdmission(admission))
    return false;
  admission.frame_id = frame_id;
  const WasmHostCall* const open = FindHostCall();
  if (!open || open->number == 0 || open->generation != admission.generation)
    return false;
  const auto& call = *open;
  NativeWasmExecutionObservation observation;
  observation.header.category = NativeProbeCategory::kVm;
  observation.header.type = NativeProbeType::kWasmExecutionOutcome;
  observation.header.payload_size = 128;
  observation.header.session_id = admission.session_id;
  observation.header.monotonic_time_ns = admission.monotonic_time_ns;
  observation.header.process_id = admission.process_id;
  observation.header.thread_id = admission.thread_id;
  observation.header.frame_id = frame_id;
  observation.execution_context_id = execution_context_id;
  observation.document_token_high = document_token_high;
  observation.document_token_low = document_token_low;
  observation.invocation_id = WasmInvocationId(call.number);
  observation.function_index = function_index;
  observation.module_byte_offset = module_byte_offset;
  observation.related_sample_index = related_sample;
  observation.kind = kind;
  observation.reason = reason;
  observation.bounds = bounds;
  observation.known =
      static_cast<std::uint8_t>((function_known ? kNativeWasmExecutionFunctionKnown : 0U) |
                                (offset_known ? kNativeWasmExecutionOffsetKnown : 0U));
  observation.related_stream = stream;
  observation.js_invocation_state = js_state;
  observation.js_invocation_id = js_id;
  observation.source_url = source_url;
  observation.module_bytes = module_bytes;
  AdvanceNativeWasmWindow(admission.monotonic_time_ns);
  const auto epoch = native_wasm_budget_epoch_.load(std::memory_order_acquire);
  if (epoch < 2 || (epoch & 1U) != 0)
    return false;
  if (!IsValidNativeWasmExecutionInput(observation)) {
    NoteNativeWasmExecutionOmission(admission, kNativeWasmExecutionInputGap, epoch);
    return false;
  }
  const bool every_record = native_wasm_every_record_.load(std::memory_order_relaxed);
  if (!every_record && ClaimWasmWindow(native_wasm_execution_window_claims_, epoch,
                                       kNativeWasmExecutionBudget) != WasmWindowClaim::kClaimed) {
    NoteNativeWasmExecutionOmission(admission, kNativeWasmExecutionBudgetGap, epoch);
    return false;
  }
  // Bytes go once per window per module, like the observation streams.
  const auto module =
      DescribeWasmModule(admission.generation, epoch, frame_id, execution_context_id,
                         document_token_high, document_token_low, module_bytes);
  observation.module_token = BoundWasmModuleToken(module);
  if (observation.module_token)
    observation.module_bytes = {};
  // Refused before a sequence slot and named once per window, like a full
  // window. This stream keeps no overflow identities.
  if (!ChargeWasmModule(observation.module_bytes)) {
    if (!every_record)
      ReleaseWasmWindow(native_wasm_execution_window_claims_, epoch);
    NoteNativeWasmExecutionOmission(admission, kNativeWasmExecutionModuleBacklogGap, epoch);
    return false;
  }
  WasmModuleCredit credit(*this, observation.module_bytes.size());
  observation.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  constexpr std::string_view kUnavailable = "native_wasm_execution_transport_unavailable";
  const std::string_view refused = SendWasmObservation(
      config_generation_.load(std::memory_order_acquire) != admission.generation,
      native_wasm_execution_emitter_.load(std::memory_order_acquire), observation,
      admission.generation, kUnavailable, credit);
  if (!refused.empty()) {
    if (!every_record)
      ReleaseWasmWindow(native_wasm_execution_window_claims_, epoch);
    FillSequenceGap(observation.header, refused, admission.generation);
    return false;
  }
  if (!observation.module_token && !module_bytes.empty())
    BindWasmModule(module, observation.header.sequence_number);
  return true;
}

bool NativeProbeSink::IsWasmHostCallOpen() const noexcept {
  const auto current = native_wasm_current_host_call_.load(std::memory_order_acquire);
  return current && IsNativeWasmExecutionEnabled() && current() != 0;
}

void NativeProbeSink::ReportWasmTrap(const NativeWasmExecutionReason reason,
                                     const NativeWasmExecutionBounds bounds,
                                     const bool function_known,
                                     const std::uint32_t function_index,
                                     const bool offset_known,
                                     const std::uint32_t module_byte_offset,
                                     const std::uint64_t execution_context_id,
                                     const std::uint64_t frame_id,
                                     const std::string_view source_url,
                                     const std::uint64_t document_token_high,
                                     const std::uint64_t document_token_low,
                                     const std::span<const std::uint8_t> module_bytes) noexcept {
  const auto current = native_wasm_current_host_call_.load(std::memory_order_acquire);
  const std::uint64_t number = current ? current() : 0;
  if (number == 0 || !IsNativeWasmExecutionEnabled())
    return;
  auto& call =
      EnsureHostCall(config_generation_.load(std::memory_order_acquire), number, MonotonicTimeNs());
  const bool stashed = !call.url.empty();
  const auto stream = call.has_site ? call.site_stream : NativeWasmExecutionStream::kNone;
  const auto sample = call.has_site ? call.site_sample : kNativeWasmExecutionNoSample;
  static_cast<void>(EmitWasmExecution(
      NativeWasmExecutionKind::kTrap, reason, bounds, function_known, function_index, offset_known,
      module_byte_offset, stream, sample,
      stashed ? call.execution_context_id : execution_context_id,
      stashed ? call.frame_id : frame_id, stashed ? std::string_view(call.url) : source_url,
      stashed ? call.document_token_high : document_token_high,
      stashed ? call.document_token_low : document_token_low, call.has_site ? call.js_state : 0,
      call.has_site ? call.js_id : 0, module_bytes));
  ForgetHostCall(call);
}

std::uint64_t NativeProbeSink::WasmExecutionNudgeDelayNs() const noexcept {
  constexpr std::uint64_t kRetryNs = 50'000'000ULL;
  const WasmHostCall* const noted = FindHostCall();
  if (!noted || !noted->has_site || noted->still_emitted || !IsWasmHostCallOpen())
    return kNativeWasmExecutionNoNudge;
  const auto& call = *noted;
  const auto current = native_wasm_current_host_call_.load(std::memory_order_acquire);
  if (call.number != current() ||
      call.generation != config_generation_.load(std::memory_order_acquire))
    return kNativeWasmExecutionNoNudge;
  const auto now = MonotonicTimeNs();
  if (now < call.first_noted_ns)
    return kNativeWasmExecutionNoNudge;
  const auto elapsed = now - call.first_noted_ns;
  if (elapsed >= kNativeWasmExecutionDeadlineNs)
    return kRetryNs;
  return kNativeWasmExecutionDeadlineNs - elapsed;
}

void NativeProbeSink::SetNativeWasmExecutionNudge(const NativeWasmExecutionNudge nudge) noexcept {
  native_wasm_execution_nudge_.store(nudge, std::memory_order_release);
}

NativeWasmExecutionHeartbeat NativeProbeSink::PollWasmExecutionHeartbeat() noexcept {
  // Consume a request only on a thread that is inside a host call. Another
  // isolate's stack check must not drop it.
  if (!IsWasmHostCallOpen())
    return NativeWasmExecutionHeartbeat::kContinue;
  const auto current = native_wasm_current_host_call_.load(std::memory_order_acquire);
  const auto generation = config_generation_.load(std::memory_order_acquire);
  WasmHostCall* const noted = FindHostCall();
  // Without a kept sample there is no document to name in a record.
  const bool known =
      noted && noted->has_site && noted->number == current() && noted->generation == generation;
  const auto emit = [&](const NativeWasmExecutionKind kind,
                        const NativeWasmExecutionReason reason) {
    const auto& call = *noted;
    static_cast<void>(EmitWasmExecution(
        kind, reason, NativeWasmExecutionBounds::kNone, true, call.site_function, true,
        call.site_offset, call.site_stream, call.site_sample, call.execution_context_id,
        call.frame_id, call.url, call.document_token_high, call.document_token_low, call.js_state,
        call.js_id, {}));
  };
  auto requested = wasm_execution_interrupt_generation_.load(std::memory_order_acquire);
  if (requested != 0 && requested == generation &&
      wasm_execution_interrupt_generation_.compare_exchange_strong(requested, 0,
                                                                   std::memory_order_acq_rel)) {
    if (known) {
      emit(NativeWasmExecutionKind::kTrap, NativeWasmExecutionReason::kInterrupt);
      ForgetHostCall(*noted);
    }
    // V8 closes the call and throws.
    return NativeWasmExecutionHeartbeat::kInterrupt;
  }
  if (!known || noted->still_emitted)
    return NativeWasmExecutionHeartbeat::kContinue;
  const auto now = MonotonicTimeNs();
  if (now < noted->first_noted_ns || now - noted->first_noted_ns < kNativeWasmExecutionDeadlineNs)
    return NativeWasmExecutionHeartbeat::kContinue;
  emit(NativeWasmExecutionKind::kStillExecuting, NativeWasmExecutionReason::kUnknown);
  // One attempt. A refused record already filled its gap or its sequence slot.
  noted->still_emitted = true;
  return NativeWasmExecutionHeartbeat::kContinue;
}

void NativeProbeSink::RequestWasmExecutionInterrupt() noexcept {
  const auto generation = config_generation_.load(std::memory_order_acquire);
  if (generation == 0 || (generation & 1U) != 0 || !IsNativeWasmExecutionEnabled())
    return;
  wasm_execution_interrupt_generation_.store(generation, std::memory_order_release);
  // After the store, so the forced stack check observes the request.
  // The nudge asks V8 to enter the runtime; it does not terminate the isolate.
  if (const auto nudge = native_wasm_execution_nudge_.load(std::memory_order_acquire))
    nudge();
}

void NativeProbeSink::ConfigureNativeJsDispatch(
    const std::span<const NativeJsDispatchSite> sites) noexcept {
  const auto generation = config_generation_.load(std::memory_order_acquire);
  if (sites.empty() || generation == 0 || (generation & 1U) != 0)
    return;
  if (sites.size() > kNativeJsDispatchSiteLimit ||
      !std::all_of(sites.begin(), sites.end(), IsValidNativeJsDispatchSite)) {
    NoteNativeJsDispatchOmission(generation, 0, kNativeJsInputGap);
    return;
  }
  const auto retained = native_js_site_count_.load(std::memory_order_acquire);
  if (retained == 0) {
    std::copy(sites.begin(), sites.end(), native_js_sites_.begin());
    native_js_site_count_.store(sites.size(), std::memory_order_release);
  } else if (retained != sites.size() ||
             !std::equal(sites.begin(), sites.end(), native_js_sites_.begin())) {
    // A changed list needs a browser restart; never retarget armed bytecode.
    NoteNativeJsDispatchOmission(generation, 0, kNativeJsInputGap);
    return;
  }
  native_js_generation_.store(generation, std::memory_order_release);
}

bool NativeProbeSink::NativeJsDispatchActive(const std::uint64_t generation) const noexcept {
  // Called by V8 before handles or frame walks. Do not invoke the frame-id
  // provider here: its Blink implementation re-enters V8.
  if (generation == 0 || (generation & 1U) != 0 ||
      config_generation_.load(std::memory_order_acquire) != generation ||
      native_js_generation_.load(std::memory_order_acquire) != generation ||
      native_js_site_count_.load(std::memory_order_acquire) == 0)
    return false;
  const auto categories = category_mask_.load(std::memory_order_relaxed);
  const bool active = (categories & NativeProbeCategoryMask(NativeProbeCategory::kVm)) != 0 &&
                      session_id_.load(std::memory_order_relaxed) != 0 &&
                      emitter_.load(std::memory_order_relaxed) != nullptr &&
                      MonotonicTimeNs() < expires_at_monotonic_ns_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  return active && config_generation_.load(std::memory_order_acquire) == generation;
}

std::uint64_t NativeProbeSink::NativeJsDispatchEpoch() const noexcept {
  const auto generation = config_generation_.load(std::memory_order_acquire);
  return NativeJsDispatchActive(generation) ? generation : 0;
}

std::size_t NativeProbeSink::CopyNativeJsDispatchSites(
    const std::uint64_t epoch,
    const std::span<NativeJsDispatchSite> out) const noexcept {
  if (!NativeJsDispatchActive(epoch))
    return 0;
  const auto count = std::min(native_js_site_count_.load(std::memory_order_acquire), out.size());
  std::copy_n(native_js_sites_.begin(), count, out.begin());
  return count;
}

bool NativeProbeSink::IsNativeJsDispatchEnabled(const std::uint64_t epoch,
                                                const std::uint32_t slot) const noexcept {
  return slot < native_js_site_count_.load(std::memory_order_acquire) &&
         NativeJsDispatchActive(epoch);
}

void NativeProbeSink::NoteNativeJsDispatchOmission(const std::uint64_t generation,
                                                   const std::uint64_t frame_id,
                                                   const std::size_t gap) noexcept {
  if (generation == 0 || (generation & 1U) != 0 ||
      gap >= kNativeJsCompiledBeforeArmingGap + kNativeJsDispatchSiteLimit)
    return;
  static constexpr std::array<std::string_view, kNativeJsCompiledBeforeArmingGap> kReasons{
      "native_js_dispatch_transport_unavailable", "native_js_dispatch_input_unavailable",
      "native_js_dispatch_ids_exhausted"};
  std::array<char, 64> text{};
  const std::string_view reason =
      gap < kNativeJsCompiledBeforeArmingGap
          ? kReasons[gap]
          : NativeJsSiteReason(text, "native_js_dispatch_site_",
                               gap - kNativeJsCompiledBeforeArmingGap, "_compiled_before_arming");
  static_assert(decltype(JsDispatchThreadState::gaps){}.size() ==
                kNativeJsCompiledBeforeArmingGap + kNativeJsDispatchSiteLimit);
  // A gap the ring refused is held with this thread's id, because the thread
  // can end before the ring has room. Only one that finds no room there either
  // is tried again at the next occasion.
  JsDispatchThreadState& thread = EnsureJsDispatchThread(generation);
  if (!thread.gaps.test(gap) &&
      RecordReasonOnce(NativeProbeType::kGap, frame_id, reason, generation) != RecordFate::kLost)
    thread.gaps.set(gap);
}

void NativeProbeSink::RecordNativeJsDispatch(const std::uint64_t epoch,
                                             const std::uint64_t frame_id,
                                             NativeJsDispatchObservationPayload payload) noexcept {
  // No frame-id provider here: Blink supplies the frame, and the provider
  // would re-enter V8 inside its runtime call.
  if (!NativeJsDispatchActive(epoch))
    return;
  const std::uint64_t session_id = session_id_.load(std::memory_order_relaxed);
  const std::uint64_t monotonic_time_ns = MonotonicTimeNs();
  std::atomic_thread_fence(std::memory_order_acquire);
  if (config_generation_.load(std::memory_order_acquire) != epoch || session_id == 0)
    return;
  // The ordinal is assigned below; the caller's value is not trusted.
  payload.site_ordinal = 0;
  const std::size_t site_slot = payload.site_slot;
  bool matches = frame_id != 0 && site_slot < native_js_site_count_.load(std::memory_order_acquire);
  if (matches) {
    const auto& site = native_js_sites_[site_slot];
    matches = payload.shape == static_cast<std::uint8_t>(site.shape) &&
              payload.source_length == site.source_length &&
              payload.anchor_offset == site.anchor_offset &&
              payload.source_sha256 == site.source_sha256;
  }
  if (!matches || !IsValidNativeJsDispatchObservationPayload(payload)) {
    NoteNativeJsDispatchOmission(epoch, frame_id, kNativeJsInputGap);
    return;
  }
  // Every dispatch takes this thread's next ordinal of the site, saturating, so
  // a dropped record leaves a missing ordinal beside the ring's drop count.
  std::uint32_t& next = EnsureJsDispatchThread(epoch).ordinals[site_slot];
  payload.site_ordinal = next;
  if (next != std::numeric_limits<std::uint32_t>::max())
    ++next;
  NativeProbeEvent event;
  event.header.category = NativeProbeCategory::kVm;
  event.header.type = NativeProbeType::kJsDispatchObservation;
  event.header.payload_size = static_cast<std::uint32_t>(kNativeJsDispatchPayloadSize);
  event.header.session_id = session_id;
  event.header.monotonic_time_ns = monotonic_time_ns;
  event.header.process_id = static_cast<std::uint32_t>(NativeOsProcessId());
  event.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  event.header.frame_id = frame_id;
  event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  const auto bytes = EncodeNativeJsDispatchObservationPayload(payload);
  std::copy(bytes.begin(), bytes.end(), event.inline_payload.begin());
  // A full ring counts its own drop. Any other refusal is an explicit
  // transport gap.
  if (EmitStatus(event, epoch) == NativeProbeEmitStatus::kRejected)
    NoteNativeJsDispatchOmission(epoch, frame_id, kNativeJsTransportGap);
}

void NativeProbeSink::NoteNativeJsDispatchStatus(const std::uint64_t epoch,
                                                 const std::uint32_t slot,
                                                 const NativeJsDispatchSiteStatus status) noexcept {
  if (slot >= native_js_site_count_.load(std::memory_order_acquire) ||
      !NativeJsDispatchActive(epoch))
    return;
  if (status == NativeJsDispatchSiteStatus::kCompiledBeforeArming)
    NoteNativeJsDispatchOmission(epoch, 0, kNativeJsCompiledBeforeArmingGap + slot);
  else if (status == NativeJsDispatchSiteStatus::kIdsExhausted)
    NoteNativeJsDispatchOmission(epoch, 0, kNativeJsIdsGap);
}

void NativeProbeSink::NoteNativeJsDispatchInputUnavailable(const std::uint64_t epoch,
                                                           const std::uint64_t frame_id) noexcept {
  if (NativeJsDispatchActive(epoch))
    NoteNativeJsDispatchOmission(epoch, frame_id, kNativeJsInputGap);
}

NativeProbeSink::NativeJsInvocationSlot& NativeProbeSink::InvocationSlot(
    const std::size_t slot) const noexcept {
  const std::size_t segment =
      static_cast<std::size_t>(std::bit_width(slot / kInvocationFirstSegment + 1)) - 1;
  const std::size_t first = kInvocationFirstSegment * ((std::size_t{1} << segment) - 1);
  // SAFETY: ReserveNativeJsInvocationSlots allocated this segment with
  // kInvocationFirstSegment << segment slots before publishing a count past
  // first, and slot - first is below that.
  const auto slots =
      UNSAFE_BUFFERS(std::span(native_invocation_segments_[segment].load(std::memory_order_acquire),
                               kInvocationFirstSegment << segment));
  return slots[slot - first];
}

NativeProbeSink::NativeJsInvocationGapState& NativeProbeSink::InvocationGap(
    const std::size_t gap) noexcept {
  if (gap < kInvocationSlotGap)
    return native_invocation_gaps_[gap];
  return InvocationSlot((gap - kInvocationSlotGap) / 2).gaps[(gap - kInvocationSlotGap) % 2];
}

bool NativeProbeSink::ReserveNativeJsInvocationSlots(const std::size_t count) noexcept {
  if (count > kNativeJsInvocationSiteListLimit)
    return false;
  for (std::size_t segment = 0; segment < kInvocationSegments; ++segment) {
    const std::size_t first = kInvocationFirstSegment * ((std::size_t{1} << segment) - 1);
    if (first >= count)
      break;
    if (native_invocation_segments_[segment].load(std::memory_order_acquire))
      continue;
    auto* const slots =
        new (std::nothrow) NativeJsInvocationSlot[kInvocationFirstSegment << segment];
    if (!slots)
      return false;
    native_invocation_segments_[segment].store(slots, std::memory_order_release);
  }
  return true;
}

bool NativeProbeSink::MergeNativeJsInvocationSites(
    const std::span<const NativeJsInvocationSite> sites) noexcept {
  if (!std::all_of(sites.begin(), sites.end(), IsValidNativeJsInvocationSite))
    return false;
  // Records name sites by slot, so a slot never names another site.
  const auto retained = native_invocation_site_count_.load(std::memory_order_acquire);
  const std::size_t kept = std::min(retained, sites.size());
  for (std::size_t slot = 0; slot < kept; ++slot) {
    if (!IsSameNativeJsInvocationSite(sites[slot], InvocationSlot(slot).site))
      return false;
  }
  if (HasRepeatedNativeJsInvocationSite(sites) || !ReserveNativeJsInvocationSlots(sites.size()))
    return false;
  for (std::size_t slot = 0; slot < retained; ++slot) {
    InvocationSlot(slot).armed.store(slot < sites.size() && sites[slot].armed,
                                     std::memory_order_release);
  }
  for (std::size_t slot = retained; slot < sites.size(); ++slot) {
    auto& entry = InvocationSlot(slot);
    entry.site = sites[slot];
    entry.site.armed = true;
    entry.armed.store(sites[slot].armed, std::memory_order_release);
  }
  if (sites.size() > retained)
    native_invocation_site_count_.store(sites.size(), std::memory_order_release);
  native_invocation_revision_.fetch_add(1, std::memory_order_acq_rel);
  return true;
}

void NativeProbeSink::ConfigureNativeJsInvocation(
    const std::span<const NativeJsInvocationSite> sites,
    const bool digests,
    const bool valid) noexcept {
  const auto generation = config_generation_.load(std::memory_order_acquire);
  if (generation == 0 || (generation & 1U) != 0)
    return;
  if (!valid || !MergeNativeJsInvocationSites(sites)) {
    NoteNativeJsInvocationOmission(generation, 0, kInvocationInputGap);
    return;
  }
  const auto count = native_invocation_site_count_.load(std::memory_order_acquire);
  for (std::size_t slot = 0; slot < count; ++slot)
    InvocationSlot(slot).ordinal.store(0, std::memory_order_relaxed);
  native_invocation_request_ordinal_.store(0, std::memory_order_relaxed);
  native_invocation_open_.store(0, std::memory_order_relaxed);
  native_invocation_open_generation_.store(generation, std::memory_order_release);
  native_invocation_digest_generation_.store(digests ? generation : 0, std::memory_order_release);
  native_invocation_generation_.store(generation, std::memory_order_release);
}

void NativeProbeSink::UpdateNativeJsInvocationSites(
    const std::span<const NativeJsInvocationSite> sites,
    const bool valid) noexcept {
  const auto generation = native_invocation_generation_.load(std::memory_order_acquire);
  // Only a configuration that tracks functions takes a revision.
  if (generation == 0 || config_generation_.load(std::memory_order_acquire) != generation)
    return;
  if (!valid || !MergeNativeJsInvocationSites(sites))
    NoteNativeJsInvocationOmission(generation, 0, kInvocationInputGap);
}

bool NativeProbeSink::NativeJsInvocationActive(const std::uint64_t generation) const noexcept {
  // Called by V8 before any allocation; never invokes the frame-id provider,
  // whose Blink implementation re-enters V8.
  if (generation == 0 || (generation & 1U) != 0 ||
      config_generation_.load(std::memory_order_acquire) != generation ||
      native_invocation_generation_.load(std::memory_order_acquire) != generation ||
      native_invocation_site_count_.load(std::memory_order_acquire) == 0)
    return false;
  const auto categories = category_mask_.load(std::memory_order_relaxed);
  const bool active = (categories & NativeProbeCategoryMask(NativeProbeCategory::kVm)) != 0 &&
                      session_id_.load(std::memory_order_relaxed) != 0 &&
                      emitter_.load(std::memory_order_relaxed) != nullptr &&
                      MonotonicTimeNs() < expires_at_monotonic_ns_.load(std::memory_order_relaxed);
  std::atomic_thread_fence(std::memory_order_acquire);
  return active && config_generation_.load(std::memory_order_acquire) == generation;
}

std::uint64_t NativeProbeSink::NativeJsInvocationEpoch() const noexcept {
  const auto generation = config_generation_.load(std::memory_order_acquire);
  return NativeJsInvocationActive(generation) ? generation : 0;
}

std::uint64_t NativeProbeSink::NativeJsInvocationRevision(
    const std::uint64_t epoch) const noexcept {
  return NativeJsInvocationActive(epoch)
             ? native_invocation_revision_.load(std::memory_order_acquire)
             : 0;
}

std::size_t NativeProbeSink::CopyNativeJsInvocationSites(
    const std::uint64_t epoch,
    const std::size_t first,
    const std::span<NativeJsInvocationSite> out) const noexcept {
  if (!NativeJsInvocationActive(epoch))
    return 0;
  const auto count = native_invocation_site_count_.load(std::memory_order_acquire);
  for (std::size_t i = 0; i < out.size() && first < count && i < count - first; ++i) {
    const auto& entry = InvocationSlot(first + i);
    out[i] = entry.site;
    out[i].armed = entry.armed.load(std::memory_order_acquire);
    if (!out[i].armed)
      out[i].source_length = 0;
  }
  return count;
}

bool NativeProbeSink::IsNativeJsInvocationEnabled(const std::uint64_t epoch,
                                                  const std::uint32_t slot) const noexcept {
  return slot < native_invocation_site_count_.load(std::memory_order_acquire) &&
         InvocationSlot(slot).armed.load(std::memory_order_acquire) &&
         NativeJsInvocationActive(epoch);
}

bool NativeProbeSink::NativeJsInvocationDigests(const std::uint64_t epoch) const noexcept {
  return native_invocation_digest_generation_.load(std::memory_order_acquire) == epoch &&
         NativeJsInvocationActive(epoch);
}

bool NativeProbeSink::NoteNativeJsInvocationOmission(const std::uint64_t generation,
                                                     const std::uint64_t frame_id,
                                                     const std::size_t gap) noexcept {
  if (generation == 0 || (generation & 1U) != 0 ||
      (gap >= kInvocationSlotGap &&
       (gap - kInvocationSlotGap) / 2 >=
           native_invocation_site_count_.load(std::memory_order_acquire)))
    return false;
  static constexpr std::array<std::string_view, kInvocationSlotGap> kReasons{
      "native_js_invocation_transport_unavailable", "native_js_invocation_input_unavailable",
      "native_js_invocation_settle_unavailable", "native_js_invocation_ids_exhausted"};
  std::array<char, 64> text{};
  const std::string_view reason =
      gap < kInvocationSlotGap ? kReasons[gap]
      : (gap - kInvocationSlotGap) % 2 == kInvocationCompiledReason
          ? NativeJsSiteReason(text, "native_js_invocation_site_", (gap - kInvocationSlotGap) / 2,
                               "_compiled_before_arming")
          : NativeJsSiteReason(text, "native_js_invocation_site_", (gap - kInvocationSlotGap) / 2,
                               "_unsupported_function");
  auto& slot = InvocationGap(gap).retained;
  auto previous = slot.load(std::memory_order_acquire);
  // Odd generation is an in-flight claim; never overwrite a newer configuration.
  while (previous < generation - 1) {
    if (slot.compare_exchange_weak(previous, generation - 1, std::memory_order_acq_rel)) {
      const bool retained =
          RecordRuntimeBufferEvent(NativeProbeType::kGap, frame_id, reason, generation) != 0;
      auto claimed = generation - 1;
      slot.compare_exchange_strong(claimed, retained ? generation : previous,
                                   std::memory_order_acq_rel);
      // The ring counted this record's drop; the reason is written once the
      // ring has room.
      if (!retained)
        HoldNativeJsInvocationGap(gap, generation);
      // Another thread's record of it was refused before this one was taken, and
      // that thread may hold it only now. Pairs with the fence there.
      std::atomic_thread_fence(std::memory_order_seq_cst);
      if (retained && InvocationGap(gap).wanted.load(std::memory_order_relaxed) != 0)
        PublishNativeJsInvocationGaps(generation);
      return retained;
    }
  }
  return previous == generation;
}

void NativeProbeSink::HoldNativeJsInvocationGap(const std::size_t gap,
                                                const std::uint64_t generation) noexcept {
  auto& state = InvocationGap(gap);
  auto wanted = state.wanted.load(std::memory_order_acquire);
  while (wanted < generation) {
    if (!state.wanted.compare_exchange_weak(wanted, generation, std::memory_order_acq_rel))
      continue;
    // Only the writer that made wanted nonzero pushes, so a gap is on the
    // stack at most once.
    if (wanted == 0) {
      auto top = native_invocation_held_.load(std::memory_order_relaxed);
      do {
        state.next_held.store(top, std::memory_order_relaxed);
      } while (!native_invocation_held_.compare_exchange_weak(
          top, gap + 1, std::memory_order_release, std::memory_order_relaxed));
    }
    // The ring may have taken another thread's record of it since it refused
    // this one. Then nothing of it is held, and it must not be said to be.
    std::atomic_thread_fence(std::memory_order_seq_cst);
    if (state.retained.load(std::memory_order_relaxed) == generation)
      PublishNativeJsInvocationGaps(generation);
    SayReasonsHeld();
    return;
  }
}

void NativeProbeSink::PublishNativeJsInvocationGaps(const std::uint64_t generation) noexcept {
  if (generation == 0 || (generation & 1U) != 0 ||
      native_invocation_held_.load(std::memory_order_acquire) == 0)
    return;
  // Taking the whole stack at once means a node is never read after another
  // writer could push it again: it is pushed only once its wanted is cleared,
  // which happens below after its link is read.
  native_invocation_held_writers_.fetch_add(1, std::memory_order_relaxed);
  auto top = native_invocation_held_.exchange(0, std::memory_order_acq_rel);
  while (top != 0) {
    const std::size_t gap = static_cast<std::size_t>(top - 1);
    auto& state = InvocationGap(gap);
    top = state.next_held.load(std::memory_order_relaxed);
    const auto wanted = state.wanted.exchange(0, std::memory_order_acq_rel);
    // A gap that fails again is held again by NoteNativeJsInvocationOmission.
    // One an earlier configuration wanted is forgotten with it.
    if (wanted == generation) {
      if (state.retained.load(std::memory_order_acquire) != generation)
        NoteNativeJsInvocationOmission(generation, 0, gap);
    } else if (wanted > generation) {
      HoldNativeJsInvocationGap(gap, wanted);
    }
  }
  native_invocation_held_writers_.fetch_sub(1, std::memory_order_release);
  SayReasonsHeld();
}

bool NativeProbeSink::RecordNativeJsInvocationStart(
    const std::uint64_t epoch,
    const std::uint64_t frame_id,
    NativeJsInvocationStartPayload payload) noexcept {
  // No frame-id provider: Blink supplies the frame, and the provider would
  // re-enter V8 inside its runtime call.
  if (!NativeJsInvocationActive(epoch))
    return false;
  const std::uint64_t session_id = session_id_.load(std::memory_order_relaxed);
  const std::uint64_t monotonic_time_ns = MonotonicTimeNs();
  std::atomic_thread_fence(std::memory_order_acquire);
  if (config_generation_.load(std::memory_order_acquire) != epoch || session_id == 0)
    return false;
  PublishNativeJsInvocationGaps(epoch);
  // The ordinal is assigned below; the caller's value is not trusted.
  payload.site_ordinal = 0;
  const std::size_t site_slot = payload.site_slot;
  bool matches =
      frame_id != 0 && site_slot < native_invocation_site_count_.load(std::memory_order_acquire);
  if (matches) {
    // V8 asks IsNativeJsInvocationEnabled first on this thread, and revisions
    // arrive on it too, so a disarmed slot here is not an input fault.
    if (!InvocationSlot(site_slot).armed.load(std::memory_order_acquire))
      return false;
    const auto& site = InvocationSlot(site_slot).site;
    matches = payload.source_length == site.source_length &&
              payload.anchor_offset == site.anchor_offset &&
              payload.source_sha256 == site.source_sha256;
  }
  if (!matches || !IsValidNativeJsInvocationStartPayload(payload)) {
    NoteNativeJsInvocationOmission(epoch, frame_id, kInvocationInputGap);
    return false;
  }
  // Every reported start takes the next ordinal, so a dropped start leaves a
  // missing ordinal beside the ring's drop count.
  payload.site_ordinal = NextNativeJsOrdinal(InvocationSlot(site_slot).ordinal);
  NativeProbeEvent event;
  event.header.category = NativeProbeCategory::kVm;
  event.header.type = NativeProbeType::kJsInvocationStart;
  event.header.payload_size = static_cast<std::uint32_t>(kNativeJsInvocationPayloadSize);
  event.header.session_id = session_id;
  event.header.monotonic_time_ns = monotonic_time_ns;
  event.header.process_id = static_cast<std::uint32_t>(NativeOsProcessId());
  event.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  event.header.frame_id = frame_id;
  event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  event.inline_payload = EncodeNativeJsInvocationStartPayload(payload);
  const auto status = EmitStatus(event, epoch);
  if (status == NativeProbeEmitStatus::kAdmitted) {
    if (native_invocation_open_generation_.load(std::memory_order_acquire) == epoch)
      native_invocation_open_.fetch_add(1, std::memory_order_relaxed);
    return true;
  }
  // A full ring counts its own drop. Any other refusal is a transport gap.
  // Either way V8 neither wraps nor settles the call.
  if (status == NativeProbeEmitStatus::kRejected)
    NoteNativeJsInvocationOmission(epoch, frame_id, kInvocationTransportGap);
  return false;
}

void NativeProbeSink::RecordNativeJsInvocationSettle(
    const std::uint64_t epoch,
    const std::uint64_t frame_id,
    NativeJsInvocationSettlePayload payload) noexcept {
  if (!NativeJsInvocationActive(epoch))
    return;
  const std::uint64_t session_id = session_id_.load(std::memory_order_relaxed);
  const std::uint64_t monotonic_time_ns = MonotonicTimeNs();
  std::atomic_thread_fence(std::memory_order_acquire);
  if (config_generation_.load(std::memory_order_acquire) != epoch || session_id == 0)
    return;
  PublishNativeJsInvocationGaps(epoch);
  // V8 settles only a start this sink recorded, and each at most once. The
  // settle closes its start before its own record is attempted, so a refused
  // or dropped settle record never leaves the start open.
  CloseNativeJsInvocation(epoch);
  // A digest without the session's opt-in is refused, never stored.
  const bool digests =
      native_invocation_digest_generation_.load(std::memory_order_acquire) == epoch;
  if (frame_id == 0 ||
      payload.site_slot >= native_invocation_site_count_.load(std::memory_order_acquire) ||
      !IsValidNativeJsInvocationSettlePayload(payload) ||
      (!digests && payload.digest_state !=
                       static_cast<std::uint8_t>(NativeJsInvocationDigestState::kNotRequested))) {
    NoteNativeJsInvocationOmission(epoch, frame_id, kInvocationInputGap);
    return;
  }
  NativeProbeEvent event;
  event.header.category = NativeProbeCategory::kVm;
  event.header.type = NativeProbeType::kJsInvocationSettle;
  event.header.payload_size = static_cast<std::uint32_t>(kNativeJsInvocationPayloadSize);
  event.header.session_id = session_id;
  event.header.monotonic_time_ns = monotonic_time_ns;
  event.header.process_id = static_cast<std::uint32_t>(NativeOsProcessId());
  event.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  event.header.frame_id = frame_id;
  event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  event.inline_payload = EncodeNativeJsInvocationSettlePayload(payload);
  if (EmitStatus(event, epoch) == NativeProbeEmitStatus::kRejected)
    NoteNativeJsInvocationOmission(epoch, frame_id, kInvocationTransportGap);
}

void NativeProbeSink::CloseNativeJsInvocation(const std::uint64_t generation) noexcept {
  if (native_invocation_open_generation_.load(std::memory_order_acquire) != generation)
    return;
  auto open = native_invocation_open_.load(std::memory_order_relaxed);
  while (open > 0 && !native_invocation_open_.compare_exchange_weak(open, open - 1,
                                                                    std::memory_order_relaxed)) {
  }
}

void NativeProbeSink::NoteNativeJsInvocationStatus(
    const std::uint64_t epoch,
    const std::uint32_t slot,
    const NativeJsInvocationSiteStatus status) noexcept {
  if (slot >= native_invocation_site_count_.load(std::memory_order_acquire) ||
      !NativeJsInvocationActive(epoch))
    return;
  const std::size_t slot_gap = kInvocationSlotGap + 2 * std::size_t{slot};
  if (status == NativeJsInvocationSiteStatus::kCompiledBeforeArming)
    NoteNativeJsInvocationOmission(epoch, 0, slot_gap + kInvocationCompiledReason);
  else if (status == NativeJsInvocationSiteStatus::kUnsupportedFunction)
    NoteNativeJsInvocationOmission(epoch, 0, slot_gap + kInvocationUnsupportedReason);
  else if (status == NativeJsInvocationSiteStatus::kIdsExhausted)
    NoteNativeJsInvocationOmission(epoch, 0, kInvocationIdsGap);
}

void NativeProbeSink::NoteNativeJsInvocationInputUnavailable(
    const std::uint64_t epoch,
    const std::uint64_t frame_id) noexcept {
  if (!NativeJsInvocationActive(epoch))
    return;
  PublishNativeJsInvocationGaps(epoch);
  NoteNativeJsInvocationOmission(epoch, frame_id, kInvocationInputGap);
}

void NativeProbeSink::NoteNativeJsInvocationSettleUnavailable(
    const std::uint64_t epoch,
    const std::uint64_t frame_id,
    const std::uint32_t invocation_id) noexcept {
  if (invocation_id == 0 || !NativeJsInvocationActive(epoch))
    return;
  CloseNativeJsInvocation(epoch);
  NoteNativeJsInvocationOmission(epoch, frame_id, kInvocationSettleGap);
}

void NativeProbeSink::SetNativeJsInvocationContextProvider(
    const NativeJsInvocationContextProvider provider) noexcept {
  native_invocation_context_provider_.store(provider, std::memory_order_release);
}

NativeJsInvocationContext NativeProbeSink::CurrentNativeJsInvocation() const noexcept {
  const auto provider = native_invocation_context_provider_.load(std::memory_order_acquire);
  const auto generation = config_generation_.load(std::memory_order_acquire);
  if (!provider || !NativeJsInvocationActive(generation))
    return {};
  NativeJsInvocationContext context = provider();
  // Anything inconsistent is not observed rather than guessed.
  if (!IsValidNativeJsInvocationContext(context.state, context.invocation_id))
    return {};
  return context;
}

void NativeProbeSink::RecordNativeJsInvocationRequestSlow(const std::int32_t request_id) noexcept {
  const auto generation = config_generation_.load(std::memory_order_acquire);
  if (request_id == 0 || !NativeJsInvocationActive(generation) ||
      (category_mask_.load(std::memory_order_relaxed) &
       NativeProbeCategoryMask(NativeProbeCategory::kNetwork)) == 0)
    return;
  const auto provider = native_invocation_context_provider_.load(std::memory_order_acquire);
  if (!provider)
    return;
  const NativeJsInvocationContext context = provider();
  NativeJsInvocationRequestPayload payload;
  if (context.state == static_cast<std::uint8_t>(NativeJsInvocationContextState::kInside) &&
      context.invocation_id != 0) {
    payload.state = context.state;
    payload.invocation_id = context.invocation_id;
  } else if (context.state == static_cast<std::uint8_t>(NativeJsInvocationContextState::kNone) &&
             !context.script_on_stack &&
             native_invocation_open_generation_.load(std::memory_order_acquire) == generation &&
             native_invocation_open_.load(std::memory_order_relaxed) > 0) {
    // A deferred loader start while an invocation may be open: recorded as
    // unknown, never assigned to it.
    payload.state = static_cast<std::uint8_t>(NativeJsInvocationContextState::kUnknown);
  } else {
    return;
  }
  const NativeProbeFrameIdProvider frame_id_provider =
      frame_id_provider_.load(std::memory_order_relaxed);
  const std::uint64_t frame_id = frame_id_provider ? frame_id_provider() : 0;
  if (!IsValidNativeJsInvocationRequestPayload(payload)) {
    NoteNativeJsInvocationOmission(generation, frame_id, kInvocationInputGap);
    return;
  }
  payload.ordinal = NextNativeJsOrdinal(native_invocation_request_ordinal_);
  const std::uint64_t session_id = session_id_.load(std::memory_order_relaxed);
  NativeProbeEvent event;
  event.header.category = NativeProbeCategory::kVm;
  event.header.type = NativeProbeType::kJsInvocationRequest;
  event.header.payload_size = static_cast<std::uint32_t>(kNativeJsInvocationPayloadSize);
  event.header.session_id = session_id;
  event.header.monotonic_time_ns = MonotonicTimeNs();
  event.header.process_id = static_cast<std::uint32_t>(NativeOsProcessId());
  event.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  event.header.frame_id = frame_id;
  event.header.request_id = static_cast<std::uint64_t>(static_cast<std::uint32_t>(request_id));
  event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  event.inline_payload = EncodeNativeJsInvocationRequestPayload(payload);
  if (EmitStatus(event, generation) == NativeProbeEmitStatus::kRejected)
    NoteNativeJsInvocationOmission(generation, frame_id, kInvocationTransportGap);
}

namespace {
// Per renderer thread and configuration.
constexpr std::size_t kGuestInvocationLimit = 128, kGuestDocumentLimit = 16;
struct GuestInvocationState final {
  std::uint64_t instance = 0, invocation = 0, frame = 0, document_high = 0, document_low = 0,
                dispatch_sequence = 0;
  // V8's resolved parent activation, or 0. Ancestors are never reclaimed.
  std::uint64_t parent = 0;
  // guest_thread.use_clock at this activation's latest sample.
  std::uint64_t last_use = 0;
  // The adapter site of this activation's dispatcher function.
  std::uint32_t site = 0;
  NativeProbeEvent invocation_event{};
};
// kUnsent: the next sample carries the module bytes. kPending: the dispatch
// module_token carried them and the browser verdict is unknown; samples bind
// to that in-flight module. kAccepted: samples carry no bytes. A rejection
// returns the binding to kUnsent.
enum class GuestModuleState : std::uint8_t { kUnsent, kPending, kAccepted };
struct GuestDocumentBinding final {
  std::uint64_t frame = 0, high = 0, low = 0, context = 0;
  std::uint64_t module_token = 0, module_writes_before_send = 0;
  std::uint64_t last_use = 0;
  GuestModuleState module = GuestModuleState::kUnsent;
  // Rejected transfers; a verdict lost from the ring is not one.
  std::uint8_t module_attempts = 0;
};
struct GuestThreadState final {
  std::uint64_t generation = 0;
  // Orders samples on this thread, so a full table replaces its least
  // recently sampled entry.
  std::uint64_t use_clock = 0;
  std::array<GuestInvocationState, kGuestInvocationLimit> invocations{};
  std::array<GuestDocumentBinding, kGuestDocumentLimit> documents{};
  // The guest state RecordNativeWasmGuest resolves into, and its reentry
  // flags. A configuration reset leaves them to the sample that holds them.
  NativeGuestSnapshot snapshot{};
  bool snapshot_busy = false;
  bool snapshot_cancelled = false;
};
struct GuestSnapshotGuard final {
  explicit GuestSnapshotGuard(GuestThreadState& guest) noexcept : guest_(guest) {
    guest_->snapshot_busy = true;
    guest_->snapshot_cancelled = false;
  }
  ~GuestSnapshotGuard() { guest_->snapshot_busy = false; }
  GuestSnapshotGuard(const GuestSnapshotGuard&) = delete;
  GuestSnapshotGuard& operator=(const GuestSnapshotGuard&) = delete;

 private:
  const raw_ref<GuestThreadState> guest_;
};
void ResetGuestThread(GuestThreadState& guest_thread, std::uint64_t generation) noexcept {
  // Reset one small record at a time, not a 42 KiB aggregate stack temporary.
  for (auto& state : guest_thread.invocations)
    state = {};
  for (auto& document : guest_thread.documents)
    document = {};
  guest_thread.use_clock = 0;
  guest_thread.generation = generation;
}
// This thread's guest state of `generation`, or null without any: a read
// never allocates or resets.
GuestThreadState* FindGuestThread(std::uint64_t generation) noexcept {
  SinkThreadState* const state = FindSinkThreadState();
  GuestThreadState* const guest = state ? state->guest.get() : nullptr;
  return guest && guest->generation == generation ? guest : nullptr;
}
// Made by a thread's first guest sample admitted while capture is active,
// and reset when the configuration changes.
GuestThreadState& EnsureGuestThread(std::uint64_t generation) {
  SinkThreadState& state = EnsureSinkThreadState();
  if (!state.guest) {
    state.guest = std::make_unique<GuestThreadState>();
  }
  if (state.guest->generation != generation) {
    ResetGuestThread(*state.guest, generation);
  }
  return *state.guest;
}
// A binding caches only what the browser holds for its document, so a full
// table replaces the least recently sampled binding (an unused one first)
// instead of refusing a new document. A replaced document that is still
// live resends its module once and the browser answers from its own binding.
GuestDocumentBinding& ClaimGuestDocument(GuestThreadState& guest_thread,
                                         std::uint64_t frame,
                                         std::uint64_t context,
                                         std::uint64_t high,
                                         std::uint64_t low) noexcept {
  auto& documents = guest_thread.documents;
  auto found = std::find_if(documents.begin(), documents.end(), [&](const auto& entry) {
    return entry.frame == frame && entry.context == context && entry.high == high &&
           entry.low == low;
  });
  if (found == documents.end()) {
    found = std::min_element(documents.begin(), documents.end(),
                             [](const auto& a, const auto& b) { return a.last_use < b.last_use; });
    *found = {};
    found->frame = frame;
    found->context = context;
    found->high = high;
    found->low = low;
  }
  found->last_use = ++guest_thread.use_clock;
  return *found;
}
// Activations have no exit callback. A full table reclaims the least recently
// sampled activation that is not an ancestor of the current one; ancestors
// are the chain of V8-resolved parents, which strictly descends because
// invocation IDs grow with entry. Without stack switching, every other entry
// has returned. One still running above an unresolved parent is sampled as a
// new activation if it reaches another boundary. Null when all are ancestors.
GuestInvocationState* ClaimGuestInvocation(GuestThreadState& guest_thread,
                                           const NativeWasmGuestStateView& view) noexcept {
  auto& invocations = guest_thread.invocations;
  std::array<bool, kGuestInvocationLimit> ancestor{};
  for (std::uint64_t id =
           view.parent == NativeWasmGuestParent::kResolved ? view.parent_invocation_id : 0;
       id;) {
    std::uint64_t next = 0;
    for (std::size_t i = 0; i < invocations.size(); ++i)
      if (invocations[i].invocation == id) {
        ancestor[i] = true;
        next = invocations[i].parent < id ? invocations[i].parent : 0;
        break;
      }
    id = next;
  }
  GuestInvocationState* victim = nullptr;
  for (std::size_t i = 0; i < invocations.size(); ++i) {
    auto& entry = invocations[i];
    if (!entry.invocation)
      return &entry;
    if (!ancestor[i] && (!victim || entry.last_use < victim->last_use))
      victim = &entry;
  }
  if (victim)
    *victim = {};
  return victim;
}
struct GuestParentLink final {
  std::uint64_t invocation = 0, dispatch = 0;
  bool unresolved = false;
};
// The exact outer dispatch is the parent activation's retained dispatch that
// is still current: the same value host records use as their parent. Every
// later boundary of the parent, and every boundary without identity, revokes
// it, so a missing value is reported rather than replaced by an older one.
GuestParentLink ResolveGuestParent(const GuestThreadState& guest_thread,
                                   const NativeWasmGuestStateView& view,
                                   std::uint64_t frame,
                                   std::uint64_t document_high,
                                   std::uint64_t document_low) noexcept {
  if (view.parent == NativeWasmGuestParent::kNone)
    return {};
  if (view.parent != NativeWasmGuestParent::kResolved || !view.parent_invocation_id ||
      view.parent_invocation_id == view.invocation_id)
    return {0, 0, true};
  for (const auto& state : guest_thread.invocations)
    if (state.invocation == view.parent_invocation_id && state.frame == frame &&
        state.document_high == document_high && state.document_low == document_low &&
        state.dispatch_sequence)
      return {view.parent_invocation_id, state.dispatch_sequence, false};
  return {view.parent_invocation_id, 0, true};
}

SinkThreadState::SinkThreadState() = default;
SinkThreadState::~SinkThreadState() = default;

}  // namespace
void NativeProbeSink::NoteNativeGuestOmission(std::uint64_t generation,
                                              std::uint64_t frame,
                                              std::size_t kind,
                                              std::string_view reason) noexcept {
  if (kind < native_guest_gap_generations_.size())
    WriteGapOnce(native_guest_gap_generations_[kind], generation, frame, reason, generation);
}
void NativeProbeSink::InvalidateNativeWasmGuest(const NativeWasmGuestStateView& view) noexcept {
  const auto* adapter = native_guest_adapter_.load(std::memory_order_acquire);
  if (!adapter || !FindNativeGuestSite(*adapter, view.function_index, view.module_byte_offset))
    return;
  const auto generation = config_generation_.load(std::memory_order_acquire);
  // Another configuration's state, or none, holds no dispatch to revoke.
  GuestThreadState* const guest_thread = FindGuestThread(generation);
  if (!view.instance_id || !view.invocation_id) {
    if (guest_thread)
      for (auto& state : guest_thread->invocations)
        state.dispatch_sequence = 0;
    NoteNativeGuestOmission(generation, 0, kGuestRuntimeIdentityGap,
                            "native_guest_runtime_identity_unavailable");
    return;
  }
  if (guest_thread)
    for (auto& state : guest_thread->invocations)
      if (state.instance == view.instance_id && state.invocation == view.invocation_id)
        state.dispatch_sequence = 0;
}
void NativeProbeSink::ConfigureNativeWasmGuest(
    std::shared_ptr<const NativeWasmGuestAdapter> adapter,
    NativeGuestCaptureEmitter capture,
    NativeGuestHostEmitter host) noexcept {
  native_guest_capture_.store(capture, std::memory_order_release);
  native_guest_host_.store(host, std::memory_order_release);
  if (!adapter || !IsValidNativeGuestAdapterShape(*adapter)) {
    native_guest_adapter_.store(nullptr, std::memory_order_release);
    return;
  }
  // One immutable startup recipe intentionally retained for process lifetime:
  // hot callback loads cannot block on an atomic shared_ptr implementation.
  // Only this serialized control sequence reads or writes the retained copy.
  const NativeWasmGuestAdapter* retained =
      native_guest_retained_adapter_.load(std::memory_order_relaxed);
  if (!retained) {
    retained = new NativeWasmGuestAdapter(*adapter);
    native_guest_retained_adapter_.store(retained, std::memory_order_relaxed);
  }
  if (retained->json != adapter->json) {
    native_guest_adapter_.store(nullptr, std::memory_order_release);
    NoteNativeGuestOmission(config_generation_.load(std::memory_order_acquire), 0,
                            kGuestAdapterRestartGap, "native_guest_adapter_restart_required");
    return;
  }
  native_guest_adapter_.store(retained, std::memory_order_release);
}
void NativeProbeSink::NoteNativeGuestModuleStatus(std::uint64_t module_token,
                                                  bool accepted) noexcept {
  if (!module_token || module_token > (UINT64_MAX >> 1U))
    return;
  const auto slot = native_guest_module_status_next_.fetch_add(1, std::memory_order_relaxed) %
                    native_guest_module_status_.size();
  native_guest_module_status_[slot].store((module_token << 1U) | (accepted ? 1U : 0U),
                                          std::memory_order_release);
}
NativeProbeSink::GuestModuleVerdict NativeProbeSink::NativeGuestModuleVerdict(
    std::uint64_t token,
    std::uint64_t writes_before_send) const noexcept {
  for (const auto& entry : native_guest_module_status_) {
    const auto value = entry.load(std::memory_order_acquire);
    if (value >> 1U == token)
      return value & 1U ? GuestModuleVerdict::kAccepted : GuestModuleVerdict::kRejected;
  }
  // Read after the scan: a write counted here but not yet stored only costs
  // one resend, which the browser answers from its own binding.
  return native_guest_module_status_next_.load(std::memory_order_acquire) - writes_before_send >=
                 native_guest_module_status_.size()
             ? GuestModuleVerdict::kLost
             : GuestModuleVerdict::kPending;
}
std::optional<std::uint32_t> NativeProbeSink::ClaimNativeGuestSample(
    const std::uint64_t generation,
    const std::uint32_t limit) noexcept {
  const auto tag = static_cast<std::uint32_t>(generation);
  auto word = native_guest_samples_.load(std::memory_order_acquire);
  for (;;) {
    const auto owner = static_cast<std::uint32_t>(word >> 32U);
    const auto ahead = static_cast<std::int32_t>(tag - owner);
    // A replacement configuration owns the budget; this work is stale.
    if (ahead < 0)
      return std::nullopt;
    const auto claimed = ahead ? 0U : static_cast<std::uint32_t>(word);
    if (claimed >= limit)
      return std::nullopt;
    if (native_guest_samples_.compare_exchange_weak(
            word, (static_cast<std::uint64_t>(tag) << 32U) | (claimed + 1U),
            std::memory_order_acq_rel))
      return claimed;
  }
}
bool NativeProbeSink::NativeGuestSampleLimitReached(const std::uint64_t generation,
                                                    const std::uint32_t limit) const noexcept {
  // ClaimNativeGuestSample's refusal test, read once.
  const auto word = native_guest_samples_.load(std::memory_order_acquire);
  const auto ahead = static_cast<std::int32_t>(static_cast<std::uint32_t>(generation) -
                                               static_cast<std::uint32_t>(word >> 32U));
  return ahead < 0 || (ahead == 0 && static_cast<std::uint32_t>(word) >= limit);
}
void NativeProbeSink::ReleaseNativeGuestSample(const std::uint64_t generation,
                                               const std::uint32_t index) noexcept {
  // Only the newest claim is given back, so every index stays unique. If
  // another thread claimed since, this index stays used: the budget is one
  // sample smaller, and the refused sample is still a gap in its own slots.
  auto expected = (static_cast<std::uint64_t>(static_cast<std::uint32_t>(generation)) << 32U) |
                  (static_cast<std::uint64_t>(index) + 1U);
  native_guest_samples_.compare_exchange_strong(expected, expected - 1U, std::memory_order_acq_rel);
}
void NativeProbeSink::SetNativeWasmGuestRuntime(NativeWasmGuestContextProvider context,
                                                NativeWasmGuestReset reset) noexcept {
  native_guest_context_.store(context, std::memory_order_release);
  native_guest_reset_.store(reset, std::memory_order_release);
}
void NativeProbeSink::SetNativeWasmLimitProbe(const NativeWasmLimitProbe probe) noexcept {
  native_wasm_limit_probe_.store(probe, std::memory_order_release);
}
void NativeProbeSink::ProbeNativeWasmLimits() const noexcept {
  if (const auto probe = native_wasm_limit_probe_.load(std::memory_order_acquire))
    probe();
}
bool NativeProbeSink::IsNativeWasmGuestEnabled() const noexcept {
  // Keep invalidating parents at matching dispatches after the sample cap.
  return native_guest_adapter_.load(std::memory_order_acquire) &&
         native_guest_capture_.load(std::memory_order_acquire) && IsVmCaptureEnabled() &&
         IsArtifactCaptureEnabled();
}
bool NativeProbeSink::IsNativeWasmGuestDispatchSite(
    std::uint32_t function_index,
    std::uint32_t module_byte_offset) const noexcept {
  // Engine ancestry markers must survive sample caps and metadata rejection.
  // This predicate describes the immutable recipe, not capture admission.
  const auto* adapter = native_guest_adapter_.load(std::memory_order_acquire);
  return adapter && FindNativeGuestSite(*adapter, function_index, module_byte_offset);
}
bool NativeProbeSink::IsNativeWasmGuestDispatcherFunction(
    std::uint32_t function_index) const noexcept {
  // Like the site predicate, recipe identity rather than capture admission.
  const auto* adapter = native_guest_adapter_.load(std::memory_order_acquire);
  return adapter && FindNativeGuestDispatcher(*adapter, function_index);
}
NativeWasmGuestModuleDecision NativeProbeSink::AdmitNativeWasmGuestModule(
    std::span<const std::uint8_t> module,
    std::uint32_t function_index) const noexcept {
  const auto* adapter = native_guest_adapter_.load(std::memory_order_acquire);
  // Capture state is transient; the engine resets remembered rejections when
  // the enabled interval or capture epoch changes.
  if (!adapter || !FindNativeGuestDispatcher(*adapter, function_index) ||
      !IsNativeWasmGuestEnabled())
    return NativeWasmGuestModuleDecision::kNotDispatcher;
  return !module.empty() && NativeGuestDigest(module) == adapter->module_sha256
             ? NativeWasmGuestModuleDecision::kAdmit
             : NativeWasmGuestModuleDecision::kRejectModule;
}
void NativeProbeSink::RecordNativeWasmGuest(std::uint64_t execution_context_id,
                                            std::uint64_t frame_id,
                                            std::string_view source_url,
                                            std::span<const std::uint8_t> module_bytes,
                                            const NativeWasmGuestStateView& view,
                                            std::uint64_t document_token_high,
                                            std::uint64_t document_token_low) noexcept {
  const auto generation = config_generation_.load(std::memory_order_acquire);
  const auto* adapter = native_guest_adapter_.load(std::memory_order_acquire);
  // A helper br_table in an opcode handler is not a guest instruction boundary.
  std::uint32_t site_index = 0;
  const auto* site = adapter ? FindNativeGuestSite(*adapter, view.function_index,
                                                   view.module_byte_offset, &site_index)
                             : nullptr;
  if (!site)
    return;
  // Another configuration's state, or none, holds no activation of this one.
  GuestThreadState* const current = FindGuestThread(generation);
  if (!view.instance_id || !view.invocation_id) {
    if (current)
      for (auto& state : current->invocations)
        state.dispatch_sequence = 0;
    NoteNativeGuestOmission(generation, frame_id, kGuestRuntimeIdentityGap,
                            "native_guest_runtime_identity_unavailable");
    return;
  }
  GuestInvocationState* state = nullptr;
  if (current)
    for (auto& slot : current->invocations)
      if (slot.instance == view.instance_id && slot.invocation == view.invocation_id) {
        state = &slot;
        break;
      }
  if (state)
    state->dispatch_sequence = 0;
  if (!IsNativeWasmGuestEnabled() || module_bytes.empty() || source_url.empty() ||
      source_url.size() > kNativeArtifactMaxUrlBytes || !execution_context_id || !frame_id ||
      !(document_token_high || document_token_low))
    return;
  VmAdmission admission;
  if (!SnapshotVmAdmission(admission) || admission.generation != generation)
    return;
  admission.frame_id = frame_id;
  if (native_guest_capped_generation_.load(std::memory_order_acquire) >= generation) {
    NoteNativeGuestOmission(generation, frame_id, kGuestSampleLimitGap,
                            "native_guest_sample_limit");
    return;
  }
  // The same state `state` points into when it was found above.
  GuestThreadState& guest_thread = EnsureGuestThread(generation);
  auto* document = &ClaimGuestDocument(guest_thread, frame_id, execution_context_id,
                                       document_token_high, document_token_low);
  if (document->module == GuestModuleState::kPending) {
    switch (NativeGuestModuleVerdict(document->module_token, document->module_writes_before_send)) {
      case GuestModuleVerdict::kAccepted:
        document->module = GuestModuleState::kAccepted;
        break;
      case GuestModuleVerdict::kRejected:
        document->module = GuestModuleState::kUnsent;
        ++document->module_attempts;
        break;
      case GuestModuleVerdict::kLost:
        // Resend: an accepted binding is confirmed at once, a rejected one
        // retries within its attempts.
        document->module = GuestModuleState::kUnsent;
        break;
      case GuestModuleVerdict::kPending:
        break;
    }
  }
  // While a transfer is pending, later samples bind to the browser's in-flight
  // module; if it is rejected the browser marks those dispatches lost.
  const bool send_module = document->module == GuestModuleState::kUnsent;
  if (send_module && document->module_attempts >= kNativeGuestModuleAttemptLimit) {
    NoteNativeGuestOmission(generation, frame_id, kGuestModuleUnavailableGap,
                            "native_guest_module_unavailable");
    return;
  }
  if (!state) {
    if (NativeGuestDigest(module_bytes) != adapter->module_sha256)
      return;
    state = ClaimGuestInvocation(guest_thread, view);
    if (!state) {
      NoteNativeGuestOmission(generation, frame_id, kGuestInvocationLimitGap,
                              "native_guest_invocation_limit");
      return;
    }
    state->instance = view.instance_id;
    state->invocation = view.invocation_id;
    state->parent = view.parent == NativeWasmGuestParent::kResolved ? view.parent_invocation_id : 0;
    state->frame = frame_id;
    state->document_high = document_token_high;
    state->document_low = document_token_low;
    state->site = site_index;
  }
  if (state->frame != frame_id || state->document_high != document_token_high ||
      state->document_low != document_token_low || state->site != site_index)
    return;
  state->last_use = ++guest_thread.use_clock;
  if (guest_thread.snapshot_busy) {
    guest_thread.snapshot_cancelled = true;
    NoteNativeGuestOmission(generation, frame_id, kGuestSnapshotGap,
                            "native_guest_snapshot_reentry");
    return;
  }
  const auto refuse_at_sample_limit = [&] {
    auto previous = native_guest_capped_generation_.load(std::memory_order_acquire);
    while (previous < generation && !native_guest_capped_generation_.compare_exchange_weak(
                                        previous, generation, std::memory_order_acq_rel)) {
    }
    NoteNativeGuestOmission(generation, frame_id, kGuestSampleLimitGap,
                            "native_guest_sample_limit");
  };
  // A spent sample limit refuses the capture whatever its module needs, so it
  // is named before the credit is asked (protocol/native-wasm-guest-v1.md).
  if (NativeGuestSampleLimitReached(generation, adapter->sample_limit)) {
    refuse_at_sample_limit();
    return;
  }
  // A module the credit cannot take is refused before the snapshot, a sample
  // index or a sequence number, so it fills no slot, and it is named once per
  // configuration like the other guest omissions. The document stays unsent,
  // so its next sample offers the bytes again.
  const auto module_copy = send_module ? module_bytes : std::span<const std::uint8_t>{};
  if (!ChargeWasmModule(module_copy)) {
    NoteNativeGuestOmission(generation, frame_id, kGuestModuleBacklogGap,
                            "native_guest_module_backlog");
    return;
  }
  WasmModuleCredit credit(*this, module_copy.size());
  GuestSnapshotGuard snapshot_guard(guest_thread);
  auto& snapshot = guest_thread.snapshot;
  if (!ResolveNativeGuestSnapshot(*site, view, snapshot) || guest_thread.snapshot_cancelled) {
    NoteNativeGuestOmission(generation, frame_id, kGuestSnapshotGap,
                            "native_guest_state_unavailable");
    return;
  }
  // Every site claims from this one budget, so sites share one sample limit.
  // A claim is one atomic step whatever the limit.
  const auto claimed = ClaimNativeGuestSample(generation, adapter->sample_limit);
  if (!claimed) {
    // Another thread took the last sample after the check above.
    refuse_at_sample_limit();
    return;
  }
  const std::uint32_t sample_index = *claimed;
  NativeGuestCapture capture;
  auto& event = capture.dispatch;
  event.header.category = NativeProbeCategory::kVm;
  event.header.type = NativeProbeType::kWasmGuestDispatch;
  event.header.payload_size = 128;
  event.header.session_id = admission.session_id;
  event.header.process_id = admission.process_id;
  event.header.thread_id = admission.thread_id;
  event.header.frame_id = frame_id;
  event.header.monotonic_time_ns = admission.monotonic_time_ns;
  const bool new_marker = !state->invocation_event.header.sequence_number;
  if (new_marker) {
    auto& invocation = state->invocation_event;
    invocation.header = event.header;
    invocation.header.type = NativeProbeType::kWasmGuestInvocation;
    invocation.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
    NativeWasmGuestInvocationPayload payload;
    payload.function_index = view.function_index;
    payload.instance_id = view.instance_id;
    payload.invocation_id = view.invocation_id;
    const auto parent =
        ResolveGuestParent(guest_thread, view, frame_id, document_token_high, document_token_low);
    payload.parent_invocation_id = parent.invocation;
    payload.parent_dispatch_sequence_number = parent.dispatch;
    if (parent.unresolved)
      NoteNativeGuestOmission(generation, frame_id, kGuestParentUnresolvedGap,
                              "native_guest_parent_unresolved");
    payload.site_index = site_index;
    // The JavaScript invocation this guest activation began in.
    const NativeJsInvocationContext js_invocation = CurrentNativeJsInvocation();
    payload.js_invocation_state = js_invocation.state;
    payload.js_invocation_id = js_invocation.invocation_id;
    for (std::size_t i = 0; i < 32; ++i)
      payload.recipe_sha256[i] = static_cast<std::byte>(adapter->recipe_sha256[i]);
    invocation.inline_payload = EncodeNativeWasmGuestInvocationPayload(payload);
  }
  capture.invocation = state->invocation_event;
  capture.invocation_is_new = new_marker;
  event.header.sequence_number = next_sequence_.fetch_add(1, std::memory_order_relaxed);
  event.header.parent_event_id = capture.invocation.header.sequence_number;
  NativeWasmGuestDispatchPayload payload;
  payload.function_index = view.function_index;
  payload.module_byte_offset = view.module_byte_offset;
  payload.selector = view.selector;
  payload.table_count = view.table_count;
  payload.sample_index = sample_index;
  payload.instance_id = view.instance_id;
  payload.invocation_id = view.invocation_id;
  payload.guest_pc = snapshot.pc;
  payload.raw_pc_bits = snapshot.raw_pc;
  payload.memory_base = snapshot.memory_base;
  payload.memory_length = snapshot.memory_length;
  payload.pc_local_index = site->pc_local_index;
  payload.pc_adjustment = site->pc_adjustment;
  payload.memory_index = site->memory_index;
  payload.opcode = snapshot.opcode;
  for (std::size_t i = 0; i < 32; ++i)
    payload.recipe_sha256[i] = static_cast<std::byte>(adapter->recipe_sha256[i]);
  event.inline_payload = EncodeNativeWasmGuestDispatchPayload(payload);
  capture.execution_context_id = execution_context_id;
  capture.document_token_high = document_token_high;
  capture.document_token_low = document_token_low;
  capture.source_url = source_url;
  capture.adapter_json = adapter->json;
  capture.module_bytes = module_copy;
  capture.bytecode_bytes = std::span(snapshot.bytes.data(), snapshot.memory_length);
  const auto writes_before_send =
      send_module ? native_guest_module_status_next_.load(std::memory_order_acquire) : 0;
  const auto emit = native_guest_capture_.load(std::memory_order_acquire);
  constexpr std::string_view kUnavailable = "native_guest_transport_unavailable";
  const std::string_view refused =
      SendWasmObservation(guest_thread.snapshot_cancelled ||
                              config_generation_.load(std::memory_order_acquire) != generation,
                          emit, capture, generation, kUnavailable, credit);
  if (!refused.empty()) {
    // Nothing reached the browser. The sample index is free again, and each
    // sequence number this sample took becomes a gap in its own slot; a new
    // marker is dropped so the next sample of the activation takes another.
    ReleaseNativeGuestSample(generation, sample_index);
    FillSequenceGap(event.header, refused, generation);
    if (new_marker) {
      FillSequenceGap(state->invocation_event.header, refused, generation);
      state->invocation_event = {};
    }
    return;
  }
  if (config_generation_.load(std::memory_order_acquire) != generation)
    return;  // Sent under a retired configuration, whose state is discarded.
  if (send_module) {
    document->module = GuestModuleState::kPending;
    document->module_token = event.header.sequence_number;
    document->module_writes_before_send = writes_before_send;
  }
  state->dispatch_sequence = event.header.sequence_number;
}
bool NativeProbeSink::TryRecordNativeGuestHost(NativeProbeEvent& event,
                                               std::uint64_t generation) noexcept {
  const auto* adapter = native_guest_adapter_.load(std::memory_order_acquire);
  const auto context_provider = native_guest_context_.load(std::memory_order_acquire);
  const auto emit = native_guest_host_.load(std::memory_order_acquire);
  if (!adapter || !context_provider || !emit)
    return false;
  GuestThreadState* const guest_thread = FindGuestThread(generation);
  if (!guest_thread)
    return false;
  // An empty import list proves no host association, so it needs no walk.
  if (std::none_of(adapter->sites.begin(),
                   adapter->sites.begin() + static_cast<std::ptrdiff_t>(adapter->site_count),
                   [](const NativeWasmGuestSite& site) { return site.import_call_count != 0; }))
    return false;
  // The host belongs to the innermost selected activation of any site. Each
  // walk finds the nearest activation of one dispatcher function; engine
  // invocation identities grow with entry, so among activations on the current
  // stack the largest is the innermost. Only that site's imports attribute the
  // host: an outer site's import list never claims an inner interpreter's call.
  NativeWasmGuestContext context;
  const NativeWasmGuestSite* site = nullptr;
  for (std::size_t i = 0; i < adapter->site_count; ++i) {
    const auto& candidate = adapter->sites[i];
    NativeWasmGuestContext found;
    if (!context_provider(candidate.function_index, &found) ||
        found.function_index != candidate.function_index)
      continue;
    if (!site || found.invocation_id > context.invocation_id) {
      context = found;
      site = &candidate;
    }
  }
  if (!site)
    return false;
  const auto end =
      site->import_call_offsets.begin() + static_cast<std::ptrdiff_t>(site->import_call_count);
  if (std::find(site->import_call_offsets.begin(), end, context.import_module_byte_offset) == end)
    return false;
  for (auto& state : guest_thread->invocations) {
    if (state.instance != context.instance_id || state.invocation != context.invocation_id ||
        state.frame != event.header.frame_id || !state.dispatch_sequence)
      continue;
    event.header.parent_event_id = state.dispatch_sequence;
    if (emit(event, generation))
      return true;
    event.header.parent_event_id = 0;
    state.dispatch_sequence = 0;
    NoteNativeGuestOmission(generation, event.header.frame_id, kGuestHostTransportGap,
                            "native_guest_host_transport_unavailable");
    return false;
  }
  return false;
}
}  // namespace reb
