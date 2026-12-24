// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// Stops, breakpoints and deadlines: that a page is never held without the
// state saying so, and that every refusal says why.
#include <algorithm>
#include <atomic>
#include <chrono>
#include <string>

#include "harness.h"
#include "overlay_stubs.h"

namespace stand_in {
namespace {

constexpr char kPlainStop[] = R"({"reason":"exception","callFrames":[{"callFrameId":"f0"}]})";
constexpr char kPause[] = R"({"action":"pause","confirm_pause":true})";
constexpr char kOutOfMemory[] = R"({"reason":"OOM","callFrames":[{"callFrameId":"f0"}]})";
// Before the first statement of a script, for a client of the page that asked.
constexpr char kNewScript[] =
    R"({"reason":"instrumentation","data":{"scriptId":"9"},"callFrames":[{"callFrameId":"f0"}]})";

std::size_t StopsRecorded(Tab& tab) {
  std::size_t count = 0;
  tab.Do([&] {
    count = static_cast<std::size_t>(std::ranges::count(
        reb::NativeRequestStackWalk::records, reb::NativeProbeType::kDebuggerPaused,
        &reb::NativeRequestStackWalk::Record::type));
  });
  return count;
}

void CheckHeldAndLetGo(Tab& tab) {
  Check(tab.StoppedState().arrived, "a state of a stopped page");
  tab.Resume(Tab::kTop);
  Check(tab.State().Is("paused", false), "a state of a running page");
}

void StopThatCannotBeRead(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.StopAt(*tab.top, R"({"reason":"other","callFrames":[{"functionName":"a)"
                       "\x01"
                       R"("}]})");
  const Reply state = tab.StoppedState();
  CheckWord(state, "pause.reason", "other");
  Check(state.Word("pause.note").find("could not be read") != std::string::npos,
        "a pause that names what could not be read");
  Check(state.Number("pause.frames_recorded") == 0, "no frames made up");
  CheckHeldAndLetGo(tab);
}

void StopWithoutParams(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.StopAt(*tab.top, R"(null)");
  CheckHeldAndLetGo(tab);
}

void StopWithLoneSurrogates(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.StopAt(*tab.top, R"({"reason":"exception","data":{"type":"string","value":"x\ud800y"},
      "callFrames":[{"callFrameId":"f0","functionName":"a\udfffb\ud83d\ude00","location":
      {"scriptId":"7","lineNumber":4,"columnNumber":2},"scopeChain":[{"type":"closure",
      "name":"\ud800","object":{"objectId":"s0"}}]}]})");
  const Reply state = tab.StoppedState();
  CheckWord(state, "pause.reason", "exception");
  Check(state.Null("pause.note"), "nothing that could not be read");
  CheckWord(state, "pause.frames.0.function_name",
            "a\xEF\xBF\xBD"
            "b\xF0\x9F\x98\x80");
  Check(state.Number("pause.frames.0.function_name_lone_surrogates") == 1, "a counted half");
  Check(state.Number("pause.frames.0.line") == 5, "the line of the stop");
  CheckWord(state, "pause.frames.0.scopes.0.name", "\xEF\xBF\xBD");
  CheckWord(state, "pause.exception.text", "\"x\xEF\xBF\xBDy\"");
  Check(state.Number("pause.exception.lone_surrogates") == 1, "a counted half in the value");
  tab.Resume(Tab::kTop);
}

void StopForAReasonOfV8s(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.StopAt(*tab.top, R"({"reason":"OOM","callFrames":[]})");
  const Reply state = tab.StoppedState();
  CheckWord(state, "pause.reason", "other");
  Check(state.Word("pause.note").find("OOM") != std::string::npos, "V8's own word");
  tab.Resume(Tab::kTop);
}

