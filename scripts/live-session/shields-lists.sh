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
shields_lists_problem=""

# One launch at a time holds a profile. A claim is a symlink
# <profile>/.origin-trace-launch.<number> to its launcher's PID and start time,
# and the highest number is the one in force. Only one launch can make a number,
# and one is taken over only by making the next, so two launches cannot both
# take over a dead one. Cleanup gives a claim up once this session's Brave is
# gone, by pointing it at nothing: removing it would let a number be made twice.
readonly profile_claim="${profile_path}/.origin-trace-launch"
profile_claim_path=""
# A PID is reused once its process exits, so a launcher is its PID and start
# time, read in one locale and zone whatever each launch was started in.
launcher_identity() {
  local started
  started="$(LC_ALL=C TZ=UTC0 /bin/ps -o lstart= -p "$1" 2>/dev/null)" || return 1
  printf '%s@%s\n' "$1" "${started}"
}
# The highest number of a claim in the profile, or 0.
highest_claim() {
  local claim number highest=0
  for claim in "${profile_claim}".*; do
    number="${claim##*.}"
    if [[ "${number}" =~ ^[1-9][0-9]{0,17}$ ]] && ((number > highest)) &&
       [[ -e "${claim}" || -L "${claim}" ]]; then
      highest="${number}"
    fi
  done
  printf '%s\n' "${highest}"
}
claim_profile() {
  local own top claim holder tries=0 older
  local deadline=$((SECONDS + profile_release_wait_seconds - ${profile_waited_seconds:-0}))
  own="$(launcher_identity "$$")" || return 1
  while :; do
    # More failures than launches could cause: the profile takes no new file.
    ((++tries <= 50)) || return 1
    top="$(highest_claim)"
    if ((top > 0)); then
      claim="${profile_claim}.${top}"
      if [[ -e "${claim}" && ! -L "${claim}" ]]; then
        fail_live_session 1 "${claim} is not a link a live session made, so this one could not reserve the browser profile. Move it away, or start with a fresh profile (Fresh profile in New Live Session…, or REB_FRESH_PROFILE=1)."
      fi
      holder="$(readlink "${claim}" 2>/dev/null)" || continue
      if [[ "${holder}" =~ ^([1-9][0-9]*)@ ]] &&
         [[ "$(launcher_identity "${BASH_REMATCH[1]}")" == "${holder}" ]]; then
        if ((SECONDS >= deadline)); then
          fail_live_session 1 "Another live session (PID ${holder%%@*}) uses the browser profile ${profile_path}, so this one could not open it. End that session, or start with a fresh profile (Fresh profile in New Live Session…, or REB_FRESH_PROFILE=1)."
        fi
        tries=0
        sleep 0.1 &
        wait "$!"
        continue
      fi
    fi
    claim="${profile_claim}.$((top + 1))"
    ln -sn "${own}" "${claim}" 2>/dev/null || continue
    # A launch that read the profile long ago can make a number that was
    # removed since: a higher one says so.
    if (($(highest_claim) > top + 1)); then
      rm -f "${claim}"
      continue
    fi
    profile_claim_path="${claim}"
    for older in "${profile_claim}".*; do
      if [[ -L "${older}" && "${older##*.}" =~ ^[1-9][0-9]{0,17}$ ]] && ((${older##*.} < top + 1)); then
        rm -f "${older}"
      fi
    done
    return 0
  done
}
release_profile() {
  local released="${profile_path}/.origin-trace-released.$$"
  if [[ -n "${profile_claim_path}" &&
        "$(readlink "${profile_claim_path}" 2>/dev/null)" == "$$@"* ]]; then
    ln -sfn free "${released}" 2>/dev/null && mv -f "${released}" "${profile_claim_path}"
  fi
  profile_claim_path=""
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
    wait "$!" || return 1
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
# Brave compiles none of a list its catalog does not enable, and would still
# report the others as compiled.
if [[ -n "${brave_components}" ]]; then
  shields_catalog_version="$(prepared_component "${brave_components}" "${shields_list_catalog}" list_catalog.json)"
  if ! "${vm_analyzer}" --check-filter-catalog \
       "${brave_components}/${shields_list_catalog}/${shields_catalog_version}/list_catalog.json" \
       --filter-list "${shields_default_list}" >/dev/null 2>&1; then
    fail_live_session 2 "REB_BRAVE_COMPONENTS ${brave_components} holds a catalog that does not enable Brave's default filter list (${shields_default_list}), so Shields would block nothing by it. Prepare the folder again, or leave the setting out."
  fi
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
readonly shields_lists_version shields_lists_sha256 shields_lists_count
