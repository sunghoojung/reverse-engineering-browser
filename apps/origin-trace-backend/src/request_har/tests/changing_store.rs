//! An export takes as long as its client reads, and the session goes on
//! meanwhile: its requests get more records, and its stores can be cleared.
use super::*;
use crate::app::Query;
use crate::request_index::RequestQuery;
use std::{fs, io::Write, path::PathBuf, time::Duration};

const REQUESTS: u64 = 1000;
/// It is read long after the first chunk was sent, and in the same thousand
/// rows as those of the first chunk.
const LATE: u64 = 900;

fn record(sequence: u64, request: u64, kind: &str, parent: u64, set: Value) -> Vec<u8> {
    let payload = if kind == "request_started" {
        "GET example.test"
    } else {
        ""
    };
    let mut event = json!({"protocol_version": 3, "session_id": "1",
        "sequence_number": sequence.to_string(), "monotonic_time_ns": (1_000 * sequence).to_string(),
        "navigation_id": "0", "frame_id": "9", "artifact_id": "0", "parent_event_id": parent.to_string(),
        "request_id": request.to_string(), "process_id": 7, "thread_id": 1, "tab_id": 1,
        "category": "network", "type": kind, "flags": 0, "status_code": 0, "error_code": 0,
        "encoded_data_length": "0", "decoded_body_length": "0", "resource_type": 0,
        "initiator_process_id": 0, "initiator_request_id": 0, "payload_encoding": "hex",
        "payload": hex::encode(payload), "payload_size": payload.len(), "payload_truncated": false});
    for (key, value) in set.as_object().unwrap() {
        event[key] = value.clone();
    }
    let mut line = serde_json::to_vec(&event).unwrap();
    line.push(b'\n');
    line
}

/// A session whose requests have only started.
fn started(requests: u64) -> Vec<u8> {
    let start = |request| record(request, request, "request_started", 0, json!({}));
    (1..=requests).flat_map(start).collect()
}

struct Session {
    root: tempfile::TempDir,
    store: PathBuf,
    requests: SharedIndex,
}

impl Session {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("events.jsonl");
        fs::write(&store, started(REQUESTS)).unwrap();
        fs::create_dir(root.path().join("artifacts")).unwrap();
        let requests = SharedIndex::new(&store);
        Self {
            root,
            store,
            requests,
        }
    }

    fn index(&self) {
        self.requests.with(|index| {
            index.refresh(Duration::from_secs(120)).unwrap();
            assert!(index.is_caught_up());
        });
    }

    /// The archive of every row, whose client has read one chunk when `change`
    /// is made.
    fn export_during(&self, change: impl FnOnce()) -> Value {
        self.index();
        let query = RequestQuery::parse_export(&Query::new(""), "", &[]).unwrap();
        let (rows, index) = self
            .requests
            .with(|index| index.export_rows(&query))
            .unwrap();
        assert_eq!(rows.len() as u64, REQUESTS);
        let artifacts = self.root.path().join("artifacts");
        let (sender, mut receiver) = mpsc::channel(1);
        let archive = std::thread::scope(|scope| {
            scope.spawn(|| {
                export(
                    &mut Sink::new(sender),
                    &rows,
                    index,
                    &Export {
                        requests: &self.requests,
                        gaps: &GapTally::default(),
                        store: &self.store,
                        artifacts: &artifacts,
                        credentials: Credentials::Withheld,
                        page: None,
                        source_bodies: true,
                        messages: true,
                    },
                );
            });
            let mut archive = receiver.blocking_recv().unwrap().unwrap();
            assert!(archive.len() < 400 * 1024, "{} bytes", archive.len());
            change();
            while let Some(chunk) = receiver.blocking_recv() {
                archive.extend(chunk.unwrap());
            }
            archive
        });
        serde_json::from_slice::<Value>(&archive).expect("an archive is valid JSON")["log"].clone()
    }
}

#[test]
fn an_entry_has_the_records_its_request_got_while_the_export_ran() {
    let session = Session::new();
    let log = session.export_during(|| {
        let answer = REQUESTS + 1;
        let status = json!({"status_code": 200});
        let mut store = fs::OpenOptions::new()
            .append(true)
            .open(&session.store)
            .unwrap();
        for line in [
            record(answer, LATE, "response_started", LATE, status),
            record(answer + 1, LATE, "request_completed", answer, json!({})),
        ] {
            store.write_all(&line).unwrap();
        }
        session.index();
    });
    let entries = log["entries"].as_array().unwrap();
    assert_eq!(entries.len() as u64, REQUESTS);
    assert_eq!(log["_reb"]["error"], Value::Null);
    let id = json!(LATE.to_string());
    for entry in entries {
        let late = entry["_reb"]["request_id"] == id;
        let expected = if late { "complete" } else { "pending" };
        assert_eq!(entry["_reb"]["outcome"], expected, "{entry}");
        assert_eq!(
            entry["response"]["status"],
            if late { 200 } else { 0 },
            "{entry}"
        );
        // Its start is a record from before, and is read with the new ones.
        assert_eq!(entry["_reb"]["hops"], 1, "{entry}");
    }
}

/// Whatever becomes of the store, the archive says that it stopped, and holds
/// no entry that lacks records without a word or that is another session's.
#[test]
fn an_archive_whose_store_went_away_says_so() {
    let half = |store: &Path| {
        let bytes = fs::read(store).unwrap();
        let cut = bytes[..bytes.len() / 2]
            .iter()
            .rposition(|byte| *byte == b'\n')
            .unwrap();
        fs::write(store, &bytes[..=cut]).unwrap();
    };
    const GONE: &str = "was cleared or replaced";
    type Change<'a> = (&'a str, &'a str, &'a dyn Fn(&Session));
    let changes: [Change; 5] = [
        ("removed", "events.jsonl is missing", &|session| {
            fs::remove_file(&session.store).unwrap()
        }),
        ("shortened", GONE, &|session| half(&session.store)),
        ("emptied", GONE, &|session| {
            fs::write(&session.store, b"").unwrap()
        }),
        ("cleared", GONE, &|session| {
            session.requests.with(|index| index.discard()).unwrap();
            fs::write(&session.store, b"").unwrap();
        }),
        ("cleared and written again", GONE, &|session| {
            session.requests.with(|index| index.discard()).unwrap();
            let line = |request| {
                let other = json!({"session_id": "2"});
                record(request, request, "request_started", 0, other)
            };
            let lines: Vec<u8> = (1..=REQUESTS).flat_map(line).collect();
            fs::write(&session.store, lines).unwrap();
            session.index();
        }),
    ];
    for (name, said, change) in changes {
        let session = Session::new();
        let log = session.export_during(|| change(&session));
        let error = log["_reb"]["error"].as_str().unwrap_or("none");
        assert!(error.contains(said), "{name}: {error}");
        assert_eq!(log["_reb"]["complete"], false, "{name}");
        let entries = log["entries"].as_array().unwrap();
        assert!((entries.len() as u64) < LATE, "{name}: {}", entries.len());
        for entry in entries {
            assert_eq!(entry["_reb"]["session_id"], "1", "{name}: {entry}");
            assert_eq!(entry["_reb"]["hops"], 1, "{name}: {entry}");
        }
    }
}
