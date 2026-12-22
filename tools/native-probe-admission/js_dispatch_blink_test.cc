// The Blink side of a worker's JavaScript dispatch record: the real
// native_js_dispatch_blink.h against a stand-in ExecutionContext. The names and
// signatures it uses match Chromium 157.0.8103.79; that the global scopes
// answer them as the stand-in does is not shown here.
#include <cstdint>
#include <cstdlib>
#include <iostream>
#include <optional>
#include <variant>

#include "brave/components/reverse_engineering_browser/common/native_js_dispatch.h"
#include "js_dispatch_blink_stubs.h"

#include "brave/components/reverse_engineering_browser/renderer/native_js_dispatch_blink.h"

namespace {
using blink::ExecutionContext;
using blink::ExecutionContextToken;
using Realm = reb::NativeJsDispatchRealm;

void Require(const bool condition, const char* const what) {
  if (!condition) {
    std::cerr << "FAIL native JS dispatch realm: " << what << '\n';
    std::exit(1);
  }
}

// high = 1 << 60 so the rotation of the fold is visible.
constexpr std::uint64_t kHigh = std::uint64_t{1} << 60U;
constexpr std::uint64_t kRotated = std::uint64_t{1} << 13U;
}  // namespace

int main() {
  const auto described = [](const ExecutionContext::Kind kind, const ExecutionContextToken& token,
                            const std::optional<ExecutionContextToken>& creator, const Realm realm,
                            const std::uint64_t owner) {
    reb::NativeJsDispatchObservationPayload payload;
    const ExecutionContext context(kind, token, creator);
    Require(reb::js_dispatch_blink::DescribeWorker(context, payload) == (kRotated ^ 5),
            "context identity");
    Require(payload.realm == static_cast<std::uint8_t>(realm), "realm");
    Require(payload.owner_context_id == owner, "owner");
    Require(reb::IsValidNativeJsDispatchRealm(payload.realm, payload.owner_context_id),
            "a described context is one the record accepts");
  };
  using Kind = ExecutionContext::Kind;
  const ExecutionContextToken frame = blink::LocalFrameToken{{0, 8}};
  const ExecutionContextToken parent = blink::DedicatedWorkerToken{{0, 9}};
  described(Kind::kDedicatedWorker, blink::DedicatedWorkerToken{{kHigh, 5}}, frame,
            Realm::kDedicatedWorker, 8);
  described(Kind::kDedicatedWorker, blink::DedicatedWorkerToken{{kHigh, 5}}, parent,
            Realm::kDedicatedWorker, 9);
  described(Kind::kSharedWorker, blink::SharedWorkerToken{{kHigh, 5}}, std::nullopt,
            Realm::kSharedWorker, 0);
  described(Kind::kServiceWorker, blink::ServiceWorkerToken{{kHigh, 5}}, std::nullopt,
            Realm::kServiceWorker, 0);
  described(Kind::kWorklet, blink::PaintWorkletToken{{kHigh, 5}}, frame, Realm::kWorklet, 8);
  described(Kind::kAudioWorklet, blink::AudioWorkletToken{{kHigh, 5}}, frame, Realm::kAudioWorklet,
            8);
  // Its creator token is a random one, so the record names none.
  described(Kind::kWorklet, blink::SharedStorageWorkletToken{{kHigh, 5}}, frame, Realm::kWorklet,
            0);
  for (const Kind kind : {Kind::kWindow, Kind::kShadowRealm}) {
    reb::NativeJsDispatchObservationPayload payload;
    const ExecutionContext context(kind, blink::LocalFrameToken{{kHigh, 5}}, frame);
    Require(reb::js_dispatch_blink::DescribeWorker(context, payload) == 0 && payload.realm == 1 &&
                payload.owner_context_id == 0,
            "a context that is no worker is left alone");
  }
  std::cout << "PASS native JS dispatch realm: a dedicated, nested, shared and service worker, a "
               "worklet, an audio worklet and a shared storage worklet name themselves and their "
               "creator; a document and a ShadowRealm do not\n";
}
