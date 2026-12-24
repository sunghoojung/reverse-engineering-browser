// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "fake_page.h"

#include <algorithm>
#include <utility>

namespace stand_in {

// blink's NativeDebuggerSession over V8's inspector session.
class Inspector final : public blink::WebNativeDebugger {
 public:
  Inspector(Page& page, Client* client) : page_(page), client_(client) { page_.inspector_ = this; }

  ~Inspector() override {
    if (depth_ != 0) {
      Crash("the inspector session was destroyed inside its own dispatch");
    }
    page_.inspector_ = nullptr;
    page_.pause_requested = false;
    page_.step_requested = false;
    page_.noted_pause_ = false;
    // V8's debugger agent lets the page go when its session is disabled.
    page_.Continue();
  }

  void Dispatch(const std::string_view message) override {
    std::optional<base::DictValue> command = base::JSONReader::ReadDict(message);
    if (!command) {
      Crash("V8 was sent something that is not JSON");
    }
    const int id = command->FindInt("id").value_or(0);
    const std::string method = *command->FindString("method");
    base::DictValue params;
    if (base::DictValue* given = command->FindDict("params")) {
      params = std::move(*given);
    }
    page_.calls.push_back({method, params.Clone()});
    ++depth_;
    const std::string answer = page_.Answer(method, params);
    client_->OnInspectorMessage("{\"id\":" + std::to_string(id) + "," + answer + "}");
    --depth_;
  }

  void Tell(const std::string& message) { client_->OnInspectorMessage(message); }
  void TellOfUnload(const blink::WebLocalFrame* leaving) { client_->WillUnload(leaving); }
  [[nodiscard]] bool Accepts(const Frame& at) {
    return client_->AcceptsPauseIn(at.shows_script ? &at.web : nullptr);
  }

 private:
  Page& page_;
  Client* const client_;
  int depth_ = 0;
};

namespace {

class Poster final : public blink::WebNativeDebuggerPoster {
 public:
  explicit Poster(std::shared_ptr<InspectorRunner> runner) : runner_(std::move(runner)) {}

  // InspectorTaskRunner::AppendTask and AppendTaskDontInterrupt.
  bool Post(const bool interrupt, base::OnceClosure task) override {
    if (runner_->disposed) {
      return false;
    }
    if (interrupt) {
      runner_->interrupting.push_back(std::move(task));
      World::Get().Post(
          Queue::kInspector,
          base::BindOnce([](std::shared_ptr<InspectorRunner> runner) { runner->RunNext(); },
                         runner_));
      return true;
    }
    World::Get().Post(Queue::kInspector,
                      base::BindOnce(
                          [](std::shared_ptr<InspectorRunner> runner, base::OnceClosure run) {
                            // A disposed runner destroys what it still holds.
                            if (!runner->disposed) {
                              std::move(run).Run();
                            }
                          },
                          runner_, std::move(task)));
    return true;
  }

