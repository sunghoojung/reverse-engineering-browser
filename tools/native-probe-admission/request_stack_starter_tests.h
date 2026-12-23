// Requests that start while no script runs: the script that asked for one
// earlier, or what else asked for it, and "not known" when neither is.
// Included by request_stack_tests.h after request_stack_async_tests.h.
#pragma once

[[gnu::noinline]] void NativeRequestStarters() {
  using reb::NativeAsyncTaskKind;
  using reb::NativeRequestStarter;
  NativeProbeQueue queue;
  const auto starter = [](const NativeRequestStackPayload& stack) {
    assert(stack.state == static_cast<std::uint8_t>(reb::NativeRequestStackState::kNoScript));
    return static_cast<NativeRequestStarter>(stack.reserved1[reb::kNativeRequestStarterOffset]);
  };
  const auto no_script = reb::NativeRequestStackWalkResult::kNoScript;
  const auto walked = reb::NativeRequestStackWalkResult::kWalked;
  // Capture off: nothing is walked, and the start says so by saying nothing.
  assert(NativeRequestStackWalk::RequestPutOff() == 0);
  Configure(queue, 90);

  // `new Image().src = ...`: the image's own task starts the load, and the
  // stack that set the address scheduled that task.
  scenario = {};
  scenario.task_depth = 4;
  scenario.task_seed = 600;
  const auto image = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kEvent);
  assert(Pop(queue).header.type == reb::NativeProbeType::kAsyncTaskStack);
  Drain(queue);
  scenario.result = no_script;
  auto saved = NativeRequestStackWalk::EnterAsyncTask(image);
  const auto artifacts = reb::mojom::NativeProbeHost::artifacts.load();
  auto stack = StackPayload(Start(queue, 9001).second);
  assert(stack.state == 1 && stack.recorded == 0 && stack.total_depth == 0 &&
         stack.task_segments == 1 && stack.async_segments == 1 &&
         stack.flags ==
             (reb::kNativeRequestStackAskedEarlier | reb::kNativeRequestStackArtifactQueued) &&
         stack.innermost.script_id == 20 && stack.innermost.position == 600 &&
         reb::mojom::NativeProbeHost::artifacts == artifacts + 1);
  const auto chain = GeneratedChain();
  assert(chain.size() == 1 && chain[0].kind == Kind(NativeAsyncTaskKind::kEvent) &&
         chain[0].recorded == 4 &&
         chain[0].state == static_cast<std::uint8_t>(reb::NativeTaskSegmentState::kCaptured));
  // The same place again names the artifact it already sent.
  const auto repeat = StackPayload(Start(queue, 9002).second);
  assert(repeat.digest == stack.digest && repeat.flags == reb::kNativeRequestStackAskedEarlier &&
         reb::mojom::NativeProbeHost::artifacts == artifacts + 1);
  // The loader queues a third one from that task: the task's caller asked.
  assert(NativeRequestStackWalk::RequestPutOff() == image && Drain(queue) == 0);
  NativeRequestStackWalk::ExitAsyncTask(saved);

  // A request the loader queued: its start runs on the stack of whatever made
  // room for it, which is not walked and not named.
  scenario.result = walked;
  scenario.task_seed = 700;
  const auto queued = NativeRequestStackWalk::RequestPutOff();
  assert(queued != 0);
  Drain(queue);
  scenario.seed = 40;
  scenario.depth = 5;
  scenario.scripts = 1;
  const auto walks = scenario.walks;
  {
    const reb::NativeLaterRequestScope later(queued);
    // Put off once more, it is still the first caller's.
    assert(NativeRequestStackWalk::RequestPutOff() == queued);
    stack = StackPayload(Start(queue, 9003).second);
    assert(scenario.walks == walks && stack.innermost.position == 700 &&
           (stack.flags & reb::kNativeRequestStackAskedEarlier) != 0);
    // What script starts next inside the same scope is its own.
    stack = StackPayload(Start(queue, 9004).second);
    assert(stack.innermost.position == 40 && stack.recorded == 5 &&
           (stack.flags & reb::kNativeRequestStackAskedEarlier) == 0);
    Drain(queue);
  }
  assert(NativeRequestStackWalk::CurrentAsyncTask() == 0);
  stack = StackPayload(Start(queue, 9005).second);
  assert(stack.recorded == 5 && stack.task_segments == 0);
  Drain(queue);
  {
    // A request that never waited is walked as ever.
    const reb::NativeLaterRequestScope never{std::nullopt};
    assert(StackPayload(Start(queue, 9006).second).recorded == 5);
  }

  // No script anywhere: the parser, a style rule, an import, or not known.
  scenario.result = no_script;
  assert(starter(StackPayload(Start(queue, 9010).second)) == NativeRequestStarter::kNotKnown);
  std::uint64_t parsed = 0;
  std::uint64_t parsed_image = 0;
  {
    const reb::NativeRequestStarterScope parser(NativeRequestStarter::kParser);
    assert(starter(StackPayload(Start(queue, 9011).second)) == NativeRequestStarter::kParser);
    {
      const reb::NativeRequestStarterScope style(NativeRequestStarter::kStyle);
      assert(starter(StackPayload(Start(queue, 9012).second)) == NativeRequestStarter::kStyle);
      const reb::NativeRequestStarterScope unknown(NativeRequestStarter::kNotKnown);
      assert(starter(StackPayload(Start(queue, 9013).second)) == NativeRequestStarter::kStyle);
    }
    assert(starter(StackPayload(Start(queue, 9014).second)) == NativeRequestStarter::kParser);
    parsed = NativeRequestStackWalk::RequestPutOff();
    parsed_image = NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kEvent, false);
    // A queued request the parser made room for is not the parser's.
    const reb::NativeLaterRequestScope later(std::uint64_t{0});
    assert(starter(StackPayload(Start(queue, 9015).second)) == NativeRequestStarter::kNotKnown);
  }
  // What the parser put off, or scheduled a task for, stays the parser's.
  {
    const reb::NativeLaterRequestScope later(parsed);
    assert(starter(StackPayload(Start(queue, 9016).second)) == NativeRequestStarter::kParser);
  }
  saved = NativeRequestStackWalk::EnterAsyncTask(parsed_image);
  assert(starter(StackPayload(Start(queue, 9017).second)) == NativeRequestStarter::kParser);
  {
    const reb::NativeRequestStarterScope import(NativeRequestStarter::kModuleImport);
    assert(starter(StackPayload(Start(queue, 9018).second)) == NativeRequestStarter::kModuleImport);
  }
  NativeRequestStackWalk::ExitAsyncTask(saved);
  assert(starter(StackPayload(Start(queue, 9019).second)) == NativeRequestStarter::kNotKnown);
  // Context entered with no script frame in it.
  scenario.result = walked;
  scenario.depth = 0;
  assert(starter(StackPayload(Start(queue, 9020).second)) == NativeRequestStarter::kNotKnown);

  // Newer tasks pushed the caller's out of the ring: script asked, and the
  // record says that its stack is gone, inside the parser's scope too.
  scenario.task_depth = 2;
  for (std::uint32_t i = 0; i <= reb::kNativeAsyncTaskRing; ++i) {
    static_cast<void>(NativeRequestStackWalk::RecordAsyncTask(NativeAsyncTaskKind::kSetTimeout));
    Drain(queue);
  }
  scenario.result = no_script;
  {
    const reb::NativeLaterRequestScope later(queued);
    assert(starter(StackPayload(Start(queue, 9021).second)) ==
           NativeRequestStarter::kScriptNotHeld);
  }
  saved = NativeRequestStackWalk::EnterAsyncTask(image);
  {
    const reb::NativeRequestStarterScope parser(NativeRequestStarter::kParser);
    assert(starter(StackPayload(Start(queue, 9022).second)) ==
           NativeRequestStarter::kScriptNotHeld);
  }
  NativeRequestStackWalk::ExitAsyncTask(saved);
  assert(Drain(queue) == 0);
  scenario = {};
  transport.Disable();
  std::cout
      << "PASS request starters: script that asked earlier through a task, the loader's queue "
         "and a second wait, the parser, a style rule, a module import, a script whose stack the "
         "ring no longer holds, and not known\n";
}
