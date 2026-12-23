//! The verdict over built inputs: the one clean session reads complete, and
//! each way a session can be short reads incomplete with a cause that names it.
use super::{
    ArtifactNames, Connections, DataUrls, ExclusionCount, ExclusionRecords, Files, IndexState,
    Inputs, LeftOut, ScriptTexts, Unattributed, WorkerAnswers,
    artifact_store::{Manifest, Pass, Store},
    assess,
    files::{Clears, Record},
    stop_schema::{BROKER_STOPPED, Field, Kind, RECEIVER_RUNNING, RECEIVER_STOPPED},
};
use crate::{
    broker_refusal::RefusalCount,
    capture_end::StreamEnd,
    event_index::{Ends, Problem, ReportedStream, Span, Totals, UnreportedStream},
    event_window::NamedGap,
    websocket::{records::Recorder, store::Loss},
};
use serde_json::{Value, json};

fn broker(state: &str, clean: bool, reason: &str) -> Value {
    json!({"schema": "reb-broker-stop-v2", "state": state, "clean": clean, "reason": reason,
        "detail": "", "mode": "socket", "session_id": "7", "browser_connected": false,
        "connection": {"authenticated": true, "records_received": 101},
        "drain": {"attempted": true, "completed": true, "kind": "session_end",
            "browser_open": false, "records": 0, "stream_ends": 0, "partial_bytes": 0},
        "stores": {"events_bytes": 1000, "events_lines": 101, "origin_trace_lines": 0,
            "request_signal_lines": 0},
        "durability": {"synced": true, "full_sync": true},
        "counters": {"accepted": 101, "invalid": 0, "refusals_recorded": 0,
            "category_rejected": 0, "expired": 0, "sequence_gaps": 0,
            "sequence_gaps_saturated": false, "queue_drops": 0, "queue_drops_saturated": false,
            "named_gaps": 0, "sequence_tracking_evictions": 0, "evicted": 0, "stream_ends": 1},
        "origin_trace_index": null, "request_signal_index": null})
}

fn receiver(state: &str, clean: bool) -> Value {
    json!({"schema": "reb-receiver-stop-v1", "state": state, "clean": clean,
        "reason": "stop_signal", "detail": "", "mode": "socket", "session_id": "7",
        "streams": {"opened": 2, "finished": 2, "aborted": 0, "abandoned": 0, "open_at_stop": 0,
            "dropped_after_refusal": 0},
        "artifacts": {"accepted": 2, "manifest_bytes": 1000},
        "refusals": {"invalid": 0, "sensitive_rejected": 0,
            "conflicts": 0, "io_errors": 0, "disk_reserve": 0},
        "recovery": {"removed_stream_files": 0, "recovered_manifest_bytes": 0,
            "earlier_runs_killed": 0},
        "durability": {"synced": true, "full_sync": true}})
}

/// What a receiver killed after it started leaves behind.
fn receiver_killed() -> Value {
    json!({"schema": "reb-receiver-stop-v1", "state": "running", "clean": false,
        "reason": "running", "mode": "socket", "session_id": "7",
        "recovery": {"removed_stream_files": 0, "recovered_manifest_bytes": 0,
            "earlier_runs_killed": 0}})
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
            "artifact_disk_reserve_mib": 512}})
}

fn clean_files() -> Files {
    Files {
        broker_stop: Record::Present(broker("stopped", true, "stop_signal")),
        receiver_stop: Record::Present(receiver("stopped", true)),
        configuration: Record::Present(configuration()),
        clears: None,
        events_bytes: Some(1000),
        broker_active: Some(false),
        receiver_active: Some(false),
        partial_streams: 0,
        artifact_store: stored(2, 1000),
        recording: Default::default(),
        recording_files: Default::default(),
        derived: Default::default(),
    }
}

const REUSES: LeftOut = LeftOut {
    one: "memory-cache reuse",
    many: "memory-cache reuses",
};

/// A store whose manifest is `bytes` long and lists `entries` artifacts, every
/// blob in place and its contents read back.
fn stored(entries: u64, bytes: u64) -> Store {
    Store {
        manifest: Manifest::Present { bytes },
        scan: Pass {
            entries,
            proven: entries,
            done: true,
            ..Pass::default()
        },
        deep: None,
    }
}

fn totals() -> Totals {
    Totals {
        indexed_to: 1000,
        sequence_gaps: 0,
        sequence_gaps_saturated: false,
        queue_drops: 0,
        queue_drops_saturated: false,
        named_gaps: Vec::new(),
        broker_refusals: Vec::new(),
        malformed_lines: 0,
        unreadable: Default::default(),
        lines: 101,
        duplicate_identities: 0,
        refused_executions: Default::default(),
    }
}

/// One end record of stream 10: numbers `first..=last`, `stored` of them in
/// the store, and the producer's own counts as `[drops, burned, refused,
/// unpublished]`. The record sits at `start` and took the number after `last`.
fn span(first: u64, last: u64, stored: u64, counts: [u64; 4], reason: usize, start: u64) -> Span {
    Span {
        start,
        carrier: 10,
        sequence: last + 1,
        end: StreamEnd {
            process: 10,
            first,
            last,
            drops: counts[0],
            burned: counts[1],
            refused: counts[2],
            unpublished: counts[3],
            excluded: 0,
            reason,
        },
        stored,
        restated: false,
    }
}

