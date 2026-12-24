// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/browser/native_debugger_pause_host.h"

#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <memory>
#include <optional>
#include <span>
#include <string>
#include <utility>
#include <vector>

#include "base/command_line.h"
#include "base/files/file_path.h"
#include "base/files/scoped_file.h"
#include "base/functional/bind.h"
#include "base/functional/callback.h"
#include "base/functional/callback_helpers.h"
#include "base/json/json_reader.h"
#include "base/memory/raw_ref.h"
#include "base/no_destructor.h"
#include "base/posix/eintr_wrapper.h"
#include "base/strings/string_number_conversions.h"
#include "base/synchronization/waitable_event.h"
#include "base/task/sequenced_task_runner.h"
#include "base/task/single_thread_task_runner.h"
#include "base/task/single_thread_task_runner_thread_mode.h"
#include "base/task/task_traits.h"
#include "base/task/thread_pool.h"
#include "base/threading/platform_thread.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "base/unguessable_token.h"
#include "base/values.h"
#include "brave/components/reverse_engineering_browser/browser/native_console_session.h"
#include "brave/components/reverse_engineering_browser/common/native_console_io.h"
#include "brave/components/reverse_engineering_browser/common/native_debugger_pause.h"
#include "brave/components/reverse_engineering_browser/common/native_debugger_pause.mojom.h"
#include "brave/components/reverse_engineering_browser/common/native_debugger_pause_reply.h"
#include "brave/components/reverse_engineering_browser/common/native_page_close_hook.h"
#include "build/build_config.h"
#include "content/public/browser/browser_thread.h"
#include "content/public/browser/frame_tree_node_id.h"
#include "content/public/browser/global_routing_id.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/render_process_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "mojo/public/cpp/bindings/associated_remote.h"
#include "mojo/public/cpp/bindings/callback_helpers.h"
#include "mojo/public/cpp/bindings/receiver.h"
#include "mojo/public/cpp/bindings/remote.h"
#include "third_party/blink/public/common/associated_interfaces/associated_interface_provider.h"

namespace reb {
namespace {

using Deadline = std::chrono::steady_clock::time_point;

std::string SocketPath() {
  return base::CommandLine::ForCurrentProcess()->GetSwitchValueASCII(kNativeDebuggerPauseSwitch);
}

// The state of a browser with nothing authorized, and of one whose
// authorization has ended. The renderer owns every pausing field while a
// document is selected; once it is gone there is no session to ask, and
// inventing one here would be a lie.
base::DictValue IdleState(const std::uint8_t last_clear) {
  base::DictValue state;
  state.Set("action", "state");
  state.Set("status", "ok");
  state.Set("resumed", false);
  state.Set("renderer", base::Value());
  state.Set("active_indication", base::Value());
  state.Set("quiet_mode", NativeDebuggerPauseQuietMode());
  state.Set("document", base::Value());
  state.Set("replaced_document", base::Value());
  state.Set("last_clear", last_clear == kNativeDebuggerPauseClearNone
                              ? base::Value()
                              : base::Value(NativeDebuggerPauseClearName(last_clear)));
  state.Set("exceptions", "none");
  state.Set("breakpoints", base::ListValue());
  state.Set("lease", base::Value());
  state.Set("pause_pending", false);
  state.Set("stopped_elsewhere", false);
  state.Set("paused", false);
  state.Set("pause", base::Value());
  return state;
}

// Which of the documents a client names is still the one its frame shows. A
// page kept in the back-forward cache or on its way out stays in the frame
// tree for a while, and a pause in it would hold a page nobody can see.
bool IsShown(const content::RenderFrameHost::LifecycleState state) {
  return state == content::RenderFrameHost::LifecycleState::kActive ||
         state == content::RenderFrameHost::LifecycleState::kPrerendering;
}

// One request's reply, filled on the UI thread and read by the socket
// thread. Shared, because the socket thread stops waiting at its deadline
// while a late UI callback may still write this, and `execute_before` keeps
// that callback from running a command nobody is waiting for.
struct Reply {
  NativeDebuggerPauseReply header;
  std::string payload;
  // The first answer is the answer: one the browser gave for a renderer that
  // was late stays, and the late one goes nowhere.
  bool finished = false;
  base::WaitableEvent ready{base::WaitableEvent::ResetPolicy::MANUAL,
                            base::WaitableEvent::InitialState::NOT_SIGNALED};

