//! Origin trace reads over HTTP: gap markers, exact session selection and
//! the step budget.
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};
use std::process::Command;

#[tokio::test]
async fn origin_trace_gap_markers_preserve_addressable_events_over_http() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../assets/origin-trace-gap-cases.json")).unwrap();
    let server = Server::start_with_helper_canaries(true).await;
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        for (field, path) in [("events", "events.jsonl"), ("edges", "trace.jsonl")] {
            let rows = case[field]
                .as_array()
                .unwrap()
                .iter()
                .map(|key| fixture[field][key.as_str().unwrap()].to_string())
                .collect::<Vec<_>>()
                .join("\n");
            server.file(path, format!("{rows}\n").as_bytes());
        }
        let query = case["query"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, value)| {
                format!(
                    "{key}={}",
                    value
                        .as_str()
                        .map_or_else(|| value.to_string(), str::to_owned)
                )
            })
            .collect::<Vec<_>>()
            .join("&");
        let response = server.get(&format!("/api/origin-trace?{query}")).await;
        let expected = case["http_status"].as_u64().unwrap() as u16;
        assert_eq!(response.status().as_u16(), expected, "{name}");
        let bytes = assert_contract_response(response, "get", "/api/origin-trace", expected).await;
        if expected == 400 {
            continue;
        }
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["status"], case["status"], "{name}");
        let steps = body["steps"].as_array().unwrap();
        assert_eq!(
            json!(
                steps
                    .iter()
                    .map(|step| &step["event"]["sequence_number"])
                    .collect::<Vec<_>>()
            ),
            case["step_sequences"],
            "{name}"
        );
        assert!(
            steps.iter().all(|step| step["operation"] != "gap"),
            "{name}"
        );
        if let Some(root) = steps.first() {
            assert_eq!(
                root["event"]["session_id"],
                case["step_sessions"]
                    .as_array()
                    .map_or("7", |sessions| sessions[0].as_str().unwrap()),
                "{name}"
            );
            assert_eq!(root["request_id"], "9007199254740995", "{name}");
            if case.get("step_values").is_none() {
                assert_eq!(root["value"], "synthetic request", "{name}");
            }
        }
        if let Some(sessions) = case.get("step_sessions") {
            assert_eq!(
                json!(
                    steps
                        .iter()
                        .map(|step| &step["event"]["session_id"])
                        .collect::<Vec<_>>()
                ),
                *sessions,
                "{name}"
            );
        }
        for (field, key) in [
            ("step_confidences", "confidence"),
            ("step_relations", "relation"),
            ("step_values", "value"),
        ] {
            if let Some(expected) = case.get(field) {
                assert_eq!(
                    json!(steps.iter().map(|step| &step[key]).collect::<Vec<_>>()),
                    *expected,
                    "{name} {field}"
                );
            }
        }
        // `monotonic_time_ns` proximity is its own confidence class: it occupies
        // a step without becoming an observed or correlated link, and it never
        // moves the reported percentage.
        if let Some(coverage) = case.get("coverage") {
            assert_eq!(body["coverage"], *coverage, "{name} coverage");
            let adjacent = steps
                .iter()
                .filter(|step| step["confidence"] == "time_adjacent")
                .count();
            assert_eq!(json!(adjacent), coverage["time_adjacent_links"], "{name}");
            if adjacent > 0 {
                assert_eq!(
                    steps.last().unwrap()["confidence"],
                    "time_adjacent",
                    "{name}"
                );
                assert!(
                    body["gaps"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|gap| gap["reason"] == "no_predecessor"),
                    "{name}: proximity must not replace the missing-predecessor gap"
                );
            }
        }
        let gaps = body["gaps"].as_array().unwrap();
        assert_eq!(
            json!(gaps.iter().map(|gap| &gap["reason"]).collect::<Vec<_>>()),
            case["gap_reasons"],
            "{name}"
        );
        assert_eq!(body["coverage"]["gap_count"], gaps.len(), "{name}");
        if let Some(gap) = gaps.iter().find(|gap| gap["reason"] == "capture_gap") {
            let detail = gap["detail"].as_str().unwrap();
            // A marker that cannot be read is named; the trace goes on.
            if case.get("unreadable_marker").is_some() {
                assert!(
                    detail.starts_with("1 line of the event store cannot be read: bytes "),
                    "{name}: {detail}"
                );
                continue;
            }
            let count = case["marker_count"].as_u64().unwrap();
            assert!(
                detail.contains(&if count == 1 {
                    "contains 1 native queue-drop marker in".to_owned()
                } else {
                    format!("contains {count} native queue-drop markers in")
                }),
                "{name}"
            );
            assert!(detail.contains("Counts may overlap"), "{name}");
            assert!(
                detail.contains("do not identify a missing predecessor"),
                "{name}"
            );
        }
    }
    assert!(
        !server
            .root
            .path()
            .join("unexpected-helper.sh.invoked")
            .exists()
    );
}