fn stream_of(spans: Vec<Span>, problems: Vec<Problem>, outside: u64) -> ReportedStream {
    ReportedStream {
        session: 7,
        process: 10,
        spans,
        problems,
        outside,
    }
}

fn whole(first: u64, last: u64, stored: u64, counts: [u64; 4], reason: usize) -> ReportedStream {
    stream_of(
        vec![span(first, last, stored, counts, reason, 900)],
        vec![],
        0,
    )
}

fn index() -> IndexState {
    IndexState {
        present: true,
        caught_up: true,
        indexed_to: 1000,
        scanned_to: 1000,
        file_end: 1000,
        long_line: false,
        stopped: None,
    }
}

struct Case {
    files: Files,
    totals: Totals,
    ends: Ends,
    exclusions: Vec<(LeftOut, u64)>,
    unattributed: Unattributed,
    worker_answers: WorkerAnswers,
    open_requests: u64,
    data_urls: DataUrls,
    content: Vec<(String, String, u64)>,
    /// The exclusion records, by (session, carrier, process).
    exclusion_records: ExclusionRecords,
    names: Option<ArtifactNames>,
    connections: Connections,
    index: IndexState,
    connected: bool,
}

impl Case {
    /// Stream 10 issued 1 to 100 and the store holds all 100, with one end
    /// record the broker also counted.
    fn complete() -> Self {
        Self {
            files: clean_files(),
            totals: totals(),
            ends: Ends {
                reported: vec![whole(1, 100, 100, [0; 4], 0)],
                unreported: Vec::new(),
                end_records: 1,
            },
            exclusions: Vec::new(),
            unattributed: Unattributed::default(),
            worker_answers: WorkerAnswers::default(),
            open_requests: 0,
            data_urls: DataUrls::default(),
            content: Vec::new(),
            exclusion_records: ExclusionRecords::new(),
            names: None,
            connections: Connections {
                recorder: Some(Recorder {
                    ended: true,
                    payloads: true,
                    logs: true,
                    others: true,
                }),
                loss: Loss::default(),
            },
            index: index(),
            connected: false,
        }
    }

    /// The verdict. Every one a test builds must have the shape
    /// protocol/openapi.json publishes, also in states an HTTP test does not
    /// reach, such as an index that is behind the store.
    fn verdict(&self) -> Value {
        let verdict = self.assessed();
        static PUBLISHED: std::sync::LazyLock<jsonschema::Validator> =
            std::sync::LazyLock::new(|| {
                let document: Value =
                    serde_json::from_str(include_str!("../../../../protocol/openapi.json"))
                        .unwrap();
                jsonschema::validator_for(&json!({
                    "$schema": "https://json-schema.org/draft/2020-12/schema",
                    "$ref": "#/components/schemas/SessionCompleteness",
                    "components": document["components"],
                }))
                .unwrap()
            });
        if let Err(error) = PUBLISHED.validate(&verdict) {
            panic!("not the published shape: {error}\n{verdict:#}");
        }
        verdict
    }

    fn assessed(&self) -> Value {
        assess(&Inputs {
            files: &self.files,
            totals: &self.totals,
            ends: &self.ends,
            exclusions: &self.exclusions,
            unattributed: self.unattributed,
            worker_answers: self.worker_answers,
            open_requests: self.open_requests,
            data_urls: self.data_urls,
            exclusion_records: &self.exclusion_records,
            names: self.names.as_ref(),
            connections: self.connections,
            left_out: &[],
            failures: &[],
            unanswered: 0,
            content: &self.content,
            index: &self.index,
            broker_connected: self.connected,
        })
    }

    /// The browser wrote an exclusion record, in the stream `carrier`, for the
    /// requests of `process`.
    fn exclusion_record(&mut self, carrier: u64, process: u64) {
        self.exclusion_records.insert(
            (7, carrier, process),
            vec![ExclusionCount {
                class: "extension_worker",
                unit: "requests",
                count: 12,
            }],
        );
    }

    /// The broker's record says it accepted `count` end records.
    fn broker_counts_ends(&mut self, count: u64) {
        let mut stop = broker("stopped", true, "stop_signal");
        stop["counters"]["stream_ends"] = json!(count);
        self.files.broker_stop = Record::Present(stop);
    }
}

