// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// Small working stand-ins of the pinned Chromium's base types: reference
// counts, time, tokens, strings, files. Each signature is copied from the
// header at the revisions in `browser/config/*.rev`.
#ifndef REB_TOOLS_NATIVE_DEBUGGER_PAUSE_BASE_STUBS_H_
#define REB_TOOLS_NATIVE_DEBUGGER_PAUSE_BASE_STUBS_H_

#include <unistd.h>

#include <atomic>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <functional>
#include <map>
#include <memory>
#include <new>
#include <optional>
#include <span>
#include <string>
#include <string_view>
#include <thread>
#include <type_traits>
#include <utility>

#define COMPONENT_EXPORT(x)
#define BLINK_EXPORT
#define CONTENT_EXPORT
#define FROM_HERE ::base::Location()
#define HANDLE_EINTR(x) (x)
#define DCHECK(x) static_cast<void>(0)
#define DCHECK_CURRENTLY_ON(x) static_cast<void>(0)
#define BUILDFLAG(x) (x)
#ifdef __APPLE__
#define IS_APPLE 1
#define IS_LINUX 0
#else
#define IS_APPLE 0
#define IS_LINUX 1
#endif
#define IS_POSIX 1
#define IS_CHROMEOS 0
#define IS_ANDROID 0

namespace stand_in {

// What the real browser would die of. The test names the scenario it was in.
[[noreturn]] void Crash(const std::string& what);

// The clock both sides read. A test moves it on instead of waiting.
std::chrono::microseconds Now();

}  // namespace stand_in

// base/memory/scoped_refptr.h
template <typename T>
class scoped_refptr {
 public:
  scoped_refptr() = default;
  scoped_refptr(std::nullptr_t) {}           // NOLINT(runtime/explicit)
  scoped_refptr(T* value) : value_(value) {  // NOLINT(runtime/explicit)
    if (value_) {
      value_->AddRef();
    }
  }
  scoped_refptr(const scoped_refptr& other) : scoped_refptr(other.value_) {}
  scoped_refptr(scoped_refptr&& other) noexcept : value_(std::exchange(other.value_, nullptr)) {}
  template <typename U>
  scoped_refptr(const scoped_refptr<U>& other) : scoped_refptr(other.get()) {}  // NOLINT
  scoped_refptr& operator=(scoped_refptr other) noexcept {
    std::swap(value_, other.value_);
    return *this;
  }
  ~scoped_refptr() { reset(); }
  T* get() const { return value_; }
  T* operator->() const { return value_; }
  T& operator*() const { return *value_; }
  explicit operator bool() const { return value_ != nullptr; }
  void reset() {
    if (T* const value = std::exchange(value_, nullptr)) {
      value->Release();
    }
  }

 private:
  T* value_ = nullptr;
};

namespace base {

class Location {};

// base/containers/span.h
using std::span;
template <typename T>
span<const std::uint8_t> byte_span_from_ref(const T& value) {
  return {reinterpret_cast<const std::uint8_t*>(&value), sizeof(value)};
}

// base/time/time.h
class TimeDelta {
 public:
  constexpr TimeDelta() = default;
  explicit constexpr TimeDelta(std::int64_t micros) : micros_(micros) {}
  constexpr std::int64_t InMilliseconds() const { return micros_ / 1000; }
  constexpr std::int64_t InMicroseconds() const { return micros_; }
  friend constexpr bool operator>(TimeDelta left, TimeDelta right) {
    return left.micros_ > right.micros_;
  }

 private:
  std::int64_t micros_ = 0;
};
template <typename T>
constexpr TimeDelta Milliseconds(T n) {
  return TimeDelta(static_cast<std::int64_t>(n) * 1000);
}
class TimeTicks {
 public:
  constexpr TimeTicks() = default;
  static TimeTicks Now() { return TimeTicks(stand_in::Now().count()); }
  constexpr TimeDelta since_origin() const { return TimeDelta(micros_); }
  friend constexpr TimeDelta operator-(TimeTicks left, TimeTicks right) {
    return TimeDelta(left.micros_ - right.micros_);
  }
  friend constexpr TimeTicks operator+(TimeTicks left, TimeDelta right) {
    return TimeTicks(left.micros_ + right.InMicroseconds());
  }
  friend constexpr auto operator<=>(TimeTicks, TimeTicks) = default;

