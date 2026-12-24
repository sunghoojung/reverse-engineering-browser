// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_WEBSOCKET_RELAY_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_WEBSOCKET_RELAY_H_

namespace reb {

// Follows every WebSocket that a page opens while NativeWebSocketCapture records
// (native_websocket_connection.h, protocol/native-websocket-v1.md): its handshake
// is relayed, and a connection that is open goes on when capture ends. Called at
// a session's start and stop, UI sequence; without it content is one atomic load
// away from stock.
void StartNativeWebSocketRelay() noexcept;
void StopNativeWebSocketRelay() noexcept;

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_WEBSOCKET_RELAY_H_
