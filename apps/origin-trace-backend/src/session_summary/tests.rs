//! Summaries of small stores written here. Each child module holds the
//! tests of one topic.
use super::*;

mod data_urls;
mod dispatch_sites;
mod exclusions;
mod gaps;
mod requests;
mod scripts;

/// No capture and no receiver: a stored session, opened.
const IDLE: CaptureState<'static> = CaptureState {
    instance_id: "1:2",
    capture_mode: "idle",
    broker_connected: false,
    capture_stopped: false,
    artifact_receiver_configured: false,
    artifact_receiver_connected: false,
};

/// The summary of a store, from its event index on disk beside it.
fn summarize(store: &Path, artifacts: &Path, state: &CaptureState<'_>) -> Value {
    let mut indexes = Indexes::new(
        store,
        &store.with_file_name("origin-trace.jsonl"),
        &store.with_file_name("request-signals.jsonl"),
    );
    build(
        &mut indexes,
        artifacts,
        state,
        Instant::now() + Duration::from_secs(60),
    )
    .unwrap()
}

#[test]
fn content_that_was_not_retained_is_named_for_one_and_for_many() {
    for (category, reason, one, many) in [
        (
            "response_body",
            "captured_truncated",
            "1 response body was longer than 16 MiB, so only its first",
            "2 response bodies were longer than 16 MiB, so only their first",
        ),
        (
            "request_body",
            "not_captured_disk_reserve",
            "1 request body was refused because storing it would",
            "2 request bodies were refused because storing them would",
        ),
        (
            "request_body",
            "not_captured_body_kind",
            "1 request body had a part the browser does not read, so it is described",
            "2 request bodies had a part the browser does not read, so they are described",
        ),
        (
            "cookie_list",
            "not_captured_block_limit",
            "1 cookie list was longer than",
            "2 cookie lists were longer than",
        ),
        (
            "request_target",
            "not_retained_transfer_refused",
            "1 full request target was refused",
            "2 full request targets were refused",
        ),
    ] {
        for (count, text) in [(1, one), (2, many)] {
            let message = content_meaning(category, reason, count);
            assert!(message.starts_with(text), "{message}");
        }
    }
}

