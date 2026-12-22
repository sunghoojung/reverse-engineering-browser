#pragma once

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <span>

#include "reb/event.hpp"

// Wire contract: protocol/native-compiled-scripts-v3.md.
namespace reb {

// Version 3 names how a compile ended, where it came from and which realm and
// request it belongs to. Versions 1 and 2 stay readable.
inline constexpr std::uint16_t kCompiledScriptPayloadVersion = 3;
// Version 3 plus flag bit 8; written only by a record that has that bit.
inline constexpr std::uint16_t kCompiledScriptShieldsPayloadVersion = 4;
// Version 1 only: a longer source was not hashed.
inline constexpr std::uint64_t kCompiledScriptMaxSourceBytes = 16ULL * 1024ULL * 1024ULL;
// The handler attribute name field, NUL padded.
inline constexpr std::size_t kCompiledScriptHandlerNameBytes = 28;
// A world no Blink world has: the realm's world was not known.
inline constexpr std::uint32_t kCompiledScriptUnknownWorld = 0xFFFFFFFFU;

enum class CompiledScriptKind : std::uint8_t {
  kScript = 1,
  kModule = 2,
  kFunction = 3,
  kEval = 4,
  kFunctionConstructor = 5,
  // A WebAssembly module V8 loaded or refused. Its bytes are the "source".
  kWasmModule = 6,
};

enum class CompiledScriptRetention : std::uint8_t {
  kQueued = 1,
  kDuplicate = 2,
  kNetworkFetched = 3,
  kNotPermitted = 4,
  // Version 1 only: the renderer's 64 MiB source budget was spent.
  kBudgetSpent = 5,
  // Version 1 only: over 16 MiB, so not hashed.
  kTooLarge = 6,
  kUnavailable = 7,
  // Version 2: the renderer's 256 MiB of content waiting for the browser was
  // in use, so the source was hashed and not sent.
  kTransferBacklog = 8,
};

// Version 3. Zero in versions 1 and 2, which only recorded compiles that
// succeeded.
enum class CompiledScriptOutcome : std::uint8_t {
  kCompiled = 0,
  // The source did not parse: the page got a SyntaxError.
  kSyntaxError = 1,
  // The context's code generation policy or the embedder refused to compile
  // the string (CSP, Trusted Types).
  kBlocked = 2,
  // Anything else that threw during the compile, such as a stack overflow.
  kFailed = 3,
  // A Wasm module only: WebAssembly.validate accepted the bytes and made no
  // module.
  kValidated = 4,
};

// Version 3: which feature handed the source to the compiler. Zero for eval
// and Function text, which V8 compiles on its own.
enum class CompiledScriptOrigin : std::uint8_t {
  kUnknown = 0,
  // A script resource a request fetched.
  kFetched = 1,
  // Text inside a script element, parser-made or inserted.
  kInline = 2,
  // A string passed to setTimeout or setInterval.
  kScheduledString = 3,
  // An inline event handler attribute, compiled when it first runs.
  kHandlerAttribute = 4,
  kJavascriptUrl = 5,
  // Blink's own or the embedder's script: extensions, injected scripts,
  // the inspector.
  kEmbedder = 6,
  // A Wasm module's origin is how V8 came by its bytes. Only a module has one.
  kWasmCompile = 7,
  kWasmModule = 8,
  kWasmInstantiate = 9,
  kWasmStreaming = 10,
  kWasmEmbedderCompile = 11,
  kWasmImported = 12,
  kWasmDeserialized = 13,
  kWasmValidate = 14,
};

// Version 3 flag bits.
inline constexpr std::uint32_t kCompiledScriptFlagLoneSurrogates = 1U << 0;
// A handler's scope chain: the event target is an element, so the document and
// the element are in scope, and the form owner when it has one.
inline constexpr std::uint32_t kCompiledScriptFlagHandlerElementScope = 1U << 1;
inline constexpr std::uint32_t kCompiledScriptFlagHandlerFormOwnerScope = 1U << 2;
// The parameter is named evt, as SVG requires.
inline constexpr std::uint32_t kCompiledScriptFlagHandlerSvgAlias = 1U << 3;
// A window onerror handler: event, source, lineno, colno and error.
inline constexpr std::uint32_t kCompiledScriptFlagHandlerOnerrorSignature = 1U << 4;
inline constexpr std::uint32_t kCompiledScriptFlagHandlerNameTruncated = 1U << 5;
// A Wasm module's record only: V8 gave an error text for the outcome, which is
// the artifact of kind wasm_error whose creator event is the record.
inline constexpr std::uint32_t kCompiledScriptFlagErrorText = 1U << 6;
// A script's text was not read: the same thread had refused a text of this
// length and sample several times already, so reading and hashing it again was
// left out. Only with retention unavailable and no digest, and `source_length`
// then counts UTF-16 code units, the one thing known without reading.
inline constexpr std::uint32_t kCompiledScriptFlagTextNotRead = 1U << 7;
// A script Brave's Shields injected into the page; version 4 records only.
inline constexpr std::uint32_t kCompiledScriptFlagShieldsInjected = 1U << 8;
inline constexpr std::uint32_t kCompiledScriptKnownFlags = (1U << 9) - 1U;
inline constexpr std::uint32_t kCompiledScriptHandlerFlags =
    ((1U << 6) - 1U) & ~kCompiledScriptFlagLoneSurrogates;
// Blink's world IDs are never negative; a larger value is not a world.
inline constexpr std::uint32_t kCompiledScriptMaxWorld = 0x7FFFFFFFU;

struct CompiledScriptPayload final {
  std::uint16_t protocol_version = kCompiledScriptPayloadVersion;
  std::uint16_t payload_size = 128;
  std::uint8_t kind = 0;
  std::uint8_t retention = 0;
  std::uint8_t outcome = 0;
  std::uint8_t origin = 0;
  std::uint32_t script_id = 0;
  std::uint32_t start_line = 0;
  std::uint32_t start_column = 0;
  std::uint32_t creator_script_id = 0;
  std::uint64_t execution_context_id = 0;
  std::uint64_t source_length = 0;
  std::array<std::byte, 32> source_sha256{};
  std::uint32_t creator_position = 0;
  std::uint32_t world_id = 0;
  std::uint64_t fetch_request_id = 0;
  std::uint32_t flags = 0;
  std::uint32_t lone_surrogate_count = 0;
  std::uint32_t first_lone_surrogate_index = 0;
  std::array<std::byte, kCompiledScriptHandlerNameBytes> handler_attribute{};
};

[[nodiscard]] inline std::array<std::byte, 128> EncodeCompiledScriptPayload(
    const CompiledScriptPayload& value) noexcept {
  std::array<std::byte, 128> out{};
  const auto put = [&out](std::size_t offset, std::uint64_t v, std::size_t width) {
    for (std::size_t i = 0; i < width; ++i)
      out[offset + i] = static_cast<std::byte>((v >> (8U * i)) & 255U);
  };
  put(0, value.protocol_version, 2);
  put(2, value.payload_size, 2);
  put(4, value.kind, 1);
  put(5, value.retention, 1);
  put(6, value.outcome, 1);
  put(7, value.origin, 1);
  put(8, value.script_id, 4);
  put(12, value.start_line, 4);
  put(16, value.start_column, 4);
  put(20, value.creator_script_id, 4);
  put(24, value.execution_context_id, 8);
  put(32, value.source_length, 8);
  std::copy(value.source_sha256.begin(), value.source_sha256.end(), out.begin() + 40);
  put(72, value.creator_position, 4);
  put(76, value.world_id, 4);
  put(80, value.fetch_request_id, 8);
  put(88, value.flags, 4);
  put(92, value.lone_surrogate_count, 4);
  put(96, value.first_lone_surrogate_index, 4);
  std::copy(value.handler_attribute.begin(), value.handler_attribute.end(), out.begin() + 100);
  return out;
}

[[nodiscard]] inline bool DecodeCompiledScriptPayload(std::span<const std::byte> bytes,
                                                      CompiledScriptPayload& value) noexcept {
  if (bytes.size() != 128)
    return false;
  const auto get = [bytes](std::size_t offset, std::size_t width) {
    std::uint64_t v = 0;
    for (std::size_t i = 0; i < width; ++i)
      v |= std::to_integer<std::uint64_t>(bytes[offset + i]) << (8U * i);
    return v;
  };
  value.protocol_version = static_cast<std::uint16_t>(get(0, 2));
  value.payload_size = static_cast<std::uint16_t>(get(2, 2));
  value.kind = static_cast<std::uint8_t>(get(4, 1));
  value.retention = static_cast<std::uint8_t>(get(5, 1));
  value.outcome = static_cast<std::uint8_t>(get(6, 1));
  value.origin = static_cast<std::uint8_t>(get(7, 1));
  value.script_id = static_cast<std::uint32_t>(get(8, 4));
  value.start_line = static_cast<std::uint32_t>(get(12, 4));
  value.start_column = static_cast<std::uint32_t>(get(16, 4));
  value.creator_script_id = static_cast<std::uint32_t>(get(20, 4));
  value.execution_context_id = get(24, 8);
  value.source_length = get(32, 8);
  std::copy(bytes.begin() + 40, bytes.begin() + 72, value.source_sha256.begin());
  value.creator_position = static_cast<std::uint32_t>(get(72, 4));
  value.world_id = static_cast<std::uint32_t>(get(76, 4));
  value.fetch_request_id = get(80, 8);
  value.flags = static_cast<std::uint32_t>(get(88, 4));
  value.lone_surrogate_count = static_cast<std::uint32_t>(get(92, 4));
  value.first_lone_surrogate_index = static_cast<std::uint32_t>(get(96, 4));
  std::copy(bytes.begin() + 100, bytes.end(), value.handler_attribute.begin());
  return true;
}

// The bytes of a handler attribute name before its first NUL.
[[nodiscard]] inline std::size_t CompiledScriptHandlerNameLength(
    const std::array<std::byte, kCompiledScriptHandlerNameBytes>& name) noexcept {
  std::size_t length = 0;
  while (length < name.size() && name[length] != std::byte{0})
    ++length;
  return length;
}

[[nodiscard]] inline bool IsValidCompiledScriptPayload(
    const CompiledScriptPayload& value) noexcept {
  const auto zero = [](std::byte b) { return b == std::byte{0}; };
  const bool generated =
      value.kind == static_cast<std::uint8_t>(CompiledScriptKind::kEval) ||
      value.kind == static_cast<std::uint8_t>(CompiledScriptKind::kFunctionConstructor);
  const bool too_large =
      value.retention == static_cast<std::uint8_t>(CompiledScriptRetention::kTooLarge);
  const bool unavailable =
      value.retention == static_cast<std::uint8_t>(CompiledScriptRetention::kUnavailable);
  const bool digest_is_zero =
      std::all_of(value.source_sha256.begin(), value.source_sha256.end(), zero);
  const bool limited = value.protocol_version == 1;
  const bool v3 = value.protocol_version == kCompiledScriptPayloadVersion ||
                  value.protocol_version == kCompiledScriptShieldsPayloadVersion;
  const bool shields = (value.flags & kCompiledScriptFlagShieldsInjected) != 0;
  const bool retention_known =
      limited ? value.retention >= 1 && value.retention <= 7
              : value.retention >= 1 && value.retention <= 8 &&
                    value.retention !=
                        static_cast<std::uint8_t>(CompiledScriptRetention::kBudgetSpent) &&
                    !too_large;
  const bool source_is_hashed = value.source_length != 0 && !digest_is_zero &&
                                (!limited || value.source_length <= kCompiledScriptMaxSourceBytes);
  const bool source_valid =
      too_large     ? value.source_length > kCompiledScriptMaxSourceBytes && digest_is_zero
      : unavailable ? digest_is_zero
                    : source_is_hashed;
  if (!(value.protocol_version >= 1 &&
        value.protocol_version <= kCompiledScriptShieldsPayloadVersion) ||
      value.payload_size != 128 || value.kind < 1 ||
      value.kind > static_cast<std::uint8_t>(CompiledScriptKind::kWasmModule) || !retention_known ||
      !source_valid || value.execution_context_id == 0) {
    return false;
  }
  if (!v3) {
    // Versions 1 and 2 recorded only compiles that succeeded, and only eval and
    // Function text had a creator.
    return value.kind <= static_cast<std::uint8_t>(CompiledScriptKind::kFunctionConstructor) &&
           value.outcome == 0 && value.origin == 0 && value.script_id != 0 &&
           (generated || (value.creator_script_id == 0 && value.creator_position == 0)) &&
           (value.creator_script_id != 0 || value.creator_position == 0) && value.world_id == 0 &&
           value.fetch_request_id == 0 && value.flags == 0 && value.lone_surrogate_count == 0 &&
           value.first_lone_surrogate_index == 0 &&
           std::all_of(value.handler_attribute.begin(), value.handler_attribute.end(), zero);
  }
  const bool wasm = value.kind == static_cast<std::uint8_t>(CompiledScriptKind::kWasmModule);
  const auto origin = static_cast<CompiledScriptOrigin>(value.origin);
  const bool handler = origin == CompiledScriptOrigin::kHandlerAttribute;
  const std::size_t name_length = CompiledScriptHandlerNameLength(value.handler_attribute);
  const bool name_is_padded = std::all_of(value.handler_attribute.begin() + name_length,
                                          value.handler_attribute.end(), zero);
  const bool surrogates = (value.flags & kCompiledScriptFlagLoneSurrogates) != 0;
  // Which kinds a feature can hand to the compiler.
  bool origin_matches_kind = false;
  switch (origin) {
    case CompiledScriptOrigin::kUnknown:
      origin_matches_kind = true;
      break;
    case CompiledScriptOrigin::kFetched:
    case CompiledScriptOrigin::kInline:
      origin_matches_kind = value.kind == 1 || value.kind == 2;
      break;
    case CompiledScriptOrigin::kScheduledString:
    case CompiledScriptOrigin::kJavascriptUrl:
      origin_matches_kind = value.kind == 1;
      break;
    case CompiledScriptOrigin::kHandlerAttribute:
      origin_matches_kind = value.kind == 3;
      break;
    case CompiledScriptOrigin::kEmbedder:
      origin_matches_kind = value.kind >= 1 && value.kind <= 3;
      break;
    case CompiledScriptOrigin::kWasmCompile:
    case CompiledScriptOrigin::kWasmModule:
    case CompiledScriptOrigin::kWasmInstantiate:
    case CompiledScriptOrigin::kWasmStreaming:
    case CompiledScriptOrigin::kWasmEmbedderCompile:
    case CompiledScriptOrigin::kWasmImported:
    case CompiledScriptOrigin::kWasmDeserialized:
    case CompiledScriptOrigin::kWasmValidate:
      origin_matches_kind = wasm;
      break;
  }
  // A module has an origin of its own, and a script never has one.
  if (wasm != (value.origin >= static_cast<std::uint8_t>(CompiledScriptOrigin::kWasmCompile))) {
    return false;
  }
  const bool error_text = (value.flags & kCompiledScriptFlagErrorText) != 0;
  const bool text_not_read = (value.flags & kCompiledScriptFlagTextNotRead) != 0;
  // The lone surrogates of a text are three bytes each, so they and the
  // units before the first fit inside the text.
  const bool surrogates_fit =
      !surrogates || (static_cast<std::uint64_t>(value.first_lone_surrogate_index) +
                          3ULL * value.lone_surrogate_count <=
                      value.source_length);
  const bool world_known =
      value.world_id == kCompiledScriptUnknownWorld || value.world_id <= kCompiledScriptMaxWorld;
  return value.outcome <= static_cast<std::uint8_t>(wasm ? CompiledScriptOutcome::kValidated
                                                         : CompiledScriptOutcome::kFailed) &&
         value.origin <= static_cast<std::uint8_t>(CompiledScriptOrigin::kWasmValidate) &&
         origin_matches_kind && (!generated || value.origin == 0) && surrogates_fit &&
         world_known &&
         // Version 4 is exactly a record of a script Shields injected.
         (shields == (value.protocol_version == kCompiledScriptShieldsPayloadVersion)) &&
         (!shields || !wasm) &&
         // A module's text is bytes and has no lone surrogates; its error text
         // belongs to an outcome that has one.
         (!wasm || !surrogates) &&
         (!error_text || (wasm && value.outcome >= 1 && value.outcome <= 3)) &&
         // An unread text is a script's, and nothing was kept or hashed.
         (!text_not_read || (!wasm && unavailable)) &&
         // Only a compile that produced a script has a V8 script ID.
         ((value.outcome == 0) == (value.script_id != 0)) &&
         (value.creator_script_id != 0 || value.creator_position == 0) &&
         (value.fetch_request_id == 0 || origin == CompiledScriptOrigin::kFetched) &&
         (value.flags & ~kCompiledScriptKnownFlags) == 0 &&
         // The surrogate count and the first index are the flag's evidence.
         (surrogates ? value.lone_surrogate_count != 0
                     : value.lone_surrogate_count == 0 && value.first_lone_surrogate_index == 0) &&
         // The handler fields belong to a handler and to nothing else.
         (handler ? name_length != 0 && name_is_padded
                  : name_length == 0 && (value.flags & kCompiledScriptHandlerFlags) == 0);
}

[[nodiscard]] inline bool IsValidScriptCompiled(const EventRecord& event) noexcept {
  CompiledScriptPayload value;
  return event.header.protocol_version == kEventProtocolVersion &&
         event.header.category == EventCategory::kArtifact &&
         event.header.type == EventType::kScriptCompiled && event.header.payload_size == 128 &&
         event.header.flags == 0 && event.header.session_id != 0 &&
         event.header.sequence_number != 0 && event.header.process_id != 0 &&
         event.header.thread_id != 0 && event.header.monotonic_time_ns != 0 &&
         event.header.artifact_id == 0 && event.header.parent_event_id == 0 &&
         event.header.request_id == 0 && DecodeCompiledScriptPayload(event.inline_payload, value) &&
         IsValidCompiledScriptPayload(value);
}

}  // namespace reb
