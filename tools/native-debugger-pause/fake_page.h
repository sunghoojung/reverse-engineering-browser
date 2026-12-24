// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// One tab for the pausing debugger's host test: its documents, V8's inspector
// session on them, the nested loop of a stop, and every way a document can go.
// The order of each step is Blink's and content's at the pinned revisions, and
// what crashes the renderer there ends the test here.
#ifndef REB_TOOLS_NATIVE_DEBUGGER_PAUSE_FAKE_PAGE_H_
#define REB_TOOLS_NATIVE_DEBUGGER_PAUSE_FAKE_PAGE_H_

#include <cstdint>
#include <deque>
#include <functional>
#include <map>
#include <memory>
#include <string>
#include <string_view>
#include <vector>

#include "mojom_stubs.h"
#include "third_party/blink/public/web/web_native_debugger.h"

namespace stand_in {

class Inspector;

// The inspector task runner of the tab's local root. A task that interrupts is
// taken by whichever comes first: the main thread's next task, or V8 between
// two statements of a script.
struct InspectorRunner {
  bool disposed = false;
  std::deque<base::OnceClosure> interrupting;

  void RunNext();
};

struct Frame {
  blink::WebLocalFrame web;
  std::shared_ptr<content::RenderFrame> render;
  content::RenderFrameHost host;
  // Blink names no frame for script of a document that its frame has replaced.
  bool shows_script = true;
  // The document has run its unload steps, which it does once.
  bool said_goodbye = false;
  // What a listener of the document does in them.
  std::function<void()> on_goodbye;
};

// Every member but the constructor runs on the test's one main thread.
class Page {
 public:
  Page();

  // A document the Console has given `console_id`.
  Frame& Add(std::uint64_t console_id, Frame* parent = nullptr);

  // Page script has a reason of V8's to stop, `params` as text, and stays in the
  // nested loop until something lets it go. V8 asks its client first: script of
  // a document the client does not accept runs on, unless memory ran out, which
  // is told of wherever it is.
  void Stop(Frame& at, std::string_view params);
  // The same from a V8 that does not ask.
  void StopUnasked(Frame& at, std::string_view params);
  // One statement of the frame's own script. A pause or a step that was asked
  // for stops here if the client accepts the frame, and waits on if not.
  void RunStatement(Frame& at);
  // One script of the frame, statement after statement until `ended`. The
  // browser and the renderer's other threads go on beside it, and a command
  // posted with an interrupt runs between two statements.
  void RunScript(Frame& at, const std::function<bool()>& ended);
  // A message of V8's own, a breakpoint that bound for instance.
  void Tell(std::string_view method, std::string_view params);

  // The unload steps of one document: `pagehide`, `visibilitychange`, `unload`.
  // Blink runs no listener of a stopped page, and what one sends after the
  // browser's half of its frame has gone reaches nobody.
  void SayGoodbye(Frame& frame);
  // What scripts of the page did, in order: "task 100" for the rest of a task
  // that was stopped in document 100, "goodbye 100" for its unload steps.
  std::vector<std::string> did;

  // The frame's document is replaced and the frame stays.
  void CommitInPlace(Frame& frame, std::uint64_t console_id);
  // The renderer's half of a reload, a process swap, a removed frame or a
  // closed tab: the frame goes, its children first.
  void Detach(Frame& frame);
  // The first step of it, which the IO thread can see on its own.
  void EndRunner() { runner_->disposed = true; }
  // The browser's half: this document is not the one its frame shows any more.
  void Hide(Frame& frame, content::RenderFrameHost::LifecycleState state);
  // The browser's half of a closed tab, which is told of as no change of state:
  // the frames of its tree are deleted and then the tab. The renderer's half is
  // `Detach`, whenever its main thread comes to it.
  void Close();
  // Kept for the back button.
  void StoreForBack(Frame& frame);
  // The renderer process crashes, with nothing of it run. The browser hears of
  // it by the pipes and for each frame. The top one stays the one its tab shows,
  // and its children leave the tree like removed ones.
  void Kill();
  // The browser ends the process, for a tab it is about to delete.
  void EndProcess();

  struct Call {
    std::string method;
    base::DictValue params;
  };
  // What the overlay asked V8, in order.
  std::vector<Call> calls;
  [[nodiscard]] std::size_t Count(std::string_view method) const;
  // V8's answer to a method, as the text after `"id":N,`, for example
  // `"result":{}`. A method without one gets a plain default.
  std::map<std::string, std::function<std::string(const base::DictValue&)>, std::less<>> answers;

  bool stopped = false;
  bool pause_requested = false;
  bool step_requested = false;
  std::size_t statements = 0;
  bool dead = false;
  std::unique_ptr<content::WebContents> contents = std::make_unique<content::WebContents>();

 private:
  friend class Inspector;
  friend class blink::WebNativeDebugger;

  std::string Answer(const std::string& method, const base::DictValue& params);
  // `params` with every reason V8 has for this stop.
  std::string WithReasons(std::string_view params);
  // Lets a stopped page go, which sets every frame still in the tree going.
  void Continue();
  // RenderFrameHostImpl::RenderFrameDeleted, for a frame and every child first.
  void DeleteHosts(Frame& frame);

  std::vector<std::unique_ptr<Frame>> frames_;
  // Frames that have gone. Kept, because a reader of one is the bug to find.
  std::vector<std::unique_ptr<Frame>> gone_;
  std::shared_ptr<InspectorRunner> runner_ = std::make_shared<InspectorRunner>();
  Inspector* inspector_ = nullptr;
  // V8 is in the loop of a stop, which it leaves after what let the page go.
  bool in_stop_ = false;
  // That stop is one the client accepted.
  bool stop_is_here_ = false;
  bool quit_ = false;
  // V8 notes the reason "other" for a pause that is asked for while no script
  // runs, and lists it beside the reason of the next stop it tells of.
  bool noted_pause_ = false;
  int next_breakpoint_ = 1;
  int next_routing_id_ = 1;
};

}  // namespace stand_in

#endif  // REB_TOOLS_NATIVE_DEBUGGER_PAUSE_FAKE_PAGE_H_
