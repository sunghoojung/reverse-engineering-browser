// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// What content does in the browser process before it takes a document away: a
// navigation that is ready to commit, and a tab that closes. Both ask the
// overlay where content asks it.
#ifndef REB_TOOLS_NATIVE_DEBUGGER_PAUSE_FAKE_BROWSER_H_
#define REB_TOOLS_NATIVE_DEBUGGER_PAUSE_FAKE_BROWSER_H_

#include <functional>
#include <memory>
#include <vector>

#include "fake_page.h"
#include "navigation_stubs.h"

namespace stand_in {

// NavigationRequest from the moment its response is there. Everything of it is
// on the UI thread. Taking one apart is what cancelling it does.
class Navigation final : public content::NavigationThrottleRegistry {
 public:
  enum class Kind {
    // One that loaded something, or restores a page that was kept.
    kLoaded,
    // `about:blank` and its like, which only throttles can hold back.
    kWithoutLoader,
    kSameDocument,
  };

  // `commit` runs as soon as nothing holds the navigation back.
  Navigation(Frame& frame, Kind kind, std::function<void()> commit);
  ~Navigation() override;
  void Start();

 private:
  // content::NavigationThrottleRegistry:
  content::NavigationHandle& GetNavigationHandle() override { return handle_; }
  void AddThrottle(std::unique_ptr<content::NavigationThrottle> throttle) override;
  void ResumeFromThrottle() override { Commit(); }

  void Commit();

  content::NavigationHandle handle_;
  const Kind kind_;
  std::function<void()> commit_;
  std::vector<std::unique_ptr<content::CommitDeferringCondition>> conditions_;
  std::vector<std::unique_ptr<content::NavigationThrottle>> throttles_;
  base::WeakPtrFactory<Navigation> weak_factory_{this};
};

// RenderFrameHostImpl::ClosePage for the tab of `top`: the page is asked for its
// goodbyes in a task of its own, and the tab closes once it has said them, or
// after half a second. The frame leaves the renderer after that.
void ClosePage(Page& page, Frame& top);

}  // namespace stand_in

#endif  // REB_TOOLS_NATIVE_DEBUGGER_PAUSE_FAKE_BROWSER_H_
