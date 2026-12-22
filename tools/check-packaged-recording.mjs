// Starts a complete recording session through the packaged launcher and proves
// the bundle's own recorder and verifier are the ones it uses.
//
// The browser is a stand-in bundle: it holds every name the launcher looks for
// in Brave's image, then runs the disposable browser the other launcher checks
// use, without the switches that lead to the recorder. That browser is the
// release's own Brave in the release workflow, which would record a page that
// opens before the check ends it. So the recording has no streams, always. That
// is the point: what is proved is the packaged start (the recorder from the
// bundle holds the folder and its lock, the backend reports the mode) and the
// packaged end (the verifier from the bundle writes the verdict in the summary
// and the report files). The lock is what makes capture clear refuse while the
// recorder runs. A stream's words need a Brave build that defines the recorder
// (docs/development/complete-recording-live-check.md).
//
//   node tools/check-packaged-recording.mjs [path/to/Origin Trace.app]
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { mkdtemp, mkdir, readFile, readdir, rm, writeFile, access } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const wait = (ms) => new Promise((resolveWait) => setTimeout(resolveWait, ms));
const quote = (text) => `'${text.replaceAll("'", "'\\''")}'`;

// Brave's image is searched for the names the launcher relies on. The stand-in
// image holds each name the packaged launcher itself looks for, so it never
// goes stale against the launcher: the names that begin with reb, and the name
// of every V8 flag the launcher asks for, which preflight.sh looks for in the
// V8 image with its dashes as underscores. A flag need not begin with reb: V8's
// own --code-cache-source-hash-sha256 is asked for by a complete recording.
async function standInBrowser(directory, browser, contents) {
  const preflight = await readFile(join(contents, "Resources/live-session/preflight.sh"), "utf8");
  const names = new Set(["reb-recorder-socket"]);
  for (const match of preflight.matchAll(/\breb[-_][a-z0-9_-]+/g)) names.add(match[0].replaceAll("-", "_"));
  const flags = [...preflight.matchAll(/^\s*add_native_js_flag\s+--([a-z0-9-]+)/gm)].map((match) => match[1]);
  // The launcher names its flags with one call each. A rewrite of that call
  // that this pattern no longer reads would leave the stand-in without them
  // again, so finding none is a failure of this check, not an empty list.
  assert(flags.length >= 2 && flags.includes("reb-recording"), `no V8 flag was read from preflight.sh: ${flags}`);
  for (const flag of flags) names.add(flag.replaceAll("-", "_"));
  const bundle = join(directory, "Stand-in Brave.app");
  const framework = join(bundle, "Contents/Frameworks/Stand-in Framework.framework/Versions/1");
  await mkdir(join(bundle, "Contents/MacOS"), { recursive: true });
  await mkdir(framework, { recursive: true });
  await writeFile(join(framework, "Stand-in Framework"), [...names].join("\n") + "\n");
  const executable = join(bundle, "Contents/MacOS/Stand-in Brave");
  // The launcher reads the framework's path from the executable, as it does
  // from Brave's. A recording Brave without these two switches records nothing.
  await writeFile(
    executable,
    `#!/bin/sh\n# ../Frameworks/Stand-in Framework.framework/Versions/1/Stand-in Framework
for argument do
  shift
  case $argument in
    --reb-complete-recording | --reb-recorder-socket=*) ;;
    *) set -- "$@" "$argument" ;;
  esac
done
exec ${quote(browser)} --headless=new --disable-gpu "$@"
`,
    { mode: 0o700 },
  );
  return executable;
}

function processesOf(binary) {
  const listing = execFileSync("/bin/ps", ["-axo", "pid=,command="], { encoding: "utf8" });
  return listing.split("\n").filter((line) => line.includes(`${binary} `));
}

