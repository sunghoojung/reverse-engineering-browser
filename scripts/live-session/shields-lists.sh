# shellcheck shell=bash disable=SC2034,SC2154
# Part of the live session launcher: scripts/run-live-session.sh sources it
# after preflight.sh, in the same shell, and it is not run on its own. Variables
# cross parts, so make lint checks them on the launcher with every part inlined
# (tools/live-session-launcher.mjs).
#
# The filter lists of Shields. Brave's update server refuses a build without
# Brave's service key, so the research browser has none of its own.
# REB_BRAVE_COMPONENTS names a folder of them for one session; without it the
# session runs without lists, on a used profile too
# (docs/development/brave-filter-lists.md).

# Brave's default ad and tracker list. Without it Shields blocks next to nothing.
readonly shields_default_list=iodkpdagapdfkphljnddpjlldadblomo
# off, or loading until Brave compiled the lists: loaded, or not_confirmed.
shields_lists_state=off
shields_lists_version=""
shields_lists_sha256=""
shields_lists_count=0

# One launch at a time prepares a profile. The claim is a symlink to this
# launcher's PID, which only one launch can make. Cleanup gives it up once this
# session's Brave is gone; a claim whose launcher is gone is removed.
readonly profile_claim="${profile_path}/.origin-trace-launch"
claim_profile() {
  local holder stale="${profile_claim}.$$" tries=0
  local deadline=$((SECONDS + profile_release_wait_seconds))
  until ln -s "$$" "${profile_claim}" 2>/dev/null; do
    # More failures than launches could cause: the profile takes no new file.
    ((++tries <= 50)) || return 1
    holder="$(readlink "${profile_claim}" 2>/dev/null)" || continue
    if [[ "${holder}" =~ ^[1-9][0-9]*$ ]] &&
       /bin/ps -ww -o command= -p "${holder}" 2>/dev/null | grep -q -F -e run-live-session; then
      if ((SECONDS >= deadline)); then
        fail_live_session 1 "Another live session (PID ${holder}) uses the browser profile ${profile_path}, so this one could not open it. End that session, or start with a fresh profile (Fresh profile in New Live Session…, or REB_FRESH_PROFILE=1)."
      fi
      tries=0
      sleep 0.1 &
      wait "$!"
      continue
    fi
    # Renamed first, so two launches cannot both remove it: the second would
    # take the claim the first has just made.
    if mv -n "${profile_claim}" "${stale}" 2>/dev/null; then
      if [[ "$(readlink "${stale}" 2>/dev/null)" != "${holder}" ]]; then
        mv -n "${stale}" "${profile_claim}" 2>/dev/null || true
      fi
      rm -f "${stale}"
    fi
  done
}
release_profile() {
  if [[ "$(readlink "${profile_claim}" 2>/dev/null)" == "$$" ]]; then
    rm -f "${profile_claim}"
  fi
}

# Forget every list an earlier session left. Brave keeps compiled lists in
# <profile>/adblock_cache and loads them at startup whatever its switches say,
# so a session without lists would block by the last session's.
readonly shields_lists_installed="${profile_path}/origin-trace-shields-lists"
clear_shields_lists() {
  local identifier
  rm -rf "${profile_path}"/*/adblock_cache "${profile_path}"/.origin-trace-lists.* || return 1
  if [[ -f "${shields_lists_installed}" ]]; then
    while IFS= read -r identifier; do
      if [[ "${identifier}" =~ ^[a-p]{32}$ ]]; then
        rm -rf "${profile_path:?}/${identifier}" || return 1
      fi
    done < "${shields_lists_installed}"
    rm -f "${shields_lists_installed}" || return 1
  fi
}

# Put the prepared lists in the profile, as its only version of each: Brave
# reads the newest it finds, which would not be the one this session names. They
# are copied whole before the first is moved into place.
install_shields_lists() {
  local source="$1" staged="${profile_path}/.origin-trace-lists.$$" manifest folder identifier
  mkdir -p "${staged}" || return 1
  for manifest in "${source}"/*/*/manifest.json; do
    [[ -f "${manifest}" ]] || continue
    folder="${manifest%/manifest.json}"
    identifier="${folder%/*}"
    identifier="${identifier##*/}"
    [[ "${identifier}" =~ ^[a-p]{32}$ ]] || continue
    mkdir -p "${staged}/${identifier}" && cp -R "${folder}" "${staged}/${identifier}/" || return 1
  done
  # Written before the first move, so a stopped launch leaves nothing unnamed.
  (cd "${staged}" && printf '%s\n' *) > "${shields_lists_installed}" || return 1
  for folder in "${staged}"/*; do
    rm -rf "${profile_path:?}/${folder##*/}" && mv "${folder}" "${profile_path}/" || return 1
    shields_lists_count=$((shields_lists_count + 1))
  done
  rmdir "${staged}"
}

# The one prepared version of the default list, or nothing when the folder does
# not hold exactly one that can be read.
prepared_default_list() {
  local lists=("$1/${shields_default_list}"/*/list.txt) version
  [[ ${#lists[@]} == 1 && -s "${lists[0]}" && -s "${lists[0]%/list.txt}/manifest.json" ]] || return 1
  version="${lists[0]%/list.txt}"
  version="${version##*/}"
  [[ "${version}" =~ ^[0-9]+(\.[0-9]+){0,3}$ ]] || return 1
  printf '%s\n' "${version}"
}

if [[ -n "${brave_components}" ]] && ! prepared_default_list "${brave_components}" >/dev/null; then
  fail_live_session 2 "REB_BRAVE_COMPONENTS ${brave_components} does not hold Brave's default filter list (${shields_default_list}/<version>/list.txt beside its manifest.json, one version), so Shields would block nothing with it. Prepare the folder again, or leave the setting out."
fi
trap_preflight_signals
if ! claim_profile; then
  fail_live_session 1 "Could not write to the browser profile ${profile_path}. Check its permissions and free disk space."
fi
trap - TERM INT
# The profile was free a moment ago; a launch that has just finished may hold it now.
if profile_holder_pid="$(profile_holder)"; then
  release_profile
  fail_live_session 1 "The browser profile ${profile_path} is in use by a running Brave (PID ${profile_holder_pid}), so this session could not open it. End the session that uses it or quit that Brave, or start with a fresh profile (Fresh profile in New Live Session…, or REB_FRESH_PROFILE=1)."
fi
if ! clear_shields_lists; then
  release_profile
  fail_live_session 1 "Could not remove the compiled filter lists of an earlier session from the browser profile ${profile_path}, so Shields would still block by them."
fi
if [[ -n "${brave_components}" ]]; then
  if ! install_shields_lists "${brave_components}" ||
     ! shields_lists_version="$(prepared_default_list "${profile_path}")"; then
    release_profile
    fail_live_session 1 "Could not copy the filter lists in ${brave_components} into the browser profile ${profile_path}. Check free disk space, or start without REB_BRAVE_COMPONENTS."
  fi
  shields_lists_sha256="$(shasum -a 256 -- "${profile_path}/${shields_default_list}/${shields_lists_version}/list.txt" | cut -d ' ' -f 1)"
  shields_lists_state=loading
fi
readonly shields_lists_version shields_lists_sha256 shields_lists_count
