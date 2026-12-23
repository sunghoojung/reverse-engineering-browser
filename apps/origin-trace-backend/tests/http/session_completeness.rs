//! get_session_completeness over stored sessions: the verdict comes from the
//! files on disk, and a session that cannot prove itself complete never reads
//! complete. The probes of the independent review of the first version are
//! here as permanent cases: each builds a session that lost something and
//! requires the verdict to say so by the cause that names it.
use crate::support::vm::vm_artifact;
use crate::support::{Server, assert_contract_response, jsonl, window_event};
use serde_json::{Value, json};
use std::os::fd::AsRawFd;

/// A capture_stream_end record (protocol/capture-completeness-v1.md) as the
/// broker stores it. `counts` are the drops, burned, refused and unpublished
/// numbers; `reason` is the wire value (1 clean_stop, 5 stalled, 6 reconfigured).
pub(crate) fn end(
    sequence: u64,
    process: u32,
    reason: u16,
    first: u64,
    last: u64,
    counts: [u64; 4],
) -> Value {
    let mut payload = [0u8; 64];
    payload[0..2].copy_from_slice(&1u16.to_le_bytes());
    payload[2..4].copy_from_slice(&64u16.to_le_bytes());
    payload[4..6].copy_from_slice(&reason.to_le_bytes());
    payload[8..12].copy_from_slice(&process.to_le_bytes());
    payload[16..24].copy_from_slice(&first.to_le_bytes());
    payload[24..32].copy_from_slice(&last.to_le_bytes());
    for (index, count) in counts.iter().enumerate() {
        payload[32 + index * 8..40 + index * 8].copy_from_slice(&count.to_le_bytes());
    }
    let mut event = window_event(sequence, "runtime", "capture_stream_end", "");
    event["payload"] = json!(hex::encode(payload));
    event["payload_size"] = json!(64);
    // The envelope carries nothing a stream end could use.
    event["resource_type"] = json!(0);
    event["request_id"] = json!("0");
    event
}

fn api(sequence: u64) -> Value {
    window_event(sequence, "canvas", "api_call", "")
}

/// Stream 100's events `first..=last` except the numbers in `lost`. The first
/// of the stream says that the browser recorded every connection.
pub(crate) fn events_except(first: u64, last: u64, lost: &[u64]) -> Vec<Value> {
    (first..=last)
        .filter(|sequence| !lost.contains(sequence))
        .map(|sequence| {
            if sequence > 1 {
                return api(sequence);
            }
            let mut payload = [0u8; 80];
            payload[..6].copy_from_slice(&[1, 0, 80, 0, 1, 0b111]);
            let mut recorder = window_event(sequence, "network", "websocket_recorder", "");
            recorder["payload"] = json!(hex::encode(payload));
            recorder["payload_size"] = json!(payload.len());
            recorder["resource_type"] = json!(0);
            recorder["request_id"] = json!("0");
            recorder
        })
        .collect()
}

fn padded(value: &Value) -> Vec<u8> {
    let mut record = serde_json::to_vec(value).unwrap();
    // A stop record is padded to a fixed size, which JSON allows.
    record.resize(4095, b' ');
    record.push(b'\n');
    record
}

/// What a broker that stopped cleanly writes, for a store of `bytes`.
fn broker_record(bytes: u64, stream_ends: u64) -> Value {
    json!({
        "schema": "reb-broker-stop-v1", "state": "stopped", "clean": true,
        "reason": "stop_signal", "detail": "", "mode": "socket", "session_id": "1",
        "browser_connected": false,
        "connection": {"authenticated": true, "records_received": 11},
        "drain": {"attempted": true, "completed": true, "kind": "session_end",
            "browser_open": false, "records": 0, "stream_ends": 0, "partial_bytes": 0},
        "stores": {"events_bytes": bytes, "events_lines": 11, "origin_trace_lines": 0,
            "request_signal_lines": 0},
        "durability": {"synced": true, "full_sync": true},
        "counters": {"accepted": 11, "invalid": 0, "refusals_recorded": 0,
            "category_rejected": 0, "expired": 0, "sequence_gaps": 0,
            "sequence_gaps_saturated": false, "queue_drops": 0, "queue_drops_saturated": false,
            "sequence_tracking_evictions": 0, "evicted": 0, "stream_ends": stream_ends},
        "origin_trace_index": null, "request_signal_index": null
    })
}

/// The broker's record for a store of `lines` lines: it accepted that many.
fn lines_written(mut record: Value, lines: u64) -> Value {
    record["stores"]["events_lines"] = json!(lines);
    record["counters"]["accepted"] = json!(lines);
    record["connection"]["records_received"] = json!(lines);
    record
}

fn receiver_record() -> Value {
    json!({
        "schema": "reb-receiver-stop-v1", "state": "stopped", "clean": true,
        "reason": "end_of_input", "detail": "", "mode": "socket", "session_id": "1",
        "streams": {"opened": 0, "finished": 0, "aborted": 0, "abandoned": 0, "open_at_stop": 0,
            "dropped_after_refusal": 0},
        "artifacts": {"accepted": 0, "manifest_bytes": 0}, "refusals": {"invalid": 0, "sensitive_rejected": 0,
            "conflicts": 0, "io_errors": 0, "disk_reserve": 0},
        "recovery": {"removed_stream_files": 0, "recovered_manifest_bytes": 0,
            "earlier_runs_killed": 0},
        "durability": {"synced": true, "full_sync": true}
    })
}

