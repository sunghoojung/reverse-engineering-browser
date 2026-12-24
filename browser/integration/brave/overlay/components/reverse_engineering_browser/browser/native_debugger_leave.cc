// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/browser/native_debugger_leave.h"

#include <utility>

#include "base/functional/bind.h"
#include "base/functional/callback.h"
#include "base/memory/weak_ptr.h"
#include "brave/components/reverse_engineering_browser/browser/native_debugger_pause_host.h"
#include "content/public/browser/commit_deferring_condition.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/navigation_throttle.h"
#include "content/public/browser/navigation_throttle_registry.h"

namespace reb {
namespace {

// True when the navigation has to wait for `resume`.
bool WaitsForTheStop(content::NavigationHandle& navigation, base::OnceClosure resume) {
  // Within one document nothing goes.
  return !navigation.IsSameDocument() &&
         LetNativeDebuggerPageGo(navigation.GetFrameTreeNodeId(), std::move(resume));
}

class LeaveCondition final : public content::CommitDeferringCondition {
 public:
  using content::CommitDeferringCondition::CommitDeferringCondition;

 private:
  // content::CommitDeferringCondition:
  Result WillCommitNavigation(base::OnceClosure resume) override {
    return WaitsForTheStop(GetNavigationHandle(), std::move(resume)) ? Result::kDefer
                                                                     : Result::kProceed;
  }
  const char* TraceEventName() const override { return "NativeDebuggerLeaveCondition"; }
};

class LeaveThrottle final : public content::NavigationThrottle {
 public:
  using content::NavigationThrottle::NavigationThrottle;

 private:
  // content::NavigationThrottle:
  ThrottleCheckResult WillCommitWithoutUrlLoader() override {
    return WaitsForTheStop(*navigation_handle(),
                           base::BindOnce(&LeaveThrottle::Go, weak_factory_.GetWeakPtr()))
               ? DEFER
               : PROCEED;
  }
  const char* GetNameForLogging() override { return "NativeDebuggerLeaveThrottle"; }

  void Go() { Resume(); }

  // The navigation can be cancelled while it waits.
  base::WeakPtrFactory<LeaveThrottle> weak_factory_{this};
};

}  // namespace

void AddNativeDebuggerLeaveCondition(
    content::NavigationHandle& navigation,
    std::vector<std::unique_ptr<content::CommitDeferringCondition>>& conditions) {
  if (IsNativeDebuggerPauseEnabled()) {
    conditions.push_back(std::make_unique<LeaveCondition>(navigation));
  }
}

void AddNativeDebuggerLeaveThrottle(content::NavigationThrottleRegistry& registry) {
  if (IsNativeDebuggerPauseEnabled()) {
    registry.AddThrottle(std::make_unique<LeaveThrottle>(registry));
  }
}

}  // namespace reb
