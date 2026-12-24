// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// Mojo pipes, working, with the four rules these files live by: messages of
// one pipe arrive in order, nothing is ordered between two pipes, an answer
// destroyed without being given while its pipe is open ends the process, and so
// does a reset with a reason while an answer is still to come
// (InterfaceEndpointClient::PassHandle).
#ifndef REB_TOOLS_NATIVE_DEBUGGER_PAUSE_MOJO_STUBS_H_
#define REB_TOOLS_NATIVE_DEBUGGER_PAUSE_MOJO_STUBS_H_

#include <cstdint>
#include <deque>
#include <string>
#include <string_view>
#include <vector>

#include "task_stubs.h"

namespace mojo {
namespace internal {

// Every pipe there is, so that the end of the renderer process can close its
// end of each.
class PipeEnds {
 public:
  virtual ~PipeEnds() = default;
  static void LoseRenderer() {
    for (const std::weak_ptr<PipeEnds>& known : std::vector(All())) {
      if (const auto pipe = known.lock()) {
        pipe->CloseRendererEnd();
      }
    }
  }

 protected:
  static std::vector<std::weak_ptr<PipeEnds>>& All() {
    static std::vector<std::weak_ptr<PipeEnds>> all;
    return all;
  }
  virtual void CloseRendererEnd() = 0;
};

template <typename T>
class Pipe : public PipeEnds, public std::enable_shared_from_this<Pipe<T>> {
 public:
  using Message = base::OnceCallback<void(T*)>;

  static std::shared_ptr<Pipe> Make() {
    auto pipe = std::make_shared<Pipe>();
    All().push_back(pipe);
    return pipe;
  }

  void Send(Message message) {
    if (remote_open_ && receiver_open_) {
      sent_.push_back(std::move(message));
      Deliver();
    }
  }
  void BindReceiver(T* impl, stand_in::Queue queue) {
    impl_ = impl;
    receiver_queue_ = queue;
    Deliver();
    if (!remote_open_) {
      TellReceiver();
    }
  }
  void BindRemote(stand_in::Queue queue) { remote_queue_ = queue; }
  [[nodiscard]] bool WaitsForAnswers() const { return !owed_.empty(); }
  void CloseRemote(std::uint32_t reason = 0) {
    if (std::exchange(remote_open_, false)) {
      reason_ = reason;
      owed_.clear();
      TellReceiver();
    }
  }
  void CloseReceiver() {
    if (std::exchange(receiver_open_, false)) {
      impl_ = nullptr;
      receiver_lost = Lost();
      sent_.clear();
      stand_in::World::Get().Post(remote_queue_,
                                  base::BindOnce(&Pipe::OnReceiverGone, this->shared_from_this()));
    }
  }

  // What the implementation gets for `callback`, the caller's.
  template <typename... Args>
  base::OnceCallback<void(Args...)> Owe(base::OnceCallback<void(Args...)> callback) {
    const int id = next_owed_++;
    owed_[id] = std::make_shared<base::OnceCallback<void(Args...)>>(std::move(callback));
    return base::OnceCallback<void(Args...)>(
        std::make_unique<Responder<Args...>>(this->shared_from_this(), id));
  }

  using Lost = base::OnceCallback<void(std::uint32_t, const std::string&)>;
  Lost receiver_lost;
  base::OnceClosure remote_lost;

 private:
  template <typename... Args>
  struct Responder final : base::OnceCallback<void(Args...)>::Body {
    Responder(std::shared_ptr<Pipe> from, int owed) : pipe(std::move(from)), id(owed) {}
    ~Responder() override {
      if (!given && pipe->receiver_open_ && pipe->remote_open_) {
        stand_in::Crash("a Mojo answer was destroyed without being given while its pipe is open");
      }
    }
    void Run(Args... args) override {
      given = true;
      if (!pipe->receiver_open_) {
        return;
      }
      stand_in::World::Get().Post(
          pipe->remote_queue_,
          base::BindOnce(
              [](std::shared_ptr<Pipe> to, int answered, std::decay_t<Args>... values) {
                const auto found = to->owed_.find(answered);
                if (found == to->owed_.end()) {
                  return;
                }
                const auto callback =
                    std::static_pointer_cast<base::OnceCallback<void(Args...)>>(found->second);
                to->owed_.erase(found);
                std::move(*callback).Run(values...);
              },
              pipe, id, std::decay_t<Args>(args)...));
    }
    std::shared_ptr<Pipe> pipe;
    int id;
    bool given = false;
  };

  void CloseRendererEnd() override {
    constexpr bool kReceives = T::kReceiverQueue == stand_in::Queue::kRendererIo ||
                               T::kReceiverQueue == stand_in::Queue::kPage;
    if constexpr (kReceives) {
      CloseReceiver();
    } else {
      CloseRemote();
    }
  }