export async function checkPackagedRecording({ app, browser, environment }) {
  const contents = join(app, "Contents");
  const directory = await mkdtemp(join(tmpdir(), "origin-trace-recording-"));
  try {
    const standIn = await standInBrowser(directory, browser, contents);
    const handshake = join(directory, "handshake");
    const sessions = join(directory, "sessions");
    const recorder = join(contents, "MacOS/OriginTraceRecorder");
    const scenario = {
      ...environment,
      REB_BRAVE_BINARY: standIn,
      REB_SESSION_HANDSHAKE: handshake,
      REB_LIVE_SESSION_ROOT: sessions,
      REB_ACTIVE_ENDPOINT_FILE: join(directory, "active.endpoint"),
      REB_COMPLETE_RECORDING: "1",
      // The app names its bundled helpers; the bundle has no build/ beside it
      // for the launcher to fall back on.
      REB_RECORDER_BINARY: recorder,
      REB_RECORDING_VERIFY_BINARY: join(contents, "MacOS/OriginTraceRecordingVerify"),
    };
    // A complete recording keeps what these switches would narrow, so it
    // refuses them; the launcher turns the modes on.
    for (const name of ["REB_NATIVE_REQUEST_STACKS", "REB_NATIVE_WASM_DISPATCH", "REB_NATIVE_WASM_CALL_INDIRECT"]) {
      delete scenario[name];
    }
    const child = spawn(join(contents, "Resources/run-live-session.sh"), [], {
      cwd: directory,
      env: scenario,
      detached: true,
    });
    let output = "";
    for (const pipe of [child.stdout, child.stderr]) pipe.on("data", (chunk) => (output += chunk));
    const exited = new Promise((resolveExit, reject) => {
      child.once("exit", (code) => resolveExit(code));
      child.once("error", reject);
    });
    let endpoint;
    let summary;
    try {
      const deadline = Date.now() + 120000;
      while (Date.now() < deadline && !endpoint) {
        try {
          endpoint = (await readFile(handshake, "utf8")).trim();
        } catch {}
        assert.equal(child.exitCode, null, `the packaged launcher ended before it was ready:\n${output.slice(-4000)}`);
        if (!endpoint) await wait(100);
      }
      assert(endpoint, `the packaged launcher never published its endpoint:\n${output.slice(-4000)}`);
      const [session] = await readdir(sessions);
      const folder = join(sessions, session, "recording");
      // The recorder that holds the folder is the bundle's.
      const running = processesOf(recorder).filter((line) => line.includes(folder));
      assert.equal(running.length, 1, `exactly one OriginTraceRecorder stores into ${folder}:\n${output.slice(-4000)}`);
      await access(join(folder, "recorder.lock"));
      const context = await (await fetch(new URL("/api/session/context", endpoint))).json();
      assert.equal(
        context.capture_options?.complete_recording,
        true,
        `the backend reports the recording mode: ${JSON.stringify(context.capture_options)}`,
      );
      // The recorder holds recorder.lock while it runs, which is what makes
      // capture clear refuse (apps/origin-trace-backend/src/recording_clear.rs).
      // A second holder of the lock is turned away, so the lock is really held.
      const probe = [
        "import fcntl, sys",
        "handle = open(sys.argv[1], 'rb')",
        "try:",
        "    fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)",
        "    print('free')",
        "except BlockingIOError:",
        "    print('held')",
      ].join("\n");
      assert.equal(
        execFileSync("python3", ["-c", probe, join(folder, "recorder.lock")], { encoding: "utf8" }).trim(),
        "held",
        "the recorder holds the folder's lock while it runs",
      );
      await access(join(folder, "manifest.json"));
      summary = { session, folder };
    } finally {
      try {
        process.kill(-child.pid, "SIGTERM");
      } catch {}
    }
    // Cleared once the launcher ends: a pending timer would hold this process.
    let overdue;
    const code = await Promise.race([
      exited,
      new Promise((_, reject) => {
        overdue = setTimeout(() => {
          try {
            process.kill(-child.pid, "SIGKILL");
          } catch {}
          reject(new Error(`the packaged launcher did not end after SIGTERM:\n${output.slice(-4000)}`));
        }, 180000);
      }),
    ]).finally(() => clearTimeout(overdue));
    assert.notEqual(code, null, output.slice(-4000));
    // The stand-in never reaches the recorder, so the recording has no stream
    // and the launcher must not call that complete.
    assert.match(output, /Recording EMPTY \(0 of 0 streams are whole\): no page thread stored a stream/, output.slice(-4000));
    assert.match(output, /Report: .*recording-verification\.txt/, output.slice(-4000));
    const session = join(sessions, summary.session);
    const report = JSON.parse(await readFile(join(session, "recording-verification.json"), "utf8"));
    assert.equal(report.complete, false, "a recording of no stream is not complete");
    assert.equal(report.closed, true);
    assert.deepEqual(report.unlisted_streams, []);
    assert.match(await readFile(join(session, "recording-verification.txt"), "utf8"), /result: NOT COMPLETE/);
    assert.match(await readFile(join(session, "recording-verification.txt"), "utf8"), /it holds no stream, so nothing was recorded/);
    assert.equal(processesOf(recorder).filter((line) => line.includes(summary.folder)).length, 0, "the recorder ended with the session");
    console.log("PASS packaged complete recording: the bundle's recorder held the folder and its lock while it ran, and the bundle's verifier wrote the end verdict (stand-in browser, no streams: not live Brave acceptance)");
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const root = resolve(fileURLToPath(new URL("..", import.meta.url)));
  const app = resolve(process.argv[2] ?? join(root, "build/Origin Trace.app"));
  const browser =
    process.env.ORIGIN_TRACE_TEST_BROWSER ?? "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser";
  const handshakeDirectory = await mkdtemp(join(tmpdir(), "origin-trace-recording-env-"));
  try {
    await checkPackagedRecording({
      app,
      browser,
      environment: {
        ...process.env,
        REB_EMBEDDED_SESSION: "1",
        REB_SESSION_OWNER_PID: String(process.pid),
        REB_USE_SYSTEM_KEYCHAIN: "0",
        REB_API_COLLECTION_STORE: join(handshakeDirectory, "collection.json"),
        REB_LOCAL_ANALYST_STORE: join(handshakeDirectory, "analyst.json"),
        REB_NATIVE_QUIET_MODE: "0",
        ...Object.fromEntries(
          Object.entries({
            REB_BROKER_BINARY: "OriginTraceEventBroker",
            REB_ARTIFACT_RECEIVER_BINARY: "OriginTraceArtifactReceiver",
            REB_HEAP_SNAPSHOT_BINARY: "OriginTraceHeapSnapshot",
            REB_DECODER_BINARY: "OriginTraceDecoder",
            REB_ORIGIN_TRACE_BACKEND: "OriginTraceBackend",
            REB_VM_ANALYZER: "OriginTraceVMAnalyzer",
            REB_DEOBFUSCATOR_WORKER: "OriginTraceDeobfuscator",
          }).map(([name, helper]) => [name, join(app, "Contents/MacOS", helper)]),
        ),
      },
    });
  } finally {
    await rm(handshakeDirectory, { recursive: true, force: true });
  }
}
