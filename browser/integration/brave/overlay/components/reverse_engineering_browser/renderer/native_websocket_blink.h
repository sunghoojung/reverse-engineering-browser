// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_WEBSOCKET_BLINK_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_WEBSOCKET_BLINK_H_

#include <cstdint>
#include <string_view>

#include "brave/components/reverse_engineering_browser/common/native_websocket.h"
#include "brave/components/reverse_engineering_browser/renderer/native_fetch_owner.h"
#include "brave/components/reverse_engineering_browser/renderer/native_probe_sink.h"
#include "brave/components/reverse_engineering_browser/renderer/native_renderer_request.h"
#include "brave/components/reverse_engineering_browser/renderer/native_request_stack.h"
#include "third_party/blink/public/platform/web_url_request_util.h"
#include "third_party/blink/renderer/core/execution_context/execution_context.h"
#include "third_party/blink/renderer/platform/loader/fetch/fetch_context.h"
#include "third_party/blink/renderer/platform/loader/fetch/resource_fetcher.h"
#include "third_party/blink/renderer/platform/weborigin/kurl.h"
#include "url/gurl.h"

// Blink hooks for protocol/native-websocket-v1.md; one atomic load without a
// capture.
namespace reb::websocket_blink {

// request_initiated and the records that join it, as resource_request_sender.cc
// makes them for a request. Called while the script that opens the connection
// runs.
inline NativeRendererRequest RecordStart(blink::ExecutionContext& context, const blink::KURL& url) {
  NativeProbeSink& sink = NativeProbeSink::Get();
  if (!sink.IsCaptureArmed()) [[likely]] {
    return {};
  }
  blink::ResourceFetcher* const fetcher = context.Fetcher();
  const NativeFetchOwnerScope owner(fetcher ? fetcher->Context().GetNativeFetchOwner()
                                            : NativeFetchOwner{});
  const GURL target(url);
  const int request_id = blink::GenerateRequestId();
  const NativeRendererRequest start =
      sink.RecordRequestInitiated(request_id, "GET", target.scheme(), target.host());
  sink.RecordNativeJsInvocationRequest(request_id);
  NativeRequestStackWalk::Record(request_id, start.initiated_sequence);
  return start;
}

// Ends the row of a connection the page's own security refused, which the
// browser never hears of.
inline void RecordRefusal(const NativeRendererRequest& start,
                          const blink::KURL& url,
                          const std::int32_t net_error,
                          const std::string_view disposition) {
  if (!start.recorded()) [[likely]] {
    return;
  }
  const GURL whole(url);
  const std::string_view target = whole.PathForRequestPiece();
  NativeProbeSink::Get().RecordRendererRequestRefused(start, target, target.size(), whole.IntPort(),
                                                      net_error, disposition);
}

// The ID the browser joins its own records to, or 0 when there is no record.
[[nodiscard]] inline std::int32_t RequestId(const NativeRendererRequest& start) noexcept {
  return start.recorded() ? static_cast<std::int32_t>(start.request_id) : 0;
}

}  // namespace reb::websocket_blink

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_WEBSOCKET_BLINK_H_
