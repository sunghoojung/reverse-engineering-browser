//! Index files beside a store that a crash, a full disk or another program
//! damaged: they are built again, and never stand in the way of the evidence.
use crate::support::{Server, jsonl, metadata_event};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

const INDEXES: [&str; 5] = [
    "events.jsonl.events-v1",
    "events.jsonl.requests-v2",
    "trace.jsonl.edges-v1",
    "signals.jsonl.profiles-v1",
    "artifacts/manifest.jsonl.lookup-v1",
];

/// What is done to an index file.
type Damage = fn(&PathBuf);

/// Every index is read by one of these.
const READS: [&str; 8] = [
    "/api/session/summary",
    "/api/session/completeness",
    "/api/requests?limit=5&sort=time&order=asc",
    "/api/origin-trace?request_id=1200",
    "/api/request-signal-profile?session_id=1&request_id=1200&root_process_id=100&root_sequence_number=1200",
    "/api/artifacts/1200/text",
    "/api/flow-graph?session_id=1",
    "/api/backend-map",
];

fn fill(root: &Path) {
    let source = b"const value = 1;";
    let hash = hex::encode(Sha256::digest(source));
    let ids = 1..=3000u64;
    let events: Vec<Value> = ids.clone().map(metadata_event).collect();
    let edges: Vec<Value> = ids
        .clone()
        .skip(1)
        .map(|id| {
            json!({"protocol_version":1,"session_id":"1","from_process_id":100,
                "from_sequence_number":(id - 1).to_string(),"to_process_id":100,
                "to_sequence_number":id.to_string(),"relation":"parent_event",
                "confidence":"observed","request_id":id.to_string(),"artifact_id":"0"})
        })
        .collect();
    let profiles: Vec<Value> = ids
        .clone()
        .map(|id| {
            json!({"protocol_version":1,"document_kind":"request-signal-profile","session_id":"1",
                "request_id":id.to_string(),
                "root_event":{"process_id":100,"sequence_number":id.to_string()},
                "initiator_event":null,"navigation_id":"1","frame_id":"1","signals":[],
                "coverage":{"parent_depth":0,"parent_depth_limit":32,"copied_from_initiator":false,
                    "retention_truncated":false,"parent_depth_limited":false,"count_saturated":false}})
        })
        .collect();
    let artifacts: Vec<Value> = ids
        .map(|id| {
            json!({"protocol_version":1,"artifact_id":id.to_string(),"session_id":"1",
                "navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0",
                "kind":"javascript","url":format!("https://fixture.test/{id}.js"),
                "mime_type":"text/javascript","byte_size":source.len(),"sha256":hash,
                "sensitive":false,"content_path":format!("blobs/{hash}.bin")})
        })
        .collect();
    std::fs::create_dir_all(root.join("artifacts/blobs")).unwrap();
    for (name, bytes) in [
        ("events.jsonl".to_owned(), jsonl(&events)),
        ("trace.jsonl".to_owned(), jsonl(&edges)),
        ("signals.jsonl".to_owned(), jsonl(&profiles)),
        ("artifacts/manifest.jsonl".to_owned(), jsonl(&artifacts)),
        (format!("artifacts/blobs/{hash}.bin"), source.to_vec()),
    ] {
        std::fs::write(root.join(name), bytes).unwrap();
    }
}

/// What every read answers once the indexes hold the whole stores, without
/// what differs between two runs of one session.
async fn answers(server: &Server) -> Vec<Value> {
    server.wait_for_summary().await;
    let mut answers = Vec::new();
    for read in READS {
        if read.starts_with("/api/request-signal-profile") {
            server
                .wait_until(read, |profile| profile["request_id"] == "1200")
                .await;
        }
        let response = server.get(read).await;
        let status = response.status();
        let mut answer: Value = response.json().await.unwrap();
        assert_eq!(status, 200, "{read}: {answer}");
        strip(&mut answer);
        answers.push(answer);
    }
    answers
}

fn strip(answer: &mut Value) {
    match answer {
        Value::Object(fields) => {
            fields.retain(|key, _| {
                ![
                    "instance_id",
                    "epoch",
                    "reopened",
                    "persisted",
                    "persist_error",
                    "generation",
                    "elapsed_ms",
                ]
                .contains(&key.as_str())
            });
            fields.values_mut().for_each(strip);
        }
        Value::Array(items) => items.iter_mut().for_each(strip),
        _ => {}
    }
}