void StopWithSeveralReasons(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.StopAt(*tab.top, R"({"reason":"ambiguous","data":{"reasons":[{"reason":"other"},
      {"reason":"exception","auxData":{"type":"object","description":"Error: no","objectId":"e1",
      "uncaught":true}}]},"callFrames":[]})");
  const Reply state = tab.StoppedState();
  CheckWord(state, "pause.reason", "exception");
  CheckWord(state, "pause.exception.text", "Error: no");
  Check(state.Is("pause.exception.uncaught", true), "an exception nothing catches");
  Check(state.Word("pause.exception.object_id") != "(no text)", "an exception that opens");
  tab.Resume(Tab::kTop);
}

void AsyncFrames(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.StopAt(*tab.top, R"({"reason":"exception","callFrames":[{"callFrameId":"f0"}],
      "asyncStackTrace":{"description":"Promise.then","callFrames":[{"functionName":"later",
      "scriptId":"7","lineNumber":9,"columnNumber":1}],"parent":{"description":"setTimeout",
      "callFrames":[{"functionName":"first","scriptId":"7","lineNumber":1,"columnNumber":0}],
      "parentId":{"id":"1"}}}})");
  const Reply state = tab.StoppedState();
  Check(state.Number("pause.async_frames") == 2, "both async frames");
  CheckWord(state, "pause.async_stack.0.function_name", "later");
  CheckWord(state, "pause.async_stack.0.cause", "Promise.then");
  Check(state.Number("pause.async_stack.0.line") == 10, "the line of an async frame");
  CheckWord(state, "pause.async_stack.1.cause", "setTimeout");
  Check(state.Is("pause.async_truncated", true), "a chain that goes on elsewhere");
  bool recorded = false;
  tab.Do([&] {
    for (const auto& record : reb::NativeRequestStackWalk::records) {
      recorded |= record.type == reb::NativeProbeType::kDebuggerPaused && record.tail[4] == 2;
    }
  });
  Check(recorded, "the async frames in the record of the stop");
  tab.Resume(Tab::kTop);
}

// The page is in a native call or behind a dialog, where nothing of its main
// thread runs.
void StateOfABusyPage(Tab& tab) {
  tab.Select(Tab::kTop);
  const Reply set = tab.Ask(Operation::kSetBreakpoint, Tab::kTop, 0,
                            R"({"action":"set_breakpoint","script_id":7,"line":3,"column":0,
                               "confirm_pause":true})");
  CheckWord(set, "status", "ok");
  CheckWord(tab.State(), "renderer", "answering");
  tab.Do([] { World::Get().renderer_blocked = true; });
  // Arriving at all means within the two seconds the socket waits.
  const Reply state = tab.State();
  Check(state.arrived, "a state of a page that does not answer");
  CheckWord(state, "renderer", "not_answering");
  CheckWord(state, "document.target_id", "100");
  Check(state.Number("breakpoints.0.line") == 3, "the breakpoints as they were last told");
  Check(state.Is("paused", false), "a page that is not paused");
  tab.Do([] { World::Get().renderer_blocked = false; });
  CheckWord(tab.State(), "renderer", "answering");
}

// A state read is not held up by the commands that the page does not answer.
void StateBesideCommandsThatWait(Tab& tab, const int commands) {
  tab.Select(Tab::kTop);
  tab.Do([] { World::Get().renderer_blocked = true; });
  std::vector<std::future<Reply>> held;
  for (int each = 0; each < commands; ++each) {
    held.push_back(tab.AskSoon(Operation::kPause, Tab::kTop, 0, kPause));
  }
  tab.Eventually([] { return World::Get().Waiting(Queue::kInspector) != 0; },
                 "a command reached the renderer");
  const auto asked = std::chrono::steady_clock::now();
  const Reply state = tab.State();
  const auto waited = std::chrono::steady_clock::now() - asked;
  CheckWord(state, "renderer", "not_answering");
  Check(waited < std::chrono::milliseconds(reb::kNativeDebuggerPauseReplyMs / 2),
        "a state read that does not wait for the commands before it");
  for (std::future<Reply>& each : held) {
    Check(!each.get().arrived, "no answer made up for a command that did not run in time");
  }
  tab.Do([] { World::Get().renderer_blocked = false; });
  tab.Settle();
  tab.Do([&] { Check(tab.page.Count("Debugger.pause") == 0, "late commands that never ran"); });
  CheckWord(tab.State(), "renderer", "answering");
}

