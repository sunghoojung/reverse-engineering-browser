// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_COMPILE_REPORT_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_COMPILE_REPORT_H_

// How a report from V8 becomes the record the sink takes. Chromium patch 0070
// only reads values out of V8 and Blink, into the plain structs below, and
// calls these functions: every field of a record is set here, in code the
// admission check compiles and runs against the real sink. A record built any
// other way is a record no test has seen, which is how a module once reached
// the sink without its length.

#include <cstddef>
#include <cstdint>
#include <span>
#include <string>
#include <string_view>

#include "brave/components/reverse_engineering_browser/common/native_compiled_script.h"
#include "brave/components/reverse_engineering_browser/renderer/native_compiled_script_scope.h"

namespace reb {

// The values of V8's enums, which patch 0070 asserts it matches at compile
// time, so that no cast can name a different meaning.
inline constexpr std::uint8_t kNativeV8WasmOriginCompile = 0;
inline constexpr std::uint8_t kNativeV8WasmOriginModule = 1;
inline constexpr std::uint8_t kNativeV8WasmOriginInstantiate = 2;
inline constexpr std::uint8_t kNativeV8WasmOriginStreaming = 3;
inline constexpr std::uint8_t kNativeV8WasmOriginEmbedderCompile = 4;
inline constexpr std::uint8_t kNativeV8WasmOriginImported = 5;
inline constexpr std::uint8_t kNativeV8WasmOriginDeserialized = 6;
inline constexpr std::uint8_t kNativeV8WasmOriginValidate = 7;
inline constexpr std::uint8_t kNativeV8WasmOutcomeCompiled = 0;
inline constexpr std::uint8_t kNativeV8WasmOutcomeInvalid = 1;
inline constexpr std::uint8_t kNativeV8WasmOutcomeBlocked = 2;
inline constexpr std::uint8_t kNativeV8WasmOutcomeFailed = 3;
inline constexpr std::uint8_t kNativeV8WasmOutcomeValidated = 4;

// What Blink and V8's stack say about where a compile happened. Patch 0070
// reads these and nothing else about the context.
struct NativeCompileFacts final {
  std::uint64_t execution_context_id = 0;
  std::uint64_t frame_id = 0;
  // Blink's world id, negative when the realm has none.
  std::int32_t world_id = -1;
  std::string_view context_url;
  bool is_document = false;
  // The script whose call made the compile, read from V8's stack only when
  // NativeCompileNeedsStackCreator says so; zero otherwise.
  std::uint32_t stack_creator_script_id = 0;
  std::uint32_t stack_creator_position = 0;
  // Names the isolate the report came from, so a module's script ID, which is
  // only unique inside one isolate, is never taken for another isolate's.
  std::uint64_t isolate_key = 0;
};

// One JavaScript compile as V8 reported it (v8::CompiledScript), as values.
struct NativeV8ScriptReport final {
  std::uint8_t kind = 0;
  std::uint8_t outcome = 0;
  std::int32_t script_id = 0;
  std::int32_t line_offset = 0;
  std::int32_t column_offset = 0;
  // V8 names the creator of eval and Function text itself; zero otherwise.
  std::int32_t creator_script_id = 0;
  std::int32_t creator_position = 0;
  // The script's name as UTF-8; empty when V8 has none or it is too long.
  std::string_view name;
  // The text, still in V8; null when the compile had no string, as a refused
  // eval of an object.
  NativeLazyScriptSource* source = nullptr;
};

// One set of WebAssembly module bytes as V8 reported it (v8::WasmModuleReport).
struct NativeV8WasmReport final {
  std::uint8_t origin = 0;
  std::uint8_t outcome = 0;
  std::int32_t script_id = 0;
  const std::uint8_t* bytes = nullptr;
  std::size_t size = 0;
  const char* message = nullptr;
  std::size_t message_size = 0;
};

[[nodiscard]] inline NativeCompiledScriptOutcome NativeCompiledScriptOutcomeFromV8(
    const std::uint8_t outcome) noexcept {
  switch (outcome) {
    case 0:
      return NativeCompiledScriptOutcome::kCompiled;
    case 1:
      return NativeCompiledScriptOutcome::kSyntaxError;
    case 2:
      return NativeCompiledScriptOutcome::kBlocked;
    default:
      return NativeCompiledScriptOutcome::kFailed;
  }
}

// How V8 came by a module's bytes. An origin no case names is the catch-all,
// which a build whose V8 is newer than this code would send.
[[nodiscard]] inline NativeCompiledScriptOrigin NativeWasmRecordOrigin(
    const std::uint8_t origin) noexcept {
  switch (origin) {
    case kNativeV8WasmOriginCompile:
      return NativeCompiledScriptOrigin::kWasmCompile;
    case kNativeV8WasmOriginModule:
      return NativeCompiledScriptOrigin::kWasmModule;
    case kNativeV8WasmOriginInstantiate:
      return NativeCompiledScriptOrigin::kWasmInstantiate;
    case kNativeV8WasmOriginStreaming:
      return NativeCompiledScriptOrigin::kWasmStreaming;
    case kNativeV8WasmOriginEmbedderCompile:
      return NativeCompiledScriptOrigin::kWasmEmbedderCompile;
    case kNativeV8WasmOriginImported:
      return NativeCompiledScriptOrigin::kWasmImported;
    case kNativeV8WasmOriginDeserialized:
      return NativeCompiledScriptOrigin::kWasmDeserialized;
    case kNativeV8WasmOriginValidate:
      return NativeCompiledScriptOrigin::kWasmValidate;
    default:
      return NativeCompiledScriptOrigin::kWasmEmbedderCompile;
  }
}

// What became of the bytes. A module that did not decode keeps outcome 1, the
// slot a script's syntax error uses; the record names it by its kind.
[[nodiscard]] inline NativeCompiledScriptOutcome NativeWasmRecordOutcome(
    const std::uint8_t outcome) noexcept {
  switch (outcome) {
    case kNativeV8WasmOutcomeCompiled:
      return NativeCompiledScriptOutcome::kCompiled;
    case kNativeV8WasmOutcomeInvalid:
      return NativeCompiledScriptOutcome::kSyntaxError;
    case kNativeV8WasmOutcomeBlocked:
      return NativeCompiledScriptOutcome::kBlocked;
    case kNativeV8WasmOutcomeValidated:
      return NativeCompiledScriptOutcome::kValidated;
    default:
      return NativeCompiledScriptOutcome::kFailed;
  }
}

// Whether the compiling thread's JavaScript stack names the creator: V8 gives
// the creator of eval and Function text, and Blink compiles the other kinds
// without V8 seeing through to its caller, so they ask when V8 gave none.
[[nodiscard]] inline bool NativeCompileNeedsStackCreator(
    const NativeCompiledScriptKind kind,
    const std::int32_t v8_creator_script_id) noexcept {
  if (kind == NativeCompiledScriptKind::kWasmModule) {
    return true;
  }
  return v8_creator_script_id == 0 &&
         (kind == NativeCompiledScriptKind::kScript || kind == NativeCompiledScriptKind::kModule ||
          kind == NativeCompiledScriptKind::kFunction);
}

namespace native_compile_report_internal {

inline void SetContext(NativeCompiledScript& out, const NativeCompileFacts& facts) {
  out.execution_context_id = facts.execution_context_id;
  out.frame_id = facts.frame_id;
  if (facts.world_id >= 0) {
    out.world_id = static_cast<std::uint32_t>(facts.world_id);
  }
  out.context_url = facts.context_url;
  out.is_document = facts.is_document;
  out.isolate_key = facts.isolate_key;
}

}  // namespace native_compile_report_internal

// The record of one JavaScript compile. `attribute_storage` holds the handler
// attribute name the record's view refers to: it must outlive the record's use.
// `out` must be a default-constructed record.
inline void NativeFillCompiledScript(NativeCompiledScript& out,
                                     const NativeV8ScriptReport& report,
                                     const NativeCompileFacts& facts,
                                     const NativeCompiledScriptOriginInfo& scope,
                                     std::string& attribute_storage) {
  out.kind = static_cast<NativeCompiledScriptKind>(report.kind);
  out.outcome = NativeCompiledScriptOutcomeFromV8(report.outcome);
  // A compile that made no script has no ID; the sink names it by its text.
  out.script_id = out.outcome == NativeCompiledScriptOutcome::kCompiled && report.script_id > 0
                      ? static_cast<std::uint32_t>(report.script_id)
                      : 0;
  native_compile_report_internal::SetContext(out, facts);
  out.start_line = static_cast<std::uint32_t>(report.line_offset > 0 ? report.line_offset : 0);
  out.start_column =
      static_cast<std::uint32_t>(report.column_offset > 0 ? report.column_offset : 0);
  if (report.creator_script_id > 0) {
    out.creator_script_id = static_cast<std::uint32_t>(report.creator_script_id);
    out.creator_position =
        static_cast<std::uint32_t>(report.creator_position > 0 ? report.creator_position : 0);
  } else if (NativeCompileNeedsStackCreator(out.kind, report.creator_script_id)) {
    out.creator_script_id = facts.stack_creator_script_id;
    out.creator_position = facts.stack_creator_position;
  }
  out.lazy_source = report.source;
  out.script_url = report.name;
  // What Blink named around the compile: the feature, the request that
  // fetched it, an event handler's attribute. V8 reports before the compiling
  // call returns, on the same thread, so the scope is still set.
  NativeApplyCompiledScriptOrigin(out, scope, attribute_storage);
}

// The record of one set of module bytes, whatever became of them. The sink
// takes the length from the bytes it is given.
inline void NativeFillWasmModule(NativeCompiledScript& out,
                                 const NativeV8WasmReport& report,
                                 const NativeCompileFacts& facts) {
  out.kind = NativeCompiledScriptKind::kWasmModule;
  out.outcome = NativeWasmRecordOutcome(report.outcome);
  out.origin = NativeWasmRecordOrigin(report.origin);
  out.script_id = report.script_id > 0 ? static_cast<std::uint32_t>(report.script_id) : 0;
  native_compile_report_internal::SetContext(out, facts);
  // The script that made the call, when one did. Modules the embedder
  // compiled, imported or rebuilt from a cache have no calling script.
  out.creator_script_id = facts.stack_creator_script_id;
  out.creator_position = facts.stack_creator_position;
  if (report.bytes != nullptr && report.size > 0) {
    out.source = std::span<const std::uint8_t>(report.bytes, report.size);
  }
  if (report.message != nullptr && report.message_size > 0) {
    out.error_message = std::string_view(report.message, report.message_size);
  }
}

// A classic script too long for a V8 string, which V8 is never asked to
// compile: Blink records the failure itself, with the whole text.
inline void NativeFillOversizedScript(NativeCompiledScript& out,
                                      NativeLazyScriptSource& source,
                                      const std::string_view script_url,
                                      const std::uint32_t start_line,
                                      const std::uint32_t start_column,
                                      const NativeCompileFacts& facts,
                                      const NativeCompiledScriptOriginInfo& scope,
                                      std::string& attribute_storage) {
  out.kind = NativeCompiledScriptKind::kScript;
  out.outcome = NativeCompiledScriptOutcome::kFailed;
  native_compile_report_internal::SetContext(out, facts);
  out.start_line = start_line;
  out.start_column = start_column;
  out.creator_script_id = facts.stack_creator_script_id;
  out.creator_position = facts.stack_creator_position;
  out.lazy_source = &source;
  out.script_url = script_url;
  NativeApplyCompiledScriptOrigin(out, scope, attribute_storage);
}

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_COMPILE_REPORT_H_