fn configuration() -> Value {
    json!({"schema": "reb-capture-configuration-v1", "complete_recording": false,
        "artifact_receiver": true, "category_mask": 4095, "category_mask_complete": true,
        "duration_limited": false, "duration_seconds": null,
        "captures": {"request_content": true, "canvas_images": true, "wasm_dispatch": true,
            "wasm_call_indirect": true, "wasm_every_record": true, "request_stacks": true,
            "promise_stacks": true, "js_invocation_sites": true, "browser_internal": true,
            "extension_traffic": true},
        "support": {"request_content": "on", "canvas_images": "on", "wasm_dispatch": "on",
            "wasm_call_indirect": "on", "request_stacks": "on", "promise_stacks": "on",
            "js_invocation": "armed"},
        "limits": {"wasm_samples_per_function": null, "wasm_samples_per_indirect_site": null,
            "wasm_function_allow": null, "wasm_function_deny": null,
            "wasm_module_allowlist_sha256": null, "js_invocation_sites_sha256": null,
            "artifact_disk_reserve_mib": 4096}})
}

/// A session on disk: the store, the broker's and the receiver's stop records
/// and the launcher's configuration.
pub(crate) struct Session {
    events: Vec<Value>,
    /// The broker's record; its byte count is the store's unless it is set.
    broker: Option<Value>,
    pub(crate) receiver: Value,
    pub(crate) configuration: Value,
}

impl Session {
    /// Stream 100 issued 1 to 10, all of them stored, and the end record is 11.
    pub(crate) fn honest() -> Self {
        let mut events = events_except(1, 10, &[]);
        events.push(end(11, 100, 1, 1, 10, [0; 4]));
        Self::of(events)
    }

    pub(crate) fn of(events: Vec<Value>) -> Self {
        Self {
            events,
            broker: None,
            receiver: receiver_record(),
            configuration: configuration(),
        }
    }

    fn end_records(&self) -> u64 {
        self.events
            .iter()
            .filter(|event| event["type"] == "capture_stream_end")
            .count() as u64
    }

    pub(crate) fn write(&self, server: &Server) {
        let bytes = jsonl(&self.events);
        server.file("events.jsonl", &bytes);
        let broker = self.broker.clone().unwrap_or_else(|| {
            lines_written(
                broker_record(bytes.len() as u64, self.end_records()),
                self.events.len() as u64,
            )
        });
        server.file("events.jsonl.broker-stop-v1.json", &padded(&broker));
        server.file(
            "artifacts/receiver-stop-v1.json",
            &serde_json::to_vec(&self.receiver).unwrap(),
        );
        server.file(
            "capture-configuration-v1.json",
            &serde_json::to_vec(&self.configuration).unwrap(),
        );
    }

    /// The same session with the broker's record changed by `change`.
    pub(crate) fn with_broker(mut self, change: impl FnOnce(&mut Value)) -> Self {
        let bytes = jsonl(&self.events).len() as u64;
        let mut broker = lines_written(
            broker_record(bytes, self.end_records()),
            self.events.len() as u64,
        );
        change(&mut broker);
        self.broker = Some(broker);
        self
    }
}

pub(crate) async fn completeness(server: &Server) -> Value {
    server
        .wait_until("/api/session/completeness", |verdict| {
            !codes(verdict).contains(&"index_behind")
        })
        .await;
    let response = server.get("/api/session/completeness").await;
    let bytes = assert_contract_response(response, "get", "/api/session/completeness", 200).await;
    serde_json::from_slice(&bytes).unwrap()
}

pub(crate) fn codes(verdict: &Value) -> Vec<&str> {
    verdict["causes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|cause| cause["code"].as_str().unwrap())
        .collect()
}

pub(crate) fn cause<'a>(verdict: &'a Value, code: &str) -> &'a Value {
    verdict["causes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cause| cause["code"] == code)
        .unwrap_or_else(|| panic!("{code} is not a cause of {verdict:#}"))
}

/// The verdict of `session` written to a fresh server.
async fn verdict_of(session: &Session) -> Value {
    let server = Server::start().await;
    session.write(&server);
    completeness(&server).await
}

#[tokio::test]
async fn a_session_whose_records_agree_reads_complete_and_the_summary_says_so() {
    let server = Server::start().await;
    Session::honest().write(&server);
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "complete", "{verdict:#}");
    assert_eq!(verdict["capture"], "ended_clean");
    assert_eq!(verdict["streams"]["reported"], "1");
    assert_eq!(verdict["streams"]["end_records"], "1");
    let span = &verdict["streams"]["listed"][0]["spans"][0];
    assert_eq!(
        (
            span["issued"].as_str(),
            span["stored"].as_str(),
            span["missing"].as_str()
        ),
        (Some("10"), Some("10"), Some("0"))
    );
    let summary = server.get("/api/session/summary").await;
    let bytes = assert_contract_response(summary, "get", "/api/session/summary", 200).await;
    let summary: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(summary["completeness"]["verdict"], "complete");
    assert_eq!(summary["completeness"]["read"], "get_session_completeness");
}

