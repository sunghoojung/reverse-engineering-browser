// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_DEBUGGER_PAUSE_REPLY_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_DEBUGGER_PAUSE_REPLY_H_

#include <string>
#include <string_view>

#include "base/values.h"
#include "brave/components/reverse_engineering_browser/common/native_debugger_pause.h"

// The JSON bodies of protocol/native-debugger-pause-v1.md that both the
// browser and the renderer write, so a refusal reads the same whichever of
// them made it.
namespace reb {

// `body` as JSON. Numbers past 32 bits are doubles in a base::Value; one that
// is whole is written as an integer, which is what the schema asks for.
[[nodiscard]] std::string NativeDebuggerPauseJson(const base::DictValue& body);

// The action a command names, or the operation's own name when the body names
// none or cannot be read. The backend checks this name against the one it
// sent, so every reply carries it.
[[nodiscard]] std::string NativeDebuggerPauseActionOf(const std::string& command,
                                                      NativeDebuggerPauseOperation operation);

// What a refusal says about the session it refused. A refusal changes nothing,
// so it is no way to learn that nothing is armed or that no page is held.
struct NativeDebuggerPauseStanding final {
  bool armed = false;
  bool paused = false;
};

// A refusal: its action, its status, why in words, and null for every body.
[[nodiscard]] std::string NativeDebuggerPauseRefusal(NativeDebuggerPauseStatus status,
                                                     std::string_view action,
                                                     NativeDebuggerPauseStanding standing,
                                                     std::string_view reason);

// True when this process was started with the V8 flag that makes a page's own
// `debugger;` statement a no-op, which the packaged app sets by default.
[[nodiscard]] bool NativeDebuggerPauseQuietMode();

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_DEBUGGER_PAUSE_REPLY_H_
