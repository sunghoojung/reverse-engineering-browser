// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_REQUEST_NAMESPACE_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_REQUEST_NAMESPACE_H_

#include <cstdint>

namespace reb {

// Ordinals of content::ContentBrowserClient::URLLoaderFactoryType at pinned
// Chromium 157.0.8103.79. The Brave proxy patch static_asserts each value.
// Renderer-issued subresource factories are the only ones whose
// CreateLoaderAndStart request id is the renderer's GenerateRequestId().
enum class NativeUrlLoaderFactoryKind : int {
  kNavigation = 0,
  kDownload = 1,
  kDocumentSubResource = 2,
  kWorkerMainResource = 3,
  kWorkerSubResource = 4,
  kServiceWorkerScript = 5,
  kServiceWorkerSubResource = 6,
  kPrefetch = 7,
  kDevTools = 8,
  kEarlyHints = 9,
};

// A CORS preflight has no request ID of Brave's, whose counter starts at 1 for
// each profile, so the sink numbers it from here: apart from every such ID and
// below 2^53, where JavaScript still holds it exactly.
inline constexpr std::uint64_t kNativePreflightRequestBase = std::uint64_t{1} << 52U;

// What a service worker answered a renderer's request with has none either: the
// proxy never sees that request.
inline constexpr std::uint64_t kNativeWorkerAnswerRequestBase =
    kNativePreflightRequestBase + (std::uint64_t{1} << 51U);

[[nodiscard]] constexpr bool IsNativePreflightRequest(const std::uint64_t request_id) noexcept {
  return request_id > kNativePreflightRequestBase && request_id <= kNativeWorkerAnswerRequestBase;
}

[[nodiscard]] constexpr bool IsNativeWorkerAnswerRequest(const std::uint64_t request_id) noexcept {
  return request_id > kNativeWorkerAnswerRequestBase && request_id < (std::uint64_t{1} << 53U);
}

inline bool NativeRendererIssuedRequestId(int factory_type) noexcept {
  return factory_type == static_cast<int>(NativeUrlLoaderFactoryKind::kDocumentSubResource) ||
         factory_type == static_cast<int>(NativeUrlLoaderFactoryKind::kWorkerSubResource) ||
         factory_type == static_cast<int>(NativeUrlLoaderFactoryKind::kServiceWorkerSubResource);
}

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_REQUEST_NAMESPACE_H_
