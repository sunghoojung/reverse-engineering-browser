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
