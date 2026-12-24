// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/browser/native_network_capture_sink.h"

#include <algorithm>
#include <array>
#include <bit>
#include <limits>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/numerics/safe_conversions.h"
#include "base/process/process_handle.h"
#include "base/task/bind_post_task.h"
#include "base/task/sequenced_task_runner.h"
#include "base/task/thread_pool.h"
#include "base/threading/platform_thread.h"
#include "base/time/time.h"
#include "brave/components/reverse_engineering_browser/browser/native_artifact_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_artifact_url.h"
#include "brave/components/reverse_engineering_browser/browser/native_probe_session.h"
#include "brave/components/reverse_engineering_browser/browser/native_response_body_capture.h"
#include "brave/components/reverse_engineering_browser/browser/native_tab_resolver.h"
#include "brave/components/reverse_engineering_browser/common/native_artifact_header.h"
#include "brave/components/reverse_engineering_browser/common/native_network_headers.h"
#include "brave/components/reverse_engineering_browser/common/native_network_request.h"
#include "brave/components/reverse_engineering_browser/common/native_network_response_body.h"
#include "brave/components/reverse_engineering_browser/common/native_network_scope.h"
#include "brave/components/reverse_engineering_browser/common/native_request_namespace.h"
#include "brave/components/reverse_engineering_browser/common/native_request_stack.h"
#include "content/public/browser/browser_context.h"
#include "crypto/hash.h"
#include "net/cookies/canonical_cookie.h"
#include "net/cookies/cookie_access_result.h"
#include "net/cookies/cookie_constants.h"
#include "net/cookies/cookie_inclusion_status.h"
#include "net/cookies/cookie_partition_key.h"
#include "net/http/http_request_headers.h"
#include "net/http/http_response_headers.h"
#include "net/url_request/redirect_info.h"
#include "services/network/public/cpp/data_element.h"
#include "services/network/public/cpp/resource_request.h"
#include "services/network/public/cpp/resource_request_body.h"
#include "services/network/public/cpp/url_loader_completion_status.h"
#include "services/network/public/mojom/url_response_head.mojom.h"
#include "url/gurl.h"
#include "url/url_constants.h"

