//! VM analysis: malformed input, per-artifact results, runtime identity and
//! frame context, and the exact request projection.
use crate::support::vm::{assert_vm_document, vm_artifact, vm_event};
use crate::support::{Server, assert_contract_response, jsonl};
use serde_json::{Value, json};
use std::path::Path;

#[test]
fn vm_reports_malformed_input_and_preserves_valid_evidence() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("manifest.jsonl"), b"not-json\n{}\n").unwrap();
    let events = root.path().join("events.jsonl");
    std::fs::write(&events, b"not-json\n{}\n").unwrap();
    let document = origin_trace_backend::vm::store(root.path(), &events).unwrap();
    assert_eq!(document["input_coverage"]["complete"], false);
    assert_eq!(document["summary"]["failed_count"], 1);
    assert_eq!(
        document["input_coverage"]["omissions"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert!(Path::new(&root.path().join("analysis/vm-analysis-v1.json")).is_file());
}

fn analyze_vm(root: &Path, events: &[Value]) -> Value {
    let path = root.join("events.jsonl");
    std::fs::write(&path, jsonl(events)).unwrap();
    let document = origin_trace_backend::vm::store(root, &path).unwrap();
    assert_vm_document(&document);
    document
}

#[test]
fn vm_identical_bytes_give_each_artifact_its_own_result() {
    // The pass analyzes a content once; each artifact must still read as if
    // it were analyzed alone, under its own ID, URL, frame and signals.
    for source in [
        "function run(code) { let pc=0, stack=[]; while (pc<code.length) { switch(code[pc++]) { case 1: stack.push(1); break; default: return; } } }",
        "const answer = 42; navigator.userAgent;",
        "not javascript {",
    ] {
        let root = tempfile::tempdir().unwrap();
        let first = vm_artifact(root.path(), source.as_bytes(), "3");
        let mut second = first.clone();
        second["artifact_id"] = json!("2");
        second["frame_id"] = json!("4");
        second["url"] = json!("https://synthetic.test/reloaded.js");
        let events = [
            vm_event("web_audio", 1, 10, "2"),
            vm_event("canvas", 2, 10, "0"),
        ];
        let alone = |artifact: &Value| {
            std::fs::write(
                root.path().join("manifest.jsonl"),
                jsonl(std::slice::from_ref(artifact)),
            )
            .unwrap();
            analyze_vm(root.path(), &events)["results"][0].clone()
        };
        let expected = [alone(&first), alone(&second)];
        std::fs::write(
            root.path().join("manifest.jsonl"),
            jsonl(&[first.clone(), second.clone()]),
        )
        .unwrap();
        let document = analyze_vm(root.path(), &events);
        assert_eq!(document["results"], json!(expected), "{source}");
        assert_ne!(expected[0], expected[1]);
    }
}

#[test]
fn vm_runtime_audio_is_bounded_relevance_not_vm_structure_or_value_capture() {
    for source in [
        "function run(code) { let pc=0, stack=[]; while (pc<code.length) { switch(code[pc++]) { case 1: stack.push(1); break; default: return; } } }",
        "const answer = 42;",
    ] {
        let root = tempfile::tempdir().unwrap();
        let artifact = vm_artifact(root.path(), source.as_bytes(), "3");
        let manifest = std::fs::read(root.path().join("manifest.jsonl")).unwrap();
        let baseline = analyze_vm(root.path(), &[]);
        let mut events = vec![
            vm_event("web_audio", 1, 10, "0"),
            vm_event("web_audio", 2, 10, "1"),
            vm_event("web_audio", 3, 10, "1"),
        ];
        // Unused captured fields must not become analysis content.
        events[1]["private_sample"] = json!("must-not-copy-audio-samples-or-parameters");
        for (sequence, key, value) in [
            (4, "type", "request_started"),
            (5, "frame_id", "9"),
            (6, "session_id", "9"),
            (7, "navigation_id", "9"),
            (8, "category", "unknown"),
        ] {
            let mut event = vm_event("web_audio", sequence, 10, "1");
            event[key] = json!(value);
            events.push(event);
        }
        let document = analyze_vm(root.path(), &events);
        let result = &document["results"][0];
        for key in [
            "vm_score",
            "tier",
            "evidence_families",
            "observations",
            "finding_id",
        ] {
            assert_eq!(result[key], baseline["results"][0][key], "{key}");
        }
        assert_eq!(result["anti_bot_score"], 25);
        let observations = result["anti_bot_observations"].as_array().unwrap();
        assert_eq!(observations.len(), 1);
        assert_eq!(observations[0]["rule_id"], "antibot.runtime-web-audio");
        assert_eq!(observations[0]["state"], "observed");
        assert_eq!(
            observations[0]["event"],
            json!({"session_id":"1","process_id":10,"sequence_number":"2"})
        );
        assert!(observations[0].get("coordinate").is_none());
        // The rule's representative is a graph node; the rest of the frame
        // is counted, with the get_events filter that lists it.
        let nodes = result["graph"]["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 3);
        assert!(
            result["graph"]["edges"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["from"] == "event:1:10:2" && e["state"] == "observed")
        );
        assert_eq!(
            result["runtime_context"],
            json!({"session_id":"1","navigation_id":"2","frame_id":"3","frame_attribution":"available",
                "request_records":0,
                "signal_records":[{"rule_id":"antibot.runtime-web-audio","observed":2,"correlated":1}],
                "events_filter":{"session_id":"1","navigation_id":"2","frame_id":"3"}})
        );
        assert!(!document.to_string().contains("must-not-copy"));
        assert_eq!(document["producer"]["version"], "1.18.0");
        assert_eq!(
            document["profile"]["runtime_rule_weights"]["antibot.runtime-web-audio"],
            25
        );
        assert_eq!(analyze_vm(root.path(), &events), document);
        assert_eq!(
            std::fs::read(root.path().join("manifest.jsonl")).unwrap(),
            manifest
        );
        assert_eq!(
            std::fs::read(root.path().join(artifact["content_path"].as_str().unwrap())).unwrap(),
            source.as_bytes()
        );
        assert_eq!(
            std::fs::read(root.path().join("events.jsonl")).unwrap(),
            jsonl(&events)
        );
    }
}

#[test]
fn vm_runtime_identity_disambiguates_processes_and_rejects_conflicts() {
    let root = tempfile::tempdir().unwrap();
    vm_artifact(root.path(), b"const answer=42;", "3");
    let canvas = vm_event("canvas", 1, 10, "1");
    let mut events = vec![canvas.clone(), vm_event("navigator", 1, 11, "1"), canvas];
    for process in [10, 11] {
        let mut event = vm_event("network", 2, process, "0");
        event["request_id"] = json!("55");
        events.push(event);
    }
    let audio = vm_event("web_audio", 3, 10, "1");
    let mut conflict = audio.clone();
    conflict["category"] = json!("canvas");
    events.extend([audio.clone(), conflict, audio]);
    for (key, value) in [
        ("process_id", json!(0)),
        ("process_id", json!(4294967296u64)),
        ("process_id", Value::Null),
        ("sequence_number", json!("0")),
        ("session_id", json!("0")),
        ("protocol_version", json!(99)),
        ("protocol_version", Value::Null),
    ] {
        let mut event = vm_event("web_audio", 4, 10, "1");
        event[key] = value;
        events.push(event);
    }
    let document = analyze_vm(root.path(), &events);
    assert_eq!(document["input_coverage"]["complete"], false);
    // Omissions are counted per reason, with the line each was first seen on.
    let omissions = document["input_coverage"]["omissions"].as_array().unwrap();
    assert_eq!(
        omissions
            .iter()
            .map(|o| (
                o["reason"].as_str().unwrap(),
                o["observed_records"].as_u64().unwrap()
            ))
            .collect::<Vec<_>>(),
        [
            ("conflicting-event-identity", 1),
            ("invalid-event-contract", 7)
        ]
    );
    assert_eq!(omissions[0]["line"], 7);
    assert_eq!(omissions[1]["line"], 9);
    let result = &document["results"][0];
    assert_eq!(result["anti_bot_score"], 50);
    // Both processes' request starts count; neither is copied into the result.
    assert_eq!(result["runtime_context"]["request_records"], 2);
    let nodes = result["graph"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 4);
    let ids = nodes
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ids.len(), nodes.len());
    for id in ["event:1:10:1", "event:1:11:1"] {
        assert!(ids.contains(id), "{id}");
    }
    assert!(!ids.contains("event:1:10:3"));
}

#[test]
fn vm_native_gap_markers_preserve_preceding_signal_identity() {
    let root = tempfile::tempdir().unwrap();
    vm_artifact(root.path(), b"const answer=42;", "3");
    let mut audio = vm_event("web_audio", 1, 10, "1");
    audio["protocol_version"] = json!(2);
    let mut gap = audio.clone();
    gap["type"] = json!("gap");
    gap["frame_id"] = json!("0");
    gap["navigation_id"] = json!("0");
    gap["artifact_id"] = json!("0");
    gap["payload"] = json!(hex::encode("2"));
    gap["payload_size"] = json!(1);
    for events in [vec![audio.clone(), gap.clone()], vec![gap, audio]] {
        let document = analyze_vm(root.path(), &events);
        assert_eq!(
            document["input_coverage"]["omissions"],
            json!([{"reason":"capture-gap","observed_records":1}])
        );
        let result = &document["results"][0];
        assert_eq!(result["anti_bot_score"], 25);
        assert_eq!(result["status"], "partial");
        assert_eq!(result["graph"]["nodes"].as_array().unwrap().len(), 3);
        assert_eq!(result["anti_bot_observations"][0]["event_sequence"], "1");
    }
}

#[test]
fn vm_runtime_unknown_frames_do_not_invent_shared_context() {
    let root = tempfile::tempdir().unwrap();
    let mut artifact = vm_artifact(root.path(), b"const answer=42;", "0");
    let mut event = vm_event("web_audio", 1, 10, "0");
    event["frame_id"] = json!("0");
    let document = analyze_vm(root.path(), &[event.clone()]);
    let result = &document["results"][0];
    assert_eq!(result["anti_bot_score"], 0);
    assert_eq!(result["status"], "partial");
    assert_eq!(
        result["coverage"]["omissions"],
        json!([{"reason":"runtime-frame-attribution-unavailable","omitted_records":1}])
    );
    event["artifact_id"] = json!("1");
    let document = analyze_vm(root.path(), &[event.clone()]);
    assert_eq!(
        document["results"][0]["anti_bot_observations"][0]["state"],
        "observed"
    );
    assert_eq!(document["results"][0]["anti_bot_score"], 25);
    artifact["artifact_id"] = json!("0");
    std::fs::write(root.path().join("manifest.jsonl"), jsonl(&[artifact])).unwrap();
    event["artifact_id"] = json!("0");
    assert_eq!(
        analyze_vm(root.path(), &[event])["results"][0]["anti_bot_score"],
        0
    );
}

#[test]
fn vm_runtime_frame_context_is_counted_and_keeps_the_attributed_representative() {
    let root = tempfile::tempdir().unwrap();
    vm_artifact(root.path(), b"const answer=42;", "3");
    let mut events = (1..=1030)
        .map(|sequence| vm_event("web_audio", sequence, 10, "0"))
        .collect::<Vec<_>>();
    // The attribution arriving last is still the representative.
    events[1029]["artifact_id"] = json!("1");
    events.push(vm_event("network", 1031, 10, "0"));
    let document = analyze_vm(root.path(), &events);
    let result = &document["results"][0];
    assert_eq!(result["anti_bot_score"], 25);
    assert_eq!(result["status"], "complete");
    assert_eq!(result["coverage"]["omissions"], json!([]));
    assert_eq!(result["graph"]["edges"].as_array().unwrap().len(), 2);
    assert_eq!(result["graph"]["nodes"].as_array().unwrap().len(), 3);
    assert_eq!(result["anti_bot_observations"][0]["event_sequence"], "1030");
    assert_eq!(result["anti_bot_observations"][0]["state"], "observed");
    assert!(
        result["graph"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["id"] == "event:1:10:1030")
    );
    assert_eq!(
        result["runtime_context"],
        json!({"session_id":"1","navigation_id":"2","frame_id":"3","frame_attribution":"available",
            "request_records":1,
            "signal_records":[{"rule_id":"antibot.runtime-web-audio","observed":1,"correlated":1029}],
            "events_filter":{"session_id":"1","navigation_id":"2","frame_id":"3"}})
    );
}

#[tokio::test]
async fn vm_exact_request_projection_requires_acknowledged_creator_chain_and_full_selector() {
    let server = Server::start().await;
    let root_dir = server.root.path().join("artifacts");
    let mut artifact = vm_artifact(&root_dir, b"function run(code) { let pc=0, stack=[]; while (pc<code.length) { switch(code[pc++]) { case 1: stack.push(1); break; default: return; } } }", "3");
    artifact["session_id"] = json!("9007199254740993");
    artifact["capture_origin"] = json!("network_response");
    artifact["execution_context_id"] = json!("0");
    artifact["creator_event_id"] = json!("12");
    let mut root = vm_event("network", 10, 12, "0");
    root["session_id"] = artifact["session_id"].clone();
    root["request_id"] = json!("9007199254740995");
    let mut response = root.clone();
    response["sequence_number"] = json!("12");
    response["type"] = json!("response_started");
    let mut capture = response.clone();
    capture["sequence_number"] = json!("14");
    capture["type"] = json!("artifact_captured");
    capture["category"] = json!("artifact");
    capture["artifact_id"] = json!("1");
    capture["parent_event_id"] = json!("12");
    let mut unrelated = root.clone();
    unrelated["sequence_number"] = json!("9");
    unrelated["request_id"] = json!("55");
    // Arrival order is not causal order; an identical redelivery is harmless.
    let events = vec![
        capture.clone(),
        unrelated,
        response.clone(),
        root.clone(),
        response.clone(),
    ];
    server.file(
        "artifacts/manifest.jsonl",
        &jsonl(std::slice::from_ref(&artifact)),
    );
    server.file("events.jsonl", &jsonl(&events));
    let query = "request_id=9007199254740995&session_id=9007199254740993&root_process_id=12&root_sequence_number=10";
    let path = format!("/api/analysis/vm?{query}");
    let response = server.get(&path).await;
    let etag = response.headers()["etag"].clone();
    let bytes = assert_contract_response(response, "get", "/api/analysis/vm", 200).await;
    let document: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(document["results"].as_array().unwrap().len(), 1);
    assert_eq!(document["summary"]["analyzed_artifacts"], 1);
    assert_eq!(
        document["results"][0]["exact_request_links"][0]["capture_event"]["sequence_number"],
        "14"
    );
    assert_eq!(
        document["selection"]["edge_semantics"],
        "exact-captured-response-body"
    );
    // The findings view narrows the selection, counting what it leaves out.
    let viewed = server.get(&format!("{path}&view=findings")).await;
    assert_ne!(viewed.headers()["etag"], etag);
    let viewed: Value = serde_json::from_slice(
        &assert_contract_response(viewed, "get", "/api/analysis/vm", 200).await,
    )
    .unwrap();
    let listed = usize::from(document["results"][0]["tier"] != "none");
    assert_eq!(viewed["results"].as_array().unwrap().len(), listed);
    assert_eq!(
        viewed["results_view"],
        json!({"kind":"findings","listed_results":listed,"omitted_results":1 - listed})
    );
    assert_eq!(viewed["selection"], document["selection"]);
    assert_eq!(viewed["summary"], document["summary"]);
    for (from, to) in [
        ("session_id=9007199254740993", "session_id=2"),
        ("root_process_id=12", "root_process_id=13"),
        ("root_sequence_number=10", "root_sequence_number=11"),
        ("request_id=9007199254740995", "request_id=55"),
    ] {
        let other_path = format!("/api/analysis/vm?{}", query.replace(from, to));
        let response = server
            .client
            .get(format!("{}{}", server.url, other_path))
            .header("If-None-Match", &etag)
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            200,
            "Selection identity must be in the ETag"
        );
        let other: Value = response.json().await.unwrap();
        assert_eq!(other["results"], json!([]));
        assert_eq!(other["summary"]["analyzed_artifacts"], 0);
    }
    for bad in [
        "request_id=9007199254740995".to_owned(),
        format!("{query}&session_id=2"),
        query.replace("root_process_id=12", "root_process_id=0"),
        query.replace("root_sequence_number=10", "root_sequence_number=01"),
    ] {
        assert_contract_response(
            server.get(&format!("/api/analysis/vm?{bad}")).await,
            "get",
            "/api/analysis/vm",
            400,
        )
        .await;
    }
    // Explicit redirection remains a chain-level native request, not a CDP hop.
    let mut redirect = root.clone();
    redirect["sequence_number"] = json!("11");
    redirect["type"] = json!("request_redirected");
    let mut redirected = events.clone();
    redirected.push(redirect);
    server.file("events.jsonl", &jsonl(&redirected));
    let document: Value = server.get(&path).await.json().await.unwrap();
    assert_eq!(document["results"].as_array().unwrap().len(), 1);
    let mut cases = Vec::new();
    cases.push(
        events
            .iter()
            .filter(|e| e["type"] != "artifact_captured")
            .cloned()
            .collect::<Vec<_>>(),
    );
    let mut conflict = response_event_for_vm_test(&root);
    conflict["frame_id"] = json!("4");
    let mut conflicting_response = events.clone();
    conflicting_response.push(conflict);
    cases.push(conflicting_response);
    let mut foreign_capture = events.clone();
    foreign_capture[0]["session_id"] = json!("2");
    cases.push(foreign_capture);
    let mut reused_root = root.clone();
    reused_root["sequence_number"] = json!("8");
    reused_root["navigation_id"] = json!("4");
    let mut ambiguous = events.clone();
    ambiguous.push(reused_root);
    cases.push(ambiguous);
    let mut duplicate_capture = capture.clone();
    duplicate_capture["sequence_number"] = json!("15");
    let mut ambiguous = events.clone();
    ambiguous.push(duplicate_capture);
    cases.push(ambiguous);
    // A raw identity index must not promote records rejected by normalization.
    for sequence in ["10", "12", "14"] {
        let mut malformed = events.clone();
        for event in &mut malformed {
            if event["sequence_number"] == sequence {
                event["artifact_id"] = json!("bogus");
            }
        }
        cases.push(malformed);
    }
    for missing in cases {
        server.file("events.jsonl", &jsonl(&missing));
        let document: Value = server.get(&path).await.json().await.unwrap();
        assert_eq!(document["results"], json!([]));
    }
    // A same-frame generated source or duplicate manifest never gets ancestry.
    server.file("events.jsonl", &jsonl(&events));
    let mut generated = artifact.clone();
    generated["capture_origin"] = json!("runtime_allocating_script");
    generated["execution_context_id"] = json!("7");
    server.file("artifacts/manifest.jsonl", &jsonl(&[generated]));
    let document: Value = server.get(&path).await.json().await.unwrap();
    assert_eq!(document["results"], json!([]));
    server.file(
        "artifacts/manifest.jsonl",
        &jsonl(&[artifact.clone(), artifact]),
    );
    let document: Value = server.get(&path).await.json().await.unwrap();
    assert_eq!(document["results"], json!([]));
}

