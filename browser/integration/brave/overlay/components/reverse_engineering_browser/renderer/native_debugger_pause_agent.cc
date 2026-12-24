// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/renderer/native_debugger_pause_agent.h"

#include <utility>
#include <vector>

#include "base/command_line.h"
#include "base/functional/bind.h"
#include "base/memory/scoped_refptr.h"
#include "base/task/bind_post_task.h"
#include "base/task/single_thread_task_runner.h"
#include "brave/components/reverse_engineering_browser/common/native_debugger_pause.h"
#include "brave/components/reverse_engineering_browser/common/native_debugger_pause_reply.h"
#include "content/public/renderer/render_frame.h"
#include "mojo/public/cpp/bindings/callback_helpers.h"
#include "mojo/public/cpp/bindings/receiver.h"
#include "third_party/blink/public/common/associated_interfaces/associated_interface_registry.h"
#include "third_party/blink/public/platform/platform.h"
#include "third_party/blink/public/web/web_document.h"
#include "third_party/blink/public/web/web_local_frame.h"
#include "third_party/blink/public/web/web_local_frame_observer.h"
#include "third_party/blink/public/web/web_native_debugger.h"

namespace reb {
namespace {

bool Enabled() {
  return base::CommandLine::ForCurrentProcess()->HasSwitch(kNativeDebuggerPauseSwitch);
}

constexpr char kDocumentGone[] =
    "The document went away before this command was answered. It may have run.";

}  // namespace

// Bound on the renderer IO thread while the page is running, so a command
// never has to be served by a main thread that is already stopped.
// Inside this class the unqualified name `NativeDebuggerPauseAgent` is the
// mojom base class's injected name, so the agent this one serves is written
// out in full.
class NativeDebuggerPauseAgent::IoAgent final : public mojom::NativeDebuggerPauseAgent {
 public:
  IoAgent(scoped_refptr<base::SingleThreadTaskRunner> io_task_runner,
          scoped_refptr<blink::WebNativeDebuggerPoster> poster,
          base::WeakPtr<::reb::NativeDebuggerPauseAgent> agent,
          base::OnceCallback<void(std::uint8_t)> lost,
          mojo::PendingReceiver<mojom::NativeDebuggerPauseAgent> receiver)
      : io_task_runner_(std::move(io_task_runner)),
        poster_(std::move(poster)),
        agent_(std::move(agent)),
        lost_(std::move(lost)) {
    io_task_runner_->PostTask(
        FROM_HERE,
        base::BindOnce(&IoAgent::BindInterface, base::Unretained(this), std::move(receiver)));
  }

  IoAgent(const IoAgent&) = delete;
  IoAgent& operator=(const IoAgent&) = delete;
  // Public so the IO thread can delete this through its task runner.
  ~IoAgent() override = default;

  void DeleteSoon() { io_task_runner_->DeleteSoon(FROM_HERE, this); }

 private:
  void BindInterface(mojo::PendingReceiver<mojom::NativeDebuggerPauseAgent> receiver) {
    receiver_.Bind(std::move(receiver), io_task_runner_);
    // Losing the browser side must not leave a page stopped, so the loss is
    // reported to the main thread, which resumes and disarms.
    receiver_.set_disconnect_handler(
        base::BindOnce(&IoAgent::OnDisconnect, base::Unretained(this)));
  }

  void OnDisconnect() {
    if (!lost_) {
      return;
    }
    // Interrupting, because the main thread may be inside the pause this is
    // meant to end.
    static_cast<void>(poster_->Post(true, base::BindOnce(std::move(lost_), ended_)));
  }

