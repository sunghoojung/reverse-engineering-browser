// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// Portable stand-ins for the pinned Chromium types the CORS preflight capture
// reads (protocol/native-network-v3.md "CORS preflights"): the DevTools
// observer's request and response info, network::cors, url::Origin and
// net::HttpUtil::IsSafeHeader. Used only by the overlay harnesses under tools/,
// after the types their chromium_stubs.h declares.
#ifndef REB_TOOLS_NATIVE_TEST_SUPPORT_CORS_PREFLIGHT_STUB_H_
#define REB_TOOLS_NATIVE_TEST_SUPPORT_CORS_PREFLIGHT_STUB_H_

#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <utility>

namespace base {
inline std::string ToLowerASCII(std::string_view text) {
  std::string lower(text);
  for (char& value : lower) {
    if (value >= 'A' && value <= 'Z') {
      value = static_cast<char>(value + ('a' - 'A'));
    }
  }
  return lower;
}
}  // namespace base

namespace url {
class Origin {
 public:
  explicit Origin(std::string host) : host_(std::move(host)) {}
  static Origin Create(const GURL& url) {
    Origin origin{std::string(url.host())};
    origin.scheme_ = url.scheme();
    return origin;
  }
  const std::string& scheme() const { return scheme_; }
  const std::string& host() const { return host_; }
  std::string Serialize() const { return scheme_ + "://" + host_; }

 private:
  std::string scheme_ = "https", host_;
};
}  // namespace url

namespace net {
enum Error {
  OK = 0,
  ERR_FAILED = -2,
  ERR_ABORTED = -3,
  ERR_INSUFFICIENT_RESOURCES = -12,
  ERR_BLOCKED_BY_CLIENT = -20,
  ERR_BLOCKED_BY_ADMINISTRATOR = -22,
  ERR_NETWORK_ACCESS_REVOKED = -33,
  ERR_BLOCKED_BY_FINGERPRINTING_PROTECTION = -34,
  ERR_LOCAL_NETWORK_PERMISSION_MISSING = -36,
  ERR_CONNECTION_REFUSED = -102,
  ERR_INVALID_RESPONSE = -320,
  ERR_CACHED_IP_ADDRESS_SPACE_BLOCKED_BY_LOCAL_NETWORK_ACCESS_POLICY = -384,
  ERR_BLOCKED_BY_LOCAL_NETWORK_ACCESS_CHECKS = -385,
};
struct HttpUtil {
  static bool IsSafeHeader(std::string_view name, std::string_view) { return name != "Cookie"; }
};
}  // namespace net

namespace network {
namespace mojom {
enum class RedirectMode { kFollow = 0, kError = 1, kManual = 2 };
enum class RequestMode {
  kSameOrigin = 0,
  kNoCors = 1,
  kCors = 2,
  kCorsWithForcedPreflight = 3,
  kNavigate = 4,
  kWebSocket = 5,
};
class URLRequestDevToolsInfo {
 public:
  std::string method = "OPTIONS";
  GURL url;
  net::ReferrerPolicy referrer_policy = net::ReferrerPolicy::NO_REFERRER;
  std::uint32_t resource_type = 13;
};
class URLResponseHeadDevToolsInfo {
 public:
  std::shared_ptr<net::HttpResponseHeaders> headers;
  std::string mime_type;
  std::int64_t encoded_data_length = 0;
  std::string alpn_negotiated_protocol;
  net::IPEndPoint remote_endpoint;
  bool emitted_extra_info = false;
};
}  // namespace mojom
namespace cors {
// As at the pin: past the first test the initiator is read in every build, and
// only a DCHECK says that it must be there. The stand-in stops where Chromium
// would read an empty optional.
inline bool ShouldCheckCors(const GURL& url,
                            const std::optional<url::Origin>& initiator,
                            mojom::RequestMode mode) {
  if (mode == mojom::RequestMode::kNavigate || mode == mojom::RequestMode::kNoCors) {
    return false;
  }
  if (!initiator) {
    std::fputs("network::cors::ShouldCheckCors read an empty request_initiator\n", stderr);
    std::abort();
  }
  return initiator->host() != url.host();
}
inline bool IsCorsEnabledRequestMode(mojom::RequestMode mode) {
  return mode == mojom::RequestMode::kCors || mode == mojom::RequestMode::kCorsWithForcedPreflight;
}
inline bool IsCorsSafelistedMethod(const std::string& method) {
  return method == "GET" || method == "HEAD" || method == "POST";
}
inline bool IsCorsSafelistedHeader(const std::string& name, const std::string& value) {
  return name == "accept" || (name == "content-type" && value.find("json") == std::string::npos);
}
}  // namespace cors
}  // namespace network

#endif  // REB_TOOLS_NATIVE_TEST_SUPPORT_CORS_PREFLIGHT_STUB_H_
