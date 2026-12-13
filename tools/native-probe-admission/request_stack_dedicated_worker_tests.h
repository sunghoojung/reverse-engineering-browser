// Dedicated worker request stacks and the TestThread that interleaves a
// worker's walks with the transport's thread. Included by
// request_stack_tests.h after request_stack_async_tests.h.
#pragma once

// One other thread that runs each step to completion before Run returns, so a
// test can interleave a worker's walks with the transport's thread.
class TestThread {
 public:
  TestThread() : thread_([this] { Loop(); }) {}
  ~TestThread() {
    Run(nullptr);
    thread_.join();
  }
  void Run(std::function<void()> step) {
    std::unique_lock lock(mutex_);
    step_ = std::move(step);
    pending_ = true;
    wake_.notify_all();
    wake_.wait(lock, [this] { return !pending_; });
  }

 private:
  void Loop() {
    for (;;) {
      std::unique_lock lock(mutex_);
      wake_.wait(lock, [this] { return pending_; });
      std::function<void()> step = std::move(step_);
      const bool stop = !step;
      if (step) {
        lock.unlock();
        step();
        lock.lock();
      }
      pending_ = false;
      wake_.notify_all();
      if (stop) {
        return;
      }
    }
  }
  std::mutex mutex_;
  std::condition_variable wake_;
  std::function<void()> step_;
  bool pending_ = false;
  std::thread thread_;
};

reb::NativeStackScope WorkerScope(const reb::NativeStackThread thread, const std::uint64_t key) {
  reb::NativeStackScope scope;
  scope.thread = static_cast<std::uint8_t>(thread);
  scope.isolate_key = key;
  return scope;
}

