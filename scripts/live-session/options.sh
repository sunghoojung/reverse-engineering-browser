# shellcheck shell=bash disable=SC2034
# Part of the live session launcher: scripts/run-live-session.sh sources it
# first, in the same shell, and it is not run on its own. Variables
# cross parts, so make lint checks them on the launcher with every part
# inlined (tools/live-session-launcher.mjs).
#
# Every setting the launcher reads from the environment, with its default,
# the category mask grammar, the validation that refuses a bad value before
# anything is created, and the browser profile the session uses.

readonly broker_binary="${REB_BROKER_BINARY:-${repository_root}/build/reb-event-broker}"
readonly artifact_receiver_binary="${REB_ARTIFACT_RECEIVER_BINARY:-${repository_root}/build/reb-artifact-receiver}"
readonly recorder_binary="${REB_RECORDER_BINARY:-${repository_root}/build/reb-recorder}"
readonly recording_verify_binary="${REB_RECORDING_VERIFY_BINARY:-${repository_root}/build/reb-recording-verify}"
readonly decoder_binary="${REB_DECODER_BINARY:-${repository_root}/build/reb-decoder}"
readonly research_ui_server="${REB_ORIGIN_TRACE_BACKEND:-${repository_root}/apps/origin-trace-backend/target/debug/origin-trace-backend}"
readonly vm_analyzer="${REB_VM_ANALYZER:-${repository_root}/apps/origin-trace-backend/target/debug/origin-trace-vm}"
readonly origin_trace_app="${REB_ORIGIN_TRACE_APP:-${repository_root}/build/Origin Trace.app}"
# Origin Trace.app, its Keychain and its app folder exist on macOS only. On any
# other host the session's own backend serves the same workspace to a browser
# (docs/development/windows-linux-build.md).
host_system="$(uname -s)"
readonly host_system
session_id="$(od -An -N8 -tu8 /dev/urandom | tr -d '[:space:]')"
if [[ -z "${session_id}" || "${session_id}" == 0 ]]; then
  session_id=1
fi
readonly session_id
# A path the environment names, whole: a settings file has no shell to expand
# ~, and the window this session opens has another working directory. Chromium
# takes a download folder that is not absolute for none at all, and saves into
# the user's own Downloads folder.
named_path() {
  local path="$1"
  case "${path}" in
    \~ | \~/*) path="${HOME:?HOME is required}${path#\~}" ;;
  esac
  [[ "${path}" == /* ]] || path="${PWD}/${path}"
  printf '%s' "${path}"
}
live_session_root="$(named_path "${REB_LIVE_SESSION_ROOT:-${repository_root}/build/sessions/live}")"
while [[ "${live_session_root}" == ?*/ ]]; do live_session_root="${live_session_root%/}"; done
readonly live_session_root
# What outlives a session belongs to its session root: names, comments and
# notes, the saved API collection, the saved invocation sites and the research
# profile. The sessions of one root share them, and a session of another root
# never reads or writes them. The app's own root keeps them in the app's folder
# and this checkout's default root in build/sessions; any other root holds them
# itself. A setting that names a store wins
# (protocol/http-api.md#which-stores-a-session-uses).
is_session_root() {
  [[ "${live_session_root}" == "$1" || "${live_session_root}" -ef "$1" ]]
}
if [[ "${host_system}" == Darwin ]]; then
  readonly app_support="${HOME:?HOME is required}/Library/Application Support/Origin Trace"
else
  readonly app_support="${XDG_DATA_HOME:-${HOME:?HOME is required}/.local/share}/origin-trace"
fi
if is_session_root "${app_support}/sessions/live"; then
  readonly root_store_folder="${app_support}"
elif is_session_root "${repository_root}/build/sessions/live"; then
  readonly root_store_folder="${repository_root}/build/sessions"
else
  readonly root_store_folder="${live_session_root}"