  void Deliver() {
    if (impl_) {
      while (!sent_.empty()) {
        stand_in::World::Get().Post(
            receiver_queue_,
            base::BindOnce(&Pipe::Arrive, this->shared_from_this(), std::move(sent_.front())));
        sent_.pop_front();
      }
    }
  }
  void Arrive(Message message) {
    if (receiver_open_) {
      std::move(message).Run(impl_);
    }
  }
  void TellReceiver() {
    if (impl_) {
      stand_in::World::Get().Post(receiver_queue_,
                                  base::BindOnce(&Pipe::OnRemoteGone, this->shared_from_this()));
    }
  }
  void OnRemoteGone() {
    if (receiver_open_ && receiver_lost) {
      std::move(receiver_lost).Run(reason_, std::string());
    }
  }
  void OnReceiverGone() {
    // The handler runs first and the answers still owed are dropped after it,
    // as InterfaceEndpointClient::NotifyError does.
    const auto owed = std::move(owed_);
    owed_.clear();
    if (remote_open_ && remote_lost) {
      std::move(remote_lost).Run();
    }
  }

  T* impl_ = nullptr;
  bool remote_open_ = true;
  bool receiver_open_ = true;
  // What the remote end said as it closed.
  std::uint32_t reason_ = 0;
  stand_in::Queue receiver_queue_ = stand_in::Queue::kUi;
  stand_in::Queue remote_queue_ = stand_in::Queue::kUi;
  std::deque<Message> sent_;
  int next_owed_ = 1;
  std::map<int, std::shared_ptr<void>> owed_;
};

// One end of a pipe on its way to whoever binds it. Dropped on the way, it
// closes, as a message pipe handle does.
template <typename T, bool RemoteEnd>
class PendingEnd {
 public:
  PendingEnd() = default;
  explicit PendingEnd(std::shared_ptr<Pipe<T>> pipe) : pipe_(std::move(pipe)) {}
  PendingEnd(PendingEnd&&) noexcept = default;
  PendingEnd& operator=(PendingEnd&&) noexcept = default;
  ~PendingEnd() {
    if (pipe_) {
      RemoteEnd ? pipe_->CloseRemote() : pipe_->CloseReceiver();
    }
  }
  std::shared_ptr<Pipe<T>> Take() { return std::move(pipe_); }

 private:
  std::shared_ptr<Pipe<T>> pipe_;
};

template <typename T>
class ReceiverEnd {
 public:
  explicit ReceiverEnd(T* impl) : impl_(impl) {}
  ~ReceiverEnd() { reset(); }
  void set_disconnect_handler(base::OnceClosure handler) {
    pipe_->receiver_lost = base::BindOnce(
        [](base::OnceClosure run, std::uint32_t, const std::string&) { std::move(run).Run(); },
        std::move(handler));
  }
  void set_disconnect_with_reason_handler(typename Pipe<T>::Lost handler) {
    pipe_->receiver_lost = std::move(handler);
  }
  void reset() {
    if (pipe_) {
      std::exchange(pipe_, nullptr)->CloseReceiver();
    }
  }
  bool is_bound() const { return pipe_ != nullptr; }

 protected:
  void BindPipe(std::shared_ptr<Pipe<T>> pipe, stand_in::Queue queue) {
    pipe_ = std::move(pipe);
    pipe_->BindReceiver(impl_, queue);
  }

 private:
  T* impl_;
  std::shared_ptr<Pipe<T>> pipe_;
};

template <typename T>
class RemoteEnd {
 public:
  RemoteEnd() = default;
  RemoteEnd(RemoteEnd&&) noexcept = default;
  RemoteEnd& operator=(RemoteEnd&&) noexcept = default;
  ~RemoteEnd() { reset(); }
  void set_disconnect_handler(base::OnceClosure handler) {
    pipe_->remote_lost = std::move(handler);
  }
  void reset() { Close(0); }
  void ResetWithReason(const std::uint32_t reason, std::string_view) {
    if (pipe_ && pipe_->WaitsForAnswers()) {
      stand_in::Crash("a Mojo remote was reset with a reason while an answer is still to come");
    }
    Close(reason);
  }
  bool is_bound() const { return pipe_ != nullptr; }
  T* get() const { return proxy_.get(); }
  T* operator->() const {
    if (!proxy_) {
      stand_in::Crash("called through an unbound remote");
    }
    return get();
  }

 protected:
  void BindPipe(std::shared_ptr<Pipe<T>> pipe, stand_in::Queue queue) {
    pipe_ = std::move(pipe);
    pipe_->BindRemote(queue);
    proxy_ = std::make_unique<typename T::Proxy_>(pipe_);
  }

