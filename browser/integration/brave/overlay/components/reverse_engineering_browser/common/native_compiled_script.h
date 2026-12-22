// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_COMPILED_SCRIPT_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_COMPILED_SCRIPT_H_
#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <span>
#include <string_view>

#include "base/memory/raw_ptr.h"

namespace reb {

// Values 1 to 5 match v8::CompiledScriptKind. A WebAssembly module is not a
// script V8 compiled from text, but it is a thing V8 loaded from bytes, so it
// has a record of its own kind and its bytes are the "source".
enum class NativeCompiledScriptKind : std::uint8_t {
  kScript = 1,
  kModule = 2,
  kFunction = 3,
  kEval = 4,
  kFunctionConstructor = 5,
  kWasmModule = 6,
};

// Version 3 records the compiles that failed, where the text came from, the
// world and request, and the facts that make a stored text what V8 saw
// (protocol/native-compiled-scripts-v3.md).
inline constexpr std::uint16_t kNativeCompiledScriptPayloadVersion = 3;

// What happened to the source. Every compiled script gets exactly one.
enum class NativeCompiledScriptRetention : std::uint8_t {
  kQueued = 1,
  kDuplicate = 2,
  kNetworkFetched = 3,
  kNotPermitted = 4,
  // 5 and 6 are retired: version 1's source budget and 16 MiB limit.
  kUnavailable = 7,
  // kNativeRendererArtifactCreditBytes was in use by sources and modules the
  // browser had not yet copied out.
  kTransferBacklog = 8,
};

// Values match v8::CompiledScriptOutcome. A compile that is not kCompiled has
// no V8 script.
enum class NativeCompiledScriptOutcome : std::uint8_t {
  kCompiled = 0,
  // For a Wasm module: the bytes did not decode or validate.
  kSyntaxError = 1,
  kBlocked = 2,
  kFailed = 3,
  // A Wasm module only: WebAssembly.validate accepted the bytes. No module was
  // made, so there is no script.
  kValidated = 4,
};

// Which feature handed V8 the text. Blink sets it around each compile with
// NativeCompiledScriptScope; eval and Function text are V8's own, so they have
// none.
enum class NativeCompiledScriptOrigin : std::uint8_t {
  kUnknown = 0,
  kFetched = 1,
  kInline = 2,
  kScheduledString = 3,
  kHandlerAttribute = 4,
  kJavascriptUrl = 5,
  kEmbedder = 6,
  // A Wasm module's origin is the way V8 came by its bytes, and only a module
  // has one of these (values match v8::WasmModuleBytesOrigin plus 7).
  kWasmCompile = 7,
  kWasmModule = 8,
  kWasmInstantiate = 9,
  kWasmStreaming = 10,
  kWasmEmbedderCompile = 11,
  kWasmImported = 12,
  kWasmDeserialized = 13,
  kWasmValidate = 14,
};

inline constexpr std::uint32_t kNativeCompiledScriptUnknownWorld = 0xFFFFFFFFU;
inline constexpr std::size_t kNativeCompiledScriptHandlerNameBytes = 28;
inline constexpr std::uint32_t kNativeCompiledScriptFlagLoneSurrogates = 1U << 0;
inline constexpr std::uint32_t kNativeCompiledScriptFlagHandlerElementScope = 1U << 1;
inline constexpr std::uint32_t kNativeCompiledScriptFlagHandlerFormOwnerScope = 1U << 2;
inline constexpr std::uint32_t kNativeCompiledScriptFlagHandlerSvgAlias = 1U << 3;
inline constexpr std::uint32_t kNativeCompiledScriptFlagHandlerOnerrorSignature = 1U << 4;
inline constexpr std::uint32_t kNativeCompiledScriptFlagHandlerNameTruncated = 1U << 5;
// A Wasm module's record: V8 gave an error text for this outcome, which the
// renderer sends as an artifact whose creator event is the record.
inline constexpr std::uint32_t kNativeCompiledScriptFlagErrorText = 1U << 6;
// The text was not read: see kCompiledScriptFlagTextNotRead.
inline constexpr std::uint32_t kNativeCompiledScriptFlagTextNotRead = 1U << 7;
inline constexpr std::uint32_t kNativeCompiledScriptHandlerFlags =
    kNativeCompiledScriptFlagHandlerElementScope | kNativeCompiledScriptFlagHandlerFormOwnerScope |
    kNativeCompiledScriptFlagHandlerSvgAlias | kNativeCompiledScriptFlagHandlerOnerrorSignature |
    kNativeCompiledScriptFlagHandlerNameTruncated;

// A text the caller has not copied out of V8: its length in UTF-16 code units
// and a way to read any range of them. The sink hashes it in chunks for every
// record, which takes constant memory however long the text is, and copies it
// only when it is going to send it, so a repeated refusal of a very long
// string costs a pass over it and never a copy. The caller needs no hashing
// or encoding of its own.
class NativeLazyScriptSource {
 public:
  virtual ~NativeLazyScriptSource() = default;
  [[nodiscard]] virtual std::uint32_t Units() noexcept = 0;
  // Fills `out` with the units from `offset`; `out` never reaches past Units().
  virtual void Read(std::uint32_t offset, std::span<char16_t> out) noexcept = 0;
};

// Transient views: the sink copies what it keeps before returning.
struct NativeCompiledScript final {
  NativeCompiledScriptKind kind = NativeCompiledScriptKind::kScript;
  NativeCompiledScriptOutcome outcome = NativeCompiledScriptOutcome::kCompiled;
  NativeCompiledScriptOrigin origin = NativeCompiledScriptOrigin::kUnknown;
  // Zero exactly when the outcome is not kCompiled.
  std::uint32_t script_id = 0;
  std::uint32_t start_line = 0;
  std::uint32_t start_column = 0;
  std::uint32_t creator_script_id = 0;
  std::uint32_t creator_position = 0;
  std::uint64_t execution_context_id = 0;
  std::uint64_t frame_id = 0;
  std::uint32_t world_id = kNativeCompiledScriptUnknownWorld;
  // The request that fetched a classic script; zero when not known.
  std::uint64_t fetch_request_id = 0;
  // kNativeCompiledScriptFlagHandler* bits, for origin kHandlerAttribute.
  std::uint32_t handler_flags = 0;
  std::string_view handler_attribute;
  // Lone UTF-16 surrogates V8 replaced when it converted the text to UTF-8.
  std::uint32_t lone_surrogate_count = 0;
  std::uint32_t first_lone_surrogate_index = 0;
  // Empty when V8 has no name for the script.
  std::string_view script_url;
  std::string_view context_url;
  bool is_document = false;
  // UTF-8 length. source is empty when the text could not be converted.
  std::uint64_t source_length = 0;
  std::span<const std::uint8_t> source;
  // Instead of source, source_length and the lone surrogate fields: the text
  // still in V8, hashed in chunks and copied only when the sink sends it.
  raw_ptr<NativeLazyScriptSource> lazy_source = nullptr;
  // A Wasm module's V8 error text for an outcome other than kCompiled, as the
  // page saw it. Empty when V8 gave none.
  std::string_view error_message;
  // Names the isolate that made the report. A module's script ID is unique only
  // inside one isolate, so the sink's memory of a module's digest is keyed by
  // this as well. Zero when the caller has no isolate to name.
  std::uint64_t isolate_key = 0;
};

// The lone surrogates of a UTF-16 text. V8 writes each one as its own
// three-byte sequence when it writes UTF-8 without kReplaceInvalidUtf8, so the
// stored text is exactly what V8 compiled and is not valid UTF-8; this count
// and the index of the first say where.
struct NativeLoneSurrogates final {
  std::uint32_t count = 0;
  std::uint32_t first_index = 0;
};

[[nodiscard]] inline NativeLoneSurrogates NativeFindLoneSurrogates(
    const std::u16string_view text) noexcept {
  NativeLoneSurrogates found;
  const auto is_high = [](const char16_t c) { return c >= 0xD800 && c <= 0xDBFF; };
  const auto is_low = [](const char16_t c) { return c >= 0xDC00 && c <= 0xDFFF; };
  for (std::size_t i = 0; i < text.size(); ++i) {
    if (is_high(text[i]) && i + 1 < text.size() && is_low(text[i + 1])) {
      ++i;
      continue;
    }
    if (is_high(text[i]) || is_low(text[i])) {
      if (found.count == 0) {
        found.first_index = static_cast<std::uint32_t>(std::min<std::size_t>(i, 0xFFFFFFFFU));
      }
      if (found.count != 0xFFFFFFFFU)
        ++found.count;
    }
  }
  return found;
}

// Writes UTF-16 code units as the UTF-8 a script's text is stored in: a
// well-formed pair is its four-byte sequence and each lone surrogate its own
// three-byte sequence, which keeps every code unit and makes the text not valid
// UTF-8. Units arrive in chunks; a high surrogate that ends a chunk waits for
// the next, so where a chunk is cut changes nothing.
class NativeExactUtf8Encoder final {
 public:
  // The most bytes one Append of `units` units writes: three for each unit,
  // and three more for a high surrogate the previous chunk left waiting.
  [[nodiscard]] static constexpr std::size_t MaxBytes(const std::size_t units) noexcept {
    return units * 3 + 3;
  }

