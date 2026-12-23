// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// What `native_console.mojom` and the watch rules generate, by hand, and the two
// sibling overlay classes the Console session tells things to. On the working
// stand-ins of `tools/native-debugger-pause/`. A method added to the .mojom
// without a line here fails to compile.
#ifndef REB_TOOLS_NATIVE_CONSOLE_SESSION_CONSOLE_STUBS_H_
#define REB_TOOLS_NATIVE_CONSOLE_SESSION_CONSOLE_STUBS_H_

#include <cstdint>
#include <memory>
#include <string>
#include <utility>
#include <vector>

#include "chromium_stubs.h"
#include "shared_memory_stubs.h"

namespace reb::mojom {

class NativeConsoleControlProxy;
class NativeConsoleAgentProxy;

class NativeConsoleControl {
 public:
  static constexpr char Name_[] = "reb.mojom.NativeConsoleControl";
  using Proxy_ = NativeConsoleControlProxy;
  static constexpr stand_in::Queue kReceiverQueue = stand_in::Queue::kRendererIo;
  static constexpr stand_in::Queue kRemoteQueue = stand_in::Queue::kUi;
  virtual ~NativeConsoleControl() = default;
  virtual void Stop(std::uint64_t request_id) = 0;
};

class NativeConsoleAgent {
 public:
  static constexpr char Name_[] = "reb.mojom.NativeConsoleAgent";
  using Proxy_ = NativeConsoleAgentProxy;
  static constexpr stand_in::Queue kReceiverQueue = stand_in::Queue::kPage;
  static constexpr stand_in::Queue kRemoteQueue = stand_in::Queue::kUi;
  using RuntimeCallback =
      base::OnceCallback<void(std::uint16_t, std::uint16_t, const std::string&)>;
  using EvaluateCallback = RuntimeCallback;
  virtual ~NativeConsoleAgent() = default;
  virtual void BindControl(mojo::PendingReceiver<NativeConsoleControl> control) = 0;
  virtual void Runtime(const base::UnguessableToken& document,
                       std::uint64_t request_id,
                       base::UnsafeSharedMemoryRegion turn,
                       const std::string& command,
                       RuntimeCallback callback) = 0;
  virtual void Evaluate(const base::UnguessableToken& document,
                        std::uint64_t request_id,
                        base::UnsafeSharedMemoryRegion turn,
                        const std::string& source,
                        EvaluateCallback callback) = 0;
};

class NativeConsoleControlProxy final : public NativeConsoleControl {
 public:
  using Pipe = mojo::internal::Pipe<NativeConsoleControl>;
  explicit NativeConsoleControlProxy(std::shared_ptr<Pipe> pipe) : pipe_(std::move(pipe)) {}
  void Stop(std::uint64_t request_id) override {
    pipe_->Send(base::BindOnce(
        [](std::uint64_t request, NativeConsoleControl* control) { control->Stop(request); },
        request_id));
  }

 private:
  std::shared_ptr<Pipe> pipe_;
};

class NativeConsoleAgentProxy final : public NativeConsoleAgent {
 public:
  using Pipe = mojo::internal::Pipe<NativeConsoleAgent>;
  explicit NativeConsoleAgentProxy(std::shared_ptr<Pipe> pipe) : pipe_(std::move(pipe)) {}
  void BindControl(mojo::PendingReceiver<NativeConsoleControl> control) override {
    pipe_->Send(
        base::BindOnce([](mojo::PendingReceiver<NativeConsoleControl> given,
                          NativeConsoleAgent* agent) { agent->BindControl(std::move(given)); },
                       std::move(control)));
  }
  void Runtime(const base::UnguessableToken& document,
               std::uint64_t request_id,
               base::UnsafeSharedMemoryRegion turn,
               const std::string& command,
               RuntimeCallback callback) override {
    Command(&NativeConsoleAgent::Runtime, document, request_id, std::move(turn), command,
            std::move(callback));
  }
  void Evaluate(const base::UnguessableToken& document,
                std::uint64_t request_id,
                base::UnsafeSharedMemoryRegion turn,
                const std::string& source,
                EvaluateCallback callback) override {
    Command(&NativeConsoleAgent::Evaluate, document, request_id, std::move(turn), source,
            std::move(callback));
  }

 private:
  using Method = void (NativeConsoleAgent::*)(const base::UnguessableToken&,
                                              std::uint64_t,
                                              base::UnsafeSharedMemoryRegion,
                                              const std::string&,
                                              RuntimeCallback);
  void Command(Method method,
               const base::UnguessableToken& document,
               std::uint64_t request_id,
               base::UnsafeSharedMemoryRegion turn,
               const std::string& text,
               RuntimeCallback callback) {
    pipe_->Send(base::BindOnce(
        [](Method run, base::UnguessableToken to, std::uint64_t request,
           base::UnsafeSharedMemoryRegion word, std::string body, RuntimeCallback answer,
           NativeConsoleAgent* agent) {
          (agent->*run)(to, request, std::move(word), body, std::move(answer));
        },
        method, document, request_id, std::move(turn), text, pipe_->Owe(std::move(callback))));
  }

  std::shared_ptr<Pipe> pipe_;
};

struct NativeWatchRequestRule {
  static std::unique_ptr<NativeWatchRequestRule> New(std::string url_contains, std::string method) {
    return std::make_unique<NativeWatchRequestRule>(
        NativeWatchRequestRule{std::move(url_contains), std::move(method)});
  }
  std::string url_contains;
  std::string method;
};
struct NativeWatchScope {
  static std::unique_ptr<NativeWatchScope> New() { return std::make_unique<NativeWatchScope>(); }
  std::uint64_t serial = 0;
  std::string origin;
  bool top_frame = false;
  std::vector<std::unique_ptr<NativeWatchRequestRule>> requests;
  std::vector<std::string> events;
  bool timers = false;
  bool csp = false;
  bool uncaught = false;
  bool caught = false;
};
using NativeWatchScopePtr = std::unique_ptr<NativeWatchScope>;

}  // namespace reb::mojom

namespace reb {

// browser/native_probe_session.h
class NativeProbeSession {
 public:
  static NativeProbeSession& Get() {
    static NativeProbeSession session;
    return session;
  }
  void SetDebuggerWatchScope(mojom::NativeWatchScopePtr scope) { kept = std::move(scope); }
  mojom::NativeWatchScopePtr kept;
};

// browser/native_console_document_start.h
class NativeConsoleDocumentStartRegistry {
 public:
  static NativeConsoleDocumentStartRegistry& Get() {
    static NativeConsoleDocumentStartRegistry registry;
    return registry;
  }
  static bool IsPermitted() { return false; }
  bool Arm(const base::ListValue&, std::string&) { return true; }
  bool Add(const base::ListValue&, std::string&) { return true; }
  bool Remove(const base::ListValue&, std::string&) { return true; }
  void Clear() {}
  base::DictValue State(std::uint64_t) const { return base::DictValue(); }
};

}  // namespace reb

#endif  // REB_TOOLS_NATIVE_CONSOLE_SESSION_CONSOLE_STUBS_H_
