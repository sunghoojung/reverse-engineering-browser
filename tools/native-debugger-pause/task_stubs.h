// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// Task runners, timers and the world that runs them. The browser UI thread,
// the renderer IO thread and the renderer main thread are queues that one test
// thread drains in order, so every run is the same; only the socket's accept
// thread is real. A nested pause loop drains the same queues from inside the
// script that stopped, all but the page's own, which is what a pause is.
#ifndef REB_TOOLS_NATIVE_DEBUGGER_PAUSE_TASK_STUBS_H_
#define REB_TOOLS_NATIVE_DEBUGGER_PAUSE_TASK_STUBS_H_

#include <condition_variable>
#include <list>
#include <mutex>
#include <thread>

#include "callback_stubs.h"

namespace stand_in {

enum class Queue {
  kUi,
  // The browser's end of the observer pipe: on the UI thread as well, and in
  // no order to it, because it is another pipe.
  kObserver,
  kRendererIo,
  // The page's pausable tasks.
  kPage,
  // The inspector's, which run while the page is paused.
  kInspector,
};

class World {
 public:
  static World& Get();

  void Post(Queue queue, base::OnceClosure task, base::TimeDelta delay = base::TimeDelta());
  // Runs tasks until `done`, and fails the test when it does not come true.
  void RunUntil(const std::function<bool()>& done, const char* what);
  // Runs everything that is ready now.
  void RunReady();
  // How many tasks of a queue have not run.
  [[nodiscard]] std::size_t Waiting(Queue queue);
  // Moves the clock on; what fell due runs in order.
  void Advance(int milliseconds);

  // The page stopped in the debugger: its own tasks wait.
  int page_paused = 0;
  // A script of the page is running: every task of its thread waits, but for
  // what the loop of a stop inside that script runs.
  int page_running = 0;
  // The renderer's main thread is inside a native call or a dialog: nothing of
  // it runs, the inspector's tasks included.
  bool renderer_blocked = false;
  // The renderer process has ended. What was queued in it never runs.
  bool renderer_dead = false;
  // The observer pipe is slower than the agent's.
  bool observer_held = false;
  std::atomic<std::int64_t> skipped_us = 0;

 private:
  struct Task {
    Queue queue;
    std::int64_t due;
    base::OnceClosure run;
  };
  bool RunOne();
  [[nodiscard]] bool MayRun(Queue queue) const;

  std::mutex lock_;
  std::list<Task> tasks_;
};

}  // namespace stand_in

namespace base {

// base/task/*.h
class SingleThreadTaskRunner : public RefCountedThreadSafe<SingleThreadTaskRunner> {
 public:
  explicit SingleThreadTaskRunner(std::optional<stand_in::Queue> queue) : queue_(queue) {
    if (!queue_) {
      // A thread of the pool, which takes one task after the other.
      std::thread([tasks = tasks_] {
        while (true) {
          tasks->Next().Run();
        }
      }).detach();
    }
  }
  virtual ~SingleThreadTaskRunner() = default;
  // The one thread that asks is the browser's.
  static scoped_refptr<SingleThreadTaskRunner> GetCurrentDefault() {
    return MakeRefCounted<SingleThreadTaskRunner>(stand_in::Queue::kUi);
  }
  bool PostTask(const Location& from, OnceClosure task) {
    return PostDelayedTask(from, std::move(task), TimeDelta());
  }
  bool PostDelayedTask(const Location&, OnceClosure task, TimeDelta delay) {
    if (queue_) {
      stand_in::World::Get().Post(*queue_, std::move(task), delay);
    } else {
      tasks_->Add(std::move(task));
    }
    return true;
  }
  template <typename T>
  void DeleteSoon(const Location& from, const T* object) {
    PostTask(from, BindOnce([](const T* doomed) { delete doomed; }, object));
  }

 private:
  class Tasks {
   public:
    void Add(OnceClosure task) {
      const std::lock_guard<std::mutex> held(lock_);
      tasks_.push_back(std::move(task));
      added_.notify_one();
    }
    OnceClosure Next() {
      std::unique_lock<std::mutex> held(lock_);
      added_.wait(held, [this] { return !tasks_.empty(); });
      OnceClosure next = std::move(tasks_.front());
      tasks_.pop_front();
      return next;
    }

   private:
    std::mutex lock_;
    std::condition_variable added_;
    std::list<OnceClosure> tasks_;
  };