#[tokio::test]
async fn each_missing_record_makes_the_session_incomplete_with_a_named_cause() {
    let server = Server::start().await;
    Session::honest().write(&server);
    for (name, code) in [
        ("events.jsonl.broker-stop-v1.json", "broker_stop_missing"),
        ("artifacts/receiver-stop-v1.json", "receiver_stop_missing"),
        ("capture-configuration-v1.json", "configuration_missing"),
    ] {
        let path = server.root.path().join(name);
        let kept = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let verdict = completeness(&server).await;
        assert_eq!(verdict["verdict"], "unproven", "{name}");
        assert!(codes(&verdict).contains(&code), "{name}: {verdict:#}");
        std::fs::write(path, kept).unwrap();
    }
    // A killed broker leaves the record it started with.
    let mut running = broker_record(0, 1);
    running["state"] = json!("running");
    running["reason"] = json!("running");
    server.file("events.jsonl.broker-stop-v1.json", &padded(&running));
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "unproven");
    assert_eq!(verdict["capture"], "ended_unclean");
    assert!(codes(&verdict).contains(&"broker_not_stopped"));
}

#[tokio::test]
async fn an_old_session_is_incomplete_not_an_error() {
    let server = Server::start().await;
    // No end record and no stop records, and number 3 is a hole.
    server.file("events.jsonl", &jsonl(&events_except(1, 10, &[3])));
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "unproven");
    assert_eq!(verdict["capture"], "unknown");
    for code in [
        "broker_stop_missing",
        "receiver_stop_missing",
        "configuration_missing",
        "browser_end_missing",
    ] {
        assert!(codes(&verdict).contains(&code), "{code}: {verdict:#}");
    }
    // The hole number 3 left is not named a loss.
    assert_eq!(verdict["summary"]["losses"], "0");
    assert_eq!(verdict["streams"]["unreported"], "1");
    let summary = server.get("/api/session/summary").await;
    let bytes = assert_contract_response(summary, "get", "/api/session/summary", 200).await;
    let summary: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(summary["completeness"]["verdict"], "unproven");
    assert!(
        summary["completeness"]["unproven"]
            .as_array()
            .unwrap()
            .contains(&json!("browser_end_missing"))
    );
}

#[tokio::test]
async fn events_the_browser_issued_but_the_store_lacks_are_a_loss() {
    // The end record says the stream issued 1 to 14: four numbers are absent
    // at the end of the stream, where a hole count cannot see them.
    let mut events = events_except(1, 10, &[]);
    events.push(end(15, 100, 1, 1, 14, [0; 4]));
    let verdict = verdict_of(&Session::of(events)).await;
    assert_eq!(verdict["verdict"], "incomplete");
    let found = cause(&verdict, "stream_records_missing");
    assert_eq!(found["certainty"], "loss");
    assert_eq!(found["count"], "4");
    assert_eq!(found["streams"][0]["process_id"], 100);
}

#[tokio::test]
async fn a_session_with_no_event_store_names_that_and_the_route_takes_no_query() {
    let server = Server::start().await;
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "unproven");
    assert_eq!(codes(&verdict), ["no_event_store"]);
    let bad = server.get("/api/session/completeness?limit=1").await;
    assert_contract_response(bad, "get", "/api/session/completeness", 400).await;
}

// Probes 1 to 4 of the review: numbers a producer calls burned are never
// proof, and two accounts of one process are both checked.

#[tokio::test]
async fn lost_events_counted_as_burned_never_read_complete() {
    // Number 3 was burned and 5 and 7 were events that never reached the
    // store; the producer calls all three burned. The three counted add up,
    // and the store cannot show which were events.
    let mut events = events_except(1, 10, &[3, 5, 7]);
    events.push(end(11, 100, 1, 1, 10, [0, 3, 0, 0]));
    let verdict = verdict_of(&Session::of(events)).await;
    assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
    let found = cause(&verdict, "burned_numbers_unverified");
    assert_eq!(found["certainty"], "unproven");
    assert_eq!(found["count"], "3");
    // An honest burn is no different to the store: it cannot be proven either.
    let mut events = events_except(1, 10, &[3]);
    events.push(end(11, 100, 1, 1, 10, [0, 1, 0, 0]));
    assert_eq!(
        verdict_of(&Session::of(events)).await["verdict"],
        "unproven"
    );
}

