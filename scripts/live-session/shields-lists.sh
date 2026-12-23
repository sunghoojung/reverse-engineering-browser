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
# The catalog that tells Brave which lists there are. Without it Brave compiles
# none of them.
readonly shields_list_catalog=gkboaolpopklhgplhaaiboijnklogmbc
# off, or loading until Brave compiled the lists: loaded, or not_confirmed.
shields_lists_state=off
shields_lists_version=""
shields_lists_sha256=""
shields_lists_count=0
# The filters of the profile's own that apply beside the lists: only how many,
# because their text can name the sites a person visits.
shields_custom_filters=0
shields_subscribed_lists=0
shields_lists_problem=""

# One launch at a time holds a profile. The claim is a symlink
# <profile>/.origin-trace-launch to its launcher's PID and start time. A launch
# reads it and takes it as one step, under a lock of the kernel on the file
# beside it, so no two launches ever find a profile free, or its launcher gone,
# at once. The lock of a launch that dies there ends with it. That file stays:
# removed, two launches could each lock one of the same name.
readonly profile_claim="${profile_path}/.origin-trace-launch"
# A PID is reused once its process exits, so a launcher is its PID and start
# time, read in one locale and zone whatever each launch was started in.
launcher_identity() {
  local started
  started="$(LC_ALL=C TZ=UTC0 /bin/ps -o lstart= -p "$1" 2>/dev/null)" || return 1
  printf '%s@%s\n' "$1" "${started}"
}
claim_profile() {
  local own holder path cause status
  local deadline=$((SECONDS + profile_release_wait_seconds - ${profile_waited_seconds:-0}))
  local fresh="start with a fresh profile (Fresh profile in New Live Session…, or REB_FRESH_PROFILE=1)"
  own="$(launcher_identity "$$")" || return 1
  while :; do
    # ln would make its link inside a folder of the claim's name, and a link in
    # place of the lock would name a file outside the profile.
    path=""
    if [[ -e "${profile_claim}" && ! -L "${profile_claim}" ]]; then
      path="${profile_claim}"
    elif [[ -L "${profile_claim}.lock" || ( -e "${profile_claim}.lock" && ! -f "${profile_claim}.lock" ) ]]; then
      path="${profile_claim}.lock"
    fi
    if [[ -n "${path}" ]]; then
      fail_live_session 1 "${path} was not made by a live session, so this one could not reserve the browser profile. Move it away, or ${fresh}."
    fi
    { exec 8>>"${profile_claim}.lock"; } 2>/dev/null || return 1
    status=0
    holder=""
    cause="$("${vm_analyzer}" --lock-descriptor 8 2>&1)" || status=$?
    if ((status == 0)); then
      holder="$(readlink "${profile_claim}" 2>/dev/null)" || holder=""
      if ! [[ "${holder}" =~ ^([1-9][0-9]*)@ ]] ||
         [[ "$(launcher_identity "${BASH_REMATCH[1]}")" != "${holder}" ]]; then
        ln -sfn "${own}" "${profile_claim}" 2>/dev/null || status=1
        exec 8>&-
        return "${status}"
      fi
    fi
    exec 8>&-
    # 75: another launch is at this step.
    if ((status != 0 && status != 75)); then
      fail_live_session 1 "Could not lock ${profile_claim}.lock (${cause:-status ${status}}), so this session could not reserve the browser profile. Keep the profile on a disk of this Mac, or ${fresh}."
    fi
    if ((SECONDS >= deadline)) || start_is_late; then
      fail_live_session 1 "Another live session${holder:+ (PID ${holder%%@*})} uses the browser profile ${profile_path}, so this one could not open it. End that session, or ${fresh}."
    fi
    sleep 0.1 &
    wait "$!"
  done
}
release_profile() {
  if [[ "$(readlink "${profile_claim}" 2>/dev/null)" == "$$@"* ]]; then
    rm -f "${profile_claim}" || true
  fi
}