// The page stops and answers nothing after that: the stop is known anyway.
void StateOfAStoppedPageThatDoesNotAnswer(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.StopAt(*tab.top, kPlainStop);
  tab.Eventually([&] { return tab.page.stopped; }, "the page stopped");
  tab.Settle();
  tab.Do([] {
    World::Get().renderer_blocked = true;
    World::Get().Advance(10000);
  });
  const Reply state = tab.State();
  CheckWord(state, "renderer", "not_answering");
  Check(state.Is("paused", true), "a page that is paused");
  Check(state.Is("pause.frames_omitted", true), "frames that are left out by name");
  Check(state.Number("pause.frames_recorded") == 1, "how many frames there are");
  const double left = state.Number("lease.expires_in_ms");
  Check(left > 40000 && left <= 50000, "a deadline that went on running");
  tab.Do([] { World::Get().renderer_blocked = false; });
  tab.Resume(Tab::kTop);
}

// A command nobody waits for any more does not run later.
void CommandThatComesTooLate(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.Do([] { World::Get().renderer_blocked = true; });
  const Reply late = tab.Ask(Operation::kPause, Tab::kTop, 0, kPause);
  Check(!late.arrived, "no answer made up for a command that did not run in time");
  tab.Do([] { World::Get().renderer_blocked = false; });
  tab.Settle();
  tab.Do([&] { Check(tab.page.Count("Debugger.pause") == 0, "a late command that never ran"); });
}

// The document beside the selected one runs all the time, a timer every few
// milliseconds for instance, and the selected one now and then.
void PauseIsNotUsedUpByAnotherDocument(Tab& tab) {
  tab.Select(Tab::kTop);
  CheckWord(tab.Ask(Operation::kPause, Tab::kTop, 0, kPause), "status", "ok");
  for (int round = 0; round < 20; ++round) {
    tab.Script([&] { tab.page.RunStatement(*tab.child); });
  }
  tab.Settle();
  const Reply waiting = tab.State();
  Check(waiting.Is("pause_pending", true), "a pause that is still to come");
  Check(waiting.Is("stopped_elsewhere", false), "no stop in the other document");
  tab.Do([&] {
    Check(tab.page.Count("Debugger.pause") == 1 && tab.page.Count("Debugger.resume") == 0,
          "a pause that is asked for once and a page that nothing stopped");
  });
  Check(StopsRecorded(tab) == 0, "no record of a stop that is not one");
  tab.Script([&] { tab.page.RunStatement(*tab.top); });
  const Reply state = tab.StoppedState();
  CheckWord(state, "pause.reason", "pause");
  Check(state.Is("pause_pending", false), "a pause that came");
  Check(StopsRecorded(tab) == 1, "one record of one stop");
  tab.Resume(Tab::kTop);
}

// A breakpoint in a script both documents run, the other one's exceptions, and
// script of a document that is not there any more.
void NothingStopsAnotherDocument(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.StopAt(*tab.child, kPlainStop);
  tab.StopAt(*tab.child, R"({"reason":"other","hitBreakpoints":["bp-1"],"callFrames":[]})");
  tab.StopAt(*tab.child, kNewScript);
  tab.Do([&] { tab.child->shows_script = false; });
  tab.StopAt(*tab.child, kPlainStop);
  tab.Settle();
  const Reply state = tab.State();
  Check(state.Is("paused", false) && state.Is("stopped_elsewhere", false),
        "a page that nothing stopped");
  Check(StopsRecorded(tab) == 0, "no record of a stop that is not one");
}

