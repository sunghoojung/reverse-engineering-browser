#!/usr/bin/env bash

set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly script_dir
repository_root="$(cd "${script_dir}/.." && pwd)"
readonly repository_root
readonly launcher="${repository_root}/scripts/reb-api-mcp.sh"
readonly chooser="${script_dir}/check-reb-api-mcp.py"

fail() {
  printf 'FAIL: %s\n' "$*" >&2
  exit 1
}

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
home="${tmp}/home"
root="${tmp}/sessions"
log="${tmp}/log"
out="${tmp}/out"
err="${tmp}/err"
mkdir -p "$home" "$root"
cat >"${tmp}/reb-api" <<'EOF'
#!/bin/sh
if [ -n "${REB_API_LOG:-}" ]; then
  printf '%s\n' "$*" >> "$REB_API_LOG"
fi
exit 0
EOF
chmod 755 "${tmp}/reb-api"
fake="${tmp}/reb-api"

write_session() {
  local id=$1
  local url=$2
  mkdir -p "${root}/${id}"
  printf '%s\n' "$url" >"${root}/${id}/research-ui.endpoint"
}

# A root of the environment, for one test.
named_root=""
run_launcher() {
  rm -f "$log" "$out" "$err"
  set +e
  env -u REB_LIVE_SESSION_ROOT ${named_root:+"REB_LIVE_SESSION_ROOT=${named_root}"} \
    HOME="$home" \
    REB_API="$fake" \
    REB_API_LOG="$log" \
    "$launcher" "$@" >"$out" 2>"$err"
  status=$?
  set -e
}

assert_status() {
  local expected=$1
  [[ "$status" == "$expected" ]] || fail "status ${status}, expected ${expected}; stderr=$(cat "$err"); stdout=$(cat "$out")"
}

assert_log_absent() {
  [[ ! -e "$log" ]] || fail "reb-api was started: $(cat "$log")"
}

assert_stderr_has() {
  grep -q -F -- "$1" "$err" || fail "stderr missing [$1]: $(cat "$err")"
}

assert_stdout_lacks() {
  if grep -q -F -- "$1" "$out"; then
    fail "stdout contained [$1]: $(cat "$out")"
  fi
}

write_session 2 'http://127.0.0.1:9'
write_session 10 'http://127.0.0.1:10'
# 10 is newer. Listing must stay numeric and must not launch reb-api.
touch -d '2020-01-01T00:00:00Z' "${root}/2/research-ui.endpoint" || touch -t 202001010000 "${root}/2/research-ui.endpoint"
touch "${root}/10/research-ui.endpoint"

"$launcher" --help >"$out"
grep -q -F -- '--allow-effects' "$out"
grep -q -F -- 'not authorization' "$out"
grep -q -F -- 'newest' "$out"

run_launcher
assert_status 2
assert_log_absent
assert_stderr_has '.config/origin-trace/reb-api.endpoint'

canonical="${home}/.config/origin-trace/reb-api.endpoint"
mkdir -p "$(dirname "$canonical")"
printf 'http://127.0.0.1:11\n' >"$canonical"
for client in cursor grok codex claude t3; do
  run_launcher --print-config "$client"
  assert_status 0
  grep -q -F -- "$canonical" "$out" || fail "$client did not use canonical file"
  grep -q -F -- '--require-live' "$out" || fail "$client did not require live capture"
  assert_stdout_lacks '"--allow-effects"'
  assert_stdout_lacks 'http://127.0.0.1:11'
done
run_launcher
assert_status 0
grep -q -F -- "mcp --endpoint-file ${canonical} --require-live" "$log" || fail "canonical default was not forwarded"
printf 'http://example.test:11\n' >"$canonical"
run_launcher
assert_status 2
assert_log_absent
assert_stderr_has 'loopback'
printf 'http://127.0.0.1:11\n' >"$canonical"

