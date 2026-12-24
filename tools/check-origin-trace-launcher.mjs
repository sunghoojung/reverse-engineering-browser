import {runPackagedSmoke} from "./check-origin-trace-package.mjs";
import {readLiveSessionLauncher} from "./live-session-launcher.mjs";
import {checkPackagedRecording} from "./check-packaged-recording.mjs";
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { mkdtemp, writeFile, readFile, access, mkdir, cp, rename, rm, symlink } from "node:fs/promises";
import { join, resolve } from "node:path";
import { tmpdir } from "node:os";

if (process.argv.includes("--cleanup-only")) {
  await checkLiveSessionCleanup();
  process.exit(0);
}

const root = resolve(process.argv[2] ?? ".");
const temporary = await mkdtemp(join(tmpdir(), "origin-trace-launcher-"));
const app = resolve(process.argv[3] ?? join(root, "build/Origin Trace.app"));
const contents = join(app, "Contents");
const browser =
  process.env.ORIGIN_TRACE_TEST_BROWSER ??
  "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser";
const wrapper = join(temporary, "brave");
const browserPid = join(temporary, "brave.pid");
// The wrapper accepts only a quoted, explicit local executable path. Run once
// without arguments, it only gets the check macOS makes of a new program out of
// the way (see checkLiveSessionCleanup), so the PID is written in time.
await writeFile(
  wrapper,
  `#!/bin/sh\n[ "$#" -gt 0 ] || exit 0\nprintf '%s\\n' "$$" > '${browserPid.replaceAll("'", "'\\''")}'\nexec '${browser.replaceAll("'", "'\\''")}' --headless=new --disable-gpu "$@"\n`,
  { mode: 0o700 },
);
execFileSync(wrapper);
const handshake = join(temporary, "handshake");
const environment = {
  ...process.env,
  REB_EMBEDDED_SESSION: "1",
  REB_SESSION_OWNER_PID: String(process.pid),
  REB_SESSION_HANDSHAKE: handshake,
  REB_LIVE_SESSION_ROOT: join(temporary, "sessions"),
  REB_BRAVE_BINARY: wrapper,
  REB_USE_SYSTEM_KEYCHAIN: "0",
  REB_API_COLLECTION_STORE: join(temporary, "collection.json"),
  REB_LOCAL_ANALYST_STORE: join(temporary, "analyst.json"),
  REB_ACTIVE_ENDPOINT_FILE: join(temporary, "active.endpoint"),
  // The wrapper is not a Brave build the V8 flag preflight can inspect, and
  // the default browser is stock Brave, so the native V8 switches the
  // launcher defaults on stay off. check-native-only-launch.mjs owns them.
  REB_NATIVE_QUIET_MODE: "0",
  REB_NATIVE_WASM_DISPATCH: "0",
  REB_NATIVE_WASM_CALL_INDIRECT: "0",
  REB_NATIVE_REQUEST_STACKS: "0",
};
for (const [key, name] of Object.entries({
  REB_BROKER_BINARY: "OriginTraceEventBroker",
  REB_ARTIFACT_RECEIVER_BINARY: "OriginTraceArtifactReceiver",
  REB_DECODER_BINARY: "OriginTraceDecoder",
  REB_ORIGIN_TRACE_BACKEND: "OriginTraceBackend",
  REB_VM_ANALYZER: "OriginTraceVMAnalyzer",
  REB_DEOBFUSCATOR_WORKER: "OriginTraceDeobfuscator",
}))
  environment[key] = join(contents, "MacOS", name);
