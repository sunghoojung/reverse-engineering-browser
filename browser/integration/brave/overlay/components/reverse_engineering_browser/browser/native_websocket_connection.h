// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_WEBSOCKET_CONNECTION_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_WEBSOCKET_CONNECTION_H_

#include <cstdint>
#include <optional>
#include <string>

#include "mojo/public/cpp/bindings/pending_remote.h"
#include "services/network/public/mojom/websocket.mojom.h"
#include "services/network/public/mojom/websocket_observer.mojom.h"

namespace reb {

// Follows the connection NativeWebSocketCapture knows as `request_id`: takes
// `client`, the page's, puts its own there for the network service, and returns
// what that service reports to. The handshake goes through here; once it is
// answered the page and the network service are connected to each other, and
// what is recorded is the network service's report. `headers_id` is how the
// recorder names the request's header blocks, none without content.
[[nodiscard]] mojo::PendingRemote<network::mojom::WebSocketObserver> FollowNativeWebSocket(
    std::uint64_t request_id,
    std::optional<std::string> headers_id,
    mojo::PendingRemote<network::mojom::WebSocketHandshakeClient>& client);

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_WEBSOCKET_CONNECTION_H_
