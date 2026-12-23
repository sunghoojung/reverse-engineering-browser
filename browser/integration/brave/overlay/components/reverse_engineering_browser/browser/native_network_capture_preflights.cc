// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// CORS preflights (protocol/native-network-v3.md "CORS preflights"). The
// network service sends them itself, so no loader factory of the proxy sees
// one; it reports each to the DevTools observer of the request's factory.

#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/location.h"
#include "base/numerics/safe_conversions.h"
#include "base/strings/string_util.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "brave/components/reverse_engineering_browser/browser/native_network_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_probe_session.h"
#include "brave/components/reverse_engineering_browser/common/native_network_headers_hook.h"
#include "brave/components/reverse_engineering_browser/common/native_network_scope.h"
#include "brave/components/reverse_engineering_browser/common/native_request_namespace.h"
#include "net/base/net_errors.h"
#include "net/http/http_request_headers.h"
#include "net/http/http_response_headers.h"
#include "net/http/http_util.h"
#include "services/network/public/cpp/cors/cors.h"
#include "services/network/public/cpp/resource_request.h"
#include "services/network/public/cpp/url_loader_completion_status.h"
#include "services/network/public/mojom/devtools_observer.mojom.h"
#include "services/network/public/mojom/fetch_api.mojom.h"
#include "services/network/public/mojom/url_response_head.mojom.h"

