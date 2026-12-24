// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "harness.h"

#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

#include <algorithm>
#include <chrono>
#include <thread>

#include "brave/components/reverse_engineering_browser/common/native_console_io.h"
#include "brave/components/reverse_engineering_browser/renderer/native_debugger_pause_agent.h"
#include "overlay_stubs.h"

namespace stand_in {

void CheckWord(const Reply& reply, const std::string_view path, const std::string_view expected) {
  if (reply.Word(path) != expected) {
    Crash("expected " + std::string(path) + " to be " + std::string(expected) + " in " +
          reply.text.substr(0, 4000));
  }
}

const base::Value* Reply::At(std::string_view path) const {
  const base::DictValue* dict = &body;
  const base::ListValue* list = nullptr;
  while (true) {
    const std::size_t dot = path.find('.');
    const std::string_view step = path.substr(0, dot);
    const base::Value* found = nullptr;
    if (dict) {
      found = dict->Find(step);
    } else if (list) {
      const std::size_t index = std::stoul(std::string(step));
      found = index < list->size() ? &(*list)[index] : nullptr;
    }
    if (!found || dot == std::string_view::npos) {
      return found;
    }
    dict = found->GetIfDict();
    list = found->GetIfList();
    path.remove_prefix(dot + 1);
  }
}

std::string Reply::Word(const std::string_view path) const {
  const base::Value* const found = At(path);
  const std::string* const word = found ? found->GetIfString() : nullptr;
  return word ? *word : std::string("(no text)");
}

bool Reply::Is(const std::string_view path, const bool expected) const {
  const base::Value* const found = At(path);
  return found && found->GetIfBool() == expected;
}

double Reply::Number(const std::string_view path) const {
  const base::Value* const found = At(path);
  return found ? found->GetIfDouble().value_or(-1) : -1;
}

bool Reply::Null(const std::string_view path) const {
  const base::Value* const found = At(path);
  return found && found->is_none();
}

Frame& Tab::Add(const std::uint64_t console_id, Frame* parent) {
  Frame& added = page.Add(console_id, parent);
  reb::NativeDebuggerPauseAgent::CreateIfEnabled(added.render.get());
  return added;
}

void Tab::Do(std::function<void()> step) {
  std::promise<void> done;
  World::Get().Post(Queue::kUi, base::BindOnce(
                                    [](std::function<void()> run, std::promise<void>* told) {
                                      run();
                                      told->set_value();
                                    },
                                    std::move(step), &done));
  done.get_future().wait();
}

void Tab::Script(std::function<void()> step) {
  World::Get().Post(Queue::kPage,
                    base::BindOnce([](std::function<void()> run) { run(); }, std::move(step)));
}

void Tab::StopAt(Frame& at, std::string params) {
  Script([this, &at, message = std::move(params)] { StopHere(at, message); });
}

void Tab::StopHere(Frame& at, const std::string_view params) {
  const std::string task = "task " + std::to_string(at.host.console_id);
  page.Stop(at, params);
  if (!page.dead) {
    page.did.push_back(task);
  }
}

void Tab::CheckRecordedEnd(const std::uint8_t reason) {
  Do([&] {
    std::vector<std::uint8_t> ends;
    for (const auto& record : reb::NativeRequestStackWalk::records) {
      if (record.type == reb::NativeProbeType::kDebuggerAttached && record.tail[0] == 2) {
        ends.push_back(record.tail[1]);
      }
    }
    Check(ends == std::vector{reason}, "one record of the end, with the reason the state gives");
  });
}

void Tab::CheckDid(const std::vector<std::string>& expected) {
  Do([&] {
    if (page.did != expected) {
      std::string text;
      for (const std::string& each : page.did) {
        text += (text.empty() ? "" : ", ") + each;
      }
      std::string wanted;
      for (const std::string& each : expected) {
        wanted += (wanted.empty() ? "" : ", ") + each;
      }
      Crash("expected the page to do [" + wanted + "], and it did [" + text + "]");
    }
  });
}

void Tab::Eventually(const std::function<bool()>& done, const std::string_view what) {
  const auto limit = std::chrono::steady_clock::now() + std::chrono::seconds(5);
  while (true) {
    bool holds = false;
    Do([&] { holds = done(); });
    if (holds) {
      return;
    }
    if (std::chrono::steady_clock::now() > limit) {
      Crash("never happened: " + std::string(what));
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(1));
  }
}

void Tab::Settle() {
  // Tasks run in the order they were posted, so a few rounds pass everything
  // that one of them posted in turn.
  for (int round = 0; round < 16; ++round) {
    Do([] {});
  }
}

Reply Tab::Ask(const Operation operation,
               const std::uint64_t target,
               const std::uint64_t lease,
               const std::string& command) {
  Reply reply;
  const base::ScopedFD socket_fd(socket(AF_UNIX, SOCK_STREAM, 0));
  sockaddr_un address{};
  address.sun_family = AF_UNIX;
  std::ranges::copy(socket_, address.sun_path);
  Check(connect(socket_fd.get(), reinterpret_cast<const sockaddr*>(&address), sizeof(address)) == 0,
        "the debugger's socket takes a connection");
  reb::NativeDebuggerPauseRequest request;
  request.operation = operation;
  request.request_id = 9;
  request.target_id = target;
  request.lease_id = lease;
  request.payload_size = static_cast<std::uint32_t>(command.size());
  const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(5);
  Check(reb::NativeConsoleWrite(socket_fd.get(), reb::NativeConsoleBytes(request), deadline) &&
            reb::NativeConsoleWrite(socket_fd.get(), std::as_bytes(std::span(command)), deadline),
        "the debugger's socket takes a request");
  reb::NativeDebuggerPauseReply header;
  if (!reb::NativeConsoleRead(socket_fd.get(), reb::NativeConsoleBytes(header), deadline)) {
    return reply;
  }
  Check(header.payload_size <= reb::kNativeDebuggerPauseReplyLimit, "a reply within its bound");
  reply.text.resize(header.payload_size);
  Check(reb::NativeConsoleRead(socket_fd.get(), std::as_writable_bytes(std::span(reply.text)),
                               deadline),
        "a reply that is whole");
  std::optional<base::DictValue> body = base::JSONReader::ReadDict(reply.text);
  Check(body.has_value(), "a reply that is JSON");
  reply.body = std::move(*body);
  reply.arrived = true;
  reply.status = header.status;
  reply.paused = header.paused != 0;
  reply.resumed = (header.flags & reb::kNativeDebuggerPauseResumed) != 0;
  Check(reply.Is("paused", reply.paused) && reply.Is("resumed", reply.resumed),
        "a header that says what its body says");
  CheckWord(reply, "status", reb::NativeDebuggerPauseStatusName(reply.status));
  return reply;
}

std::future<Reply> Tab::AskSoon(const Operation operation,
                                const std::uint64_t target,
                                const std::uint64_t lease,
                                std::string command) {
  return std::async(std::launch::async,
                    [this, operation, target, lease, body = std::move(command)] {
                      return Ask(operation, target, lease, body);
                    });
}

void Tab::Select(const std::uint64_t target) {
  const Reply reply = Ask(Operation::kSelectDocument, target, 0,
                          R"({"action":"select_document","confirm_pause":true})");
  Check(reply.arrived, "an answer to select_document");
  CheckWord(reply, "status", "ok");
}

Reply Tab::StoppedState() {
  Eventually([this] { return page.stopped; }, "the page stopped");
  Reply state = State();
  Check(state.Is("paused", true), "a state that says the page is paused");
  return state;
}

std::uint64_t Tab::Lease() {
  return std::stoull(State().Word("lease.lease_id"));
}

void Tab::Resume(const std::uint64_t target) {
  const Reply reply = Ask(Operation::kResume, target, Lease(), R"({"action":"resume"})");
  CheckWord(reply, "status", "ok");
  Check(reply.resumed, "a resume that says it resumed");
  Eventually([this] { return !page.stopped; }, "the page runs again");
}

Reply Tab::Evaluate(const std::uint64_t target, const std::string& expression) {
  base::DictValue command;
  command.Set("action", "evaluate_on_frame");
  command.Set("call_frame_index", 0);
  command.Set("expression", expression);
  std::string text;
  base::JSONWriter::Write(command, &text);
  return Ask(Operation::kEvaluateOnFrame, target, Lease(), text);
}

Reply Tab::Properties(const std::uint64_t target,
                      const std::string& object,
                      const std::string& more) {
  return Ask(Operation::kGetProperties, target, Lease(),
             R"({"action":"get_properties","object_id":")" + object + "\"" + more + "}");
}

}  // namespace stand_in
