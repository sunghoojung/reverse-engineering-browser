//! Capture control against a stand-in broker: clearing, stopping, natural
//! ends, stale sockets and contradictory capture flags.
use crate::support::broker::{FakeBroker, capture_action};
use crate::support::{Server, assert_contract_response, jsonl, metadata_event};
use serde_json::{Value, json};
use std::{process::Command, time::Duration};

#[cfg(unix)]
#[tokio::test]
async fn capture_clear_requires_stopped_guards_for_every_output_before_any_truncation() {
    use std::{
        fs,
        os::{fd::AsRawFd, unix::fs::PermissionsExt},
    };
    let socket = tempfile::tempdir().unwrap();
    let server = Server::start_with_args(&[
        "--broker-pid".into(),
        "2147483647".into(),
        "--socket".into(),
        socket.path().join("absent.sock").display().to_string(),
    ])
    .await;
    server.file("events.jsonl", b"legacy bytes\n");
    let clear = || {
        server.action(
            "/api/capture/actions",
            json!({"action":"clear","confirm":true}),
        )
    };
    assert_eq!(clear().await.status(), 503);
    assert_eq!(
        fs::read(server.root.path().join("events.jsonl")).unwrap(),
        b"legacy bytes\n"
    );
    for name in ["events.jsonl", "trace.jsonl", "signals.jsonl"] {
        server.file(name, b"retained bytes\n");
        let guard = format!("{name}.reb-lock-v1");
        server.file(&guard, b"REB_EVIDENCE_GUARD_V1\n");
        fs::set_permissions(
            server.root.path().join(guard),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }
    for name in ["events.jsonl", "trace.jsonl", "signals.jsonl"] {
        let guard = fs::File::open(server.root.path().join(format!("{name}.reb-lock-v1"))).unwrap();
        assert_eq!(
            unsafe { libc::flock(guard.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) },
            0
        );
        assert_eq!(clear().await.status(), 409);
        for path in ["events.jsonl", "trace.jsonl", "signals.jsonl"] {
            assert_eq!(
                fs::read(server.root.path().join(path)).unwrap(),
                b"retained bytes\n"
            );
        }
        // Dropping the file alone can leave the lock held: a child that
        // another test spawns while it is open keeps a copy of the
        // descriptor until its exec, and the lock belongs to the shared open
        // file description. Unlock it here, as frozen::Store does on drop.
        assert_eq!(unsafe { libc::flock(guard.as_raw_fd(), libc::LOCK_UN) }, 0);
        drop(guard);
    }
    assert_eq!(clear().await.status(), 200);
    for path in ["events.jsonl", "trace.jsonl", "signals.jsonl"] {
        assert!(fs::read(server.root.path().join(path)).unwrap().is_empty());
    }
    assert_eq!(clear().await.status(), 200);
}

#[tokio::test]
async fn disconnected_capture_stop_is_not_reported_as_success() {
    let root = tempfile::tempdir().unwrap();
    let server = Server::start_with_args(&[
        "--socket".into(),
        root.path().join("missing.sock").display().to_string(),
        "--broker-pid".into(),
        std::process::id().to_string(),
    ])
    .await;
    let response = server
        .action("/api/capture/actions", json!({"action":"stop"}))
        .await;
    let bytes = assert_contract_response(response, "post", "/api/capture/actions", 409).await;
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["code"],
        "dependency_unavailable"
    );
    // The deliberately absent socket must prevent signaling even a valid PID.
    let context: Value = server
        .get("/api/session/context")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(context["broker_connected"], false);
    assert_eq!(context["capture_mode"], "live");
    assert_eq!(context["live_admission"], "native_capture_unavailable");
}

