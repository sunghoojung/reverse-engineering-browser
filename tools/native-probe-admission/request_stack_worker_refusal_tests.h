// Many workers with their own tables, and refusal routing to the thread that
// queued an artifact, including against a full mailbox and racing drains.
// Included by request_stack_tests.h after request_stack_message_tests.h.
#pragma once

// A request start inside a worker: its stack record, with any gaps that came
// first counted in `gaps` by reason.
NativeProbeEvent StartCountingGaps(NativeProbeQueue& queue,
                                   const std::int32_t request,
                                   std::map<std::string, int>& gaps) {
  const auto initiated =
      sink.RecordRequestInitiated(request, "GET", "https", "api.example.test").initiated_sequence;
  assert(initiated != 0);
  NativeRequestStackWalk::Record(request, initiated);
  assert(Pop(queue).header.sequence_number == initiated);
  for (;;) {
    const auto event = Pop(queue);
    if (event.header.type == reb::NativeProbeType::kGap) {
      ++gaps[GapReason(event)];
      continue;
    }
    assert(event.header.parent_event_id == initiated);
    return event;
  }
}

// No worker table limit: many more workers than the 32 tables a renderer
// once allowed each walk their own stacks, with no gap, and each frees its
// tables when it detaches. The main thread needs none of theirs.
[[gnu::noinline]] void NativeStackManyWorkers() {
  using reb::NativeStackThread;
  NativeProbeQueue queue;
  Configure(queue, 74);
  scenario = {};
  scenario.depth = 2;
  scenario.scripts = 1;
  scenario.seed = 1100;
  constexpr std::uint32_t kWorkers = 96;
  const int made = fixture_frames_made;
  std::vector<std::unique_ptr<TestThread>> workers;
  for (std::uint32_t i = 0; i < kWorkers; ++i) {
    workers.push_back(std::make_unique<TestThread>());
    workers.back()->Run([&, i] {
      const auto scope = WorkerScope(NativeStackThread::kDedicatedWorker, 0xA000 + i);
      NativeRequestStackWalk::AttachThread(scope);
      const reb::NativeFetchOwnerScope owner({reb::NativeLoaderKind::kDedicatedWorker, 0xA000 + i});
      std::map<std::string, int> gaps;
      const auto payload =
          StackPayload(StartCountingGaps(queue, static_cast<std::int32_t>(7300 + i), gaps));
      assert(payload.state == 1 && reb::NativeStackScopeOf(payload.reserved1) == scope &&
             gaps.empty());
      Drain(queue);
      // What it schedules is remembered too.
      assert(NativeRequestStackWalk::RecordAsyncTask(reb::NativeAsyncTaskKind::kSetTimeout) != 0);
      Drain(queue);
    });
  }
  assert(fixture_frames_made == made + static_cast<int>(kWorkers));
  for (auto& worker : workers) {
    worker->Run([] { NativeRequestStackWalk::DetachThread(); });
  }
  scenario = {};
  transport.Disable();
  Drain(queue);
  std::cout << "PASS stack tables per worker: " << kWorkers
            << " workers in one renderer each walk and remember their own stacks, no gap\n";
}

