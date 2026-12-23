//! The recording routes over HTTP: the contract answers for a session with a
//! recording and one without, a clear that removes the recording and the
//! index built from it, and evidence packages that never hold a recording.
use crate::support::evidence_packages::{EXPORT_PACKAGE_ROUTE, prepare_export_fixture};
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A stream that has its `stream_begin` and `stream_end` and nothing else, in
/// the one chunk the contract's container holds, with its manifest.
pub(crate) fn write_recording(server: &Server) {
    write_recording_of(server, "recording", 1, 3);
}

/// The same in another folder, with the version and the coverage its
/// `stream_begin` names.
fn write_recording_of(server: &Server, folder: &str, version: u64, coverage: u64) {
    let header =
        |kind: u64, count: u64, payload: u64| 1u64 << 63 | kind << 56 | count << 48 | payload;
    let words = [
        header(0x01, 4, version),
        1_000,
        0x000f_0007_0001_0002,
        0xabcd,
        coverage,
        header(0x08, 1, 2),
        5,
    ];
    let mut chunk = Vec::new();
    chunk.extend_from_slice(b"REBCHNK1");
    chunk.extend_from_slice(&1u32.to_le_bytes());
    chunk.extend_from_slice(&0u32.to_le_bytes());
    chunk.extend_from_slice(&1u64.to_le_bytes());
    chunk.extend_from_slice(&0u64.to_le_bytes());
    chunk.extend_from_slice(&0u64.to_le_bytes());
    chunk.extend_from_slice(&(words.len() as u64).to_le_bytes());
    chunk.resize(64, 0);
    let body: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    chunk.extend_from_slice(&body);
    server.file(&format!("{folder}/streams/1/0.rebr"), &chunk);
    let manifest = json!({
        "schema": "reb-recording-manifest-v1", "session_id": "42", "closed": true,
        "incomplete": [],
        "streams": [{
            "stream": 1, "process_id": 501, "thread_id": 7, "thread_kind": 1,
            "state": "ended", "words": words.len(), "discarded_words": 0,
            "chunks": [{"words": words.len(), "sha256": hex::encode(Sha256::digest(&body))}],
        }],
    });
    server.file(
        &format!("{folder}/manifest.json"),
        manifest.to_string().as_bytes(),
    );
}

/// The listing, read again until the background worker has indexed the stream
/// far enough for a verdict: a request never waits for the index.
pub(crate) async fn whole_listing(server: &Server) -> Value {
    whole_listing_at(server, "/api/recording/streams").await
}

