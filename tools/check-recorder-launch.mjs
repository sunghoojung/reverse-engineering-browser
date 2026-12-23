// The launcher's own start of the recorder, run for real: start_recorder (scripts/live-session/helpers.sh)
// and restart_dead_recorder (session-end.sh) are cut out of the launcher and run against stand-in
// recorders, so that what they do about a recorder that is ready, that exits at once, that never opens its
// socket, that leaves a stale socket file, and that dies while Brave runs is checked on the code that
// ships. The end-to-end scenarios in check-origin-trace-launcher.mjs replace both functions with stand-ins
// and cannot see any of this.
import assert from 'node:assert/strict';
import {chmod, mkdtemp, readFile, rm, writeFile, access} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {spawnSync} from 'node:child_process';
import {join} from 'node:path';
import {readLiveSessionLauncher} from './live-session-launcher.mjs';

// The packaged app always runs the launcher with macOS /bin/bash 3.2.
const shell = process.platform === 'darwin' ? '/bin/bash' : 'bash';
const launch = await readLiveSessionLauncher();
const section = (start, end) => {
  const from = launch.indexOf(start);
  const to = launch.indexOf(end, from + start.length);
  assert(from >= 0 && to > from, `Missing live launcher boundary: ${start}`);
  return launch.slice(from, to);
};
const startClock = section('# The app gives up on a start 60 seconds after', '# Only one browser can hold a profile');
const startFunction = section('recorder_start_error=""\nstart_recorder() {', 'if [[ "${recording_mode}" != off ]] && ! start_recorder; then');
const restartFunctions = section('child_ending=""', '# The last line a helper logged');
const quote = text => `'${String(text).replaceAll("'", "'\\''")}'`;

