// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/renderer/native_debugger_pause_session.h"

#include <algorithm>
#include <array>
#include <optional>
#include <utility>

#include "base/functional/bind.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/strings/string_number_conversions.h"
#include "brave/components/reverse_engineering_browser/common/native_inspector_text.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"
#include "brave/components/reverse_engineering_browser/renderer/native_debugger_observation.h"
#include "brave/components/reverse_engineering_browser/renderer/native_request_stack.h"
#include "brave/components/reverse_engineering_browser/renderer/native_script_cookie_sink.h"
#include "third_party/blink/public/web/web_local_frame.h"

namespace reb {
namespace {

using Answer = NativeDebuggerInspector::Reply::Kind;
using Status = NativeDebuggerPauseStatus;

// The frame identity every renderer record carries, from the public frame
// token, exactly as the probe transport computes it.
std::uint64_t FrameIdOf(const blink::WebLocalFrame* frame) {
  if (!frame) {
    return 0;
  }
  // The token is held by value: binding a reference into the temporary the
  // getter returns would not extend its lifetime past this statement.
  const auto token = frame->GetLocalFrameToken();
  return NativeFrameIdOf(token.value().GetHighForSerialization(),
                         token.value().GetLowForSerialization());
}

std::string Decimal(const std::uint64_t value) {
  return base::NumberToString(value);
}

std::uint64_t ParseDecimal(const std::string* text) {
  std::uint64_t value = 0;
  return text && base::StringToUint64(*text, &value) ? value : 0;
}

std::uint32_t Number32(const base::DictValue& dict, std::string_view key) {
  const std::optional<int> value = dict.FindInt(key);
  return value && *value >= 0 ? static_cast<std::uint32_t>(*value) : 0;
}

base::Value DecimalOrNull(const std::uint64_t value) {
  return value == 0 ? base::Value() : base::Value(Decimal(value));
}

base::Value TextOrNull(const std::string& text) {
  return text.empty() ? base::Value() : base::Value(text);
}

// V8's own words, cut and with nothing left that a reader could not decode.
std::string Words(const std::string& marked) {
  return NativeShowMarked(marked, kNativeDebuggerPauseValueBytes).text;
}

void Put16(std::array<std::uint8_t, 48>& tail, const std::size_t at, const std::uint16_t value) {
  tail[at] = static_cast<std::uint8_t>(value);
  tail[at + 1] = static_cast<std::uint8_t>(value >> 8U);
}

void Put32(std::array<std::uint8_t, 48>& tail, const std::size_t at, const std::uint32_t value) {
  for (std::size_t index = 0; index < 4; ++index) {
    tail[at + index] = static_cast<std::uint8_t>(value >> (8U * index));
  }
}

void Put64(std::array<std::uint8_t, 48>& tail, const std::size_t at, const std::uint64_t value) {
  for (std::size_t index = 0; index < 8; ++index) {
    tail[at + index] = static_cast<std::uint8_t>(value >> (8U * index));
  }
}

}  // namespace

NativeDebuggerPauseSession::Observer::Observer() = default;
NativeDebuggerPauseSession::Observer::Observer(Observer&&) noexcept = default;
NativeDebuggerPauseSession::Observer::~Observer() = default;
NativeDebuggerPauseSession::Breakpoint::Breakpoint() = default;
NativeDebuggerPauseSession::Breakpoint::Breakpoint(Breakpoint&&) noexcept = default;
NativeDebuggerPauseSession::Breakpoint& NativeDebuggerPauseSession::Breakpoint::operator=(
    Breakpoint&&) noexcept = default;
NativeDebuggerPauseSession::Breakpoint::~Breakpoint() = default;

NativeDebuggerPauseSession::NativeDebuggerPauseSession(blink::WebLocalFrame* frame,
                                                       const std::uint64_t target_id,
                                                       const std::uint64_t replaced,
                                                       Observer observer)
    : frame_(frame),
      frame_id_(FrameIdOf(frame)),
      child_(frame && frame->Parent()),
      target_id_(target_id),
      replaced_(replaced),
      observer_(std::move(observer)) {}

NativeDebuggerPauseSession::~NativeDebuggerPauseSession() = default;

NativeDebuggerPauseStanding NativeDebuggerPauseSession::standing() const {
  return {.armed = attached_, .paused = paused_};
}

void NativeDebuggerPauseSession::Clear(const std::uint8_t reason) {
  if (cleared_) {
    return;
  }
  // First, so nothing below is done or reported twice when it reaches back
  // into this object.
  cleared_ = true;
  if (!inspector_.is_open()) {
    frame_ = nullptr;
    return;
  }
  if (paused_) {
    EndStop("Debugger.resume", kNativeDebuggerPauseEndCleared, "released");
  }
  EndForeignStop(foreign_.lease);
  inspector_.Close();
  frame_ = nullptr;
  attached_ = false;
  const auto dropped = static_cast<std::uint32_t>(breakpoints_.size());
  breakpoints_.clear();
  exceptions_ = "none";
  pause_requested_ = false;
  last_clear_ = reason;
  std::array<std::uint8_t, 48> tail{};
  tail[0] = 2;
  tail[1] = reason;
  Put32(tail, 4, dropped);
  EmitRecord(static_cast<std::uint8_t>(NativeProbeType::kDebuggerAttached), tail);
  observer_.cleared.Run(reason, dropped);
}

void NativeDebuggerPauseSession::EmitRecord(const std::uint8_t record,
                                            const std::array<std::uint8_t, 48>& tail) const {
  // The same walk the phase 1 observations use, so a pause record names the
  // same scripts a request stack would and shares their 128-byte layout. The
  // frame is this session's own document rather than whatever context happens
  // to be entered: attach, clear and breakpoint records are written with no
  // script running, and the broker refuses a record without a frame.
  NativeRequestStackWalk::RecordObservation(static_cast<NativeProbeType>(record), 0, 0, frame_id_,
                                            tail);
}

void NativeDebuggerPauseSession::PushState() {
  if (cleared_ || !attached_) {
    return;
  }
  observer_.state.Run(NativeDebuggerPauseJson(StateBody(false)));
}

// ---------------------------------------------------------------------------
// Inspector events
// ---------------------------------------------------------------------------

void NativeDebuggerPauseSession::OnInspectorEvent(const std::string_view method,
                                                  const base::DictValue* params) {
  if (cleared_) {
    return;
  }
  if (method == "Debugger.paused") {
    // An inspector session belongs to its local root's context group, so a
    // breakpoint, an exception or a page's own `debugger;` in another
    // same-process document of that group stops here too. Only the selected
    // document is authorized. V8 delivers this with the paused script's context
    // entered, which is the same identity every renderer record uses.
    const std::uint64_t stopped = FrameIdOf(blink::WebLocalFrame::FrameForCurrentContext());
    if (frame_id_ != 0 && stopped != 0 && stopped != frame_id_) {
      OnForeignPause(params);
    } else {
      OnPaused(params);
    }
  } else if (method == "Debugger.resumed") {
    OnResumed();
  } else if (method == "Debugger.breakpointResolved" && params) {
    OnBreakpointResolved(*params);
  } else if (method == "Debugger.breakpointConditionFailed" && params) {
    OnConditionFailed(*params);
  }
}

void NativeDebuggerPauseSession::OnPaused(const base::DictValue* params) {
  values_.objects().Clear();
  stop_ = values_.ReadStop(params, pause_requested_);
  pause_requested_ = false;
  stop_breakpoint_ = 0;
  for (Breakpoint& breakpoint : breakpoints_) {
    if (std::ranges::find(stop_.hits, breakpoint.inspector_id) == stop_.hits.end()) {
      continue;
    }
    ++breakpoint.hits;
    if (stop_breakpoint_ == 0) {
      stop_breakpoint_ = breakpoint.id;
      stop_.reason = kNativeDebuggerPauseReasonBreakpoint;
    }
  }
  paused_ = true;
  lease_ = next_lease_++;
  lease_state_ = "active";
  lease_started_ = base::TimeTicks::Now();

  const bool truncated = stop_.frames_total > stop_.frames.size();
  const auto async_frames = static_cast<std::uint32_t>(
      std::min<std::size_t>(stop_.async_frames.size(), kNativeDebuggerPauseAsyncFrameLimit));
  std::array<std::uint8_t, 48> tail{};
  tail[0] = stop_.reason;
  tail[1] = truncated ? kNativeDebuggerPauseFramesTruncated : 0;
  Put16(tail, 2, static_cast<std::uint16_t>(stop_.frames.size()));
  Put16(tail, 4, static_cast<std::uint16_t>(async_frames));
  Put64(tail, 8, lease_);
  Put32(tail, 16, static_cast<std::uint32_t>(stop_breakpoint_));
  EmitRecord(static_cast<std::uint8_t>(NativeProbeType::kDebuggerPaused), tail);

  // Before the main thread enters the nested loop: the browser's deadline
  // starts at the pause, not when a client first asks about it.
  PushState();
  observer_.paused.Run(lease_, stop_.reason, stop_breakpoint_,
                       static_cast<std::uint32_t>(stop_.frames.size()), async_frames, truncated);
}

void NativeDebuggerPauseSession::OnForeignPause(const base::DictValue* params) {
  if (foreign_.lease != 0) {
    return;
  }
  const std::string reason = params ? NativeDebuggerWord(*params, "reason") : std::string();
  foreign_ = {.lease = next_lease_++, .step = reason == "step", .started = base::TimeTicks::Now()};
  // A `pause` stops at the next statement anywhere in the context group, so
  // one asked for the selected document can land here. V8 calls that "other",
  // as it does a page's own `debugger;`; this session's request tells the two
  // apart, as it does for a stop of the selected document.
  const std::uint8_t code = !params ? kNativeDebuggerPauseReasonOther
                            : reason == "exception" || reason == "promiseRejection"
                                ? kNativeDebuggerPauseReasonException
                            : foreign_.step    ? kNativeDebuggerPauseReasonStep
                            : pause_requested_ ? kNativeDebuggerPauseReasonPause
                                               : kNativeDebuggerPauseReasonDebuggerStatement;
  std::array<std::uint8_t, 48> stopped{};
  stopped[0] = code;
  Put64(stopped, 8, foreign_.lease);
  EmitRecord(static_cast<std::uint8_t>(NativeProbeType::kDebuggerPaused), stopped);
  PushState();
  observer_.paused.Run(foreign_.lease, code, 0, 0, 0, false);
  // Resuming from inside this notification would be lost: V8 enters
  // `runMessageLoopOnPause` after it returns whatever happened here, and a
  // quit asked for before that loop starts does nothing. The resume is posted
  // instead, on the task queue that runs while the thread is stopped.
  observer_.post.Run(base::BindOnce(&NativeDebuggerPauseSession::EndForeignStop,
                                    base::RetainedRef(this), foreign_.lease));
}

void NativeDebuggerPauseSession::EndForeignStop(const std::uint64_t lease) {
  if (lease == 0 || foreign_.lease != lease || !inspector_.is_open()) {
    return;
  }
  const ForeignStop stop = std::exchange(foreign_, ForeignStop());
  base::DictValue release;
  release.Set("objectGroup", kNativeDebuggerPauseObjectGroup);
  inspector_.Send("Runtime.releaseObjectGroup", std::move(release));
  // A step that walked into the other document goes on until it is back, which
  // is what a researcher stepping through their own document asked for.
  inspector_.Send(stop.step && !cleared_ ? "Debugger.stepOut" : "Debugger.resume");
  ReportResumed(stop.lease, kNativeDebuggerPauseEndForeign, stop.started);
  if (pause_requested_ && !cleared_) {
    // That stop used V8's one pause request up. Asked again here, it would
    // stop at the very next statement of the same script, over and over; after
    // that script it stops at the next one, until that is the selected
    // document's.
    observer_.post_after_script.Run(
        base::BindOnce(&NativeDebuggerPauseSession::PauseAgain, base::RetainedRef(this)));
  }
  PushState();
}

void NativeDebuggerPauseSession::PauseAgain() {
  if (pause_requested_ && !cleared_ && !paused_ && foreign_.lease == 0) {
    inspector_.Send("Debugger.pause");
  }
}

void NativeDebuggerPauseSession::OnResumed() {
  if (!paused_) {
    // Every resume this session asked for has already reported itself.
    return;
  }
  // Something else continued the page, a DevTools window on the same isolate
  // for instance, so the browser is told now: otherwise its deadline would keep
  // running against a page that is no longer stopped, and this pause's values
  // would stay held.
  const std::uint64_t lease = lease_;
  ForgetStop();
  lease_state_ = "released";
  base::DictValue release;
  release.Set("objectGroup", kNativeDebuggerPauseObjectGroup);
  inspector_.Send("Runtime.releaseObjectGroup", std::move(release));
  ReportResumed(lease, kNativeDebuggerPauseEndElsewhere, lease_started_);
  PushState();
}

void NativeDebuggerPauseSession::OnBreakpointResolved(const base::DictValue& params) {
  const std::string id = NativeDebuggerWord(params, "breakpointId");
  const base::DictValue* location = params.FindDict("location");
  for (Breakpoint& breakpoint : breakpoints_) {
    if (breakpoint.inspector_id != id || breakpoint.resolved || !location) {
      continue;
    }
    // The first script it bound in. A URL can name several, and the breakpoint
    // is set in each.
    base::StringToUint(NativeDebuggerWord(*location, "scriptId"), &breakpoint.script_id);
    breakpoint.line = Number32(*location, "lineNumber") + 1;
    breakpoint.column = Number32(*location, "columnNumber");
    breakpoint.resolved = true;
    PushState();
  }
}

void NativeDebuggerPauseSession::OnConditionFailed(const base::DictValue& params) {
  const std::string id = NativeDebuggerWord(params, "breakpointId");
  for (Breakpoint& breakpoint : breakpoints_) {
    if (breakpoint.inspector_id == id) {
      breakpoint.condition_error =
          NativeShowMarked(NativeDebuggerWord(params, "message"), kNativeDebuggerPauseErrorBytes)
              .text;
      PushState();
    }
  }
}

// ---------------------------------------------------------------------------
// Ending a stop
// ---------------------------------------------------------------------------

void NativeDebuggerPauseSession::ForgetStop() {
  paused_ = false;
  stop_ = NativeDebuggerStop();
  stop_breakpoint_ = 0;
  values_.objects().Clear();
}

void NativeDebuggerPauseSession::ReportResumed(const std::uint64_t lease,
                                               const std::uint8_t end,
                                               const base::TimeTicks started) {
  const auto paused_ms = static_cast<std::uint32_t>(std::clamp<std::int64_t>(
      (base::TimeTicks::Now() - started).InMilliseconds(), 0, kNativeDebuggerPauseLeaseMs));
  std::array<std::uint8_t, 48> tail{};
  tail[0] = end;
  Put32(tail, 4, paused_ms);
  Put64(tail, 8, lease);
  EmitRecord(static_cast<std::uint8_t>(NativeProbeType::kDebuggerResumed), tail);
  observer_.resumed.Run(lease, end, paused_ms);
}

void NativeDebuggerPauseSession::EndStop(const std::string_view method,
                                         const std::uint8_t end,
                                         const char* lease_state) {
  const std::uint64_t lease = lease_;
  // Before the commands below, so a `Debugger.resumed` that arrives inside
  // them finds nothing left to report.
  ForgetStop();
  lease_state_ = lease_state;
  // Values live only while the pause does, so the whole group goes now.
  base::DictValue release;
  release.Set("objectGroup", kNativeDebuggerPauseObjectGroup);
  inspector_.Send("Runtime.releaseObjectGroup", std::move(release));
  inspector_.Send(method);
  ReportResumed(lease, end, lease_started_);
  PushState();
}

NativeDebuggerPauseSession::Result NativeDebuggerPauseSession::RunDeadline(
    const NativeDebuggerPauseOperation operation,
    const std::uint64_t lease_id) {
  if (operation == NativeDebuggerPauseOperation::kExpireLease) {
    // A stop in another document of the group is the browser's to end too:
    // its lease is the only deadline covering that stop.
    if (foreign_.lease != 0 && foreign_.lease == lease_id) {
      EndForeignStop(lease_id);
      return Reply(Status::kOk, "expire_lease", true, base::DictValue());
    }
    return EndLease(lease_id, true);
  }
  const bool was_stopped = paused_ || foreign_.lease != 0;
  Clear(kNativeDebuggerPauseClearIdle);
  return Reply(Status::kOk, "release_idle", was_stopped, base::DictValue());
}

// ---------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------

base::DictValue NativeDebuggerPauseSession::LeaseBody() const {
  base::DictValue lease;
  lease.Set("lease_id", Decimal(lease_));
  lease.Set("state", lease_state_);
  std::int64_t remaining = 0;
  if (lease_state_ == "active") {
    remaining = std::clamp<std::int64_t>(
        kNativeDebuggerPauseLeaseMs - (base::TimeTicks::Now() - lease_started_).InMilliseconds(), 0,
        kNativeDebuggerPauseLeaseMs);
  }
  lease.Set("expires_in_ms", static_cast<int>(remaining));
  return lease;
}

base::DictValue NativeDebuggerPauseSession::PauseBody(const bool include_frames) const {
  base::DictValue pause;
  pause.Set("reason", NativeDebuggerPauseReasonName(stop_.reason));
  pause.Set("note", TextOrNull(stop_.note));
  pause.Set("breakpoint_id", DecimalOrNull(stop_breakpoint_));
  pause.Set("lease_id", Decimal(lease_));
  pause.Set("frames_recorded", static_cast<int>(stop_.frames.size()));
  pause.Set("frames_truncated", stop_.frames_total > stop_.frames.size());
  const std::size_t shown = include_frames ? stop_.frames_that_fit : 0;
  pause.Set("frames_omitted", shown < stop_.frames.size());
  base::ListValue frames;
  for (std::size_t index = 0; index < shown; ++index) {
    frames.Append(stop_.frames[index].Clone());
  }
  pause.Set("frames", std::move(frames));
  pause.Set("async_frames", static_cast<int>(stop_.async_frames.size()));
  pause.Set("async_truncated", stop_.async_truncated);
  pause.Set("async_stack", include_frames ? stop_.async_frames.Clone() : base::ListValue());
  pause.Set("exception", stop_.exception.Clone());
  return pause;
}

base::DictValue NativeDebuggerPauseSession::BreakpointBody(const Breakpoint& breakpoint) const {
  base::DictValue row;
  row.Set("breakpoint_id", Decimal(breakpoint.id));
  row.Set("kind", breakpoint.logpoint        ? "logpoint"
                  : breakpoint.condition_set ? "conditional"
                                             : "line");
  row.Set("resolved", breakpoint.resolved);
  row.Set("hits", static_cast<double>(breakpoint.hits));
  row.Set("url", TextOrNull(breakpoint.url));
  row.Set("script_id", static_cast<int>(breakpoint.script_id));
  row.Set("line", static_cast<int>(breakpoint.line));
  row.Set("column", static_cast<int>(breakpoint.column));
  row.Set("condition_set", breakpoint.condition_set);
  row.Set("condition_error", TextOrNull(breakpoint.condition_error));
  row.Set("logpoint", breakpoint.logpoint);
  return row;
}

base::DictValue NativeDebuggerPauseSession::StateBody(const bool include_frames) const {
  base::DictValue state;
  state.Set("action", "state");
  state.Set("status", "ok");
  state.Set("resumed", false);
  state.Set("renderer", "answering");
  state.Set("active_indication",
            attached_ ? base::Value(kNativeDebuggerPauseActiveIndication) : base::Value());
  // The page can always tell, so this says which mode is in force rather
  // than claiming the debugger only stops where it was asked to.
  state.Set("quiet_mode", NativeDebuggerPauseQuietMode());
  if (attached_) {
    base::DictValue document;
    document.Set("target_id", Decimal(target_id_));
    document.Set("frame", child_ ? "child" : "top");
    state.Set("document", std::move(document));
  } else {
    state.Set("document", base::Value());
  }
  state.Set("replaced_document", attached_ ? DecimalOrNull(replaced_) : base::Value());
  state.Set("last_clear", last_clear_ == kNativeDebuggerPauseClearNone
                              ? base::Value()
                              : base::Value(NativeDebuggerPauseClearName(last_clear_)));
  state.Set("exceptions", exceptions_);
  base::ListValue rows;
  for (const Breakpoint& breakpoint : breakpoints_) {
    rows.Append(BreakpointBody(breakpoint));
  }
  state.Set("breakpoints", std::move(rows));
  state.Set("lease", lease_ == 0 ? base::Value() : base::Value(LeaseBody()));
  state.Set("pause_pending", pause_requested_);
  state.Set("stopped_elsewhere", foreign_.lease != 0);
  state.Set("paused", paused_);
  state.Set("pause", paused_ ? base::Value(PauseBody(include_frames)) : base::Value());
  return state;
}

NativeDebuggerPauseSession::Result NativeDebuggerPauseSession::Reply(
    const NativeDebuggerPauseStatus status,
    const std::string_view action,
    const bool resumed,
    base::DictValue extra) {
  base::DictValue body = std::move(extra);
  body.Set("action", action);
  body.Set("status", NativeDebuggerPauseStatusName(status));
  // Every result says whether the debugger is on this document, so a client
  // that only ever sends commands still carries the notice.
  body.Set("active_indication",
           attached_ ? base::Value(kNativeDebuggerPauseActiveIndication) : base::Value());
  body.Set("paused", paused_);
  body.Set("resumed", resumed);
  body.Set("lease", lease_ == 0 ? base::Value() : base::Value(LeaseBody()));
  for (const char* field : {"reason", "pause", "breakpoint", "value", "properties"}) {
    if (!body.contains(field)) {
      body.Set(field, base::Value());
    }
  }
  std::string encoded = NativeDebuggerPauseJson(body);
  if (encoded.size() > kNativeDebuggerPauseReplyLimit) {
    // The bounds on rows and texts keep every reply below this. One that is not
    // is refused by name, never cut into something a reader would believe.
    return {.status = Status::kLimit,
            .paused = paused_,
            .resumed = false,
            .body = NativeDebuggerPauseRefusal(Status::kLimit, action, standing(),
                                               "The answer is too long to send.")};
  }
  return {.status = status, .paused = paused_, .resumed = resumed, .body = std::move(encoded)};
}

NativeDebuggerPauseSession::Result NativeDebuggerPauseSession::Refuse(
    const NativeDebuggerPauseStatus status,
    const std::string_view action,
    const std::string_view reason) {
  base::DictValue extra;
  extra.Set("reason", reason);
  return Reply(status, action, false, std::move(extra));
}

bool NativeDebuggerPauseSession::HoldsLease(const std::uint64_t lease_id,
                                            const std::string_view action,
                                            Result& refusal) {
  if (!paused_) {
    refusal =
        Refuse(Status::kNotPaused, action,
               pause_requested_ ? "The page is not paused. A pause is waiting: resume without "
                                  "a lease_id takes it back."
                                : "The page is not paused.");
    return false;
  }
  if (lease_id != lease_) {
    refusal = Refuse(Status::kStaleLease, action,
                     "That lease has ended. The page is paused again under another one.");
    return false;
  }
  return true;
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

NativeDebuggerPauseSession::Result NativeDebuggerPauseSession::Command(
    const NativeDebuggerPauseOperation operation,
    const std::uint64_t lease_id,
    const std::string& command) {
  // Page script can destroy this frame from inside an evaluation, which
  // deletes the agent and drops its reference to this session. One reference
  // held here keeps the object, its inspector session and its channel alive
  // until this command has finished with them.
  const scoped_refptr<NativeDebuggerPauseSession> alive(this);
  if (operation == NativeDebuggerPauseOperation::kState) {
    return State();
  }
  // The browser's own deadline operations. One that arrives while a call is on
  // the stack is remembered and run when that call returns: dropping it would
  // leave a page paused past its deadline, which is the one thing the deadline
  // exists to prevent.
  if (operation == NativeDebuggerPauseOperation::kExpireLease ||
      operation == NativeDebuggerPauseOperation::kReleaseIdle) {
    if (inspector_.is_calling()) {
      pending_deadline_ = operation;
      pending_deadline_lease_ = lease_id;
      return Refuse(Status::kBusy, NativeDebuggerPauseOperationName(operation),
                    "Another command is running. This one runs when it returns.");
    }
    return RunDeadline(operation, lease_id);
  }
  const std::string action = NativeDebuggerPauseActionOf(command, operation);
  // A command that arrived while this session is dispatching another ran
  // nothing. The pinned V8 postpones interrupts inside a DebugScope, so this
  // cannot happen during a paused evaluation; it stays as a guard that fails
  // closed rather than overwriting the call being waited for.
  if (inspector_.is_calling()) {
    return Refuse(Status::kBusy, action, "Another command is running. Nothing ran.");
  }
  const std::optional<base::DictValue> parsed =
      base::JSONReader::ReadDict(command, base::JSON_PARSE_RFC);
  if (!parsed) {
    return Refuse(Status::kMalformed, action, "The command is not JSON.");
  }
  if (cleared_ || (operation != NativeDebuggerPauseOperation::kSelectDocument && !attached_)) {
    return Refuse(Status::kNotAuthorized, action, "The debugger is not on this document.");
  }
  // Every command that can make the page stop carries the same confirmation,
  // and the renderer fails closed on it as well as the backend.
  if (NativeDebuggerPauseNeedsConfirmation(operation) &&
      parsed->FindBool("confirm_pause") != true) {
    return Refuse(Status::kInvalidInput, action, "confirm_pause must be true.");
  }

  Result result;
  switch (operation) {
    case NativeDebuggerPauseOperation::kSelectDocument:
      result = Select();
      break;
    case NativeDebuggerPauseOperation::kReleaseDocument: {
      // Any stop this ends, one in another document included: that one held the
      // page's thread too.
      const bool was_stopped = paused_ || foreign_.lease != 0;
      Clear(kNativeDebuggerPauseClearReleased);
      result = Reply(Status::kOk, action, was_stopped, base::DictValue());
      break;
    }
    case NativeDebuggerPauseOperation::kSetBreakpoint:
      result = SetBreakpoint(*parsed);
      break;
    case NativeDebuggerPauseOperation::kRemoveBreakpoint:
      result = RemoveBreakpoint(*parsed);
      break;
    case NativeDebuggerPauseOperation::kPauseOnExceptions:
      result = PauseOnExceptions(*parsed);
      break;
    case NativeDebuggerPauseOperation::kPause:
      if (!paused_) {
        pause_requested_ = true;
        inspector_.Send("Debugger.pause");
        PushState();
      }
      result = Reply(Status::kOk, action, false, base::DictValue());
      break;
    case NativeDebuggerPauseOperation::kResume:
    case NativeDebuggerPauseOperation::kStepOver:
    case NativeDebuggerPauseOperation::kStepInto:
    case NativeDebuggerPauseOperation::kStepOut:
      result = Step(operation, lease_id);
      break;
    case NativeDebuggerPauseOperation::kReleaseLease:
      result = EndLease(lease_id, false);
      break;
    case NativeDebuggerPauseOperation::kEvaluateOnFrame:
      result = Evaluate(lease_id, *parsed);
      break;
    case NativeDebuggerPauseOperation::kGetProperties:
      result = Properties(lease_id, *parsed);
      break;
    default:
      result = Refuse(Status::kMalformed, action, "This browser has no such command.");
      break;
  }
  if (pending_deadline_ != NativeDebuggerPauseOperation::kState) {
    const NativeDebuggerPauseOperation deadline =
        std::exchange(pending_deadline_, NativeDebuggerPauseOperation::kState);
    if (!cleared_) {
      static_cast<void>(RunDeadline(deadline, pending_deadline_lease_));
    }
  }
  return result;
}

NativeDebuggerPauseSession::Result NativeDebuggerPauseSession::State() {
  std::string body = NativeDebuggerPauseJson(StateBody(true));
  if (body.size() > kNativeDebuggerPauseReplyLimit) {
    body = NativeDebuggerPauseJson(StateBody(false));
  }
  return {.status = Status::kOk, .paused = paused_, .resumed = false, .body = std::move(body)};
}

NativeDebuggerPauseSession::Result NativeDebuggerPauseSession::Select() {
  if (attached_) {
    // The document that is already selected. Everything about it stays.
    return Reply(Status::kOk, "select_document", false, base::DictValue());
  }
  if (!inspector_.Open(frame_)) {
    return Refuse(Status::kUnsupported, "select_document",
                  "This document has no debugger to attach to.");
  }
  // The text bound first, so nothing the next call answers with is longer.
  // Nothing is armed by enabling: breakpoints are only the ones asked for, and
  // a page's own debugger statements stay subject to quiet mode. The Runtime
  // domain is not enabled: its methods answer without it, and enabling it would
  // deliver every console message of the context group through this channel.
  base::DictValue text;
  text.Set("maxLength", static_cast<int>(kNativeDebuggerPauseTextUnits));
  base::DictValue depth;
  depth.Set("maxDepth", static_cast<int>(kNativeDebuggerPauseAsyncFrameLimit));
  if (!inspector_.Call("Runtime.setMaxTextLength", std::move(text)).ok() ||
      !inspector_.Call("Debugger.enable").ok() ||
      !inspector_.Call("Debugger.setAsyncCallStackDepth", std::move(depth)).ok()) {
    inspector_.Close();
    return Refuse(Status::kUnsupported, "select_document",
                  "V8 did not accept a debugger for this document.");
  }
  attached_ = true;
  std::array<std::uint8_t, 48> tail{};
  tail[0] = 1;
  EmitRecord(static_cast<std::uint8_t>(NativeProbeType::kDebuggerAttached), tail);
  // The browser answers a later state read from what it was told, so it is
  // told that this document is armed and nothing has ended.
  observer_.cleared.Run(kNativeDebuggerPauseClearNone, 0);
  PushState();
  return Reply(Status::kOk, "select_document", false, base::DictValue());
}

NativeDebuggerPauseSession::Result NativeDebuggerPauseSession::SetBreakpoint(
    const base::DictValue& command) {
  constexpr std::string_view kAction = "set_breakpoint";
  if (breakpoints_.size() >= kNativeDebuggerPauseBreakpointLimit) {
    return Refuse(Status::kLimit, kAction,
                  "This document already has " + Decimal(kNativeDebuggerPauseBreakpointLimit) +
                      " breakpoints. Remove one first.");
  }
  const std::string condition = NativeDebuggerWord(command, "condition");
  const std::string log_message = NativeDebuggerWord(command, "log_message");
  if (!condition.empty() && !log_message.empty()) {
    return Refuse(Status::kInvalidInput, kAction,
                  "A breakpoint takes a condition or a log message, not both.");
  }
  Breakpoint breakpoint;
  breakpoint.id = next_breakpoint_++;
  breakpoint.url = NativeDebuggerWord(command, "url");
  breakpoint.script_id = Number32(command, "script_id");
  breakpoint.line = std::max<std::uint32_t>(Number32(command, "line"), 1);
  breakpoint.column = Number32(command, "column");
  breakpoint.condition_set = !condition.empty();
  breakpoint.logpoint = !log_message.empty();
  if (breakpoint.url.empty() == (breakpoint.script_id == 0)) {
    return Refuse(Status::kInvalidInput, kAction, "Name one of script_id and url.");
  }
  if (breakpoint.url.size() > kNativeDebuggerPauseUrlBytes) {
    return Refuse(Status::kInvalidInput, kAction,
                  "url is at most " + Decimal(kNativeDebuggerPauseUrlBytes) +
                      " bytes long. Name the script by script_id.");
  }
  base::DictValue params;
  if (breakpoint.logpoint) {
    // A logpoint is a condition that logs and evaluates to false, which is
    // how DevTools keeps it from stopping the page. The message is one
    // literal argument: nothing in it is interpolated.
    std::string escaped;
    base::JSONWriter::Write(base::Value(log_message), &escaped);
    params.Set("condition", "console.log(" + escaped + "), false");
  } else if (breakpoint.condition_set) {
    params.Set("condition", condition);
  }
  // V8 takes any text as a condition and lets one that cannot run simply never
  // stop. Asked to look first, it refuses the text and says why.
  params.Set("checkCondition", breakpoint.condition_set || breakpoint.logpoint);
  const int line = static_cast<int>(breakpoint.line - 1);
  if (breakpoint.url.empty()) {
    base::DictValue location;
    location.Set("scriptId", Decimal(breakpoint.script_id));
    location.Set("lineNumber", line);
    location.Set("columnNumber", static_cast<int>(breakpoint.column));
    params.Set("location", std::move(location));
  } else {
    params.Set("url", breakpoint.url);
    params.Set("lineNumber", line);
    params.Set("columnNumber", static_cast<int>(breakpoint.column));
  }
  const NativeDebuggerInspector::Reply reply = inspector_.Call(
      breakpoint.url.empty() ? "Debugger.setBreakpoint" : "Debugger.setBreakpointByUrl",
      std::move(params));
  std::array<std::uint8_t, 48> tail{};
  tail[1] = breakpoint.logpoint ? 3 : breakpoint.condition_set ? 2 : 1;
  Put32(tail, 4, breakpoint.script_id);
  Put32(tail, 8, breakpoint.line);
  if (!reply.ok()) {
    tail[0] = 3;
    EmitRecord(static_cast<std::uint8_t>(NativeProbeType::kDebuggerBreakpoint), tail);
    std::string reason = reply.kind == Answer::kError
                             ? Words(reply.error)
                             : std::string("V8's answer could not be read.");
    if (reason == "Could not resolve breakpoint") {
      reason =
          "V8 found no place to stop there: this document has no script with that id, or "
          "no statement at or after that position.";
    }
    return Refuse(Status::kInvalidInput, kAction, reason);
  }
  breakpoint.inspector_id = NativeDebuggerWord(reply.result, "breakpointId");
  const base::DictValue* bound = reply.result.FindDict("actualLocation");
  if (const base::ListValue* locations = reply.result.FindList("locations");
      locations && !locations->empty()) {
    bound = (*locations)[0].GetIfDict();
  }
  if (bound) {
    base::StringToUint(NativeDebuggerWord(*bound, "scriptId"), &breakpoint.script_id);
    breakpoint.line = Number32(*bound, "lineNumber") + 1;
    breakpoint.column = Number32(*bound, "columnNumber");
    breakpoint.resolved = true;
  }
  tail[0] = 1;
  Put32(tail, 4, breakpoint.script_id);
  Put32(tail, 8, breakpoint.line);
  Put32(tail, 12, static_cast<std::uint32_t>(breakpoint.id));
  EmitRecord(static_cast<std::uint8_t>(NativeProbeType::kDebuggerBreakpoint), tail);
  base::DictValue extra;
  extra.Set("breakpoint", BreakpointBody(breakpoint));
  breakpoints_.push_back(std::move(breakpoint));
  PushState();
  return Reply(Status::kOk, kAction, false, std::move(extra));
}

NativeDebuggerPauseSession::Result NativeDebuggerPauseSession::RemoveBreakpoint(
    const base::DictValue& command) {
  constexpr std::string_view kAction = "remove_breakpoint";
  const std::uint64_t id = ParseDecimal(command.FindString("breakpoint_id"));
  const auto found = std::ranges::find(breakpoints_, id, &Breakpoint::id);
  if (found == breakpoints_.end()) {
    return Refuse(Status::kUnknownBreakpoint, kAction,
                  "This document has no breakpoint with that id.");
  }
  base::DictValue params;
  params.Set("breakpointId", found->inspector_id);
  inspector_.Send("Debugger.removeBreakpoint", std::move(params));
  std::array<std::uint8_t, 48> tail{};
  tail[0] = 2;
  tail[1] = found->logpoint ? 3 : found->condition_set ? 2 : 1;
  Put32(tail, 4, found->script_id);
  Put32(tail, 8, found->line);
  Put32(tail, 12, static_cast<std::uint32_t>(found->id));
  EmitRecord(static_cast<std::uint8_t>(NativeProbeType::kDebuggerBreakpoint), tail);
  breakpoints_.erase(found);
  PushState();
  return Reply(Status::kOk, kAction, false, base::DictValue());
}

NativeDebuggerPauseSession::Result NativeDebuggerPauseSession::PauseOnExceptions(
    const base::DictValue& command) {
  constexpr std::string_view kAction = "pause_on_exceptions";
  const std::string mode = NativeDebuggerWord(command, "mode");
  if (mode != "none" && mode != "uncaught" && mode != "all") {
    return Refuse(Status::kInvalidInput, kAction, "mode is none, uncaught or all.");
  }
  base::DictValue params;
  params.Set("state", mode);
  const NativeDebuggerInspector::Reply reply =
      inspector_.Call("Debugger.setPauseOnExceptions", std::move(params));
  if (!reply.ok()) {
    return Refuse(Status::kInvalidInput, kAction, Words(reply.error));
  }
  exceptions_ = mode;
  PushState();
  return Reply(Status::kOk, kAction, false, base::DictValue());
}

NativeDebuggerPauseSession::Result NativeDebuggerPauseSession::Step(
    const NativeDebuggerPauseOperation operation,
    const std::uint64_t lease_id) {
  const char* const action = NativeDebuggerPauseOperationName(operation);
  const bool resume = operation == NativeDebuggerPauseOperation::kResume;
  if (resume && lease_id == 0) {
    return TakePauseBack(action);
  }
  Result refusal;
  if (!HoldsLease(lease_id, action, refusal)) {
    return refusal;
  }
  EndStop(resume                                                 ? "Debugger.resume"
          : operation == NativeDebuggerPauseOperation::kStepOver ? "Debugger.stepOver"
          : operation == NativeDebuggerPauseOperation::kStepInto ? "Debugger.stepInto"
                                                                 : "Debugger.stepOut",
          resume ? kNativeDebuggerPauseEndResume : kNativeDebuggerPauseEndStep, "released");
  return Reply(Status::kOk, action, true, base::DictValue());
}

NativeDebuggerPauseSession::Result NativeDebuggerPauseSession::TakePauseBack(
    const std::string_view action) {
  if (paused_) {
    // It stopped the page before this command came. That stop has a lease, and
    // only its lease ends it.
    return Refuse(Status::kStaleLease, action, "The page has stopped. Name the lease of the stop.");
  }
  if (!pause_requested_) {
    return Refuse(Status::kNotPaused, action, "The page is not paused, and no pause is waiting.");
  }
  pause_requested_ = false;
  // A stop in another document has used V8's request up, and ends as a stop
  // nothing asked for.
  foreign_.step = false;
  if (foreign_.lease == 0) {
    inspector_.Send("Debugger.cancelPause");
  }
  PushState();
  base::DictValue extra;
  extra.Set("reason", "The waiting pause was taken back. The page had not stopped.");
  return Reply(Status::kOk, action, false, std::move(extra));
}

NativeDebuggerPauseSession::Result NativeDebuggerPauseSession::EndLease(
    const std::uint64_t lease_id,
    const bool deadline) {
  const char* const action = deadline ? "expire_lease" : "release_lease";
  Result refusal;
  if (!HoldsLease(lease_id, action, refusal)) {
    return refusal;
  }
  EndStop("Debugger.resume",
          deadline ? kNativeDebuggerPauseEndExpired : kNativeDebuggerPauseEndRelease,
          deadline ? "expired" : "released");
  return Reply(Status::kOk, action, true, base::DictValue());
}

NativeDebuggerPauseSession::Result NativeDebuggerPauseSession::Evaluate(
    const std::uint64_t lease_id,
    const base::DictValue& command) {
  constexpr std::string_view kAction = "evaluate_on_frame";
  Result refusal;
  if (!HoldsLease(lease_id, kAction, refusal)) {
    return refusal;
  }
  const std::optional<int> index = command.FindInt("call_frame_index");
  if (!index || *index < 0 || static_cast<std::size_t>(*index) >= stop_.call_frames.size()) {
    return Refuse(Status::kLimit, kAction,
                  "This pause has " + Decimal(stop_.call_frames.size()) + " call frames.");
  }
  const std::string expression = NativeDebuggerWord(command, "expression");
  if (expression.empty() || expression.size() > kNativeDebuggerPauseExpressionBytes) {
    return Refuse(
        Status::kInvalidInput, kAction,
        "expression is 1 to " + Decimal(kNativeDebuggerPauseExpressionBytes) + " bytes long.");
  }
  base::DictValue params;
  params.Set("callFrameId", stop_.call_frames[static_cast<std::size_t>(*index)]);
  params.Set("expression", expression);
  params.Set("objectGroup", kNativeDebuggerPauseObjectGroup);
  params.Set("silent", true);
  params.Set("returnByValue", false);
  params.Set("timeout", kNativeDebuggerPauseEvaluationMs);
  const NativeDebuggerInspector::Reply reply =
      inspector_.Call("Debugger.evaluateOnCallFrame", std::move(params));
  base::DictValue extra;
  const base::DictValue* remote = reply.ok() ? reply.result.FindDict("result") : nullptr;
  bool threw = true;
  if (remote) {
    // A timeout is an exception V8 raises inside the evaluation, so it is an
    // evaluation error with its text, not a refused command.
    threw = reply.result.FindDict("exceptionDetails") != nullptr;
    extra.Set("value", values_.Value(*remote, threw));
  } else {
    // V8 answers a terminated evaluation with an error of its own ("Execution
    // was terminated" when the deadline stopped it). The expression ran either
    // way, so this never reads as a command that was refused.
    base::DictValue value;
    value.Set("kind", "error");
    value.Set("text", reply.kind == Answer::kError
                          ? Words(reply.error)
                          : std::string("The expression ran and its result could not be read."));
    value.Set("truncated", false);
    value.Set("object_id", base::Value());
    value.Set("threw", true);
    extra.Set("value", std::move(value));
  }
  if (cleared_) {
    // The expression took the document away, and its objects with it.
    values_.objects().Clear();
    if (base::DictValue* value = extra.FindDict("value")) {
      value->Set("object_id", base::Value());
    }
    extra.Set("reason", "The document went away while the expression ran. The debugger is off.");
  }
  return Reply(threw ? Status::kEvaluationError : Status::kOk, kAction, cleared_, std::move(extra));
}

NativeDebuggerPauseSession::Result NativeDebuggerPauseSession::Properties(
    const std::uint64_t lease_id,
    const base::DictValue& command) {
  constexpr std::string_view kAction = "get_properties";
  Result refusal;
  if (!HoldsLease(lease_id, kAction, refusal)) {
    return refusal;
  }
  const std::optional<int> limit = command.FindInt("limit");
  NativeDebuggerValues::Page page =
      values_.Properties(ParseDecimal(command.FindString("object_id")),
                         std::max(command.FindDouble("offset").value_or(0), 0.0),
                         static_cast<std::size_t>(
                             std::clamp(limit.value_or(kNativeDebuggerPausePropertyPage), 1,
                                        static_cast<int>(kNativeDebuggerPausePropertyPageLimit))));
  base::DictValue extra;
  if (page.status != Status::kOk) {
    extra.Set("reason", page.reason);
    if (!page.body.empty()) {
      extra.Set("value", std::move(page.body));
    }
    return Reply(page.status, kAction, false, std::move(extra));
  }
  extra.Set("properties", std::move(page.body));
  return Reply(Status::kOk, kAction, false, std::move(extra));
}

}  // namespace reb
