// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_JS_DISPATCH_BLINK_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_JS_DISPATCH_BLINK_H_

// Names the worker or worklet a JavaScript dispatch ran in (Chromium patch
// 0073). Included by Blink files only: it names ExecutionContext, which the
// renderer sink does not link. It belongs to no GN target, like the other
// *_blink.h headers.

#include <cstdint>
#include <optional>

#include "brave/components/reverse_engineering_browser/common/native_js_dispatch.h"
#include "brave/components/reverse_engineering_browser/common/native_tab_link.h"
#include "third_party/blink/renderer/core/execution_context/execution_context.h"

namespace reb::js_dispatch_blink {

inline std::uint64_t FoldToken(const blink::ExecutionContextToken& token) {
  return token.Visit([](const auto& typed) {
    return NativeContextFold(typed.value().GetHighForSerialization(),
                             typed.value().GetLowForSerialization());
  });
}

// Writes the realm and owner of a live worker or worklet and returns its own
// context ID, the one its script_compiled records carry. Returns 0, and writes
// nothing, for any other context: the caller names a document by its frame,
// and a ShadowRealm has no identity here.
inline std::uint64_t DescribeWorker(const blink::ExecutionContext& context,
                                    NativeJsDispatchObservationPayload& payload) {
  if (!context.IsWorkerOrWorkletGlobalScope()) {
    return 0;
  }
  NativeJsDispatchRealm realm;
  if (context.IsDedicatedWorkerGlobalScope()) {
    realm = NativeJsDispatchRealm::kDedicatedWorker;
  } else if (context.IsSharedWorkerGlobalScope()) {
    realm = NativeJsDispatchRealm::kSharedWorker;
  } else if (context.IsServiceWorkerGlobalScope()) {
    realm = NativeJsDispatchRealm::kServiceWorker;
  } else if (context.IsAudioWorkletGlobalScope()) {
    realm = NativeJsDispatchRealm::kAudioWorklet;
  } else if (context.IsWorkletGlobalScope()) {
    realm = NativeJsDispatchRealm::kWorklet;
  } else {
    return 0;
  }
  const std::optional<blink::ExecutionContextToken> creator =
      context.GetParentExecutionContextToken();
  payload.realm = static_cast<std::uint8_t>(realm);
  // A shared storage worklet's creator token is one made up for it.
  const bool owned =
      creator && !context.GetExecutionContextToken().Is<blink::SharedStorageWorkletToken>();
  payload.owner_context_id = owned ? FoldToken(*creator) : 0;
  return FoldToken(context.GetExecutionContextToken());
}

}  // namespace reb::js_dispatch_blink

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_JS_DISPATCH_BLINK_H_
