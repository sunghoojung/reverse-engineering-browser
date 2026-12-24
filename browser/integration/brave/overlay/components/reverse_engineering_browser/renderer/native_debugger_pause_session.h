// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_DEBUGGER_PAUSE_SESSION_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_DEBUGGER_PAUSE_SESSION_H_

#include <array>
#include <cstdint>
#include <string>
#include <string_view>
#include <vector>

#include "base/functional/callback.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/ref_counted.h"
#include "base/time/time.h"
#include "base/values.h"
#include "brave/components/reverse_engineering_browser/common/native_debugger_pause.h"
#include "brave/components/reverse_engineering_browser/common/native_debugger_pause_reply.h"
#include "brave/components/reverse_engineering_browser/renderer/native_debugger_inspector.h"
#include "brave/components/reverse_engineering_browser/renderer/native_debugger_values.h"

namespace blink {
class WebLocalFrame;
}

namespace reb {

// One authorized document's pausing debugger, on the renderer main thread.
// It turns this contract's commands into inspector protocol messages and
// their replies back out, so no protocol message ever leaves the renderer.
// See protocol/native-debugger-pause-v1.md.
class NativeDebuggerPauseSession final : public NativeDebuggerInspector::Listener,
                                         public base::RefCounted<NativeDebuggerPauseSession> {
 public:
  struct Result {
    NativeDebuggerPauseStatus status = NativeDebuggerPauseStatus::kOk;
    bool paused = false;
    bool resumed = false;
    // This contract's JSON reply body, already bounded. Never empty: a
    // refusal says which action it refused, so the backend never has to
    // report an outcome it was told.
    std::string body;
  };

  // What the browser is told, so its deadline starts at the pause and it can
  // answer a state read while this renderer cannot. Every callback is bound
  // to the agent's weak pointer, so one that outlives the agent does nothing
  // instead of reaching a destroyed Mojo remote.
  struct Observer {
    Observer();
    Observer(Observer&&) noexcept;
    ~Observer();

    base::RepeatingCallback<void(std::uint64_t lease,
                                 std::uint8_t reason,
                                 std::uint64_t breakpoint,
                                 std::uint32_t frames,
                                 std::uint32_t async_frames,
                                 bool truncated)>
        paused;
    base::RepeatingCallback<void(std::uint64_t lease, std::uint8_t end, std::uint32_t paused_ms)>
        resumed;
    base::RepeatingCallback<void(std::uint8_t reason, std::uint32_t dropped)> cleared;
    // The whole state but the call frames, after every change of it.
    base::RepeatingCallback<void(const std::string& state)> state;
    // Posts a task to this frame's main thread that runs even while it is
    // inside the nested pause loop. Ending a stop from inside the pause
    // notification is not possible: V8 enters that loop afterwards whatever
    // the notification did, and a quit requested before the loop starts is
    // lost.
    base::RepeatingCallback<void(base::OnceClosure)> post;
  };

  // `target_id` is the browser's identity for this document and `replaced` the
  // one whose authorization this one ended, or 0; the renderer only echoes
  // them, so the two sides cannot disagree about which document is authorized.
  NativeDebuggerPauseSession(blink::WebLocalFrame* frame,
                             std::uint64_t target_id,
                             std::uint64_t replaced,
                             Observer observer);
  NativeDebuggerPauseSession(const NativeDebuggerPauseSession&) = delete;
  NativeDebuggerPauseSession& operator=(const NativeDebuggerPauseSession&) = delete;

  // `command` is the action object the backend validated, or empty for the
  // state read and the browser's own deadline operations.
  [[nodiscard]] Result Command(NativeDebuggerPauseOperation operation,
                               std::uint64_t lease_id,
                               const std::string& command);

  // The authorization ends, for every reason there is and once. A stopped page
  // is let go first, then every breakpoint goes with the inspector session,
  // and the browser is told. The frame must still be whole: letting the page
  // go reaches its scheduler. May run from inside script this session is
  // evaluating.
  void Clear(std::uint8_t reason);

  [[nodiscard]] NativeDebuggerPauseStanding standing() const;

 private:
  friend class base::RefCounted<NativeDebuggerPauseSession>;
  ~NativeDebuggerPauseSession() override;

  struct Breakpoint {
    Breakpoint();
    Breakpoint(Breakpoint&&) noexcept;
    Breakpoint& operator=(Breakpoint&&) noexcept;
    ~Breakpoint();

    std::uint64_t id = 0;
    std::string inspector_id;
    // Set instead of a script id for a breakpoint in every script of that URL,
    // the ones that have not loaded yet included.
    std::string url;
    std::uint32_t script_id = 0;
    std::uint32_t line = 0;
    std::uint32_t column = 0;
    bool resolved = false;
    bool condition_set = false;
    bool logpoint = false;
    std::uint64_t hits = 0;
    // V8's text the first time the condition threw.
    std::string condition_error;
  };

  // A stop in another document of the same context group that V8 tells of all
  // the same. Nothing of it is read: no frames, no values, and the selected
  // document is not paused, so no client command can name its lease. The lease
  // exists so that the browser's deadline covers the stop even if the task that
  // ends it never runs.
  struct ForeignStop {
    std::uint64_t lease = 0;
    // The document it is in, which its two records name.
    std::uint64_t frame_id = 0;
    base::TimeTicks started;
  };

  // NativeDebuggerInspector::Listener:
  void OnInspectorEvent(std::string_view method, const base::DictValue* params) override;
  // Only the selected document is authorized, so V8 stops nowhere else for this
  // session, and a pause or a step waits until that document runs.
  bool AcceptsPauseIn(const blink::WebLocalFrame* frame) const override;
  // The selected document goes with `leaving`, its own frame or one around it.
  // A stop ends here at the latest: the browser lets a stopped page go before it
  // replaces it, but cannot when the stop has only just begun, or when script in
  // another process, or in an evaluation of ours, removes the frame. A page that
  // runs keeps its breakpoints, and stops at one in its goodbyes too.
  void WillUnload(const blink::WebLocalFrame* leaving) override;

  void OnPaused(const base::DictValue* params);
  void OnForeignPause(const blink::WebLocalFrame* frame);
  void OnResumed();
  void OnBreakpointResolved(const base::DictValue& params);
  void OnConditionFailed(const base::DictValue& params);
  // Lets the page run with `method` and tells the browser the pause is over.
  // The inspector unwinds its nested loop after the command returns, so a
  // reply says the page resumed and carries no new pause.
  void EndStop(std::string_view method, std::uint8_t end, const char* lease_state);
  void EndForeignStop(std::uint64_t lease);
  void ForgetStop();
  void ReportResumed(std::uint64_t lease,
                     std::uint8_t end,
                     base::TimeTicks started,
                     std::uint64_t frame_id);

  Result State();
  Result Select();
  Result SetBreakpoint(const base::DictValue& command);
  Result RemoveBreakpoint(const base::DictValue& command);
  Result PauseOnExceptions(const base::DictValue& command);
  Result Step(NativeDebuggerPauseOperation operation, std::uint64_t lease_id);
  // The browser's expire-lease and release-idle operations, which never
  // cross the socket.
  Result RunDeadline(NativeDebuggerPauseOperation operation, std::uint64_t lease_id);
  // A `resume` that names no lease: there is no stop to name, only a pause that
  // was asked for and has not stopped the page. Breakpoints stay.
  Result TakePauseBack(std::string_view action);
  Result EndLease(std::uint64_t lease_id, bool deadline);
  Result Evaluate(std::uint64_t lease_id, const base::DictValue& command);
  Result Properties(std::uint64_t lease_id, const base::DictValue& command);

  Result Reply(NativeDebuggerPauseStatus status,
               std::string_view action,
               bool resumed,
               base::DictValue extra);
  Result Refuse(NativeDebuggerPauseStatus status, std::string_view action, std::string_view reason);
  // Refuses a command whose pause or lease is not the current one.
  [[nodiscard]] bool HoldsLease(std::uint64_t lease_id, std::string_view action, Result& refusal);
  void PushState();
  base::DictValue BreakpointBody(const Breakpoint& breakpoint) const;
  // Without `include_frames` the pause leaves its call stack out and says so.
  base::DictValue StateBody(bool include_frames) const;
  base::DictValue PauseBody(bool include_frames) const;
  base::DictValue LeaseBody() const;
  void EmitRecord(std::uint8_t record,
                  const std::array<std::uint8_t, 48>& tail,
                  std::uint64_t frame_id) const;

  // Null once the authorization has ended.
  base::raw_ptr<blink::WebLocalFrame> frame_;
  // The selected document's own frame, so a record names it even when no V8
  // context is entered and the broker would otherwise refuse the record.
  const std::uint64_t frame_id_;
  const bool child_;
  const std::uint64_t target_id_;
  const std::uint64_t replaced_;
  const Observer observer_;
  NativeDebuggerInspector inspector_{this};
  NativeDebuggerValues values_{inspector_};
  bool attached_ = false;
  // Set by the first Clear. Nothing is reported twice.
  bool cleared_ = false;
  std::uint8_t last_clear_ = kNativeDebuggerPauseClearNone;
  std::string exceptions_ = "none";
  std::vector<Breakpoint> breakpoints_;
  std::uint64_t next_breakpoint_ = 1;

  std::uint64_t lease_ = 0;
  std::uint64_t next_lease_ = 1;
  std::string lease_state_;
  base::TimeTicks lease_started_;

  bool paused_ = false;
  NativeDebuggerStop stop_;
  std::uint64_t stop_breakpoint_ = 0;
  ForeignStop foreign_;
  // True from a `pause` until the selected document stops, so V8's reason
  // "other" with no breakpoint can be told from the page's own `debugger;`.
  bool pause_requested_ = false;

  // A deadline operation that arrived while a call was on the stack. It runs
  // when that call returns rather than being dropped, because dropping it
  // would leave a page paused past its deadline.
  NativeDebuggerPauseOperation pending_deadline_ = NativeDebuggerPauseOperation::kState;
  std::uint64_t pending_deadline_lease_ = 0;
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_DEBUGGER_PAUSE_SESSION_H_
