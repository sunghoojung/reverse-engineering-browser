// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/browser/native_websocket_relay.h"

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <string>
#include <utility>

#include "base/strings/string_util.h"
#include "brave/components/reverse_engineering_browser/browser/native_factory_scope.h"
#include "brave/components/reverse_engineering_browser/browser/native_network_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_probe_session.h"
#include "brave/components/reverse_engineering_browser/browser/native_tab_of.h"
#include "brave/components/reverse_engineering_browser/browser/native_tab_resolver.h"
#include "brave/components/reverse_engineering_browser/browser/native_websocket_capture.h"
#include "brave/components/reverse_engineering_browser/browser/native_websocket_connection.h"
#include "brave/components/reverse_engineering_browser/common/native_request_namespace.h"
#include "brave/components/reverse_engineering_browser/common/native_tab_link.h"
#include "brave/components/reverse_engineering_browser/common/native_websocket_hook.h"
#include "content/public/browser/browser_context.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/render_process_host.h"
#include "mojo/public/cpp/bindings/pending_remote.h"
#include "net/http/http_request_headers.h"
#include "services/network/public/cpp/resource_request.h"
#include "services/network/public/mojom/websocket.mojom.h"
#include "services/network/public/mojom/websocket_observer.mojom.h"
#include "url/gurl.h"
#include "url/origin.h"

namespace reb {
namespace {

// blink::mojom::ResourceType::kSubResource; Chromium has no type for a socket.
constexpr int kResourceType = 6;

std::uint64_t NextRequestId() {
  // Never reset, so a connection that outlives its session joins no later one.
  static std::uint64_t next = kNativeWebSocketRequestIdBase;
  return next++;
}

NativeUrlLoaderFactoryKind FactoryKindOf(const NativeWebSocketOwner owner) {
  switch (owner) {
    case NativeWebSocketOwner::kDocument:
      return NativeUrlLoaderFactoryKind::kDocumentSubResource;
    case NativeWebSocketOwner::kDedicatedWorker:
    case NativeWebSocketOwner::kSharedWorker:
      return NativeUrlLoaderFactoryKind::kWorkerSubResource;
    case NativeWebSocketOwner::kServiceWorker:
      break;
  }
  return NativeUrlLoaderFactoryKind::kServiceWorkerSubResource;
}

// The identity BraveProxyingURLLoaderFactory gives a request of the same page.
NativeWebSocketIdentity IdentityOf(const NativeWebSocketAttempt& attempt,
                                   const NativeFactoryScope& scope) {
  NativeWebSocketIdentity identity;
  identity.request_id = NextRequestId();
  if (attempt.renderer_request_id > 0) {
    content::RenderProcessHost* const process =
        content::RenderProcessHost::FromID(attempt.render_process_id);
    if (process && process->GetProcess().IsValid()) {
      identity.initiator_process_id = static_cast<std::uint32_t>(process->GetProcess().Pid());
      identity.initiator_request_id = attempt.renderer_request_id;
    }
  }
  if (attempt.frame) {
    // A copy, since the frame returns its token by value.
    const base::UnguessableToken token = attempt.frame->GetGlobalFrameToken().frame_token.value();
    identity.frame_id =
        NativeContextFold(token.GetHighForSerialization(), token.GetLowForSerialization());
  }
  identity.tab_id = scope.tab_id ? scope.tab_id : NativeTabOf(attempt.frame);
  if (identity.tab_id == 0 && identity.frame_id != 0) {
    identity.tab_id =
        NativeTabResolver::Get().FrameTab(attempt.render_process_id, identity.frame_id);
  }
  const base::UnguessableToken& context = attempt.context->UniqueToken();
  identity.browser_context_id_high = context.GetHighForSerialization();
  identity.browser_context_id_low = context.GetLowForSerialization();
  return identity;
}

// What the page and the browser give the network service, which adds the rest.
network::ResourceRequest RequestOf(const NativeWebSocketAttempt& attempt) {
  network::ResourceRequest request;
  request.url = *attempt.url;
  request.request_initiator = *attempt.origin;
  request.resource_type = kResourceType;
  if (attempt.user_agent) {
    request.headers.SetHeader(net::HttpRequestHeaders::kUserAgent, *attempt.user_agent);
  }
  request.headers.SetHeader(net::HttpRequestHeaders::kOrigin, attempt.origin->Serialize());
  if (!attempt.requested_protocols->empty()) {
    request.headers.SetHeader("Sec-WebSocket-Protocol",
                              base::JoinString(*attempt.requested_protocols, ", "));
  }
  return request;
}

// Until the session expires, so also after the recorder's own flush just before
// that: NativeWebSocketCapture::Connect() decides what a connection has then.
bool RecordsFor(content::BrowserContext* const context) {
  return NativeNetworkCaptureSink::Get().IsEnabled() &&
         NativeNetworkCaptureSink::Get().IsOwnedContext(context);
}

mojo::PendingRemote<network::mojom::WebSocketObserver> ObserveAttempt(
    const NativeWebSocketAttempt& attempt,
    mojo::PendingRemote<network::mojom::WebSocketHandshakeClient>& client) {
  if (!RecordsFor(attempt.context)) {
    return {};
  }
  const int factory_kind = static_cast<int>(FactoryKindOf(attempt.owner));
  const NativeFactoryScope scope = NativeFactoryScopeOf(
      attempt.context, attempt.frame, attempt.render_process_id, factory_kind, *attempt.origin);
  const NativeRequestExclusion exclusion = NativeProxyRequestExclusion(
      scope, factory_kind, attempt.url->scheme(),
      {.child_id = attempt.render_process_id,
       .request_id = static_cast<std::uint32_t>(attempt.renderer_request_id)});
  if (exclusion.exclusion_class != 0) {
    if (exclusion.counted_here) {
      NativeProbeSession::Get().NoteBrowserRequestExcluded(exclusion.exclusion_class);
    }
    return {};
  }
  const NativeWebSocketIdentity identity = IdentityOf(attempt, scope);
  network::ResourceRequest request = RequestOf(attempt);
  if (!NativeWebSocketCapture::Get().Connect(identity, request,
                                             static_cast<std::uint16_t>(std::min<std::size_t>(
                                                 attempt.requested_protocols->size(), 65535)))) {
    return {};
  }
  NativeNetworkCaptureSink::Get().AssignNetworkHeadersId(identity.request_id, request);
  return FollowNativeWebSocket(identity.request_id, std::move(request.devtools_request_id), client);
}

void NoteUnrecordedConnection(content::BrowserContext* const context,
                              const std::uint8_t exclusion_class) {
  if (RecordsFor(context)) {
    NativeProbeSession::Get().NoteBrowserRequestExcluded(exclusion_class);
  }
}

}  // namespace

void StartNativeWebSocketRelay() noexcept {
  SetNativeWebSocketObservers(&ObserveAttempt, &NoteUnrecordedConnection);
}

void StopNativeWebSocketRelay() noexcept {
  SetNativeWebSocketObservers(nullptr, nullptr);
}

}  // namespace reb
