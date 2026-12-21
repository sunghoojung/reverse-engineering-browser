//! What named gap reasons mean.
use super::*;

#[test]
fn filtered_wasm_gap_is_a_policy_exclusion() {
    let filtered = gap_meaning("native_wasm_dispatch_browser_filtered");
    assert!(filtered.contains("excluded"));
    assert!(!filtered.contains("sampling budget"));
    assert!(gap_meaning("native_wasm_dispatch_function_budget_incomplete").contains("budget"));
    // One worker's isolate can run out while the documents and the other
    // workers of its process go on.
    assert!(gap_meaning("native_js_dispatch_ids_exhausted").starts_with("One V8 isolate used"));
    let malformed = gap_meaning("native_wasm_dispatch_limit_or_invalid");
    assert!(malformed.contains("malformed"));
    assert!(!malformed.contains("sampling budget"));
    assert!(gap_meaning("native_guest_sample_limit").contains("budget"));
}

#[test]
fn scope_gaps_are_named_incompleteness_not_drops() {
    for reason in [
        "native_wasm_dispatch_worker_unsupported",
        "native_wasm_dispatch_worklet_unsupported",
        "native_wasm_indirect_jitless_unsupported",
        "native_wasm_dispatch_left_liftoff",
    ] {
        let meaning = gap_meaning(reason);
        assert!(meaning.contains("not sampled"), "{reason}: {meaning}");
        assert!(!meaning.contains("dropped"), "{reason}: {meaning}");
    }
    assert!(gap_meaning("native_wasm_dispatch_budget_incomplete").contains("budget"));
}

#[test]
fn module_backlog_gaps_name_the_artifact_credit() {
    for reason in [
        "native_wasm_dispatch_module_backlog",
        "native_wasm_indirect_module_backlog",
        "native_wasm_execution_module_backlog",
        "native_guest_module_backlog",
    ] {
        let meaning = gap_meaning(reason);
        assert!(meaning.contains("256 MiB"), "{reason}: {meaning}");
        // Not an exhausted credit: room for a smaller module may be left.
        assert!(meaning.contains("smaller module"), "{reason}: {meaning}");
        // A guest adapter counts configurations; each stream, windows.
        let unit = if reason.starts_with("native_guest_") {
            "guest adapter configurations, not records"
        } else {
            "sample windows, not records"
        };
        assert!(meaning.contains(unit), "{reason}: {meaning}");
    }
    // Evidence from builds that filled each refused record's own slot.
    let legacy = gap_meaning("native_wasm_module_backlog");
    assert!(legacy.contains("256 MiB") && legacy.contains("refused records"));
}

#[test]
fn unshared_service_worker_decisions_have_their_own_meaning() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let lines = [1, 2].map(|sequence| {
        event(
            sequence,
            "network",
            "gap",
            0,
            "service_worker_page_decision_unshared",
        )
        .to_string()
    });
    std::fs::write(&store, lines.join("\n") + "\n").unwrap();
    let state = CaptureState {
        instance_id: "1:2",
        store: &store,
        capture_mode: "live",
        broker_connected: true,
        capture_stopped: false,
        artifact_receiver_configured: false,
        artifact_receiver_connected: false,
    };
    let summary = summarize(&store, &artifacts, &state);
    let gap = summary["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["code"] == "named_gap")
        .unwrap();
    assert_eq!(gap["reason"], "service_worker_page_decision_unshared");
    assert_eq!(gap["count"], "2");
    let message = gap["message"].as_str().unwrap();
    assert!(
        message.contains("evicted") && !message.contains("refused or dropped"),
        "{message}"
    );
}