/// Fails with the fields that differ, not with whole answers.
fn assert_same(found: &[Value], expected: &[Value], name: &str) {
    fn compare(found: &Value, expected: &Value, path: &str, differ: &mut Vec<String>) {
        match (found, expected) {
            (Value::Object(left), Value::Object(right)) if left.keys().eq(right.keys()) => {
                for (key, value) in left {
                    compare(value, &right[key], &format!("{path}.{key}"), differ);
                }
            }
            (Value::Array(left), Value::Array(right)) if left.len() == right.len() => {
                for (at, (left, right)) in left.iter().zip(right).enumerate() {
                    compare(left, right, &format!("{path}[{at}]"), differ);
                }
            }
            _ if found == expected => {}
            _ => differ.push(format!("{path}: {found} was {expected}")),
        }
    }
    let mut differ = Vec::new();
    for ((read, found), expected) in READS.iter().zip(found).zip(expected) {
        compare(found, expected, read, &mut differ);
    }
    assert!(differ.is_empty(), "{name}:\n{}", differ.join("\n"));
}

/// Stops the backend and leaves its folder, as a crash does: what the
/// write-ahead logs held is moved into the index files first, so that damage
/// to the files is damage to the index.
fn stop(mut server: Server) -> tempfile::TempDir {
    let root = std::mem::replace(&mut server.root, tempfile::tempdir().unwrap());
    drop(server);
    // The next backend writes its own.
    std::fs::remove_file(root.path().join("endpoint")).unwrap();
    for index in INDEXES {
        rusqlite::Connection::open(root.path().join(index))
            .unwrap()
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .unwrap();
    }
    root
}

fn overwrite(path: &Path, from: u64, bytes: &[u8]) {
    use std::io::{Seek, SeekFrom, Write};
    let mut file = std::fs::File::options().write(true).open(path).unwrap();
    file.seek(SeekFrom::Start(from)).unwrap();
    file.write_all(bytes).unwrap();
}

#[tokio::test]
async fn a_damaged_index_file_answers_as_the_whole_one_did() {
    let root = tempfile::tempdir().unwrap();
    fill(root.path());
    let server = Server::start_in(root, &[]).await;
    let expected = answers(&server).await;
    let mut root = stop(server);
    let damages: [(&str, Damage); 5] = [
        ("zeros in the middle", |path| {
            let length = path.metadata().unwrap().len();
            overwrite(path, 4096, &vec![0; length as usize - 8192]);
        }),
        ("zeros at the start", |path| overwrite(path, 0, &[0; 4096])),
        ("cut off", |path| {
            let length = path.metadata().unwrap().len();
            let file = std::fs::File::options().write(true).open(path).unwrap();
            file.set_len(length / 2 + 100).unwrap();
        }),
        ("not a database", |path| {
            std::fs::write(path, "not a database\n".repeat(900)).unwrap();
        }),
        ("another program's", |path| {
            std::fs::remove_file(path).unwrap();
            rusqlite::Connection::open(path)
                .unwrap()
                .execute_batch("CREATE TABLE theirs(a); INSERT INTO theirs VALUES (1)")
                .unwrap();
        }),
    ];
    for (name, damage) in damages {
        for index in INDEXES {
            damage(&root.path().join(index));
        }
        let server = Server::start_in(root, &[]).await;
        let found = answers(&server).await;
        assert_same(&found, &expected, name);
        root = stop(server);
    }
}

/// Damage only a lookup reaches is found by the first one that does. A POST is
/// not run twice, as it may have changed something, so its lookup is.
#[tokio::test]
async fn an_action_whose_lookup_meets_a_damaged_index_is_answered() {
    let root = tempfile::tempdir().unwrap();
    fill(root.path());
    let server = Server::start_in(root, &[]).await;
    answers(&server).await;
    let root = stop(server);
    let index = root.path().join("artifacts/manifest.jsonl.lookup-v1");
    // The first pages hold every table's root, so the index still opens.
    let kept = 32 * 4096;
    let length = index.metadata().unwrap().len();
    overwrite(&index, kept, &vec![0; (length - kept) as usize]);
    let server = Server::start_in(root, &[]).await;
    let source = b"const value = 1;";
    let input = json!({"representation":"float32-le","channels":1,"frames":4,"source":{
        "kind":"artifact","session_id":"1","artifact_id":"1200",
        "sha256":hex::encode(Sha256::digest(source)),"byte_length":source.len()}});
    let response = server
        .action(
            "/api/float32/compare",
            json!({"protocol_version":1,"input":input,"reference":input,
                "tolerances":{"absolute":0,"relative":0,"ulps":0},
                "detail":{"start":0,"limit":4}}),
        )
        .await;
    let status = response.status();
    let answer: Value = response.json().await.unwrap();
    assert_eq!(status, 200, "{answer}");
}