const child = spawn(join(contents, "Resources/run-live-session.sh"), [], {
  cwd: temporary,
  env: environment,
  detached: true,
});
const exited = new Promise((resolveExit, reject) => {
  child.once("exit", resolveExit);
  child.once("error", reject);
});
let diagnostics = "";
for (const pipe of [child.stdout, child.stderr]) {
  pipe.on("data", (chunk) => {
    diagnostics = (diagnostics + chunk).slice(-16384);
  });
}
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
let endpoint;
try {
  const deadline = Date.now() + 30000;
  while (Date.now() < deadline) {
    try {
      endpoint = (await readFile(handshake, "utf8")).trim();
      break;
    } catch {}
    assert.equal(child.exitCode, null, diagnostics);
    await wait(50);
  }
  assert(endpoint, "Launcher did not publish its endpoint: " + diagnostics);
  let health;
  for (let i = 0; i < 200; i++) {
    const response = await fetch(new URL("/api/health", endpoint), {
      signal: AbortSignal.timeout(3000),
    });
    assert.equal(response.status, 200);
    health = await response.json();
    if (health.broker_connected && health.artifact_receiver_connected) break;
    assert.equal(child.exitCode, null, diagnostics);
    await wait(50);
  }
  assert.equal(health.status, "ok");
  assert.equal(health.capture_mode, "live");
  assert.equal(health.broker_connected, true);
  assert.equal(health.artifact_receiver_connected, true);
  assert.equal(health.debugger_state, "unavailable");
  const ownedBrowserPid = Number((await readFile(browserPid, "utf8")).trim());
  assert(Number.isSafeInteger(ownedBrowserPid) && ownedBrowserPid > 0);
  process.kill(ownedBrowserPid, 0);
  const retired = await fetch(new URL("/api/debugger", endpoint), {
    signal: AbortSignal.timeout(3000),
  });
  assert.equal(retired.status, 410);
  assert.equal((await retired.json()).code, "debugger_unavailable");
  console.log("PASS packaged native-only launcher: owned browser alive, broker/receiver connected, retired debugger unavailable (not native probe acceptance)");
  if (process.env.REB_CHECK_PACKAGED_APP_UI === "1") {
    // Prove the running backend reads the relocated subtree, even while the
    // compiler's development source directory still exists. Restore before
    // starting the signed native app.
    const css = join(contents, "Resources/research-ui/app.css");
    const cssURL = new URL("/app.css", endpoint);
    const cssResponse = await fetch(cssURL);
    assert.equal(cssResponse.status, 200);
    assert.deepEqual(Buffer.from(await cssResponse.arrayBuffer()), await readFile(css));
    await rename(css, `${css}.package-check`);
    try {
      assert.equal((await fetch(cssURL)).status, 404, "Backend silently fell back to source-tree CSS");
    } finally {
      await rename(`${css}.package-check`, css);
    }
    execFileSync("codesign", ["--verify", "--deep", "--strict", app], {cwd: temporary});
    try {
      const {result} = await runPackagedSmoke(app, temporary, "live", ["--ui-url", endpoint]);
      assert.equal(new URL(result.location).protocol, "http:");
      assert.equal(result.captureMode, "live");
    } finally {
      const reports = join(root, "build/package-qa");
      await mkdir(reports, {recursive: true});
      await cp(join(temporary, "live.log"), join(reports, "live.log"));
    }
  }
} finally {
  child.kill("SIGTERM");
  let timer;
  try {
    await Promise.race([
      exited,
      new Promise((_, reject) => {
        timer = setTimeout(
          () => reject(new Error("Launcher survived shutdown")),
          8000,
        );
      }),
    ]);
  } catch (error) {
    try {
      process.kill(-child.pid, "SIGKILL");
    } catch {}
    throw error;
  } finally {
    clearTimeout(timer);
  }
}
await assert.rejects(access(handshake));
await assert.rejects(
  fetch(new URL("/api/health", endpoint), {
    signal: AbortSignal.timeout(1000),
  }),
);
console.log(
  "PASS launcher exits, removes its handshake, and stops the backend",
);