 private:
  void Close(const std::uint32_t reason) {
    proxy_.reset();
    if (pipe_) {
      std::exchange(pipe_, nullptr)->CloseRemote(reason);
    }
  }

  std::shared_ptr<Pipe<T>> pipe_;
  std::unique_ptr<T> proxy_;
};

}  // namespace internal

template <typename T>
using PendingReceiver = internal::PendingEnd<T, false>;
template <typename T>
class PendingRemote : public internal::PendingEnd<T, true> {
 public:
  using internal::PendingEnd<T, true>::PendingEnd;
};
template <typename T>
class PendingAssociatedReceiver : public internal::PendingEnd<T, false> {
 public:
  using internal::PendingEnd<T, false>::PendingEnd;
};

template <typename T>
class Receiver : public internal::ReceiverEnd<T> {
 public:
  using internal::ReceiverEnd<T>::ReceiverEnd;
  PendingRemote<T> BindNewPipeAndPassRemote() {
    auto pipe = internal::Pipe<T>::Make();
    this->BindPipe(pipe, T::kReceiverQueue);
    return PendingRemote<T>(pipe);
  }
  void Bind(PendingReceiver<T> receiver, scoped_refptr<base::SingleThreadTaskRunner>) {
    this->BindPipe(receiver.Take(), T::kReceiverQueue);
  }
};
template <typename T>
class AssociatedReceiver : public internal::ReceiverEnd<T> {
 public:
  using internal::ReceiverEnd<T>::ReceiverEnd;
  void Bind(PendingAssociatedReceiver<T> receiver) {
    this->BindPipe(receiver.Take(), T::kReceiverQueue);
  }
};
template <typename T>
class Remote : public internal::RemoteEnd<T> {
 public:
  void Bind(PendingRemote<T> remote) { this->BindPipe(remote.Take(), T::kRemoteQueue); }
  PendingReceiver<T> BindNewPipeAndPassReceiver() {
    auto pipe = internal::Pipe<T>::Make();
    this->BindPipe(pipe, T::kRemoteQueue);
    return PendingReceiver<T>(pipe);
  }
};
template <typename T>
class AssociatedRemote : public internal::RemoteEnd<T> {
 public:
  PendingAssociatedReceiver<T> BindNewEndpointAndPassReceiver() {
    auto pipe = internal::Pipe<T>::Make();
    this->BindPipe(pipe, T::kRemoteQueue);
    return PendingAssociatedReceiver<T>(pipe);
  }
};

// mojo/public/cpp/bindings/callback_helpers.h
namespace internal {
template <typename Signature>
class CallbackWithDeleteHelper;
template <typename... Args>
class CallbackWithDeleteHelper<void(Args...)> {
 public:
  CallbackWithDeleteHelper(base::OnceCallback<void(Args...)> callback, base::OnceClosure dropped)
      : callback_(std::move(callback)), dropped_(std::move(dropped)) {}
  ~CallbackWithDeleteHelper() {
    if (dropped_) {
      std::move(dropped_).Run();
    }
  }
  void Run(Args... args) {
    dropped_.Reset();
    std::move(callback_).Run(std::forward<Args>(args)...);
  }

 private:
  base::OnceCallback<void(Args...)> callback_;
  base::OnceClosure dropped_;
};
}  // namespace internal
template <typename T>
base::OnceCallback<T> WrapCallbackWithDropHandler(base::OnceCallback<T> callback,
                                                  base::OnceClosure dropped) {
  return base::BindOnce(&internal::CallbackWithDeleteHelper<T>::Run,
                        std::make_unique<internal::CallbackWithDeleteHelper<T>>(
                            std::move(callback), std::move(dropped)));
}
template <typename... Params, typename... Args>
base::OnceCallback<void(Params...)> WrapCallbackWithDefaultInvokeIfNotRun(
    base::OnceCallback<void(Params...)> callback,
    Args&&... args) {
  // One callback, given either way.
  auto shared = std::make_shared<base::OnceCallback<void(Params...)>>(std::move(callback));
  return WrapCallbackWithDropHandler(
      base::BindOnce([](std::shared_ptr<base::OnceCallback<void(Params...)>> run,
                        Params... values) { std::move(*run).Run(values...); },
                     shared),
      base::BindOnce([](std::shared_ptr<base::OnceCallback<void(Params...)>> run,
                        std::decay_t<Params>... values) { std::move(*run).Run(values...); },
                     shared, std::decay_t<Params>(std::forward<Args>(args))...));
}

}  // namespace mojo

#endif  // REB_TOOLS_NATIVE_DEBUGGER_PAUSE_MOJO_STUBS_H_