fi
readonly session_directory="${live_session_root}/${session_id}"
readonly store_path="${session_directory}/events.jsonl"
readonly trace_store_path="${session_directory}/origin-trace.jsonl"
readonly signal_store_path="${session_directory}/request-signals.jsonl"
readonly artifact_store_path="${session_directory}/artifacts"
readonly token_path="${session_directory}/broker.token"
# Sessions share one persistent research profile, so logins, cookies and site
# data survive into the next capture while each session's evidence stays in its
# own folder above. It is never the researcher's own Brave profile. Each
# Keychain mode keeps a profile of its own, because cookies encrypted under one
# cannot be read under the other. REB_FRESH_PROFILE=1 gives one session a new,
# empty profile in its session folder instead; REB_BRAVE_PROFILE names an exact
# profile and wins over both.
readonly fresh_profile="${REB_FRESH_PROFILE:-0}"
readonly research_profile_root="${REB_RESEARCH_PROFILE_ROOT:-${root_store_folder}/research-profiles}"
# A folder with the filter lists of Shields for this one session, prepared from
# an official Brave (docs/development/brave-filter-lists.md). Unset, the session
# has none. There is no default folder: whether lists are on must follow from how
# the session was started, not from what a Mac happens to hold.
brave_components="${REB_BRAVE_COMPONENTS:-}"
readonly brave_components="${brave_components%/}"
# Origin Trace is opened with this environment and starts later sessions with
# its own, so the setting ends here, with the session it was given for.
unset REB_BRAVE_COMPONENTS
readonly native_console_directory="${session_directory}/native-console"
readonly brave_cache_root="${REB_BRAVE_CACHE_ROOT:-}"
readonly category_mask_setting="${REB_CAPTURE_CATEGORY_MASK:-4095}"
# A session runs until it is ended: Brave closes, the app or an agent ends it.
# REB_CAPTURE_DURATION_SECONDS sets an explicit limit instead. The broker and
# Brave both need a finite deadline, so an open-ended session is given a
# century, which keeps every nanosecond deadline on both sides far inside the
# signed 64-bit range of Chromium's TimeTicks.
readonly open_ended_duration_seconds=3155760000
readonly duration_setting="${REB_CAPTURE_DURATION_SECONDS:-}"
if [[ "${host_system}" == Darwin ]]; then
  readonly open_command="${REB_OPEN_COMMAND:-open}"
else
  readonly open_command="${REB_OPEN_COMMAND:-xdg-open}"
