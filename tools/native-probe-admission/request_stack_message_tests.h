// Stacks carried to the task that runs later: message origins and promise
// registrations. Included by request_stack_tests.h after
// request_stack_dedicated_worker_tests.h.
#pragma once

// Receives `origin` as `kind`, then starts a request inside its handler and
// returns that request's stack record. A rejected origin's gap comes first.
NativeRequestStackPayload HandlerStack(NativeProbeQueue& queue,
                                       const reb::NativeAsyncTaskKind kind,
                                       const std::span<const std::uint8_t> origin,
                                       const std::int32_t request,
                                       const bool rejected = false) {
  const auto handle = NativeRequestStackWalk::ReceiveMessageOrigin(kind, origin);
  if (rejected) {
    assert(GapReason(Pop(queue)) == "message_task_origin_rejected");
  }
  const auto saved = NativeRequestStackWalk::EnterAsyncTask(handle);
  const auto stack = StackPayload(Start(queue, request).second);
  NativeRequestStackWalk::ExitAsyncTask(saved);
  return stack;
}

// MessagePort, BroadcastChannel and worker messages carry the posting stack
// and the sender's chain to the thread that runs the handler, which stores
// copies; the origin names no process, thread or table.
[[gnu::noinline]] void NativeMessageOrigins() {
  using reb::NativeAsyncTaskKind;
  NativeProbeQueue queue;
  Configure(queue, 71);
  scenario = {};
  scenario.depth = 3;
  scenario.scripts = 1;
  scenario.seed = 800;
  std::array<std::uint8_t, reb::kNativeTaskOriginMaxBytes> origin{};
  // A timer posts to a port.
  scenario.task_seed = 9400;
  const auto timer = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout);
  Drain(queue);
  auto saved = NativeRequestStackWalk::EnterAsyncTask(timer);
  scenario.task_seed = 9410;
  const auto size =
      NativeRequestStackWalk::PostMessageOrigin(NativeAsyncTaskKind::kMessagePort, true, origin);
  NativeRequestStackWalk::ExitAsyncTask(saved);
  assert(size == reb::kNativeTaskOriginHeaderSize + 2 * reb::kNativeTaskSegmentSize);
  const auto posted = TaskPayload(Pop(queue));
  assert(posted.kind == 10 && posted.protocol_version == reb::kNativeAsyncTaskStackScopeVersion);
  Drain(queue);
  const std::vector<std::uint8_t> bytes(origin.begin(), origin.begin() + size);
  reb::NativeTaskOriginHeader header;
  std::array<reb::NativeTaskSegment, reb::kNativeTaskSegmentLimit> carried{};
  assert(reb::DecodeNativeTaskOrigin(bytes, header, carried) && header.count == 2 &&
         carried[0].kind == 10 && carried[1].kind == 1 && header.flags == 0);
  // Exactly what crosses: version, count and flags, then per segment its
  // kind, state, flags, registration, frame count and digest. Every other
  // byte is zero; no process ID, table or serial.
  const auto zero = [](const auto& range) {
    return std::all_of(range.begin(), range.end(), [](const std::uint8_t b) { return b == 0; });
  };
  assert(header.version == 2 && zero(header.reserved) && carried[0].digest == posted.digest &&
         carried[0].recorded == posted.recorded);
  for (std::size_t i = 0; i < header.count; ++i) {
    assert(zero(carried[i].reserved1));
  }

  // Received on the posting thread: the posting segment linked in place.
  auto stack = HandlerStack(queue, NativeAsyncTaskKind::kMessagePort, bytes, 7100);
  auto chain = GeneratedChain();
  assert(stack.task_segments == 2 && chain[0] == carried[0] && chain[1] == carried[1]);
  Drain(queue);

  // A scheduler that re-posts itself through a MessageChannel, as React's
  // does: each receipt on the posting thread links in place, so 300 ticks
  // write 300 ring entries, not up to 33 each, and a timer scheduled before
  // the loop is still remembered.
  scenario.task_seed = 9440;
  const auto before_loop =
      NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout);
  Drain(queue);
  scenario.task_seed = 9450;
  std::uint64_t tick = 0;
  for (int i = 0; i < 300; ++i) {
    const auto outer = NativeRequestStackWalk::EnterAsyncTask(tick);
    const auto n =
        NativeRequestStackWalk::PostMessageOrigin(NativeAsyncTaskKind::kMessagePort, true, origin);
    NativeRequestStackWalk::ExitAsyncTask(outer);
    Drain(queue);
    tick = NativeRequestStackWalk::ReceiveMessageOrigin(NativeAsyncTaskKind::kMessagePort,
                                                        std::span(origin.data(), n));
    assert(tick != 0 && (tick >> 63U) == 0);
  }
  saved = NativeRequestStackWalk::EnterAsyncTask(tick);
  stack = StackPayload(Start(queue, 7120).second);
  chain = GeneratedChain();
  assert(stack.task_segments == 32 &&
         (stack.flags & reb::kNativeRequestStackTaskChainTruncated) != 0 &&
         std::all_of(chain.begin(), chain.end(),
                     [](const reb::NativeTaskSegment& segment) { return segment.kind == 10; }));
  NativeRequestStackWalk::ExitAsyncTask(saved);
  Drain(queue);
  saved = NativeRequestStackWalk::EnterAsyncTask(before_loop);
  stack = StackPayload(Start(queue, 7121).second);
  assert(stack.task_segments == 1 && (stack.flags & reb::kNativeRequestStackTaskChainCut) == 0 &&
         GeneratedChain()[0].kind == 1);
  NativeRequestStackWalk::ExitAsyncTask(saved);
  Drain(queue);

  // An origin that does not validate is rejected and counted: the handler's
  // chain ends at an origin_rejected segment of the receiving kind. Forged:
  // the version 1 header that named this process, table and posting serial,
  // which no longer links to anything; a header byte where a table would go;
  // a damaged segment; the oversize marker the Mojo traits leave in place of
  // an origin longer than 1,544 bytes; and anything longer still.
  std::vector<std::uint8_t> same_table(24 + bytes.size() - reb::kNativeTaskOriginHeaderSize, 0);
  same_table[0] = 1;
  same_table[2] = 2;
  const auto pid = static_cast<std::uint32_t>(base::GetCurrentProcId());
  std::memcpy(same_table.data() + 4, &pid, sizeof(pid));
  const std::uint64_t table = 1;
  std::memcpy(same_table.data() + 8, &table, sizeof(table));
  std::memcpy(same_table.data() + 16, &timer, sizeof(timer));
  std::copy(bytes.begin() + reb::kNativeTaskOriginHeaderSize, bytes.end(), same_table.begin() + 24);
  auto named = bytes;
  named[4] = 1;
  auto damaged = bytes;
  damaged[reb::kNativeTaskOriginHeaderSize + 8] = 1;
  std::vector<std::uint8_t> oversize{reb::kNativeTaskOriginOversize};
  std::vector<std::uint8_t> too_long(reb::kNativeTaskOriginMaxBytes + 1, 0);
  std::copy(bytes.begin(), bytes.end(), too_long.begin());
  std::int32_t request = 7110;
  for (const auto* forged : {&same_table, &named, &damaged, &oversize, &too_long}) {
    stack = HandlerStack(queue, NativeAsyncTaskKind::kMessagePort, *forged, request++, true);
    chain = GeneratedChain();
    assert(stack.task_segments == 1 &&
           (stack.flags & (reb::kNativeRequestStackTaskChainCut |
                           reb::kNativeRequestStackTaskChainTruncated)) == 0 &&
           chain[0].kind == 10 &&
           chain[0].state ==
               static_cast<std::uint8_t>(reb::NativeTaskSegmentState::kOriginRejected));
    Drain(queue);
  }
  // A valid origin posted through another kind is rejected the same way.
  stack = HandlerStack(queue, NativeAsyncTaskKind::kBroadcastChannel, bytes, request++, true);
  assert(stack.task_segments == 1 && GeneratedChain()[0].kind == 11 &&
         GeneratedChain()[0].state ==
             static_cast<std::uint8_t>(reb::NativeTaskSegmentState::kOriginRejected));
  Drain(queue);
  // No origin: the sender carried nothing, so the caller is unknown and the
  // chain is cut there, with no gap.
  stack = HandlerStack(queue, NativeAsyncTaskKind::kMessagePort, {}, request++);
  assert(stack.task_segments == 0 && (stack.flags & reb::kNativeRequestStackTaskChainCut) != 0);
  Drain(queue);

  TestThread thread;
  const auto worker = WorkerScope(reb::NativeStackThread::kDedicatedWorker, 0x8888);
  thread.Run([&] {
    NativeRequestStackWalk::AttachThread(worker);
    // Received on a worker: copies of the carried segments, same digests.
    const auto copied = HandlerStack(queue, NativeAsyncTaskKind::kMessagePort, bytes, 7102);
    const auto copy = GeneratedChain();
    assert(copied.task_segments == 2 && copy[0] == carried[0] && copy[1] == carried[1] &&
           GeneratedScope().thread == 2);
    Drain(queue);
  });

  // A schedule or post with no script running needs no tables: on a named
  // worker that has not walked, as during worker start under
  // WorkerThread::lock_, it returns a no_script handle or a one-segment
  // origin and makes none. A message receipt does make them.
  {
    TestThread fresh;
    const int made = fixture_frames_made;
    fresh.Run([&] {
      NativeRequestStackWalk::AttachThread(
          WorkerScope(reb::NativeStackThread::kDedicatedWorker, 0x888A));
      const auto quiet_task =
          NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout, false);
      assert(quiet_task == ((1ULL << 63U) | 1U));
      std::array<std::uint8_t, reb::kNativeTaskOriginMaxBytes> out{};
      const auto n = NativeRequestStackWalk::PostMessageOrigin(NativeAsyncTaskKind::kWorkerMessage,
                                                               false, out);
      assert(n == reb::kNativeTaskOriginHeaderSize + reb::kNativeTaskSegmentSize &&
             fixture_frames_made == made && Drain(queue) == 0);
      const std::vector<std::uint8_t> sent(out.begin(),
                                           out.begin() + static_cast<std::ptrdiff_t>(n));
      assert(reb::DecodeNativeTaskOrigin(sent, header, carried) && header.count == 1 &&
             carried[0].kind == 12 &&
             carried[0].state == static_cast<std::uint8_t>(reb::NativeTaskSegmentState::kNoScript));
      assert(NativeRequestStackWalk::ReceiveMessageOrigin(NativeAsyncTaskKind::kMessagePort, {}) !=
                 0 &&
             fixture_frames_made == made + 1);
      NativeRequestStackWalk::DetachThread();
    });
  }

  // A handler whose origin was rejected posts again: its rejected end travels
  // on as the last segment, and the next receiver counts no second gap.
  saved = NativeRequestStackWalk::EnterAsyncTask(
      NativeRequestStackWalk::ReceiveMessageOrigin(NativeAsyncTaskKind::kMessagePort, damaged));
  assert(GapReason(Pop(queue)) == "message_task_origin_rejected");
  scenario.task_seed = 9460;
  const auto onward_size =
      NativeRequestStackWalk::PostMessageOrigin(NativeAsyncTaskKind::kWorkerMessage, true, origin);
  NativeRequestStackWalk::ExitAsyncTask(saved);
  Drain(queue);
  const std::vector<std::uint8_t> onward(origin.begin(), origin.begin() + onward_size);
  assert(reb::DecodeNativeTaskOrigin(onward, header, carried) && header.count == 2 &&
         header.flags == 0 &&
         carried[1].state ==
             static_cast<std::uint8_t>(reb::NativeTaskSegmentState::kOriginRejected));
  thread.Run([&] {
    const auto handled = HandlerStack(queue, NativeAsyncTaskKind::kWorkerMessage, onward, 7130);
    const auto copy = GeneratedChain();
    assert(handled.task_segments == 2 && copy[0].kind == 12 && copy[1].kind == 10 &&
           copy[1].state ==
               static_cast<std::uint8_t>(reb::NativeTaskSegmentState::kOriginRejected) &&
           (handled.flags & reb::kNativeRequestStackTaskChainCut) == 0);
    Drain(queue);
  });

  // A worker posts to the page and shuts down before the page dispatches the
  // message: the origin already holds the segments, so the page's handler
  // still shows the worker's posting stack.
  std::vector<std::uint8_t> from_worker;
  reb::NativeAsyncTaskStackPayload worker_post;
  {
    TestThread short_lived;
    short_lived.Run([&] {
      NativeRequestStackWalk::AttachThread(
          WorkerScope(reb::NativeStackThread::kDedicatedWorker, 0x8889));
      scenario.task_seed = 9420;
      std::array<std::uint8_t, reb::kNativeTaskOriginMaxBytes> out{};
      const auto n =
          NativeRequestStackWalk::PostMessageOrigin(NativeAsyncTaskKind::kWorkerMessage, true, out);
      assert(n == reb::kNativeTaskOriginHeaderSize + reb::kNativeTaskSegmentSize);
      worker_post = TaskPayload(Pop(queue));
      assert(worker_post.kind == 12 &&
             reb::NativeStackScopeOf(worker_post.reserved2).isolate_key == 0x8889);
      Drain(queue);
      from_worker.assign(out.begin(), out.begin() + static_cast<std::ptrdiff_t>(n));
      NativeRequestStackWalk::DetachThread();
    });
  }
  stack = HandlerStack(queue, NativeAsyncTaskKind::kWorkerMessage, from_worker, 7103);
  chain = GeneratedChain();
  assert(stack.task_segments == 1 && chain[0].kind == 12 && chain[0].state == 1 &&
         chain[0].digest == worker_post.digest && chain[0].recorded == worker_post.recorded);
  Drain(queue);

  // Posted with no script running: one no_script segment.
  const auto quiet =
      NativeRequestStackWalk::PostMessageOrigin(NativeAsyncTaskKind::kWorkerMessage, false, origin);
  assert(quiet == reb::kNativeTaskOriginHeaderSize + reb::kNativeTaskSegmentSize &&
         Drain(queue) == 0);
  const std::vector<std::uint8_t> quiet_bytes(origin.begin(), origin.begin() + quiet);
  thread.Run([&] {
    const auto ended = HandlerStack(queue, NativeAsyncTaskKind::kWorkerMessage, quiet_bytes, 7104);
    const auto copy = GeneratedChain();
    assert(ended.task_segments == 1 && (ended.flags & reb::kNativeRequestStackTaskChainCut) == 0 &&
           copy[0].kind == 12 &&
           copy[0].state == static_cast<std::uint8_t>(reb::NativeTaskSegmentState::kNoScript));
    Drain(queue);
  });

  // A post inside a handler whose own caller is unknown carries that cut.
  saved = NativeRequestStackWalk::EnterAsyncTask(
      NativeRequestStackWalk::ReceiveMessageOrigin(NativeAsyncTaskKind::kMessagePort, {}));
  scenario.task_seed = 9430;
  const auto cut_size =
      NativeRequestStackWalk::PostMessageOrigin(NativeAsyncTaskKind::kMessagePort, true, origin);
  NativeRequestStackWalk::ExitAsyncTask(saved);
  Drain(queue);
  const std::vector<std::uint8_t> cut_bytes(origin.begin(), origin.begin() + cut_size);
  assert(reb::DecodeNativeTaskOrigin(cut_bytes, header, carried) && header.count == 1 &&
         header.flags == reb::kNativeTaskOriginCut);
  thread.Run([&] {
    const auto received = HandlerStack(queue, NativeAsyncTaskKind::kMessagePort, cut_bytes, 7105);
    assert(received.task_segments == 1 &&
           (received.flags & reb::kNativeRequestStackTaskChainCut) != 0 &&
           (received.flags & reb::kNativeRequestStackTaskChainTruncated) == 0);
    Drain(queue);
  });

  // 40 nested timers, then a post: 32 carried segments, marked truncated
  // rather than cut, and the receiver says the same.
  std::uint64_t nested = 0;
  for (std::uint32_t i = 0; i < 40; ++i) {
    const auto outer = NativeRequestStackWalk::EnterAsyncTask(nested);
    scenario.task_seed = 9500 + i;
    nested = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout);
    NativeRequestStackWalk::ExitAsyncTask(outer);
    Drain(queue);
  }
  saved = NativeRequestStackWalk::EnterAsyncTask(nested);
  const auto long_size = NativeRequestStackWalk::PostMessageOrigin(
      NativeAsyncTaskKind::kBroadcastChannel, true, origin);
  NativeRequestStackWalk::ExitAsyncTask(saved);
  Drain(queue);
  assert(long_size == reb::kNativeTaskOriginMaxBytes);
  const std::vector<std::uint8_t> long_bytes(origin.begin(), origin.begin() + long_size);
  assert(reb::DecodeNativeTaskOrigin(long_bytes, header, carried) &&
         header.flags == reb::kNativeTaskOriginTruncated);
  thread.Run([&] {
    const auto bounded =
        HandlerStack(queue, NativeAsyncTaskKind::kBroadcastChannel, long_bytes, 7106);
    assert(bounded.task_segments == 32 &&
           (bounded.flags & reb::kNativeRequestStackTaskChainTruncated) != 0 &&
           (bounded.flags & reb::kNativeRequestStackTaskChainCut) == 0 &&
           GeneratedChain()[0].kind == 11);
    Drain(queue);
    NativeRequestStackWalk::DetachThread();
  });

  // Network off: nothing is walked, carried or counted.
  Configure(queue, 72, kForever, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kRuntime));
  assert(
      NativeRequestStackWalk::PostMessageOrigin(NativeAsyncTaskKind::kMessagePort, true, origin) ==
          0 &&
      NativeRequestStackWalk::ReceiveMessageOrigin(NativeAsyncTaskKind::kMessagePort, bytes) == 0 &&
      NativeRequestStackWalk::ReceiveMessageOrigin(NativeAsyncTaskKind::kMessagePort, damaged) ==
          0 &&
      Drain(queue) == 0);
  scenario = {};
  transport.Disable();
  std::cout << "PASS message origins: nothing beyond the segments crosses, a same-thread "
               "receipt linked in place so a MessageChannel loop keeps an older timer, copies on "
               "other threads, no tables made by a schedule or post with no script, a rejected end "
               "carried onward, forged, damaged, oversize and "
               "wrong-kind origins rejected and counted, "
               "missing origin cut, a worker that posts and detaches first, no-script post, cut "
               "and truncated ends carried apart, network off\n";
}