namespace reb {

namespace {

// Raw blocks kept until a preflight claims them. Few requests have an ID that
// is neither the sink's nor a tracked request's, and a block is claimed within
// moments, so this many never holds up a preflight's.
constexpr std::size_t kUnclaimedBlocks = 64;
// How long a report of a preflight can trail the end of the request it was sent
// for: the two arrive on pipes that are not ordered with each other.
constexpr std::int64_t kPreflightReportWaitNs = 2'000'000'000;

// The rule of the network service's NeedsPreflight for a request's headers,
// whose own functions are not open to the browser process. A redirect that
// changes the method drops the body and the headers that describe it
// (net::RedirectUtil::UpdateHttpRequest), so those are judged apart.
bool HeadersAskForPreflight(const network::ResourceRequest& request, const bool with_body) {
  constexpr std::size_t kSafelistedValueBytes = 1024;
  std::size_t safelisted_bytes = 0;
  for (const auto& header : request.headers.GetHeaderVector()) {
    if (!net::HttpUtil::IsSafeHeader(header.key, header.value)) {
      continue;
    }
    const std::string name = base::ToLowerASCII(header.key);
    if (!with_body && (name == "content-type" || name == "content-encoding" ||
                       name == "content-language" || name == "content-location")) {
      continue;
    }
    if (request.is_revalidating &&
        (name == "if-modified-since" || name == "if-none-match" || name == "cache-control")) {
      continue;
    }
    if (!network::cors::IsCorsSafelistedHeader(name, header.value)) {
      return true;
    }
    safelisted_bytes += header.value.size();
  }
  return safelisted_bytes > kSafelistedValueBytes;
}

}  // namespace

void NativeNetworkCaptureSink::RecordCorsPreflight(const NativeCorsPreflight& preflight) noexcept {
  if (!IsEnabled()) {
    return;
  }
  switch (preflight.stage) {
    case NativeCorsPreflight::Stage::kRequest:
      if (preflight.request && preflight.request_headers) {
        StartPreflight(preflight);
      }
      return;
    case NativeCorsPreflight::Stage::kCompleted:
      if (preflight.status) {
        EndPreflight(preflight.id, *preflight.status, {});
      }
      return;
    case NativeCorsPreflight::Stage::kResponse:
      break;
  }
  if (!preflight.response) {
    return;
  }
  const network::mojom::URLResponseHeadDevToolsInfo& info = *preflight.response;
  NativeProbeHeader row;
  {
    base::AutoLock lock(header_lock_);
    const auto found = open_preflights_.find(preflight.id);
    if (found == open_preflights_.end()) {
      return;
    }
    found->second.received_length = info.encoded_data_length;
    row = found->second.row;
  }
  network::mojom::URLResponseHead head;
  head.headers = info.headers;
  head.mime_type = info.mime_type;
  head.encoded_data_length = info.encoded_data_length;
  head.alpn_negotiated_protocol = info.alpn_negotiated_protocol;
  head.remote_endpoint = info.remote_endpoint;
  head.emitted_extra_info = info.emitted_extra_info;
  static_cast<void>(RecordResponseStarted(row.request_id, 0, 0, row.tab_id, row.frame_id,
                                          row.browser_context_id_high, row.browser_context_id_low,
                                          head));
}

void NativeNetworkCaptureSink::StartPreflight(const NativeCorsPreflight& preflight) {
  OpenPreflight open;
  NativeBrowserRequestOwner owner;
  bool asking_ended = false;
  {
    base::AutoLock lock(header_lock_);
    TrackedHeaders* const asking =
        open_preflights_.size() < kNativeHeaderTrackedRequests
            ? HeadersOf(preflight.asking_id, NativeNetworkHeadersKind::kRawRequest)
            : nullptr;
    if (asking) {
      open.row = asking->open.parent;
      open.asking_request_id = open.row.request_id;
      open.row.request_id = kNativePreflightRequestBase + ++preflights_;
      owner.asking_start = asking->start_sequence;
      owner.service_worker_version = asking->owner.service_worker_version;
      owner.extension =
          asking->owner.extension ? asking->owner.extension : asking->owner.renderer_extension;
      asking_ended = asking->ended;
    }
  }
  if (owner.asking_start == 0) {
    NativeProbeSession::Get().NoteBrowserRequestExcluded(kNativeCorsPreflightExclusion);
    return;
  }
  network::ResourceRequest request;
  request.method = preflight.request->method;
  request.url = preflight.request->url;
  request.referrer_policy = preflight.request->referrer_policy;
  request.resource_type = base::saturated_cast<int>(preflight.request->resource_type);
  request.headers = *preflight.request_headers;
  const NativeProbeHeader row = open.row;
  RecordRequestStarted(row.request_id, 0, 0, row.tab_id, row.frame_id, row.browser_context_id_high,
                       row.browser_context_id_low, request, NativeLoaderKind::kCorsPreflight,
                       owner);
  const std::uint64_t asking_request_id = open.asking_request_id;
  std::vector<UnclaimedBlock> claimed;
  {
    base::AutoLock lock(header_lock_);
    if (const auto tracked = tracked_headers_.find(row.request_id);
        tracked != tracked_headers_.end()) {
      tracked->second.devtools_id = std::string(preflight.id);
    }
    open_preflights_.insert_or_assign(std::string(preflight.id), std::move(open));
    for (auto block = unclaimed_blocks_.begin(); block != unclaimed_blocks_.end();) {
      if (block->devtools_id == preflight.id) {
        claimed.push_back(std::move(*block));
        block = unclaimed_blocks_.erase(block);
      } else {
        ++block;
      }
    }
  }
  for (const UnclaimedBlock& block : claimed) {
    RecordNetworkHeaders(block.kind, block.devtools_id, block.headers,
                         {.sent = block.sent ? &*block.sent : nullptr,
                          .received = block.received ? &*block.received : nullptr},
                         block.response_code);
  }
  if (asking_ended) {
    ExpirePreflightsOf(asking_request_id);
  }
}

void NativeNetworkCaptureSink::EndPreflight(const std::string_view id,
                                            const network::URLLoaderCompletionStatus& status,
                                            const std::string_view disposition) {
  OpenPreflight open;
  {
    base::AutoLock lock(header_lock_);
    const auto found = open_preflights_.find(id);
    if (found == open_preflights_.end()) {
      return;
    }
    open = found->second;
    open_preflights_.erase(found);
  }
  network::URLLoaderCompletionStatus end = status;
  // The status of a preflight that was answered carries no size. What is known
  // is what the response head took on the network.
  if (end.encoded_data_length.InBytes() == 0 && open.received_length > 0) {
    end.encoded_data_length = base::ByteSize(static_cast<std::uint64_t>(open.received_length));
  }
  const NativeProbeHeader& row = open.row;
  RecordRequestCompleted(row.request_id, 0, 0, row.tab_id, row.frame_id,
                         row.browser_context_id_high, row.browser_context_id_low, end, disposition);
}

void NativeNetworkCaptureSink::ExpirePreflightsOf(const std::uint64_t asking_request_id) {
  std::vector<std::string> ids;
  {
    base::AutoLock lock(header_lock_);
    for (const auto& [id, open] : open_preflights_) {
      if (open.asking_request_id == asking_request_id) {
        ids.push_back(id);
      }
    }
  }
  if (ids.empty() || !base::SequencedTaskRunner::HasCurrentDefault()) {
    return;
  }
  base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE,
      base::BindOnce(
          [](const std::uint64_t for_generation, const std::vector<std::string>& open) {
            NativeNetworkCaptureSink& sink = Get();
            if (sink.generation() != for_generation) {
              return;
            }
            for (const std::string& id : open) {
              sink.EndPreflight(id, network::URLLoaderCompletionStatus(net::ERR_ABORTED),
                                "proxy_destroyed");
            }
          },
          generation(), std::move(ids)),
      base::Nanoseconds(kPreflightReportWaitNs));
}