  // mojom::NativeDebuggerPauseAgent:
  void Command(const base::UnguessableToken& document,
               std::uint16_t operation,
               std::uint64_t lease_id,
               std::uint64_t expires_at_monotonic_us,
               const std::string& command,
               CommandCallback callback) override {
    // The reply has to come back on this sequence, so it is wrapped before it
    // crosses to the main thread. A command that is never run is answered as
    // well: the frame's task queue drops what it holds when the frame goes, and
    // Mojo ends a renderer that destroys an answer while its pipe is open.
    const auto status = static_cast<std::uint16_t>(NativeDebuggerPauseStatus::kStaleDocument);
    CommandCallback reply = base::BindPostTask(
        io_task_runner_, mojo::WrapCallbackWithDefaultInvokeIfNotRun(
                             std::move(callback), status, false, false,
                             NativeDebuggerPauseRefusal(
                                 NativeDebuggerPauseStatus::kStaleDocument,
                                 NativeDebuggerPauseActionOf(
                                     command, static_cast<NativeDebuggerPauseOperation>(operation)),
                                 NativeDebuggerPauseStanding(), kDocumentGone)));
    // The weak pointer is created on the main thread and dereferenced there;
    // only the handle travels.
    static_cast<void>(poster_->Post(
        !NativeDebuggerPauseRunsScript(static_cast<NativeDebuggerPauseOperation>(operation)),
        base::BindOnce(&::reb::NativeDebuggerPauseAgent::RunCommand, agent_, document, operation,
                       lease_id, expires_at_monotonic_us, command, std::move(reply))));
  }

  // The end of the pipe comes right after this and is what ends the session.
  void Ended(const std::uint8_t reason) override { ended_ = reason; }

  const scoped_refptr<base::SingleThreadTaskRunner> io_task_runner_;
  const scoped_refptr<blink::WebNativeDebuggerPoster> poster_;
  const base::WeakPtr<::reb::NativeDebuggerPauseAgent> agent_;
  base::OnceCallback<void(std::uint8_t)> lost_;
  std::uint8_t ended_ = kNativeDebuggerPauseClearNone;
  mojo::Receiver<mojom::NativeDebuggerPauseAgent> receiver_{this};
};

// Told that the frame is going while everything it needs to end a pause is
// still there: Blink calls this before it takes the frame's scheduler away, and
// calls every child frame's before its parent's.
class NativeDebuggerPauseAgent::FrameWatch final : public blink::WebLocalFrameObserver {
 public:
  FrameWatch(blink::WebLocalFrame* frame, base::OnceClosure detached)
      : blink::WebLocalFrameObserver(frame), detached_(std::move(detached)) {}
  FrameWatch(const FrameWatch&) = delete;
  FrameWatch& operator=(const FrameWatch&) = delete;
  ~FrameWatch() override = default;

 private:
  // blink::WebLocalFrameObserver:
  void OnFrameDetached() override {
    // This destroys the object, so the closure is moved out of it first.
    base::OnceClosure detached = std::move(detached_);
    std::move(detached).Run();
  }

