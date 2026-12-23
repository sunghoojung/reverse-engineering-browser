# shellcheck shell=bash disable=SC2034,SC2154
# Part of the live session launcher: scripts/run-live-session.sh sources it
# after preflight.sh (which creates the session folder) and before cleanup.sh,
# in the same shell, and it is not run on its own. Variables cross parts, so
# make lint checks them on the launcher with every part inlined
# (tools/live-session-launcher.mjs).
#
# The effective capture configuration, stored in the session folder before the
# broker starts so a stored session can say which captures were switched off on
# purpose (protocol/capture-completeness-v1.md). It holds booleans, numbers,
# the browser's version and reported support states and digests of the two input
# files, never a path, a socket, a token or a secret, and is written whole or
# not at all.

capture_configuration_path="${session_directory}/capture-configuration-v1.json"

configuration_flag() {
  if [[ "${1:-0}" == 1 ]]; then
    printf 'true'
  else
    printf 'false'
  fi
}

# A number, or null when the setting is unset or is not a whole number.
configuration_number() {
  if [[ "${1:-}" =~ ^[0-9]{1,18}$ ]]; then
    printf '%s' "$((10#${1}))"
  else
    printf 'null'
  fi
}

# A comma-separated list of whole numbers as a string, or null. Anything else
# is not copied, so a setting cannot put text of its own into the record.
configuration_numbers() {
  if [[ "${1:-}" =~ ^[0-9]+(,[0-9]+)*$ && ${#1} -le 256 ]]; then
    printf '"%s"' "${1}"
  else
    printf 'null'
  fi
}

# A browser support state as written by preflight.sh, or "unknown".
configuration_state() {
  case "${1:-}" in
    on | off | armed | browser_unsupported) printf '"%s"' "${1}" ;;
    *) printf '"unknown"' ;;
  esac
}

configuration_digest() {
  if [[ -n "${1:-}" && -f "${1}" ]]; then
    printf '"%s"' "$(shasum -a 256 -- "${1}" | cut -d ' ' -f 1)"
  else
    printf 'null'
  fi
}

# A version, a digest, or null. Nothing else is copied into the record.
configuration_word() {
  if [[ "${1:-}" =~ ^[0-9a-f.]{1,64}$ ]]; then
    printf '"%s"' "${1}"
  else
    printf 'null'
  fi
}

# Another part adds the complete recording option; until it does, the
# environment names it and an unset one is off.
configuration_complete_recording="${complete_recording:-${REB_COMPLETE_RECORDING:-0}}"
configuration_mask_complete=false
if (( category_mask == 4095 )); then
  configuration_mask_complete=true
fi
capture_configuration_temporary="${capture_configuration_path}.tmp.$$"
{
  printf '{\n'
  printf '  "schema": "reb-capture-configuration-v1",\n'
  # Which Chromium numbered the enum values this session records, so a reader
  # can tell when its names are of another one.
  printf '  "browser_version": %s,\n' "$(configuration_word "$(brave_version "${brave_binary}" || true)")"
  printf '  "complete_recording": %s,\n' "$(configuration_flag "${configuration_complete_recording}")"
  printf '  "light_recording": %s,\n' "$(configuration_flag "${light_recording:-0}")"
  printf '  "artifact_receiver": true,\n'
  printf '  "category_mask": %s,\n' "${category_mask}"
  printf '  "category_mask_complete": %s,\n' "${configuration_mask_complete}"
  printf '  "duration_limited": %s,\n' "$(configuration_flag "${duration_limited}")"
  printf '  "duration_seconds": %s,\n' "$(if [[ "${duration_limited}" == 1 ]]; then configuration_number "${duration_seconds}"; else printf 'null'; fi)"
  # Whether Shields blocks by filter lists, and by which: the one version of the
  # default list the profile holds, its digest, and how many filters of the
  # profile's own apply beside it (shields-lists.sh). "loading" becomes the
  # browser's answer once it has started.
  printf '  "shields_lists": {\n'
  printf '    "state": "%s",\n' "${shields_lists_state}"
  printf '    "default_list_version": %s,\n' "$(configuration_word "${shields_lists_version}")"
  printf '    "default_list_sha256": %s,\n' "$(configuration_word "${shields_lists_sha256}")"
  printf '    "components": %s,\n' "${shields_lists_count}"
  printf '    "custom_filters": %s,\n' "${shields_custom_filters}"
  printf '    "subscribed_lists": %s\n' "${shields_subscribed_lists}"
  printf '  },\n'
  # What is switched off here is a named exclusion in the completeness verdict.
  printf '  "captures": {\n'
  printf '    "request_content": %s,\n' "$(configuration_flag "${capture_request_content}")"
  printf '    "canvas_images": %s,\n' "$(configuration_flag "${capture_canvas_images}")"
  printf '    "wasm_dispatch": %s,\n' "$(configuration_flag "${native_wasm_dispatch}")"
  printf '    "wasm_call_indirect": %s,\n' "$(configuration_flag "${native_wasm_call_indirect}")"
  printf '    "wasm_every_record": %s,\n' "$(configuration_flag "${native_wasm_every_record}")"
  printf '    "request_stacks": %s,\n' "$(configuration_flag "$([[ "${request_stacks_state}" == on ]] && echo 1 || echo 0)")"
  printf '    "promise_stacks": %s,\n' "$(configuration_flag "$([[ "${promise_stacks_state}" == on ]] && echo 1 || echo 0)")"
  printf '    "js_invocation_sites": %s,\n' "$(configuration_flag "$([[ "${js_invocation_session_state}" == armed ]] && echo 1 || echo 0)")"
  printf '    "browser_internal": %s,\n' "$(configuration_flag "${capture_browser_internal}")"
  printf '    "extension_traffic": %s\n' "$(configuration_flag "${capture_extension_traffic}")"
  printf '  },\n'
  # What the browser reported for each capture that needs its support: the V8
  # flags of the Wasm modes were required before this session started, the
  # others are the switch names found in the browser's code (preflight.sh).
  printf '  "support": {\n'
  printf '    "request_content": %s,\n' "$(configuration_state "${request_content_state}")"
  printf '    "canvas_images": %s,\n' "$(configuration_state "${canvas_images_state}")"
  printf '    "wasm_dispatch": %s,\n' "$(configuration_state "$([[ "${native_wasm_dispatch}" == 1 ]] && echo on || echo off)")"
  printf '    "wasm_call_indirect": %s,\n' "$(configuration_state "$([[ "${native_wasm_call_indirect}" == 1 ]] && echo on || echo off)")"
  printf '    "request_stacks": %s,\n' "$(configuration_state "${request_stacks_state}")"
  printf '    "promise_stacks": %s,\n' "$(configuration_state "${promise_stacks_state}")"
  printf '    "js_invocation": %s\n' "$(configuration_state "${js_invocation_session_state}")"
  printf '  },\n'
  printf '  "limits": {\n'
  printf '    "wasm_samples_per_function": %s,\n' "$(configuration_number "${native_wasm_samples_per_function}")"
  printf '    "wasm_samples_per_indirect_site": %s,\n' "$(configuration_number "${native_wasm_samples_per_indirect_site}")"
  printf '    "wasm_function_allow": %s,\n' "$(configuration_numbers "${native_wasm_function_allow}")"
  printf '    "wasm_function_deny": %s,\n' "$(configuration_numbers "${native_wasm_function_deny}")"
  printf '    "wasm_module_allowlist_sha256": %s,\n' "$(configuration_digest "${native_wasm_module_allowlist}")"
  printf '    "js_invocation_sites_sha256": %s,\n' "$(configuration_digest "${native_js_invocation_sites}")"
  printf '    "artifact_disk_reserve_mib": %s\n' "$(configuration_number "${artifact_disk_reserve_mib}")"
  printf '  }\n'
  printf '}\n'
} > "${capture_configuration_temporary}"
mv -f -- "${capture_configuration_temporary}" "${capture_configuration_path}"

# Record whether Brave loaded the lists, whole or not at all like the rest.
record_shields_lists_state() {
  sed "s/\"state\": \"loading\"/\"state\": \"$1\"/" "${capture_configuration_path}" > "${capture_configuration_temporary}" &&
    mv -f -- "${capture_configuration_temporary}" "${capture_configuration_path}"
}
