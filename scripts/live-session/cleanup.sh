# shellcheck shell=bash disable=SC2154
# Part of the live session launcher: scripts/run-live-session.sh sources it
# after preflight.sh, in the same shell, and it is not run on its own. Variables
# cross parts, so make lint checks them on the launcher with every part
# inlined (tools/live-session-launcher.mjs).
#
# The child processes the launcher owns, their shared bounded stop, and the
# EXIT cleanup that stops them and removes the session's sockets, installed
# before the first helper starts.

broker_pid=""
artifact_receiver_pid=""
# The recorder of a complete or light recording (recording_mode), its exit
# status once known, and the one-line verdict finish_recording leaves.
recorder_pid=""
recorder_exit_status=""
recorder_restarts=0
recording_finished=0
# Set once a recorder was ready for the browser. A session that ended before
# that has no recording to end or to verify.
recording_started=0
recording_summary=""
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

# How long the browser gets to exit after SIGTERM before it is killed. Chromium
# tears down its renderers and flushes its profile on a quit, and its capture
# probes send their last records and final counts while it does. The broker
# reads the connection until the browser closes it, for at most its own bound
# (kDefaultDrainSeconds in services/event-broker/main.cpp, 30 s), which is
# longer than this grace so a browser that is killed here has closed its
# connection before the broker gives up. REB_BROWSER_STOP_GRACE_SECONDS can
# shorten it, for the launcher's own tests; it cannot lengthen it.
browser_stop_grace=20
if [[ "${REB_BROWSER_STOP_GRACE_SECONDS:-}" =~ ^[1-9][0-9]?$ ]] &&
   ((REB_BROWSER_STOP_GRACE_SECONDS < browser_stop_grace)); then
  browser_stop_grace="${REB_BROWSER_STOP_GRACE_SECONDS}"
fi

# An open native UI can keep HTTP event streams alive during graceful shutdown.
# Signal every child of one call before waiting so one blocked helper cannot
# postpone shutdown of the others. They share one bounded grace period.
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
    # A signal to the whole process group can end this sleep early.
    sleep 0.05 || true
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

# Ends the recording: stops the recorder, which drains every word its producers
# stored, seals every stream and writes the closed manifest, seals what a dead
# recorder left, and verifies the files. Always after the browser has stopped,
# because a recorder stopped first would leave the page threads waiting for it.
# It leaves the verdict in recording_summary, the report in
# recording-verification.txt and its data in recording-verification.json.
finish_recording() {
  if [[ "${recording_mode}" == off || "${recording_finished}" == 1 || "${recording_started}" != 1 ]]; then
    return
  fi
  recording_finished=1
  local deadline
  local status=0
  if [[ -n "${recorder_pid}" ]]; then
    kill -TERM "${recorder_pid}" 2>/dev/null || true
    deadline="$(grace_deadline 60)"
    while ((SECONDS < deadline)) && kill -0 "${recorder_pid}" 2>/dev/null; do
      sleep 0.1
    done
    if kill -0 "${recorder_pid}" 2>/dev/null; then
      echo "Live session cleanup: forcing the recorder to stop." >&2
      kill -KILL "${recorder_pid}" 2>/dev/null || true
    fi
    wait "${recorder_pid}" 2>/dev/null || status=$?
    recorder_exit_status="${status}"
    recorder_pid=""
  fi
  # Status 0 is a closed recording and 3 a closed recording that stopped for a
  # full disk. A recorder that was killed, crashed or did not close needs the
  # streams it left sealed from their rings, which is what restarting does.
  if [[ -n "${recorder_exit_status}" && "${recorder_exit_status}" != 0 && "${recorder_exit_status}" != 3 ]]; then
    echo "Live session cleanup: the recorder ended with status ${recorder_exit_status}; sealing the streams it left." >&2
    "${recorder_binary}" --directory "${recording_directory}" --session-id "${session_id}" \
      --recover-only >>"${recorder_log}" 2>&1 || true
  fi
  local verifier_pid
  "${recording_verify_binary}" --json-out "${recording_verification_json}" \
    --browser-status "${recording_browser_status}" \
    "${recording_directory}" >"${recording_verification_text}" 2>&1 &
  verifier_pid=$!
  deadline="$(grace_deadline 900)"
  while ((SECONDS < deadline)) && kill -0 "${verifier_pid}" 2>/dev/null; do
    sleep 0.1
  done
  if kill -0 "${verifier_pid}" 2>/dev/null; then
    kill -KILL "${verifier_pid}" 2>/dev/null || true
    wait "${verifier_pid}" 2>/dev/null || true
    recording_summary="Recording: not verified, because checking its files took over 15 minutes. Run: ${recording_verify_binary} ${recording_directory}"
    return
  fi
  wait "${verifier_pid}" 2>/dev/null || true
  # Its content is in the report now.
  rm -f "${recording_browser_status}"
  local verdict whole
  verdict="$(sed -n 's/^  result: //p' "${recording_verification_text}" | tail -n 1)"
  whole="$(sed -n 's/^  \(.* streams are whole\)$/\1/p' "${recording_verification_text}" | tail -n 1)"
  recording_summary="Recording ${verdict:-NOT COMPLETE}${whole:+; ${whole}}"
  # A recording of no stream is not complete: nothing was recorded. Say what that
  # usually means, because "NOT COMPLETE (0 of 0 streams are whole)" reads like
  # a damaged recording and this one is a browser that never reached the recorder.
  if [[ "${whole}" == "0 of 0 streams are whole" ]]; then
    recording_summary="Recording EMPTY (${whole}): no page thread stored a stream, so nothing was recorded; the browser may not have reached the recorder"
  fi
  if [[ "${recorder_exit_status}" == 3 ]]; then
    recording_summary+=": the recorder stopped because the disk filled, so the streams end where it did"
  fi
  if ((recorder_restarts > 0)); then
    recording_summary+="; the recorder had to be started again ${recorder_restarts} time$([[ "${recorder_restarts}" == 1 ]] || echo s)"
  fi
  recording_summary+=". Report: ${recording_verification_text}"
}

