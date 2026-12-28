# shellcheck shell=bash disable=SC2034,SC2154
# Part of the live session launcher: scripts/run-live-session.sh sources it
# after helpers.sh, in the same shell, and it is not run on its own. Variables
# cross parts, so make lint checks them on the launcher with every part
# inlined (tools/live-session-launcher.mjs).
#
# Brave with the native capture switches, the capture provenance record, the
# Origin Trace window or the embedded handshake, and the pausing debugger socket.

# After a browser that crashed, Brave would open a dialog that asks for crash
# reports over the page, where neither the page nor an agent can be reached.
#
# macOS has a dialog of its own for that ("unexpectedly quit while reopening
# windows"). It belongs to the application and not to the profile, so another
# session's crash brings it up, and it takes every click and key. AppKit reads
# this default from the arguments alone, so nothing of the user's is changed.
# The value is a property list and not YES, which Chromium would open as a page.
brave_arguments=(
  --user-data-dir="${profile_path}" \
  --disable-background-networking \
  --disable-sync \
  --no-default-browser-check \
  --no-first-run \
  --hide-crash-restore-bubble \
  --reb-broker-socket="${socket_path}" \
  --reb-artifact-socket="${artifact_socket_path}" \
  --reb-broker-token-file="${token_path}" \
  --reb-session-id="${session_id}" \
  --reb-category-mask="${category_mask}" \
  --reb-duration-seconds="${duration_seconds}"
)
# AppKit reads this pair. Any other Chromium opens the value as a page.
if [[ "${host_system}" == Darwin ]]; then
  brave_arguments+=(-ApplePersistenceIgnoreState "<true/>")
fi
# --disable-component-update also keeps Brave from reading the lists its profile
# holds. With lists it is left out, and the updater is pointed at an unused local
# port, since Brave's server would refuse it anyway.
if [[ "${shields_lists_state:-off}" == loading ]]; then
  brave_arguments+=(--component-updater=url-source=http://127.0.0.1:9/)
else
  brave_arguments+=(--disable-component-update)
fi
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
# A complete or a light recording: the page may wait for room in its stream, and the
# browser process asks the recorder over this socket, with the session's token,
# for the rings its page processes write to. Only a Brave that preflight found
# to define the recorder's switch is given either. The switch is the same for
# both: which of the two V8 writes is the JavaScript flag's to say. Without a code
# cache no function arrives already numbered: the profile sessions share can hold
# bytecode an earlier recording compiled, which carries that recording's numbers.
if [[ "${complete_recording_state:-off}" == on || "${light_recording_state:-off}" == on ]]; then
  brave_arguments+=(--reb-complete-recording "--reb-recorder-socket=${recorder_socket_path}" --v8-cache-options=none)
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
  if [[ "${host_system}" == Darwin ]]; then
    brave_arguments+=(--use-mock-keychain)
  else
    # The Linux counterpart: no GNOME Keyring or KWallet, prompt or entry.
    brave_arguments+=(--password-store=basic)
  fi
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

# The launcher removed the compiled lists of earlier sessions, so these files
# appear only when Brave has compiled the ones it was given. It compiles the lists
# that may block a site's own requests and all others apart, and a profile's custom
# filters go with the others. A page opened before both is not blocked by both, so
# the session is not shown as ready until then.
if [[ "${shields_lists_state:-off}" == loading ]]; then
  shields_lists_state=not_confirmed
  # Brave compiles them within a second (brave-filter-lists.md); the rest is
  # slack for a loaded Mac, as far as the start still has time. The session then
  # opens with the lists not confirmed.
  start_took "opening Brave"
  shields_lists_deadline=$((SECONDS + 30))
  while :; do
    if [[ -s "${profile_path}/Default/adblock_cache/engine0.dat" &&
          -s "${profile_path}/Default/adblock_cache/engine1.dat" ]]; then
      shields_lists_state=loaded
      break
    fi
    if ((SECONDS >= shields_lists_deadline)) || start_is_late || ! kill -0 "${brave_pid}" 2>/dev/null; then
      break
    fi
    sleep 0.1
  done
  start_took "waiting for Brave to compile the filter lists"
  record_shields_lists_state "${shields_lists_state}"
fi
readonly shields_lists_state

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
elif [[ "${host_system}" != Darwin ]]; then
  # No Origin Trace.app off the Mac: the session's backend already serves the
  # workspace at this loopback address, to a browser other than the captured
  # one. The opener is detached so a slow desktop portal cannot hold the start.
  echo "Origin Trace workspace: ${live_ui_url}"
  if [[ "${open_ui}" == 1 ]] && command -v "${open_command}" >/dev/null 2>&1; then
    "${open_command}" "${live_ui_url}" >/dev/null 2>&1 </dev/null &
    disown "$!" 2>/dev/null || true
  fi
else
  # The window is given the root and the stores of this session: its own rule
  # (RecordedSession.swift) does not know a checkout, and what it opens or
  # starts later belongs to the same root.
  REB_LIVE_SESSION_ROOT="${live_session_root}" \
    REB_LOCAL_ANALYST_STORE="${local_analyst_store}" \
    REB_API_COLLECTION_STORE="${api_collection_store}" \
    REB_JS_INVOCATION_SITE_STORE="${js_invocation_site_store}" \
    "${open_command}" -n "${origin_trace_app}" --args --store "${store_path}" \
    --trace-store "${trace_store_path}" --signal-store "${signal_store_path}" \
    --artifacts "${artifact_store_path}" \
    --broker-socket "${socket_path}" \
    --ui-url "${live_ui_url}"
fi
# The start is over. The recorder waits this way again if it has to be restarted.
start_deadline=0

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