/// A session handed over as read-only evidence is read whole, whether it was
/// indexed before or not, and nothing in it changes.
#[tokio::test]
async fn a_read_only_session_is_read_whole() {
    let writable = tempfile::tempdir().unwrap();
    fill(writable.path());
    let server = Server::start_in(writable, &[]).await;
    let expected = answers(&server).await;
    let indexed = stop(server);
    let fresh = tempfile::tempdir().unwrap();
    fill(fresh.path());
    for session in [indexed, fresh] {
        let mode = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        let evidence = [
            session.path().to_owned(),
            session.path().join("artifacts"),
            session.path().join("artifacts/blobs"),
        ];
        let before = names(&evidence);
        for index in INDEXES {
            let index = session.path().join(index);
            if index.exists() {
                mode(&index, 0o400);
            }
        }
        for folder in &evidence {
            mode(folder, 0o500);
        }
        // The backend's own files go elsewhere, as the launcher puts them.
        let state = tempfile::tempdir().unwrap();
        let mut server = Server::start_on(state, session.path(), &[]).await;
        let found = answers(&server).await;
        assert_same(&found, &expected, "read only");
        assert_eq!(names(&evidence), before);
        // A backend that is stopped takes its temporary indexes with it.
        let temporary = [server.root.path().join("tmp")];
        assert_eq!(names(&temporary).len(), INDEXES.len());
        assert_eq!(
            unsafe { libc::kill(server.child.id() as i32, libc::SIGTERM) },
            0
        );
        server.child.wait().unwrap();
        assert_eq!(names(&temporary), Vec::<PathBuf>::new());
        drop(server);
        for folder in &evidence {
            mode(folder, 0o700);
        }
    }
}

/// A backend that was killed cannot take its temporary indexes with it. The
/// next one that starts removes them, and never those of one that runs.
#[tokio::test]
async fn the_temporary_indexes_of_a_killed_backend_go_with_the_next_start() {
    let session = tempfile::tempdir().unwrap();
    fill(session.path());
    let evidence = [
        session.path().to_owned(),
        session.path().join("artifacts"),
        session.path().join("artifacts/blobs"),
    ];
    let mode = |mode| {
        for folder in &evidence {
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    mode(0o500);
    // They share a temporary folder, as the backends of one user do.
    let shared = tempfile::tempdir().unwrap();
    let start = || {
        let root = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(shared.path(), root.path().join("tmp")).unwrap();
        Server::start_on(root, session.path(), &[])
    };
    let temporary = [shared.path().to_owned()];
    let mut killed = start().await;
    let expected = answers(&killed).await;
    let left = names(&temporary);
    assert_eq!(left.len(), INDEXES.len());
    let running = start().await;
    answers(&running).await;
    let both = names(&temporary);
    assert_eq!(both.len(), 2 * INDEXES.len(), "both are in use");
    killed.child.kill().unwrap();
    killed.child.wait().unwrap();
    assert_eq!(names(&temporary), both, "nothing removed them yet");
    let next = start().await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while left.iter().any(|folder| folder.exists()) {
        assert!(std::time::Instant::now() < deadline, "they were left");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    for folder in both.iter().filter(|folder| !left.contains(folder)) {
        assert!(folder.join("index.sqlite").exists(), "one in use is gone");
    }
    for server in [&running, &next] {
        assert_same(&answers(server).await, &expected, "after the removal");
    }
    drop((running, next));
    mode(0o700);
}

fn names(folders: &[PathBuf]) -> Vec<PathBuf> {
    let mut names: Vec<_> = folders
        .iter()
        .flat_map(|folder| std::fs::read_dir(folder).unwrap())
        .map(|entry| entry.unwrap().path())
        .collect();
    names.sort();
    names
}

/// A file that is missing or cannot be read is named, with what to do.
#[tokio::test]
async fn a_file_that_cannot_be_read_is_named() {
    let root = tempfile::tempdir().unwrap();
    fill(root.path());
    let server = Server::start_in(root, &[]).await;
    server.wait_for_summary().await;
    let refused = async |read: &str| {
        let response = server.get(read).await;
        assert_eq!(response.status(), 500, "{read}");
        response.json::<Value>().await.unwrap()["error"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let blobs = server.root.path().join("artifacts/blobs");
    let blob = std::fs::read_dir(&blobs).unwrap().next().unwrap().unwrap();
    let name = format!("blobs/{}", blob.file_name().display());
    std::fs::remove_file(blob.path()).unwrap();
    for read in [
        "/api/artifacts/7/text",
        "/api/artifacts/7/content",
        "/api/artifact-map?artifact_id=7",
    ] {
        let error = refused(read).await;
        assert!(error.starts_with(&format!("{name} is missing.")), "{error}");
        assert!(!error.contains("os error"), "{error}");
    }
    let store = server.root.path().join("events.jsonl");
    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o000)).unwrap();
    for read in ["/api/session/summary", "/api/requests", "/api/events"] {
        let error = refused(read).await;
        assert!(
            error.contains(
                "/events.jsonl cannot be read: permission denied. Give your user read access"
            ),
            "{read}: {error}"
        );
    }
}