fn codes(verdict: &Value, certainty: &str) -> Vec<String> {
    verdict["causes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|cause| cause["certainty"] == certainty)
        .map(|cause| cause["code"].as_str().unwrap().to_owned())
        .collect()
}

fn has(verdict: &Value, code: &str) -> bool {
    verdict["causes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|cause| cause["code"] == code)
}

fn cause<'a>(verdict: &'a Value, code: &str) -> &'a Value {
    verdict["causes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cause| cause["code"] == code)
        .unwrap_or_else(|| panic!("{code} is not a cause of {verdict:#}"))
}

#[test]
fn a_clean_session_whose_ledger_closes_reads_complete() {
    let verdict = Case::complete().verdict();
    assert_eq!(verdict["verdict"], "complete", "{verdict:#}");
    assert_eq!(verdict["capture"], "ended_clean");
    assert!(verdict["causes"].as_array().unwrap().is_empty());
    assert_eq!(verdict["streams"]["reported"], "1");
    assert_eq!(verdict["streams"]["end_records"], "1");
    let listed = &verdict["streams"]["listed"][0];
    assert_eq!(listed["spans"][0]["issued"], "100");
    assert_eq!(listed["spans"][0]["missing"], "0");
}

#[test]
fn a_named_exclusion_is_not_a_loss() {
    let mut case = Case::complete();
    case.exclusions = vec![(REUSES, 4)];
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "complete_with_named_exclusions");
    assert_eq!(codes(&verdict, "exclusion"), ["capture_exclusion"]);
    assert!(codes(&verdict, "loss").is_empty() && codes(&verdict, "unproven").is_empty());
    // A switched-off capture is named too.
    let mut case = Case::complete();
    case.files.configuration = Record::Present({
        let mut configuration = configuration();
        configuration["captures"]["request_stacks"] = json!(false);
        configuration
    });
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "complete_with_named_exclusions");
    assert_eq!(verdict["causes"][0]["captures"], json!(["request_stacks"]));
}

#[test]
fn a_session_says_which_connections_nothing_looked_for() {
    let mut case = Case::complete();
    case.connections.recorder = None;
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "complete_with_named_exclusions");
    let cause = &verdict["causes"][0];
    assert_eq!(cause["code"], "connections_not_recorded");
    assert!(cause["message"].as_str().unwrap().contains("WebSocket"));
    // A browser that counts no other kind still recorded every WebSocket.
    case.connections.recorder = Some(Recorder::default());
    let verdict = case.verdict();
    let cause = &verdict["causes"][0];
    assert_eq!(cause["code"], "connections_not_recorded");
    assert_eq!(cause["kind"], "WebTransport and WebRTC connections");
    // The records that would say so may be in the part not read yet.
    case.connections.recorder = None;
    case.index.caught_up = false;
    let causes = case.verdict()["causes"].to_string();
    assert!(!causes.contains("connections_not_recorded"), "{causes}");
}

#[test]
fn a_message_that_is_not_stored_whole_is_a_loss() {
    let mut case = Case::complete();
    case.connections.loss = Loss {
        messages: [1, 2],
        segments: 2,
    };
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete");
    let cause = &verdict["causes"][0];
    assert_eq!(cause["code"], "websocket_messages_lost");
    assert_eq!(
        (&cause["count"], &cause["segments"]),
        (&json!("3"), &json!("2"))
    );
}

#[test]
fn every_capture_limit_is_a_named_exclusion_never_plain_complete() {
    let digest = "a".repeat(64);
    let limits = [
        ("wasm_samples_per_function", json!(4)),
        ("wasm_samples_per_indirect_site", json!(2)),
        ("wasm_function_allow", json!("1,2")),
        ("wasm_function_deny", json!("3")),
        ("wasm_module_allowlist_sha256", json!(digest)),
        ("js_invocation_sites_sha256", json!(digest)),
    ];
    for (name, value) in limits {
        let mut case = Case::complete();
        let mut configuration = configuration();
        configuration["limits"][name] = value;
        case.files.configuration = Record::Present(configuration);
        let verdict = case.verdict();
        assert_eq!(
            verdict["verdict"], "complete_with_named_exclusions",
            "{name}: {verdict:#}"
        );
        assert_eq!(cause(&verdict, "capture_limits")["limits"], json!([name]));
    }
    // The time limit and an incomplete category mask are named too.
    let mut case = Case::complete();
    let mut limited = configuration();
    limited["duration_limited"] = json!(true);
    limited["duration_seconds"] = json!(60);
    case.files.configuration = Record::Present(limited);
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "complete_with_named_exclusions");
    assert_eq!(
        cause(&verdict, "capture_limits")["limits"],
        json!(["duration_seconds"])
    );
    let mut case = Case::complete();
    let mut masked = configuration();
    masked["category_mask"] = json!(5);
    masked["category_mask_complete"] = json!(false);
    case.files.configuration = Record::Present(masked);
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "complete_with_named_exclusions");
    assert_eq!(
        cause(&verdict, "captures_disabled")["captures"],
        json!(["category_mask"])
    );
    // The disk reserve is not a chosen narrowing: it is set in every session.
    assert_eq!(Case::complete().verdict()["verdict"], "complete");
}

/// A complete recording takes no Wasm samples unless asked, and its stream
/// holds every branch, so the samplers it left off are not an exclusion.
#[test]
fn a_complete_recording_without_wasm_samples_leaves_nothing_out() {
    let samplers = ["wasm_dispatch", "wasm_call_indirect", "wasm_every_record"];
    let off = |complete_recording: bool| {
        let mut case = Case::complete();
        let mut configuration = configuration();
        configuration["complete_recording"] = json!(complete_recording);
        for sampler in samplers {
            configuration["captures"][sampler] = json!(false);
        }
        configuration["captures"]["canvas_images"] = json!(false);
        case.files.configuration = Record::Present(configuration);
        case.verdict()
    };
    assert_eq!(
        cause(&off(true), "captures_disabled")["captures"],
        json!(["canvas_images"])
    );
    let other = off(false);
    let named = cause(&other, "captures_disabled")["captures"].clone();
    for sampler in samplers {
        assert!(
            named.as_array().unwrap().contains(&json!(sampler)),
            "{named}"
        );
    }
}