  // `out` must hold MaxBytes(units.size()) bytes. Returns how many it wrote.
  [[nodiscard]] std::size_t Append(const std::span<const char16_t> units,
                                   const std::span<std::uint8_t> out) noexcept {
    std::size_t written = 0;
    for (const char16_t unit : units) {
      if (waiting_) {
        waiting_ = false;
        if (unit >= 0xDC00 && unit <= 0xDFFF) {
          written += Pair(waiting_unit_, unit, out.subspan(written));
          ++seen_;
          continue;
        }
        written += Lone(waiting_unit_, seen_ - 1, out.subspan(written));
      }
      if (unit >= 0xD800 && unit <= 0xDBFF) {
        waiting_ = true;
        waiting_unit_ = unit;
      } else if (unit >= 0xDC00 && unit <= 0xDFFF) {
        written += Lone(unit, seen_, out.subspan(written));
      } else {
        written += Plain(unit, out.subspan(written));
      }
      ++seen_;
    }
    return written;
  }

  // Ends the text: a high surrogate still waiting is lone. `out` holds 3 bytes.
  [[nodiscard]] std::size_t Finish(const std::span<std::uint8_t> out) noexcept {
    if (!waiting_) {
      return 0;
    }
    waiting_ = false;
    return Lone(waiting_unit_, seen_ - 1, out);
  }

