// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "fake_browser.h"

#include <utility>

#include "brave/components/reverse_engineering_browser/browser/native_debugger_leave.h"
#include "brave/components/reverse_engineering_browser/common/native_page_close_hook.h"

namespace stand_in {

namespace {
// content/browser/renderer_host/render_frame_host_impl.cc
constexpr int kUnloadTimeoutMs = 500;
}  // namespace

Navigation::Navigation(Frame& frame, const Kind kind, std::function<void()> commit)
    : handle_(frame.host.tree_node, kind == Kind::kSameDocument),
      kind_(kind),
      commit_(std::move(commit)) {}

Navigation::~Navigation() = default;

void Navigation::AddThrottle(std::unique_ptr<content::NavigationThrottle> throttle) {
  throttles_.push_back(std::move(throttle));
}

void Navigation::Start() {
  // One condition and one throttle at the most are the overlay's.
  if (kind_ == Kind::kLoaded) {
    reb::AddNativeDebuggerLeaveCondition(handle_, conditions_);
    if (!conditions_.empty() && conditions_.front()->WillCommitNavigation(base::BindOnce(
                                    &Navigation::Commit, weak_factory_.GetWeakPtr())) ==
                                    content::CommitDeferringCondition::Result::kDefer) {
      return;
    }
  } else {
    reb::AddNativeDebuggerLeaveThrottle(*this);
    if (!throttles_.empty() && throttles_.front()->WillCommitWithoutUrlLoader().action() ==
                                   content::NavigationThrottle::DEFER) {
      return;
    }
  }
  Commit();
}

void Navigation::Commit() {
  if (!commit_) {
    Crash("a navigation was let go twice");
  }
  std::exchange(commit_, nullptr)();
}

void ClosePage(Page& page, Frame& top) {
  const auto closed = std::make_shared<bool>(false);
  const auto close = [&page, &top, closed] {
    if (!std::exchange(*closed, true)) {
      page.Close();
      World::Get().Post(
          Queue::kPage,
          base::BindOnce([](Page* left, Frame* frame) { left->Detach(*frame); }, &page, &top));
    }
  };
  World::Get().Post(
      Queue::kUi,
      base::BindOnce([](std::function<void()> run) { run(); }, std::function<void()>(close)),
      base::Milliseconds(kUnloadTimeoutMs));
  reb::NotifyNativePageClose(top.host.tree_node.value());
  World::Get().Post(Queue::kPage, base::BindOnce(
                                      [](Page* asked, Frame* frame, std::function<void()> done) {
                                        asked->SayGoodbye(*frame);
                                        World::Get().Post(
                                            Queue::kUi,
                                            base::BindOnce([](std::function<void()> run) { run(); },
                                                           std::move(done)));
                                      },
                                      &page, &top, std::function<void()>(close)));
}

}  // namespace stand_in
