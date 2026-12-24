// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// base::OnceCallback, RepeatingCallback, the binds and weak pointers, working.
// BindOnce and BindRepeating deduce the callback type from the functor and the
// arguments bound to it, as the real ones do, so a call that binds the wrong
// number of arguments, or arguments of the wrong type, does not compile.
#ifndef REB_TOOLS_NATIVE_DEBUGGER_PAUSE_CALLBACK_STUBS_H_
#define REB_TOOLS_NATIVE_DEBUGGER_PAUSE_CALLBACK_STUBS_H_

#include <memory>
#include <tuple>
#include <type_traits>
#include <utility>

#include "base_stubs.h"

namespace base {

template <typename Signature>
class OnceCallback;
template <typename Signature>
class RepeatingCallback;

template <typename R, typename... Args>
class RepeatingCallback<R(Args...)> {
 public:
  RepeatingCallback() = default;
  explicit RepeatingCallback(std::shared_ptr<std::function<R(Args...)>> run)
      : run_(std::move(run)) {}
  explicit operator bool() const { return run_ != nullptr; }
  R Run(Args... args) const {
    if (!run_) {
      stand_in::Crash("ran a null repeating callback");
    }
    return (*run_)(std::forward<Args>(args)...);
  }

 private:
  std::shared_ptr<std::function<R(Args...)>> run_;
};

template <typename R, typename... Args>
class OnceCallback<R(Args...)> {
 public:
  struct Body {
    virtual ~Body() = default;
    virtual R Run(Args...) = 0;
  };
  OnceCallback() = default;
  explicit OnceCallback(std::unique_ptr<Body> body) : body_(std::move(body)) {}
  OnceCallback(OnceCallback&&) noexcept = default;
  OnceCallback& operator=(OnceCallback&&) noexcept = default;
  OnceCallback(const OnceCallback&) = delete;
  OnceCallback& operator=(const OnceCallback&) = delete;
  explicit operator bool() const { return body_ != nullptr; }
  void Reset() { body_.reset(); }
  R Run(Args... args) && {
    if (!body_) {
      stand_in::Crash("ran a callback that is null or has run");
    }
    const std::unique_ptr<Body> body = std::move(body_);
    return body->Run(std::forward<Args>(args)...);
  }

 private:
  std::unique_ptr<Body> body_;
};
using OnceClosure = OnceCallback<void()>;
using RepeatingClosure = RepeatingCallback<void()>;

// base/memory/weak_ptr.h
template <typename T>
class WeakPtr {
 public:
  WeakPtr() = default;
  WeakPtr(T* value, std::shared_ptr<bool> alive) : value_(value), alive_(std::move(alive)) {}
  T* get() const { return alive_ && *alive_ ? value_ : nullptr; }
  T* operator->() const { return get(); }
  explicit operator bool() const { return get() != nullptr; }

 private:
  T* value_ = nullptr;
  std::shared_ptr<bool> alive_;
};
template <typename T>
class WeakPtrFactory {
 public:
  explicit WeakPtrFactory(T* value) : value_(value) {}
  ~WeakPtrFactory() { *alive_ = false; }
  WeakPtr<T> GetWeakPtr() { return WeakPtr<T>(value_, alive_); }

