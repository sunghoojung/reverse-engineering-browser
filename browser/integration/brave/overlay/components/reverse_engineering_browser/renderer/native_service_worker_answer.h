// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_SERVICE_WORKER_ANSWER_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_SERVICE_WORKER_ANSWER_H_

#include <cstdint>
#include <string>

#include "base/component_export.h"
#include "mojo/public/cpp/system/data_pipe.h"

namespace reb {

// What a service worker answered one of a page's requests with, for the browser
// to record as it records an answer from the network ("What a service worker
// answers" in protocol/native-network-v3.md).
struct NativeServiceWorkerAnswer final {
  std::string url;
  // blink::mojom::ResourceType of the request.
  std::int32_t resource_type = 0;
  std::string mime_type;
  // net::HttpResponseHeaders::raw_headers().
  std::string raw_headers;
  bool has_body = false;
  // The page's own read never depends on this copy. Invalid beside has_body
  // when no pipe could be made for it.
  mojo::ScopedDataPipeConsumerHandle body;
};

// Off, this is one atomic load.
[[nodiscard]] COMPONENT_EXPORT(
    REB_NATIVE_PROBE_SINK) bool WantsNativeServiceWorkerAnswers() noexcept;

// The pipe a second read of a Blob body is written into.
[[nodiscard]] COMPONENT_EXPORT(REB_NATIVE_PROBE_SINK) mojo::ScopedDataPipeProducerHandle
    OpenNativeServiceWorkerBody(NativeServiceWorkerAnswer& answer);

// A stream can be read once only, so the page gets the returned pipe, which
// carries exactly `stream`, and the answer the same bytes. A browser that is
// out of room holds the stream back, as it does a response from the network;
// one that stopped reading does not.
[[nodiscard]] COMPONENT_EXPORT(REB_NATIVE_PROBE_SINK) mojo::ScopedDataPipeConsumerHandle
    CopyNativeServiceWorkerStream(mojo::ScopedDataPipeConsumerHandle stream,
                                  NativeServiceWorkerAnswer& answer);

COMPONENT_EXPORT(REB_NATIVE_PROBE_SINK)
void RecordNativeServiceWorkerAnswer(std::int32_t request_id,
                                     NativeServiceWorkerAnswer answer) noexcept;

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_SERVICE_WORKER_ANSWER_H_
