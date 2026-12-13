//! Worker containment, allocation refusal and stack-estimate tests for the
//! JavaScript classifier.
use super::worker::{WORKER_FAILED, WORKER_FAULT, classify, classify_with_heap, test_harness};
use super::*;

#[test]
fn test_harnesses_are_known_by_name_in_either_cargo_layout() {
    use std::path::Path;
    for harness in [
        "target/debug/deps/origin_trace_backend-109da3ca5bd348d7",
        "target/debug/build/origin-trace-backend/b3094a8f315928ed/out/origin_trace_backend-b3094a8f315928ed",
        "target/debug/deps/mcp_stdio-0123456789abcdef.exe",
    ] {
        assert!(test_harness(Path::new(harness)), "{harness}");
    }
    for program in [
        "target/debug/origin-trace-backend",
        "target/release/reb-api",
        "target/debug/origin-trace-vm",
        "build/Origin Trace.app/Contents/MacOS/OriginTraceBackend",
        "target/debug/deps/origin_trace_backend-109da3ca5bd348",
        "target/debug/deps/origin_trace_backend-109da3ca5bd348zz",
    ] {
        assert!(!test_harness(Path::new(program)), "{program}");
    }
    assert!(test_harness(&std::env::current_exe().unwrap()));
}

#[test]
fn allocation_refusal_is_counted_and_does_not_poison_the_next_artifact() {
    let source = "{}".repeat(50_000);
    let meter = Meter::new();
    let result = classify_with_heap(&source, &meter, 2 << 20);
    assert_eq!(result.omissions[0]["reason"], "classification-work-limit");
    assert!(
        result.omissions[0]["detail"]
            .as_str()
            .unwrap()
            .contains("allocation ceiling")
    );
    assert_eq!(result.omissions[0]["omitted_records"], 1);
    assert!(meter.parser_peak() <= 2 << 20);
    assert!(meter.parser_peak() > 0);
    let source = crate::vm::review_inputs::CONTROL_VM;
    let result = classify(source, &Meter::new());
    assert!(
        result
            .sites
            .iter()
            .any(|site| site.role() == Role::InterpreterCandidate)
    );
}

#[test]
fn a_source_past_the_former_8_mib_ceiling_is_classified_whole() {
    // The interpreter sits after 9 MiB, where the classifier used to refuse.
    let padding = 9 << 20;
    let source = format!(
        "{}{}",
        " ".repeat(padding),
        crate::vm::review_inputs::CONTROL_VM
    );
    let meter = Meter::new();
    let result = classify(&source, &meter);
    assert!(result.omissions.is_empty(), "{:?}", result.omissions);
    assert!(meter.parser_peak() > 0);
    assert!(
        result.sites.iter().any(|site| {
            site.role() == Role::InterpreterCandidate && site.byte_offset >= padding
        })
    );
}

#[test]
fn worker_failures_are_counted_not_saved_and_retry_without_input_changes() {
    use std::fs;
    let root = tempfile::tempdir().unwrap();
    let source = crate::vm::review_inputs::CONTROL_VM.as_bytes();
    let hash = {
        use sha2::{Digest, Sha256};
        hex::encode(Sha256::digest(source))
    };
    fs::create_dir(root.path().join("blobs")).unwrap();
    fs::write(root.path().join(format!("blobs/{hash}.bin")), source).unwrap();
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","execution_context_id":"1","capture_origin":"dynamic_javascript","kind":"javascript","url":"fixture://worker-control.js","mime_type":"text/javascript","byte_size":source.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    fs::write(root.path().join("manifest.jsonl"), format!("{artifact}\n")).unwrap();
    let events = root.path().join("events.jsonl");
    fs::write(&events, "").unwrap();
    for fault in ["timeout", "crash", "spawn", "protocol"] {
        WORKER_FAULT.set(Some(fault));
        let classified = classify(std::str::from_utf8(source).unwrap(), &Meter::new());
        assert_eq!(
            classified.omissions[0],
            json!({"reason":"analysis-worker-failed","omitted_records":1,"detail":fault})
        );
        let error = crate::vm::store(root.path(), &events).unwrap_err();
        assert_eq!(error.status, 503);
        assert!(error.message.contains(fault), "{error:?}");
        assert!(
            !root.path().join("analysis").exists(),
            "failed worker persisted evidence"
        );
        WORKER_FAULT.set(None);
        crate::vm::store(root.path(), &events).unwrap();
        let workspace: serde_json::Value = serde_json::from_slice(
            &fs::read(root.path().join("analysis/vm-opcode-workspace-v2.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            workspace["workspaces"][0]["handlers"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        fs::remove_dir_all(root.path().join("analysis")).unwrap();
    }
}

#[test]
fn worker_drops_inherited_environment_descriptors_and_network() {
    WORKER_FAULT.set(Some("capabilities"));
    let result = classify(crate::vm::review_inputs::CONTROL_VM, &Meter::new());
    WORKER_FAULT.set(None);
    assert!(result.omissions.is_empty(), "{:?}", result.omissions);
    assert!(
        result
            .sites
            .iter()
            .any(|site| site.role() == Role::InterpreterCandidate)
    );
}

/// A divisor's nesting stays in the stack estimate. Debug Oxc needs about
/// 3.3 KB of stack per parenthesis level, so 20,000 levels the estimate did
/// not see once overflowed a fixed 32 MiB parser stack and crashed the worker.
/// Deep input now reserves its stack and is parsed instead of refused.
#[test]
fn nesting_after_a_division_or_an_uncertain_literal_is_parsed() {
    let levels = 20_000;
    for prefix in [
        "a++",
        "a--",
        "a[0]",
        "f(a)",
        "a = {}",
        "f = function(){}",
        "await",
    ] {
        let source = format!(
            "var a=0,f;{prefix} / {}1{} / 2;",
            "(".repeat(levels),
            ")".repeat(levels)
        );
        assert!(syntax_stack(&source) >= PARSER_STACK + levels * STACK_PER_LEVEL);
        let result = classify(&source, &Meter::new());
        assert!(
            result
                .omissions
                .iter()
                .all(|omission| omission["detail"] != WORKER_FAILED),
            "{prefix}: {:?}",
            result.omissions
        );
    }
    for source in ["a++ / 2 / 3;", "function f(){}\n/[(]/.test(s);"] {
        assert!(
            syntax_stack(source) < PARSER_STACK + 8 * STACK_PER_LEVEL,
            "{source}"
        );
    }
}