  base::OnceClosure detached_;
};

// static
void NativeDebuggerPauseAgent::CreateIfEnabled(content::RenderFrame* frame) {
  if (!Enabled() || !frame) {
    return;
  }
  // The observer deletes itself with its frame.
  new NativeDebuggerPauseAgent(frame);
}

NativeDebuggerPauseAgent::NativeDebuggerPauseAgent(content::RenderFrame* frame)
    : content::RenderFrameObserver(frame) {
  frame->GetAssociatedInterfaceRegistry()->AddInterface<mojom::NativeDebuggerPauseBroker>(
      base::BindRepeating(&NativeDebuggerPauseAgent::Bind, base::Unretained(this)));
}

NativeDebuggerPauseAgent::~NativeDebuggerPauseAgent() {
  DiscardSession(kNativeDebuggerPauseClearPeerLost);
}

void NativeDebuggerPauseAgent::OnDestruct() {
  // The session has already ended with the frame, in OnFrameDetached.
  DiscardSession(kNativeDebuggerPauseClearNavigated);
  delete this;
}

void NativeDebuggerPauseAgent::DidSetPageLifecycleState(const blink::BFCacheStateChange change) {
  if (change != blink::BFCacheStateChange::kStoredToBFCache) {
    return;
  }
  // The document is being kept alive in the back-forward cache instead of
  // being destroyed, so no commit and no detach is coming. Leaving it armed
  // would restore a page with this session's breakpoints on it when the user
  // goes back, under an id the backend still believes it selected.
  DiscardSession(kNativeDebuggerPauseClearNavigated);
}

void NativeDebuggerPauseAgent::DidCommitProvisionalLoad(ui::PageTransition transition) {
  // Navigation ends the authorization in the renderer, not only in the
  // backend: the session goes away with its breakpoints, and a paused page
  // is resumed before it does.
  DiscardSession(kNativeDebuggerPauseClearNavigated);
}

void NativeDebuggerPauseAgent::DiscardSession(const std::uint8_t reason) {
  frame_watch_.reset();
  if (session_) {
    // Out of this agent first: letting the page go can reach back here.
    const scoped_refptr<NativeDebuggerPauseSession> session = std::move(session_);
    session_.reset();
    session->Clear(reason);
  }
  if (io_agent_) {
    IoAgent* const ended = io_agent_.ExtractAsDangling();
    if (ended_agents_) {
      ended_agents_->push_back(ended);
    } else {
      ended->DeleteSoon();
    }
  }
  observer_.reset();
}

void NativeDebuggerPauseAgent::OnIoAgentLost(const std::uint64_t generation,
                                             const std::uint8_t reason) {
  if (generation != generation_) {
    // A replaced IO agent reporting its own disconnect. The attachment that
    // replaced it is the live one and is left alone.
    return;
  }
  // A browser that ended this on purpose says why: a closed tab, or another
  // document selected. One that went away says nothing.
  DiscardSession(reason != kNativeDebuggerPauseClearNone ? reason
                                                         : kNativeDebuggerPauseClearPeerLost);
}

void NativeDebuggerPauseAgent::Bind(
    mojo::PendingAssociatedReceiver<mojom::NativeDebuggerPauseBroker> receiver) {
  receiver_.reset();
  receiver_.Bind(std::move(receiver));
}

void NativeDebuggerPauseAgent::Attach(
    mojo::PendingReceiver<mojom::NativeDebuggerPauseAgent> agent,
    mojo::PendingRemote<mojom::NativeDebuggerPauseObserver> observer,
    std::uint64_t target_id,
    std::uint64_t replaced_target_id) {
  blink::WebLocalFrame* frame = render_frame() ? render_frame()->GetWebFrame() : nullptr;
  scoped_refptr<blink::WebNativeDebuggerPoster> poster =
      frame ? blink::WebNativeDebugger::Poster(frame) : nullptr;
  if (!frame || !poster) {
    return;
  }
  // Attaching again replaces an earlier attachment, which is what lets this
  // frame be selected again after a navigation reused it.
  DiscardSession(kNativeDebuggerPauseClearReplaced);
  observer_.Bind(std::move(observer));
  // Every callback goes through this agent's weak pointer, so one the session
  // runs after this agent is gone, which a dispatch that outlived it can do,
  // does nothing instead of writing to a destroyed remote.
  NativeDebuggerPauseSession::Observer callbacks;
  callbacks.paused =
      base::BindRepeating(&NativeDebuggerPauseAgent::ReportPaused, weak_factory_.GetWeakPtr());
  callbacks.resumed =
      base::BindRepeating(&NativeDebuggerPauseAgent::ReportResumed, weak_factory_.GetWeakPtr());
  callbacks.cleared =
      base::BindRepeating(&NativeDebuggerPauseAgent::ReportCleared, weak_factory_.GetWeakPtr());
  callbacks.state =
      base::BindRepeating(&NativeDebuggerPauseAgent::ReportState, weak_factory_.GetWeakPtr());
  callbacks.post = base::BindRepeating(&NativeDebuggerPauseAgent::PostToPausedThread,
                                       weak_factory_.GetWeakPtr());
  session_ = base::MakeRefCounted<NativeDebuggerPauseSession>(frame, target_id, replaced_target_id,
                                                              std::move(callbacks));
  frame_watch_ = std::make_unique<FrameWatch>(
      frame, base::BindOnce(&NativeDebuggerPauseAgent::DiscardSession, weak_factory_.GetWeakPtr(),
                            kNativeDebuggerPauseClearNavigated));
  ++generation_;
  io_agent_ = new IoAgent(blink::Platform::Current()->GetIOTaskRunner(), std::move(poster),
                          weak_factory_.GetWeakPtr(),
                          base::BindOnce(&NativeDebuggerPauseAgent::OnIoAgentLost,
                                         weak_factory_.GetWeakPtr(), generation_),
                          std::move(agent));
}

void NativeDebuggerPauseAgent::ReportPaused(const std::uint64_t lease,
                                            const std::uint8_t reason,
                                            const std::uint64_t breakpoint,
                                            const std::uint32_t frames,
                                            const std::uint32_t async_frames,
                                            const bool truncated) {
  if (observer_.is_bound()) {
    observer_->Paused(lease, reason, breakpoint, frames, async_frames, truncated);
  }
}

void NativeDebuggerPauseAgent::ReportResumed(const std::uint64_t lease,
                                             const std::uint8_t end,
                                             const std::uint32_t paused_ms) {
  if (observer_.is_bound()) {
    observer_->Resumed(lease, end, paused_ms);
  }
}

void NativeDebuggerPauseAgent::ReportCleared(const std::uint8_t reason,
                                             const std::uint32_t dropped) {
  if (observer_.is_bound()) {
    observer_->Cleared(reason, dropped);
  }
}

void NativeDebuggerPauseAgent::ReportState(const std::string& state) {
  if (observer_.is_bound()) {
    observer_->State(state);
  }
}

void NativeDebuggerPauseAgent::PostToPausedThread(base::OnceClosure task) {
  blink::WebLocalFrame* frame = render_frame() ? render_frame()->GetWebFrame() : nullptr;
  scoped_refptr<blink::WebNativeDebuggerPoster> poster =
      frame ? blink::WebNativeDebugger::Poster(frame) : nullptr;
  if (!poster) {
    return;
  }
  // Not interrupting: this task talks to the inspector, and the queue it goes
  // on is the one that runs while the thread is inside the pause loop.
  static_cast<void>(poster->Post(false, std::move(task)));
}

void NativeDebuggerPauseAgent::RunCommand(
    const base::UnguessableToken& document,
    std::uint16_t operation,
    std::uint64_t lease_id,
    std::uint64_t expires_at_monotonic_us,
    const std::string& command,
    mojom::NativeDebuggerPauseAgent::CommandCallback callback) {
  const auto named = static_cast<NativeDebuggerPauseOperation>(operation);
  const auto refuse = [this, &callback, &command, named](const NativeDebuggerPauseStatus status,
                                                         const std::string_view reason) {
    // A refusal names its action, so the backend reports the status it was told
    // rather than an outcome it has to guess, and it describes the session it
    // refused rather than reading as a disarmed one.
    const NativeDebuggerPauseStanding standing =
        session_ ? session_->standing() : NativeDebuggerPauseStanding();
    std::move(callback).Run(
        static_cast<std::uint16_t>(status), standing.paused, false,
        NativeDebuggerPauseRefusal(status, NativeDebuggerPauseActionOf(command, named), standing,
                                   reason));
  };
  blink::WebLocalFrame* frame = render_frame() ? render_frame()->GetWebFrame() : nullptr;
  if (!session_ || !frame) {
    refuse(NativeDebuggerPauseStatus::kStaleDocument, "The document has gone. Nothing ran.");
    return;
  }
  if (operation == 0 ||
      operation > static_cast<std::uint16_t>(NativeDebuggerPauseOperation::kMaximumInternal) ||
      command.size() > kNativeDebuggerPauseRequestLimit) {
    refuse(NativeDebuggerPauseStatus::kMalformed, "This browser has no such command.");
    return;
  }
  // The socket thread has already stopped waiting, so this command must not
  // take effect now: the contract says a command whose outcome was reported
  // unknown does not run afterwards. The browser's own deadline operations
  // carry no expiry and are never refused here.
  if (expires_at_monotonic_us != 0 &&
      expires_at_monotonic_us <=
          static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InMicroseconds())) {
    refuse(NativeDebuggerPauseStatus::kExpired, "The page got to this command too late.");
    return;
  }
  // The exact document the backend selected, checked here rather than in the
  // browser, so a command queued before a commit cannot run in the page that
  // replaced it.
  if (frame->GetDocument().Token().value() != document) {
    refuse(NativeDebuggerPauseStatus::kStaleDocument, "The document has gone. Nothing ran.");
    return;
  }
  // The page can destroy this agent from inside the command. Everything used
  // after it returns is on this stack.
  std::vector<IoAgent*> ended;
  const base::WeakPtr<NativeDebuggerPauseAgent> alive = weak_factory_.GetWeakPtr();
  ended_agents_ = &ended;
  const scoped_refptr<NativeDebuggerPauseSession> session = session_;
  const NativeDebuggerPauseSession::Result result = session->Command(named, lease_id, command);
  if (alive) {
    ended_agents_ = nullptr;
  }
  std::move(callback).Run(static_cast<std::uint16_t>(result.status), result.paused, result.resumed,
                          result.body);
  for (IoAgent* const agent : ended) {
    agent->DeleteSoon();
  }
}

}  // namespace reb
