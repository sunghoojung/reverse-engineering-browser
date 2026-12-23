// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// Runs the cases of a host harness. Each case is a process of its own, so one
// that crashes names itself and the others still run.
#ifndef REB_TOOLS_NATIVE_DEBUGGER_PAUSE_CASE_RUNNER_H_
#define REB_TOOLS_NATIVE_DEBUGGER_PAUSE_CASE_RUNNER_H_

#include <functional>
#include <string>
#include <string_view>
#include <vector>

namespace stand_in {

struct NamedCase {
  std::string name;
  // Runs on a thread of its own, as a client does, while the calling thread is
  // the browser's and the renderer's.
  std::function<void()> run;
};

// Ends the case with `what` unless `condition` holds.
void Check(bool condition, std::string_view what);

// A folder of the case's own, only for its user, for a socket.
std::string MakeCaseFolder();

// All cases, or the one the arguments name. `prepare` runs first on the main
// thread of a case.
int RunCases(int count,
             char** arguments,
             const std::vector<NamedCase>& cases,
             const std::function<void()>& prepare,
             std::string_view subject);

}  // namespace stand_in

#endif  // REB_TOOLS_NATIVE_DEBUGGER_PAUSE_CASE_RUNNER_H_