namespace reb {

static_assert(kNativeRequestTargetMaxBytes == url::kMaxURLChars);

namespace {

void SetPayload(NativeProbeEvent& event,
                const std::string_view first,
                const std::string_view second = {},
                const std::string_view third = {},
                const std::string_view fourth = {},
                const std::string_view fifth = {}) noexcept {
  std::size_t written = 0;
  bool complete = true;
  for (const std::string_view value :
       std::array<std::string_view, 5>{first, second, third, fourth, fifth}) {
    const std::size_t available = event.inline_payload.size() - written;
    const std::size_t size = std::min(value.size(), available);
    std::transform(value.begin(), value.begin() + static_cast<std::ptrdiff_t>(size),
                   event.inline_payload.begin() + static_cast<std::ptrdiff_t>(written),
                   [](const char character) {
                     return static_cast<std::byte>(static_cast<unsigned char>(character));
                   });
    written += size;
    complete = complete && size == value.size();
  }
  event.header.payload_size = static_cast<std::uint32_t>(written);
  if (!complete) {
    event.header.flags |= static_cast<std::uint16_t>(NativeProbeFlag::kPayloadTruncated);
  }
}

NativeProbeEvent MakeNetworkEvent(const NativeProbeType type,
                                  const std::uint64_t sequence_number,
                                  const std::uint64_t monotonic_time_ns,
                                  const std::uint64_t session_id,
                                  const std::uint64_t request_id,
                                  const std::int32_t initiator_request_id,
                                  const std::uint32_t initiator_process_id,
                                  const std::uint32_t tab_id,
                                  const std::uint64_t frame_id,
                                  const std::uint64_t browser_context_id_high,
                                  const std::uint64_t browser_context_id_low) noexcept {
  NativeProbeEvent event;
  event.header.category = NativeProbeCategory::kNetwork;
  event.header.type = type;
  event.header.sequence_number = sequence_number;
  event.header.monotonic_time_ns = monotonic_time_ns;
  event.header.session_id = session_id;
  event.header.process_id = static_cast<std::uint32_t>(base::GetCurrentProcId());
  event.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  event.header.tab_id = tab_id;
  event.header.request_id = request_id;
  event.header.initiator_request_id = static_cast<std::uint32_t>(initiator_request_id);
  event.header.initiator_process_id = initiator_process_id;
  event.header.frame_id = frame_id;
  event.header.browser_context_id_high = browser_context_id_high;
  event.header.browser_context_id_low = browser_context_id_low;
  return event;
}

// A follow-up record for the same request: identical identity and time, its
// own browser sequence, and an explicit parent instead of inferred adjacency.
NativeProbeEvent MakeChildEvent(const NativeProbeType type,
                                const NativeProbeHeader& parent) noexcept {
  NativeProbeEvent event;
  event.header.category = NativeProbeCategory::kNetwork;
  event.header.type = type;
  event.header.sequence_number = NativeProbeSession::Get().NextBrowserSequence();
  event.header.monotonic_time_ns = parent.monotonic_time_ns;
  event.header.session_id = parent.session_id;
  event.header.process_id = parent.process_id;
  event.header.thread_id = parent.thread_id;
  event.header.tab_id = parent.tab_id;
  event.header.request_id = parent.request_id;
  event.header.initiator_request_id = parent.initiator_request_id;
  event.header.initiator_process_id = parent.initiator_process_id;
  event.header.frame_id = parent.frame_id;
  event.header.browser_context_id_high = parent.browser_context_id_high;
  event.header.browser_context_id_low = parent.browser_context_id_low;
  event.header.parent_event_id = parent.sequence_number;
  event.header.payload_size = static_cast<std::uint32_t>(kNativeRequestPayloadSize);
  return event;
}

NativeRequestScheme SchemeOf(const GURL& url) noexcept {
  return url.SchemeIs("https")  ? NativeRequestScheme::kHttps
         : url.SchemeIs("http") ? NativeRequestScheme::kHttp
         : url.SchemeIs("wss")  ? NativeRequestScheme::kWss
         : url.SchemeIs("ws")   ? NativeRequestScheme::kWs
                                : NativeRequestScheme::kOther;
}

// Path plus `?query`, never credentials or a fragment. GURL returns views into
// its own spec, so the inactive and metadata paths copy nothing here.
NativeRequestTarget TargetOf(const GURL& url) noexcept {
  NativeRequestTarget target;
  if (!url.is_valid()) {
    return target;
  }
  target.scheme = SchemeOf(url);
  const int port = url.IntPort();
  target.port = port > 0 && port <= 65535 ? static_cast<std::uint16_t>(port) : 0;
  const std::string_view path = url.path();
  const std::string_view query = url.has_query() ? url.query() : std::string_view();
  const std::size_t length = path.size() + (url.has_query() ? 1 + query.size() : 0);
  target.target_length = static_cast<std::uint32_t>(
      std::min<std::size_t>(length, std::numeric_limits<std::uint32_t>::max()));
  std::size_t written = 0;
  const auto append = [&target, &written](const std::string_view part) {
    const std::size_t size = std::min(part.size(), target.prefix.size() - written);
    std::copy_n(part.begin(), size, target.prefix.begin() + static_cast<std::ptrdiff_t>(written));
    written += size;
  };
  append(path);
  if (url.has_query()) {
    append("?");
    append(query);
  }
  return target;
}

// Scheme, host and explicit port. Empty for schemes without one.
std::string OriginOf(const GURL& url, const NativeRequestTarget& target) {
  const char* const prefix = target.scheme == NativeRequestScheme::kHttps  ? "https://"
                             : target.scheme == NativeRequestScheme::kHttp ? "http://"
                             : target.scheme == NativeRequestScheme::kWss  ? "wss://"
                             : target.scheme == NativeRequestScheme::kWs   ? "ws://"
                                                                           : nullptr;
  if (!prefix || url.host().empty()) {
    return {};
  }
  std::string spec(prefix);
  spec.append(url.host());
  if (target.port != 0) {
    spec.append(":").append(std::to_string(target.port));
  }
  return spec;
}

NativeRequestTargetRetention RetentionOf(const NativeRequestContentAdmission admission) {
  switch (admission) {
    case NativeRequestContentAdmission::kQueued:
      return NativeRequestTargetRetention::kRetained;
    case NativeRequestContentAdmission::kUnavailable:
      return NativeRequestTargetRetention::kNotRetainedArtifactUnavailable;
    case NativeRequestContentAdmission::kRefused:
      return NativeRequestTargetRetention::kNotRetainedTransferRefused;
  }
  return NativeRequestTargetRetention::kNotRetainedTransferRefused;
}

// A response body this sink can describe without its bytes: a redirect hop,
// whose body Chromium discards, or a response the artifact channel cannot take.
void EmitResponseBody(const NativeProbeEmitter emitter,
                      const NativeProbeHeader& parent,
                      const network::mojom::URLResponseHead& response_head,
                      const NativeResponseBodyState state) noexcept {
  NativeResponseBodySummary summary;
  summary.state = state;
  SetNativeResponseContentType(response_head.mime_type, summary);
  if (response_head.headers) {
    if (const auto codings = response_head.headers->GetNormalizedHeader("Content-Encoding")) {
      SetNativeResponseCodings(*codings, summary);
    }
  }
  if (response_head.was_fetched_via_cache) {
    summary.flags |= kNativeResponseBodyFromCache;
  }
  if (response_head.was_fetched_via_service_worker) {
    summary.flags |= kNativeResponseBodyServiceWorker;
  }
  NativeProbeEvent event = MakeChildEvent(NativeProbeType::kResponseBody, parent);
  event.inline_payload = EncodeNativeResponseBodyPayload(summary);
  emitter(event);
}

constexpr std::string_view kHeaderIdPrefix = "reb-";

std::string HeaderIdOf(const std::uint64_t request_id) {
  constexpr std::string_view kHex = "0123456789abcdef";
  std::string id(kHeaderIdPrefix);
  for (int shift = 60; shift >= 0; shift -= 4) {
    id.push_back(kHex[(request_id >> shift) & 0xfU]);
  }
  return id;
}

// The request ID inside an ID this sink assigned, or 0.
std::uint64_t RequestIdOfHeaderId(const std::string_view id) noexcept {
  if (id.size() != kHeaderIdPrefix.size() + 16 || !id.starts_with(kHeaderIdPrefix)) {
    return 0;
  }
  std::uint64_t value = 0;
  for (const char c : id.substr(kHeaderIdPrefix.size())) {
    const int digit = c >= '0' && c <= '9' ? c - '0' : c >= 'a' && c <= 'f' ? c - 'a' + 10 : -1;
    if (digit < 0) {
      return 0;
    }
    value = (value << 4U) | static_cast<std::uint64_t>(digit);
  }
  return value;
}

bool ForwardNavigationInitiator(const std::string_view devtools_request_id,
                                const std::uint32_t renderer_process_id,
                                const std::uint64_t renderer_sequence) {
  return NativeNetworkCaptureSink::Get().NoteNavigationInitiator(
      devtools_request_id, renderer_process_id, renderer_sequence);
}

void ForwardNetworkHeaders(const NativeNetworkHeadersKind kind,
                           const std::string_view devtools_request_id,
                           const std::vector<network::mojom::HttpRawHeaderPairPtr>& headers,
                           const NativeNetworkCookies cookies,
                           const std::int32_t response_code) {
  NativeNetworkCaptureSink::Get().RecordNetworkHeaders(kind, devtools_request_id, headers, cookies,
                                                       response_code);
}

void ForwardCorsPreflight(const NativeCorsPreflight& preflight) {
  NativeNetworkCaptureSink::Get().RecordCorsPreflight(preflight);
}

std::uint8_t SameSiteCode(const net::CookieSameSite same_site) noexcept {
  switch (same_site) {
    case net::CookieSameSite::UNSPECIFIED:
      return 1;
    case net::CookieSameSite::NO_RESTRICTION:
      return 2;
    case net::CookieSameSite::LAX_MODE:
      return 3;
    case net::CookieSameSite::STRICT_MODE:
      return 4;
  }
  return 0;
}

// One cookie as the list artifact records it. Value() and the partition site
// are copies, so the entry is only valid inside visit.
template <class Visit>
void VisitCookie(const net::CanonicalCookie* const cookie,
                 const net::CookieAccessResult& access,
                 const std::string_view line,
                 Visit&& visit) {
  NativeCookieEntry entry;
  entry.exclusion_reasons = access.status.exclusion_reasons().ToEnumBitmask();
  entry.warning_reasons = access.status.warning_reasons().ToEnumBitmask();
  entry.line = line;
  std::string value;
  std::string site;
  if (cookie) {
    value = cookie->Value();
    entry.flags = static_cast<std::uint8_t>(kNativeCookieParsed |
                                            (cookie->IsHttpOnly() ? kNativeCookieHttpOnly : 0) |
                                            (cookie->SecureAttribute() ? kNativeCookieSecure : 0) |
                                            (cookie->IsDomainCookie() ? kNativeCookieDomain : 0));
    if (const auto& key = cookie->PartitionKey()) {
      site = key->site().Serialize();
      entry.flags =
          static_cast<std::uint8_t>(entry.flags | kNativeCookiePartitioned |
                                    (key->IsThirdParty() ? kNativeCookieCrossSiteAncestor : 0));
    }
    entry.same_site = SameSiteCode(cookie->SameSite());
    entry.priority = static_cast<std::uint8_t>(static_cast<int>(cookie->Priority()) + 1);
    entry.effective_same_site =
        static_cast<std::uint8_t>(static_cast<int>(access.effective_same_site) + 1);
    entry.source_scheme = static_cast<std::uint8_t>(cookie->SourceScheme());
    entry.source_port = cookie->SourcePort();
    entry.expiry_ms =
        cookie->ExpiryDate().is_null() ? 0 : cookie->ExpiryDate().InMillisecondsSinceUnixEpoch();
    entry.name = cookie->Name();
    entry.value = value;
    entry.domain = cookie->Domain();
    entry.path = cookie->Path();
    entry.partition_site = site;
  }
  visit(static_cast<const NativeCookieEntry&>(entry));
}

auto SentCookies(const std::vector<net::CookieWithAccessResult>& list) {
  return [&list](const auto& visit) {
    for (const auto& item : list) {
      VisitCookie(&item.cookie, item.access_result, {}, visit);
    }
  };
}

auto ReceivedCookies(const std::vector<net::CookieAndLineWithAccessResult>& list) {
  return [&list](const auto& visit) {
    for (const auto& item : list) {
      VisitCookie(item.cookie ? &*item.cookie : nullptr, item.access_result, item.cookie_string,
                  visit);
    }
  };
}

std::uint8_t ReferrerPolicyCode(const net::ReferrerPolicy policy) noexcept {
  return static_cast<std::uint8_t>(std::clamp(static_cast<int>(policy), 0, 7) + 1);
}

void SetRemoteEndpoint(NativeHeaderBlockSummary& summary,
                       const network::mojom::URLResponseHead& head) noexcept {
  const auto& address = head.remote_endpoint.address();
  if (!address.IsIPv4() && !address.IsIPv6()) {
    return;
  }
  summary.address_family = address.IsIPv4() ? 4 : 6;
  summary.remote_port = head.remote_endpoint.port();
  const auto& bytes = address.bytes();
  std::copy_n(bytes.data(), std::min<std::size_t>(bytes.size(), summary.remote_address.size()),
              summary.remote_address.begin());
}

// Response header lines in received order, as DevTools enumerates them.
auto ResponseLines(const net::HttpResponseHeaders& headers) {
  return [&headers](const auto& visit) {
    std::size_t iterator = 0;
    std::string name;
    std::string value;
    while (headers.EnumerateHeaderLines(&iterator, &name, &value)) {
      visit(name, value);
    }
  };
}

std::uint16_t StatusCodeOf(const net::HttpResponseHeaders& headers) noexcept {
  const int code = headers.response_code();
  return static_cast<std::uint16_t>(code >= 100 && code <= 999 ? code : 0);
}

NativeRequestBodyKind KindOf(const network::DataElement& element) noexcept {
  return element.TryAs<network::DataElementBytes>()      ? NativeRequestBodyKind::kBytes
         : element.TryAs<network::DataElementFile>()     ? NativeRequestBodyKind::kFile
         : element.TryAs<network::DataElementDataPipe>() ? NativeRequestBodyKind::kDataPipe
         : element.TryAs<network::DataElementChunkedDataPipe>()
             ? NativeRequestBodyKind::kChunkedDataPipe
             : NativeRequestBodyKind::kUnknown;
}

}  // namespace

std::atomic<NativeProbeEmitter> NativeNetworkCaptureSink::emitter_{nullptr};

NativeNetworkCaptureSink::NativeNetworkCaptureSink() = default;

NativeNetworkCaptureSink::~NativeNetworkCaptureSink() = default;

NativeNetworkCaptureSink& NativeNetworkCaptureSink::Get() {
  static base::NoDestructor<NativeNetworkCaptureSink> sink;
  return *sink;
}

bool NativeNetworkCaptureSink::IsEnabled() const noexcept {
  if (emitter_.load(std::memory_order_acquire) == nullptr ||
      (category_mask_.load(std::memory_order_relaxed) &
       NativeProbeCategoryMask(NativeProbeCategory::kNetwork)) == 0) {
    return false;
  }
  const std::uint64_t now =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  return now < expires_at_monotonic_ns_.load(std::memory_order_relaxed);
}

void NativeNetworkCaptureSink::SetOwnedProfilePath(base::FilePath path) {
  owned_profile_path_ = std::move(path);
}

bool NativeNetworkCaptureSink::IsOwnedContext(content::BrowserContext* context) const {
  return !owned_profile_path_.empty() && context && !context->IsOffTheRecord() &&
         context->GetPath() == owned_profile_path_;
}

std::uint64_t NativeNetworkCaptureSink::generation() const noexcept {
  return generation_.load(std::memory_order_acquire);
}

void NativeNetworkCaptureSink::SetEmitter(const NativeProbeEmitter emitter,
                                          const std::uint64_t session_id,
                                          const std::uint64_t category_mask,
                                          const std::uint64_t expires_at_monotonic_ns,
                                          const bool capture_content) noexcept {
  // Bodies still waiting or being read are recorded while the ending
  // configuration can still record them.
  FlushDeferredBodies();
  deferred_bodies_flushed_ = false;
  emitter_.store(nullptr, std::memory_order_release);
  generation_.fetch_add(1, std::memory_order_acq_rel);
  session_id_.store(emitter ? session_id : 0, std::memory_order_relaxed);
  category_mask_.store(emitter ? category_mask : 0, std::memory_order_relaxed);
  expires_at_monotonic_ns_.store(emitter ? expires_at_monotonic_ns : 0, std::memory_order_relaxed);
  capture_content_.store(emitter && capture_content, std::memory_order_relaxed);
  {
    base::AutoLock lock(header_lock_);
    tracked_headers_.clear();
    ended_headers_.clear();
    shared_header_blocks_.clear();
    in_flight_header_blocks_.clear();
    unattributed_header_blocks_ = 0;
    unattributed_cookie_lists_ = 0;
    open_preflights_.clear();
    unclaimed_blocks_.clear();
  }
  open_answers_.clear();
  answered_processes_.clear();
  unreported_cors_.clear();
  // Header records are Network records, so without that category nothing
  // observes them; the expiry also closes the early-hints factory gate.
  SetNativeNetworkHeadersObserver(
      emitter && capture_content &&
              (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kNetwork)) != 0
          ? &ForwardNetworkHeaders
          : nullptr,
      expires_at_monotonic_ns);
  SetNativeCorsPreflightObserver(
      emitter && (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kNetwork)) != 0
          ? &ForwardCorsPreflight
          : nullptr);
  {
    base::AutoLock lock(navigation_lock_);
    navigation_initiators_ = {};
  }
  SetNativeNavigationInitiatorObserver(
      emitter && (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kNetwork)) != 0
          ? &ForwardNavigationInitiator
          : nullptr);
  emitter_.store(emitter, std::memory_order_release);
}

