// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "case_runner.h"

#include <spawn.h>
#include <sys/wait.h>
#include <unistd.h>

#include <algorithm>
#include <cstdlib>
#include <iostream>
#include <map>
#include <thread>

#include "task_stubs.h"

extern char** environ;

namespace stand_in {

void Crash(const std::string& what) {
  std::cerr << "  " << what << std::endl;
  _exit(1);
}

void Check(const bool condition, const std::string_view what) {
  if (!condition) {
    Crash("expected: " + std::string(what));
  }
}

std::string MakeCaseFolder() {
  // The script that runs this removes its TMPDIR, so a case that crashes leaves
  // nothing behind.
  const char* const temporary = std::getenv("TMPDIR");
  std::string folder = std::string(temporary ? temporary : "/tmp") + "/reb-XXXXXX";
  Check(mkdtemp(folder.data()) != nullptr, "a folder for the socket");
  return folder;
}

namespace {

int RunOne(const NamedCase& chosen, const std::function<void()>& prepare) {
  prepare();
  std::thread([&] {
    chosen.run();
    // Nothing is taken apart: a renderer and a browser do not end that way, a
    // socket's thread still waits, and a page may still be stopped.
    _exit(0);
  }).detach();
  World::Get().RunUntil([] { return false; }, "the case ended");
  return 1;
}

int RunAll(const char* self, const std::vector<NamedCase>& cases, const std::string_view subject) {
  std::map<pid_t, std::string> running;
  std::size_t failed = 0;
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
      ++failed;
    }
    running.erase(ended);
  }
  if (failed != 0) {
    std::cerr << failed << " of " << cases.size() << " cases failed\n";
    return 1;
  }
  std::cout << "PASS " << subject << ": " << cases.size() << " cases\n";
  return 0;
}

}  // namespace

int RunCases(const int count,
             char** arguments,
             const std::vector<NamedCase>& cases,
             const std::function<void()>& prepare,
             const std::string_view subject) {
  if (count < 2) {
    return RunAll(arguments[0], cases, subject);
  }
  const auto chosen = std::ranges::find(cases, std::string(arguments[1]), &NamedCase::name);
  if (chosen == cases.end()) {
    std::cerr << "no case is named " << arguments[1] << "\n";
    return 2;
  }
  return RunOne(*chosen, prepare);
}

}  // namespace stand_in
