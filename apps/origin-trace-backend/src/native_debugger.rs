//! Native debugger surface, docs/product/native-debugger-v1.md. Phase 1
//! threads, watch rules and observations are served here; every pausing field
//! belongs to the peer of protocol/native-debugger-pause-v1.md. A session
//! that did not turn on the experiment has no peer, so it reports
//! `unsupported` and every action is refused before anything is sent.

use std::path::Path;

use serde_json::{Value, json};

use crate::debugger_observation;
use crate::error::{Error, Result};
use crate::native_debugger_pause::NativeDebuggerPause;
use crate::validation;

pub const LEASE_LIMIT_MS: u64 = 60_000;

/// `console` is the Console listing; `watch` is the Console's `armed` and
/// `kept` rules, or None while a Console action holds the session. `query` selects which observation records are listed,
/// and `pausing` is what `NativeDebuggerPause::state` read, which owns every
/// pausing field.
pub fn state(
    store: &Path,
    indexes: &std::sync::Mutex<crate::event_index::Indexes>,
    console: &Value,
    watch: Option<Value>,
    query: &debugger_observation::Query,
    pausing: Value,
) -> Result<Value> {
    let recent = debugger_observation::recent(store, query)?;
    let threads = debugger_observation::threads(indexes)?;
    let frames: Vec<Value> = console["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|target| {
            json!({"target_id": target["id"], "label": target["label"],
                "origin": target["origin"], "frame": target["frame"],
                "out_of_process": target.get("out_of_process").cloned().unwrap_or(json!(false))})
        })
        .collect();
    // `state` is the Console's own arm; `kept` is the scope the browser arms
    // later documents with, which outlives that arm's document.
    let watch = match watch {
        None => json!({"state": "busy", "armed": null, "kept": null}),
        Some(watch) => json!({
            "state": if !watch["armed"].is_null() {
                "armed"
            } else if watch["unknown"] == true {
                "unknown"
            } else {
                "none"
            },
            "armed": watch["armed"],
            "kept": watch["kept"],
        }),
    };
    let mut value = json!({
        "contract_version": 1,
        "experiment_flag": "--reb-native-debugger",
        "policy": "approved",
        "detectable": true,
        "lease_limit_ms": LEASE_LIMIT_MS,
        "threads": {
            // `busy`: the browser did not list its documents again, so these
            // are the ones it listed last.
            "console": if console["busy"] == true {
                "busy"
            } else {
                console["binding_state"].as_str().or(console["state"].as_str()).unwrap_or("idle")
            },
            "frames": frames,
            "workers": threads.workers,
            "observed": threads.observed,
            "coverage": threads.coverage,
        },
        "watch": watch,
        "observations": recent.records,
        "observations_malformed": recent.malformed,
        "observations_query": recent.query,
        "observation_budget_gaps": threads.budget_gaps,
        "time_origins": threads.time_origins,
    });
    // The peer owns every pausing field, so an unreadable peer cannot leave a
    // stale document, breakpoint or lease behind in this view.
    let Value::Object(pausing) = pausing else {
        unreachable!("the pausing half is always an object");
    };
    for (key, field) in pausing {
        value[key] = field;
    }
    validation::schema("NativeDebuggerState", &value, 500)?;
    Ok(value)
}