template <class ForEach>
void NativeNetworkCaptureSink::EmitHeaderBlock(const NativeProbeEmitter emitter,
                                               const NativeProbeType type,
                                               const NativeProbeHeader& parent,
                                               NativeHeaderBlockSummary summary,
                                               const std::string_view url,
                                               ForEach for_each) {
  std::uint64_t length = 0;
  std::uint32_t count = 0;
  for_each([&length, &count](const std::string_view name, const std::string_view value) {
    length += name.size() + value.size() + 4;
    ++count;
  });
  summary.header_count = count;
  summary.block_length = static_cast<std::uint32_t>(
      std::min<std::uint64_t>(length, kNativeHeaderLengthUnrepresentable));
  NativeProbeEvent event = MakeChildEvent(type, parent);
  if (count == 0) {
    summary.state = NativeHeaderState::kEmpty;
    crypto::hash::Hasher hasher(crypto::hash::HashKind::kSha256);
    hasher.Finish(summary.sha256);
  } else if (length >= kNativeHeaderLengthUnrepresentable) {
    // A block of any size is retained; only the record's length field bounds it.
    summary.state = NativeHeaderState::kNotCapturedBlockLimit;
  } else {
    std::vector<std::uint8_t> block;
    block.reserve(static_cast<std::size_t>(length));
    for_each([&block](const std::string_view name, const std::string_view value) {
      block.insert(block.end(), name.begin(), name.end());
      block.push_back(':');
      block.push_back(' ');
      block.insert(block.end(), value.begin(), value.end());
      block.push_back('\r');
      block.push_back('\n');
    });
    crypto::hash::Hasher hasher(crypto::hash::HashKind::kSha256);
    hasher.Update(block);
    hasher.Finish(summary.sha256);
    const bool response = type == NativeProbeType::kResponseHeaders;
    summary.state = RetainBlock(
        response ? NativeArtifactKind::kResponseHeaders : NativeArtifactKind::kRequestHeaders,
        response ? 1 : 0, parent, url, std::move(block), summary.sha256, event);
  }
  summary.unattributed_blocks = unattributed_header_blocks_;
  event.inline_payload = EncodeNativeHeaderBlockPayload(summary);
  emitter(event);
}

NativeHeaderState NativeNetworkCaptureSink::RetainBlock(const NativeArtifactKind kind,
                                                        const std::uint8_t share_kind,
                                                        const NativeProbeHeader& parent,
                                                        const std::string_view url,
                                                        std::vector<std::uint8_t> block,
                                                        const std::array<std::uint8_t, 32>& sha256,
                                                        NativeProbeEvent& event) {
  std::array<std::uint8_t, 37> key{};
  key[0] = share_kind;
  for (std::size_t i = 0; i < 4; ++i) {
    key[1 + i] = static_cast<std::uint8_t>((block.size() >> (8U * i)) & 0xffU);
  }
  std::copy(sha256.begin(), sha256.end(), key.begin() + 5);
  auto& artifacts = NativeArtifactCaptureSink::Get();
  if (const auto shared = shared_header_blocks_.find(key); shared != shared_header_blocks_.end()) {
    event.header.artifact_id = shared->second;
    return NativeHeaderState::kCapturedShared;
  }
  if (!artifacts.IsEnabled()) {
    return NativeHeaderState::kNotCapturedArtifactUnavailable;
  }
  if (url.empty() || url.size() > kNativeArtifactMaxUrlBytes) {
    return NativeHeaderState::kNotCapturedUrl;
  }
  // The record is the artifact's creator, as for request bodies.
  event.header.artifact_id = artifacts.CaptureHeaderBlock(kind, parent.request_id, parent.frame_id,
                                                          event.header.sequence_number,
                                                          std::string(url), std::move(block));
  if (event.header.artifact_id == 0) {
    return NativeHeaderState::kNotCapturedTransferRefused;
  }
  // Shared only after the receiver accepts it: until then a sharer would name
  // an artifact that may never exist, and no later record could correct it.
  in_flight_header_blocks_.emplace(event.header.artifact_id, key);
  return NativeHeaderState::kCaptured;
}

template <class ForEach>
void NativeNetworkCaptureSink::EmitCookieList(const NativeProbeEmitter emitter,
                                              const NativeProbeHeader& parent,
                                              NativeCookieListSummary summary,
                                              const std::string_view url,
                                              ForEach for_each) {
  std::uint64_t length = kNativeCookieListHeaderBytes;
  std::uint32_t count = 0;
  std::uint32_t blocked = 0;
  for_each([&length, &count, &blocked](const NativeCookieEntry& entry) {
    length += NativeCookieEntrySize(entry);
    ++count;
    blocked += entry.exclusion_reasons != 0 ? 1U : 0U;
  });
  summary.cookie_count = count;
  summary.blocked_count = blocked;
  NativeProbeEvent event = MakeChildEvent(NativeProbeType::kCookieList, parent);
  if (count == 0) {
    summary.state = NativeHeaderState::kEmpty;
    crypto::hash::Hasher hasher(crypto::hash::HashKind::kSha256);
    hasher.Finish(summary.sha256);
  } else if (length >= kNativeHeaderLengthUnrepresentable) {
    // A list of any size is retained; only the record's length field bounds it.
    summary.list_length = static_cast<std::uint32_t>(kNativeHeaderLengthUnrepresentable);
    summary.state = NativeHeaderState::kNotCapturedBlockLimit;
  } else {
    summary.list_length = static_cast<std::uint32_t>(length);
    std::vector<std::uint8_t> list;
    list.reserve(static_cast<std::size_t>(length));
    AppendNativeCookieListHeader(list, summary.direction, count);
    for_each([&list](const NativeCookieEntry& entry) { AppendNativeCookieEntry(list, entry); });
    crypto::hash::Hasher hasher(crypto::hash::HashKind::kSha256);
    hasher.Update(list);
    hasher.Finish(summary.sha256);
    summary.state = RetainBlock(NativeArtifactKind::kCookieList,
                                summary.direction == NativeCookieDirection::kSent ? 2 : 3, parent,
                                url, std::move(list), summary.sha256, event);
  }
  summary.unattributed_lists = unattributed_cookie_lists_;
  event.inline_payload = EncodeNativeCookieListPayload(summary);
  emitter(event);
}