# Remove a file or folder of the profile, one without write permission too. A
# link is removed itself, never what it names.
remove_from_profile() {
  rm -rf "$1" 2>/dev/null && return
  [[ ! -L "$1" ]] && chmod -R u+rwX "$1" && rm -rf "$1"
}

# Forget every list an earlier session left. Brave keeps compiled lists in
# <profile>/adblock_cache and loads them at startup whatever its switches say,
# so a session without lists would block by the last session's. A failure leaves
# its cause in shields_lists_problem.
readonly shields_lists_installed="${profile_path}/origin-trace-shields-lists"
clear_shields_lists() {
  local identifier path
  for path in "${profile_path}"/*/adblock_cache; do
    [[ -e "${path}" || -L "${path}" ]] || continue
    if [[ -L "${path%/adblock_cache}" ]]; then
      shields_lists_problem="${path%/adblock_cache} is a link, and the launcher removes nothing outside the profile. Remove ${path} yourself"
      return 1
    fi
    shields_lists_problem="${path} could not be removed. Check its permissions"
    remove_from_profile "${path}" || return 1
  done
  # What a stopped launch had copied so far. Brave never reads it, and a copy
  # that outlived its launcher may still be writing into it, so a failure here
  # stops nothing: the next launch removes what is left.
  for path in "${profile_path}"/.origin-trace-lists.*; do
    [[ -e "${path}" || -L "${path}" ]] || continue
    remove_from_profile "${path}" 2>/dev/null ||
      echo "Live session: ${path} could not be removed yet. Brave does not read it." >&2
  done
  if [[ -L "${shields_lists_installed}" || ( -e "${shields_lists_installed}" && ! -f "${shields_lists_installed}" ) ]]; then
    shields_lists_problem="${shields_lists_installed} is not the file a live session wrote, so the lists in the profile are not known. Move it away"
    return 1
  fi
  if [[ -f "${shields_lists_installed}" ]]; then
    # The last line counts without its newline too.
    while IFS= read -r identifier || [[ -n "${identifier}" ]]; do
      if [[ "${identifier}" =~ ^[a-p]{32}$ ]]; then
        shields_lists_problem="${profile_path}/${identifier} could not be removed. Check its permissions"
        remove_from_profile "${profile_path:?}/${identifier}" || return 1
      fi
    done < "${shields_lists_installed}"
    shields_lists_problem="${shields_lists_installed} could not be removed. Check the permissions of the profile"
    rm -f "${shields_lists_installed}" || return 1
  fi
  shields_lists_problem=""
}

# Put the prepared lists in the profile, as its only version of each: Brave
# reads the newest it finds, which would not be the one this session names. They
# are copied whole before the first is moved into place.
install_shields_lists() {
  local source="$1" staged manifest folder identifier
  # Brave would compile the lists outside the profile, where no later session
  # removes them.
  [[ ! -L "${profile_path}/Default" ]] || return 1
  # A new folder each time, whatever an earlier launch with this PID left.
  staged="$(mktemp -d "${profile_path}/.origin-trace-lists.XXXXXX")" || return 1
  for manifest in "${source}"/*/*/manifest.json; do
    [[ -f "${manifest}" ]] || continue
    folder="${manifest%/manifest.json}"
    identifier="${folder%/*}"
    identifier="${identifier##*/}"
    [[ "${identifier}" =~ ^[a-p]{32}$ ]] || continue
    mkdir -p "${staged}/${identifier}" || return 1
    # In the background, so the traps can stop it: a launcher that ends while
    # this runs must not leave it writing into the profile.
    cp -R "${folder}" "${staged}/${identifier}/" &
    wait_for_start_job "$!" "copying the filter lists" || return 1
  done
  # A prepared folder may be read-only; its copy has to move and be removed.
  chmod -R u+rwX "${staged}" || return 1
  # Written before the first move, so a stopped launch leaves nothing unnamed.
  (cd "${staged}" && printf '%s\n' *) > "${shields_lists_installed}" || return 1
  for folder in "${staged}"/*; do
    remove_from_profile "${profile_path:?}/${folder##*/}" && mv "${folder}" "${profile_path}/" || return 1
    shields_lists_count=$((shields_lists_count + 1))
  done
  rmdir "${staged}"
}