  std::optional<stand_in::Queue> queue_;
  const std::shared_ptr<Tasks> tasks_ = std::make_shared<Tasks>();
};
using SequencedTaskRunner = SingleThreadTaskRunner;
inline scoped_refptr<SingleThreadTaskRunner> RunnerOf(stand_in::Queue queue) {
  return MakeRefCounted<SingleThreadTaskRunner>(queue);
}
enum class TaskShutdownBehavior { CONTINUE_ON_SHUTDOWN, SKIP_ON_SHUTDOWN, BLOCK_SHUTDOWN };
enum class SingleThreadTaskRunnerThreadMode { SHARED, DEDICATED };
enum class TaskPriority { BEST_EFFORT, USER_VISIBLE, USER_BLOCKING };
struct MayBlock {};
struct WithBaseSyncPrimitives {};
class TaskTraits {
 public:
  template <typename... Ts>
  constexpr TaskTraits(Ts...) {}  // NOLINT(runtime/explicit)
};
class ThreadPool {
 public:
  static bool PostTask(const Location& from, const TaskTraits&, OnceClosure task) {
    std::thread([held = std::make_shared<OnceClosure>(std::move(task))] {
      std::move(*held).Run();
    }).detach();
    return true;
  }
  static scoped_refptr<SequencedTaskRunner> CreateSequencedTaskRunner(const TaskTraits&) {
    return MakeRefCounted<SequencedTaskRunner>(std::nullopt);
  }
  static scoped_refptr<SingleThreadTaskRunner> CreateSingleThreadTaskRunner(
      const TaskTraits&,
      SingleThreadTaskRunnerThreadMode = SingleThreadTaskRunnerThreadMode::SHARED) {
    return MakeRefCounted<SingleThreadTaskRunner>(std::nullopt);
  }
};

// base/task/bind_post_task.h: runs `callback` on `runner`, and destroys it
// there as well when it is never run.
namespace internal {
template <typename Signature>
struct PostedBody;
template <typename... Args>
struct PostedBody<void(Args...)> final : OnceCallback<void(Args...)>::Body {
  PostedBody(scoped_refptr<SingleThreadTaskRunner> to, OnceCallback<void(Args...)> posted)
      : runner(std::move(to)), callback(std::move(posted)) {}
  ~PostedBody() override {
    if (callback) {
      runner->PostTask(Location(),
                       BindOnce([](OnceCallback<void(Args...)>) {}, std::move(callback)));
    }
  }
  void Run(Args... args) override {
    runner->PostTask(Location(),
                     BindOnce([](OnceCallback<void(Args...)> run,
                                 std::decay_t<Args>... values) { std::move(run).Run(values...); },
                              std::move(callback), std::decay_t<Args>(args)...));
  }
  scoped_refptr<SingleThreadTaskRunner> runner;
  OnceCallback<void(Args...)> callback;
};
}  // namespace internal
template <typename Signature>
OnceCallback<Signature> BindPostTask(scoped_refptr<SingleThreadTaskRunner> runner,
                                     OnceCallback<Signature> callback) {
  return OnceCallback<Signature>(
      std::make_unique<internal::PostedBody<Signature>>(std::move(runner), std::move(callback)));
}

// base/timer/timer.h
class OneShotTimer {
 public:
  ~OneShotTimer() { Stop(); }
  void Start(const Location&, TimeDelta delay, OnceClosure task) {
    Stop();
    running_ = std::make_shared<bool>(true);
    stand_in::World::Get().Post(stand_in::Queue::kUi,
                                BindOnce(
                                    [](std::shared_ptr<bool> running, OnceClosure run) {
                                      if (std::exchange(*running, false)) {
                                        std::move(run).Run();
                                      }
                                    },
                                    running_, std::move(task)),
                                delay);
  }
  void Stop() {
    if (running_) {
      *running_ = false;
    }
  }

 private:
  std::shared_ptr<bool> running_;
};

class RepeatingTimer {
 public:
  ~RepeatingTimer() { Stop(); }
  void Start(const Location&, TimeDelta interval, RepeatingClosure task) {
    Stop();
    running_ = std::make_shared<bool>(true);
    Tick(running_, interval, std::move(task));
  }
  void Stop() {
    if (running_) {
      *running_ = false;
    }
    running_.reset();
  }

 private:
  static void Tick(std::shared_ptr<bool> running, TimeDelta interval, RepeatingClosure task) {
    stand_in::World::Get().Post(
        stand_in::Queue::kUi,
        BindOnce(
            [](std::shared_ptr<bool> still, TimeDelta wait, RepeatingClosure run) {
              if (*still) {
                Tick(still, wait, run);
                run.Run();
              }
            },
            std::move(running), interval, std::move(task)),
        interval);
  }

  std::shared_ptr<bool> running_;
};

// base/synchronization/waitable_event.h
class WaitableEvent {
 public:
  enum class ResetPolicy { MANUAL, AUTOMATIC };
  enum class InitialState { SIGNALED, NOT_SIGNALED };
  WaitableEvent(ResetPolicy = ResetPolicy::MANUAL, InitialState = InitialState::NOT_SIGNALED) {}
  void Signal() {
    const std::lock_guard<std::mutex> held(lock_);
    signalled_ = true;
    changed_.notify_all();
  }
  bool TimedWait(TimeDelta wait) {
    std::unique_lock<std::mutex> held(lock_);
    return changed_.wait_for(held, std::chrono::microseconds(wait.InMicroseconds()),
                             [this] { return signalled_; });
  }

 private:
  std::mutex lock_;
  std::condition_variable changed_;
  bool signalled_ = false;
};

}  // namespace base

#endif  // REB_TOOLS_NATIVE_DEBUGGER_PAUSE_TASK_STUBS_H_
