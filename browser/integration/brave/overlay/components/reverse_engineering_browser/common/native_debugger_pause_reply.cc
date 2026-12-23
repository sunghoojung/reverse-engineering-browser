// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/common/native_debugger_pause_reply.h"

#include <optional>

#include "base/command_line.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"

namespace reb {

std::string NativeDebuggerPauseJson(const base::DictValue& body) {
  std::string encoded;
  base::JSONWriter::WriteWithOptions(body, base::JSONWriter::OPTIONS_OMIT_DOUBLE_TYPE_PRESERVATION,
                                     &encoded);
  return encoded;
}

std::string NativeDebuggerPauseActionOf(const std::string& command,
                                        const NativeDebuggerPauseOperation operation) {
  if (const std::optional<base::DictValue> parsed =
          base::JSONReader::ReadDict(command, base::JSON_PARSE_RFC)) {
    if (const std::string* action = parsed->FindString("action"); action && !action->empty()) {
      return *action;
    }
  }
  return NativeDebuggerPauseOperationName(operation);
}

std::string NativeDebuggerPauseRefusal(const NativeDebuggerPauseStatus status,
                                       const std::string_view action,
                                       const NativeDebuggerPauseStanding standing,
                                       const std::string_view reason) {
  base::DictValue body;
  body.Set("action", action);
  body.Set("status", NativeDebuggerPauseStatusName(status));
  body.Set("reason", reason);
  body.Set("active_indication",
           standing.armed ? base::Value(kNativeDebuggerPauseActiveIndication) : base::Value());
  body.Set("paused", standing.paused);
  body.Set("resumed", false);
  for (const char* field : {"lease", "pause", "breakpoint", "value", "properties"}) {
    body.Set(field, base::Value());
  }
  return NativeDebuggerPauseJson(body);
}

bool NativeDebuggerPauseQuietMode() {
  return base::CommandLine::ForCurrentProcess()
             ->GetSwitchValueASCII("js-flags")
             .find("--reb-ignore-debugger-statements") != std::string::npos;
}

}  // namespace reb
