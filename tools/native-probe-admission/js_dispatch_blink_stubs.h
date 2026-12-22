// The part of Blink's ExecutionContext that native_js_dispatch_blink.h reads.
#pragma once
#include <cstdint>
#include <optional>
#include <utility>
#include <variant>

namespace blink {
struct StubToken {
  std::uint64_t high = 0, low = 0;
  std::uint64_t GetHighForSerialization() const { return high; }
  std::uint64_t GetLowForSerialization() const { return low; }
};
template <int kTag>
struct StubTypedToken {
  StubToken token;
  const StubToken& value() const { return token; }
};
using LocalFrameToken = StubTypedToken<0>;
using DedicatedWorkerToken = StubTypedToken<1>;
using SharedWorkerToken = StubTypedToken<2>;
using ServiceWorkerToken = StubTypedToken<3>;
using PaintWorkletToken = StubTypedToken<4>;
using AudioWorkletToken = StubTypedToken<5>;
using SharedStorageWorkletToken = StubTypedToken<6>;

class ExecutionContextToken {
 public:
  template <int kTag>
  ExecutionContextToken(const StubTypedToken<kTag>& token) : value_(token) {}
  template <class Token>
  bool Is() const {
    return std::holds_alternative<Token>(value_);
  }
  template <class Visitor>
  auto Visit(Visitor&& visitor) const {
    return std::visit(std::forward<Visitor>(visitor), value_);
  }

 private:
  std::variant<LocalFrameToken,
               DedicatedWorkerToken,
               SharedWorkerToken,
               ServiceWorkerToken,
               PaintWorkletToken,
               AudioWorkletToken,
               SharedStorageWorkletToken>
      value_;
};

class ExecutionContext {
 public:
  enum class Kind {
    kWindow,
    kDedicatedWorker,
    kSharedWorker,
    kServiceWorker,
    kWorklet,
    kAudioWorklet,
    kShadowRealm
  };
  ExecutionContext(Kind kind,
                   ExecutionContextToken token,
                   std::optional<ExecutionContextToken> creator)
      : kind_(kind), token_(token), creator_(creator) {}
  bool IsWorkerOrWorkletGlobalScope() const {
    return kind_ != Kind::kWindow && kind_ != Kind::kShadowRealm;
  }
  bool IsDedicatedWorkerGlobalScope() const { return kind_ == Kind::kDedicatedWorker; }
  bool IsSharedWorkerGlobalScope() const { return kind_ == Kind::kSharedWorker; }
  bool IsServiceWorkerGlobalScope() const { return kind_ == Kind::kServiceWorker; }
  // An AudioWorkletGlobalScope is a WorkletGlobalScope too.
  bool IsWorkletGlobalScope() const {
    return kind_ == Kind::kWorklet || kind_ == Kind::kAudioWorklet;
  }
  bool IsAudioWorkletGlobalScope() const { return kind_ == Kind::kAudioWorklet; }
  ExecutionContextToken GetExecutionContextToken() const { return token_; }
  std::optional<ExecutionContextToken> GetParentExecutionContextToken() const { return creator_; }

 private:
  Kind kind_;
  ExecutionContextToken token_;
  std::optional<ExecutionContextToken> creator_;
};
}  // namespace blink
