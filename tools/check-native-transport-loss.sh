#!/usr/bin/env bash
# Kill a writer process that shares the real renderer queue and prove that no
# record behind a slot it claimed and never published is lost silently.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
readonly root
build="$(mktemp -d)"
readonly build
trap 'rm -rf "$build"' EXIT
sources="$root/browser/integration/brave/overlay/components/reverse_engineering_browser"
readonly sources
flags=(-std=c++20 -O2 -g -pthread -Wall -Wextra -Wpedantic -Wconversion -Wsign-conversion -Wshadow -Werror)
if [[ -n "${REB_PROBE_TEST_SANITIZERS:-}" ]]; then
  flags+=(-O1 "-fsanitize=${REB_PROBE_TEST_SANITIZERS}" -fno-omit-frame-pointer)
fi
"${CXX:-c++}" "${flags[@]}" -I"$sources/common" \
  "$root/tools/native-transport-loss/main.cc" "$sources/common/native_probe_queue.cc" \
  -o "$build/native-transport-loss"
"$build/native-transport-loss" "$@"