#[test]
fn a_configuration_that_does_not_say_is_not_read_as_no_limits() {
    for fault in [
        "limits",
        "captures",
        "category_mask_complete",
        "duration_limited",
    ] {
        let mut case = Case::complete();
        let mut configuration = configuration();
        configuration.as_object_mut().unwrap().remove(fault);
        case.files.configuration = Record::Present(configuration);
        let verdict = case.verdict();
        assert_eq!(verdict["verdict"], "unproven", "{fault}");
        assert!(
            has(&verdict, "configuration_unreadable"),
            "{fault}: {verdict:#}"
        );
    }
    // The browser's version came later: absent and null read, a word does not.
    for (version, unreadable) in [
        (json!("157.1.99.57"), false),
        (Value::Null, false),
        (json!("nightly"), true),
        (json!(157), true),
    ] {
        let mut case = Case::complete();
        let mut configuration = configuration();
        configuration["browser_version"] = version;
        case.files.configuration = Record::Present(configuration);
        assert_eq!(has(&case.verdict(), "configuration_unreadable"), unreadable);
    }
}

#[test]
fn nothing_faulty_ever_reads_complete() {
    /// A named fault, how it breaks a clean case and the cause it must raise.
    type Fault<'a> = (&'a str, Box<dyn Fn(&mut Case)>, &'a str);
    let faults: Vec<Fault> = vec![
        (
            "broker killed",
            Box::new(|c| {
                c.files.broker_stop = Record::Present(json!({"schema": "reb-broker-stop-v1",
                    "state": "running", "clean": false, "reason": "running"}));
            }),
            "broker_not_stopped",
        ),
        (
            "broker record missing",
            Box::new(|c| c.files.broker_stop = Record::Absent),
            "broker_stop_missing",
        ),
        (
            "broker record unreadable",
            Box::new(|c| c.files.broker_stop = Record::Unreadable("it is not valid JSON".into())),
            "broker_stop_unreadable",
        ),
        (
            "broker record in a state nobody writes",
            Box::new(|c| {
                c.files.broker_stop = Record::Present(broker("paused", true, "stop_signal"));
            }),
            "broker_stop_invalid",
        ),
        (
            "receiver killed",
            Box::new(|c| {
                c.files.receiver_stop = Record::Present(receiver_killed());
                c.files.partial_streams = 2;
            }),
            "receiver_not_stopped",
        ),
        (
            "receiver killed with streams open",
            Box::new(|c| {
                c.files.receiver_stop = Record::Present(receiver_killed());
                c.files.partial_streams = 2;
            }),
            "artifact_streams_lost",
        ),
        (
            "receiver record missing",
            Box::new(|c| c.files.receiver_stop = Record::Absent),
            "receiver_stop_missing",
        ),
        (
            "an earlier receiver left streams that a restart removed",
            Box::new(|c| {
                let mut stop = receiver("stopped", true);
                stop["recovery"]["removed_stream_files"] = json!(2);
                c.files.receiver_stop = Record::Present(stop);
            }),
            "earlier_receiver_streams_lost",
        ),
        (
            "an earlier receiver was killed",
            Box::new(|c| {
                let mut stop = receiver("stopped", true);
                stop["recovery"]["earlier_runs_killed"] = json!(1);
                c.files.receiver_stop = Record::Present(stop);
            }),
            "earlier_receiver_killed",
        ),
        (
            "torn last line",
            Box::new(|c| {
                c.index.file_end = 1042;
                c.index.scanned_to = 1042;
            }),
            "torn_last_record",
        ),
        (
            "full disk",
            Box::new(|c| {
                let mut stop = broker("failed", false, "store_write_error");
                stop["detail"] = json!("No space left on device");
                stop["durability"]["synced"] = json!(false);
                stop["drain"]["attempted"] = json!(false);
                c.files.broker_stop = Record::Present(stop);
            }),
            "store_write_failed",
        ),
        (
            "missing end record",
            Box::new(|c| {
                c.ends = Ends {
                    reported: Vec::new(),
                    unreported: vec![UnreportedStream {
                        session: 7,
                        process: 10,
                        low: 1,
                        high: 13,
                        holes: 3,
                    }],
                    end_records: 0,
                };
                c.broker_counts_ends(0);
            }),
            "browser_end_missing",
        ),
        (
            "events missing inside a stream",
            Box::new(|c| c.ends.reported[0] = whole(1, 100, 80, [0; 4], 0)),
            "stream_records_missing",
        ),
        (
            "events missing at the end of a stream",
            Box::new(|c| c.ends.reported[0] = whole(1, 100, 50, [0; 4], 0)),
            "stream_records_missing",
        ),
        (
            "events missing at the start of a stream",
            Box::new(|c| c.ends.reported[0] = whole(1, 100, 90, [0; 4], 0)),
            "stream_records_missing",
        ),
        (
            "a drop count",
            Box::new(|c| c.ends.reported[0] = whole(1, 100, 97, [3, 0, 0, 0], 0)),
            "queue_drops",
        ),
        (
            "drop markers alone",
            Box::new(|c| c.totals.queue_drops = 4),
            "queue_drops",
        ),
        (
            "a refused event",
            Box::new(|c| c.ends.reported[0] = whole(1, 100, 99, [0, 0, 1, 0], 0)),
            "events_refused_at_admission",
        ),
        (
            "events the process was writing when it died",
            Box::new(|c| c.ends.reported[0] = whole(1, 100, 98, [0, 0, 0, 2], 0)),
            "events_unpublished",
        ),
        (
            "a stalled producer",
            Box::new(|c| c.ends.reported[0] = whole(1, 100, 100, [0; 4], 4)),
            "stream_stalled",
        ),
        (
            "a cleared session",
            Box::new(|c| {
                c.files.clears = Some(Clears {
                    clears: 1,
                    event_bytes: 900,
                    damaged: false,
                });
                c.files.events_bytes = Some(0);
            }),
            "evidence_cleared",
        ),
        (
            "an old session",
            Box::new(|c| {
                c.files.broker_stop = Record::Absent;
                c.files.receiver_stop = Record::Absent;
                c.files.configuration = Record::Absent;
                c.ends = Ends::default();
            }),
            "configuration_missing",
        ),
        (
            "the store is shorter than the broker wrote",
            Box::new(|c| c.files.events_bytes = Some(640)),
            "store_truncated",
        ),
        (
            "the store grew after the stop",
            Box::new(|c| c.files.events_bytes = Some(1200)),
            "store_extended",
        ),
        (
            "a named gap",
            Box::new(|c| {
                c.totals.named_gaps = vec![NamedGap {
                    category: "runtime".into(),
                    reason: "debugger_observation_budget".into(),
                    count: 2,
                }];
            }),
            "named_gap",
        ),
        (
            "an unreadable record",
            Box::new(|c| c.totals.malformed_lines = 1),
            "malformed_records",
        ),
        (
            "the broker could not sync",
            Box::new(|c| {
                let mut stop = broker("stopped", true, "stop_signal");
                stop["durability"]["synced"] = json!(false);
                c.files.broker_stop = Record::Present(stop);
            }),
            "broker_sync_failed",
        ),
        (
            "records expired",
            Box::new(|c| {
                let mut stop = broker("stopped", true, "stop_signal");
                stop["counters"]["expired"] = json!(5);
                c.files.broker_stop = Record::Present(stop);
            }),
            "records_expired",
        ),
        (
            "the drain gave up before the browser closed",
            Box::new(|c| {
                let mut stop = broker("stopped", true, "stop_signal");
                stop["drain"]["completed"] = json!(false);
                c.files.broker_stop = Record::Present(stop);
            }),
            "broker_drain_incomplete",
        ),
        (
            "a record cut short by the end of the connection",
            Box::new(|c| {
                let mut stop = broker("stopped", true, "stop_signal");
                stop["drain"]["partial_bytes"] = json!(120);
                c.files.broker_stop = Record::Present(stop);
            }),
            "broker_partial_record",
        ),
        (
            "a browser that connected and delivered nothing",
            Box::new(|c| {
                let mut stop = broker("stopped", true, "stop_signal");
                stop["connection"]["records_received"] = json!(0);
                c.files.broker_stop = Record::Present(stop);
            }),
            "connection_delivered_nothing",
        ),
        (
            "the index is behind",
            Box::new(|c| c.index.caught_up = false),
            "index_behind",
        ),
        (
            "the index stops short of the bytes the broker wrote",
            Box::new(|c| {
                c.index.indexed_to = 500;
                c.index.scanned_to = 500;
                c.index.file_end = 500;
            }),
            "index_short_of_stop_record",
        ),
        (
            "the store cannot be read",
            Box::new(|c| c.index.stopped = Some("a record is oversized".into())),
            "store_unreadable",
        ),
    ];
    for (name, fault, code) in faults {
        let mut case = Case::complete();
        fault(&mut case);
        let verdict = case.verdict();
        // A fault is a loss or it is unproven, and the word says which: a
        // session that lost something is `incomplete`, one that only cannot
        // show it lost nothing is `unproven`, and neither reads complete.
        let proven_loss = !codes(&verdict, "loss").is_empty();
        let word = if proven_loss {
            "incomplete"
        } else {
            "unproven"
        };
        assert_eq!(verdict["verdict"], word, "{name}: {verdict:#}");
        assert!(has(&verdict, code), "{name} names {code}: {verdict:#}");
        assert_ne!(cause(&verdict, code)["certainty"], "exclusion", "{name}");
    }
}

