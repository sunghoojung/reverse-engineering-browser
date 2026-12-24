// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/common/native_page_close_hook.h"

#include <atomic>

namespace reb {

namespace {
std::atomic<NativePageCloseObserver> g_observer{nullptr};
}  // namespace

void SetNativePageCloseObserver(const NativePageCloseObserver observer) noexcept {
  g_observer.store(observer, std::memory_order_release);
}

void NotifyNativePageClose(const std::int32_t frame_tree_node_id) {
  if (const NativePageCloseObserver observer = g_observer.load(std::memory_order_acquire)) {
    observer(frame_tree_node_id);
  }
}

}  // namespace reb