// --reb-promise-stacks: a registration's stack, sent once per digest, names
// the microtask that runs its reaction.
[[gnu::noinline]] void NativePromiseRegistrations() {
  using reb::NativeAsyncTaskKind;
  using reb::NativePromiseRegistration;
  NativeProbeQueue queue;
  Configure(queue, 73);
  scenario = {};
  scenario.depth = 3;
  scenario.scripts = 1;
  scenario.seed = 900;
  // Flag off: nothing walks, nothing is remembered.
  {
    const auto walks = scenario.walks;
    NativeRequestStackWalk::RecordPromiseRegistration(5, NativePromiseRegistration::kThen);
    assert(!NativeRequestStackWalk::PromiseRegistrationActive() && scenario.walks == walks &&
           Drain(queue) == 0);
    // A reaction started with the flag off is not remembered.
    NativeRequestStackWalk::PromiseReactionStarted(5);
    NativeRequestStackWalk::PromiseReactionFinished(5);
  }
  NativeRequestStackWalk::EnablePromiseRegistrations();
  // The main thread's tables were made before the flag: they keep no ring.
  assert(!NativeRequestStackWalk::PromiseRegistrationActive());
  TestThread thread;
  thread.Run([&] {
    NativeRequestStackWalk::AttachThread(
        WorkerScope(reb::NativeStackThread::kServiceWorker, 0x9999));
    assert(NativeRequestStackWalk::PromiseRegistrationActive());
    // A timer whose callback registers a .then.
    scenario.task_seed = 9600;
    const auto timer = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout);
    Drain(queue);
    NativeRequestStackWalk::AttributeAsyncTask(31, timer);
    scenario.task_seed = 9610;
    NativeRequestStackWalk::RecordPromiseRegistration(41, NativePromiseRegistration::kThen);
    const auto record = TaskPayload(Pop(queue));
    assert(record.kind == 9 && record.registration == 1 && record.recorded == 3 &&
           reb::NativeStackScopeOf(record.reserved2).thread == 4);
    Drain(queue);
    // The reaction runs as a microtask attributed to the timer's task.
    scenario.microtask = true;
    scenario.attribution = 31;
    NativeRequestStackWalk::PromiseReactionStarted(41);
    StackPayload(Start(queue, 7200).second);
    auto chain = GeneratedChain();
    assert(chain.size() == 2 && chain[0].kind == 9 && chain[0].state == 1 &&
           chain[0].registration == 1 && chain[0].recorded == 3 &&
           chain[0].digest == record.digest && chain[1].kind == 1);
    Drain(queue);
    // A timer scheduled inside the reaction keeps the registration hop.
    scenario.task_seed = 9620;
    const auto inner = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout);
    Drain(queue);
    NativeRequestStackWalk::PromiseReactionFinished(41);
    scenario.microtask = false;
    scenario.attribution = 0;
    const auto outer = NativeRequestStackWalk::EnterAsyncTask(inner);
    StackPayload(Start(queue, 7201).second);
    chain = GeneratedChain();
    assert(chain.size() == 3 && chain[0].kind == 1 && chain[1].kind == 9 &&
           chain[1].registration == 1 && chain[2].kind == 1);
    Drain(queue);
    NativeRequestStackWalk::ExitAsyncTask(outer);
    // The same registration site again: no record, the same digest.
    scenario.task_seed = 9610;
    NativeRequestStackWalk::RecordPromiseRegistration(42, NativePromiseRegistration::kAwait);
    assert(Drain(queue) == 0);
    // A deep registering stack keeps its innermost 32 frames.
    scenario.task_depth = 100;
    scenario.task_seed = 9630;
    NativeRequestStackWalk::RecordPromiseRegistration(43, NativePromiseRegistration::kCatch);
    const auto deep = TaskPayload(Pop(queue));
    assert(deep.recorded == 32 && (deep.flags & reb::kNativeTaskSegmentBounded) != 0);
    Drain(queue);
    scenario.task_depth = 3;
    // A reaction V8 tagged with no remembered registration reads
    // not_recorded, marked as recorded with promise stacks on.
    scenario.microtask = true;
    scenario.attribution = 31;
    NativeRequestStackWalk::PromiseReactionStarted(77);
    StackPayload(Start(queue, 7202).second);
    assert(GeneratedChain()[0].state ==
               static_cast<std::uint8_t>(reb::NativeTaskSegmentState::kNotRecorded) &&
           GeneratedChain()[0].flags == reb::kNativeTaskSegmentRegistrationsOn);
    Drain(queue);
    NativeRequestStackWalk::PromiseReactionFinished(77);
    scenario.microtask = false;
    scenario.attribution = 0;
    // No per-configuration budget: thousands of distinct registration stacks
    // are each sent, and the newest reads captured.
    constexpr std::uint32_t kRegistrations = 3000;
    const auto before_registrations = reb::mojom::NativeProbeHost::artifacts.load();
    for (std::uint32_t i = 0; i < kRegistrations; ++i) {
      scenario.task_seed = 20000 + i;
      NativeRequestStackWalk::RecordPromiseRegistration(1000 + i, NativePromiseRegistration::kThen);
      Drain(queue);
    }
    assert(reb::mojom::NativeProbeHost::artifacts == before_registrations + kRegistrations);
    scenario.microtask = true;
    scenario.attribution = 31;
    NativeRequestStackWalk::PromiseReactionStarted(1000 + kRegistrations - 1);
    StackPayload(Start(queue, 7203).second);
    assert(GeneratedChain()[0].state ==
           static_cast<std::uint8_t>(reb::NativeTaskSegmentState::kCaptured));
    Drain(queue);
    NativeRequestStackWalk::PromiseReactionFinished(1000 + kRegistrations - 1);
    scenario.microtask = false;
    scenario.attribution = 0;
    NativeRequestStackWalk::DetachThread();
  });
  // Capture off: registrations are inactive, and an attached worker that
  // only schedules tasks and registers reactions never makes its tables.
  transport.Disable();
  thread.Run([&] {
    const auto before = allocations.load();
    const int made = fixture_frames_made;
    NativeRequestStackWalk::AttachThread(
        WorkerScope(reb::NativeStackThread::kSharedWorker, 0x9998));
    assert(!NativeRequestStackWalk::PromiseRegistrationActive());
    NativeRequestStackWalk::RecordPromiseRegistration(5, NativePromiseRegistration::kThen);
    assert(NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout) == 0 &&
           allocations.load() == before && fixture_frames_made == made);
    NativeRequestStackWalk::DetachThread();
  });
  scenario = {};
  std::cout << "PASS promise registrations: flag off, per-thread ring, registration stack in the "
               "microtask segment, hop for tasks scheduled in a reaction, dedupe, 32-frame "
               "bound, unknown reaction, 3,000 registrations with no budget, capture off\n";
}
