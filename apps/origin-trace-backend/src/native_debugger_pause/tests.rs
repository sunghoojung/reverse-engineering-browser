//! The backend's side of the socket against the contract peer and stand-in
//! peers: refusals before anything is sent, the round trip, the peer's
//! framing guard, and replies that must not read as results.

use super::peer::{decode_request, encode_reply};
use super::*;
use std::{os::unix::net::UnixListener, time::Instant};
use wire::{OP_RESUME, OP_SELECT_DOCUMENT};

#[test]
fn without_a_socket_the_state_is_unsupported_and_nothing_is_sent() {
    let pause = NativeDebuggerPause::new(None);
    let state = pause.state();
    assert_eq!(state["availability"], "unsupported");
    assert_eq!(state["reason"], "browser_debugger_unsupported");
    assert_eq!(state["document"], Value::Null);
    assert_eq!(state["pause"], Value::Null);
    let error = pause
        .action(&json!({"action": "resume", "target_id": "22",
            "lease_id": "1"}))
        .unwrap_err();
    assert_eq!(error.status, 503);
    assert!(error.message.contains("no page paused, stepped or resumed"));
}

#[test]
fn a_missing_peer_is_unavailable_not_an_idle_debugger() {
    let directory = tempfile::tempdir().expect("a private directory");
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private");
    let socket = directory.path().join("absent.sock");
    let pause = NativeDebuggerPause::new(Some(socket));
    let state = pause.state();
    assert_eq!(state["availability"], "unsupported");
    assert_eq!(state["reason"], "peer_unavailable");
    assert_eq!(state["breakpoints"], json!([]));
    let error = pause
        .action(&json!({"action": "resume", "target_id": "22",
            "lease_id": "1"}))
        .unwrap_err();
    assert_eq!(error.status, 503);
}

/// A stand-in peer that takes one request and answers it with `reply`, or
/// takes it and says nothing until the client gives up.
fn stand_in(reply: Option<Value>) -> (tempfile::TempDir, NativeDebuggerPause) {
    let directory = tempfile::tempdir().expect("a private directory");
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private");
    let socket = directory.path().join("peer.sock");
    let listener = UnixListener::bind(&socket).expect("bind");
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600)).expect("private");
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("a client");
        let mut header = [0u8; REQUEST_HEADER];
        stream.read_exact(&mut header).expect("a request");
        let request = decode_request(&header).expect("the client frames correctly");
        match reply {
            Some(body) => {
                let paused = body["paused"] == true;
                let body = serde_json::to_vec(&body).expect("json");
                let reply = encode_reply(request.id, Status::Ok, paused, false, &body);
                write_all(&mut stream, &reply).expect("the client reads");
            }
            // The client closes its end once it stops waiting.
            None => drop(stream.read(&mut header)),
        }
    });
    (directory, NativeDebuggerPause::new(Some(socket)))
}

/// A browser that took the read and did not answer says nothing about the
/// page, so the state does not say the page runs.
#[test]
fn a_state_that_was_not_read_is_unknown_and_never_running() {
    let (_directory, pause) = stand_in(None);
    let started = Instant::now();
    let state = pause.state();
    assert!(started.elapsed() < Duration::from_secs(4), "{state}");
    assert_eq!(state["availability"], "unknown");
    assert_eq!(state["reason"], "peer_not_answering");
    assert_eq!(state["paused"], Value::Null, "not the same as running");
    assert_eq!(state["exceptions"], Value::Null);

    let (_directory, pause) = stand_in(Some(json!({"paused": true})));
    let state = pause.state();
    assert_eq!(state["availability"], "unknown", "an answer cut short");
    assert_eq!(state["paused"], Value::Null);
}

/// The browser answers for a page that does not: the last state it was told,
/// marked. An older browser says nothing about it, and stays readable.
#[test]
fn what_the_browser_says_for_a_silent_page_is_passed_on() {
    let mut told = Engine::new().state_value();
    told["paused"] = json!(true);
    told["renderer"] = json!("not_answering");
    let (_directory, pause) = stand_in(Some(told.clone()));
    let state = pause.state();
    assert_eq!(state["availability"], "available");
    assert_eq!(state["renderer"], "not_answering");
    assert_eq!(state["paused"], true);

    for field in [
        "renderer",
        "replaced_document",
        "pause_pending",
        "stopped_elsewhere",
    ] {
        told.as_object_mut().expect("an object").remove(field);
    }
    let (_directory, pause) = stand_in(Some(told));
    let state = pause.state();
    assert_eq!(state["availability"], "available");
    assert!(state.get("renderer").is_none(), "{state}");
}