// Reproduce a browser exit after readiness through the actual packaged launcher.
// Only the PID recorded by our disposable wrapper is terminated. The launcher
// is ready 250 ms after it starts the browser, often before the browser opens
// its first window. On macOS, Chromium handles only the first SIGTERM, and an
// exit requested before that window exists only marks it as quitting, so the
// browser keeps running. The coordinator handles every browser exit the same
// way, so SIGKILL, which no startup phase can defer, exercises that teardown.
await writeFile(browserPid, "");
const interrupted = spawn(join(contents, "Resources/run-live-session.sh"), [], {
  cwd: temporary,
  env: environment,
  detached: true,
});
let interruptionDiagnostics = "";
for (const pipe of [interrupted.stdout, interrupted.stderr]) {
  pipe.on("data", chunk => {
    interruptionDiagnostics = (interruptionDiagnostics + chunk).slice(-16384);
  });
}
const interruptionExit = new Promise((resolveExit, reject) => {
  interrupted.once("exit", resolveExit);
  interrupted.once("error", reject);
});
let interruptionTimer;
let interruptedBrowserPid;
const processState = pid => {
  if (!pid) return "unknown";
  try {
    process.kill(pid, 0);
    return "alive";
  } catch (error) {
    return error.code === "ESRCH" ? "exited" : `unknown (${error.code})`;
  }
};
try {
  let interruptionEndpoint;
  const deadline = Date.now() + 30000;
  while (Date.now() < deadline) {
    try {
      interruptionEndpoint = (await readFile(handshake, "utf8")).trim();
      if (interruptionEndpoint) break;
    } catch {}
    assert.equal(interrupted.exitCode, null, interruptionDiagnostics);
    await wait(50);
  }
  assert(interruptionEndpoint, "Second launcher did not become ready: " + interruptionDiagnostics);
  const pid = Number((await readFile(browserPid, "utf8")).trim());
  assert(Number.isSafeInteger(pid) && pid > 0, "Disposable browser PID missing");
  interruptedBrowserPid = pid;
  process.kill(pid, "SIGKILL");
  const code = await Promise.race([
    interruptionExit,
    new Promise((_, reject) => {
      interruptionTimer = setTimeout(() => reject(new Error(
        `Browser shutdown left the live coordinator running: browser ${pid} ${processState(pid)}; ` +
        `coordinator ${interrupted.pid} ${processState(interrupted.pid)}\n${interruptionDiagnostics}`,
      )), 8000);
    }),
  ]);
  assert.equal(code, 1, interruptionDiagnostics);
  assert.match(interruptionDiagnostics, /REB_LIVE_SESSION_FAILURE: Brave was stopped by signal KILL, so the live session ended\. See: /);
  await assert.rejects(access(handshake));
  await assert.rejects(fetch(new URL("/api/health", interruptionEndpoint), {signal: AbortSignal.timeout(1000)}));
  console.log("PASS browser exit after readiness reports failure and tears down its live session");
} finally {
  clearTimeout(interruptionTimer);
  const state = `browser ${interruptedBrowserPid ?? "unknown"} ${processState(interruptedBrowserPid)}; ` +
    `coordinator ${interrupted.pid} ${processState(interrupted.pid)}; exit ${interrupted.exitCode}; signal ${interrupted.signalCode}`;
  if (interrupted.exitCode === null) {
    try { process.kill(-interrupted.pid, "SIGKILL"); } catch {}
  }
  // Only this disposable fixture's bounded coordinator output is retained.
  // Never copy browser logs or captured session content into the CI report.
  const reports = join(root, "build/package-qa");
  await mkdir(reports, {recursive: true});
  await writeFile(join(reports, "launcher-interruption.log"), `${state}\n${interruptionDiagnostics}`);
}
// A complete recording session from the bundle: its own recorder and verifier.
await checkPackagedRecording({ app, browser, environment });
console.log(JSON.stringify({ temporary }));