// Whatever V8 tells of a stop in another document, that stop has no lease, no
// frames and no reason here. It is named, it ends by itself, and a pause that
// waits goes on waiting.
void CheckEndsByItself(Tab& tab, const std::function<void()>& stop, const bool waiting) {
  if (waiting) {
    CheckWord(tab.Ask(Operation::kPause, Tab::kTop, 0, kPause), "status", "ok");
  }
  std::size_t resumed = 0;
  tab.Do([&] { resumed = tab.page.Count("Debugger.resume"); });
  const std::size_t recorded = StopsRecorded(tab);
  tab.Script(stop);
  tab.Eventually(
      [&] { return tab.page.Count("Debugger.resume") == resumed + 1 && !tab.page.stopped; },
      "the other document runs again");
  Check(StopsRecorded(tab) == recorded + 1, "a stop that is told");
  tab.Do([] {
    // Of the stop and of its end.
    const auto& records = reb::NativeRequestStackWalk::records;
    const auto told = records.end() - 2;
    Check(told[0].type == reb::NativeProbeType::kDebuggerPaused &&
              told[1].type == reb::NativeProbeType::kDebuggerResumed,
          "two records of one stop");
    Check(told[0].tail[0] == reb::kNativeDebuggerPauseReasonOther &&
              told[1].tail[0] == reb::kNativeDebuggerPauseEndForeign,
          "records that name no reason of the selected document");
    // The first record is of its selection.
    Check(told[0].frame_id == told[1].frame_id && told[0].frame_id != records.front().frame_id,
          "records that name another document than the selected one");
  });
  const Reply state = tab.State();
  Check(state.Is("paused", false) && state.Null("pause"), "no stop of the selected document");
  Check(state.Null("lease") || state.Word("lease.state") == "released", "no lease of that stop");
  Check(state.Is("pause_pending", waiting), "a pause that is still to come, if one was asked for");
  if (waiting) {
    tab.Script([&] { tab.page.RunStatement(*tab.top); });
    CheckWord(tab.StoppedState(), "pause.reason", "pause");
    tab.Resume(Tab::kTop);
  }
}

// The one stop V8 tells of wherever it is. With a pause that waits it has two
// reasons.
void StopInAnotherDocument(Tab& tab) {
  tab.Select(Tab::kTop);
  for (const bool waiting : {false, true}) {
    CheckEndsByItself(tab, [&] { tab.page.Stop(*tab.child, kOutOfMemory); }, waiting);
  }
}

// The document is looked at here as well, whatever the message says.
void StopNobodyAskedAbout(Tab& tab) {
  tab.Select(Tab::kTop);
  for (const char* params :
       {kPlainStop, kNewScript, R"({"reason":"step","callFrames":[]})",
        R"({"reason":"other","hitBreakpoints":["bp-1"],"callFrames":[]})", "null"}) {
    for (const bool waiting : {false, true}) {
      CheckEndsByItself(tab, [&] { tab.page.StopUnasked(*tab.child, params); }, waiting);
    }
  }
}

// A script of `at` that runs until the case ends it.
class LongScript {
 public:
  LongScript(Tab& tab, Frame& at) : tab_(tab) {
    tab_.Script([this, &at] { tab_.page.RunScript(at, [this] { return over_.load(); }); });
    RunOn();
  }
  void RunOn() {
    std::size_t from = 0;
    tab_.Do([&] { from = tab_.page.statements; });
    tab_.Eventually([&] { return !tab_.page.stopped && tab_.page.statements > from + 100; },
                    "the script went on");
  }
  void End() {
    over_ = true;
    tab_.Eventually([] { return World::Get().page_running == 0; }, "the script ended");
  }

 private:
  Tab& tab_;
  std::atomic<bool> over_ = false;
};