  [[nodiscard]] std::uint32_t lone_surrogate_count() const noexcept { return lone_count_; }
  [[nodiscard]] std::uint32_t first_lone_surrogate_index() const noexcept { return first_lone_; }

 private:
  static std::size_t Plain(const char16_t unit, const std::span<std::uint8_t> out) noexcept {
    if (unit < 0x80) {
      out[0] = static_cast<std::uint8_t>(unit);
      return 1;
    }
    if (unit < 0x800) {
      out[0] = static_cast<std::uint8_t>(0xC0U | (unit >> 6U));
      out[1] = static_cast<std::uint8_t>(0x80U | (unit & 0x3FU));
      return 2;
    }
    return Three(unit, out);
  }
  static std::size_t Three(const char16_t unit, const std::span<std::uint8_t> out) noexcept {
    out[0] = static_cast<std::uint8_t>(0xE0U | (unit >> 12U));
    out[1] = static_cast<std::uint8_t>(0x80U | ((unit >> 6U) & 0x3FU));
    out[2] = static_cast<std::uint8_t>(0x80U | (unit & 0x3FU));
    return 3;
  }
  static std::size_t Pair(const char16_t high,
                          const char16_t low,
                          const std::span<std::uint8_t> out) noexcept {
    const std::uint32_t point = 0x10000U + ((static_cast<std::uint32_t>(high) - 0xD800U) << 10U) +
                                (static_cast<std::uint32_t>(low) - 0xDC00U);
    out[0] = static_cast<std::uint8_t>(0xF0U | (point >> 18U));
    out[1] = static_cast<std::uint8_t>(0x80U | ((point >> 12U) & 0x3FU));
    out[2] = static_cast<std::uint8_t>(0x80U | ((point >> 6U) & 0x3FU));
    out[3] = static_cast<std::uint8_t>(0x80U | (point & 0x3FU));
    return 4;
  }
  std::size_t Lone(const char16_t unit,
                   const std::uint64_t index,
                   const std::span<std::uint8_t> out) noexcept {
    if (lone_count_ == 0) {
      first_lone_ = static_cast<std::uint32_t>(std::min<std::uint64_t>(index, 0xFFFFFFFFU));
    }
    if (lone_count_ != 0xFFFFFFFFU) {
      ++lone_count_;
    }
    return Three(unit, out);
  }