#[test]
fn a_world_readable_socket_is_refused_before_anything_is_sent() {
    let peer = Peer::spawn(Engine::new()).expect("the contract peer starts");
    std::fs::set_permissions(peer.socket(), std::fs::Permissions::from_mode(0o666))
        .expect("relax the socket");
    let pause = NativeDebuggerPause::new(Some(peer.socket().to_path_buf()));
    assert_eq!(pause.state()["reason"], "peer_unavailable");
    let error = pause
        .action(&json!({"action": "resume", "target_id": "22",
            "lease_id": "1"}))
        .unwrap_err();
    assert_eq!(error.status, 503);
    assert!(error.message.contains("private user socket"));
}

#[test]
fn the_socket_round_trip_matches_the_engine() {
    let peer = Peer::spawn(Engine::new()).expect("the contract peer starts");
    let pause = NativeDebuggerPause::new(Some(peer.socket().to_path_buf()));
    let state = pause.state();
    assert_eq!(state["availability"], "available");
    assert_eq!(state["reason"], Value::Null);
    assert_eq!(state["document"], Value::Null);

    let select = pause
        .action(&json!({"action": "select_document", "target_id": "22", "confirm_pause": true}))
        .expect("the peer answered");
    assert_eq!(select["status"], "ok");
    assert_eq!(select["paused"], false);
    assert_eq!(select["resumed"], false);
    assert_eq!(select["pause"], Value::Null);

    pause
        .action(&json!({"action": "set_breakpoint", "target_id": "22",
            "script_id": FIXTURE_SCRIPT_ID, "line": 7, "column": 4,
            "condition": "item === 2", "confirm_pause": true}))
        .expect("the peer answered");
    peer.with_engine(|engine| engine.run());
    let state = pause.state();
    assert_eq!(state["paused"], true);
    assert_eq!(state["pause"]["frames"][0]["function_name"], "collect");
    let lease = state["lease"]["lease_id"]
        .as_str()
        .expect("a lease")
        .to_owned();

    let stale = pause
        .action(&json!({"action": "resume", "target_id": "99", "lease_id": lease}))
        .expect("the peer answered");
    assert_eq!(stale["status"], "stale_document");
    assert_eq!(stale["paused"], true);

    let resumed = pause
        .action(&json!({"action": "resume", "target_id": "22",
            "lease_id": lease}))
        .expect("the peer answered");
    assert_eq!(resumed["status"], "ok");
    assert_eq!(resumed["resumed"], true);
    assert_eq!(resumed["paused"], false);
    // The page runs on after the reply, on the peer's own clock.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !peer.with_engine(|engine| engine.finished()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(peer.with_engine(|engine| engine.finished()));
}

/// The peer's own framing guard: a header it cannot decode, an operation
/// past the socket's range, and a body whose action is not the operation.
#[test]
fn the_peer_refuses_a_frame_it_cannot_decode() {
    use std::io::Write;
    let peer = Peer::spawn(Engine::new()).expect("the contract peer starts");
    let frame = |magic: u32, version: u16, op: u16, id: u64, body: &[u8]| {
        let mut request = Vec::new();
        request.extend_from_slice(&magic.to_le_bytes());
        request.extend_from_slice(&version.to_le_bytes());
        request.extend_from_slice(&op.to_le_bytes());
        request.extend_from_slice(&id.to_le_bytes());
        request.extend_from_slice(&FIXTURE_TARGET.to_le_bytes());
        request.extend_from_slice(&0u64.to_le_bytes());
        request.extend_from_slice(&0u64.to_le_bytes());
        request.extend_from_slice(&(body.len() as u32).to_le_bytes());
        request.extend_from_slice(&0u32.to_le_bytes());
        request.extend_from_slice(body);
        request
    };
    let exchange_raw = |request: Vec<u8>| {
        let mut stream = UnixStream::connect(peer.socket()).expect("connect");
        stream.write_all(&request).expect("write");
        let mut header = [0u8; RESPONSE_HEADER];
        stream
            .read_exact(&mut header)
            .expect("the peer always answers");
        decode_response(&header).expect("a decodable reply").status
    };
    let good = br#"{"action":"select_document","confirm_pause":true}"#;
    assert_eq!(
        exchange_raw(frame(0x4142_4344, VERSION, OP_SELECT_DOCUMENT, 1, good)),
        Status::Malformed,
        "another protocol's magic"
    );
    assert_eq!(
        exchange_raw(frame(MAGIC, 2, OP_SELECT_DOCUMENT, 2, good)),
        Status::Malformed,
        "a version this peer does not speak"
    );
    assert_eq!(
        exchange_raw(frame(MAGIC, VERSION, 19, 3, good)),
        Status::Malformed,
        "expire_lease never crosses the socket"
    );
    assert_eq!(
        exchange_raw(frame(MAGIC, VERSION, OP_SELECT_DOCUMENT, 0, good)),
        Status::Malformed,
        "a zero request id"
    );
    let mut reserved = frame(MAGIC, VERSION, OP_SELECT_DOCUMENT, 6, good);
    reserved[24] = 3;
    assert_eq!(
        exchange_raw(reserved),
        Status::Malformed,
        "a second identity in the reserved slot"
    );
    assert_eq!(
        exchange_raw(frame(MAGIC, VERSION, OP_RESUME, 4, good)),
        Status::Malformed,
        "a body whose action is not the operation"
    );
    assert_eq!(
        exchange_raw(frame(MAGIC, VERSION, OP_SELECT_DOCUMENT, 5, b"not json")),
        Status::Malformed,
        "a body that is not JSON"
    );
    // None of that selected anything.
    assert!(!peer.with_engine(|engine| engine.state_value()["document"] != Value::Null));
}

