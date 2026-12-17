//! The verdict over built inputs: the one clean session reads complete, and
//! each way a session can be short reads incomplete with a cause that names it.
use super::{
    Files, IndexState, Inputs, assess,
    files::{Clears, Record},
};
use crate::{
    capture_end::StreamEnd,
    event_index::{Ends, ReportedStream, Totals, UnreportedStream},
    event_window::NamedGap,
};
use serde_json::{Value, json};

fn broker(state: &str, clean: bool, reason: &str) -> Value {
    json!({"schema": "reb-broker-stop-v1", "state": state, "clean": clean, "reason": reason,
        "detail": "", "mode": "socket", "browser_connected": false,
        "drain": {"attempted": true, "completed": true, "records": 0},
        "stores": {"events_bytes": 1000, "events_lines": 5},
        "durability": {"synced": true, "full_sync": true},
        "counters": {"accepted": 5, "invalid": 0, "refusals_recorded": 0, "category_rejected": 0,
            "expired": 0, "sequence_gaps": 0, "sequence_gaps_saturated": false, "queue_drops": 0,
            "queue_drops_saturated": false, "stream_ends": 1}})
}

fn receiver(state: &str, clean: bool) -> Value {
    json!({"schema": "reb-receiver-stop-v1", "state": state, "clean": clean,
        "reason": "stop_signal",
        "streams": {"opened": 2, "finished": 2, "aborted": 0, "abandoned": 0, "open_at_stop": 0,
            "dropped_after_refusal": 0},
        "artifacts": {"accepted": 2}, "refusals": {"invalid": 0, "sensitive_rejected": 0,
            "conflicts": 0, "io_errors": 0, "disk_reserve": 0},
        "recovery": {"removed_stream_files": 0, "recovered_manifest_bytes": 0},
        "durability": {"synced": true, "full_sync": true}})
}

fn clean_files() -> Files {
    Files {
        broker_stop: Record::Present(broker("stopped", true, "stop_signal")),
        receiver_stop: Record::Present(receiver("stopped", true)),
        configuration: Record::Present(json!({"schema": "reb-capture-configuration-v1",
            "artifact_receiver": true, "captures": {"request_content": true},
            "category_mask_complete": true})),
        clears: None,
        events_bytes: Some(1000),
        broker_active: Some(false),
        receiver_active: Some(false),
        partial_streams: 0,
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
    }
}

fn stream(first: u64, last: u64, stored: u64, counts: [u64; 3], reason: usize) -> ReportedStream {
    ReportedStream {
        session: 7,
        end: StreamEnd {
            process: 10,
            first,
            last,
            drops: counts[0],
            burned: counts[1],
            refused: counts[2],
            unpublished: 0,
            reason,
        },
        records: 1,
        stored,
    }
}

fn index() -> IndexState {
    IndexState {
        present: true,
        caught_up: true,
        indexed_to: 1000,
        scanned_to: 1000,
        file_end: 1000,
        stopped: None,
    }
}

struct Case {
    files: Files,
    totals: Totals,
    ends: Ends,
    exclusions: Vec<(&'static str, u64)>,
    index: IndexState,
    connected: bool,
}

impl Case {
    /// Stream 10 issued 1 to 100: 94 stored, 6 burned for request bodies.
    fn complete() -> Self {
        Self {
            files: clean_files(),
            totals: totals(),
            ends: Ends {
                reported: vec![stream(1, 100, 94, [0, 6, 0], 0)],
                unreported: Vec::new(),
            },
            exclusions: Vec::new(),
            index: index(),
            connected: false,
        }
    }