#[tokio::test]
async fn a_counter_that_wrapped_or_overclaims_hides_nothing() {
    for counts in [[0, u64::MAX, 0, 0], [u64::MAX; 4], [0, 0, 8, 0]] {
        // Three events stored of ten issued; the counts claim far more than
        // the seven numbers that are absent.
        let mut events = events_except(1, 3, &[]);
        events.push(end(11, 100, 1, 1, 10, counts));
        let verdict = verdict_of(&Session::of(events)).await;
        // Refused and unpublished events are counted losses; the rest cannot
        // close the ledger and so is unproven.
        let word = if counts[2] > 0 || counts[3] > 0 {
            "incomplete"
        } else {
            "unproven"
        };
        assert_eq!(verdict["verdict"], word, "{counts:?}: {verdict:#}");
        assert!(
            codes(&verdict).contains(&"stream_ledger_overclaims"),
            "{counts:?}: {verdict:#}"
        );
    }
    // Counts that fit the issued numbers exactly and close the ledger.
    let mut events = events_except(1, 3, &[]);
    events.push(end(11, 100, 1, 1, 10, [7, 0, 0, 0]));
    let verdict = verdict_of(&Session::of(events)).await;
    assert!(codes(&verdict).contains(&"queue_drops"), "{verdict:#}");
    assert!(!codes(&verdict).contains(&"stream_records_missing"));
}

