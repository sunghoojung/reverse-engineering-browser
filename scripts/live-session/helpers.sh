# shellcheck shell=bash disable=SC2034,SC2154
# Part of the live session launcher: scripts/run-live-session.sh sources it
# after cleanup.sh, in the same shell, and it is not run on its own. Variables
# cross parts, so make lint checks them on the launcher with every part
# inlined (tools/live-session-launcher.mjs).
#
# The helpers, in order: the event broker, the artifact receiver, the VM
# analyzer loop that reruns while artifacts arrive, and the evidence backend
# with the session labels it shows, then the native Console binding it writes.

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
  start_is_late && break
  sleep 0.05
done
if [[ ! -S "${socket_path}" ]]; then
  fail_live_session 1 "Event broker socket did not become ready. $(start_lateness "waiting for the event broker")See: ${broker_log}"
fi
start_took "waiting for the event broker"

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
    start_is_late && break
    sleep 0.05
  done
  if [[ ! -S "${artifact_socket_path}" ]]; then
    fail_live_session 1 "Artifact receiver socket did not become ready. $(start_lateness "waiting for the artifact receiver")See: ${artifact_receiver_log}"
  fi
  start_took "waiting for the artifact receiver"
fi

# The recorder stores the page threads' recording streams (services/recorder).
# It starts before Brave, which asks it for rings, and ends after Brave, which
# is why the cleanup stops it last. A recorder that dies while Brave runs is
# started again by the wait for the session to end (session-end.sh): it maps the
# rings its producers still hold, which is why the arguments never change.
recorder_start_error=""
start_recorder() {
  local recorder_arguments=(
    --directory "${recording_directory}"
    --socket "${recorder_socket_path}"
    --token-file "${token_path}"
    --session-id "${session_id}"
  )
  # The reserve of the artifact receiver, so one setting covers both stores.
  if [[ -n "${artifact_disk_reserve_mib}" ]]; then
    recorder_arguments+=(--disk-reserve-bytes "$((artifact_disk_reserve_mib * 1048576))")
  fi
  # A dead recorder leaves its socket file behind, which would pass for a ready
  # recorder below.
  rm -f "${recorder_socket_path}"
  # And a status a browser of an earlier session left under the same name.
  rm -f "${recording_browser_status}"
  # Started with SIGINT ignored, which the recorder keeps: Ctrl-C reaches every
  # process of the terminal's group, and the recorder has to outlive Brave, whose
  # page threads send their last words while it closes. Only SIGTERM ends it. The
  # subshell becomes the recorder (exec), so its pid is the recorder's.
  (
    trap '' INT
    exec "${recorder_binary}" "${recorder_arguments[@]}"
  ) >>"${recorder_log}" 2>&1 &
  recorder_pid=$!
  for _ in {1..100}; do
    if [[ -S "${recorder_socket_path}" ]]; then
      recording_started=1
      return 0
    fi
    if ! kill -0 "${recorder_pid}" 2>/dev/null; then
      wait "${recorder_pid}" 2>/dev/null || true
      recorder_pid=""
      recorder_start_error="Recorder stopped during startup. See: ${recorder_log}"
      return 1
    fi
    start_is_late && break
    sleep 0.05
  done
  kill -KILL "${recorder_pid}" 2>/dev/null || true
  wait "${recorder_pid}" 2>/dev/null || true
  recorder_pid=""
  recorder_start_error="Recorder socket did not become ready. $(start_lateness "waiting for the recorder")See: ${recorder_log}"
  return 1
}
if [[ "${recording_mode}" != off ]] && ! start_recorder; then
  fail_live_session 1 "${recorder_start_error}"
fi
start_took "waiting for the recorder"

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
if [[ "${complete_recording_state}" == on ]]; then
  # The backend removes the recording folder when the capture is cleared, and
  # refuses while the recorder still holds it.
  ui_arguments+=(--session-complete-recording --recording-directory "${recording_directory}")
elif [[ "${light_recording_state}" == on ]]; then
  ui_arguments+=(--session-light-recording --recording-directory "${recording_directory}")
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
# Dispatch sites this Brave could not observe, so a reader of the session
# summary does not take their silence for code that never ran.
if (( js_dispatch_left_out > 0 )); then
  ui_arguments+=(--session-js-dispatch-left-out "${js_dispatch_left_out}")
fi
# The same for workers, which such a Brave never arms.
if [[ "${js_dispatch_workers}" == browser_unsupported || "${js_dispatch_workers}" == unknown ]]; then
  ui_arguments+=(--session-js-dispatch-workers "${js_dispatch_workers/_/-}")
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
  start_is_late && break
  sleep 0.05
done
if [[ ! -s "${ui_endpoint_path}" ]]; then
  fail_live_session 1 "Research UI endpoint did not become ready. $(start_lateness "waiting for the evidence backend")See: ${ui_log}"
fi
start_took "waiting for the evidence backend"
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
  if [[ -f "${native_console_binding}" || -f "${native_console_directory}/binding.absent" ]] || start_is_late; then
    break
  fi
  sleep 0.05
done
start_took "waiting for the native Console"
if [[ -f "${native_console_binding}" ]]; then
  {
    IFS= read -r native_console_session_id || true
    IFS= read -r native_console_socket || true
    IFS= read -r native_console_token || true
  } < "${native_console_binding}"
fi
