// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// What `native_debugger_pause.mojom` generates, by hand, so the overlay's
// implementations of these interfaces are checked against the declarations
// the generator would produce: one pure virtual per method, a reply callback
// typedef for each method that has one, the interface name the registry keys
// on, and the proxy a remote calls through. Kept beside the .mojom; a method
// added there without a line here fails to compile in this harness.
#ifndef REB_TOOLS_NATIVE_DEBUGGER_PAUSE_MOJOM_STUBS_H_
#define REB_TOOLS_NATIVE_DEBUGGER_PAUSE_MOJOM_STUBS_H_

#include <cstdint>
#include <string>

#include "chromium_stubs.h"

namespace reb::mojom {

class NativeDebuggerPauseAgentProxy;
class NativeDebuggerPauseObserverProxy;
class NativeDebuggerPauseBrokerProxy;

class NativeDebuggerPauseAgent {
 public:
  static constexpr char Name_[] = "reb.mojom.NativeDebuggerPauseAgent";
  using Proxy_ = NativeDebuggerPauseAgentProxy;
  static constexpr stand_in::Queue kReceiverQueue = stand_in::Queue::kRendererIo;
  static constexpr stand_in::Queue kRemoteQueue = stand_in::Queue::kUi;
  using CommandCallback = base::OnceCallback<void(std::uint16_t, bool, bool, const std::string&)>;
  virtual ~NativeDebuggerPauseAgent() = default;
  virtual void Command(const base::UnguessableToken& document,
                       std::uint16_t operation,
                       std::uint64_t lease_id,
                       std::uint64_t expires_at_monotonic_us,
                       const std::string& command,
                       CommandCallback callback) = 0;
  virtual void Ended(std::uint8_t reason) = 0;
};

class NativeDebuggerPauseObserver {
 public:
  static constexpr char Name_[] = "reb.mojom.NativeDebuggerPauseObserver";
  using Proxy_ = NativeDebuggerPauseObserverProxy;
  static constexpr stand_in::Queue kReceiverQueue = stand_in::Queue::kObserver;
  static constexpr stand_in::Queue kRemoteQueue = stand_in::Queue::kInspector;
  virtual ~NativeDebuggerPauseObserver() = default;
  virtual void Paused(std::uint64_t lease_id,
                      std::uint8_t reason,
                      std::uint64_t breakpoint_id,
                      std::uint32_t frames_recorded,
                      std::uint32_t async_frames,
                      bool frames_truncated) = 0;
  virtual void Resumed(std::uint64_t lease_id, std::uint8_t end, std::uint32_t paused_ms) = 0;
  virtual void Cleared(std::uint8_t reason, std::uint32_t breakpoints_dropped) = 0;
  virtual void State(const std::string& state) = 0;
};

class NativeDebuggerPauseBroker {
 public:
  static constexpr char Name_[] = "reb.mojom.NativeDebuggerPauseBroker";
  using Proxy_ = NativeDebuggerPauseBrokerProxy;
  static constexpr stand_in::Queue kReceiverQueue = stand_in::Queue::kPage;
  static constexpr stand_in::Queue kRemoteQueue = stand_in::Queue::kUi;
  virtual ~NativeDebuggerPauseBroker() = default;
  virtual void Attach(mojo::PendingReceiver<NativeDebuggerPauseAgent> agent,
                      mojo::PendingRemote<NativeDebuggerPauseObserver> observer,
                      std::uint64_t target_id,
                      std::uint64_t replaced_target_id) = 0;
};

class NativeDebuggerPauseAgentProxy final : public NativeDebuggerPauseAgent {
 public:
  using Pipe = mojo::internal::Pipe<NativeDebuggerPauseAgent>;
  explicit NativeDebuggerPauseAgentProxy(std::shared_ptr<Pipe> pipe) : pipe_(std::move(pipe)) {}
  void Command(const base::UnguessableToken& document,
               std::uint16_t operation,
               std::uint64_t lease_id,
               std::uint64_t expires_at_monotonic_us,
               const std::string& command,
               CommandCallback callback) override {
    pipe_->Send(base::BindOnce(
        [](base::UnguessableToken to, std::uint16_t code, std::uint64_t lease, std::uint64_t expiry,
           std::string body, CommandCallback answer, NativeDebuggerPauseAgent* agent) {
          agent->Command(to, code, lease, expiry, body, std::move(answer));
        },
        document, operation, lease_id, expires_at_monotonic_us, command,
        pipe_->Owe(std::move(callback))));
  }
  void Ended(std::uint8_t reason) override {
    pipe_->Send(base::BindOnce(
        [](std::uint8_t code, NativeDebuggerPauseAgent* agent) { agent->Ended(code); }, reason));
  }