 private:
  const std::shared_ptr<InspectorRunner> runner_;
};

}  // namespace

void InspectorRunner::RunNext() {
  if (interrupting.empty()) {
    return;
  }
  base::OnceClosure next = std::move(interrupting.front());
  interrupting.pop_front();
  // A disposed runner destroys what it still holds.
  if (!disposed) {
    std::move(next).Run();
  }
}

Page::Page() = default;

Frame& Page::Add(const std::uint64_t console_id, Frame* parent) {
  auto frame = std::make_unique<Frame>();
  Frame& added = *frame;
  added.web.page = this;
  added.web.parent = parent ? &parent->web : nullptr;
  added.render = std::make_shared<content::RenderFrame>(&added.web);
  added.host.document = added.web.document;
  added.host.console_id = console_id;
  added.host.id = {next_routing_id_};
  added.host.tree_node = content::FrameTreeNodeId(1000 + next_routing_id_++);
  added.host.parent = parent ? &parent->host : nullptr;
  added.host.contents = contents.get();
  added.host.interfaces = blink::AssociatedInterfaceProvider(added.render);
  content::RenderProcessHost::frames.push_back(&added.host);
  frames_.push_back(std::move(frame));
  if (!parent) {
    // A new local root has a task runner of its own.
    runner_ = std::make_shared<InspectorRunner>();
  }
  return added;
}

std::size_t Page::Count(const std::string_view method) const {
  return static_cast<std::size_t>(std::ranges::count(calls, method, &Call::method));
}

void Page::Tell(const std::string_view method, const std::string_view params) {
  if (inspector_) {
    inspector_->Tell("{\"method\":\"" + std::string(method) +
                     "\",\"params\":" + std::string(params) + "}");
  }
}

void Page::Stop(Frame& at, const std::string_view params) {
  if (inspector_ &&
      (inspector_->Accepts(at) || params.find(R"("OOM")") != std::string_view::npos)) {
    StopUnasked(at, params);
  }
}

void Page::StopUnasked(Frame& at, const std::string_view params) {
  stop_is_here_ = inspector_->Accepts(at);
  if (stop_is_here_) {
    // Whatever it stopped for, it is the stop that was waited for.
    pause_requested = false;
    step_requested = false;
  }
  blink::WebLocalFrame* const outer =
      std::exchange(blink::WebLocalFrame::current_context, at.shows_script ? &at.web : nullptr);
  stopped = true;
  ++World::Get().page_paused;
  Tell("Debugger.paused", WithReasons(params));
  // V8 enters the loop whatever the notification did, so a request to leave it
  // that was made before this line is lost.
  quit_ = false;
  in_stop_ = true;
  World::Get().RunUntil([this] { return quit_ || dead; }, "the stopped page was let go");
  in_stop_ = false;
  blink::WebLocalFrame::current_context = outer;
  if (!dead) {
    Tell("Debugger.resumed", "{}");
  }
}

std::string Page::WithReasons(const std::string_view params) {
  std::optional<base::DictValue> stop = base::JSONReader::ReadDict(params);
  if (!std::exchange(noted_pause_, false) || !stop || *stop->FindString("reason") == "other") {
    return std::string(params);
  }
  base::DictValue first;
  first.Set("reason", *stop->FindString("reason"));
  if (const base::DictValue* data = stop->FindDict("data")) {
    first.Set("auxData", data->Clone());
  }
  base::DictValue noted;
  noted.Set("reason", "other");
  base::ListValue reasons;
  reasons.Append(std::move(first));
  reasons.Append(std::move(noted));
  base::DictValue data;
  data.Set("reasons", std::move(reasons));
  stop->Set("reason", "ambiguous");
  stop->Set("data", std::move(data));
  std::string text;
  base::JSONWriter::Write(*stop, &text);
  return text;
}

void Page::RunStatement(Frame& at) {
  ++statements;
  if (pause_requested) {
    Stop(at, R"({"reason":"other","callFrames":[]})");
  } else if (step_requested) {
    Stop(at, R"({"reason":"step","callFrames":[]})");
  }
}

void Page::RunScript(Frame& at, const std::function<bool()>& ended) {
  blink::WebLocalFrame* const outer = std::exchange(blink::WebLocalFrame::current_context, &at.web);
  ++World::Get().page_running;
  World::Get().RunUntil(
      [&] {
        while (!runner_->interrupting.empty()) {
          runner_->RunNext();
        }
        RunStatement(at);
        return dead || ended();
      },
      "the script ended");
  --World::Get().page_running;
  blink::WebLocalFrame::current_context = outer;
}

void Page::Continue() {
  if (!stopped || quit_) {
    return;
  }
  // ClientMessageLoopAdapter::QuitNow drops the page pauser, which updates
  // every local frame in the tree through its scheduler.
  for (const std::unique_ptr<Frame>& frame : frames_) {
    if (!frame->web.has_scheduler) {
      Crash(
          "SIGSEGV in LocalFrame::OnPageLifecycleStateUpdated: a stop ended in a frame that "
          "has lost its scheduler");
    }
  }
  quit_ = true;
  stopped = false;
  --World::Get().page_paused;
}

std::string Page::Answer(const std::string& method, const base::DictValue& params) {
  if (method == "Debugger.resume" || method.starts_with("Debugger.step")) {
    if (!stopped) {
      return R"("error":{"code":-32000,"message":"Can only perform operation while paused."})";
    }
    // One that waits is not used up by a stop in another document.
    step_requested = step_requested || method != "Debugger.resume";
    Continue();
    return R"("result":{})";
  }
  if (method == "Debugger.pause") {
    // V8 takes no pause while it is in one of this session, not even after it
    // was let go.
    if (!in_stop_ || !stop_is_here_) {
      noted_pause_ = noted_pause_ || (!in_stop_ && World::Get().page_running == 0);
      pause_requested = true;
    }
    return R"("result":{})";
  }
  if (method == "Debugger.cancelPause") {
    if (in_stop_ && stop_is_here_) {
      return R"("error":{"code":-32000,"message":"Can only perform operation while not paused."})";
    }
    pause_requested = false;
    step_requested = false;
    noted_pause_ = false;
    return R"("result":{})";
  }
  if (const auto found = answers.find(method); found != answers.end()) {
    // Held, because what it runs can change the table.
    const auto answer = found->second;
    return answer(params);
  }
  if (method == "Debugger.setBreakpoint") {
    return R"("result":{"breakpointId":"bp-)" + std::to_string(next_breakpoint_++) +
           R"(","actualLocation":{"scriptId":"7","lineNumber":2,"columnNumber":4}})";
  }
  if (method == "Debugger.setBreakpointByUrl") {
    return R"("result":{"breakpointId":"bp-)" + std::to_string(next_breakpoint_++) +
           R"(","locations":[]})";
  }
  if (method == "Runtime.getProperties") {
    return R"("result":{"result":[],"total":0})";
  }
  return R"("result":{})";
}