// A refusal for an artifact whose owner slot 8,192 newer artifacts reused
// still reaches the thread that queued it: it goes to every attached table,
// and only the owner's entries name the creator.
[[gnu::noinline]] void NativeRefusalRouting() {
  using reb::NativeStackThread;
  NativeProbeQueue queue;
  Configure(queue, 76);
  scenario = {};
  scenario.depth = 2;
  scenario.scripts = 1;
  constexpr std::uint32_t kThreads = 9;
  constexpr std::uint32_t kPerThread = 1024;
  static_assert((kThreads - 1) * kPerThread >= reb::kNativeStackOwnerRing);
  std::vector<std::unique_ptr<TestThread>> workers;
  std::uint64_t last = 0;
  for (std::uint32_t t = 0; t < kThreads; ++t) {
    workers.push_back(std::make_unique<TestThread>());
    workers.back()->Run([&, t] {
      const std::uint64_t key = 0xD000 + t;
      NativeRequestStackWalk::AttachThread(WorkerScope(NativeStackThread::kDedicatedWorker, key));
      const reb::NativeFetchOwnerScope owner({reb::NativeLoaderKind::kDedicatedWorker, key});
      for (std::uint32_t i = 0; i < kPerThread; ++i) {
        scenario.seed = 30000 + 2000 * t + i;
        const auto stack = Start(queue, static_cast<std::int32_t>(8000 + i)).second;
        assert((StackPayload(stack).flags & reb::kNativeRequestStackArtifactQueued) != 0);
        if (t == 0 && i == kPerThread - 1) {
          last = stack.header.sequence_number;
        }
        Drain(queue);
      }
    });
  }
  // The first thread's newest artifact, still in its digest table: its owner
  // slot now names a later one.
  transport.NativeStackArtifactRefused(last);
  workers.front()->Run([&] {
    const reb::NativeFetchOwnerScope owner({reb::NativeLoaderKind::kDedicatedWorker, 0xD000});
    scenario.seed = 30000 + kPerThread - 1;
    const auto again = StackPayload(Start(queue, 8999).second);
    assert((again.flags & reb::kNativeRequestStackArtifactQueued) != 0);
    Drain(queue);
  });
  // The other tables ignored it: their newest stacks are still known.
  workers[1]->Run([&] {
    const reb::NativeFetchOwnerScope owner({reb::NativeLoaderKind::kDedicatedWorker, 0xD001});
    scenario.seed = 32000 + kPerThread - 1;
    assert((StackPayload(Start(queue, 8998).second).flags &
            reb::kNativeRequestStackArtifactQueued) == 0);
    Drain(queue);
  });
  for (auto& worker : workers) {
    worker->Run([] { NativeRequestStackWalk::DetachThread(); });
  }
  scenario = {};
  transport.Disable();
  Drain(queue);
  std::cout << "PASS refusal routing: a refusal whose owner slot was reused reaches its owner "
               "through every table's entries; the others ignore it\n";
}