#[cfg(unix)]
async fn capture_fields(server: &Server) -> Value {
    let health: Value = server.get("/api/health").await.json().await.unwrap();
    let context: Value = server
        .get("/api/session/context")
        .await
        .json()
        .await
        .unwrap();
    let events = server.get("/api/events").await;
    let events: Value =
        serde_json::from_slice(&assert_contract_response(events, "get", "/api/events", 200).await)
            .unwrap();
    let summary: Value = server
        .get("/api/session/summary")
        .await
        .json()
        .await
        .unwrap();
    for document in [&health, &context, &summary] {
        assert_eq!(document["capture_state"], events["capture_state"]);
    }
    assert_eq!(context["broker_connected"], summary["broker_connected"]);
    assert_eq!(events["capture_stopped"], summary["capture_stopped"]);
    if health["capture_mode"] == "live" {
        assert_eq!(health["broker_connected"], context["broker_connected"]);
        assert_eq!(events["broker_connected"], context["broker_connected"]);
    }
    json!({
        "capture_state": events["capture_state"],
        "broker_connected": events["broker_connected"],
        "capture_stopped": events["capture_stopped"],
        "capture_controls_available": events["capture_controls_available"],
        "live_admission": context["live_admission"],
    })
}

/// A crashed broker leaves its socket file. That file is not a broker: the
/// capture reads as lost, its PID is never signaled, and clear is allowed.
#[cfg(unix)]
#[tokio::test]
async fn stale_broker_socket_is_lost_and_its_pid_is_never_signaled() {
    let root = tempfile::tempdir().unwrap();
    let socket = root.path().join("broker.sock");
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    assert!(socket.exists());
    // Stands in for whatever process holds the dead broker's PID now.
    let mut unrelated = Command::new("sleep").arg("60").spawn().unwrap();
    let server = Server::start_with_args(&[
        "--socket".into(),
        socket.display().to_string(),
        "--broker-pid".into(),
        unrelated.id().to_string(),
    ])
    .await;
    let mut broker = FakeBroker::start(server.root.path(), &root.path().join("unused.sock"));
    broker.kill();
    server.file("events.jsonl", &jsonl(&[metadata_event(1)]));
    assert_eq!(
        capture_fields(&server).await,
        json!({"capture_state":"lost","broker_connected":false,"capture_stopped":false,"capture_controls_available":true,"live_admission":"native_capture_unavailable"})
    );
    let refused = capture_action(&server, json!({"action":"stop"}), 409).await;
    assert_eq!(refused["code"], "dependency_unavailable");
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("stop was not dispatched")
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        unrelated.try_wait().unwrap().is_none(),
        "a PID behind a stale socket must never be signaled"
    );
    let cleared = capture_action(&server, json!({"action":"clear","confirm":true}), 200).await;
    assert_eq!(
        cleared,
        json!({"ok":true,"capture_state":"lost","capture_stopped":false,"broker_connected":false})
    );
    assert!(
        std::fs::read(server.root.path().join("events.jsonl"))
            .unwrap()
            .is_empty()
    );
    // The clear journals itself before it deletes anything, so the session
    // says it was cleared and how much went.
    let journal =
        std::fs::read_to_string(server.root.path().join("events.jsonl.cleared-v1.jsonl")).unwrap();
    let entry: Value = serde_json::from_str(journal.lines().next().unwrap()).unwrap();
    assert_eq!(entry["schema"], "reb-clear-journal-v1");
    assert!(entry["events_bytes"].as_u64().unwrap() > 0, "{entry}");
    let verdict: Value = server
        .get("/api/session/completeness")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    let cleared = verdict["causes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cause| cause["code"] == "evidence_cleared")
        .unwrap_or_else(|| panic!("{verdict:#}"));
    assert_eq!(cleared["certainty"], "loss");
    let _ = unrelated.kill();
    let _ = unrelated.wait();
}