// FrameLoader::DispatchUnloadEventAndFillOldDocumentInfoIfNeeded, and what
// WebViewImpl::DispatchPagehide does for a page that is kept.
void Page::SayGoodbye(Frame& frame) {
  if (std::exchange(frame.said_goodbye, true)) {
    return;
  }
  blink::WebNativeDebugger::WillUnload(&frame.web);
  if (stopped || !frame.host.live) {
    return;
  }
  did.push_back("goodbye " + std::to_string(frame.host.console_id));
  if (frame.on_goodbye) {
    frame.on_goodbye();
  }
}

void Page::CommitInPlace(Frame& frame, const std::uint64_t console_id) {
  SayGoodbye(frame);
  while (true) {
    const auto child = std::ranges::find_if(
        frames_, [&](const auto& other) { return other->web.parent == &frame.web; });
    if (child == frames_.end()) {
      break;
    }
    Detach(**child);
  }
  frame.said_goodbye = false;
  frame.web.document = blink::DocumentToken(base::UnguessableToken::Create());
  frame.host.document = frame.web.document;
  frame.host.console_id = console_id;
  for (content::RenderFrameObserver* const observer : std::vector(frame.render->observers)) {
    observer->DidCommitProvisionalLoad(ui::PAGE_TRANSITION_LINK);
  }
}

// blink::Frame::Detach with LocalFrame::DetachImpl.
void Page::Detach(Frame& frame) {
  SayGoodbye(frame);
  while (true) {
    const auto child = std::ranges::find_if(
        frames_, [&](const auto& other) { return other->web.parent == &frame.web; });
    if (child == frames_.end()) {
      break;
    }
    Detach(**child);
  }
  if (!frame.web.parent) {
    EndRunner();
  }
  // WebLocalFrameImpl::WillBeDetached.
  for (blink::WebLocalFrameObserver* const observer : std::vector(frame.web.observers)) {
    if (std::ranges::find(frame.web.observers, observer) != frame.web.observers.end()) {
      observer->OnFrameDetached();
    }
  }
  frame.web.has_scheduler = false;
  // RenderFrameImpl::FrameDetached, which deletes the RenderFrame. The frame is
  // still in its page's tree.
  for (content::RenderFrameObserver* const observer : std::vector(frame.render->observers)) {
    observer->OnDestruct();
  }
  frame.render.reset();
  std::erase(content::RenderProcessHost::frames, &frame.host);
  const auto found =
      std::ranges::find_if(frames_, [&](const auto& other) { return other.get() == &frame; });
  gone_.push_back(std::move(*found));
  frames_.erase(found);
}