// The thread is in the middle of a script, so a command reaches it by an
// interrupt or not at all.
void CommandsInTheMiddleOfAScript(Tab& tab) {
  tab.Select(Tab::kTop);
  LongScript script(tab, *tab.top);
  const Reply set = tab.Ask(Operation::kSetBreakpoint, Tab::kTop, 0,
                            R"({"action":"set_breakpoint","script_id":7,"line":3,"column":0,
                               "confirm_pause":true})");
  CheckWord(set, "status", "ok");
  const Reply state = tab.State();
  CheckWord(state, "renderer", "answering");
  Check(state.Is("paused", false) && state.Number("breakpoints.0.line") == 3,
        "a running page and its breakpoint");
  CheckWord(tab.Ask(Operation::kPause, Tab::kTop, 0, kPause), "status", "ok");
  // It stops right there, not after the script.
  CheckWord(tab.StoppedState(), "pause.reason", "pause");
  tab.Resume(Tab::kTop);
  script.RunOn();
  const Reply release =
      tab.Ask(Operation::kReleaseDocument, Tab::kTop, 0, R"({"action":"release_document"})");
  CheckWord(release, "status", "ok");
  script.RunOn();
  Check(tab.State().Null("document"), "no document");
  script.End();
}

// The pause lands in the middle of another document's script, which runs on.
void PauseInTheMiddleOfAnotherScript(Tab& tab) {
  tab.Select(Tab::kTop);
  LongScript script(tab, *tab.child);
  CheckWord(tab.Ask(Operation::kPause, Tab::kTop, 0, kPause), "status", "ok");
  script.RunOn();
  Check(tab.State().Is("pause_pending", true), "a pause that is still to come");
  script.End();
  Check(StopsRecorded(tab) == 0, "no record of a stop that is not one");
  tab.Script([&] { tab.page.RunStatement(*tab.top); });
  CheckWord(tab.StoppedState(), "pause.reason", "pause");
  tab.Resume(Tab::kTop);
}

Reply TakeBack(Tab& tab) {
  return tab.Ask(Operation::kResume, Tab::kTop, 0, R"({"action":"resume"})");
}

void PauseTakenBack(Tab& tab) {
  tab.Select(Tab::kTop);
  CheckWord(tab.Ask(Operation::kSetBreakpoint, Tab::kTop, 0,
                    R"({"action":"set_breakpoint","script_id":7,"line":3,"column":0,
                       "confirm_pause":true})"),
            "status", "ok");
  const Reply nothing = TakeBack(tab);
  CheckWord(nothing, "status", "not_paused");
  CheckWord(nothing, "reason", "The page is not paused, and no pause is waiting.");

  CheckWord(tab.Ask(Operation::kPause, Tab::kTop, 0, kPause), "status", "ok");
  // A lease names a stop, so the end of an old one takes nothing back.
  const Reply old = tab.Ask(Operation::kResume, Tab::kTop, 7, R"({"action":"resume"})");
  CheckWord(old, "status", "not_paused");
  Check(old.Word("reason").find("without a lease_id") != std::string::npos, "what does");
  Check(tab.State().Is("pause_pending", true), "a pause that is still to come");
  const Reply taken = TakeBack(tab);
  CheckWord(taken, "status", "ok");
  Check(!taken.resumed && !taken.paused, "a page that ran all the time");
  CheckWord(taken, "reason", "The waiting pause was taken back. The page had not stopped.");
  const Reply state = tab.State();
  Check(state.Is("pause_pending", false), "no pause to come");
  Check(state.Number("breakpoints.0.line") == 3, "the breakpoint is still there");
  tab.Do([&] {
    tab.page.RunStatement(*tab.child);
    tab.page.RunStatement(*tab.top);
    Check(tab.page.Count("Debugger.resume") == 0, "a page that nothing stopped");
  });

  // It is taken back while another document's stop has not ended yet.
  CheckWord(tab.Ask(Operation::kPause, Tab::kTop, 0, kPause), "status", "ok");
  tab.Do([] { World::Get().renderer_blocked = true; });
  std::future<Reply> late = tab.AskSoon(Operation::kResume, Tab::kTop, 0, R"({"action":"resume"})");
  tab.Eventually([] { return World::Get().Waiting(Queue::kInspector) != 0; },
                 "the command reached the renderer");
  tab.Do([&] {
    World::Get().renderer_blocked = false;
    tab.page.Stop(*tab.child, kOutOfMemory);
  });
  CheckWord(late.get(), "status", "ok");
  tab.Settle();
  tab.Script([&] { tab.page.RunStatement(*tab.top); });
  tab.Settle();
  Check(tab.State().Is("paused", false), "a page that nothing stops any more");

  tab.StopAt(*tab.top, kPlainStop);
  tab.StoppedState();
  const Reply stopped = TakeBack(tab);
  CheckWord(stopped, "status", "stale_lease");
  Check(stopped.paused, "a stop that only its lease ends");
  tab.Resume(Tab::kTop);
}