// Refusals against a full mailbox and refusals racing drains, on a separate
// transport thread. Filler refusals repeat a creator the worker already
// owns, so the owner ring routes them to the worker alone; only the first
// one applied forgets the filler's digest. Each phase ends by walking every refused
// stack again: a refusal applied, or covered by an overflow, sends it again;
// one lost leaves its digest known and the walk sends nothing.
[[gnu::noinline]] void NativeRefusalConcurrency() {
  using reb::NativeStackThread;
  NativeProbeQueue queue;
  Configure(queue, 77);
  scenario = {};
  scenario.depth = 2;
  scenario.scripts = 1;
  // Few enough stacks that the 256-digest table never evicts one, so only a
  // refusal can make a walk send its stack again.
  constexpr std::uint32_t kReal = 48;
  constexpr std::uint32_t kBursts = 6;
  constexpr std::uint32_t kPerBurst = kReal / kBursts;
  constexpr std::uint32_t kFiller = reb::kNativeStackRefusalMailbox + 4;
  TestThread worker;
  const reb::NativeStackScope scope = WorkerScope(NativeStackThread::kDedicatedWorker, 0xE000);
  std::vector<std::uint64_t> real(kReal);
  std::uint64_t filler = 0;
  const auto queue_stacks = [&](const std::uint32_t seed) {
    const reb::NativeFetchOwnerScope owner({reb::NativeLoaderKind::kDedicatedWorker, 0xE000});
    for (std::uint32_t i = 0; i < kReal; ++i) {
      scenario.seed = seed + i;
      const auto stack = Start(queue, static_cast<std::int32_t>(9000 + i)).second;
      assert((StackPayload(stack).flags & reb::kNativeRequestStackArtifactQueued) != 0);
      real[i] = stack.header.sequence_number;
      Drain(queue);
    }
  };
  worker.Run([&] {
    NativeRequestStackWalk::AttachThread(scope);
    const reb::NativeFetchOwnerScope owner({reb::NativeLoaderKind::kDedicatedWorker, 0xE000});
    scenario.seed = 49000;
    filler = Start(queue, 8990).second.header.sequence_number;
    Drain(queue);
    queue_stacks(50000);
  });

  // Phase 1: each burst, sent while the worker waits, is more than the
  // mailbox holds, and its real refusals come last. Storing them would need a
  // free slot; the mailbox records an overflow instead, which the worker
  // counts and turns into forgetting every digest.
  for (std::uint32_t burst = 0; burst < kBursts; ++burst) {
    std::thread transport_thread([&] {
      for (std::uint32_t i = 0; i < kFiller; ++i) {
        transport.NativeStackArtifactRefused(filler);
      }
      for (std::uint32_t i = 0; i < kPerBurst; ++i) {
        transport.NativeStackArtifactRefused(real[burst * kPerBurst + i]);
      }
    });
    transport_thread.join();
    worker.Run([&] {
      NativeRequestStackWalk::AttributeAsyncTask(1, 1);
      assert(GapReason(Pop(queue)) == "request_stack_refusals_overflowed" && Drain(queue) == 0);
    });
  }
  worker.Run([&] {
    const reb::NativeFetchOwnerScope owner({reb::NativeLoaderKind::kDedicatedWorker, 0xE000});
    for (std::uint32_t i = 0; i < kReal; ++i) {
      scenario.seed = 50000 + i;
      const auto again = Start(queue, static_cast<std::int32_t>(9100 + i)).second;
      assert((StackPayload(again).flags & reb::kNativeRequestStackArtifactQueued) != 0);
      real[i] = again.header.sequence_number;
      Drain(queue);
    }
  });

  // Phase 2: the transport thread refuses while the worker drains as fast as
  // it can, so slots are freed and refilled concurrently. The entries are
  // plain memory: a slot reused before it was copied is a data race that
  // REB_PROBE_TEST_SANITIZERS=thread reports, and a lost refusal leaves its
  // stack unsent below.
  std::atomic<bool> refused_all{false};
  std::map<std::string, int> gaps;
  std::thread transport_thread([&] {
    for (std::uint32_t round = 0; round < 40; ++round) {
      for (std::uint32_t i = 0; i < 64; ++i) {
        transport.NativeStackArtifactRefused(filler);
      }
      for (std::uint32_t i = round; i < kReal; i += 40) {
        transport.NativeStackArtifactRefused(real[i]);
      }
    }
    refused_all.store(true, std::memory_order_release);
  });
  worker.Run([&] {
    while (!refused_all.load(std::memory_order_acquire)) {
      NativeRequestStackWalk::AttributeAsyncTask(1, 1);
    }
    NativeRequestStackWalk::AttributeAsyncTask(1, 1);
    NativeProbeEvent event;
    while (queue.TryPop(event)) {
      ++gaps[GapReason(event)];
    }
  });
  transport_thread.join();
  worker.Run([&] {
    NativeRequestStackWalk::AttributeAsyncTask(1, 1);
    NativeProbeEvent event;
    while (queue.TryPop(event)) {
      ++gaps[GapReason(event)];
    }
    const reb::NativeFetchOwnerScope owner({reb::NativeLoaderKind::kDedicatedWorker, 0xE000});
    for (std::uint32_t i = 0; i < kReal; ++i) {
      scenario.seed = 50000 + i;
      assert((StackPayload(Start(queue, static_cast<std::int32_t>(9200 + i)).second).flags &
              reb::kNativeRequestStackArtifactQueued) != 0);
      Drain(queue);
    }
    NativeRequestStackWalk::DetachThread();
  });
  for (const auto& [reason, count] : gaps) {
    assert(reason == "request_stack_refusals_overflowed" && count >= 1);
  }
  scenario = {};
  transport.Disable();
  Drain(queue);
  std::cout << "PASS refusal concurrency: " << kBursts
            << " over-full bursts each counted as an overflow and every refused stack sent "
               "again; refusals racing drains lost none ("
            << (gaps.empty() ? 0 : gaps.begin()->second) << " counted overflows)\n";
}