  void Finish(const NativeDebuggerPauseStatus status,
              const bool paused,
              const bool resumed,
              std::string body) {
    if (finished) {
      return;
    }
    finished = true;
    header.status = status;
    header.paused = paused ? 1 : 0;
    header.flags = resumed ? kNativeDebuggerPauseResumed : 0;
    payload = std::move(body);
    header.payload_size = static_cast<std::uint32_t>(payload.size());
    ready.Signal();
  }
};

class Host : public mojom::NativeDebuggerPauseObserver {
 public:
  static Host& Get() {
    static base::NoDestructor<Host> host;
    return *host;
  }

  void Serve(const NativeDebuggerPauseRequest& request,
             std::string command,
             base::TimeTicks execute_before,
             std::shared_ptr<Reply> reply) {
    DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
    if (base::TimeTicks::Now() > execute_before) {
      // Nobody is waiting for this any more, so it does not run at all: a
      // command whose outcome the backend reported unknown must not take
      // effect afterwards.
      return;
    }
    const std::string action = NativeDebuggerPauseActionOf(command, request.operation);
    if (request.operation == NativeDebuggerPauseOperation::kState && request.target_id == 0) {
      ServeState(execute_before, std::move(reply));
      return;
    }
    // The contract's order: a document that no longer exists is
    // `stale_document` whatever this connection selected. Looking it up
    // attaches nothing, so running this guard first has no side effect.
    content::RenderFrameHost* frame = Resolve(request.target_id);
    if (!frame) {
      Refuse(*reply, NativeDebuggerPauseStatus::kStaleDocument, action,
             "No page has a document with that id. List the documents again.");
      return;
    }
    // Only a selection may change the selection. Any other command naming
    // another document is refused before anything is attached or detached, so
    // a wrong target_id cannot resume and disarm the authorized document.
    if (request.operation != NativeDebuggerPauseOperation::kSelectDocument &&
        (!attached_ || request.target_id != selected_target_)) {
      Refuse(*reply, NativeDebuggerPauseStatus::kNotAuthorized, action,
             attached_ ? "Another document is selected." : "No document is selected.");
      return;
    }
    if (!Attach(frame, request.target_id)) {
      Refuse(*reply, NativeDebuggerPauseStatus::kUnsupported, action,
             "This document has no debugger to attach to.");
      return;
    }
    idle_timer_.Start(FROM_HERE, base::Milliseconds(kNativeDebuggerPauseIdleMs),
                      base::BindOnce(&Host::ReleaseIdle, base::Unretained(this)));
    Send(request.operation, request.lease_id, std::move(command), action, execute_before,
         std::move(reply));
  }

  // The renderer ends the observer's pipe once the page runs, so the end of it
  // is what `gone` waits for. Whatever the renderer's main thread is told after
  // that comes after the rest of the task that was stopped: the loop of a stop
  // takes no other task once it is asked to end.
  [[nodiscard]] bool LetGo(const content::FrameTreeNodeId leaving, base::OnceClosure gone) {
    DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
    if (!attached_ || lease_ == 0 || !IsInside(leaving)) {
      return false;
    }
    last_clear_ = kNativeDebuggerPauseClearNavigated;
    Disarm();
    ResetAgent();
    leaving_.push_back(std::move(gone));
    leave_timer_.Start(FROM_HERE, base::Milliseconds(kNativeDebuggerPauseLeaveMs),
                       base::BindOnce(&Host::Detach, base::Unretained(this)));
    return true;
  }

 private:
  friend class base::NoDestructor<Host>;