#[tokio::test]
async fn a_second_end_record_does_not_erase_the_loss_the_first_one_showed() {
    // Events 4 to 6 are missing from the first span. A second span follows.
    let mut events = events_except(1, 15, &[4, 5, 6]);
    events.push(end(16, 100, 6, 1, 10, [0; 4]));
    let alone = verdict_of(&Session::of(events.clone())).await;
    assert_eq!(alone["verdict"], "incomplete");
    assert_eq!(cause(&alone, "stream_records_missing")["count"], "3");
    events.push(end(17, 100, 1, 11, 15, [0; 4]));
    let both = verdict_of(&Session::of(events)).await;
    assert_eq!(both["verdict"], "incomplete", "{both:#}");
    // Both are kept and each is checked on its own.
    assert_eq!(both["streams"]["end_records"], "2");
    assert_eq!(
        both["streams"]["listed"][0]["spans"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(cause(&both, "stream_records_missing")["count"], "3");
}

#[tokio::test]
async fn spans_that_follow_each_other_whole_read_complete_and_a_reused_pid_is_two_spans() {
    // A process that reconfigured its queue: two spans, each whole. The stream
    // carries the first end record itself, so it takes number 11 and the
    // second span starts at 12.
    let mut events = events_except(1, 10, &[]);
    events.push(end(11, 100, 6, 1, 10, [0; 4]));
    events.extend(events_except(12, 21, &[]));
    events.push(end(22, 100, 1, 12, 21, [0; 4]));
    let verdict = verdict_of(&Session::of(events)).await;
    assert_eq!(verdict["verdict"], "complete", "{verdict:#}");
    // The same, with the first life short of events 4 and 5.
    let mut events = events_except(1, 10, &[4, 5]);
    events.push(end(11, 100, 6, 1, 10, [0; 4]));
    events.extend(events_except(12, 21, &[]));
    events.push(end(22, 100, 1, 12, 21, [0; 4]));
    let verdict = verdict_of(&Session::of(events)).await;
    assert_eq!(verdict["verdict"], "incomplete");
    assert_eq!(cause(&verdict, "stream_records_missing")["count"], "2");
}

#[tokio::test]
async fn spans_that_overlap_leave_a_hole_or_move_the_first_number_are_causes() {
    // The second span starts inside the first.
    let mut events = events_except(1, 20, &[]);
    events.push(end(21, 100, 6, 1, 10, [0; 4]));
    events.push(end(22, 100, 1, 8, 20, [0; 4]));
    let verdict = verdict_of(&Session::of(events)).await;
    assert_eq!(verdict["verdict"], "unproven");
    assert!(codes(&verdict).contains(&"span_overlap"), "{verdict:#}");
    // Numbers 11 to 14 belong to no span and no record.
    let mut events = events_except(1, 10, &[]);
    events.extend(events_except(15, 20, &[]));
    events.push(end(21, 100, 6, 1, 10, [0; 4]));
    events.push(end(22, 100, 1, 15, 20, [0; 4]));
    let verdict = verdict_of(&Session::of(events)).await;
    let gap = cause(&verdict, "span_gap");
    assert_eq!(
        (gap["certainty"].as_str(), gap["count"].as_str()),
        (Some("loss"), Some("4"))
    );
}

#[tokio::test]
async fn stored_events_beyond_every_declared_span_are_a_cause() {
    // The end record says the stream ended at 5, yet 6 to 10 are stored.
    let mut events = events_except(1, 10, &[]);
    events.push(end(11, 100, 1, 1, 5, [0; 4]));
    let verdict = verdict_of(&Session::of(events)).await;
    assert_eq!(verdict["verdict"], "unproven");
    assert_eq!(cause(&verdict, "records_outside_spans")["count"], "5");
}

// Probe 5: a stop record that lacks what a reader would count is not zero.

#[tokio::test]
async fn a_stop_record_that_lacks_a_group_or_holds_the_wrong_type_is_never_read_as_zero() {
    let server = Server::start().await;
    let session = Session::honest();
    session.write(&server);
    let bytes = jsonl(&session.events).len() as u64;
    let broken = [
        // No counters, drain or sizes at all.
        json!({"schema": "reb-broker-stop-v1", "state": "stopped", "clean": true,
            "reason": "stop_signal", "durability": {"synced": true}}),
        // Counters of the wrong type.
        json!({"schema": "reb-broker-stop-v1", "state": "stopped", "clean": true,
            "reason": "stop_signal", "durability": {"synced": true},
            "drain": {"attempted": true, "completed": true},
            "stores": {"events_bytes": "x"},
            "counters": {"queue_drops": "7", "invalid": "3", "expired": "2"}}),
        {
            let mut record = broker_record(bytes, 1);
            record["counters"]
                .as_object_mut()
                .unwrap()
                .remove("queue_drops");
            record
        },
        {
            let mut record = broker_record(bytes, 1);
            record["connection"] = json!(null);
            record
        },
        {
            let mut record = broker_record(bytes, 1);
            record["reason"] = json!("exploded");
            record
        },
    ];
    for record in broken {
        server.file("events.jsonl.broker-stop-v1.json", &padded(&record));
        let verdict = completeness(&server).await;
        assert_eq!(verdict["verdict"], "unproven", "{record}");
        assert!(
            codes(&verdict).contains(&"broker_stop_invalid"),
            "{record}: {verdict:#}"
        );
        assert_eq!(
            cause(&verdict, "broker_stop_invalid")["certainty"],
            "unproven"
        );
    }
    // The receiver's record is held to the same.
    session.write(&server);
    let mut receiver = receiver_record();
    receiver["streams"]
        .as_object_mut()
        .unwrap()
        .remove("abandoned");
    server.file(
        "artifacts/receiver-stop-v1.json",
        &serde_json::to_vec(&receiver).unwrap(),
    );
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "unproven");
    assert!(
        codes(&verdict).contains(&"receiver_stop_invalid"),
        "{verdict:#}"
    );
}

// Probes 6 and 7: a replayed record, and what the broker saw that the store
// does not show.

#[tokio::test]
async fn a_replayed_event_never_hides_a_missing_one() {
    // Event 4 appears twice where 6 should be.
    let mut events = events_except(1, 10, &[6]);
    events.push(api(4));
    events.push(end(11, 100, 1, 1, 10, [0; 4]));
    let verdict = verdict_of(&Session::of(events)).await;
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
}

#[tokio::test]
async fn the_brokers_own_counts_must_match_what_the_store_holds() {
    // The broker accepted two end records and the store holds one.
    let session = Session::honest().with_broker(|record| {
        record["counters"]["stream_ends"] = json!(2);
    });
    let verdict = verdict_of(&session).await;
    assert_eq!(verdict["verdict"], "incomplete");
    let found = cause(&verdict, "end_records_lost");
    assert_eq!(
        (found["certainty"].as_str(), found["count"].as_str()),
        (Some("loss"), Some("1"))
    );
    // The store holds one the broker never counted.
    let session = Session::honest().with_broker(|record| {
        record["counters"]["stream_ends"] = json!(0);
    });
    let verdict = verdict_of(&session).await;
    assert!(
        codes(&verdict).contains(&"end_records_unexplained"),
        "{verdict:#}"
    );
    // A connection authenticated and delivered nothing: a stream with neither
    // an event nor an end record, which no count in the store can show.
    let session = Session::honest().with_broker(|record| {
        record["connection"]["records_received"] = json!(0);
    });
    let verdict = verdict_of(&session).await;
    assert_eq!(verdict["verdict"], "unproven");
    assert_eq!(
        cause(&verdict, "connection_delivered_nothing")["certainty"],
        "unproven"
    );
}

#[tokio::test]
async fn the_index_must_reach_the_bytes_the_broker_wrote() {
    let server = Server::start().await;
    Session::honest().write(&server);
    // The broker says it wrote more than the store holds.
    let bytes = jsonl(&Session::honest().events).len() as u64;
    server.file(
        "events.jsonl.broker-stop-v1.json",
        &padded(&broker_record(bytes + 640, 1)),
    );
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete");
    assert_eq!(cause(&verdict, "store_truncated")["count"], "640");
    // A store that ends in a record that never completed.
    server.file(
        "events.jsonl.broker-stop-v1.json",
        &padded(&broker_record(bytes, 1)),
    );
    let mut torn = std::fs::read(server.root.path().join("events.jsonl")).unwrap();
    torn.extend_from_slice(b"{\"protocol_version\":3,\"sess");
    server.file("events.jsonl", &torn);
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete");
    assert!(
        codes(&verdict).contains(&"torn_last_record")
            || codes(&verdict).contains(&"store_extended"),
        "{verdict:#}"
    );
    // One too long to be a record is a line that is no event, and is counted
    // as that alone.
    torn.resize(torn.len() + 9_000, b'x');
    server.file("events.jsonl", &torn);
    let verdict = completeness(&server).await;
    assert_eq!(cause(&verdict, "malformed_records")["count"], "1");
    assert!(
        !codes(&verdict).contains(&"torn_last_record"),
        "{verdict:#}"
    );
}

// Probe 10: what the launcher narrowed is named, never plain complete.

#[tokio::test]
async fn capture_limits_are_named_exclusions() {
    let mut session = Session::honest();
    session.configuration["duration_limited"] = json!(true);
    session.configuration["duration_seconds"] = json!(30);
    session.configuration["limits"] = json!({"wasm_samples_per_function": 1,
        "wasm_samples_per_indirect_site": null, "wasm_function_allow": "7",
        "wasm_function_deny": "3,4", "wasm_module_allowlist_sha256": "ab",
        "js_invocation_sites_sha256": null, "artifact_disk_reserve_mib": 4096});
    let verdict = verdict_of(&session).await;
    assert_eq!(
        verdict["verdict"], "complete_with_named_exclusions",
        "{verdict:#}"
    );
    assert_eq!(
        cause(&verdict, "capture_limits")["limits"],
        json!([
            "wasm_function_allow",
            "wasm_function_deny",
            "wasm_module_allowlist_sha256",
            "wasm_samples_per_function",
            "duration_seconds"
        ])
    );
    // A configuration with no limits group does not say, so it is not "none".
    session
        .configuration
        .as_object_mut()
        .unwrap()
        .remove("limits");
    let verdict = verdict_of(&session).await;
    assert_eq!(verdict["verdict"], "unproven");
    assert!(codes(&verdict).contains(&"configuration_unreadable"));
}

// The breaks the review made one at a time and found no test failing.

#[tokio::test]
async fn a_drain_that_stopped_before_the_browser_closed_is_named() {
    let session = Session::honest().with_broker(|record| {
        record["drain"]["completed"] = json!(false);
        record["drain"]["partial_bytes"] = json!(120);
    });
    let verdict = verdict_of(&session).await;
    assert_eq!(verdict["verdict"], "unproven");
    let found = cause(&verdict, "broker_drain_incomplete");
    assert_eq!(found["certainty"], "unproven");
    assert_eq!(found["partial_bytes"], "120");
}

#[tokio::test]
async fn a_torn_journal_line_still_says_the_evidence_was_cleared() {
    let server = Server::start().await;
    Session::honest().write(&server);
    // One clear, then a line cut off by a crash.
    let mut journal = b"{\"schema\":\"reb-clear-journal-v1\",\"time_unix_ms\":1,\"events_bytes\":900,\"origin_trace_bytes\":0,\"request_signal_bytes\":0}\n".to_vec();
    journal.extend_from_slice(b"{\"schema\":\"reb-clear-jour");
    server.file("events.jsonl.cleared-v1.jsonl", &journal);
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete");
    let found = cause(&verdict, "evidence_cleared");
    assert_eq!(found["certainty"], "loss");
    assert!(
        found["message"].as_str().unwrap().contains("damaged"),
        "{found}"
    );
    assert_eq!(verdict["sources"]["clear_journal"]["damaged"], true);
    // A journal that holds only the torn line still says a clear began.
    server.file(
        "events.jsonl.cleared-v1.jsonl",
        b"{\"schema\":\"reb-clear-jour",
    );
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete");
    assert_eq!(cause(&verdict, "evidence_cleared")["count"], "1");
}

#[tokio::test]
async fn streams_an_earlier_receiver_left_are_a_loss_that_a_later_run_does_not_erase() {
    let mut session = Session::honest();
    session.receiver["recovery"]["removed_stream_files"] = json!(2);
    let verdict = verdict_of(&session).await;
    assert_eq!(verdict["verdict"], "incomplete");
    let found = cause(&verdict, "earlier_receiver_streams_lost");
    assert_eq!(
        (found["certainty"].as_str(), found["count"].as_str()),
        (Some("loss"), Some("2"))
    );
    // An earlier receiver that was killed is named even when it left nothing.
    let mut session = Session::honest();
    session.receiver["recovery"]["earlier_runs_killed"] = json!(1);
    let verdict = verdict_of(&session).await;
    assert_eq!(cause(&verdict, "earlier_receiver_killed")["count"], "1");
}

#[tokio::test]
async fn a_killed_receivers_half_written_streams_are_found_on_disk() {
    let server = Server::start().await;
    let mut session = Session::honest();
    session.receiver = json!({"schema": "reb-receiver-stop-v1", "state": "running",
        "clean": false, "reason": "running", "mode": "socket", "session_id": "1",
        "recovery": {"removed_stream_files": 0, "recovered_manifest_bytes": 0,
            "earlier_runs_killed": 0}});
    session.write(&server);
    // Two streams the receiver was part-way through, in the store folder as a
    // receiver writes them, and a finished blob in the blob directory.
    server.file("artifacts/artifact-3.part", b"half");
    server.file("artifacts/artifact-9.part", b"half");
    server.file("artifacts/blobs/artifact-4.bin", b"whole");
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete");
    assert!(codes(&verdict).contains(&"receiver_not_stopped"));
    let found = cause(&verdict, "artifact_streams_lost");
    assert_eq!(
        (found["certainty"].as_str(), found["count"].as_str()),
        (Some("loss"), Some("2"))
    );
    // Without the partial streams the killed receiver is still unproven, and
    // no stream is blamed.
    std::fs::remove_file(server.root.path().join("artifacts/artifact-3.part")).unwrap();
    std::fs::remove_file(server.root.path().join("artifacts/artifact-9.part")).unwrap();
    let verdict = completeness(&server).await;
    assert!(codes(&verdict).contains(&"receiver_not_stopped"));
    assert!(!codes(&verdict).contains(&"artifact_streams_lost"));
}

/// Holds the exclusive lock a writer keeps for its life, as the broker does.
fn hold(path: &std::path::Path) -> std::fs::File {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .unwrap();
    // SAFETY: the descriptor is open for the call.
    assert_eq!(
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    file
}

#[tokio::test]
async fn a_writer_that_still_holds_its_lock_means_the_capture_is_running() {
    let server = Server::start().await;
    Session::honest().write(&server);
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "complete", "{verdict:#}");
    let broker = hold(&server.root.path().join("events.jsonl.reb-lock-v1"));
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "unproven");
    assert_eq!(verdict["capture"], "live");
    assert!(codes(&verdict).contains(&"capture_running"), "{verdict:#}");
    drop(broker);
    let receiver = hold(&server.root.path().join("artifacts/evidence.reb-lock-v1"));
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "unproven");
    assert!(codes(&verdict).contains(&"receiver_running"), "{verdict:#}");
    drop(receiver);
    assert_eq!(completeness(&server).await["verdict"], "complete");
}

