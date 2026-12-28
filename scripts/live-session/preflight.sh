# shellcheck shell=bash disable=SC2034,SC2154
# Part of the live session launcher: scripts/run-live-session.sh sources it
# after options.sh, in the same shell, and it is not run on its own. Variables
# cross parts, so make lint checks them on the launcher with every part
# inlined (tools/live-session-launcher.mjs).
#
# Before any helper starts: the session folder and its private files, the
# Brave executable and helper binaries, the native probe files in the spelling
# Brave reads, a profile another Brave still holds, and the project V8 flags,
# refused when the Brave build does not define them.

mkdir -p "${session_directory}" "${artifact_store_path}" "${profile_path}" "${native_console_directory}"
chmod 700 "${session_directory}" "${artifact_store_path}" "${profile_path}" "${native_console_directory}"
# Brave asks where to save every download, in a sheet of macOS that holds the
# window until someone answers it. The profile this session makes for itself
# has a folder in the session and no question. No other profile is touched: how
# downloads are saved there is a setting of its owner. Chromium never finishes a
# download into a folder whose path holds "..", so the path is written without.
if [[ "${profile_kind}" == fresh && ! -e "${profile_path}/Default/Preferences" ]]; then
  downloads_directory="$(cd "${session_directory}" && pwd)/downloads"
  readonly downloads_directory
  mkdir -p "${downloads_directory}" "${profile_path}/Default"
  chmod 700 "${downloads_directory}" "${profile_path}/Default"
  downloads_json="${downloads_directory//\\/\\\\}"
  printf '{"download":{"default_directory":"%s","prompt_for_download":false},"download_bubble":{"partial_view_enabled":false}}\n' \
    "${downloads_json//\"/\\\"}" > "${profile_path}/Default/Preferences"
  chmod 600 "${profile_path}/Default/Preferences"
fi
readonly wasm_budget_reset_file="${session_directory}/wasm-sample-budget-reset"
printf '0\n' > "${wasm_budget_reset_file}"
chmod 600 "${wasm_budget_reset_file}"
# The backend advances this after each slot table it writes; Brave polls it.
readonly js_invocation_generation_file="${session_directory}/js-invocation-sites-generation"
if [[ -n "${brave_cache_root}" && "${profile_kind}" == fresh ]]; then
  readonly brave_cache_profile="${brave_cache_root}/${session_id}/brave-profile"
  mkdir -p "${brave_cache_profile}"
  chmod 700 "${brave_cache_root}" "${brave_cache_root}/${session_id}" "${brave_cache_profile}"
fi

readonly socket_path="/tmp/origin-trace-${UID}-${session_id}.sock"
readonly artifact_socket_path="/tmp/origin-trace-${UID}-${session_id}-artifacts.sock"
readonly recorder_socket_path="/tmp/origin-trace-${UID}-${session_id}-recorder.sock"
readonly recording_directory="${session_directory}/recording"
readonly recorder_log="${session_directory}/recorder.log"
readonly recording_verification_text="${session_directory}/recording-verification.txt"
readonly recording_verification_json="${session_directory}/recording-verification.json"
# What the browser says of its own dealings with the recorder, for the requests
# the recorder never saw. The browser writes it beside the recorder's socket,
# whose name it is given; the verifier reads it, so a recording whose browser
# could not reach the recorder is not reported complete on the recorder's word.
readonly recording_browser_status="${recorder_socket_path}.browser-status"
readonly broker_log="${session_directory}/broker.log"
readonly artifact_receiver_log="${session_directory}/artifact-receiver.log"
readonly ui_log="${session_directory}/research-ui.log"
readonly brave_log="${session_directory}/brave.log"
readonly ui_endpoint_path="${session_directory}/research-ui.endpoint"
touch "${brave_log}"
chmod 600 "${brave_log}"

brave_binary="${REB_BRAVE_BINARY:-}"
if [[ -z "${brave_binary}" ]]; then
  if [[ "${host_system}" == Darwin ]]; then
    readonly brave_output="${REB_BRAVE_OUTPUT_DIRECTORY:-${repository_root}/browser/worktree/src/out/Component_arm64}"
    readonly candidates=(
      "${brave_output}/Brave Browser Development.app/Contents/MacOS/Brave Browser Development"
      "${brave_output}/Brave Browser.app/Contents/MacOS/Brave Browser"
      "${brave_output}/Brave Browser Dev.app/Contents/MacOS/Brave Browser Dev"
      "${brave_output}/Brave Browser Beta.app/Contents/MacOS/Brave Browser Beta"
    )
  else
    # A Linux build is one executable in its output directory, with its
    # libraries and resources beside it.
    readonly brave_output="${REB_BRAVE_OUTPUT_DIRECTORY:-${REB_BRAVE_WORKTREE:-${repository_root}/browser/worktree}/src/out/Component}"
    readonly candidates=("${brave_output}/brave")
  fi
  for candidate in "${candidates[@]}"; do
    if [[ -x "${candidate}" ]]; then
      brave_binary="${candidate}"
      break
    fi
  done