// A step that leaves the document goes on until it is back.
void StepThroughAnotherDocument(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.StopAt(*tab.top, kPlainStop);
  tab.StoppedState();
  CheckWord(tab.Ask(Operation::kStepInto, Tab::kTop, tab.Lease(), R"({"action":"step_into"})"),
            "status", "ok");
  tab.Eventually([&] { return !tab.page.stopped; }, "a step lets the page go");
  for (int round = 0; round < 3; ++round) {
    tab.Script([&] { tab.page.RunStatement(*tab.child); });
  }
  tab.Settle();
  Check(tab.State().Is("paused", false), "a step that is not over");
  tab.Script([&] { tab.page.RunStatement(*tab.top); });
  CheckWord(tab.StoppedState(), "pause.reason", "step");
  Check(StopsRecorded(tab) == 2, "the stop before the step and the one after it");
  tab.Resume(Tab::kTop);
}

void ReleaseOfAStopElsewhere(Tab& tab) {
  tab.Select(Tab::kTop);
  // The task that ends the stop is held back, as a busy thread holds it.
  std::future<Reply> release;
  tab.Do([] { World::Get().renderer_blocked = true; });
  release =
      tab.AskSoon(Operation::kReleaseDocument, Tab::kTop, 0, R"({"action":"release_document"})");
  tab.Eventually([] { return World::Get().Waiting(Queue::kInspector) != 0; },
                 "the release reached the renderer");
  tab.Do([&] {
    World::Get().renderer_blocked = false;
    tab.page.Stop(*tab.child, kOutOfMemory);
  });
  const Reply reply = release.get();
  CheckWord(reply, "status", "ok");
  Check(reply.resumed, "a release that says it let the page go");
}

void LeaseRunsOut(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.StopAt(*tab.top, kPlainStop);
  const std::uint64_t lease = std::stoull(tab.StoppedState().Word("lease.lease_id"));
  tab.Do([] { World::Get().Advance(reb::kNativeDebuggerPauseLeaseMs + 1); });
  tab.Eventually([&] { return !tab.page.stopped; }, "the deadline let the page go");
  CheckWord(tab.State(), "lease.state", "expired");
  const Reply late = tab.Ask(Operation::kResume, Tab::kTop, lease, R"({"action":"resume"})");
  CheckWord(late, "status", "not_paused");
  Check(!late.Word("reason").empty(), "a refusal that says why");
}

void IdleRunsOut(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.Do([] { World::Get().Advance(reb::kNativeDebuggerPauseIdleMs + 1); });
  tab.Settle();
  const Reply state = tab.State();
  CheckWord(state, "last_clear", "idle");
  Check(state.Null("document"), "no document");
}

// The observer pipe is another pipe than the answer's and can be slower. Why
// the authorization ended is still what the renderer said.
void ReasonThatComesLate(Tab& tab) {
  tab.Select(Tab::kTop);
  tab.Do([&] {
    World::Get().observer_held = true;
    tab.page.StoreForBack(*tab.top);
  });
  std::future<Reply> state = tab.AskSoon(Operation::kState, 0, 0, "");
  std::this_thread::sleep_for(std::chrono::milliseconds(50));
  tab.Do([] { World::Get().observer_held = false; });
  const Reply told = state.get();
  Check(told.arrived, "a state");
  CheckWord(told, "last_clear", "navigated");
}

