// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_DEBUGGER_LEAVE_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_DEBUGGER_LEAVE_H_

#include <memory>
#include <vector>

namespace content {
class CommitDeferringCondition;
class NavigationHandle;
class NavigationThrottleRegistry;
}  // namespace content

namespace reb {

// A document stopped in the pausing debugger is let go before the navigation
// that replaces it commits, so that it first ends the task it was stopped in and
// then says its goodbyes: `pagehide`, `visibilitychange`, `unload`. Blink runs
// none of a stopped page's listeners. Both do nothing in a browser without the
// debugger, and neither changes where a navigation goes.

// For a navigation that loads something, or restores a page that was kept.
void AddNativeDebuggerLeaveCondition(
    content::NavigationHandle& navigation,
    std::vector<std::unique_ptr<content::CommitDeferringCondition>>& conditions);

// For one that commits without a loader, `about:blank` for instance.
void AddNativeDebuggerLeaveThrottle(content::NavigationThrottleRegistry& registry);

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_DEBUGGER_LEAVE_H_
