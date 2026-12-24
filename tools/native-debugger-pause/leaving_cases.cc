// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// A document that goes while it is stopped: the stop ends, the task it was in
// runs to its end, the document says its goodbyes, and only then is it gone.
// The order of a page that never stopped.
#include <future>
#include <memory>
#include <string>
#include <vector>

#include "fake_browser.h"
#include "harness.h"

namespace stand_in {
namespace {

using Lifecycle = content::RenderFrameHost::LifecycleState;

constexpr char kThrow[] = R"({"reason":"exception","callFrames":[{"callFrameId":"f0"}]})";

enum class Way {
  kSameProcess,
  kWithoutLoader,
  kOtherProcess,
  kStoredForBack,
  kClosedTab,
  kReloadOverAChild,
  kChildNavigates,
  kClosedTabOverAChild,
};
constexpr std::pair<Way, const char*> kWays[] = {
    {Way::kSameProcess, "a page that navigates"},
    {Way::kWithoutLoader, "a page that goes to about:blank"},
    {Way::kOtherProcess, "a page that leaves for another process"},
    {Way::kStoredForBack, "a page that is kept for the back button"},
    {Way::kClosedTab, "a tab that closes"},
    {Way::kReloadOverAChild, "a page that navigates over a selected child frame"},
    {Way::kChildNavigates, "a child frame that navigates"},
    {Way::kClosedTabOverAChild, "a tab that closes over a selected child frame"},
};

bool ChildIsSelected(const Way way) {
  return way == Way::kReloadOverAChild || way == Way::kChildNavigates ||
         way == Way::kClosedTabOverAChild;
}

std::vector<std::string> GoodbyesOf(const Way way) {
  switch (way) {
    case Way::kChildNavigates:
      return {"goodbye 101"};
    case Way::kClosedTab:
    case Way::kClosedTabOverAChild:
      // Content asks the top document alone. Its frames go with the tab.
      return {"goodbye 100"};
    default:
      return {"goodbye 100", "goodbye 101"};
  }
}

void InTheRenderer(std::function<void()> step) {
  World::Get().Post(Queue::kInspector,
                    base::BindOnce([](std::function<void()> run) { run(); }, std::move(step)));
}

// The commit, whose message reaches a stopped page too.
void Commit(Tab& tab, const Way way) {
  switch (way) {
    case Way::kSameProcess:
    case Way::kWithoutLoader:
    case Way::kReloadOverAChild:
      InTheRenderer([&tab] { tab.page.CommitInPlace(*tab.top, 110); });
      return;
    case Way::kChildNavigates:
      InTheRenderer([&tab] { tab.page.CommitInPlace(*tab.child, 111); });
      return;
    case Way::kOtherProcess:
      tab.page.Hide(*tab.top, Lifecycle::kPendingDeletion);
      InTheRenderer([&tab] { tab.page.Detach(*tab.top); });
      return;
    case Way::kStoredForBack:
      tab.page.Hide(*tab.top, Lifecycle::kInBackForwardCache);
      InTheRenderer([&tab] { tab.page.StoreForBack(*tab.top); });
      return;
    case Way::kClosedTab:
    case Way::kClosedTabOverAChild:
      return;
  }
}

Navigation::Kind KindOf(const Way way) {
  return way == Way::kWithoutLoader ? Navigation::Kind::kWithoutLoader : Navigation::Kind::kLoaded;
}

// Kept: what content holds of one outlives its commit.
std::vector<std::unique_ptr<Navigation>>& Navigations() {
  static auto* const navigations = new std::vector<std::unique_ptr<Navigation>>();
  return *navigations;
}

// The browser's side of it. Main thread.
void Leave(Tab& tab, const Way way) {
  if (way == Way::kClosedTab || way == Way::kClosedTabOverAChild) {
    ClosePage(tab.page, *tab.top);
    return;
  }
  Navigations().push_back(
      std::make_unique<Navigation>(way == Way::kChildNavigates ? *tab.child : *tab.top, KindOf(way),
                                   [&tab, way] { Commit(tab, way); }));
  Navigations().back()->Start();
}

void CheckGone(Tab& tab) {
  const Reply after = tab.State();
  Check(after.Null("document") && after.Is("paused", false), "no document");
  Check(after.Is("stopped_elsewhere", false), "no stop left in another document");
  CheckWord(after, "last_clear", "navigated");
  tab.CheckRecordedEnd(reb::kNativeDebuggerPauseClearNavigated);
}

void LeaveWhileStopped(Tab& tab, const Way way) {
  const std::uint64_t target = ChildIsSelected(way) ? Tab::kChild : Tab::kTop;
  tab.Select(target);
  tab.StopAt(ChildIsSelected(way) ? *tab.child : *tab.top, kThrow);
  tab.StoppedState();
  tab.Do([&] { Leave(tab, way); });
  std::vector<std::string> expected = GoodbyesOf(way);
  expected.insert(expected.begin(), "task " + std::to_string(target));
  tab.Eventually([&] { return tab.page.did.size() >= expected.size(); },
                 "the task ended and the goodbyes were said");
  tab.Settle();
  tab.CheckDid(expected);
  CheckGone(tab);
}

// The same with a state read and a command that the page has not answered yet,
// as a client that polls nearly always has. Each has its answer.
void LeaveUnderCommands(Tab& tab, const Way way) {
  const std::uint64_t target = ChildIsSelected(way) ? Tab::kChild : Tab::kTop;
  tab.Select(target);
  tab.StopAt(ChildIsSelected(way) ? *tab.child : *tab.top, kThrow);
  tab.StoppedState();
  tab.Do([] { World::Get().renderer_blocked = true; });
  std::future<Reply> command =
      tab.AskSoon(Operation::kPause, target, 0, R"({"action":"pause","confirm_pause":true})");
  std::future<Reply> state = tab.AskSoon(Operation::kState, 0, 0, "");
  tab.Eventually([] { return World::Get().Waiting(Queue::kInspector) >= 2; },
                 "both are with the renderer");
  tab.Do([&] {
    Leave(tab, way);
    World::Get().renderer_blocked = false;
  });
  Check(command.get().arrived && state.get().arrived, "an answer to both");
  std::vector<std::string> expected = GoodbyesOf(way);
  expected.insert(expected.begin(), "task " + std::to_string(target));
  tab.Eventually([&] { return tab.page.did.size() >= expected.size(); },
                 "the task ended and the goodbyes were said");
  tab.Settle();
  tab.CheckDid(expected);
  CheckGone(tab);
}

void LeaveWhileStoppedElsewhere(Tab& tab, const Way way) {
  const std::uint64_t other = ChildIsSelected(way) ? Tab::kTop : Tab::kChild;
  tab.Select(ChildIsSelected(way) ? Tab::kChild : Tab::kTop);
  tab.Script([&tab, way] {
    Leave(tab, way);
    // The one stop V8 tells of wherever it is.
    tab.StopHere(ChildIsSelected(way) ? *tab.top : *tab.child,
                 R"({"reason":"OOM","callFrames":[]})");
  });
  // Such a stop ends by itself, so either can come first.
  std::vector<std::string> expected = GoodbyesOf(way);
  expected.push_back("task " + std::to_string(other));
  tab.Eventually([&] { return tab.page.did.size() >= expected.size(); },
                 "the task ended and the goodbyes were said");
  tab.Settle();
  tab.Do([&] { std::ranges::sort(tab.page.did); });
  tab.CheckDid(expected);
  CheckGone(tab);
}

// A page that runs is not let go early, so a breakpoint in its goodbyes stops it
// there, and the ones after it are still said. One that its tab has stopped
// showing first is past stopping, and says them all the same.
void StopInAGoodbye(Tab& tab, const Way way) {
  if (way == Way::kClosedTabOverAChild) {
    return;
  }
  Frame& selected = ChildIsSelected(way) ? *tab.child : *tab.top;
  const std::uint64_t target = ChildIsSelected(way) ? Tab::kChild : Tab::kTop;
  tab.Select(target);
  tab.Do([&] {
    selected.on_goodbye = [&tab, &selected] { tab.StopHere(selected, kThrow); };
    Leave(tab, way);
  });
  if (way != Way::kOtherProcess && way != Way::kStoredForBack) {
    const Reply stopped = tab.StoppedState();
    // The answer and the end of the document are on their way together.
    Check(tab.Ask(Operation::kResume, target, std::stoull(stopped.Word("lease.lease_id")),
                  R"({"action":"resume"})")
              .arrived,
          "an answer to the resume");
    tab.Eventually([&] { return !tab.page.stopped; }, "the page runs again");
  }
  tab.Settle();
  std::vector<std::string> expected = GoodbyesOf(way);
  const std::string own = "goodbye " + std::to_string(target);
  expected.insert(std::ranges::find(expected, own) + 1, "task " + std::to_string(target));
  tab.CheckDid(expected);
  CheckGone(tab);
}

// The page stops after the browser looked and before the document goes.
void StopAsItLeaves(Tab& tab, const Way way) {
  const std::uint64_t target = ChildIsSelected(way) ? Tab::kChild : Tab::kTop;
  if (way == Way::kClosedTab || way == Way::kClosedTabOverAChild) {
    return;
  }
  tab.Select(target);
  tab.Script([&tab, way] {
    Leave(tab, way);
    tab.StopHere(ChildIsSelected(way) ? *tab.child : *tab.top, kThrow);
  });
  std::vector<std::string> expected = GoodbyesOf(way);
  expected.push_back("task " + std::to_string(target));
  tab.Eventually([&] { return tab.page.did.size() >= expected.size(); },
                 "the task ended and the goodbyes were said");
  tab.Settle();
  tab.Do([&] { std::ranges::sort(tab.page.did); });
  tab.CheckDid(expected);
  CheckGone(tab);
}

// A page in a native call hears of nothing, so it is replaced after half a
// second. What it was told waits in the order it was told.
void LeaveWhileBlocked(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.StopAt(*tab.top, kThrow);
  tab.StoppedState();
  bool committed = false;
  tab.Do([&] {
    World::Get().renderer_blocked = true;
    Navigations().push_back(
        std::make_unique<Navigation>(*tab.top, Navigation::Kind::kLoaded, [&tab, &committed] {
          committed = true;
          Commit(tab, Way::kSameProcess);
        }));
    Navigations().back()->Start();
  });
  tab.Settle();
  tab.Do([&] {
    Check(!committed, "a navigation that waits for the page");
    World::Get().Advance(reb::kNativeDebuggerPauseLeaveMs + 1);
  });
  tab.Eventually([&] { return committed; }, "the navigation went on");
  tab.Do([] { World::Get().renderer_blocked = false; });
  tab.Eventually([&] { return tab.page.did.size() >= 3; }, "the page went");
  tab.CheckDid({"task 100", "goodbye 100", "goodbye 101"});
  CheckGone(tab);
}

// A tab does not wait longer than Chromium lets it, and nobody hears a page that
// comes to its goodbyes after that.
void CloseWhileBlocked(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.StopAt(*tab.top, kThrow);
  tab.StoppedState();
  tab.Do([&] {
    World::Get().renderer_blocked = true;
    Leave(tab, Way::kClosedTab);
    World::Get().Advance(501);
  });
  tab.Settle();
  tab.Do([] { World::Get().renderer_blocked = false; });
  tab.Settle();
  tab.CheckDid({"task 100"});
  CheckGone(tab);
}

// The document stays, and the selection with it.
void NothingGoes(Tab& tab, const std::uint64_t target, Frame& frame, const Navigation::Kind kind) {
  tab.Select(target);
  tab.StopAt(target == Tab::kChild ? *tab.child : *tab.top, kThrow);
  tab.StoppedState();
  bool committed = false;
  tab.Do([&] {
    Navigations().push_back(
        std::make_unique<Navigation>(frame, kind, [&committed] { committed = true; }));
    Navigations().back()->Start();
    Check(committed, "a navigation that nothing holds back");
  });
  tab.Settle();
  CheckWord(tab.StoppedState(), "document.target_id", std::to_string(target));
  tab.Resume(target);
  tab.Settle();
  tab.CheckDid({"task " + std::to_string(target)});
}

// The user stops a navigation that waits. The page was already let go, and the
// next navigation has nothing to wait for.
void CancelledWhileItWaits(Tab& tab, const Navigation::Kind kind) {
  tab.Select(Tab::kTop);
  tab.StopAt(*tab.top, kThrow);
  tab.StoppedState();
  tab.Do([&] {
    auto cancelled = std::make_unique<Navigation>(
        *tab.top, kind, [] { Crash("a cancelled navigation committed"); });
    cancelled->Start();
  });
  tab.Settle();
  tab.CheckDid({"task 100"});
  CheckGone(tab);
  tab.Select(Tab::kTop);
  tab.Do([&] { Leave(tab, Way::kSameProcess); });
  tab.Settle();
  tab.CheckDid({"task 100", "goodbye 100", "goodbye 101"});
}

// A client that selects again while the navigation waits does not hold it.
void SelectedAgainWhileItWaits(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.StopAt(*tab.top, kThrow);
  tab.StoppedState();
  bool committed = false;
  tab.Do([&] {
    // The end of the stop is not heard of, so only the client goes on.
    World::Get().observer_held = true;
    Navigations().push_back(
        std::make_unique<Navigation>(*tab.top, Navigation::Kind::kLoaded, [&tab, &committed] {
          committed = true;
          Commit(tab, Way::kSameProcess);
        }));
    Navigations().back()->Start();
  });
  tab.Settle();
  tab.Do([&] { Check(!committed, "a navigation that waits for the page"); });
  CheckWord(tab.Ask(Operation::kSelectDocument, Tab::kTop, 0,
                    R"({"action":"select_document","confirm_pause":true})"),
            "status", "stale_document");
  tab.Eventually([&] { return committed; }, "the navigation went on");
  tab.Do([] { World::Get().observer_held = false; });
  tab.Settle();
  tab.CheckDid({"task 100", "goodbye 100", "goodbye 101"});
  CheckWord(tab.State(), "last_clear", "navigated");
}

}  // namespace

void AddLeavingCases(std::vector<Case>& cases) {
  for (const auto& [way, name] : kWays) {
    cases.push_back({std::string(name) + " while it is stopped",
                     [way](Tab& tab) { LeaveWhileStopped(tab, way); }});
    cases.push_back({std::string(name) + " while it is stopped, under commands",
                     [way](Tab& tab) { LeaveUnderCommands(tab, way); }});
    cases.push_back({std::string(name) + " while another document is stopped",
                     [way](Tab& tab) { LeaveWhileStoppedElsewhere(tab, way); }});
    cases.push_back({std::string(name) + " with a stop in its goodbyes",
                     [way](Tab& tab) { StopInAGoodbye(tab, way); }});
    cases.push_back({std::string(name) + " and stops at that moment",
                     [way](Tab& tab) { StopAsItLeaves(tab, way); }});
  }
  cases.push_back({"a page that navigates while it hears nothing", LeaveWhileBlocked});
  cases.push_back({"a tab that closes while its page hears nothing", CloseWhileBlocked});
  cases.push_back({"a navigation within a stopped document", [](Tab& tab) {
                     NothingGoes(tab, Tab::kTop, *tab.top, Navigation::Kind::kSameDocument);
                   }});
  cases.push_back({"a child frame that navigates below a stopped document", [](Tab& tab) {
                     NothingGoes(tab, Tab::kTop, *tab.child, Navigation::Kind::kLoaded);
                   }});
  cases.push_back({"a navigation that is cancelled while it waits",
                   [](Tab& tab) { CancelledWhileItWaits(tab, Navigation::Kind::kLoaded); }});
  cases.push_back({"one without a loader that is cancelled while it waits",
                   [](Tab& tab) { CancelledWhileItWaits(tab, Navigation::Kind::kWithoutLoader); }});
  cases.push_back(
      {"a document selected again while its navigation waits", SelectedAgainWhileItWaits});
}

}  // namespace stand_in
