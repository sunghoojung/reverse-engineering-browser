#!/usr/bin/env bash
# Run the real V8 recording stream writer, killed after each of its stores.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
readonly root
build="$(mktemp -d)"
readonly build
trap 'rm -rf "$build"' EXIT
fixture="$root/tools/native-recorder"
readonly fixture
patches=("$root"/browser/integration/brave/patches/v8/*-record-one-stream-per-isolate.patch)
mkdir -p "$build/v8"
(cd "$build/v8" && GIT_CEILING_DIRECTORIES="$build" git apply \
  --include='include/v8-native-recording.h' --include='src/execution/reb-recorder.*' \
  "${patches[0]}")
for file in include/v8-native-recording.h src/execution/reb-recorder.h src/execution/reb-recorder.cc; do
  sed 's/std::atomic</reb_test::atomic</g' "$build/v8/$file" >"$build/file"
  mv "$build/file" "$build/v8/$file"
done
for header in src/base/macros.h src/base/logging.h include/v8config.h; do
  mkdir -p "$build/v8/$(dirname "$header")"
  printf '#include "v8_stubs.h"\n' >"$build/v8/$header"
done
flags=(-std=c++20 -O2 -g -Wall -Wextra -Werror)
if [[ -n "${REB_PROBE_TEST_SANITIZERS:-}" ]]; then
  flags+=(-O1 "-fsanitize=${REB_PROBE_TEST_SANITIZERS}" -fno-omit-frame-pointer)
fi
"${CXX:-c++}" "${flags[@]}" -include "$fixture/killable_atomic.h" \
  -I"$fixture" -I"$build/v8" -I"$build/v8/include" \
  "$fixture/main.cc" "$build/v8/src/execution/reb-recorder.cc" \
  -o "$build/native-recorder"
"$build/native-recorder"