#[tokio::test]
async fn origin_trace_exact_session_selection_over_http() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../assets/origin-trace-gap-cases.json")).unwrap();
    let server = Server::start_with_helper_canaries(true).await;
    let mut events = Vec::new();
    let mut edges = Vec::new();
    for session in [
        "9007199254740992",
        "9007199254740993",
        "18446744073709551615",
    ] {
        for name in ["root", "source"] {
            let mut event = fixture["events"][name].clone();
            event["session_id"] = json!(session);
            events.push(event);
        }
        let mut edge = fixture["edges"]["parent"].clone();
        edge["session_id"] = json!(session);
        edges.push(edge);
    }
    for (path, rows) in [("events.jsonl", events), ("trace.jsonl", edges)] {
        server.file(
            path,
            rows.iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n")
                .as_bytes(),
        );
    }
    let root =
        "request_id=9007199254740995&root_process_id=42&root_sequence_number=9007199254740993";
    let mut prior_etag = None;
    for session in [
        "9007199254740992",
        "9007199254740993",
        "18446744073709551615",
    ] {
        let path = format!("/api/origin-trace?{root}&session_id={session}");
        let mut request = server.client.get(format!("{}{path}", server.url));
        if let Some(etag) = &prior_etag {
            request = request.header("If-None-Match", etag);
        }
        let response = request.send().await.unwrap();
        let etag = response.headers()["etag"].to_str().unwrap().to_owned();
        assert_ne!(
            prior_etag.as_ref(),
            Some(&etag),
            "Session selection must change the ETag"
        );
        let bytes = assert_contract_response(response, "get", "/api/origin-trace", 200).await;
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            body["status"], "complete",
            "Exact session selection must disambiguate reused request/event identifiers"
        );
        assert_eq!(body["steps"].as_array().unwrap().len(), 2);
        assert!(
            body["steps"]
                .as_array()
                .unwrap()
                .iter()
                .all(|step| step["event"]["session_id"] == session)
        );
        let unchanged = server
            .client
            .get(format!("{}{path}", server.url))
            .header("If-None-Match", &etag)
            .send()
            .await
            .unwrap();
        assert_contract_response(unchanged, "get", "/api/origin-trace", 304).await;
        prior_etag = Some(etag);

        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args([
                "call",
                "get_origin_trace",
                "--read-only",
                "--base-url",
                &server.url,
                "--param",
                "request_id=9007199254740995",
                "--param",
                "root_process_id=42",
                "--param",
                "root_sequence_number=9007199254740993",
                "--param",
                &format!("session_id={session}"),
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            body
        );
    }
    let missing = server
        .client
        .get(format!(
            "{}/api/origin-trace?{root}&session_id=7",
            server.url
        ))
        .header("If-None-Match", prior_etag.unwrap())
        .send()
        .await
        .unwrap();
    let bytes = assert_contract_response(missing, "get", "/api/origin-trace", 200).await;
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["status"],
        "empty"
    );
    let missing_cli = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["call", "get_origin_trace", "--read-only", "--endpoint-file"])
        .arg(server.root.path().join("endpoint"))
        .args([
            "--param",
            "session_id=7",
            "--param",
            "request_id=9007199254740995",
            "--param",
            "root_process_id=42",
            "--param",
            "root_sequence_number=9007199254740993",
        ])
        .output()
        .unwrap();
    assert!(missing_cli.status.success(), "{missing_cli:?}");
    let missing_cli: Value = serde_json::from_slice(&missing_cli.stdout).unwrap();
    assert_eq!(missing_cli["status"], "empty");
    assert_eq!(missing_cli["steps"], json!([]));
    let ambiguous_cli = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["call", "get_origin_trace", "--read-only", "--endpoint-file"])
        .arg(server.root.path().join("endpoint"))
        .args([
            "--param",
            "request_id=9007199254740995",
            "--param",
            "root_process_id=42",
            "--param",
            "root_sequence_number=9007199254740993",
        ])
        .output()
        .unwrap();
    assert!(ambiguous_cli.status.success(), "{ambiguous_cli:?}");
    let ambiguous_cli: Value = serde_json::from_slice(&ambiguous_cli.stdout).unwrap();
    assert_eq!(ambiguous_cli["status"], "ambiguous");
    assert_eq!(ambiguous_cli["steps"], json!([]));
    for query in [
        format!("{root}&session_id=9007199254740992&session_id=9007199254740993"),
        format!("{root}&session_id=7&session_id=7"),
        "request_id=9007199254740995&session_id=7&root_process_id=42".into(),
        "request_id=9007199254740995&session_id=7&root_sequence_number=1".into(),
    ] {
        assert_contract_response(
            server.get(&format!("/api/origin-trace?{query}")).await,
            "get",
            "/api/origin-trace",
            400,
        )
        .await;
    }
    let description = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["describe", "get_origin_trace"])
        .output()
        .unwrap();
    assert!(description.status.success());
    let description: Value = serde_json::from_slice(&description.stdout).unwrap();
    let selector = description["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|parameter| parameter["name"] == "session_id")
        .unwrap();
    assert_eq!(selector["required"], false);
    assert_eq!(
        selector["schema"]["$ref"],
        "#/components/schemas/NonzeroUint64String"
    );
    assert!(
        !server
            .root
            .path()
            .join("unexpected-helper.sh.invoked")
            .exists()
    );
}