# The one prepared version of component $2 of folder $1, or nothing when the
# folder does not hold exactly one with a manifest and the file $3.
prepared_component() {
  local files=("$1/$2"/*/"$3") version
  [[ ${#files[@]} == 1 && -s "${files[0]}" && -s "${files[0]%/*}/manifest.json" ]] || return 1
  version="${files[0]%/*}"
  version="${version##*/}"
  [[ "${version}" =~ ^[0-9]+(\.[0-9]+){0,3}$ ]] || return 1
  printf '%s\n' "${version}"
}

if [[ -n "${brave_components}" ]] &&
   ! prepared_component "${brave_components}" "${shields_list_catalog}" list_catalog.json >/dev/null; then
  fail_live_session 2 "REB_BRAVE_COMPONENTS ${brave_components} does not hold Brave's catalog of filter lists (${shields_list_catalog}/<version>/list_catalog.json beside its manifest.json, one version), so Brave would load none of them. Prepare the folder again, or leave the setting out."
fi
if [[ -n "${brave_components}" ]] &&
   ! prepared_component "${brave_components}" "${shields_default_list}" list.txt >/dev/null; then
  fail_live_session 2 "REB_BRAVE_COMPONENTS ${brave_components} does not hold Brave's default filter list (${shields_default_list}/<version>/list.txt beside its manifest.json, one version), so Shields would block nothing with it. Prepare the folder again, or leave the setting out."
fi
trap_preflight_signals
if ! claim_profile; then
  fail_live_session 1 "Could not write to the browser profile ${profile_path}. Check its permissions and free disk space."
fi
# The profile was free a moment ago; a launch that has just finished may hold it now.
if profile_holder_pid="$(profile_holder)"; then
  release_profile
  fail_live_session 1 "The browser profile ${profile_path} is in use by a running Brave (PID ${profile_holder_pid}), so this session could not open it. End the session that uses it or quit that Brave, or start with a fresh profile (Fresh profile in New Live Session…, or REB_FRESH_PROFILE=1)."
fi
# Brave says that it compiled lists, never which it left out, and with its default
# list off or its blocking off it would still report the others.
if [[ -n "${brave_components}" ]]; then
  if ! shields_answer="$("${vm_analyzer}" --check-filter-lists "${brave_components}" \
       --filter-profile "${profile_path}" 2>&1)"; then
    release_profile
    fail_live_session 2 "${shields_answer//$'\n'/ }"
  fi
  read -r shields_custom_filters shields_subscribed_lists <<<"${shields_answer}"
fi
start_took "waiting for the browser profile"
if ! clear_shields_lists; then
  release_profile
  fail_live_session 1 "Could not remove the filter lists of an earlier session from the browser profile, so Shields could still block by them: ${shields_lists_problem}, or start with a fresh profile (Fresh profile in New Live Session…, or REB_FRESH_PROFILE=1)."
fi
if [[ -n "${brave_components}" ]]; then
  if ! install_shields_lists "${brave_components}" ||
     ! shields_lists_version="$(prepared_component "${profile_path}" "${shields_default_list}" list.txt)"; then
    release_profile
    fail_live_session 1 "Could not copy the filter lists in ${brave_components} into the browser profile ${profile_path}. Check free disk space and that its Default folder is not a link, or start without REB_BRAVE_COMPONENTS."
  fi
  shields_lists_sha256="$(shasum -a 256 -- "${profile_path}/${shields_default_list}/${shields_lists_version}/list.txt" | cut -d ' ' -f 1)"
  shields_lists_state=loading
fi
trap - TERM INT
start_took "copying the filter lists"
readonly shields_lists_version shields_lists_sha256 shields_lists_count
readonly shields_custom_filters shields_subscribed_lists