void NativeNetworkCaptureSink::EndHeaderHop(TrackedHeaders& tracked,
                                            const bool emitted_extra_info) {
  // Chromium follows at most 20 redirects, so at most 21 hops can wait.
  if (emitted_extra_info && !tracked.open_received && tracked.awaiting.size() < 21) {
    tracked.awaiting.push_back(tracked.open);
  }
}

NativeNetworkCaptureSink::TrackedHeaders* NativeNetworkCaptureSink::HeadersOf(
    const std::string_view devtools_request_id,
    const NativeNetworkHeadersKind kind) {
  if (const std::uint64_t own = RequestIdOfHeaderId(devtools_request_id); own != 0) {
    const auto tracked = tracked_headers_.find(own);
    return tracked == tracked_headers_.end() ? nullptr : &tracked->second;
  }
  if (devtools_request_id.empty()) {
    return nullptr;
  }
  // DevTools gives a request that is sent again, such as a navigation that
  // falls back from HTTPS, the ID of the one that ended. A block belongs to the
  // ended one only while that still waits for it, else to the open one.
  const auto rank = [kind](const TrackedHeaders& entry) {
    if (!entry.ended) {
      return 1;
    }
    const bool due = kind == NativeNetworkHeadersKind::kRawResponse ? entry.raw_response_due
                                                                    : !entry.awaiting.empty();
    return due && kind != NativeNetworkHeadersKind::kEarlyHints ? 2 : 0;
  };
  TrackedHeaders* found = nullptr;
  std::uint64_t found_id = 0;
  for (auto& [request_id, entry] : tracked_headers_) {
    if (entry.devtools_id != devtools_request_id) {
      continue;
    }
    // Of two ended ones, the newer.
    if (!found || rank(entry) > rank(*found) ||
        (rank(entry) == rank(*found) && request_id > found_id)) {
      found = &entry;
      found_id = request_id;
    }
  }
  return found;
}

void NativeNetworkCaptureSink::RetainRendererTarget(NativeProbeEvent& event,
                                                    NativeRequestTarget target,
                                                    std::string origin,
                                                    std::string text) noexcept {
  const std::size_t size = text.size();
  target.retention = RetentionOf(NativeArtifactCaptureSink::Get().CaptureRequestContent(
      {.kind = NativeArtifactKind::kRequestTarget,
       .request_id = event.header.request_id,
       .frame_id = event.header.frame_id,
       .creator_event_id = event.header.sequence_number,
       .url = std::move(origin),
       .mime_type = "text/plain",
       .size = size,
       .text = std::move(text)},
      event.header.artifact_id));
  event.inline_payload = EncodeNativeRequestTargetPayload(target);
}

void NativeNetworkCaptureSink::EmitRequestTarget(const NativeProbeEmitter emitter,
                                                 const NativeProbeHeader& parent,
                                                 const GURL& url) noexcept {
  NativeProbeEvent event = MakeChildEvent(NativeProbeType::kRequestTarget, parent);
  NativeRequestTarget target = TargetOf(url);
  if (target.target_length > kNativeRequestTargetPrefixBytes) {
    std::string origin = OriginOf(url, target);
    auto& artifacts = NativeArtifactCaptureSink::Get();
    if (!artifacts.IsEnabled()) {
      target.retention = NativeRequestTargetRetention::kNotRetainedArtifactUnavailable;
    } else if (origin.empty() || target.target_length > kNativeRequestTargetMaxBytes) {
      target.retention = NativeRequestTargetRetention::kNotRetainedUrl;
    } else {
      std::string text(url.path());
      if (url.has_query()) {
        text.append("?").append(url.query());
      }
      target.retention = RetentionOf(
          artifacts.CaptureRequestContent({.kind = NativeArtifactKind::kRequestTarget,
                                           .request_id = parent.request_id,
                                           .frame_id = parent.frame_id,
                                           .creator_event_id = event.header.sequence_number,
                                           .url = std::move(origin),
                                           .mime_type = "text/plain",
                                           .size = target.target_length,
                                           .text = std::move(text)},
                                          event.header.artifact_id));
    }
  }
  event.inline_payload = EncodeNativeRequestTargetPayload(target);
  emitter(event);
}

void NativeNetworkCaptureSink::EmitRequestBody(const NativeProbeEmitter emitter,
                                               const NativeProbeHeader& parent,
                                               const network::ResourceRequest& request,
                                               const bool capture_content,
                                               const NativeBrowserRequestOwner& owner) noexcept {
  NativeRequestBodySummary summary;
  if (capture_content) {
    summary.flags |= kNativeRequestBodyContentCapture;
  }
  // Content-Type is the one request header this record keeps, normalized and
  // without parameters.
  if (const auto header = request.headers.GetHeaderView(net::HttpRequestHeaders::kContentType)) {
    summary.flags |=
        NormalizeNativeContentType(*header, summary.content_type, summary.content_type_length)
            ? kNativeRequestBodyContentTypePresent
            : kNativeRequestBodyContentTypeOmitted;
  }
  // The body is only described here; its bytes are read off this sequence.
  const auto* elements = request.request_body ? request.request_body->elements() : nullptr;
  bool bytes_only = elements && !elements->empty();
  if (elements) {
    for (const network::DataElement& element : *elements) {
      const NativeRequestBodyKind kind = KindOf(element);
      summary.kind =
          summary.element_count == 0 || summary.kind == kind ? kind : NativeRequestBodyKind::kMixed;
      ++summary.element_count;
      if (const auto* bytes = element.TryAs<network::DataElementBytes>()) {
        summary.body_length += bytes->bytes().size();
      } else {
        bytes_only = false;
      }
    }
  }
  if (!bytes_only && summary.kind != NativeRequestBodyKind::kNone) {
    summary.flags |= kNativeRequestBodyLengthPartial;
  }
  // Chromium marks password form posts. A content session keeps them like any
  // other body and says so; a Metadata only session keeps neither bytes nor a
  // digest, which could confirm a guessed credential.
  const bool credential_form = summary.kind != NativeRequestBodyKind::kNone &&
                               request.request_body->contains_sensitive_info();
  if (credential_form) {
    summary.flags |= kNativeRequestBodyCredentialForm;
  }
  std::string mime_type =
      summary.content_type_length != 0
          ? std::string(summary.content_type.data(), summary.content_type_length)
          : std::string("application/octet-stream");
  if (summary.kind == NativeRequestBodyKind::kNone) {
    summary.state = NativeRequestBodyState::kNoBody;
  } else if (bytes_only && summary.body_length == 0) {
    summary.state = NativeRequestBodyState::kEmpty;
    crypto::hash::Hasher hasher(crypto::hash::HashKind::kSha256);
    hasher.Finish(summary.sha256);
    summary.flags |= kNativeRequestBodyDigestPresent;
  } else if (!capture_content) {
    summary.state = credential_form ? NativeRequestBodyState::kNotCapturedCredentialForm
                                    : NativeRequestBodyState::kMetadataOnly;
    // An in-memory body is hashed off this sequence, and its record follows
    // with the digest. Past the pre-expiry flush no record could follow.
    if (bytes_only && !credential_form && !deferred_bodies_flushed_) {
      HashRequestBody(emitter,
                      DeferredBody{.parent = parent,
                                   .summary = summary,
                                   .flushed_state = NativeRequestBodyState::kMetadataOnly},
                      request.request_body);
      return;
    }
  } else if (!NativeRequestBodyReader::CanRead(*request.request_body)) {
    summary.state = NativeRequestBodyState::kNotCapturedBodyKind;
  } else if (deferred_bodies_flushed_ ||
             !NativeRequestBodyReader::MayReadFiles(*request.request_body, owner)) {
    // Past the pre-expiry flush a read could end after expiry, when no record
    // can follow it, so the body is recorded now and not read.
    summary.state = NativeRequestBodyState::kNotCapturedReadIncomplete;
    summary.flags |= kNativeRequestBodyRead;
  } else if (!NativeArtifactCaptureSink::Get().IsEnabled()) {
    summary.state = NativeRequestBodyState::kNotCapturedArtifactUnavailable;
  } else if (std::string url = NativeArtifactUrl(request.url);
             url.empty() || url.size() > kNativeArtifactMaxUrlBytes) {
    summary.state = NativeRequestBodyState::kNotCapturedUrl;
  } else {
    DeferredBody body{.parent = parent,
                      .summary = summary,
                      .url = std::move(url),
                      .mime_type = std::move(mime_type)};
    // An in-memory body is read now. A file, blob or stream part waits for
    // TeeRequestBody, which may interpose on the request's stream getter.
    if (bytes_only) {
      ReadBody(emitter, std::move(body), *request.request_body);
    } else {
      unread_body_ = std::move(body);
    }
    return;
  }
  // Made only here: a deferred body's record takes its own sequence number
  // when it is written, so one taken before the returns above would read as a
  // lost record.
  NativeProbeEvent event = MakeChildEvent(NativeProbeType::kRequestBody, parent);
  event.inline_payload = EncodeNativeRequestBodyPayload(summary);
  emitter(event);
}