async fn whole_listing_at(server: &Server, path: &str) -> Value {
    for _ in 0..400 {
        let response = server.get(path).await;
        let bytes = assert_contract_response(response, "get", "/api/recording/streams", 200).await;
        let answer: Value = serde_json::from_slice(&bytes).unwrap();
        if answer["streams"][0]["verdict"]["verdict"] != "pending" {
            return answer;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the worker never finished indexing the stream");
}

#[tokio::test]
async fn a_session_without_a_recording_answers_by_contract() {
    let server = Server::start().await;
    let response = server.get("/api/recording/streams").await;
    let bytes = assert_contract_response(response, "get", "/api/recording/streams", 200).await;
    let answer: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(answer["recorded"], false);
    assert_eq!(answer["streams"], json!([]));
    for (path, route) in [
        (
            "/api/recording/functions?stream=1",
            "/api/recording/functions",
        ),
        ("/api/recording/steps?stream=1", "/api/recording/steps"),
        (
            "/api/recording/site?stream=1&kind=js&id=1&offset=0",
            "/api/recording/site",
        ),
        (
            "/api/recording/dispatchers?stream=1",
            "/api/recording/dispatchers",
        ),
        (
            "/api/recording/locate?stream=1&process_id=1&sequence=1",
            "/api/recording/locate",
        ),
    ] {
        let response = server.get(path).await;
        assert_contract_response(response, "get", route, 404).await;
    }
    let response = server.get("/api/recording/streams?stream=1").await;
    assert_contract_response(response, "get", "/api/recording/streams", 400).await;
}

#[tokio::test]
async fn a_whole_stream_is_listed_with_its_verdict_and_unknown_streams_are_not_found() {
    let server = Server::start().await;
    write_recording(&server);
    let answer = whole_listing(&server).await;
    assert_eq!(answer["recorded"], true);
    let stream = &answer["streams"][0];
    assert_eq!(stream["stream"], 1);
    assert_eq!(stream["state"], "ended");
    assert_eq!(stream["verdict"]["verdict"], "whole", "{stream:#}");
    assert_eq!(stream["verdict"]["coverage"]["javascript"], true);
    assert_eq!(stream["verdict"]["coverage"]["wasm"], true);
    // The control flow is whole; the outside inputs have a verdict of their
    // own, counted by reason, and so has the recording.
    let inputs = &stream["verdict"]["inputs"];
    assert_eq!(inputs["marked"], 0, "{inputs:#}");
    assert_eq!(inputs["marks_by_reason"]["too_many"], 0, "{inputs:#}");
    assert_eq!(answer["recording"]["inputs"]["streams"], 1);
    assert!(["held", "not_held"].contains(&inputs["state"].as_str().unwrap()));
    // A step page of a stream with no step is empty and at its end.
    let response = server
        .get("/api/recording/steps?stream=1&detail=instruction")
        .await;
    let bytes = assert_contract_response(response, "get", "/api/recording/steps", 200).await;
    let page: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(page["items"], json!([]));
    assert_eq!(page["at_end"], true);
    let response = server.get("/api/recording/steps?stream=9").await;
    assert_contract_response(response, "get", "/api/recording/steps", 404).await;
    let response = server.get("/api/recording/functions?stream=1").await;
    let bytes = assert_contract_response(response, "get", "/api/recording/functions", 200).await;
    let functions: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(functions["functions"], json!([]));
}

/// An index that is damaged under a running backend is built again before the
/// read that meets the damage is answered. The recording was never in doubt.
#[tokio::test]
async fn a_read_that_meets_a_damaged_index_is_answered_from_a_new_one() {
    use std::io::{Seek, SeekFrom, Write};
    let server = Server::start().await;
    write_recording(&server);
    whole_listing(&server).await;
    let index = server.root.path().join("recording-index/1.sqlite");
    for (table, route) in [
        ("fn_stat", "/api/recording/functions"),
        ("checkpoint", "/api/recording/steps"),
    ] {
        let connection = rusqlite::Connection::open(&index).unwrap();
        let busy: i64 = connection
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
            .unwrap();
        assert_eq!(busy, 0);
        let (page, size): (u32, u32) = connection
            .query_row(
                "SELECT rootpage, page_size FROM sqlite_schema, pragma_page_size WHERE name = ?1",
                [table],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        drop(connection);
        // The backend then has the sound pages in memory.
        whole_listing(&server).await;
        server.get(&format!("{route}?stream=1")).await;
        let mut file = std::fs::File::options().write(true).open(&index).unwrap();
        file.seek(SeekFrom::Start(u64::from(page - 1) * u64::from(size)))
            .unwrap();
        file.write_all(&vec![0xa5; size as usize]).unwrap();
        for _ in 0..2 {
            let response = server.get(&format!("{route}?stream=1")).await;
            let bytes = assert_contract_response(response, "get", route, 200).await;
            let answer: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(answer["index"]["error"], Value::Null, "{answer:#}");
            assert_eq!(answer["index"].get("persist_error"), None, "{answer:#}");
        }
        let answer = whole_listing(&server).await;
        assert_eq!(
            answer["streams"][0]["verdict"]["verdict"], "whole",
            "{table}"
        );
    }
}

/// A light recording is listed for what it is, and every read of steps is
/// refused with the way to get them, not answered with an empty page.
#[tokio::test]
async fn a_light_stream_is_inputs_complete_and_every_read_of_its_steps_is_refused() {
    let server = Server::start().await;
    write_recording_of(&server, "recording", 2, 4);
    let answer = whole_listing(&server).await;
    let stream = &answer["streams"][0]["verdict"];
    assert_eq!(stream["verdict"], "inputs_complete", "{stream:#}");
    assert_eq!(stream["whole"], false);
    assert_eq!(stream["records"], "inputs_only");
    let recording = &answer["recording"];
    assert_eq!(recording["complete"], false, "{recording:#}");
    assert_eq!(recording["inputs_complete_streams"], 1);
    for (name, rest) in [
        ("functions", ""),
        ("functions", "&kind=js&id=1"),
        ("steps", ""),
        ("site", "&kind=js&id=1&offset=0"),
        ("dispatchers", ""),
        ("dispatchers", "&kind=js&id=1&offset=0"),
        ("locate", "&process_id=1&sequence=1"),
    ] {
        let route = format!("/api/recording/{name}");
        let response = server.get(&format!("{route}?stream=1{rest}")).await;
        let bytes = assert_contract_response(response, "get", &route, 409).await;
        let refusal: Value = serde_json::from_slice(&bytes).unwrap();
        let text = refusal["error"].as_str().unwrap();
        assert!(
            text.contains("light recording") && text.contains("replay"),
            "{route}: {text}"
        );
    }
}

#[tokio::test]
async fn a_replay_of_a_light_stream_is_read_when_it_is_named_and_the_answer_says_so() {
    let server = Server::start().await;
    write_recording_of(&server, "recording", 2, 4);
    write_recording_of(&server, "recording-replays/1/recording", 1, 3);
    server.file(
        "recording-replays/1/run.json",
        json!({
            "schema": "reb-recording-replay-run-v1", "derived": true,
            "verdict": "matched", "stream": 1, "word": 7,
        })
        .to_string()
        .as_bytes(),
    );
    let mark = json!({
        "number": 1, "derived": true, "verdict": "matched",
        "recorded_stream": 1, "agreed_to_word": 7,
    });
    let answer = whole_listing(&server).await;
    let records = |answer: &Value| answer["streams"][0]["verdict"]["records"].clone();
    assert_eq!(records(&answer), "inputs_only", "{answer:#}");
    assert_eq!(answer["replays"], json!([mark]));
    assert!(answer.get("replay").is_none(), "{answer:#}");

    let get = async |path: &str, route: &str, status: u16| -> Value {
        let response = server.get(path).await;
        let bytes = assert_contract_response(response, "get", route, status).await;
        serde_json::from_slice(&bytes).unwrap()
    };
    let streams = "/api/recording/streams";
    let replayed = whole_listing_at(&server, "/api/recording/streams?replay=1").await;
    assert_eq!(replayed["replay"], mark, "{replayed:#}");
    assert_eq!(records(&replayed), "steps_and_inputs", "{replayed:#}");
    let steps = "/api/recording/steps";
    get("/api/recording/steps?stream=1", steps, 409).await;
    let replayed = get("/api/recording/steps?stream=1&replay=1", steps, 200).await;
    assert_eq!(replayed["replay"], mark, "{replayed:#}");
    get("/api/recording/streams?replay=2", streams, 404).await;
    get("/api/recording/steps?stream=1&replay=2", steps, 404).await;
    get("/api/recording/streams?replay=one", streams, 400).await;
}

/// A backend of a complete recording whose session folder holds a recording
/// and the evidence files a clear empties, with every file private to the user
/// as the recorder leaves them. Its recorder is not running.
#[cfg(unix)]
async fn complete_recording_server(socket: &std::path::Path) -> Server {
    use std::{fs, os::unix::fs::PermissionsExt};
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("recording");
    let server = Server::start_in(
        root,
        &[
            "--broker-pid".into(),
            "2147483647".into(),
            "--socket".into(),
            socket.join("absent.sock").display().to_string(),
            "--session-request-content".into(),
            "--session-complete-recording".into(),
            "--recording-directory".into(),
            folder.display().to_string(),
        ],
    )
    .await;
    write_recording(&server);
    let private = |path: &std::path::Path, mode: u32| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    for directory in ["recording", "recording/streams", "recording/streams/1"] {
        private(&server.root.path().join(directory), 0o700);
    }
    for file in ["recording/manifest.json", "recording/streams/1/0.rebr"] {
        private(&server.root.path().join(file), 0o600);
    }
    for name in ["events.jsonl", "trace.jsonl", "signals.jsonl"] {
        server.file(name, b"retained bytes\n");
        let guard = format!("{name}.reb-lock-v1");
        server.file(&guard, b"REB_EVIDENCE_GUARD_V1\n");
        private(&server.root.path().join(guard), 0o600);
    }
    server
}

async fn clear(server: &Server) -> reqwest::Response {
    server
        .action(
            "/api/capture/actions",
            json!({"action":"clear","confirm":true}),
        )
        .await
}

/// Clearing the capture removes the recording and the index built from it,
/// together with the events.
#[cfg(unix)]
#[tokio::test]
async fn capture_clear_removes_the_recording_and_its_index() {
    let socket = tempfile::tempdir().unwrap();
    let server = complete_recording_server(socket.path()).await;
    let listed = whole_listing(&server).await;
    assert_eq!(listed["streams"][0]["verdict"]["verdict"], "whole");
    let index = server.root.path().join("recording-index");
    assert!(index.is_dir(), "listing a stream builds its index folder");
    let cleared = clear(&server).await;
    assert_eq!(cleared.status(), 200);
    let answer: Value = cleared.json().await.unwrap();
    assert_eq!(answer["recording_removed"]["files"], 2, "{answer}");
    assert!(!server.root.path().join("recording").exists());
    assert!(!index.exists(), "the index of a cleared recording is gone");
    let listed: Value = server
        .get("/api/recording/streams")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        listed,
        json!({"schema":"recording-streams-v1","recorded":false,"streams":[],"replays":[]})
    );
    // No later read brings the index back.
    assert!(!index.exists());
    // Clearing again finds nothing to remove and still succeeds.
    assert_eq!(clear(&server).await.status(), 200);
}

/// The index holds what the recording held, so it stays with the recording
/// while a recorder holds the folder, and goes the moment the recording does.
#[cfg(unix)]
#[tokio::test]
async fn capture_clear_keeps_the_index_with_a_recording_it_refused_to_remove() {
    use std::{
        fs,
        os::{fd::AsRawFd, unix::fs::PermissionsExt},
    };
    let socket = tempfile::tempdir().unwrap();
    let server = complete_recording_server(socket.path()).await;
    let lock = server.root.path().join("recording/recorder.lock");
    server.file("recording/recorder.lock", b"");
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o600)).unwrap();
    let held = fs::File::open(&lock).unwrap();
    assert_eq!(
        unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    whole_listing(&server).await;
    let index = server.root.path().join("recording-index");
    assert!(index.join("1.sqlite").is_file());
    let replay = server.root.path().join("recording-replays/1");
    fs::create_dir_all(&replay).unwrap();
    fs::write(replay.join("values.jsonl"), b"{}\n").unwrap();
    let refused = clear(&server).await;
    assert_eq!(refused.status(), 409);
    assert!(
        server
            .root
            .path()
            .join("recording/streams/1/0.rebr")
            .is_file()
    );
    assert!(
        index.join("1.sqlite").is_file(),
        "a refused clear removes nothing, the index included"
    );
    assert!(replay.join("values.jsonl").is_file());
    assert_eq!(
        fs::read(server.root.path().join("events.jsonl")).unwrap(),
        b"retained bytes\n"
    );
    // The recorder is gone: the recording and its index go together.
    assert_eq!(unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_UN) }, 0);
    drop(held);
    assert_eq!(clear(&server).await.status(), 200);
    assert!(!server.root.path().join("recording").exists());
    assert!(!index.exists());
    assert!(!server.root.path().join("recording-replays").exists());
}