run_launcher --allow-session-start
assert_status 2
assert_log_absent
assert_stderr_has 'requires --allow-effects'
# Before an agent starts its first session the canonical file may not exist.
mv "$canonical" "${canonical}.saved"
run_launcher --allow-effects --allow-session-start
assert_status 0
grep -q -F -- "mcp --endpoint-file ${canonical} --allow-effects --allow-session-start --require-live" "$log" || fail "session start was not forwarded: $(cat "$log")"
run_launcher --allow-effects
assert_status 2
assert_log_absent
run_launcher --print-config claude --allow-effects --allow-session-start
assert_status 0
grep -q -F -- '"--allow-session-start"' "$out" || fail "config lacks session start: $(cat "$out")"
assert_stderr_has 'authorized target'
# Content is a separate flag with or without effects, and off by default.
run_launcher --allow-effects --allow-session-start --allow-content
assert_status 0
grep -q -F -- "mcp --endpoint-file ${canonical} --allow-effects --allow-session-start --allow-content --require-live" "$log" || fail "content was not forwarded: $(cat "$log")"
# --permission is forwarded as one level; full also starts without a file.
# full is the one consent for session capture, so an older config's
# --allow-sensitive-capture is accepted and not forwarded.
run_launcher --permission full --allow-sensitive-capture
assert_status 0
grep -q -F -- "mcp --endpoint-file ${canonical} --permission full --require-live" "$log" || fail "permission was not forwarded: $(cat "$log")"
run_launcher --permission ask
assert_status 2
assert_log_absent
run_launcher --print-config codex --permission full
assert_status 0
grep -q -F -- '"--permission", "full"' "$out" || fail "config lacks the permission level: $(cat "$out")"
assert_stderr_has 'go to the model provider'
mv "${canonical}.saved" "$canonical"
run_launcher --permission ask --allow-effects
assert_status 2
assert_log_absent
assert_stderr_has 'replaces --allow-effects'
run_launcher --permission ask --allow-content
assert_status 2
assert_log_absent
assert_stderr_has '--allow-content'
run_launcher --print-config claude --allow-content
assert_status 0
grep -q -F -- '"--allow-content"' "$out" || fail "config lacks the content flag: $(cat "$out")"
assert_stderr_has 'go to the model provider'
run_launcher --print-config claude
assert_status 0
assert_stdout_lacks '"--allow-content"'
assert_stderr_has 'Captured content is omitted'
run_launcher --permission everything
assert_status 2
assert_log_absent
run_launcher --print-config cursor --permission auto
assert_status 0
grep -q -F -- '"--permission","auto"' "$out" || fail "cursor config lacks the level: $(cat "$out")"
assert_stderr_has 'may run without asking'

run_launcher --sessions-root "$root"
assert_status 2
assert_log_absent
assert_stderr_has 'exactly one'
assert_stderr_has 'No session was selected'

run_launcher --list --sessions-root "$root"
assert_status 0
assert_log_absent
assert_stderr_has 'No session was selected'
[[ "$(sed -n '1p' "$out")" == "2"$'\t'"${root}/2/research-ui.endpoint" ]] || fail "list order: $(cat "$out")"
[[ "$(sed -n '2p' "$out")" == "10"$'\t'"${root}/10/research-ui.endpoint" ]] || fail "list order: $(cat "$out")"

run_launcher --session-id 10 --sessions-root "$root"
assert_status 0
grep -q -F -- "--endpoint-file ${root}/10/research-ui.endpoint" "$log" || fail "log=$(cat "$log")"
if grep -q -F -- "${root}/2/research-ui.endpoint" "$log"; then
  fail "selected the other session: $(cat "$log")"
fi
if grep -q -F -- '--allow-effects' "$log"; then
  fail "effects were enabled by default: $(cat "$log")"
fi

run_launcher --session-id 10 --sessions-root "$root" --allow-effects
assert_status 0
grep -q -F -- '--allow-effects' "$log" || fail "effects flag was not forwarded: $(cat "$log")"