void NativeNetworkCaptureSink::HashRequestBody(const NativeProbeEmitter emitter,
                                               DeferredBody body,
                                               scoped_refptr<network::ResourceRequestBody> bytes) {
  const std::uint64_t read_id = next_read_id_++;
  const std::uint64_t body_length = body.summary.body_length;
  base::ScopedClosureRunner hashed = BeginBodyRead(body.parent.request_id);
  const auto entry = reading_bodies_.emplace(read_id, std::move(body)).first;
  // A started body is immutable; the reference keeps it alive for the hash.
  const bool posted = base::ThreadPool::PostTaskAndReplyWithResult(
      FROM_HERE, {base::TaskPriority::USER_VISIBLE, base::TaskShutdownBehavior::SKIP_ON_SHUTDOWN},
      base::BindOnce(
          [](scoped_refptr<network::ResourceRequestBody> held) {
            std::array<std::uint8_t, 32> digest{};
            crypto::hash::Hasher hasher(crypto::hash::HashKind::kSha256);
            for (const network::DataElement& element : *held->elements()) {
              hasher.Update(element.As<network::DataElementBytes>().bytes());
            }
            hasher.Finish(digest);
            return digest;
          },
          std::move(bytes)),
      base::BindOnce(
          [](const std::uint64_t for_generation, const std::uint64_t id, const std::uint64_t length,
             base::ScopedClosureRunner, const std::array<std::uint8_t, 32>& digest) {
            static_cast<void>(Get().RecordBodyRead(
                for_generation, id,
                NativeRequestBodyReadOutcome{.state = NativeRequestBodyState::kMetadataOnly,
                                             .body_length = length,
                                             .sha256 = digest}));
          },
          generation(), read_id, body_length, std::move(hashed)));
  // Without a worker the record follows at once, without the digest.
  if (!posted) {
    EmitDeferredBody(emitter, entry->second, NativeRequestBodyState::kMetadataOnly);
    reading_bodies_.erase(entry);
  }
}

void NativeNetworkCaptureSink::ReadBody(const NativeProbeEmitter emitter,
                                        DeferredBody body,
                                        network::ResourceRequestBody& request_body) noexcept {
  const std::uint64_t read_id = next_read_id_++;
  // A stream part is read as the request sends it, so its request cannot wait
  // for the read. Checked before the read interposes on the stream.
  const auto* const elements = request_body.elements();
  const bool streamed =
      elements->size() == 1 && elements->front().TryAs<network::DataElementChunkedDataPipe>();
  base::ScopedClosureRunner read =
      streamed ? base::ScopedClosureRunner() : BeginBodyRead(body.parent.request_id);
  switch (NativeArtifactCaptureSink::Get().ReadRequestBody(
      request_body, body.parent.request_id, body.parent.frame_id, body.url, body.mime_type,
      base::BindOnce(
          [](const std::uint64_t for_generation, const std::uint64_t id, base::ScopedClosureRunner,
             const NativeRequestBodyReadOutcome& outcome) {
            return Get().RecordBodyRead(for_generation, id, outcome);
          },
          generation(), read_id, std::move(read)))) {
    case NativeRequestContentAdmission::kQueued:
      reading_bodies_.emplace(read_id, std::move(body));
      return;
    case NativeRequestContentAdmission::kUnavailable:
      EmitDeferredBody(emitter, body, NativeRequestBodyState::kNotCapturedArtifactUnavailable);
      return;
    case NativeRequestContentAdmission::kRefused:
      EmitDeferredBody(emitter, body, NativeRequestBodyState::kNotCapturedTransferRefused);
      return;
  }
}

base::ScopedClosureRunner NativeNetworkCaptureSink::BeginBodyRead(const std::uint64_t request_id) {
  ++body_read_waits_[request_id].reads;
  // Posted, since the read's last reference may go on its worker.
  return base::ScopedClosureRunner(base::BindPostTask(
      base::SequencedTaskRunner::GetCurrentDefault(),
      base::BindOnce(&NativeNetworkCaptureSink::EndBodyRead, base::Unretained(this), request_id)));
}

void NativeNetworkCaptureSink::EndBodyRead(const std::uint64_t request_id) noexcept {
  const auto found = body_read_waits_.find(request_id);
  if (found == body_read_waits_.end() || --found->second.reads != 0) {
    return;
  }
  base::OnceClosure resume = std::move(found->second.resume);
  body_read_waits_.erase(found);
  if (resume) {
    std::move(resume).Run();
  }
}

bool NativeNetworkCaptureSink::WaitForBodyRead(const std::uint64_t request_id,
                                               base::OnceClosure resume) noexcept {
  const auto found = body_read_waits_.find(request_id);
  if (found == body_read_waits_.end()) {
    return false;
  }
  found->second.resume = std::move(resume);
  return true;
}

