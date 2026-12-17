# shellcheck shell=bash disable=SC2154
# Part of the live session launcher: scripts/run-live-session.sh sources it
# after summary.sh, in the same shell, and it is not run on its own. Variables
# cross parts, so make lint checks them on the launcher with every part
# inlined (tools/live-session-launcher.mjs).
#
# The wait for the session to end: the owner poll of an app session, or Brave
# and the broker drain of make live, and the cause each end reports.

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

# What the browser's capture transport wrote to its own stderr as it stopped: a
# REB_TRANSPORT_LOSS line names the records it could not deliver to the broker
# (a lost connection, or a quit that ran out of time), a REB_TRANSPORT_FLUSH
# line the count it delivered at a clean quit. A sentence for the end report,
# empty when the log has neither. Only a line that starts the log line counts:
# Chromium's own copy of it carries a prefix.
transport_note() {
  local loss flush
  loss="$(grep -E '^REB_TRANSPORT_LOSS ' "${brave_log}" 2>/dev/null | tail -n 1 | cut -c1-400 || true)"
  flush="$(grep -E '^REB_TRANSPORT_FLUSH ' "${brave_log}" 2>/dev/null | tail -n 1 | cut -c1-400 || true)"
  if [[ -n "${loss}" ]]; then
    printf ' The browser reported records it could not deliver to the broker: %s.' "${loss#REB_TRANSPORT_LOSS }"
  elif [[ -n "${flush}" ]]; then
    printf ' The browser delivered its queue to the broker at quit: %s.' "${flush#REB_TRANSPORT_FLUSH }"
  fi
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
    stop_cause="Brave was closed, so the live session ended. Its evidence stays in ${session_directory}.$(transport_note)"
    stop_status=0
  else
    stop_cause="Brave ${child_ending}, so the live session ended.$(transport_note) See: ${brave_log}"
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
  transport_summary="$(transport_note)"
  if [[ -n "${transport_summary}" ]]; then
    echo "Capture transport:${transport_summary}"
  fi
fi
