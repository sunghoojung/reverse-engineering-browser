// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_COMPILED_SCRIPT_SCOPE_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_COMPILED_SCRIPT_SCOPE_H_

#include <array>
#include <cstdint>
#include <string>
#include <string_view>

#include "base/component_export.h"
#include "brave/components/reverse_engineering_browser/common/native_compiled_script.h"

namespace reb {

// What Blink knows about the text it hands V8 to compile: which feature it
// came from, the fetch that loaded it, and for an inline event handler the
// attribute and the scope V8 cannot see. V8 reports the compile on the same
// thread before the compiling call returns, so the scope is a thread-local
// the compile callback reads. No page JavaScript runs between the scope's
// start and V8's report.
struct NativeCompiledScriptOriginInfo final {
  NativeCompiledScriptOrigin origin = NativeCompiledScriptOrigin::kUnknown;
  std::uint64_t fetch_request_id = 0;
  std::uint32_t handler_flags = 0;
  // The attribute name as the record keeps it, NUL padded.
  std::array<std::uint8_t, kNativeCompiledScriptHandlerNameBytes> handler_attribute{};
};

// Names the origin of the compiles made on this thread while it lives. Blink's
// script runner sets it around each compile. A default origin leaves the
// thread untouched, so a nested compile that has none (a module's import
// resolved inside the compile) keeps the enclosing scope's facts.
class COMPONENT_EXPORT(REB_NATIVE_PROBE_SINK) NativeCompiledScriptScope final {
 public:
  explicit NativeCompiledScriptScope(NativeCompiledScriptOrigin origin,
                                     std::uint64_t fetch_request_id = 0) noexcept;
  // A handler attribute: the name, and the handler flags of the scope chain.
  NativeCompiledScriptScope(std::string_view handler_attribute,
                            std::uint32_t handler_flags) noexcept;
  NativeCompiledScriptScope(const NativeCompiledScriptScope&) = delete;
  NativeCompiledScriptScope& operator=(const NativeCompiledScriptScope&) = delete;
  ~NativeCompiledScriptScope();

  [[nodiscard]] static NativeCompiledScriptOriginInfo Current() noexcept;

 private:
  NativeCompiledScriptOriginInfo previous_;
  bool active_;
};

// Puts what the scope names on the record a compile callback is building. The
// callback runs before the compiling call returns, on the compiling thread, so
// the scope is the one Blink set for this text. The attribute name is copied
// into `attribute_storage`, which the record's view refers to: it must outlive
// the record's use.
inline void NativeApplyCompiledScriptOrigin(NativeCompiledScript& script,
                                            const NativeCompiledScriptOriginInfo& info,
                                            std::string& attribute_storage) {
  script.origin = info.origin;
  script.fetch_request_id = info.fetch_request_id;
  script.handler_flags = info.handler_flags;
  attribute_storage.clear();
  for (const std::uint8_t byte : info.handler_attribute) {
    if (byte == 0) {
      break;
    }
    attribute_storage.push_back(static_cast<char>(byte));
  }
  script.handler_attribute = attribute_storage;
}

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_COMPILED_SCRIPT_SCOPE_H_