run_launcher --session-dir "${root}/2"
assert_status 0
grep -q -F -- "--endpoint-file ${root}/2/research-ui.endpoint" "$log" || fail "log=$(cat "$log")"
if grep -q -F -- "${root}/10/" "$log"; then
  fail "session-dir consulted another session: $(cat "$log")"
fi

# The tools show a session's folder with ~ for the home folder.
mkdir -p "${home}/shown/2"
printf '%s\n' 'http://127.0.0.1:9' >"${home}/shown/2/research-ui.endpoint"
for named in "--session-dir ~/shown/2" "--endpoint-file ~/shown/2/research-ui.endpoint" \
  "--session-id 2 --sessions-root ~/shown"; do
  read -r -a named_args <<<"$named"
  run_launcher "${named_args[@]}"
  assert_status 0
  grep -q -F -- "--endpoint-file ${home}/shown/2/research-ui.endpoint" "$log" ||
    fail "${named}: $(cat "$log")"
done

named_root=\~/shown
run_launcher --session-id 2
assert_status 0
grep -q -F -- "--endpoint-file ${home}/shown/2/research-ui.endpoint" "$log" ||
  fail "~ in REB_LIVE_SESSION_ROOT: $(cat "$log")"
named_root=""

run_launcher --session-id 11 --sessions-root "$root"
assert_status 2
assert_log_absent
assert_stderr_has 'does not exist'
assert_stderr_has 'No other session was selected'

mkdir -p "${root}/12"
: >"${root}/12/events.jsonl"
run_launcher --session-id 12 --sessions-root "$root"
assert_status 2
assert_log_absent
assert_stderr_has "has ended"
assert_stderr_has "tools/open-session.py ${root}/12 opens a finished session again"
rm -r "${root:?}/12"
mkdir -p "${tmp}/none"
run_launcher --list --sessions-root "${tmp}/none"
assert_status 2
assert_stderr_has 'tools/open-session.py SESSION_FOLDER opens a finished session again'

ln -s "${root}/2" "${root}/3"
run_launcher --session-id 3 --sessions-root "$root"
assert_status 2
assert_log_absent
assert_stderr_has 'symlink'
run_launcher --list --sessions-root "$root"
assert_status 0
if grep -q -F -- "${root}/3/" "$out"; then
  fail "list included a symlink session: $(cat "$out")"
fi

printf '%s\n' 'http://127.0.0.1:9/?native=1' >"${tmp}/handshake"
run_launcher --endpoint-file "${tmp}/handshake"
assert_status 2
assert_log_absent
assert_stderr_has 'research-ui.endpoint'
assert_stdout_lacks 'native=1'
if grep -q -F -- 'native=1' "$err"; then
  fail "handshake query was echoed: $(cat "$err")"
fi

quoted="${tmp}/session dir"
mkdir -p "$quoted"
printf '%s\n' 'http://127.0.0.1:9' >"${quoted}/research-ui.endpoint"
run_launcher --print-config cursor --session-dir "$quoted" --allow-effects
assert_status 0
assert_stderr_has 'not authorization'
assert_stdout_lacks 'http://127.0.0.1:9'
REB_CONFIG_STDOUT="$out" REB_ENDPOINT_FILE="${quoted}/research-ui.endpoint" REB_LAUNCHER="$launcher" python3 - <<'PY'
import json, os
doc = json.loads(open(os.environ["REB_CONFIG_STDOUT"], encoding="utf-8").read())
server = doc["mcpServers"]["origin-trace"]
assert server["command"] == os.environ["REB_LAUNCHER"]
args = server["args"]
assert args[args.index("--endpoint-file") + 1] == os.environ["REB_ENDPOINT_FILE"]
assert "--allow-effects" in args
assert "mcp" not in args
PY