fi

if [[ ! -x "${broker_binary}" ]]; then
  fail_live_session 1 "Event broker is missing. Run: make broker"
fi
if [[ ! -x "${artifact_receiver_binary}" ]]; then
  fail_live_session 1 "Artifact receiver is missing. Run: make artifact-receiver"
fi
if [[ "${recording_mode}" != off && ! -x "${recorder_binary}" ]]; then
  fail_live_session 1 "Recorder is missing. Run: make recorder"
fi
if [[ "${recording_mode}" != off && ! -x "${recording_verify_binary}" ]]; then
  fail_live_session 1 "Recording verifier is missing. Run: make recording-verify"
fi
if [[ ! -x "${decoder_binary}" ]]; then
  fail_live_session 1 "Decoder is missing. Run: make decoder"
fi
if [[ ! -x "${research_ui_server}" || ! -x "${vm_analyzer}" ]]; then
  fail_live_session 1 "Research UI server is missing: ${research_ui_server}"
fi
if [[ "${host_system}" == Darwin && "${embedded_session}" == 0 && ! -d "${origin_trace_app}" ]]; then
  fail_live_session 1 "Origin Trace is missing. Run: make app-build"
fi
if [[ -z "${brave_binary}" || ! -x "${brave_binary}" ]]; then
  fail_live_session 1 "A complete Brave app build is required. Build Brave, or set REB_BRAVE_BINARY to the custom Brave executable."
fi

# Brave reads each of these files in one exact spelling: sorted keys, no
# whitespace, no trailing newline. It refuses the whole capture over any other,
# or over a broken rule, and reports nothing. So the analyzer checks the file
# here and writes the spelling Brave accepts into the session folder.
prepare_native_probe_file() {
  local setting="$1" kind="$2" input="$3" output="$4" cause
  if ! cause="$("${vm_analyzer}" --prepare "${kind}" --input "${input}" --output "${output}" 2>&1)"; then
    fail_live_session 2 "${setting} ${input} ${cause//$'\n'/ }"
  fi
}
if [[ -n "${native_guest_adapter}" ]]; then
  prepare_native_probe_file REB_NATIVE_WASM_GUEST_ADAPTER guest-adapter \
    "${native_guest_adapter}" "${session_directory}/native-wasm-guest-adapter.json"
  native_guest_adapter="${session_directory}/native-wasm-guest-adapter.json"
fi
if [[ -n "${native_js_dispatch_sites}" ]]; then
  prepare_native_probe_file REB_NATIVE_JS_DISPATCH_SITES js-dispatch-sites \
    "${native_js_dispatch_sites}" "${session_directory}/native-js-dispatch-sites.json"
  native_js_dispatch_sites="${session_directory}/native-js-dispatch-sites.json"
fi
readonly native_guest_adapter native_js_dispatch_sites

# Chromium's loader finds its framework relative to the path it was started
# from, so the launcher checks and starts the real file, not a symlink to it.
if ! brave_binary="$(resolve_physical_path "${brave_binary}")"; then
  fail_live_session 1 "Could not resolve the Brave executable path. Set REB_BRAVE_BINARY to the executable inside a complete Brave build."
fi
readonly brave_binary

# A stopped launcher must not leave children behind. No helper has started yet,
# so every background job is a V8 scan or the release wait's sleep, and the job
# table already holds one whose PID had not been recorded when the signal
# arrived.
stop_preflight_jobs() {
  local running
  running="$(jobs -p)"
  if [[ -n "${running}" ]]; then
    # shellcheck disable=SC2086  # One PID per word.
    kill -TERM ${running} 2>/dev/null || true
  fi
  wait 2>/dev/null || true
}

# SIGTERM exits 143 and SIGINT 130 while preflight waits on a background job.
# Run in the foreground with no trap, a long child would be left running by
# SIGTERM, and SIGINT would wait for it and then be ignored. The launcher's own
# traps come later, in cleanup.sh, so each use ends with `trap - TERM INT`.
trap_preflight_signals() {
  trap 'stop_preflight_jobs; exit 143' TERM
  trap 'stop_preflight_jobs; exit 130' INT
}

# The app gives up on a start 60 seconds after it asked for one
# (LiveSessionCoordinator.swift) and cannot say what the start was waiting for.
# So in a session it started every wait below shares one deadline, early enough
# to say that or to open the session with its filter lists not confirmed. 0 is
# none: `make live` and `reb-api session start` have limits of their own.
# REB_START_DEADLINE_SECONDS can bring it forward, for the launcher's own tests;
# it cannot put it off.
start_deadline=0
if [[ "${embedded_session}" == 1 ]]; then
  start_deadline=45