  std::uint64_t seen_ = 0;
  std::uint32_t lone_count_ = 0;
  std::uint32_t first_lone_ = 0;
  char16_t waiting_unit_ = 0;
  bool waiting_ = false;
};

// A handler attribute's name as the record keeps it: whole UTF-8 characters
// only, at most kNativeCompiledScriptHandlerNameBytes. `truncated` is set when
// bytes were cut.
struct NativeCompiledScriptHandlerName final {
  std::array<std::uint8_t, kNativeCompiledScriptHandlerNameBytes> bytes{};
  bool truncated = false;
};

[[nodiscard]] inline NativeCompiledScriptHandlerName NativeHandlerAttributeName(
    const std::string_view name) noexcept {
  NativeCompiledScriptHandlerName out;
  std::size_t length = std::min(name.size(), out.bytes.size());
  out.truncated = length < name.size();
  // Back up over a character the cut split: continuation bytes are 10xxxxxx.
  while (out.truncated && length != 0 &&
         (static_cast<std::uint8_t>(name[length]) & 0xC0U) == 0x80U) {
    --length;
  }
  for (std::size_t i = 0; i < length; ++i)
    out.bytes[i] = static_cast<std::uint8_t>(name[i]);
  return out;
}

// True when no response body carries this source, so nothing else can retain
// it. Version 3 reads the origin Blink named where it handed V8 the text:
// only a fetched script has a response body, and only when the network service
// saw the fetch. A name the old rule matched (a document's own URL) was wrong
// for an inline module under a URL fragment and for a handler after
// pushState. Without an origin the old rule applies: a document's inline
// scripts carry the document's URL, and a worker's entry script also carries
// its context's URL, but it was fetched.
[[nodiscard]] inline bool NativeCompiledScriptSkipsNetwork(
    const NativeCompiledScript& script) noexcept {
  // A module's bytes are kept whatever carried them: a response body that held
  // them is a body, and this is the module the engine loaded.
  if (script.kind == NativeCompiledScriptKind::kEval ||
      script.kind == NativeCompiledScriptKind::kFunctionConstructor ||
      script.kind == NativeCompiledScriptKind::kWasmModule || script.script_url.empty()) {
    return true;
  }
  const bool not_on_network = script.script_url.starts_with("blob:") ||
                              script.script_url.starts_with("data:") ||
                              script.script_url.starts_with("about:");
  switch (script.origin) {
    case NativeCompiledScriptOrigin::kFetched:
      return not_on_network;
    case NativeCompiledScriptOrigin::kInline:
    case NativeCompiledScriptOrigin::kScheduledString:
    case NativeCompiledScriptOrigin::kHandlerAttribute:
    case NativeCompiledScriptOrigin::kJavascriptUrl:
    case NativeCompiledScriptOrigin::kEmbedder:
    case NativeCompiledScriptOrigin::kWasmCompile:
    case NativeCompiledScriptOrigin::kWasmModule:
    case NativeCompiledScriptOrigin::kWasmInstantiate:
    case NativeCompiledScriptOrigin::kWasmStreaming:
    case NativeCompiledScriptOrigin::kWasmEmbedderCompile:
    case NativeCompiledScriptOrigin::kWasmImported:
    case NativeCompiledScriptOrigin::kWasmDeserialized:
    case NativeCompiledScriptOrigin::kWasmValidate:
      return true;
    case NativeCompiledScriptOrigin::kUnknown:
      break;
  }
  return (script.is_document && script.script_url == script.context_url) || not_on_network;
}

// The kinds each feature can hand to the compiler. The wire validator refuses
// any other pairing, so the sink drops an origin that does not fit rather than
// send a record the browser would reject.
[[nodiscard]] inline bool NativeCompiledScriptOriginFitsKind(
    const NativeCompiledScriptKind kind,
    const NativeCompiledScriptOrigin origin) noexcept {
  // A Wasm module has one of its own origins and nothing else has them.
  if (kind == NativeCompiledScriptKind::kWasmModule) {
    return origin >= NativeCompiledScriptOrigin::kWasmCompile &&
           origin <= NativeCompiledScriptOrigin::kWasmValidate;
  }
  switch (origin) {
    case NativeCompiledScriptOrigin::kUnknown:
      return true;
    case NativeCompiledScriptOrigin::kFetched:
    case NativeCompiledScriptOrigin::kInline:
      return kind == NativeCompiledScriptKind::kScript || kind == NativeCompiledScriptKind::kModule;
    case NativeCompiledScriptOrigin::kScheduledString:
    case NativeCompiledScriptOrigin::kJavascriptUrl:
      return kind == NativeCompiledScriptKind::kScript;
    case NativeCompiledScriptOrigin::kHandlerAttribute:
      return kind == NativeCompiledScriptKind::kFunction;
    case NativeCompiledScriptOrigin::kEmbedder:
      return kind == NativeCompiledScriptKind::kScript ||
             kind == NativeCompiledScriptKind::kModule ||
             kind == NativeCompiledScriptKind::kFunction;
    case NativeCompiledScriptOrigin::kWasmCompile:
    case NativeCompiledScriptOrigin::kWasmModule:
    case NativeCompiledScriptOrigin::kWasmInstantiate:
    case NativeCompiledScriptOrigin::kWasmStreaming:
    case NativeCompiledScriptOrigin::kWasmEmbedderCompile:
    case NativeCompiledScriptOrigin::kWasmImported:
    case NativeCompiledScriptOrigin::kWasmDeserialized:
    case NativeCompiledScriptOrigin::kWasmValidate:
      return false;
  }
  return false;
}

struct NativeCompiledScriptPayload final {
  NativeCompiledScriptKind kind = NativeCompiledScriptKind::kScript;
  NativeCompiledScriptRetention retention = NativeCompiledScriptRetention::kUnavailable;
  NativeCompiledScriptOutcome outcome = NativeCompiledScriptOutcome::kCompiled;
  NativeCompiledScriptOrigin origin = NativeCompiledScriptOrigin::kUnknown;
  std::uint32_t script_id = 0;
  std::uint32_t start_line = 0;
  std::uint32_t start_column = 0;
  std::uint32_t creator_script_id = 0;
  std::uint64_t execution_context_id = 0;
  std::uint64_t source_length = 0;
  std::array<std::uint8_t, 32> source_sha256{};
  std::uint32_t creator_position = 0;
  std::uint32_t world_id = kNativeCompiledScriptUnknownWorld;
  std::uint64_t fetch_request_id = 0;
  std::uint32_t flags = 0;
  std::uint32_t lone_surrogate_count = 0;
  std::uint32_t first_lone_surrogate_index = 0;
  std::array<std::uint8_t, kNativeCompiledScriptHandlerNameBytes> handler_attribute{};
};

[[nodiscard]] inline std::array<std::byte, 128> EncodeNativeCompiledScriptPayload(
    const NativeCompiledScriptPayload& value) noexcept {
  std::array<std::byte, 128> out{};
  const auto put = [&out](std::size_t offset, std::uint64_t v, std::size_t width) {
    for (std::size_t i = 0; i < width; ++i)
      out[offset + i] = static_cast<std::byte>((v >> (8U * i)) & 255U);
  };
  put(0, kNativeCompiledScriptPayloadVersion, 2);
  put(2, 128, 2);
  put(4, static_cast<std::uint8_t>(value.kind), 1);
  put(5, static_cast<std::uint8_t>(value.retention), 1);
  put(6, static_cast<std::uint8_t>(value.outcome), 1);
  put(7, static_cast<std::uint8_t>(value.origin), 1);
  put(8, value.script_id, 4);
  put(12, value.start_line, 4);
  put(16, value.start_column, 4);
  put(20, value.creator_script_id, 4);
  put(24, value.execution_context_id, 8);
  put(32, value.source_length, 8);
  for (std::size_t i = 0; i < value.source_sha256.size(); ++i)
    out[40 + i] = static_cast<std::byte>(value.source_sha256[i]);
  put(72, value.creator_position, 4);
  put(76, value.world_id, 4);
  put(80, value.fetch_request_id, 8);
  put(88, value.flags, 4);
  put(92, value.lone_surrogate_count, 4);
  put(96, value.first_lone_surrogate_index, 4);
  for (std::size_t i = 0; i < value.handler_attribute.size(); ++i)
    out[100 + i] = static_cast<std::byte>(value.handler_attribute[i]);
  return out;
}

}  // namespace reb
#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_COMPILED_SCRIPT_H_