run_launcher --print-config cursor --endpoint-file "${root}/2/research-ui.endpoint"
assert_status 0
assert_stderr_has 'Read-only tool list'
python3 -c 'import json,sys; args=json.load(open(sys.argv[1], encoding="utf-8"))["mcpServers"]["origin-trace"]["args"]; assert "--allow-effects" not in args' "$out"

run_launcher --print-config codex --endpoint-file "${root}/2/research-ui.endpoint" --allow-effects
assert_status 0
grep -q -F -- '[mcp_servers.origin-trace]' "$out" || fail "codex config: $(cat "$out")"
grep -q -F -- '--allow-effects' "$out" || fail "codex config omitted effects: $(cat "$out")"
assert_stdout_lacks 'experimental_environment'

run_launcher --print-config grok --endpoint-file "${root}/2/research-ui.endpoint" --allow-effects
assert_status 0
grep -q -F -- "command: ${launcher}" "$out" || fail "grok config: $(cat "$out")"
assert_stderr_has "bot's computer"
assert_stderr_has 'not authorization'

run_launcher --print-config t3 --endpoint-file "${root}/2/research-ui.endpoint" --allow-effects
assert_status 0
grep -q -F -- 'Shared MCP' "$out" || fail "t3 config: $(cat "$out")"
grep -q -F -- 'Do not paste the loopback' "$out" || fail "t3 config: $(cat "$out")"
grep -q -F -- '[mcp_servers.origin-trace]' "$out" || fail "t3 config: $(cat "$out")"
grep -q -F -- '"mcpServers"' "$out" || fail "t3 config: $(cat "$out")"

run_launcher --print-config claude --endpoint-file "${root}/2/research-ui.endpoint" --allow-effects
assert_status 0
assert_stderr_has 'Claude Code'
python3 -c 'import json,sys; json.load(open(sys.argv[1], encoding="utf-8"))' "$out"

cat >"${tmp}/old-reb-api" <<'EOF'
#!/bin/sh
exit 2
EOF
chmod 755 "${tmp}/old-reb-api"
run_launcher --reb-api "${tmp}/old-reb-api" --endpoint-file "${root}/2/research-ui.endpoint"
assert_status 2
assert_stderr_has 'does not provide the mcp command'

REB_MCP_TEST_HOME="$home" python3 "$chooser" "$launcher" "$root" "$log" "$fake" "" >"$out" 2>"$err" || choose_status=$?
choose_status=${choose_status:-0}
[[ "$choose_status" != 0 ]] || fail "empty choose succeeded: $(cat "$err") $(cat "$out")"
[[ ! -s "$log" ]] || fail "empty choose started reb-api: $(cat "$log")"

REB_MCP_TEST_HOME="$home" python3 "$chooser" "$launcher" "$root" "$log" "$fake" "2" >"$out"
grep -q -F -- "--endpoint-file ${root}/2/research-ui.endpoint" "$log" || fail "choose log=$(cat "$log")"
if grep -q -F -- "${root}/10/research-ui.endpoint" "$log"; then
  fail "choose selected the newer session: $(cat "$log")"
fi

checkout="${repository_root}/build/sessions/live"
created_checkout=0
created_sessions=0
[[ -d "${repository_root}/build/sessions" ]] || created_sessions=1
if [[ ! -d "$checkout" ]]; then
  mkdir -p "$checkout"
  created_checkout=1
fi
packaged="${home}/Library/Application Support/Origin Trace/sessions/live"
mkdir -p "$packaged"
run_launcher --list
assert_status 2
assert_log_absent
assert_stderr_has 'Both the packaged'
# Only what this check created goes, so other checks' sessions stay. A check
# running beside this one may have written a session there since; rmdir
# removes only an empty folder, so that session stays too.
if [[ "$created_checkout" == 1 ]]; then
  rmdir "$checkout" 2>/dev/null || true
fi
if [[ "$created_sessions" == 1 ]]; then
  rmdir "${repository_root}/build/sessions" 2>/dev/null || true
fi

printf 'wrapper checks passed\n'