fi
if [[ "${REB_START_DEADLINE_SECONDS:-}" =~ ^[1-9][0-9]?$ ]] &&
   ((start_deadline == 0 || REB_START_DEADLINE_SECONDS < start_deadline)); then
  start_deadline="${REB_START_DEADLINE_SECONDS}"
fi
start_is_late() {
  ((start_deadline > 0 && SECONDS >= start_deadline))
}
# What the seconds of the start went to. Each step says so once it is over, and
# one that took none is left out.
start_times=""
start_step_began=0
start_took() {
  if ((SECONDS > start_step_began)); then
    start_times+="${start_times:+, }$((SECONDS - start_step_began)) s $1"
    start_step_began="${SECONDS}"
  fi
}
# Read as $(start_lateness "waiting for ...") into the message of a step that is
# not ready: nothing while there is time, else what used it up, that step last.
start_lateness() {
  if start_is_late; then
    start_took "$1"
    printf 'The start ran out of time after %s seconds: %s. ' "${SECONDS}" "${start_times}"
  fi
}
# Waits for background job $1 and answers with its status. A job that is not
# done by the deadline of the start ends the launch, which says that it was $2.
wait_for_start_job() {
  while ((start_deadline > 0)) && kill -0 "$1" 2>/dev/null; do
    if start_is_late; then
      stop_preflight_jobs
      fail_live_session 1 "The live session did not start. $(start_lateness "$2")Try again, or close what keeps this Mac or its disk busy."
    fi
    sleep 0.05
  done
  wait "$1"
}

# Only one browser can hold a profile: a second launch hands its window to the
# first and exits, so this session would record nothing. Chromium's
# SingletonLock names the holder as host-PID. A holder whose command line still
# names this profile is a running browser; a lock left by a crash is not.
profile_holder() {
  local target pid command
  target="$(readlink "${profile_path}/SingletonLock" 2>/dev/null)" || return 1
  pid="${target##*-}"
  [[ "${pid}" =~ ^[0123456789]+$ ]] || return 1
  command="$(/bin/ps -ww -o command= -p "${pid}" 2>/dev/null)" || return 1
  # Up to the space or the end after it: profile-1 is not profile-10.
  [[ "${command} " == *"--user-data-dir=${profile_path} "* ]] || return 1
  printf '%s\n' "${pid}"
}
# An ending session gives its Brave the 5-second cleanup grace before forcing
# it, so a session started as another ends can find that Brave still closing.
# Waiting out the grace, with slack for a loaded machine, starts the session
# instead of refusing it; a Brave that holds the profile after that is in use.
readonly profile_release_wait_seconds=10
# The first look runs under the traps too, so a signal during it exits 143 or
# 130 as one during the wait does.
trap_preflight_signals
# The wait here and the one for another launcher's claim (shields-lists.sh)
# share these seconds.
start_took "preparing the session"
profile_waited_seconds=0
if [[ "${profile_kind}" != fresh ]] && profile_holder_pid="$(profile_holder)"; then
  echo "Waiting for the Brave that holds ${profile_path} (PID ${profile_holder_pid}) to close."
  profile_release_deadline=$((SECONDS + profile_release_wait_seconds))
  while profile_holder_pid="$(profile_holder)"; do
    if ((SECONDS >= profile_release_deadline)) || start_is_late; then
      fail_live_session 1 "The browser profile ${profile_path} is in use by a running Brave (PID ${profile_holder_pid}), so this session could not open it. End the session that uses it or quit that Brave, or start with a fresh profile (Fresh profile in New Live Session…, or REB_FRESH_PROFILE=1)."
    fi
    sleep 0.2 &
    wait "$!"
  done
  profile_waited_seconds=$((SECONDS - profile_release_deadline + profile_release_wait_seconds))
fi
readonly profile_waited_seconds
start_took "waiting for the browser profile"
trap - TERM INT

# The project V8 flags are assembled before any helper starts, so a build that
# cannot honor them is refused with nothing to stop and no window opened. Each
# flag keeps the setting that requested it and the setting that turns it off.
native_js_flags=()
native_js_flag_settings=()
native_js_flag_opt_outs=()
add_native_js_flag() {
  native_js_flags+=("$1")
  native_js_flag_settings+=("$2")
  native_js_flag_opt_outs+=("$3")
}
if [[ "${native_quiet_mode}" == 1 ]]; then
  add_native_js_flag --reb-ignore-debugger-statements \
    REB_NATIVE_QUIET_MODE=1 REB_NATIVE_QUIET_MODE=0