  // Tells the host when the selected document stops being the one its frame
  // shows, or goes with its frame. A stopped renderer is not told that itself:
  // the message that would tell it waits on the thread that is stopped.
  class DocumentWatch final : public content::WebContentsObserver {
   public:
    explicit DocumentWatch(Host& host) : host_(host) {}
    using content::WebContentsObserver::Observe;

   private:
    // content::WebContentsObserver:
    void RenderFrameHostStateChanged(content::RenderFrameHost* frame,
                                     content::RenderFrameHost::LifecycleState old_state,
                                     content::RenderFrameHost::LifecycleState new_state) override {
      if (!IsShown(new_state)) {
        host_->OnFrameGone(*frame);
      }
    }

    // The page of a closed tab never stops being the shown one: it is deleted
    // with the tab, while its process can live on for another tab.
    void RenderFrameDeleted(content::RenderFrameHost* frame) override {
      host_->OnFrameGone(*frame);
    }

    const base::raw_ref<Host> host_;
  };

  Host() = default;
  ~Host() override = default;

  // mojom::NativeDebuggerPauseObserver, on the UI thread.
  void Paused(std::uint64_t lease_id,
              std::uint8_t reason,
              std::uint64_t breakpoint_id,
              std::uint32_t frames_recorded,
              std::uint32_t async_frames,
              bool frames_truncated) override {
    DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
    // The deadline starts here, at the pause, with no client involved. When
    // it runs out this process resumes the page whether or not anything is
    // still connected, which is what keeps a page from staying frozen.
    lease_ = lease_id;
    lease_timer_.Start(FROM_HERE, base::Milliseconds(kNativeDebuggerPauseLeaseMs),
                       base::BindOnce(&Host::ExpireLease, base::Unretained(this), lease_id));
  }

  void Resumed(std::uint64_t lease_id, std::uint8_t end, std::uint32_t paused_ms) override {
    DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
    if (lease_id == lease_) {
      lease_timer_.Stop();
      lease_ = 0;
    }
  }

  void Cleared(std::uint8_t reason, std::uint32_t breakpoints_dropped) override {
    DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
    if (reason == kNativeDebuggerPauseClearNone) {
      // The renderer armed a fresh session; nothing has ended.
      last_clear_ = kNativeDebuggerPauseClearNone;
      return;
    }
    last_clear_ = reason;
    // Disarmed, but the pipes stay: the renderer reports a release on the
    // observer before it answers the command that asked for it, and dropping
    // the agent remote here would drop that pending answer and leave the
    // client reporting an outcome it was actually told.
    Disarm();
  }

  void State(const std::string& state) override {
    DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
    // JSON this project's own renderer code wrote; a page's text is in it as
    // escaped strings only.
    if (std::optional<base::DictValue> told =
            base::JSONReader::ReadDict(state, base::JSON_PARSE_RFC)) {
      told_state_ = std::move(told);
      told_at_ = base::TimeTicks::Now();
    }
  }

  content::RenderFrameHost* Resolve(const std::uint64_t target_id) {
    if (target_id == 0) {
      return nullptr;
    }
    content::RenderFrameHost* found = nullptr;
    for (auto iterator = content::RenderProcessHost::AllHostsIterator(); !iterator.IsAtEnd();
         iterator.Advance()) {
      iterator.GetCurrentValue()->ForEachRenderFrameHost([&](content::RenderFrameHost* frame) {
        // The lookup-only form: assigning identities to every document this
        // walk passes would relabel long-idle ones, and a document with no
        // id yet cannot be the one a client named.
        if (!found && NativeConsoleDocumentIdIfAssigned(frame) == target_id &&
            IsShown(frame->GetLifecycleState())) {
          found = frame;
        }
      });
      if (found) {
        break;
      }
    }
    return found;
  }