/// Stop signals the broker, waits for it to exit, and reports stopped. A
/// broker that ends on its own reads as ended, not as stopped or lost.
#[cfg(unix)]
#[tokio::test]
async fn capture_stop_and_natural_end_follow_the_broker_lifecycle() {
    let root = tempfile::tempdir().unwrap();
    let socket = root.path().join("broker.sock");
    // SIGUSR1 ends `sleep` as it ends the real broker.
    let mut process = Command::new("sleep").arg("60").spawn().unwrap();
    let server = Server::start_with_args(&[
        "--socket".into(),
        socket.display().to_string(),
        "--broker-pid".into(),
        process.id().to_string(),
    ])
    .await;
    let mut broker = FakeBroker::start(server.root.path(), &socket);
    server.file("events.jsonl", &jsonl(&[metadata_event(1)]));
    assert_eq!(
        capture_fields(&server).await,
        json!({"capture_state":"running","broker_connected":true,"capture_stopped":false,"capture_controls_available":true,"live_admission":"ready"})
    );
    let busy = capture_action(&server, json!({"action":"clear","confirm":true}), 409).await;
    assert_eq!(busy["error"], "Stop native capture before clearing events");
    let exited = std::thread::spawn(move || {
        process.wait().unwrap();
        broker.exit();
    });
    let stopped = capture_action(&server, json!({"action":"stop"}), 200).await;
    exited.join().unwrap();
    assert_eq!(
        stopped,
        json!({"ok":true,"capture_state":"stopped","capture_stopped":true,"broker_connected":false})
    );
    assert_eq!(
        capture_fields(&server).await,
        json!({"capture_state":"stopped","broker_connected":false,"capture_stopped":true,"capture_controls_available":true,"live_admission":"native_capture_unavailable"})
    );
    // Stop is idempotent once stopped; clear now succeeds.
    assert_eq!(
        capture_action(&server, json!({"action":"stop"}), 200).await["capture_state"],
        "stopped"
    );
    capture_action(&server, json!({"action":"clear","confirm":true}), 200).await;

    let ended_root = tempfile::tempdir().unwrap();
    let ended_socket = ended_root.path().join("broker.sock");
    let mut process = Command::new("sleep").arg("60").spawn().unwrap();
    let ended = Server::start_with_args(&[
        "--socket".into(),
        ended_socket.display().to_string(),
        "--broker-pid".into(),
        process.id().to_string(),
    ])
    .await;
    let mut broker = FakeBroker::start(ended.root.path(), &ended_socket);
    assert_eq!(capture_fields(&ended).await["capture_state"], "running");
    broker.exit();
    assert_eq!(
        capture_fields(&ended).await,
        json!({"capture_state":"ended","broker_connected":false,"capture_stopped":false,"capture_controls_available":true,"live_admission":"native_capture_unavailable"})
    );
    let refused = capture_action(&ended, json!({"action":"stop"}), 409).await;
    assert_eq!(refused["code"], "dependency_unavailable");
    assert!(
        process.try_wait().unwrap().is_none(),
        "an ended capture's PID is never signaled"
    );
    let _ = process.kill();
    let _ = process.wait();
}

/// A stop that times out was still delivered. The capture stays
/// stop_requested, and the broker's later exit reads as stopped.
#[cfg(unix)]
#[tokio::test]
async fn timed_out_stop_stays_requested_until_the_broker_exits() {
    let root = tempfile::tempdir().unwrap();
    let socket = root.path().join("broker.sock");
    let mut process = Command::new("/bin/sh")
        .args(["-c", "trap '' USR1; exec sleep 60"])
        .spawn()
        .unwrap();
    let server = Server::start_with_args(&[
        "--socket".into(),
        socket.display().to_string(),
        "--broker-pid".into(),
        process.id().to_string(),
    ])
    .await;
    let mut broker = FakeBroker::start(server.root.path(), &socket);
    let late = capture_action(&server, json!({"action":"stop"}), 408).await;
    assert_eq!(late["code"], "timeout");
    assert_eq!(
        capture_fields(&server).await,
        json!({"capture_state":"stop_requested","broker_connected":true,"capture_stopped":false,"capture_controls_available":true,"live_admission":"ready"})
    );
    capture_action(&server, json!({"action":"clear","confirm":true}), 409).await;
    let _ = process.kill();
    let _ = process.wait();
    broker.exit();
    assert_eq!(
        capture_action(&server, json!({"action":"stop"}), 200).await,
        json!({"ok":true,"capture_state":"stopped","capture_stopped":true,"broker_connected":false})
    );
}

/// A PID that was not running when this backend started cannot be
/// confirmed as the broker, so stop is refused while the broker runs.
#[cfg(unix)]
#[tokio::test]
async fn unconfirmed_broker_pid_is_not_signaled() {
    let root = tempfile::tempdir().unwrap();
    let socket = root.path().join("broker.sock");
    let server = Server::start_with_args(&[
        "--socket".into(),
        socket.display().to_string(),
        "--broker-pid".into(),
        i32::MAX.to_string(),
    ])
    .await;
    let _broker = FakeBroker::start(server.root.path(), &socket);
    let refused = capture_action(&server, json!({"action":"stop"}), 409).await;
    assert_eq!(refused["code"], "dependency_unavailable");
    assert_eq!(capture_fields(&server).await["capture_state"], "running");
}

