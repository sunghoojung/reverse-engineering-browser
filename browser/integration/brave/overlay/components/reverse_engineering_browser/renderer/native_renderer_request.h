// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_RENDERER_REQUEST_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_RENDERER_REQUEST_H_

#include <cstddef>
#include <cstdint>
#include <string_view>

#include "brave/components/reverse_engineering_browser/common/native_network_scope.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"

namespace reb {

// Held by the Blink loader for one recorded request_initiated, so a request
// the browser proxy never sees can still finish. A default value means the
// request was not recorded; every method is then a field read.
struct NativeRendererRequest final {
  std::uint64_t generation = 0;
  std::uint64_t session_id = 0;
  std::uint64_t initiated_sequence = 0;
  std::uint64_t initiated_time_ns = 0;
  std::uint64_t frame_id = 0;
  std::uint32_t thread_id = 0;
  std::uint32_t request_id = 0;
  std::int32_t status_code = 0;
  std::uint16_t flags = 0;
  NativeSchemeClass scheme_class = NativeSchemeClass::kNotRecorded;

  [[nodiscard]] constexpr bool recorded() const noexcept { return generation != 0; }

  constexpr void NoteResponse(const int response_status,
                              const bool from_service_worker,
                              const bool from_cache) noexcept {
    if (!recorded())
      return;
    status_code = response_status;
    if (from_service_worker)
      flags |= static_cast<std::uint16_t>(NativeProbeFlag::kFromServiceWorker);
    if (from_cache)
      flags |= static_cast<std::uint16_t>(NativeProbeFlag::kFromCache);
  }

  // data:, blob: and other local schemes, and responses a service worker
  // supplied, never reach the browser proxy that finishes proxied requests.
  [[nodiscard]] constexpr bool AnsweredInRenderer() const noexcept {
    return recorded() &&
           (!IsProxiedSchemeClass(scheme_class) ||
            (flags & static_cast<std::uint16_t>(NativeProbeFlag::kFromServiceWorker)) != 0);
  }
};

// How a request the renderer finishes ended.
struct NativeRendererEnd final {
  // Starts the URL's path and query of target_length.
  std::string_view target;
  std::size_t target_length = 0;
  int port = -1;
  // Names the artifact that keeps a long target; only with the whole target.
  std::string_view host = {};
  std::int32_t error_code = 0;
  std::int64_t encoded_data_length = 0;
  std::int64_t decoded_body_length = 0;
  std::string_view failure = "failed";
};

// Why Blink refused a request before any loader existed for it.
enum class NativeBlockedReason : std::uint8_t {
  kOther,
  kCsp,
  kMixedContent,
  kSameOriginMode,
  kNoCorsRedirectMode,
  kUnsupportedScheme,
  kIntegrityPolicy,
  kSubresourceFilter,
  kInspector,
  kUrlCredentials,
  kSvgImage,
  kSvgUseDataUrl,
};

// Blink gives four refusals the one reason "origin": a mode of same-origin on
// another origin's address, a `data:` address in an SVG <use>, an address with a
// user name or a password in it, and any other load of an SVG image.
[[nodiscard]] constexpr NativeBlockedReason NativeOriginBlockedReason(
    const bool same_origin_mode_crossed,
    const bool data_url,
    const bool credentials) noexcept {
  return data_url                   ? NativeBlockedReason::kSvgUseDataUrl
         : same_origin_mode_crossed ? NativeBlockedReason::kSameOriginMode
         : credentials              ? NativeBlockedReason::kUrlCredentials
                                    : NativeBlockedReason::kSvgImage;
}

// The request_failed payload that names the reason
// (protocol/native-network-v3.md); a switch, so a new reason needs a name.
[[nodiscard]] constexpr std::string_view NativeBlockedPayload(
    const NativeBlockedReason reason) noexcept {
  switch (reason) {
    case NativeBlockedReason::kOther:
      break;
    case NativeBlockedReason::kCsp:
      return "blocked_before_network; csp";
    case NativeBlockedReason::kMixedContent:
      return "blocked_before_network; mixed_content";
    case NativeBlockedReason::kSameOriginMode:
      return "blocked_before_network; same_origin_mode";
    case NativeBlockedReason::kNoCorsRedirectMode:
      return "blocked_before_network; no_cors_redirect_mode";
    case NativeBlockedReason::kUnsupportedScheme:
      return "blocked_before_network; unsupported_scheme";
    case NativeBlockedReason::kIntegrityPolicy:
      return "blocked_before_network; integrity_policy";
    case NativeBlockedReason::kSubresourceFilter:
      return "blocked_before_network; subresource_filter";
    case NativeBlockedReason::kInspector:
      return "blocked_before_network; inspector";
    case NativeBlockedReason::kUrlCredentials:
      return "blocked_before_network; url_credentials";
    case NativeBlockedReason::kSvgImage:
      return "blocked_before_network; svg_image";
    case NativeBlockedReason::kSvgUseDataUrl:
      return "blocked_before_network; svg_use_data_url";
  }
  return "blocked_before_network; other";
}

// Its error code: Blink cancels such a request without a net error, so the
// record has the one Chromium names a refusal with, ERR_BLOCKED_BY_CSP or
// ERR_BLOCKED_BY_CLIENT. Numbers, because the sink does not build on //net.
[[nodiscard]] constexpr std::int32_t NativeBlockedError(const NativeBlockedReason reason) noexcept {
  return reason == NativeBlockedReason::kCsp ? -30 : -20;
}

// Whether content::ServiceWorkerSubresourceLoader ends a request itself, so the
// renderer finishes it (protocol/native-network-v3.md): it sent no response (a
// sent one carries from_service_worker, and the loader's client finishes that
// row), it has not ended the request already, and no race network request it
// started answered the page (the browser proxy recorded that answer).
[[nodiscard]] constexpr bool NativeServiceWorkerEndsRequest(const bool response_sent,
                                                            const bool completed,
                                                            const bool network_answered) noexcept {
  return !response_sent && !completed && !network_answered;
}

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_RENDERER_REQUEST_H_
