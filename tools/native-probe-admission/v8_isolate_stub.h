// The part of V8's isolate that the project's Wasm dispatch code reads, for the
// tests outside V8. One for each thread, as in a renderer, and like a page's own
// isolate each lives until the process ends: the sink reads the count of skipped
// steps after the thread that wrote it is done.
#ifndef REB_TOOLS_NATIVE_PROBE_ADMISSION_V8_ISOLATE_STUB_H_
#define REB_TOOLS_NATIVE_PROBE_ADMISSION_V8_ISOLATE_STUB_H_

#include <deque>
#include <mutex>

#include "src/wasm/reb-wasm-dispatch-skip.h"

namespace v8::internal {
class Isolate final {
 public:
  static Isolate* TryGetCurrent() {
    thread_local Isolate* const isolate = New();
    return isolate;
  }
  RebWasmHooks& reb_wasm_hooks() { return hooks_; }

 private:
  static Isolate* New() {
    static std::mutex mutex;
    static auto* const isolates = new std::deque<Isolate>;
    const std::scoped_lock lock(mutex);
    return &isolates->emplace_back();
  }

  RebWasmHooks hooks_;
};
}  // namespace v8::internal

#endif  // REB_TOOLS_NATIVE_PROBE_ADMISSION_V8_ISOLATE_STUB_H_