 private:
  explicit constexpr TimeTicks(std::int64_t micros) : micros_(micros) {}
  std::int64_t micros_ = 0;
};

class Time {
 public:
  static Time Now() { return Time(); }
  double InMillisecondsFSinceUnixEpoch() const {
    return static_cast<double>(stand_in::Now().count()) / 1000;
  }
};

// base/memory/raw_ptr.h, base/memory/raw_ref.h
template <typename T>
class raw_ptr {
 public:
  raw_ptr() = default;
  raw_ptr(T* value) : value_(value) {}  // NOLINT(runtime/explicit)
  raw_ptr& operator=(T* value) {
    value_ = value;
    return *this;
  }
  T* operator->() const { return value_; }
  T& operator*() const { return *value_; }
  operator T*() const { return value_; }  // NOLINT(runtime/explicit)
  explicit operator bool() const { return value_ != nullptr; }
  T* get() const { return value_; }
  T* ExtractAsDangling() { return std::exchange(value_, nullptr); }

 private:
  T* value_ = nullptr;
};
template <typename T>
class raw_ref {
 public:
  explicit raw_ref(T& value) : value_(&value) {}
  T* operator->() const { return value_; }
  T& operator*() const { return *value_; }

 private:
  T* value_;
};

// base/memory/ref_counted.h
template <typename T>
class RefCounted {
 public:
  void AddRef() const { ++count_; }
  void Release() const {
    if (--count_ == 0) {
      delete static_cast<const T*>(this);
    }
  }

 protected:
  RefCounted() = default;
  ~RefCounted() = default;

 private:
  mutable int count_ = 0;
};
template <typename T>
class RefCountedThreadSafe {
 public:
  void AddRef() const { ++count_; }
  void Release() const {
    if (--count_ == 0) {
      delete static_cast<const T*>(this);
    }
  }

 protected:
  RefCountedThreadSafe() = default;
  ~RefCountedThreadSafe() = default;

 private:
  mutable std::atomic<int> count_ = 0;
};
template <typename T, typename... Args>
scoped_refptr<T> MakeRefCounted(Args&&... args) {
  return scoped_refptr<T>(new T(std::forward<Args>(args)...));
}

// base/files/*.h
class FilePath {
 public:
  FilePath() = default;
  explicit FilePath(std::string_view path) : path_(path) {}
  const std::string& value() const { return path_; }
  bool empty() const { return path_.empty(); }
  bool IsAbsolute() const { return path_.starts_with('/'); }
  FilePath DirName() const { return FilePath(path_.substr(0, path_.rfind('/'))); }
  FilePath AppendASCII(std::string_view name) const {
    return FilePath(path_ + "/" + std::string(name));
  }
  bool operator==(const FilePath&) const = default;

 private:
  std::string path_;
};
inline FilePath MakeAbsoluteFilePath(const FilePath& path) {
  return path;
}
class ScopedFD {
 public:
  ScopedFD() = default;
  explicit ScopedFD(int fd) : fd_(fd) {}
  ScopedFD(ScopedFD&& other) noexcept : fd_(std::exchange(other.fd_, -1)) {}
  ScopedFD& operator=(ScopedFD&& other) noexcept {
    std::swap(fd_, other.fd_);
    return *this;
  }
  ScopedFD(const ScopedFD&) = delete;
  ScopedFD& operator=(const ScopedFD&) = delete;
  ~ScopedFD() {
    if (fd_ >= 0) {
      close(fd_);
    }
  }
  int get() const { return fd_; }
  bool is_valid() const { return fd_ >= 0; }