 private:
  T* value_;
  std::shared_ptr<bool> alive_ = std::make_shared<bool>(true);
};

namespace internal {

template <typename T>
struct Unretained {
  T* value;
};
template <typename T>
struct Retained {
  scoped_refptr<T> value;
};
template <typename T>
struct Owned {
  std::shared_ptr<T> value;
};

template <typename... Ts>
struct List {};
template <std::size_t N, typename L>
struct Drop {
  // Binding more arguments than the functor takes names no type, which is
  // what reports it.
};
template <typename... Ts>
struct Drop<0, List<Ts...>> {
  using type = List<Ts...>;
};
template <std::size_t N, typename T, typename... Ts>
  requires(N > 0)
struct Drop<N, List<T, Ts...>> {
  using type = typename Drop<N - 1, List<Ts...>>::type;
};

template <typename F, typename = void>
struct Traits;
template <typename R, typename... Ps>
struct Traits<R (*)(Ps...), void> {
  using Ret = R;
  using Params = List<Ps...>;
};
template <typename R, typename C, typename... Ps>
struct Traits<R (C::*)(Ps...), void> {
  using Ret = R;
  using Params = List<C*, Ps...>;
};
template <typename R, typename C, typename... Ps>
struct Traits<R (C::*)(Ps...) const, void> {
  using Ret = R;
  using Params = List<const C*, Ps...>;
};
template <typename R, typename... Ps>
struct Traits<OnceCallback<R(Ps...)>, void> {
  using Ret = R;
  using Params = List<Ps...>;
};
template <typename F>
    struct Traits < F,
    std::enable_if_t < std::is_class_v<F>&& requires {
  &F::operator();
} >> {
  using Inner = Traits<decltype(&F::operator()), void>;
  using Ret = typename Inner::Ret;
  // The closure object is not an argument a caller binds.
  using Params = typename Drop<1, typename Inner::Params>::type;
};

// A bound argument as the functor sees it, moved out for a callback that runs
// once and copied for one that runs again.
template <bool Once, typename T>
decltype(auto) Unwrap(T& bound) {
  if constexpr (Once) {
    return std::move(bound);
  } else {
    return static_cast<const T&>(bound);
  }
}
template <bool Once, typename T>
T* Unwrap(Unretained<T>& bound) {
  return bound.value;
}
template <bool Once, typename T>
T* Unwrap(Retained<T>& bound) {
  return bound.value.get();
}
template <bool Once, typename T>
T* Unwrap(Owned<T>& bound) {
  return bound.value.get();
}

template <typename T>
struct IsWeak : std::false_type {};
template <typename T>
struct IsWeak<WeakPtr<T>> : std::true_type {};

template <bool Once, typename R, typename Functor, typename Bound, typename... Args>
R Invoke(Functor& functor, Bound& bound, Args&&... args) {
  return std::apply(
      [&](auto&... values) -> R {
        if constexpr (std::is_member_function_pointer_v<Functor>) {
          return [&](auto& receiver, auto&... rest) -> R {
            if constexpr (IsWeak<std::decay_t<decltype(receiver)>>::value) {
              if (!receiver.get()) {
                return;
              }
              return (receiver.get()->*functor)(Unwrap<Once>(rest)..., std::forward<Args>(args)...);
            } else if constexpr (requires { receiver.get(); }) {
              // An owning pointer, which lives as long as the callback.
              return (receiver.get()->*functor)(Unwrap<Once>(rest)..., std::forward<Args>(args)...);
            } else {
              return (Unwrap<Once>(receiver)->*functor)(Unwrap<Once>(rest)...,
                                                        std::forward<Args>(args)...);
            }
          }(values...);
        } else if constexpr (requires { typename Functor::Body; }) {
          return std::move(functor).Run(Unwrap<Once>(values)..., std::forward<Args>(args)...);
        } else {
          return functor(Unwrap<Once>(values)..., std::forward<Args>(args)...);
        }
      },
      bound);
}

template <typename R, typename L, typename Functor, typename... Bound>
struct OnceBody;
template <typename R, typename... Args, typename Functor, typename... Bound>
struct OnceBody<R, List<Args...>, Functor, Bound...> final : OnceCallback<R(Args...)>::Body {
  template <typename... Given>
  explicit OnceBody(Functor used, Given&&... given)
      : functor(std::move(used)), bound(std::forward<Given>(given)...) {}
  R Run(Args... args) override {
    return Invoke<true, R>(functor, bound, std::forward<Args>(args)...);
  }
  Functor functor;
  std::tuple<Bound...> bound;
};

template <typename R, typename L>
struct Make;
template <typename R, typename... Args>
struct Make<R, List<Args...>> {
  using Once = OnceCallback<R(Args...)>;
  using Repeating = RepeatingCallback<R(Args...)>;
  template <typename Functor, typename... Bound>
  static Once BindOnce(Functor functor, Bound&&... bound) {
    return Once(std::make_unique<OnceBody<R, List<Args...>, Functor, std::decay_t<Bound>...>>(
        std::move(functor), std::forward<Bound>(bound)...));
  }
  template <typename Functor, typename... Bound>
  static Repeating BindRepeating(Functor functor, Bound&&... bound) {
    auto held = std::make_shared<std::tuple<std::decay_t<Bound>...>>(std::forward<Bound>(bound)...);
    return Repeating(
        std::make_shared<std::function<R(Args...)>>([functor, held](Args... args) mutable -> R {
          return Invoke<false, R>(functor, *held, std::forward<Args>(args)...);
        }));
  }
};

template <typename Functor, std::size_t Bound>
using MakeFor = Make<typename Traits<std::decay_t<Functor>>::Ret,
                     typename Drop<Bound, typename Traits<std::decay_t<Functor>>::Params>::type>;

// What base::DoNothing() returns: convertible to any callback whose return
// type is void.
struct DoNothingCallback {
  template <typename... Ps>
  operator OnceCallback<void(Ps...)>() const {  // NOLINT(runtime/explicit)
    return Make<void, List<Ps...>>::BindOnce([](Ps...) {});
  }
};

}  // namespace internal

template <typename T>
internal::Unretained<T> Unretained(T* value) {
  return {value};
}
template <typename T>
internal::Owned<T> Owned(std::unique_ptr<T> value) {
  return {std::shared_ptr<T>(std::move(value))};
}
template <typename T>
internal::Retained<T> RetainedRef(T* value) {
  return {scoped_refptr<T>(value)};
}
template <typename Functor, typename... Args>
auto BindOnce(Functor&& functor, Args&&... args) {
  return internal::MakeFor<Functor, sizeof...(Args)>::BindOnce(
      std::decay_t<Functor>(std::forward<Functor>(functor)), std::forward<Args>(args)...);
}
template <typename Functor, typename... Args>
auto BindRepeating(Functor&& functor, Args&&... args) {
  return internal::MakeFor<Functor, sizeof...(Args)>::BindRepeating(
      std::decay_t<Functor>(std::forward<Functor>(functor)), std::forward<Args>(args)...);
}
inline constexpr internal::DoNothingCallback DoNothing() {
  return internal::DoNothingCallback();
}

}  // namespace base

#endif  // REB_TOOLS_NATIVE_DEBUGGER_PAUSE_CALLBACK_STUBS_H_
