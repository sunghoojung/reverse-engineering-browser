// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_PAGE_CLOSE_HOOK_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_PAGE_CLOSE_HOOK_H_

#include <cstdint>

#include "base/component_export.h"

namespace reb {

// Content is about to ask a page to run its goodbyes because its tab closes,
// UI thread. `frame_tree_node_id` is the page's outermost frame.
using NativePageCloseObserver = void (*)(std::int32_t frame_tree_node_id);

COMPONENT_EXPORT(REB_NETWORK_HEADERS_HOOK)
void SetNativePageCloseObserver(NativePageCloseObserver observer) noexcept;

// Does nothing, after one atomic load, when nothing observes.
COMPONENT_EXPORT(REB_NETWORK_HEADERS_HOOK)
void NotifyNativePageClose(std::int32_t frame_tree_node_id);

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_PAGE_CLOSE_HOOK_H_
