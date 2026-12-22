// The part of V8's isolate that the project's Wasm dispatch code reads, for the
// tests outside V8. One for each thread, as in a renderer.
#ifndef REB_TOOLS_NATIVE_PROBE_ADMISSION_V8_ISOLATE_STUB_H_
#define REB_TOOLS_NATIVE_PROBE_ADMISSION_V8_ISOLATE_STUB_H_

#include "src/wasm/reb-wasm-dispatch-skip.h"

namespace v8::internal {
class Isolate final {
 public:
  static Isolate* TryGetCurrent() {
    thread_local Isolate isolate;
    return &isolate;
  }
  RebWasmHooks& reb_wasm_hooks() { return hooks_; }

 private:
  RebWasmHooks hooks_;
};
}  // namespace v8::internal

#endif  // REB_TOOLS_NATIVE_PROBE_ADMISSION_V8_ISOLATE_STUB_H_
