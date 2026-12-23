//! The start answer through the real live session launcher and backend, with
//! stand-ins for the broker, the artifact receiver and a Brave app bundle.
use crate::support::{Mcp, tool_text};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[cfg(unix)]
pub(crate) fn executable(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

/// A Brave app bundle from before handler reads and if ladders: its framework
/// defines the V8 flags a session asks for and does not name the newer
/// dispatch shapes. It holds its profile as a browser does, and runs until the launcher stops it, or until `root` is
/// gone, so a failing test leaves no session behind.
#[cfg(unix)]
pub(crate) fn older_brave(root: &Path) -> PathBuf {
    let bundle = root.join("Brave Browser Development.app/Contents");
    let framework = "Brave Browser Development Framework";
    let versions = bundle.join(format!("Frameworks/{framework}.framework/Versions/1.2.3.4"));
    std::fs::create_dir_all(bundle.join("MacOS")).unwrap();
    std::fs::create_dir_all(&versions).unwrap();
    let names = [
        "reb_ignore_debugger_statements",
        "reb_wasm_br_table_dispatch",
        "reb_wasm_call_indirect_dispatch",
        "reb_js_dispatch_capture",
    ];
    std::fs::write(
        versions.join(framework),
        format!("\0{}\0", names.join("\0")),
    )
    .unwrap();
    let brave = bundle.join("MacOS/Brave Browser Development");
    executable(
        &brave,
        &format!(
            "#!/bin/sh\n# ../Frameworks/{framework}.framework/Versions/1.2.3.4/{framework}\nfor option; do case $option in --user-data-dir=*) ln -sfn \"test-host-$$\" \"${{option#*=}}/SingletonLock\";; esac; done\nwhile [ -d '{}' ]; do sleep 0.2; done\n",
            root.display()
        ),
    );
    brave
}

/// Stand-ins for the helpers of a live session: the two sockets and, for the
/// broker, the store lock it holds for life, which the backend reads as the
/// broker running. They run until `root` is gone.
#[cfg(unix)]
pub(crate) fn stand_ins(root: &Path) {
    let helper = r#"#!/usr/bin/env python3
import fcntl, os, socket, sys, time
options = dict(zip(sys.argv[1::2], sys.argv[2::2]))
if "--token-file" in options and "--trace-store" in options:
    guard = os.open(options["--store"] + ".reb-lock-v1", os.O_WRONLY | os.O_CREAT, 0o600)
    os.write(guard, b"REB_EVIDENCE_GUARD_V1\n")
    fcntl.flock(guard, fcntl.LOCK_EX)
    open(options["--token-file"], "w").close()
listener = socket.socket(socket.AF_UNIX)
listener.bind(options["--socket"])
listener.listen(16)
while os.path.isdir(os.path.dirname(os.path.abspath(sys.argv[0]))):
    time.sleep(0.2)
"#;
    executable(&root.join("socket-helper"), helper);
    executable(&root.join("unused-helper"), "#!/bin/sh\nexit 0\n");
}

/// The real launcher says how many dispatch sites it left out of each session,
/// and the start answer carries that number: two for a site file with two
/// shapes this Brave cannot observe, 0 for a session without a site file.
#[cfg(unix)]
#[test]
fn the_start_answer_counts_the_sites_an_older_brave_left_out() {
    let root = tempfile::tempdir().unwrap();
    let path = |name: &str| root.path().join(name);
    std::fs::create_dir_all(path("home")).unwrap();
    std::fs::create_dir_all(path("Origin Trace.app")).unwrap();
    stand_ins(root.path());
    let brave = older_brave(root.path());
    let site = |anchor: u32, shape: &str| {
        format!(
            r#"{{"anchor_offset":{anchor},"artifact_id":"12","artifact_sha256":"{}","byte_offset":{anchor},"shape":"{shape}","source_length":456,"source_sha256":"{}"}}"#,
            "a".repeat(64),
            "b".repeat(64)
        )
    };
    let sites = path("sites.json");
    std::fs::write(
        &sites,
        format!(
            r#"{{"sites":[{},{},{}],"version":1}}"#,
            site(10, "switch"),
            site(20, "indexed-read"),
            site(30, "compare-chain")
        ),
    )
    .unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_reb-api"));
    command
        .args(["mcp", "--allow-effects", "--allow-session-start"])
        .args(["--require-live", "--timeout", "15"])
        .env("HOME", path("home"))
        .env(
            "REB_LIVE_SESSION_SCRIPT",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/run-live-session.sh"),
        )
        .env("REB_LIVE_SESSION_ROOT", path("sessions"))
        .env("REB_BRAVE_BINARY", &brave)
        .env("REB_BROKER_BINARY", path("socket-helper"))
        .env("REB_ARTIFACT_RECEIVER_BINARY", path("socket-helper"))
        .env("REB_DECODER_BINARY", path("unused-helper"))
        .env(
            "REB_ORIGIN_TRACE_BACKEND",
            env!("CARGO_BIN_EXE_origin-trace-backend"),
        )
        .env("REB_VM_ANALYZER", env!("CARGO_BIN_EXE_origin-trace-vm"))
        .env("REB_ORIGIN_TRACE_APP", path("Origin Trace.app"))
        .env("REB_OPEN_COMMAND", "true")
        .env("REB_API_COLLECTION_STORE", path("collection.json"))
        .env("REB_LOCAL_ANALYST_STORE", path("analyst.json"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut mcp = Mcp::from_command(&mut command);

    for (arguments, left_out) in [
        (
            json!({"js_dispatch_sites": sites, "timeout_seconds": 60}),
            2,
        ),
        (json!({"timeout_seconds": 60}), 0),
    ] {
        let started = mcp.request(
            "tools/call",
            json!({"name": "start_live_session", "arguments": arguments}),
        );
        assert_eq!(
            started["result"]["isError"],
            false,
            "{}",
            tool_text(&started)
        );
        let session = &started["result"]["structuredContent"];
        assert_eq!(
            session["js_dispatch_sites_left_out"],
            Value::from(left_out),
            "{arguments}"
        );
        let ended = mcp.request(
            "tools/call",
            json!({"name": "session_action", "arguments": {"body": {"action": "end", "confirm": true}}}),
        );
        assert_eq!(ended["result"]["isError"], false, "{}", tool_text(&ended));
    }
    // What the last session stored is read once its launcher has ended.
    let context = mcp.request("tools/call", json!({"name": "get_session_context"}));
    let context = &context["result"]["structuredContent"];
    assert_eq!(context["capture_mode"], "idle", "{context}");
}