const directory = await mkdtemp(join(tmpdir(), 'reb-recorder-launch-'));
try {
  // A recorder that does what its mode says: opens the socket and stays, opens it and exits 0, exits at
  // once, or stays without opening anything. Every start appends its arguments to args.txt.
  const stub = join(directory, 'recorder');
  await writeFile(stub, `#!/bin/bash
printf '%s\\n' "$*" >> ${quote(join(directory, 'args.txt'))}
socket=""
while [[ $# -gt 0 ]]; do
  if [[ "$1" == --socket ]]; then socket="$2"; fi
  shift
done
case "$(cat ${quote(join(directory, 'mode'))})" in
  ready) exec python3 -c "import socket, sys, time; s = socket.socket(socket.AF_UNIX); s.bind(sys.argv[1]); time.sleep(600)" "$socket" ;;
  quit0) python3 -c "import socket, sys, time; s = socket.socket(socket.AF_UNIX); s.bind(sys.argv[1]); time.sleep(0.3)" "$socket"; exit 0 ;;
  exit) exit 3 ;;
  silent) exec sleep 600 ;;
esac
`);
  await chmod(stub, 0o755);
  const socket = join(directory, 'recorder.sock');

  const run = async (mode, script, {reserve = ''} = {}) => {
    await writeFile(join(directory, 'mode'), mode);
    const result = spawnSync(shell, ['-c', `set -u
recorder_binary=${quote(stub)}
recording_directory=${quote(join(directory, 'recording'))}
recorder_socket_path=${quote(socket)}
recording_browser_status=${quote(socket + ".browser-status")}
token_path=${quote(join(directory, 'token'))}
session_id=7
artifact_disk_reserve_mib=${quote(reserve)}
recorder_log=${quote(join(directory, 'recorder.log'))}
recorder_pid=""; recording_started=0; recorder_restarts=0; recorder_exit_status=""; embedded_session=0
${startClock}
${startFunction}
${restartFunctions}
${script}`], {encoding: 'utf8', timeout: 60000});
    return result;
  };
  const field = (text, name) => new RegExp(`^${name}=(.*)$`, 'm').exec(text)?.[1];

  // Ready: the socket appears, the function says so and passes the session's arguments.
  {
    const result = await run('ready', `start_recorder; echo "rc=$?"; echo "started=$recording_started"; echo "pid=$recorder_pid"
kill -INT "$recorder_pid"; sleep 0.4
if kill -0 "$recorder_pid" 2>/dev/null; then echo alive-after-interrupt=1; else echo alive-after-interrupt=0; fi
kill "$recorder_pid" 2>/dev/null; wait "$recorder_pid" 2>/dev/null || true`, {reserve: '8'});
    assert.equal(field(result.stdout, 'rc'), '0', result.stderr);
    assert.equal(field(result.stdout, 'started'), '1');
    assert.equal(field(result.stdout, 'alive-after-interrupt'), '1',
      'the recorder outlives Ctrl-C: it is started with SIGINT ignored, and only SIGTERM ends it');
    const args = await readFile(join(directory, 'args.txt'), 'utf8');
    assert(args.includes(`--directory ${join(directory, 'recording')} --socket ${socket} --token-file ${join(directory, 'token')} --session-id 7 --disk-reserve-bytes 8388608`), args);
    console.log('PASS start_recorder starts the recorder with the session\'s folder, socket, token, id and disk reserve, returns once the socket exists, and the recorder survives SIGINT');
  }

  // A recorder that exits at once is reported with its log, and is not taken for a ready one by a stale socket.
  {
    // A socket file nobody listens on: its owner ended without removing it.
    spawnSync('python3', ['-c', 'import os, socket, sys; s = socket.socket(socket.AF_UNIX); s.bind(sys.argv[1]); os._exit(0)', socket]);
    await access(socket);
    const result = await run('exit', `start_recorder; echo "rc=$?"; echo "pid=$recorder_pid"; echo "error=$recorder_start_error"`);
    assert.equal(field(result.stdout, 'rc'), '1', 'a stale socket file does not make a dead recorder ready');
    assert.equal(field(result.stdout, 'pid'), '');
    assert.match(field(result.stdout, 'error'), /^Recorder stopped during startup\. See: .*recorder\.log$/);
    console.log('PASS start_recorder removes a stale socket and reports a recorder that exits during startup');
  }

  // A recorder that never opens its socket is killed after the wait and reported.
  {
    const started = Date.now();
    const result = await run('silent', `start_recorder; echo "rc=$?"; echo "pid=$recorder_pid"; echo "error=$recorder_start_error"`);
    assert.equal(field(result.stdout, 'rc'), '1');
    assert.match(field(result.stdout, 'error'), /^Recorder socket did not become ready\. See: /);
    assert(Date.now() - started >= 4500, 'the launcher waits some five seconds for the socket');
    console.log('PASS start_recorder gives up on a recorder whose socket never opens');

    // A start that has a deadline waits no longer than that, and says what used its time up.
    const late = await run('silent', `start_deadline=42; SECONDS=30; start_took "waiting for the browser profile"; SECONDS=40
start_recorder; echo "rc=$?"; echo "error=$recorder_start_error"; echo "second=$SECONDS"
start_deadline=0; start_recorder; echo "again=$recorder_start_error"`);
    assert.match(field(late.stdout, 'error'), /^Recorder socket did not become ready\. The start ran out of time after 4[23] seconds: 30 s waiting for the browser profile, 1[23] s waiting for the recorder\. See: /);
    assert.equal(field(late.stdout, 'rc'), '1');
    assert(Number(field(late.stdout, 'second')) <= 43, 'the wait ends at the deadline of the start');
    assert.match(field(late.stdout, 'again'), /^Recorder socket did not become ready\. See: /, 'a restart in a running session has no such deadline');
    console.log('PASS start_recorder waits no longer than the start has, and says what its time went to');
  }

  // A recorder that dies while Brave runs is started again, up to three times, and not when it ended itself.
  {
    const result = await run('ready', `start_recorder; first=$recorder_pid
kill -KILL "$first"; sleep 0.2
restart_dead_recorder; echo "rc=$?"; echo "restarts=$recorder_restarts"
if [[ "$recorder_pid" != "$first" && -n "$recorder_pid" ]] && kill -0 "$recorder_pid" 2>/dev/null; then echo replaced=1; else echo replaced=0; fi
kill "$recorder_pid" 2>/dev/null; wait "$recorder_pid" 2>/dev/null || true`);
    assert.equal(field(result.stdout, 'rc'), '0', result.stderr);
    assert.equal(field(result.stdout, 'restarts'), '1');
    assert.equal(field(result.stdout, 'replaced'), '1', 'a new recorder runs');
    assert.match(result.stderr, /the recorder was stopped by signal KILL; starting it again \(restart 1 of 3\)/);
    console.log('PASS restart_dead_recorder starts a recorder that was killed again, with the same arguments');
  }
  {
    const result = await run('quit0', `start_recorder; sleep 1
restart_dead_recorder; echo "rc=$?"; echo "status=$recorder_exit_status"; echo "restarts=$recorder_restarts"`);
    assert.equal(field(result.stdout, 'rc'), '1', 'a recorder that ended by itself is not started again');
    assert.equal(field(result.stdout, 'status'), '0');
    assert.equal(field(result.stdout, 'restarts'), '0');
  }
  {
    const result = await run('ready', `start_recorder; recorder_restarts=3
kill -KILL "$recorder_pid"; sleep 0.2
restart_dead_recorder; echo "rc=$?"; echo "restarts=$recorder_restarts"`);
    assert.equal(field(result.stdout, 'rc'), '1', 'a recorder that cannot stay up is given up on after three restarts');
    assert.equal(field(result.stdout, 'restarts'), '3');
  }
  {
    // The new recorder fails to start: the launcher says why and does not go on with a recorder it has not.
    const result = await run('ready', `start_recorder; recorder_binary=/nonexistent/recorder
kill -KILL "$recorder_pid"; sleep 0.2
restart_dead_recorder; echo "rc=$?"`);
    assert.equal(field(result.stdout, 'rc'), '1');
    assert.match(result.stderr, /Live session: Recorder stopped during startup/);
    console.log('PASS restart_dead_recorder does not start one for an exit by itself, after three restarts, or when the new one cannot start');
  }
} finally {
  spawnSync('pkill', ['-f', `${directory}/recorder`]);
  await rm(directory, {recursive: true, force: true});
}