  bool Attach(content::RenderFrameHost* frame, const std::uint64_t target_id) {
    const base::UnguessableToken token = frame->GetDocumentToken().value();
    if (attached_ && document_ == token && agent_.is_bound()) {
      return true;
    }
    std::uint64_t replaced = 0;
    if (attached_) {
      // One document at a time. Dropping the agent pipe is what disarms the
      // one this replaces: the renderer's own disconnect handler resumes a
      // paused page and clears its session, so nothing depends on a message
      // arriving after this remote is gone. A second attach on the same
      // frame is handled in the renderer, which discards before it binds.
      last_clear_ = kNativeDebuggerPauseClearReplaced;
      replaced = selected_target_ == target_id ? 0 : selected_target_;
    }
    Detach();
    mojo::AssociatedRemote<mojom::NativeDebuggerPauseBroker> broker;
    frame->GetRemoteAssociatedInterfaces()->GetInterface(&broker);
    if (!broker.is_bound()) {
      return false;
    }
    broker->Attach(agent_.BindNewPipeAndPassReceiver(), observer_.BindNewPipeAndPassRemote(),
                   target_id, replaced);
    // Two pipes, in no order between them. What the renderer last said comes on
    // the observer, so only its end settles why the authorization ended.
    agent_.set_disconnect_handler(base::BindOnce(&Host::OnAgentLost, base::Unretained(this)));
    observer_.set_disconnect_handler(base::BindOnce(&Host::OnObserverLost, base::Unretained(this)));
    broker_ = std::move(broker);
    watch_.Observe(content::WebContents::FromRenderFrameHost(frame));
    document_ = token;
    frame_ = frame->GetGlobalId();
    selected_target_ = target_id;
    attached_ = true;
    return true;
  }

  // The selected document is in the frame `leaving` or below it.
  [[nodiscard]] bool IsInside(const content::FrameTreeNodeId leaving) const {
    for (const content::RenderFrameHost* frame = content::RenderFrameHost::FromID(frame_); frame;
         frame = frame->GetParentOrOuterDocument()) {
      if (frame->GetFrameTreeNodeId() == leaving) {
        return true;
      }
    }
    return false;
  }

  // The frame is known by its id: Chromium allows no question about the
  // document of one that has not committed, and those are deleted too.
  void OnFrameGone(content::RenderFrameHost& frame) {
    if (!attached_ || frame.GetGlobalId() != frame_) {
      return;
    }
    content::RenderProcessHost& process = *frame.GetProcess();
    if (!process.IsInitializedAndNotDead()) {
      // The process ended first. That ends the pipes too, after whatever the
      // renderer said last, and their end says why. By then the child frame of
      // a page that crashed has left the tree like a removed one, so the crash
      // is kept.
      crashed_ = !process.FastShutdownStarted();
      return;
    }
    // Navigated away from, kept for the back button, removed or closed.
    // Dropping the pipes resumes and disarms it whatever its main thread is
    // doing.
    last_clear_ = kNativeDebuggerPauseClearNavigated;
    Detach();
  }

  void OnAgentLost() {
    agent_.reset();
    if (!observer_.is_bound()) {
      Detach();
    }
  }

  void OnObserverLost() {
    // A renderer that said why its authorization ended keeps that reason. One
    // that said nothing went away whole: with its document, which the last tab
    // of a process does, or under it, which is a lost connection and nothing
    // else is.
    if (attached_) {
      last_clear_ = crashed_ || Resolve(selected_target_) ? kNativeDebuggerPauseClearPeerLost
                                                          : kNativeDebuggerPauseClearNavigated;
      Disarm();
    }
    observer_.reset();
    // The agent's pipe ends on its own. It can still carry the answer of the
    // very expression that took the document away.
    if (!agent_.is_bound()) {
      Detach();
    }
  }

  // Nothing is authorized any more: no deadline, no selection. The Mojo
  // pipes are left alone, so a reply still in flight arrives.
  void Disarm() {
    lease_timer_.Stop();
    idle_timer_.Stop();
    lease_ = 0;
    attached_ = false;
    selected_target_ = 0;
    document_ = base::UnguessableToken::Null();
    frame_ = content::GlobalRenderFrameHostId();
    crashed_ = false;
    told_state_.reset();
    watch_.Observe(nullptr);
    // Whoever is still waiting on a renderer that dropped its answer.
    std::vector<Unsettled> unsettled = std::move(unsettled_);
    unsettled_.clear();
    for (Unsettled& waiting : unsettled) {
      AnswerForRenderer(*waiting.reply, waiting.operation, waiting.action);
    }
  }