pub fn action(value: &Value, pause: &NativeDebuggerPause) -> Result<Value> {
    if value["action"] == "set_breakpoint"
        && value.get("script_id").is_some() == value.get("url").is_some()
    {
        return Err(Error::bad(
            "A breakpoint names its script by script_id or url, one of them. Nothing was sent.",
        ));
    }
    validation::schema("NativeDebuggerAction", value, 400)?;
    pause.action(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threads_list_a_frame_and_worker_behind_more_than_a_scan_budget() {
        let store = tempfile::tempdir().unwrap();
        let path = store.path().join("events.jsonl");
        let record = |kind: &str, category: &str, sequence: u64, frame: &str, payload: &[u8]| {
            json!({"protocol_version":3,"category":category,"type":kind,"session_id":"1",
                "sequence_number":sequence.to_string(),"monotonic_time_ns":(1000 + sequence).to_string(),"navigation_id":"0",
                "frame_id":frame,"artifact_id":"0","request_id":"0","parent_event_id":"0","process_id":2,
                "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),
                "loader_kind":18})
        };
        let mut thrown = vec![1, 0, 128, 0, 2, 8];
        thrown.resize(80, 0);
        thrown.push(1);
        thrown.resize(128, 0);
        let mut text = format!(
            "{}\n{}\n",
            record("exception_observation", "runtime", 1, "5", &thrown),
            record("request_initiated", "network", 2, "88", &[])
        );
        let mut sequence = 2;
        while text.len() as u64 <= crate::event_query::SCAN_BYTES + (1 << 20) {
            sequence += 1;
            let mut filler = record("api_call", "wasm", sequence, "6", &[]);
            filler["pad"] = json!("x".repeat(3000));
            text.push_str(&format!("{filler}\n"));
        }
        std::fs::write(&path, text).unwrap();
        let indexes = std::sync::Mutex::new(crate::event_index::Indexes::new(
            &path,
            &store.path().join("origin-trace.jsonl"),
            &store.path().join("request-signals.jsonl"),
        ));
        indexes
            .lock()
            .unwrap()
            .catch_up(std::time::Instant::now() + std::time::Duration::from_secs(120))
            .unwrap();
        let every = debugger_observation::Query::default();
        let pause = NativeDebuggerPause::new(None);
        let current = state(&path, &indexes, &json!({}), None, &every, pause.state()).unwrap();
        let threads = &current["threads"];
        assert_eq!(threads["coverage"]["scope"], "store", "{threads}");
        assert_eq!(threads["observed"][0]["frame_id"], "5", "{threads}");
        assert_eq!(threads["observed"][0]["last_sequence"], "1");
        assert_eq!(
            threads["observed"][0]["kinds"],
            json!({"exception_observation": 1}),
            "a frame counts its records per kind"
        );
        assert_eq!(
            current["time_origins"],
            json!([{"session_id": "1", "monotonic_time_ns": "1001"}]),
            "the observed session's first record time"
        );
        assert_eq!(threads["workers"][0]["kind"], "shared_worker");
        assert_eq!(threads["workers"][0]["context_id"], "88");
    }

    #[test]
    fn state_is_unsupported_and_actions_send_nothing() {
        let store = tempfile::tempdir().unwrap();
        let path = store.path().join("events.jsonl");
        let line = |kind: &str, category: &str, sequence: u64, frame: &str, payload: &[u8]| {
            json!({"protocol_version":3,"category":category,"type":kind,"session_id":"1",
                "sequence_number":sequence.to_string(),"monotonic_time_ns":"1","navigation_id":"0",
                "frame_id":frame,"artifact_id":"0","request_id":"0","parent_event_id":"0","process_id":2,
                "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),
                "loader_kind":17})
            .to_string()
        };
        let mut thrown = vec![1, 0, 128, 0, 2, 8];
        thrown.resize(80, 0);
        thrown.push(1);
        thrown.resize(128, 0);
        let mut refused = thrown.clone();
        refused[80] = 9;
        let mut timer = thrown.clone();
        timer[80..84].copy_from_slice(&[1, 1, 0, 0]);
        let lines = [
            line("request_initiated", "network", 1, "77", &[]),
            line("exception_observation", "runtime", 2, "9", &thrown),
            line("exception_observation", "runtime", 3, "9", &refused),
            line("request_initiated", "network", 4, "77", &[]),
            line("timer_observation", "runtime", 5, "10", &timer),
            line("gap", "runtime", 6, "10", b"debugger_observation_budget"),
            line(
                "gap",
                "vm",
                7,
                "10",
                b"native_wasm_dispatch_budget_incomplete",
            ),
        ];
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        let console = json!({"state":"ready","binding_state":"connected","targets":[
            {"id":"22","label":"top #22","origin":"https://a.test","frame":"top","main_frame":true},
            {"id":"23","label":"frame #23","origin":"https://b.test","frame":"child","out_of_process":true}]});
        let every = debugger_observation::Query::default();
        let pause = NativeDebuggerPause::new(None);
        let indexes = std::sync::Mutex::new(crate::event_index::Indexes::new(
            &path,
            &store.path().join("origin-trace.jsonl"),
            &store.path().join("request-signals.jsonl"),
        ));
        // A read folds the index for at most 100 ms; a loaded test run must
        // not leave the listing partial.
        indexes
            .lock()
            .unwrap()
            .catch_up(std::time::Instant::now() + std::time::Duration::from_secs(120))
            .unwrap();
        let current = state(
            &path,
            &indexes,
            &console,
            Some(Value::Null),
            &every,
            pause.state(),
        )
        .unwrap();
        assert_eq!(current["threads"]["coverage"]["scope"], "store");
        assert_eq!(current["availability"], "unsupported");
        assert_eq!(current["lease"], Value::Null);
        assert_eq!(current["threads"]["frames"][1]["out_of_process"], true);
        assert_eq!(current["watch"]["state"], "none");
        assert_eq!(current["observations"][0]["detail"]["phase"], "scheduled");
        assert_eq!(current["observations"][1]["detail"]["kind"], "uncaught");
        assert_eq!(current["observations"].as_array().unwrap().len(), 2);
        assert_eq!(current["observations_malformed"], 1);
        assert_eq!(current["observations_query"]["scope"], "store");
        assert_eq!(current["observations_query"]["next_before"], Value::Null);
        assert_eq!(current["threads"]["workers"][0]["kind"], "dedicated_worker");
        assert_eq!(current["threads"]["workers"][0]["requests"], 2);
        // Native frames newest first, counted from decodable records only.
        let observed = &current["threads"]["observed"];
        assert_eq!(observed[0]["frame_id"], "10");
        assert_eq!(observed[1]["frame_id"], "9");
        assert_eq!(observed[1]["records"], 1);
        assert_eq!(observed[1]["last_sequence"], "2");
        // Only the debugger's own budget gap, not another category's.
        let gaps = current["observation_budget_gaps"].as_array().unwrap();
        assert_eq!(gaps.len(), 1);
        assert_eq!(gaps[0]["sequence_number"], "6");

        // One type, one exact frame, and a cursor that pages older records.
        let query = |kind, frame: Option<u64>, before, limit| debugger_observation::Query {
            kind,
            thread: frame.map(|frame| debugger_observation::Thread {
                session: 1,
                process: 2,
                frame,
            }),
            before,
            limit,
        };
        let read = |query| {
            state(
                &path,
                &indexes,
                &console,
                Some(Value::Null),
                &query,
                pause.state(),
            )
            .unwrap()
        };
        let exceptions = read(query(Some("exception_observation"), None, None, 32));
        assert_eq!(exceptions["observations"].as_array().unwrap().len(), 1);
        assert_eq!(
            exceptions["observations_query"]["type"],
            "exception_observation"
        );
        let framed = read(query(None, Some(10), None, 32));
        assert_eq!(framed["observations"].as_array().unwrap().len(), 1);
        assert_eq!(framed["observations_query"]["thread"]["frame_id"], "10");
        assert_eq!(
            read(query(None, Some(11), None, 32))["observations"],
            json!([])
        );
        let newest = read(query(None, None, None, 1));
        assert_eq!(newest["observations"][0]["sequence_number"], "5");
        let older = newest["observations_query"]["next_before"]
            .as_str()
            .unwrap();
        let page = read(query(None, None, Some(older.parse().unwrap()), 1));
        assert_eq!(
            page["observations"],
            json!([]),
            "the next older record is refused"
        );
        assert_eq!(page["observations_malformed"], 1);
        // A kept scope outlives the document it was armed from.
        let kept = json!({"session_id":"4","target_id":"22","origin":"https://a.test",
            "frame":"top","rules":{"events":["click"]}});
        let keeping = state(
            &path,
            &indexes,
            &console,
            Some(json!({"armed":null,"kept":kept,"unknown":false})),
            &every,
            pause.state(),
        )
        .unwrap();
        assert_eq!(keeping["watch"]["state"], "none");
        assert_eq!(keeping["watch"]["kept"], kept);
        // Rules that may be armed are not said to be off.
        let unknown = Some(json!({"armed":null,"kept":null,"unknown":true}));
        let unsure = state(&path, &indexes, &console, unknown, &every, pause.state()).unwrap();
        assert_eq!(
            unsure["watch"],
            json!({"state":"unknown","armed":null,"kept":null})
        );
        let busy = state(&path, &indexes, &json!({}), None, &every, pause.state()).unwrap();
        assert_eq!(busy["watch"]["state"], "busy");
        let held = json!({"busy":true,"binding_state":"connected","targets":[
            {"id":"22","label":"top #22","origin":"https://a.test","frame":"top"}]});
        let held = state(&path, &indexes, &held, None, &every, pause.state()).unwrap();
        assert_eq!(held["threads"]["console"], "busy", "the last list");
        assert_eq!(held["threads"]["frames"][0]["target_id"], "22");
        assert_eq!(busy["watch"]["kept"], Value::Null);
        assert_eq!(busy["threads"]["console"], "idle");
        let error = action(
            &json!({"action":"resume","target_id":"22","lease_id":"1"}),
            &pause,
        )
        .unwrap_err();
        assert_eq!(error.status, 503, "no peer is configured");
        assert!(
            action(&json!({"action":"resume"}), &pause)
                .unwrap_err()
                .status
                == 400
        );
        assert!(
            action(
                &json!({"action":"set_breakpoint","target_id":"22",
                "script_id":7,"line":1,"column":0}),
                &pause
            )
            .unwrap_err()
            .status
                == 400,
            "a breakpoint needs confirm_pause"
        );
    }
}