/// Capture mode has one meaning: contradictory flags fail at startup, and
/// a backend without a broker never offers capture controls.
#[tokio::test]
async fn capture_mode_rejects_contradictory_flags() {
    for arguments in [
        &["--socket", "/nonexistent/broker.sock", "--demo-evidence"][..],
        &["--broker-pid", "12345"][..],
    ] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_origin-trace-backend"))
            .args(arguments)
            .args(["--port", "0"])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{arguments:?}");
    }
    for (arguments, mode) in [(&[][..], "idle"), (&["--demo-evidence"][..], "demo")] {
        let server =
            Server::start_with_args(&arguments.iter().map(|a| a.to_string()).collect::<Vec<_>>())
                .await;
        let health: Value = server.get("/api/health").await.json().await.unwrap();
        assert_eq!(health["capture_mode"], mode);
        assert_eq!(health["capture_state"], "not_live");
        let events: Value = server.get("/api/events").await.json().await.unwrap();
        assert_eq!(events["capture_controls_available"], false);
        assert_eq!(events["capture_state"], "not_live");
        let refused: Value = server
            .action("/api/capture/actions", json!({"action":"stop"}))
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(refused["code"], "idle_backend");
    }
}

/// `capture clear` removes a complete recording (SAFETY.md) and says how much,
/// but never while the recorder holds the folder: the refusal leaves the
/// recording and every evidence file as they were.
#[cfg(unix)]
#[tokio::test]
async fn capture_clear_removes_the_recording_only_after_its_recorder_is_gone() {
    use std::{
        fs,
        os::{fd::AsRawFd, unix::fs::PermissionsExt},
    };
    let recording = tempfile::tempdir().unwrap();
    let folder = recording.path().join("recording");
    let write = |relative: &str, bytes: &[u8]| {
        let path = folder.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    };
    write("recorder.lock", b"");
    write("manifest.json", b"{\"closed\":true}");
    write("streams/1/0.rebr", &[7; 1000]);
    for directory in [".", "streams", "streams/1"] {
        fs::set_permissions(folder.join(directory), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let socket = tempfile::tempdir().unwrap();
    let stale = socket.path().join("broker.sock");
    drop(std::os::unix::net::UnixListener::bind(&stale).unwrap());
    let server = Server::start_with_args(&[
        "--socket".into(),
        stale.display().to_string(),
        "--broker-pid".into(),
        "2147483647".into(),
        "--session-request-content".into(),
        "--session-complete-recording".into(),
        "--recording-directory".into(),
        folder.display().to_string(),
    ])
    .await;
    // A broker that was killed: its guard is free and its socket is stale, so
    // only the recorder stands between the clear and the files.
    let mut broker = FakeBroker::start(server.root.path(), &socket.path().join("unused.sock"));
    broker.kill();
    let events = jsonl(&[metadata_event(1)]);
    server.file("events.jsonl", &events);
    let held = fs::File::open(folder.join("recorder.lock")).unwrap();
    assert_eq!(
        unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    let refused = capture_action(&server, json!({"action":"clear","confirm":true}), 409).await;
    assert_eq!(refused["code"], "state_conflict");
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("recorder is still storing"),
        "{refused}"
    );
    assert!(folder.join("streams/1/0.rebr").is_file());
    assert_eq!(
        fs::read(server.root.path().join("events.jsonl")).unwrap(),
        events,
        "a refused clear leaves the events"
    );
    // The kernel releases the lock when its holder goes, however it went.
    assert_eq!(unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_UN) }, 0);
    drop(held);
    let cleared = capture_action(&server, json!({"action":"clear","confirm":true}), 200).await;
    assert_eq!(
        cleared["recording_removed"],
        json!({"files": 3, "bytes": 1015})
    );
    assert!(!folder.exists());
    assert!(
        fs::read(server.root.path().join("events.jsonl"))
            .unwrap()
            .is_empty()
    );
    // Nothing is left to remove, so the answer has nothing to count.
    let again = capture_action(&server, json!({"action":"clear","confirm":true}), 200).await;
    assert!(again.get("recording_removed").is_none(), "{again}");
}