NativeProbeHeader NativeNetworkCaptureSink::RecordRequestStarted(
    const std::uint64_t request_id,
    const std::int32_t initiator_request_id,
    const std::uint32_t initiator_process_id,
    const std::uint32_t tab_id,
    const std::uint64_t frame_id,
    const std::uint64_t browser_context_id_high,
    const std::uint64_t browser_context_id_low,
    const network::ResourceRequest& request,
    const NativeLoaderKind loader_kind,
    const NativeBrowserRequestOwner& owner) noexcept {
  const NativeProbeEmitter emitter = emitter_.load(std::memory_order_acquire);
  if (!emitter) [[likely]] {
    return {};
  }
  const std::uint64_t monotonic_time_ns =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  if ((category_mask_.load(std::memory_order_relaxed) &
       NativeProbeCategoryMask(NativeProbeCategory::kNetwork)) == 0 ||
      monotonic_time_ns >= expires_at_monotonic_ns_.load(std::memory_order_relaxed)) {
    return {};
  }
  // A previous start whose body was never handed over is recorded unread.
  if (unread_body_) {
    EmitDeferredBody(emitter, *unread_body_, NativeRequestBodyState::kNotCapturedBodyKind);
    unread_body_.reset();
  }

  NativeProbeEvent event = MakeNetworkEvent(
      NativeProbeType::kRequestStarted, NativeProbeSession::Get().NextBrowserSequence(),
      monotonic_time_ns, session_id_.load(std::memory_order_relaxed), request_id,
      initiator_request_id, initiator_process_id, tab_id, frame_id, browser_context_id_high,
      browser_context_id_low);
  event.header.resource_type =
      static_cast<std::uint16_t>(std::clamp(request.resource_type, 0, 65535));
  event.header.scheme_class = static_cast<std::uint8_t>(ClassifyNativeScheme(request.url.scheme()));
  event.header.loader_kind = static_cast<std::uint8_t>(loader_kind);
  event.header.parent_event_id = owner.asking_start;
  if (request.originated_from_service_worker) {
    event.header.flags |= static_cast<std::uint16_t>(NativeProbeFlag::kFromServiceWorker);
  }
  const std::string_view host = request.url.host();
  const NativeSpelledScheme spelled = SpellNativeStartScheme(request.url.scheme(), host);
  SetPayload(event, request.method, " ", spelled.scheme, spelled.separator, host);
  // A renderer-issued record is linked through its renderer record instead.
  const NativeTabResolution clients =
      (loader_kind == NativeLoaderKind::kServiceWorkerScript ||
       loader_kind == NativeLoaderKind::kCorsPreflight) &&
              owner.service_worker_version >= 0 && !owner.extension
          ? NativeTabResolver::Get().ResolveVersion(owner.service_worker_version,
                                                    event.header.session_id)
          : NativeTabResolution{};
  const bool linked = clients.status == NativeTabResolution::Status::kLinked;
  if (linked && event.header.tab_id == 0 && clients.tabs.size() == 1) {
    event.header.tab_id = clients.tabs[0];
  }
  emitter(event);
  NativeProbeHeader identity = event.header;
  if (owner.extension) {
    identity.sequence_number = NativeProbeSession::Get().NextBrowserSequence();
    emitter(MakeNativeRequestExtensionLink(event.header, identity, loader_kind, *owner.extension,
                                           true));
  } else if (linked) {
    EmitNativeTabLink(
        clients, event.header, true, identity,
        [] { return NativeProbeSession::Get().NextBrowserSequence(); }, emitter);
  }
  if (loader_kind == NativeLoaderKind::kNavigation && request.devtools_request_id) {
    EmitNavigationLink(emitter, event.header, *request.devtools_request_id);
  }
  // Raw path and query are content; the body summary is metadata. Both follow
  // the start record as children so a dropped start cannot leave them unowned.
  const bool capture_content = capture_content_.load(std::memory_order_relaxed);
  if (capture_content) {
    EmitRequestTarget(emitter, event.header, request.url);
  }
  EmitRequestBody(emitter, event.header, request, capture_content, owner);
  const bool tracked =
      capture_content && TrackRequestHeaders(emitter, event.header, request, owner);
  const bool shared_worker = loader_kind == NativeLoaderKind::kWorkerSubresource && frame_id == 0;
  if (shared_worker || (!tracked && !request.devtools_request_id)) {
    StartUnreportedCors(request_id, request);
  }
  return event.header;
}

bool NativeNetworkCaptureSink::TrackRequestHeaders(const NativeProbeEmitter emitter,
                                                   const NativeProbeHeader& start,
                                                   const network::ResourceRequest& request,
                                                   const NativeBrowserRequestOwner& owner) {
  // Provisional: the headers the page and browser set, before the network
  // stack adds Cookie, Host and the rest.
  std::string url = NativeArtifactUrl(request.url);
  NativeHeaderBlockSummary summary;
  summary.referrer_policy = ReferrerPolicyCode(request.referrer_policy);
  base::AutoLock lock(header_lock_);
  const bool tracked_request =
      tracked_headers_.size() - ended_headers_.size() < kNativeHeaderTrackedRequests ||
      tracked_headers_.contains(start.request_id);
  // No DevTools ID is assigned past the limit, so the network service sends no
  // block for this request; it is counted as a block that has no home.
  if (!tracked_request &&
      unattributed_header_blocks_ != std::numeric_limits<std::uint32_t>::max()) {
    ++unattributed_header_blocks_;
  }
  EmitHeaderBlock(emitter, NativeProbeType::kRequestHeaders, start, summary, url,
                  [&request](const auto& visit) {
                    for (const auto& header : request.headers.GetHeaderVector()) {
                      visit(header.key, header.value);
                    }
                    for (const auto& header : request.cors_exempt_headers.GetHeaderVector()) {
                      visit(header.key, header.value);
                    }
                  });
  if (tracked_request) {
    TrackedHeaders& tracked = tracked_headers_[start.request_id];
    if (tracked.ended) {
      std::erase(ended_headers_, start.request_id);
    }
    tracked = TrackedHeaders();
    tracked.open = HeaderHop{start, 0, std::move(url), request.method == "HEAD"};
    tracked.start_sequence = start.sequence_number;
    tracked.owner = owner;
  }
  return tracked_request;
}

std::string NativeNetworkCaptureSink::ArtifactUrl(const GURL& url, const bool whole) {
  return whole ? NativeArtifactUrl(url) : OriginOf(url, TargetOf(url));
}

bool NativeNetworkCaptureSink::NoteNavigationInitiator(
    const std::string_view devtools_request_id,
    const std::uint32_t renderer_process_id,
    const std::uint64_t renderer_sequence) noexcept {
  if (!emitter_.load(std::memory_order_acquire) || devtools_request_id.empty() ||
      renderer_process_id == 0 || renderer_sequence == 0) {
    return false;
  }
  base::AutoLock lock(navigation_lock_);
  NavigationInitiator& slot =
      navigation_initiators_[navigation_initiator_next_++ % navigation_initiators_.size()];
  slot = {std::string(devtools_request_id), renderer_process_id, renderer_sequence};
  return true;
}

void NativeNetworkCaptureSink::EmitNavigationLink(
    const NativeProbeEmitter emitter,
    const NativeProbeHeader& parent,
    const std::string_view devtools_request_id) noexcept {
  NativeNavigationLinkPayload payload;
  {
    base::AutoLock lock(navigation_lock_);
    const auto found =
        std::find_if(navigation_initiators_.begin(), navigation_initiators_.end(),
                     [&](const NavigationInitiator& entry) {
                       return entry.sequence != 0 && entry.devtools_id == devtools_request_id;
                     });
    if (found == navigation_initiators_.end()) {
      return;
    }
    payload.renderer_process_id = found->process_id;
    payload.renderer_sequence = found->sequence;
    *found = {};
  }
  NativeProbeEvent event = MakeChildEvent(NativeProbeType::kNavigationInitiatorLink, parent);
  event.inline_payload = std::bit_cast<decltype(event.inline_payload)>(payload);
  emitter(event);
}

void NativeNetworkCaptureSink::HeaderBlockSettled(const std::uint64_t artifact_id,
                                                  const bool accepted) noexcept {
  base::AutoLock lock(header_lock_);
  const auto found = in_flight_header_blocks_.find(artifact_id);
  if (found == in_flight_header_blocks_.end()) {
    return;
  }
  const std::array<std::uint8_t, 37> key = found->second;
  in_flight_header_blocks_.erase(found);
  // A refused attempt stored nothing, and the first accepted copy is the one
  // later blocks name.
  if (accepted && shared_header_blocks_.size() < kNativeHeaderShareEntries) {
    shared_header_blocks_.emplace(key, artifact_id);
  }
}

void NativeNetworkCaptureSink::FlushDeferredBodies() noexcept {
  if (const NativeProbeEmitter emitter = emitter_.load(std::memory_order_acquire)) {
    if (unread_body_) {
      EmitDeferredBody(emitter, *unread_body_, NativeRequestBodyState::kNotCapturedBodyKind);
    }
    for (const auto& [read_id, body] : reading_bodies_) {
      static_cast<void>(read_id);
      EmitDeferredBody(emitter, body, body.flushed_state);
    }
  }
  unread_body_.reset();
  reading_bodies_.clear();
  deferred_bodies_flushed_ = true;
}

void NativeNetworkCaptureSink::AssignNetworkHeadersId(const std::uint64_t request_id,
                                                      network::ResourceRequest& request) noexcept {
  if (!emitter_.load(std::memory_order_acquire) ||
      !capture_content_.load(std::memory_order_relaxed)) {
    return;
  }
  base::AutoLock lock(header_lock_);
  const auto tracked = tracked_headers_.find(request_id);
  if (tracked == tracked_headers_.end()) {
    return;
  }
  if (request.devtools_request_id) {
    tracked->second.devtools_id = *request.devtools_request_id;
  } else {
    request.devtools_request_id = HeaderIdOf(request_id);
  }
}

void NativeNetworkCaptureSink::TeeRequestBody(const std::uint64_t request_id,
                                              network::ResourceRequest& request) noexcept {
  const NativeProbeEmitter emitter = emitter_.load(std::memory_order_acquire);
  if (!emitter || !unread_body_ || unread_body_->parent.request_id != request_id ||
      !request.request_body) {
    return;
  }
  DeferredBody body = std::move(*unread_body_);
  unread_body_.reset();
  ReadBody(emitter, std::move(body), *request.request_body);
}

