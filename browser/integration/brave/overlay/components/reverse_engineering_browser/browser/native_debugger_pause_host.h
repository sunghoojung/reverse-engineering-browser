// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_DEBUGGER_PAUSE_HOST_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_DEBUGGER_PAUSE_HOST_H_

#include "base/functional/callback_forward.h"
#include "content/public/browser/frame_tree_node_id.h"

namespace reb {

// The pausing debugger's command socket, protocol/native-debugger-pause-v1.md.
// Enabled only by --reb-native-debugger=<socket path>; without it nothing is
// created and nothing listens. Called on the browser UI thread before the
// first renderer launches.
[[nodiscard]] bool IsNativeDebuggerPauseEnabled();
void StartNativeDebuggerPauseHost();

// What the frame `leaving` shows is about to be replaced, or the tab it is the
// outermost frame of to close. If that takes the selected document away while a
// stop holds it, its authorization ends now, as `navigated`, and the page is let
// go: true, and `gone` runs in a task of its own once the page runs, or after
// kNativeDebuggerPauseLeaveMs. False, with `gone` not run, for a page that is
// not stopped: its breakpoints stay until it has gone. UI thread.
[[nodiscard]] bool LetNativeDebuggerPageGo(content::FrameTreeNodeId leaving,
                                           base::OnceClosure gone);

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_DEBUGGER_PAUSE_HOST_H_