#[test]
fn response_body_cases_are_counted_with_their_meaning() {
    let mut summary = json!({"checks": []});
    add_response_bodies(
        &mut summary,
        Ok(
            json!({"complete": true, "requests": "8", "snapshots_withheld": "3",
            "cases": {"captured": "2", "memory_cache": "1", "service_worker": "2", "renderer_answered": "1",
                "not_captured_session_budget": "2"},
            "earlier_snapshots": {"not_captured_session_budget": "1"}}),
        ),
    );
    assert_eq!(summary["response_bodies"]["available"], true);
    assert_eq!(summary["response_bodies"]["snapshots_withheld"], "3");
    let withheld = summary["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["code"] == "response_snapshots_withheld")
        .unwrap();
    assert_eq!(withheld["count"], "3");
    // Nothing names a control that no longer exists, or an environment
    // variable a person using the packaged app cannot set.
    let remedy = withheld["message"].as_str().unwrap();
    assert!(remedy.contains("retained whole when it ends"), "{remedy}");
    let media = body_case_meaning("not_captured_type");
    assert!(media.contains("the browser that recorded"), "{media}");
    for text in [
        remedy,
        media,
        body_case_meaning("not_captured_session_budget"),
    ] {
        assert!(!text.contains("REB_") && !text.contains("Raise"), "{text}");
    }
    let cases = summary["response_bodies"]["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 5);
    // A refused body that keeps an earlier snapshot is counted as such.
    assert_eq!(summary["response_bodies"]["earlier_snapshots"], "1");
    let refused = cases
        .iter()
        .find(|case| case["case"] == "not_captured_session_budget")
        .unwrap();
    assert_eq!(refused["earlier_snapshots"], "1");
    assert_eq!(cases[0]["earlier_snapshots"], "0");
    let worker = cases
        .iter()
        .find(|case| case["case"] == "service_worker")
        .unwrap();
    assert_eq!(worker["count"], "2");
    let meaning = worker["meaning"].as_str().unwrap();
    assert!(meaning.contains("was not recorded"), "{meaning}");
    let check = summary["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["code"] == "response_bodies_not_observed")
        .unwrap();
    assert_eq!(check["count"], "4");
    assert!(
        check["message"]
            .as_str()
            .unwrap()
            .contains("2 served by a service worker whose answer has no record, 1 reused")
    );
    assert!(
        check["message"]
            .as_str()
            .unwrap()
            .starts_with("4 responses never reached")
    );
    let mut quiet = json!({"checks": []});
    add_response_bodies(
        &mut quiet,
        Ok(json!({"complete": true, "requests": "2", "cases": {"captured": "2"}})),
    );
    assert!(quiet["checks"].as_array().unwrap().is_empty());
    // An index that cannot answer leaves the counts unavailable, never the summary.
    let mut failed = json!({"checks": []});
    add_response_bodies(&mut failed, Err("The request index is unreadable".into()));
    assert_eq!(failed["response_bodies"]["available"], false);
    assert_eq!(
        failed["response_bodies"]["reason"],
        "The request index is unreadable"
    );
    assert_eq!(failed["response_bodies"]["cases"], json!([]));
}

fn event(sequence: u64, category: &str, kind: &str, frame: u64, payload: &str) -> Value {
    json!({"protocol_version":3,"session_id":"9","sequence_number":sequence.to_string(),
        "monotonic_time_ns":(sequence * 10).to_string(),"navigation_id":"2",
        "frame_id":frame.to_string(),"artifact_id":"0","request_id":"0","process_id":7,
        "tab_id":4,"category":category,"type":kind,"payload_encoding":"hex",
        "payload":hex::encode(payload),"payload_size":payload.len()})
}

#[test]
fn summary_counts_frames_gaps_and_names_what_went_wrong() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let mut lines = Vec::new();
    for (sequence, category, kind, frame, payload) in [
        (1, "wasm", "module_compiled", 5, ""),
        (2, "vm", "wasm_dispatch_observation", 5, ""),
        (3, "vm", "wasm_dispatch_observation", 5, ""),
        (5, "vm", "gap", 5, "native_wasm_dispatch_budget_incomplete"),
        (6, "canvas", "api_call", 6, ""),
    ] {
        lines.push(event(sequence, category, kind, frame, payload).to_string());
    }
    std::fs::write(&store, lines.join("\n") + "\n").unwrap();
    let state = CaptureState {
        instance_id: "1:2",
        capture_mode: "live",
        broker_connected: true,
        capture_stopped: false,
        artifact_receiver_configured: true,
        artifact_receiver_connected: true,
    };
    let summary = summarize(&store, &artifacts, &state);
    let events = &summary["events"];
    assert_eq!(events["total"], "5");
    assert_eq!(events["by_type"][0]["type"], "wasm_dispatch_observation");
    assert_eq!(events["by_type"][0]["count"], "2");
    assert_eq!(events["frames"][0]["frame_id"], "5");
    assert_eq!(events["frames"][0]["count"], "4");
    assert_eq!(events["frames"][0]["tab_id"], 4);
    assert_eq!(events["sequence_gaps"], "1");
    assert_eq!(summary["live_admission"], "ready");
    let codes = summary["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|check| check["code"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        codes,
        vec![
            "wasm_without_artifacts",
            "sequence_gaps",
            "named_gap",
            "connections_not_recorded"
        ]
    );
    let gap = &summary["checks"][2];
    assert_eq!(gap["reason"], "native_wasm_dispatch_budget_incomplete");
    assert!(gap["message"].as_str().unwrap().contains("budget"));
    assert_eq!(summary["artifacts"]["total"], "0");
    let text = summary.to_string();
    assert!(!text.contains(&hex::encode("native_wasm")));
}

#[test]
fn sites_left_out_for_an_older_browser_are_reported() {
    let mut summary = json!({"checks": [{"code": "no_events"}]});
    add_js_dispatch_left_out(&mut summary, None);
    assert_eq!(summary["checks"].as_array().unwrap().len(), 1);
    add_js_dispatch_left_out(&mut summary, Some(2));
    let check = &summary["checks"][1];
    assert_eq!(check["code"], "js_dispatch_sites_left_out");
    assert_eq!(check["severity"], "warning");
    assert_eq!(check["count"], "2");
    assert!(check["message"].as_str().unwrap().contains("compare-chain"));
    // The published contract lists the code, so a strict client accepts it.
    let contract: Value =
        serde_json::from_str(include_str!("../../../../protocol/openapi.json")).unwrap();
    assert!(
        contract
            .to_string()
            .contains("\"js_dispatch_sites_left_out\"")
    );
}

#[test]
fn a_browser_that_cannot_record_workers_is_reported() {
    let contract = include_str!("../../../../protocol/openapi.json");
    for (workers, code) in [
        (
            JsDispatchWorkers::BrowserUnsupported,
            "js_dispatch_workers_unsupported",
        ),
        (JsDispatchWorkers::Unknown, "js_dispatch_workers_unknown"),
    ] {
        let mut summary = json!({"checks": []});
        add_js_dispatch_workers(&mut summary, None);
        assert_eq!(summary["checks"], json!([]));
        add_js_dispatch_workers(&mut summary, Some(workers));
        let check = &summary["checks"][0];
        assert_eq!(
            (&check["code"], &check["severity"]),
            (&json!(code), &json!("warning"))
        );
        assert!(contract.contains(&format!("\"{code}\"")));
    }
}

/// A store none of whose events are counted yet is not an empty one.
#[test]
fn a_store_not_indexed_yet_is_not_called_empty() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let line = event(1, "network", "request_started", 1, "{}").to_string() + "\n";
    std::fs::write(&store, line.repeat(3)).unwrap();
    let side = |name| store.with_file_name(name);
    let mut indexes = Indexes::new(&store, &side("trace.jsonl"), &side("signals.jsonl"));
    let summary = build(&mut indexes, root.path(), &IDLE, Instant::now()).unwrap();
    assert_eq!(summary["events"]["total"], "0");
    assert_eq!(summary["events"]["scope"], "indexing");
    let checks = summary["checks"].as_array().unwrap();
    assert!(
        checks.iter().all(|check| check["code"] != "no_events"),
        "{checks:?}"
    );
}

#[test]
fn an_empty_idle_store_explains_itself() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let summary = summarize(&store, &root.path().join("artifacts"), &IDLE);
    assert_eq!(summary["events"]["total"], "0");
    assert_eq!(summary["events"]["scope"], "store");
    assert_eq!(summary["checks"][0]["code"], "capture_not_live");
    assert_eq!(summary["checks"][1]["code"], "no_events");
}
