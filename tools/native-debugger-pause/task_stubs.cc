// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "task_stubs.h"

#include <algorithm>

namespace stand_in {

std::chrono::microseconds Now() {
  return std::chrono::duration_cast<std::chrono::microseconds>(
             std::chrono::steady_clock::now().time_since_epoch()) +
         std::chrono::microseconds(World::Get().skipped_us.load());
}

World& World::Get() {
  static World* const world = new World();
  return *world;
}

void World::Post(const Queue queue, base::OnceClosure task, const base::TimeDelta delay) {
  const std::lock_guard<std::mutex> held(lock_);
  tasks_.push_back({queue, Now().count() + delay.InMicroseconds(), std::move(task)});
}

bool World::MayRun(const Queue queue) const {
  if (renderer_dead && queue != Queue::kUi && queue != Queue::kObserver) {
    return false;
  }
  switch (queue) {
    case Queue::kObserver:
      return !observer_held;
    case Queue::kPage:
      return page_paused == 0 && page_running == 0 && !renderer_blocked;
    case Queue::kInspector:
      return (page_running == 0 || page_paused != 0) && !renderer_blocked;
    default:
      return true;
  }
}

bool World::RunOne() {
  base::OnceClosure run;
  {
    const std::lock_guard<std::mutex> held(lock_);
    const std::int64_t now = Now().count();
    auto next = tasks_.end();
    for (auto task = tasks_.begin(); task != tasks_.end(); ++task) {
      if (task->due <= now && MayRun(task->queue) &&
          (next == tasks_.end() || task->due < next->due)) {
        next = task;
      }
    }
    if (next == tasks_.end()) {
      return false;
    }
    run = std::move(next->run);
    tasks_.erase(next);
  }
  std::move(run).Run();
  return true;
}

void World::RunReady() {
  while (RunOne()) {
  }
}

void World::RunUntil(const std::function<bool()>& done, const char* what) {
  const auto limit = std::chrono::steady_clock::now() + std::chrono::seconds(20);
  while (!done()) {
    if (RunOne()) {
      continue;
    }
    if (std::chrono::steady_clock::now() > limit) {
      Crash(std::string("never happened: ") + what);
    }
    std::this_thread::sleep_for(std::chrono::microseconds(200));
  }
}

std::size_t World::Waiting(const Queue queue) {
  const std::lock_guard<std::mutex> held(lock_);
  return static_cast<std::size_t>(std::ranges::count(tasks_, queue, &Task::queue));
}

void World::Advance(const int milliseconds) {
  skipped_us += static_cast<std::int64_t>(milliseconds) * 1000;
  RunReady();
}

}  // namespace stand_in

namespace base {

CommandLine* CommandLine::ForCurrentProcess() {
  static CommandLine* const line = new CommandLine();
  return line;
}

}  // namespace base