fn response_event_for_vm_test(root: &Value) -> Value {
    let mut response = root.clone();
    response["sequence_number"] = json!("12");
    response["type"] = json!("response_started");
    response
}

/// A caller that bounds its wait is told how far the analysis is. The analysis
/// belongs to the backend, so it goes on without that caller and the next one
/// gets its answer, which says when the stores have changed since it read them.
#[tokio::test]
async fn a_bounded_wait_reports_progress_and_the_next_one_collects_the_analysis() {
    let server = Server::start().await;
    let artifacts = server.root.path().join("artifacts");
    let source = b"function run(code) { let pc=0, stack=[]; while (pc<code.length) { switch(code[pc++]) { case 1: stack.push(1); break; default: return; } } }";
    let first = vm_artifact(&artifacts, source, "3");
    let manifest = (1..=5)
        .map(|id| {
            let mut artifact = first.clone();
            artifact["artifact_id"] = json!(id.to_string());
            artifact
        })
        .collect::<Vec<_>>();
    server.file("artifacts/manifest.jsonl", &jsonl(&manifest));
    let mut events = (1..=20_000)
        .map(|sequence| vm_event("canvas", sequence, 10, "0"))
        .collect::<Vec<_>>();
    server.file("events.jsonl", &jsonl(&events));
    let route = "/api/analysis/vm";
    let get = async |route: &str, query: &str| -> (u16, Value) {
        let response = server.get(&format!("{route}?{query}")).await;
        let status = response.status().as_u16();
        let bytes = assert_contract_response(response, "get", route, status).await;
        (status, serde_json::from_slice(&bytes).unwrap())
    };
    let collect = async |query: &str| -> Value {
        for _ in 0..1_200 {
            let (status, answer) = get(route, query).await;
            if status == 200 {
                return answer;
            }
            assert_eq!((status, &answer["status"]), (202, &json!("running")));
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("the analysis never ended");
    };
    let (status, running) = get(route, "wait_ms=0").await;
    assert_eq!(status, 202, "{running}");
    let progress = &running["progress"];
    assert!(
        progress["phases"]
            .as_array()
            .unwrap()
            .contains(&progress["phase"]),
        "{running}"
    );
    assert!(progress["done"].as_u64() <= progress["total"].as_u64());
    // The stores grow while that analysis runs. Its answer is given once,
    // marked, and the read after it starts one of the stores as they are.
    events.push(vm_event("canvas", 20_001, 10, "0"));
    server.file("events.jsonl", &jsonl(&events));
    let earlier = collect("wait_ms=0&limit=2").await;
    assert_eq!(earlier["store_changed"], true, "{earlier}");
    let current = collect("wait_ms=0").await;
    assert!(current.get("store_changed").is_none(), "{current}");
    assert_ne!(
        earlier["inputs"]["event_store_digest"],
        current["inputs"]["event_store_digest"]
    );
    // Pages hold every result once, and a wait changes nothing in the answer.
    let (_, whole) = get(route, "").await;
    assert_eq!(whole, current);
    let mut walked = Vec::new();
    for (offset, next) in [(0, json!(2)), (2, json!(4)), (4, json!(null))] {
        let (_, page) = get(route, &format!("offset={offset}&limit=2")).await;
        assert_eq!(page["page"]["totals"]["results"], 5);
        assert_eq!(page["page"]["next_offset"], next);
        walked.extend(page["results"].as_array().unwrap().clone());
    }
    assert_eq!(json!(walked), whole["results"]);
    for route in ["/api/analysis/vm/opcodes", "/api/analysis/vm/host-links"] {
        let waited = get(route, "wait_ms=60000").await;
        assert_eq!(waited.0, 200);
        assert_eq!(waited, get(route, "").await, "{route}");
    }
}

/// Telling whether a long event store has changed takes reading it whole,
/// which alone can outlast a caller's wait. It is a part of the analysis, so a
/// store that grows between the calls still gets an answer.
#[tokio::test]
async fn a_bounded_wait_also_covers_reading_a_long_store_for_its_digest() {
    let server = Server::start().await;
    let mut events = Vec::new();
    let mut sequence = 0;
    let mut grow = |least: usize| {
        while events.len() <= least {
            sequence += 1;
            let mut event = vm_event("canvas", sequence, 10, "0");
            event["evidence"] = json!("e".repeat(4_000));
            events.extend(jsonl(&[event]));
        }
        server.file("events.jsonl", &events);
        events.len()
    };
    let get = async |query: &str| -> (u16, Value) {
        let route = "/api/analysis/vm/opcodes";
        let response = server.get(&format!("{route}?{query}")).await;
        let status = response.status().as_u16();
        let bytes = assert_contract_response(response, "get", route, status).await;
        (status, serde_json::from_slice(&bytes).unwrap())
    };
    let length = grow(16 * 1024 * 1024);
    let (status, running) = get("wait_ms=0").await;
    let progress = &running["progress"];
    assert_eq!(
        (status, &progress["phase"]),
        (202, &json!("store_digest")),
        "{running}"
    );
    assert!(progress["done"].as_u64() <= progress["total"].as_u64());
    let (status, first) = get("wait_ms=60000").await;
    assert_eq!(status, 200, "{first}");
    assert!(first.get("store_changed").is_none(), "{first}");
    // Unchanged, but written too recently for that to be known without a read.
    assert_eq!(get("wait_ms=60000").await, (200, first.clone()));
    let length = grow(length);
    assert_eq!(get("wait_ms=0").await.0, 202);
    let mut answer = (202, json!(null));
    for _ in 0..1_200 {
        answer = get("wait_ms=0").await;
        if answer.0 != 202 {
            break;
        }
        if answer.1["progress"]["phase"] != "store_digest" {
            grow(length);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(answer.0, 200, "{}", answer.1);
    assert_eq!(answer.1["store_changed"], true, "{}", answer.1);
}