#[test]
fn a_running_capture_is_never_complete_and_names_why() {
    for (connected, lock) in [(true, Some(false)), (false, Some(true))] {
        let mut case = Case::complete();
        case.connected = connected;
        case.files.broker_active = lock;
        let verdict = case.verdict();
        assert_eq!(verdict["verdict"], "unproven");
        assert_eq!(verdict["capture"], "live");
        assert!(has(&verdict, "capture_running"));
    }
}

#[test]
fn a_session_with_no_streams_has_nothing_to_rest_a_claim_on() {
    let mut case = Case::complete();
    case.ends = Ends::default();
    case.broker_counts_ends(0);
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "unproven");
    assert!(has(&verdict, "no_streams"));
}

#[test]
fn holes_alone_are_not_loss_but_an_unreported_stream_is_unproven() {
    let mut case = Case::complete();
    // v0.6.0 burns a number per request body: the holes are counted, not blamed.
    case.totals.sequence_gaps = 12;
    case.ends = Ends {
        reported: Vec::new(),
        unreported: vec![UnreportedStream {
            session: 7,
            process: 10,
            low: 1,
            high: 22,
            holes: 12,
        }],
        end_records: 0,
    };
    case.broker_counts_ends(0);
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "unproven");
    assert!(codes(&verdict, "loss").is_empty(), "{verdict:#}");
    assert_eq!(codes(&verdict, "unproven"), ["browser_end_missing"]);
    let found = cause(&verdict, "browser_end_missing");
    assert_eq!(found["streams"][0]["process_id"], 10);
    assert!(
        found["message"]
            .as_str()
            .unwrap()
            .contains("did not report its final counts")
    );
    // A broker stopped while the browser was connected says why it has none.
    let mut stop = broker("stopped", true, "stop_signal");
    stop["counters"]["stream_ends"] = json!(0);
    stop["browser_connected"] = json!(true);
    case.files.broker_stop = Record::Present(stop);
    let verdict = case.verdict();
    assert!(
        cause(&verdict, "browser_end_missing")["message"]
            .as_str()
            .unwrap()
            .contains("still connected")
    );
}

