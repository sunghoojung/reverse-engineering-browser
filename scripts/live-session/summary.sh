# shellcheck shell=bash disable=SC2154
# Part of the live session launcher: scripts/run-live-session.sh sources it
# after browser.sh, in the same shell, and it is not run on its own. Variables
# cross parts, so make lint checks them on the launcher with every part
# inlined (tools/live-session-launcher.mjs).
#
# The session summary: where the evidence goes, which capture switches are on,
# and how to turn on the ones that are off.

# The stores that outlive this session, before the ready line: reb-api reads
# them from the log and names them in its start answer.
echo "Names and comments: ${local_analyst_store}"
echo "Saved API collection: ${api_collection_store}"
echo "Saved invocation sites: ${js_invocation_site_store}"
echo "Browser profile folder: ${profile_path}"
# Before the rule in options.sh, a named session root kept them beside itself.
if [[ "${root_store_folder}" == "${live_session_root}" ]]; then
  for earlier_store in "REB_LOCAL_ANALYST_STORE local-analyst-workspace-v1.json" \
      "REB_API_COLLECTION_STORE api-collection-v1.json" \
      "REB_JS_INVOCATION_SITE_STORE js-invocation-sites-v1.json" \
      "REB_RESEARCH_PROFILE_ROOT research-profiles"; do
    earlier_setting="${earlier_store%% *}"
    earlier_store="${live_session_root%/*}/${earlier_store#* }"
    if [[ -z "${!earlier_setting:-}" ]] &&
       [[ -e "${earlier_store}" || -e "${earlier_store}.wasm-annotations-v1" ]]; then
      echo "Not used: ${earlier_store}, from an earlier version. Set ${earlier_setting} to it to go on with it"
    fi
  done
fi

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
shields_own_filters=""
if ((shields_custom_filters > 0 || shields_subscribed_lists > 0)); then
  shields_own_filters=" and the profile's own (custom filters: ${shields_custom_filters}, subscribed lists: ${shields_subscribed_lists})"
fi
case "${shields_lists_state}" in
  loaded) echo "Shields filter lists: on, default list ${shields_lists_version}${shields_own_filters}; blocked scripts do not run, and Brave changes pages and runs scripts of its own in them (docs/development/brave-filter-lists.md)" ;;
  off) echo "Shields filter lists: off; $(if [[ "${embedded_session}" == 1 ]]; then printf 'turn on Shields filter lists in New Live Session… for them'; else printf 'set REB_BRAVE_COMPONENTS to a folder of them'; fi)" ;;
  *) echo "Shields filter lists: not confirmed; Brave was given default list ${shields_lists_version}${shields_own_filters} and had not compiled every list when the start went on, so whether Shields blocks is not known. The start took${start_times:+ ${start_times}}" ;;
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
if [[ "${complete_recording_state}" == on ]]; then
  echo "Recording files: every page thread's execution is stored in ${recording_directory} and checked when the session ends; the verdict follows in the end summary"
elif [[ "${light_recording_state}" == on ]]; then
  echo "Recording files: what comes in from outside each page thread's code is stored in ${recording_directory} and checked when the session ends; the verdict follows in the end summary"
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
# Said only when it is on: a session without the experiment prints what it always did.
if [[ "${complete_recording_state}" == on ]]; then
  echo "Complete recording: on for this session; the page runs much slower, a script can notice that, and a busy page can fill the disk. Only for a target you own or are authorized to test"
  if [[ "${native_wasm_dispatch}${native_wasm_call_indirect}" == *1* ]]; then
    echo "Wasm dispatch sampling: on, as asked, beside the recording"
  else
    echo "Wasm dispatch sampling: off, because the recording holds every branch. Read it, or set REB_NATIVE_WASM_EVERY_RECORD=1 to sample as well"
  fi
elif [[ "${light_recording_state}" == on ]]; then
  echo "Light recording: on for this session; it stores the page's outside inputs and not its steps, which a replay adds later. A script can still time calls into the browser, and the page may wait for the recorder. Only for a target you own or are authorized to test"
fi
if [[ "${request_stacks_state}" == browser_unsupported ]]; then
  echo "Request call stacks: unavailable; this Brave does not define --reb-request-stacks"
fi
if [[ "${promise_stacks_state}" == browser_unsupported ]]; then
  echo "Promise registration stacks: unavailable; this Brave does not define --reb-promise-stacks"
fi
echo "Native switches: quiet=${native_quiet_mode} wasm_br_table=${native_wasm_dispatch} wasm_call_indirect=${native_wasm_call_indirect} wasm_guest=$([[ -n "${native_guest_adapter}" ]] && echo 1 || echo 0) js_dispatch=$([[ -n "${native_js_dispatch_sites}" ]] && echo 1 || echo 0)$( (( js_dispatch_left_out > 0 )) && echo " js_dispatch_left_out=${js_dispatch_left_out}" || true)$([[ "${js_dispatch_workers}" != off ]] && echo " js_dispatch_workers=${js_dispatch_workers}" || true) js_invocation=$([[ "${js_invocation_session_state}" == armed ]] && echo 1 || echo 0) js_invocation_live=${js_invocation_live} request_stacks=$([[ "${request_stacks_state}" == on ]] && echo 1 || echo 0) promise_stacks=$([[ "${promise_stacks_state}" == on ]] && echo 1 || echo 0) native_debugger=${native_debugger}$([[ "${complete_recording_state}" == on ]] && echo ' complete_recording=1' || true)$([[ "${light_recording_state}" == on ]] && echo ' light_recording=1' || true)"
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