// The receiver's stop record is compared with the store it left (review 2,
// F1): a manifest or blob that is not what the record says is named, and
// stored files that were not read back say so in the qualifier.

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}

/// A session whose receiver accepted `blobs` and stored them, manifest and
/// all, under `artifacts/`. Returns the manifest's lines in order.
fn stored_artifacts(server: &Server, blobs: &[&[u8]]) -> Vec<Vec<u8>> {
    let mut lines = Vec::new();
    for (index, bytes) in blobs.iter().enumerate() {
        let mut entry = vm_artifact(&server.root.path().join("artifacts"), bytes, "0");
        entry["artifact_id"] = json!((index + 1).to_string());
        let mut line = serde_json::to_vec(&entry).unwrap();
        line.push(b'\n');
        lines.push(line);
    }
    let manifest: Vec<u8> = lines.concat();
    server.file("artifacts/manifest.jsonl", &manifest);
    let mut session = Session::honest();
    session.receiver["artifacts"] =
        json!({"accepted": blobs.len(), "manifest_bytes": manifest.len()});
    session.write(server);
    lines
}

async fn completeness_of_contents(server: &Server) -> Value {
    let response = server
        .get("/api/session/completeness?verify=contents")
        .await;
    let bytes = assert_contract_response(response, "get", "/api/session/completeness", 200).await;
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn stored_files_are_checked_against_the_receivers_record_and_say_when_not_read_back() {
    let server = Server::start().await;
    let blobs: [&[u8]; 3] = [b"first artifact", b"second artifact", b"third artifact"];
    let lines = stored_artifacts(&server, &blobs);
    let manifest = server.root.path().join("artifacts/manifest.jsonl");
    // Everything the record names is there, and the contents were not read.
    let plain = completeness(&server).await;
    assert_eq!(plain["verdict"], "complete", "{plain:#}");
    assert_eq!(
        plain["qualifier"],
        "stored files present, contents not checked"
    );
    let asked = completeness_of_contents(&server).await;
    assert_eq!(asked["verdict"], "complete", "{asked:#}");
    assert_eq!(asked["qualifier"], Value::Null);
    // Once the contents were read back, a plain answer does not forget it
    // while the files are the ones that were read.
    assert_eq!(completeness(&server).await["qualifier"], Value::Null);
    // The manifest is gone: three artifacts were accepted and none is listed.
    let kept = std::fs::read(&manifest).unwrap();
    std::fs::remove_file(&manifest).unwrap();
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    let found = cause(&verdict, "artifact_manifest_short");
    assert_eq!(
        (found["certainty"].as_str(), found["count"].as_str()),
        (Some("loss"), Some("3"))
    );
    // Two of the three lines are left.
    server.file("artifacts/manifest.jsonl", &lines[..2].concat());
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    assert_eq!(cause(&verdict, "artifact_manifest_short")["count"], "1");
    // The same length of garbage is damaged, never complete.
    let garbage: Vec<u8> = lines
        .iter()
        .flat_map(|line| {
            let mut junk = vec![b'x'; line.len() - 1];
            junk.push(b'\n');
            junk
        })
        .collect();
    server.file("artifacts/manifest.jsonl", &garbage);
    let verdict = completeness(&server).await;
    assert_ne!(verdict["verdict"], "complete", "{verdict:#}");
    assert!(
        codes(&verdict).contains(&"artifact_manifest_damaged"),
        "{verdict:#}"
    );
    server.file("artifacts/manifest.jsonl", &kept);
    // A blob that is gone, and one of the same size with other bytes, which
    // only reading it back finds.
    let first = server
        .root
        .path()
        .join(format!("artifacts/blobs/{}.bin", sha256_hex(blobs[0])));
    std::fs::remove_file(&first).unwrap();
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    assert_eq!(
        cause(&verdict, "artifact_blobs_missing")["certainty"],
        "loss"
    );
    std::fs::write(&first, b"FIRST ARTIFACT").unwrap();
    let verdict = completeness_of_contents(&server).await;
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    assert_eq!(cause(&verdict, "artifact_blobs_corrupt")["count"], "1");
    std::fs::write(&first, blobs[0]).unwrap();
    let verdict = completeness_of_contents(&server).await;
    assert_eq!(verdict["verdict"], "complete", "{verdict:#}");
}

#[tokio::test]
async fn the_verify_parameter_takes_one_value_and_nothing_else_is_a_query() {
    let server = Server::start().await;
    Session::honest().write(&server);
    for query in [
        "verify=everything",
        "verify=",
        "limit=1",
        "verify=contents&verify=contents",
    ] {
        let bad = server
            .get(&format!("/api/session/completeness?{query}"))
            .await;
        assert_contract_response(bad, "get", "/api/session/completeness", 400).await;
    }
    // The summary's digest never reads stored contents: it says what it did
    // not check in the same words.
    server.wait_for_summary().await;
    let summary = server.get("/api/session/summary").await;
    let bytes = assert_contract_response(summary, "get", "/api/session/summary", 200).await;
    let summary: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(summary["completeness"]["verdict"], "complete");
    assert_eq!(summary["completeness"]["qualifier"], Value::Null);
}

// A verdict of only unproven causes is not worded as a proven loss.

#[tokio::test]
async fn a_verdict_has_three_words_and_a_loss_wins_over_unproven_causes() {
    // Unproven alone: the end record of the only stream is missing.
    let unproven = verdict_of(&Session::of(events_except(1, 10, &[]))).await;
    assert_eq!(unproven["verdict"], "unproven", "{unproven:#}");
    assert_eq!(unproven["summary"]["losses"], "0");
    // A proven loss next to the same unproven causes is incomplete.
    let mut events = events_except(1, 10, &[]);
    events.push(end(15, 100, 1, 1, 14, [0; 4]));
    let incomplete = verdict_of(&Session::of(events)).await;
    assert_eq!(incomplete["verdict"], "incomplete", "{incomplete:#}");
    assert_eq!(incomplete["qualifier"], Value::Null);
}

// A capture the browser does not support is a named exclusion, one it never
// confirmed is unproven (review 2, F9).

#[tokio::test]
async fn a_capture_the_browser_does_not_support_is_named_and_one_unconfirmed_is_unproven() {
    let mut session = Session::honest();
    session.configuration["captures"]["canvas_images"] = json!(true);
    session.configuration["support"]["canvas_images"] = json!("browser_unsupported");
    let verdict = verdict_of(&session).await;
    assert_eq!(
        verdict["verdict"], "complete_with_named_exclusions",
        "{verdict:#}"
    );
    assert_eq!(
        cause(&verdict, "captures_unsupported")["certainty"],
        "exclusion"
    );
    session.configuration["support"]["canvas_images"] = json!("unknown");
    let verdict = verdict_of(&session).await;
    assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
    assert_eq!(
        cause(&verdict, "capture_support_unconfirmed")["certainty"],
        "unproven"
    );
}

// A complete recording is judged from the verification report the launcher
// leaves beside the store (protocol/capture-completeness-v1.md). The reports
// of the real verifier are the unit tests'; this is the route and the summary
// reading the file from the session folder.

#[tokio::test]
async fn a_complete_recording_is_judged_from_the_report_beside_the_store() {
    let server = Server::start().await;
    let mut session = Session::honest();
    session.configuration["complete_recording"] = json!(true);
    session.write(&server);
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
    assert_eq!(
        cause(&verdict, "recording_report_missing")["certainty"],
        "unproven"
    );
    assert_eq!(verdict["recording"]["state"], "report_missing");
    assert_eq!(verdict["sources"]["recording_report"]["state"], "absent");

    // The report of a recording whose manifest the verifier could not read.
    server.file(
        "recording-verification.json",
        &serde_json::to_vec(&json!({
            "schema": "reb-recording-verification-v1", "directory": "recording",
            "browser_reasons": [], "manifest_readable": false,
            "manifest_error": "no such file", "condition_5_checked": false,
            "complete": false}))
        .unwrap(),
    );
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    assert_eq!(cause(&verdict, "recording_incomplete")["certainty"], "loss");
    assert_eq!(verdict["recording"]["state"], "judged");
    assert_eq!(verdict["sources"]["recording_report"]["state"], "present");
    let summary = server.get("/api/session/summary").await;
    let bytes = assert_contract_response(summary, "get", "/api/session/summary", 200).await;
    let summary: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        summary["completeness"]["losses"],
        json!(["recording_incomplete"])
    );

    // The same files under a configuration that says there was no recording.
    session.configuration["complete_recording"] = json!(false);
    session.write(&server);
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
    assert!(
        codes(&verdict).contains(&"configuration_contradicts_store"),
        "{verdict:#}"
    );
}