void Breakpoints(Tab& tab) {
  tab.Select(Tab::kTop);
  const auto set = [&tab](const std::string& more) {
    return tab.Ask(Operation::kSetBreakpoint, Tab::kTop, 0,
                   R"({"action":"set_breakpoint","confirm_pause":true,)" + more + "}");
  };
  // V8's own words for what it does not take.
  tab.Do([&] {
    tab.page.answers["Debugger.setBreakpoint"] = [](const base::DictValue& params) {
      Check(params.FindBool("checkCondition") == true, "a condition V8 looks at first");
      return std::string(
          R"-("error":{"code":-32000,"message":"SyntaxError: Unexpected token ')'"})-");
    };
  });
  const Reply wrong = set(R"-("script_id":7,"line":3,"column":0,"condition":"a)")-");
  CheckWord(wrong, "status", "invalid_input");
  CheckWord(wrong, "reason", "SyntaxError: Unexpected token ')'");
  tab.Do([&] {
    tab.page.answers["Debugger.setBreakpoint"] = [](const base::DictValue&) {
      return std::string(R"("error":{"code":-32000,"message":"Could not resolve breakpoint"})");
    };
  });
  const Reply nowhere = set(R"("script_id":9999,"line":3,"column":0)");
  Check(nowhere.Word("reason").find("no script with that id") != std::string::npos,
        "a refusal in words a reader knows");
  tab.Do([&] { tab.page.answers.erase("Debugger.setBreakpoint"); });
  CheckWord(set(R"("line":3,"column":0)"), "reason", "Name one of script_id and url.");
  const Reply long_url = set(R"("line":3,"column":0,"url":")" + std::string(2049, 'u') + R"(")");
  CheckWord(long_url, "status", "invalid_input");
  Check(long_url.Word("reason").find("2048 bytes") != std::string::npos, "the bound in words");

  // One for a script that has not loaded yet.
  const Reply later = set(R"("url":"http:\/\/127.0.0.1\/late.js","line":3,"column":0)");
  CheckWord(later, "status", "ok");
  Check(later.Is("breakpoint.resolved", false), "a breakpoint that is not bound yet");
  CheckWord(later, "breakpoint.url", "http://127.0.0.1/late.js");
  tab.Do([&] {
    tab.page.Tell("Debugger.breakpointResolved",
                  R"({"breakpointId":"bp-1","location":{"scriptId":"12","lineNumber":4,
                      "columnNumber":6}})");
    tab.page.Tell("Debugger.breakpointConditionFailed",
                  R"({"breakpointId":"bp-1","message":"ReferenceError: a\ud800 is not defined"})");
  });
  const Reply state = tab.State();
  Check(state.Is("breakpoints.0.resolved", true), "a breakpoint that bound");
  Check(state.Number("breakpoints.0.script_id") == 12, "the script it bound in");
  Check(state.Number("breakpoints.0.line") == 5, "the line it bound at");
  CheckWord(state, "breakpoints.0.condition_error", "ReferenceError: a\xEF\xBF\xBD is not defined");
  tab.StopAt(*tab.top, R"({"reason":"other","hitBreakpoints":["bp-1"],"callFrames":[]})");
  const Reply stopped = tab.StoppedState();
  CheckWord(stopped, "pause.reason", "breakpoint");
  CheckWord(stopped, "pause.breakpoint_id", later.Word("breakpoint.breakpoint_id"));
  Check(stopped.Number("breakpoints.0.hits") == 1, "a counted hit");
  tab.Resume(Tab::kTop);
}

