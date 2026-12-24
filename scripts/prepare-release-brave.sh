#!/usr/bin/env bash

set -euo pipefail

repository_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
readonly repository_root
cd "${repository_root}"

# --check-pin stops after the pin and browser-input checks, before any
# platform, network or filesystem work, so a release workflow can refuse a
# stale pin before it spends a build on it.
#
# --replay-program fetches only the replay program of the pinned browser, into
# build/reb-replay, where a backend of this checkout finds it. It is for a
# source checkout used with the released browser (make replay-program), so it
# asks nothing of this source's browser inputs.
check_pin_only=false
replay_program_only=false
case "${1:-}" in
  "") ;;
  --check-pin) check_pin_only=true ;;
  --replay-program) replay_program_only=true ;;
  *)
    echo "usage: prepare-release-brave.sh [--check-pin | --replay-program]" >&2
    exit 2
    ;;
esac
readonly check_pin_only replay_program_only

# BEGIN reviewed paired browser pin
# One reviewed unit: the browser ZIP paired with this release, its provenance,
# where both are hosted, and the commit whose browser inputs built them. The ZIP
# may come from an earlier release when the browser inputs have not changed
# since its build commit; its name keeps the release it was built for. Replace
# every PLACEHOLDER before release. tools/write-release-pair.py reads this block
# too. replay_sha256 is of the browser's replay program,
# reb-replay-vX.Y.Z-macos-arm64.zip on the same prerelease, or none for a
# browser published without one, as v0.6.1 and every one before it.
readonly brave_name=Brave-Browser-Development-v0.6.2-macos-arm64
readonly source_url=https://github.com/sunghoojung/reverse-engineering-browser/releases/download/brave-0.6.2-a10ba3c
readonly brave_sha256=268ba0a5923fc3b5776c77daac9130e42c7ce84e7cc0345ddc515cc606cf946c
readonly provenance_sha256=3a626c259e1bc8335103c3929ec292de80ff852101da5fffe3a2f8d20b937c5f
readonly replay_sha256=5a93a9d04676754ceeeaedbee9d1698a3bb807baee20f3375be0a0d324462264
readonly build_source=a10ba3c09b9bed84d0708a1e0656bc497db134ee
# END reviewed paired browser pin

readonly plist=apps/research-ui/macos/Info.plist
read_plist() {
  python3 -I -c 'import plistlib, sys
print(plistlib.load(open(sys.argv[1], "rb")).get(sys.argv[2], ""))' "${plist}" "$1"
}
version="$(read_plist CFBundleShortVersionString)"
readonly version

# Validate the whole pin before any platform, network or filesystem work, so an
# unfinished release fails the same way everywhere.
unfinished=()
# The browser must have been built for this version or an earlier one.
brave_version=""
if [[ "${brave_name}" =~ ^Brave-Browser-Development-v([0-9]+\.[0-9]+\.[0-9]+)-macos-arm64$ ]]; then
  brave_version="${BASH_REMATCH[1]}"
fi
if [[ -z "${brave_version}" ||
      "$(printf '%s\n' "${brave_version}" "${version}" | sort -t. -k1,1n -k2,2n -k3,3n | tail -1)" != "${version}" ]]; then
  unfinished+=("brave_name (must name Info.plist version ${version} or an earlier release)")