  // Leaves last_clear_ alone: the state read that follows says why the
  // authorization ended.
  void Detach() {
    Disarm();
    ResetAgent();
    observer_.reset();
    // In tasks of their own: each of them commits a navigation.
    leave_timer_.Stop();
    std::vector<base::OnceClosure> leaving = std::move(leaving_);
    leaving_.clear();
    for (base::OnceClosure& gone : leaving) {
      content::GetUIThreadTaskRunner({})->PostTask(FROM_HERE, std::move(gone));
    }
  }

  // The renderer hears why the authorization ended before the end of its pipe,
  // for the record it writes: a lost peer is one that gives no reason.
  void ResetAgent() {
    if (agent_.is_bound()) {
      agent_->Ended(last_clear_);
    }
    agent_.reset();
    broker_.reset();
  }

  [[nodiscard]] NativeDebuggerPauseStanding Standing() const {
    return {.armed = attached_,
            .paused = attached_ && told_state_ && told_state_->FindBool("paused").value_or(false)};
  }

  void Refuse(Reply& reply,
              const NativeDebuggerPauseStatus status,
              const std::string& action,
              const char* reason) {
    const NativeDebuggerPauseStanding standing = Standing();
    reply.Finish(status, standing.paused, false,
                 NativeDebuggerPauseRefusal(status, action, standing, reason));
  }

  void ServeState(const base::TimeTicks execute_before, std::shared_ptr<Reply> reply) {
    if (!attached_) {
      FinishWithToldState(*reply);
      return;
    }
    Send(NativeDebuggerPauseOperation::kState, 0, std::string(), "state", execute_before, reply);
    content::GetUIThreadTaskRunner({})->PostDelayedTask(
        FROM_HERE,
        base::BindOnce([](std::shared_ptr<Reply> late) { Host::Get().FinishWithToldState(*late); },
                       std::move(reply)),
        base::Milliseconds(kNativeDebuggerPauseStateWaitMs));
  }

  // The state as the renderer last told it, or the one of a browser with
  // nothing authorized. Does nothing for a reply that has its answer.
  void FinishWithToldState(Reply& reply) {
    if (reply.finished) {
      return;
    }
    base::DictValue state =
        attached_ && told_state_ ? told_state_->Clone() : IdleState(last_clear_);
    if (attached_) {
      state.Set("renderer", "not_answering");
    }
    if (base::DictValue* lease = state.FindDict("lease")) {
      const std::int64_t left = lease->FindInt("expires_in_ms").value_or(0) -
                                (base::TimeTicks::Now() - told_at_).InMilliseconds();
      lease->Set("expires_in_ms", static_cast<int>(std::max<std::int64_t>(left, 0)));
    }
    const bool paused = state.FindBool("paused").value_or(false);
    reply.Finish(NativeDebuggerPauseStatus::kOk, paused, false, NativeDebuggerPauseJson(state));
  }

  void Send(const NativeDebuggerPauseOperation operation,
            const std::uint64_t lease_id,
            std::string command,
            const std::string& action,
            const base::TimeTicks execute_before,
            std::shared_ptr<Reply> reply) {
    if (!agent_.is_bound()) {
      Unanswered(operation, action, std::move(reply));
      return;
    }
    // A pipe that closes drops the answers it still owed. Each of them is a
    // client waiting on the socket, so it is answered here instead.
    agent_->Command(
        document_, static_cast<std::uint16_t>(operation), lease_id,
        static_cast<std::uint64_t>(execute_before.since_origin().InMicroseconds()),
        std::move(command),
        mojo::WrapCallbackWithDropHandler(
            mojom::NativeDebuggerPauseAgent::CommandCallback(
                base::BindOnce(&Host::Answered, base::Unretained(this), operation, action, reply)),
            base::BindOnce(&Host::Unanswered, base::Unretained(this), operation, action, reply)));
  }