fi
# Off the Mac the workspace opens in the default browser. REB_OPEN_UI=0 only
# prints its address, for a host without a desktop or a caller that opens it.
readonly open_ui="${REB_OPEN_UI:-1}"
# An unset or empty capture switch takes the packaged app's default
# (LiveSessionCoordinator.captureDefaults), resolved once the category mask is
# read below.
readonly native_quiet_mode="${REB_NATIVE_QUIET_MODE:-1}"
native_wasm_dispatch="${REB_NATIVE_WASM_DISPATCH:-}"
native_wasm_call_indirect="${REB_NATIVE_WASM_CALL_INDIRECT:-}"
native_request_stacks="${REB_NATIVE_REQUEST_STACKS:-}"
native_request_stacks_if_supported="${REB_NATIVE_REQUEST_STACKS_IF_SUPPORTED:-0}"
readonly native_promise_stacks="${REB_NATIVE_PROMISE_STACKS:-0}"
readonly native_wasm_samples_per_function="${REB_NATIVE_WASM_SAMPLES_PER_FUNCTION:-}"
readonly native_wasm_samples_per_indirect_site="${REB_NATIVE_WASM_SAMPLES_PER_INDIRECT_SITE:-}"
readonly native_wasm_function_allow="${REB_NATIVE_WASM_FUNCTION_ALLOW:-}"
readonly native_wasm_function_deny="${REB_NATIVE_WASM_FUNCTION_DENY:-}"
readonly native_wasm_module_allowlist="${REB_NATIVE_WASM_MODULE_ALLOWLIST:-}"
# Every Wasm record: no per-window pacing in the renderer and no browser
# ceiling, so each execution the filters admit is a full record.
# Empty takes the default below, which is off unless a complete recording was
# asked for samples as well.
native_wasm_every_record="${REB_NATIVE_WASM_EVERY_RECORD:-}"
# preflight.sh checks these two and points them at copies Brave can read.
native_guest_adapter="${REB_NATIVE_WASM_GUEST_ADAPTER:-}"
native_js_dispatch_sites="${REB_NATIVE_JS_DISPATCH_SITES:-}"
readonly native_js_invocation_sites="${REB_NATIVE_JS_INVOCATION_SITES:-}"
native_js_invocation_digests="${REB_NATIVE_JS_INVOCATION_DIGESTS:-}"
# The packaged app sets this for the saved sites it arms in every capture: a
# Brave without invocation capture then starts without them instead of failing.
readonly native_js_invocation_if_supported="${REB_NATIVE_JS_INVOCATION_IF_SUPPORTED:-0}"
# The packaged app and agent sessions set this so the capture follows the saved
# set: the backend rewrites the site file as a slot table and Brave applies each
# revision to its running renderers (protocol/native-js-invocation-v1.md#revisions).
readonly native_js_invocation_live="${REB_NATIVE_JS_INVOCATION_LIVE:-0}"
readonly console_document_start="${REB_CONSOLE_DOCUMENT_START:-1}"
# The pausing debugger experiment (protocol/native-debugger-pause-v1.md), off
# unless a session names it. On, Brave opens one private command socket and
# the backend is told its path; a page can then be paused, which it can
# detect. Quiet mode still decides whether the page's own debugger; pauses.
readonly native_debugger="${REB_NATIVE_DEBUGGER:-0}"
# Complete recording (SAFETY.md, Observation and experiments): the visibly
# enabled mode that keeps request content, request stacks and every step, Wasm
# branches included, and lets the page wait for room. It slows the page, a
# script can notice that, and a busy page can fill the disk. Off unless a
# session names it, only for a target the researcher owns or is authorized to
# test, and never for passive observation. Brave gets --reb-complete-recording
# only after preflight finds that this Brave has a recorder. A recorder service
# (protocol/native-recording-stream-v1.md) then stores every page thread's stream.
# What bounds it is free disk: the recorder stops cleanly, and says so, before
# storing more would leave less free than the artifact receiver's reserve
# (artifact_disk_reserve_mib above), so one reserve covers both.
readonly complete_recording="${REB_COMPLETE_RECORDING:-0}"
# Light recording (protocol/native-recording-stream-v1.md, "The light stream"):
# the same recorder and the same waiting, but V8 stores only what comes in from
# outside the page's code and none of its steps, so it keeps its optimizing
# compilers. A replay adds the steps later. Off unless a session names it, never
# together with a complete recording, and for the same targets only.
readonly light_recording="${REB_LIGHT_RECORDING:-0}"
capture_canvas_images="${REB_CAPTURE_CANVAS_IMAGES:-}"
# Raw request paths, queries and bounded request bodies (native-network-v2.md).
# Body length, type and digest are recorded whenever Network capture is on.
capture_request_content="${REB_CAPTURE_REQUEST_CONTENT:-}"
# Browser-internal pages (chrome:, devtools: and WebUI renderers) are excluded
# and counted unless this is 1 (native-network-v3.md).
readonly capture_browser_internal="${REB_CAPTURE_BROWSER_INTERNAL:-0}"
readonly capture_extension_traffic="${REB_CAPTURE_EXTENSION_TRAFFIC:-0}"
# Content sessions keep every body whole (native-network-v3.md). What bounds
# the store is free disk: the receiver refuses what would leave less than this
# free, 4 GiB unless set (services/artifact-receiver/README.md#disk-reserve).
readonly artifact_disk_reserve_mib="${REB_ARTIFACT_DISK_RESERVE_MIB:-}"
# Chromium's mock Keychain by default, as the app uses, so the browser neither
# prompts for nor writes the macOS Keychain.
readonly use_system_keychain="${REB_USE_SYSTEM_KEYCHAIN:-0}"
readonly localhost_only="${REB_LOCALHOST_ONLY:-0}"
readonly embedded_session="${REB_EMBEDDED_SESSION:-0}"
readonly session_handshake="${REB_SESSION_HANDSHAKE:-}"
readonly session_owner_pid="${REB_SESSION_OWNER_PID:-}"
api_collection_store="$(named_path "${REB_API_COLLECTION_STORE:-${root_store_folder}/api-collection-v1.json}")"
local_analyst_store="$(named_path "${REB_LOCAL_ANALYST_STORE:-${root_store_folder}/local-analyst-workspace-v1.json}")"
# The saved invocation sites the backend lists and edits. Saving one arms
# nothing in this session; the app passes the set to its next capture.
js_invocation_site_store="$(named_path "${REB_JS_INVOCATION_SITE_STORE:-${root_store_folder}/js-invocation-sites-v1.json}")"
readonly api_collection_store local_analyst_store js_invocation_site_store
readonly active_endpoint_file="${REB_ACTIVE_ENDPOINT_FILE:-${HOME:?HOME is required}/.config/origin-trace/reb-api.endpoint}"

