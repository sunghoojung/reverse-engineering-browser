// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// Stand-ins of the public navigation types the overlay holds a commit back with,
// each signature copied from the header at the pinned revision.
#ifndef REB_TOOLS_NATIVE_DEBUGGER_PAUSE_NAVIGATION_STUBS_H_
#define REB_TOOLS_NATIVE_DEBUGGER_PAUSE_NAVIGATION_STUBS_H_

#include <memory>
#include <utility>

#include "chromium_stubs.h"

namespace content {

// content/public/browser/navigation_handle.h
class NavigationHandle {
 public:
  NavigationHandle(FrameTreeNodeId frame, bool same_document)
      : frame_(frame), same_document_(same_document) {}
  FrameTreeNodeId GetFrameTreeNodeId() { return frame_; }
  bool IsSameDocument() const { return same_document_; }

 private:
  const FrameTreeNodeId frame_;
  const bool same_document_;
};

// content/public/browser/commit_deferring_condition.h
class CommitDeferringCondition {
 public:
  enum class Result { kProceed, kDefer, kCancelled };

  CommitDeferringCondition() = delete;
  explicit CommitDeferringCondition(NavigationHandle& navigation_handle)
      : navigation_handle_(navigation_handle) {}
  virtual ~CommitDeferringCondition() = default;
  virtual Result WillCommitNavigation(base::OnceClosure resume) = 0;
  virtual const char* TraceEventName() const = 0;
  NavigationHandle& GetNavigationHandle() const { return navigation_handle_; }

 private:
  NavigationHandle& navigation_handle_;
};

class NavigationThrottle;

// content/public/browser/navigation_throttle_registry.h
class NavigationThrottleRegistry {
 public:
  virtual ~NavigationThrottleRegistry() = default;
  virtual NavigationHandle& GetNavigationHandle() = 0;
  virtual void AddThrottle(std::unique_ptr<NavigationThrottle> navigation_throttle) = 0;
  // Not Chromium's: the end of a throttle's wait.
  virtual void ResumeFromThrottle() = 0;
};

// content/public/browser/navigation_throttle.h
class NavigationThrottle {
 public:
  enum ThrottleAction { PROCEED, DEFER, CANCEL, CANCEL_AND_IGNORE };
  class ThrottleCheckResult {
   public:
    ThrottleCheckResult(ThrottleAction action) : action_(action) {}  // NOLINT(runtime/explicit)
    ThrottleAction action() const { return action_; }

   private:
    ThrottleAction action_;
  };

  explicit NavigationThrottle(NavigationThrottleRegistry& registry) : registry_(registry) {}
  virtual ~NavigationThrottle() = default;
  virtual ThrottleCheckResult WillCommitWithoutUrlLoader() { return PROCEED; }
  virtual const char* GetNameForLogging() = 0;
  NavigationHandle* navigation_handle() const { return &registry_.GetNavigationHandle(); }

 protected:
  virtual void Resume() { registry_.ResumeFromThrottle(); }

 private:
  NavigationThrottleRegistry& registry_;
};

}  // namespace content

#endif  // REB_TOOLS_NATIVE_DEBUGGER_PAUSE_NAVIGATION_STUBS_H_