fi
if [[ "${native_wasm_dispatch}" == 1 ]]; then
  add_native_js_flag --reb-wasm-br-table-dispatch \
    REB_NATIVE_WASM_DISPATCH=1 REB_NATIVE_WASM_DISPATCH=0
fi
if [[ "${native_wasm_call_indirect}" == 1 ]]; then
  add_native_js_flag --reb-wasm-call-indirect-dispatch \
    REB_NATIVE_WASM_CALL_INDIRECT=1 REB_NATIVE_WASM_CALL_INDIRECT=0
fi
# Per-function-entry frame hooks cost a runtime call on every Wasm call, so
# they are compiled in only when a guest adapter actually needs them.
if [[ -n "${native_guest_adapter}" ]]; then
  add_native_js_flag --reb-wasm-guest-capture \
    REB_NATIVE_WASM_GUEST_ADAPTER "unset REB_NATIVE_WASM_GUEST_ADAPTER"
fi
# JavaScript dispatch capture keeps every bytecode compile on the main thread
# and sends the scripts its sites name through a cache-free compile path, so it
# is added only with a site file.
if [[ -n "${native_js_dispatch_sites:-}" ]]; then
  add_native_js_flag --reb-js-dispatch-capture \
    REB_NATIVE_JS_DISPATCH_SITES "unset REB_NATIVE_JS_DISPATCH_SITES"
fi
# A complete recording needs V8's own stream writer in every isolate. The flag
# is off in a normal session, where V8 allocates and writes nothing for it, and
# a build without it is refused here instead of recording nothing.
if [[ "${complete_recording:-0}" == 1 ]]; then
  add_native_js_flag --reb-recording \
    REB_COMPLETE_RECORDING=1 REB_COMPLETE_RECORDING=0
fi
# A light recording has a flag of its own. A V8 that knows only the one above
# has no light stream, and is refused here.
if [[ "${light_recording:-0}" == 1 ]]; then
  add_native_js_flag --reb-recording-inputs \
    REB_LIGHT_RECORDING=1 REB_LIGHT_RECORDING=0
fi