void Page::Hide(Frame& frame, const content::RenderFrameHost::LifecycleState state) {
  for (const std::unique_ptr<Frame>& child : frames_) {
    if (child->web.parent == &frame.web) {
      Hide(*child, state);
    }
  }
  const auto old = std::exchange(frame.host.lifecycle, state);
  for (content::WebContentsObserver* const observer : std::vector(contents->observers)) {
    observer->RenderFrameHostStateChanged(&frame.host, old, state);
  }
}

void Page::DeleteHosts(Frame& frame) {
  for (const std::unique_ptr<Frame>& child : frames_) {
    if (child->web.parent == &frame.web) {
      // RenderFrameHostImpl::ResetChildren. Only a child is told of as hidden.
      Hide(*child, content::RenderFrameHost::LifecycleState::kPendingDeletion);
      DeleteHosts(*child);
      std::erase(content::RenderProcessHost::frames, &child->host);
    }
  }
  if (!std::exchange(frame.host.live, false)) {
    return;
  }
  for (content::WebContentsObserver* const observer : std::vector(contents->observers)) {
    observer->RenderFrameDeleted(&frame.host);
  }
}

// ~WebContentsImpl with FrameTree::Shutdown.
void Page::Close() {
  for (const std::unique_ptr<Frame>& frame : frames_) {
    if (frame->host.contents != contents.get()) {
      continue;
    }
    if (!frame->web.parent) {
      DeleteHosts(*frame);
    }
    std::erase(content::RenderProcessHost::frames, &frame->host);
  }
  contents = std::make_unique<content::WebContents>();
}

void Page::StoreForBack(Frame& frame) {
  for (const std::unique_ptr<Frame>& each : frames_) {
    SayGoodbye(*each);
  }
  for (content::RenderFrameObserver* const observer : std::vector(frame.render->observers)) {
    observer->DidSetPageLifecycleState(blink::BFCacheStateChange::kStoredToBFCache);
  }
}

void Page::Kill() {
  dead = true;
  World::Get().renderer_dead = true;
  if (std::exchange(stopped, false)) {
    --World::Get().page_paused;
  }
  // RenderProcessHostImpl::ProcessDied.
  content::RenderProcessHost::alive = false;
  for (const std::unique_ptr<Frame>& frame : frames_) {
    if (!frame->web.parent) {
      DeleteHosts(*frame);
    }
  }
  mojo::internal::PipeEnds::LoseRenderer();
}

// RenderProcessHostImpl::FastShutdown.
void Page::EndProcess() {
  content::RenderProcessHost::ended_by_browser = true;
  Kill();
}

}  // namespace stand_in

namespace blink {

std::unique_ptr<WebNativeDebugger> WebNativeDebugger::Attach(WebLocalFrame* frame, Client* client) {
  if (!frame || !frame->page || frame->page->inspector_) {
    return nullptr;
  }
  return std::make_unique<stand_in::Inspector>(*frame->page, client);
}

scoped_refptr<WebNativeDebuggerPoster> WebNativeDebugger::Poster(WebLocalFrame* frame) {
  if (!frame || !frame->page) {
    return nullptr;
  }
  return scoped_refptr<WebNativeDebuggerPoster>(new stand_in::Poster(frame->page->runner_));
}

void WebNativeDebugger::WillUnload(const WebLocalFrame* leaving) {
  if (stand_in::Inspector* const open = leaving->page->inspector_) {
    open->TellOfUnload(leaving);
  }
}

}  // namespace blink
