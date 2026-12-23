// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_NETWORK_HEADERS_HOOK_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_NETWORK_HEADERS_HOOK_H_

#include <cstdint>
#include <string_view>
#include <vector>

#include "base/component_export.h"
#include "base/memory/raw_ptr.h"
#include "services/network/public/mojom/http_raw_headers.mojom.h"

namespace net {
struct CookieWithAccessResult;
struct CookieAndLineWithAccessResult;
class HttpRequestHeaders;
}  // namespace net

namespace network {
struct URLLoaderCompletionStatus;
namespace mojom {
class URLRequestDevToolsInfo;
class URLResponseHeadDevToolsInfo;
}  // namespace mojom
}  // namespace network

namespace reb {

// The raw header notifications the network service sends content's
// NetworkServiceDevToolsObserver (protocol/native-network-v3.md). Content calls
// Notify before its DevTools dispatch; the browser sink registers an observer
// only for content-capture sessions. Both run on the UI thread.
enum class NativeNetworkHeadersKind : std::uint8_t {
  kRawRequest = 1,
  kEarlyHints = 2,
  kRawResponse = 3,
};

// The cookie list of a raw request (sent) or raw response (received), with
// each cookie's inclusion status; null for other notifications.
struct NativeNetworkCookies final {
  raw_ptr<const std::vector<net::CookieWithAccessResult>> sent = nullptr;
  raw_ptr<const std::vector<net::CookieAndLineWithAccessResult>> received = nullptr;
};

// `response_code` is a raw response's HTTP status, 0 for other notifications.
using NativeNetworkHeadersObserver =
    void (*)(NativeNetworkHeadersKind kind,
             std::string_view devtools_request_id,
             const std::vector<network::mojom::HttpRawHeaderPairPtr>& headers,
             NativeNetworkCookies cookies,
             std::int32_t response_code);

// `expires_at_monotonic_ns` is the session's expiry on the TimeTicks clock.
COMPONENT_EXPORT(REB_NETWORK_HEADERS_HOOK)
void SetNativeNetworkHeadersObserver(NativeNetworkHeadersObserver observer,
                                     std::uint64_t expires_at_monotonic_ns = 0) noexcept;

// Whether a current, unexpired content-capture session with the Network
// category registered an observer. Chromium patch 0058 gives the early-hints
// preload factory an agentless DevTools observer only then, so a factory
// created outside such a session is built exactly as without the patch.
COMPONENT_EXPORT(REB_NETWORK_HEADERS_HOOK)
bool NativeNetworkHeadersObserved() noexcept;

// One atomic load when no observer is registered.
COMPONENT_EXPORT(REB_NETWORK_HEADERS_HOOK)
void NotifyNativeNetworkHeaders(NativeNetworkHeadersKind kind,
                                std::string_view devtools_request_id,
                                const std::vector<network::mojom::HttpRawHeaderPairPtr>& headers,
                                NativeNetworkCookies cookies = {},
                                std::int32_t response_code = 0);

// One notification of a CORS preflight the network service sent before a
// cross-origin request, in the order it sends them: the request, then its
// response if it got one, then its end (Chromium patch 0079). `id` names the
// preflight and, on kRequest alone, `asking_id` the DevTools ID of the request
// it was sent for, empty when that has none. The pointers live only for the
// call: `request` and `request_headers` on kRequest, `response` on kResponse
// and `status` on kCompleted.
struct NativeCorsPreflight final {
  enum class Stage : std::uint8_t { kRequest = 1, kResponse = 2, kCompleted = 3 };
  Stage stage = Stage::kRequest;
  std::string_view id;
  std::string_view asking_id;
  raw_ptr<const network::mojom::URLRequestDevToolsInfo> request = nullptr;
  raw_ptr<const net::HttpRequestHeaders> request_headers = nullptr;
  raw_ptr<const network::mojom::URLResponseHeadDevToolsInfo> response = nullptr;
  raw_ptr<const network::URLLoaderCompletionStatus> status = nullptr;
};
using NativeCorsPreflightObserver = void (*)(const NativeCorsPreflight& preflight);

// Any session with the Network category registers one, content capture or not.
// The network service reports a preflight only for a request that has a DevTools
// ID, which the sink gives with content capture, and to a factory that has an
// observer. The sink counts the rest from the request itself.
COMPONENT_EXPORT(REB_NETWORK_HEADERS_HOOK)
void SetNativeCorsPreflightObserver(NativeCorsPreflightObserver observer) noexcept;

// One atomic load, so that content builds a notification only for an observer.
COMPONENT_EXPORT(REB_NETWORK_HEADERS_HOOK)
bool NativeCorsPreflightsObserved() noexcept;

COMPONENT_EXPORT(REB_NETWORK_HEADERS_HOOK)
void NotifyNativeCorsPreflight(const NativeCorsPreflight& preflight);

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_NETWORK_HEADERS_HOOK_H_