// Dedicated workers: their own tables, made by the first active walk, scope
// and frame IDs; script IDs described again for their isolate; refusals
// routed from the transport's thread; mailbox overflow; detach.
[[gnu::noinline]] void NativeWorkerRequestStacks() {
  using reb::NativeAsyncTaskKind;
  NativeProbeQueue queue;
  Configure(queue, 70);
  scenario = {};
  scenario.depth = 4;
  scenario.scripts = 2;
  scenario.seed = 500;
  const auto worker = WorkerScope(reb::NativeStackThread::kDedicatedWorker, 0x7777);
  // The main thread describes scripts 10 and 11 for its own isolate.
  StackPayload(Start(queue, 7000).second);
  assert(IdentityPayload(Pop(queue)).script_id == 10);
  Drain(queue);
  TestThread thread;
  std::uint64_t worker_stack = 0;
  const int frames_made = fixture_frames_made;
  const int frames_freed = fixture_frames_freed;
  thread.Run([&] {
    // Attaching, under WorkerThread::lock_ in Blink, is two thread-local
    // stores: nothing is allocated, and a second attach keeps the first scope.
    const auto before = allocations.load();
    NativeRequestStackWalk::AttachThread(worker);
    NativeRequestStackWalk::AttachThread(WorkerScope(reb::NativeStackThread::kSharedWorker, 0x1));
    assert(allocations.load() == before && fixture_frames_made == frames_made &&
           NativeRequestStackWalk::CurrentScope() == worker);
    const reb::NativeFetchOwnerScope owner({reb::NativeLoaderKind::kDedicatedWorker, 0x7777});
    const auto [parent, stack] = Start(queue, 7001);
    assert(fixture_frames_made == frames_made + 1);
    assert(parent.header.frame_id == 0x7777 && stack.header.frame_id == 0x7777);
    const auto payload = StackPayload(stack);
    assert(payload.state == 1 && reb::NativeStackScopeOf(payload.reserved1) == worker &&
           (payload.flags & reb::kNativeRequestStackArtifactQueued) != 0);
    const auto scope = GeneratedScope();
    assert(scope.thread == 2 && scope.isolate_key == 0x7777);
    // Script IDs are the worker isolate's: described again, with its scope.
    for (std::uint32_t id = 10; id < 12; ++id) {
      const auto identity = IdentityPayload(Pop(queue));
      assert(identity.script_id == id && reb::NativeStackScopeOf(identity.reserved2) == worker);
    }
    assert(Drain(queue) == 0);
    worker_stack = stack.header.sequence_number;
  });
  thread.Run([&] {
    // A task the worker schedules names the worker, with no fetch owner.
    scenario.task_seed = 9300;
    assert(NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout) != 0);
    const auto task = Pop(queue);
    assert(task.header.frame_id == 0x7777 &&
           reb::NativeStackScopeOf(TaskPayload(task).reserved2) == worker);
    Drain(queue);
  });
  // The transport refuses the worker's artifact on this thread; the worker
  // forgets the digest at its next walk and sends the stack again.
  transport.NativeStackArtifactRefused(worker_stack);
  thread.Run([&] {
    const reb::NativeFetchOwnerScope owner({reb::NativeLoaderKind::kDedicatedWorker, 0x7777});
    const auto resent = StackPayload(Start(queue, 7002).second);
    assert((resent.flags & reb::kNativeRequestStackArtifactQueued) != 0);
    Drain(queue);
  });
  // The main thread's tables were not touched: its repeat sends nothing.
  assert((StackPayload(Start(queue, 7003).second).flags & reb::kNativeRequestStackArtifactQueued) ==
         0);
  Drain(queue);

  // More than 256 routed refusals before the worker walks again: the mailbox
  // keeps 256 and records the overflow, so the worker forgets every digest,
  // sends again and counts a request_stack_refusals_overflowed gap.
  std::uint64_t kept = 0;
  std::vector<std::uint64_t> refused;
  thread.Run([&] {
    const reb::NativeFetchOwnerScope owner({reb::NativeLoaderKind::kDedicatedWorker, 0x7777});
    scenario.seed = 600;
    kept = Start(queue, 7004).second.header.sequence_number;
    Drain(queue);
    for (std::uint32_t i = 0; i < reb::kNativeStackRefusalMailbox + 20; ++i) {
      scenario.seed = 700 + i;
      refused.push_back(Start(queue, 7005).second.header.sequence_number);
      Drain(queue);
    }
  });
  for (const auto sequence : refused) {
    transport.NativeStackArtifactRefused(sequence);
  }
  thread.Run([&] {
    const reb::NativeFetchOwnerScope owner({reb::NativeLoaderKind::kDedicatedWorker, 0x7777});
    // Any call that reads the tables drains them first.
    NativeRequestStackWalk::AttributeAsyncTask(1, 1);
    const auto overflow = Pop(queue);
    assert(GapReason(overflow) == "request_stack_refusals_overflowed" &&
           overflow.header.frame_id == 0x7777 && Drain(queue) == 0);
    scenario.seed = 600;
    assert((StackPayload(Start(queue, 7006).second).flags &
            reb::kNativeRequestStackArtifactQueued) != 0);
    Drain(queue);
  });
  static_cast<void>(kept);

  // Detach frees the tables and Blink's buffer; the thread then has no scope.
  thread.Run([&] {
    NativeRequestStackWalk::DetachThread();
    assert(fixture_frames_freed == frames_freed + 1 &&
           NativeRequestStackWalk::CurrentScope() == reb::NativeStackScope{});
    const auto none = StackPayload(Start(queue, 7007).second);
    assert(none.state == 3 && reb::NativeStackScopeOf(none.reserved1) == reb::NativeStackScope{});
    assert(NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout) == 0);
    Drain(queue);
  });
  // A refusal for a detached thread's artifact goes nowhere.
  transport.NativeStackArtifactRefused(worker_stack);
  scenario = {};
  transport.Disable();
  std::cout << "PASS worker request stacks: attach allocates nothing, tables made by the first "
               "active walk, scope, frame IDs, identities, routed refusals, counted mailbox "
               "overflow, unattached and detached threads\n";
}
