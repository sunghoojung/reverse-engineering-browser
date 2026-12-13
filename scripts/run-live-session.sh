#!/usr/bin/env bash

set -euo pipefail
umask 077

# The native coordinator selects this explicit cause even when Bash or cleanup
# writes later diagnostics. Helpers keep their detailed output in separate logs.
fail_live_session() {
  local status="$1"
  shift
  printf 'REB_LIVE_SESSION_FAILURE: %s\n' "$*" >&2
  exit "${status}"
}

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly script_dir
repository_root="$(cd "${script_dir}/.." && pwd)"
readonly repository_root
readonly broker_binary="${REB_BROKER_BINARY:-${repository_root}/build/reb-event-broker}"
readonly artifact_receiver_binary="${REB_ARTIFACT_RECEIVER_BINARY:-${repository_root}/build/reb-artifact-receiver}"
readonly heap_snapshot_binary="${REB_HEAP_SNAPSHOT_BINARY:-${repository_root}/build/reb-heap-snapshot}"
readonly decoder_binary="${REB_DECODER_BINARY:-${repository_root}/build/reb-decoder}"
readonly research_ui_server="${REB_ORIGIN_TRACE_BACKEND:-${repository_root}/apps/origin-trace-backend/target/debug/origin-trace-backend}"
readonly vm_analyzer="${REB_VM_ANALYZER:-${repository_root}/apps/origin-trace-backend/target/debug/origin-trace-vm}"
readonly origin_trace_app="${REB_ORIGIN_TRACE_APP:-${repository_root}/build/Origin Trace.app}"
session_id="$(od -An -N8 -tu8 /dev/urandom | tr -d '[:space:]')"
if [[ -z "${session_id}" || "${session_id}" == 0 ]]; then
  session_id=1
fi
readonly session_id
readonly live_session_root="${REB_LIVE_SESSION_ROOT:-${repository_root}/build/sessions/live}"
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
readonly research_profile_root="${REB_RESEARCH_PROFILE_ROOT:-${live_session_root%/*}/research-profiles}"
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
readonly open_command="${REB_OPEN_COMMAND:-open}"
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
readonly native_wasm_every_record="${REB_NATIVE_WASM_EVERY_RECORD:-0}"
readonly native_guest_adapter="${REB_NATIVE_WASM_GUEST_ADAPTER:-}"
readonly native_js_dispatch_sites="${REB_NATIVE_JS_DISPATCH_SITES:-}"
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
readonly api_collection_store="${REB_API_COLLECTION_STORE:-${live_session_root}/../api-collection-v1.json}"
readonly local_analyst_store="${REB_LOCAL_ANALYST_STORE:-${live_session_root}/../local-analyst-workspace-v1.json}"
# The saved invocation sites the backend lists and edits. Saving one arms
# nothing in this session; the app passes the set to its next capture.
readonly js_invocation_site_store="${REB_JS_INVOCATION_SITE_STORE:-${live_session_root}/../js-invocation-sites-v1.json}"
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
# Wasm dispatch needs VM (512) and Artifact (1024).
native_wasm_dispatch="${native_wasm_dispatch:-$(mask_default 1536)}"
native_wasm_call_indirect="${native_wasm_call_indirect:-$(mask_default 1536)}"
# Request stacks need Network (256) and Artifact (1024). The default is dropped,
# with a launch log line, by a Brave that predates the flag; an explicit 1
# keeps the strict check.
if [[ -z "${native_request_stacks}" ]]; then
  native_request_stacks="$(mask_default 1280)"
  native_request_stacks_if_supported=1
fi
# Canvas images need Canvas (1) and Artifact (1024); request content needs
# Network (256) and Artifact (1024).
capture_canvas_images="${capture_canvas_images:-$(mask_default 1025)}"
capture_request_content="${capture_request_content:-$(mask_default 1280)}"
# Settled-value digests of armed calls are content capture: on, as in the app,
# for explicit invocation sites in a session that keeps request content.
if [[ -z "${native_js_invocation_digests}" ]]; then
  if [[ -n "${native_js_invocation_sites}" && "${capture_request_content}" == 1 ]]; then
    native_js_invocation_digests=1
  else
    native_js_invocation_digests=0
  fi
fi
readonly native_wasm_dispatch native_wasm_call_indirect native_request_stacks \
  native_request_stacks_if_supported capture_canvas_images capture_request_content \
  native_js_invocation_digests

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
if [[ -n "${native_wasm_samples_per_function}${native_wasm_samples_per_indirect_site}${native_wasm_function_allow}${native_wasm_function_deny}${native_wasm_module_allowlist}" || "${native_wasm_every_record}" == 1 ]] &&
   [[ "${native_wasm_dispatch}" != 1 && "${native_wasm_call_indirect}" != 1 ]]; then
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

mkdir -p "${session_directory}" "${artifact_store_path}" "${profile_path}" "${native_console_directory}"
chmod 700 "${session_directory}" "${artifact_store_path}" "${profile_path}" "${native_console_directory}"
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
readonly broker_log="${session_directory}/broker.log"
readonly artifact_receiver_log="${session_directory}/artifact-receiver.log"
readonly ui_log="${session_directory}/research-ui.log"
readonly brave_log="${session_directory}/brave.log"
readonly ui_endpoint_path="${session_directory}/research-ui.endpoint"
touch "${brave_log}"
chmod 600 "${brave_log}"

brave_binary="${REB_BRAVE_BINARY:-}"
if [[ -z "${brave_binary}" ]]; then
  readonly brave_output="${REB_BRAVE_OUTPUT_DIRECTORY:-${repository_root}/browser/worktree/src/out/Component_arm64}"
  readonly candidates=(
    "${brave_output}/Brave Browser Development.app/Contents/MacOS/Brave Browser Development"
    "${brave_output}/Brave Browser.app/Contents/MacOS/Brave Browser"
    "${brave_output}/Brave Browser Dev.app/Contents/MacOS/Brave Browser Dev"
    "${brave_output}/Brave Browser Beta.app/Contents/MacOS/Brave Browser Beta"
  )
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
if [[ ! -x "${heap_snapshot_binary}" ]]; then
  fail_live_session 1 "Heap snapshot helper is missing. Run: make heap-snapshot"