void RefusalsSayWhy(Tab& tab) {
  const auto refused = [](const Reply& reply, const std::string_view status) {
    CheckWord(reply, "status", status);
    Check(!reply.resumed && reply.Word("reason").size() > 10 && reply.Word("reason") != "(no text)",
          "a refusal that says why");
  };
  refused(tab.Ask(Operation::kPause, Tab::kTop, 0, kPause), "not_authorized");
  refused(tab.Ask(Operation::kSelectDocument, 999, 0,
                  R"({"action":"select_document","confirm_pause":true})"),
          "stale_document");
  tab.Select(Tab::kTop);
  refused(tab.Ask(Operation::kPause, Tab::kChild, 0, kPause), "not_authorized");
  refused(tab.Ask(Operation::kPause, Tab::kTop, 0, R"({"action":"pause"})"), "invalid_input");
  refused(tab.Ask(Operation::kPause, Tab::kTop, 0, "{"), "malformed");
  refused(tab.Ask(Operation::kResume, Tab::kTop, 1, R"({"action":"resume"})"), "not_paused");
  refused(tab.Ask(Operation::kRemoveBreakpoint, Tab::kTop, 0,
                  R"({"action":"remove_breakpoint","breakpoint_id":"5"})"),
          "unknown_breakpoint");
  tab.StopAt(*tab.top, kPlainStop);
  tab.StoppedState();
  refused(tab.Ask(Operation::kResume, Tab::kTop, 77, R"({"action":"resume"})"), "stale_lease");
  refused(tab.Properties(Tab::kTop, "4096"), "unknown_object");
  Check(tab.State().Is("paused", true), "a page that no refusal let go");
  tab.Resume(Tab::kTop);
}

void SelectedAgainChangesNothing(Tab& tab) {
  tab.Select(Tab::kTop);
  std::size_t records = 0;
  tab.Do([&] { records = reb::NativeRequestStackWalk::records.size(); });
  tab.Select(Tab::kTop);
  tab.Do([&] {
    Check(records == reb::NativeRequestStackWalk::records.size(),
          "no second record of one authorization");
    Check(tab.page.Count("Debugger.enable") == 1, "no second session");
  });
}

}  // namespace

void AddStopCases(std::vector<Case>& cases) {
  cases.insert(
      cases.end(),
      {{"a stop whose message cannot be read", StopThatCannotBeRead},
       {"a stop without parameters", StopWithoutParams},
       {"a stop with lone surrogates", StopWithLoneSurrogates},
       {"a stop for a reason of V8's own", StopForAReasonOfV8s},
       {"a stop with several reasons", StopWithSeveralReasons},
       {"async frames", AsyncFrames},
       {"the state of a busy page", StateOfABusyPage},
       {"a state read beside a command that waits",
        [](Tab& tab) { StateBesideCommandsThatWait(tab, 1); }},
       {"a state read beside many commands that wait",
        [](Tab& tab) { StateBesideCommandsThatWait(tab, 12); }},
       {"the state of a stopped page that does not answer", StateOfAStoppedPageThatDoesNotAnswer},
       {"a command that comes too late", CommandThatComesTooLate},
       {"a pause is not used up by another document", PauseIsNotUsedUpByAnotherDocument},
       {"nothing stops another document", NothingStopsAnotherDocument},
       {"a stop in another document", StopInAnotherDocument},
       {"a stop in another document that V8 did not ask about", StopNobodyAskedAbout},
       {"commands in the middle of a script", CommandsInTheMiddleOfAScript},
       {"a pause in the middle of another script", PauseInTheMiddleOfAnotherScript},
       {"a pause that is taken back", PauseTakenBack},
       {"a step through another document", StepThroughAnotherDocument},
       {"a release of a stop in another document", ReleaseOfAStopElsewhere},
       {"a lease that runs out", LeaseRunsOut},
       {"an authorization that goes idle", IdleRunsOut},
       {"a reason that comes late", ReasonThatComesLate},
       {"breakpoints", Breakpoints},
       {"refusals say why", RefusalsSayWhy},
       {"the same document selected twice", SelectedAgainChangesNothing}});
}

}  // namespace stand_in
