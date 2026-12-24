#!/usr/bin/env bash
# Reads the recordings V8's own tests wrote back with the research backend's
# reader. The V8 tests prove what V8 writes with a decoder that sits beside the
# writer, and the reader's tests use streams this repository wrote. Only this
# check has the real writer on one side and the real reader on the other.
#
# The folder holds what the cctests leave when both variables are set:
#   REB_JS_STREAM_DIR=<folder>/javascript
#   REB_WASM_FLOW_DUMP_DIR=<folder>/wasm
# (browser/integration/brave/README.md). Nothing in it comes from a web page.
set -euo pipefail

simulated=0
if [[ "${1:-}" == --simulated ]]; then  # V8 ran its code in a simulator of another processor
  simulated=1
  shift
fi
if [[ $# -ne 1 || ! -d "$1" ]]; then
  echo "usage: $0 [--simulated] <folder with javascript/ and wasm/>" >&2
  exit 2
fi
folder="$(cd "$1" && pwd)"
repository="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

# A V8 test that stops leaving its recording would shrink this check without a
# failure, so the number of recordings has a floor. Raise it with new tests.
# JavaScript: 40 from the decoder tests, and 85 more from the outside input tests
# (46 of test-reb-host-inputs.cc that run a program, 37 replayed runs, and the
# two that nest JavaScript and Wasm in test-reb-js-recording.cc), and 20 from
# test-reb-dispatch.cc, one per way an interpreter picks its next handler and
# one program that is no interpreter, and 113 complete twins of the light
# recordings below.
minimum_javascript=258
# Light recordings (outside inputs and no step) from test-reb-light-recording.cc,
# beside those: one for each program it runs in TurboFan and two of single tests.
# Seven more are from test-reb-light-wasm.cc, and 76 from the pages in
# test-reb-replay-page*.cc and test-reb-full-stack.cc.
minimum_light=122
readonly minimum_wasm=60
# RebFullStackOfAnotherBuild records its seven pages, complete and light, on the
# processor itself: in a simulator there are two stacks, and it does not run.
if ((simulated)); then
  ((minimum_javascript -= 7, minimum_light -= 7))
fi
readonly minimum_javascript minimum_light
javascript="$(find "${folder}/javascript" -mindepth 2 -maxdepth 2 -name streams -type d | wc -l | tr -d ' ')"
wasm="$(find "${folder}/wasm" -maxdepth 1 -name '*.words' -type f | wc -l | tr -d ' ')"
light="$(find "${folder}/javascript" -mindepth 1 -maxdepth 1 -name '*-Light-*' -type d | wc -l | tr -d ' ')"
javascript=$((javascript - light))
echo "Recordings from V8: ${javascript} JavaScript, ${light} light, ${wasm} Wasm."
if ((javascript < minimum_javascript || light < minimum_light || wasm < minimum_wasm)); then
  echo "Too few recordings: at least ${minimum_javascript} JavaScript, ${minimum_light} light and ${minimum_wasm} Wasm are expected." >&2
  exit 1
fi

readonly tests=(
  recording_stream::tests::js_folder_cases::the_javascript_streams_v8_dumped_match_their_scripts_and_marks
  recording_stream::tests::dump::the_streams_v8_dumped_are_whole
  recording_stream::tests::dispatch::the_recordings_name_every_dispatcher_and_the_order_of_its_handlers
  recording_stream::tests::held::the_verifier_and_the_reader_count_the_same_marks_in_what_v8_wrote
  recording_stream::tests::held::v8_still_writes_the_fixed_sample_byte_for_byte
)
log="$(mktemp)"
trap 'rm -f "${log}"' EXIT
status=0
# The recorder's verifier reads the same streams as the reader.
make -C "${repository}" recording-verify
REB_RECORDING_VERIFY="${repository}/build/reb-recording-verify" \
REB_JS_STREAM_DIR="${folder}/javascript" REB_WASM_FLOW_DUMP_DIR="${folder}/wasm" \
  cargo test --locked --lib --no-fail-fast \
  --manifest-path "${repository}/apps/origin-trace-backend/Cargo.toml" \
  -- --exact --nocapture "${tests[@]}" 2>&1 | tee "${log}" || status=$?
if ((status != 0)); then
  echo "The reader does not read every recording V8 wrote." >&2
  exit "${status}"
fi
# A renamed test would match nothing and pass.
if ! grep -q "^test result: ok\. ${#tests[@]} passed" "${log}"; then
  echo "The reader's ${#tests[@]} tests did not all run." >&2
  exit 1
fi
