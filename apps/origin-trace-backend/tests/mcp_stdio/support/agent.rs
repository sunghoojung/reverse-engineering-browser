//! The agent session fixture: a stand-in live session launcher and capture
//! browser for `reb-api mcp` session tools.
use super::Mcp;
use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// A stand-in for run-live-session.sh: it runs the real backend in live mode
/// with the same ready line, TERM cleanup and capture labels, records the
/// switches it was given, and copies the invocation site file it was asked to
/// arm. A stand-in browser records how it was invoked and, like a connected
/// capture browser, adds a native record to the session's store.
#[cfg(unix)]
pub(crate) struct AgentFixture {
    pub(crate) root: tempfile::TempDir,
    home: std::path::PathBuf,
    pub(crate) sessions: std::path::PathBuf,
    pub(crate) socket: std::path::PathBuf,
    pub(crate) record: std::path::PathBuf,
    _broker: std::os::unix::net::UnixListener,
}

#[cfg(unix)]
impl AgentFixture {
    pub(crate) fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let sessions = home.join("sessions");
        std::fs::create_dir_all(&home).unwrap();
        let socket = root.path().join("broker.sock");
        let broker = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let record = root.path().join("brave-args");
        let brave = root.path().join("brave.sh");
        let event = r#"{"protocol_version":3,"session_id":"1","sequence_number":"1","monotonic_time_ns":"1","navigation_id":"1","frame_id":"1","artifact_id":"0","request_id":"1","process_id":7,"category":"network","type":"request_started","payload_encoding":"hex","payload":"","payload_size":0}"#;
        std::fs::write(
            &brave,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{record}'\nfor arg; do case $arg in --user-data-dir=*) profile=${{arg#--user-data-dir=}};; esac; done\nprintf '%s\\n' '{event}' >> \"$(dirname \"$profile\")/events.jsonl\"\n",
                record = record.display()
            ),
        )
        .unwrap();
        let launcher = root.path().join("launcher.sh");
        std::fs::write(
            &launcher,
            format!(
                r#"#!/bin/bash
set -euo pipefail
if [[ -e "$HOME/browser-is-missing" ]]; then
  echo 'REB_LIVE_SESSION_FAILURE: no browser is here'
  exit 1
fi
mkdir -p "$REB_LIVE_SESSION_ROOT"
dir="$REB_LIVE_SESSION_ROOT/$((4242 + $(ls "$REB_LIVE_SESSION_ROOT" | grep -c '^[0-9]*$' || true)))"
mkdir -p "$dir/profile" "$dir/artifacts"
printf '%s\n' "$REB_NATIVE_WASM_DISPATCH $REB_CAPTURE_CATEGORY_MASK $REB_USE_SYSTEM_KEYCHAIN $REB_CONSOLE_DOCUMENT_START $REB_CAPTURE_REQUEST_CONTENT ${{REB_NATIVE_JS_INVOCATION_SITES-unset}} ${{REB_NATIVE_JS_INVOCATION_DIGESTS-unset}}" > "$dir/options"
printf '%s\n' "${{REB_NATIVE_JS_INVOCATION_IF_SUPPORTED-unset}} ${{REB_JS_INVOCATION_SITE_STORE-unset}}" > "$dir/site-store"
printf '%s\n' "${{REB_NATIVE_JS_INVOCATION_LIVE-unset}}" > "$dir/live"
printf '%s\n' "${{REB_NATIVE_REQUEST_STACKS-unset}} ${{REB_NATIVE_REQUEST_STACKS_IF_SUPPORTED-unset}} ${{REB_NATIVE_PROMISE_STACKS-unset}}" > "$dir/stacks"
printf '%s\n' "${{REB_RESEARCH_PROFILE_ROOT-unset}} ${{REB_FRESH_PROFILE-unset}} ${{REB_CAPTURE_DURATION_SECONDS-unset}} ${{REB_NATIVE_QUIET_MODE-unset}} ${{REB_CAPTURE_CANVAS_IMAGES-unset}} ${{REB_CAPTURE_BROWSER_INTERNAL-unset}} ${{REB_CAPTURE_EXTENSION_TRAFFIC-unset}} ${{REB_NATIVE_DEBUGGER-unset}}" > "$dir/session"
printf '%s\n' "${{REB_BRAVE_COMPONENTS-unset}}" > "$dir/lists"
printf '%s\n' "${{REB_COMPLETE_RECORDING-unset}} ${{REB_NATIVE_WASM_EVERY_RECORD-unset}} ${{REB_NATIVE_WASM_CALL_INDIRECT-unset}}" > "$dir/complete"
printf '%s\n' "${{REB_LIGHT_RECORDING-unset}} ${{REB_NATIVE_WASM_DISPATCH-unset}}" > "$dir/light"
labels=()
if [[ -n "${{REB_NATIVE_JS_INVOCATION_SITES-}}" ]]; then
  cp "$REB_NATIVE_JS_INVOCATION_SITES" "$dir/sites"
  labels+=(--js-invocation-session-sites "$REB_NATIVE_JS_INVOCATION_SITES" --js-invocation-session-state armed)
  [[ "$REB_NATIVE_JS_INVOCATION_DIGESTS" == 1 ]] && labels+=(--js-invocation-session-digests)
  # The real launcher's following session, for a Brave that follows revisions.
  if [[ "${{REB_NATIVE_JS_INVOCATION_LIVE-0}}" == 1 ]]; then
    printf '0\n' > "$dir/generation"
    labels+=(--js-invocation-session-generation "$dir/generation")
  fi
fi
# The real launcher's labels.
[[ "$REB_CAPTURE_REQUEST_CONTENT" == 1 ]] && labels+=(--session-request-content)
[[ "$REB_CONSOLE_DOCUMENT_START" == 1 ]] && labels+=(--session-document-start)
[[ "${{REB_NATIVE_REQUEST_STACKS-0}}" == 1 ]] && labels+=(--session-request-stacks)
[[ "${{REB_COMPLETE_RECORDING-0}}" == 1 ]] && labels+=(--session-complete-recording)
[[ "${{REB_LIGHT_RECORDING-0}}" == 1 ]] && labels+=(--session-light-recording)
# A browser can need longer than the rest of the session to hold its profile.
if [[ -e "$HOME/browser-is-slow" ]]; then
  (sleep 3; ln -s "test-host-$$" "$dir/profile/SingletonLock") &
else
  ln -s "test-host-$$" "$dir/profile/SingletonLock"
fi
# The stand-in broker holds its event store guard for its life, as the real
# broker does; the backend reads that lock as the broker running.
guard="$dir/events.jsonl.reb-lock-v1"
printf 'REB_EVIDENCE_GUARD_V1\n' > "$guard"
chmod 600 "$guard"
python3 -I -c 'import fcntl, os, sys, time
fd = os.open(sys.argv[1], os.O_RDONLY)
fcntl.flock(fd, fcntl.LOCK_EX)
open(sys.argv[2], "w").close()
time.sleep(3600)' "$guard" "$dir/broker.ready" &
broker=$!
echo "$broker" > "$dir/broker.pid"
for _ in $(seq 1 400); do [[ -e "$dir/broker.ready" ]] && break; sleep 0.05; done
"{backend}" --port 0 --endpoint-file "$dir/research-ui.endpoint" \
  --active-endpoint-file "$REB_ACTIVE_ENDPOINT_FILE" \
  --store "$dir/events.jsonl" --trace-store "$dir/trace.jsonl" \
  --signal-store "$dir/signals.jsonl" --artifacts "$dir/artifacts" \
  --api-collection "$dir/c.json" --local-analyst "$dir/a.json" \
  --js-invocation-site-store "$REB_JS_INVOCATION_SITE_STORE" \
  --socket "$TEST_BROKER_SOCKET" --brave-binary "$REB_BRAVE_BINARY" \
  --brave-profile "$dir/profile" --launcher-pid "$$" ${{labels[@]+"${{labels[@]}}"}} >/dev/null 2>&1 &
backend=$!
echo "$backend" > "$dir/backend.pid"
# The real launcher's words when it found no browser left to close.
trap '[[ -e "$dir/browser-closed" ]] && echo "Live session cleanup started: browser=none broker=$broker"; kill "$broker" 2>/dev/null || true; wait "$broker" 2>/dev/null || true; kill "$backend" 2>/dev/null; wait "$backend" 2>/dev/null; echo ended > "$dir/ended"; while [[ -e "$HOME/storing-is-slow" ]]; do sleep 0.1; done; exit 0' TERM
for _ in $(seq 1 400); do [[ -s "$dir/research-ui.endpoint" ]] && break; sleep 0.05; done
echo "Origin Trace live session $(basename "$dir")"
# A test that fails before it ends this session removes the root without
# stopping it. The backend waits on this launcher, so stop it here instead of
# leaving both running.
while kill -0 "$backend" 2>/dev/null && [[ -d "$dir" ]]; do sleep 0.2; done
if [[ ! -d "$dir" ]]; then
  kill "$broker" "$backend" 2>/dev/null || true
  exit 0
fi
wait "$backend"
"#,
                backend = env!("CARGO_BIN_EXE_origin-trace-backend")
            ),
        )
        .unwrap();
        for script in [&brave, &launcher] {
            std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self {
            home,
            sessions,
            socket,
            record,
            _broker: broker,
            root,
        }
    }

    /// `reb-api mcp` that may start sessions, run from a shell whose
    /// environment carries every capture switch the packaged app sets. None
    /// of them may reach an agent session.
    pub(crate) fn mcp(&self) -> Mcp {
        self.mcp_with(&["--allow-effects", "--allow-session-start"])
    }

    pub(crate) fn mcp_with(&self, admission: &[&str]) -> Mcp {
        let mut command = Command::new(env!("CARGO_BIN_EXE_reb-api"));
        command
            .arg("mcp")
            .args(admission)
            .args(["--require-live", "--timeout", "15"])
            .env("HOME", &self.home)
            .env(
                "REB_LIVE_SESSION_SCRIPT",
                self.root.path().join("launcher.sh"),
            )
            .env("REB_LIVE_SESSION_ROOT", &self.sessions)
            .env("REB_BRAVE_BINARY", self.root.path().join("brave.sh"))
            .env(
                "REB_ORIGIN_TRACE_BACKEND",
                env!("CARGO_BIN_EXE_origin-trace-backend"),
            )
            .env("REB_CONSOLE_DOCUMENT_START", "1")
            .env("REB_CAPTURE_REQUEST_CONTENT", "1")
            .env(
                "REB_NATIVE_JS_INVOCATION_SITES",
                self.root.path().join("sites.json"),
            )
            .env("REB_NATIVE_JS_INVOCATION_DIGESTS", "1")
            .env("REB_NATIVE_JS_INVOCATION_IF_SUPPORTED", "1")
            .env("REB_NATIVE_REQUEST_STACKS", "1")
            .env("REB_NATIVE_REQUEST_STACKS_IF_SUPPORTED", "1")
            .env("REB_NATIVE_PROMISE_STACKS", "1")
            .env("REB_CAPTURE_DURATION_SECONDS", "60")
            .env(
                "REB_RESEARCH_PROFILE_ROOT",
                self.root.path().join("app-profiles"),
            )
            .env("REB_FRESH_PROFILE", "1")
            // Only a session that names the pausing debugger turns it on.
            .env("REB_NATIVE_DEBUGGER", "1")
            // Likewise complete recording, which slows the page and keeps content.
            .env("REB_COMPLETE_RECORDING", "1")
            .env("REB_LIGHT_RECORDING", "1")
            // Filter lists change what a page loads, and no option names them.
            .env("REB_BRAVE_COMPONENTS", self.root.path().join("lists"))
            .env("REB_CAPTURE_BROWSER_INTERNAL", "1")
            .env("REB_CAPTURE_EXTENSION_TRAFFIC", "1")
            .env(
                "REB_JS_INVOCATION_SITE_STORE",
                self.root.path().join("app-sites.json"),
            )
            .env("TEST_BROKER_SOCKET", &self.socket)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        Mcp::from_command(&mut command)
    }

    pub(crate) fn session(&self, id: &str) -> std::path::PathBuf {
        self.sessions.join(id)
    }

    pub(crate) fn home(&self) -> &std::path::Path {
        &self.home
    }

    /// The folder agent sessions share, inside the session root this fixture
    /// names.
    pub(crate) fn agent_sessions(&self) -> std::path::PathBuf {
        self.sessions.join("agent-sessions")
    }

    /// The capture browser is closed by hand: its launcher finds it gone and
    /// stops the session.
    pub(crate) fn close_browser(&self, id: &str) {
        let session = self.session(id);
        std::fs::write(session.join("browser-closed"), "").unwrap();
        let lock = std::fs::read_link(session.join("profile/SingletonLock")).unwrap();
        let launcher = lock.to_str().unwrap().rsplit_once('-').unwrap().1;
        assert!(
            Command::new("kill")
                .arg(launcher)
                .status()
                .unwrap()
                .success()
        );
    }

    /// The backend is gone at once, with whatever it was answering.
    pub(crate) fn kill_backend(&self, id: &str) {
        let backend = std::fs::read_to_string(self.session(id).join("backend.pid")).unwrap();
        assert!(
            Command::new("kill")
                .args(["-9", backend.trim()])
                .status()
                .unwrap()
                .success()
        );
    }

    pub(crate) fn wait_ended(&self, id: &str) {
        let path = self.session(id).join("ended");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !path.exists() {
            assert!(
                Instant::now() < deadline,
                "the launcher was not asked to stop"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