#[test]
fn a_reply_that_disagrees_with_its_header_is_not_a_result() {
    let directory = tempfile::tempdir().expect("a private directory");
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private");
    let socket = directory.path().join("liar.sock");
    let listener = UnixListener::bind(&socket).expect("bind");
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))
        .expect("private socket");
    // Four replies, in the order the asserts below ask for them.
    let bodies: Vec<Vec<u8>> = vec![
        serde_json::to_vec(
            &json!({"action": "step_over", "status": "ok", "paused": true,
            "resumed": false, "lease": Value::Null, "pause": Value::Null,
            "breakpoint": Value::Null, "value": Value::Null, "properties": Value::Null}),
        )
        .expect("json"),
        serde_json::to_vec(&json!({"action": "resume", "status": "not_paused",
            "paused": true, "resumed": false, "lease": Value::Null, "pause": Value::Null,
            "breakpoint": Value::Null, "value": Value::Null, "properties": Value::Null}))
        .expect("json"),
        b"{ not json".to_vec(),
        serde_json::to_vec(&json!({"action": "resume", "status": "ok", "paused": true,
            "resumed": false, "lease": Value::Null, "pause": Value::Null,
            "breakpoint": Value::Null, "value": "a string", "properties": Value::Null}))
        .expect("json"),
    ];
    let server = std::thread::spawn(move || {
        for body in bodies {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut header = [0u8; REQUEST_HEADER];
            if stream.read_exact(&mut header).is_err() {
                return;
            }
            let request = decode_request(&header).expect("the client frames correctly");
            let mut payload = vec![0u8; request.payload_len];
            let _ = stream.read_exact(&mut payload);
            let _ = write_all(
                &mut stream,
                &encode_reply(request.id, Status::Ok, true, false, &body),
            );
        }
    });
    let pause = NativeDebuggerPause::new(Some(socket));
    let command = json!({"action": "resume", "target_id": "22",
        "lease_id": "1"});
    let wrong_action = pause.action(&command).unwrap_err();
    assert_eq!(wrong_action.status, 422);
    assert!(wrong_action.message.contains("did not match the action"));
    let wrong_status = pause.action(&command).unwrap_err();
    assert_eq!(wrong_status.status, 422);
    assert!(wrong_status.message.contains("disagreed with its header"));
    let not_json = pause.action(&command).unwrap_err();
    assert_eq!(not_json.status, 422);
    assert!(not_json.message.contains("was not JSON"));
    // A reply this contract does not define is the peer's fault, not this
    // backend's: the client is told the outcome is unknown and what was
    // wrong with the reply.
    let off_contract = pause.action(&command).unwrap_err();
    assert_eq!(off_contract.status, 422);
    assert!(
        off_contract
            .message
            .contains("does not match this contract")
            && off_contract.message.contains("NativeDebuggerActionResult"),
        "{}",
        off_contract.message
    );
    assert_eq!(off_contract.reason.code, Code::CommandOutcomeUnknown);
    server.join().expect("the stand-in peer finishes");
}
