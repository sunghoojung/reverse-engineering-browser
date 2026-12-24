// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// Every way a selected document can go, in every state it can be in: the table
// of protocol/native-debugger-pause-v1.md, "When a document goes".
#include <chrono>
#include <string>

#include "harness.h"
#include "overlay_stubs.h"

namespace stand_in {
namespace {

using Lifecycle = content::RenderFrameHost::LifecycleState;

enum class State {
  kRunning,
  kPaused,
  // A command has reached the renderer and its main thread has not run it.
  kCommandWaiting,
  kStepping,
  // A stop in the other document of the tab, not let go yet.
  kStoppedElsewhere,
};
constexpr std::pair<State, const char*> kStates[] = {
    {State::kRunning, "running"},
    {State::kPaused, "paused"},
    {State::kCommandWaiting, "paused with a command waiting"},
    {State::kStepping, "stepping"},
    {State::kStoppedElsewhere, "stopped in another document"},
};

enum class Way {
  kCommit,
  kSwapBrowserFirst,
  kSwapRendererFirst,
  // The message that takes the frame waits until the page runs again.
  kSwapWaitsForThePage,
  // The renderer's half of a closed tab first, as when its page still runs.
  kClose,
  // A closed tab whose process lives on for another one, so its pipes stay and
  // the message that takes the frame waits until the page runs again.
  kCloseWaitsForThePage,
  kCloseWithChildSelected,
  // The last tab of its process, which the browser ends with it.
  kCloseEndsTheProcess,
  kCloseEndsTheProcessOfAChild,
  kChildRemoved,
  // A frame of another site, removed by its parent's script.
  kChildRemovedByItsParent,
  kRootGoesWithChildSelected,
  kStoredForBack,
  kProcessLost,
  kProcessLostWithChildSelected,
  kOtherSelected,
  kSelectedAgain,
  kReleased,
};
constexpr std::pair<Way, const char*> kWays[] = {
    {Way::kCommit, "a commit in the same frame"},
    {Way::kSwapBrowserFirst, "a frame swap the browser sees first"},
    {Way::kSwapRendererFirst, "a frame swap the renderer sees first"},
    {Way::kSwapWaitsForThePage, "a frame swap that waits for the page"},
    {Way::kClose, "a closed tab"},
    {Way::kCloseWaitsForThePage, "a closed tab whose process lives on"},
    {Way::kCloseWithChildSelected, "a closed tab over a selected child frame"},
    {Way::kCloseEndsTheProcess, "a closed tab that ends its process"},
    {Way::kCloseEndsTheProcessOfAChild,
     "a closed tab that ends the process of a selected child frame"},
    {Way::kChildRemoved, "a removed frame"},
    {Way::kChildRemovedByItsParent, "a frame removed by a parent in another process"},
    {Way::kRootGoesWithChildSelected, "a reload over a selected child frame"},
    {Way::kStoredForBack, "the back-forward cache"},
    {Way::kProcessLost, "a lost renderer process"},
    {Way::kProcessLostWithChildSelected, "a lost renderer process over a selected child frame"},
    {Way::kOtherSelected, "another document selected"},
    {Way::kSelectedAgain, "the same document selected again"},
    {Way::kReleased, "a release"},
};

bool ChildIsSelected(const Way way) {
  return way == Way::kChildRemoved || way == Way::kChildRemovedByItsParent ||
         way == Way::kRootGoesWithChildSelected || way == Way::kCloseWithChildSelected ||
         way == Way::kCloseEndsTheProcessOfAChild || way == Way::kProcessLostWithChildSelected;
}

bool LosesTheProcess(const Way way) {
  return way == Way::kProcessLost || way == Way::kProcessLostWithChildSelected;
}

bool EndsTheProcess(const Way way) {
  return LosesTheProcess(way) || way == Way::kCloseEndsTheProcess ||
         way == Way::kCloseEndsTheProcessOfAChild;
}

// What a way does in each process. Main thread.
struct Halves {
  std::function<void()> browser;
  std::function<void()> renderer;
};

Halves HalvesOf(Tab& tab, const Way way) {
  switch (way) {
    case Way::kCommit:
      return {nullptr, [&tab] { tab.page.CommitInPlace(*tab.top, 110); }};
    case Way::kSwapBrowserFirst:
    case Way::kSwapWaitsForThePage:
    case Way::kRootGoesWithChildSelected:
      return {[&tab] { tab.page.Hide(*tab.top, Lifecycle::kPendingDeletion); },
              [&tab] { tab.page.Detach(*tab.top); }};
    case Way::kSwapRendererFirst:
      return {nullptr, [&tab] {
                tab.page.Detach(*tab.top);
                tab.page.Hide(*tab.top, Lifecycle::kPendingDeletion);
              }};
    case Way::kClose:
      return {nullptr, [&tab] { tab.page.Detach(*tab.top); }};
    case Way::kCloseWaitsForThePage:
    case Way::kCloseWithChildSelected:
      return {[&tab] { tab.page.Close(); }, [&tab] { tab.page.Detach(*tab.top); }};
    case Way::kCloseEndsTheProcess:
    case Way::kCloseEndsTheProcessOfAChild:
      return {[&tab] {
                // TabStripModel ends a process nobody else needs before it
                // destroys the tab.
                tab.page.EndProcess();
                tab.page.Close();
              },
              nullptr};
    case Way::kChildRemoved:
      return {nullptr, [&tab] { tab.page.Detach(*tab.child); }};
    case Way::kChildRemovedByItsParent:
      return {[&tab] { tab.page.Hide(*tab.child, Lifecycle::kPendingDeletion); },
              [&tab] { tab.page.Detach(*tab.child); }};
    case Way::kStoredForBack:
      return {[&tab] { tab.page.Hide(*tab.top, Lifecycle::kInBackForwardCache); },
              [&tab] { tab.page.StoreForBack(*tab.top); }};
    case Way::kProcessLost:
    case Way::kProcessLostWithChildSelected:
      return {[&tab] { tab.page.Kill(); }, nullptr};
    case Way::kOtherSelected:
    case Way::kSelectedAgain:
    case Way::kReleased:
      break;
  }
  return {};
}

// Most navigation messages reach a stopped page, so the renderer's half is
// queued with the inspector's tasks.
Queue RendererQueueOf(const Way way) {
  switch (way) {
    case Way::kSwapWaitsForThePage:
    case Way::kCloseWaitsForThePage:
    case Way::kCloseWithChildSelected:
    case Way::kChildRemovedByItsParent:
      return Queue::kPage;
    default:
      return Queue::kInspector;
  }
}

void Queued(const Queue queue, std::function<void()> step) {
  if (step) {
    World::Get().Post(queue,
                      base::BindOnce([](std::function<void()> run) { run(); }, std::move(step)));
  }
}

void Leave(Tab& tab, const Way way) {
  Halves halves = HalvesOf(tab, way);
  Queued(Queue::kUi, std::move(halves.browser));
  Queued(RendererQueueOf(way), std::move(halves.renderer));
}

// Every document that goes says its goodbyes once, unless nothing of it can hear
// or be heard any more, and what was left of the task it was stopped in runs
// once too. Which comes first is the business of leaving_cases.cc: here the stop
// is one that the browser could not end before the document went.
std::vector<std::string> DoneBy(const State state, const Way way) {
  std::vector<std::string> done;
  const auto goodbye = [&](const std::uint64_t document) {
    done.push_back("goodbye " + std::to_string(document));
  };
  switch (way) {
    case Way::kCommit:
    case Way::kSwapBrowserFirst:
    case Way::kSwapRendererFirst:
    case Way::kSwapWaitsForThePage:
    case Way::kClose:
    case Way::kRootGoesWithChildSelected:
    case Way::kStoredForBack:
      goodbye(Tab::kTop);
      goodbye(Tab::kChild);
      break;
    case Way::kChildRemoved:
    case Way::kChildRemovedByItsParent:
      goodbye(Tab::kChild);
      break;
    default:
      break;
  }
  const bool stays_paused =
      way == Way::kSelectedAgain && (state == State::kPaused || state == State::kCommandWaiting);
  const bool process_ends_in_stop = EndsTheProcess(way) && state != State::kStepping;
  if (state != State::kRunning && !stays_paused && !process_ends_in_stop) {
    const bool in_child = ChildIsSelected(way) != (state == State::kStoppedElsewhere);
    done.push_back("task " + std::to_string(in_child ? Tab::kChild : Tab::kTop));
  }
  std::ranges::sort(done);
  return done;
}

void LeaveFrom(Tab& tab, const State state, const Way way) {
  const bool by_client =
      way == Way::kOtherSelected || way == Way::kSelectedAgain || way == Way::kReleased;
  const std::uint64_t target = ChildIsSelected(way) ? Tab::kChild : Tab::kTop;
  Frame& selected = ChildIsSelected(way) ? *tab.child : *tab.top;
  Frame& other = ChildIsSelected(way) ? *tab.top : *tab.child;
  tab.Select(target);
  std::future<Reply> waiting;
  switch (state) {
    case State::kRunning:
      break;
    case State::kPaused:
    case State::kCommandWaiting:
    case State::kStepping:
      tab.StopAt(selected, R"({"reason":"exception","callFrames":[]})");
      tab.StoppedState();
      break;
    case State::kStoppedElsewhere:
      break;
  }
  if (state == State::kStepping) {
    const Reply step =
        tab.Ask(Operation::kStepOver, target, tab.Lease(), R"({"action":"step_over"})");
    CheckWord(step, "status", "ok");
    tab.Eventually([&] { return !tab.page.stopped; }, "a step lets the page go");
  }
  if (state == State::kStoppedElsewhere) {
    tab.Script([&tab, &other, way] {
      // Queued before the stop, so it comes before the task that ends it.
      Leave(tab, way);
      // The one stop V8 tells of wherever it is.
      tab.StopHere(other, R"({"reason":"OOM","callFrames":[]})");
    });
  } else if (state == State::kCommandWaiting) {
    const std::uint64_t lease = tab.Lease();
    std::size_t before = 0;
    // The document goes first, so the command is one that never runs.
    tab.Do([&] {
      World::Get().renderer_blocked = true;
      Queued(RendererQueueOf(way), HalvesOf(tab, way).renderer);
      before = World::Get().Waiting(Queue::kInspector);
    });
    waiting = tab.AskSoon(Operation::kPauseOnExceptions, target, lease,
                          R"({"action":"pause_on_exceptions","mode":"all","confirm_pause":true})");
    tab.Eventually([&] { return World::Get().Waiting(Queue::kInspector) > before; },
                   "the command reached the renderer");
    tab.Do([&] {
      Queued(Queue::kUi, HalvesOf(tab, way).browser);
      World::Get().renderer_blocked = false;
    });
  } else {
    tab.Do([&] { Leave(tab, way); });
  }
  if (way == Way::kOtherSelected) {
    tab.Select(Tab::kChild);
  } else if (way == Way::kSelectedAgain) {
    tab.Select(Tab::kTop);
  } else if (way == Way::kReleased) {
    const Reply reply =
        tab.Ask(Operation::kReleaseDocument, Tab::kTop, 0, R"({"action":"release_document"})");
    CheckWord(reply, "status", "ok");
  }
  tab.Settle();

  // A command that was waiting has an answer that says what became of it.
  if (state == State::kCommandWaiting) {
    const Reply reply = waiting.get();
    Check(reply.arrived, "an answer to the command that was waiting");
    if (by_client) {
      CheckWord(reply, "status", "ok");
    } else {
      CheckWord(reply, "status", "stale_document");
      Check(!reply.Word("reason").empty(), "a refusal that says why");
    }
  }

  const bool stays_paused =
      way == Way::kSelectedAgain && (state == State::kPaused || state == State::kCommandWaiting);
  tab.Eventually([&] { return tab.page.stopped == stays_paused; },
                 stays_paused ? "the page stays stopped" : "the page runs");
  const Reply after = tab.State();
  Check(after.arrived, "a state");
  Check(after.Is("paused", stays_paused), "a state that says what the page does");
  Check(after.Is("stopped_elsewhere", false), "no stop left in another document");
  if (way == Way::kOtherSelected) {
    CheckWord(after, "document.target_id", "101");
    CheckWord(after, "replaced_document", "100");
    Check(after.Null("last_clear"), "nothing said about a document that is not selected");
  } else if (way == Way::kSelectedAgain) {
    CheckWord(after, "document.target_id", "100");
  } else {
    Check(after.Null("document"), "no document");
    CheckWord(after, "last_clear",
              way == Way::kReleased  ? "released"
              : LosesTheProcess(way) ? "peer_lost"
                                     : "navigated");
  }
  tab.Do([&] { std::ranges::sort(tab.page.did); });
  tab.CheckDid(DoneBy(state, way));
  if (EndsTheProcess(way)) {
    return;
  }
  if (way != Way::kSelectedAgain) {
    tab.CheckRecordedEnd(way == Way::kReleased        ? reb::kNativeDebuggerPauseClearReleased
                         : way == Way::kOtherSelected ? reb::kNativeDebuggerPauseClearReplaced
                                                      : reb::kNativeDebuggerPauseClearNavigated);
  }
  // The next document works from the start, whatever this one left behind.
  Frame* next = nullptr;
  std::uint64_t next_id = 0;
  if (way == Way::kCommit) {
    next = tab.top;
    next_id = 110;
  } else if (by_client || way == Way::kChildRemoved || way == Way::kChildRemovedByItsParent) {
    next = tab.top;
    next_id = Tab::kTop;
  } else {
    tab.Do([&] { next = &tab.Add(300); });
    next_id = 300;
  }
  if (stays_paused) {
    tab.Resume(next_id);
  }
  tab.Select(next_id);
  tab.StopAt(*next, R"({"reason":"exception","callFrames":[]})");
  tab.StoppedState();
  tab.Resume(next_id);
}

// The page takes its own document away from inside an evaluation.
void LeaveFromEvaluation(Tab& tab, const Way way) {
  const bool child = way == Way::kChildRemoved;
  const std::uint64_t target = child ? Tab::kChild : Tab::kTop;
  tab.Select(target);
  tab.Do([&] {
    tab.page.answers["Debugger.evaluateOnCallFrame"] = [&tab, way](const base::DictValue&) {
      if (way == Way::kCommit) {
        tab.page.CommitInPlace(*tab.top, 110);
      } else if (way == Way::kClose) {
        tab.page.Detach(*tab.top);
      } else {
        tab.page.Detach(*tab.child);
      }
      return R"("result":{"result":{"type":"object","description":"Window","objectId":"o1"}})";
    };
  });
  tab.StopAt(child ? *tab.child : *tab.top,
             R"({"reason":"exception","callFrames":[{"callFrameId":"f0"}]})");
  tab.StoppedState();
  const Reply reply = tab.Evaluate(target);
  Check(reply.arrived, "an answer to the expression that took its document away");
  CheckWord(reply, "status", "ok");
  CheckWord(reply, "value.text", "Window");
  Check(reply.Null("value.object_id"), "no object of a document that is gone");
  Check(reply.resumed && !reply.paused, "an answer that says the page runs");
  Check(!reply.Word("reason").empty(), "an answer that says the document went");
  tab.Eventually([&] { return !tab.page.stopped; }, "the page runs");
  const Reply after = tab.State();
  CheckWord(after, "last_clear", "navigated");
}

// The IO thread runs beside the main thread, so it can take a command between
// the end of the frame's task runner and the end of the pipe. Nothing can run
// it, and Mojo ends a renderer that destroys the answer.
void CommandWhileTheFrameGoes(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.Do([&] { tab.page.EndRunner(); });
  const Reply reply =
      tab.Ask(Operation::kPause, Tab::kTop, 0, R"({"action":"pause","confirm_pause":true})");
  Check(reply.arrived, "an answer to a command that had nowhere to run");
  CheckWord(reply, "status", "stale_document");
  tab.Do([&] { tab.page.Detach(*tab.top); });
  tab.Settle();
  CheckWord(tab.State(), "last_clear", "navigated");
}

}  // namespace

void AddLifetimeCases(std::vector<Case>& cases) {
  for (const auto& [state, state_name] : kStates) {
    for (const auto& [way, way_name] : kWays) {
      cases.push_back({std::string(way_name) + " while " + state_name,
                       [state, way](Tab& tab) { LeaveFrom(tab, state, way); }});
    }
  }
  for (const Way way : {Way::kCommit, Way::kClose, Way::kChildRemoved}) {
    const char* const name =
        std::ranges::find(kWays, way, &std::pair<Way, const char*>::first)->second;
    cases.push_back({std::string(name) + " from inside an evaluation",
                     [way](Tab& tab) { LeaveFromEvaluation(tab, way); }});
  }
  cases.push_back({"a command that arrives while its frame goes", CommandWhileTheFrameGoes});
}

}  // namespace stand_in