fi
[[ "${source_url}" =~ ^https://github\.com/sunghoojung/reverse-engineering-browser/releases/download/[A-Za-z0-9._-]+$ ]] ||
  unfinished+=(source_url)
[[ "${brave_sha256}" =~ ^[0-9a-f]{64}$ ]] || unfinished+=(brave_sha256)
[[ "${provenance_sha256}" =~ ^[0-9a-f]{64}$ ]] || unfinished+=(provenance_sha256)
[[ "${replay_sha256}" =~ ^([0-9a-f]{64}|none)$ ]] || unfinished+=("replay_sha256 (a SHA-256, or none)")
[[ "${build_source}" =~ ^[0-9a-f]{40}$ ]] || unfinished+=(build_source)
if ((${#unfinished[@]})); then
  echo "The paired browser pin is unfinished. Fill these reviewed values:" >&2
  printf '  %s\n' "${unfinished[@]}" >&2
  exit 1
fi

readonly replay_name="reb-replay-v${brave_version}-macos-arm64"
require_apple_silicon() {
  if [[ "$(uname -s)" != Darwin || "$(uname -m)" != arm64 ]]; then
    echo "The paired Brave artifact requires an arm64 macOS runner." >&2
    exit 1
  fi
}
# Downloads one asset of the prerelease and checks it against its pin.
fetch() {
  local name="$1"
  local sha256="$2"
  local folder="$3"
  curl --fail --location --silent --show-error --retry 3 "${source_url}/${name}" -o "${folder}/${name}"
  (cd "${folder}" && printf '%s  %s\n' "${sha256}" "${name}" | shasum -a 256 --check)
}

if [[ "${replay_program_only}" == true ]]; then
  require_apple_silicon
  if [[ "${replay_sha256}" == none ]]; then
    echo "The v${brave_version} browser was published without a replay program." >&2
    echo "docs/product/vm-states-v1.md, Setting it up, says how to use one you built." >&2
    exit 1
  fi
  readonly installed=build/reb-replay
  # Only an intact earlier download is replaced. Anything else there is yours.
  if [[ -e "${installed}" || -L "${installed}" ]] &&
     ! python3 tools/replay_package.py check "${installed}" >/dev/null 2>&1; then
    echo "Refusing to replace ${installed}: it is not a replay program this command put there. Move it away first." >&2
    exit 1
  fi
  mkdir -p build
  staging="$(mktemp -d build/reb-replay.partial.XXXXXX)"
  readonly staging
  trap 'rm -rf "${staging}"' EXIT
  fetch "${brave_name}.provenance.json" "${provenance_sha256}" "${staging}"
  fetch "${replay_name}.zip" "${replay_sha256}" "${staging}"
  python3 tools/replay_package.py unpack "${staging}/${replay_name}.zip" \
    --into "${staging}/unpacked" --browser "${staging}/${brave_name}.provenance.json"
  rm -rf "${installed}"
  mv "${staging}/unpacked/reb-replay" "${installed}"
  echo "Installed ${installed}. Start the backend again so that it looks there."
  exit 0
fi

# Reuse the published browser bytes only while every input the Brave build
# reads still matches the commit that built them: the pins, overlays and
# patches under browser/, the scripts that bootstrap, synchronize, build and
# package it, and the patch-stack helpers those scripts import to plan, apply
# and record the overlay and patches. The build reads nothing under include,
# src, protocol or services: overlay GN targets depend only on Chromium and
# overlay targets, and overlay sources include only Chromium and overlay
# headers. A change there therefore keeps the pair. Whether this browser still
# speaks the contracts those consumers read is checked by make check, whose
# native capture checks compile the overlay sources against include and src
# (tools/check-native-probe-admission.sh and its neighbours), and by the
# release's live acceptance of the pair.
readonly browser_inputs=(
  browser
  scripts/bootstrap-brave.sh scripts/brave-toolchain.sh
  scripts/build-brave-distribution.sh scripts/build-integrated-brave.sh
  scripts/package-brave-distribution.sh scripts/sync-browser-integration.sh
  tools/brave_carry.py tools/brave_patch_advance.py tools/brave_patch_contract.py
  tools/check-integrated-brave-state.py
)
if ! git cat-file -e "${build_source}^{commit}" 2>/dev/null; then
  echo "Browser build commit ${build_source} is not in this checkout's history." >&2
  exit 1
fi
if ! git diff --exit-code "${build_source}" -- "${browser_inputs[@]}"; then
  echo "Browser inputs changed since ${build_source} built ${brave_name}; build, package and pin a new browser." >&2
  exit 1
fi
if [[ "${check_pin_only}" == true ]]; then
  echo "The paired browser pin matches this source's browser inputs."
  exit 0
fi

require_apple_silicon

readonly release_root=build/release-pair
# The pin this directory was prepared from. A rerun reuses only a directory
# prepared from the same pin, after verifying it again.
readonly prepared_record="${release_root}/prepared-brave-pin.txt"
prepared_pin="$(printf '%s\n' "${brave_name}" "${source_url}" "${brave_sha256}" \
  "${provenance_sha256}" "${replay_sha256}" "${build_source}")"
readonly prepared_pin

verify_prepared_brave() {
  local root="$1"
  local app="${root}/extracted/Brave Browser Development.app"
  local cdhash
  local recorded_cdhash
  (
    cd "${root}/source"
    printf '%s  %s\n' \
      "${brave_sha256}" "${brave_name}.zip" \
      "${provenance_sha256}" "${brave_name}.provenance.json" |
      shasum -a 256 --check
  )
  codesign --verify --deep --strict "${app}"
  # The digest-pinned provenance records the packaged app's code signature, so a
  # matching CDHash ties the extracted bundle to that exact recorded build.
  cdhash="$(codesign -dvvv "${app}" 2>&1 | sed -n 's/^CDHash=//p')"
  recorded_cdhash="$(python3 -I -c 'import json, sys
print(json.load(open(sys.argv[1]))["app_cdhash"])' \
    "${root}/source/${brave_name}.provenance.json")"
  if [[ "${cdhash}" != "${recorded_cdhash}" ]]; then
    echo "Extracted Brave CDHash ${cdhash:-<none>} differs from its provenance (${recorded_cdhash})." >&2
    exit 1
  fi
  "${app}/Contents/MacOS/Brave Browser Development" --version
  if [[ "${replay_sha256}" != none ]]; then
    (cd "${root}/source" && printf '%s  %s\n' "${replay_sha256}" "${replay_name}.zip" | shasum -a 256 --check)
    python3 tools/replay_package.py check "${root}/replay/reb-replay" \
      --browser "${root}/source/${brave_name}.provenance.json"
  fi
}

if [[ -e "${release_root}" ]]; then
  if [[ -f "${prepared_record}" && ! -L "${prepared_record}" &&
        "$(cat "${prepared_record}")" == "${prepared_pin}" ]]; then
    verify_prepared_brave "${release_root}"
    echo "Reused ${release_root}, prepared from this browser pin."
    exit 0
  fi
  echo "Refusing to overwrite ${release_root}: it was not prepared from this browser pin." >&2
  echo "Preserve anything you need from it, then remove it to prepare again." >&2
  exit 1
fi
# Work in a private directory and publish it by rename, so a failed or
# interrupted run leaves nothing that blocks the next one.
mkdir -p build
staging="$(mktemp -d build/release-pair.partial.XXXXXX)"
readonly staging
trap 'rm -rf "${staging}"' EXIT
mkdir -p "${staging}/source"
fetch "${brave_name}.zip" "${brave_sha256}" "${staging}/source"
fetch "${brave_name}.provenance.json" "${provenance_sha256}" "${staging}/source"
ditto -x -k "${staging}/source/${brave_name}.zip" "${staging}/extracted"
# The application build puts this folder into the bundle (REB_APP_REPLAY_PROGRAM).
if [[ "${replay_sha256}" != none ]]; then
  fetch "${replay_name}.zip" "${replay_sha256}" "${staging}/source"
  python3 tools/replay_package.py unpack "${staging}/source/${replay_name}.zip" \
    --into "${staging}/replay" --browser "${staging}/source/${brave_name}.provenance.json"
fi
verify_prepared_brave "${staging}"
printf '%s\n' "${prepared_pin}" >"${staging}/prepared-brave-pin.txt"
mv "${staging}" "${release_root}"
trap - EXIT
