#!/usr/bin/env bash

set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly script_dir
repository_root="$(cd "${script_dir}/.." && pwd)"
readonly repository_root

usage() {
  echo "Usage: $0 [--init | --carry PREVIOUS_SOURCE_CHECKOUT]"
  echo "Build the integrated macOS arm64 development browser and Origin Trace companion."
  echo "--init downloads/initializes the pinned Brave, Chromium and V8 checkout first."
  echo "--carry copies the finished workspace of another source checkout to REB_BRAVE_WORKTREE,"
  echo "a new folder with an equally long path, and builds only what this commit changed."
  echo "Requires full Xcode; first/init builds need 150 GiB free (200–250 GiB recommended)."
  echo "A carried build measures what it needs and prints it."
  echo "Does not activate dormant native worker or proxy foundations."
}
initialize=false
previous_checkout=""
case "${1:-}" in
  --help|-h) usage; exit 0 ;;
  --init) initialize=true; shift ;;
  --carry)
    if (($# != 2)) || ! previous_checkout="$(cd "$2" 2>/dev/null && pwd)"; then
      echo "--carry needs the source checkout that built the finished browser." >&2
      exit 2
    fi
    shift 2
    ;;
esac
if (($# != 0)); then
  usage >&2
  exit 2
fi
if [[ "$(uname -s)" != Darwin || "$(uname -m)" != arm64 ]]; then
  echo "This integrated build path requires Apple silicon macOS and full Xcode." >&2
  exit 1
fi
if [[ -z "${DEVELOPER_DIR:-}" && -d /Applications/Xcode.app/Contents/Developer ]]; then
  export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
fi
if ! xcodebuild -version >/dev/null 2>&1 || ! xcodebuild -license check >/dev/null 2>&1; then
  echo "Full Xcode with its license already accepted is required; set DEVELOPER_DIR if needed." >&2
  exit 1
fi
for executable in git make python3 cargo c++; do
  if ! command -v "${executable}" >/dev/null 2>&1; then
    echo "Required tool is missing: ${executable}" >&2
    exit 1
  fi
done
python3 -c 'import sys; sys.exit(0 if sys.version_info >= (3, 8) else "Python 3.8 or newer is required")'
for variable in REB_BRAVE_CORE_REMOTE REB_BRAVE_CORE_REVISION REB_CHROMIUM_REVISION \
  REB_V8_REVISION REB_BRAVE_INTEGRATION_DIRECTORY REB_BRAVE_OUTPUT_DIRECTORY; do
  if [[ -n "${!variable:-}" ]]; then
    echo "Unset ${variable}: this entrypoint uses the tracked pins, integration and Component_arm64 output." >&2
    exit 2
  fi
done
if [[ -n "${REB_BRAVE_JOBS:-}" && ! "${REB_BRAVE_JOBS}" =~ ^[1-9][0-9]*$ ]]; then
  echo "REB_BRAVE_JOBS must be a positive integer." >&2
  exit 2
fi
if [[ -n "${REB_BRAVE_JOBS:-}" ]]; then
  # Pinned Brave consumes --ninja j only for remote Siso builds. Bound the
  # local executor explicitly, preserving other limits and any tighter cap.
  SISO_LIMITS="$(python3 - "${REB_BRAVE_JOBS}" <<'PY'
import os
import sys

limit = int(sys.argv[1])
other = []
for entry in os.environ.get("SISO_LIMITS", "").split(","):
    key, separator, value = entry.partition("=")
    if key.strip() == "local":
        if not separator or not value.strip().isdigit() or int(value) < 1:
            sys.exit("SISO_LIMITS local must be a positive integer")
        limit = min(limit, int(value))
    elif entry.strip():
        other.append(entry)
print(",".join([*other, f"local={limit}"]))
PY
  )"
  export SISO_LIMITS
fi
if [[ -n "${previous_checkout}" && ( -z "${REB_BRAVE_WORKTREE:-}" || -n "${REB_BRAVE_DIRECTORY:-}" ) ]]; then
  echo "For --carry, name the new folder in REB_BRAVE_WORKTREE and leave REB_BRAVE_DIRECTORY unset." >&2
  exit 2
fi
readonly worktree="${REB_BRAVE_WORKTREE:-${repository_root}/browser/worktree}"
readonly brave_directory="${REB_BRAVE_DIRECTORY:-${worktree}/src/brave}"
if [[ "${initialize}" == true && "${brave_directory}" != "${worktree}/src/brave" ]]; then
  echo "For --init, set REB_BRAVE_WORKTREE and leave REB_BRAVE_DIRECTORY unset." >&2
  exit 2
fi
export REB_BRAVE_DIRECTORY="${brave_directory}"
cd "${repository_root}"
echo "Integration commit: $(git rev-parse HEAD)"
if [[ -n "$(git status --porcelain)" ]]; then
  echo "Use a clean integration checkout so the build has a reproducible source identity." >&2
  exit 1
fi
state_arguments=(--repository "${repository_root}" --brave "${brave_directory}"
  --receipt "${repository_root}/build/integrated-brave-state.json")
state_helper=(python3 tools/check-integrated-brave-state.py)
# The copy holds the finished checkout under a new name. Everything below brings
# it to this commit through the same steps and proofs as any other checkout.
if [[ -n "${previous_checkout}" ]]; then
  "${state_helper[@]}" carry "${state_arguments[@]}" --previous-repository "${previous_checkout}" \
    --previous-receipt "${previous_checkout}/build/integrated-brave-state.json"
fi
# One build, sync, bootstrap or patch advancement changes a Brave workspace at a
# time. Steps that change sources inherit this descriptor; build tools do not,
# because a daemon they leave behind (such as a compiler cache server) would
# otherwise keep holding the lock after this wrapper exits.
lock_path="$(python3 tools/brave_patch_contract.py lock-path --brave "${brave_directory}")"
exec 9<"${lock_path}"
export REB_BRAVE_SOURCE_LOCK_FD=9
python3 tools/brave_patch_contract.py lock --brave "${brave_directory}" --fd 9
unlocked() {
  "$@" 9<&-
}
# In a carried checkout this watches the disk during a build step and refuses
# the step when it read the previous workspace; elsewhere it only runs it.
build_step() {
  python3 tools/brave_carry.py run --repository "${repository_root}" --brave "${brave_directory}" -- "$@"
}
# Check the destination filesystem before bootstrap downloads anything.
disk_path="${brave_directory}"
while [[ ! -d "${disk_path}" ]]; do
  disk_path="$(dirname "${disk_path}")"
done
available_kib="$(df -Pk "${disk_path}" | awk 'NR == 2 {print $4}')"
if [[ "${initialize}" == true ]]; then
  required_kib="$("${state_helper[@]}" reserve "${state_arguments[@]}" --require-clean)"
else
  required_kib="$("${state_helper[@]}" reserve "${state_arguments[@]}")"
fi
if [[ ! "${available_kib}" =~ ^[0-9]+$ || ! "${required_kib}" =~ ^[0-9]+$ ]] ||
   ((available_kib < required_kib)); then
  echo "Insufficient disk reserve: need ${required_kib} KiB free on the Brave build filesystem." >&2
  echo "First/init builds reserve 150 GiB; verified repeats reserve max(50 GiB, existing output size)." >&2
  echo "Carried builds reserve the outputs they write again and a margin, printed above." >&2
  exit 1
fi
# Each step that changes upstream sources is named in
# build/integrated-brave-pending.json before it starts. A rerun of the same
# command after an interruption resumes that step instead of refusing the tree.
if [[ "${initialize}" == true ]]; then
  "${state_helper[@]}" begin --phase init "${state_arguments[@]}" --require-clean
  ./scripts/bootstrap-brave.sh --init
  # Initialization's own patches become the known input to the next sync.
  "${state_helper[@]}" record "${state_arguments[@]}"
else
  "${state_helper[@]}" check "${state_arguments[@]}"
fi
unlocked make brave-doctor
"${state_helper[@]}" begin --phase sync "${state_arguments[@]}"
./scripts/sync-browser-integration.sh
"${state_helper[@]}" record "${state_arguments[@]}"
unlocked make demo native-probe-admission-check native-proxy-policy-check
unlocked ./build/reb-event-demo
# Branding and policy generation both copy inputs into Chromium's source tree.
# Complete those authorized preparations before recording compilation inputs.
"${state_helper[@]}" begin --phase prepare "${state_arguments[@]}"
unlocked build_step ./scripts/brave-toolchain.sh build --prepare_only
unlocked build_step ./scripts/brave-toolchain.sh build --target components/policy:generate_policy_templates
"${state_helper[@]}" record "${state_arguments[@]}"
# Preparation/policy generation created component args. Compile the native
# integration and run its separate proxy test before the aggregate browser.
test -f "${brave_directory}/../out/Component_arm64/args.gn"
python3 tools/check-brave-services.py \
  --args "${brave_directory}/../out/Component_arm64/args.gn"
# Its sync takes this lock; brave-toolchain.sh releases it before compiling.
build_step make brave-foundation-check
"${state_helper[@]}" check "${state_arguments[@]}"
if [[ -n "${REB_BRAVE_JOBS:-}" ]]; then
  unlocked build_step ./scripts/brave-toolchain.sh build --ninja "j:${REB_BRAVE_JOBS}"
else
  unlocked build_step ./scripts/brave-toolchain.sh build
fi
"${state_helper[@]}" check "${state_arguments[@]}"
unlocked make app-build native-console-check
codesign --verify --deep --strict "build/Origin Trace.app"
"${state_helper[@]}" complete "${state_arguments[@]}"
echo "Build steps passed. Complete the runtime checklist in docs/development/integrated-brave-build.md."
echo "This is a local component browser plus an Origin Trace companion, not a portable release."