void NativeNetworkCaptureSink::StartUnreportedCors(
    const std::uint64_t request_id,
    const network::ResourceRequest& request) noexcept {
  // A renderer writes both, and network::cors reads the origin unchecked.
  if (!network::cors::IsCorsEnabledRequestMode(request.mode) || !request.request_initiator) {
    return;
  }
  UnreportedCors cors{.initiator = *request.request_initiator, .method = request.method};
  cors.asks = request.mode == network::mojom::RequestMode::kCorsWithForcedPreflight ||
              HeadersAskForPreflight(request, false);
  cors.body_asks = HeadersAskForPreflight(request, true);
  if (!cors.asks && !cors.body_asks && network::cors::IsCorsSafelistedMethod(cors.method)) {
    // No redirect adds a header or turns a method into an unsafe one.
    return;
  }
  CountUnreportedPreflight(cors, request.url);
  // With the redirect mode `error` the request fails at a redirect, and with
  // `manual` the page gets the redirect itself: none is followed, so none asks.
  if (request.redirect_mode == network::mojom::RedirectMode::kFollow) {
    unreported_cors_.insert_or_assign(request_id, std::move(cors));
  }
}

void NativeNetworkCaptureSink::RedirectUnreportedCors(
    const std::uint64_t request_id,
    const net::RedirectInfo& redirect_info) noexcept {
  const auto found = unreported_cors_.find(request_id);
  if (found == unreported_cors_.end()) {
    return;
  }
  UnreportedCors& cors = found->second;
  if (redirect_info.new_method != cors.method) {
    cors.method = redirect_info.new_method;
    cors.body_asks = false;
  }
  CountUnreportedPreflight(cors, redirect_info.new_url);
}

void NativeNetworkCaptureSink::CountUnreportedPreflight(UnreportedCors& cors, const GURL& url) {
  cors.crossed = cors.crossed || network::cors::ShouldCheckCors(url, cors.initiator,
                                                                network::mojom::RequestMode::kCors);
  if (cors.crossed &&
      (cors.asks || cors.body_asks || !network::cors::IsCorsSafelistedMethod(cors.method))) {
    NativeProbeSession::Get().NoteBrowserRequestExcluded(kNativeCorsPreflightExclusion);
  }
}

void NativeNetworkCaptureSink::KeepUnclaimedBlock(
    const NativeNetworkHeadersKind kind,
    const std::string_view devtools_request_id,
    const std::vector<network::mojom::HttpRawHeaderPairPtr>& headers,
    const NativeNetworkCookies cookies,
    const std::int32_t response_code) {
  if (devtools_request_id.empty() || kind == NativeNetworkHeadersKind::kEarlyHints) {
    return;
  }
  UnclaimedBlock block;
  block.kind = kind;
  block.devtools_id = std::string(devtools_request_id);
  block.headers.reserve(headers.size());
  for (const auto& header : headers) {
    if (header) {
      block.headers.push_back(network::mojom::HttpRawHeaderPair::New(header->key, header->value));
    }
  }
  if (cookies.sent) {
    block.sent = *cookies.sent;
  }
  if (cookies.received) {
    block.received = *cookies.received;
  }
  block.response_code = response_code;
  if (unclaimed_blocks_.size() >= kUnclaimedBlocks) {
    unclaimed_blocks_.pop_front();
  }
  unclaimed_blocks_.push_back(std::move(block));
}

}  // namespace reb