# A Linux build is a plain executable; a macOS one sits in an app bundle. The
# shape of the path decides, not the host alone, so a bundle keeps the bundle
# rules wherever the launcher is checked.
is_plain_brave_executable() {
  [[ "${host_system}" != Darwin && "$1" != *.app/Contents/MacOS/* ]]
}
# Print the framework Brave will load.
# chrome/app/chrome_exe_main_mac.cc dlopens a path compiled into the executable,
# ../Frameworks/<product> Framework.framework/Versions/<version>/<product> Framework,
# relative to the executable. Versions/Current can point at another version, so
# that literal is read from the small executable itself.
locate_brave_framework() {
  local executable="$1"
  local bundle="${executable%/Contents/MacOS/*}"
  local loader_path
  local framework
  # Linux has no framework: the executable holds the browser code itself.
  if is_plain_brave_executable "${executable}"; then
    executable="$(resolve_physical_path "${executable}")" || return 1
    # An ELF image, not a wrapper script, which would hold no compiled name.
    [[ -f "${executable}" && "$(head -c 4 "${executable}" | od -An -tx1 | tr -d ' \n')" == 7f454c46 ]] || return 1
    printf '%s\n' "${executable}"
    return 0
  fi
  if [[ "${bundle}" != *.app || "${executable}" != "${bundle}/Contents/MacOS/${executable##*/}" ]]; then
    return 1
  fi
  # A universal executable repeats the literal once per architecture slice.
  if ! loader_path="$(LC_ALL=C grep -a -o -e \
       '\.\./Frameworks/[^[:cntrl:]/]* Framework\.framework/Versions/[^[:cntrl:]/]*/[^[:cntrl:]/]* Framework' \
       "${executable}" | LC_ALL=C sort -u)" || [[ "${loader_path}" == *$'\n'* ]]; then
    return 1
  fi
  framework="${bundle}/Contents/${loader_path#../}"
  if [[ ! -f "${framework}" ]]; then
    return 1
  fi
  printf '%s\n' "${framework}"
}

# Print the version of Brave at $1, which begins with Chromium's major version
# (157.1.99.57 is Brave 1.99.57 on Chromium 157). It is the framework's folder.
brave_version() {
  local version
  if is_plain_brave_executable "$1"; then
    # "Brave Browser 157.1.99.57", answered before any profile is opened.
    version="$("$1" --version 2>/dev/null | LC_ALL=C grep -o -E '[0-9]+(\.[0-9]+){1,3}' | head -n 1)" || return 1
    [[ "${version}" =~ ^[0-9]+(\.[0-9]+){1,3}$ ]] || return 1
    printf '%s\n' "${version}"
    return 0
  fi
  version="$(locate_brave_framework "$1")" || return 1
  version="${version%/*}"
  version="${version##*/}"
  [[ "${version}" =~ ^[0-9]+(\.[0-9]+){1,3}$ ]] || return 1
  printf '%s\n' "${version}"
}

# Print the one file that holds the V8 flag table Brave will load.
# In a component build that framework re-exports @rpath/libchrome_dll.dylib
# (chrome/BUILD.gn) or links @rpath/libv8.dylib, both resolved from the output
# directory beside the app, and V8 is libv8.dylib there. Load commands sit at
# the start of the Mach-O, so the first MiB decides which kind of build this is.
locate_brave_v8_image() {
  local executable="$1"
  local bundle="${executable%/Contents/MacOS/*}"
  local framework
  framework="$(locate_brave_framework "${executable}")" || return 1
  # A Linux component build links V8 as libv8.so beside the executable; a
  # static build has it in the executable.
  if is_plain_brave_executable "${executable}"; then
    if [[ -f "${framework%/*}/libv8.so" ]]; then
      printf '%s\n' "${framework%/*}/libv8.so"
    else
      printf '%s\n' "${framework}"
    fi
    return 0
  fi
  # Keep -c: with -q, grep exits at the first match, head dies of SIGPIPE,
  # and pipefail would report a component build as a release build.
  if head -c 1048576 "${framework}" |
     LC_ALL=C grep -a -c -F -e '@rpath/libchrome_dll.dylib' -e '@rpath/libv8.dylib' >/dev/null; then
    if [[ ! -f "${bundle%/*}/libv8.dylib" ]]; then
      return 1
    fi
    printf '%s\n' "${bundle%/*}/libv8.dylib"
  else
    printf '%s\n' "${framework}"
  fi
}

# Print the one file that holds Brave's own browser code, where the project's
# command-line switches are compiled in as strings. Same loader walk as above:
# in a release build that is the framework itself. In a component build the
# framework re-exports @rpath/libchrome_dll.dylib, which holds the browser
# process code. A switch Brave does not define is ignored by Chromium without a
# word, so the launcher must find the name here before it relies on the switch.
locate_brave_browser_image() {
  local executable="$1"
  local bundle="${executable%/Contents/MacOS/*}"
  local framework
  framework="$(locate_brave_framework "${executable}")" || return 1
  # On Linux //brave/browser and the project's browser source set are linked
  # into the executable in component and static builds alike.
  if is_plain_brave_executable "${executable}"; then
    printf '%s\n' "${framework}"
    return 0
  fi
  if head -c 1048576 "${framework}" | LC_ALL=C grep -a -c -F -e '@rpath/libchrome_dll.dylib' >/dev/null; then
    if [[ ! -f "${bundle%/*}/libchrome_dll.dylib" ]]; then
      return 1
    fi
    printf '%s\n' "${bundle%/*}/libchrome_dll.dylib"
  else
    printf '%s\n' "${framework}"
  fi
}

# Look for one name in the V8 image as the flag scans below do: in the
# background, under the traps that stop and reap the reader. Returns grep's
# status: 0 for a name that is present, 1 for one that is absent, anything else
# for a file that could not be read.
scan_brave_v8_image() {
  local image="$1"
  local name="$2"
  local scan_pid
  local status=0
  trap_preflight_signals
  LC_ALL=C grep -a -q -F -e "${name}" "${image}" &
  scan_pid=$!
  wait_for_start_job "${scan_pid}" "checking Brave" || status=$?
  trap - TERM INT
  return "${status}"
}

# V8 stops parsing --js-flags at the first name it does not define and ignores
# every later entry, so a stale Brave would run a healthy-looking session with
# no evidence from the requested modes. V8 keeps each defined flag name, with
# underscores, as a string in its flag table. A miss reads the whole 600+ MB
# release framework, so the per-flag scans of that one file run concurrently.
require_brave_v8_flags() {
  local image
  local flag
  local status
  local index=0
  local missing=""
  local missing_count=0
  local missing_noun="flags"
  local first_missing="the first of them"
  local opt_outs=""
  local uninspected=0
  local scan_pids=()
  if ! image="$(locate_brave_v8_image "${brave_binary}")"; then
    for flag in "${native_js_flag_opt_outs[@]}"; do
      opt_outs+="${opt_outs:+, }${flag}"
    done
    fail_live_session 1 "Cannot locate the V8 library of Brave at ${brave_binary}, so its native V8 flags cannot be checked. Set REB_BRAVE_BINARY to <App>.app/Contents/MacOS/<executable> inside a complete Brave build, not a wrapper script or an app copied away from its build output, or turn that capture off with ${opt_outs}."
  fi
  trap_preflight_signals
  for flag in "${native_js_flags[@]}"; do
    flag="${flag#--}"
    LC_ALL=C grep -a -q -F -e "${flag//-/_}" "${image}" &
    scan_pids+=($!)
  done
  # Reap every scan before deciding, keeping each status: 1 is an absent
  # name, anything else means the file could not be read.
  for flag in "${native_js_flags[@]}"; do
    status=0
    wait_for_start_job "${scan_pids[index]}" "checking Brave" || status=$?
    if (( status == 1 )); then
      missing+="${missing:+, }${flag} (from ${native_js_flag_settings[index]})"
      opt_outs+="${opt_outs:+, }${native_js_flag_opt_outs[index]}"
      missing_count=$((missing_count + 1))
    elif (( status != 0 )); then
      uninspected=1
    fi
    index=$((index + 1))
  done
  trap - TERM INT
  if (( uninspected )); then
    fail_live_session 1 "Could not inspect ${image}, the V8 library of Brave at ${brave_binary}, for the requested native V8 flags. Check that the file is readable."
  fi
  if (( missing_count > 0 )); then
    if (( missing_count == 1 )); then
      missing_noun="flag"
      first_missing="it"
    fi
    fail_live_session 1 "Brave at ${brave_binary} does not define the requested V8 ${missing_noun} ${missing} in ${image}. V8 would stop at ${first_missing} and ignore every later --js-flags entry, so that evidence would be silently missing. Use the Brave Browser Development build released with this Origin Trace, or rebuild Brave from this checkout, or turn that capture off with ${opt_outs}."
  fi
}
# A Brave built before the read and if ladder shapes refuses a whole site file
# that names one. The analyzer writes them beside the shapes such a Brave can
# observe, so they are left out for it, and the count is printed and told to
# the session summary, instead of losing every site. The text looked for is in
# the browser code that knows them.
js_dispatch_left_out=0
js_dispatch_newer_sites=0
if [[ -n "${native_js_dispatch_sites:-}" ]]; then
  js_dispatch_newer_sites="$(LC_ALL=C grep -a -o -E '"shape":"(indexed-read|compare-chain)"' \
    "${native_js_dispatch_sites}" | wc -l | tr -d ' ' || true)"
fi
if (( js_dispatch_newer_sites > 0 )) &&
   js_dispatch_image="$(locate_brave_browser_image "${brave_binary}")"; then
  js_dispatch_scan_status=0
  scan_brave_v8_image "${js_dispatch_image}" \
    'switch, indexed-call, indexed-read, compare-chain' || js_dispatch_scan_status=$?
  if (( js_dispatch_scan_status != 1 )); then
    :
  elif js_dispatch_cause="$("${vm_analyzer}" --prepare js-dispatch-call-sites \
       --input "${native_js_dispatch_sites}" --output "${native_js_dispatch_sites}" 2>&1)"; then
    js_dispatch_left_out="${js_dispatch_newer_sites}"
    echo "This Brave cannot observe handler reads or if ladders, so ${js_dispatch_left_out} of the JavaScript dispatch sites are left out. Use the Brave Browser Development build released with this Origin Trace to arm them."
  else
    fail_live_session 1 "Brave at ${brave_binary} cannot observe any site in REB_NATIVE_JS_DISPATCH_SITES: it was built before handler reads and if ladders could be armed, and the file ${js_dispatch_cause//$'\n'/ }. Use the Brave Browser Development build released with this Origin Trace, or unset REB_NATIVE_JS_DISPATCH_SITES."
  fi
fi
# `reb-api session start` and start_live_session answer with this number, so it
# is printed for every session, 0 included: a session that says nothing is
# answered with null, never with 0. It is printed before the ready line.
echo "REB_LIVE_SESSION_JS_DISPATCH_LEFT_OUT: ${js_dispatch_left_out}"
# A Brave built before Chromium patch 0073 arms the main thread only: workers
# run the same sites and leave no record and no gap. A session without a worker
# loses nothing, so the launch goes on, and says it here, in its switch line and
# in the session summary. "unknown" is a browser whose code could not be read.
js_dispatch_workers=off
if [[ -n "${native_js_dispatch_sites:-}" ]]; then
  js_dispatch_workers=unknown
  if js_dispatch_image="$(locate_brave_browser_image "${brave_binary}")"; then
    js_dispatch_scan_status=0
    scan_brave_v8_image "${js_dispatch_image}" \
      'document, dedicated-worker, shared-worker, service-worker, worklet, audio-worklet' ||
      js_dispatch_scan_status=$?
    case "${js_dispatch_scan_status}" in
      0) js_dispatch_workers=on ;;
      1) js_dispatch_workers=browser_unsupported ;;
    esac
  fi
  case "${js_dispatch_workers}" in
    browser_unsupported)
      echo "This Brave records JavaScript dispatch in documents only: workers and worklets that run an armed site leave no record and no gap. Use the Brave Browser Development build released with this Origin Trace to record them." ;;
    unknown)
      echo "Could not tell whether this Brave records JavaScript dispatch in workers and worklets. If it does not, a worker that runs an armed site leaves no record and no gap." ;;
  esac
