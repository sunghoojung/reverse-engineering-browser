// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_WEBSOCKET_HOOK_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_WEBSOCKET_HOOK_H_

#include <cstdint>
#include <string>
#include <vector>

#include "base/component_export.h"
#include "base/memory/stack_allocated.h"
#include "mojo/public/cpp/bindings/pending_remote.h"
#include "services/network/public/mojom/websocket.mojom-forward.h"
#include "services/network/public/mojom/websocket_observer.mojom-forward.h"

class GURL;

namespace content {
class BrowserContext;
class RenderFrameHost;
}  // namespace content

namespace url {
class Origin;
}

namespace reb {

// Which of a page's threads or workers opened a WebSocket.
enum class NativeWebSocketOwner : std::uint8_t {
  kDocument,
  kDedicatedWorker,
  kSharedWorker,
  kServiceWorker,
};

// What content knows of a WebSocket it is about to ask the network service
// for. Read during the call only.
struct NativeWebSocketAttempt final {
  STACK_ALLOCATED();

 public:
  content::BrowserContext* context = nullptr;
  // The document's, or a dedicated worker's; null for other workers.
  content::RenderFrameHost* frame = nullptr;
  int render_process_id = -1;
  NativeWebSocketOwner owner = NativeWebSocketOwner::kDocument;
  const url::Origin* origin = nullptr;
  const GURL* url = nullptr;
  const std::vector<std::string>* requested_protocols = nullptr;
  // Null when the network service adds its own.
  const std::string* user_agent = nullptr;
  // The renderer's own record of the connection, or 0 without one.
  std::int32_t renderer_request_id = 0;
};

// Content's WebSocket connector to the browser's recorder
// (protocol/native-websocket-v1.md), UI thread. A recorded connection's
// `client` is replaced by one that passes everything on, and the network
// service reports to the returned observer. Null changes nothing.
using NativeWebSocketAttemptObserver = mojo::PendingRemote<network::mojom::WebSocketObserver> (*)(
    const NativeWebSocketAttempt& attempt,
    mojo::PendingRemote<network::mojom::WebSocketHandshakeClient>& client);

// Counts a connection of a kind no session records, by exclusion class.
using NativeUnrecordedConnectionObserver = void (*)(content::BrowserContext* context,
                                                    std::uint8_t exclusion_class);

// Both null to stop.
COMPONENT_EXPORT(REB_NETWORK_HEADERS_HOOK)
void SetNativeWebSocketObservers(NativeWebSocketAttemptObserver attempt,
                                 NativeUnrecordedConnectionObserver unrecorded) noexcept;

// One atomic load. Until it is true content collects nothing.
COMPONENT_EXPORT(REB_NETWORK_HEADERS_HOOK)
bool NativeWebSocketsObserved() noexcept;

COMPONENT_EXPORT(REB_NETWORK_HEADERS_HOOK)
mojo::PendingRemote<network::mojom::WebSocketObserver> ObserveNativeWebSocket(
    const NativeWebSocketAttempt& attempt,
    mojo::PendingRemote<network::mojom::WebSocketHandshakeClient>& client);

// One atomic load when nothing observes. UI thread.
COMPONENT_EXPORT(REB_NETWORK_HEADERS_HOOK)
void NoteNativeUnrecordedConnection(content::BrowserContext* context, std::uint8_t exclusion_class);

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_WEBSOCKET_HOOK_H_
