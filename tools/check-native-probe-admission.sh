#!/usr/bin/env bash
# Compile real overlay sink/transport/queue against narrow Chromium boundaries.
# --js-dispatch-threads runs only the JavaScript dispatch thread stress. `make
# sanitize` runs every case with REB_PROBE_TEST_SANITIZERS set to the address and
# undefined behavior sanitizers, and that one case under ThreadSanitizer.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
readonly root
build="$(mktemp -d)"
readonly build
trap 'rm -rf "$build"' EXIT
fixture="$root/tools/native-probe-admission"
readonly fixture
mkdir -p "$build/include"
ln -s "$root/browser/integration/brave/overlay" "$build/include/brave"
headers=(
  base/component_export.h base/compiler_specific.h base/process/process_handle.h
  base/threading/platform_thread.h base/time/time.h
  base/memory/shared_memory_mapping.h base/memory/unsafe_shared_memory_region.h
  base/no_destructor.h base/threading/thread_local.h base/functional/bind.h
  base/task/sequenced_task_runner.h base/task/single_thread_task_runner.h
  base/location.h mojo/public/cpp/base/big_buffer.h
  base/files/file.h base/files/memory_mapped_file.h base/files/scoped_file.h base/files/file_path.h
  base/files/important_file_writer.h base/memory/scoped_refptr.h base/task/thread_pool.h
  base/command_line.h base/containers/span.h base/logging.h base/posix/unix_domain_socket.h
  build/build_config.h
  base/synchronization/lock.h base/thread_annotations.h
  mojo/public/cpp/bindings/associated_receiver.h
  mojo/public/cpp/bindings/pending_associated_receiver.h mojo/public/cpp/bindings/shared_remote.h
  third_party/blink/public/platform/platform.h third_party/blink/public/web/web_local_frame.h
  brave/components/reverse_engineering_browser/common/native_probe_transport.mojom.h
  brave/components/reverse_engineering_browser/common/native_artifact_body_tee.h
  mojo/public/cpp/system/data_pipe.h mojo/public/cpp/system/simple_watcher.h
  base/functional/callback.h
)
for header in "${headers[@]}"; do
  mkdir -p "$build/stubs/$(dirname "$header")"
  printf '#include "chromium_stubs.h"\n' >"$build/stubs/$header"