fi
if [[ ! -x "${decoder_binary}" ]]; then
  fail_live_session 1 "Decoder is missing. Run: make decoder"
fi
if [[ ! -x "${research_ui_server}" || ! -x "${vm_analyzer}" ]]; then
  fail_live_session 1 "Research UI server is missing: ${research_ui_server}"
fi
if [[ "${embedded_session}" == 0 && ! -d "${origin_trace_app}" ]]; then
  fail_live_session 1 "Origin Trace is missing. Run: make app-build"
fi
if [[ -z "${brave_binary}" || ! -x "${brave_binary}" ]]; then
  fail_live_session 1 "A complete Brave app build is required. Build Brave, or set REB_BRAVE_BINARY to the custom Brave executable."
fi

# Chromium's loader finds its framework relative to the path it was started
# from, so the launcher checks and starts the real file, not a symlink to it.
resolve_physical_path() {
  local path="$1"
  local link
  local hops=0
  while [[ -L "${path}" ]]; do
    if (( hops++ >= 32 )); then
      return 1
    fi
    link="$(readlink "${path}")"
    if [[ "${link}" != /* ]]; then
      link="$(dirname "${path}")/${link}"
    fi
    path="${link}"
  done
  # With an exported CDPATH, cd prints a directory it finds, which would land in
  # this result.
  printf '%s/%s\n' "$(CDPATH='' cd -P -- "$(dirname "${path}")" && pwd -P)" "$(basename "${path}")"
}
if ! brave_binary="$(resolve_physical_path "${brave_binary}")"; then
  fail_live_session 1 "Could not resolve the Brave executable path. Set REB_BRAVE_BINARY to the executable inside a complete Brave build."
fi
readonly brave_binary

# Only one browser can hold a profile: a second launch hands its window to the
# first and exits, so this session would record nothing. Chromium's
# SingletonLock names the holder as host-PID. A holder whose command line still
# names this profile is a running browser; a lock left by a crash is not.
profile_holder() {
  local target pid
  target="$(readlink "${profile_path}/SingletonLock" 2>/dev/null)" || return 1
  pid="${target##*-}"
  [[ "${pid}" =~ ^[0123456789]+$ ]] || return 1
  /bin/ps -ww -o command= -p "${pid}" 2>/dev/null |
    grep -q -F -e "--user-data-dir=${profile_path}" || return 1
  printf '%s\n' "${pid}"
}
# An ending session gives its Brave the 5-second cleanup grace before forcing
# it, so a session started as another ends can find that Brave still closing.
# Waiting out the grace, with slack for a loaded machine, starts the session
# instead of refusing it; a Brave that holds the profile after that is in use.
readonly profile_release_wait_seconds=10
if [[ "${profile_kind}" != fresh ]] && profile_holder_pid="$(profile_holder)"; then
  echo "Waiting for the Brave that holds ${profile_path} (PID ${profile_holder_pid}) to close."
  profile_release_deadline=$((SECONDS + profile_release_wait_seconds))
  while profile_holder_pid="$(profile_holder)"; do
    if ((SECONDS >= profile_release_deadline)); then
      fail_live_session 1 "The browser profile ${profile_path} is in use by a running Brave (PID ${profile_holder_pid}), so this session could not open it. End the session that uses it or quit that Brave, or start with a fresh profile (Fresh profile in New Live Session…, or REB_FRESH_PROFILE=1)."
    fi
    sleep 0.2
  done
fi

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

# Print the one file that holds the V8 flag table Brave will load.
# chrome/app/chrome_exe_main_mac.cc dlopens a path compiled into the executable,
# ../Frameworks/<product> Framework.framework/Versions/<version>/<product> Framework,
# relative to the executable. Versions/Current can point at another version, so
# that literal is read from the small executable itself.
# In a component build that framework re-exports @rpath/libchrome_dll.dylib
# (chrome/BUILD.gn) or links @rpath/libv8.dylib, both resolved from the output
# directory beside the app, and V8 is libv8.dylib there. Load commands sit at
# the start of the Mach-O, so the first MiB decides which kind of build this is.
locate_brave_v8_image() {
  local executable="$1"
  local bundle="${executable%/Contents/MacOS/*}"
  local loader_path
  local framework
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

# A stopped launcher must not leave readers behind. No helper has started yet,
# so every background job is a scan, and the job table already holds a reader
# whose PID the loop below had not yet recorded when the signal arrived.
stop_brave_v8_scans() {
  local readers
  readers="$(jobs -p)"
  if [[ -n "${readers}" ]]; then
    # shellcheck disable=SC2086  # One PID per word.
    kill -TERM ${readers} 2>/dev/null || true
  fi
  wait 2>/dev/null || true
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
  # No TERM or INT trap exists before this point; the launcher's own traps
  # are installed later, so the default disposition is restored below.
  trap 'stop_brave_v8_scans; exit 143' TERM
  trap 'stop_brave_v8_scans; exit 130' INT
  for flag in "${native_js_flags[@]}"; do
    flag="${flag#--}"
    LC_ALL=C grep -a -q -F -e "${flag//-/_}" "${image}" &
    scan_pids+=($!)
  done
  # Reap every scan before deciding, keeping each status: 1 is an absent
  # name, anything else means the file could not be read.
  for flag in "${native_js_flags[@]}"; do
    status=0
    wait "${scan_pids[index]}" || status=$?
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
    trap 'stop_brave_v8_scans; exit 143' TERM
    trap 'stop_brave_v8_scans; exit 130' INT
    LC_ALL=C grep -a -q -F -e reb_js_invocation_capture "${invocation_image}" &
    invocation_scan_pid=$!
    revision_scan_pid=""
    if [[ "${native_js_invocation_live:-0}" == 1 ]]; then
      LC_ALL=C grep -a -q -F -e 'armed sites revisable while running' "${invocation_image}" &
      revision_scan_pid=$!
    fi
    invocation_scan_status=0
    wait "${invocation_scan_pid}" || invocation_scan_status=$?
    revision_scan_status=1
    if [[ -n "${revision_scan_pid}" ]]; then
      revision_scan_status=0
      wait "${revision_scan_pid}" || revision_scan_status=$?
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
    LC_ALL=C grep -a -q -F -e reb_request_stacks "${stack_image}" || stack_scan_status=$?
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
    LC_ALL=C grep -a -q -F -e reb_promise_stacks "${stack_image}" || stack_scan_status=$?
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
if [[ ${#native_js_flags[@]} -gt 0 ]]; then
  require_brave_v8_flags
fi

broker_pid=""
artifact_receiver_pid=""
analyzer_pid=""
ui_pid=""
brave_pid=""
# The pausing debugger's socket directory, made below once cleanup can remove it.
native_debugger_directory=""
native_debugger_socket=""
# The end of a wall-clock grace of $1 seconds that starts now. A loaded machine
# stretches every poll, so a count of polls is no bound. /bin/bash 3.2 has only
# whole-second SECONDS, which ticks on the wall clock: one more tick makes the
# grace last more than $1 seconds and at most $1 + 1.
grace_deadline() {
  echo $((SECONDS + $1 + 1))
}

# An open native UI can keep HTTP event streams alive during graceful shutdown.
# Signal every owned child before waiting so one blocked helper cannot postpone
# shutdown of the others. All children share one bounded grace period.
stop_processes() {
  local deadline
  deadline="$(grace_deadline "$1")"
  shift
  local child_pid
  local pending
  for child_pid in "$@"; do
    if [[ -n "${child_pid}" ]] && kill -0 "${child_pid}" 2>/dev/null; then
      kill -TERM "${child_pid}" 2>/dev/null || true
    fi
  done
  while ((SECONDS < deadline)); do
    pending=0
    for child_pid in "$@"; do
      if [[ -n "${child_pid}" ]] && kill -0 "${child_pid}" 2>/dev/null; then
        pending=1
      fi
    done
    if [[ "${pending}" == 0 ]]; then
      break
    fi
    sleep 0.05
  done
  for child_pid in "$@"; do
    if [[ -n "${child_pid}" ]] && kill -0 "${child_pid}" 2>/dev/null; then
      echo "Live session cleanup: forcing owned child ${child_pid} to stop." >&2
      kill -KILL "${child_pid}" 2>/dev/null || true
    fi
  done
  for child_pid in "$@"; do
    if [[ -n "${child_pid}" ]]; then
      wait "${child_pid}" 2>/dev/null || true
    fi
  done
}

stop_artifact_receiver() {
  if [[ -z "${artifact_receiver_pid}" ]]; then
    return
  fi
  stop_processes 5 "${artifact_receiver_pid}"
  artifact_receiver_pid=""
}

cleanup() {
  local job_pid
  local unrecorded=()
  echo "Live session cleanup started: browser=${brave_pid:-none} analyzer=${analyzer_pid:-none} broker=${broker_pid:-none} artifacts=${artifact_receiver_pid:-none} backend=${ui_pid:-none}" >&2
  # A signal can arrive after a helper starts but before its PID is saved. The
  # job table already holds that helper, so stop every unrecorded job as well.
  for job_pid in $(jobs -p); do
    case " ${brave_pid} ${analyzer_pid} ${broker_pid} ${artifact_receiver_pid} ${ui_pid} " in
      *" ${job_pid} "*) ;;
      *) unrecorded+=("${job_pid}") ;;
    esac
  done
  stop_processes 5 "${brave_pid}" "${analyzer_pid}" "${broker_pid}" \
    "${artifact_receiver_pid}" "${ui_pid}" ${unrecorded[@]+"${unrecorded[@]}"}
  artifact_receiver_pid=""
  if [[ -S "${socket_path}" ]]; then
    rm -f "${socket_path}"
  fi
  if [[ -S "${artifact_socket_path}" ]]; then
    rm -f "${artifact_socket_path}"
  fi
  if [[ -n "${native_debugger_directory}" && -d "${native_debugger_directory}" ]]; then
    rm -f "${native_debugger_socket}"
    rmdir "${native_debugger_directory}" 2>/dev/null || true
  fi
  if [[ "${embedded_session}" == 1 && -n "${session_handshake}" ]]; then
    rm -f "${session_handshake}"
  fi
  echo "Live session cleanup complete." >&2
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

"${broker_binary}" --store "${store_path}" --trace-store "${trace_store_path}" \
  --signal-store "${signal_store_path}" \
  --socket "${socket_path}" \
  --token-file "${token_path}" --session-id "${session_id}" \
  --category-mask "${category_mask}" --duration-seconds "${duration_seconds}" \
  >"${broker_log}" 2>&1 &
broker_pid=$!

for _ in {1..100}; do
  if [[ -S "${socket_path}" && -f "${token_path}" ]]; then
    break
  fi
  if ! kill -0 "${broker_pid}" 2>/dev/null; then
    fail_live_session 1 "Event broker stopped during startup. See: ${broker_log}"
  fi
  sleep 0.05
done
if [[ ! -S "${socket_path}" ]]; then
  fail_live_session 1 "Event broker socket did not become ready. See: ${broker_log}"
fi

if ((category_mask & (512 | 1024))); then
  artifact_receiver_arguments=(
    --store "${artifact_store_path}"
    --socket "${artifact_socket_path}"
    --token-file "${token_path}"
    --session-id "${session_id}"
  )
  # Canvas images and request bodies are sensitive artifact kinds; the default
  # receiver refuses both.
  if [[ "${capture_canvas_images}" == 1 || "${capture_request_content}" == 1 ]]; then
    artifact_receiver_arguments+=(--allow-sensitive)
  fi
  if [[ -n "${artifact_disk_reserve_mib}" ]]; then
    artifact_receiver_arguments+=(--disk-reserve-bytes "$((artifact_disk_reserve_mib * 1048576))")
  fi
  "${artifact_receiver_binary}" "${artifact_receiver_arguments[@]}" \
    >"${artifact_receiver_log}" 2>&1 &
  artifact_receiver_pid=$!
  for _ in {1..100}; do
    if [[ -S "${artifact_socket_path}" ]]; then
      break
    fi
    if ! kill -0 "${artifact_receiver_pid}" 2>/dev/null; then
      fail_live_session 1 "Artifact receiver stopped during startup. See: ${artifact_receiver_log}"
    fi
    sleep 0.05
  done
  if [[ ! -S "${artifact_socket_path}" ]]; then
    fail_live_session 1 "Artifact receiver socket did not become ready. See: ${artifact_receiver_log}"
  fi
fi

analyzer_log="${session_directory}/vm-analyzer.log"
analyze_captured_artifacts() {
  local previous_signature="initial"
  local current_signature=""
  local worker_pid=""
  # shellcheck disable=SC2317,SC2329  # Invoked by the signal trap below.
  stop_analyzer_worker() {
    trap - INT TERM
    # Finish the worker's two-second grace before the coordinator's shared
    # five-second deadline can kill this shell and orphan its active worker.
    stop_processes 2 "${worker_pid}"
    exit 0
  }
  trap stop_analyzer_worker INT TERM
  while true; do
    if [[ -f "${artifact_store_path}/manifest.jsonl" ]]; then
      current_signature="$(stat -f '%m:%z' "${artifact_store_path}/manifest.jsonl")"
    else
      current_signature="missing"
    fi
    if [[ -f "${artifact_store_path}/capture-provenance-v1.json" ]]; then
      current_signature+=":$(stat -f '%m:%z' "${artifact_store_path}/capture-provenance-v1.json")"
    else
      current_signature+=":provenance-missing"
    fi
    if [[ "${current_signature}" != "${previous_signature}" ]]; then
      "${vm_analyzer}" --artifacts "${artifact_store_path}" --events "${store_path}" >>"${analyzer_log}" 2>&1 &
      worker_pid=$!
      if ! wait "${worker_pid}"; then
        echo "VM analysis failed for input state ${current_signature}" >>"${analyzer_log}"
      fi
      worker_pid=""
      previous_signature="${current_signature}"
    fi
    sleep 1 &
    worker_pid=$!
    wait "${worker_pid}"
    worker_pid=""
  done
}
analyze_captured_artifacts &
analyzer_pid=$!

ui_arguments=(
  --host 127.0.0.1 --port 0 --endpoint-file "${ui_endpoint_path}" \
  --active-endpoint-file "${active_endpoint_file}" \
  --store "${store_path}" --trace-store "${trace_store_path}" \
  --signal-store "${signal_store_path}" --artifacts "${artifact_store_path}" \
  --api-collection "${api_collection_store}" --local-analyst "${local_analyst_store}" \
  --js-invocation-site-store "${js_invocation_site_store}" \
  --decoder "${decoder_binary}" --heap-snapshot "${heap_snapshot_binary}" \
  --socket "${socket_path}" --artifact-socket "${artifact_socket_path}" \
  --capture-session-id "${session_id}"
  --broker-pid "${broker_pid}"
  # session_action open_url hands a URL to this browser through its profile,
  # and end asks this launcher, the backend's parent, to stop the session.
  --brave-binary "${brave_binary}"
  --brave-profile "${profile_path}"
  --launcher-pid "$$"
  --wasm-budget-reset-file "${wasm_budget_reset_file}"
)

ui_arguments+=(--native-console-live-directory "${native_console_directory}")
# The debugger socket lives in a directory of its own that only this user can
# enter, because the backend refuses a socket outside one. Brave binds it on
# its first renderer launch and sets it 0600. A Unix socket path must fit
# sun_path (104 bytes on macOS), so it stays under /tmp like the broker's.
# This argument is the only way the backend learns the socket; without it
# every pausing action is refused before anything is sent.
if [[ "${native_debugger}" == 1 ]]; then
  native_debugger_directory="$(mktemp -d "/tmp/origin-trace-${UID}-${session_id}-debugger.XXXXXX")" ||
    fail_live_session 1 "Could not create a private directory for the pausing debugger socket."
  chmod 700 "${native_debugger_directory}"
  native_debugger_socket="${native_debugger_directory}/socket"
  ui_arguments+=(--native-debugger-socket "${native_debugger_socket}")
fi
readonly native_debugger_directory native_debugger_socket
# Labels for the session context; they enable nothing in the backend.
if [[ "${capture_request_content}" == 1 ]]; then
  ui_arguments+=(--session-request-content)
fi
if [[ "${capture_canvas_images}" == 1 ]]; then
  ui_arguments+=(--session-canvas-images)
fi
if [[ "${console_document_start}" == 1 ]]; then
  ui_arguments+=(--session-document-start)
fi
if [[ "${request_stacks_state}" == on ]]; then
  ui_arguments+=(--session-request-stacks)
fi
# The Wasm sampling policy, as the VM view shows it beside its reset control.
if [[ "${native_wasm_dispatch}" == 1 ]]; then
  ui_arguments+=(--session-wasm-dispatch)
fi
if [[ "${native_wasm_call_indirect}" == 1 ]]; then
  ui_arguments+=(--session-wasm-call-indirect)
fi
if [[ "${native_wasm_dispatch}" == 1 || "${native_wasm_call_indirect}" == 1 ]]; then
  if [[ "${native_wasm_every_record}" == 1 ]]; then
    ui_arguments+=(--session-wasm-every-record)
  fi
  if [[ -n "${native_wasm_samples_per_function}" ]]; then
    ui_arguments+=(--session-wasm-samples-per-function "$((10#${native_wasm_samples_per_function}))")
  fi
  if [[ -n "${native_wasm_samples_per_indirect_site}" ]]; then
    ui_arguments+=(--session-wasm-samples-per-indirect-site
      "$((10#${native_wasm_samples_per_indirect_site}))")
  fi
  # The lists were validated above as unique comma-separated indexes.
  if [[ -n "${native_wasm_function_allow}" ]]; then
    IFS=',' read -r -a wasm_allow_indexes <<<"${native_wasm_function_allow}"
    ui_arguments+=(--session-wasm-function-allow-count "${#wasm_allow_indexes[@]}")
  fi
  if [[ -n "${native_wasm_function_deny}" ]]; then
    IFS=',' read -r -a wasm_deny_indexes <<<"${native_wasm_function_deny}"
    ui_arguments+=(--session-wasm-function-deny-count "${#wasm_deny_indexes[@]}")
  fi
  if [[ -n "${native_wasm_module_allowlist}" ]]; then
    ui_arguments+=(--session-wasm-module-allowlist)
  fi
fi
# The session header says which functions this capture tracks, or why not.
if [[ -n "${js_invocation_session_state}" ]]; then
  ui_arguments+=(--js-invocation-session-sites "${native_js_invocation_sites}"
    --js-invocation-session-state "${js_invocation_session_state}")
  if [[ "${js_invocation_session_state}" == armed && "${native_js_invocation_digests}" == 1 ]]; then
    ui_arguments+=(--js-invocation-session-digests)
  fi
  if [[ "${js_invocation_session_state}" == armed && "${js_invocation_live}" == 1 ]]; then
    ui_arguments+=(--js-invocation-session-generation "${js_invocation_generation_file}")
  fi
fi
"${research_ui_server}" \
  "${ui_arguments[@]}" \
  >"${ui_log}" 2>&1 &
ui_pid=$!
# App-build CI can be CPU constrained immediately after compilation. Give the
# UI the same bounded startup window as a normal application launch.
for _ in {1..300}; do
  if [[ -s "${ui_endpoint_path}" ]]; then
    break
  fi
  if ! kill -0 "${ui_pid}" 2>/dev/null; then
    fail_live_session 1 "Research UI stopped during startup. See: ${ui_log}"
  fi
  sleep 0.05
done
if [[ ! -s "${ui_endpoint_path}" ]]; then
  fail_live_session 1 "Research UI endpoint did not become ready. See: ${ui_log}"
fi
ui_endpoint="$(tr -d '\r\n' < "${ui_endpoint_path}")"
readonly ui_endpoint
# The UI labels the session from these; they describe what this launch passed
# to Brave and grant nothing.
readonly live_ui_url="${ui_endpoint}/?native=1&canvas_images=${capture_canvas_images}&request_content=${capture_request_content}"

# The backend writes this after the console socket is listening. Absence is not
# fatal: capture still starts, and no second browser profile is launched.
native_console_session_id=""
native_console_socket=""
native_console_token=""
native_console_binding="${native_console_directory}/binding"
for _ in {1..400}; do
  if [[ -f "${native_console_binding}" || -f "${native_console_directory}/binding.absent" ]]; then
    break
  fi
  sleep 0.05
done
if [[ -f "${native_console_binding}" ]]; then
  {
    IFS= read -r native_console_session_id || true
    IFS= read -r native_console_socket || true
    IFS= read -r native_console_token || true
  } < "${native_console_binding}"
fi

brave_arguments=(
  --user-data-dir="${profile_path}" \
  --disable-background-networking \
  --disable-component-update \
  --disable-sync \
  --no-default-browser-check \
  --no-first-run \
  --reb-broker-socket="${socket_path}" \
  --reb-artifact-socket="${artifact_socket_path}" \
  --reb-broker-token-file="${token_path}" \
  --reb-session-id="${session_id}" \
  --reb-category-mask="${category_mask}" \
  --reb-duration-seconds="${duration_seconds}"
)
if [[ ${#native_js_flags[@]} -gt 0 ]]; then
  brave_arguments+=("--js-flags=${native_js_flags[*]}")
fi
if [[ -n "${native_guest_adapter}" ]]; then
  brave_arguments+=("--reb-wasm-guest-adapter=${native_guest_adapter}")
fi
# Absent options are unset in the extracted launch slice, which runs under
# set -u. An empty value is the historical unrestricted budget.
if [[ "${native_wasm_every_record:-0}" == 1 ]]; then
  brave_arguments+=("--reb-wasm-every-record")
fi
if [[ -n "${native_wasm_samples_per_function:-}" ]]; then
  brave_arguments+=("--reb-wasm-samples-per-function=${native_wasm_samples_per_function}")
fi
if [[ -n "${native_wasm_samples_per_indirect_site:-}" ]]; then
  brave_arguments+=("--reb-wasm-samples-per-indirect-site=${native_wasm_samples_per_indirect_site}")
fi
if [[ -n "${native_wasm_function_allow:-}" ]]; then
  brave_arguments+=("--reb-wasm-function-allow=${native_wasm_function_allow}")
fi
if [[ -n "${native_wasm_function_deny:-}" ]]; then
  brave_arguments+=("--reb-wasm-function-deny=${native_wasm_function_deny}")
fi
if [[ -n "${native_wasm_module_allowlist:-}" ]]; then
  brave_arguments+=("--reb-wasm-module-allowlist=${native_wasm_module_allowlist}")
fi
if [[ -n "${wasm_budget_reset_file:-}" ]]; then
  brave_arguments+=("--reb-wasm-budget-reset-file=${wasm_budget_reset_file}")
fi
if [[ -n "${native_js_dispatch_sites:-}" ]]; then
  brave_arguments+=("--reb-js-dispatch-sites=${native_js_dispatch_sites}")
fi
if [[ "${js_invocation_session_state:-}" == armed ]]; then
  brave_arguments+=("--reb-js-invocation-sites=${native_js_invocation_sites}")
  if [[ "${native_js_invocation_digests:-0}" == 1 ]]; then
    brave_arguments+=(--reb-js-invocation-digests)
  fi
  if [[ "${js_invocation_live:-0}" == 1 ]]; then
    brave_arguments+=("--reb-js-invocation-sites-generation=${js_invocation_generation_file}")
  fi
fi
if [[ "${capture_canvas_images}" == 1 ]]; then
  brave_arguments+=(--reb-capture-canvas-images)
fi
if [[ "${capture_request_content}" == 1 ]]; then
  brave_arguments+=(--reb-capture-request-content)
fi
if [[ "${capture_browser_internal}" == 1 ]]; then
  brave_arguments+=(--reb-capture-browser-internal)
fi
if [[ "${capture_extension_traffic}" == 1 ]]; then
  brave_arguments+=(--reb-capture-extension-traffic)
fi
# The renderer receives the switch without its value; only the browser
# process learns the socket path.
if [[ "${native_debugger}" == 1 ]]; then
  brave_arguments+=("--reb-native-debugger=${native_debugger_socket}")
fi
if [[ "${use_system_keychain}" == 0 ]]; then
  brave_arguments+=(--use-mock-keychain)
fi
if [[ "${localhost_only}" == 1 ]]; then
  # Preserve Chromium's own sandbox. A nested sandbox-exec prevents its children
  # from initializing their sandbox on macOS. Route non-loopback traffic to an
  # unused local proxy and block external DNS for deterministic local fixtures.
  brave_arguments+=(
    --proxy-server=http://127.0.0.1:9
    '--proxy-bypass-list=localhost;127.0.0.1;[::1]'
    '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1, EXCLUDE [::1]'
  )
fi

native_console_bound=0
if [[ "${native_console_session_id}" =~ ^[1-9][0-9]{0,19}$ && -S "${native_console_socket}" && -f "${native_console_token}" ]]; then
  native_console_bound=1
  brave_arguments+=(
    --reb-native-console
    --reb-native-console-live-binding
    "--reb-native-console-socket=${native_console_socket}"
    "--reb-native-console-token-file=${native_console_token}"
    "--reb-native-console-session-id=${native_console_session_id}"
  )
  # Permission only, and only for this capture browser's own lifetime. The
  # switch arms nothing: a snippet still needs an explicit confirmed action in
  # an authorized live Console connection. There is no way to add it later.
  if [[ "${console_document_start}" == 1 ]]; then
    brave_arguments+=(--reb-native-console-document-start)
  fi
fi

"${brave_binary}" "${brave_arguments[@]}" >"${brave_log}" 2>&1 &
brave_pid=$!

sleep 0.25
if ! kill -0 "${brave_pid}" 2>/dev/null; then
  fail_live_session 1 "Brave stopped during native startup. See: ${brave_log}"
fi

# This launch never opens a DevTools transport. Preserve the existing native
# provenance value; it is not a promise that instrumentation is undetectable.
vm_capture_mode="native-stealth"
provenance_temporary="${artifact_store_path}/capture-provenance-v1.json.tmp.$$"
printf '{"contract_version":1,"sessions":[{"session_id":"%s","capture_mode":"%s"}]}\n' \
  "${session_id}" "${vm_capture_mode}" >"${provenance_temporary}"
chmod 600 "${provenance_temporary}"
mv "${provenance_temporary}" "${artifact_store_path}/capture-provenance-v1.json"

if [[ "${embedded_session}" == 1 ]]; then
  handshake_temporary="${session_handshake}.tmp.$$"
  printf '%s\n' "${live_ui_url}" >"${handshake_temporary}"
  chmod 600 "${handshake_temporary}"
  mv "${handshake_temporary}" "${session_handshake}"
else
  "${open_command}" -n "${origin_trace_app}" --args --store "${store_path}" \
    --trace-store "${trace_store_path}" --signal-store "${signal_store_path}" \
    --artifacts "${artifact_store_path}" \
    --broker-socket "${socket_path}" \
    --ui-url "${live_ui_url}"
fi

# Brave opens the debugger socket when it launches its first renderer. A
# Brave that predates the experiment never does, and the summary says so
# instead of the session failing: the debugger then reports peer_unavailable.
native_debugger_state=off
if [[ "${native_debugger}" == 1 ]]; then
  native_debugger_state=no_socket
  native_debugger_deadline=$((SECONDS + 10))
  while ((SECONDS < native_debugger_deadline)); do
    if [[ -S "${native_debugger_socket}" ]]; then
      native_debugger_state=on
      break
    fi
    sleep 0.1
  done
fi
readonly native_debugger_state

# How the summary says to turn a switch on: an app session's switches come
# from the start panel, so it names the panel option; make live names the
# environment setting.
switch_hint() {
  if [[ "${embedded_session}" == 1 ]]; then
    printf 'turn on %s in New Live Session… Advanced options' "$1"
  else
    printf 'set %s' "$2"
  fi
}
echo "Origin Trace live session ${session_id}"
echo "Evidence store: ${store_path}"
echo "Origin trace store: ${trace_store_path}"
echo "Request signal profile store: ${signal_store_path}"
echo "Artifact store: ${artifact_store_path}"
echo "Brave executable: ${brave_binary}"
echo "Brave log: ${brave_log}"
echo "Category mask: ${category_mask}"
if [[ "${duration_limited}" == 1 ]]; then
  echo "Session duration: capture stops after ${duration_seconds} seconds (REB_CAPTURE_DURATION_SECONDS)"
else
  echo "Session duration: runs until the session is ended"
fi
case "${profile_kind}" in
  research) echo "Browser profile: the persistent research profile ${profile_path}; logins and site data carry over to the next session" ;;
  fresh) echo "Browser profile: a fresh profile for this session only, ${profile_path}" ;;
  *) echo "Browser profile: ${profile_path} (REB_BRAVE_PROFILE)" ;;
esac
if [[ "${capture_canvas_images}" == 1 ]]; then
  echo "Canvas image capture: enabled for this session; outputs may contain sensitive page content"
else
  echo "Canvas image capture: disabled; $(switch_hint 'Canvas images (a Content capture option)' REB_CAPTURE_CANVAS_IMAGES=1) to enable it for one session"
fi
if [[ "${capture_request_content}" == 1 ]]; then
  echo "Request content capture: enabled for this session; request paths, queries, headers, cookies and bodies are retained locally, whole"
  echo "Response body capture: enabled for this session; every response body, media and fonts included, is retained locally, whole"
elif (( (category_mask & 1280) != 1280 )); then
  echo "Request content capture: disabled; the category mask has no Network and Artifact bits (1280), so hosts and body length, type and digest only"
elif [[ "${embedded_session}" == 1 ]]; then
  echo "Request content capture: disabled; hosts and body length, type and digest only. Choose Content in New Live Session… to retain paths, request bodies and response bodies"
else
  echo "Request content capture: disabled; hosts and body length, type and digest only. Set REB_CAPTURE_REQUEST_CONTENT=1 to retain paths, request bodies and response bodies"
fi
if [[ "${capture_browser_internal}" == 1 ]]; then
  echo "Browser-internal capture: enabled; chrome:, devtools: and WebUI renderer evidence is recorded"
else
  echo "Browser-internal capture: excluded and counted; $(switch_hint 'Browser-internal traffic' REB_CAPTURE_BROWSER_INTERNAL=1) to record it"
fi
if [[ "${capture_extension_traffic}" == 1 ]]; then
  echo "Extension worker traffic: recorded under each extension id"
else
  echo "Extension worker traffic: excluded and counted; $(switch_hint 'Extension traffic' REB_CAPTURE_EXTENSION_TRAFFIC=1) to record it"
fi
if [[ "${console_document_start}" == 1 && "${native_console_bound}" == 1 ]]; then
  echo "Console document-start scripts: permitted for this capture browser; nothing runs until a live Console connection arms a confirmed rule"
elif [[ "${console_document_start}" == 1 ]]; then
  echo "Console document-start scripts: requested, but the live Console binding is unavailable, so Brave did not receive the permission"
else
  echo "Console document-start scripts: not permitted; $(switch_hint 'Allow document-start Console scripts' REB_CONSOLE_DOCUMENT_START=1) to permit them for one session"
fi
case "${native_debugger_state}" in
  on) echo "Pausing debugger: experiment on for this session; nothing is armed until a document is selected and confirmed, and a paused page can detect it" ;;
  no_socket) echo "Pausing debugger: requested, but Brave at ${brave_binary} opened no debugger socket, so the debugger reports peer_unavailable; this Brave may predate the experiment" ;;
  *) echo "Pausing debugger: off; $(switch_hint 'Pausing debugger (experiment)' REB_NATIVE_DEBUGGER=1) to turn it on for one session" ;;
esac
if [[ "${request_stacks_state}" == browser_unsupported ]]; then
  echo "Request call stacks: unavailable; this Brave does not define --reb-request-stacks"
fi
if [[ "${promise_stacks_state}" == browser_unsupported ]]; then
  echo "Promise registration stacks: unavailable; this Brave does not define --reb-promise-stacks"
fi
echo "Native switches: quiet=${native_quiet_mode} wasm_br_table=${native_wasm_dispatch} wasm_call_indirect=${native_wasm_call_indirect} wasm_guest=$([[ -n "${native_guest_adapter}" ]] && echo 1 || echo 0) js_dispatch=$([[ -n "${native_js_dispatch_sites}" ]] && echo 1 || echo 0) js_invocation=$([[ "${js_invocation_session_state}" == armed ]] && echo 1 || echo 0) js_invocation_live=${js_invocation_live} request_stacks=$([[ "${request_stacks_state}" == on ]] && echo 1 || echo 0) promise_stacks=$([[ "${promise_stacks_state}" == on ]] && echo 1 || echo 0) native_debugger=${native_debugger}"
echo "Wasm sample budgets: every_record=${native_wasm_every_record} per_function=${native_wasm_samples_per_function:-unset} per_indirect_site=${native_wasm_samples_per_indirect_site:-unset} function_allow=${native_wasm_function_allow:-unset} function_deny=${native_wasm_function_deny:-unset} module_allowlist=$([[ -n "${native_wasm_module_allowlist:-}" ]] && echo 1 || echo 0) reset_file=${wasm_budget_reset_file:-unset}"
if [[ "${native_js_invocation_live}" == 1 && "${js_invocation_live}" == 0 &&
      "${js_invocation_session_state}" != browser_unsupported ]]; then
  echo "JavaScript invocation tracking: Brave at ${brave_binary} cannot revise armed sites while it runs, so saved functions apply from the next capture"
elif [[ "${js_invocation_live}" == 1 ]]; then
  echo "JavaScript invocation tracking: follows the saved functions; generation_file=${js_invocation_generation_file}"
fi
if [[ "${js_invocation_session_state}" == browser_unsupported ]]; then
  echo "JavaScript invocation tracking: unavailable; Brave at ${brave_binary} does not define --reb-js-invocation-capture, so this session started without the saved invocation sites and records no invocation evidence"
elif [[ "${js_invocation_session_state}" == armed && "${native_js_invocation_digests}" == 1 ]]; then
  echo "JavaScript invocation value digests: enabled for this session; settled values of armed calls are hashed (sensitive capture)"
fi
echo "Capture transport: native only"
echo "Close Brave to stop this capture session."

# How a stopped child ended, in `child_ending`. Bash keeps a background job's
# status after it exits, so `wait` still returns it, but only in this shell:
# these run outside command substitution, which could not wait for it.
child_ending=""
reap_child() {
  local status=0
  wait "$1" 2>/dev/null || status=$?
  if (( status > 128 )); then
    child_ending="was stopped by signal $(kill -l $((status - 128)) 2>/dev/null || echo $((status - 128)))"
  else
    child_ending="exited with status ${status}"
  fi
}

# The last line a helper logged, without the counters it prints as it stops.
last_log_line() {
  local line
  line="$(grep -v -e '^Broker stopped:' -e '^Origin trace stopped:' -e '^Request signal profile stopped:' \
    -e '^[[:space:]]*$' "$1" 2>/dev/null | tail -n 1 | cut -c1-300)"
  printf '%s\n' "${line:-nothing}"
}

# Why the session closed when Brave or a helper stopped on its own, in
# `stop_cause`, and the launcher's exit status in `stop_status`: 0 for an end
# the researcher chose, so the app does not show it as a fault. Quitting Brave
# also closes its capture connection, which ends the broker, so a stopped
# helper first waits briefly for Brave and reports Brave when Brave was the
# cause.
stop_cause=""
stop_status=1
brave_stopped() {
  reap_child "${brave_pid}"
  brave_pid=""
  if [[ "${child_ending}" == "exited with status 0" ]]; then
    stop_cause="Brave was closed, so the live session ended. Its evidence stays in ${session_directory}."
    stop_status=0
  else
    stop_cause="Brave ${child_ending}, so the live session ended. See: ${brave_log}"
  fi
}
helper_stopped() {
  local name="$1" pid="$2" log="$3" deadline
  deadline="$(grace_deadline 2)"
  while ((SECONDS < deadline)) && kill -0 "${brave_pid}" 2>/dev/null; do
    sleep 0.1
  done
  if ! kill -0 "${brave_pid}" 2>/dev/null; then
    brave_stopped
    return
  fi
  reap_child "${pid}"
  if [[ "${name}" == "event broker" && "${duration_limited}" == 1 ]] &&
     grep -q -F -x 'Capture session expired' "${log}" 2>/dev/null; then
    stop_cause="This session reached its capture time limit of ${duration_seconds} seconds (REB_CAPTURE_DURATION_SECONDS), so capture stopped and the session closed. Its evidence stays in ${session_directory}."
    stop_status=0
  else
    stop_cause="The ${name} ${child_ending}, so the live session closed. Its last log line: $(last_log_line "${log}") See: ${log}"
  fi
}

if [[ "${embedded_session}" == 1 ]]; then
  # A PID is reused once its process exits, so the owner is the process with
  # this PID and this start time.
  session_owner_started="$(/bin/ps -o lstart= -p "${session_owner_pid}" 2>/dev/null || true)"
  while [[ -n "${session_owner_started}" &&
           "$(/bin/ps -o lstart= -p "${session_owner_pid}" 2>/dev/null || true)" == "${session_owner_started}" ]]; do
    if ! kill -0 "${brave_pid}" 2>/dev/null; then
      brave_stopped
      fail_live_session "${stop_status}" "${stop_cause}"
    fi
    if ! kill -0 "${broker_pid}" 2>/dev/null; then
      helper_stopped "event broker" "${broker_pid}" "${broker_log}"
      broker_pid=""
      fail_live_session "${stop_status}" "${stop_cause}"
    fi
    if [[ -n "${artifact_receiver_pid}" ]] && ! kill -0 "${artifact_receiver_pid}" 2>/dev/null; then
      helper_stopped "artifact receiver" "${artifact_receiver_pid}" "${artifact_receiver_log}"
      artifact_receiver_pid=""
      fail_live_session "${stop_status}" "${stop_cause}"
    fi
    if ! kill -0 "${ui_pid}" 2>/dev/null; then
      helper_stopped "evidence backend" "${ui_pid}" "${ui_log}"
      ui_pid=""
      fail_live_session "${stop_status}" "${stop_cause}"
    fi
    sleep 1
  done
else
  wait "${brave_pid}"
  brave_pid=""
  stop_artifact_receiver
  # The broker accepts one browser connection and finishes when it closes. A
  # Brave that exits without connecting, for example after handing this launch
  # to a Brave already running with the same profile, would leave the broker
  # waiting for the whole capture duration. A connected broker drains well
  # within this bound; one still waiting is asked to stop.
  broker_drain_deadline="$(grace_deadline 10)"
  while ((SECONDS < broker_drain_deadline)); do
    if ! kill -0 "${broker_pid}" 2>/dev/null; then
      break
    fi
    sleep 0.05
  done
  if kill -0 "${broker_pid}" 2>/dev/null; then
    kill -USR1 "${broker_pid}" 2>/dev/null || true
    wait "${broker_pid}" || true
    broker_pid=""
    fail_live_session 1 "Brave exited, but the event broker was still waiting for its capture connection, so this session recorded no browser evidence. A Brave already running with this profile may have taken the launch; quit it, or start with REB_FRESH_PROFILE=1 or a separate REB_BRAVE_PROFILE. See: ${brave_log}"
  fi
  wait "${broker_pid}"
  broker_pid=""
fi
