// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// Working stand-ins of the pinned Chromium's shared memory and lock. The two
// processes are two threads here, so memory they share is memory.
#ifndef REB_TOOLS_NATIVE_CONSOLE_SESSION_SHARED_MEMORY_STUBS_H_
#define REB_TOOLS_NATIVE_CONSOLE_SESSION_SHARED_MEMORY_STUBS_H_

#include <atomic>
#include <cstddef>
#include <memory>
#include <mutex>
#include <type_traits>
#include <utility>
#include <vector>

// base/thread_annotations.h
#define GUARDED_BY(x)

namespace base {

// base/synchronization/lock.h
class Lock {
 public:
  void Acquire() { held_.lock(); }
  void Release() { held_.unlock(); }

 private:
  std::mutex held_;
};
class AutoLock {
 public:
  explicit AutoLock(Lock& lock) : lock_(lock) { lock_.Acquire(); }
  AutoLock(const AutoLock&) = delete;
  AutoLock& operator=(const AutoLock&) = delete;
  ~AutoLock() { lock_.Release(); }

 private:
  Lock& lock_;
};

// base/memory/shared_memory_mapping.h and unsafe_shared_memory_region.h. A
// moved-from or default one is invalid, and maps nothing.
class WritableSharedMemoryMapping {
 public:
  WritableSharedMemoryMapping() = default;
  explicit WritableSharedMemoryMapping(std::shared_ptr<std::vector<std::max_align_t>> memory)
      : memory_(std::move(memory)) {}
  WritableSharedMemoryMapping(WritableSharedMemoryMapping&&) = default;
  WritableSharedMemoryMapping& operator=(WritableSharedMemoryMapping&&) = default;
  template <typename T>
  const T* GetMemoryAs() const {
    return memory_ && sizeof(T) <= memory_->size() * sizeof(std::max_align_t)
               ? reinterpret_cast<const T*>(memory_->data())
               : nullptr;
  }
  template <typename T>
    requires(!std::is_const_v<T>)
  T* GetMemoryAs() {
    return const_cast<T*>(std::as_const(*this).template GetMemoryAs<const T>());
  }

 private:
  std::shared_ptr<std::vector<std::max_align_t>> memory_;
};
class UnsafeSharedMemoryRegion {
 public:
  // Set by a case: the system has none left.
  static inline std::atomic<bool> none_left{false};

  static UnsafeSharedMemoryRegion Create(std::size_t size) {
    UnsafeSharedMemoryRegion region;
    if (!none_left) {
      region.memory_ = std::make_shared<std::vector<std::max_align_t>>(
          size / sizeof(std::max_align_t) + 1, std::max_align_t{});
    }
    return region;
  }
  UnsafeSharedMemoryRegion() = default;
  UnsafeSharedMemoryRegion(UnsafeSharedMemoryRegion&&) = default;
  UnsafeSharedMemoryRegion& operator=(UnsafeSharedMemoryRegion&&) = default;
  UnsafeSharedMemoryRegion Duplicate() const {
    UnsafeSharedMemoryRegion region;
    region.memory_ = memory_;
    return region;
  }
  WritableSharedMemoryMapping Map() const { return WritableSharedMemoryMapping(memory_); }
  bool IsValid() const { return memory_ != nullptr; }

 private:
  std::shared_ptr<std::vector<std::max_align_t>> memory_;
};

}  // namespace base

#endif  // REB_TOOLS_NATIVE_CONSOLE_SESSION_SHARED_MEMORY_STUBS_H_
