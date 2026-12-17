// Stands in for std::atomic. Kills the writer right after a chosen store.
#ifndef REB_TOOLS_NATIVE_RECORDER_KILLABLE_ATOMIC_H_
#define REB_TOOLS_NATIVE_RECORDER_KILLABLE_ATOMIC_H_

#include <atomic>
#include <cstdint>

namespace reb_test {

struct Killed {};
inline uint64_t g_stores = 0;
inline uint64_t g_kill_after = ~uint64_t{0};

template <class T>
class atomic {
 public:
  static constexpr bool is_always_lock_free = true;
  atomic() = default;
  atomic(T value) : value_(value) {}

  T load(std::memory_order = std::memory_order_seq_cst) const { return value_; }
  void store(T value, std::memory_order = std::memory_order_seq_cst) {
    value_ = value;
    if (++g_stores == g_kill_after)
      throw Killed{};
  }

 private:
  T value_{};
};

}  // namespace reb_test

#endif  // REB_TOOLS_NATIVE_RECORDER_KILLABLE_ATOMIC_H_