async function checkLiveSessionCleanup() {
  // Exercise the exact coordinator teardown and analyzer start without sockets,
  // a browser, or a native bundle. Packaged acceptance above remains separate.
  // The entry with its parts inlined, as bash runs them.
  const source = await readLiveSessionLauncher();
  const section = (start, end) => {
    const from = source.indexOf(start);
    const to = end === null ? source.length : source.indexOf(end, from + start.length);
    assert(from >= 0 && to > from, `Missing live launcher fixture boundary: ${start}`);
    return source.slice(from, to);
  };
  const failure = section('fail_live_session() {', '\nscript_dir=');
  const cleanup = section('broker_pid=""', '"${broker_binary}" --store');
  const analyzer = section('analyzer_log=', 'ui_arguments=(');
  // The owner poll, with the stop-cause helpers it reports through.
  const monitor = section('# How a stopped child ended, in `child_ending`.', null);
  const quote = value => `'${value.replaceAll("'", "'\\''")}'`;
  const temporary = await mkdtemp(join(tmpdir(), "origin-trace-cleanup-"));
  const helper = join(temporary, "helper.cjs");
  const worker = join(temporary, "analyzer");
  const verifier = join(temporary, "verifier");
  await writeFile(helper, `
const {writeFileSync, existsSync} = require("node:fs");
const {join} = require("node:path");
const role = process.argv[2];
const root = process.env.REB_CLEANUP_TEST_ROOT;
process.on("SIGTERM", () => {
  writeFileSync(join(root, role + ".term"), String(Date.now()));
  if (process.env.REB_CLEANUP_TEST_STUBBORN.split(",").includes(role)) return;
  // A browser that takes a while to quit, as Chromium does while it flushes.
  const slow = role === "browser" ? Number(process.env.REB_CLEANUP_TEST_BROWSER_SLOW_MS || 0) : 0;
  if (slow > 0) setTimeout(() => process.exit(0), slow);
  else process.exit(0);
});
process.on("exit", () => writeFileSync(join(root, role + ".exit"), String(Date.now())));
// The broker's graceful stop request; Node would otherwise start its inspector.
process.on("SIGUSR1", () => {
  writeFileSync(join(root, role + ".usr1"), String(Date.now()));
  process.exit(0);
});
writeFileSync(join(root, role + ".pid"), String(process.pid));
// A recorder that crashes the first time it runs, as one killed from outside
// does, and stays up when it is started again.
if (role === "recorder" && process.env.REB_CLEANUP_TEST_RECORDER_CRASH && !existsSync(join(root, "recorder.crashed"))) {
  writeFileSync(join(root, "recorder.crashed"), String(Date.now()));
  setTimeout(() => process.kill(process.pid, "SIGKILL"), 700);
}
// A Brave that hands its launch to another instance exits 0 on its own.
if (role === "browser" && process.env.REB_CLEANUP_TEST_BROWSER_EXIT) setTimeout(() => process.exit(0), 500);
setInterval(() => {}, 1000);
`);
  // macOS checks a newly written program before its first run, one program at a
  // time for the whole machine: 0.2 seconds here on their own, over 10 beside a
  // build. So the stand-ins are written once and run once, without arguments,
  // before any scenario is timed. The launcher always passes some.
  await writeFile(worker, `#!/bin/sh
[ "$#" -gt 0 ] || exit 0
printf '%s\\n' "$*" >> "$REB_CLEANUP_TEST_ROOT/analyzer.starts"
exec ${quote(process.execPath)} ${quote(helper)} analyzer
`, {mode: 0o700});
  // Stands in for the recorder and the verifier of a complete recording. The
  // verifier writes the report the launcher reads the verdict from. Each
  // scenario runs it through its own link, so $0 names files of its own.
  await writeFile(verifier, `#!/bin/sh
[ "$#" -gt 0 ] || exit 0
printf '%s\\n' "$*" > "$0.arguments"
while [ "$#" -gt 1 ]; do case "$1" in --json-out) printf '{}\\n' > "$2";; esac; shift 2; done
printf 'Recording %s\\n  manifest: closed, session 1, 2 streams, 10 words\\n  2 of 2 streams are whole\\n  result: COMPLETE (conditions 1 to 4 hold; condition 5, the decoder, was not run)\\n' "$1"
`, {mode: 0o700});
  for (const program of [worker, verifier]) execFileSync(program);
  const pause = ms => new Promise(resolvePause => setTimeout(resolvePause, ms));
  const alive = pid => {
    try { process.kill(pid, 0); return true; }
    catch (error) { if (error.code === "ESRCH") return false; throw error; }
  };
  for (const scenario of [
    // The browser fixture exits 0 on SIGTERM, as a Brave the researcher
    // closes does: an end they chose, reported with status 0.
    {name: "responsive-browser-exit", stubborn: [], signal: "browser", code: 0},
    // The browser's transport says what it could not deliver, or what it
    // flushed at a clean quit, on its own stderr; the end report carries it.
    {name: "browser-reports-lost-records", stubborn: [], signal: "browser", code: 0,
      log: "REB_TRANSPORT_LOSS session=7 reason=quit_flush_timeout lost=12 ring=4 spill=8 sent=100 in_flight=0 after_close=0 unreported_drops=0 unsent_artifacts=0 reported_drops=0 gap_records=0\n" +
        "[1:2:ERROR:native_probe_socket_client.cc(1)] REB_TRANSPORT_LOSS session=7 chromium copy\n",
      note: " The browser reported records it could not deliver to the broker: session=7 reason=quit_flush_timeout lost=12 ring=4 spill=8 sent=100 in_flight=0 after_close=0 unreported_drops=0 unsent_artifacts=0 reported_drops=0 gap_records=0."},
    {name: "browser-flushed-at-quit", stubborn: [], signal: "browser", code: 0,
      log: "REB_TRANSPORT_FLUSH session=7 sent=5000 spill_dropped=0 after_close=0\n",
      note: " The browser delivered its queue to the broker at quit: session=7 sent=5000 spill_dropped=0 after_close=0."},
    // The broker and the receiver share one grace, and the analyzer and the
    // backend, which are stopped after them, another one.
    {name: "shared-grace", stubborn: ["broker", "ui", "analyzer"], signal: "browser", code: 0, longest: 13000},
    // The browser quits slowly after SIGTERM. The broker and the receiver must
    // not hear of the stop until it has gone: they read its last records and
    // final counts while it shuts down.
    {name: "coordinator-cancellation", stubborn: [], signal: "coordinator", code: 143,
      slowBrowser: 700, browserFirst: "exit"},
    // The harness stops the session twice (and a terminal adds INT) while the
    // browser is still quitting. Cleanup must carry on to the end: every
    // helper stopped, none left holding the evidence lock.
    {name: "second-signal-while-the-browser-quits", stubborn: [], signal: "coordinator", code: 143,
      slowBrowser: 3000, browserFirst: "exit", again: [[1500, "SIGTERM"], [2000, "SIGINT"], [2500, "SIGTERM"]]},
    // A browser that ignores SIGTERM is killed after its own grace, still
    // before anything else is signalled.
    {name: "stubborn-browser-is-killed-first", stubborn: [], signal: "coordinator", code: 143,
      browserStubborn: true, grace: 1, browserFirst: "killed", longest: 9000},
    {name: "browser-exits-without-connecting", stubborn: [], signal: null, code: 1, embedded: 0, longest: 12500},
    // The recorder of a complete recording ends after the browser, and the
    // verdict on its files is part of why the session ended.
    {name: "complete-recording-ends-after-browser", stubborn: [], signal: "browser", code: 0, recording: true},
    // A recorder that dies while Brave runs is started again, so its page
    // threads, which wait for it up to 10 seconds, find it back.
    {name: "light-recording-ends-after-browser", stubborn: [], signal: "browser", code: 0, recording: true, light: true},
    {name: "complete-recording-restarts-a-crashed-recorder", stubborn: [], signal: "browser", code: 0, recording: true, crash: true},
    // The capture deadline ends the session while Brave runs on (the browser
    // ends its streams at the deadline and the broker leaves): the launcher
    // stops Brave, and only then the recorder, as for any other end.
    {name: "complete-recording-ends-after-browser-at-the-deadline", stubborn: [], signal: "deadline", code: 0, recording: true, deadline: true},
  ]) {
    const embedded = scenario.embedded ?? 1;
    const directory = join(temporary, scenario.name);
    await mkdir(directory);
    const scenarioVerifier = join(directory, "verifier");
    await symlink(verifier, scenarioVerifier);
    const recordingSetup = scenario.recording ? `recording_mode=${scenario.light ? "light" : "complete"}
session_id=7
recorder_binary=${quote(scenarioVerifier)}
recording_verify_binary=${quote(scenarioVerifier)}
recording_directory=${quote(join(directory, "recording"))}
recorder_log=${quote(join(directory, "recorder.log"))}
recording_verification_text=${quote(join(directory, "recording-verification.txt"))}
recording_verification_json=${quote(join(directory, "recording-verification.json"))}
recording_browser_status=${quote(join(directory, "recording-browser-status.json"))}` : "recording_mode=off";
    const handshake = join(directory, "handshake");
    if (scenario.log) await writeFile(join(directory, "brave.log"), scenario.log);
    const launch = role => `${quote(process.execPath)} ${quote(helper)} ${role}`;
    const script = join(directory, "coordinator.sh");
    await writeFile(script, `#!/bin/bash
set -euo pipefail
session_directory=${quote(directory)}
artifact_store_path=${quote(directory)}
store_path=${quote(join(directory, "events"))}
socket_path=${quote(join(directory, "socket"))}
artifact_socket_path=${quote(join(directory, "artifact-socket"))}
recorder_socket_path=${quote(join(directory, "recorder-socket"))}
${recordingSetup}
# start_recorder is helpers.sh's. This one starts the stand-in the same way.
recorder_start_error=""
start_recorder() {
  ${launch("recorder")} &
  recorder_pid=$!
  recording_started=1
}
session_handshake=${quote(handshake)}
embedded_session=${embedded}
session_owner_pid=${process.pid}
brave_log=${quote(join(directory, "brave.log"))}
broker_log=${quote(join(directory, "broker.log"))}
duration_limited=${scenario.deadline ? 1 : 0}
duration_seconds=5
vm_analyzer=${quote(worker)}
${failure}
${cleanup}
${launch("broker")} & broker_pid=$!
${launch("receiver")} & artifact_receiver_pid=$!
${analyzer}
${launch("ui")} & ui_pid=$!
${scenario.recording ? `${launch("recorder")} & recorder_pid=$!; recording_started=1` : ""}
${launch("browser")} & brave_pid=$!
touch "\${session_handshake}"
${monitor}`);
    const child = spawn("bash", [script], {
      detached: true,
      env: {...process.env, REB_CLEANUP_TEST_ROOT: directory,
        REB_CLEANUP_TEST_STUBBORN: [...scenario.stubborn, ...(scenario.browserStubborn ? ["browser"] : [])].join(","),
        REB_CLEANUP_TEST_BROWSER_EXIT: embedded ? "" : "1",
        REB_CLEANUP_TEST_BROWSER_SLOW_MS: String(scenario.slowBrowser ?? 0),
        REB_CLEANUP_TEST_RECORDER_CRASH: scenario.crash ? "1" : "",
        REB_BROWSER_STOP_GRACE_SECONDS: scenario.grace ? String(scenario.grace) : ""},
    });
    let output = "";
    for (const pipe of [child.stdout, child.stderr]) pipe.on("data", chunk => { output = (output + chunk).slice(-16384); });
    const exit = new Promise((resolveExit, reject) => {
      child.once("error", reject);
      child.once("close", (code, signal) => resolveExit({code, signal}));
    });
    let timer;
    try {
      const pids = {};
      const deadline = Date.now() + 10000;
      while (true) {
        try {
          await access(handshake);
          for (const role of ["broker", "receiver", "ui", "browser", "analyzer", ...(scenario.recording ? ["recorder"] : [])]) {
            const pid = Number((await readFile(join(directory, `${role}.pid`), "utf8")).trim());
            assert(Number.isSafeInteger(pid) && pid > 0);
            pids[role] = pid;
          }
          break;
        } catch (error) {
          assert(child.exitCode === null && Date.now() < deadline, `${scenario.name} startup failed: ${error}\n${output}`);
          await pause(20);
        }
      }
      // One analyzer follows the artifacts for the whole session. The launcher
      // starts none for a manifest that has grown.
      assert.deepEqual((await readFile(join(directory, "analyzer.starts"), "utf8")).trim().split("\n"),
        [`--artifacts ${directory} --events ${join(directory, "events")} --follow ${child.pid}`]);
      if (scenario.crash) {
        // The recorder crashes, and the launcher's poll starts another: its pid
        // file names a different process.
        const restartDeadline = Date.now() + 8000;
        while (Number((await readFile(join(directory, "recorder.pid"), "utf8")).trim()) === pids.recorder) {
          assert(Date.now() < restartDeadline && child.exitCode === null, `the crashed recorder was not started again\n${output}`);
          await pause(50);
        }
        assert.match(output, /the recorder was stopped by signal KILL; starting it again \(restart 1 of 3\)/);
        assert.equal(alive(pids.recorder), false, "the crashed recorder is gone");
        pids.recorder = Number((await readFile(join(directory, "recorder.pid"), "utf8")).trim());
      }
      const started = Date.now();
      if (scenario.signal === "deadline") {
        // What the broker logs when it leaves at the session's deadline.
        await writeFile(join(directory, "broker.log"), "Capture session expired\n");
        process.kill(pids.broker, "SIGTERM");
      } else if (scenario.signal) {
        process.kill(scenario.signal === "browser" ? pids.browser : child.pid, "SIGTERM");
      }
      // More signals at the coordinator, at times counted from the first.
      const repeats = (async () => {
        let waited = 0;
        for (const [at, name] of scenario.again ?? []) {
          await pause(at - waited);
          waited = at;
          try { process.kill(child.pid, name); } catch (error) { if (error.code !== "ESRCH") throw error; }
        }
      })();
      // The launcher waits on the wall clock: its owner poll notices a stopped
      // browser within a second and the shared grace ends within 6 seconds;
      // without a connection, the broker drain ends within 11 more. The slack
      // covers process startup and exit on a loaded machine.
      const bound = (scenario.longest ?? 7000) + 5000;
      const result = await Promise.race([
        exit,
        new Promise((_, reject) => { timer = setTimeout(() => reject(new Error(`${scenario.name} survived ${bound / 1000}-second shutdown bound\n${output}`)), bound); }),
      ]);
      const elapsed = Date.now() - started;
      await repeats;
      assert.equal(result.code, scenario.code, output);
      assert.equal(result.signal, null, output);
      assert.match(output, /Live session cleanup started:/);
      assert.match(output, /Live session cleanup complete\./);
      const markedFailures = output.split("\n").filter(line => line.startsWith("REB_LIVE_SESSION_FAILURE: "));
      if (scenario.recording) {
        const restarted = scenario.crash ? "; the recorder had to be started again 1 time" : "";
        const verdict = `Recording COMPLETE (conditions 1 to 4 hold; condition 5, the decoder, was not run); 2 of 2 streams are whole${restarted}. Report: ${join(directory, "recording-verification.txt")}`;
        const cause = scenario.deadline
          ? "This session reached its capture time limit of 5 seconds (REB_CAPTURE_DURATION_SECONDS), so capture stopped and the session closed."
          : "Brave was closed, so the live session ended.";
        assert.deepEqual(markedFailures, [`REB_LIVE_SESSION_FAILURE: ${cause} Its evidence stays in ${directory}. ${verdict}`]);
        // Brave stops first. The recorder is asked to stop only once Brave is
        // gone, because a page thread that outlived it would wait for nothing.
        const braveEnded = Number(await readFile(join(directory, "browser.term"), "utf8"));
        const recorderAsked = Number(await readFile(join(directory, "recorder.term"), "utf8"));
        assert(recorderAsked >= braveEnded, "the recorder was stopped before the browser");
        assert.match(await readFile(join(directory, "recording-verification.txt"), "utf8"), /result: COMPLETE/);
        // The browser's own account of the recording is passed to the verifier.
        assert.match(await readFile(join(directory, "verifier.arguments"), "utf8"),
          new RegExp(`--browser-status ${join(directory, "recording-browser-status.json").replace(/[.*+?^${}()|[\]\\]/g, "\\$&")} `));
        await access(join(directory, "recording-verification.json"));
      } else if (scenario.signal === "browser") {
        assert.deepEqual(markedFailures, [`REB_LIVE_SESSION_FAILURE: Brave was closed, so the live session ended. Its evidence stays in ${directory}.${scenario.note ?? ""}`]);
        assert(output.indexOf(markedFailures[0]) < output.indexOf("Live session cleanup started:"),
          "The actionable cause must be recorded before teardown diagnostics");
      } else if (!embedded) {
        assert.equal(markedFailures.length, 1, output);
        assert.match(markedFailures[0], /^REB_LIVE_SESSION_FAILURE: Brave exited, but the event broker was still waiting for its capture connection/);
        await access(join(directory, "broker.usr1"));
      } else {
        assert.deepEqual(markedFailures, [], "Cancellation must not invent a diagnosed failure");
      }
      // Only an embedded session owns a handshake file.
      if (embedded) await assert.rejects(access(handshake));
      for (const [role, pid] of Object.entries(pids)) assert.equal(alive(pid), false, `${scenario.name} orphaned ${role} ${pid}\n${output}`);
      if (scenario.browserFirst) {
        const at = async name => Number(await readFile(join(directory, name), "utf8"));
        const browserTerm = await at("browser.term");
        const others = await Promise.all(["broker", "receiver", "ui", "analyzer"].map(role => at(`${role}.term`)));
        // Nothing else hears of the stop until the browser has gone: it quit
        // (`exit`) or was killed after its grace and never wrote an exit.
        assert(Math.min(...others) >= browserTerm, `Helpers were signalled before the browser: ${others} ${browserTerm}`);
        if (scenario.browserFirst === "exit") {
          const gone = await at("browser.exit");
          assert(gone - browserTerm >= 500, `The fixture browser did not take its time to quit: ${gone - browserTerm}ms`);
          assert(Math.min(...others) >= gone, `Helpers were signalled before the browser had exited: ${others} ${gone}`);
        } else {
          assert.match(output, new RegExp(`forcing owned child ${pids.browser} to stop`));
          assert(Math.min(...others) - browserTerm >= 1000, `The stubborn browser was not given its grace: ${others} ${browserTerm}`);
          await assert.rejects(access(join(directory, "browser.exit")));
        }
      }
      if (scenario.stubborn.length) {
        for (const role of scenario.stubborn) assert.match(output, new RegExp(`forcing owned child ${pids[role]} to stop`));
        // Each shared grace is wall-clock time, so stubborn helpers get all of it.
        assert(elapsed >= 10000, `${scenario.name} forced helpers after ${elapsed}ms, before two 5-second graces`);
        for (const together of [["broker", "receiver"], ["ui", "analyzer"]]) {
          const times = await Promise.all(together.map(async role => Number(await readFile(join(directory, `${role}.term`), "utf8"))));
          assert(Math.abs(times[0] - times[1]) < 1500, `${together.join(" and ")} were not signaled together: ${times}`);
        }
      } else if (scenario.signal !== "deadline" && embedded) {
        // The analyzer looks a last time when it is stopped, so whatever writes
        // the stores has to be gone by then.
        const at = async name => Number(await readFile(join(directory, name), "utf8"));
        const written = Math.max(await at("broker.exit"), await at("receiver.exit"));
        assert(await at("analyzer.term") >= written, `${scenario.name} stopped the analyzer before the stores were complete`);
      }
      console.log(`PASS live cleanup ${scenario.name}: ${elapsed}ms, all owned children reaped`);
    } finally {
      clearTimeout(timer);
      try { process.kill(-child.pid, "SIGKILL"); } catch (error) { if (error.code !== "ESRCH") throw error; }
    }
  }
  await rm(temporary, {recursive: true, force: true});
}
