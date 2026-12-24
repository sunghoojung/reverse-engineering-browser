#!/usr/bin/env bash
# The pausing debugger overlay, compiled and run on the host. No machine that
# runs this gate can build Brave, so the real host, agent and session files are
# built against small working stand-ins of the pinned Chromium, Blink and Mojo
# types and driven over the debugger's real socket: a host compiler checks
# names, overloads and conversions, and the cases check what happens when a page
# stops, answers and goes. What only the browser can show, V8's own answers and
# a real navigation, is in docs/development/paired-release.md.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
readonly root
build="$(mktemp -d)"
readonly build
trap 'rm -rf "$build"' EXIT
fixture="$root/tools/native-debugger-pause"
readonly fixture
overlay="$root/browser/integration/brave/overlay"
readonly overlay
sources="$overlay/components/reverse_engineering_browser"
readonly sources
readonly component=brave/components/reverse_engineering_browser

mkdir -p "$build/include" "$build/objects" "$build/run"
ln -s "$overlay" "$build/include/brave"

# Each pinned header the overlay includes resolves to the stand-ins.
stand_in() {
  mkdir -p "$build/stubs/$(dirname "$2")"
  printf '#include "%s"\n' "$1" >"$build/stubs/$2"
}
headers=(
  build/build_config.h base/check.h base/check_op.h base/command_line.h base/component_export.h
  base/containers/span.h base/files/file_path.h base/files/scoped_file.h
  base/functional/bind.h base/functional/callback.h base/functional/callback_forward.h
  base/functional/callback_helpers.h base/json/json_reader.h base/json/json_writer.h
  base/memory/raw_ptr.h base/memory/raw_ref.h base/memory/ref_counted.h
  base/memory/scoped_refptr.h base/memory/weak_ptr.h base/no_destructor.h
  base/posix/eintr_wrapper.h base/strings/string_number_conversions.h base/strings/string_util.h
  base/synchronization/waitable_event.h base/task/bind_post_task.h
  base/task/sequenced_task_runner.h base/task/task_traits.h
  base/task/single_thread_task_runner.h base/task/single_thread_task_runner_thread_mode.h
  base/task/thread_pool.h base/threading/platform_thread.h base/time/time.h base/timer/timer.h
  base/unguessable_token.h base/values.h
  content/public/browser/browser_thread.h content/public/browser/frame_tree_node_id.h
  content/public/browser/global_routing_id.h
  content/public/browser/render_frame_host.h
  content/public/browser/render_process_host.h content/public/browser/web_contents.h
  content/public/browser/web_contents_observer.h
  content/public/renderer/render_frame.h content/public/renderer/render_frame_observer.h
  mojo/public/cpp/bindings/associated_receiver.h mojo/public/cpp/bindings/associated_remote.h
  mojo/public/cpp/bindings/callback_helpers.h
  mojo/public/cpp/bindings/receiver.h mojo/public/cpp/bindings/remote.h
  third_party/blink/public/common/associated_interfaces/associated_interface_provider.h
  third_party/blink/public/common/associated_interfaces/associated_interface_registry.h
  third_party/blink/public/platform/platform.h
  third_party/blink/public/platform/web_common.h
  third_party/blink/public/web/web_document.h third_party/blink/public/web/web_local_frame.h
  third_party/blink/public/web/web_local_frame_client.h
  third_party/blink/public/web/web_local_frame_observer.h
)
for header in "${headers[@]}"; do
  stand_in chromium_stubs.h "$header"
done
for header in commit_deferring_condition.h navigation_handle.h navigation_throttle.h \
  navigation_throttle_registry.h; do
  stand_in navigation_stubs.h "content/public/browser/$header"
done
# What the mojom generator would emit, and the sibling overlay headers that
# reach into Chromium. Every other overlay header is the real one.
stand_in mojom_stubs.h "$component/common/native_debugger_pause.mojom.h"
for header in common/native_probe_event.h browser/native_console_session.h \
  renderer/native_debugger_observation.h renderer/native_request_stack.h \
  renderer/native_script_cookie_sink.h; do
  stand_in overlay_stubs.h "$component/$header"
done

# The public header our Chromium patches add is the real one: every patch that
# touches it is applied to it in order, so the overlay is compiled against
# exactly the declarations the browser has rather than a copy that could drift.
readonly debugger_header=third_party/blink/public/web/web_native_debugger.h
mkdir -p "$build/stubs"
for patch in "$root"/browser/integration/brave/patches/chromium/*.patch; do
  if grep -q "^+++ b/$debugger_header" "$patch"; then
    (cd "$build/stubs" &&
      GIT_CEILING_DIRECTORIES="$build" git apply "--include=$debugger_header" "$patch")
  fi
done
if [[ ! -s "$build/stubs/$debugger_header" ]]; then
  echo "no Chromium patch adds $debugger_header" >&2
  exit 1
fi

# The repository's own strict set, less the one warning Chromium's build
# disables: unused parameters are ordinary in an interface implementation, and
# this harness checks what a Chromium build checks.
# `make sanitize` runs this once more with `thread`: what the socket's thread and
# the browser's do to one object shows only there.
readonly sanitizers="${REB_PROBE_TEST_SANITIZERS:-address,undefined}"
flags=(-std=c++20 -O1 -g -pthread "-fsanitize=$sanitizers" -fno-omit-frame-pointer
  -Wall -Wextra -Wpedantic -Wconversion -Wsign-conversion -Wshadow -Wno-unused-parameter -Werror
  "-I$fixture" "-I$build/stubs" "-I$build/include" "-I$root/include")
files=(
  "$fixture/main.cc" "$fixture/case_runner.cc" "$fixture/harness.cc" "$fixture/fake_page.cc"
  "$fixture/fake_browser.cc" "$fixture/leaving_cases.cc"
  "$fixture/task_stubs.cc"
  "$fixture/value_stubs.cc" "$fixture/lifetime_cases.cc" "$fixture/stop_cases.cc"
  "$fixture/value_cases.cc"
  "$sources/common/native_console_io.cc" "$sources/common/native_debugger_pause_reply.cc"
  "$sources/common/native_page_close_hook.cc"
  "$sources/renderer/native_debugger_inspector.cc" "$sources/renderer/native_debugger_values.cc"
  "$sources/renderer/native_debugger_pause_session.cc"
  "$sources/renderer/native_debugger_pause_agent.cc"
  "$sources/browser/native_debugger_leave.cc"
  "$sources/browser/native_debugger_pause_host.cc"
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
# Every one is waited for, so that a file which does not compile is not hidden
# behind the others losing the folder they write into.
failed=0
for compiler in "${compilers[@]}"; do
  wait "$compiler" || failed=1
done
((failed == 0))
"${CXX:-c++}" -pthread "-fsanitize=$sanitizers" "$build"/objects/*.o -o "$build/cases"
# A case ends as a process does, without taking its objects apart, so there is
# no leak to report.
TMPDIR="$build/run" ASAN_OPTIONS=detect_leaks=0 UBSAN_OPTIONS=halt_on_error=1 \
  TSAN_OPTIONS=halt_on_error=1 "$build/cases"
