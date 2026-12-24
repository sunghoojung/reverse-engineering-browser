#!/usr/bin/env bash
# The browser's half of the Console, compiled and run on the host. No machine
# that runs this gate can build Brave, so the real session is built against the
# working stand-ins of tools/native-debugger-pause/ and driven over its real
# socket, by pages that answer, keep still and go away. What only the browser
# can show is in docs/development/paired-release.md.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
readonly root
build="$(mktemp -d)"
readonly build
trap 'rm -rf "$build"' EXIT
fixture="$root/tools/native-console-session"
readonly fixture
stand_ins="$root/tools/native-debugger-pause"
readonly stand_ins
overlay="$root/browser/integration/brave/overlay"
readonly overlay
sources="$overlay/components/reverse_engineering_browser"
readonly sources
readonly component=brave/components/reverse_engineering_browser

mkdir -p "$build/include" "$build/objects" "$build/run"
ln -s "$overlay" "$build/include/brave"
stand_in() {
  mkdir -p "$build/stubs/$(dirname "$2")"
  printf '#include "%s"\n' "$1" >"$build/stubs/$2"
}
headers=(
  build/build_config.h base/command_line.h base/containers/span.h base/files/file_path.h
  base/files/file_util.h base/files/scoped_file.h base/functional/bind.h
  base/functional/callback.h base/json/json_reader.h base/json/json_writer.h base/no_destructor.h
  base/strings/string_number_conversions.h base/strings/string_util.h
  base/strings/utf_string_conversions.h base/synchronization/waitable_event.h
  base/task/single_thread_task_runner.h base/task/thread_pool.h base/threading/platform_thread.h
  base/time/time.h base/timer/timer.h base/unguessable_token.h base/values.h
  content/public/browser/browser_context.h content/public/browser/browser_thread.h
  content/public/browser/render_frame_host.h content/public/browser/render_process_host.h
  content/public/browser/weak_document_ptr.h content/public/browser/web_contents.h
  content/public/browser/web_contents_observer.h
  mojo/public/cpp/bindings/associated_remote.h mojo/public/cpp/bindings/callback_helpers.h
  mojo/public/cpp/bindings/remote.h
  third_party/blink/public/common/associated_interfaces/associated_interface_provider.h
  third_party/blink/public/mojom/loader/resource_load_info.mojom.h url/gurl.h url/origin.h
)
for header in "${headers[@]}"; do
  stand_in chromium_stubs.h "$header"
done
for header in common/native_console.mojom.h browser/native_console_document_start.h \
  browser/native_probe_session.h; do
  stand_in console_stubs.h "$component/$header"
done
for header in base/memory/shared_memory_mapping.h base/memory/unsafe_shared_memory_region.h \
  base/synchronization/lock.h base/thread_annotations.h; do
  stand_in shared_memory_stubs.h "$header"
done

# `make sanitize` runs this once more with `thread`: what the socket's thread and
# the browser's do to one object shows only there.
readonly sanitizers="${REB_PROBE_TEST_SANITIZERS:-address,undefined}"
flags=(-std=c++20 -O1 -g -pthread "-fsanitize=$sanitizers" -fno-omit-frame-pointer
  -Wall -Wextra -Wpedantic -Wconversion -Wsign-conversion -Wshadow -Wno-unused-parameter -Werror
  "-I$fixture" "-I$stand_ins" "-I$build/stubs" "-I$build/include" "-I$root/include")
files=(
  "$fixture/main.cc" "$stand_ins/case_runner.cc" "$stand_ins/task_stubs.cc"
  "$stand_ins/value_stubs.cc" "$sources/common/native_console_io.cc"
  "$sources/browser/native_local_ipc_client.cc" "$sources/browser/native_console_exchange.cc"
  "$sources/browser/native_console_session.cc"
)
# GCC warns that ThreadSanitizer cannot follow a fence; the standard library's
# own order atomics only.
if [[ "$sanitizers" == thread ]] &&
  "${CXX:-c++}" -Werror -Wno-tsan -x c++ -fsyntax-only /dev/null 2>/dev/null; then
  flags+=(-Wno-tsan)
fi
compilers=()
for file in "${files[@]}"; do
  "${CXX:-c++}" "${flags[@]}" -c "$file" -o "$build/objects/$(basename "$file" .cc).o" &
  compilers+=("$!")
done
failed=0
for compiler in "${compilers[@]}"; do
  wait "$compiler" || failed=1
done
((failed == 0))
"${CXX:-c++}" -pthread "-fsanitize=$sanitizers" "$build"/objects/*.o -o "$build/cases"
TMPDIR="$build/run" ASAN_OPTIONS=detect_leaks=0 UBSAN_OPTIONS=halt_on_error=1 \
  TSAN_OPTIONS=halt_on_error=1 "$build/cases" "$@"