  void Answered(const NativeDebuggerPauseOperation operation,
                const std::string& action,
                std::shared_ptr<Reply> reply,
                std::uint16_t status,
                bool paused,
                bool resumed,
                const std::string& body) {
    DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
    const auto answered = static_cast<NativeDebuggerPauseStatus>(status);
    if (operation == NativeDebuggerPauseOperation::kState &&
        answered != NativeDebuggerPauseStatus::kOk) {
      // A state read is not refused: there is always a state, and the renderer
      // that no longer has one leaves it to this process to say it.
      Unanswered(operation, action, std::move(reply));
      return;
    }
    reply->Finish(answered, paused, resumed, body);
  }

  void Unanswered(const NativeDebuggerPauseOperation operation,
                  const std::string& action,
                  std::shared_ptr<Reply> reply) {
    DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
    if (attached_ && observer_.is_bound()) {
      // Why the renderer went is still on its way.
      unsettled_.push_back({operation, action, std::move(reply)});
      return;
    }
    AnswerForRenderer(*reply, operation, action);
  }

  void AnswerForRenderer(Reply& reply,
                         const NativeDebuggerPauseOperation operation,
                         const std::string& action) {
    if (operation == NativeDebuggerPauseOperation::kState) {
      FinishWithToldState(reply);
      return;
    }
    Refuse(reply, NativeDebuggerPauseStatus::kStaleDocument, action,
           "The document went away before this command was answered. It may have run.");
  }

  // The deadline ran out. The page is resumed whether or not a client is
  // still there, which is what stops an automated client freezing a page.
  void ExpireLease(const std::uint64_t lease) {
    DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
    if (lease != lease_ || !agent_.is_bound()) {
      return;
    }
    lease_ = 0;
    agent_->Command(document_,
                    static_cast<std::uint16_t>(NativeDebuggerPauseOperation::kExpireLease), lease,
                    0, std::string(), base::DoNothing());
  }

  // No command for this long: the client is gone, so the authorization ends
  // rather than leaving breakpoints armed on a page for the whole session.
  void ReleaseIdle() {
    DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
    if (!agent_.is_bound()) {
      return;
    }
    agent_->Command(document_,
                    static_cast<std::uint16_t>(NativeDebuggerPauseOperation::kReleaseIdle), 0, 0,
                    std::string(), base::DoNothing());
  }

  struct Unsettled {
    NativeDebuggerPauseOperation operation;
    std::string action;
    std::shared_ptr<Reply> reply;
  };

  bool attached_ = false;
  // The Console document id the client selected, which only a selection
  // changes.
  std::uint64_t selected_target_ = 0;
  std::uint8_t last_clear_ = kNativeDebuggerPauseClearNone;
  base::UnguessableToken document_ = base::UnguessableToken::Null();
  content::GlobalRenderFrameHostId frame_;
  // The process of the selected document ended, and not because its tab closed.
  bool crashed_ = false;
  DocumentWatch watch_{*this};
  // The state the renderer last pushed, and when it arrived.
  std::optional<base::DictValue> told_state_;
  base::TimeTicks told_at_;
  std::vector<Unsettled> unsettled_;
  mojo::AssociatedRemote<mojom::NativeDebuggerPauseBroker> broker_;
  mojo::Remote<mojom::NativeDebuggerPauseAgent> agent_;
  mojo::Receiver<mojom::NativeDebuggerPauseObserver> observer_{this};
  std::uint64_t lease_ = 0;
  base::OneShotTimer lease_timer_;
  base::OneShotTimer idle_timer_;
  // Navigations that wait until the page they replace runs, and for how long.
  std::vector<base::OnceClosure> leaving_;
  base::OneShotTimer leave_timer_;
};

// The same check the backend makes from its side, with the same platform
// split: Linux reads SO_PEERCRED, Apple reads getpeereid, and anything else
// refuses rather than guessing who connected.
bool SameUser(const int socket) {
#if BUILDFLAG(IS_LINUX) || BUILDFLAG(IS_CHROMEOS) || BUILDFLAG(IS_ANDROID)
  ucred credentials = {};
  socklen_t length = sizeof(credentials);
  return getsockopt(socket, SOL_SOCKET, SO_PEERCRED, &credentials, &length) == 0 &&
         credentials.uid == getuid();
#elif BUILDFLAG(IS_APPLE)
  uid_t uid = 0;
  gid_t gid = 0;
  return getpeereid(socket, &uid, &gid) == 0 && uid == getuid();
#else
  return false;
#endif
}

// One request, from the moment its connection was accepted to its reply. The
// deadlines are stamped at that moment, whenever its turn comes: a command that
// waited would otherwise have a full two seconds from its turn, while the client
// gave up long before.
struct Request {
  explicit Request(base::ScopedFD accepted) : connection(std::move(accepted)) {}