// The independent review's probes: a ledger is exact, so a count that hides a
// missing event or claims more than was issued is never complete.

#[test]
fn burned_numbers_are_unverified_and_never_hide_a_loss() {
    // 1..=100 with 3 numbers missing and three declared burned: the store
    // cannot show the three are not events, so this is not complete.
    let mut case = Case::complete();
    case.ends.reported[0] = whole(1, 100, 97, [0, 3, 0, 0], 0);
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
    assert!(has(&verdict, "burned_numbers_unverified"));
    assert!(
        !has(&verdict, "stream_records_missing"),
        "the ledger closes"
    );
    // Two lost events under a burned count of three: stored 95 of 100.
    case.ends.reported[0] = whole(1, 100, 95, [0, 3, 0, 0], 0);
    let verdict = case.verdict();
    assert_eq!(cause(&verdict, "stream_records_missing")["count"], "2");
    assert!(has(&verdict, "burned_numbers_unverified"));
}

#[test]
fn counts_that_cannot_all_be_true_overclaim_instead_of_hiding_the_stream() {
    for counts in [
        [0, u64::MAX, 0, 0],
        [u64::MAX, u64::MAX, u64::MAX, u64::MAX],
        [0, 0, 50, 0],
    ] {
        let mut case = Case::complete();
        case.ends.reported[0] = whole(1, 100, 100, counts, 0);
        let verdict = case.verdict();
        // Refused numbers are a loss of their own; the rest only overclaim.
        let word = if counts[2] > 0 {
            "incomplete"
        } else {
            "unproven"
        };
        assert_eq!(verdict["verdict"], word, "{counts:?}: {verdict:#}");
        assert!(
            has(&verdict, "stream_ledger_overclaims"),
            "{counts:?}: {verdict:#}"
        );
    }
    let mut case = Case::complete();
    case.ends.reported[0] = whole(1, 100, 100, [u64::MAX; 4], 0);
    let verdict = case.verdict();
    let found = cause(&verdict, "stream_ledger_overclaims");
    assert_eq!(found["certainty"], "unproven");
    assert!(found["count"].as_str().unwrap().parse::<u128>().unwrap() > u128::from(u64::MAX));
}

