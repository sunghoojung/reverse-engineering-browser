// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// The pausing debugger's own files, compiled and run without a browser: the
// real host on its real socket, the real agent and session, on a stand-in of
// Mojo, Blink and V8's inspector. No machine that runs the gate can build
// Brave, and most of what broke here was who is told first when a page goes.
//
// Each case is a process of its own, so one that crashes names itself and the
// others still run.
#include <spawn.h>
#include <sys/wait.h>
#include <unistd.h>

#include <algorithm>
#include <cstdlib>
#include <iostream>
#include <map>
#include <string>
#include <thread>
#include <vector>

#include "brave/components/reverse_engineering_browser/browser/native_debugger_pause_host.h"
#include "harness.h"

extern char** environ;

namespace stand_in {
namespace {

// The wire header's own rules, which need no stand-in at all.
static_assert(Operation::kMaximum == Operation::kGetProperties);
static_assert(!reb::NativeDebuggerPauseRunsScript(Operation::kResume));
static_assert(reb::NativeDebuggerPauseRunsScript(Operation::kEvaluateOnFrame));
static_assert(reb::NativeDebuggerPauseNeedsLease(Operation::kStepOver));
static_assert(reb::NativeDebuggerPauseNeedsConfirmation(Operation::kSelectDocument));

int RunCase(const Case& chosen) {
  // The script that runs this removes its TMPDIR, so a case that crashes leaves
  // nothing behind.
  const char* const temporary = std::getenv("TMPDIR");
  std::string folder = std::string(temporary ? temporary : "/tmp") + "/reb-XXXXXX";
  Check(mkdtemp(folder.data()) != nullptr, "a folder for the socket");
  const std::string socket = folder + "/s";
  base::CommandLine::ForCurrentProcess()->AppendSwitchASCII(reb::kNativeDebuggerPauseSwitch,
                                                            socket);
  Tab tab(socket);
  tab.top = &tab.Add(Tab::kTop);
  tab.child = &tab.Add(Tab::kChild, tab.top);
  reb::StartNativeDebuggerPauseHost();
  std::thread([&] {
    chosen.run(tab);
    unlink(socket.c_str());
    rmdir(folder.c_str());
    // Nothing is taken apart: a renderer and a browser do not end that way, the
    // socket's thread still waits, and the page may still be stopped.
    _exit(0);
  }).detach();
  World::Get().RunUntil([] { return false; }, "the case ended");
  return 1;
}

int RunAll(const char* self, const std::vector<Case>& cases) {
  std::map<pid_t, std::string> running;
  std::vector<std::string> failed;
  std::size_t next = 0;
  const std::size_t width = std::max(2U, std::thread::hardware_concurrency() / 2);
  while (next < cases.size() || !running.empty()) {
    if (next < cases.size() && running.size() < width) {
      std::string name = cases[next++].name;
      std::string program = self;
      char* arguments[] = {program.data(), name.data(), nullptr};
      pid_t child = 0;
      Check(posix_spawn(&child, self, nullptr, nullptr, arguments, environ) == 0, "a process");
      running.emplace(child, name);
      continue;
    }
    int status = 0;
    const pid_t ended = waitpid(-1, &status, 0);
    if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) {
      std::cerr << "FAIL " << running[ended] << std::endl;
      failed.push_back(running[ended]);
    }
    running.erase(ended);
  }
  if (!failed.empty()) {
    std::cerr << failed.size() << " of " << cases.size() << " cases failed\n";
    return 1;
  }
  std::cout << "PASS native debugger pause: " << cases.size()
            << " cases of the real host, agent and session\n";
  return 0;
}

}  // namespace
}  // namespace stand_in

int main(int count, char** arguments) {
  std::vector<stand_in::Case> cases;
  stand_in::AddLifetimeCases(cases);
  stand_in::AddStopCases(cases);
  stand_in::AddValueCases(cases);
  if (count < 2) {
    return stand_in::RunAll(arguments[0], cases);
  }
  const auto chosen = std::ranges::find(cases, std::string(arguments[1]), &stand_in::Case::name);
  if (chosen == cases.end()) {
    std::cerr << "no case is named " << arguments[1] << "\n";
    return 2;
  }
  return stand_in::RunCase(*chosen);
}