  base::ScopedFD connection;
  Deadline deadline =
      std::chrono::steady_clock::now() + std::chrono::milliseconds(kNativeDebuggerPauseReplyMs);
  base::TimeTicks execute_before =
      base::TimeTicks::Now() +
      base::Milliseconds(kNativeDebuggerPauseReplyMs - kNativeDebuggerPauseReplyMarginMs);
  NativeDebuggerPauseRequest header;
  std::string command;
};

// False for one that asks for nothing, which has its answer already.
bool ReadRequest(Request& request) {
  const int connection = request.connection.get();
  NativeDebuggerPauseRequest& header = request.header;
  if (!SameUser(connection) ||
      !NativeConsoleRead(connection, NativeConsoleBytes(header), request.deadline) ||
      !IsValidNativeDebuggerPauseRequest(header)) {
    NativeDebuggerPauseReply refused;
    refused.request_id = header.request_id != 0 ? header.request_id : 1;
    refused.status = NativeDebuggerPauseStatus::kMalformed;
    static_cast<void>(
        NativeConsoleWrite(connection, NativeConsoleBytes(refused), request.deadline));
    return false;
  }
  request.command.resize(header.payload_size);
  return header.payload_size == 0 ||
         NativeConsoleRead(connection, std::as_writable_bytes(std::span(request.command)),
                           request.deadline);
}

void ServeRequest(Request request) {
  auto reply = std::make_shared<Reply>();
  reply->header.request_id = request.header.request_id;
  if (!content::GetUIThreadTaskRunner({})->PostTask(
          FROM_HERE,
          base::BindOnce(
              [](NativeDebuggerPauseRequest served, std::string body, base::TimeTicks deadline_at,
                 std::shared_ptr<Reply> slot) {
                Host::Get().Serve(served, std::move(body), deadline_at, std::move(slot));
              },
              request.header, std::move(request.command), request.execute_before, reply))) {
    return;
  }
  const auto left = std::chrono::duration_cast<std::chrono::milliseconds>(
      request.deadline - std::chrono::steady_clock::now());
  if (!reply->ready.TimedWait(base::Milliseconds(left.count()))) {
    // The socket closes with no reply, so the backend reports the outcome
    // unknown rather than a status it did not receive. The shared Reply
    // stays alive for the late callback, which execute_before has already
    // told not to run the command.
    return;
  }
  if (reply->payload.size() > kNativeDebuggerPauseReplyLimit) {
    return;
  }
  const int connection = request.connection.get();
  if (NativeConsoleWrite(connection, NativeConsoleBytes(reply->header), request.deadline)) {
    static_cast<void>(
        NativeConsoleWrite(connection, std::as_bytes(std::span(reply->payload)), request.deadline));
  }
}

// How many requests wait for an answer at most, each for the reply deadline. A
// connection past that is closed with nothing of it read.
constexpr int kMostRequests = 32;

void Listen(base::ScopedFD listener) {
  base::PlatformThread::SetName("reb-native-debugger");
  static constexpr base::TaskTraits kWaits = {base::MayBlock(), base::WithBaseSyncPrimitives(),
                                              base::TaskShutdownBehavior::CONTINUE_ON_SHUTDOWN};
  // Commands run one after the other, in the order they came: the page runs one
  // at a time, and a selection must not take a document from under one.
  const auto commands = base::ThreadPool::CreateSequencedTaskRunner(kWaits);
  static std::atomic<int> waiting{0};
  while (true) {
    Request request(base::ScopedFD(HANDLE_EINTR(accept(listener.get(), nullptr, nullptr))));
    if (!request.connection.is_valid()) {
      return;
    }
    if (waiting.load() >= kMostRequests || !ReadRequest(request)) {
      continue;
    }
    ++waiting;
    // A state read does not wait behind a command that the page does not answer.
    const bool reads = request.header.operation == NativeDebuggerPauseOperation::kState;
    base::OnceClosure serve = base::BindOnce(
        [](Request served) {
          ServeRequest(std::move(served));
          --waiting;
        },
        std::move(request));
    if (reads) {
      base::ThreadPool::PostTask(FROM_HERE, kWaits, std::move(serve));
    } else {
      commands->PostTask(FROM_HERE, std::move(serve));
    }
  }
}

}  // namespace

bool IsNativeDebuggerPauseEnabled() {
  const std::string path = SocketPath();
  return !path.empty() && path.size() + 1 < sizeof(sockaddr_un::sun_path);
}

void StartNativeDebuggerPauseHost() {
  DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
  static bool started = false;
  if (started || !IsNativeDebuggerPauseEnabled()) {
    return;
  }
  started = true;
  // A closing tab does not wait: what asks its page for its goodbyes is a task
  // of the page, which comes after the one that was stopped.
  SetNativePageCloseObserver([](const std::int32_t frame_tree_node_id) {
    static_cast<void>(
        Host::Get().LetGo(content::FrameTreeNodeId(frame_tree_node_id), base::DoNothing()));
  });
  const std::string path = SocketPath();
  // Only a socket this user already owns is replaced. The switch names a
  // path; it does not license deleting whatever is there.
  struct stat existing = {};
  if (lstat(path.c_str(), &existing) == 0) {
    if (!S_ISSOCK(existing.st_mode) || existing.st_uid != geteuid()) {
      return;
    }
    if (unlink(path.c_str()) != 0) {
      return;
    }
  }
  base::ScopedFD listener(socket(AF_UNIX, SOCK_STREAM, 0));
  if (!listener.is_valid()) {
    return;
  }
  sockaddr_un address{};
  address.sun_family = AF_UNIX;
  std::copy(path.begin(), path.end(), address.sun_path);
  if (bind(listener.get(), reinterpret_cast<sockaddr*>(&address), sizeof(address)) != 0 ||
      listen(listener.get(), kMostRequests) != 0) {
    return;
  }
  // User-only, set on the socket itself rather than by changing this
  // process's umask while its other threads are running. The directory the
  // switch names is the backend's own, created 0700, so no other user can
  // reach the socket in between; the backend then refuses a socket that is
  // not 0600.
  if (chmod(path.c_str(), S_IRUSR | S_IWUSR) != 0) {
    return;
  }
  // A dedicated thread: this one blocks in accept for the whole session, so
  // it must not be a shared pool thread.
  base::ThreadPool::CreateSingleThreadTaskRunner({base::MayBlock(), base::WithBaseSyncPrimitives(),
                                                  base::TaskShutdownBehavior::CONTINUE_ON_SHUTDOWN},
                                                 base::SingleThreadTaskRunnerThreadMode::DEDICATED)
      ->PostTask(FROM_HERE, base::BindOnce(&Listen, std::move(listener)));
}

bool LetNativeDebuggerPageGo(const content::FrameTreeNodeId leaving, base::OnceClosure gone) {
  return Host::Get().LetGo(leaving, std::move(gone));
}

}  // namespace reb