done
# JSON is a Chromium boundary; this suite tests explicit typed native policies.
cat >"$build/stubs/brave/components/reverse_engineering_browser/common/native_wasm_guest_adapter.h" <<'STUB'
#include <memory>
#include "brave/components/reverse_engineering_browser/common/native_wasm_guest.h"
namespace reb { inline std::shared_ptr<const NativeWasmGuestAdapter> ParseNativeWasmGuestAdapter(std::string_view) { return {}; } }
STUB
# The recording sink writes through V8's stream writer. The real writer comes
# out of its V8 patch, as in check-native-recorder.sh, and only the V8 macros it
# uses are stubs: the sink and the isolates of the tests share that one writer.
v8_patches=("$root"/browser/integration/brave/patches/v8/*-record-one-stream-per-isolate.patch)
mkdir -p "$build/v8"
(cd "$build/v8" && GIT_CEILING_DIRECTORIES="$build" git apply \
  --include='include/v8-native-recording.h' --include='src/execution/reb-recorder.*' \
  "${v8_patches[0]}")
# The memory a skipped Wasm step reads, the scope that names it and the number
# of the host call, the same way: one patch adds the files and the next changes
# them.
v8_patches=("$root"/browser/integration/brave/patches/v8/*-skip-refused-wasm-dispatch.patch
  "$root"/browser/integration/brave/patches/v8/*-shrink-wasm-capture-footprint.patch)
for patch in "${v8_patches[@]}"; do
  (cd "$build/v8" && GIT_CEILING_DIRECTORIES="$build" git apply \
    --include='include/v8-native-wasm-dispatch.h' --include='src/wasm/reb-wasm-dispatch-skip.*' \
    "$patch")
done
printf '#include "v8_isolate_stub.h"\n' >"$build/v8/src/execution/isolate.h"
printf '#include "v8_callbacks_stub.h"\n' >"$build/v8/include/v8-callbacks.h"
for header in src/base/macros.h src/base/logging.h src/common/globals.h include/v8config.h; do
  mkdir -p "$build/v8/$(dirname "$header")"
  printf '#include "v8_stubs.h"\n' >"$build/v8/$header"
done
flags=(-std=c++20 -O2 -g -pthread -Wall -Wextra -Wpedantic -Wconversion -Wsign-conversion -Wshadow -Werror)
if [[ -n "${REB_PROBE_TEST_SANITIZERS:-}" ]]; then
  flags+=(-O1 "-fsanitize=${REB_PROBE_TEST_SANITIZERS}" -fno-omit-frame-pointer)
  # GCC warns that ThreadSanitizer cannot follow a fence; the fences here order
  # atomics only, which it needs no fence to judge.
  if [[ "${REB_PROBE_TEST_SANITIZERS}" == thread ]] &&
     "${CXX:-c++}" -Werror -Wno-tsan -x c++ -fsyntax-only /dev/null 2>/dev/null; then
    flags+=(-Wno-tsan)
  fi
fi
v8_flags=(-std=c++20 -O2 -g -pthread -Wall -Wextra -Werror)
if [[ -n "${REB_PROBE_TEST_SANITIZERS:-}" ]]; then
  v8_flags+=(-O1 "-fsanitize=${REB_PROBE_TEST_SANITIZERS}" -fno-omit-frame-pointer)
fi
v8_includes=(-I"$fixture" -I"$root/tools/native-recorder" -I"$build" -I"$build/v8" -I"$build/v8/include")
"${CXX:-c++}" "${v8_flags[@]}" "${v8_includes[@]}" -c \
  "$build/v8/src/execution/reb-recorder.cc" -o "$build/reb-recorder.o"
"${CXX:-c++}" "${v8_flags[@]}" "${v8_includes[@]}" -c \
  "$fixture/recording_v8_shim.cc" -o "$build/recording_v8_shim.o"
"${CXX:-c++}" "${v8_flags[@]}" "${v8_includes[@]}" -c \
  "$build/v8/src/wasm/reb-wasm-dispatch-skip.cc" -o "$build/reb-wasm-dispatch-skip.o"
sources="$root/browser/integration/brave/overlay/components/reverse_engineering_browser"
readonly sources
# The complete recording chain runs the recorder service as a process: the
# Makefile builds it first, and a run by hand names it.
REB_RECORDER_BINARY="${REB_RECORDER_BINARY:-$root/build/reb-recorder}"
export REB_RECORDER_BINARY
if [[ ! -x "$REB_RECORDER_BINARY" ]]; then
  echo "The recorder is not built: run make recorder, or set REB_RECORDER_BINARY." >&2
  exit 2
fi
"${CXX:-c++}" "${flags[@]}" -I"$fixture" -I"$build/stubs" -I"$root/tools/native-test-support" \
  "${v8_includes[@]}" -I"$root/tests" -I"$root/browser/integration/brave/overlay" \
  -I"$build/include" -I"$root/include" \
  "$fixture/main.cc" "$sources/renderer/native_probe_sink.cc" \
  "$sources/renderer/native_recording_sink.cc" "$sources/browser/native_recording_relay.cc" \
  "$sources/browser/native_local_ipc_client.cc" "$root"/src/recording/*.cpp \
  "$root/src/transport/local_ipc.cpp" \
  "$build/reb-recorder.o" "$build/recording_v8_shim.o" "$build/reb-wasm-dispatch-skip.o" \
  "$sources/renderer/native_probe_transport.cc" "$sources/common/native_probe_queue.cc" \
  "$root/src/capture/event.cpp" \
  "$sources/renderer/native_script_cookie_sink.cc" \
  "$sources/renderer/native_request_stack.cc" \
  "$sources/renderer/native_debugger_observation.cc" \
  "$sources/renderer/native_service_worker_answer.cc" \
  "$root/src/analysis/owned_vm_guest_sampler.cpp" \
  "$root/src/analysis/owned_vm_fixture.cpp" \
  "$root/src/analysis/native_vm_recorder.cpp" \
  -o "$build/native-probe-admission"
"$build/native-probe-admission" "$@"
if (($# > 0)); then
  exit 0
fi
# The Blink header that names a worker belongs to no other compile here. NDEBUG
# and the buffer rule are how Chromium builds it.
mkdir -p "$build/blink/third_party/blink/renderer/core/execution_context"
printf '#include "js_dispatch_blink_stubs.h"\n' \
  >"$build/blink/third_party/blink/renderer/core/execution_context/execution_context.h"
blink_flags=("${flags[@]}" -DNDEBUG)
if "${CXX:-c++}" -Werror -Wunsafe-buffer-usage -x c++ -fsyntax-only /dev/null 2>/dev/null; then
  blink_flags+=(-Wunsafe-buffer-usage)
fi
"${CXX:-c++}" "${blink_flags[@]}" -I"$fixture" -I"$build/blink" -I"$build/include" \
  "$fixture/js_dispatch_blink_test.cc" -o "$build/js-dispatch-blink"
"$build/js-dispatch-blink"
