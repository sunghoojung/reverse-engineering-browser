#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR

set -euo pipefail
umask 077
# Every wait of the start measures from here, whatever a caller exported.
SECONDS=0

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

# The physical path of a file, every symbolic link followed. The launcher finds
# its parts from its own physical path, and starts Brave from Brave's.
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

# The launcher is this file and the parts it sources below, in order, which
# run as one shell: each part sees the variables, functions and traps of the
# parts before it. They ship in live-session/ beside this file (scripts/ in a
# checkout, Contents/Resources/ in Origin Trace.app) and are found from its
# physical path, never the caller's working directory. A copy without them,
# such as a lone REB_LIVE_SESSION_SCRIPT, stops here before anything starts.
if ! live_session_launcher="$(resolve_physical_path "${BASH_SOURCE[0]}")"; then
  fail_live_session 1 "Could not resolve the path of the live session launcher ${BASH_SOURCE[0]}."
fi
readonly live_session_launcher
readonly live_session_parts="${live_session_launcher%/*}/live-session"
for live_session_part in options preflight shields-lists configuration cleanup helpers browser summary session-end; do
  if [[ ! -f "${live_session_parts}/${live_session_part}.sh" || ! -r "${live_session_parts}/${live_session_part}.sh" ]]; then
    fail_live_session 1 "The live session launcher ${live_session_launcher} is missing its part live-session/${live_session_part}.sh, which must sit beside it as in scripts/ of a checkout or Contents/Resources/ of Origin Trace.app. Copy the launcher together with its live-session folder."
  fi
done

# Settings from the environment, their defaults and validation.
# shellcheck source=live-session/options.sh
source "${live_session_parts}/options.sh"
# The session folder, Brave, its profile and V8 flags, before any helper.
# shellcheck source=live-session/preflight.sh
source "${live_session_parts}/preflight.sh"
# The filter lists of Shields in the profile, or none.
# shellcheck source=live-session/shields-lists.sh
source "${live_session_parts}/shields-lists.sh"
# The effective capture configuration, stored beside the evidence before any
# child starts.
# shellcheck source=live-session/configuration.sh
source "${live_session_parts}/configuration.sh"
# Owned child processes and the cleanup that stops them.
# shellcheck source=live-session/cleanup.sh
source "${live_session_parts}/cleanup.sh"
# The broker, artifact receiver, VM analyzer loop and evidence backend.
# shellcheck source=live-session/helpers.sh
source "${live_session_parts}/helpers.sh"
# Brave, the capture provenance and the Origin Trace window.
# shellcheck source=live-session/browser.sh
source "${live_session_parts}/browser.sh"
# The session summary.
# shellcheck source=live-session/summary.sh
source "${live_session_parts}/summary.sh"
# The wait for the session to end and the cause it reports.
# shellcheck source=live-session/session-end.sh
source "${live_session_parts}/session-end.sh"