void NativeNetworkCaptureSink::EmitDeferredBody(const NativeProbeEmitter emitter,
                                                const DeferredBody& body,
                                                const NativeRequestBodyState state) noexcept {
  NativeRequestBodySummary summary = body.summary;
  summary.state = state;
  if (state == NativeRequestBodyState::kNotCapturedReadIncomplete) {
    summary.flags |= kNativeRequestBodyRead;
  }
  NativeProbeEvent event = MakeChildEvent(NativeProbeType::kRequestBody, body.parent);
  event.header.monotonic_time_ns =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  event.inline_payload = EncodeNativeRequestBodyPayload(summary);
  emitter(event);
}

std::uint64_t NativeNetworkCaptureSink::RecordBodyRead(
    const std::uint64_t generation,
    const std::uint64_t read_id,
    const NativeRequestBodyReadOutcome& outcome) noexcept {
  const NativeProbeEmitter emitter = emitter_.load(std::memory_order_acquire);
  const auto found = reading_bodies_.find(read_id);
  if (!emitter || generation != this->generation() || found == reading_bodies_.end()) {
    return 0;
  }
  const DeferredBody body = std::move(found->second);
  reading_bodies_.erase(found);
  const std::uint64_t now =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  if (now >= expires_at_monotonic_ns_.load(std::memory_order_relaxed)) {
    return 0;
  }
  NativeRequestBodySummary summary = body.summary;
  summary.flags |= kNativeRequestBodyRead;
  summary.state = outcome.state;
  summary.captured_length = outcome.captured_length;
  const bool exact = outcome.state == NativeRequestBodyState::kEmpty ||
                     outcome.state == NativeRequestBodyState::kCaptured ||
                     outcome.state == NativeRequestBodyState::kMetadataOnly;
  // Read lengths are exact. A read that stopped early counts what it read,
  // which never exceeds an in-memory body's known length.
  if (exact) {
    summary.body_length = outcome.body_length;
    summary.flags &= static_cast<std::uint8_t>(~kNativeRequestBodyLengthPartial);
    summary.flags |= kNativeRequestBodyDigestPresent;
    summary.sha256 = outcome.sha256;
  } else {
    summary.body_length = std::max(summary.body_length, outcome.body_length);
  }
  NativeProbeEvent event = MakeChildEvent(NativeProbeType::kRequestBody, body.parent);
  event.header.monotonic_time_ns = now;
  event.header.artifact_id = outcome.artifact_id;
  event.inline_payload = EncodeNativeRequestBodyPayload(summary);
  emitter(event);
  return event.header.sequence_number;
}

void NativeNetworkCaptureSink::RecordRequestRedirected(
    const std::uint64_t request_id,
    const std::int32_t initiator_request_id,
    const std::uint32_t initiator_process_id,
    const std::uint32_t tab_id,
    const std::uint64_t frame_id,
    const std::uint64_t browser_context_id_high,
    const std::uint64_t browser_context_id_low,
    const net::RedirectInfo& redirect_info,
    const network::mojom::URLResponseHead& response_head) noexcept {
  const NativeProbeEmitter emitter = emitter_.load(std::memory_order_acquire);
  if (!emitter) [[likely]] {
    return;
  }
  const std::uint64_t monotonic_time_ns =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  if ((category_mask_.load(std::memory_order_relaxed) &
       NativeProbeCategoryMask(NativeProbeCategory::kNetwork)) == 0 ||
      monotonic_time_ns >= expires_at_monotonic_ns_.load(std::memory_order_relaxed)) {
    return;
  }

  NativeProbeEvent event = MakeNetworkEvent(
      NativeProbeType::kRequestRedirected, NativeProbeSession::Get().NextBrowserSequence(),
      monotonic_time_ns, session_id_.load(std::memory_order_relaxed), request_id,
      initiator_request_id, initiator_process_id, tab_id, frame_id, browser_context_id_high,
      browser_context_id_low);
  event.header.status_code = response_head.headers ? response_head.headers->response_code() : 0;
  event.header.encoded_data_length = response_head.encoded_data_length;
  const std::string_view host = redirect_info.new_url.host();
  const NativeSpelledScheme spelled =
      SpellNativeRedirectScheme(redirect_info.new_url.scheme(), host);
  SetPayload(event, redirect_info.new_method, " ", spelled.scheme, spelled.separator, host);
  emitter(event);
  RedirectUnreportedCors(request_id, redirect_info);
  if (!capture_content_.load(std::memory_order_relaxed)) {
    return;
  }
  EmitRequestTarget(emitter, event.header, redirect_info.new_url);
  EmitResponseBody(emitter, event.header, response_head, NativeResponseBodyState::kRedirected);
  base::AutoLock lock(header_lock_);
  const auto tracked = tracked_headers_.find(request_id);
  TrackedHeaders* const entry = tracked == tracked_headers_.end() ? nullptr : &tracked->second;
  if (response_head.headers) {
    NativeHeaderBlockSummary summary;
    summary.status_code = StatusCodeOf(*response_head.headers);
    summary.hop = entry ? entry->open.hop : 0;
    SetRemoteEndpoint(summary, response_head);
    EmitHeaderBlock(emitter, NativeProbeType::kResponseHeaders, event.header, summary,
                    entry ? std::string_view(entry->open.url) : std::string_view(),
                    ResponseLines(*response_head.headers));
  }
  if (entry) {
    EndHeaderHop(*entry, response_head.emitted_extra_info);
    entry->open =
        HeaderHop{event.header, entry->open.hop + 1, NativeArtifactUrl(redirect_info.new_url),
                  redirect_info.new_method == "HEAD"};
    entry->open_received = false;
  }
}

std::uint64_t NativeNetworkCaptureSink::RecordResponseStarted(
    const std::uint64_t request_id,
    const std::int32_t initiator_request_id,
    const std::uint32_t initiator_process_id,
    const std::uint32_t tab_id,
    const std::uint64_t frame_id,
    const std::uint64_t browser_context_id_high,
    const std::uint64_t browser_context_id_low,
    const network::mojom::URLResponseHead& response_head,
    const bool synthetic,
    const net::HttpResponseHeaders* const network_headers,
    const bool has_body,
    const std::string_view answer_url) noexcept {
  const NativeProbeEmitter emitter = emitter_.load(std::memory_order_acquire);
  if (!emitter) [[likely]] {
    return 0;
  }
  const std::uint64_t monotonic_time_ns =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  if ((category_mask_.load(std::memory_order_relaxed) &
       NativeProbeCategoryMask(NativeProbeCategory::kNetwork)) == 0 ||
      monotonic_time_ns >= expires_at_monotonic_ns_.load(std::memory_order_relaxed)) {
    return 0;
  }

  const std::uint64_t sequence_number = NativeProbeSession::Get().NextBrowserSequence();
  NativeProbeEvent event = MakeNetworkEvent(
      NativeProbeType::kResponseStarted, sequence_number, monotonic_time_ns,
      session_id_.load(std::memory_order_relaxed), request_id, initiator_request_id,
      initiator_process_id, tab_id, frame_id, browser_context_id_high, browser_context_id_low);
  event.header.status_code = response_head.headers ? response_head.headers->response_code() : 0;
  event.header.encoded_data_length = response_head.encoded_data_length;
  if (response_head.was_fetched_via_cache) {
    event.header.flags |= static_cast<std::uint16_t>(NativeProbeFlag::kFromCache);
  }
  if (response_head.was_fetched_via_service_worker) {
    event.header.flags |= static_cast<std::uint16_t>(NativeProbeFlag::kFromServiceWorker);
  }
  if (synthetic) {
    SetPayload(event, "synthetic_shields; ", response_head.mime_type);
  } else {
    SetPayload(event, response_head.mime_type,
               "; protocol=", response_head.alpn_negotiated_protocol);
  }
  emitter(event);
  // A Shields stub is synthetic: no received headers and no network body.
  if (synthetic || !capture_content_.load(std::memory_order_relaxed)) {
    return sequence_number;
  }
  auto& bodies = NativeResponseBodyCapture::Get();
  if (!has_body || IsNativePreflightRequest(request_id)) {
    // What follows a WebSocket handshake is the connection's messages, and the
    // network service reads a preflight's headers and drops its body.
  } else if (bodies.IsEnabled() && NativeArtifactCaptureSink::Get().IsEnabled()) {
    bodies.NoteResponseStarted(event.header);
  } else {
    EmitResponseBody(emitter, event.header, response_head,
                     NativeResponseBodyState::kNotCapturedArtifactUnavailable);
  }
  // The headers the network sent, before Brave's own response-header rewrite.
  const net::HttpResponseHeaders* const headers =
      network_headers ? network_headers : response_head.headers.get();
  base::AutoLock lock(header_lock_);
  const auto tracked = tracked_headers_.find(request_id);
  TrackedHeaders* const entry = tracked == tracked_headers_.end() ? nullptr : &tracked->second;
  if (headers) {
    NativeHeaderBlockSummary summary;
    summary.status_code = StatusCodeOf(*headers);
    summary.hop = entry ? entry->open.hop : 0;
    SetRemoteEndpoint(summary, response_head);
    EmitHeaderBlock(emitter, NativeProbeType::kResponseHeaders, event.header, summary,
                    entry ? std::string_view(entry->open.url) : answer_url,
                    ResponseLines(*headers));
  }
  if (entry) {
    std::size_t line = 0;
    std::string name;
    std::string value;
    entry->stripped_head = headers && !response_head.was_fetched_via_service_worker &&
                           entry->open.url.starts_with("http") &&
                           !headers->EnumerateHeaderLines(&line, &name, &value);
    const int status = headers ? headers->response_code() : 0;
    entry->no_body = entry->open.head || status == 204 || status == 205;
    EndHeaderHop(*entry, response_head.emitted_extra_info);
  }
  return sequence_number;
}