fi
# Invocation identity arms function entries at bytecode generation and takes
# the dispatch flag's compile-path settings by implication. Sites the packaged
# app saved are asked for only if this Brave defines the flag: one built before
# invocation capture starts without them and says so, instead of refusing the
# whole session below. Explicit sites keep the strict check.
#
# A live session follows revisions only in a Brave whose invocation flag help
# says its armed sites are revisable; an older one keeps the startup sites. The
# app's empty slot table, a version 2 file such a Brave refuses, then arms
# nothing, and the saved set applies from the next capture instead.
js_invocation_session_state=""
js_invocation_live=0
if [[ -n "${native_js_invocation_sites:-}" ]]; then
  js_invocation_session_state=armed
  if [[ "${native_js_invocation_if_supported:-0}" == 1 || "${native_js_invocation_live:-0}" == 1 ]] &&
     invocation_image="$(locate_brave_v8_image "${brave_binary}")"; then
    trap_preflight_signals
    LC_ALL=C grep -a -q -F -e reb_js_invocation_capture "${invocation_image}" &
    invocation_scan_pid=$!
    revision_scan_pid=""
    if [[ "${native_js_invocation_live:-0}" == 1 ]]; then
      LC_ALL=C grep -a -q -F -e 'armed sites revisable while running' "${invocation_image}" &
      revision_scan_pid=$!
    fi
    invocation_scan_status=0
    wait_for_start_job "${invocation_scan_pid}" "checking Brave" || invocation_scan_status=$?
    revision_scan_status=1
    if [[ -n "${revision_scan_pid}" ]]; then
      revision_scan_status=0
      wait_for_start_job "${revision_scan_pid}" "checking Brave" || revision_scan_status=$?
    fi
    trap - TERM INT
    # 1 is an absent name; an unreadable image is left to the check below.
    if (( invocation_scan_status == 1 )) && [[ "${native_js_invocation_if_supported:-0}" == 1 ]]; then
      js_invocation_session_state=browser_unsupported
    elif (( revision_scan_status == 0 )); then
      js_invocation_live=1
    fi
  fi
  if [[ "${js_invocation_live}" == 0 &&
        "$(cat "${native_js_invocation_sites}")" == '{"sites":[],"version":2}' ]]; then
    js_invocation_session_state=""
  fi