/// A clear whose last step cannot be done says so and can be repeated: the
/// index is removed right after the recording, before anything that can fail
/// later, and when it is the index that cannot be removed, the answer names
/// it and a second clear finishes the job.
#[cfg(unix)]
#[tokio::test]
async fn capture_clear_that_cannot_remove_the_index_says_so_and_finishes_when_repeated() {
    use std::{fs, os::unix::fs::PermissionsExt};
    // A folder that cannot be written to cannot lose its files, unless the
    // test runs as root, for which nothing is protected.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let socket = tempfile::tempdir().unwrap();
    let server = complete_recording_server(socket.path()).await;
    whole_listing(&server).await;
    let index = server.root.path().join("recording-index");
    assert!(index.join("1.sqlite").is_file());
    fs::set_permissions(&index, fs::Permissions::from_mode(0o500)).unwrap();
    let failed = clear(&server).await;
    assert_eq!(failed.status(), 500);
    let body: Value = failed.json().await.unwrap();
    assert!(
        body["error"].as_str().unwrap().contains("index"),
        "the answer names the index: {body}"
    );
    assert!(
        !server.root.path().join("recording").exists(),
        "the recording went first"
    );
    assert!(index.join("1.sqlite").is_file(), "the index is still there");
    // The evidence files were not touched by the clear that stopped.
    assert_eq!(
        fs::read(server.root.path().join("events.jsonl")).unwrap(),
        b"retained bytes\n"
    );
    fs::set_permissions(&index, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(clear(&server).await.status(), 200);
    assert!(!index.exists());
    assert!(
        fs::read(server.root.path().join("events.jsonl"))
            .unwrap()
            .is_empty()
    );
}

/// An evidence package is made of events and artifacts the selection names;
/// a recording in the same session folder is not in it.
#[tokio::test]
async fn an_evidence_package_never_holds_the_recording() {
    let server = Server::start_with_helper_canaries(true).await;
    let selection = prepare_export_fixture(&server);
    write_recording(&server);
    let replay = server.root.path().join("recording-replays/1");
    std::fs::create_dir_all(&replay).unwrap();
    std::fs::write(replay.join("replay.json"), b"reb-replay-v1").unwrap();
    let response = server.action(EXPORT_PACKAGE_ROUTE, selection).await;
    let bytes = assert_contract_response(response, "post", EXPORT_PACKAGE_ROUTE, 200).await;
    let package: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        package,
        serde_json::from_slice::<Value>(include_bytes!(
            "../../assets/evidence-packages/exported-v1.json"
        ))
        .unwrap(),
        "the package equals the one exported without a recording"
    );
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("REBCHNK1") && !text.contains("recording/") && !text.contains("replay"));
}