#[tokio::test]
async fn origin_trace_step_limit_keeps_capture_gap_bounded_over_http() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../assets/origin-trace-gap-cases.json")).unwrap();
    let server = Server::start().await;
    let mut events = vec![fixture["events"]["gap"].clone()];
    let mut edges = Vec::new();
    for sequence in 1..=32 {
        let mut event = fixture["events"]["root"].clone();
        event["sequence_number"] = json!(sequence.to_string());
        events.push(event);
        if sequence > 1 {
            let mut edge = fixture["edges"]["parent"].clone();
            edge["from_sequence_number"] = json!(sequence.to_string());
            edge["to_sequence_number"] = json!((sequence - 1).to_string());
            edges.push(edge);
        }
    }
    for (path, rows) in [("events.jsonl", events), ("trace.jsonl", edges)] {
        server.file(
            path,
            rows.iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n")
                .as_bytes(),
        );
    }
    let bytes = assert_contract_response(
        server.get("/api/origin-trace?request_id=9007199254740995&root_process_id=42&root_sequence_number=32").await,
        "get",
        "/api/origin-trace",
        200,
    )
    .await;
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["status"], "partial");
    assert_eq!(body["steps"].as_array().unwrap().len(), 32);
    assert_eq!(body["gaps"].as_array().unwrap().len(), 2);
    assert_eq!(body["gaps"][0]["reason"], "step_limit");
    assert_eq!(body["gaps"][0]["after_step"], 31);
    assert_eq!(body["gaps"][1]["reason"], "capture_gap");
}

// A time-adjacent row may fill the last step slot. That must not be reported as
// the traversal having reached its limit, and must not be counted as a link.
#[tokio::test]
async fn origin_trace_time_adjacent_row_fills_the_step_budget_without_a_step_limit() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../assets/origin-trace-gap-cases.json")).unwrap();
    let server = Server::start().await;
    let mut sibling = fixture["events"]["root"].clone();
    sibling["sequence_number"] = json!("9007199254740998");
    sibling["process_id"] = json!(17);
    sibling["type"] = json!("request_initiated");
    let mut events = vec![sibling];
    let mut edges = Vec::new();
    for sequence in 1..=31 {
        let mut event = fixture["events"]["root"].clone();
        event["sequence_number"] = json!(sequence.to_string());
        events.push(event);
        if sequence > 1 {
            let mut edge = fixture["edges"]["parent"].clone();
            edge["from_sequence_number"] = json!(sequence.to_string());
            edge["to_sequence_number"] = json!((sequence - 1).to_string());
            edges.push(edge);
        }
    }
    for (path, rows) in [("events.jsonl", events), ("trace.jsonl", edges)] {
        server.file(
            path,
            rows.iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n")
                .as_bytes(),
        );
    }
    let bytes = assert_contract_response(
        server.get("/api/origin-trace?request_id=9007199254740995&root_process_id=42&root_sequence_number=31").await,
        "get",
        "/api/origin-trace",
        200,
    )
    .await;
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    let steps = body["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 32);
    assert_eq!(steps[31]["relation"], "temporal_adjacency");
    assert_eq!(steps[31]["confidence"], "time_adjacent");
    assert_eq!(steps[31]["event"]["sequence_number"], "9007199254740998");
    assert_eq!(
        json!(
            body["gaps"]
                .as_array()
                .unwrap()
                .iter()
                .map(|gap| &gap["reason"])
                .collect::<Vec<_>>()
        ),
        json!(["no_predecessor"])
    );
    assert_eq!(
        body["coverage"],
        json!({"linked_steps":30,"observed_links":30,"correlated_links":0,"time_adjacent_links":1,"gap_count":1,"percent":97})
    );
}