void NativeNetworkCaptureSink::RecordRequestCompleted(
    const std::uint64_t request_id,
    const std::int32_t initiator_request_id,
    const std::uint32_t initiator_process_id,
    const std::uint32_t tab_id,
    const std::uint64_t frame_id,
    const std::uint64_t browser_context_id_high,
    const std::uint64_t browser_context_id_low,
    const network::URLLoaderCompletionStatus& status,
    const std::string_view disposition,
    const bool redirect_not_followed) noexcept {
  const NativeProbeEmitter emitter = emitter_.load(std::memory_order_acquire);
  if (!emitter) [[likely]] {
    return;
  }
  unreported_cors_.erase(request_id);
  // A session keeps scripts and modules without request content, and without
  // this category.
  NativeArtifactCaptureSink::Get().EndResponse(request_id, status.error_code);
  if (capture_content_.load(std::memory_order_relaxed)) {
    base::AutoLock lock(header_lock_);
    // The blocks of a request answered at once can come after its end, so it
    // stays tracked until enough others ended.
    if (const auto tracked = tracked_headers_.find(request_id);
        tracked != tracked_headers_.end() && !tracked->second.ended) {
      tracked->second.ended = true;
      ended_headers_.push_back(request_id);
      if (ended_headers_.size() > kNativeHeaderEndedRequests) {
        tracked_headers_.erase(ended_headers_.front());
        ended_headers_.pop_front();
      }
    }
  }
  const std::uint64_t monotonic_time_ns =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  if ((category_mask_.load(std::memory_order_relaxed) &
       NativeProbeCategoryMask(NativeProbeCategory::kNetwork)) == 0 ||
      monotonic_time_ns >= expires_at_monotonic_ns_.load(std::memory_order_relaxed)) {
    return;
  }

  NativeProbeEvent event = MakeNetworkEvent(
      status.error_code == 0 ? NativeProbeType::kRequestCompleted : NativeProbeType::kRequestFailed,
      NativeProbeSession::Get().NextBrowserSequence(), monotonic_time_ns,
      session_id_.load(std::memory_order_relaxed), request_id, initiator_request_id,
      initiator_process_id, tab_id, frame_id, browser_context_id_high, browser_context_id_low);
  event.header.error_code = status.error_code;
  // Chromium 157 counts these as unsigned base::ByteSize; the record keeps
  // its signed 64-bit fields.
  event.header.encoded_data_length =
      base::saturated_cast<std::int64_t>(status.encoded_data_length.InBytes());
  event.header.decoded_body_length =
      base::saturated_cast<std::int64_t>(status.decoded_body_length.InBytes());
  SetPayload(event,
             disposition.empty() ? (status.error_code == 0 ? "completed" : "failed") : disposition,
             redirect_not_followed ? "; redirect_not_followed" : "");
  emitter(event);
  if (capture_content_.load(std::memory_order_relaxed)) {
    NoteBlockedBody(request_id, frame_id, status);
    NativeResponseBodyCapture::Get().OnCompleted(request_id, frame_id, status.error_code);
    ExpirePreflightsOf(request_id);
  }
}

void NativeNetworkCaptureSink::RecordNetworkHeaders(
    const NativeNetworkHeadersKind kind,
    const std::string_view devtools_request_id,
    const std::vector<network::mojom::HttpRawHeaderPairPtr>& headers,
    const NativeNetworkCookies cookies,
    const std::int32_t response_code) noexcept {
  const NativeProbeEmitter emitter = emitter_.load(std::memory_order_acquire);
  if (!emitter || !capture_content_.load(std::memory_order_relaxed)) {
    return;
  }
  const std::uint64_t monotonic_time_ns =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  if ((category_mask_.load(std::memory_order_relaxed) &
       NativeProbeCategoryMask(NativeProbeCategory::kNetwork)) == 0 ||
      monotonic_time_ns >= expires_at_monotonic_ns_.load(std::memory_order_relaxed)) {
    return;
  }
  base::AutoLock lock(header_lock_);
  TrackedHeaders* const tracked = HeadersOf(devtools_request_id, kind);
  const auto count = [](std::uint32_t& unattributed) {
    if (unattributed != std::numeric_limits<std::uint32_t>::max()) {
      ++unattributed;
    }
  };
  // A raw response is both a header block and a received cookie list.
  const auto lost = [&] {
    count(unattributed_header_blocks_);
    if (kind == NativeNetworkHeadersKind::kRawResponse) {
      count(unattributed_cookie_lists_);
    }
  };
  if (!tracked) {
    // An unknown DevTools-owned ID is a preflight whose request notification is
    // still on its own pipe, or not this sink's request.
    if (RequestIdOfHeaderId(devtools_request_id) != 0) {
      lost();
    } else {
      KeepUnclaimedBlock(kind, devtools_request_id, headers, cookies, response_code);
    }
    return;
  }
  TrackedHeaders& entry = *tracked;
  const auto lines = [&headers](const auto& visit) {
    for (const auto& header : headers) {
      if (header) {
        visit(header->key, header->value);
      }
    }
  };
  NativeHeaderBlockSummary summary;
  if (kind == NativeNetworkHeadersKind::kRawResponse) {
    if (!entry.raw_hop) {
      lost();
      return;
    }
    entry.raw_response_due = false;
    NoteRawResponse(entry, headers);
    // The headers the network stack received, before the response head crosses
    // Mojo: URLResponseHead's copy has no Set-Cookie, Set-Cookie2 or
    // Clear-Site-Data at the pin (HttpResponseHeaders::SerializeForMojoIpc).
    summary.source = NativeHeaderSource::kNetwork;
    summary.status_code = static_cast<std::uint16_t>(
        response_code >= 100 && response_code <= 999 ? response_code : 0);
    summary.hop = entry.raw_hop->hop;
    EmitHeaderBlock(emitter, NativeProbeType::kResponseHeaders, entry.raw_hop->parent, summary,
                    entry.raw_hop->url, lines);
    if (cookies.received) {
      NativeCookieListSummary received;
      received.direction = NativeCookieDirection::kReceived;
      received.hop = entry.raw_hop->hop;
      EmitCookieList(emitter, entry.raw_hop->parent, received, entry.raw_hop->url,
                     ReceivedCookies(*cookies.received));
    }
    return;
  }
  if (kind == NativeNetworkHeadersKind::kEarlyHints) {
    summary.source = NativeHeaderSource::kEarlyHints;
    summary.status_code = 103;
    summary.hop = entry.open.hop;
    EmitHeaderBlock(emitter, NativeProbeType::kResponseHeaders, entry.open.parent, summary,
                    entry.open.url, lines);
    return;
  }
  HeaderHop hop;
  if (!entry.awaiting.empty()) {
    hop = std::move(entry.awaiting.front());
    entry.awaiting.erase(entry.awaiting.begin());
  } else {
    hop = entry.open;
    entry.open_received = true;
  }
  summary.source = NativeHeaderSource::kNetwork;
  summary.hop = hop.hop;
  EmitHeaderBlock(emitter, NativeProbeType::kRequestHeaders, hop.parent, summary, hop.url, lines);
  if (cookies.sent) {
    NativeCookieListSummary sent;
    sent.hop = hop.hop;
    EmitCookieList(emitter, hop.parent, sent, hop.url, SentCookies(*cookies.sent));
  }
  entry.raw_hop = std::move(hop);
  entry.raw_response_due = true;
}

}  // namespace reb