 private:
  int fd_ = -1;
};

// base/no_destructor.h
template <typename T>
class NoDestructor {
 public:
  template <typename... Args>
  explicit NoDestructor(Args&&... args) {
    new (storage_) T(std::forward<Args>(args)...);
  }
  T& operator*() { return *get(); }
  T* operator->() { return get(); }

 private:
  T* get() { return std::launder(reinterpret_cast<T*>(storage_)); }
  alignas(T) std::byte storage_[sizeof(T)];
};

// base/command_line.h
class CommandLine {
 public:
  static CommandLine* ForCurrentProcess();
  bool HasSwitch(std::string_view name) const { return switches_.contains(name); }
  std::string GetSwitchValueASCII(std::string_view name) const {
    const auto found = switches_.find(name);
    return found == switches_.end() ? std::string() : found->second;
  }
  FilePath GetSwitchValuePath(std::string_view name) const {
    return FilePath(GetSwitchValueASCII(name));
  }
  void AppendSwitchASCII(std::string_view name, std::string_view value) {
    switches_.insert_or_assign(std::string(name), std::string(value));
  }

 private:
  std::map<std::string, std::string, std::less<>> switches_;
};

// base/strings/*.h
inline std::string NumberToString(std::uint64_t value) {
  return std::to_string(value);
}
inline std::string NumberToString(unsigned value) {
  return std::to_string(value);
}
inline bool StringToUint64(std::string_view input, std::uint64_t* output) {
  std::uint64_t value = 0;
  for (const char digit : input) {
    if (digit < '0' || digit > '9') {
      return false;
    }
    value = value * 10 + static_cast<std::uint64_t>(digit - '0');
  }
  *output = value;
  return !input.empty();
}
inline bool StringToUint(std::string_view input, unsigned* output) {
  std::uint64_t value = 0;
  if (!StringToUint64(input, &value)) {
    return false;
  }
  *output = static_cast<unsigned>(value);
  return true;
}

inline std::string NumberToString(std::int64_t value) {
  return std::to_string(value);
}
inline bool IsStringUTF8(std::string_view text) {
  for (std::size_t at = 0; at < text.size();) {
    const auto lead = static_cast<unsigned char>(text[at]);
    const std::size_t length = lead < 0x80 ? 1 : lead < 0xE0 ? 2 : lead < 0xF0 ? 3 : 4;
    if ((lead >= 0x80 && lead < 0xC2) || lead > 0xF4 || at + length > text.size()) {
      return false;
    }
    for (std::size_t next = at + 1; next < at + length; ++next) {
      if ((static_cast<unsigned char>(text[next]) & 0xC0) != 0x80) {
        return false;
      }
    }
    at += length;
  }
  return true;
}
// Titles of the pages here are ASCII.
inline std::string UTF16ToUTF8(std::u16string_view text) {
  std::string plain;
  for (const char16_t unit : text) {
    plain += static_cast<char>(unit);
  }
  return plain;
}

// base/unguessable_token.h
class UnguessableToken {
 public:
  UnguessableToken() = default;
  static UnguessableToken Create() {
    static std::uint64_t next = 1;
    UnguessableToken token;
    token.high_ = next++;
    token.low_ = 0x5EB0000000000000ULL + token.high_;
    return token;
  }
  static const UnguessableToken& Null() {
    static const UnguessableToken null;
    return null;
  }
  std::uint64_t GetHighForSerialization() const { return high_; }
  std::uint64_t GetLowForSerialization() const { return low_; }
  auto operator<=>(const UnguessableToken&) const = default;

 private:
  std::uint64_t high_ = 0;
  std::uint64_t low_ = 0;
};

// base/threading/platform_thread.h
class PlatformThread {
 public:
  static void SetName(const std::string&) {}
  static void Sleep(TimeDelta wait) {
    std::this_thread::sleep_for(std::chrono::microseconds(wait.InMicroseconds()));
  }
};

}  // namespace base

namespace ui {
enum PageTransition : std::int32_t { PAGE_TRANSITION_LINK = 0 };
}  // namespace ui

#endif  // REB_TOOLS_NATIVE_DEBUGGER_PAUSE_BASE_STUBS_H_
