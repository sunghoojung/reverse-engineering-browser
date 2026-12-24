// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// The pausing debugger's own files, compiled and run without a browser: the
// real host on its real socket, the real agent and session, on a stand-in of
// Mojo, Blink and V8's inspector. No machine that runs the gate can build
// Brave, and most of what broke here was who is told first when a page goes.
#include <memory>
#include <string>
#include <utility>
#include <vector>

#include "brave/components/reverse_engineering_browser/browser/native_debugger_pause_host.h"
#include "harness.h"

namespace stand_in {
namespace {

// The wire header's own rules, which need no stand-in at all.
static_assert(Operation::kMaximum == Operation::kGetProperties);
static_assert(!reb::NativeDebuggerPauseRunsScript(Operation::kResume));
static_assert(reb::NativeDebuggerPauseRunsScript(Operation::kEvaluateOnFrame));
static_assert(reb::NativeDebuggerPauseNeedsLease(Operation::kStepOver));
static_assert(reb::NativeDebuggerPauseNeedsConfirmation(Operation::kSelectDocument));

}  // namespace
}  // namespace stand_in

int main(int count, char** arguments) {
  using stand_in::Tab;
  std::vector<stand_in::Case> cases;
  stand_in::AddLeavingCases(cases);
  stand_in::AddLifetimeCases(cases);
  stand_in::AddStopCases(cases);
  stand_in::AddValueCases(cases);
  // Never taken apart: a case ends in the middle of what it does.
  static Tab* tab = nullptr;
  std::vector<stand_in::NamedCase> named;
  for (const stand_in::Case& each : cases) {
    named.push_back({each.name, [&each] { each.run(*tab); }});
  }
  const auto prepare = [] {
    const std::string socket = stand_in::MakeCaseFolder() + "/s";
    base::CommandLine::ForCurrentProcess()->AppendSwitchASCII(reb::kNativeDebuggerPauseSwitch,
                                                              socket);
    tab = new Tab(socket);
    tab->top = &tab->Add(Tab::kTop);
    tab->child = &tab->Add(Tab::kChild, tab->top);
    reb::StartNativeDebuggerPauseHost();
  };
  return stand_in::RunCases(count, arguments, named, prepare, "native debugger pause");
}
