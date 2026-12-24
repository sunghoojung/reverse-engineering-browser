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
    // One gap stands for however much one process held.
    for (reason, held) in [
        ("native_script_cookie_reads_unwritten", "reads"),
        ("native_vm_step_counts_unwritten", "steps"),
        ("native_gap_reasons_unwritten", "reasons"),
    ] {
        let meaning = gap_meaning(reason);
        assert!(
            meaning.contains(&format!("processes, not {held}")),
            "{reason}: {meaning}"
        );
    }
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

/// A record whose module or adapter the browser cannot settle is refused. One
/// whose parent is not known is stored, without the parent.
#[test]
fn a_link_that_failed_says_whether_the_record_is_kept() {
    for reason in [
        "native_wasm_dispatch_module_unbound",
        "native_wasm_indirect_module_unbound",
        "native_wasm_execution_module_unbound",
        "native_wasm_execution_module_unresolved",
        "native_guest_module_unbound",
        "native_guest_adapter_mismatch",
        "native_guest_module_mismatch",
    ] {
        let meaning = gap_meaning(reason);
        assert!(meaning.contains("not kept"), "{reason}: {meaning}");
        assert!(!meaning.contains("recorded"), "{reason}: {meaning}");
    }
    for reason in [
        "native_guest_parent_unresolved",
        "native_guest_host_parent_lost",
        "native_guest_host_parent_budget",
        "native_guest_host_parent_omitted",
    ] {
        let meaning = gap_meaning(reason);
        assert!(
            meaning.ends_with("recorded without that link."),
            "{reason}: {meaning}"
        );
    }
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
fn a_sample_policy_exclusion_is_a_note_apart_from_the_losses() {
    let summary = summary_of(
        &[
            ("vm", "native_wasm_dispatch_filtered"),
            ("vm", "native_wasm_dispatch_filtered"),
            ("vm", "native_wasm_dispatch_transport_unavailable"),
        ],
        &[],
    );
    let checks: Vec<_> = summary["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|check| check["category"] == "vm")
        .map(|check| {
            [
                &check["code"],
                &check["severity"],
                &check["reason"],
                &check["count"],
            ]
            .map(|value| value.as_str().unwrap())
        })
        .collect();
    assert_eq!(
        checks,
        [
            [
                "sample_policy_excluded",
                "info",
                "native_wasm_dispatch_filtered",
                "2"
            ],
            [
                "named_gap",
                "warning",
                "native_wasm_dispatch_transport_unavailable",
                "1"
            ],
        ]
    );
    let completeness = &summary["completeness"];
    assert_eq!(
        completeness["exclusions"],
        json!(["connections_not_recorded", "sample_policy_excluded"])
    );
    assert_eq!(completeness["losses"], json!(["named_gap"]));
}

#[test]
fn a_filled_window_says_how_many_executions_the_stream_left_out() {
    use crate::event_index::refused_executions::tests::record;
    let gaps = [
        ("vm", "native_wasm_dispatch_budget_incomplete"),
        ("vm", "native_wasm_indirect_site_budget_incomplete"),
        ("vm", "native_wasm_dispatch_transport_unavailable"),
    ];
    let summary = summary_of(
        &gaps,
        &[
            record(4, false, 1_000, 0),
            record(5, false, 1_000, 70),
            record(6, false, 2_000, 9),
        ],
    );
    let told = |reason: &str| {
        let checks = summary["checks"].as_array().unwrap();
        let check = checks.iter().find(|c| c["reason"] == reason).unwrap();
        (
            check["stream_executions_left_out"].as_str(),
            check["message"].as_str().unwrap(),
        )
    };
    let (count, message) = told("native_wasm_dispatch_budget_incomplete");
    assert_eq!(count, Some("80"));
    assert!(
        message.contains("br_table stream refused at least 80 executions in all"),
        "{message}"
    );
    // No record of this stream holds a number, and one counts records.
    let (count, message) = told("native_wasm_indirect_site_budget_incomplete");
    assert_eq!(count, None);
    assert!(
        message.ends_with("No record says how many executions that is."),
        "{message}"
    );
    let (count, message) = told("native_wasm_dispatch_transport_unavailable");
    assert_eq!(count, None);
    assert!(!message.contains("executions"), "{message}");
}

/// The summary of a live session whose store holds one gap of each reason, and
/// `more` events after them.
fn summary_of(gaps: &[(&str, &str)], more: &[Value]) -> Value {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let lines: String = gaps
        .iter()
        .zip(1..)
        .map(|((category, reason), sequence)| event(sequence, category, "gap", 0, reason))
        .chain(more.iter().cloned())
        .map(|event| format!("{event}\n"))
        .collect();
    std::fs::write(&store, lines).unwrap();
    let state = CaptureState {
        instance_id: "1:2",
        capture_mode: "live",
        broker_connected: true,
        capture_stopped: false,
        artifact_receiver_configured: false,
        artifact_receiver_connected: false,
    };
    summarize(&store, &artifacts, &state)
}

#[test]
fn unshared_service_worker_decisions_have_their_own_meaning() {
    let reason = "service_worker_page_decision_unshared";
    let summary = summary_of(&[("network", reason), ("network", reason)], &[]);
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