fi
readonly js_invocation_session_state js_invocation_live
# Brave rereads the site file each time the backend advances this generation.
if [[ "${js_invocation_live}" == 1 ]]; then
  printf '0\n' > "${js_invocation_generation_file}"
  chmod 600 "${js_invocation_generation_file}"
fi
# Request initiator stacks (protocol/native-network-v3.md). The packaged
# app's default drops the flag from a Brave that predates it instead of
# refusing the session; an explicit request keeps the strict check.
request_stacks_state=off
if [[ "${native_request_stacks:-0}" == 1 ]]; then
  request_stacks_state=on
  if [[ "${native_request_stacks_if_supported:-0}" == 1 ]] &&
     stack_image="$(locate_brave_v8_image "${brave_binary}")"; then
    stack_scan_status=0
    scan_brave_v8_image "${stack_image}" reb_request_stacks || stack_scan_status=$?
    if (( stack_scan_status == 1 )); then
      request_stacks_state=browser_unsupported
    fi
  fi
fi
readonly request_stacks_state
# Promise registration stacks (protocol/native-network-v3.md, Promise
# registrations). They ride on request stacks, and with the packaged app's
# request stacks a Brave that predates the flag drops them the same way.
promise_stacks_state=off
if [[ "${request_stacks_state}" == on && "${native_promise_stacks:-0}" == 1 ]]; then
  promise_stacks_state=on
  if [[ "${native_request_stacks_if_supported:-0}" == 1 ]] &&
     stack_image="$(locate_brave_v8_image "${brave_binary}")"; then
    stack_scan_status=0
    scan_brave_v8_image "${stack_image}" reb_promise_stacks || stack_scan_status=$?
    if (( stack_scan_status == 1 )); then
      promise_stacks_state=browser_unsupported
    fi
  fi
fi
readonly promise_stacks_state
if [[ "${request_stacks_state}" == on ]]; then
  add_native_js_flag --reb-request-stacks \
    REB_NATIVE_REQUEST_STACKS=1 REB_NATIVE_REQUEST_STACKS=0
  if [[ "${promise_stacks_state}" == on ]]; then
    add_native_js_flag --reb-promise-stacks \
      REB_NATIVE_PROMISE_STACKS=1 REB_NATIVE_PROMISE_STACKS=0
  fi
