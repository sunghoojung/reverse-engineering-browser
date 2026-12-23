// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/common/native_websocket_hook.h"

#include <atomic>

#include "services/network/public/mojom/websocket.mojom.h"
#include "services/network/public/mojom/websocket_observer.mojom.h"

namespace reb {

namespace {
std::atomic<NativeWebSocketAttemptObserver> g_attempt_observer{nullptr};
std::atomic<NativeUnrecordedConnectionObserver> g_unrecorded_observer{nullptr};
}  // namespace

void SetNativeWebSocketObservers(const NativeWebSocketAttemptObserver attempt,
                                 const NativeUnrecordedConnectionObserver unrecorded) noexcept {
  g_attempt_observer.store(attempt, std::memory_order_release);
  g_unrecorded_observer.store(unrecorded, std::memory_order_release);
}

bool NativeWebSocketsObserved() noexcept {
  return g_attempt_observer.load(std::memory_order_acquire) != nullptr;
}

mojo::PendingRemote<network::mojom::WebSocketObserver> ObserveNativeWebSocket(
    const NativeWebSocketAttempt& attempt,
    mojo::PendingRemote<network::mojom::WebSocketHandshakeClient>& client) {
  if (const NativeWebSocketAttemptObserver observer =
          g_attempt_observer.load(std::memory_order_acquire)) [[unlikely]] {
    return observer(attempt, client);
  }
  return {};
}

void NoteNativeUnrecordedConnection(content::BrowserContext* const context,
                                    const std::uint8_t exclusion_class) {
  if (const NativeUnrecordedConnectionObserver observer =
          g_unrecorded_observer.load(std::memory_order_acquire)) [[unlikely]] {
    observer(context, exclusion_class);
  }
}

}  // namespace reb
