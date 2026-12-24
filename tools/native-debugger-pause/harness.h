// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// What a case of the pausing debugger's host test works with: one tab, the real
// host behind its real socket, and a client that asks it as the backend does.
#ifndef REB_TOOLS_NATIVE_DEBUGGER_PAUSE_HARNESS_H_
#define REB_TOOLS_NATIVE_DEBUGGER_PAUSE_HARNESS_H_

#include <functional>
#include <future>
#include <string>
#include <string_view>
#include <vector>

#include "brave/components/reverse_engineering_browser/common/native_debugger_pause.h"
#include "case_runner.h"
#include "fake_page.h"

namespace stand_in {

using Operation = reb::NativeDebuggerPauseOperation;

struct Reply {
  // False when the socket closed without one.
  bool arrived = false;
  bool paused = false;
  bool resumed = false;
  reb::NativeDebuggerPauseStatus status = reb::NativeDebuggerPauseStatus::kMalformed;
  std::string text;
  base::DictValue body;

  [[nodiscard]] std::string Word(std::string_view path) const;
  // The value at a path such as "pause.frames.0.function_name", or null.
  [[nodiscard]] const base::Value* At(std::string_view path) const;
  [[nodiscard]] bool Is(std::string_view path, bool expected) const;
  [[nodiscard]] double Number(std::string_view path) const;
  [[nodiscard]] bool Null(std::string_view path) const;
};

// A case runs on a thread of its own, as a client does. Everything of the page
// is done on the main thread, through `Do`.
class Tab {
 public:
  static constexpr std::uint64_t kTop = 100;
  static constexpr std::uint64_t kChild = 101;

  explicit Tab(std::string socket) : socket_(std::move(socket)) {}

  Page page;
  Frame* top = nullptr;
  Frame* child = nullptr;

  // Adds a frame and the agent the renderer makes for it. Main thread.
  Frame& Add(std::uint64_t console_id, Frame* parent = nullptr);

  // Runs `step` on the main thread and waits for it. Not for a step that stops
  // the page: that one goes through `Script`.
  void Do(std::function<void()> step);
  // Queues `step` as a script of the page.
  void Script(std::function<void()> step);
  // A task of the page that stops, and notes in `Page::did` when it ends.
  void StopAt(Frame& at, std::string params);
  // The same inside a task that runs. Main thread.
  void StopHere(Frame& at, std::string_view params);
  // Waits until `done`, asked on the main thread, holds.
  void Eventually(const std::function<bool()>& done, std::string_view what);
  // Waits until everything that is ready has run.
  void Settle();
  // The evidence says once why the authorization ended, whichever process
  // ended it.
  void CheckRecordedEnd(std::uint8_t reason);
  // What the page's scripts did, in this order and nothing else.
  void CheckDid(const std::vector<std::string>& expected);

  Reply Ask(Operation operation,
            std::uint64_t target = 0,
            std::uint64_t lease = 0,
            const std::string& command = std::string());
  std::future<Reply> AskSoon(Operation operation,
                             std::uint64_t target,
                             std::uint64_t lease,
                             std::string command);
  Reply State() { return Ask(Operation::kState); }
  // Selects a document, and fails the case when that does not work.
  void Select(std::uint64_t target);
  // Waits for the page to be stopped and answers with the state.
  Reply StoppedState();
  std::uint64_t Lease();
  void Resume(std::uint64_t target);
  Reply Evaluate(std::uint64_t target, const std::string& expression = "1");
  Reply Properties(std::uint64_t target, const std::string& object, const std::string& more = "");

 private:
  const std::string socket_;
};

struct Case {
  std::string name;
  std::function<void(Tab&)> run;
};

void CheckWord(const Reply& reply, std::string_view path, std::string_view expected);

void AddLeavingCases(std::vector<Case>& cases);
void AddLifetimeCases(std::vector<Case>& cases);
void AddStopCases(std::vector<Case>& cases);
void AddValueCases(std::vector<Case>& cases);

}  // namespace stand_in

#endif  // REB_TOOLS_NATIVE_DEBUGGER_PAUSE_HARNESS_H_