fi
if [[ "${js_invocation_session_state}" == armed ]]; then
  add_native_js_flag --reb-js-invocation-capture \
    REB_NATIVE_JS_INVOCATION_SITES "unset REB_NATIVE_JS_INVOCATION_SITES"
fi
# A V8 code cache is accepted for any text of the same length unless V8 hashes
# the text, so a recording asks for the hash: a script that ran from a
# cache then ran the text its record digests, never a different one that only
# had the same length.
if [[ "${complete_recording:-0}" == 1 ]]; then
  add_native_js_flag --code-cache-source-hash-sha256 \
    REB_COMPLETE_RECORDING=1 REB_COMPLETE_RECORDING=0
fi
if [[ "${light_recording:-0}" == 1 ]]; then
  add_native_js_flag --code-cache-source-hash-sha256 \
    REB_LIGHT_RECORDING=1 REB_LIGHT_RECORDING=0
fi
if [[ ${#native_js_flags[@]} -gt 0 ]]; then
  require_brave_v8_flags
fi
# Request bodies and canvas images are asked of the browser process by
# switches. Chromium ignores a switch it does not define, so a Brave that
# predates one would run a healthy-looking session with none of that evidence.
# The session is not refused (the packaged app asks for both by default); what
# the browser's code says is stored in the capture configuration, and the
# completeness verdict names a switch the browser lacks, or one that could not
# be checked, instead of reading it as recorded. States: off (not asked for),
# on (the switch name is in the browser's code), browser_unsupported (it is
# not), unknown (the browser's code could not be inspected).
request_content_state=off
canvas_images_state=off
if [[ "${capture_request_content}" == 1 || "${capture_canvas_images}" == 1 ]]; then
  switch_image=""
  switch_image="$(locate_brave_browser_image "${brave_binary}")" || switch_image=""
  if [[ "${capture_request_content}" == 1 ]]; then
    request_content_state=unknown
    if [[ -n "${switch_image}" ]]; then
      switch_scan_status=0
      scan_brave_v8_image "${switch_image}" reb-capture-request-content || switch_scan_status=$?
      case "${switch_scan_status}" in
        0) request_content_state=on ;;
        1) request_content_state=browser_unsupported ;;
      esac
    fi
  fi
  if [[ "${capture_canvas_images}" == 1 ]]; then
    canvas_images_state=unknown
    if [[ -n "${switch_image}" ]]; then
      switch_scan_status=0
      scan_brave_v8_image "${switch_image}" reb-capture-canvas-images || switch_scan_status=$?
      case "${switch_scan_status}" in
        0) canvas_images_state=on ;;
        1) canvas_images_state=browser_unsupported ;;
      esac
    fi
  fi
fi
readonly request_content_state canvas_images_state
# Complete recording (SAFETY.md). Browsers knew --reb-complete-recording before
# they had a recorder, so the name looked for is the recorder's own switch. A
# Brave without it would record the lesser session this one claims not to be, so
# the start is refused when the name is absent or the image cannot be read:
# never a guess.
complete_recording_state=off
light_recording_state=off
if [[ "${recording_mode}" != off ]]; then
  recording_opt_out=REB_COMPLETE_RECORDING=0
  recording_verb="record completely"
  if [[ "${recording_mode}" == light ]]; then
    recording_opt_out=REB_LIGHT_RECORDING=0
    recording_verb="record its inputs"
  fi
  if ! complete_image="$(locate_brave_browser_image "${brave_binary}")"; then
    fail_live_session 1 "Cannot locate the browser code of Brave at ${brave_binary}, so its support for ${recording_mode} recording cannot be checked, and a session is never started that claims ${recording_mode} recording without it. Set REB_BRAVE_BINARY to <App>.app/Contents/MacOS/<executable> inside a complete Brave build, or start without ${recording_mode} recording (${recording_opt_out})."
  fi
  complete_scan_status=0
  scan_brave_v8_image "${complete_image}" reb-recorder-socket || complete_scan_status=$?
  if (( complete_scan_status == 1 )); then
    fail_live_session 1 "Brave at ${brave_binary} does not define --reb-recorder-socket, so it has no recorder and cannot ${recording_verb}. A newer Brave Browser Development build is needed: use the one released with this Origin Trace, or rebuild Brave from this checkout. Or start without ${recording_mode} recording (${recording_opt_out}). No session was started."
  elif (( complete_scan_status != 0 )); then
    fail_live_session 1 "Could not inspect ${complete_image}, the browser code of Brave at ${brave_binary}, for --reb-recorder-socket. Check that the file is readable."
  fi
  if [[ "${recording_mode}" == light ]]; then
    light_recording_state=on
  else
    complete_recording_state=on
  fi
fi
readonly complete_recording_state light_recording_state
start_took "checking Brave"