# One category mask grammar, shared with LiveSessionCoordinator.categoryMask in
# the packaged app: 1 to 10 decimal digits, or 0x and 1 to 8 hex digits, naming
# only known categories (1 to 4095). It is parsed here once, never by Bash
# arithmetic on the raw text, and the broker and Brave, which read decimal
# only, receive the normalized value. The classes list ASCII digits: in a
# UTF-8 locale Bash's [0-9] and [a-f] ranges follow collation and match
# fullwidth digits, and $((10#...)) then aborts under set -e.
if [[ "${category_mask_setting}" =~ ^[0123456789]{1,10}$ ]]; then
  category_mask=$((10#${category_mask_setting}))
elif [[ "${category_mask_setting}" =~ ^0[xX][0123456789abcdefABCDEF]{1,8}$ ]]; then
  category_mask=$((16#${category_mask_setting:2}))
else
  category_mask=0
fi
if (( category_mask < 1 || category_mask > 4095 )); then
  fail_live_session 2 "REB_CAPTURE_CATEGORY_MASK must be a category mask from 1 to 4095, written as up to 10 decimal digits or 0x and up to 8 hex digits."
fi
readonly category_mask

# A default turns on only when the mask holds every category it needs, so a
# narrower mask leaves it off instead of failing the launch. An explicit 1
# still needs its categories and is refused below without them.
mask_default() {
  if (( (category_mask & $1) == $1 )); then echo 1; else echo 0; fi
}
# A complete recording turns on what it implies whatever the mask holds, so
# the checks below refuse a mask or an explicit 0 that would record less
# instead of the launcher starting a lesser recording.
implied_default() {
  if [[ "${complete_recording}" == 1 ]]; then echo 1; else mask_default "$1"; fi
}
# Wasm dispatch samples slow the code they watch many times over, so a light
# recording, which exists to leave the page near its own speed, has none.
wasm_default() {
  if [[ "${light_recording}" == 1 ]]; then echo 0; else mask_default 1536; fi
}
# Wasm dispatch needs VM (512) and Artifact (1024). A complete recording holds
# every branch, so it arms a probe only when one is asked for: by its own
# switch, by every record, or by a guest adapter, which needs br_table's.
if [[ "${complete_recording}" == 1 ]]; then
  complete_probe="$([[ "${native_wasm_every_record}" == 1 ]] && echo 1 || echo 0)"
  native_wasm_dispatch="${native_wasm_dispatch:-$([[ -n "${native_guest_adapter}" ]] && echo 1 || echo "${complete_probe}")}"
  native_wasm_call_indirect="${native_wasm_call_indirect:-${complete_probe}}"
  native_wasm_every_record="${native_wasm_every_record:-$([[ "${native_wasm_dispatch}${native_wasm_call_indirect}" == *1* ]] && echo 1 || echo 0)}"
else
  native_wasm_dispatch="${native_wasm_dispatch:-$(wasm_default)}"
  native_wasm_call_indirect="${native_wasm_call_indirect:-$(wasm_default)}"
  native_wasm_every_record="${native_wasm_every_record:-0}"
fi
# Request stacks need Network (256) and Artifact (1024). The default is dropped,
# with a launch log line, by a Brave that predates the flag; an explicit 1
# keeps the strict check, and so does a complete recording, which never starts
# without them.
if [[ -z "${native_request_stacks}" ]]; then
  native_request_stacks="$(implied_default 1280)"
  native_request_stacks_if_supported=1
fi
if [[ "${complete_recording}" == 1 ]]; then
  native_request_stacks_if_supported=0
fi
# Canvas images need Canvas (1) and Artifact (1024); request content needs
# Network (256) and Artifact (1024).
capture_canvas_images="${capture_canvas_images:-$(mask_default 1025)}"
capture_request_content="${capture_request_content:-$(implied_default 1280)}"
# Settled-value digests of armed calls are content capture: on, as in the app,
# for explicit invocation sites in a session that keeps request content.
if [[ -z "${native_js_invocation_digests}" ]]; then
  if [[ -n "${native_js_invocation_sites}" && "${capture_request_content}" == 1 ]]; then
    native_js_invocation_digests=1
  else
    native_js_invocation_digests=0
  fi
fi
readonly native_wasm_dispatch native_wasm_call_indirect native_wasm_every_record \
  native_request_stacks native_request_stacks_if_supported capture_canvas_images \
  capture_request_content native_js_invocation_digests

if [[ -z "${duration_setting}" ]]; then
  duration_seconds="${open_ended_duration_seconds}"
  duration_limited=0
elif [[ "${duration_setting}" =~ ^[123456789][0123456789]{0,9}$ ]] &&
     (( 10#${duration_setting} <= open_ended_duration_seconds )); then
  duration_seconds="$((10#${duration_setting}))"
  duration_limited=1
else
  fail_live_session 2 "REB_CAPTURE_DURATION_SECONDS must be a whole number of seconds from 1 to ${open_ended_duration_seconds}, or unset so the session runs until it is ended."
fi
readonly duration_seconds duration_limited

if [[ "${native_quiet_mode}" != 0 && "${native_quiet_mode}" != 1 ]]; then
  fail_live_session 2 "REB_NATIVE_QUIET_MODE must be 0 or 1."
fi
if [[ "${native_wasm_dispatch}" != 0 && "${native_wasm_dispatch}" != 1 ]]; then
  fail_live_session 2 "REB_NATIVE_WASM_DISPATCH must be 0 or 1."
fi
if [[ "${native_wasm_dispatch}" == 1 ]] &&
   (( (category_mask & 512) == 0 || (category_mask & 1024) == 0 )); then
  fail_live_session 2 "REB_NATIVE_WASM_DISPATCH requires VM and Artifact capture categories."
fi
if [[ "${console_document_start}" != 0 && "${console_document_start}" != 1 ]]; then
  fail_live_session 2 "REB_CONSOLE_DOCUMENT_START must be 0 or 1."
fi
if [[ "${native_debugger}" != 0 && "${native_debugger}" != 1 ]]; then
  fail_live_session 2 "REB_NATIVE_DEBUGGER must be 0 or 1."
fi
if [[ "${native_wasm_call_indirect}" != 0 && "${native_wasm_call_indirect}" != 1 ]]; then
  fail_live_session 2 "REB_NATIVE_WASM_CALL_INDIRECT must be 0 or 1."
fi
if [[ "${native_wasm_call_indirect}" == 1 ]] &&
   (( (category_mask & 512) == 0 || (category_mask & 1024) == 0 )); then
  fail_live_session 2 "REB_NATIVE_WASM_CALL_INDIRECT requires VM and Artifact capture categories."
fi
if [[ "${native_request_stacks}" != 0 && "${native_request_stacks}" != 1 ]]; then
  fail_live_session 2 "REB_NATIVE_REQUEST_STACKS must be 0 or 1."
fi
if [[ "${native_request_stacks}" == 1 ]] &&
   (( (category_mask & 256) == 0 || (category_mask & 1024) == 0 )); then
  fail_live_session 2 "REB_NATIVE_REQUEST_STACKS requires Network and Artifact capture categories."
fi
if [[ "${native_promise_stacks}" != 0 && "${native_promise_stacks}" != 1 ]]; then
  fail_live_session 2 "REB_NATIVE_PROMISE_STACKS must be 0 or 1."
fi
if [[ "${native_promise_stacks}" == 1 && "${native_request_stacks}" != 1 ]]; then
  fail_live_session 2 "REB_NATIVE_PROMISE_STACKS requires REB_NATIVE_REQUEST_STACKS=1."
fi
validate_wasm_count() {
  local name="$1" text="$2"
  if [[ -z "${text}" ]]; then
    return 0
  fi
  # One window holds 1024 full samples per stream, so a per-function or
  # per-site allowance past that cannot change what is kept.
  if [[ ! "${text}" =~ ^[0-9]+$ ]] || (( ${#text} > 4 || 10#${text} < 1 || 10#${text} > 1024 )); then
    fail_live_session 2 "${name} must be from 1 to 1024."
  fi
}
validate_wasm_function_list() {
  local name="$1" text="$2"
  if [[ -z "${text}" ]]; then
    return 0
  fi
  if [[ ! "${text}" =~ ^[0-9]+(,[0-9]+)*$ ]]; then
    fail_live_session 2 "${name} must be a comma-separated list of function indexes."
  fi
  local IFS=','
  local -a items=()
  read -r -a items <<< "${text}"
  if (( ${#items[@]} > 32 )); then
    fail_live_session 2 "${name} accepts at most 32 function indexes."
  fi
  local seen="|" item value
  for item in "${items[@]}"; do
    if (( ${#item} > 8 )); then
      fail_live_session 2 "${name} indexes must be below 16777216."
    fi
    value=$((10#${item}))
    if (( value >= 16777216 )); then
      fail_live_session 2 "${name} indexes must be below 16777216."
    fi
    if [[ "${seen}" == *"|${value}|"* ]]; then
      fail_live_session 2 "${name} indexes must be unique."
    fi
    seen+="${value}|"
  done
}
validate_wasm_count "REB_NATIVE_WASM_SAMPLES_PER_FUNCTION" "${native_wasm_samples_per_function}"
validate_wasm_count "REB_NATIVE_WASM_SAMPLES_PER_INDIRECT_SITE" "${native_wasm_samples_per_indirect_site}"
validate_wasm_function_list "REB_NATIVE_WASM_FUNCTION_ALLOW" "${native_wasm_function_allow}"
validate_wasm_function_list "REB_NATIVE_WASM_FUNCTION_DENY" "${native_wasm_function_deny}"
if [[ -n "${native_wasm_module_allowlist}" ]]; then
  if [[ "${native_wasm_module_allowlist}" != /* || ! -f "${native_wasm_module_allowlist}" ||
        ! -r "${native_wasm_module_allowlist}" ]]; then
    fail_live_session 2 "REB_NATIVE_WASM_MODULE_ALLOWLIST must name a readable absolute regular file."
  fi
  module_allowlist_bytes="$(wc -c < "${native_wasm_module_allowlist}")"
  if (( module_allowlist_bytes < 1 || module_allowlist_bytes > 1024 )); then
    fail_live_session 2 "REB_NATIVE_WASM_MODULE_ALLOWLIST must contain between 1 and 1024 bytes."
  fi
fi
if [[ "${native_wasm_every_record}" != 0 && "${native_wasm_every_record}" != 1 ]]; then
  fail_live_session 2 "REB_NATIVE_WASM_EVERY_RECORD must be 0 or 1."
fi
if [[ "${native_wasm_every_record}" == 1 ]] &&
   [[ -n "${native_wasm_samples_per_function}${native_wasm_samples_per_indirect_site}" ]]; then
  fail_live_session 2 "REB_NATIVE_WASM_EVERY_RECORD keeps every record, so it takes no REB_NATIVE_WASM_SAMPLES_PER_FUNCTION or REB_NATIVE_WASM_SAMPLES_PER_INDIRECT_SITE."
fi
# A complete recording arms no probe unasked and refuses these below by name.
if [[ -n "${native_wasm_samples_per_function}${native_wasm_samples_per_indirect_site}${native_wasm_function_allow}${native_wasm_function_deny}${native_wasm_module_allowlist}" || "${native_wasm_every_record}" == 1 ]] &&
   [[ "${native_wasm_dispatch}" != 1 && "${native_wasm_call_indirect}" != 1 && "${complete_recording}" != 1 ]]; then
  fail_live_session 2 "Wasm sample budget options require REB_NATIVE_WASM_DISPATCH=1 or REB_NATIVE_WASM_CALL_INDIRECT=1."
fi
if [[ -n "${native_guest_adapter}" ]]; then
  if [[ "${native_wasm_dispatch}" != 1 ]]; then
    fail_live_session 2 "REB_NATIVE_WASM_GUEST_ADAPTER requires REB_NATIVE_WASM_DISPATCH=1."
  fi
  if [[ "${native_guest_adapter}" != /* || ! -f "${native_guest_adapter}" || ! -r "${native_guest_adapter}" ]]; then
    fail_live_session 2 "REB_NATIVE_WASM_GUEST_ADAPTER must name a readable absolute regular file."
  fi
  adapter_bytes="$(wc -c < "${native_guest_adapter}")"
  if (( adapter_bytes == 0 || adapter_bytes > 8192 )); then
    fail_live_session 2 "REB_NATIVE_WASM_GUEST_ADAPTER must contain between 1 and 8192 bytes."
  fi
fi
if [[ -n "${native_js_dispatch_sites}" ]]; then
  if (( (category_mask & 512) == 0 )); then
    fail_live_session 2 "REB_NATIVE_JS_DISPATCH_SITES requires the VM capture category."
  fi
  if [[ "${native_js_dispatch_sites}" != /* || ! -f "${native_js_dispatch_sites}" ||
        ! -r "${native_js_dispatch_sites}" ]]; then
    fail_live_session 2 "REB_NATIVE_JS_DISPATCH_SITES must name a readable absolute regular file."
  fi
  js_sites_bytes="$(wc -c < "${native_js_dispatch_sites}")"
  if (( js_sites_bytes == 0 || js_sites_bytes > 131072 )); then
    fail_live_session 2 "REB_NATIVE_JS_DISPATCH_SITES must contain between 1 and 131072 bytes."
  fi
fi
if [[ -n "${native_js_invocation_sites}" ]]; then
  if (( (category_mask & 512) == 0 )); then
    fail_live_session 2 "REB_NATIVE_JS_INVOCATION_SITES requires the VM capture category."
  fi
  if [[ "${native_js_invocation_sites}" != /* || ! -f "${native_js_invocation_sites}" ||
        ! -r "${native_js_invocation_sites}" ]]; then
    fail_live_session 2 "REB_NATIVE_JS_INVOCATION_SITES must name a readable absolute regular file."
  fi
  invocation_sites_bytes="$(wc -c < "${native_js_invocation_sites}")"
  if (( invocation_sites_bytes == 0 || invocation_sites_bytes > 131072 )); then
    fail_live_session 2 "REB_NATIVE_JS_INVOCATION_SITES must contain between 1 and 131072 bytes."
  fi
fi
if [[ "${native_js_invocation_digests}" != 0 && "${native_js_invocation_digests}" != 1 ]]; then
  fail_live_session 2 "REB_NATIVE_JS_INVOCATION_DIGESTS must be 0 or 1."
fi
if [[ "${native_js_invocation_if_supported}" != 0 && "${native_js_invocation_if_supported}" != 1 ]]; then
  fail_live_session 2 "REB_NATIVE_JS_INVOCATION_IF_SUPPORTED must be 0 or 1."
fi
if [[ "${native_js_invocation_live}" != 0 && "${native_js_invocation_live}" != 1 ]]; then
  fail_live_session 2 "REB_NATIVE_JS_INVOCATION_LIVE must be 0 or 1."
fi
if [[ "${native_js_invocation_live}" == 1 && -z "${native_js_invocation_sites}" ]]; then
  fail_live_session 2 "REB_NATIVE_JS_INVOCATION_LIVE=1 requires REB_NATIVE_JS_INVOCATION_SITES."
fi
# Settled-value digests are a sensitive capture path: they exist only for an
# armed invocation session and are labeled when the session starts.
if [[ "${native_js_invocation_digests}" == 1 && -z "${native_js_invocation_sites}" ]]; then
  fail_live_session 2 "REB_NATIVE_JS_INVOCATION_DIGESTS=1 requires REB_NATIVE_JS_INVOCATION_SITES."
fi
if [[ "${REB_CDP_NETWORK_CAPTURE:-0}" != 0 || -n "${REB_DEBUGGER_TRANSPORT_BINARY:-}" ]]; then
  fail_live_session 2 "CDP capture and debugger transport were removed; use native Brave capture."
fi
if [[ "${capture_canvas_images}" != 0 && "${capture_canvas_images}" != 1 ]]; then
  fail_live_session 2 "REB_CAPTURE_CANVAS_IMAGES must be 0 or 1."
fi
if [[ "${capture_request_content}" != 0 && "${capture_request_content}" != 1 ]]; then
  fail_live_session 2 "REB_CAPTURE_REQUEST_CONTENT must be 0 or 1."
fi
if [[ "${capture_browser_internal}" != 0 && "${capture_browser_internal}" != 1 ]]; then
  fail_live_session 2 "REB_CAPTURE_BROWSER_INTERNAL must be 0 or 1."
fi
if [[ "${capture_extension_traffic}" != 0 && "${capture_extension_traffic}" != 1 ]]; then
  fail_live_session 2 "REB_CAPTURE_EXTENSION_TRAFFIC must be 0 or 1."
fi
# MiB, so the byte count stays far inside a 64-bit integer.
if [[ -n "${artifact_disk_reserve_mib}" ]] && ! [[ "${artifact_disk_reserve_mib}" =~ ^(0|[1-9][0-9]{0,9})$ ]]; then
  fail_live_session 2 "REB_ARTIFACT_DISK_RESERVE_MIB must be a whole number of MiB."
fi
if [[ "${open_ui}" != 0 && "${open_ui}" != 1 ]]; then
  fail_live_session 2 "REB_OPEN_UI must be 0 or 1."
fi
if [[ "${use_system_keychain}" != 0 && "${use_system_keychain}" != 1 ]]; then
  fail_live_session 2 "REB_USE_SYSTEM_KEYCHAIN must be 0 or 1."
fi
if [[ "${fresh_profile}" != 0 && "${fresh_profile}" != 1 ]]; then
  fail_live_session 2 "REB_FRESH_PROFILE must be 0 or 1."
fi
if [[ -n "${REB_BRAVE_PROFILE:-}" ]]; then
  profile_path="${REB_BRAVE_PROFILE}"
  profile_kind=explicit
elif [[ "${fresh_profile}" == 1 ]]; then
  profile_path="${session_directory}/brave-profile"
  profile_kind=fresh
elif [[ "${use_system_keychain}" == 1 ]]; then
  profile_path="${research_profile_root}/system-keychain"
  profile_kind=research
else
  profile_path="${research_profile_root}/default"
  profile_kind=research
fi
readonly profile_path profile_kind
if [[ "${localhost_only}" != 0 && "${localhost_only}" != 1 ]]; then
  fail_live_session 2 "REB_LOCALHOST_ONLY must be 0 or 1."
fi
if [[ -n "${brave_components}" && ( "${brave_components}" != /* || ! -d "${brave_components}" ) ]]; then
  fail_live_session 2 "REB_BRAVE_COMPONENTS must name an absolute folder of Brave's filter lists, and ${brave_components} is not one. Prepare it first (docs/development/brave-filter-lists.md), or leave the lists off."
fi
# A localhost-only session answers for its own fixtures, not for a visitor.
if [[ -n "${brave_components}" && "${localhost_only}" == 1 ]]; then
  fail_live_session 2 "REB_LOCALHOST_ONLY=1 takes no filter lists. Leave out REB_BRAVE_COMPONENTS."
fi
if [[ "${embedded_session}" != 0 && "${embedded_session}" != 1 ]]; then
  fail_live_session 2 "REB_EMBEDDED_SESSION must be 0 or 1."
fi
if [[ "${embedded_session}" == 1 ]]; then
  if [[ -z "${session_handshake}" || -z "${session_owner_pid}" ]] ||
     ! [[ "${session_owner_pid}" =~ ^[1-9][0-9]*$ ]]; then
    fail_live_session 2 "Embedded sessions require REB_SESSION_HANDSHAKE and a valid REB_SESSION_OWNER_PID."
  fi
fi
if [[ "${capture_canvas_images}" == 1 ]] &&
   (( (category_mask & 1) == 0 || (category_mask & 1024) == 0 )); then
  fail_live_session 2 "REB_CAPTURE_CANVAS_IMAGES requires Canvas and Artifact category bits (mask 1025)."
fi
if [[ "${capture_request_content}" == 1 ]] &&
   (( (category_mask & 256) == 0 || (category_mask & 1024) == 0 )); then
  fail_live_session 2 "REB_CAPTURE_REQUEST_CONTENT requires Network and Artifact category bits (mask 1280)."
fi
# Complete recording claims that nothing it keeps was narrowed, so it refuses
# any setting that would narrow it and names the switch to leave unset.
if [[ "${complete_recording}" != 0 && "${complete_recording}" != 1 ]]; then
  fail_live_session 2 "REB_COMPLETE_RECORDING must be 0 or 1."
fi
if [[ "${light_recording}" != 0 && "${light_recording}" != 1 ]]; then
  fail_live_session 2 "REB_LIGHT_RECORDING must be 0 or 1."
fi
# What the session's recorder stores: off, complete (every step) or light (the
# outside inputs alone). Everything that only needs to know whether there is a
# recorder reads this.
recording_mode=off
if [[ "${light_recording}" == 1 ]]; then
  recording_mode=light
  if [[ "${complete_recording}" == 1 ]]; then
    fail_live_session 2 "REB_COMPLETE_RECORDING and REB_LIGHT_RECORDING name two different recordings of one session. Set one of them."
  fi
  if [[ "${capture_request_content}" != 1 ]]; then
    fail_live_session 2 "REB_LIGHT_RECORDING keeps request content, so it cannot start with REB_CAPTURE_REQUEST_CONTENT=0 or a category mask without Network and Artifact (1280)."
  fi
  if [[ "${native_wasm_dispatch}${native_wasm_call_indirect}${native_wasm_every_record}" != 000 ||
        -n "${native_wasm_samples_per_function}${native_wasm_samples_per_indirect_site}${native_wasm_function_allow}${native_wasm_function_deny}${native_wasm_module_allowlist}" ]]; then
    fail_live_session 2 "REB_LIGHT_RECORDING takes no Wasm samples, which would slow the page it is to leave near its own speed: leave the REB_NATIVE_WASM switches unset. A replay of the recording has every step."
  fi
  if (( category_mask != 4095 )); then
    fail_live_session 2 "REB_LIGHT_RECORDING records every category, so REB_CAPTURE_CATEGORY_MASK must be 4095 or unset."
  fi
fi
if [[ "${complete_recording}" == 1 ]]; then
  recording_mode=complete
  for complete_implied in REB_CAPTURE_REQUEST_CONTENT:"${capture_request_content}" \
      REB_NATIVE_REQUEST_STACKS:"${native_request_stacks}"; do
    if [[ "${complete_implied#*:}" != 1 ]]; then
      fail_live_session 2 "REB_COMPLETE_RECORDING keeps request content and request stacks, so it cannot start with ${complete_implied%%:*}=0. Leave it unset."
    fi
  done
  if [[ "${native_wasm_dispatch}${native_wasm_call_indirect}" == *1* && "${native_wasm_every_record}" != 1 ]]; then
    fail_live_session 2 "Wasm samples beside a complete recording keep every record, so it cannot start with REB_NATIVE_WASM_EVERY_RECORD=0. Leave it unset."
  fi
  if [[ -n "${native_wasm_samples_per_function}${native_wasm_samples_per_indirect_site}${native_wasm_function_allow}${native_wasm_function_deny}${native_wasm_module_allowlist}" ]]; then
    fail_live_session 2 "REB_COMPLETE_RECORDING keeps every Wasm record, so it takes no Wasm sample count, function filter or module allowlist."
  fi
  if (( category_mask != 4095 )); then
    fail_live_session 2 "REB_COMPLETE_RECORDING records every category, so REB_CAPTURE_CATEGORY_MASK must be 4095 or unset."
  fi
fi
readonly recording_mode