    fn verdict(&self) -> Value {
        assess(&Inputs {
            files: &self.files,
            totals: &self.totals,
            ends: &self.ends,
            exclusions: &self.exclusions,
            left_out: &[],
            failures: &[],
            content: &[],
            index: &self.index,
            broker_connected: self.connected,
        })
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

#[test]
fn a_clean_session_whose_ledger_closes_reads_complete() {
    let verdict = Case::complete().verdict();
    assert_eq!(verdict["verdict"], "complete", "{verdict:#}");
    assert_eq!(verdict["capture"], "ended_clean");
    assert!(verdict["causes"].as_array().unwrap().is_empty());
    assert_eq!(verdict["streams"]["reported"], "1");
    assert_eq!(verdict["streams"]["listed"][0]["issued"], "100");
    assert_eq!(verdict["streams"]["listed"][0]["missing"], "0");
}

#[test]
fn a_named_exclusion_is_not_a_loss() {
    let mut case = Case::complete();
    case.exclusions = vec![("memory-cache reuses", 4)];
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "complete_with_named_exclusions");
    assert_eq!(codes(&verdict, "exclusion"), ["capture_exclusion"]);
    assert!(codes(&verdict, "loss").is_empty() && codes(&verdict, "unproven").is_empty());
    // A switched-off capture is named too.
    let mut case = Case::complete();
    case.files.configuration = Record::Present(json!({"artifact_receiver": true,
        "captures": {"request_stacks": false, "wasm_dispatch": true}}));
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "complete_with_named_exclusions");
    assert_eq!(verdict["causes"][0]["captures"], json!(["request_stacks"]));
}

#[test]
fn nothing_faulty_ever_reads_complete() {
    /// A named fault, how it breaks a clean case and the cause it must raise.
    type Fault<'a> = (&'a str, Box<dyn Fn(&mut Case)>, &'a str);
    let faults: Vec<Fault> = vec![
        (
            "broker killed",
            Box::new(|c| {
                c.files.broker_stop = Record::Present(broker("running", false, "running"));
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
            "receiver killed",
            Box::new(|c| {
                c.files.receiver_stop = Record::Present(receiver("running", false));
                c.files.partial_streams = 2;
            }),
            "receiver_not_stopped",
        ),
        (
            "receiver killed with streams open",
            Box::new(|c| {
                c.files.receiver_stop = Record::Present(receiver("running", false));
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
                c.files.broker_stop = Record::Present(json!({
                    "schema": "reb-broker-stop-v1", "state": "failed", "clean": false,
                    "reason": "store_write_error", "detail": "No space left on device",
                    "stores": {"events_bytes": 1000}, "durability": {"synced": false},
                    "drain": {"attempted": false}, "counters": {}}));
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
                        holes: 3,
                    }],
                };
            }),
            "browser_end_missing",
        ),
        (
            "events missing inside a stream",
            Box::new(|c| c.ends.reported[0] = stream(1, 100, 80, [0, 6, 0], 0)),
            "stream_records_missing",
        ),
        (
            "events missing at the end of a stream",
            Box::new(|c| c.ends.reported[0] = stream(1, 100, 50, [0, 6, 0], 0)),
            "stream_records_missing",
        ),
        (
            "events missing at the start of a stream",
            Box::new(|c| c.ends.reported[0] = stream(1, 100, 90, [0, 0, 0], 0)),
            "stream_records_missing",
        ),
        (
            "a drop count",
            Box::new(|c| c.ends.reported[0] = stream(1, 100, 91, [3, 6, 0], 0)),
            "queue_drops",
        ),
        (
            "drop markers alone",
            Box::new(|c| c.totals.queue_drops = 4),
            "queue_drops",
        ),
        (
            "a refused event",
            Box::new(|c| c.ends.reported[0] = stream(1, 100, 93, [0, 6, 1], 0)),
            "events_refused_at_admission",
        ),
        (
            "a stalled producer",
            Box::new(|c| c.ends.reported[0] = stream(1, 100, 94, [0, 6, 0], 4)),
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
            "the index is behind",
            Box::new(|c| c.index.caught_up = false),
            "index_behind",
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
        assert_eq!(verdict["verdict"], "incomplete", "{name}: {verdict:#}");
        assert!(has(&verdict, code), "{name} names {code}: {verdict:#}");
    }
}

#[test]
fn a_running_capture_is_never_complete_and_names_why() {
    for (connected, lock) in [(true, Some(false)), (false, Some(true))] {
        let mut case = Case::complete();
        case.connected = connected;
        case.files.broker_active = lock;
        let verdict = case.verdict();
        assert_eq!(verdict["verdict"], "incomplete");
        assert_eq!(verdict["capture"], "live");
        assert!(has(&verdict, "capture_running"));
    }
}

#[test]
fn a_session_with_no_streams_has_nothing_to_rest_a_claim_on() {
    let mut case = Case::complete();
    case.ends = Ends::default();
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete");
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
            holes: 12,
        }],
    };
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete");
    assert!(codes(&verdict, "loss").is_empty(), "{verdict:#}");
    assert_eq!(codes(&verdict, "unproven"), ["browser_end_missing"]);
    let cause = &verdict["causes"][0];
    assert_eq!(cause["streams"][0]["process_id"], 10);
    assert!(
        cause["message"]
            .as_str()
            .unwrap()
            .contains("did not report its final counts")
    );
    // A broker stopped while the browser was connected says why it has none.
    let mut stop = broker("stopped", true, "stop_signal");
    stop["browser_connected"] = json!(true);
    case.files.broker_stop = Record::Present(stop);
    let verdict = case.verdict();
    assert!(
        verdict["causes"][0]["message"]
            .as_str()
            .unwrap()
            .contains("still connected")
    );
}

#[test]
fn the_ledger_never_reports_a_negative_loss() {
    // A producer that over-counts its burned numbers leaves nothing missing.
    let mut case = Case::complete();
    case.ends.reported[0] = stream(1, 100, 94, [0, 60, 0], 0);
    assert_eq!(case.verdict()["verdict"], "complete");
    // An empty stream: last = first - 1.
    case.ends.reported[0] = stream(1, 0, 0, [0, 0, 0], 0);
    assert_eq!(case.verdict()["verdict"], "complete");
}

#[test]
fn a_session_with_no_receiver_is_not_faulted_for_it() {
    let mut case = Case::complete();
    case.files.receiver_stop = Record::Absent;
    case.files.configuration = Record::Present(json!({"artifact_receiver": false,
        "captures": {}}));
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
    let cleared = verdict["causes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cause| cause["code"] == "evidence_cleared")
        .unwrap();
    assert_eq!(cleared["count"], "2");
}

#[test]
fn the_digest_keeps_the_codes_that_decide_the_verdict() {
    let mut case = Case::complete();
    case.ends.reported[0] = stream(1, 100, 80, [0, 6, 0], 0);
    let digest = super::digest(&case.verdict());
    assert_eq!(digest["verdict"], "incomplete");
    assert_eq!(digest["losses"], json!(["stream_records_missing"]));
    assert_eq!(digest["read"], "get_session_completeness");
}