#[test]
fn every_span_of_a_process_is_checked_never_the_last_only() {
    // The first span lost 3 events; the second is whole. The last record alone
    // would read complete.
    let mut case = Case::complete();
    case.ends.reported[0] = stream_of(
        vec![
            span(1, 50, 47, [0; 4], 5, 500),
            span(51, 100, 50, [0; 4], 0, 900),
        ],
        vec![],
        0,
    );
    case.ends.end_records = 2;
    case.broker_counts_ends(2);
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete");
    let missing = cause(&verdict, "stream_records_missing");
    assert_eq!(missing["count"], "3");
    assert_eq!(missing["streams"][0]["process_id"], 10);
    // Both spans whole and adjacent read complete.
    case.ends.reported[0] = stream_of(
        vec![
            span(1, 50, 50, [0; 4], 5, 500),
            span(51, 100, 50, [0; 4], 0, 900),
        ],
        vec![],
        0,
    );
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "complete", "{verdict:#}");
    assert_eq!(
        verdict["streams"]["listed"][0]["spans"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn spans_that_overlap_leave_a_hole_or_change_the_first_number_are_causes() {
    let mut case = Case::complete();
    case.ends.end_records = 2;
    case.broker_counts_ends(2);
    case.ends.reported[0] = stream_of(
        vec![
            span(1, 50, 50, [0; 4], 5, 500),
            span(40, 100, 61, [0; 4], 0, 900),
        ],
        vec![Problem::Overlap {
            first: 40,
            last: 100,
            other_first: 1,
            other_last: 50,
        }],
        0,
    );
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "unproven");
    assert!(has(&verdict, "span_overlap"), "{verdict:#}");
    // A hole between spans: 51..=59 are in no span and no store.
    case.ends.reported[0] = stream_of(
        vec![
            span(1, 50, 50, [0; 4], 5, 500),
            span(60, 100, 41, [0; 4], 0, 900),
        ],
        vec![Problem::Gap {
            after: 50,
            before: 60,
            unaccounted: 9,
        }],
        0,
    );
    let verdict = case.verdict();
    assert_eq!(cause(&verdict, "span_gap")["count"], "9");
    assert_eq!(cause(&verdict, "span_gap")["certainty"], "loss");
    // A restating record that reports less than the stalled one it restates.
    case.ends.reported[0] = stream_of(
        vec![
            span(1, 100, 100, [0; 4], 4, 500),
            span(1, 100, 100, [0; 4], 0, 900),
        ],
        vec![Problem::Regress {
            first: 1,
            last: 100,
        }],
        0,
    );
    case.ends.reported[0].spans[0].restated = true;
    assert!(has(&case.verdict(), "span_counters_regress"));
}

#[test]
fn stored_events_outside_every_span_are_a_cause() {
    let mut case = Case::complete();
    case.ends.reported[0] = stream_of(vec![span(1, 100, 100, [0; 4], 0, 900)], vec![], 5);
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "unproven");
    assert_eq!(cause(&verdict, "records_outside_spans")["count"], "5");
}

#[test]
fn a_restated_stalled_span_is_replaced_by_its_restatement_only() {
    let mut case = Case::complete();
    case.ends.end_records = 2;
    case.broker_counts_ends(2);
    let mut stalled = span(1, 100, 100, [0; 4], 4, 500);
    stalled.restated = true;
    case.ends.reported[0] = stream_of(vec![stalled, span(1, 100, 100, [0; 4], 0, 900)], vec![], 0);
    assert_eq!(case.verdict()["verdict"], "complete");
}

/// Every field the schema names, by path and kind.
fn paths(prefix: &str, fields: &[Field], found: &mut Vec<(String, Kind)>) {
    for Field(name, kind) in fields {
        let path = if prefix.is_empty() {
            (*name).to_owned()
        } else {
            format!("{prefix}.{name}")
        };
        found.push((path.clone(), *kind));
        if let Kind::Group(inner) = kind {
            paths(&path, inner, found);
        }
    }
}

fn remove(record: &mut Value, path: &str) {
    let mut at = record;
    let mut names = path.split('.').peekable();
    while let Some(name) = names.next() {
        if names.peek().is_none() {
            at.as_object_mut().unwrap().remove(name);
        } else {
            at = &mut at[name];
        }
    }
}

fn set(record: &mut Value, path: &str, value: Value) {
    let mut at = record;
    for name in path.split('.') {
        at = &mut at[name];
    }
    *at = value;
}

#[test]
fn a_broker_stop_record_lacking_a_group_or_field_or_holding_a_wrong_type_is_invalid() {
    let mut found = Vec::new();
    paths("", BROKER_STOPPED, &mut found);
    assert!(
        found.len() > 30,
        "the schema lists the broker's whole record"
    );
    for (path, kind) in &found {
        // Missing is never zero: each missing field or group is a cause.
        let mut case = Case::complete();
        let mut stop = broker("stopped", true, "stop_signal");
        remove(&mut stop, path);
        case.files.broker_stop = Record::Present(stop);
        let verdict = case.verdict();
        assert_eq!(
            verdict["verdict"], "unproven",
            "{path} missing: {verdict:#}"
        );
        assert!(
            has(&verdict, "broker_stop_invalid"),
            "{path} missing: {verdict:#}"
        );
        // A value of the wrong type is a cause too.
        let wrong = match kind {
            Kind::Bool | Kind::Count | Kind::Text | Kind::OneOf(_) => json!([1]),
            Kind::Group(_) | Kind::ObjectOrNull => json!("x"),
        };
        let mut stop = broker("stopped", true, "stop_signal");
        set(&mut stop, path, wrong);
        case.files.broker_stop = Record::Present(stop);
        let verdict = case.verdict();
        assert!(
            has(&verdict, "broker_stop_invalid"),
            "{path} wrong: {verdict:#}"
        );
    }
    // Counts as text, negative or fractional are not counts.
    for value in [json!("5"), json!(-1), json!(1.5), json!(null)] {
        let mut case = Case::complete();
        let mut stop = broker("stopped", true, "stop_signal");
        stop["counters"]["queue_drops"] = value;
        case.files.broker_stop = Record::Present(stop);
        assert!(has(&case.verdict(), "broker_stop_invalid"));
    }
}