cleanup() {
  # Cleanup finishes whatever signals arrive. The harness that stops a session
  # can send a second TERM, and a terminal sends INT to the group, while the
  # browser is still quitting; the default handlers exit the shell here and
  # leave the broker, the receiver and the backend running, holding the
  # evidence lock. A handler that does nothing (not an ignore, so the children
  # started from here keep the default) lets the wait carry on. Every wait
  # below ends at a wall-clock deadline, so this cannot hang.
  trap ':' INT TERM HUP
  local job_pid
  local unrecorded=()
  echo "Live session cleanup started: browser=${brave_pid:-none} analyzer=${analyzer_pid:-none} broker=${broker_pid:-none} artifacts=${artifact_receiver_pid:-none} recorder=${recorder_pid:-none} backend=${ui_pid:-none}" >&2
  # A signal can arrive after a helper starts but before its PID is saved. The
  # job table already holds that helper, so stop every unrecorded job as well.
  for job_pid in $(jobs -p); do
    case " ${brave_pid} ${analyzer_pid} ${broker_pid} ${artifact_receiver_pid} ${recorder_pid} ${ui_pid} " in
      *" ${job_pid} "*) ;;
      *) unrecorded+=("${job_pid}") ;;
    esac
  done
  # The browser stops first and is waited for, then the rest. The broker reads
  # the browser's connection until the browser closes it, so the browser's last
  # records and its stream end records reach the store only if the broker is
  # still reading when the browser sends them. A broker and a receiver that are
  # signalled together with the browser stop before they arrive.
  if [[ -n "${brave_pid}" ]]; then
    stop_processes "${browser_stop_grace}" "${brave_pid}"
    brave_pid=""
  fi
  # The next session may open the profile now (shields-lists.sh).
  if declare -F release_profile >/dev/null; then
    release_profile
  fi
  stop_processes 5 "${broker_pid}" "${artifact_receiver_pid}" \
    ${unrecorded[@]+"${unrecorded[@]}"}
  artifact_receiver_pid=""
  # The analyzer hears of the stop once nothing writes the stores any more: it
  # analyzes what came since its last look, and then ends. A backend that an
  # open UI keeps from ending shares its grace.
  stop_processes 5 "${analyzer_pid}" "${ui_pid}"
  # The recorder outlives the browser on purpose: the page threads store into
  # its rings until they are gone, and it seals what is left.
  finish_recording
  if [[ -n "${recording_summary}" ]]; then
    echo "${recording_summary}" >&2
  fi
  if [[ -S "${recorder_socket_path}" ]]; then
    rm -f "${recorder_socket_path}"
  fi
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