 private:
  std::shared_ptr<Pipe> pipe_;
};

class NativeDebuggerPauseObserverProxy final : public NativeDebuggerPauseObserver {
 public:
  using Pipe = mojo::internal::Pipe<NativeDebuggerPauseObserver>;
  explicit NativeDebuggerPauseObserverProxy(std::shared_ptr<Pipe> pipe) : pipe_(std::move(pipe)) {}
  void Paused(std::uint64_t lease_id,
              std::uint8_t reason,
              std::uint64_t breakpoint_id,
              std::uint32_t frames_recorded,
              std::uint32_t async_frames,
              bool frames_truncated) override {
    pipe_->Send(base::BindOnce(
        [](std::uint64_t lease, std::uint8_t code, std::uint64_t breakpoint, std::uint32_t frames,
           std::uint32_t async, bool cut, NativeDebuggerPauseObserver* observer) {
          observer->Paused(lease, code, breakpoint, frames, async, cut);
        },
        lease_id, reason, breakpoint_id, frames_recorded, async_frames, frames_truncated));
  }
  void Resumed(std::uint64_t lease_id, std::uint8_t end, std::uint32_t paused_ms) override {
    pipe_->Send(base::BindOnce(
        [](std::uint64_t lease, std::uint8_t code, std::uint32_t held,
           NativeDebuggerPauseObserver* observer) { observer->Resumed(lease, code, held); },
        lease_id, end, paused_ms));
  }
  void Cleared(std::uint8_t reason, std::uint32_t breakpoints_dropped) override {
    pipe_->Send(base::BindOnce(
        [](std::uint8_t code, std::uint32_t dropped, NativeDebuggerPauseObserver* observer) {
          observer->Cleared(code, dropped);
        },
        reason, breakpoints_dropped));
  }
  void State(const std::string& state) override {
    pipe_->Send(base::BindOnce(
        [](std::string told, NativeDebuggerPauseObserver* observer) { observer->State(told); },
        state));
  }

 private:
  std::shared_ptr<Pipe> pipe_;
};

class NativeDebuggerPauseBrokerProxy final : public NativeDebuggerPauseBroker {
 public:
  using Pipe = mojo::internal::Pipe<NativeDebuggerPauseBroker>;
  explicit NativeDebuggerPauseBrokerProxy(std::shared_ptr<Pipe> pipe) : pipe_(std::move(pipe)) {}
  void Attach(mojo::PendingReceiver<NativeDebuggerPauseAgent> agent,
              mojo::PendingRemote<NativeDebuggerPauseObserver> observer,
              std::uint64_t target_id,
              std::uint64_t replaced_target_id) override {
    pipe_->Send(base::BindOnce(
        [](mojo::PendingReceiver<NativeDebuggerPauseAgent> commands,
           mojo::PendingRemote<NativeDebuggerPauseObserver> told, std::uint64_t target,
           std::uint64_t replaced, NativeDebuggerPauseBroker* broker) {
          broker->Attach(std::move(commands), std::move(told), target, replaced);
        },
        std::move(agent), std::move(observer), target_id, replaced_target_id));
  }

 private:
  std::shared_ptr<Pipe> pipe_;
};

}  // namespace reb::mojom

#endif  // REB_TOOLS_NATIVE_DEBUGGER_PAUSE_MOJOM_STUBS_H_