/// A sampling window that filled is a declared omission. The broker counts it
/// apart from real drops, and one that did not is read for what it meant.
#[test]
fn a_named_gap_is_never_a_broker_queue_drop() {
    let drops = |stop: Value, named: u64| {
        let mut case = Case::complete();
        if named > 0 {
            case.totals.named_gaps = vec![NamedGap {
                category: "vm".into(),
                reason: "native_wasm_dispatch_budget_incomplete".into(),
                count: named,
            }];
        }
        case.files.broker_stop = Record::Present(stop);
        let verdict = case.verdict();
        assert_eq!(has(&verdict, "named_gap"), named > 0, "{verdict:#}");
        assert!(!has(&verdict, "broker_stop_invalid"), "{verdict:#}");
        has(&verdict, "broker_queue_drops")
            .then(|| cause(&verdict, "broker_queue_drops")["count"].clone())
    };
    let counted = |schema: &str, queue_drops: u64, named_gaps: Option<u64>| {
        let mut stop = broker("stopped", true, "stop_signal");
        stop["schema"] = json!(schema);
        stop["counters"]["queue_drops"] = json!(queue_drops);
        match named_gaps {
            Some(count) => stop["counters"]["named_gaps"] = json!(count),
            None => {
                stop["counters"]
                    .as_object_mut()
                    .unwrap()
                    .remove("named_gaps");
            }
        }
        stop
    };
    let (v1, v2) = ("reb-broker-stop-v1", "reb-broker-stop-v2");
    assert_eq!(drops(counted(v2, 0, Some(3)), 3), None);
    assert_eq!(drops(counted(v2, 2, Some(3)), 3), Some(json!("2")));
    assert_eq!(drops(counted(v1, 3, None), 3), None);
    assert_eq!(drops(counted(v1, 5, None), 3), Some(json!("2")));
    // The new schema promises the count.
    let mut case = Case::complete();
    case.files.broker_stop = Record::Present(counted(v2, 0, None));
    assert!(has(&case.verdict(), "broker_stop_invalid"));
}

#[test]
fn a_receiver_stop_record_lacking_a_group_or_field_is_invalid_stopped_or_killed() {
    let mut found = Vec::new();
    paths("", RECEIVER_STOPPED, &mut found);
    for (path, _) in &found {
        let mut case = Case::complete();
        let mut stop = receiver("stopped", true);
        remove(&mut stop, path);
        case.files.receiver_stop = Record::Present(stop);
        let verdict = case.verdict();
        assert_eq!(verdict["verdict"], "unproven", "{path}: {verdict:#}");
        assert!(
            has(&verdict, "receiver_stop_invalid"),
            "{path}: {verdict:#}"
        );
    }
    let mut found = Vec::new();
    paths("", RECEIVER_RUNNING, &mut found);
    for (path, _) in &found {
        let mut case = Case::complete();
        let mut stop = receiver_killed();
        remove(&mut stop, path);
        case.files.receiver_stop = Record::Present(stop);
        assert!(has(&case.verdict(), "receiver_stop_invalid"), "{path}");
    }
}

#[test]
fn the_broker_and_the_store_agree_on_how_many_end_records_there_are() {
    let mut case = Case::complete();
    case.broker_counts_ends(3);
    let verdict = case.verdict();
    let lost = cause(&verdict, "end_records_lost");
    assert_eq!(
        (lost["certainty"].as_str(), lost["count"].as_str()),
        (Some("loss"), Some("2"))
    );
    assert_eq!(verdict["verdict"], "incomplete");
    case.broker_counts_ends(0);
    let verdict = case.verdict();
    assert_eq!(
        cause(&verdict, "end_records_unexplained")["certainty"],
        "unproven"
    );
    assert_eq!(verdict["verdict"], "unproven");
}

#[test]
fn a_session_with_no_receiver_is_not_faulted_for_it() {
    let mut case = Case::complete();
    case.files.receiver_stop = Record::Absent;
    case.files.artifact_store = Store::default();
    case.files.configuration = Record::Present({
        let mut configuration = configuration();
        configuration["artifact_receiver"] = json!(false);
        configuration
    });
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "complete");
    assert_eq!(verdict["receiver"]["state"], "not_used");
}

#[test]
fn a_cleared_session_does_not_also_blame_the_short_store() {
    let mut case = Case::complete();
    case.files.clears = Some(Clears {
        clears: 2,
        event_bytes: 900,
        damaged: false,
    });
    case.files.events_bytes = Some(0);
    let verdict = case.verdict();
    assert!(has(&verdict, "evidence_cleared"));
    assert!(!has(&verdict, "store_truncated"));
    assert_eq!(cause(&verdict, "evidence_cleared")["count"], "2");
}

#[test]
fn a_damaged_clear_journal_still_says_a_clear_happened() {
    let mut case = Case::complete();
    case.files.clears = Some(Clears {
        clears: 1,
        event_bytes: 0,
        damaged: true,
    });
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete");
    assert!(
        cause(&verdict, "evidence_cleared")["message"]
            .as_str()
            .unwrap()
            .contains("damaged")
    );
}

#[test]
fn the_digest_keeps_the_codes_that_decide_the_verdict() {
    let mut case = Case::complete();
    case.ends.reported[0] = whole(1, 100, 80, [0; 4], 0);
    let digest = super::digest(&case.verdict());
    assert_eq!(digest["verdict"], "incomplete");
    assert_eq!(digest["losses"], json!(["stream_records_missing"]));
    assert_eq!(digest["read"], "get_session_completeness");
}

mod excluded_events;
mod page_ended;
mod recording;
mod second_review;
mod stored_files;
mod third_review;
