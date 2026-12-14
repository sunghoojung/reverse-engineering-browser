use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
struct Server {
    child: Child,
    root: tempfile::TempDir,
    url: String,
    client: reqwest::Client,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Server {
    async fn start() -> Self {
        Self::start_with_args(&[]).await
    }
    async fn start_with_args(args: &[String]) -> Self {
        Self::start_with_options(args, false).await
    }
    async fn start_with_helper_canaries(helper_canaries: bool) -> Self {
        Self::start_with_options(&[], helper_canaries).await
    }
    async fn start_with_options(args: &[String], helper_canaries: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let endpoint = root.path().join("endpoint");
        let mut child = Command::new(env!("CARGO_BIN_EXE_origin-trace-backend"));
        child
            .args(["--port", "0", "--endpoint-file"])
            .arg(&endpoint)
            .args(["--store"])
            .arg(root.path().join("events.jsonl"))
            .args(["--trace-store"])
            .arg(root.path().join("trace.jsonl"))
            .args(["--signal-store"])
            .arg(root.path().join("signals.jsonl"))
            .args(["--artifacts"])
            .arg(root.path().join("artifacts"))
            .args(["--api-collection"])
            .arg(root.path().join("collection.json"))
            .args(["--local-analyst"])
            .arg(root.path().join("analyst.json"))
            .stdout(Stdio::null())
            .stderr(Stdio::inherit());
        if helper_canaries {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let helper = root.path().join("unexpected-helper.sh");
                std::fs::write(
                    &helper,
                    b"#!/bin/sh\nprintf invoked > \"$0.invoked\"\nexit 98\n",
                )
                .unwrap();
                std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
                for option in [
                    "--decoder",
                    "--native-console",
                    "--owned-vm-fixture",
                    "--brave-binary",
                    "--heap-snapshot",
                    "--deobfuscator",
                    "--analyst-runner",
                ] {
                    child.arg(option).arg(&helper);
                }
            }
        }
        let mut child = child.args(args).spawn().unwrap();
        // The first launches of a freshly linked binary wait on macOS code
        // signing assessment, which takes longer than ten seconds on a loaded
        // machine. A started backend writes its endpoint in under a second.
        let deadline = Instant::now() + Duration::from_secs(60);
        let url = loop {
            if let Ok(url) = std::fs::read_to_string(&endpoint) {
                break url.trim().to_owned();
            }
            assert!(
                child.try_wait().unwrap().is_none(),
                "Backend exited during startup"
            );
            assert!(
                Instant::now() < deadline,
                "Backend endpoint startup timeout"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        Self {
            child,
            root,
            url,
            client: reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap(),
        }
    }
    async fn get(&self, path: &str) -> reqwest::Response {
        self.client
            .get(format!("{}{path}", self.url))
            .send()
            .await
            .unwrap()
    }
    async fn action(&self, path: &str, body: Value) -> reqwest::Response {
        self.client
            .post(format!("{}{path}", self.url))
            .json(&body)
            .send()
            .await
            .unwrap()
    }
    fn file(&self, path: &str, bytes: &[u8]) {
        let p = self.root.path().join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }
}
fn specification() -> Value {
    serde_json::from_str(include_str!("../../../../protocol/openapi.json")).unwrap()
}

/// Content sessions have no budget or media choice, so capture_options names
/// none, and start_live_session takes none.
#[test]
fn removed_content_limits_are_absent_from_the_schema() {
    let spec = specification();
    let schemas = &spec["components"]["schemas"];
    let options = &schemas["SessionContext"]["properties"]["capture_options"];
    assert!(options["properties"].get("content_limits").is_none());
    for field in [
        "request_content_budget_mib",
        "response_body_budget_mib",
        "response_media",
    ] {
        assert!(
            schemas["LiveSessionStart"]["properties"]
                .get(field)
                .is_none(),
            "{field}"
        );
    }
}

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
            let count = case["marker_count"].as_u64().unwrap();
            let detail = gap["detail"].as_str().unwrap();
            assert!(
                detail.contains(&format!("{count} native queue-drop markers")),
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
fn assert_schema(spec: &Value, schema: &Value, value: &Value, label: &str) {
    let document = json!({
        "$schema":"https://json-schema.org/draft/2020-12/schema",
        "$ref":"#/checked",
        "checked":schema,
        "components":spec["components"]
    });
    let validator = jsonschema::validator_for(&document).unwrap();
    if let Err(error) = validator.validate(value) {
        panic!("{label}: {error}");
    }
}
async fn assert_contract_response(
    response: reqwest::Response,
    method: &str,
    route: &str,
    expected_status: u16,
) -> Vec<u8> {
    let status = response.status().as_u16();
    if status != expected_status {
        // The answer's reason says which deadline or check refused it.
        let text = response.text().await.unwrap_or_default();
        panic!("{method} {route}: expected {expected_status}, got {status}: {text}");
    }
    let spec = specification();
    let operation = &spec["paths"][route][method];
    assert!(
        operation["operationId"].is_string(),
        "Unknown operation: {method} {route}"
    );
    let contract = &operation["responses"][expected_status.to_string()];
    assert!(
        contract.is_object(),
        "Undocumented status: {method} {route} {expected_status}"
    );
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    for (name, header) in contract["headers"].as_object().into_iter().flatten() {
        // A header the contract marks optional is checked only when sent.
        if header["required"] == false && response.headers().get(name).is_none() {
            continue;
        }
        let value = response.headers().get(name).unwrap_or_else(|| {
            panic!("Missing declared header: {method} {route} {expected_status} {name}")
        });
        assert_schema(
            &spec,
            &header["schema"],
            &json!(value.to_str().unwrap()),
            name,
        );
    }
    let content_type = response.headers().get("content-type").map(|value| {
        value
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .trim()
            .to_owned()
    });
    let bytes = response.bytes().await.unwrap().to_vec();
    if expected_status == 304 {
        assert!(bytes.is_empty());
        assert!(contract.get("content").is_none());
    } else {
        let content_type = content_type.expect("Response Content-Type");
        let schema = &contract["content"][&content_type]["schema"];
        assert!(
            !schema.is_null(),
            "Undocumented content type: {method} {route} {content_type}"
        );
        if content_type == "application/json" {
            let value: Value = serde_json::from_slice(&bytes).unwrap();
            assert_schema(
                &spec,
                schema,
                &value,
                &format!("{method} {route} {expected_status}"),
            );
        } else {
            assert_eq!(content_type, "application/octet-stream");
            assert_eq!(schema["type"], "string");
            assert_eq!(schema["format"], "binary");
        }
    }
    bytes
}
#[test]
fn openapi_references_and_native_only_operations_are_consistent() {
    use std::collections::BTreeSet;
    fn references(spec: &Value, value: &Value) {
        match value {
            Value::Object(object) => {
                if let Some(reference) = object.get("$ref").and_then(Value::as_str) {
                    assert!(
                        reference.starts_with("#/"),
                        "Nonlocal reference: {reference}"
                    );
                    assert!(
                        spec.pointer(&reference[1..]).is_some(),
                        "Unresolved reference: {reference}"
                    );
                }
                for value in object.values() {
                    references(spec, value);
                }
            }
            Value::Array(values) => {
                for value in values {
                    references(spec, value);
                }
            }
            _ => (),
        }
    }
    let spec = specification();
    assert_eq!(spec["openapi"], "3.1.0");
    assert_eq!(spec["security"], json!([]));
    references(&spec, &spec);
    let mut ids = BTreeSet::new();
    for item in spec["paths"].as_object().unwrap().values() {
        for operation in item.as_object().unwrap().values() {
            let id = operation["operationId"].as_str().unwrap();
            assert!(ids.insert(id), "Duplicate operation ID: {id}");
        }
    }
    assert_eq!(ids.len(), 77, "Review route coverage when the API changes");
    assert!(ids.contains("get_wasm_run_memory"));
    assert!(ids.contains("export_requests_har"));
    assert!(ids.contains("get_backend_map"));
    assert!(
        ids.contains("get_browser_tabs")
            && ids.contains("get_browser_snapshot")
            && ids.contains("get_browser_screenshot")
            && ids.contains("browser_action")
    );
    assert!(ids.contains("get_wasm_pseudocode"));
    assert!(ids.contains("search_wasm_inspection"));
    assert!(ids.contains("get_wasm_pseudocode"));
    assert!(ids.contains("get_request_headers"));
    assert!(ids.contains("get_request_cookies") && ids.contains("get_cookie_provenance"));
    assert!(ids.contains("get_xrefs"));
    assert!(ids.contains("get_wasm_value_flow"));
    assert!(ids.contains("get_flow_graph") && ids.contains("get_flow_graph_paths"));
    assert!(ids.contains("post_graph_layout"));
    assert!(
        ids.contains("get_js_invocation_sites")
            && ids.contains("resolve_js_invocation_site")
            && ids.contains("js_invocation_site_action")
    );
    assert!(ids.contains("vm_pack_apply") && ids.contains("vm_pack_compare"));
    assert!(!ids.contains("debugger_action"));
    assert!(
        !spec["paths"]
            .as_object()
            .unwrap()
            .keys()
            .any(|path| path.starts_with("/api/debugger"))
    );
    // A source-backed fixture for the manifest lookup deadline in evidence.rs.
    // The HTTP suite does not deliberately stall artifact I/O for five seconds.
    let deadline_schema = &spec["paths"]["/api/artifacts/{artifact_id}/content"]["get"]["responses"]
        ["408"]["content"]["application/json"]["schema"];
    assert_eq!(deadline_schema["$ref"], "#/components/schemas/Error");
    let message = "Artifact manifest read exceeded its deadline";
    assert_schema(
        &spec,
        deadline_schema,
        &json!({"error":message,"code":"unspecified","details":{}}),
        message,
    );
}
#[test]
fn execution_metadata_covers_operations_actions_and_dispatch_without_safe_defaults() {
    use std::collections::BTreeSet;
    let spec = specification();
    assert_eq!(
        spec["x-reb-execution-policy"],
        json!({
            "version":1,"advisory":true,"automatic_retry":"never","idempotence":"unproven"
        })
    );
    let schema = &spec["components"]["schemas"]["RebExecutionMetadata"];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let check = |entry: &Value, label: &str| {
        assert_schema(&spec, schema, entry, label);
        let mut prerequisites = BTreeSet::new();
        for prerequisite in entry["prerequisites"].as_array().unwrap() {
            assert!(
                prerequisites.insert(prerequisite["id"].as_str().unwrap()),
                "Duplicate prerequisite: {label}"
            );
        }
        for source in entry["sources"].as_array().unwrap() {
            let path = source["path"].as_str().unwrap();
            assert!(path.starts_with("apps/origin-trace-backend/src/"));
            let contents = std::fs::read_to_string(root.join(path)).unwrap();
            let symbol = source["symbol"]
                .as_str()
                .unwrap()
                .rsplit("::")
                .next()
                .unwrap();
            assert!(
                contents.contains(&format!("fn {symbol}(")),
                "Missing source symbol: {path}::{symbol}"
            );
        }
    };
    let mut operation_count = 0;
    for item in spec["paths"].as_object().unwrap().values() {
        for operation in item.as_object().unwrap().values() {
            let label = operation["operationId"].as_str().unwrap();
            check(&operation["x-reb-execution"], label);
            assert_eq!(
                operation["x-reb-execution-schema"]["$ref"],
                "#/components/schemas/RebExecutionMetadata"
            );
            assert!(
                operation["x-reb-execution"]["prerequisites"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["id"] == "local-request")
            );
            operation_count += 1;
        }
    }
    assert_eq!(operation_count, 77);
    let schemas = &spec["components"]["schemas"];
    let mut action_count = 0;
    for name in [
        "CaptureAction",
        "DecoderAction",
        "CollectionAction",
        "AnalystAction",
        "NativeConsoleAction",
        "OwnedVmDebuggerAction",
        "SessionAction",
        "JsInvocationSiteAction",
        "LiveWasmAction",
        "BrowserAction",
    ] {
        let variants = schemas[name]["oneOf"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| vec![schemas[name].clone()]);
        let mut names = BTreeSet::new();
        for variant in variants {
            let action = variant["properties"]["action"]["const"].as_str().unwrap();
            assert!(
                names.insert(action.to_owned()),
                "Duplicate action: {name}/{action}"
            );
            let entry = &variant["x-reb-execution"];
            check(entry, action);
            assert_eq!(entry["kind"], "action");
            let mut fields = entry["confirmations"]
                .as_array()
                .unwrap()
                .iter()
                .map(|confirmation| {
                    let field = confirmation["field"].as_str().unwrap();
                    assert!(
                        variant["properties"].get(field).is_some(),
                        "Unknown confirmation: {action}/{field}"
                    );
                    jsonschema::validator_for(&confirmation["when"]).unwrap();
                    field
                })
                .collect::<BTreeSet<_>>();
            // A confirmation that stored state decides is listed once, apart
            // from the request predicates.
            for confirmation in entry["state_dependent_confirmations"]
                .as_array()
                .into_iter()
                .flatten()
            {
                let field = confirmation["field"].as_str().unwrap();
                assert!(
                    variant["properties"].get(field).is_some(),
                    "Unknown confirmation: {action}/{field}"
                );
                assert!(fields.insert(field), "Listed twice: {action}/{field}");
            }
            let expected = variant["properties"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .filter(|field| field.contains("confirm"))
                .collect::<BTreeSet<_>>();
            assert_eq!(fields, expected, "Confirmation coverage: {action}");
            action_count += 1;
        }
    }
    // Only retained native and offline actions are advertised after CDP removal.
    // reset_wasm_sample_budgets is the extra SessionAction. The four
    // LiveWasmAction variants are read_memory, write_memory, call_export,
    // and call_function. set_wasm_function_name is the narrow AnalystAction
    // write of one researcher Wasm name. interrupt is the NativeConsoleAction
    // that stops a running command, and add_document_start and
    // remove_document_start change an armed set without replacing it. The
    // twelve BrowserAction variants are click, type, press, scroll,
    // navigate, new_tab, back, forward, reload, switch_tab, close_tab and
    // wait.
    assert_eq!(action_count, 56);
    // Source checks intentionally follow the dispatch syntax. If it changes,
    // audit the new handler before updating this narrow test helper.
    fn arms<'a>(source: &'a str, start: &str, end: &str, indent: usize) -> BTreeSet<&'a str> {
        let body = source
            .split_once(start)
            .unwrap()
            .1
            .split_once(end)
            .unwrap()
            .0;
        let prefix = " ".repeat(indent);
        body.lines()
            .filter_map(|line| line.strip_prefix(&prefix))
            .filter(|line| line.starts_with('"') || line.starts_with("| \""))
            .flat_map(|line| {
                line.split("=>")
                    .next()
                    .unwrap()
                    .split('"')
                    .skip(1)
                    .step_by(2)
            })
            .collect()
    }
    let action_names = |name: &str| {
        schemas[name]["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .map(|variant| variant["properties"]["action"]["const"].as_str().unwrap())
            .collect::<BTreeSet<_>>()
    };
    for (name, source, start, end, indent) in [
        (
            "DecoderAction",
            include_str!("../../src/decoder.rs"),
            "        match action {",
            "        if !worker::executable",
            12,
        ),
        (
            "AnalystAction",
            include_str!("../../src/app.rs"),
            "async fn analyst_action(",
            "    async fn post(",
            12,
        ),
    ] {
        assert_eq!(
            action_names(name),
            arms(source, start, end, indent),
            "Dispatch coverage: {name}"
        );
    }
    for (name, source, pattern) in [
        (
            "NativeConsoleAction",
            include_str!("../../src/native_console.rs"),
            // interrupt is answered before the action lock, from the request.
            r#"(?:action|request\["action"\])\s*(?:==|!=)\s*"([a-z_]+)""#,
        ),
        (
            "CaptureAction",
            include_str!("../../src/app.rs"),
            r#""action":"([a-z_]+)""#,
        ),
        (
            "SessionAction",
            include_str!("../../src/live_browser.rs"),
            r#"Some\("([a-z_]+)"\) =>"#,
        ),
        (
            "JsInvocationSiteAction",
            include_str!("../../src/app.rs")
                .split_once("async fn invocation_site_action")
                .unwrap()
                .1
                .split_once("async fn find_artifact")
                .unwrap()
                .0,
            r#"Some\("([a-z_]+)"\) =>"#,
        ),
    ] {
        let pattern = regex::Regex::new(pattern).unwrap();
        let names = pattern
            .captures_iter(source)
            .map(|capture| capture.get(1).unwrap().as_str())
            .collect::<BTreeSet<_>>();
        assert_eq!(action_names(name), names, "Dispatch coverage: {name}");
    }
    // browser_page::parse_action dispatches on one arm per line at its
    // first indent; the inner matches of wait sit deeper.
    let browser = include_str!("../../src/browser_page/actions.rs")
        .split_once("pub fn parse_action(")
        .unwrap()
        .1
        .split_once("\n}\n")
        .unwrap()
        .0
        .lines()
        .filter_map(|line| line.strip_prefix("        Some("))
        .flat_map(|line| {
            line.split("=>")
                .next()
                .unwrap()
                .split('"')
                .skip(1)
                .step_by(2)
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(
        action_names("BrowserAction"),
        browser,
        "Dispatch coverage: BrowserAction"
    );
    let workspace = include_str!("../../src/workspace.rs")
        .split_once("let expected_action = match kind {")
        .unwrap()
        .1
        .split_once("        };")
        .unwrap()
        .0;
    assert_eq!(
        workspace
            .lines()
            .filter_map(|line| line.split('"').nth(1))
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            schemas["CollectionAction"]["properties"]["action"]["const"]
                .as_str()
                .unwrap(),
            "replace_local_analyst_workspace"
        ])
    );
}

#[test]
fn execution_metadata_keeps_destructive_conditional_and_unproven_effects_visible() {
    let spec = specification();
    let action = |schema: &str, name: &str| {
        spec["components"]["schemas"][schema]["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["properties"]["action"]["const"] == name)
            .unwrap()["x-reb-execution"]
            .clone()
    };
    let effect = |entry: &Value, name: &str| {
        entry["effects"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|v| v == name)
            || entry["state_dependent_effects"]
                .as_array()
                .unwrap()
                .iter()
                .any(|condition| {
                    condition["effects"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|v| v == name)
                })
    };
    assert!(effect(&action("CaptureAction", "clear"), "data-discard"));
    assert_eq!(
        action("CaptureAction", "clear")["confirmations"][0]["field"],
        "confirm"
    );
    let vm = &spec["paths"]["/api/analysis/vm"]["get"]["x-reb-execution"];
    assert!(effect(vm, "filesystem-write"));
    assert!(!vm["state_dependent_effects"].as_array().unwrap().is_empty());
    let native_state = &spec["paths"]["/api/native-console"]["get"]["x-reb-execution"];
    for kind in ["process-stop", "filesystem-write", "data-discard"] {
        assert!(effect(native_state, kind));
    }
    assert!(
        action("NativeConsoleAction", "evaluate")["confirmations"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        !action("NativeConsoleAction", "runtime")["uncertainties"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    for name in [
        "/api/events",
        "/api/artifacts",
        "/api/api-collection",
        "/api/local-analyst",
    ] {
        assert!(!effect(
            &spec["paths"][name]["get"]["x-reb-execution"],
            "browser-control"
        ));
    }
    let confirmation = action("DecoderAction", "jwt_create")["confirmations"][0].clone();
    let predicate = jsonschema::validator_for(&confirmation["when"]).unwrap();
    assert!(predicate.is_valid(&json!({"algorithm":"none"})));
    assert!(!predicate.is_valid(&json!({"algorithm":"HS256"})));
    assert!(!predicate.is_valid(&json!({})));
    // Only the stored record says whether the named artifact is sensitive. A
    // request predicate would ask for the confirmation on every run that
    // names one, so it is a state-dependent confirmation the host asks for.
    let run = action("AnalystAction", "run_local_analyst_script");
    assert_eq!(
        run["confirmations"],
        json!([{"field":"confirmed","value":true,"when":{}}])
    );
    assert_eq!(
        run["state_dependent_confirmations"][0]["field"],
        "confirmed_sensitive"
    );
    // Empty records or invented-safe effects are not valid metadata.
    let schema =
        jsonschema::validator_for(&spec["components"]["schemas"]["RebExecutionMetadata"]).unwrap();
    assert!(!schema.is_valid(&json!({})));
    let mut altered = action("CaptureAction", "clear");
    altered["effects"] = json!(["read-only"]);
    assert!(!schema.is_valid(&altered));
}

/// A profile is found by its exact root however many newer profiles follow
/// it, a later record for the same root replaces it, and a damaged line stops
/// every lookup rather than answering from the records around it.
#[tokio::test]
async fn signal_profiles_are_found_at_any_age_by_their_root() {
    let server = Server::start().await;
    let profile = |request: u64, sequence: u64, count: &str| {
        json!({"protocol_version":1,"document_kind":"request-signal-profile","session_id":"1",
            "request_id":request.to_string(),"root_event":{"process_id":7,"sequence_number":sequence.to_string()},
            "initiator_event":null,"navigation_id":"1","frame_id":"1",
            "signals":[{"category":"canvas","relation":"same_context","confidence":"correlated",
                "event_count":count,"first_event":{"process_id":7,"sequence_number":"1"},
                "last_event":{"process_id":7,"sequence_number":"1"}}],
            "coverage":{"parent_depth":0,"parent_depth_limit":32,"copied_from_initiator":false,
                "retention_truncated":false,"parent_depth_limited":false,"count_saturated":false}})
        .to_string()
    };
    let path = server.root.path().join("signals.jsonl");
    let mut lines = vec![profile(1, 2, "3")];
    lines.extend((2..12_002).map(|request| profile(request, request * 2, "1")));
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    let route = |request: u64, sequence: u64| {
        format!(
            "/api/request-signal-profile?session_id=1&request_id={request}&root_process_id=7&root_sequence_number={sequence}"
        )
    };
    let response = server.get(&route(1, 2)).await;
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(
        body["request_id"], "1",
        "the oldest of 12,001 profiles is found"
    );
    assert_eq!(body["signals"][0]["event_count"], "3");
    assert_eq!(
        server.get(&route(1, 3)).await.status(),
        404,
        "only the exact root selects it"
    );

    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    std::io::Write::write_all(&mut file, (profile(1, 2, "9") + "\n").as_bytes()).unwrap();
    let body: Value = server.get(&route(1, 2)).await.json().await.unwrap();
    assert_eq!(
        body["signals"][0]["event_count"], "9",
        "a later record replaces it"
    );

    std::io::Write::write_all(&mut file, b"{\"truncated\":\n").unwrap();
    let response = server.get(&route(1, 2)).await;
    assert_eq!(response.status(), 500);
    let body: Value = response.json().await.unwrap();
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("malformed request signal profile")
    );
}

#[tokio::test]
async fn openapi_responses_match_live_local_http_and_conditional_reads() {
    let server = Server::start().await;
    for route in [
        "/api/health",
        "/api/decoder",
        "/api/api-collection",
        "/api/local-analyst",
        "/api/local-analyst/runner",
        "/api/native-console",
        "/api/live-wasm",
        "/api/events",
        "/api/requests",
        "/api/artifacts",
        "/api/analysis/vm",
        "/api/analysis/vm/opcodes",
    ] {
        let response = server.get(route).await;
        let etag = response.headers().get("etag").cloned();
        assert_contract_response(response, "get", route, 200).await;
        if let Some(etag) = etag {
            let response = server
                .client
                .get(format!("{}{route}", server.url))
                .header("if-none-match", etag)
                .send()
                .await
                .unwrap();
            assert_contract_response(response, "get", route, 304).await;
        }
    }
    for (path, route, status) in [
        ("/api/events?limit=oops", "/api/events", 400),
        ("/api/requests?sort=bytes", "/api/requests", 400),
        ("/api/requests?tab_id=0", "/api/requests", 400),
        ("/api/events?limit=1&limit=2", "/api/events", 400),
        ("/api/artifacts?limit=", "/api/artifacts", 400),
        (
            "/api/artifacts?limit=9223372036854775808",
            "/api/artifacts",
            400,
        ),
        ("/api/analysis/vm?request_id=oops", "/api/analysis/vm", 400),
        ("/api/analysis/vm?request_id=01", "/api/analysis/vm", 400),
        ("/api/deobfuscation", "/api/deobfuscation", 400),
        ("/api/source-facts", "/api/source-facts", 400),
        ("/api/origin-trace", "/api/origin-trace", 400),
        (
            "/api/request-signal-profile",
            "/api/request-signal-profile",
            400,
        ),
        ("/api/request-headers", "/api/request-headers", 400),
        (
            "/api/request-headers?session_id=1&request_id=0",
            "/api/request-headers",
            400,
        ),
        (
            "/api/request-headers?session_id=1&request_id=2&tab_id=3",
            "/api/request-headers",
            400,
        ),
        (
            "/api/request-headers?session_id=1&request_id=2",
            "/api/request-headers",
            200,
        ),
        ("/api/request-cookies", "/api/request-cookies", 400),
        (
            "/api/request-cookies?session_id=1&request_id=2&name=a",
            "/api/request-cookies",
            400,
        ),
        (
            "/api/request-cookies?session_id=1&request_id=2",
            "/api/request-cookies",
            200,
        ),
        (
            "/api/cookie-provenance?session_id=1",
            "/api/cookie-provenance",
            400,
        ),
        (
            "/api/cookie-provenance?session_id=0&name=sid",
            "/api/cookie-provenance",
            400,
        ),
        (
            "/api/cookie-provenance?session_id=1&name=sid",
            "/api/cookie-provenance",
            200,
        ),
        ("/api/wasm?artifact_id=missing", "/api/wasm", 400),
        ("/api/wasm?artifact_id=1&sections=exports", "/api/wasm", 400),
        ("/api/flow-graph", "/api/flow-graph", 400),
        ("/api/flow-graph?session_id=0", "/api/flow-graph", 400),
        (
            "/api/flow-graph?session_id=1&request_id=2",
            "/api/flow-graph",
            400,
        ),
        (
            "/api/flow-graph?session_id=1&limit=many",
            "/api/flow-graph",
            400,
        ),
        (
            "/api/flow-graph?session_id=1&cursor=1",
            "/api/flow-graph",
            400,
        ),
        ("/api/flow-graph?session_id=1", "/api/flow-graph", 200),
        (
            "/api/flow-graph?session_id=1&cursor=0&limit=2",
            "/api/flow-graph",
            200,
        ),
        (
            "/api/flow-graph?session_id=1&generation=gone",
            "/api/flow-graph",
            409,
        ),
        (
            "/api/flow-graph/paths?session_id=1",
            "/api/flow-graph/paths",
            400,
        ),
        (
            "/api/flow-graph/paths?session_id=1&node=0&digest=00",
            "/api/flow-graph/paths",
            400,
        ),
        (
            "/api/flow-graph/paths?session_id=1&request_id=2",
            "/api/flow-graph/paths",
            400,
        ),
        (
            "/api/flow-graph/paths?session_id=1&digest=AB",
            "/api/flow-graph/paths",
            400,
        ),
        (
            "/api/flow-graph/paths?session_id=1&node=0",
            "/api/flow-graph/paths",
            400,
        ),
        (
            "/api/flow-graph/paths?session_id=1&process_id=4&request_id=2",
            "/api/flow-graph/paths",
            200,
        ),
        (
            "/api/flow-graph/paths?session_id=1&digest=0000000000000000000000000000000000000000000000000000000000000000&limit=1",
            "/api/flow-graph/paths",
            200,
        ),
        (
            "/api/flow-graph/paths?session_id=1&generation=gone&process_id=4&request_id=2",
            "/api/flow-graph/paths",
            409,
        ),
        ("/api/request-stack?request_id=3", "/api/request-stack", 400),
        (
            "/api/request-stack?process_id=0&request_id=3",
            "/api/request-stack",
            400,
        ),
        (
            "/api/request-stack?process_id=4&request_id=3",
            "/api/request-stack",
            200,
        ),
        (
            "/api/request-stack?process_id=4&navigation_sequence=9",
            "/api/request-stack",
            200,
        ),
        (
            "/api/request-stack?process_id=4&request_id=3&navigation_sequence=9",
            "/api/request-stack",
            400,
        ),
        (
            "/api/request-stack?process_id=4&navigation_sequence=0",
            "/api/request-stack",
            400,
        ),
        (
            "/api/request-stack?process_id=4&observation_sequence=9",
            "/api/request-stack",
            200,
        ),
        (
            "/api/request-stack?process_id=4&request_id=3&observation_sequence=9",
            "/api/request-stack",
            400,
        ),
        ("/api/request-stack?process_id=4", "/api/request-stack", 400),
        ("/api/native-debugger", "/api/native-debugger", 200),
        (
            "/api/native-debugger?type=timer_observation&limit=300",
            "/api/native-debugger",
            200,
        ),
        (
            "/api/native-debugger?session_id=1&process_id=2&frame_id=9&before=0",
            "/api/native-debugger",
            200,
        ),
        (
            "/api/native-debugger?type=breakpoint",
            "/api/native-debugger",
            400,
        ),
        (
            "/api/native-debugger?session_id=1&process_id=2",
            "/api/native-debugger",
            400,
        ),
        (
            "/api/native-debugger?session_id=1&process_id=2&frame_id=0",
            "/api/native-debugger",
            400,
        ),
        (
            "/api/native-debugger?selector=%23login",
            "/api/native-debugger",
            400,
        ),
        ("/api/xrefs?kind=request&session_id=oops", "/api/xrefs", 400),
        ("/api/xrefs?kind=guess&session_id=1", "/api/xrefs", 400),
        (
            "/api/xrefs?kind=api&session_id=1&process_id=1&sequence_number=1&limit=1&offset=-1",
            "/api/xrefs",
            400,
        ),
        // A selection the store does not hold is a visible state, not an error.
        (
            "/api/xrefs?kind=api&session_id=1&process_id=1&sequence_number=999999",
            "/api/xrefs",
            200,
        ),
    ] {
        assert_contract_response(server.get(path).await, "get", route, status).await;
    }
    // A valid signed limit still clamps; malformed input must not become a 500.
    for route in ["/api/events", "/api/artifacts"] {
        assert_contract_response(
            server.get(&format!("{route}?limit=-1")).await,
            "get",
            route,
            200,
        )
        .await;
    }
    let denied = server
        .client
        .get(format!("{}/api/health", server.url))
        .header("Origin", "https://example.test")
        .send()
        .await
        .unwrap();
    assert_contract_response(denied, "get", "/api/health", 403).await;
    for path in ["/api/api-collection", "/api/local-analyst"] {
        let original: Value = server.get(path).await.json().await.unwrap();
        let (action, field) = if path.ends_with("api-collection") {
            ("replace_api_collection", "requests")
        } else {
            ("replace_local_analyst_workspace", "files")
        };
        let mut folders = original["folders"].as_array().unwrap().clone();
        let mut folder = json!({"id":2,"name":"Contract fixture","parent_id":1});
        if field == "requests" {
            folder["variables"] = json!([]);
        }
        folders.push(folder);
        let request = json!({"action":action,"expected_generation":original["generation"],
            "folders":folders,field:original[field]});
        let route = format!("{path}/actions");
        let response = server.action(&route, request.clone()).await;
        assert!(
            response.headers().get("etag").is_none(),
            "Replacement has no ETag contract"
        );
        assert_contract_response(response, "post", &route, 200).await;
        assert_contract_response(server.action(&route, request).await, "post", &route, 409).await;
    }
}
#[tokio::test]
async fn openapi_action_envelopes_and_stored_failures_are_json_errors() {
    let server = Server::start().await;
    let spec = specification();
    for (route, operations) in spec["paths"].as_object().unwrap() {
        if operations.get("post").is_none() {
            continue;
        }
        for body in ["[]", "{"] {
            let response = server
                .client
                .post(format!("{}{route}", server.url))
                .header("content-type", "application/json")
                .body(body)
                .send()
                .await
                .unwrap();
            assert_contract_response(response, "post", route, 400).await;
        }
    }
    let mut analyst = json!({"action":"run_local_analyst_script","protocol_version":2,
        "run_id":1,"script_id":1,"library_generation":0,"source":"return 1;",
        "variables":{},"evidence":{"events":[],"artifacts":[],"trace_edges":[],
            "signal_profiles":[],"vm_analysis":null,"selected_artifact":null,"summary":{}},
        "confirmed":true,"confirmed_sensitive":false});
    assert_schema(
        &spec,
        &json!({"$ref":"#/components/schemas/AnalystAction"}),
        &analyst,
        "Boolean sensitive-capture confirmation",
    );
    let analyst_schema = json!({"$ref":"#/components/schemas/AnalystAction",
        "components":spec["components"]});
    let analyst_validator = jsonschema::validator_for(&analyst_schema).unwrap();
    for invalid in [Value::Null, json!("false"), json!(0), json!({})] {
        analyst["confirmed_sensitive"] = invalid;
        assert!(analyst_validator.validate(&analyst).is_err());
        assert_contract_response(
            server
                .action("/api/local-analyst/actions", analyst.clone())
                .await,
            "post",
            "/api/local-analyst/actions",
            400,
        )
        .await;
    }
    server.file("events.jsonl", b"not-json\n");
    assert_contract_response(server.get("/api/events").await, "get", "/api/events", 200).await;
    for (file, route) in [
        ("artifacts/manifest.jsonl", "/api/artifacts"),
        ("collection.json", "/api/api-collection"),
        ("analyst.json", "/api/local-analyst"),
    ] {
        server.file(file, b"not-json\n");
        assert_contract_response(server.get(route).await, "get", route, 500).await;
    }
    for (method, path, status) in [
        (reqwest::Method::GET, "/api/missing", 404),
        (reqwest::Method::PUT, "/api/health", 405),
    ] {
        let response = server
            .client
            .request(method, format!("{}{path}", server.url))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), status);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(response.headers()["x-content-type-options"], "nosniff");
        assert_schema(
            &spec,
            &json!({"$ref":"#/components/schemas/Error"}),
            &response.json::<Value>().await.unwrap(),
            path,
        );
    }
}
#[tokio::test]
async fn openapi_request_body_deadline_is_a_documented_json_error() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let server = Server::start().await;
    let address = server.url.strip_prefix("http://").unwrap();
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    stream.write_all(format!("POST /api/capture/actions HTTP/1.1\r\nHost: {address}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{").as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut raw))
        .await
        .unwrap()
        .unwrap();
    let response = String::from_utf8(raw).unwrap();
    assert!(response.starts_with("HTTP/1.1 408 "), "{response}");
    let (_, body) = response.split_once("\r\n\r\n").unwrap();
    let value: Value = serde_json::from_str(body).unwrap();
    assert_eq!(value["error"], "The request body deadline was exceeded");
    assert_eq!(value["code"], "timeout");
    assert_eq!(value["details"], json!({"phase":"request_body"}));
    let spec = specification();
    // Every POST goes through the same bounded body reader.
    for (route, item) in spec["paths"].as_object().unwrap() {
        if let Some(operation) = item.get("post") {
            let schema = &operation["responses"]["408"]["content"]["application/json"]["schema"];
            assert!(
                schema.is_object(),
                "Missing body deadline response: {route}"
            );
            assert_schema(&spec, schema, &value, route);
        }
    }
}
#[tokio::test]
async fn incomplete_request_body_keeps_coarse_reason_and_legacy_text() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let server = Server::start().await;
    let address = server.url.strip_prefix("http://").unwrap();
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    stream.write_all(format!("POST /api/capture/actions HTTP/1.1\r\nHost: {address}\r\nContent-Length: 100\r\nConnection: close\r\n\r\n{{").as_bytes()).await.unwrap();
    stream.shutdown().await.unwrap();
    let mut raw = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut raw))
        .await
        .unwrap()
        .unwrap();
    let response = String::from_utf8(raw).unwrap();
    assert!(response.starts_with("HTTP/1.1 400 "), "{response}");
    let value: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(value["error"], "The request body exceeds its size limit");
    assert_eq!(value["code"], "invalid_request");
    assert_eq!(value["details"], json!({}));
}
#[tokio::test]
async fn streamed_request_bodies_keep_deadline_interruption_and_malformed_answers() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let server = Server::start().await;
    let address = server.url.strip_prefix("http://").unwrap();
    // These routes parse their body as it arrives instead of buffering it.
    // A late, cut off or malformed body still answers as a buffered one did,
    // and work never starts on part of a body.
    for route in [
        "/api/local-analyst/actions",
        "/api/analysis/vm/packs/apply",
        "/api/analysis/vm/packs/compare",
    ] {
        for (body, length, interrupted, status, error) in [
            (
                "{",
                100,
                false,
                408,
                "The request body deadline was exceeded",
            ),
            (
                "{",
                100,
                true,
                400,
                "The request body exceeds its size limit",
            ),
            ("{\"pack\":{} ]", 12, false, 400, ""),
            ("{\"pack\":{}}  ", 13, false, 400, ""),
        ] {
            let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
            stream.write_all(format!("POST {route} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}").as_bytes()).await.unwrap();
            if interrupted {
                stream.shutdown().await.unwrap();
            }
            let mut raw = Vec::new();
            tokio::time::timeout(Duration::from_secs(15), stream.read_to_end(&mut raw))
                .await
                .unwrap()
                .unwrap();
            let response = String::from_utf8(raw).unwrap();
            assert!(
                response.starts_with(&format!("HTTP/1.1 {status} ")),
                "{route} {body:?}: {response}"
            );
            let value: Value =
                serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
            if status == 408 {
                assert_eq!(value["code"], "timeout");
                assert_eq!(value["details"], json!({"phase":"request_body"}));
            }
            if !error.is_empty() {
                assert_eq!(value["error"], error, "{route} {body:?}");
            }
        }
    }
    // A refused or late pack body releases the comparison permit.
    let pack: Value =
        serde_json::from_str(include_str!("../../assets/anti-bot-pack-v1.json")).unwrap();
    let response = reqwest::Client::new()
        .post(format!("{}/api/analysis/vm/packs/apply", server.url))
        .json(&json!({"pack":pack,"analysis":{}}))
        .send()
        .await
        .unwrap();
    assert_ne!(response.status(), 503);
}
fn metadata_event(sequence: u64) -> Value {
    json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),"monotonic_time_ns":(sequence*1000).to_string(),"navigation_id":"1","frame_id":"1","artifact_id":"0","request_id":sequence.to_string(),"process_id":100,"thread_id":101,"tab_id":1,"category":"network","type":"request_started","payload_encoding":"hex","payload":hex::encode("GET fixture.local"),"payload_size":17,"parent_event_id":"0","browser_context_id_high":"1","browser_context_id_low":"2","initiator_request_id":0,"initiator_process_id":0,"status_code":0,"error_code":0,"resource_type":13,"flags":0,"payload_truncated":false,"encoded_data_length":"0","decoded_body_length":"0"})
}
fn jsonl(records: &[Value]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for record in records {
        serde_json::to_writer(&mut bytes, record).unwrap();
        bytes.push(b'\n');
    }
    bytes
}
async fn assert_poll_response(server: &Server, path: &str, expected: Value) {
    let response = server.get(path).await;
    assert_eq!(response.status(), 200);
    let etag = response.headers()["etag"].clone();
    assert_eq!(
        response.bytes().await.unwrap().as_ref(),
        serde_json::to_vec(&expected).unwrap()
    );
    let unchanged = server
        .client
        .get(format!("{}{path}", server.url))
        .header("If-None-Match", etag)
        .send()
        .await
        .unwrap();
    assert_eq!(unchanged.status(), 304);
    assert!(unchanged.bytes().await.unwrap().is_empty());
}
/// `older` is the byte offset of the oldest returned event when the window
/// left older events out: the `before` cursor that reads them.
fn event_response(events: &[Value], scan_end: usize, older: Option<usize>) -> Value {
    let limited = older.is_some();
    json!({
        "count": events.len(),
        "events": events,
        "network_events": events,
        "event_window": {"scope":"store", "scan_start":"0", "scan_end":scan_end.to_string(), "scan_limit":67108864, "events_limited":limited, "network_events_limited":limited, "malformed_lines":0,
            "next_before": older.map(|offset| offset.to_string())},
        "broker_connected": true,
        "capture_mode": "idle",
        "capture_state": "not_live",
        "capture_stopped": false,
        "capture_controls_available": false,
        "sequence_gaps": "0",
        "sequence_gaps_saturated": false,
        "queue_drops": "0",
        "queue_drops_saturated": false,
        "named_gaps": [],
        "broker_refusals": []
    })
}
fn window_event(sequence: u64, category: &str, kind: &str, payload: &str) -> Value {
    let mut event = metadata_event(sequence);
    event["category"] = json!(category);
    event["type"] = json!(kind);
    event["payload"] = json!(hex::encode(payload.as_bytes()));
    event["payload_size"] = json!(payload.len());
    event
}
#[tokio::test]
async fn filtered_event_pages_select_exact_records_and_reject_unknown_filters() {
    let server = Server::start().await;
    let mut events = Vec::new();
    for sequence in 1..=30u64 {
        let mut event = window_event(sequence, "vm", "wasm_dispatch_observation", "");
        if sequence % 3 == 0 {
            event = window_event(sequence, "wasm", "module_compiled", "");
        }
        event["frame_id"] = json!((sequence % 2).to_string());
        events.push(event);
    }
    let bytes = jsonl(&events);
    server.file("events.jsonl", &bytes);
    let server = &server;
    let read = |path: String| async move {
        let response = server.get(&path).await;
        let status = response.status().as_u16();
        let bytes = assert_contract_response(response, "get", "/api/events", status).await;
        (status, serde_json::from_slice::<Value>(&bytes).unwrap())
    };
    let sequences = |page: &Value| {
        page["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| {
                event["sequence_number"]
                    .as_str()
                    .unwrap()
                    .parse::<u64>()
                    .unwrap()
            })
            .collect::<Vec<_>>()
    };
    let (status, newest) =
        read("/api/events?type=wasm_dispatch_observation&frame_id=1&limit=3".into()).await;
    assert_eq!(status, 200);
    // Odd sequences are frame 1; multiples of three are module_compiled.
    assert_eq!(sequences(&newest), vec![23, 25, 29]);
    assert_eq!(
        newest["query"]["filters"],
        json!({"type":["wasm_dispatch_observation"],"frame_id":"1"})
    );
    assert_eq!(newest["query"]["direction"], "backward");
    assert_eq!(newest["query"]["limited"], true);
    assert_eq!(newest["network_events"], json!([]));
    assert_eq!(newest["event_window"]["scope"], "bounded_range");
    let before = newest["query"]["next_before"].as_str().unwrap().to_owned();
    let (_, older) = read(format!(
        "/api/events?type=wasm_dispatch_observation&frame_id=1&limit=3&before={before}"
    ))
    .await;
    assert_eq!(sequences(&older), vec![13, 17, 19]);
    let (_, forward) = read("/api/events?category=wasm&after=0&limit=4".into()).await;
    assert_eq!(sequences(&forward), vec![3, 6, 9, 12]);
    let after = forward["query"]["next_after"].as_str().unwrap().to_owned();
    let (_, rest) = read(format!("/api/events?category=wasm&after={after}&limit=100")).await;
    assert_eq!(sequences(&rest), vec![15, 18, 21, 24, 27, 30]);
    assert_eq!(rest["query"]["next_after"], bytes.len().to_string());
    assert_eq!(rest["query"]["limited"], false);
    let (_, timed) = read("/api/events?since_ns=5000&until_ns=8000".into()).await;
    assert_eq!(sequences(&timed), vec![5, 6, 7]);
    for bad in [
        "/api/events?types=gap",
        "/api/events?type=Gap",
        "/api/events?frame_id=01",
        "/api/events?after=1",
        "/api/events?after=0&before=0",
        &format!("/api/events?before={}", bytes.len() + 1),
    ] {
        let (status, error) = read(bad.to_owned()).await;
        assert_eq!(status, 400, "{bad}");
        assert_eq!(error["code"], "invalid_request", "{bad}");
    }
    // The unfiltered polling window is unchanged by the filtered path.
    let (_, window) = read("/api/events?limit=2".into()).await;
    assert!(window.get("query").is_none());
    assert_eq!(sequences(&window), vec![29, 30]);
}

#[tokio::test]
async fn get_events_returns_decoded_wasm_observations_without_a_workspace() {
    let server = Server::start().await;
    let mut dispatch = [0u8; 128];
    dispatch[0] = 2;
    dispatch[2] = 128;
    for (at, value) in [(4, 3u32), (8, 48), (12, 9), (16, 2), (20, 7), (28, 99)] {
        dispatch[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    dispatch[24] = 2;
    let mut indirect = [0u8; 128];
    indirect[0] = 2;
    indirect[2] = 128;
    for (at, value) in [(4, 4u32), (8, 64), (12, 1), (16, 13), (24, 2), (28, 1)] {
        indirect[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    indirect[32] = 3;
    let mut malformed = dispatch;
    malformed[80] = 1;
    let dispatch_hex = hex::encode(dispatch);
    let indirect_hex = hex::encode(indirect);
    let malformed_hex = hex::encode(malformed);
    let observation = |sequence, kind: &str, payload: &[u8]| {
        let mut event = metadata_event(sequence);
        event["category"] = json!("vm");
        event["type"] = json!(kind);
        event["artifact_id"] = json!("9");
        event["request_id"] = json!("0");
        event["payload"] = json!(hex::encode(payload));
        event["payload_size"] = json!(payload.len());
        event
    };
    server.file(
        "events.jsonl",
        &jsonl(&[
            observation(1, "wasm_dispatch_observation", &dispatch),
            observation(2, "wasm_indirect_observation", &indirect),
            observation(3, "wasm_dispatch_observation", &malformed),
            window_event(4, "vm", "module_compiled", ""),
        ]),
    );
    assert!(!server.root.path().join("artifacts/manifest.jsonl").exists());
    assert!(!server.root.path().join("analysis").exists());
    let response = server
        .get("/api/events?type=wasm_dispatch_observation,wasm_indirect_observation&limit=10")
        .await;
    let bytes = assert_contract_response(response, "get", "/api/events", 200).await;
    let page: Value = serde_json::from_slice(&bytes).unwrap();
    let by_sequence = |sequence: &str| {
        page["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["sequence_number"] == sequence)
            .unwrap()
            .clone()
    };
    let decoded = by_sequence("1");
    assert_eq!(decoded["payload"], dispatch_hex);
    assert_eq!(
        decoded["wasm_observation"],
        json!({"status":"decoded","function_index":3,"module_byte_offset":48,"selector":9,
            "table_count":2,"sample_index":7,"js_invocation_state":2,"js_invocation_id":99})
    );
    let named = by_sequence("2");
    assert_eq!(named["payload"], indirect_hex);
    assert_eq!(named["wasm_observation"]["resolution"], "out-of-bounds");
    assert!(named["wasm_observation"]["resolution"].is_string());
    assert_eq!(
        named["wasm_observation"],
        json!({"status":"decoded","function_index":4,"module_byte_offset":64,"table_index":1,
            "slot":13,"callee_function_index":0,"resolution":"out-of-bounds","sample_index":1,
            "js_invocation_state":3,"js_invocation_id":0})
    );
    let invalid = by_sequence("3");
    assert_eq!(invalid["payload"], malformed_hex);
    assert_eq!(invalid["wasm_observation"], json!({"status": "invalid"}));
    assert_eq!(invalid["wasm_observation"].as_object().unwrap().len(), 1);
    let window: Value = server
        .get("/api/events?limit=10")
        .await
        .json()
        .await
        .unwrap();
    let find = |sequence: &str| {
        window["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["sequence_number"] == sequence)
            .unwrap()
    };
    assert_eq!(find("2")["wasm_observation"], named["wasm_observation"]);
    assert_eq!(find("3")["wasm_observation"], json!({"status": "invalid"}));
    assert_eq!(find("3")["wasm_observation"].as_object().unwrap().len(), 1);
    assert!(find("4").get("wasm_observation").is_none());
    let response = server
        .get("/api/events/wait?type=wasm_dispatch_observation,wasm_indirect_observation&after=0&timeout_ms=1&limit=10")
        .await;
    let bytes = assert_contract_response(response, "get", "/api/events/wait", 200).await;
    let waited: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(waited["wait"]["timed_out"], false);
    let waited_event = |sequence: &str| {
        waited["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["sequence_number"] == sequence)
            .unwrap()
    };
    assert_eq!(
        waited_event("1")["wasm_observation"],
        decoded["wasm_observation"]
    );
    assert_eq!(
        waited_event("2")["wasm_observation"],
        named["wasm_observation"]
    );
    assert_eq!(
        waited_event("3")["wasm_observation"],
        json!({"status": "invalid"})
    );
    assert_eq!(
        waited_event("3")["wasm_observation"]
            .as_object()
            .unwrap()
            .len(),
        1
    );
    assert!(waited["events"].as_array().unwrap().iter().all(|event| {
        event["type"] == "wasm_dispatch_observation" || event["type"] == "wasm_indirect_observation"
    }));
    assert!(!server.root.path().join("artifacts/manifest.jsonl").exists());
    assert!(!server.root.path().join("analysis").exists());
}

#[tokio::test]
async fn get_events_decodes_js_invocations_and_names_the_armed_site_key() {
    // The session armed one site; its key is what start records carry.
    let directory = tempfile::tempdir().unwrap();
    let source = "window.hsw=function(aGh){return aGh};";
    let anchor = source.find("(aGh").unwrap() as u32;
    let units = source
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<u8>>();
    let source_sha256: [u8; 32] = Sha256::digest(&units).into();
    let file = format!(
        r#"{{"sites":[{{"anchor_offset":{anchor},"artifact_id":"3","artifact_sha256":"{}","byte_offset":{anchor},"shape":"function-entry","source_length":{},"source_sha256":"{}"}}],"version":1}}"#,
        hex::encode(Sha256::digest(source.as_bytes())),
        units.len() / 2,
        hex::encode(source_sha256)
    );
    let store = directory.path().join("js-invocation-sites-v1.json");
    std::fs::write(&store, &file).unwrap();
    std::fs::write(
        directory.path().join("js-invocation-sites-v1.labels.json"),
        json!({"version":1,"sites":[{"anchor_offset":anchor,"label":"window.hsw",
            "session_id":"1","source_sha256":hex::encode(source_sha256),
            "source_url":"https://example.test/source.js"}]})
        .to_string(),
    )
    .unwrap();
    let armed = directory.path().join("armed.json");
    std::fs::write(&armed, &file).unwrap();
    let server = Server::start_with_args(&[
        "--js-invocation-site-store".into(),
        store.display().to_string(),
        "--js-invocation-session-sites".into(),
        armed.display().to_string(),
    ])
    .await;

    let header = |p: &mut [u8; 128]| {
        p[0] = 1;
        p[2] = 128;
    };
    let mut start = [0u8; 128];
    header(&mut start);
    start[6] = 1;
    start[8..12].copy_from_slice(&17u32.to_le_bytes());
    start[12..16].copy_from_slice(&anchor.to_le_bytes());
    start[16..20].copy_from_slice(&((units.len() / 2) as u32).to_le_bytes());
    start[20..24].copy_from_slice(&12u32.to_le_bytes());
    start[28] = 3;
    start[30] = 9;
    start[32] = 3;
    start[72..104].copy_from_slice(&source_sha256);
    start[104..112].copy_from_slice(&u64::MAX.to_le_bytes());
    let mut settle = [0u8; 128];
    header(&mut settle);
    (settle[5], settle[6], settle[7]) = (1, 3, 3);
    settle[8..12].copy_from_slice(&12u32.to_le_bytes());
    settle[12..16].copy_from_slice(&3u32.to_le_bytes());
    (settle[16], settle[17]) = (1, 1);
    settle[20..24].copy_from_slice(&3u32.to_le_bytes());
    settle[24..32].copy_from_slice(&0x1234u64.to_le_bytes());
    let value_sha256 = Sha256::digest(b"tok");
    settle[32..64].copy_from_slice(&value_sha256);
    settle[64..72].copy_from_slice(&u64::MAX.to_le_bytes());
    let mut inside = [0u8; 128];
    header(&mut inside);
    inside[4] = 2;
    inside[8..12].copy_from_slice(&12u32.to_le_bytes());
    let mut unknown = [0u8; 128];
    header(&mut unknown);
    unknown[4] = 3;
    let mut reserved = start;
    reserved[120] = 1;
    let record = |sequence, kind: &str, request: &str, payload: &[u8; 128]| {
        let mut event = metadata_event(sequence);
        event["category"] = json!("vm");
        event["type"] = json!(kind);
        event["navigation_id"] = json!("0");
        event["frame_id"] = json!("6");
        event["request_id"] = json!(request);
        event["payload"] = json!(hex::encode(payload));
        event["payload_size"] = json!(128);
        event
    };
    let records = [
        record(1, "js_invocation_start", "0", &start),
        record(2, "js_invocation_request", "31", &inside),
        record(3, "js_invocation_request", "32", &unknown),
        record(4, "js_invocation_settle", "0", &settle),
        record(5, "js_invocation_start", "0", &reserved),
        window_event(6, "vm", "module_compiled", ""),
    ];
    server.file("events.jsonl", &jsonl(&records));
    // The decoder's unit tests check every field; each page puts its object
    // beside the stored payload.
    let kinds = [
        Some("start"),
        Some("request"),
        Some("request"),
        Some("settle"),
        None,
    ];
    let check = |page: &Value, label: &str| {
        let events = page["events"].as_array().unwrap();
        for (index, kind) in kinds.iter().enumerate() {
            let sequence = (index + 1).to_string();
            let event = events
                .iter()
                .find(|event| event["sequence_number"] == sequence.as_str())
                .unwrap_or_else(|| panic!("{label} {sequence}"));
            let decoded = &event["js_invocation"];
            match kind {
                Some(kind) => assert_eq!(
                    (&decoded["status"], &decoded["kind"]),
                    (&json!("decoded"), &json!(kind)),
                    "{label} {sequence}"
                ),
                None => assert_eq!(decoded, &json!({"status": "invalid"}), "{label}"),
            }
            assert_eq!(event["payload"], records[index]["payload"], "{label}");
        }
    };

    let filtered =
        "/api/events?type=js_invocation_start,js_invocation_settle,js_invocation_request&limit=10";
    let page: Value = serde_json::from_slice(
        &assert_contract_response(server.get(filtered).await, "get", "/api/events", 200).await,
    )
    .unwrap();
    assert_eq!(page["count"], 5);
    assert_eq!(page["query"]["returned"], 5);
    check(&page, "filtered");
    let waited: Value = serde_json::from_slice(
        &assert_contract_response(
            server
                .get(&format!(
                    "/api/events/wait?{}&after=0&timeout_ms=1",
                    filtered.split_once('?').unwrap().1
                ))
                .await,
            "get",
            "/api/events/wait",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(waited["wait"]["timed_out"], false);
    check(&waited, "waited");
    // The unfiltered polling window keeps its shape and adds the same objects.
    let window: Value = serde_json::from_slice(
        &assert_contract_response(
            server.get("/api/events?limit=10").await,
            "get",
            "/api/events",
            200,
        )
        .await,
    )
    .unwrap();
    assert!(window.get("query").is_none());
    assert_eq!(window["count"], 6);
    check(&window, "window");
    let other = window["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["type"] == "module_compiled")
        .unwrap();
    assert!(other.get("js_invocation").is_none());

    // A slot's label is a lookup: the armed site with the same key.
    let sites: Value = serde_json::from_slice(
        &assert_contract_response(
            server.get("/api/js-invocation-sites").await,
            "get",
            "/api/js-invocation-sites",
            200,
        )
        .await,
    )
    .unwrap();
    let started = &page["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["sequence_number"] == "1")
        .unwrap()["js_invocation"];
    let site = &sites["session"]["sites"][started["site_slot"].as_u64().unwrap() as usize];
    assert_eq!(site["source_sha256"], started["source_sha256"]);
    assert_eq!(site["anchor_offset"], started["anchor_offset"]);
    assert_eq!(site["label"], "window.hsw");
}

#[tokio::test]
async fn filtered_artifacts_select_by_kind_frame_host_and_digest() {
    let server = Server::start().await;
    let hash = |n: u64| format!("{:064x}", n);
    let records: Vec<_> = (1..=6u64)
        .map(|id| {
            json!({"protocol_version":1,"artifact_id":id.to_string(),"session_id":"1","navigation_id":"1",
                "frame_id":(id % 2).to_string(),"parent_artifact_id":"0","creator_event_id":"0",
                "kind":if id % 3 == 0 {"wasm"} else {"javascript"},
                "url":if id % 3 == 0 {format!("wasm://wasm/{id:08x}")} else {format!("https://Challenge.Example/s{id}.js")},
                "mime_type":"application/octet-stream","byte_size":id,"sha256":hash(id),"sensitive":false,
                "content_path":format!("blobs/{}.bin", hash(id))})
        })
        .collect();
    server.file("artifacts/manifest.jsonl", &jsonl(&records));
    let server = &server;
    let read = |path: &'static str| async move {
        let response = server.get(path).await;
        let status = response.status().as_u16();
        let bytes = assert_contract_response(response, "get", "/api/artifacts", status).await;
        (status, serde_json::from_slice::<Value>(&bytes).unwrap())
    };
    let ids = |page: &Value| {
        page["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|artifact| artifact["artifact_id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let (_, wasm) = read("/api/artifacts?kind=wasm").await;
    assert_eq!(ids(&wasm), vec!["3", "6"]);
    assert!(wasm["artifacts"][0].get("content_path").is_none());
    assert_eq!(wasm["query"]["filters"], json!({"kind":["wasm"]}));
    let (_, host) = read("/api/artifacts?host=challenge.example&frame_id=1").await;
    assert_eq!(ids(&host), vec!["1", "5"]);
    let (_, digest) = read(
        "/api/artifacts?sha256=0000000000000000000000000000000000000000000000000000000000000004",
    )
    .await;
    assert_eq!(ids(&digest), vec!["4"]);
    let (_, page) = read("/api/artifacts?kind=javascript&limit=2").await;
    assert_eq!(ids(&page), vec!["4", "5"]);
    assert!(page["query"]["next_before"].is_string());
    for bad in [
        "/api/artifacts?kinds=wasm",
        "/api/artifacts?sha256=ABC",
        "/api/artifacts?host=a/b",
    ] {
        assert_eq!(read(bad).await.0, 400, "{bad}");
    }
    // An unfiltered read is a cursor page as well.
    let (_, unfiltered) = read("/api/artifacts?limit=1").await;
    assert_eq!(ids(&unfiltered), vec!["6"]);
    assert_eq!(unfiltered["query"]["filters"], json!({}));
    assert!(unfiltered["query"]["next_before"].is_string());
}

#[tokio::test]
async fn session_summary_counts_frames_and_explains_gaps() {
    let server = Server::start().await;
    let mut gap = window_event(4, "vm", "gap", "native_guest_sample_limit");
    gap["frame_id"] = json!("7");
    let mut events = vec![
        window_event(1, "wasm", "module_compiled", ""),
        window_event(2, "vm", "wasm_guest_dispatch", ""),
        gap,
    ];
    events[1]["frame_id"] = json!("7");
    server.file("events.jsonl", &jsonl(&events));
    let response = server.get("/api/session/summary").await;
    let etag = response.headers()["etag"].to_str().unwrap().to_owned();
    let bytes = assert_contract_response(response, "get", "/api/session/summary", 200).await;
    let summary: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(summary["events"]["total"], "3");
    assert_eq!(summary["events"]["frames"][0]["frame_id"], "7");
    assert_eq!(summary["events"]["frames"][0]["count"], "2");
    assert_eq!(summary["events"]["sequence_gaps"], "1");
    let codes = summary["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|check| check["code"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        codes,
        vec![
            "capture_not_live",
            "wasm_without_artifacts",
            "sequence_gaps",
            "named_gap"
        ]
    );
    assert_eq!(summary["checks"][3]["reason"], "native_guest_sample_limit");
    assert!(!String::from_utf8(bytes).unwrap().contains("fixture.local"));
    let unchanged = server
        .client
        .get(format!("{}/api/session/summary", server.url))
        .header("If-None-Match", etag)
        .send()
        .await
        .unwrap();
    assert_contract_response(unchanged, "get", "/api/session/summary", 304).await;
    let bad = server.get("/api/session/summary?limit=1").await;
    assert_contract_response(bad, "get", "/api/session/summary", 400).await;
}

/// A broker_refusal as the broker stores it (protocol/broker-refusal-v1.md):
/// reason 5 (reserved) in the refused record's place, or reason 1 (protocol
/// version) on the broker's own stream.
fn refusal_event(sequence: u64, broker_stream: bool) -> Value {
    let mut payload = [0u8; 128];
    let mut put = |at: usize, size: usize, value: u64| {
        payload[at..at + size].copy_from_slice(&value.to_le_bytes()[..size]);
    };
    put(0, 2, 1);
    put(2, 2, 128);
    put(4, 2, if broker_stream { 1 } else { 5 });
    put(6, 2, if broker_stream { 2 } else { 1 });
    put(8, 2, if broker_stream { 2 } else { 3 });
    put(10, 2, 144);
    put(12, 2, 9);
    put(14, 2, 2);
    put(24, 8, 77);
    put(32, 8, sequence);
    put(40, 8, sequence * 1000);
    put(48, 4, 100);
    put(52, 4, 101);
    let mut event = metadata_event(sequence);
    for (key, value) in [
        ("type", json!("broker_refusal")),
        ("payload", json!(hex::encode(payload))),
        ("payload_size", json!(128)),
        ("tab_id", json!(0)),
        ("browser_context_id_high", json!("0")),
        ("browser_context_id_low", json!("0")),
        ("resource_type", json!(0)),
        ("request_id", json!("0")),
    ] {
        event[key] = value;
    }
    if broker_stream {
        event["process_id"] = json!(4294967295u64);
        event["thread_id"] = json!(0);
        event["sequence_number"] = json!("1");
        event["monotonic_time_ns"] = json!("77");
        event["navigation_id"] = json!("0");
        event["frame_id"] = json!("0");
    }
    event
}

// A record the broker refused leaves a broker_refusal in its place: the
// polling window, a filtered read and the summary count it by category and
// reason, decode it beside the payload, and its sequence is no gap.
#[tokio::test]
async fn broker_refusals_are_counted_decoded_and_fill_their_place() {
    let server = Server::start().await;
    let mut bad = refusal_event(3, false);
    bad["thread_id"] = json!(5);
    let events = [
        metadata_event(1),
        refusal_event(2, false),
        bad,
        metadata_event(4),
        refusal_event(9, true),
    ];
    server.file("events.jsonl", &jsonl(&events));
    let response = server.get("/api/events").await;
    let bytes = assert_contract_response(response, "get", "/api/events", 200).await;
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        body["broker_refusals"],
        json!([
            {"category": "network", "reason": "reserved", "count": "1"},
            {"category": "network", "reason": "protocol_version", "count": "1"}
        ])
    );
    assert_eq!(body["sequence_gaps"], "0");
    assert_eq!(body["queue_drops"], "0");
    assert_eq!(body["named_gaps"], json!([]));
    let decoded = &body["events"][1]["broker_refusal"];
    assert_eq!(decoded["status"], "decoded");
    assert_eq!(decoded["reason"], "reserved");
    assert_eq!(decoded["identity"], "refused");
    assert_eq!(decoded["refused"]["sequence_number"], "2");
    assert_eq!(decoded["refused"]["type"], 2);
    assert_eq!(
        body["events"][2]["broker_refusal"],
        json!({"status": "invalid"})
    );
    let broker = &body["events"][4]["broker_refusal"];
    assert_eq!(
        (&broker["identity"], &broker["reason"]),
        (&json!("broker"), &json!("protocol_version"))
    );
    assert_eq!(broker["refused"]["protocol_version"], 2);
    assert!(body["events"][0].get("broker_refusal").is_none());

    let filtered = server.get("/api/events?type=broker_refusal").await;
    let bytes = assert_contract_response(filtered, "get", "/api/events", 200).await;
    let filtered: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(filtered["count"], 3);
    // A filtered read tallies in its scan order, newest first.
    let mut pairs = filtered["broker_refusals"].as_array().unwrap().clone();
    pairs.reverse();
    assert_eq!(Value::Array(pairs), body["broker_refusals"]);
    assert_eq!(
        filtered["events"][0]["broker_refusal"]["reason"],
        "reserved"
    );

    let response = server.get("/api/session/summary").await;
    let bytes = assert_contract_response(response, "get", "/api/session/summary", 200).await;
    let summary: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        summary["events"]["broker_refusals"],
        body["broker_refusals"]
    );
    let refusals: Vec<_> = summary["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|check| check["code"] == "broker_refusal")
        .collect();
    assert_eq!(refusals.len(), 2);
    assert_eq!(refusals[0]["severity"], "error");
    assert_eq!(refusals[0]["reason"], "reserved");
    assert_eq!(refusals[0]["count"], "1");
    assert_eq!(
        refusals[0]["message"],
        "The broker refused 1 network record at validation (reserved bytes that are not zero); only a broker_refusal record stands in for each."
    );
    assert!(
        summary["checks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|check| check["code"] != "sequence_gaps")
    );
}

// The summary counts the whole store from its indexes, says how far they
// have read while they catch up, and is tagged by its own bytes, so an answer
// read mid-store never revalidates as the complete one.
#[tokio::test]
async fn session_summary_counts_a_long_store_whole_and_is_tagged_by_its_bytes() {
    let server = Server::start().await;
    let summary = |tag: Option<String>| {
        let request = server
            .client
            .get(format!("{}/api/session/summary", server.url))
            .timeout(Duration::from_secs(120));
        async move {
            let response = match tag {
                Some(tag) => request.header("If-None-Match", tag),
                None => request,
            }
            .send()
            .await
            .unwrap();
            let status = response.status().as_u16();
            let tag = response
                .headers()
                .get("etag")
                .map(|tag| tag.to_str().unwrap().to_owned());
            let bytes =
                assert_contract_response(response, "get", "/api/session/summary", status).await;
            let body = (status == 200).then(|| serde_json::from_slice::<Value>(&bytes).unwrap());
            (status, tag, body)
        }
    };
    // Every reader skips blank lines without parsing them, so blank lines
    // under the 4 KiB record limit stand in for a large store cheaply.
    const MIB: usize = 1024 * 1024;
    let blank = |mebibytes: usize, store: &mut Vec<u8>| {
        let mut line = vec![b' '; 4000];
        line.push(b'\n');
        for _ in 0..(mebibytes * MIB).div_ceil(line.len()) {
            store.extend_from_slice(&line);
        }
    };
    // The first record lies more than 64 MiB before the store's end, where
    // a summary of the newest bytes never looked.
    let mut store = Vec::with_capacity(66 * MIB);
    store.extend_from_slice(&jsonl(&[window_event(1, "wasm", "module_compiled", "")]));
    blank(65, &mut store);
    store.extend_from_slice(&jsonl(&[window_event(2, "canvas", "api_call", "")]));
    server.file("events.jsonl", &store);
    drop(store);
    // The indexes read a long store in steps; each answer says how far.
    let mut answers = Vec::new();
    let complete = loop {
        let (status, tag, body) = summary(None).await;
        assert_eq!(status, 200);
        let (tag, body) = (tag.expect("every answer is tagged"), body.unwrap());
        let done =
            body["events"]["scope"] == "store" && body["response_bodies"]["complete"] == true;
        answers.push((tag.clone(), body.clone()));
        if done {
            break (tag, body);
        }
        assert!(
            answers.len() < 240,
            "the summary never covered the whole store"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    let (complete, body) = complete;
    assert_eq!(body["events"]["total"], "2");
    assert_eq!(body["events"]["scan_end"], body["events"]["store_end"]);
    assert!(
        body["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|check| check["code"] == "wasm_without_artifacts"),
        "{body}"
    );
    // An answer read mid-store never revalidates as the complete one.
    for (tag, partial) in &answers {
        if partial != &body {
            assert_ne!(tag, &complete);
            let (status, again, _) = summary(Some(tag.clone())).await;
            assert_eq!((status, again.as_ref()), (200, Some(&complete)));
        }
    }
    let (status, tag, _) = summary(Some(complete.clone())).await;
    assert_eq!((status, tag), (304, Some(complete)));
    // A first line longer than any record stops both indexes there: the
    // summary says what it cannot read rather than failing.
    let mut store = Vec::with_capacity(132 * MIB);
    store.resize(65 * MIB, b'x');
    store.push(b'\n');
    blank(65, &mut store);
    store.extend_from_slice(&jsonl(&[window_event(1, "wasm", "module_compiled", "")]));
    server.file("events.jsonl", &store);
    drop(store);
    let (status, tag, body) = summary(None).await;
    let body = body.unwrap();
    assert_eq!(status, 200);
    assert!(tag.is_some());
    assert_eq!(body["events"]["scope"], "stopped");
    assert_eq!(body["events"]["total"], "0");
    let unreadable = body["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["code"] == "events_unreadable")
        .unwrap_or_else(|| panic!("{body}"));
    assert_eq!(unreadable["severity"], "error");
    let bodies = &body["response_bodies"];
    assert_eq!(bodies["available"], false);
    assert!(
        bodies["reason"].as_str().unwrap().contains("oversized"),
        "{bodies}"
    );
}

#[tokio::test]
async fn session_summary_counts_every_capture_refusal_by_reason() {
    let server = Server::start().await;
    let binary = |sequence, kind: &str, edit: &dyn Fn(&mut [u8; 128])| {
        let mut payload = [0u8; 128];
        payload[0] = 1;
        payload[2] = 128;
        edit(&mut payload);
        let mut event = window_event(sequence, "network", kind, "");
        event["payload"] = json!(hex::encode(payload));
        event["payload_size"] = json!(128);
        event
    };
    let events = vec![
        window_event(
            1,
            "artifact",
            "artifact_capture_failed",
            "active_memory_limit",
        ),
        window_event(
            2,
            "artifact",
            "artifact_capture_failed",
            "active_memory_limit",
        ),
        window_event(3, "artifact", "artifact_capture_failed", "body_too_large"),
        window_event(4, "artifact", "artifact_capture_failed", "Not A Reason"),
        binary(5, "request_body", &|p| p[5] = 10),
        binary(6, "request_body", &|p| p[5] = 4),
        binary(7, "request_target", &|p| {
            p[0] = 2;
            p[9] = 4;
        }),
        binary(8, "request_target", &|p| p[9] = 4),
        binary(9, "response_body", &|p| p[4] = 12),
        binary(10, "response_body", &|p| p[4] = 12),
        binary(11, "response_body", &|p| p[4] = 1),
    ];
    server.file("events.jsonl", &jsonl(&events));
    let response = server.get("/api/session/summary").await;
    let bytes = assert_contract_response(response, "get", "/api/session/summary", 200).await;
    let summary: Value = serde_json::from_slice(&bytes).unwrap();
    let found = |code: &str, reason: &str| {
        summary["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|check| check["code"] == code && check["reason"] == reason)
            .map(|check| check["count"].as_str().unwrap().to_owned())
    };
    assert_eq!(
        found("artifact_capture_failed", "active_memory_limit").as_deref(),
        Some("2")
    );
    assert_eq!(
        found("artifact_capture_failed", "body_too_large").as_deref(),
        Some("1")
    );
    assert_eq!(
        found("artifact_capture_failed", "unrecognized").as_deref(),
        Some("1")
    );
    assert_eq!(
        found(
            "request_content_not_retained",
            "not_captured_session_budget"
        )
        .as_deref(),
        Some("1")
    );
    // A version 1 target has no retention byte, so it is not counted.
    assert_eq!(
        found(
            "request_content_not_retained",
            "not_retained_session_budget"
        )
        .as_deref(),
        Some("1")
    );
    // Response body budget exhaustion is counted under its own category.
    let response = summary["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["category"] == "response_body")
        .unwrap();
    assert_eq!(response["reason"], "not_captured_session_budget");
    assert_eq!(response["count"], "2");
    // An older browser's budget: named as such, with no control to raise.
    let message = response["message"].as_str().unwrap();
    assert!(
        message.contains("a limit of the browser that recorded this session"),
        "{message}"
    );
    assert!(
        !message.contains("REB_") && !message.contains("Raise"),
        "{message}"
    );
    assert!(response.get("budget_mib").is_none());
    assert_eq!(
        summary["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|check| check["code"] == "request_content_not_retained")
            .count(),
        3
    );
}

#[tokio::test]
async fn event_waits_return_new_matches_or_time_out() {
    let server = Server::start().await;
    let events = vec![window_event(1, "wasm", "module_compiled", "")];
    server.file("events.jsonl", &jsonl(&events));
    let started = Instant::now();
    let response = server
        .get("/api/events/wait?type=module_compiled&timeout_ms=300")
        .await;
    let bytes = assert_contract_response(response, "get", "/api/events/wait", 200).await;
    let timed_out: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert_eq!(timed_out["wait"]["timed_out"], true);
    assert_eq!(timed_out["count"], 0);
    let cursor = timed_out["query"]["next_after"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(cursor, jsonl(&events).len().to_string());
    let path = server.root.path().join("events.jsonl");
    let writer = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        let mut more = jsonl(&[
            window_event(2, "canvas", "api_call", ""),
            window_event(3, "wasm", "module_compiled", ""),
        ]);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.append(&mut more);
        std::fs::write(&path, bytes).unwrap();
    });
    let response = server
        .get(&format!(
            "/api/events/wait?type=module_compiled&after={cursor}&timeout_ms=10000"
        ))
        .await;
    let bytes = assert_contract_response(response, "get", "/api/events/wait", 200).await;
    writer.await.unwrap();
    let found: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(found["wait"]["timed_out"], false);
    assert_eq!(found["events"][0]["sequence_number"], "3");
    assert_eq!(found["event_window"]["scan_start"], cursor);
    let replay: Value = server
        .get("/api/events/wait?type=module_compiled&after=0&timeout_ms=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(replay["count"], 2);
    for bad in [
        "/api/events/wait?timeout_ms=0",
        "/api/events/wait?timeout_ms=60001",
        "/api/events/wait?before=0",
        "/api/events/wait?wait=1",
    ] {
        let response = server.get(bad).await;
        assert_contract_response(response, "get", "/api/events/wait", 400).await;
    }
}

#[tokio::test]
async fn evidence_polling_preserves_bytes_windows_and_file_changes() {
    let server = Server::start().await;
    assert_poll_response(&server, "/api/events", event_response(&[], 0, None)).await;
    let mut events: Vec<_> = (1..=5001).map(metadata_event).collect();
    server.file("events.jsonl", &jsonl(&events));
    assert_poll_response(
        &server,
        "/api/events?limit=2",
        event_response(
            &events[4999..],
            jsonl(&events).len(),
            Some(jsonl(&events[..4999]).len()),
        ),
    )
    .await;
    assert_poll_response(
        &server,
        "/api/events?limit=9999",
        event_response(
            &events[1..],
            jsonl(&events).len(),
            Some(jsonl(&events[..1]).len()),
        ),
    )
    .await;
    let response = server.get("/api/events?limit=2").await;
    let previous_etag = response.headers()["etag"].clone();
    drop(response);
    // Once the event index has caught up, the window ends where it does, at
    // the last complete line: a final record without its newline is a record
    // still being written, as it is to the request list. The answer is then
    // the same bytes, and its tag, the digest of those bytes, is unchanged.
    events.push(metadata_event(5002));
    let append = |bytes: &[u8]| {
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(server.root.path().join("events.jsonl"))
            .unwrap()
            .write_all(bytes)
            .unwrap();
    };
    append(&serde_json::to_vec(events.last().unwrap()).unwrap());
    let response = server
        .client
        .get(format!("{}/api/events?limit=2", server.url))
        .header("If-None-Match", previous_etag.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 304);
    assert_eq!(response.headers()["etag"], previous_etag);
    let response = server.get("/api/events?limit=2").await;
    assert_eq!(response.headers()["etag"], previous_etag);
    assert_eq!(
        response.bytes().await.unwrap().as_ref(),
        serde_json::to_vec(&event_response(
            &events[4999..5001],
            jsonl(&events[..5001]).len(),
            Some(jsonl(&events[..4999]).len())
        ))
        .unwrap()
    );
    // The newline completes the record, which changes the answer and its tag.
    append(b"\n");
    assert_poll_response(
        &server,
        "/api/events?limit=2",
        event_response(
            &events[5000..],
            jsonl(&events).len(),
            Some(jsonl(&events[..5000]).len()),
        ),
    )
    .await;
    server.file("rotated.jsonl", &jsonl(&[metadata_event(9000)]));
    std::fs::rename(
        server.root.path().join("rotated.jsonl"),
        server.root.path().join("events.jsonl"),
    )
    .unwrap();
    assert_poll_response(
        &server,
        "/api/events",
        event_response(
            &[metadata_event(9000)],
            jsonl(&[metadata_event(9000)]).len(),
            None,
        ),
    )
    .await;
    server.file("events.jsonl", b"");
    assert_poll_response(&server, "/api/events", event_response(&[], 0, None)).await;
    // One damaged line is skipped and counted, so it cannot fail every poll.
    let mut invalid = metadata_event(1);
    invalid["payload"] = json!("not-hex");
    for bad in [
        b"not-json\n".to_vec(),
        b"[]\n".to_vec(),
        vec![b'x'; 4097],
        jsonl(&[invalid]),
    ] {
        server.file("events.jsonl", &bad);
        let response = server.get("/api/events").await;
        assert_eq!(response.status(), 200);
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["count"], 0);
        assert_eq!(body["event_window"]["malformed_lines"], 1);
    }
    server.file("events.jsonl", &jsonl(&[metadata_event(2)]));
    assert_poll_response(
        &server,
        "/api/events",
        event_response(
            &[metadata_event(2)],
            jsonl(&[metadata_event(2)]).len(),
            None,
        ),
    )
    .await;
    #[cfg(unix)]
    {
        std::fs::remove_file(server.root.path().join("events.jsonl")).unwrap();
        std::os::unix::fs::symlink(
            server.root.path().join("endpoint"),
            server.root.path().join("events.jsonl"),
        )
        .unwrap();
        assert_eq!(server.get("/api/events").await.status(), 500);
    }
}
#[tokio::test]
async fn capped_event_window_keeps_network_events_and_capture_totals() {
    let server = Server::start().await;
    let mut canvas_flood = Vec::new();
    for (sequence, kind) in [
        (1, "request_initiated"),
        (2, "request_started"),
        (3, "response_started"),
        (4, "request_completed"),
    ] {
        canvas_flood.push(window_event(sequence, "network", kind, "GET fixture.local"));
    }
    canvas_flood.push(window_event(285, "webgl", "gap", "280"));
    for sequence in 286..=5286 {
        canvas_flood.push(window_event(sequence, "canvas", "api_call", "fillRect"));
    }
    assert!(canvas_flood.len() > 5000);
    server.file("events.jsonl", &jsonl(&canvas_flood));
    let response = server.get("/api/events?limit=5000").await;
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["count"], 5000);
    assert_eq!(body["sequence_gaps"], "280");
    assert_eq!(body["sequence_gaps_saturated"], false);
    assert_eq!(body["queue_drops"], "280");
    assert_eq!(body["queue_drops_saturated"], false);
    let events = body["events"].as_array().unwrap();
    assert_eq!(events.len(), 5000);
    assert_eq!(events[0]["sequence_number"], "287");
    assert_eq!(events.last().unwrap()["sequence_number"], "5286");
    assert!(events.iter().all(|event| event["category"] == "canvas"));
    let network = body["network_events"].as_array().unwrap();
    assert_eq!(network.len(), 4);
    assert_eq!(network[0]["type"], "request_initiated");
    assert_eq!(network[3]["type"], "request_completed");
    assert_eq!(body["event_window"]["scope"], "store");
    assert_eq!(body["event_window"]["events_limited"], true);
    assert_eq!(body["event_window"]["network_events_limited"], false);

    // A capped window full of non-canvas rows still drops the early gap record.
    // The capture-wide counters must not fall back to that truncated window.
    let mut webgl_flood = vec![
        window_event(1, "webgl", "api_call", "draw"),
        window_event(282, "webgl", "gap", "280"),
    ];
    for sequence in 283..=5282 {
        webgl_flood.push(window_event(sequence, "webgl", "api_call", "draw"));
    }
    server.file("events.jsonl", &jsonl(&webgl_flood));
    let response = server.get("/api/events?limit=5000").await;
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["count"], 5000);
    assert_eq!(body["sequence_gaps"], "280");
    assert_eq!(body["queue_drops"], "280");
    let events = body["events"].as_array().unwrap();
    assert!(events.iter().all(|event| event["type"] != "gap"));
    assert!(events.iter().all(|event| event["sequence_number"] != "1"));
    assert_eq!(events[0]["sequence_number"], "283");
    assert_eq!(events.last().unwrap()["sequence_number"], "5282");
    assert_eq!(body["named_gaps"], json!([]));

    // Named vm reasons are bounded-capture limits from a live Wasm page. They
    // keep their documented queue_drops weight and are listed beside it, so a
    // reader can tell sampling budgets from queue loss in the same scope.
    let mut budgets = vec![
        window_event(1, "vm", "gap", "native_wasm_dispatch_budget_incomplete"),
        window_event(2, "vm", "gap", "native_wasm_indirect_budget_incomplete"),
    ];
    for sequence in 3..=5002 {
        budgets.push(window_event(sequence, "canvas", "api_call", "fillRect"));
    }
    server.file("events.jsonl", &jsonl(&budgets));
    let response = server.get("/api/events?limit=5000").await;
    let body: Value = serde_json::from_slice(
        &assert_contract_response(response, "get", "/api/events", 200).await,
    )
    .unwrap();
    assert_eq!(body["sequence_gaps"], "0");
    assert_eq!(body["queue_drops"], "2");
    assert!(
        body["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|event| event["type"] != "gap"),
        "both markers left the general window but stay in the scoped list"
    );
    assert_eq!(
        body["named_gaps"],
        json!([
            {"category":"vm","reason":"native_wasm_dispatch_budget_incomplete","count":"1"},
            {"category":"vm","reason":"native_wasm_indirect_budget_incomplete","count":"1"}
        ])
    );
}
#[tokio::test]
async fn artifact_polling_preserves_public_fields_and_validation() {
    let server = Server::start().await;
    // Records in [start, end) of a store `store_end` bytes long, read backward.
    let response = |artifacts: &[Value],
                    limit: usize,
                    start: usize,
                    end: usize,
                    store_end: usize| {
        json!({"count":artifacts.len(),"artifacts":artifacts,"artifact_receiver_configured":false,"artifact_receiver_connected":false,
            "query":{"direction":"backward","limit":limit,"returned":artifacts.len(),"store_end":store_end.to_string(),
                "next_after":end.to_string(),"next_before":(start > 0).then(|| start.to_string()),
                "limited":artifacts.len() == limit,"budget_exhausted":false,"filters":{},
                "scope":if start == 0 && end == store_end {"store"} else {"bounded_range"},
                "scan_start":start.to_string(),"scan_end":end.to_string()}})
    };
    assert_poll_response(&server, "/api/artifacts", response(&[], 500, 0, 0, 0)).await;
    let hash = "a".repeat(64);
    let records: Vec<_> = (1..=5001).map(|id| {
        let mut record = json!({"protocol_version":1,"artifact_id":id.to_string(),"session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"javascript","url":format!("http://fixture.local/script-{id}.js"),"mime_type":"text/javascript","byte_size":1024,"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin"),"fixture_private_field":"must-not-be-disclosed"});
        if id % 2 == 0 {
            record["execution_context_id"] = json!("7");
            record["capture_origin"] = json!("dynamic_javascript");
        }
        record
    }).collect();
    let expected: Vec<_> = records
        .iter()
        .cloned()
        .map(|mut record| {
            let object = record.as_object_mut().unwrap();
            object.remove("content_path");
            object.remove("fixture_private_field");
            object.entry("execution_context_id").or_insert(json!("0"));
            object.entry("capture_origin").or_insert(json!("unknown"));
            record
        })
        .collect();
    server.file("artifacts/manifest.jsonl", &jsonl(&records));
    let offset = |count: usize| jsonl(&records[..count]).len();
    let end = offset(records.len());
    assert_poll_response(
        &server,
        "/api/artifacts?limit=2",
        response(&expected[4999..], 2, offset(4999), end, end),
    )
    .await;
    assert_poll_response(
        &server,
        "/api/artifacts?limit=9999",
        response(&expected[1..], 5000, offset(1), end, end),
    )
    .await;
    // The unfiltered read was a window: the newest 500 by default and 5,000
    // at most, with no cursor to the rest. Its next_before now pages the
    // whole manifest, oldest record included.
    let mut path = "/api/artifacts".to_owned();
    let mut pages = Vec::new();
    loop {
        let response = server.get(&path).await;
        let bytes = assert_contract_response(response, "get", "/api/artifacts", 200).await;
        let page: Value = serde_json::from_slice(&bytes).unwrap();
        pages.push(page["artifacts"].as_array().unwrap().clone());
        match page["query"]["next_before"].as_str() {
            Some(before) => path = format!("/api/artifacts?before={before}"),
            None => break,
        }
    }
    assert_eq!(pages.len(), 11);
    assert!(pages[..10].iter().all(|page| page.len() == 500));
    assert_eq!(
        pages.into_iter().rev().flatten().collect::<Vec<_>>(),
        expected
    );
    server.file(
        "artifacts/manifest.jsonl",
        &jsonl(&[records[0].clone(), records[0].clone()]),
    );
    assert_eq!(server.get("/api/artifacts").await.status(), 500);
    for bad in [
        b"not-json\n".to_vec(),
        b"[]\n".to_vec(),
        [vec![b'x'; 8193], b"\n".to_vec()].concat(),
    ] {
        server.file("artifacts/manifest.jsonl", &bad);
        assert_eq!(server.get("/api/artifacts").await.status(), 500);
    }
    // A last record without its newline is still being written and is left
    // for a later read, as every cursor read of the manifest leaves it.
    let mut pending = jsonl(&records[..1]);
    pending.extend_from_slice(&jsonl(&records[1..2])[..100]);
    server.file("artifacts/manifest.jsonl", &pending);
    let first = offset(1);
    assert_poll_response(
        &server,
        "/api/artifacts",
        response(&expected[..1], 500, 0, first, pending.len()),
    )
    .await;
    let mut invalid = records[0].clone();
    invalid["sensitive"] = json!(true);
    server.file("artifacts/manifest.jsonl", &jsonl(&[invalid]));
    assert_eq!(server.get("/api/artifacts").await.status(), 500);
    server.file("artifacts/manifest.jsonl", b"");
    assert_poll_response(&server, "/api/artifacts", response(&[], 500, 0, 0, 0)).await;
}
#[tokio::test]
async fn locality_static_allowlist_and_malformed_actions() {
    let server = Server::start().await;
    assert_eq!(server.get("/api/health").await.status(), 200);
    assert_eq!(
        server
            .client
            .get(format!("{}/api/health", server.url))
            .header("Host", "example.test:7319")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        server
            .client
            .get(format!("{}/api/health", server.url))
            .header("Origin", "https://example.test")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        server
            .client
            .get(format!("{}/api/health", server.url))
            .header("Sec-Fetch-Site", "cross-site")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    for path in [
        "/server.py",
        "/Cargo.toml",
        "/analyst_runner_node.js",
        "/../origin-trace-backend/Cargo.toml",
        "/api/events?limit=oops",
    ] {
        assert!(
            !server.get(path).await.status().is_success(),
            "Unexpectedly accepted {path}"
        );
    }
    assert_eq!(server.get("/index.html").await.status(), 200);
    let layout = server.get("/pane_layout.js").await;
    assert_eq!(layout.status(), 200);
    assert!(
        layout.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/javascript")
    );
    assert!(
        layout
            .text()
            .await
            .unwrap()
            .contains("function initializePaneLayout")
    );
    assert_eq!(
        server
            .action("/api/debugger/actions", json!({"action":"unknown"}))
            .await
            .status(),
        410
    );
    assert_eq!(
        server
            .action("/api/debugger/actions", json!({"action":"pause"}))
            .await
            .status(),
        410
    );
    assert_eq!(
        server
            .client
            .post(format!("{}/api/capture/actions", server.url))
            .header("Content-Type", "application/json")
            .body("[]")
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
}
#[tokio::test]
async fn durable_workspace_conflict_and_private_permissions() {
    let server = Server::start().await;
    let initial: Value = server
        .get("/api/api-collection")
        .await
        .json()
        .await
        .unwrap();
    let body = json!({"action":"replace_api_collection","expected_generation":initial["generation"],"folders":[{"id":1,"name":"API Collection","parent_id":null,"variables":[]},{"id":2,"name":"Fixture folder","parent_id":1,"variables":[]}],"requests":[]});
    assert_eq!(
        server
            .action("/api/api-collection/actions", body.clone())
            .await
            .status(),
        200
    );
    let conflict = server.action("/api/api-collection/actions", body).await;
    assert_eq!(conflict.status(), 409);
    let conflict: Value = conflict.json().await.unwrap();
    assert_eq!(
        conflict["error"],
        "API Collection changed in another window; refresh before saving"
    );
    assert_eq!(conflict["code"], "stale_generation");
    assert_eq!(
        conflict["details"],
        json!({"expected_generation":0,"current_generation":1})
    );
    assert_schema(
        &specification(),
        &json!({"$ref":"#/components/schemas/Error"}),
        &conflict,
        "stale generation",
    );
    let persisted: Value =
        serde_json::from_slice(&std::fs::read(server.root.path().join("collection.json")).unwrap())
            .unwrap();
    assert_eq!(persisted["generation"], 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(server.root.path().join("collection.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    let response = server.get("/api/api-collection").await;
    let etag = response.headers()["etag"].clone();
    assert_eq!(
        server
            .client
            .get(format!("{}/api/api-collection", server.url))
            .header("If-None-Match", etag)
            .send()
            .await
            .unwrap()
            .status(),
        304
    );
}
#[tokio::test]
async fn verified_range_from_large_artifact_and_corruption_rejection() {
    let server = Server::start().await;
    let bytes = vec![b'x'; 20 * 1024 * 1024];
    let hash = hex::encode(Sha256::digest(&bytes));
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"javascript","url":"https://example.test/source.js","mime_type":"text/javascript","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    let response = server
        .get("/api/artifacts/1/content?offset=16777216&limit=16")
        .await;
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["x-artifact-truncated"], "true");
    assert_eq!(
        response.headers()["content-disposition"],
        "attachment; filename=\"artifact-1.bin\""
    );
    assert_eq!(
        assert_contract_response(response, "get", "/api/artifacts/{artifact_id}/content", 200)
            .await,
        &bytes[..16]
    );
    // The whole 20 MiB artifact in one verified response.
    let response = server
        .get(&format!("/api/artifacts/1/content?limit={}", bytes.len()))
        .await;
    assert_eq!(response.headers()["x-artifact-truncated"], "false");
    assert_eq!(
        response.headers()["x-artifact-total-bytes"],
        bytes.len().to_string()
    );
    assert!(
        assert_contract_response(response, "get", "/api/artifacts/{artifact_id}/content", 200)
            .await
            == bytes
    );
    let response = server
        .get("/api/artifacts/1/content?offset=16777216&limit=9223372036854775807")
        .await;
    assert_eq!(
        assert_contract_response(response, "get", "/api/artifacts/{artifact_id}/content", 200)
            .await
            .len(),
        bytes.len() - 16777216
    );
    // Search reads the whole 20 MiB file and counts every match exactly; a
    // page near the end reads only that file again.
    let search = |query: String| {
        let server = &server;
        async move {
            let response = server.get(&format!("/api/artifacts/search?{query}")).await;
            let bytes =
                assert_contract_response(response, "get", "/api/artifacts/search", 200).await;
            serde_json::from_slice::<Value>(&bytes).unwrap()
        }
    };
    let counted = search("q=xxxxxxxx&limit=1".into()).await;
    let total = bytes.len() as u64 / 8;
    assert_eq!(counted["total_matches"], total);
    assert_eq!(counted["next_offset"], 1);
    assert_eq!(counted["coverage"]["bytes_searched"], bytes.len());
    let last = search(format!("q=xxxxxxxx&offset={}", total - 1)).await;
    assert_eq!(last["matches"][0]["byte_offset"], bytes.len() - 8);
    assert_eq!(last["matches"][0]["utf16_column"], bytes.len() - 7);
    assert_eq!(last["matches"][0]["clipped_before"], true);
    assert!(last["next_offset"].is_null());
    let response = server
        .get(&format!("/api/artifacts/1/content?offset={}", bytes.len()))
        .await;
    assert_eq!(response.headers()["x-artifact-truncated"], "false");
    assert!(
        assert_contract_response(response, "get", "/api/artifacts/{artifact_id}/content", 200)
            .await
            .is_empty()
    );
    for query in [
        "offset=-1",
        "offset=oops",
        "offset=20971521",
        "offset=1&offset=2",
        "limit=oops",
    ] {
        assert_contract_response(
            server
                .get(&format!("/api/artifacts/1/content?{query}"))
                .await,
            "get",
            "/api/artifacts/{artifact_id}/content",
            400,
        )
        .await;
    }
    let mut corrupt = bytes;
    corrupt[0] = b'y';
    server.file(&format!("artifacts/blobs/{hash}.bin"), &corrupt);
    assert_contract_response(
        server
            .get("/api/artifacts/1/content?offset=16777216&limit=16")
            .await,
        "get",
        "/api/artifacts/{artifact_id}/content",
        500,
    )
    .await;
}
#[tokio::test]
async fn cached_artifact_content_revalidates_complete_manifest_and_selection() {
    let server = Server::start().await;
    let first = put_source_facts_artifact(&server, b"first", "javascript");
    for _ in 0..2 {
        let response = server.get("/api/artifacts/7/content").await;
        assert_eq!(response.status(), 200);
        assert_eq!(response.bytes().await.unwrap().as_ref(), b"first");
    }
    // A replacement manifest and blob must update the same selected public ID.
    let second = put_source_facts_artifact(&server, b"other", "javascript");
    let response = server.get("/api/artifacts/7/content").await;
    assert_eq!(response.status(), 200);
    assert_eq!(response.bytes().await.unwrap().as_ref(), b"other");
    // An unrelated duplicate after the selected row still invalidates the lookup.
    let mut unrelated = first.clone();
    unrelated["artifact_id"] = json!("8");
    server.file(
        "artifacts/manifest.jsonl",
        format!("{second}\n{unrelated}\n{unrelated}\n").as_bytes(),
    );
    assert_eq!(server.get("/api/artifacts/7/content").await.status(), 500);
    server.file(
        "artifacts/manifest.jsonl",
        format!("{second}\n{{").as_bytes(),
    );
    assert_eq!(server.get("/api/artifacts/7/content").await.status(), 500);
    server.file("artifacts/manifest.jsonl", format!("{second}\n").as_bytes());
    assert_eq!(server.get("/api/artifacts/7/content").await.status(), 200);
}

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

fn vm_artifact(root: &Path, source: &[u8], frame: &str) -> Value {
    let hash = hex::encode(Sha256::digest(source));
    std::fs::create_dir_all(root.join("blobs")).unwrap();
    std::fs::write(root.join(format!("blobs/{hash}.bin")), source).unwrap();
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"2","frame_id":frame,"parent_artifact_id":"0","creator_event_id":"0","kind":"javascript","url":"https://synthetic.test/source.js","mime_type":"text/javascript","byte_size":source.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    std::fs::write(
        root.join("manifest.jsonl"),
        jsonl(std::slice::from_ref(&artifact)),
    )
    .unwrap();
    artifact
}
fn vm_event(category: &str, sequence: u64, process: u32, artifact: &str) -> Value {
    let mut event = metadata_event(sequence);
    event["navigation_id"] = json!("2");
    event["frame_id"] = json!("3");
    event["artifact_id"] = json!(artifact);
    event["process_id"] = json!(process);
    event["category"] = json!(category);
    event["type"] = json!(if category == "network" {
        "request_started"
    } else {
        "api_call"
    });
    event
}
fn assert_vm_document(document: &Value) {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-analysis-v1.schema.json"
    ))
    .unwrap();
    jsonschema::validator_for(&schema)
        .unwrap()
        .validate(document)
        .unwrap();
    let spec = specification();
    assert_schema(
        &spec,
        &spec["components"]["schemas"]["VmAnalysis"],
        document,
        "VM analysis",
    );
    let mut original = document.clone();
    let digest = original
        .as_object_mut()
        .unwrap()
        .remove("document_digest")
        .unwrap();
    assert_eq!(
        digest,
        hex::encode(Sha256::digest(
            origin_trace_backend::vm::canonical(&original).unwrap()
        ))
    );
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
        assert_eq!(document["producer"]["version"], "1.15.0");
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
async fn vm_opcode_workspace_has_etag_and_failure_isolated_from_vm_analysis() {
    let server = Server::start().await;
    let response = server.get("/api/analysis/vm/opcodes").await;
    assert_eq!(response.status(), 200);
    let etag = response.headers()["etag"].clone();
    let workspace: Value = response.json().await.unwrap();
    assert_eq!(workspace["document_kind"], "vm-opcode-workspace");
    assert_eq!(workspace["summary"]["workspace_count"], 0);
    assert_eq!(
        server
            .client
            .get(format!("{}/api/analysis/vm/opcodes", server.url))
            .header("If-None-Match", etag)
            .send()
            .await
            .unwrap()
            .status(),
        304
    );

    let blocked = Server::start().await;
    std::fs::create_dir_all(
        blocked
            .root
            .path()
            .join("artifacts/analysis/vm-opcode-workspace-v2.json"),
    )
    .unwrap();
    assert_eq!(blocked.get("/api/analysis/vm").await.status(), 200);
    assert_eq!(blocked.get("/api/analysis/vm/opcodes").await.status(), 500);
}
#[tokio::test]
async fn vm_ranked_static_candidate_workspace_roundtrips_http_and_schema() {
    let server = Server::start().await;
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../tools/fixtures/vm-dynamic-debug/wasm-ranked-dispatch.json"
    ))
    .unwrap();
    let bytes = hex::decode(fixture["module_hex"].as_str().unwrap()).unwrap();
    wasmparser::Validator::new().validate_all(&bytes).unwrap();
    let root = server.root.path().join("artifacts");
    let mut artifact = vm_artifact(&root, &bytes, "3");
    artifact["kind"] = json!("wasm");
    artifact["mime_type"] = json!("application/wasm");
    artifact["url"] = json!("fixture://owned-ranked-dispatch/module");
    server.file("artifacts/manifest.jsonl", &jsonl(&[artifact]));
    let analysis: Value = serde_json::from_slice(
        &assert_contract_response(
            server.get("/api/analysis/vm").await,
            "get",
            "/api/analysis/vm",
            200,
        )
        .await,
    )
    .unwrap();
    assert_vm_document(&analysis);
    assert_eq!(analysis["results"][0]["tier"], "candidate");
    let response = server.get("/api/analysis/vm/opcodes").await;
    let etag = response.headers()["etag"].clone();
    let document: Value = serde_json::from_slice(
        &assert_contract_response(response, "get", "/api/analysis/vm/opcodes", 200).await,
    )
    .unwrap();
    assert_eq!(document["summary"]["workspace_count"], 1);
    let workspace = &document["workspaces"][0];
    assert_eq!(
        workspace["dispatch_inventory"],
        analysis["results"][0]["frontend"]["dispatch_inventory"]
    );
    assert_eq!(
        workspace["dispatch_inventory"]["candidates"][0]["function_index"],
        1
    );
    assert_eq!(
        workspace["dispatch_inventory"]["candidates"][0]["arm_count"],
        200
    );
    assert_eq!(workspace["handlers"].as_array().unwrap().len(), 201);
    assert_eq!(workspace["sample_count"], 0);
    assert!(
        workspace["handlers"]
            .as_array()
            .unwrap()
            .iter()
            .all(|handler| handler["state"] != "observed")
    );
    assert_contract_response(
        server
            .client
            .get(format!("{}/api/analysis/vm/opcodes", server.url))
            .header("If-None-Match", etag)
            .send()
            .await
            .unwrap(),
        "get",
        "/api/analysis/vm/opcodes",
        304,
    )
    .await;
}

#[tokio::test]
async fn vm_full_read_streams_every_result_and_findings_view_counts_the_rest() {
    let server = Server::start().await;
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../tools/fixtures/vm-dynamic-debug/wasm-ranked-dispatch.json"
    ))
    .unwrap();
    let root = server.root.path().join("artifacts");
    let bytes = hex::decode(fixture["module_hex"].as_str().unwrap()).unwrap();
    let mut module = vm_artifact(&root, &bytes, "3");
    module["kind"] = json!("wasm");
    module["mime_type"] = json!("application/wasm");
    let plain = vm_artifact(&root, b"const answer = 42;", "3");
    let manifest = [module]
        .into_iter()
        .chain((2..=4).map(|id| {
            let mut artifact = plain.clone();
            artifact["artifact_id"] = json!(id.to_string());
            artifact
        }))
        .collect::<Vec<_>>();
    server.file("artifacts/manifest.jsonl", &jsonl(&manifest));

    let response = server.get("/api/analysis/vm").await;
    let length = response.headers()["content-length"].clone();
    let full_etag = response.headers()["etag"].clone();
    let streamed = assert_contract_response(response, "get", "/api/analysis/vm", 200).await;
    assert_eq!(length.to_str().unwrap(), streamed.len().to_string());
    let full: Value = serde_json::from_slice(&streamed).unwrap();
    assert_vm_document(&full);
    // The read is the published canonical document, byte for byte.
    assert_eq!(
        streamed,
        std::fs::read(root.join("analysis/vm-analysis-v1.json")).unwrap()
    );
    assert_eq!(
        streamed,
        origin_trace_backend::vm::canonical(&full).unwrap()
    );
    // reb-api streams the body whole into a new private file or stdout,
    // prints serde_json's pretty form, and never replaces a file.
    let call = |output: Option<&std::ffi::OsStr>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_reb-api"));
        command.args(["call", "get_vm_analysis", "--base-url", &server.url]);
        if let Some(output) = output {
            command.arg("--output").arg(output);
        }
        command.output().unwrap()
    };
    let saved = server.root.path().join("cli").join("vm.json");
    std::fs::create_dir(saved.parent().unwrap()).unwrap();
    let written = call(Some(saved.as_os_str()));
    assert!(written.status.success(), "{written:?}");
    assert!(written.stdout.is_empty());
    assert_eq!(std::fs::read(&saved).unwrap(), streamed);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&saved).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let refused = call(Some(saved.as_os_str()));
    assert!(!refused.status.success(), "{refused:?}");
    assert_eq!(std::fs::read(&saved).unwrap(), streamed);
    assert_eq!(
        std::fs::read_dir(saved.parent().unwrap()).unwrap().count(),
        1,
        "no temporary file is left beside the output"
    );
    let piped = call(Some(std::ffi::OsStr::new("-")));
    assert!(piped.status.success(), "{piped:?}");
    assert_eq!(piped.stdout, streamed);
    let printed = call(None);
    assert!(printed.status.success(), "{printed:?}");
    assert_eq!(
        String::from_utf8(printed.stdout).unwrap(),
        format!("{}\n", serde_json::to_string_pretty(&full).unwrap())
    );
    let tiers = full["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|result| result["tier"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(tiers, ["candidate", "none", "none", "none"]);

    let response = server.get("/api/analysis/vm?view=findings").await;
    let etag = response.headers()["etag"].clone();
    assert_ne!(etag, full_etag);
    let findings: Value = serde_json::from_slice(
        &assert_contract_response(response, "get", "/api/analysis/vm", 200).await,
    )
    .unwrap();
    let spec = specification();
    assert_schema(
        &spec,
        &spec["components"]["schemas"]["VmAnalysis"],
        &findings,
        "VM findings view",
    );
    assert_eq!(findings["results"], json!([full["results"][0]]));
    assert_eq!(
        findings["results_view"],
        json!({"kind":"findings","listed_results":1,"omitted_results":3})
    );
    for key in [
        "document_digest",
        "summary",
        "mixed_findings",
        "input_coverage",
    ] {
        assert_eq!(findings[key], full[key], "{key}");
    }
    assert_contract_response(
        server
            .client
            .get(format!("{}/api/analysis/vm?view=findings", server.url))
            .header("If-None-Match", etag)
            .send()
            .await
            .unwrap(),
        "get",
        "/api/analysis/vm",
        304,
    )
    .await;
    for query in ["view=all", "view=", "view=findings&view=findings"] {
        assert_contract_response(
            server.get(&format!("/api/analysis/vm?{query}")).await,
            "get",
            "/api/analysis/vm",
            400,
        )
        .await;
    }
}

#[tokio::test]
async fn vm_host_links_are_digest_bound_payload_free_and_failure_isolated() {
    let server = Server::start().await;
    vm_artifact(
        &server.root.path().join("artifacts"),
        include_bytes!("../../../../tools/fixtures/vm-dynamic-debug/stack-vm.js"),
        "3",
    );
    let mut host = vm_event("runtime", 1, 7, "1");
    host["payload"] = json!("PRIVATE HOST PAYLOAD");
    server.file("events.jsonl", &jsonl(&[host]));
    let response = server.get("/api/analysis/vm/host-links").await;
    assert_eq!(response.status(), 200);
    let etag = response.headers()["etag"].clone();
    let document: Value = response.json().await.unwrap();
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-host-links-v1.schema.json"
    ))
    .unwrap();
    jsonschema::validator_for(&schema)
        .unwrap()
        .validate(&document)
        .unwrap();
    assert!(!document.to_string().contains("PRIVATE HOST PAYLOAD"));
    // Without a VM parent no sample can position the host event, so it is
    // counted in the frame rather than listed.
    let row = &document["workspaces"][0];
    assert_eq!(row["links"], json!([]));
    assert_eq!(row["frame_host_records"], 1);
    assert_eq!(row["attributed_host_records"], 1);
    assert_eq!(
        row["events_filter"],
        json!({"session_id":"1","navigation_id":"2","frame_id":"3"})
    );
    assert!(
        row["omissions"]
            .as_array()
            .unwrap()
            .contains(&json!("dispatch-samples-unavailable"))
    );
    let workspace: Value = server
        .get("/api/analysis/vm/opcodes")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        document["workspace_document_digest"],
        workspace["document_digest"]
    );
    assert_eq!(
        server
            .client
            .get(format!("{}/api/analysis/vm/host-links", server.url))
            .header("If-None-Match", etag)
            .send()
            .await
            .unwrap()
            .status(),
        304
    );
    let blocked = Server::start().await;
    std::fs::create_dir_all(
        blocked
            .root
            .path()
            .join("artifacts/analysis/vm-host-links-v1.json"),
    )
    .unwrap();
    assert_eq!(blocked.get("/api/analysis/vm").await.status(), 200);
    assert_eq!(blocked.get("/api/analysis/vm/opcodes").await.status(), 200);
    assert_eq!(
        blocked.get("/api/analysis/vm/host-links").await.status(),
        500
    );
}

#[tokio::test]
async fn vm_capture_mode_is_persisted_digest_bound_and_refreshes_with_provenance() {
    let server = Server::start().await;
    let root = server.root.path().join("artifacts");
    let artifact = vm_artifact(
        &root,
        include_bytes!("../../../../tools/fixtures/vm-dynamic-debug/stack-vm.js"),
        "0",
    );
    server.file("events.jsonl", b"");
    let response = server.get("/api/analysis/vm").await;
    let mut etag = response.headers()["etag"].clone();
    let mut previous: Value = response.json().await.unwrap();
    assert_eq!(previous["capture_mode"], "unknown");
    assert!(previous["inputs"]["capture_provenance_digest"].is_null());
    assert_vm_document(&previous);
    for mode in ["native-stealth", "cdp-attached", "unknown"] {
        server.file("artifacts/capture-provenance-v1.json",
            format!(r#"{{"contract_version":1,"sessions":[{{"session_id":"1","capture_mode":"{mode}"}}]}}"#).as_bytes());
        let response = server
            .client
            .get(format!("{}/api/analysis/vm", server.url))
            .header("If-None-Match", &etag)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        etag = response.headers()["etag"].clone();
        let document: Value = response.json().await.unwrap();
        assert_vm_document(&document);
        assert_eq!(document["capture_mode"], mode);
        assert!(document["inputs"]["capture_provenance_digest"].is_string());
        assert_ne!(document["document_digest"], previous["document_digest"]);
        let workspace: Value = server
            .get("/api/analysis/vm/opcodes")
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(workspace["capture_mode"], mode);
        assert_eq!(workspace["workspaces"][0]["capture_mode"], mode);
        assert_eq!(workspace["analysis_digest"], document["document_digest"]);
        let expected = workspace["document_digest"].clone();
        let mut unsigned = workspace;
        unsigned.as_object_mut().unwrap().remove("document_digest");
        assert_eq!(
            expected,
            hex::encode(Sha256::digest(
                origin_trace_backend::vm::canonical(&unsigned).unwrap()
            ))
        );
        previous = document;
    }
    let mut other_session = artifact.clone();
    other_session["artifact_id"] = json!("2");
    other_session["session_id"] = json!("2");
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n{other_session}\n").as_bytes(),
    );
    server.file("artifacts/capture-provenance-v1.json", br#"{"contract_version":1,"sessions":[{"session_id":"1","capture_mode":"native-stealth"},{"session_id":"2","capture_mode":"cdp-attached"}]}"#);
    let mixed: Value = server.get("/api/analysis/vm").await.json().await.unwrap();
    assert_eq!(mixed["capture_mode"], "unknown");
    let workspaces: Value = server
        .get("/api/analysis/vm/opcodes")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(workspaces["capture_mode"], "unknown");
    assert_eq!(workspaces["workspaces"].as_array().unwrap().len(), 2);
    for workspace in workspaces["workspaces"].as_array().unwrap() {
        let expected = if workspace["interpreter_artifact_id"] == "1" {
            "native-stealth"
        } else {
            "cdp-attached"
        };
        assert_eq!(workspace["capture_mode"], expected);
    }
    std::fs::remove_file(root.join("capture-provenance-v1.json")).unwrap();
    let unknown: Value = server.get("/api/analysis/vm").await.json().await.unwrap();
    assert_eq!(unknown["capture_mode"], "unknown");
    assert!(unknown["inputs"]["capture_provenance_digest"].is_null());
    server.file(
        "artifacts/capture-provenance-v1.json",
        br#"{"contract_version":1,"sessions":[{"session_id":"1","capture_mode":"undetectable"}]}"#,
    );
    assert_eq!(server.get("/api/analysis/vm").await.status(), 400);
}

#[tokio::test]
async fn vm_http_refreshes_event_only_changes_and_agrees_with_cli() {
    let server = Server::start().await;
    let root = server.root.path().join("artifacts");
    vm_artifact(&root, b"const answer=42;", "3");
    server.file("events.jsonl", b"");
    let response = server.get("/api/analysis/vm").await;
    assert_eq!(response.status(), 200);
    let initial_etag = response.headers()["etag"].clone();
    let baseline: Value = response.json().await.unwrap();
    assert_vm_document(&baseline);
    let mut events = vec![vm_event("web_audio", 1, 10, "1")];
    server.file("events.jsonl", &jsonl(&events));
    let response = server
        .client
        .get(format!("{}/api/analysis/vm", server.url))
        .header("If-None-Match", &initial_etag)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let etag = response.headers()["etag"].clone();
    assert_ne!(etag, initial_etag);
    let document: Value = response.json().await.unwrap();
    assert_vm_document(&document);
    assert_eq!(document["results"][0]["anti_bot_score"], 25);
    assert_ne!(
        document["inputs"]["event_store_digest"],
        baseline["inputs"]["event_store_digest"]
    );
    let response = server
        .client
        .get(format!("{}/api/analysis/vm", server.url))
        .header("If-None-Match", &etag)
        .send()
        .await
        .unwrap();
    assert_contract_response(response, "get", "/api/analysis/vm", 304).await;
    // Restored/copied evidence can preserve size and mtime. Atomic replacement
    // must still invalidate the cached attribution through file identity.
    let event_path = server.root.path().join("events.jsonl");
    let metadata = event_path.metadata().unwrap();
    let modified = metadata.modified().unwrap();
    events[0]["artifact_id"] = json!("0");
    let replacement = server.root.path().join("replacement.jsonl");
    std::fs::write(&replacement, jsonl(&events)).unwrap();
    std::fs::File::open(&replacement)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(modified))
        .unwrap();
    assert_eq!(replacement.metadata().unwrap().len(), metadata.len());
    assert_eq!(
        replacement.metadata().unwrap().modified().unwrap(),
        modified
    );
    std::fs::rename(&replacement, &event_path).unwrap();
    let response = server
        .client
        .get(format!("{}/api/analysis/vm", server.url))
        .header("If-None-Match", &etag)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let document: Value = response.json().await.unwrap();
    assert_vm_document(&document);
    assert_eq!(
        document["results"][0]["anti_bot_observations"][0]["state"],
        "correlated"
    );
    let output = server.root.path().join("cli.json");
    let status = Command::new(env!("CARGO_BIN_EXE_origin-trace-vm"))
        .arg("--artifacts")
        .arg(&root)
        .arg("--events")
        .arg(server.root.path().join("events.jsonl"))
        .arg("--output")
        .arg(&output)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&std::fs::read(output).unwrap()).unwrap(),
        document
    );
    // In-place changes with restored mtime are distinguished by change time.
    events[0]["artifact_id"] = json!("1");
    server.file("events.jsonl", &jsonl(&events));
    std::fs::File::open(&event_path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(modified))
        .unwrap();
    let rewritten: Value = server.get("/api/analysis/vm").await.json().await.unwrap();
    assert_eq!(
        rewritten["results"][0]["anti_bot_observations"][0]["state"],
        "observed"
    );
    assert_vm_document(&rewritten);
    #[cfg(unix)]
    {
        // A cached regular file cannot be exchanged for a symlink, even when
        // its target presents the same bytes, size, and modification time.
        let linked = server.root.path().join("linked-evidence.jsonl");
        std::fs::write(&linked, jsonl(&events)).unwrap();
        std::fs::File::open(&linked)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(modified))
            .unwrap();
        std::fs::remove_file(&event_path).unwrap();
        std::os::unix::fs::symlink(&linked, &event_path).unwrap();
        assert_contract_response(
            server.get("/api/analysis/vm").await,
            "get",
            "/api/analysis/vm",
            500,
        )
        .await;
        std::fs::remove_file(&event_path).unwrap();
    }
    server.file("events.jsonl", b"not-json\n");
    let malformed: Value = server.get("/api/analysis/vm").await.json().await.unwrap();
    assert_eq!(malformed["input_coverage"]["complete"], false);
    assert_eq!(malformed["results"][0]["anti_bot_score"], 0);
    assert_vm_document(&malformed);
    server.file("events.jsonl", b"");
    let cleared: Value = server.get("/api/analysis/vm").await.json().await.unwrap();
    assert_eq!(cleared, baseline);
    std::fs::remove_file(server.root.path().join("events.jsonl")).unwrap();
    let missing: Value = server.get("/api/analysis/vm").await.json().await.unwrap();
    assert_eq!(missing, baseline);
}

fn put_vm_lexical_sources(server: &Server, sources: &[String]) -> Vec<Value> {
    let artifacts = sources
        .iter()
        .enumerate()
        .map(|(index, source)| {
            let hash = hex::encode(Sha256::digest(source.as_bytes()));
            let path = format!("blobs/{hash}.bin");
            server.file(&format!("artifacts/{path}"), source.as_bytes());
            json!({"protocol_version":1,"artifact_id":(index+1).to_string(),"session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"javascript","url":"https://example.test/lexical.js","mime_type":"text/javascript","byte_size":source.len(),"sha256":hash,"sensitive":false,"content_path":path})
        })
        .collect::<Vec<_>>();
    let manifest = artifacts
        .iter()
        .map(|artifact| format!("{artifact}\n"))
        .collect::<String>();
    server.file("artifacts/manifest.jsonl", manifest.as_bytes());
    server.file("events.jsonl", b"");
    artifacts
}

#[tokio::test]
async fn vm_lexical_scoring_ignores_comments_strings_and_raw_templates() {
    let server = Server::start().await;
    let ghost = "while (x) { switch (code[pc++]) { case 1: stack.push(1); return; } }";
    let mut sources = Vec::new();
    for inert in [
        format!("/* {ghost} */"),
        format!("// {ghost}\n"),
        format!("const text = '{ghost}';"),
        format!("const text = \"{ghost}\";"),
        format!("const text = `{ghost}`;"),
    ] {
        sources.push(inert.clone());
        sources.push(format!("function harmless() {{ {inert}\n }}"));
    }
    put_vm_lexical_sources(&server, &sources);
    let document: Value = serde_json::from_slice(
        &assert_contract_response(
            server.get("/api/analysis/vm").await,
            "get",
            "/api/analysis/vm",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(document["results"].as_array().unwrap().len(), sources.len());
    for (result, source) in document["results"].as_array().unwrap().iter().zip(&sources) {
        assert_eq!(result["status"], "complete", "{source}");
        assert_eq!(result["tier"], "none", "{source}");
        assert_eq!(result["vm_score"], 0, "{source}");
        assert_eq!(result["observations"], json!([]), "{source}");
        assert_eq!(result["evidence_families"], json!([]), "{source}");
    }
}

#[tokio::test]
async fn vm_lexical_scoring_preserves_positive_evidence_and_utf8_coordinates() {
    let server = Server::start().await;
    let ghost = "🧪 한글 switch (code[pc++]) { case 1: stack.push(1); return; }";
    let noise = [
        String::new(),
        format!("/* {ghost} */"),
        format!("// {ghost}\n"),
        format!("const text = '{ghost}';"),
        format!("const text = \"{ghost}\";"),
        format!("const text = `{ghost}`;"),
    ];
    let sources = noise
        .iter()
        .map(|inert| format!("const π = 1; /* 前置 */\nfunction run(code, pc, stack, table) {{\n{inert}\nwhile (pc < code.length) {{ const opcode = code[pc++]; table[opcode](stack); stack.push(1); }}\n}}"))
        .collect::<Vec<_>>();
    put_vm_lexical_sources(&server, &sources);
    let document: Value = server.get("/api/analysis/vm").await.json().await.unwrap();
    let results = document["results"].as_array().unwrap();
    assert_eq!(results.len(), sources.len());
    let baseline = &results[0];
    assert_eq!(baseline["tier"], "candidate");
    assert_eq!(baseline["vm_score"], 75);
    assert_eq!(baseline["status"], "partial");
    assert_eq!(baseline["coverage"]["complete"], false);
    assert_eq!(
        baseline["coverage"]["omissions"],
        json!([{
            "reason": "handler-unavailable",
            "detail": "The dispatch pattern did not yield a static handler table, so this artifact stays a candidate."
        }])
    );
    assert_eq!(
        baseline["evidence_families"],
        json!(["bytecode", "dispatch", "instruction-pointer", "state"])
    );
    for ((result, source), inert) in results.iter().zip(&sources).zip(&noise) {
        assert_eq!(result["tier"], baseline["tier"]);
        assert_eq!(result["vm_score"], baseline["vm_score"]);
        assert_eq!(result["evidence_families"], baseline["evidence_families"]);
        assert_eq!(result["coverage"]["observed_bytes"], source.len());
        let observations = result["observations"].as_array().unwrap();
        let original = baseline["observations"].as_array().unwrap();
        assert_eq!(observations.len(), original.len());
        for (observation, expected) in observations.iter().zip(original) {
            let start = observation["coordinate"]["byte_offset"].as_u64().unwrap() as usize;
            let size = observation["coordinate"]["byte_size"].as_u64().unwrap() as usize;
            let old_start = expected["coordinate"]["byte_offset"].as_u64().unwrap() as usize;
            assert_eq!(start, old_start + inert.len());
            assert_eq!(
                source.get(start..start + size).unwrap(),
                sources[0].get(old_start..old_start + size).unwrap()
            );
            let mut normalized = observation.clone();
            normalized["coordinate"] = expected["coordinate"].clone();
            normalized["function_region"] = expected["function_region"].clone();
            assert_eq!(&normalized, expected, "{source}");
            let region = &observation["function_region"];
            let region_start = region["byte_offset"].as_u64().unwrap() as usize;
            let region_size = region["byte_size"].as_u64().unwrap() as usize;
            assert_eq!(region_start, source.find("{\n").unwrap() + 1);
            assert_eq!(region_start + region_size, source.len() - 1);
        }
    }
}

#[tokio::test]
async fn vm_lexical_scoring_retains_dispatch_families_and_original_artifacts() {
    let server = Server::start().await;
    let prefix = "const π = '🧪'; /* 字节 */\nconst code = Uint8Array.of(0, 255, 0x80, 127);\n";
    let sources = [
        "function run() { let pc = 0, stack = []; while (pc < code.length) { switch (code[pc++]) { case 0: stack.push(1); return stack; } } }",
        "function run() { let pc = 0, stack = []; const handlers = [load, halt]; while (pc < code.length) { const opcode = code[pc++]; handlers[opcode](stack); stack.push(1); if (!stack.length) return; } }",
        "const run = () => { let pc = 0, registers = []; const handlers = {load, halt}; for (;;) { const opcode = code[pc++]; handlers[opcode](registers); registers[0] = 1; if (!registers.length) break; } };",
        "function run() { let pc = 0, stack = []; while (pc < code.length) { switch (code[pc++]) { case 'load': stack.push(1); return stack; } } }",
    ]
    .iter()
    .map(|source| format!("{prefix}{source}"))
    .collect::<Vec<_>>();
    let artifacts = put_vm_lexical_sources(&server, &sources);
    let manifest_path = server.root.path().join("artifacts/manifest.jsonl");
    let manifest = std::fs::read(&manifest_path).unwrap();
    let response = server.get("/api/analysis/vm").await;
    let etag = response.headers()["etag"].clone();
    let document: Value = serde_json::from_slice(
        &assert_contract_response(response, "get", "/api/analysis/vm", 200).await,
    )
    .unwrap();
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-analysis-v1.schema.json"
    ))
    .unwrap();
    assert_eq!(document["results"].as_array().unwrap().len(), sources.len());
    jsonschema::validator_for(&schema)
        .unwrap()
        .validate(&document)
        .unwrap();
    assert_eq!(document["producer"]["version"], "1.15.0");
    assert_eq!(document["profile"]["javascript_scoring_version"], 3);
    assert_eq!(document["profile"]["runtime_evidence_version"], 2);
    let profile = origin_trace_backend::vm::canonical(&document["profile"]).unwrap();
    assert_eq!(
        document["profile_digest"],
        hex::encode(Sha256::digest(&profile))
    );
    let mut prior_profile = document["profile"].clone();
    prior_profile
        .as_object_mut()
        .unwrap()
        .remove("javascript_scoring_version");
    assert_ne!(
        document["profile_digest"],
        hex::encode(Sha256::digest(
            origin_trace_backend::vm::canonical(&prior_profile).unwrap()
        ))
    );
    // Unchanged evidence must remain deterministic, including the public ETag.
    assert_contract_response(
        server
            .client
            .get(format!("{}/api/analysis/vm", server.url))
            .header("If-None-Match", etag)
            .send()
            .await
            .unwrap(),
        "get",
        "/api/analysis/vm",
        304,
    )
    .await;
    let output = server.root.path().join("cli.json");
    let cli = Command::new(env!("CARGO_BIN_EXE_origin-trace-vm"))
        .arg("--artifacts")
        .arg(server.root.path().join("artifacts"))
        .arg("--events")
        .arg(server.root.path().join("events.jsonl"))
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        cli.status.success(),
        "{}",
        String::from_utf8_lossy(&cli.stderr)
    );
    let cli_document: Value = serde_json::from_slice(&std::fs::read(output).unwrap()).unwrap();
    assert_eq!(document, cli_document);
    assert_eq!(std::fs::read(manifest_path).unwrap(), manifest);
    assert_eq!(
        std::fs::read(server.root.path().join("events.jsonl")).unwrap(),
        b""
    );
    for ((result, artifact), source) in document["results"]
        .as_array()
        .unwrap()
        .iter()
        .zip(&artifacts)
        .zip(&sources)
    {
        let recovered_handler_table = source.contains("case 0:");
        assert_eq!(
            result["status"],
            if recovered_handler_table {
                "complete"
            } else {
                "partial"
            },
            "{source}"
        );
        assert_eq!(
            result["tier"],
            if recovered_handler_table {
                "likely-vm"
            } else {
                "candidate"
            },
            "{source}"
        );
        assert_eq!(result["vm_score"], 95);
        if recovered_handler_table {
            assert!(
                !result["coverage"]["omissions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|omission| omission["reason"] == "handler-unavailable"),
                "{source}"
            );
        } else {
            assert_eq!(result["coverage"]["complete"], false, "{source}");
            assert_eq!(
                result["coverage"]["omissions"],
                json!([{
                    "reason": "handler-unavailable",
                    "detail": "The dispatch pattern did not yield a static handler table, so this artifact stays a candidate."
                }]),
                "{source}"
            );
        }
        assert_eq!(
            result["evidence_families"],
            json!([
                "bytecode",
                "dispatch",
                "exits",
                "handlers",
                "instruction-pointer",
                "state"
            ])
        );
        assert_eq!(result["artifact_sha256"], artifact["sha256"]);
        let snapshot = &result["bytecode_snapshot"];
        assert_eq!(snapshot["snapshot_hex"], "00ff807f");
        assert_eq!(snapshot["original_byte_count"], 4);
        assert_eq!(
            snapshot["sha256"],
            hex::encode(Sha256::digest([0, 255, 128, 127]))
        );
        assert_eq!(
            snapshot["producer"]["byte_offset"],
            source.find("Uint8Array.of").unwrap()
        );
        assert_eq!(snapshot["truncated"], false);
        let stored = server
            .root
            .path()
            .join("artifacts")
            .join(artifact["content_path"].as_str().unwrap());
        assert_eq!(std::fs::read(stored).unwrap(), source.as_bytes());
        assert_eq!(
            server
                .get(&format!(
                    "/api/artifacts/{}/content",
                    artifact["artifact_id"].as_str().unwrap()
                ))
                .await
                .bytes()
                .await
                .unwrap()
                .as_ref(),
            source.as_bytes()
        );
    }
}

#[tokio::test]
async fn vm_lexical_scoring_preserves_region_failures_and_limits() {
    let server = Server::start().await;
    let sources = vec![
        "function broken() { while (code[pc++]) { stack.push(1); }".into(),
        "function harmless() {}\n".repeat(4098),
        "function loop() { while (true) {} } function dispatch() { switch (code[pc++]) { case 1: stack.push(1); return; } }".into(),
    ];
    put_vm_lexical_sources(&server, &sources);
    let document: Value = server.get("/api/analysis/vm").await.json().await.unwrap();
    let results = document["results"].as_array().unwrap();
    assert_eq!(results.len(), sources.len());
    assert_eq!(results[0]["status"], "partial");
    assert_eq!(results[0]["tier"], "candidate");
    assert!(results[0].get("error").is_none());
    assert!(
        results[0]["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|omission| omission["reason"] == "javascript-unterminated-function")
    );
    // 4,098 functions, past the 4,096 regions that used to be scored.
    assert_eq!(results[1]["status"], "complete");
    assert_eq!(results[1]["tier"], "none");
    assert_eq!(results[1]["coverage"]["complete"], true);
    assert_eq!(results[1]["coverage"]["omissions"], json!([]));
    assert_eq!(results[2]["tier"], "candidate");
    assert_eq!(results[2]["vm_score"], 75);
    assert!(
        !results[2]["observations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["rule_id"] == "js.dispatch-loop")
    );
}

#[tokio::test]
async fn wasm_inspection_preserves_offsets_identity_limits_and_original_bytes() {
    let server = Server::start().await;
    fn leb(mut n: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        loop {
            let byte = (n & 127) as u8;
            n >>= 7;
            bytes.push(byte | if n > 0 { 128 } else { 0 });
            if n == 0 {
                break;
            }
        }
        bytes
    }
    fn section(module: &mut Vec<u8>, id: u8, data: &[u8]) {
        module.push(id);
        module.extend(leb(data.len()));
        module.extend(data);
    }
    fn module(nops: usize) -> Vec<u8> {
        let mut bytes = b"\0asm\x01\0\0\0".to_vec();
        section(&mut bytes, 1, &[1, 0x60, 0, 1, 0x7f]);
        section(
            &mut bytes,
            2,
            &[1, 3, b'e', b'n', b'v', 4, b's', b'e', b'e', b'd', 0, 0],
        );
        section(&mut bytes, 3, &[1, 0]);
        section(&mut bytes, 7, &[1, 3, b'r', b'u', b'n', 0, 1]);
        let mut body = vec![0, 0x10, 0, 0x41, 7, 0x6a];
        body.extend(vec![1; nops]);
        body.push(0x0b);
        let mut code = vec![1];
        code.extend(leb(body.len()));
        code.extend(body);
        section(&mut bytes, 10, &code);
        bytes
    }
    let put = |bytes: &[u8], kind: &str| {
        let hash = hex::encode(Sha256::digest(bytes));
        let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":kind,"url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
        server.file(
            "artifacts/manifest.jsonl",
            format!("{artifact}\n").as_bytes(),
        );
        server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
        hash
    };
    let bytes = module(0);
    let hash = put(&bytes, "wasm");
    let response = server.get("/api/wasm?artifact_id=1").await;
    assert_eq!(response.status(), 200);
    let report: Value = response.json().await.unwrap();
    let spec = specification();
    let contract = |document: &Value, label: &str| {
        assert_schema(
            &spec,
            &spec["components"]["schemas"]["WasmInspection"],
            document,
            label,
        )
    };
    contract(&report, "whole module");
    assert_eq!(report["status"], "decoded");
    assert_eq!(report["sha256"], hash);
    assert_eq!(report["imported_functions"], 1);
    assert_eq!(report["defined_functions"], 1);
    let rows = report["rows"].as_array().unwrap();
    let op = rows
        .iter()
        .find(|r| {
            r["kind"] == "instruction" && r["text"].as_str().unwrap().starts_with("i32.const")
        })
        .unwrap();
    assert_eq!(op["function_index"], 1);
    let start = op["byte_offset"].as_u64().unwrap() as usize;
    let end = op["byte_end"].as_u64().unwrap() as usize;
    assert_eq!(&bytes[start..end], &[0x41, 7]);
    let repeated: Value = server
        .get("/api/wasm?artifact_id=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(repeated, report);
    assert_eq!(
        server
            .get("/api/artifacts/1/content")
            .await
            .bytes()
            .await
            .unwrap()
            .as_ref(),
        bytes
    );
    let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-wasm"))
        .arg("--artifacts")
        .arg(server.root.path().join("artifacts"))
        .args(["--artifact-id", "1"])
        .output()
        .unwrap();
    assert!(output.status.success());
    // The native helper has no Analyst library; only the loopback route joins
    // researcher names, so its status member is the one difference.
    let mut joined = report.clone();
    assert_eq!(joined["analyst_names"]["status"], "none");
    joined.as_object_mut().unwrap().remove("analyst_names");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        joined
    );
    // Names may contain newlines. They must not create additional display rows
    // and silently shift instruction links to unrelated original bytes.
    let mut multiline = bytes.clone();
    let name = multiline.windows(3).position(|w| w == b"env").unwrap();
    multiline[name..name + 3].copy_from_slice(b"\n\r\t");
    put(&multiline, "wasm");
    let escaped: Value = server
        .get("/api/wasm?artifact_id=1")
        .await
        .json()
        .await
        .unwrap();
    let escaped_rows = escaped["rows"].as_array().unwrap();
    assert!(escaped_rows.iter().all(|r| {
        !r["text"]
            .as_str()
            .unwrap()
            .contains(['\n', '\r', '\t', '\u{2028}', '\u{2029}'])
    }));
    assert!(
        escaped_rows
            .iter()
            .any(|r| r["kind"] == "import" && r["text"].as_str().unwrap().contains("\\n\\r\\t"))
    );
    assert_eq!(
        escaped_rows
            .iter()
            .find(|r| r["kind"] == "instruction"
                && r["text"].as_str().unwrap().starts_with("i32.const")),
        Some(op)
    );
    let mut unicode_name = bytes.clone();
    unicode_name[name..name + 3].copy_from_slice("\u{2028}".as_bytes());
    put(&unicode_name, "wasm");
    let escaped: Value = server
        .get("/api/wasm?artifact_id=1")
        .await
        .json()
        .await
        .unwrap();
    assert!(
        escaped["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "import" && r["text"].as_str().unwrap().contains("\\u{2028}"))
    );
    put(&bytes, "wasm");
    for query in [
        "",
        "?artifact_id=01",
        "?artifact_id=0",
        "?artifact_id=1&artifact_id=1",
    ] {
        assert_eq!(server.get(&format!("/api/wasm{query}")).await.status(), 400);
    }
    assert_eq!(server.get("/api/wasm?artifact_id=2").await.status(), 404);
    put(&bytes, "javascript");
    assert_eq!(server.get("/api/wasm?artifact_id=1").await.status(), 400);
    // Every row of a module is reachable one window at a time, in binary
    // order, where version 1 stopped at 8,192 rows.
    let large = module(10000);
    put(&large, "wasm");
    let read = |route: String| {
        let server = &server;
        async move {
            let response = server.get(&route).await;
            assert_eq!(response.status(), 200, "{route}");
            response.json::<Value>().await.unwrap()
        }
    };
    let first = read("/api/wasm?artifact_id=1".into()).await;
    contract(&first, "first window");
    assert_eq!(first["status"], "decoded");
    assert_eq!(first["omissions"], json!([]));
    let total = first["row_window"]["total_rows"].as_u64().unwrap();
    assert!(total > 10000);
    let shown = first["rows"].as_array().unwrap().len();
    assert!(shown > 0 && shown <= 2048);
    assert_eq!(first["row_window"]["next_offset"], shown);
    let mut every = Vec::new();
    let mut next = Some(0);
    while let Some(offset) = next {
        let window = read(format!("/api/wasm?artifact_id=1&row_offset={offset}")).await;
        contract(&window, "a later window");
        assert_eq!(window["row_window"]["offset"], offset);
        assert_eq!(window["defined_functions"], first["defined_functions"]);
        every.extend(window["rows"].as_array().unwrap().iter().cloned());
        next = window["row_window"]["next_offset"].as_u64();
    }
    assert_eq!(every.len() as u64, total);
    assert!(
        every
            .windows(2)
            .all(|pair| pair[0]["byte_offset"].as_u64() <= pair[1]["byte_offset"].as_u64())
    );
    assert_eq!(
        every.iter().filter(|row| row["text"] == "nop").count(),
        10000
    );
    assert_eq!(every.last().unwrap()["text"], "end");
    let rest = read(format!("/api/wasm?artifact_id=1&row_offset={total}")).await;
    assert_eq!(rest["rows"], json!([]));
    assert_eq!(rest["row_window"]["next_offset"], Value::Null);
    // A window starts at the row for an original byte: the row there, or the
    // last one that starts before it.
    let nop = every.iter().position(|row| row["text"] == "nop").unwrap() + 5000;
    let byte = every[nop]["byte_offset"].as_u64().unwrap();
    let located = read(format!(
        "/api/wasm?artifact_id=1&byte_offset={byte}&row_limit=3"
    ))
    .await;
    contract(&located, "located window");
    assert_eq!(located["row_window"]["offset"], nop);
    assert_eq!(located["rows"].as_array().unwrap()[..], every[nop..nop + 3]);
    let constant = every
        .iter()
        .position(|row| row["text"].as_str().unwrap().starts_with("i32.const"))
        .unwrap();
    let inside = every[constant]["byte_offset"].as_u64().unwrap() + 1;
    let within = read(format!(
        "/api/wasm?artifact_id=1&byte_offset={inside}&row_limit=1"
    ))
    .await;
    assert_eq!(within["row_window"]["offset"], constant);
    for query in [
        format!("&row_offset={}", total + 1),
        "&row_offset=0&byte_offset=20".into(),
        format!("&byte_offset={}", large.len()),
        "&byte_offset=0".into(),
        "&byte_offset=x".into(),
        "&row_offset=-1".into(),
        "&row_limit=0".into(),
        "&row_limit=2049".into(),
    ] {
        assert_contract_response(
            server.get(&format!("/api/wasm?artifact_id=1{query}")).await,
            "get",
            "/api/wasm",
            400,
        )
        .await;
    }
    // Find counts every match in every row on the backend and pages them.
    let search = |query: &str| format!("/api/wasm/search?artifact_id=1{query}");
    let found: Value = serde_json::from_slice(
        &assert_contract_response(
            server.get(&search("&q=NOP")).await,
            "get",
            "/api/wasm/search",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(found["schema"], "wasm-inspection-search-v1");
    assert_eq!(found["sha256"], first["sha256"]);
    assert_eq!(found["query"], "NOP");
    assert_eq!(found["total_matches"], 10000);
    assert_eq!(found["total_rows"], total);
    assert_eq!(found["matches"].as_array().unwrap().len(), 1000);
    assert_eq!(found["match_window"]["next_offset"], 1000);
    let first_nop = nop - 5000;
    assert_eq!(
        found["matches"][0],
        json!({"row":first_nop,"byte_offset":every[first_nop]["byte_offset"],"column":0,"length":3})
    );
    let last = read(search("&q=nop&match_offset=9999")).await;
    assert_eq!(last["matches"].as_array().unwrap().len(), 1);
    assert_eq!(last["matches"][0]["row"], first_nop + 9999);
    assert_eq!(last["match_window"]["next_offset"], Value::Null);
    assert_eq!(every[constant]["text"], "i32.const { value: 7 }");
    let constant_match = read(search("&q=CONST%20%7B%20value%3A%207&match_limit=5")).await;
    assert_eq!(constant_match["total_matches"], 1);
    assert_eq!(
        constant_match["matches"],
        json!([{"row":constant,"byte_offset":every[constant]["byte_offset"],"column":4,"length":16}])
    );
    let none = read(search("&q=unreachable")).await;
    assert_eq!(none["total_matches"], 0);
    assert_eq!(none["matches"], json!([]));
    let scoped = read(search("&q=nop&sections=export")).await;
    assert_eq!(scoped["total_matches"], 0);
    assert_eq!(scoped["requested_sections"], json!(["export"]));
    for query in [
        "",
        "&q=",
        "&q=a%0Ab",
        "&q=nop&match_limit=0",
        "&q=nop&match_limit=1001",
        "&q=nop&match_offset=10001",
        "&q=nop&q=nop",
        "&q=nop&row_offset=0",
    ] {
        assert_contract_response(
            server.get(&search(query)).await,
            "get",
            "/api/wasm/search",
            400,
        )
        .await;
    }
    assert_contract_response(
        server.get("/api/wasm/search?artifact_id=2&q=nop").await,
        "get",
        "/api/wasm/search",
        404,
    )
    .await;
    // No size refuses a module: one past version 1's 2 MiB limit decodes to
    // its last byte.
    let huge = module(2 * 1024 * 1024);
    put(&huge, "wasm");
    let tail = read(format!(
        "/api/wasm?artifact_id=1&byte_offset={}",
        huge.len() - 1
    ))
    .await;
    contract(&tail, "a window past 2 MiB");
    assert_eq!(tail["status"], "decoded");
    assert_eq!(tail["rows"][0]["text"], "end");
    assert_eq!(tail["rows"].as_array().unwrap().len(), 1);
    assert_eq!(tail["row_window"]["next_offset"], Value::Null);
    put(b"\0asm\x01\0\0\0", "wasm");
    let empty: Value = server
        .get("/api/wasm?artifact_id=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(empty["status"], "decoded");
    assert_eq!(empty["instructions"], 0);
    for malformed in [
        vec![],
        vec![0, 97, 115, 109],
        b"\0asm\x01\0\0\0\x0a\x02\x01\x7f".to_vec(),
    ] {
        put(&malformed, "wasm");
        assert_eq!(server.get("/api/wasm?artifact_id=1").await.status(), 422);
    }
    let mut missing_end = bytes.clone();
    missing_end.pop();
    let code = bytes.windows(4).position(|w| w == [0x0a, 9, 1, 7]).unwrap();
    missing_end[code + 1] -= 1;
    missing_end[code + 3] -= 1;
    put(&missing_end, "wasm");
    assert_eq!(server.get("/api/wasm?artifact_id=1").await.status(), 422);
    let mut trailing = bytes.clone();
    trailing.extend([0xff]);
    put(&trailing, "wasm");
    assert_eq!(server.get("/api/wasm?artifact_id=1").await.status(), 422);
    let hash = put(&bytes, "wasm");
    let mut corrupt = bytes.clone();
    corrupt[0] = 1;
    server.file(&format!("artifacts/blobs/{hash}.bin"), &corrupt);
    assert_eq!(server.get("/api/wasm?artifact_id=1").await.status(), 500);
}

#[tokio::test]
async fn artifact_map_route_is_read_only_versioned_and_covers_the_whole_artifact() {
    let server = Server::start().await;
    let spec = specification();
    let mut rows = String::new();
    let mut put = |id: &str, bytes: &[u8], kind: &str, hash_override: Option<String>| {
        let hash = hash_override.unwrap_or_else(|| hex::encode(Sha256::digest(bytes)));
        let artifact = format!(
            r#"{{"protocol_version":1,"artifact_id":"{id}","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"{kind}","url":"https://example.test/{id}","mime_type":"application/octet-stream","byte_size":{},"sha256":"{hash}","sensitive":false,"content_path":"blobs/{hash}.bin"}}"#,
            bytes.len()
        );
        rows.push_str(&artifact);
        rows.push('\n');
        server.file("artifacts/manifest.jsonl", rows.as_bytes());
        server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
    };
    let mut module = b"\0asm\x01\0\0\0".to_vec();
    module.extend([1, 4, 1, 0x60, 0, 0]);
    module.extend(vec![0u8; 8192 - module.len()]);
    put("1", &module, "wasm", None);
    put("2", &[0x41; 1024], "javascript", None);
    put("3", b"tampered bytes", "javascript", Some("0".repeat(64)));
    let response = server.get("/api/artifact-map?artifact_id=1").await;
    assert_eq!(response.status(), 200);
    let report: Value = response.json().await.unwrap();
    assert_schema(
        &spec,
        &spec["components"]["schemas"]["ArtifactMap"],
        &report,
        "artifact map",
    );
    assert_eq!(report["version"], 1);
    assert_eq!(report["integrity"], "verified");
    assert_eq!(report["byte_length"], 8192);
    assert_eq!(report["grid"]["order"], "hilbert");
    assert_eq!(report["grid"]["side"], 4);
    assert_eq!(report["facts"]["source"], "wasm_section_frames");
    for (query, status) in [
        ("?artifact_id=1&extra=1", 400),
        ("", 400),
        ("?artifact_id=0", 404),
        ("?artifact_id=99", 404),
        ("?artifact_id=3", 500),
    ] {
        let route = format!("/api/artifact-map{query}");
        assert_contract_response(server.get(&route).await, "get", "/api/artifact-map", status)
            .await;
    }
    let map: Value = server
        .get("/api/artifact-map?artifact_id=2")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(map["facts"]["source"], "javascript_lexer");
}

#[tokio::test]
async fn wasm_module_diff_matches_two_builds_pages_and_refuses_bad_input() {
    let server = Server::start().await;
    // B renumbers every call by adding an import, moves its static data, and
    // changes one constant; A's twin stubs stay ambiguous.
    let a = wat::parse_str(
        r#"(module (memory 1) (data (i32.const 2048) "abcd")
            (func (param i32) (result i32) local.get 0 i32.const 3 i32.mul)
            (func (result i32) i32.const 2048 i32.load)
            (func (export "run") (param i32) (result i32) local.get 0 call 0 call 1 i32.add)
            (func (result i32) i32.const 42) (func (result i32) i32.const 42))"#,
    )
    .unwrap();
    let b = wat::parse_str(
        r#"(module (import "env" "log" (func (param i32))) (memory 1) (data (i32.const 8192) "abcd")
            (func (param i32) (result i32) local.get 0 i32.const 5 i32.mul)
            (func (result i32) i32.const 8192 i32.load)
            (func (export "run") (param i32) (result i32) local.get 0 call 1 call 2 i32.add)
            (func (result i32) i32.const 42) (func (result i32) i32.const 42))"#,
    )
    .unwrap();
    let mut manifest = String::new();
    for (id, session, bytes) in [("1", "1", &a), ("2", "2", &b)] {
        let hash = hex::encode(Sha256::digest(bytes));
        let artifact = json!({"protocol_version":1,"artifact_id":id,"session_id":session,"navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":format!("https://example.test/{id}.wasm"),"mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
        manifest.push_str(&format!("{artifact}\n"));
        server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
    }
    let script = json!({"protocol_version":1,"artifact_id":"3","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"javascript","url":"https://example.test/a.js","mime_type":"text/javascript","byte_size":1,"sha256":hex::encode(Sha256::digest(b";")),"sensitive":false,"content_path":format!("blobs/{}.bin", hex::encode(Sha256::digest(b";")))});
    manifest.push_str(&format!("{script}\n"));
    server.file(
        &format!("artifacts/blobs/{}.bin", hex::encode(Sha256::digest(b";"))),
        b";",
    );
    server.file("artifacts/manifest.jsonl", manifest.as_bytes());
    let route = "/api/wasm/diff?artifact_id=1&compare_artifact_id=2";
    let diff: Value = serde_json::from_slice(
        &assert_contract_response(server.get(route).await, "get", "/api/wasm/diff", 200).await,
    )
    .unwrap();
    assert_eq!(diff["schema"], "wasm-module-diff-v1");
    assert_eq!(diff["status"], "complete");
    assert_eq!(diff["a"]["session_id"], "1");
    assert_eq!(diff["b"]["session_id"], "2");
    let find = |a: u64, b: u64| {
        diff["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["a"]["function"] == a && row["b"]["function"] == b)
            .cloned()
            .unwrap_or_else(|| panic!("no row {a} -> {b}: {diff}"))
    };
    let run = find(2, 3);
    assert_eq!(
        (run["status"].as_str(), run["method"].as_str()),
        (Some("renumbered"), Some("normalized"))
    );
    let load = find(1, 2);
    assert_eq!(
        load["status"], "renumbered",
        "a data address move only renumbers"
    );
    let leaf = find(0, 1);
    assert_eq!(
        (leaf["status"].as_str(), leaf["method"].as_str()),
        (Some("changed"), Some("call_graph"))
    );
    assert!(leaf["a"]["byte_end"].as_u64().unwrap() > leaf["a"]["byte_offset"].as_u64().unwrap());
    // Each member of the stubs' tie is its own row, with the tie's size.
    let twins = diff["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["status"] == "ambiguous")
        .collect::<Vec<_>>();
    assert_eq!(twins.len(), 4);
    assert!(
        twins
            .iter()
            .all(|row| row["group"] == json!({"id": 0, "a": 2, "b": 2}))
    );
    assert_eq!(diff["summary"]["ambiguous_groups"], 1);
    assert_eq!(diff["summary"]["statuses"]["added"], 1, "the new import");
    // No instruction text or constant value is part of the document.
    let text = diff.to_string();
    assert!(!text.contains("i32.mul") && !text.contains("2048") && !text.contains("8192"));
    let page: Value = server
        .get(&format!("{route}&status=changed,added&row_limit=1"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(page["rows"].as_array().unwrap().len(), 1);
    assert_eq!(page["rows"][0]["status"], "changed");
    assert_eq!(page["row_window"]["total_rows"], 2);
    assert_eq!(page["row_window"]["next_offset"], 1);
    assert_eq!(page["summary"], diff["summary"]);
    for (path, expected) in [
        ("/api/wasm/diff?artifact_id=1", 400),
        ("/api/wasm/diff?artifact_id=1&compare_artifact_id=1", 400),
        (
            "/api/wasm/diff?artifact_id=1&compare_artifact_id=2&extra=1",
            400,
        ),
        (
            "/api/wasm/diff?artifact_id=1&compare_artifact_id=2&status=bogus",
            400,
        ),
        (
            "/api/wasm/diff?artifact_id=1&compare_artifact_id=2&row_limit=1001",
            400,
        ),
        (
            "/api/wasm/diff?artifact_id=1&compare_artifact_id=2&row_offset=99",
            400,
        ),
        ("/api/wasm/diff?artifact_id=1&compare_artifact_id=3", 400),
        ("/api/wasm/diff?artifact_id=1&compare_artifact_id=9", 404),
    ] {
        let response = server.get(path).await;
        let body: Value = serde_json::from_slice(
            &assert_contract_response(response, "get", "/api/wasm/diff", expected).await,
        )
        .unwrap();
        assert!(body["error"].is_string(), "{path}: {body}");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-wasm"))
        .arg("--artifacts")
        .arg(server.root.path().join("artifacts"))
        .args(["--artifact-id", "1", "--diff-with", "2"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let mut cli: Value = serde_json::from_slice(&output.stdout).unwrap();
    let mut http = diff.clone();
    cli["summary"]["elapsed_ms"] = json!(0);
    http["summary"]["elapsed_ms"] = json!(0);
    assert_eq!(cli, http);
    // A truncated module is a named decoding error, not a partial table.
    let mut bad = b.clone();
    bad.truncate(bad.len() - 3);
    let hash = hex::encode(Sha256::digest(&bad));
    let artifact = json!({"protocol_version":1,"artifact_id":"4","session_id":"2","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/bad.wasm","mime_type":"application/wasm","byte_size":bad.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    manifest.push_str(&format!("{artifact}\n"));
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bad);
    server.file("artifacts/manifest.jsonl", manifest.as_bytes());
    let response = server
        .get("/api/wasm/diff?artifact_id=1&compare_artifact_id=4")
        .await;
    assert_contract_response(response, "get", "/api/wasm/diff", 422).await;
}

#[tokio::test]
async fn wasm_graph_routes_are_bounded_read_only_and_refuse_bad_input() {
    let server = Server::start().await;
    let bytes = wat::parse_str(
        r#"(module (import "env" "f" (func)) (func (export "run") (param i32) (result i32)
            local.get 0 if (result i32) i32.const 1 else i32.const 2 end))"#,
    )
    .unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    let index: Value = server
        .get("/api/wasm/functions?artifact_id=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(index["schema"], "wasm-function-index-v1");
    assert_eq!(index["imported_functions"], 1);
    assert_eq!(index["functions"][0][0], 1);
    let graph: Value = server
        .get("/api/wasm/graph?artifact_id=1&function=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(graph["schema"], "wasm-block-graph-v1");
    assert_eq!(graph["complete"], false);
    assert_eq!(graph["evidence"], "declared_static");
    assert_eq!(graph["block_count"], 4);
    for (path, expected) in [
        ("/api/wasm/graph?artifact_id=1", 400),
        ("/api/wasm/graph?artifact_id=1&function=abc", 400),
        ("/api/wasm/graph?artifact_id=1&function=1&extra=1", 400),
        ("/api/wasm/functions?artifact_id=1&function=1", 400),
        ("/api/wasm/graph?artifact_id=1&function=0", 404),
        ("/api/wasm/graph?artifact_id=1&function=9", 404),
        ("/api/wasm/graph?artifact_id=2&function=1", 404),
    ] {
        let response = server.get(path).await;
        assert_eq!(response.status().as_u16(), expected, "{path}");
        let body: Value = response.json().await.unwrap();
        assert!(body["error"].is_string(), "{path}: {body}");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-wasm"))
        .arg("--artifacts")
        .arg(server.root.path().join("artifacts"))
        .args(["--artifact-id", "1", "--graph-function", "1"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let mut joined = graph.clone();
    joined.as_object_mut().unwrap().remove("analyst_names");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        joined
    );
    // A body whose final end became a nop is malformed, and the route says so.
    let mut bad = bytes.clone();
    let position = bad
        .windows(2)
        .position(|window| window == [0x0b, 0x0b])
        .unwrap();
    bad[position + 1] = 0x01;
    let hash = hex::encode(Sha256::digest(&bad));
    let artifact = json!({"protocol_version":1,"artifact_id":"3","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/bad.wasm","mime_type":"application/wasm","byte_size":bad.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bad);
    let response = server.get("/api/wasm/graph?artifact_id=3&function=1").await;
    assert_eq!(response.status().as_u16(), 422);
}

// The UI polls the library every 2 s for names an agent saved. An unchanged
// file answers its last ETag from one stat: here the file is unreadable, so
// any read would fail with 500. A write answers 200 with the new generation.
#[cfg(unix)]
#[tokio::test]
async fn unchanged_analyst_library_answers_its_etag_without_a_read() {
    use std::os::unix::fs::PermissionsExt;
    let server = Server::start().await;
    let notes = json!({"action":"replace_local_analyst_workspace","expected_generation":0,
        "folders":[{"id":1,"name":"Analyst Workspace","parent_id":null}],
        "files":[{"id":4,"folder_id":1,"name":"notes.md","kind":"scratchpad","language":"markdown","content":"keep"}]});
    assert_eq!(
        server
            .action("/api/local-analyst/actions", notes)
            .await
            .status()
            .as_u16(),
        200
    );
    let first = server.get("/api/local-analyst").await;
    let tag = first.headers()["etag"].to_str().unwrap().to_owned();
    let conditional = |tag: String| {
        server
            .client
            .get(format!("{}/api/local-analyst", server.url))
            .header("if-none-match", tag)
            .send()
    };
    let path = server.root.path().join("analyst.json");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    let unchanged = conditional(tag.clone()).await.unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        unchanged.status().as_u16(),
        304,
        "An unchanged library is not read"
    );
    assert_eq!(unchanged.headers()["etag"].to_str().unwrap(), tag);
    let set = json!({"action":"set_wasm_function_name","sha256":"a".repeat(64),"function":1,"name":"agent_named"});
    assert_eq!(
        server
            .action("/api/local-analyst/actions", set)
            .await
            .status()
            .as_u16(),
        200
    );
    let changed = conditional(tag.clone()).await.unwrap();
    assert_eq!(
        changed.status().as_u16(),
        200,
        "A write is seen on the next poll"
    );
    assert_ne!(changed.headers()["etag"].to_str().unwrap(), tag);
    let library: Value = changed.json().await.unwrap();
    assert_eq!(library["generation"], 2);
}

#[tokio::test]
async fn wasm_function_names_join_every_wasm_read_and_never_replace_captured_names() {
    let server = Server::start().await;
    let bytes = wat::parse_str(
        r#"(module (import "env" "log" (func (param i32)))
            (func $helper (result i32) i32.const 7)
            (func (export "run") (param f64) (result i32) call $helper))"#,
    )
    .unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    server.file("events.jsonl", b"");
    // Unnamed: every read says there is no names document and joins nothing.
    let body = assert_contract_response(
        server.get("/api/wasm?artifact_id=1").await,
        "get",
        "/api/wasm",
        200,
    )
    .await;
    let report: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(report["analyst_names"]["status"], "none");
    assert!(
        report["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row.get("analyst_name").is_none())
    );
    let call = report["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["text"].as_str().is_some_and(|t| t.starts_with("call ")))
        .unwrap()
        .clone();
    assert_eq!(
        call["target_function_index"], 1,
        "A direct callee is structure"
    );
    // An unrelated Analyst file must survive the narrow write.
    let notes = json!({"action":"replace_local_analyst_workspace","expected_generation":0,
        "folders":[{"id":1,"name":"Analyst Workspace","parent_id":null}],
        "files":[{"id":4,"folder_id":1,"name":"notes.md","kind":"scratchpad","language":"markdown","content":"keep"}]});
    assert_eq!(
        server
            .action("/api/local-analyst/actions", notes)
            .await
            .status()
            .as_u16(),
        200
    );
    let set = |function: u32, name: &str, expected: Value| json!({"action":"set_wasm_function_name","sha256":hash,"function":function,"name":name,"expected_name":expected});
    let body = assert_contract_response(
        server
            .action(
                "/api/local-analyst/actions",
                set(1, "encode_payload", Value::Null),
            )
            .await,
        "post",
        "/api/local-analyst/actions",
        200,
    )
    .await;
    let result: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(result["key"], format!("wasm-function:{hash}:1"));
    assert_eq!(result["changed"], true);
    assert_contract_response(
        server
            .action(
                "/api/local-analyst/actions",
                set(0, "host_log", Value::Null),
            )
            .await,
        "post",
        "/api/local-analyst/actions",
        200,
    )
    .await;
    // A stale expectation writes nothing.
    assert_contract_response(
        server
            .action("/api/local-analyst/actions", set(1, "other", Value::Null))
            .await,
        "post",
        "/api/local-analyst/actions",
        409,
    )
    .await;
    for bad in [
        json!({"action":"set_wasm_function_name","sha256":"ABC","function":1,"name":"x"}),
        json!({"action":"set_wasm_function_name","sha256":hash,"function":-1,"name":"x"}),
        json!({"action":"set_wasm_function_name","sha256":hash,"function":1,"name":"a\u{202e}b"}),
        json!({"action":"set_wasm_function_name","sha256":hash,"function":1,"name":"x","extra":1}),
    ] {
        assert_contract_response(
            server.action("/api/local-analyst/actions", bad).await,
            "post",
            "/api/local-analyst/actions",
            400,
        )
        .await;
    }
    let library: Value = server.get("/api/local-analyst").await.json().await.unwrap();
    assert!(
        library["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| file["content"] == "keep")
    );
    // Inspect: headers by function_index, call rows by their target.
    let body = assert_contract_response(
        server.get("/api/wasm?artifact_id=1").await,
        "get",
        "/api/wasm",
        200,
    )
    .await;
    let report: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(report["analyst_names"]["status"], "ready");
    assert_eq!(
        report["analyst_names"]["functions"],
        json!([[0, "host_log"], [1, "encode_payload"]])
    );
    let rows = report["rows"].as_array().unwrap();
    let header = rows
        .iter()
        .find(|row| row["kind"] == "function" && row["function_index"] == 1)
        .unwrap();
    assert_eq!(header["analyst_name"], "encode_payload");
    // Each function has its own type, and its header sits at its own body,
    // so a name keyed on a wrong index (one that drops the imports) fails.
    assert_eq!(
        header["text"], "func 1 (type 1)",
        "Captured text is unchanged"
    );
    let bodies: Vec<usize> = wasmparser::Parser::new(0)
        .parse_all(&bytes)
        .filter_map(|payload| match payload.unwrap() {
            wasmparser::Payload::CodeSectionEntry(body) => Some(body.range().start),
            _ => None,
        })
        .collect();
    assert_eq!(header["byte_offset"], bodies[0], "func 1 is the first body");
    let run = rows
        .iter()
        .find(|row| row["kind"] == "function" && row["function_index"] == 2)
        .unwrap();
    assert_eq!(run["text"], "func 2 (type 2)");
    assert_eq!(run["byte_offset"], bodies[1]);
    assert!(run.get("analyst_name").is_none());
    let import = rows.iter().find(|row| row["kind"] == "import").unwrap();
    assert_eq!(import["analyst_name"], "host_log");
    let call = rows
        .iter()
        .find(|row| row["target_function_index"] == 1)
        .unwrap();
    assert_eq!(call["target_analyst_name"], "encode_payload");
    assert!(
        call.get("analyst_name").is_none(),
        "A body row is not its function's header"
    );
    let windowed: Value = server
        .get("/api/wasm?artifact_id=1&row_offset=0&row_limit=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        windowed["analyst_names"]["functions"]
            .as_array()
            .unwrap()
            .len(),
        2,
        "A row window keeps the module's names"
    );
    // The function list keeps captured names separate.
    let body = assert_contract_response(
        server.get("/api/wasm/functions?artifact_id=1").await,
        "get",
        "/api/wasm/functions",
        200,
    )
    .await;
    let index: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        index["names"],
        json!([[1, "helper"], [2, "run"]]),
        "The name section stays as decoded"
    );
    assert_eq!(
        index["analyst_names"]["functions"],
        json!([[0, "host_log"], [1, "encode_payload"]])
    );
    let body = assert_contract_response(
        server.get("/api/wasm/graph?artifact_id=1&function=1").await,
        "get",
        "/api/wasm/graph",
        200,
    )
    .await;
    let graph: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(graph["analyst_name"], "encode_payload");
    let body = assert_contract_response(
        server.get("/api/wasm/graph?artifact_id=1&function=2").await,
        "get",
        "/api/wasm/graph",
        200,
    )
    .await;
    let graph: Value = serde_json::from_slice(&body).unwrap();
    assert!(graph.get("analyst_name").is_none());
    assert_eq!(
        graph["analyst_names"]["functions"][1],
        json!([1, "encode_payload"])
    );
    // The readable view: the named function carries its name beside the
    // module's, and a caller's text keeps the module's name for the call.
    let body = assert_contract_response(
        server
            .get("/api/wasm/pseudocode?artifact_id=1&function=1")
            .await,
        "get",
        "/api/wasm/pseudocode",
        200,
    )
    .await;
    let lift: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(lift["analyst_name"], "encode_payload");
    assert_eq!(lift["name"], "helper");
    assert_eq!(lift["analyst_names"]["status"], "ready");
    let body = assert_contract_response(
        server
            .get("/api/wasm/pseudocode?artifact_id=1&function=2")
            .await,
        "get",
        "/api/wasm/pseudocode",
        200,
    )
    .await;
    let lift: Value = serde_json::from_slice(&body).unwrap();
    assert!(lift.get("analyst_name").is_none());
    assert_eq!(
        lift["analyst_names"]["functions"][1],
        json!([1, "encode_payload"])
    );
    assert!(
        lift["text"].as_str().unwrap().contains("return helper()"),
        "{}",
        lift["text"]
    );
    assert_eq!(lift["callees"], json!([[1, "helper", "name_section"]]));
    // Cross-references: the selected function and the rows that name one.
    let helper_offset = index["functions"][0][1].as_u64().unwrap();
    let route =
        format!("/api/xrefs?kind=artifact&session_id=1&artifact_id=1&byte_offset={helper_offset}");
    let body = assert_contract_response(server.get(&route).await, "get", "/api/xrefs", 200).await;
    let xrefs: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(xrefs["selection"]["wasm_sha256"], hash);
    assert_eq!(xrefs["selection"]["function_index"], 1);
    assert_eq!(xrefs["selection"]["analyst_name"], "encode_payload");
    let caller = xrefs["pages"]["in"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["kind"] == "wasm_call")
        .unwrap();
    assert_eq!(caller["function_index"], 2);
    assert_eq!(
        caller["name"], "run",
        "The captured export name stays the row name"
    );
    assert!(caller.get("analyst_name").is_none());
    // Other bytes are another module: no name follows a different digest.
    let other = wat::parse_str(r#"(module (func) (func (export "x")))"#).unwrap();
    let other_hash = hex::encode(Sha256::digest(&other));
    let second = json!({"protocol_version":1,"artifact_id":"2","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":other.len(),"sha256":other_hash,"sensitive":false,"content_path":format!("blobs/{other_hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n{second}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{other_hash}.bin"), &other);
    let report: Value = server
        .get("/api/wasm?artifact_id=2")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(report["analyst_names"]["functions"], json!([]));
    // Clearing the last name returns the document to version 1.
    for (function, name) in [(1, "encode_payload"), (0, "host_log")] {
        assert_contract_response(
            server
                .action("/api/local-analyst/actions", set(function, "", json!(name)))
                .await,
            "post",
            "/api/local-analyst/actions",
            200,
        )
        .await;
    }
    let report: Value = server
        .get("/api/wasm?artifact_id=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(report["analyst_names"]["functions"], json!([]));
    // A malformed names document joins nothing and is never overwritten.
    let library: Value = server.get("/api/local-analyst").await.json().await.unwrap();
    let mut files: Vec<Value> = library["files"].as_array().unwrap().iter().map(|file| json!({"id":file["id"],"folder_id":file["folder_id"],"name":file["name"],"kind":file["kind"],"language":file["language"],"content":file["content"]})).collect();
    for file in &mut files {
        if file["name"] == "Evidence names.reb-names.json" {
            file["content"] =
                json!("{\"document_kind\":\"reb-evidence-names\",\"contract_version\":9}");
        }
    }
    let replace = json!({"action":"replace_local_analyst_workspace","expected_generation":library["generation"],"folders":library["folders"],"files":files});
    assert_eq!(
        server
            .action("/api/local-analyst/actions", replace)
            .await
            .status()
            .as_u16(),
        200
    );
    let report: Value = server
        .get("/api/wasm?artifact_id=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(report["analyst_names"]["status"], "malformed");
    assert_contract_response(
        server
            .action("/api/local-analyst/actions", set(1, "x", Value::Null))
            .await,
        "post",
        "/api/local-analyst/actions",
        409,
    )
    .await;
}

#[tokio::test]
async fn wasm_runs_need_confirmation_run_offline_and_store_derived_records() {
    let server = Server::start().await;
    let spec = specification();
    let source = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/fixtures/wasm-runs/imports.wat"),
    )
    .unwrap();
    let bytes = wat::parse_str(&source).unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    let manifest = std::fs::read(server.root.path().join("artifacts/manifest.jsonl")).unwrap();
    let run = json!({"artifact_id":"1","sha256":hash,"export":"mix",
        "args":[{"type":"i32","value":"3"}],
        "imports":[{"module":"env","field":"now","results":[{"type":"f64","value":"10"}]},
            {"module":"env","field":"random","results":[{"type":"i32","value":"4"}]}],
        "expect":{"results":[{"type":"i32","value":"17"}]}});
    // No confirmation, a false one, or a changed hash: refused, nothing stored.
    let mut unconfirmed = run.clone();
    let body = assert_contract_response(
        server.action("/api/wasm/runs", unconfirmed.clone()).await,
        "post",
        "/api/wasm/runs",
        400,
    )
    .await;
    assert!(String::from_utf8_lossy(&body).contains("confirm_offline_execution"));
    unconfirmed["confirm_offline_execution"] = json!(false);
    assert_eq!(
        server.action("/api/wasm/runs", unconfirmed).await.status(),
        400
    );
    let mut confirmed = run.clone();
    confirmed["confirm_offline_execution"] = json!(true);
    let mut stale = confirmed.clone();
    stale["sha256"] = json!("0".repeat(64));
    assert_contract_response(
        server.action("/api/wasm/runs", stale).await,
        "post",
        "/api/wasm/runs",
        409,
    )
    .await;
    let mut missing = confirmed.clone();
    missing["artifact_id"] = json!("9");
    assert_contract_response(
        server.action("/api/wasm/runs", missing).await,
        "post",
        "/api/wasm/runs",
        404,
    )
    .await;
    let empty: Value = server.get("/api/wasm/runs").await.json().await.unwrap();
    assert_eq!(empty["total"], 0);
    let record: Value = serde_json::from_slice(
        &assert_contract_response(
            server.action("/api/wasm/runs", confirmed.clone()).await,
            "post",
            "/api/wasm/runs",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(record["outcome"]["status"], "returned");
    assert_eq!(record["results"][0]["value"], "17");
    assert_eq!(record["expectation"]["all_match"], true);
    assert_eq!(record["record_class"], "derived_experiment");
    assert_eq!(record["provenance"]["module_sha256"], hash);
    assert_eq!(record["provenance"]["interpreter"]["name"], "wasmi");
    assert_eq!(record["provenance"]["interpreter"]["jit"], false);
    assert_eq!(record["import_calls_total"], 3);
    assert_eq!(record["stored"], true);
    assert!(record["request"].get("confirm_offline_execution").is_none());
    // The same inputs give the same digest; the captured evidence is untouched.
    let mut unstubbed = confirmed.clone();
    unstubbed["imports"] = json!([]);
    let trapped: Value = server
        .action("/api/wasm/runs", unstubbed)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(trapped["outcome"]["status"], "import_trap");
    assert_eq!(trapped["outcome"]["import"]["field"], "now");
    assert_ne!(
        trapped["provenance"]["inputs_digest"],
        record["provenance"]["inputs_digest"]
    );
    assert_eq!(
        std::fs::read(server.root.path().join("artifacts/manifest.jsonl")).unwrap(),
        manifest
    );
    assert_eq!(
        std::fs::read(
            server
                .root
                .path()
                .join(format!("artifacts/blobs/{hash}.bin"))
        )
        .unwrap(),
        bytes
    );
    let listed: Value = serde_json::from_slice(
        &assert_contract_response(
            server.get("/api/wasm/runs?artifact_id=1&limit=1").await,
            "get",
            "/api/wasm/runs",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(listed["total"], 2);
    assert_eq!(listed["runs"].as_array().unwrap().len(), 1);
    assert_eq!(listed["runs"][0]["run_id"], trapped["run_id"]);
    assert_schema(
        &spec,
        &spec["components"]["schemas"]["WasmRuns"],
        &listed,
        "wasm runs",
    );
    for route in [
        "/api/wasm/runs?limit=0",
        "/api/wasm/runs?limit=65",
        "/api/wasm/runs?artifact_id=01",
        "/api/wasm/runs?extra=1",
    ] {
        assert_contract_response(server.get(route).await, "get", "/api/wasm/runs", 400).await;
    }
    // A malformed module is a named 422, never a run.
    let bad = b"\0asm\x01\0\0\0\x01\x09".to_vec();
    let bad_hash = hex::encode(Sha256::digest(&bad));
    let artifact = json!({"protocol_version":1,"artifact_id":"2","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/bad.wasm","mime_type":"application/wasm","byte_size":bad.len(),"sha256":bad_hash,"sensitive":false,"content_path":format!("blobs/{bad_hash}.bin")});
    let mut manifest = manifest.clone();
    manifest.extend_from_slice(format!("{artifact}\n").as_bytes());
    server.file("artifacts/manifest.jsonl", &manifest);
    server.file(&format!("artifacts/blobs/{bad_hash}.bin"), &bad);
    let mut malformed = confirmed.clone();
    malformed["artifact_id"] = json!("2");
    malformed["sha256"] = json!(bad_hash);
    let body = assert_contract_response(
        server.action("/api/wasm/runs", malformed).await,
        "post",
        "/api/wasm/runs",
        422,
    )
    .await;
    assert!(String::from_utf8_lossy(&body).contains("malformed"));
    let after: Value = server.get("/api/wasm/runs").await.json().await.unwrap();
    assert_eq!(after["total"], 2);
}

#[tokio::test]
async fn wasm_run_reads_of_any_size_are_read_whole_in_pages() {
    // Reads were refused past 32 KiB in total and writes past 256 KiB, in a
    // request body of at most 1 MiB, so that a record fit what reb-api mcp
    // inlines. A second run while one was in progress got 409.
    let server = Server::start().await;
    let bytes = wat::parse_str(
        r#"(module (memory 64) (func (export "run")) (func (export "spin") (loop $l (br $l))))"#,
    )
    .unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    let mib = 1usize << 20;
    let pattern = (0..2 * mib)
        .map(|i| (i * 13 % 251) as u8)
        .collect::<Vec<_>>();
    let run = json!({"artifact_id":"1","sha256":hash,"export":"run","confirm_offline_execution":true,
        "memory_writes":[{"offset":0,"hex":hex::encode(&pattern)}],
        "memory_reads":[{"offset":0,"length":2 * mib},{"offset":0,"length":2 * mib},{"offset":mib,"length":3 * mib}],
        "expect":{"memory":[{"read":0,"hex":hex::encode(&pattern)}]}});
    let started = std::time::Instant::now();
    let record: Value = serde_json::from_slice(
        &assert_contract_response(
            server.action("/api/wasm/runs", run).await,
            "post",
            "/api/wasm/runs",
            200,
        )
        .await,
    )
    .unwrap();
    eprintln!(
        "a run with a 2 MiB write and 7 MiB of reads took {:?}",
        started.elapsed()
    );
    assert_eq!(record["stored"], true, "{}", record["store_error"]);
    assert_eq!(record["expectation"]["all_match"], true);
    assert_eq!(record["size_trimmed"], json!([]));
    // Three reads of 7 MiB in all cover the first 4 MiB once.
    assert_eq!(record["memory_snapshot"]["byte_size"], 4 * mib);
    assert!(
        record["memory_reads"]
            .as_array()
            .unwrap()
            .iter()
            .all(|read| read["status"] == "read" && read.get("hex").is_none())
    );
    let run_id = record["run_id"].as_str().unwrap().to_owned();
    let mut whole = Vec::new();
    let mut start = 0;
    let mut pages = 0;
    loop {
        let route = format!("/api/wasm/runs/memory?run_id={run_id}&read=0&start={start}");
        let page: Value = serde_json::from_slice(
            &assert_contract_response(
                server.get(&route).await,
                "get",
                "/api/wasm/runs/memory",
                200,
            )
            .await,
        )
        .unwrap();
        assert_eq!(page["total"], 2 * mib);
        whole.extend(hex::decode(page["hex"].as_str().unwrap()).unwrap());
        pages += 1;
        match page["next_start"].as_u64() {
            Some(next) => start = next,
            None => break,
        }
    }
    assert_eq!(pages, 64, "32 KiB pages by default");
    assert_eq!(whole, pattern);
    assert_eq!(
        hex::encode(Sha256::digest(&whole)),
        record["memory_reads"][0]["sha256"]
    );
    // The same bytes through reb-api, as one 3 MiB page.
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "get_wasm_run_memory",
            "--read-only",
            "--base-url",
            &server.url,
            "--param",
            &format!("run_id={run_id}"),
            "--param",
            "read=2",
            "--param",
            &format!("length={}", 3 * mib),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let page: Value = serde_json::from_slice(&output.stdout).unwrap();
    let shifted = hex::decode(page["hex"].as_str().unwrap()).unwrap();
    assert_eq!(page["next_start"], Value::Null);
    assert_eq!(&shifted[..mib], &pattern[mib..]);
    assert!(shifted[mib..].iter().all(|&byte| byte == 0));
    assert_eq!(
        hex::encode(Sha256::digest(&shifted)),
        record["memory_reads"][2]["sha256"]
    );
    for (route, status) in [
        (format!("/api/wasm/runs/memory?run_id={run_id}&read=3"), 404),
        (
            "/api/wasm/runs/memory?run_id=wr-1-00&read=0".to_owned(),
            404,
        ),
        (
            format!(
                "/api/wasm/runs/memory?run_id={run_id}&read=0&start={}",
                2 * mib + 1
            ),
            400,
        ),
        (
            format!("/api/wasm/runs/memory?run_id={run_id}&read=0&length=0"),
            400,
        ),
        (format!("/api/wasm/runs/memory?run_id={run_id}"), 400),
        ("/api/wasm/runs/memory?run_id=..%2Fx&read=0".to_owned(), 400),
    ] {
        assert_contract_response(
            server.get(&route).await,
            "get",
            "/api/wasm/runs/memory",
            status,
        )
        .await;
    }
    // Two runs at once: the second waits its turn instead of being refused.
    let spin = json!({"artifact_id":"1","sha256":hash,"export":"spin","confirm_offline_execution":true,
        "limits":{"deadline_ms":300,"fuel":10_000_000_000u64}});
    let (first, second) = tokio::join!(
        server.action("/api/wasm/runs", spin.clone()),
        server.action("/api/wasm/runs", spin)
    );
    for response in [first, second] {
        let record: Value = serde_json::from_slice(
            &assert_contract_response(response, "post", "/api/wasm/runs", 200).await,
        )
        .unwrap();
        assert_eq!(record["outcome"]["status"], "deadline_exceeded");
    }
}

#[tokio::test]
async fn an_unreadable_wasm_run_store_is_an_integrity_error_and_is_moved_aside() {
    // A corrupt store made every later run stored:false and the listing a 400
    // request error, with no way back short of finding the file.
    let server = Server::start().await;
    let bytes =
        wat::parse_str(r#"(module (func (export "run") (result i32) i32.const 7))"#).unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    server.file("artifacts/analysis/wasm-runs-v1.json", b"{not json");
    let body = assert_contract_response(
        server.get("/api/wasm/runs").await,
        "get",
        "/api/wasm/runs",
        500,
    )
    .await;
    let error: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(error["code"], "artifact_integrity", "{error}");
    assert!(
        error["error"].as_str().unwrap().contains("move it aside"),
        "{error}"
    );
    let run =
        json!({"artifact_id":"1","sha256":hash,"export":"run","confirm_offline_execution":true});
    let record: Value = serde_json::from_slice(
        &assert_contract_response(
            server.action("/api/wasm/runs", run).await,
            "post",
            "/api/wasm/runs",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(record["stored"], true, "{record}");
    let notice = record["store_notice"].as_str().unwrap();
    assert!(notice.contains("wasm-runs-v1.json.unreadable-"), "{notice}");
    let analysis = server.root.path().join("artifacts/analysis");
    let moved = std::fs::read_dir(&analysis)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().contains(".unreadable-"))
        .expect("the unreadable store was kept under a new name");
    assert_eq!(std::fs::read(moved).unwrap(), b"{not json");
    let listed: Value = server.get("/api/wasm/runs").await.json().await.unwrap();
    assert_eq!(listed["total"], 1, "{listed}");
}

#[tokio::test]
async fn wasm_identification_route_matches_its_contract_and_the_cli() {
    let server = Server::start().await;
    let bytes = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/fixtures/wasm-identification/rust-wasm-bindgen.wasm"),
    )
    .unwrap();
    let store = |id: &str, kind: &str, bytes: &[u8]| {
        let hash = hex::encode(Sha256::digest(bytes));
        server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
        json!({"protocol_version":1,"artifact_id":id,"session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":kind,"url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")})
    };
    let mut malformed = bytes.clone();
    malformed.truncate(40);
    // Four producers sections of 16 values and four target_features sections
    // of 32 features: every list is capped across sections, as the schema says.
    let leb = |value: usize| {
        let mut out = Vec::new();
        let mut value = value;
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    };
    let name = |text: &str| [leb(text.len()), text.as_bytes().to_vec()].concat();
    let custom = |section: &str, payload: Vec<u8>| {
        let body = [name(section), payload].concat();
        [vec![0], leb(body.len()), body].concat()
    };
    let mut features = leb(32);
    for index in 0..32 {
        features.extend([vec![b'+'], name(&format!("f{index:02}"))].concat());
    }
    let mut values = leb(16);
    for index in 0..16 {
        values.extend([name(&format!("tool{index}")), name("1")].concat());
    }
    let producers = [leb(1), name("processed-by"), values].concat();
    let mut declared = b"\0asm\x01\0\0\0".to_vec();
    for _ in 0..4 {
        declared.extend(custom("target_features", features.clone()));
    }
    for _ in 0..4 {
        declared.extend(custom("producers", producers.clone()));
    }
    let manifest = [
        store("1", "wasm", &bytes),
        store("2", "javascript", b"let a = 1;"),
        store("3", "wasm", &malformed),
        store("4", "wasm", &declared),
    ];
    server.file(
        "artifacts/manifest.jsonl",
        manifest
            .iter()
            .map(|row| format!("{row}\n"))
            .collect::<String>()
            .as_bytes(),
    );
    let route = "/api/wasm/identification";
    let body = assert_contract_response(
        server.get(&format!("{route}?artifact_id=4")).await,
        "get",
        route,
        200,
    )
    .await;
    let capped: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        capped["toolchain"]["producers"].as_array().unwrap().len(),
        16
    );
    assert_eq!(
        capped["toolchain"]["target_features"]
            .as_array()
            .unwrap()
            .len(),
        32
    );
    assert_eq!(capped["status"], "partial", "{capped:#}");
    let body = assert_contract_response(
        server.get(&format!("{route}?artifact_id=1")).await,
        "get",
        route,
        200,
    )
    .await;
    let report: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(report["schema"], "wasm-identification-v1");
    assert_eq!(report["artifact_id"], "1");
    assert_eq!(report["status"], "complete");
    assert!(
        report["summary"]["toolchains"]
            .as_array()
            .unwrap()
            .contains(&json!("wasm-bindgen"))
    );
    assert_eq!(report["functions"]["suggestions"][0][1], "JS glue: fetch");
    let page: Value = server
        .get(&format!("{route}?artifact_id=1&row_offset=2&row_limit=1"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(page["functions"]["suggestion_window"]["rows"], 1);
    assert_eq!(page["functions"]["suggestion_window"]["next_offset"], 3);
    assert_eq!(page["constants"], report["constants"]);
    for (query, status) in [
        ("", 400),
        ("?artifact_id=1&function=1", 400),
        ("?artifact_id=1&row_limit=0", 400),
        ("?artifact_id=1&row_limit=1025", 400),
        ("?artifact_id=1&row_offset=999", 400),
        ("?artifact_id=2", 400),
        ("?artifact_id=9", 404),
        ("?artifact_id=3", 422),
    ] {
        let body = assert_contract_response(
            server.get(&format!("{route}{query}")).await,
            "get",
            route,
            status,
        )
        .await;
        let error: Value = serde_json::from_slice(&body).unwrap();
        assert!(error["error"].is_string(), "{query}: {error}");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-wasm"))
        .arg("--artifacts")
        .arg(server.root.path().join("artifacts"))
        .args(["--artifact-id", "1", "--identification"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        report
    );
}

#[tokio::test]
async fn wasm_pseudocode_route_lifts_one_function_in_windows_and_refuses_bad_input() {
    let server = Server::start().await;
    let bytes = wat::parse_str(
        r#"(module (import "env" "log" (func (param i32))) (memory 1)
            (func (export "run") (param i32) (result i32) (local i32)
              local.get 0 i32.load offset=8 i32.const 1 i32.add local.set 1
              local.get 1 call 0
              local.get 1))"#,
    )
    .unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    let body = assert_contract_response(
        server
            .get("/api/wasm/pseudocode?artifact_id=1&function=1")
            .await,
        "get",
        "/api/wasm/pseudocode",
        200,
    )
    .await;
    let lift: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(lift["schema"], "wasm-pseudocode-v1");
    assert_eq!(lift["sha256"], hash.as_str());
    assert_eq!(lift["status"], "complete");
    assert_eq!(lift["name"], "run");
    assert_eq!(lift["lifted_instructions"], lift["instruction_count"]);
    let text = lift["text"].as_str().unwrap();
    assert!(text.contains("l1 = i32.load(p0, offset 8) + 1"), "{text}");
    assert!(text.contains("env.log(l1)"), "{text}");
    assert_eq!(lift["callees"], json!([[0, "env.log", "import"]]));
    // A window pages the same lines.
    let page: Value = server
        .get("/api/wasm/pseudocode?artifact_id=1&function=1&line_offset=1&line_limit=2")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(page["window"]["lines"], 2);
    assert_eq!(page["window"]["next_line_offset"], 3);
    assert_eq!(page["lines"][0], lift["lines"][1]);
    for (path, expected) in [
        ("/api/wasm/pseudocode?artifact_id=1", 400),
        ("/api/wasm/pseudocode?artifact_id=1&function=abc", 400),
        ("/api/wasm/pseudocode?artifact_id=1&function=1&extra=1", 400),
        (
            "/api/wasm/pseudocode?artifact_id=1&function=1&line_limit=0",
            400,
        ),
        (
            "/api/wasm/pseudocode?artifact_id=1&function=1&line_limit=2001",
            400,
        ),
        (
            "/api/wasm/pseudocode?artifact_id=1&function=1&line_offset=999",
            400,
        ),
        ("/api/wasm/pseudocode?artifact_id=1&function=0", 404),
        ("/api/wasm/pseudocode?artifact_id=1&function=9", 404),
        ("/api/wasm/pseudocode?artifact_id=2&function=1", 404),
    ] {
        let response = server.get(path).await;
        assert_eq!(response.status().as_u16(), expected, "{path}");
        let body: Value = response.json().await.unwrap();
        assert!(body["error"].is_string(), "{path}: {body}");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-wasm"))
        .arg("--artifacts")
        .arg(server.root.path().join("artifacts"))
        .args(["--artifact-id", "1", "--pseudocode-function", "1"])
        .output()
        .unwrap();
    assert!(output.status.success());
    // Only the loopback route joins researcher names; the CLI is otherwise
    // the same document.
    let mut joined = lift.clone();
    assert_eq!(joined["analyst_names"]["status"], "none");
    joined.as_object_mut().unwrap().remove("analyst_names");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        joined
    );
    // A body whose final end became a nop is malformed, and the route says so.
    let mut bad = bytes.clone();
    let position = bad.iter().rposition(|byte| *byte == 0x0b).unwrap();
    bad[position] = 0x01;
    let hash = hex::encode(Sha256::digest(&bad));
    let artifact = json!({"protocol_version":1,"artifact_id":"3","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/bad.wasm","mime_type":"application/wasm","byte_size":bad.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bad);
    assert_contract_response(
        server
            .get("/api/wasm/pseudocode?artifact_id=3&function=1")
            .await,
        "get",
        "/api/wasm/pseudocode",
        422,
    )
    .await;
}

#[tokio::test]
async fn wasm_value_flow_route_matches_its_contract_and_the_native_helper() {
    let server = Server::start().await;
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/fixtures/wasm-value-flow/value-flow.wasm"
    ))
    .unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/value-flow.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    let response = server
        .get("/api/wasm/value-flow?artifact_id=1&function=2&local=0&interprocedural=true")
        .await;
    assert_eq!(response.status().as_u16(), 200);
    let flow: Value = response.json().await.unwrap();
    let spec = specification();
    assert_schema(
        &spec,
        &spec["components"]["schemas"]["WasmValueFlow"],
        &flow,
        "value flow",
    );
    assert_eq!(flow["schema"], "wasm-value-flow-v2");
    assert_eq!(flow["sha256"], hash);
    assert_eq!(flow["complete"], false);
    assert!(flow["node_count"].as_u64().unwrap() > 10);
    assert!(
        flow["callers"]["count"].as_u64().unwrap() >= 1,
        "{}",
        flow["callers"]
    );
    let sites = server
        .get("/api/wasm/call-sites?artifact_id=1&function=2")
        .await;
    assert_eq!(sites.status().as_u16(), 200);
    let sites: Value = sites.json().await.unwrap();
    assert_schema(
        &spec,
        &spec["components"]["schemas"]["WasmCallSites"],
        &sites,
        "call sites",
    );
    assert_eq!(sites["schema"], "wasm-call-sites-v1");
    assert_eq!(sites["count"], 1);
    let page = server
        .get("/api/wasm/value-flow?artifact_id=1&function=2&local=0&node_limit=2&source_limit=1&join_limit=1")
        .await;
    assert_eq!(page.status().as_u16(), 200);
    let page: Value = page.json().await.unwrap();
    assert_schema(
        &spec,
        &spec["components"]["schemas"]["WasmValueFlow"],
        &page,
        "value flow page",
    );
    assert_eq!(page["nodes"].as_array().unwrap().len(), 2);
    assert_eq!(page["node_count"], flow["node_count"]);
    let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-wasm"))
        .arg("--artifacts")
        .arg(server.root.path().join("artifacts"))
        .args([
            "--artifact-id",
            "1",
            "--value-flow",
            "function=2&local=0&interprocedural=true",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        flow
    );
    for (path, expected) in [
        ("/api/wasm/value-flow?function=2&local=0", 400),
        ("/api/wasm/value-flow?artifact_id=1&local=0", 400),
        ("/api/wasm/value-flow?artifact_id=1&function=2", 400),
        (
            "/api/wasm/value-flow?artifact_id=1&function=2&local=0&extra=1",
            400,
        ),
        (
            "/api/wasm/value-flow?artifact_id=1&function=2&offset=1",
            404,
        ),
        ("/api/wasm/value-flow?artifact_id=1&function=0&local=0", 404),
        ("/api/wasm/value-flow?artifact_id=2&function=2&local=0", 404),
        (
            "/api/wasm/value-flow?artifact_id=1&function=2&local=0&node_limit=0",
            400,
        ),
        ("/api/wasm/call-sites?artifact_id=1", 400),
        ("/api/wasm/call-sites?artifact_id=1&function=99", 404),
        ("/api/wasm/call-sites?artifact_id=1&function=2&extra=1", 400),
    ] {
        let response = server.get(path).await;
        assert_eq!(response.status().as_u16(), expected, "{path}");
        let body: Value = response.json().await.unwrap();
        assert!(body["error"].is_string(), "{path}: {body}");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-wasm"))
        .arg("--artifacts")
        .arg(server.root.path().join("artifacts"))
        .args([
            "--artifact-id",
            "1",
            "--value-flow",
            "artifact_id=1&function=2&local=0",
        ])
        .output()
        .unwrap();
    let refused: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(refused["status"], 400, "{refused}");
}

#[tokio::test]
async fn wasm_section_requests_reach_late_tables_and_declare_what_they_left_out() {
    let server = Server::start().await;
    fn leb(mut n: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        loop {
            let byte = (n & 127) as u8;
            n >>= 7;
            bytes.push(byte | if n > 0 { 128 } else { 0 });
            if n == 0 {
                break;
            }
        }
        bytes
    }
    fn section(module: &mut Vec<u8>, id: u8, data: &[u8]) {
        module.push(id);
        module.extend(leb(data.len()));
        module.extend(data);
    }
    // A module shaped like a captured one: a few types, one import, many
    // declared functions, an export naming the last of them, bodies large
    // enough to exhaust the row budget, and data and custom sections that the
    // binary format places after the code section.
    fn module(functions: usize, nops: usize) -> Vec<u8> {
        assert!((1..128).contains(&functions), "single-byte LEB fixture");
        let mut bytes = b"\0asm\x01\0\0\0".to_vec();
        section(&mut bytes, 1, &[2, 0x60, 0, 0, 0x60, 0, 1, 0x7f]);
        section(
            &mut bytes,
            2,
            &[1, 3, b'e', b'n', b'v', 4, b's', b'e', b'e', b'd', 0, 0],
        );
        let mut declarations = vec![functions as u8];
        declarations.extend(std::iter::repeat_n(1u8, functions));
        section(&mut bytes, 3, &declarations);
        section(
            &mut bytes,
            7,
            &[1, 4, b'l', b'a', b's', b't', 0, functions as u8],
        );
        let mut body = vec![0];
        body.extend(std::iter::repeat_n(1u8, nops));
        body.push(0x0b);
        let mut code = vec![functions as u8];
        for _ in 0..functions {
            code.extend(leb(body.len()));
            code.extend(&body);
        }
        section(&mut bytes, 10, &code);
        section(&mut bytes, 11, &[1, 0, 0x41, 0, 0x0b, 3, 1, 2, 3]);
        section(&mut bytes, 0, &[4, b'n', b'a', b'm', b'e', 0xaa, 0xbb]);
        bytes
    }
    let put = |bytes: &[u8]| {
        let hash = hex::encode(Sha256::digest(bytes));
        let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
        server.file(
            "artifacts/manifest.jsonl",
            format!("{artifact}\n").as_bytes(),
        );
        server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
    };
    let spec = specification();
    let contract = |document: &Value, label: &str| {
        assert_schema(
            &spec,
            &spec["components"]["schemas"]["WasmInspection"],
            document,
            label,
        )
    };
    let inspect = async |query: &str| -> Value {
        let response = server.get(&format!("/api/wasm?artifact_id=1{query}")).await;
        assert_eq!(response.status(), 200, "{query}");
        response.json().await.unwrap()
    };
    let kinds = |document: &Value, kind: &str| -> Vec<Value> {
        document["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["kind"] == kind)
            .cloned()
            .collect()
    };

    // An unscoped request decodes the whole module, past the 8,192 rows where
    // version 1 stopped inside the code section, and pages reach the sections
    // the format places after it.
    put(&module(40, 250));
    let first = inspect("").await;
    contract(&first, "unscoped");
    assert_eq!(first["status"], "decoded");
    assert_eq!(
        first["coverage"],
        json!({"requested_sections":null,
            "analyzed_sections":["custom","type","import","function","export","code","data"],
            "excluded_sections":[],"truncated_sections":[],"section_map_complete":true})
    );
    let mut rows = Vec::new();
    let mut next = Some(0);
    while let Some(offset) = next {
        let window = inspect(&format!("&row_offset={offset}")).await;
        contract(&window, "unscoped window");
        rows.extend(window["rows"].as_array().unwrap().iter().cloned());
        next = window["row_window"]["next_offset"].as_u64();
    }
    assert!(rows.len() > 10_000);
    assert_eq!(
        rows.len() as u64,
        first["row_window"]["total_rows"].as_u64().unwrap()
    );
    let whole = json!({"rows": rows});
    assert_eq!(kinds(&whole, "data").len(), 1);
    assert_eq!(kinds(&whole, "custom").len(), 1);
    assert_eq!(kinds(&whole, "export").len(), 1);
    // Declarations are rows wherever the function section is selected.
    assert_eq!(kinds(&whole, "declaration").len(), 40);
    assert!(
        whole["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["text"].as_str().unwrap().starts_with("data section")),
        "The traversal names every section it reached"
    );

    // Scoping to the static tables resolves an export to its declared type
    // without decoding one function body.
    let tables = inspect("&sections=type,import,function,export").await;
    contract(&tables, "static tables");
    assert_eq!(tables["status"], "partial");
    assert_eq!(
        tables["coverage"],
        json!({"requested_sections":["type","import","function","export"],
            "analyzed_sections":["type","import","function","export"],
            "excluded_sections":["custom","code","data"],
            "truncated_sections":[],"section_map_complete":true})
    );
    assert!(
        tables["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value
                == "Only the requested sections were decoded: type, import, function, export.")
    );
    assert_eq!(tables["instructions"], 0);
    assert_eq!(tables["defined_functions"], 40);
    assert_eq!(tables["imported_functions"], 1);
    assert!(kinds(&tables, "instruction").is_empty() && kinds(&tables, "local").is_empty());
    assert!(tables["rows"].as_array().unwrap().len() < 128);
    let exported = kinds(&tables, "export")
        .into_iter()
        .find(|row| row["text"].as_str().unwrap().contains("\"last\""))
        .unwrap();
    let index = exported["text"]
        .as_str()
        .unwrap()
        .rsplit(' ')
        .next()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    assert_eq!(index, 40);
    let declaration = kinds(&tables, "declaration")
        .into_iter()
        .find(|row| row["function_index"] == json!(index))
        .expect("the exported function's declared type is reachable");
    assert_eq!(declaration["text"], "func 40 declares type 1");
    assert!(
        kinds(&tables, "type")
            .iter()
            .any(|row| row["text"] == "type 1: () -> (i32)")
    );

    // Sections the code section would otherwise hide are reachable on request.
    let late = inspect("&sections=data,custom").await;
    contract(&late, "late sections");
    assert_eq!(
        late["coverage"],
        json!({"requested_sections":["custom","data"],
            "analyzed_sections":["custom","data"],
            "excluded_sections":["type","import","function","export","code"],
            "truncated_sections":[],"section_map_complete":true})
    );
    assert_eq!(late["instructions"], 0);
    assert_eq!(kinds(&late, "data").len(), 1);
    assert!(
        kinds(&late, "custom")[0]["text"]
            .as_str()
            .unwrap()
            .contains("name")
    );
    assert_eq!(late["status"], "partial");

    // The CLI reads the same filter through the same provider.
    let cli = |args: &[&str]| -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-wasm"))
            .arg("--artifacts")
            .arg(server.root.path().join("artifacts"))
            .args(["--artifact-id", "1"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success());
        serde_json::from_slice(&output.stdout).unwrap()
    };
    // Only the loopback route joins researcher names.
    let mut joined = late.clone();
    joined.as_object_mut().unwrap().remove("analyst_names");
    assert_eq!(cli(&["--sections", "data,custom"]), joined);
    assert_eq!(
        cli(&["--sections", "exports"])["status"],
        400,
        "The CLI refuses an unknown section instead of inspecting the whole module"
    );

    // A complete unscoped traversal still claims the whole module.
    put(&module(2, 1));
    let small = inspect("").await;
    contract(&small, "complete");
    assert_eq!(small["status"], "decoded");
    assert_eq!(small["omissions"], json!([]));
    assert_eq!(
        small["coverage"],
        json!({"requested_sections":null,
            "analyzed_sections":["custom","type","import","function","export","code","data"],
            "excluded_sections":[],"truncated_sections":[],"section_map_complete":true})
    );
    // Requesting every section is still a request, so it cannot claim decoded.
    let every = inspect("&sections=custom,type,import,function,export,code,data").await;
    contract(&every, "every present section");
    assert_eq!(every["status"], "partial");
    assert_eq!(
        every["coverage"]["analyzed_sections"],
        small["coverage"]["analyzed_sections"]
    );
    assert_eq!(every["coverage"]["excluded_sections"], json!([]));

    // A filter that cannot be read as written is refused, never widened.
    for query in [
        "&sections=",
        "&sections=exports",
        "&sections=export,",
        "&sections=,export",
        "&sections=Export",
        "&sections=export%20",
        "&sections=unknown",
        "&sections=export&sections=type",
        "&section=export",
        "&sections=code&limit=1",
    ] {
        assert_eq!(
            server
                .get(&format!("/api/wasm?artifact_id=1{query}"))
                .await
                .status(),
            400,
            "{query}"
        );
    }
    let repeated = std::iter::repeat_n("export", 32)
        .collect::<Vec<_>>()
        .join(",");
    assert!(repeated.len() > 128);
    assert_eq!(
        server
            .get(&format!("/api/wasm?artifact_id=1&sections={repeated}"))
            .await
            .status(),
        400
    );
}
#[tokio::test]
async fn error_reasons_preserve_http_text_targets_limits_and_cli_contracts() {
    let missing = tempfile::tempdir().unwrap();
    let server = Server::start_with_args(&[
        "--decoder".into(),
        missing.path().join("missing-helper").display().to_string(),
    ])
    .await;
    for (route, body, status, code, text) in [
        (
            "/api/decoder/actions",
            json!({"action":"jwt_inspect","protocol_version":1,"token":"synthetic_private_token"}),
            503,
            "dependency_unavailable",
            "The native decoder executable is unavailable",
        ),
        (
            "/api/decoder/actions",
            json!({"action":"jwt_verify","protocol_version":1,"token":"synthetic_private_token","secret":""}),
            400,
            "invalid_request",
            "JWT HMAC secret is empty, oversized, or contains controls",
        ),
        (
            "/api/native-console/actions",
            json!({"action":"targets","session_id":"1"}),
            409,
            "state_conflict",
            "Start a native console session first: send start with an authorized URL. No command was sent.",
        ),
    ] {
        let response = server.action(route, body).await;
        let bytes = assert_contract_response(response, "post", route, status).await;
        let result: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(result["code"], code);
        assert_eq!(result["error"], text);
        assert_eq!(result["details"], json!({}));
        assert!(!result.to_string().contains("synthetic_private"));
        assert!(result.get("retryable").is_none());
    }
    // Removed operations are not CLI-discoverable and never reach transport.
    for operation in ["debugger_action", "get_debugger", "get_debugger_source"] {
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args(["describe", operation])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("Unknown operation"));
    }
    let spec = specification();
    let validator = jsonschema::validator_for(
        &json!({"$ref":"#/components/schemas/Error", "components":spec["components"]}),
    )
    .unwrap();
    for patch in [
        json!({"credentials":"synthetic_private_token"}),
        json!({"phase":"invented"}),
        json!({"cause":"raw captured diagnostic"}),
    ] {
        assert!(
            validator
                .validate(&json!({"error":"failure","code":"unspecified","details":patch}))
                .is_err()
        );
    }
    assert!(
        validator
            .validate(&json!({"error":"failure","code":"invented","details":{}}))
            .is_err()
    );
}

/// The real Node runner, as `make e2e` and the browser development UI use it.
#[tokio::test]
async fn analyst_runs_read_whole_selected_artifacts_and_evidence_with_no_limits() {
    let server = Server::start().await;
    let runner: Value = server
        .get("/api/local-analyst/runner")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(runner["available"], true, "Node.js 22+ must be on PATH");
    // A 20 MiB text artifact, and a sensitive binary one that is not UTF-8.
    let mut text = vec![b'a'; 20 * 1024 * 1024];
    text.extend_from_slice(b"end");
    let binary: Vec<u8> = (0..3 * 1024 * 1024u32)
        .map(|i| 0x80 | (i % 128) as u8)
        .collect();
    let mut records = String::new();
    // A cookie list is never a script's input: Sources does not list it.
    let cookies = b"session=private".to_vec();
    for (id, bytes, kind) in [
        ("1", &text, "javascript"),
        ("2", &binary, "response_body"),
        ("3", &cookies, "cookie_list"),
    ] {
        let hash = hex::encode(Sha256::digest(bytes));
        records.push_str(&format!(
            "{}\n",
            json!({"protocol_version":1,"artifact_id":id,"session_id":"1",
            "navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0",
            "kind":kind,"url":format!("https://example.test/{id}"),
            "mime_type":"application/octet-stream","byte_size":bytes.len(),"sha256":hash,
            "sensitive":kind != "javascript","content_path":format!("blobs/{hash}.bin")})
        ));
        if kind == "cookie_list" {
            // One browser network record creates a request's cookie list.
            let mut record: Value = serde_json::from_str(records.lines().last().unwrap()).unwrap();
            record["creator_event_id"] = json!("5");
            record["execution_context_id"] = json!("0");
            record["capture_origin"] = json!("network_request");
            let kept = records.lines().count() - 1;
            records = records
                .lines()
                .take(kept)
                .map(|line| format!("{line}\n"))
                .collect();
            records.push_str(&format!("{record}\n"));
        }
        server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
    }
    server.file("artifacts/manifest.jsonl", records.as_bytes());
    let source = "const a = WB.Node.Evidence.selectedArtifact(); const b = WB.Node.Evidence.selectedArtifactBytes();\n\
        for (let i = 0; i < 100; i++) console.log('line', i, 'z'.repeat(2000));\n\
        return {events: WB.Node.Evidence.events().length, padding: 'p'.repeat(40000), artifact: a && {id: a.artifact_id,\n\
        size: a.byte_size, text: a.content === null ? null : a.content.length, tail: a.content === null ? null : a.content.slice(-3),\n\
        bytes: b.length, last: b[b.length - 1], sensitive: a.sensitive, path: a.content_path === undefined}};";
    let saved = server.action("/api/local-analyst/actions", json!({"action":"replace_local_analyst_workspace",
        "expected_generation":0,"folders":[{"id":1,"name":"Analyst Workspace","parent_id":null}],
        "files":[{"id":1,"folder_id":1,"name":"Whole","kind":"analyst-script","language":"javascript","content":source}]})).await;
    assert_eq!(saved.status(), 200, "{}", saved.text().await.unwrap());
    let sha = |bytes: &[u8]| hex::encode(Sha256::digest(bytes));
    // 5,000 events: well past the 768 KiB snapshot the runner used to keep.
    let events: Vec<_> = (0..5000)
        .map(|id| json!({"event_id":id,"detail":"e".repeat(200)}))
        .collect();
    let run = |id: u64, selected: Value, sensitive: bool| {
        json!({"action":"run_local_analyst_script","protocol_version":2,
        "run_id":id,"script_id":1,"library_generation":1,"source":source,"variables":{},
        "evidence":{"events":events,"artifacts":[],"trace_edges":[],"signal_profiles":[],"vm_analysis":null,
            "selected_artifact":selected,"summary":{}},"confirmed":true,"confirmed_sensitive":sensitive})
    };
    let started = Instant::now();
    let response = server
        .action(
            "/api/local-analyst/actions",
            run(1, json!({"artifact_id":"1","sha256":sha(&text)}), false),
        )
        .await;
    let bytes = assert_contract_response(response, "post", "/api/local-analyst/actions", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["outcome"], "completed", "{result}");
    let value: Value = serde_json::from_str(result["result_text"].as_str().unwrap()).unwrap();
    assert_eq!(value["events"], 5000);
    assert_eq!(
        value["padding"].as_str().unwrap().len(),
        40000,
        "results are kept whole"
    );
    assert_eq!(
        value["artifact"],
        json!({"id":"1","size":text.len(),"text":text.len(),"tail":"end",
        "bytes":text.len(),"last":b'd',"sensitive":false,"path":true})
    );
    assert_eq!(
        result["logs"].as_array().unwrap().len(),
        100,
        "every log is kept"
    );
    assert!(result["logs"][99]["text"].as_str().unwrap().len() > 2000);
    assert_eq!(result["result_truncated"], false);
    eprintln!("20 MiB text artifact run: {:?}", started.elapsed());

    // The binary artifact: sensitivity comes from the manifest, not the
    // request, and the refusal names the confirmation it needs.
    let reference = json!({"artifact_id":"2","sha256":sha(&binary)});
    let refused = server
        .action(
            "/api/local-analyst/actions",
            run(2, reference.clone(), false),
        )
        .await;
    let bytes = assert_contract_response(refused, "post", "/api/local-analyst/actions", 400).await;
    let refusal: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(refusal["code"], "confirmation_required");
    assert_eq!(
        refusal["details"],
        json!({"confirmation":"confirmed_sensitive"})
    );
    let response = server
        .action("/api/local-analyst/actions", run(3, reference, true))
        .await;
    let bytes = assert_contract_response(response, "post", "/api/local-analyst/actions", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    let value: Value = serde_json::from_str(result["result_text"].as_str().unwrap()).unwrap();
    assert_eq!(
        value["artifact"]["text"],
        Value::Null,
        "bytes that are not UTF-8 have no text"
    );
    assert_eq!(value["artifact"]["bytes"], binary.len());
    assert_eq!(value["artifact"]["last"], *binary.last().unwrap());
    assert_eq!(value["artifact"]["sensitive"], true);

    // A kind Sources never lists, even confirmed and with its true SHA-256.
    let cookie = server
        .action(
            "/api/local-analyst/actions",
            run(6, json!({"artifact_id":"3","sha256":sha(&cookies)}), true),
        )
        .await;
    let bytes = assert_contract_response(cookie, "post", "/api/local-analyst/actions", 400).await;
    assert!(!String::from_utf8_lossy(&bytes).contains("private"));

    // A reference whose stored SHA-256 differs, and protocol 1.
    let stale = server
        .action(
            "/api/local-analyst/actions",
            run(4, json!({"artifact_id":"1","sha256":sha(b"other")}), false),
        )
        .await;
    assert_contract_response(stale, "post", "/api/local-analyst/actions", 409).await;
    let mut old = run(5, Value::Null, false);
    old["protocol_version"] = json!(1);
    let response = server.action("/api/local-analyst/actions", old).await;
    assert_eq!(response.status(), 400);
    assert!(response.text().await.unwrap().contains("protocol 2"));
}

/// The real Node runner serializes a result and a log nested 100,000 and
/// 50,000 levels deep whole, past the 256 levels it once marked [MaxDepth].
#[tokio::test]
async fn analyst_results_and_logs_keep_every_nesting_level() {
    let server = Server::start().await;
    let source = "let deep = {leaf: 'bottom'}; for (let i = 0; i < 100000; i++) deep = {next: deep};\n\
        let list = []; for (let i = 0; i < 50000; i++) list = [list];\n\
        const loop = {name: 'loop'}; loop.self = loop;\n\
        console.log(list, loop); return deep;";
    let saved = server.action("/api/local-analyst/actions", json!({"action":"replace_local_analyst_workspace",
        "expected_generation":0,"folders":[{"id":1,"name":"Analyst Workspace","parent_id":null}],
        "files":[{"id":1,"folder_id":1,"name":"Deep","kind":"analyst-script","language":"javascript","content":source}]})).await;
    assert_eq!(saved.status(), 200, "{}", saved.text().await.unwrap());
    let response = server
        .action(
            "/api/local-analyst/actions",
            json!({"action":"run_local_analyst_script","protocol_version":2,
            "run_id":1,"script_id":1,"library_generation":1,"source":source,"variables":{},
            "evidence":{"events":[],"artifacts":[],"trace_edges":[],"signal_profiles":[],"vm_analysis":null,
                "selected_artifact":null,"summary":{}},"confirmed":true,"confirmed_sensitive":false}),
        )
        .await;
    let bytes = assert_contract_response(response, "post", "/api/local-analyst/actions", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["outcome"], "completed", "{result}");
    let text = result["result_text"].as_str().unwrap();
    let expected = format!(
        "{}{{\"leaf\":\"bottom\"}}{}",
        "{\"next\":".repeat(100_000),
        "}".repeat(100_000)
    );
    assert!(text == expected, "every level of the result is written");
    assert_eq!(result["result_truncated"], false);
    let log = result["logs"][0]["text"].as_str().unwrap();
    assert_eq!(
        log,
        format!(
            "{}{} {{\"name\":\"loop\",\"self\":\"[Circular]\"}}",
            "[".repeat(50_001),
            "]".repeat(50_001)
        )
    );
    assert_eq!(result["logs_truncated"], false);
    assert!(!log.contains("[MaxDepth]") && !text.contains("[MaxDepth]"));
}

/// The library, a run's variables and its error have no shape limits: 40
/// folders nested 39 deep, 100 files, 64 variables of 8 KiB each and a 4,000
/// character error all go through, where 32 folders, 4 levels, 64 files, 32
/// variables of 4 KiB in 16 KiB and a 512-character error were the limits.
#[tokio::test]
async fn analyst_libraries_variables_and_errors_have_no_shape_limits() {
    let server = Server::start().await;
    let runner: Value = server
        .get("/api/local-analyst/runner")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(runner["available"], true, "Node.js 22+ must be on PATH");
    assert_eq!(runner["limits"], json!({}));
    let mut folders = vec![json!({"id":1,"name":"Analyst Workspace","parent_id":null})];
    folders.extend(
        (2..=40).map(|id| json!({"id":id,"name":format!("Level {id}"),"parent_id":id - 1})),
    );
    let mut files: Vec<Value> = (1..=100)
        .map(|id| {
            json!({"id":id,"folder_id":1 + id % 40,"name":format!("Note {id}"),"kind":"scratchpad",
            "language":"text","content":"x"})
        })
        .collect();
    let sum = "let bytes = 0; for (let i = 0; i < 64; i++) bytes += Utils.getVar(`v${i}`).length; return bytes;";
    files.push(json!({"id":101,"folder_id":40,"name":"Sum","kind":"analyst-script","language":"javascript","content":sum}));
    let throws = "throw new Error('e'.repeat(4000));";
    files.push(json!({"id":102,"folder_id":40,"name":"Throws","kind":"analyst-script","language":"javascript","content":throws}));
    let saved = server
        .action(
            "/api/local-analyst/actions",
            json!({"action":"replace_local_analyst_workspace","expected_generation":0,"folders":folders,"files":files}),
        )
        .await;
    let bytes = assert_contract_response(saved, "post", "/api/local-analyst/actions", 200).await;
    let library: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(library["folders"].as_array().unwrap().len(), 40);
    assert_eq!(library["files"].as_array().unwrap().len(), 102);
    assert_eq!(library["limits"], json!({}));
    let loaded: Value = server.get("/api/local-analyst").await.json().await.unwrap();
    assert_eq!(loaded, library, "the library reads back whole");
    let mut cyclic = json!({"action":"replace_local_analyst_workspace","expected_generation":1,
        "folders":library["folders"],"files":[]});
    cyclic["folders"][1]["parent_id"] = json!(40);
    let refused = server.action("/api/local-analyst/actions", cyclic).await;
    assert_contract_response(refused, "post", "/api/local-analyst/actions", 400).await;

    let variables: serde_json::Map<String, Value> = (0..64)
        .map(|i| (format!("v{i}"), json!("a".repeat(8192))))
        .collect();
    let run = |id: u64, script: u64, source: &str| {
        json!({"action":"run_local_analyst_script","protocol_version":2,"run_id":id,"script_id":script,
        "library_generation":1,"source":source,"variables":variables,
        "evidence":{"events":[],"artifacts":[],"trace_edges":[],"signal_profiles":[],"vm_analysis":null,
            "selected_artifact":null,"summary":{}},"confirmed":true,"confirmed_sensitive":false})
    };
    let response = server
        .action("/api/local-analyst/actions", run(1, 101, sum))
        .await;
    let bytes = assert_contract_response(response, "post", "/api/local-analyst/actions", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["outcome"], "completed", "{result}");
    assert_eq!(result["result_text"], (64 * 8192).to_string());
    let response = server
        .action("/api/local-analyst/actions", run(2, 102, throws))
        .await;
    let bytes = assert_contract_response(response, "post", "/api/local-analyst/actions", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["outcome"], "failed");
    assert_eq!(result["error"], "e".repeat(4000), "the error is kept whole");
}

#[tokio::test]
async fn api_collections_have_no_count_size_or_depth_limits() {
    let server = Server::start().await;
    // A document written under the old limits, which recorded them, reads.
    let legacy = json!({"contract_version":1,"document_kind":"api-collection","generation":1,"updated_at_ms":5,
        "folders":[{"id":1,"name":"API Collection","parent_id":null,"variables":[]}],"requests":[],
        "limits":{"folders":32,"requests":128,"folder_depth":4,"variables_per_scope":32,
            "variable_bytes_per_scope":32768,"request_body_bytes":65536,"document_bytes":2097152}});
    std::fs::write(
        server.root.path().join("collection.json"),
        serde_json::to_vec(&legacy).unwrap(),
    )
    .unwrap();
    let read: Value = server
        .get("/api/api-collection")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(read["generation"], 1);
    assert_eq!(read["limits"], json!({}));

    // Past every old limit: 40 folders 39 levels deep, 200 requests, 100
    // headers with a 100 KiB credential, 100 variables of 1 KiB, a 20 KiB
    // URL and a 3 MiB body, so the document is past 2 MiB as well.
    let mut folders = vec![json!({"id":1,"name":"API Collection","parent_id":null,"variables":[]})];
    folders.extend((2..=40).map(|id| {
        json!({"id":id,"name":format!("Level {id}"),"parent_id":id - 1,"variables":if id == 40 {
            json!((0..100).map(|i| json!({"name":format!("v{i:03}"),"value":"x".repeat(1024)})).collect::<Vec<_>>())
        } else { json!([]) }})
    }));
    let mut headers = vec![
        json!({"name":"Authorization","value":format!("Bearer {}", "t".repeat(100 * 1024))}),
        json!({"name":"Cookie","value":"session=1"}),
    ];
    headers.extend((0..98).map(|i| json!({"name":format!("x-h{i}"),"value":"v"})));
    let requests = (1..=200)
        .map(|id| {
            json!({"id":id,"folder_id":1 + id % 40,"name":format!("Request {id}"),
                "url":format!("https://{{{{host}}}}/{}", "q".repeat(20 * 1024)),"method":"POST",
                "headers":headers,"body":if id == 1 { "b".repeat(3 * 1024 * 1024) } else { "{}".into() },
                "timeout_ms":15000,"variables":[]})
        })
        .collect::<Vec<_>>();
    let replace = json!({"action":"replace_api_collection","expected_generation":1,"folders":folders,"requests":requests});
    let route = "/api/api-collection/actions";
    let response = server.action(route, replace.clone()).await;
    let bytes = assert_contract_response(response, "post", route, 200).await;
    assert!(bytes.len() > 2 * 1024 * 1024 + 20 * 1024 * 200);
    let saved: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(saved["generation"], 2);
    assert_eq!(saved["limits"], json!({}));
    assert_eq!(saved["folders"].as_array().unwrap().len(), 40);
    assert_eq!(saved["requests"].as_array().unwrap().len(), 200);
    assert_eq!(
        saved["requests"][0]["body"].as_str().unwrap().len(),
        3 * 1024 * 1024
    );
    assert_eq!(
        saved["requests"][0]["headers"].as_array().unwrap().len(),
        100
    );
    assert_eq!(saved["requests"][0]["headers"][0]["name"], "Authorization");
    let loaded: Value = server
        .get(route.trim_end_matches("/actions"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(loaded, saved, "the collection reads back whole");

    // The same replacement through reb-api: one more generation, unchanged contents.
    let mut again = replace.clone();
    again["expected_generation"] = json!(2);
    let path = server.root.path().join("collection-large.json");
    std::fs::write(&path, again.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "replace_api_collection",
            "--base-url",
            &server.url,
            "--body-file",
            path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cli: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(cli, saved, "an unchanged replacement keeps its generation");

    // Structure is still checked: a cycle, a missing parent and a framing header.
    let mut cyclic = again.clone();
    cyclic["folders"][1]["parent_id"] = json!(40);
    let mut orphan = again.clone();
    orphan["folders"][1]["parent_id"] = json!(99);
    let mut framing = again.clone();
    framing["requests"][3]["headers"][5] = json!({"name":"Content-Length","value":"1"});
    for refused in [cyclic, orphan, framing] {
        let response = server.action(route, refused).await;
        assert_contract_response(response, "post", route, 400).await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn decoder_requests_wait_their_turn_and_a_signal_is_named() {
    use std::os::unix::fs::PermissionsExt;
    let helper_root = tempfile::tempdir().unwrap();
    let decoder = helper_root.path().join("decoder-fixture");
    // A transform takes 0.1 s, so the queue below waits well past the two
    // seconds a request once had to reach the decoder. A JWT inspection
    // ends on a signal.
    std::fs::write(
        &decoder,
        "#!/bin/sh\n/bin/cat >/dev/null\ncase \"$1\" in\n  transform) /bin/sleep 0.1; printf ok ;;\n  *) kill -KILL $$ ;;\nesac\n",
    )
    .unwrap();
    std::fs::set_permissions(&decoder, std::fs::Permissions::from_mode(0o700)).unwrap();
    let server =
        Server::start_with_args(&["--decoder".into(), decoder.display().to_string()]).await;
    let mut queue = tokio::task::JoinSet::new();
    for operation_id in 1..=30 {
        let (client, url) = (server.client.clone(), server.url.clone());
        queue.spawn(async move {
            let response = client
                .post(format!("{url}/api/decoder/actions"))
                .json(&json!({"action":"transform","protocol_version":1,"operation_id":operation_id,"operation":"sha256","input_base64":"AA=="}))
                .send()
                .await
                .unwrap();
            (response.status().as_u16(), response.text().await.unwrap())
        });
    }
    let started = std::time::Instant::now();
    while let Some(answer) = queue.join_next().await {
        let (status, text) = answer.unwrap();
        assert_eq!(status, 200, "{text}");
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap()["output_base64"],
            "b2s="
        );
    }
    assert!(started.elapsed() >= std::time::Duration::from_secs(2));

    let response = server
        .action(
            "/api/decoder/actions",
            json!({"action":"jwt_inspect","protocol_version":1,"token":"a.b.c"}),
        )
        .await;
    let bytes = assert_contract_response(response, "post", "/api/decoder/actions", 422).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["error"], "The native decoder stopped on signal 9");
}

#[cfg(unix)]
#[tokio::test]
async fn decoder_runs_until_its_request_goes_away() {
    use std::os::unix::fs::PermissionsExt;
    let helper_root = tempfile::tempdir().unwrap();
    let decoder = helper_root.path().join("decoder-fixture");
    let started = helper_root.path().join("started");
    // SHA-256 never finishes; SHA-512 answers at once.
    std::fs::write(
        &decoder,
        format!(
            "#!/bin/sh\n/bin/cat >/dev/null\ncase \"$2\" in\n  sha256) printf $$ > '{}'; exec /bin/sleep 60 ;;\n  *) printf ok ;;\nesac\n",
            started.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&decoder, std::fs::Permissions::from_mode(0o700)).unwrap();
    let server =
        Server::start_with_args(&["--decoder".into(), decoder.display().to_string()]).await;
    let transform = |operation_id: u64, operation: &str| {
        let (client, url) = (server.client.clone(), server.url.clone());
        let body = json!({"action":"transform","protocol_version":1,"operation_id":operation_id,"operation":operation,"input_base64":"AA=="});
        tokio::spawn(async move {
            client
                .post(format!("{url}/api/decoder/actions"))
                .json(&body)
                .send()
                .await
                .unwrap()
        })
    };
    let running = transform(1, "sha256");
    let deadline = Instant::now() + Duration::from_secs(5);
    let pid = loop {
        if let Ok(pid) = std::fs::read_to_string(&started)
            && !pid.is_empty()
        {
            break pid;
        }
        assert!(Instant::now() < deadline, "The decoder did not start");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let queued = transform(2, "sha512");
    // There is no deadline: past the two seconds a decode once had, both
    // requests are still waiting and the engine reports itself busy.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(!running.is_finished() && !queued.is_finished());
    let state: Value = server.get("/api/decoder").await.json().await.unwrap();
    assert_eq!(state["busy"], true);
    let alive = |pid: &str| {
        Command::new("/bin/kill")
            .args(["-0", pid.trim()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    assert!(alive(&pid));
    // The request going away stops its decoder and lets the queue move on.
    running.abort();
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(&pid) {
        assert!(
            Instant::now() < deadline,
            "The abandoned decoder kept running"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let response = queued.await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        response.json::<Value>().await.unwrap()["output_base64"],
        "b2s="
    );
}

#[tokio::test]
#[ignore = "requires REB_DECODER_TEST_WORKER pointing to the built reb-decoder"]
async fn decoder_real_worker_holds_inputs_of_any_size_over_http_and_cli() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let worker = std::env::var("REB_DECODER_TEST_WORKER").expect("Set the built reb-decoder path");
    assert!(Path::new(&worker).is_file(), "Build reb-decoder first");
    let server = Server::start_with_args(&["--decoder".into(), worker]).await;
    let state: Value = server.get("/api/decoder").await.json().await.unwrap();
    assert_eq!(state["protocol_version"], 2);
    assert!(state.get("limits").is_none());
    let transform = |operation: &str, input: &[u8]| json!({"action":"transform","protocol_version":1,"operation_id":1,"operation":operation,"input_base64":STANDARD.encode(input)});
    let output = async |body: Value| {
        let response = server.action("/api/decoder/actions", body).await;
        let bytes = assert_contract_response(response, "post", "/api/decoder/actions", 200).await;
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        STANDARD
            .decode(value["output_base64"].as_str().unwrap())
            .unwrap()
    };
    // 16 MiB in and back out: a 21 MiB request, then 16 MiB inflated.
    let text = vec![b'a'; 16 << 20];
    let compressed = output(transform("gzip-compress", &text)).await;
    assert!(compressed.len() < 1 << 20);
    assert_eq!(
        output(transform("gzip-decompress", &compressed)).await,
        text
    );
    assert_eq!(
        output(transform("sha256", &text)).await,
        hex::encode(Sha256::digest(&text)).into_bytes()
    );
    // 100,000 nesting levels, against a former 64.
    let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    let request = transform("json-minify", deep.as_bytes());
    assert_eq!(output(request.clone()).await, deep.as_bytes());
    // A 200 KB payload signed with an 8 KiB secret, against a former 64 KiB
    // token and 4 KiB secret.
    let secret = "k".repeat(8192);
    let claim = "c".repeat(200_000);
    let response = server
        .action(
            "/api/decoder/actions",
            json!({"action":"jwt_create","protocol_version":1,"payload_json":json!({"sub":claim}).to_string(),
                "algorithm":"HS256","secret":secret,"expires_in_seconds":null,"allow_unsigned_confirmed":false}),
        )
        .await;
    let bytes = assert_contract_response(response, "post", "/api/decoder/actions", 200).await;
    let created: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(created["ok"], true, "{created}");
    let token = created["token"].as_str().unwrap().to_owned();
    assert!(token.len() > 200_000);
    let response = server
        .action(
            "/api/decoder/actions",
            json!({"action":"jwt_verify","protocol_version":1,"token":token,"secret":secret}),
        )
        .await;
    let bytes = assert_contract_response(response, "post", "/api/decoder/actions", 200).await;
    let verified: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(verified["signature_status"], "verified", "{verified}");
    assert_eq!(verified["token_bytes"], token.len());

    let body = server.root.path().join("decoder-request.json");
    std::fs::write(&body, request.to_string()).unwrap();
    let cli = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "decoder_action",
            "--json-errors",
            "--base-url",
            &server.url,
            "--body-file",
        ])
        .arg(&body)
        .output()
        .unwrap();
    assert!(
        cli.status.success(),
        "{}",
        String::from_utf8_lossy(&cli.stderr)
    );
    let result: Value = serde_json::from_slice(&cli.stdout).unwrap();
    assert_eq!(result["output_bytes"], deep.len());
}

#[cfg(unix)]
#[tokio::test]
async fn http_200_application_failures_have_reasons_and_keep_cli_transport_exit_status() {
    use std::os::unix::fs::PermissionsExt;
    let helper_root = tempfile::tempdir().unwrap();
    let helper = helper_root.path().join("analyst-fixture");
    let failure = json!({"protocol_version":1,"run_id":1,"script_id":1,"library_generation":1,
        "ok":false,"outcome":"failed","result_type":"error","result_text":"","result_truncated":false,
        "logs":[],"logs_truncated":false,"duration_ms":1,"error":"Synthetic application failure"});
    std::fs::write(
        &helper,
        format!("#!/bin/sh\n/bin/cat >/dev/null\nprintf '%s\\n' '{failure}'\n"),
    )
    .unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let decoder = helper_root.path().join("decoder-fixture");
    let rejected_token = json!({"protocol_version":1,"ok":false,"algorithm":"","signature_status":"invalid","header_json":"","payload_json":"","token_bytes":12,"signature_bytes":0,"error":"Synthetic token failure"});
    std::fs::write(
        &decoder,
        format!("#!/bin/sh\n/bin/cat >/dev/null\nprintf '%s\\n' '{rejected_token}'\n"),
    )
    .unwrap();
    std::fs::set_permissions(&decoder, std::fs::Permissions::from_mode(0o700)).unwrap();
    let server = Server::start_with_args(&[
        "--analyst-runner".into(),
        helper.display().to_string(),
        "--decoder".into(),
        decoder.display().to_string(),
    ])
    .await;
    let response = server
        .action(
            "/api/decoder/actions",
            json!({"action":"jwt_inspect","protocol_version":1,"token":"private_fixture_token"}),
        )
        .await;
    let bytes = assert_contract_response(response, "post", "/api/decoder/actions", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["code"], "application_failed");
    assert_eq!(result["details"], json!({}));
    assert!(!result.to_string().contains("private_fixture_token"));
    for (key, value) in rejected_token.as_object().unwrap() {
        assert_eq!(&result[key], value);
    }

    let saved = server.action("/api/local-analyst/actions", json!({"action":"replace_local_analyst_workspace","expected_generation":0,
        "folders":[{"id":1,"name":"Analyst Workspace","parent_id":null}],"files":[{"id":1,"folder_id":1,"name":"Fixture","kind":"analyst-script","language":"javascript","content":"return 1;"}]})).await;
    assert_eq!(saved.status(), 200, "{}", saved.text().await.unwrap());
    let request = json!({"action":"run_local_analyst_script","protocol_version":2,"run_id":1,"script_id":1,"library_generation":1,"source":"return 1;",
        "variables":{},"evidence":{"events":[],"artifacts":[],"trace_edges":[],"signal_profiles":[],"vm_analysis":null,"selected_artifact":null,"summary":{}},"confirmed":true,"confirmed_sensitive":false});
    let response = server
        .action("/api/local-analyst/actions", request.clone())
        .await;
    let bytes = assert_contract_response(response, "post", "/api/local-analyst/actions", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["code"], "application_failed");
    assert_eq!(result["details"], json!({"phase":"worker"}));
    for (key, value) in failure.as_object().unwrap() {
        assert_eq!(&result[key], value);
    }

    let body = server.root.path().join("request.json");
    std::fs::write(&body, request.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "analyst_action",
            "--json-errors",
            "--base-url",
            &server.url,
            "--body-file",
        ])
        .arg(&body)
        .output()
        .unwrap();
    assert!(output.status.success());
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["ok"], false);
    assert_eq!(result["outcome"], "failed");
    assert_eq!(result["code"], "application_failed");

    // The synthetic helper consumes input but neither evaluates source nor
    // replies. A run has no deadline, so only cancellation ends it.
    std::fs::write(
        &helper,
        "#!/bin/sh\n/bin/cat >/dev/null\nexec /bin/sleep 60\n",
    )
    .unwrap();

    let client = server.client.clone();
    let url = format!("{}/api/local-analyst/actions", server.url);
    let pending =
        tokio::spawn(async move { client.post(url).json(&request).send().await.unwrap() });
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let state: Value = server
            .get("/api/local-analyst/runner")
            .await
            .json()
            .await
            .unwrap();
        if state["active_run_id"] == 1 {
            break;
        }
        assert!(Instant::now() < deadline, "Fixture run never became active");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        server
            .action(
                "/api/local-analyst/actions",
                json!({"action":"cancel_local_analyst_script","run_id":1})
            )
            .await
            .status(),
        200
    );
    let response = pending.await.unwrap();
    let bytes = assert_contract_response(response, "post", "/api/local-analyst/actions", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["ok"], false);
    assert_eq!(result["outcome"], "cancelled");
    assert_eq!(result["code"], "cancelled");
    assert_eq!(result["details"], json!({"phase":"worker"}));
}

#[tokio::test]
async fn cli_json_errors_handle_legacy_foreign_and_incomplete_http_responses() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn call(body: Vec<u8>, extra_length: usize, structured: bool) -> std::process::Output {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            loop {
                request.push(stream.read_u8().await.unwrap());
                if request.ends_with(b"\r\n\r\n") {
                    break;
                }
                assert!(request.len() < 8192);
            }
            stream.write_all(format!("HTTP/1.1 409 Conflict\r\nContent-Type: application/json\r\nX-Secret: private_header\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()+extra_length).as_bytes()).await.unwrap();
            // An oversized response can be closed by the bounded CLI reader.
            let _ = stream.write_all(&body).await;
        });
        let output = tokio::task::spawn_blocking(move || {
            let mut cli = Command::new(env!("CARGO_BIN_EXE_reb-api"));
            cli.args(["call", "get_health", "--base-url", &url]);
            if structured {
                cli.arg("--json-errors");
            }
            cli.output().unwrap()
        })
        .await
        .unwrap();
        server.await.unwrap();
        output
    }
    let legacy = serde_json::to_vec(&json!({"error":"雪".repeat(300)})).unwrap();
    let output = call(legacy.clone(), 0, false).await;
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        format!(
            "HTTP 409: {}\n",
            String::from_utf8_lossy(&legacy)
                .chars()
                .take(500)
                .collect::<String>()
        )
    );
    let output = call(legacy, 0, true).await;
    assert_eq!(output.status.code(), Some(1));
    let value: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(value["error"].as_str().unwrap().len(), 510);
    assert_eq!(value["error_truncated"], true);
    assert_eq!(value["code"], "unspecified");
    assert_eq!(value["http_status"], 409);

    for body in [b"<html>private_body</html>".to_vec(),b"{private_body".to_vec(),
        serde_json::to_vec(&json!({"error":{},"code":"foreign","details":{"raw":"private_body"}})).unwrap(),
        serde_json::to_vec(&json!({"error":"Known message","code":"state_conflict","details":{"raw":"private_body"}})).unwrap()] {
        let output = call(body,0,true).await;
        assert_eq!(output.status.code(),Some(1));
        assert!(output.stdout.is_empty());
        let value: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(value["http_status"],409);
        assert_eq!(value["details"],json!({}));
        assert!(!value.to_string().contains("private"));
        assert_eq!(value.as_object().unwrap().len(),5);
    }
    for (body, extra_length, message) in [
        (
            b"{private_body".to_vec(),
            100,
            "API error response could not be read",
        ),
        (
            vec![b'x'; 64 * 1024 * 1024 + 1],
            0,
            "API response exceeds 64 MiB",
        ),
    ] {
        let output = call(body, extra_length, true).await;
        assert_eq!(output.status.code(), Some(2));
        let value: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(
            value,
            json!({"http_status":409,"code":"unspecified","details":{},"error":message,"error_truncated":false})
        );
    }
}

#[tokio::test]
async fn analysis_catalog_is_bounded_read_only_and_discoverable_offline() {
    use std::collections::BTreeSet;
    let server = Server::start().await;
    server.file("events.jsonl", b"invalid evidence is not read\n");
    server.file(
        "artifacts/manifest.jsonl",
        b"invalid manifest is not read\n",
    );
    let bytes = assert_contract_response(
        server.get("/api/analysis/catalog").await,
        "get",
        "/api/analysis/catalog",
        200,
    )
    .await;
    assert!(bytes.len() < 128 * 1024);
    let catalog: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(!server.root.path().join("artifacts/analysis").exists());
    assert_eq!(
        std::fs::read(server.root.path().join("events.jsonl")).unwrap(),
        b"invalid evidence is not read\n"
    );
    assert_eq!(
        std::fs::read(server.root.path().join("artifacts/manifest.jsonl")).unwrap(),
        b"invalid manifest is not read\n"
    );
    assert_eq!(
        server
            .get("/api/analysis/catalog")
            .await
            .bytes()
            .await
            .unwrap()
            .as_ref(),
        bytes
    );
    let mut identity = catalog.clone();
    let digest = identity
        .as_object_mut()
        .unwrap()
        .remove("catalog_digest")
        .unwrap();
    let hash = |value: &Value| {
        hex::encode(Sha256::digest(
            origin_trace_backend::vm::canonical(value).unwrap(),
        ))
    };
    assert_eq!(digest, hash(&identity));
    identity["sources"][0]["summary"] = json!("A later source review.");
    assert_ne!(digest, hash(&identity));
    assert_eq!(
        catalog["current_profile_digest"],
        hash(&identity["current_profile"])
    );
    assert_eq!(
        catalog["compatibility"]["profile_matching"],
        "exact-producer-and-profile"
    );
    assert_eq!(
        catalog["compatibility"]["historical_definitions"],
        "not-included"
    );
    let sources = catalog["sources"].as_array().unwrap();
    let source_ids = sources
        .iter()
        .map(|s| s["source_id"].as_str().unwrap())
        .collect::<BTreeSet<_>>();
    assert_eq!(source_ids.len(), sources.len());
    for source in sources {
        let url = url::Url::parse(source["primary_url"].as_str().unwrap()).unwrap();
        assert_eq!(url.scheme(), "https");
        assert!(url.has_host() && url.username().is_empty() && url.password().is_none());
        if let Some(revision) = source["reviewed_revision"].as_str() {
            assert!(url.path().contains(revision));
        }
    }
    let unavailable = sources
        .iter()
        .find(|s| s["source_id"] == "emro-withdrawn")
        .unwrap();
    assert_eq!(unavailable["kind"], "unavailable");
    assert!(unavailable["reviewed_revision"].is_null());
    assert_eq!(
        sources
            .iter()
            .find(|s| s["source_id"] == "scrapfly-audio")
            .unwrap()["kind"],
        "author-claim"
    );
    let rules = catalog["rules"].as_array().unwrap();
    let rule_ids = rules
        .iter()
        .map(|r| r["rule_id"].as_str().unwrap())
        .collect::<BTreeSet<_>>();
    assert_eq!(rules.len(), rule_ids.len());
    for rule in rules {
        for source in rule["source_ids"].as_array().unwrap() {
            let id = source.as_str().unwrap();
            assert!(source_ids.contains(id), "Unresolved source: {id}");
            assert_ne!(id, "emro-withdrawn");
        }
    }
    let spec = specification();
    let schema = &spec["components"]["schemas"]["AnalysisCatalog"];
    let validator_document =
        json!({"$ref":"#/checked","checked":schema,"components":spec["components"]});
    let validator = jsonschema::validator_for(&validator_document).unwrap();
    for pointer in [
        "",
        "/current_producer",
        "/current_profile",
        "/compatibility",
        "/rules/0",
        "/sources/0",
    ] {
        let mut invalid = catalog.clone();
        invalid.pointer_mut(pointer).unwrap()["unexpected"] = json!(true);
        assert!(!validator.is_valid(&invalid), "Open object: {pointer}");
    }
    for (field, size) in [("rules", 65), ("sources", 33)] {
        let mut invalid = catalog.clone();
        invalid[field] = json!(vec![catalog[field][0].clone(); size]);
        assert!(!validator.is_valid(&invalid), "Unbounded array: {field}");
    }
    let operation = &spec["paths"]["/api/analysis/catalog"]["get"];
    assert_eq!(operation["x-reb-execution"]["effects"], json!([]));
    assert_eq!(
        operation["x-reb-execution"]["state_dependent_effects"],
        json!([])
    );
    let cli = |args: &[&str]| {
        let result = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    };
    let list = cli(&["list"]);
    assert!(
        String::from_utf8(list)
            .unwrap()
            .contains("get_analysis_catalog")
    );
    let description: Value =
        serde_json::from_slice(&cli(&["describe", "get_analysis_catalog"])).unwrap();
    assert_eq!(description["responses"], operation["responses"]);
    assert_eq!(description["x-reb-execution"], operation["x-reb-execution"]);
    assert!(
        description["components"]["schemas"]
            .get("VmAnalysis")
            .is_some()
    );
    assert_schema(
        &description,
        &description["components"]["schemas"]["AnalysisCatalog"],
        &catalog,
        "Offline CLI catalog schema",
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&cli(&[
            "call",
            "get_analysis_catalog",
            "--base-url",
            &server.url
        ]))
        .unwrap(),
        catalog
    );
    let forbidden = server
        .client
        .get(format!("{}/api/analysis/catalog", server.url))
        .header("Origin", "https://external.test")
        .send()
        .await
        .unwrap();
    assert_contract_response(forbidden, "get", "/api/analysis/catalog", 403).await;
}

#[tokio::test]
async fn analysis_catalog_resolves_every_generated_rule_and_preserves_profile_identity() {
    use std::collections::{BTreeMap, BTreeSet};
    let server = Server::start().await;
    let root = server.root.path().join("artifacts");
    let js = vm_artifact(&root, b"function run(code) { let pc=0, stack=[]; while (pc<code.length) { switch(code[pc++]) { case 1: stack.push(1); break; default: return; } } } canvas; navigator; webdriver; crypto; fetch;", "3");
    // Original inert WASM fixture: one loop, local advance, memory read,
    // indirect dispatch, exit, and data segment. Never instantiated or run.
    let mut wasm = b"\0asm\x01\0\0\0".to_vec();
    let section = |module: &mut Vec<u8>, id: u8, bytes: &[u8]| {
        assert!(bytes.len() < 128);
        module.extend([id, bytes.len() as u8]);
        module.extend(bytes);
    };
    section(&mut wasm, 1, &[1, 0x60, 0, 0]);
    section(&mut wasm, 3, &[1, 0]);
    section(&mut wasm, 4, &[1, 0x70, 0, 1]);
    section(&mut wasm, 5, &[1, 0, 1]);
    let body = [
        1, 1, 0x7f, 3, 0x40, 0x20, 0, 0x41, 1, 0x6a, 0x21, 0, 0x41, 0, 0x28, 2, 0, 0x1a, 0x41, 0,
        0x11, 0, 0, 0x0c, 0, 0x0b, 0x0f, 0x0b,
    ];
    let mut code = vec![1, body.len() as u8];
    code.extend(body);
    section(&mut wasm, 10, &code);
    section(&mut wasm, 11, &[1, 0, 0x41, 0, 0x0b, 3, 1, 2, 3]);
    wasmparser::Validator::new().validate_all(&wasm).unwrap();
    let hash = hex::encode(Sha256::digest(&wasm));
    let mut module = js.clone();
    module["artifact_id"] = json!("2");
    module["kind"] = json!("wasm");
    module["sha256"] = json!(hash);
    module["byte_size"] = json!(wasm.len());
    module["content_path"] = json!(format!("blobs/{hash}.bin"));
    server.file(&format!("artifacts/blobs/{hash}.bin"), &wasm);
    server.file("artifacts/manifest.jsonl", &jsonl(&[js, module]));
    server.file(
        "events.jsonl",
        &jsonl(&[
            vm_event("canvas", 1, 1, "1"),
            vm_event("navigator", 2, 1, "1"),
            vm_event("web_audio", 3, 1, "1"),
        ]),
    );
    let catalog: Value = server
        .get("/api/analysis/catalog")
        .await
        .json()
        .await
        .unwrap();
    let document: Value = server.get("/api/analysis/vm").await.json().await.unwrap();
    assert_vm_document(&document);
    assert_eq!(document["summary"]["failed_count"], 0);
    assert_eq!(catalog["current_producer"], document["producer"]);
    assert_eq!(
        catalog["current_producer"],
        json!({"id":"origin-trace-vm-detector","version":"1.15.0"})
    );
    assert_eq!(catalog["compatibility"]["build_identity"], "not-recorded");
    assert_eq!(catalog["current_profile"], document["profile"]);
    assert_eq!(
        catalog["current_profile_digest"],
        document["profile_digest"]
    );
    assert_eq!(
        document["profile"]["javascript_likely_vm_requires_handlers"],
        true
    );
    // The legacy profile remains identifiable, but must not name the new
    // handler-recovery classification policy as equivalent evidence.
    assert_ne!(
        document["profile_digest"],
        "61900fb0d5f5e7b8db28d67086c4e2648aca6a604c1fd2ef509941e95c974824"
    );
    let rules = catalog["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["rule_id"].as_str().unwrap(), r))
        .collect::<BTreeMap<_, _>>();
    let mut seen = BTreeSet::new();
    for result in document["results"].as_array().unwrap() {
        for key in ["observations", "anti_bot_observations"] {
            for observation in result[key].as_array().unwrap() {
                let id = observation["rule_id"].as_str().unwrap();
                let rule = rules
                    .get(id)
                    .unwrap_or_else(|| panic!("Unresolved rule: {id}"));
                assert_eq!(rule["weight"], observation["weight"]);
                if let Some(family) = observation.get("family") {
                    assert_eq!(&rule["family"], family);
                }
                seen.insert(id);
            }
        }
    }
    assert_eq!(
        seen,
        rules.keys().copied().collect(),
        "Fixture must exercise every catalogued rule"
    );
    for key in ["rule_weights", "runtime_rule_weights"] {
        for (id, weight) in document["profile"][key].as_object().unwrap() {
            assert_eq!(&rules[id.as_str()]["weight"], weight);
        }
    }
    let mut historical_profile = document["profile"].clone();
    historical_profile
        .as_object_mut()
        .unwrap()
        .remove("javascript_likely_vm_requires_handlers");
    historical_profile["javascript_scoring_version"] = json!(2);
    // Producer 1.11.0 removed the record and graph limits it still had, and
    // producer 1.12.0 the input limits.
    let limits = historical_profile["limits"].as_object_mut().unwrap();
    for (name, value) in [
        ("max_artifact_bytes", 16777216),
        ("max_artifact_records", 10000),
        ("max_event_records", 100000),
        ("max_graph_edges", 1024),
        ("max_js_function_regions", 4096),
        ("max_js_matches_per_rule", 32),
        ("max_js_region_work_bytes", 67108864),
        ("max_wasm_functions", 100000),
        ("max_wasm_instructions", 1000000),
        ("max_wasm_sections", 128),
        ("max_wasm_section_bytes", 2097152),
    ] {
        limits.insert(name.into(), json!(value));
    }
    assert_eq!(
        hex::encode(Sha256::digest(
            origin_trace_backend::vm::canonical(&historical_profile).unwrap()
        )),
        "61900fb0d5f5e7b8db28d67086c4e2648aca6a604c1fd2ef509941e95c974824"
    );
    historical_profile
        .as_object_mut()
        .unwrap()
        .remove("javascript_scoring_version");
    let spec = specification();
    assert_schema(
        &spec,
        &spec["components"]["schemas"]["VmAnalysis"]["$defs"]["profile"],
        &historical_profile,
        "Historical profile remains accepted",
    );
    assert_ne!(
        catalog["current_profile_digest"],
        hex::encode(Sha256::digest(
            origin_trace_backend::vm::canonical(&historical_profile).unwrap()
        ))
    );
    let stored = std::fs::read(root.join("analysis/vm-analysis-v1.json")).unwrap();
    assert_eq!(
        server
            .get("/api/analysis/catalog")
            .await
            .json::<Value>()
            .await
            .unwrap(),
        catalog
    );
    assert_eq!(
        std::fs::read(root.join("analysis/vm-analysis-v1.json")).unwrap(),
        stored
    );
}

const EVIDENCE_PACKAGE_ROUTE: &str = "/api/evidence/packages/validate";
const GOLDEN_EVIDENCE_PACKAGE: &[u8] =
    include_bytes!("../../assets/evidence-packages/golden-v1.json");
const GOLDEN_EVIDENCE_PACKAGE_ID: &str =
    "reb-package-v1:sha256:0d7a7e61a4c71c44d77e74ec17ed071a980359427be4b6a475a154e443fc57b7";

fn golden_evidence_package() -> Value {
    serde_json::from_slice(GOLDEN_EVIDENCE_PACKAGE).unwrap()
}

fn assert_untrusted_package_result(result: &Value, status: &str) {
    assert_eq!(result["status"], status);
    assert_eq!(result["origin"], "untrusted_input");
    assert_eq!(result["authenticity"], "not_established");
    assert_eq!(result["artifact_bytes"], "not_present_not_reverified");
    assert!(serde_json::to_vec(result).unwrap().len() <= 64 * 1024);
}

async fn validate_package_http(server: &Server, bytes: &[u8], status: u16) -> Value {
    let response = server
        .client
        .post(format!("{}{}", server.url, EVIDENCE_PACKAGE_ROUTE))
        .header("content-type", "application/json")
        .body(bytes.to_vec())
        .timeout(PACKAGE_WAIT)
        .send()
        .await
        .unwrap();
    assert!(response.headers().get("etag").is_none());
    serde_json::from_slice(
        &assert_contract_response(response, "post", EVIDENCE_PACKAGE_ROUTE, status).await,
    )
    .unwrap()
}

fn duplicate_package_bodies() -> Vec<String> {
    let golden = std::str::from_utf8(GOLDEN_EVIDENCE_PACKAGE).unwrap();
    vec![
        golden.replacen(
            "\"protocol_version\": 1,",
            "\"protocol_version\": 1, \"protocol_version\": 1,",
            1,
        ),
        golden.replacen(
            "\"session_id\": \"7\",",
            "\"session_id\": \"7\", \"\\u0073ession_id\": \"7\",",
            1,
        ),
        r#"{"records":{"events":[{"key":{"process_id":42,"process_id":43}}]}}"#.to_owned(),
        r#"{"nested":{"PRIVATE_DUPLICATE_MEMBER":1,"PRIVATE_DUPLICATE_MEMBER":2}}"#.to_owned(),
    ]
}

#[test]
fn evidence_package_standalone_schema_and_openapi_components_are_identical() {
    fn remap_refs(value: &mut Value) {
        match value {
            Value::Object(object) => {
                for (name, value) in object {
                    if name == "$ref" {
                        let reference = value.as_str().unwrap();
                        let name = reference.strip_prefix("#/$defs/").unwrap();
                        assert!(name.starts_with("EvidencePackage"));
                        *value = json!(format!("#/components/schemas/{name}"));
                    } else {
                        remap_refs(value);
                    }
                }
            }
            Value::Array(values) => values.iter_mut().for_each(remap_refs),
            _ => (),
        }
    }
    let standalone: Value = serde_json::from_str(include_str!(
        "../../../../protocol/evidence-package-v1.schema.json"
    ))
    .unwrap();
    let spec = specification();
    let mut embedded = standalone.clone();
    let root = embedded.as_object_mut().unwrap();
    root.remove("$schema");
    root.remove("$id");
    let mut definitions = root.remove("$defs").unwrap();
    remap_refs(&mut embedded);
    remap_refs(&mut definitions);
    assert_eq!(spec["components"]["schemas"]["EvidencePackage"], embedded);
    for (name, definition) in definitions.as_object().unwrap() {
        assert!(name.starts_with("EvidencePackage"));
        assert_eq!(spec["components"]["schemas"][name], *definition, "{name}");
    }
    let package = golden_evidence_package();
    jsonschema::validator_for(&standalone)
        .unwrap()
        .validate(&package)
        .unwrap();
    assert_schema(
        &spec,
        &json!({"$ref":"#/components/schemas/EvidencePackage"}),
        &package,
        "Golden evidence package",
    );
    let operation = &spec["paths"][EVIDENCE_PACKAGE_ROUTE]["post"];
    assert_eq!(operation["operationId"], "validate_evidence_package");
    assert_eq!(operation["x-max-body-bytes"], 9007199254740991u64);
    assert_eq!(operation["x-reb-execution"]["effects"], json!(["analysis"]));
    assert_eq!(
        operation["x-reb-execution"]["state_dependent_effects"],
        json!([])
    );
}

#[tokio::test]
async fn evidence_package_http_and_cli_validate_frozen_untrusted_metadata_without_store_access() {
    let server = Server::start_with_helper_canaries(true).await;
    // Any attempt to interpret configured stores would encounter malformed data.
    // Full directory snapshots also detect writes, blob changes and sidecars.
    for file in [
        "events.jsonl",
        "trace.jsonl",
        "signals.jsonl",
        "artifacts/manifest.jsonl",
        "artifacts/blobs/not-an-artifact.bin",
        "collection.json",
        "analyst.json",
    ] {
        server.file(file, b"PRIVATE_STORE_CANARY: not JSON or artifact bytes\n");
    }
    server.file("package.json", GOLDEN_EVIDENCE_PACKAGE);
    assert!(
        !server
            .root
            .path()
            .join("unexpected-helper.sh.invoked")
            .exists()
    );
    let before = snapshot(server.root.path());
    let package = golden_evidence_package();
    assert_eq!(package["package_id"], GOLDEN_EVIDENCE_PACKAGE_ID);
    assert_eq!(
        origin_trace_backend::evidence_package::package_id(&package).unwrap(),
        GOLDEN_EVIDENCE_PACKAGE_ID
    );
    let result = validate_package_http(&server, GOLDEN_EVIDENCE_PACKAGE, 200).await;
    assert_untrusted_package_result(&result, "valid");
    assert_eq!(result["package_id"], GOLDEN_EVIDENCE_PACKAGE_ID);
    assert_eq!(result["issues"], json!([]));
    assert_eq!(result["issues_truncated"], false);
    assert_eq!(
        result["checks"],
        json!({"structure":"passed","semantic_digest":"passed","references":"passed","metadata_profile":"passed"})
    );
    assert_eq!(
        result,
        origin_trace_backend::evidence_package::validate_bytes(GOLDEN_EVIDENCE_PACKAGE).unwrap()
    );
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["call", "validate_evidence_package", "--endpoint-file"])
        .arg(server.root.path().join("endpoint"))
        .arg("--body-file")
        .arg(server.root.path().join("package.json"))
        .arg("--show-headers")
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        result
    );
    let headers: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(headers["status"], 200);
    assert_eq!(headers["headers"]["cache-control"], "no-store");
    assert_eq!(headers["headers"]["x-content-type-options"], "nosniff");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("PRIVATE_STORE_CANARY"));
    let mut stdin_call = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "validate_evidence_package",
            "--base-url",
            &server.url,
            "--body-file",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(
        &mut stdin_call.stdin.take().unwrap(),
        GOLDEN_EVIDENCE_PACKAGE,
    )
    .unwrap();
    let output = stdin_call.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        result
    );
    let output_path = server.root.path().join("not-created.json");
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "validate_evidence_package",
            "--base-url",
            &server.url,
        ])
        .arg("--body-file")
        .arg(server.root.path().join("package.json"))
        .arg("--output")
        .arg(&output_path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&std::fs::read(&output_path).unwrap()).unwrap(),
        result
    );
    std::fs::remove_file(output_path).unwrap();
    assert_eq!(snapshot(server.root.path()), before);
}

#[test]
fn evidence_package_cli_lists_and_describes_the_contract_without_a_server() {
    let list = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .arg("list")
        .output()
        .unwrap();
    assert!(list.status.success(), "{list:?}");
    assert!(String::from_utf8(list.stdout).unwrap().lines().any(|line| {
        line == "validate_evidence_package\tPOST\t/api/evidence/packages/validate"
    }));
    for command in [vec!["spec"], vec!["describe", "validate_evidence_package"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args(&command)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty());
        let document: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(
            document["components"]["schemas"]
                .get("EvidencePackage")
                .is_some()
        );
        assert!(
            document["components"]["schemas"]
                .get("EvidencePackageValidationResult")
                .is_some()
        );
        if command[0] == "describe" {
            assert_eq!(document["method"], "POST");
            assert_eq!(document["path"], EVIDENCE_PACKAGE_ROUTE);
            assert_eq!(document["x-max-body-bytes"], 9007199254740991u64);
        } else {
            assert_eq!(document, specification());
        }
    }
}

#[tokio::test]
async fn evidence_package_duplicate_members_are_invalid_over_http_and_rejected_locally_by_cli() {
    let server = Server::start().await;
    let no_requests = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    no_requests.set_nonblocking(true).unwrap();
    let unused_url = format!("http://{}", no_requests.local_addr().unwrap());
    for (index, raw) in duplicate_package_bodies().iter().enumerate() {
        let result = validate_package_http(&server, raw.as_bytes(), 200).await;
        assert_untrusted_package_result(&result, "invalid");
        assert_eq!(result["package_id"], Value::Null);
        assert_eq!(result["checks"]["structure"], "failed");
        assert_eq!(
            result["issues"],
            json!([{"code":"duplicate_json_key","section":"package","index":null}])
        );
        assert!(!result.to_string().contains("PRIVATE_DUPLICATE_MEMBER"));
        let file = server.root.path().join(format!("duplicate-{index}.json"));
        std::fs::write(&file, raw).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args([
                "call",
                "validate_evidence_package",
                "--base-url",
                &unused_url,
            ])
            .arg("--body-file")
            .arg(file)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty());
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            "reb-api: The package contains a duplicate JSON key\n"
        );
        assert_eq!(
            no_requests.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "CLI must reject duplicate members before contacting the endpoint"
        );
    }
}

#[tokio::test]
async fn evidence_package_rehashed_contradictions_fail_over_http_and_cli() {
    let server = Server::start_with_helper_canaries(true).await;
    for case in [
        "conflicting_target",
        "present_target_in_hole",
        "adjacent_holes",
        "missing_hole_neighbor",
        "known_truncation",
    ] {
        let mut package = golden_evidence_package();
        if matches!(case, "adjacent_holes" | "missing_hole_neighbor") {
            package["records"]["events"][1]["key"]["sequence_number"] = json!("5");
            package["selection"]["events"][1]["sequence_number"] = json!("5");
            for relation in package["relationships"].as_array_mut().unwrap() {
                if relation["relation"] == "parent_event" {
                    relation["from_key"]["sequence_number"] = json!("5");
                }
            }
        }
        let references: &[(usize, &str, &str)] = match case {
            "conflicting_target" => &[
                (0, "99", "outside_selection"),
                (1, "99", "missing_in_retained_source"),
            ],
            "present_target_in_hole" => &[(1, "2", "outside_selection")],
            "missing_hole_neighbor" => &[(1, "2", "missing_in_retained_source")],
            _ => &[],
        };
        for (index, target, resolution) in references {
            let event = &mut package["records"]["events"][*index];
            event["parent_event_id"] = json!(target);
            let from = event["key"].clone();
            let mut to = from.clone();
            to["sequence_number"] = json!(target);
            package["relationships"]
                .as_array_mut()
                .unwrap()
                .retain(|r| !(r["from_key"] == from && r["relation"] == "parent_event"));
            let mut relation = json!({"from_kind":"event","from_key":from,"relation":"parent_event","to_kind":"event","to_key":to,"resolution":resolution});
            package["relationships"]
                .as_array_mut()
                .unwrap()
                .push(relation.clone());
            let limitation = if *resolution == "missing_in_retained_source" {
                relation.as_object_mut().unwrap().remove("resolution");
                relation["kind"] = json!("missing_reference");
                package["gaps"].as_array_mut().unwrap().push(relation);
                "reference_missing"
            } else {
                "reference_outside_selection"
            };
            package["coverage"]["events"]["limitations"]
                .as_array_mut()
                .unwrap()
                .push(json!(limitation));
        }
        let holes = match case {
            "present_target_in_hole" => vec![("2", "2")],
            "adjacent_holes" => vec![("2", "2"), ("3", "4")],
            "missing_hole_neighbor" => vec![("3", "3")],
            _ => vec![],
        };
        if !holes.is_empty() {
            package["coverage"]["events"]["capture_state"] = json!("partial");
            package["coverage"]["events"]["limitations"]
                .as_array_mut()
                .unwrap()
                .push(json!("sequence_discontinuity"));
        }
        for (first, last) in holes {
            package["gaps"].as_array_mut().unwrap().push(json!({"kind":"sequence_discontinuity","session_id":"7","process_id":42,"first_missing_sequence":first,"last_missing_sequence":last}));
        }
        if case == "known_truncation" {
            package["records"]["events"][0]["flags"] = json!(1);
            package["records"]["events"][0]["payload_truncated"] = Value::Null;
            package["records"]["events"][0]["operation"] = Value::Null;
        }
        package["package_id"] =
            json!(origin_trace_backend::evidence_package::package_id(&package).unwrap());
        let raw = serde_json::to_vec(&package).unwrap();
        let result = validate_package_http(&server, &raw, 200).await;
        assert_untrusted_package_result(&result, "invalid");
        assert_eq!(
            result["checks"]["semantic_digest"], "passed",
            "{case}: {result}"
        );
        let expected = if case == "conflicting_target" {
            "invalid_reference_state"
        } else {
            "invalid_coverage"
        };
        assert!(
            result["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|issue| issue["code"] == expected),
            "{case}: {result}"
        );
        server.file("contradiction.json", &raw);
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args([
                "call",
                "validate_evidence_package",
                "--base-url",
                &server.url,
                "--body-file",
            ])
            .arg(server.root.path().join("contradiction.json"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{case}: {output:?}");
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            result
        );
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
async fn evidence_package_versions_profiles_and_digest_changes_remain_validity_data() {
    let server = Server::start().await;
    for (field, value, code) in [
        ("protocol_version", json!(2), "unsupported_version"),
        (
            "serialization_profile",
            json!("future-serialization"),
            "unsupported_profile",
        ),
        (
            "redaction_profile",
            json!("future-redaction"),
            "unsupported_profile",
        ),
        (
            "semantics_profile",
            json!("future-semantics"),
            "unsupported_profile",
        ),
    ] {
        let mut package = golden_evidence_package();
        package[field] = value;
        let result =
            validate_package_http(&server, &serde_json::to_vec(&package).unwrap(), 200).await;
        assert_untrusted_package_result(&result, "unsupported");
        assert_eq!(result["package_id"], Value::Null);
        assert_eq!(result["issues"][0]["code"], code);
        assert!(
            result["checks"]
                .as_object()
                .unwrap()
                .values()
                .all(|v| v == "not_run")
        );
        server.file("unsupported.json", &serde_json::to_vec(&package).unwrap());
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args([
                "call",
                "validate_evidence_package",
                "--base-url",
                &server.url,
            ])
            .arg("--body-file")
            .arg(server.root.path().join("unsupported.json"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            result
        );
    }
    let mut changed = golden_evidence_package();
    changed["records"]["events"][0]["monotonic_time_ns"] = json!("11");
    let mismatch =
        validate_package_http(&server, &serde_json::to_vec(&changed).unwrap(), 200).await;
    assert_untrusted_package_result(&mismatch, "invalid");
    assert_eq!(mismatch["checks"]["semantic_digest"], "failed");
    assert_eq!(mismatch["package_id"], Value::Null);
    assert!(
        mismatch["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["code"] == "digest_mismatch")
    );
    changed["package_id"] =
        json!(origin_trace_backend::evidence_package::package_id(&changed).unwrap());
    assert_ne!(changed["package_id"], GOLDEN_EVIDENCE_PACKAGE_ID);
    let valid = validate_package_http(&server, &serde_json::to_vec(&changed).unwrap(), 200).await;
    assert_untrusted_package_result(&valid, "valid");
    assert_eq!(valid["package_id"], changed["package_id"]);
}

#[tokio::test]
async fn evidence_package_closed_projection_rejects_rehashed_private_fields_without_echo() {
    let server = Server::start().await;
    let no_fetches = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    no_fetches.set_nonblocking(true).unwrap();
    let private_url = format!(
        "http://{}/PRIVATE_VALUE_CANARY",
        no_fetches.local_addr().unwrap()
    );
    for (pointer, field) in [
        ("", "PRIVATE_FIELD_NAME"),
        ("/selection/events/0", "url"),
        ("/provenance", "local_path"),
        ("/coverage/events", "raw_error"),
        ("/records/events/0", "payload"),
        ("/records/events/0", "payload_encoding"),
        ("/records/events/0", "payload_sha256"),
        ("/records/events/0", "preview"),
        ("/records/events/0", "url"),
        ("/records/events/0", "headers"),
        ("/records/artifacts/0", "content_path"),
        ("/records/artifacts/0", "mime_type"),
        ("/records/artifacts/0", "metadata"),
        ("/records/artifacts/0", "bytes"),
        ("/relationships/0", "source_path"),
        ("/gaps/0", "snippet"),
    ] {
        let mut package = golden_evidence_package();
        package.pointer_mut(pointer).unwrap()[field] = if field == "url" {
            json!(private_url)
        } else {
            json!("PRIVATE_VALUE_CANARY")
        };
        package["package_id"] =
            json!(origin_trace_backend::evidence_package::package_id(&package).unwrap());
        let result =
            validate_package_http(&server, &serde_json::to_vec(&package).unwrap(), 200).await;
        assert_untrusted_package_result(&result, "invalid");
        assert_eq!(result["checks"]["structure"], "failed", "{pointer}/{field}");
        assert_eq!(result["checks"]["metadata_profile"], "failed");
        assert!(
            result["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["code"] == "forbidden_metadata_field")
        );
        let output = result.to_string();
        assert!(!output.contains("PRIVATE_FIELD_NAME"));
        assert!(!output.contains("PRIVATE_VALUE_CANARY"));
        assert!(!output.contains(pointer) || pointer.is_empty());
    }
    let mut package = golden_evidence_package();
    let mut invalid = package["records"]["events"][0].clone();
    invalid["outcome"] = json!("PRIVATE_SUCCESS_CLAIM");
    package["records"]["events"] = json!(vec![invalid; 80]);
    let result = validate_package_http(&server, &serde_json::to_vec(&package).unwrap(), 200).await;
    assert_untrusted_package_result(&result, "invalid");
    assert_eq!(result["issues"].as_array().unwrap().len(), 64);
    assert_eq!(result["issues_truncated"], true);
    assert!(!result.to_string().contains("PRIVATE_SUCCESS_CLAIM"));
    assert_eq!(
        no_fetches.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "Validation must not fetch submitted references"
    );
}

#[tokio::test]
async fn evidence_package_bodies_of_any_size_validate_and_local_trust_is_enforced() {
    let server = Server::start().await;
    for raw in [
        b"{".as_slice(),
        b"{\"PRIVATE_MALFORMED_VALUE\":}".as_slice(),
        b"{\"invalid_utf8\":\"\xff\"}".as_slice(),
        b"[]".as_slice(),
        b"null".as_slice(),
        b"\"path-or-url-is-not-a-package\"".as_slice(),
        b"1".as_slice(),
    ] {
        let error = validate_package_http(&server, raw, 400).await;
        assert!(!error.to_string().contains("PRIVATE_MALFORMED_VALUE"));
        assert!(!error.to_string().contains("invalid_utf8"));
    }
    let invalid = validate_package_http(&server, b"{}", 200).await;
    assert_untrusted_package_result(&invalid, "invalid");
    // A body was refused past 4 MiB and a string past 4,096 bytes. Bodies
    // and strings of any size are read, over HTTP and through the CLI.
    let mut large = GOLDEN_EVIDENCE_PACKAGE.to_vec();
    large.resize(5 << 20, b' ');
    assert_untrusted_package_result(&validate_package_http(&server, &large, 200).await, "valid");
    server.file("large.json", &large);
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "validate_evidence_package",
            "--base-url",
            &server.url,
        ])
        .arg("--body-file")
        .arg(server.root.path().join("large.json"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_untrusted_package_result(&serde_json::from_slice(&output.stdout).unwrap(), "valid");
    let long_string = serde_json::to_vec(&json!({"unknown":"x".repeat(1 << 20)})).unwrap();
    let invalid = validate_package_http(&server, &long_string, 200).await;
    assert_untrusted_package_result(&invalid, "invalid");
    assert!(
        invalid["issues"]
            .as_array()
            .unwrap()
            .iter()
            .all(|issue| issue["code"] != "resource_limit"),
        "{invalid}"
    );
    for (header, value) in [
        ("Host", "example.test:7319"),
        ("Origin", "https://example.test"),
        ("Sec-Fetch-Site", "cross-site"),
    ] {
        let response = server
            .client
            .post(format!("{}{}", server.url, EVIDENCE_PACKAGE_ROUTE))
            .header(header, value)
            .header("content-type", "application/json")
            .body(GOLDEN_EVIDENCE_PACKAGE)
            .send()
            .await
            .unwrap();
        assert_contract_response(response, "post", EVIDENCE_PACKAGE_ROUTE, 403).await;
    }
}

#[cfg(unix)]
const EXPORT_PACKAGE_ROUTE: &str = "/api/evidence/packages/export";
#[cfg(unix)]
fn prepare_export_fixture(server: &Server) -> Value {
    use std::os::unix::fs::PermissionsExt;
    server.file(
        "events.jsonl",
        include_bytes!("../../assets/evidence-packages/source-v1/events.jsonl"),
    );
    let manifest = include_bytes!("../../assets/evidence-packages/source-v1/manifest.jsonl");
    server.file("artifacts/manifest.jsonl", manifest);
    let rows: Vec<Value> = std::str::from_utf8(manifest)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for (row, blob) in rows.iter().zip([
        include_bytes!("../../assets/evidence-packages/source-v1/javascript.bin").as_slice(),
        include_bytes!("../../assets/evidence-packages/source-v1/wasm.bin").as_slice(),
    ]) {
        server.file(
            &format!("artifacts/{}", row["content_path"].as_str().unwrap()),
            blob,
        );
    }
    for name in ["events.jsonl.reb-lock-v1", "artifacts/evidence.reb-lock-v1"] {
        server.file(name, b"REB_EVIDENCE_GUARD_V1\n");
        std::fs::set_permissions(
            server.root.path().join(name),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }
    serde_json::from_slice(include_bytes!(
        "../../assets/evidence-packages/source-v1/selection.json"
    ))
    .unwrap()
}
#[cfg(unix)]
#[tokio::test]
async fn guarded_export_round_trips_canonical_private_cli_bytes_without_secrets_or_effects() {
    use std::os::unix::fs::PermissionsExt;
    let server = Server::start_with_helper_canaries(true).await;
    let mut selection = prepare_export_fixture(&server);
    let before = snapshot(server.root.path());
    let response = server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await;
    let bytes = assert_contract_response(response, "post", EXPORT_PACKAGE_ROUTE, 200).await;
    let package: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        package,
        serde_json::from_slice::<Value>(include_bytes!(
            "../../assets/evidence-packages/exported-v1.json"
        ))
        .unwrap()
    );
    assert_eq!(
        package["package_id"],
        "reb-package-v1:sha256:8d38c640d538fb57565723579edbc25588ae7707552b25db94386af4357b5461"
    );
    assert_eq!(package["records"]["events"].as_array().unwrap().len(), 3);
    assert_eq!(package["records"]["artifacts"].as_array().unwrap().len(), 2);
    assert_eq!(
        package["records"]["events"][0]["operation"],
        "AudioBuffer.getChannelData"
    );
    assert!(package["records"]["events"][2]["thread_id"].is_null());
    assert!(package["records"]["artifacts"][1]["execution_context_id"].is_null());
    assert_eq!(package["coverage"]["events"]["capture_state"], "partial");
    assert_eq!(package["coverage"]["artifacts"]["capture_state"], "unknown");
    assert_eq!(
        package["provenance"]["consistency"],
        "cooperative_stopped_store_v1"
    );
    assert!(package["provenance"]["producer_build"].is_null());
    assert!(
        package["gaps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == "sequence_discontinuity"
                && v["first_missing_sequence"] == "3"
                && v["last_missing_sequence"] == "3")
    );
    assert!(
        package["gaps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == "queue_drop_marker"
                && v["reported_dropped_count"] == "5"
                && v["occurrences"] == 2)
    );
    for resolution in [
        "outside_selection",
        "missing_in_retained_source",
        "insufficient_identity",
        "included",
    ] {
        assert!(
            package["relationships"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["resolution"] == resolution),
            "{resolution}"
        );
    }
    assert!(!String::from_utf8_lossy(&bytes).contains("CANARY"));
    let validation = server
        .action(EVIDENCE_PACKAGE_ROUTE, package.clone())
        .await
        .json::<Value>()
        .await
        .unwrap();
    assert_untrusted_package_result(&validation, "valid");
    assert_eq!(snapshot(server.root.path()), before);
    // Row/selection order and omitted raw secret values are not semantic identity.
    let mut rows: Vec<Value> = std::str::from_utf8(include_bytes!(
        "../../assets/evidence-packages/source-v1/events.jsonl"
    ))
    .unwrap()
    .lines()
    .map(|line| serde_json::from_str(line).unwrap())
    .collect();
    rows.reverse();
    rows[0]["unknown_extension"]["Authorization"] = json!("DIFFERENT_CANARY");
    server.file("events.jsonl", &jsonl(&rows));
    selection["selection"]["events"]
        .as_array_mut()
        .unwrap()
        .reverse();
    selection["selection"]["artifacts"]
        .as_array_mut()
        .unwrap()
        .reverse();
    let reordered = server
        .action(EXPORT_PACKAGE_ROUTE, selection.clone())
        .await
        .bytes()
        .await
        .unwrap();
    assert_eq!(reordered.as_ref(), bytes.as_slice());
    server.file("selection.json", &serde_json::to_vec(&selection).unwrap());
    let output_path = server.root.path().join("selected.reb-evidence.json");
    let call = || {
        Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args([
                "call",
                "export_evidence_package",
                "--base-url",
                &server.url,
                "--body-file",
            ])
            .arg(server.root.path().join("selection.json"))
            .arg("--output")
            .arg(&output_path)
            .output()
            .unwrap()
    };
    let output = call();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty());
    assert_eq!(std::fs::read(&output_path).unwrap(), bytes);
    assert_eq!(
        std::fs::metadata(&output_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    // An existing output is refused before the export is asked for, so the
    // answer does not depend on how the server fares.
    let second = call();
    let refusal = String::from_utf8_lossy(&second.stderr);
    assert_eq!(second.status.code(), Some(2), "{refusal}");
    assert!(
        refusal.contains("already exists. No request was sent"),
        "{refusal}"
    );
    assert_eq!(std::fs::read(&output_path).unwrap(), bytes);
    let result = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "validate_evidence_package",
            "--base-url",
            &server.url,
            "--body-file",
        ])
        .arg(&output_path)
        .output()
        .unwrap();
    assert!(result.status.success());
    assert_untrusted_package_result(&serde_json::from_slice(&result.stdout).unwrap(), "valid");
    assert!(
        !server
            .root
            .path()
            .join("unexpected-helper.sh.invoked")
            .exists()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn guarded_export_reads_stores_of_any_size_and_packages_past_the_old_counts() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    // An export scanned at most 64 MiB and 100,000 rows of events and 16 MiB
    // and 10,000 rows of manifest, and a package held at most 1,024 events and
    // 64 artifacts in 4 MiB. A comparison held two such packages and paged at
    // most 2,181 rows. This store is past every one of those bounds; it is
    // generated here and removed with the server's directory.
    let server = Server::start().await;
    // The hole is no selected event's: every 12th event is selected.
    let (rows, hole, artifacts) = (120_000u64, 100_501u64, 12_000u64);
    let payload = hex::encode("Date.now");
    let mut events = std::io::BufWriter::new(
        std::fs::File::create(server.root.path().join("events.jsonl")).unwrap(),
    );
    for n in (1..=rows).filter(|n| *n != hole) {
        writeln!(events, r#"{{"protocol_version":3,"session_id":"7","process_id":42,"sequence_number":"{n}","monotonic_time_ns":"{}","navigation_id":"100","frame_id":"200","thread_id":5,"tab_id":1,"artifact_id":"0","parent_event_id":"0","request_id":"0","browser_context_id_high":"11","browser_context_id_low":"12","initiator_request_id":0,"initiator_process_id":0,"category":"runtime","type":"api_call","status_code":0,"error_code":0,"resource_type":0,"flags":0,"encoded_data_length":"0","decoded_body_length":"0","payload_size":8,"payload_truncated":false,"payload_encoding":"hex","payload":"{payload}","unknown_extension":{{"padding":"{}"}}}}"#, n * 100, "p".repeat(120)).unwrap();
    }
    events.into_inner().unwrap().sync_all().unwrap();
    let store = std::fs::metadata(server.root.path().join("events.jsonl"))
        .unwrap()
        .len();
    assert!(store > 64 << 20, "{store}");
    let blob = include_bytes!("../../assets/evidence-packages/source-v1/javascript.bin");
    let hash = hex::encode(sha2::Sha256::digest(blob));
    server.file(&format!("artifacts/blobs/{hash}.bin"), blob);
    std::fs::set_permissions(
        server
            .root
            .path()
            .join(format!("artifacts/blobs/{hash}.bin")),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let mut manifest = Vec::new();
    for n in 1..=artifacts {
        writeln!(manifest, r#"{{"protocol_version":1,"session_id":"7","artifact_id":"{n}","navigation_id":"100","frame_id":"200","parent_artifact_id":"0","creator_event_id":"0","kind":"javascript","url":"https://example.test/{n}.js","mime_type":"text/javascript","byte_size":{},"sha256":"{hash}","sensitive":false,"content_path":"blobs/{hash}.bin","execution_context_id":"7","capture_origin":"dynamic_javascript"}}"#, blob.len()).unwrap();
    }
    server.file("artifacts/manifest.jsonl", &manifest);
    for name in ["events.jsonl.reb-lock-v1", "artifacts/evidence.reb-lock-v1"] {
        server.file(name, b"REB_EVIDENCE_GUARD_V1\n");
        std::fs::set_permissions(
            server.root.path().join(name),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }
    // Every 12th event, the last of them past the first 64 MiB, and every
    // 120th artifact, the last of them past the first 10,000 rows.
    let selected_events: Vec<u64> = (1..=rows).filter(|n| n % 12 == 0).collect();
    let selected_artifacts: Vec<u64> = (1..=artifacts).filter(|n| n % 120 == 0).collect();
    let selection = json!({"protocol_version": 1, "selection": {
        "events": selected_events.iter().map(|n| json!({"session_id": "7", "process_id": 42, "sequence_number": n.to_string()})).collect::<Vec<_>>(),
        "artifacts": selected_artifacts.iter().map(|n| json!({"session_id": "7", "artifact_id": n.to_string()})).collect::<Vec<_>>()}});
    assert!(serde_json::to_vec(&selection).unwrap().len() > 256 << 10);
    let response = server
        .client
        .post(format!("{}{EXPORT_PACKAGE_ROUTE}", server.url))
        .json(&selection)
        .timeout(PACKAGE_WAIT)
        .send()
        .await
        .unwrap();
    let bytes = assert_contract_response(response, "post", EXPORT_PACKAGE_ROUTE, 200).await;
    assert!(bytes.len() > 4 << 20, "{}", bytes.len());
    let package: Value = serde_json::from_slice(&bytes).unwrap();
    let records = |section: &str| package["records"][section].as_array().unwrap().len();
    assert_eq!(records("events"), selected_events.len());
    assert_eq!(records("artifacts"), selected_artifacts.len());
    assert_eq!(
        package["coverage"]["events"]["selected_count"],
        selected_events.len()
    );
    assert_eq!(package["coverage"]["events"]["source_scan"], "complete");
    assert_eq!(
        package["records"]["events"][selected_events.len() - 1]["key"]["sequence_number"],
        rows.to_string()
    );
    // The one absent row inside the selected window is named, and no other.
    assert_eq!(
        package["gaps"],
        json!([{"kind": "sequence_discontinuity", "session_id": "7", "process_id": 42,
            "first_missing_sequence": hole.to_string(), "last_missing_sequence": hole.to_string()}])
    );
    assert_eq!(package["coverage"]["events"]["capture_state"], "partial");
    assert_untrusted_package_result(&validate_package_http(&server, &bytes, 200).await, "valid");
    // The CLI writes and validates the same bytes.
    server.file("selection.json", &serde_json::to_vec(&selection).unwrap());
    let output_path = server.root.path().join("large.reb-evidence.json");
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "export_evidence_package",
            "--base-url",
            &server.url,
            "--timeout",
            "600",
        ])
        .arg("--body-file")
        .arg(server.root.path().join("selection.json"))
        .arg("--output")
        .arg(&output_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(std::fs::read(&output_path).unwrap(), bytes);
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "validate_evidence_package",
            "--base-url",
            &server.url,
            "--timeout",
            "600",
        ])
        .arg("--body-file")
        .arg(&output_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_untrusted_package_result(&serde_json::from_slice(&output.stdout).unwrap(), "valid");
    // Two such packages compare, and their last row pages past 2,181.
    let mut changed = package.clone();
    changed["records"]["events"][9000]["monotonic_time_ns"] = json!("1");
    changed["package_id"] =
        json!(origin_trace_backend::evidence_package::package_id(&changed).unwrap());
    let mut body = comparison_body(&package, &changed);
    body["offset"] = json!(9000);
    body["limit"] = json!(100);
    let body = serde_json::to_vec(&body).unwrap();
    assert!(body.len() > (8 << 20) + 4096, "{}", body.len());
    let result = compare_package_http(&server, &body, 200).await;
    let total = selected_events.len() + selected_artifacts.len() + 5;
    assert_eq!(result["page"]["total"], total);
    assert_eq!(result["counts"]["changed_declared_metadata"], 1);
    assert_eq!(result["rows"].as_array().unwrap().len(), 100);
    assert_eq!(result["page"]["next_offset"], 9100);
    server.file("comparison.json", &body);
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "compare_evidence_packages",
            "--base-url",
            &server.url,
            "--timeout",
            "600",
        ])
        .arg("--body-file")
        .arg(server.root.path().join("comparison.json"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cli: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(cli["rows"], result["rows"]);
}

#[cfg(unix)]
#[tokio::test]
async fn guarded_export_selection_guards_privacy_conflicts_and_missing_sources_fail_closed() {
    use std::{
        fs,
        os::{
            fd::AsRawFd,
            unix::fs::{PermissionsExt, symlink},
        },
    };
    let server = Server::start().await;
    let selection = prepare_export_fixture(&server);
    let assert_error = |response: reqwest::Response, status: u16, code: &'static str| async move {
        let bytes = assert_contract_response(response, "post", EXPORT_PACKAGE_ROUTE, status).await;
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["code"], code);
        assert_eq!(value["details"], json!({}));
        assert!(!String::from_utf8_lossy(&bytes).contains("CANARY"));
    };
    let mut missing = selection.clone();
    missing["selection"]["events"][0]["sequence_number"] = json!("5");
    assert_error(
        server.action(EXPORT_PACKAGE_ROUTE, missing).await,
        404,
        "target_unavailable",
    )
    .await;
    let mut duplicate = selection.clone();
    let item = duplicate["selection"]["events"][0].clone();
    duplicate["selection"]["events"]
        .as_array_mut()
        .unwrap()
        .push(item);
    assert_error(
        server.action(EXPORT_PACKAGE_ROUTE, duplicate).await,
        400,
        "invalid_request",
    )
    .await;
    for guard in ["events.jsonl.reb-lock-v1", "artifacts/evidence.reb-lock-v1"] {
        let file = fs::File::open(server.root.path().join(guard)).unwrap();
        assert_eq!(
            unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        assert_error(
            server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
            409,
            "state_conflict",
        )
        .await;
        drop(file);
    }
    let original = fs::read(server.root.path().join("events.jsonl")).unwrap();
    let mut rows: Vec<Value> = std::str::from_utf8(&original)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    rows.push(rows[0].clone());
    server.file("events.jsonl", &jsonl(&rows));
    assert_error(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        409,
        "state_conflict",
    )
    .await;
    rows.last_mut().unwrap()["unknown_extension"]["Authorization"] =
        json!("CANARY_DIFFERENT_SECRET");
    server.file("events.jsonl", &jsonl(&rows));
    assert_error(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        409,
        "state_conflict",
    )
    .await;
    server.file("events.jsonl", &original);
    for path in [
        "events.jsonl",
        "events.jsonl.reb-lock-v1",
        "artifacts/manifest.jsonl",
        "artifacts/evidence.reb-lock-v1",
    ] {
        let full = server.root.path().join(path);
        let saved = fs::read(&full).unwrap();
        let permissions = fs::metadata(&full).unwrap().permissions();
        fs::remove_file(&full).unwrap();
        assert_error(
            server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
            503,
            "dependency_unavailable",
        )
        .await;
        symlink("/dev/null", &full).unwrap();
        assert_error(
            server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
            503,
            "dependency_unavailable",
        )
        .await;
        fs::remove_file(&full).unwrap();
        fs::write(&full, saved).unwrap();
        fs::set_permissions(&full, permissions).unwrap();
    }
    fs::set_permissions(
        server.root.path().join("artifacts"),
        fs::Permissions::from_mode(0o777),
    )
    .unwrap();
    assert_error(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        503,
        "dependency_unavailable",
    )
    .await;
    fs::set_permissions(
        server.root.path().join("artifacts"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    // Event-only selection must not inspect the deliberately malformed artifact store.
    server.file("artifacts/manifest.jsonl", b"CANARY_MALFORMED_SOURCE");
    let mut event_only = selection.clone();
    event_only["selection"]["artifacts"] = json!([]);
    let event_package: Value = server
        .action(EXPORT_PACKAGE_ROUTE, event_only)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        event_package["coverage"]["artifacts"]["source_scan"],
        "not_read"
    );
    assert!(
        event_package["relationships"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["resolution"] == "not_inspected")
    );
    let empty = json!({"protocol_version":1,"selection":{"events":[],"artifacts":[]}});
    let empty_package: Value = server
        .action(EXPORT_PACKAGE_ROUTE, empty)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        empty_package["provenance"]["consistency"],
        "empty_selection"
    );
    for section in ["events", "artifacts"] {
        assert_eq!(
            empty_package["coverage"][section]["source_scan"],
            "not_read"
        );
        assert_eq!(
            empty_package["coverage"][section]["capture_state"],
            "unknown"
        );
    }
}

fn snapshot(root: &Path) -> std::collections::BTreeMap<std::path::PathBuf, String> {
    fn visit(
        root: &Path,
        path: &Path,
        result: &mut std::collections::BTreeMap<std::path::PathBuf, String>,
    ) {
        for entry in std::fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            // The backend keeps derived indexes beside the stores on its own
            // timers, so a run can see them appear with no request causing them.
            let name = entry.file_name().to_string_lossy().into_owned();
            if [
                ".requests-v2",
                ".events-v1",
                ".edges-v1",
                ".profiles-v1",
                ".lookup-v1",
            ]
            .iter()
            .any(|suffix| name.contains(suffix))
            {
                continue;
            }
            let path = entry.path();
            let key = path.strip_prefix(root).unwrap().to_path_buf();
            if entry.file_type().unwrap().is_dir() {
                result.insert(key, "directory".to_owned());
                visit(root, &path, result);
            } else {
                result.insert(
                    key,
                    hex::encode(Sha256::digest(std::fs::read(path).unwrap())),
                );
            }
        }
    }
    let mut result = std::collections::BTreeMap::new();
    visit(root, root, &mut result);
    result
}

#[cfg(unix)]
#[tokio::test]
async fn guarded_export_verifies_full_blobs_safe_paths_shared_hashes_and_zero_bytes() {
    use std::{fs, os::unix::fs::symlink};
    let server = Server::start().await;
    let mut selection = prepare_export_fixture(&server);
    selection["selection"]["events"] = json!([]);
    let manifest_path = server.root.path().join("artifacts/manifest.jsonl");
    let initial = fs::read(&manifest_path).unwrap();
    let mut manifest: Vec<Value> = std::str::from_utf8(&initial)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let blob_path = server
        .root
        .path()
        .join("artifacts")
        .join(manifest[0]["content_path"].as_str().unwrap());
    let original = fs::read(&blob_path).unwrap();
    let error = |response: reqwest::Response, status: u16| async move {
        let bytes = assert_contract_response(response, "post", EXPORT_PACKAGE_ROUTE, status).await;
        assert!(!String::from_utf8_lossy(&bytes).contains("CANARY"));
    };
    for index in [original.len() / 2, original.len() - 1] {
        let mut bytes = original.clone();
        bytes[index] ^= 1;
        fs::write(&blob_path, bytes).unwrap();
        error(
            server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
            422,
        )
        .await;
    }
    fs::write(&blob_path, &original).unwrap();
    manifest[0]["byte_size"] = json!(original.len() + 1);
    server.file("artifacts/manifest.jsonl", &jsonl(&manifest));
    error(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        422,
    )
    .await;
    // A blob past the 16 MiB that used to be refused is hashed whole and
    // named at its size.
    {
        use std::os::unix::fs::PermissionsExt;
        let large = vec![b'x'; 16 * 1024 * 1024 + 1];
        let hash = hex::encode(Sha256::digest(&large));
        let mut record = manifest.clone();
        record[0]["byte_size"] = json!(large.len());
        record[0]["sha256"] = json!(hash);
        record[0]["content_path"] = json!(format!("blobs/{hash}.bin"));
        let path = server
            .root
            .path()
            .join(format!("artifacts/blobs/{hash}.bin"));
        fs::write(&path, &large).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        server.file("artifacts/manifest.jsonl", &jsonl(&record));
        let response = server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await;
        let bytes = assert_contract_response(response, "post", EXPORT_PACKAGE_ROUTE, 200).await;
        let package: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            package["records"]["artifacts"][0]["byte_size"],
            (16 * 1024 * 1024 + 1).to_string()
        );
        fs::remove_file(&path).unwrap();
    }
    manifest[0]["byte_size"] = json!(original.len());
    for path in [
        "../CANARY_ESCAPE",
        "/CANARY_ABSOLUTE",
        "blobs/../CANARY_PARENT",
        "blobs/not-the-hash.bin",
    ] {
        manifest[0]["content_path"] = json!(path);
        server.file("artifacts/manifest.jsonl", &jsonl(&manifest));
        error(
            server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
            422,
        )
        .await;
    }
    server.file("artifacts/manifest.jsonl", &initial);
    fs::remove_file(&blob_path).unwrap();
    error(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        503,
    )
    .await;
    symlink("/dev/null", &blob_path).unwrap();
    error(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        503,
    )
    .await;
    fs::remove_file(&blob_path).unwrap();
    fs::write(&blob_path, &original).unwrap();
    fs::hard_link(&blob_path, server.root.path().join("hard-link.bin")).unwrap();
    error(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        503,
    )
    .await;
    fs::remove_file(server.root.path().join("hard-link.bin")).unwrap();
    let blobs = server.root.path().join("artifacts/blobs");
    let moved = server.root.path().join("saved-blobs");
    fs::rename(&blobs, &moved).unwrap();
    symlink(&moved, &blobs).unwrap();
    error(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        503,
    )
    .await;
    fs::remove_file(&blobs).unwrap();
    fs::rename(&moved, &blobs).unwrap();
    // Same original hash under distinct scoped artifact keys is legal; both
    // claims must still agree on original byte size. No bare-ID join is used.
    manifest = std::str::from_utf8(&initial)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    manifest[1]["sha256"] = manifest[0]["sha256"].clone();
    manifest[1]["content_path"] = manifest[0]["content_path"].clone();
    manifest[1]["byte_size"] = manifest[0]["byte_size"].clone();
    server.file("artifacts/manifest.jsonl", &jsonl(&manifest));
    assert_eq!(
        server
            .action(EXPORT_PACKAGE_ROUTE, selection.clone())
            .await
            .status(),
        200
    );
    let empty_hash = hex::encode(Sha256::digest([]));
    manifest[0]["sha256"] = json!(empty_hash);
    manifest[0]["content_path"] = json!(format!("blobs/{empty_hash}.bin"));
    manifest[0]["byte_size"] = json!(0);
    server.file(&format!("artifacts/blobs/{empty_hash}.bin"), b"");
    server.file("artifacts/manifest.jsonl", &jsonl(&manifest));
    let package: Value = server
        .action(EXPORT_PACKAGE_ROUTE, selection)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(package["records"]["artifacts"][0]["byte_size"], "0");
    assert_eq!(package["records"]["artifacts"][0]["sha256"], empty_hash);
    assert!(
        package["relationships"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["resolution"] == "insufficient_identity")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn guarded_export_rejects_raw_duplicates_bad_source_rows_cycles_and_cli_invalid_outputs() {
    use std::io::{Read, Write};
    let server = Server::start().await;
    let selection = prepare_export_fixture(&server);
    for body in [
        br#"{"protocol_version":1,"protocol_version":1,"selection":{"events":[],"artifacts":[]}}"#
            .as_slice(),
        br#"{"protocol_version":1,"selection":{"events":[],"events":[],"artifacts":[]}}"#
            .as_slice(),
    ] {
        let response = server
            .client
            .post(format!("{}{}", server.url, EXPORT_PACKAGE_ROUTE))
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_contract_response(response, "post", EXPORT_PACKAGE_ROUTE, 400).await;
        server.file("bad-selection.json", body);
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args([
                "call",
                "export_evidence_package",
                "--base-url",
                "http://127.0.0.1:1",
                "--body-file",
            ])
            .arg(server.root.path().join("bad-selection.json"))
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&output.stderr).contains("duplicate JSON key"));
    }
    let original = std::fs::read(server.root.path().join("events.jsonl")).unwrap();
    let original_rows: Vec<Value> = std::str::from_utf8(&original)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for (field, value) in [
        ("process_id", json!(0)),
        ("tab_id", Value::Null),
        ("category", json!("CANARY_UNKNOWN_CATEGORY")),
        ("monotonic_time_ns", json!("18446744073709551616")),
        ("payload", json!("CANARY_NOT_HEX")),
        ("flags", json!(8)),
        ("status_code", json!(2147483648u64)),
    ] {
        let mut rows = original_rows.clone();
        rows[1][field] = value;
        server.file("events.jsonl", &jsonl(&rows));
        let bytes = assert_contract_response(
            server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
            "post",
            EXPORT_PACKAGE_ROUTE,
            422,
        )
        .await;
        assert!(!String::from_utf8_lossy(&bytes).contains("CANARY"));
    }
    let mut rows = original_rows;
    rows[0]["parent_event_id"] = json!("4");
    rows[2]["parent_event_id"] = json!("1");
    server.file("events.jsonl", &jsonl(&rows));
    assert_contract_response(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        "post",
        EXPORT_PACKAGE_ROUTE,
        422,
    )
    .await;
    server.file("events.jsonl", b"{\"CANARY_KEY\":1,\"CANARY_KEY\":2}\n");
    let bytes = assert_contract_response(
        server.action(EXPORT_PACKAGE_ROUTE, selection).await,
        "post",
        EXPORT_PACKAGE_ROUTE,
        422,
    )
    .await;
    assert!(!String::from_utf8_lossy(&bytes).contains("CANARY"));
    // A successful HTTP status from an untrusted endpoint is insufficient for
    // CLI persistence. Invalid and incomplete responses leave no final entry.
    for (body, extra) in [
        (b"{\"CANARY_INVALID_EXPORT\":true}".to_vec(), 0),
        (
            include_bytes!("../../assets/evidence-packages/exported-v1.json").to_vec(),
            100,
        ),
    ] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let sender = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0; 4096];
            let _ = stream.read(&mut buffer);
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()+extra).unwrap();
            stream.write_all(&body).unwrap();
        });
        let output_path = server.root.path().join("never-created.json");
        server.file(
            "empty-selection.json",
            br#"{"protocol_version":1,"selection":{"events":[],"artifacts":[]}}"#,
        );
        let result = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args([
                "call",
                "export_evidence_package",
                "--base-url",
                &url,
                "--body-file",
            ])
            .arg(server.root.path().join("empty-selection.json"))
            .arg("--output")
            .arg(&output_path)
            .output()
            .unwrap();
        sender.join().unwrap();
        assert_eq!(result.status.code(), Some(2));
        assert!(!output_path.exists());
        assert!(!String::from_utf8_lossy(&result.stderr).contains("CANARY"));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn capture_clear_requires_stopped_guards_for_every_output_before_any_truncation() {
    use std::{
        fs,
        os::{fd::AsRawFd, unix::fs::PermissionsExt},
    };
    let socket = tempfile::tempdir().unwrap();
    let server = Server::start_with_args(&[
        "--broker-pid".into(),
        "2147483647".into(),
        "--socket".into(),
        socket.path().join("absent.sock").display().to_string(),
    ])
    .await;
    server.file("events.jsonl", b"legacy bytes\n");
    let clear = || {
        server.action(
            "/api/capture/actions",
            json!({"action":"clear","confirm":true}),
        )
    };
    assert_eq!(clear().await.status(), 503);
    assert_eq!(
        fs::read(server.root.path().join("events.jsonl")).unwrap(),
        b"legacy bytes\n"
    );
    for name in ["events.jsonl", "trace.jsonl", "signals.jsonl"] {
        server.file(name, b"retained bytes\n");
        let guard = format!("{name}.reb-lock-v1");
        server.file(&guard, b"REB_EVIDENCE_GUARD_V1\n");
        fs::set_permissions(
            server.root.path().join(guard),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }
    for name in ["events.jsonl", "trace.jsonl", "signals.jsonl"] {
        let guard = fs::File::open(server.root.path().join(format!("{name}.reb-lock-v1"))).unwrap();
        assert_eq!(
            unsafe { libc::flock(guard.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) },
            0
        );
        assert_eq!(clear().await.status(), 409);
        for path in ["events.jsonl", "trace.jsonl", "signals.jsonl"] {
            assert_eq!(
                fs::read(server.root.path().join(path)).unwrap(),
                b"retained bytes\n"
            );
        }
        // Dropping the file alone can leave the lock held: a child that
        // another test spawns while it is open keeps a copy of the
        // descriptor until its exec, and the lock belongs to the shared open
        // file description. Unlock it here, as frozen::Store does on drop.
        assert_eq!(unsafe { libc::flock(guard.as_raw_fd(), libc::LOCK_UN) }, 0);
        drop(guard);
    }
    assert_eq!(clear().await.status(), 200);
    for path in ["events.jsonl", "trace.jsonl", "signals.jsonl"] {
        assert!(fs::read(server.root.path().join(path)).unwrap().is_empty());
    }
    assert_eq!(clear().await.status(), 200);
}

#[cfg(unix)]
#[tokio::test]
async fn session_actions_drive_only_this_sessions_capture_browser() {
    use std::os::unix::fs::PermissionsExt;
    let idle = Server::start().await;
    let open = json!({"action":"open_url","url":"https://example.test/"});
    let response = idle.action("/api/session/actions", open.clone()).await;
    let bytes = assert_contract_response(response, "post", "/api/session/actions", 409).await;
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["code"],
        "idle_backend"
    );

    let root = tempfile::tempdir().unwrap();
    let socket = root.path().join("broker.sock");
    let profile = root.path().join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let record = root.path().join("brave-args");
    let brave = root.path().join("brave.sh");
    let server = Server::start_with_args(&[
        "--socket".into(),
        socket.display().to_string(),
        "--brave-binary".into(),
        brave.display().to_string(),
        "--brave-profile".into(),
        profile.display().to_string(),
        // PID 1 is never this backend's parent, so end must refuse.
        "--launcher-pid".into(),
        "1".into(),
    ])
    .await;
    let _broker = FakeBroker::start(server.root.path(), &socket);
    let call = |body: Value| server.action("/api/session/actions", body);
    let code = |bytes: Vec<u8>| serde_json::from_slice::<Value>(&bytes).unwrap()["code"].clone();

    let stopped = assert_contract_response(
        call(open.clone()).await,
        "post",
        "/api/session/actions",
        409,
    )
    .await;
    assert_eq!(code(stopped), "target_unavailable");
    assert!(
        !record.exists(),
        "no browser may start without the capture browser"
    );
    for body in [
        json!({"action":"open_url"}),
        json!({"action":"open_url","url":"ftp://example.test/"}),
        json!({"action":"open_url","url":"https://user:pw@example.test/"}),
        json!({"action":"end"}),
        json!({"action":"reload"}),
    ] {
        let response = call(body.clone()).await;
        assert_contract_response(response, "post", "/api/session/actions", 400).await;
    }
    // A stand-in capture browser: it records how it was invoked and, as a
    // connected capture browser would, a native record lands in the store.
    std::fs::write(
        &brave,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nprintf '%s\\n' '{}' >> '{}'\n",
            record.display(),
            metadata_event(1),
            server.root.path().join("events.jsonl").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&brave, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(
        format!("test-host-{}", std::process::id()),
        profile.join("SingletonLock"),
    )
    .unwrap();
    let opened =
        assert_contract_response(call(open).await, "post", "/api/session/actions", 200).await;
    assert_eq!(
        serde_json::from_slice::<Value>(&opened).unwrap(),
        json!({"ok":true,"action":"open_url","opened":"new_tab","capture_observed":true})
    );
    let arguments = std::fs::read_to_string(&record).unwrap();
    assert!(arguments.contains(&format!("--user-data-dir={}", profile.display())));
    assert!(
        arguments
            .lines()
            .any(|line| line == "https://example.test/")
    );
    // If the relay ever became a browser of its own, it would have no network.
    for isolation in [
        "--proxy-server=http://127.0.0.1:9",
        "--proxy-bypass-list=<-loopback>",
    ] {
        assert!(
            arguments.lines().any(|line| line == isolation),
            "{isolation}"
        );
    }
    // Input never reaches the screen from a test: CI and agent shells lack
    // macOS Accessibility, other platforms have no input path, and a trusted
    // developer shell finds no window for this test process.
    for body in [
        json!({"action":"list_inputs"}),
        json!({"action":"click","x":5,"y":5}),
        json!({"action":"click","role":"checkbox","name":"hCaptcha"}),
        json!({"action":"type","text":"hello"}),
        json!({"action":"press","key":"Enter"}),
        json!({"action":"scroll","dy":200}),
    ] {
        let response = call(body.clone()).await;
        let bytes = assert_contract_response(response, "post", "/api/session/actions", 409).await;
        let reason = code(bytes);
        assert!(
            reason == "dependency_unavailable" || reason == "target_unavailable",
            "{body}: {reason}"
        );
    }
    for body in [
        json!({"action":"click"}),
        json!({"action":"click","x":5}),
        json!({"action":"click","role":"AXButton"}),
        json!({"action":"press","key":"F13"}),
        json!({"action":"scroll","dy":0}),
        json!({"action":"type","text":""}),
    ] {
        let response = call(body.clone()).await;
        assert_contract_response(response, "post", "/api/session/actions", 400).await;
    }
    let end = call(json!({"action":"end","confirm":true})).await;
    let refused = assert_contract_response(end, "post", "/api/session/actions", 409).await;
    assert_eq!(code(refused), "target_unavailable");
    // A relay that has not returned by its deadline is stopped. It may already
    // have handed the URL over, so the outcome is unknown, and the session is
    // left running rather than declared lost.
    std::fs::write(&brave, "#!/bin/sh\nexec sleep 60\n").unwrap();
    let late = json!({"action":"open_url","url":"https://example.test/late"});
    let stuck =
        assert_contract_response(call(late).await, "post", "/api/session/actions", 409).await;
    let stuck = serde_json::from_slice::<Value>(&stuck).unwrap();
    assert_eq!(stuck["code"], "command_outcome_unknown");
    let text = stuck["error"].as_str().unwrap();
    assert!(text.contains("the session is still running"), "{text}");
    assert!(!text.contains("Start a new live session"), "{text}");
    assert_eq!(server.get("/api/health").await.status(), 200);
}

/// The browser tools act only on this backend's own live capture browser,
/// validate every request before anything platform specific runs, and say
/// where in the store an action's evidence starts.
#[cfg(unix)]
#[tokio::test]
async fn browser_tools_drive_only_this_sessions_capture_browser() {
    use std::os::unix::fs::PermissionsExt;
    let code = |bytes: Vec<u8>| serde_json::from_slice::<Value>(&bytes).unwrap()["code"].clone();
    let reads = [
        "/api/browser/tabs",
        "/api/browser/snapshot",
        "/api/browser/screenshot",
    ];
    let idle = Server::start().await;
    for route in reads {
        let bytes = assert_contract_response(idle.get(route).await, "get", route, 409).await;
        assert_eq!(code(bytes), "idle_backend", "{route}");
    }
    let wait = json!({"action":"wait","until":"network_idle","quiet_ms":100,"timeout_ms":2000});
    let response = idle.action("/api/browser/actions", wait.clone()).await;
    let bytes = assert_contract_response(response, "post", "/api/browser/actions", 409).await;
    assert_eq!(code(bytes), "idle_backend");
    // Queries are checked before the backend is asked anything.
    for route in [
        "/api/browser/tabs?index=1",
        "/api/browser/snapshot?offset=3",
        "/api/browser/snapshot?limit=0",
        "/api/browser/snapshot?limit=1001",
        "/api/browser/snapshot?page_text=yes",
        "/api/browser/screenshot?max_width=100",
        "/api/browser/screenshot?format=gif",
        "/api/browser/screenshot?refs=2",
    ] {
        let path = route.split('?').next().unwrap();
        assert_contract_response(idle.get(route).await, "get", path, 400).await;
    }

    let root = tempfile::tempdir().unwrap();
    let socket = root.path().join("broker.sock");
    let profile = root.path().join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let record = root.path().join("brave-args");
    let brave = root.path().join("brave.sh");
    // SIGUSR1 ends `sleep` as it ends the real broker, so capture can stop.
    let mut broker_process = Command::new("sleep").arg("60").spawn().unwrap();
    let server = Server::start_with_args(&[
        "--socket".into(),
        socket.display().to_string(),
        "--broker-pid".into(),
        broker_process.id().to_string(),
        "--brave-binary".into(),
        brave.display().to_string(),
        "--brave-profile".into(),
        profile.display().to_string(),
        "--launcher-pid".into(),
        "1".into(),
    ])
    .await;
    let mut broker = FakeBroker::start(server.root.path(), &socket);
    let call = |body: Value| server.action("/api/browser/actions", body);
    // Session actions, unknown fields and unsafe URLs never reach a browser.
    for body in [
        json!({"action":"list_inputs"}),
        json!({"action":"open_url","url":"https://example.test/"}),
        json!({"action":"end","confirm":true}),
        json!({"action":"reset_wasm_sample_budgets"}),
        json!({"action":"click"}),
        json!({"action":"click","ref":"12"}),
        json!({"action":"click","ref":"e0"}),
        json!({"action":"click","ref":"e1","x":1,"y":1}),
        json!({"action":"type","text":"a","ref":"e1","clear":"yes"}),
        json!({"action":"navigate","url":"javascript:alert(1)"}),
        json!({"action":"navigate","url":"chrome://settings"}),
        json!({"action":"navigate","url":"https://user:pw@example.test/"}),
        json!({"action":"new_tab"}),
        json!({"action":"back","steps":2}),
        json!({"action":"switch_tab"}),
        json!({"action":"switch_tab","index":200}),
        json!({"action":"close_tab","index":-1}),
        json!({"action":"wait","until":"idle"}),
        json!({"action":"wait","timeout_ms":60000}),
    ] {
        let response = call(body.clone()).await;
        assert_contract_response(response, "post", "/api/browser/actions", 400).await;
    }
    assert!(!record.exists(), "no request may reach the browser");
    // No process holds the profile yet.
    for route in reads {
        let bytes = assert_contract_response(server.get(route).await, "get", route, 409).await;
        assert_eq!(code(bytes), "target_unavailable", "{route}");
    }
    let bytes = assert_contract_response(
        call(wait.clone()).await,
        "post",
        "/api/browser/actions",
        409,
    )
    .await;
    assert_eq!(code(bytes), "target_unavailable");

    // A stand-in capture browser, as in the session action test: it records
    // how it was invoked and a native record lands in the store.
    std::fs::write(
        &brave,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nprintf '%s\\n' '{}' >> '{}'\n",
            record.display(),
            metadata_event(1),
            server.root.path().join("events.jsonl").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&brave, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(
        format!("test-host-{}", std::process::id()),
        profile.join("SingletonLock"),
    )
    .unwrap();
    // A wait reads only the store, so it runs anywhere.
    let settled = assert_contract_response(
        call(wait.clone()).await,
        "post",
        "/api/browser/actions",
        200,
    )
    .await;
    let settled = serde_json::from_slice::<Value>(&settled).unwrap();
    assert_eq!(settled["settled"], true);
    assert_eq!(settled["network_records"], 0);
    assert_eq!(settled["events_after"], "0");
    // A wait that cannot settle answers at timeout_ms, its last poll
    // included, so a client never times out first.
    let short = json!({"action":"wait","quiet_ms":10000,"timeout_ms":400});
    let unsettled =
        assert_contract_response(call(short).await, "post", "/api/browser/actions", 200).await;
    let unsettled = serde_json::from_slice::<Value>(&unsettled).unwrap();
    assert_eq!(unsettled["settled"], false);
    let waited = unsettled["waited_ms"].as_u64().unwrap();
    assert!((400..1400).contains(&waited), "{unsettled}");
    let longest = json!({"action":"wait","timeout_ms":20001});
    assert_contract_response(call(longest).await, "post", "/api/browser/actions", 400).await;
    // new_tab is the open_url relay, and events_after finds what was stored after it.
    let opened = call(json!({"action":"new_tab","url":"https://example.test/a"})).await;
    let opened = assert_contract_response(opened, "post", "/api/browser/actions", 200).await;
    let opened = serde_json::from_slice::<Value>(&opened).unwrap();
    assert_eq!(opened["capture_observed"], true);
    assert!(
        std::fs::read_to_string(&record)
            .unwrap()
            .lines()
            .any(|line| line == "https://example.test/a")
    );
    let after = opened["events_after"].as_str().unwrap();
    let caused: Value = server
        .get(&format!("/api/events?after={after}"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(caused["events"].as_array().unwrap().len(), 1, "{caused}");
    // A ref names an element of the latest snapshot and there is none, so
    // the answer is a new snapshot, before any Accessibility check. Other
    // platforms have no browser control at all.
    std::fs::remove_file(&record).unwrap();
    let no_snapshot = if cfg!(target_os = "macos") {
        "state_conflict"
    } else {
        "dependency_unavailable"
    };
    for body in [
        json!({"action":"click","ref":"e1"}),
        json!({"action":"type","text":"hello","ref":"e2","clear":true,"submit":true}),
        json!({"action":"scroll","ref":"e3"}),
    ] {
        let response = call(body.clone()).await;
        let bytes = assert_contract_response(response, "post", "/api/browser/actions", 409).await;
        assert_eq!(code(bytes), no_snapshot, "{body}");
    }
    // Everything else needs Accessibility (and the screenshot Screen
    // Recording), which a test process never has, or a window this test
    // process does not own. navigate checks them before it opens anything.
    for body in [
        json!({"action":"navigate","url":"https://example.test/b"}),
        json!({"action":"press","key":"Enter"}),
        json!({"action":"back"}),
        json!({"action":"reload"}),
        json!({"action":"switch_tab","index":0}),
        json!({"action":"close_tab"}),
        json!({"action":"wait","until":"load","timeout_ms":500}),
    ] {
        let response = call(body.clone()).await;
        let bytes = assert_contract_response(response, "post", "/api/browser/actions", 409).await;
        let reason = code(bytes);
        assert!(
            reason == "dependency_unavailable" || reason == "target_unavailable",
            "{body}: {reason}"
        );
    }
    assert!(!record.exists(), "a refused navigate opens nothing");
    for route in reads {
        let bytes = assert_contract_response(server.get(route).await, "get", route, 409).await;
        let reason = code(bytes);
        assert!(
            reason == "dependency_unavailable" || reason == "target_unavailable",
            "{route}: {reason}"
        );
    }
    // With capture stopped, driving the browser would leave no evidence, so
    // nothing reaches it, not even the relay that needs no Accessibility.
    let exited = std::thread::spawn(move || {
        broker_process.wait().unwrap();
        broker.exit();
    });
    capture_action(&server, json!({"action":"stop"}), 200).await;
    exited.join().unwrap();
    for body in [
        json!({"action":"new_tab","url":"https://example.test/stopped"}),
        json!({"action":"navigate","url":"https://example.test/stopped"}),
        json!({"action":"click","ref":"e1"}),
        wait,
    ] {
        let response = call(body.clone()).await;
        let bytes = assert_contract_response(response, "post", "/api/browser/actions", 409).await;
        assert_eq!(code(bytes), "native_capture_unavailable", "{body}");
    }
    assert!(!record.exists(), "a refused new_tab relays nothing");
}

fn source_facts_document(source: &str) -> Value {
    json!({
        "schema":"reb-javascript-source-facts-v2", "ok":true,
        "source_bytes":source.len(), "offset_unit":"utf-8-byte", "profile":"lexical-effects-v1",
        "coverage":{"status":"complete","diagnostics":[],"frontiers":[],
            "analyzed_range":{"start":0,"end":source.len()}},
        "scopes":[{"id":0,"parent_id":null,"range":{"start":0,"end":source.len()},"kind":"program"}],
        "bindings":[], "callables":[],
        "regions":[{"id":0,"parent_id":null,"callable_id":null,"range":{"start":0,"end":source.len()},"kind":"program","entry_order":0}],
        "operations":[]
    })
}

/// A summary or rows response without `cached`, which only says whether
/// an earlier request already analyzed these bytes.
fn uncached(mut value: Value) -> Value {
    value.as_object_mut().unwrap().remove("cached");
    value
}

async fn source_fact_rows(server: &Server, query: &str, status: u16) -> Value {
    let route = "/api/source-facts/rows";
    let bytes = assert_contract_response(
        server
            .get(&format!("{route}?session_id=11&artifact_id=7{query}"))
            .await,
        "get",
        route,
        status,
    )
    .await;
    serde_json::from_slice(&bytes).unwrap()
}

fn put_source_facts_artifact(server: &Server, bytes: &[u8], kind: &str) -> Value {
    let hash = hex::encode(Sha256::digest(bytes));
    let artifact = json!({
        "protocol_version":1,"artifact_id":"7","session_id":"11","navigation_id":"13",
        "frame_id":"17","parent_artifact_id":"0","creator_event_id":"19",
        "execution_context_id":"23","capture_origin":"dynamic_javascript",
        "kind":kind,"url":"https://example.test/source.js","mime_type":"text/javascript",
        "byte_size":bytes.len(),"sha256":hash,"sensitive":false,
        "content_path":format!("blobs/{hash}.bin")
    });
    let mut artifact = artifact;
    if kind != "javascript" {
        artifact["capture_origin"] = json!("unknown");
    }
    server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    artifact
}

#[tokio::test]
async fn source_format_lays_out_verified_javascript_with_whitespace_only_changes() {
    let server = Server::start().await;
    let route = "/api/source-format";
    let source = "var a=function(e,t){if(!e)return null;return{ok:!0,list:[1,2,3]}};";
    let artifact = put_source_facts_artifact(&server, source.as_bytes(), "javascript");
    let path = "/api/source-format?session_id=11&artifact_id=7";
    let bytes = assert_contract_response(server.get(path).await, "get", route, 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["status"], "formatted");
    assert_eq!(
        result["text"],
        "var a = function (e, t) {\n  if (!e) return null;\n  return { ok: !0, list: [1, 2, 3] }\n};\n"
    );
    assert_eq!(result["line_count"], 5);
    assert_eq!(result["cached"], false);
    assert_eq!(result["source"]["sha256"], artifact["sha256"]);
    assert!(result["source"].get("content_path").is_none());
    let window = format!("{path}&start_line=2&line_count=1");
    let bytes = assert_contract_response(server.get(&window).await, "get", route, 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["text"], "  if (!e) return null;");
    assert_eq!(result["window"], json!({"start_line": 2, "line_count": 1}));
    assert_eq!(result["cached"], true);
    for query in [
        "",
        "?session_id=11",
        "?session_id=11&artifact_id=7&start_line=1",
        "?session_id=11&artifact_id=7&start_line=0&line_count=1",
        "?session_id=11&artifact_id=7&start_line=1&line_count=10001",
        "?session_id=11&artifact_id=7&start_line=6&line_count=1",
        "?session_id=11&artifact_id=7&limit=1",
    ] {
        assert_contract_response(
            server.get(&format!("{route}{query}")).await,
            "get",
            route,
            400,
        )
        .await;
    }
    assert_contract_response(
        server
            .get("/api/source-format?session_id=12&artifact_id=7")
            .await,
        "get",
        route,
        404,
    )
    .await;
    put_source_facts_artifact(&server, b"function(){", "javascript");
    let bytes = assert_contract_response(server.get(path).await, "get", route, 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["status"], "unavailable");
    assert_eq!(result["reason"], "parse-failed");
    assert!(result["text"].is_null());
    put_source_facts_artifact(&server, b"{}", "source_map");
    assert_contract_response(server.get(path).await, "get", route, 400).await;
}

fn put_body_artifact(server: &Server, bytes: &[u8], kind: &str, mime: &str) {
    let hash = hex::encode(Sha256::digest(bytes));
    let artifact = json!({
        "protocol_version":1,"artifact_id":"7","session_id":"11","navigation_id":"0",
        "frame_id":"17","parent_artifact_id":"0","creator_event_id":"19",
        "execution_context_id":"0",
        "capture_origin":if kind == "request_body" {"network_request"} else {"network_response"},
        "kind":kind,"url":"https://api.example.test/collect","mime_type":mime,
        "byte_size":bytes.len(),"sha256":hash,"sensitive":true,
        "content_path":format!("blobs/{hash}.bin")
    });
    server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
}

#[tokio::test]
async fn source_format_lays_out_json_and_javascript_bodies_with_anchors() {
    let server = Server::start().await;
    let route = "/api/source-format";
    let path = "/api/source-format?session_id=11&artifact_id=7";
    let body = r#"{"sitekey":"k","list":[1,2,3],"nested":{"a":null}}"#;
    put_body_artifact(&server, body.as_bytes(), "request_body", "application/json");
    let bytes = assert_contract_response(server.get(path).await, "get", route, 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["status"], "formatted");
    assert_eq!(result["language"], "json");
    assert_eq!(
        result["text"],
        r#"{ "sitekey": "k", "list": [1, 2, 3], "nested": { "a": null } }"#
    );
    assert_eq!(
        result["anchors"],
        json!({"lines": 1000, "source_utf16": [0]})
    );
    put_body_artifact(&server, b"[1,2]", "response_body", "text/plain");
    assert_contract_response(server.get(path).await, "get", route, 400).await;
    let named = format!("{path}&language=json");
    let bytes = assert_contract_response(server.get(&named).await, "get", route, 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["text"], "[1, 2]");
    assert_contract_response(
        server.get(&format!("{path}&language=css")).await,
        "get",
        route,
        400,
    )
    .await;
    let script = "function f(a){return a}\n".repeat(700);
    put_body_artifact(
        &server,
        script.as_bytes(),
        "response_body",
        "application/javascript",
    );
    let bytes = assert_contract_response(server.get(path).await, "get", route, 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["language"], "javascript");
    let lines = result["line_count"].as_u64().unwrap();
    assert!(lines > 1000);
    let anchors = result["anchors"]["source_utf16"].as_array().unwrap();
    assert_eq!(anchors.len() as u64, lines.div_ceil(1000));
    let (second, third) = (
        anchors[1].as_u64().unwrap() as usize,
        anchors[2].as_u64().unwrap() as usize,
    );
    let window = format!("{path}&start_line=1001&line_count=1000");
    let bytes = assert_contract_response(server.get(&window).await, "get", route, 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    let strip = |value: &str| value.split_whitespace().collect::<String>();
    assert_eq!(
        strip(result["text"].as_str().unwrap()),
        strip(&script[second..third])
    );
    put_source_facts_artifact(&server, b"[1]", "javascript");
    assert_contract_response(server.get(&named).await, "get", route, 400).await;
}

// This stand-in and invocation_site_worker take the request with cat, never
// the shell's read: read takes a pipe one byte per system call, which for a
// 4 MiB source request came close to the 5 s worker deadline and passed it on
// a loaded machine.
#[cfg(unix)]
fn source_facts_worker(directory: &Path, tail: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let worker = directory.join("source-facts-worker");
    std::fs::write(
        &worker,
        format!(
            "#!/bin/sh\nrequest=$(/bin/cat)\ncase \"$request\" in *'\"operation\":\"source_facts\"'*) ;; *) exit 2;; esac\n{tail}\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700)).unwrap();
    worker
}

#[cfg(unix)]
#[tokio::test]
async fn source_facts_http_and_cli_preserve_exact_identity_and_coverage() {
    let directory = tempfile::tempdir().unwrap();
    let response_path = directory.path().join("response.json");
    let worker = source_facts_worker(
        directory.path(),
        &format!("/bin/cat '{}'", response_path.display()),
    );
    let server =
        Server::start_with_args(&["--deobfuscator".into(), worker.display().to_string()]).await;
    let source = "const café = 1; café;";
    let mut document = source_facts_document(source);
    document["bindings"] =
        json!([{"id":0,"scope_id":0,"name":"café","range":{"start":6,"end":11},"kind":"const"}]);
    document["operations"] = json!([{"id":0,"region_id":0,"order":0,"range":{"start":17,"end":22},"kind":"read","detail":{"target":{"kind":"binding","binding_ids":[0],"resolution":"lexical-only","name":"café"}}}]);
    let artifact = put_source_facts_artifact(&server, source.as_bytes(), "javascript");
    std::fs::write(&response_path, document.to_string()).unwrap();
    let path = "/api/source-facts?session_id=11&artifact_id=7";
    let bytes =
        assert_contract_response(server.get(path).await, "get", "/api/source-facts", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    let mut expected_identity = artifact.clone();
    expected_identity
        .as_object_mut()
        .unwrap()
        .remove("content_path");
    assert_eq!(result["source"], expected_identity);
    assert_eq!(result["source_bytes"], source.len());
    assert_eq!(result["cached"], false);
    assert_eq!(
        result["counts"],
        json!({"scopes":1,"bindings":1,"callables":0,"regions":1,"operations":1,"frontiers":0})
    );
    // Rows come in pages from the admitted report, which a second request
    // for the same bytes reuses.
    let bindings = source_fact_rows(&server, "&table=bindings", 200).await;
    assert_eq!(bindings["rows"], document["bindings"]);
    assert_eq!(bindings["total"], 1);
    assert_eq!(bindings["source"], expected_identity);
    let operations = source_fact_rows(&server, "&table=operations", 200).await;
    assert_eq!(operations["rows"], document["operations"]);
    assert_eq!(operations["bindings"], document["bindings"]);
    for (query, total) in [
        ("&table=operations&binding_id=0", 1),
        ("&table=operations&binding_id=0&kind=read", 1),
        ("&table=operations&binding_id=0&kind=write", 0),
        ("&table=operations&kind=read", 1),
        ("&table=operations&offset=1", 1),
        ("&table=bindings&name=CAF", 1),
        ("&table=bindings&name=zzz", 0),
        ("&table=frontiers", 0),
    ] {
        let page = source_fact_rows(&server, query, 200).await;
        assert_eq!(page["total"], total, "{query}");
    }
    assert!(
        source_fact_rows(&server, "&table=operations&offset=1", 200).await["rows"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    for query in [
        "",
        "&table=nope",
        "&table=operations&binding_id=9",
        "&table=operations&name=a",
        "&table=bindings&kind=read",
        "&table=bindings&candidates_of=0",
        "&table=operations&limit=x",
        "&table=operations&offset=01",
        "&table=operations&extra=1",
    ] {
        source_fact_rows(&server, query, 400).await;
    }
    let again =
        assert_contract_response(server.get(path).await, "get", "/api/source-facts", 200).await;
    let again: Value = serde_json::from_slice(&again).unwrap();
    assert_eq!(again["cached"], true);
    assert_eq!(uncached(again), uncached(result.clone()));
    assert_eq!(
        std::fs::read(server.root.path().join(format!(
            "artifacts/blobs/{}.bin",
            artifact["sha256"].as_str().unwrap()
        )))
        .unwrap(),
        source.as_bytes()
    );

    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["list"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("get_source_facts")
    );
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["describe", "get_source_facts"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let description: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(description["components"]["schemas"]["JavaScriptSourceFacts"].is_object());
    assert_eq!(
        description["x-reb-execution"]["effects"],
        json!(["analysis", "process-launch"])
    );
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "get_source_facts",
            "--base-url",
            &server.url,
            "--param",
            "session_id=11",
            "--param",
            "artifact_id=7",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        uncached(serde_json::from_slice::<Value>(&output.stdout).unwrap()),
        uncached(result.clone())
    );
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["describe", "list_source_fact_rows"])
        .output()
        .unwrap();
    assert!(output.status.success());

    // Each case has its own bytes: the same bytes would reuse the report.
    for (status, ok) in [("partial", true), ("unavailable", false)] {
        let variant = format!("{source}{}", " ".repeat(if ok { 1 } else { 2 }));
        put_source_facts_artifact(&server, variant.as_bytes(), "javascript");
        let mut partial = source_facts_document(&variant);
        partial["coverage"] = json!({"status":status,"diagnostics":["Synthetic coverage limit"],"frontiers":[{"range":{"start":0,"end":variant.len()},"reason":"unsupported-expression-effects"}],"analyzed_range":{"start":0,"end":variant.len()}});
        partial["ok"] = json!(ok);
        if status == "unavailable" {
            for table in ["scopes", "bindings", "callables", "regions", "operations"] {
                partial[table] = json!([]);
            }
        }
        std::fs::write(&response_path, partial.to_string()).unwrap();
        let bytes =
            assert_contract_response(server.get(path).await, "get", "/api/source-facts", 200).await;
        let result: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            result["coverage"],
            json!({"status":status,"diagnostics":["Synthetic coverage limit"],"analyzed_range":{"start":0,"end":variant.len()}})
        );
        assert_eq!(result["counts"]["frontiers"], 1);
        assert_eq!(result["ok"], ok);
        let frontiers = source_fact_rows(&server, "&table=frontiers", 200).await;
        assert_eq!(frontiers["rows"], partial["coverage"]["frontiers"]);
    }
    put_source_facts_artifact(&server, source.as_bytes(), "javascript");
    for query in [
        "",
        "?artifact_id=7",
        "?session_id=11",
        "?session_id=011&artifact_id=7",
        "?session_id=11&artifact_id=07",
        "?session_id=11&artifact_id=7&artifact_id=7",
        "?session_id=11&artifact_id=7&script_id=1",
        "?session_id=11&artifact_id=7&process_id=1",
    ] {
        assert_contract_response(
            server.get(&format!("/api/source-facts{query}")).await,
            "get",
            "/api/source-facts",
            400,
        )
        .await;
    }
    for query in [
        "?session_id=12&artifact_id=7",
        "?session_id=11&artifact_id=8",
    ] {
        assert_contract_response(
            server.get(&format!("/api/source-facts{query}")).await,
            "get",
            "/api/source-facts",
            404,
        )
        .await;
    }
    put_source_facts_artifact(&server, source.as_bytes(), "wasm");
    assert_eq!(server.get(path).await.status(), 400);
    put_source_facts_artifact(&server, b"const invalid=\xff;", "javascript");
    assert_eq!(server.get(path).await.status(), 400);
    // No size bound: a source past the old 4 MiB cap is analyzed.
    let large = " ".repeat(24 * 1024 * 1024 + 1);
    put_source_facts_artifact(&server, large.as_bytes(), "javascript");
    std::fs::write(&response_path, source_facts_document(&large).to_string()).unwrap();
    let bytes =
        assert_contract_response(server.get(path).await, "get", "/api/source-facts", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["source_bytes"], large.len());
    let artifact = put_source_facts_artifact(&server, source.as_bytes(), "javascript");
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n{artifact}\n").as_bytes(),
    );
    assert_eq!(server.get(path).await.status(), 500);
    put_source_facts_artifact(&server, source.as_bytes(), "javascript");
    server.file(
        &format!(
            "artifacts/blobs/{}.bin",
            artifact["sha256"].as_str().unwrap()
        ),
        &vec![b' '; source.len()],
    );
    assert_eq!(server.get(path).await.status(), 500);

    // Source mode accepts an empty verified program without substituting text.
    put_source_facts_artifact(&server, b"", "javascript");
    std::fs::write(&response_path, source_facts_document("").to_string()).unwrap();
    assert_contract_response(server.get(path).await, "get", "/api/source-facts", 200).await;
}

#[cfg(unix)]
#[tokio::test]
async fn source_facts_reject_unavailable_or_invalid_worker_without_fallback() {
    let directory = tempfile::tempdir().unwrap();
    let response_path = directory.path().join("response.json");
    let worker = source_facts_worker(
        directory.path(),
        &format!("/bin/cat '{}'", response_path.display()),
    );
    let server =
        Server::start_with_args(&["--deobfuscator".into(), worker.display().to_string()]).await;
    let source = "const café = 1; café;";
    put_source_facts_artifact(&server, source.as_bytes(), "javascript");
    let path = "/api/source-facts?session_id=11&artifact_id=7";
    let valid = source_facts_document(source);
    for invalid in [
        json!({}),
        {
            let mut v = valid.clone();
            v["scopes"][0]["parent_id"] = json!(0);
            v
        },
        {
            let mut v = valid.clone();
            v["regions"][0]["parent_id"] = json!(0);
            v
        },
        {
            let mut v = valid.clone();
            v["operations"] = json!([
            {"id":0,"region_id":0,"order":0,"range":{"start":0,"end":0},"kind":"literal","detail":{"identity":"original-bytes"}},
            {"id":1,"region_id":0,"order":0,"range":{"start":0,"end":0},"kind":"literal","detail":{"identity":"original-bytes"}}]);
            v
        },
        {
            let mut v = valid.clone();
            v["operations"] = json!([
            {"id":0,"region_id":0,"order":0,"range":{"start":0,"end":0},"kind":"invented","detail":{}}]);
            v
        },
        {
            let mut v = valid.clone();
            v["operations"] = json!([
            {"id":0,"region_id":0,"order":0,"range":{"start":0,"end":0},"kind":"literal","detail":{"identity":"original-bytes","unbounded":["not a fact"]}}]);
            v
        },
        {
            let mut v = valid.clone();
            v["operations"] = json!([
            {"id":0,"region_id":0,"order":0,"range":{"start":0,"end":0},"kind":"read","detail":{"target":{"kind":"binding","binding_ids":[],"resolution":"lexical-only","name":"café"}}}]);
            v
        },
        {
            let mut v = valid.clone();
            v["source_bytes"] = json!(0);
            v
        },
        {
            let mut v = valid.clone();
            v["offset_unit"] = json!("utf-16");
            v
        },
        {
            let mut v = valid.clone();
            v["scopes"][0]["range"]["end"] = json!(10);
            v
        },
        {
            let mut v = valid.clone();
            v["scopes"][0]["parent_id"] = json!(12);
            v
        },
        {
            let mut v = valid.clone();
            v["regions"][0]["callable_id"] = json!(12);
            v
        },
        {
            let mut v = valid.clone();
            v["scopes"] = json!([v["scopes"][0], v["scopes"][0]]);
            v
        },
        {
            let mut v = valid.clone();
            v["coverage"]["truncated"] = json!(true);
            v
        },
        {
            // An unscoped request must analyze the whole verified source.
            let mut v = valid.clone();
            v["coverage"]["analyzed_range"] = json!({"start":1,"end":source.len()});
            v["coverage"]["status"] = json!("partial");
            v
        },
        {
            let mut v = valid.clone();
            v["coverage"]["analyzed_range"] = json!({"start":0,"end":source.len() + 1});
            v
        },
        {
            let mut v = valid.clone();
            v["coverage"]
                .as_object_mut()
                .unwrap()
                .remove("analyzed_range");
            v
        },
        {
            let mut v = valid.clone();
            v["ok"] = json!(false);
            v
        },
        {
            let mut v = valid.clone();
            v["operations"] = json!([{"id":0,"region_id":0,"order":0,"range":{"start":0,"end":0},"kind":"read","detail":{"target":{"binding_ids":[99]}}}]);
            v
        },
    ] {
        std::fs::write(&response_path, invalid.to_string()).unwrap();
        let bytes =
            assert_contract_response(server.get(path).await, "get", "/api/source-facts", 502).await;
        assert!(!String::from_utf8_lossy(&bytes).contains("café"));
    }
    std::fs::write(&response_path, b"not json").unwrap();
    assert_eq!(server.get(path).await.status(), 502);
    source_facts_worker(directory.path(), "exit 1");
    assert_eq!(server.get(path).await.status(), 502);
    std::fs::remove_file(&worker).unwrap();
    assert_contract_response(server.get(path).await, "get", "/api/source-facts", 503).await;
}

#[cfg(unix)]
#[tokio::test]
async fn source_facts_region_narrows_analysis_without_weakening_coverage() {
    let directory = tempfile::tempdir().unwrap();
    let response_path = directory.path().join("response.json");
    let request_path = directory.path().join("request.json");
    let worker = source_facts_worker(
        directory.path(),
        &format!(
            "printf '%s' \"$request\" > '{}'; /bin/cat '{}'",
            request_path.display(),
            response_path.display()
        ),
    );
    let server =
        Server::start_with_args(&["--deobfuscator".into(), worker.display().to_string()]).await;
    let source = "var o=1; function f(a){ return a+o; }";
    let declaration = source.find("function").unwrap();
    let body = source.find('{').unwrap();
    put_source_facts_artifact(&server, source.as_bytes(), "javascript");

    // One callable body: the enclosing structure is retained, the skipped
    // prefix is an explicit frontier, and `o` never resolves against the glue
    // scope this report did not analyze.
    let mut scoped = source_facts_document(source);
    scoped["coverage"] = json!({"status":"partial",
        "diagnostics":["analysis covered coverage.analyzed_range only; omitted syntax remains unknown"],
        "frontiers":[{"range":{"start":0,"end":declaration},"reason":"outside-analyzed-region"}],
        "analyzed_range":{"start":body,"end":source.len()}});
    scoped["scopes"] = json!([
        {"id":0,"parent_id":null,"range":{"start":0,"end":source.len()},"kind":"program"},
        {"id":1,"parent_id":0,"range":{"start":declaration,"end":source.len()},"kind":"function"}]);
    scoped["bindings"] = json!([
        {"id":0,"scope_id":1,"name":"a","range":{"start":body - 2,"end":body - 1},"kind":"parameter"}]);
    scoped["callables"] = json!([
        {"id":0,"scope_id":1,"range":{"start":declaration,"end":source.len()},
         "body_range":{"start":body,"end":source.len()},"kind":"function","async":false,"generator":false}]);
    scoped["regions"] = json!([
        {"id":0,"parent_id":null,"callable_id":null,"range":{"start":0,"end":source.len()},"kind":"program","entry_order":0},
        {"id":1,"parent_id":0,"callable_id":0,"range":{"start":body,"end":source.len()},"kind":"callable-body","entry_order":0}]);
    scoped["operations"] = json!([
        {"id":0,"region_id":1,"order":0,"range":{"start":body + 9,"end":body + 10},"kind":"read",
         "detail":{"target":{"kind":"binding","binding_ids":[0],"resolution":"lexical-only","name":"a"}}},
        {"id":1,"region_id":1,"order":1,"range":{"start":body + 11,"end":body + 12},"kind":"read",
         "detail":{"target":{"kind":"unresolved","binding_ids":[],"resolution":"outside-analyzed-region","name":"o"}}}]);
    std::fs::write(&response_path, scoped.to_string()).unwrap();
    let query = format!(
        "?session_id=11&artifact_id=7&region_start_byte={}&region_end_byte={}",
        body + 9,
        body + 10
    );
    let bytes = assert_contract_response(
        server.get(&format!("/api/source-facts{query}")).await,
        "get",
        "/api/source-facts",
        200,
    )
    .await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    let mut coverage = scoped["coverage"].clone();
    coverage.as_object_mut().unwrap().remove("frontiers");
    assert_eq!(result["coverage"], coverage);
    assert_eq!(result["counts"]["frontiers"], 1);
    assert_eq!(result["ok"], true);
    let region = format!(
        "&region_start_byte={}&region_end_byte={}",
        body + 9,
        body + 10
    );
    let operations = source_fact_rows(&server, &format!("{region}&table=operations"), 200).await;
    assert_eq!(operations["rows"], scoped["operations"]);
    assert_eq!(
        operations["analyzed_range"],
        json!({"start":body,"end":source.len()})
    );
    // The requested range reaches the worker unchanged and selects nothing else.
    let forwarded: Value = serde_json::from_slice(&std::fs::read(&request_path).unwrap()).unwrap();
    assert_eq!(
        forwarded["region"],
        json!({"start":body + 9,"end":body + 10})
    );
    assert_eq!(forwarded["source"], source);

    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "get_source_facts",
            "--base-url",
            &server.url,
            "--param",
            "session_id=11",
            "--param",
            "artifact_id=7",
            "--param",
            &format!("region_start_byte={}", body + 9),
            "--param",
            &format!("region_end_byte={}", body + 10),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        uncached(serde_json::from_slice::<Value>(&output.stdout).unwrap()),
        uncached(result)
    );

    // An unscoped request against the same worker response is refused: the
    // narrower coverage claim does not answer what was asked.
    assert_eq!(
        server
            .get("/api/source-facts?session_id=11&artifact_id=7")
            .await
            .status(),
        502
    );
    for (start, end) in [(0, source.len()), (declaration, body + 1)] {
        // A coverage claim must contain the requested range.
        assert_eq!(
            server
                .get(&format!(
                    "/api/source-facts?session_id=11&artifact_id=7&region_start_byte={start}&region_end_byte={end}"
                ))
                .await
                .status(),
            502
        );
    }
    let mut complete = scoped.clone();
    complete["coverage"]["status"] = json!("complete");
    complete["coverage"]["diagnostics"] = json!([]);
    complete["coverage"]["frontiers"] = json!([]);
    std::fs::write(&response_path, complete.to_string()).unwrap();
    // Another range in the same body, so the admitted report above is not reused.
    assert_eq!(
        server
            .get(&format!(
                "/api/source-facts?session_id=11&artifact_id=7&region_start_byte={}&region_end_byte={}",
                body + 11,
                body + 12
            ))
            .await
            .status(),
        502
    );

    // A region that no callable body contains legitimately analyzes everything.
    let mut whole = source_facts_document(source);
    whole["coverage"]["diagnostics"] = json!([]);
    std::fs::write(&response_path, whole.to_string()).unwrap();
    assert_contract_response(
        server
            .get("/api/source-facts?session_id=11&artifact_id=7&region_start_byte=0&region_end_byte=1")
            .await,
        "get",
        "/api/source-facts",
        200,
    )
    .await;

    let multibyte = "const café = 1; café;";
    put_source_facts_artifact(&server, multibyte.as_bytes(), "javascript");
    std::fs::write(&response_path, source_facts_document(multibyte).to_string()).unwrap();
    for query in [
        "&region_start_byte=0",
        "&region_end_byte=4",
        "&region_start_byte=00&region_end_byte=4",
        "&region_start_byte=4&region_end_byte=0",
        "&region_start_byte=0&region_end_byte=99",
        // A canonical 64-bit offset past the artifact is a range error too.
        "&region_start_byte=0&region_end_byte=4294967296",
        // Inside the two-byte é: not an original byte boundary.
        "&region_start_byte=10&region_end_byte=11",
        "&region_start_byte=0&region_end_byte=4&region_end_byte=5",
    ] {
        assert_contract_response(
            server
                .get(&format!(
                    "/api/source-facts?session_id=11&artifact_id=7{query}"
                ))
                .await,
            "get",
            "/api/source-facts",
            400,
        )
        .await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn deobfuscation_reuses_the_analysis_of_identical_bytes() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let runs = directory.path().join("runs");
    let worker = directory.path().join("deobfuscation-worker");
    let source = "const value=1;";
    let reply = json!({
        "schema": "reb-deobfuscator-worker-v1",
        "ok": true,
        "parsed": true,
        "derived_source": source,
        "transformations": [],
        "transformations_truncated": false,
        "assumptions": [],
    });
    std::fs::write(
        &worker,
        format!(
            "#!/bin/sh\nIFS= read -r request\necho run >> '{}'\nprintf '%s\\n' '{reply}'\n",
            runs.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700)).unwrap();
    let server =
        Server::start_with_args(&["--deobfuscator".into(), worker.display().to_string()]).await;
    put_source_facts_artifact(&server, source.as_bytes(), "javascript");
    let get = |mode: &'static str| {
        let server = &server;
        async move {
            let path = format!("/api/deobfuscation?artifact_id=7&mode={mode}");
            let bytes =
                assert_contract_response(server.get(&path).await, "get", "/api/deobfuscation", 200)
                    .await;
            serde_json::from_slice::<Value>(&bytes).unwrap()
        }
    };
    let analysis = get("analysis").await;
    let derived = get("derived").await;
    let again = get("analysis").await;
    assert!(analysis.get("representation").is_none());
    assert_eq!(derived["representation"]["text"], source);
    assert_eq!(analysis, again);
    assert_eq!(analysis["analysis"], derived["analysis"]);
    assert_eq!(
        std::fs::read_to_string(&runs).unwrap(),
        "run\n",
        "identical bytes are analyzed once"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn source_facts_queue_behind_the_worker_and_stop_when_the_request_goes_away() {
    let directory = tempfile::tempdir().unwrap();
    let started = directory.path().join("started");
    let worker = source_facts_worker(
        directory.path(),
        &format!("printf $$ > '{}'; /bin/sleep 60", started.display()),
    );
    let server =
        Server::start_with_args(&["--deobfuscator".into(), worker.display().to_string()]).await;
    put_source_facts_artifact(&server, b"const value=1;", "javascript");
    let client = server.client.clone();
    let url = format!(
        "{}/api/source-facts?session_id=11&artifact_id=7",
        server.url
    );
    let facts = tokio::spawn(async move { client.get(url).send().await });
    let deadline = Instant::now() + Duration::from_secs(5);
    let pid = loop {
        if let Ok(pid) = std::fs::read_to_string(&started)
            && !pid.is_empty()
        {
            break pid;
        }
        assert!(
            Instant::now() < deadline,
            "Source facts worker did not start"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    // A second analysis waits for the worker instead of being refused.
    let client = server.client.clone();
    let url = format!("{}/api/deobfuscation?artifact_id=7", server.url);
    let queued = tokio::spawn(async move { client.get(url).send().await.unwrap() });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!queued.is_finished());
    // There is no deadline: the analysis runs until its request goes away,
    // which stops the worker and lets the queue move on.
    facts.abort();
    let alive = |pid: &str| {
        Command::new("/bin/kill")
            .args(["-0", pid.trim()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(&pid) {
        assert!(
            Instant::now() < deadline,
            "The abandoned facts worker kept running"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The fake worker answers nothing but facts, so the queued request ends.
    assert_eq!(queued.await.unwrap().status(), 502);
}

#[tokio::test]
#[ignore = "requires REB_SOURCE_FACTS_TEST_WORKER pointing to the built Rust/Oxc worker"]
async fn source_facts_real_worker_http_and_cli() {
    let worker =
        std::env::var("REB_SOURCE_FACTS_TEST_WORKER").expect("Set the built Rust/Oxc worker path");
    assert!(
        Path::new(&worker).is_file(),
        "Build the Rust/Oxc worker first"
    );
    let server = Server::start_with_args(&["--deobfuscator".into(), worker]).await;
    let source = "const café = 1; function f(value) { if (value) return café; return; } const g = () => f(café); g(); var dup; var dup; dup();";
    put_source_facts_artifact(&server, source.as_bytes(), "javascript");
    let path = "/api/source-facts?session_id=11&artifact_id=7";
    let bytes =
        assert_contract_response(server.get(path).await, "get", "/api/source-facts", 200).await;
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["counts"]["callables"], 2);
    let named = source_fact_rows(&server, "&table=bindings&name=CAFÉ", 200).await;
    assert_eq!(named["total"], 1);
    let café = named["rows"][0]["id"].as_u64().unwrap();
    let reads = source_fact_rows(
        &server,
        &format!("&table=operations&binding_id={café}&kind=read"),
        200,
    )
    .await;
    assert_eq!(reads["total"], 2);
    assert!(
        reads["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["name"] == "café")
    );
    // Duplicate declarations stay candidates: the call names both, and each
    // one's operations include it.
    let duplicates = source_fact_rows(&server, "&table=bindings&name=dup", 200).await;
    let ids: Vec<u64> = duplicates["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_u64().unwrap())
        .collect();
    assert_eq!(ids.len(), 2);
    let calls = source_fact_rows(&server, "&table=operations&kind=call&limit=1000", 200).await;
    let call = calls["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["detail"]["target"]["kind"] == "ambiguous")
        .expect("the duplicate call names its candidates")["id"]
        .as_u64()
        .unwrap();
    let candidates = source_fact_rows(
        &server,
        &format!("&table=bindings&candidates_of={call}"),
        200,
    )
    .await;
    let candidate_ids: Vec<u64> = candidates["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_u64().unwrap())
        .collect();
    assert_eq!(candidate_ids, ids);
    for id in ids {
        let uses = source_fact_rows(
            &server,
            &format!("&table=operations&binding_id={id}&kind=call"),
            200,
        )
        .await;
        assert_eq!(uses["total"], 1);
        assert_eq!(uses["rows"][0]["id"], call);
    }
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "get_source_facts",
            "--base-url",
            &server.url,
            "--param",
            "session_id=11",
            "--param",
            "artifact_id=7",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        uncached(serde_json::from_slice::<Value>(&output.stdout).unwrap()),
        uncached(value)
    );
    // The same verified bytes, scoped to the innermost callable body holding a
    // cursor. The worker selects the analysis unit; the adapter checks the claim.
    let cursor = source.find("return café").unwrap();
    let bytes = assert_contract_response(
        server
            .get(&format!(
                "{path}&region_start_byte={cursor}&region_end_byte={cursor}"
            ))
            .await,
        "get",
        "/api/source-facts",
        200,
    )
    .await;
    let scoped: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(scoped["ok"], true);
    assert_eq!(scoped["coverage"]["status"], "partial");
    let analyzed = &scoped["coverage"]["analyzed_range"];
    assert_eq!(
        &source[analyzed["start"].as_u64().unwrap() as usize
            ..analyzed["end"].as_u64().unwrap() as usize],
        "{ if (value) return café; return; }"
    );
    assert_eq!(scoped["counts"]["callables"], 1);
    let region = format!("&region_start_byte={cursor}&region_end_byte={cursor}");
    let bindings =
        source_fact_rows(&server, &format!("{region}&table=bindings&name=value"), 200).await;
    assert_eq!(bindings["total"], 1);
    let operations = source_fact_rows(
        &server,
        &format!("{region}&table=operations&limit=1000"),
        200,
    )
    .await;
    // The closed table of the selected body resolves its own parameter; the
    // outer declaration this report skipped stays an explicit unknown.
    let resolution = |name: &str| {
        operations["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|op| op["detail"]["target"]["name"] == name)
            .map(|op| op["detail"]["target"]["resolution"].clone())
            .collect::<Vec<_>>()
    };
    assert!(resolution("value").iter().all(|r| r == "lexical-only"));
    assert!(!resolution("value").is_empty());
    assert!(
        resolution("café")
            .iter()
            .all(|r| r == "outside-analyzed-region")
    );
    assert!(!resolution("café").is_empty());

    put_source_facts_artifact(&server, b"function broken(", "javascript");
    let bytes =
        assert_contract_response(server.get(path).await, "get", "/api/source-facts", 200).await;
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["ok"], false);
    assert_eq!(value["coverage"]["status"], "unavailable");
    for table in ["scopes", "bindings", "callables", "regions", "operations"] {
        assert_eq!(value["counts"][table], 0);
    }
}

fn float32_request() -> Value {
    json!({"protocol_version":1,"input":{"representation":"float32-le","channels":1,"frames":4,"source":{"kind":"bits","words":["3f800000","80000000","7fc00001","7f800000"]}},"reference":{"representation":"float32-le","channels":1,"frames":4,"source":{"kind":"bits","words":["3f800001","00000000","7fc00002","7f800000"]}},"tolerances":{"absolute":0,"relative":0,"ulps":1},"detail":{"start":0,"limit":256}})
}
#[tokio::test]
async fn graph_layout_lays_out_in_order_and_refuses_bad_bodies() {
    const ROUTE: &str = "/api/graph-layout";
    let server = Server::start_with_helper_canaries(true).await;
    let raw = |body: String| {
        server
            .client
            .post(format!("{}{ROUTE}", server.url))
            .header("content-type", "application/json")
            .body(body)
            .send()
    };
    // A diamond with a back edge, a graph past the former 2000-node limit,
    // an empty graph and a lone node, in that order.
    let diamond = json!({
        "nodes": [[120, 40], [80.5, 30], [80, 30], [120, 40]],
        "edges": [[0, 1], [0, 2], [1, 3], [2, 3], [3, 0]]
    });
    let large = json!({"nodes": vec![json!([10, 10]); 2001], "edges": []});
    let request = json!({"graphs": [
        diamond,
        large,
        {"nodes": [], "edges": []},
        {"nodes": [[64, 24]], "edges": []}
    ]});
    let bytes =
        assert_contract_response(server.action(ROUTE, request).await, "post", ROUTE, 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["schema"], "graph-layout-v1");
    assert_eq!(
        result["engine"],
        json!({"name": "triskel", "revision": "196ba112eba992c1460af3097c038defcf7a7e45"})
    );
    let graphs = result["graphs"].as_array().unwrap();
    assert_eq!(graphs.len(), 4);
    assert_eq!(graphs[0]["status"], "laid_out", "{}", graphs[0]);
    let nodes = graphs[0]["nodes"].as_array().unwrap();
    let edges = graphs[0]["edges"].as_array().unwrap();
    assert_eq!((nodes.len(), edges.len()), (4, 5));
    // Geometry is the unit tests' (graph_layout::tests::assert_sound).
    assert_eq!(graphs[1]["status"], "laid_out", "{}", graphs[1]["status"]);
    assert_eq!(graphs[1]["nodes"].as_array().map(Vec::len), Some(2001));
    assert_eq!(
        graphs[2],
        json!({"status": "laid_out", "nodes": [], "edges": [], "width": 0, "height": 0, "elapsed_ms": 0})
    );
    assert_eq!(graphs[3]["nodes"].as_array().map(Vec::len), Some(1));

    let response = server
        .client
        .post(format!("{}{ROUTE}", server.url))
        .send()
        .await
        .unwrap();
    assert_contract_response(response, "post", ROUTE, 400).await;
    // Each body rule is the unit tests' (requests_are_validated_before_any_layout).
    let body = r#"{"graphs":[{"nodes":[[1,1]],"edges":[[0,1]]}]}"#.to_owned();
    let bytes = assert_contract_response(raw(body).await.unwrap(), "post", ROUTE, 400).await;
    let error: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("outside the graph"),
        "{error}"
    );
    assert_eq!(error["code"], "invalid_request");
    assert!(
        !server
            .root
            .path()
            .join("unexpected-helper.sh.invoked")
            .exists()
    );

    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["describe", "post_graph_layout"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let description: Value = serde_json::from_slice(&output.stdout).unwrap();
    // A contained worker process, like the JavaScript formatter: listed only
    // with --allow-effects.
    assert_eq!(
        description["x-reb-execution"]["effects"],
        json!(["analysis", "process-launch"])
    );
}

#[tokio::test]
async fn float32_http_cli_discovery_parity_and_no_helpers() {
    const ROUTE: &str = "/api/float32/compare";
    let server = Server::start_with_helper_canaries(true).await;
    let request = float32_request();
    let bytes = assert_contract_response(
        server.action(ROUTE, request.clone()).await,
        "post",
        ROUTE,
        200,
    )
    .await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["comparison"]["maximum_ulp_distance"], 1);
    assert_eq!(result["comparison"]["numeric_equal_pairs"], 2);
    assert!(result["detail"]["rows"][2]["input"]["value"].is_null());
    let path = server.root.path().join("float32-request.json");
    std::fs::write(&path, request.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "compare_float32",
            "--base-url",
            &server.url,
            "--body-file",
            path.to_str().unwrap(),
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
        result
    );
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["describe", "compare_float32"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let description: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        description["x-reb-execution"]["effects"],
        json!(["analysis"])
    );
    assert!(description["components"]["schemas"]["Float32Result"].is_object());
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["list"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&output.stdout).contains("compare_float32"));
    assert!(
        !server
            .root
            .path()
            .join("unexpected-helper.sh.invoked")
            .exists()
    );
    assert!(!server.root.path().join("collection.json").exists());
    assert!(!server.root.path().join("analyst.json").exists());
    let duplicate = request.to_string().replace(
        "\"protocol_version\":1",
        "\"protocol_version\":1,\"protocol_version\":1",
    );
    std::fs::write(&path, &duplicate).unwrap();
    let rejected = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "compare_float32",
            "--base-url",
            &server.url,
            "--body-file",
            path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(rejected.status.code(), Some(2));
    assert!(rejected.stdout.is_empty());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("versioned contract"));
    let response = server
        .client
        .post(format!("{}{ROUTE}", server.url))
        .body(duplicate)
        .send()
        .await
        .unwrap();
    assert_contract_response(response, "post", ROUTE, 400).await;
    let response = server
        .client
        .post(format!("{}{ROUTE}", server.url))
        .header("origin", "https://outside.invalid")
        .json(&request)
        .send()
        .await
        .unwrap();
    assert_contract_response(response, "post", ROUTE, 403).await;
    let catalog: Value = server
        .get("/api/analysis/catalog")
        .await
        .json()
        .await
        .unwrap();
    for source in result["source_ids"].as_array().unwrap() {
        assert!(
            catalog["sources"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["source_id"] == *source)
        );
    }
}
#[tokio::test]
async fn float32_verified_artifact_rejects_corruption_stale_identity_and_missing() {
    const ROUTE: &str = "/api/float32/compare";
    let server = Server::start().await;
    let bytes = [0, 0, 128, 63, 0, 0, 0, 128, 1, 0, 192, 127, 0, 0, 128, 127];
    let mut artifact = put_source_facts_artifact(&server, &bytes, "bytecode_buffer");
    artifact["mime_type"] = json!("application/octet-stream");
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    let mut request = float32_request();
    request["input"]["source"] = json!({"kind":"artifact","session_id":"11","artifact_id":"7","sha256":artifact["sha256"],"byte_length":bytes.len()});
    let result: Value = serde_json::from_slice(
        &assert_contract_response(
            server.action(ROUTE, request.clone()).await,
            "post",
            ROUTE,
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(result["input"]["origin"], "verified_artifact");
    assert_eq!(result["input"]["sha256"], artifact["sha256"]);
    for (field, value, status) in [
        ("session_id", json!("12"), 404),
        ("artifact_id", json!("8"), 404),
        ("sha256", json!("0".repeat(64)), 409),
        ("byte_length", json!(12), 409),
        ("artifact_id", json!("../7"), 400),
    ] {
        let mut bad = request.clone();
        bad["input"]["source"][field] = value;
        assert_contract_response(server.action(ROUTE, bad).await, "post", ROUTE, status).await;
    }
    server.file(
        &format!("artifacts/{}", artifact["content_path"].as_str().unwrap()),
        &[0; 16],
    );
    assert_contract_response(
        server.action(ROUTE, request.clone()).await,
        "post",
        ROUTE,
        422,
    )
    .await;
    server.file(
        &format!("artifacts/{}", artifact["content_path"].as_str().unwrap()),
        &bytes,
    );
    // The manifest is read whole through its index: an artifact is found
    // however many records or blank lines follow it.
    let mut later = artifact.clone();
    let lines = (8..20_008)
        .map(|id| {
            later["artifact_id"] = json!(id.to_string());
            later.to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    for manifest in [
        format!("{artifact}\n{}", "\n".repeat(8192)),
        format!("{artifact}\n{}", (" ".repeat(8191) + "\n").repeat(1024)),
        format!("{artifact}\n{lines}\n"),
    ] {
        server.file("artifacts/manifest.jsonl", manifest.as_bytes());
        assert_contract_response(
            server.action(ROUTE, request.clone()).await,
            "post",
            ROUTE,
            200,
        )
        .await;
        let reader = server.get("/api/artifacts/7/content").await;
        assert_eq!(reader.status(), 200);
        assert_eq!(reader.bytes().await.unwrap().as_ref(), &bytes);
    }
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n{artifact}\n").as_bytes(),
    );
    assert_contract_response(
        server.action(ROUTE, request.clone()).await,
        "post",
        ROUTE,
        500,
    )
    .await;
    // The answer spells out input words, so a sensitive artifact is refused unread.
    let mut sensitive = artifact.clone();
    sensitive["kind"] = json!("response_body");
    sensitive["sensitive"] = json!(true);
    server.file(
        "artifacts/manifest.jsonl",
        format!("{sensitive}\n").as_bytes(),
    );
    let refused =
        assert_contract_response(server.action(ROUTE, request).await, "post", ROUTE, 400).await;
    assert!(!String::from_utf8_lossy(&refused).contains("0000803f"));
}

#[tokio::test]
async fn float32_compares_artifacts_of_any_size_in_one_pass() {
    const ROUTE: &str = "/api/float32/compare";
    let server = Server::start().await;
    // Past the 65,536 samples and 256 KiB a side once held: 4 Mi samples and
    // three more, 16 MiB per artifact, streamed rather than loaded.
    let count = 4 * 1024 * 1024 + 3;
    let mut input = Vec::with_capacity(count * 4);
    for index in 0..count {
        let bits = if index == 5 {
            0x7fc0_0001
        } else {
            (index as f32).to_bits()
        };
        input.extend_from_slice(&bits.to_le_bytes());
    }
    let mut reference = input.clone();
    let changed = count - 2;
    let bits = u32::from_le_bytes(reference[changed * 4..changed * 4 + 4].try_into().unwrap());
    reference[changed * 4..changed * 4 + 4].copy_from_slice(&(bits + 1).to_le_bytes());
    let mut manifest = String::new();
    let mut sources = Vec::new();
    for (id, bytes) in [("7", &input), ("8", &reference)] {
        let hash = hex::encode(Sha256::digest(bytes));
        let artifact = json!({
            "protocol_version":1,"artifact_id":id,"session_id":"11","navigation_id":"13",
            "frame_id":"17","parent_artifact_id":"0","creator_event_id":"19",
            "execution_context_id":"23","capture_origin":"unknown","kind":"bytecode_buffer",
            "url":"https://example.test/samples.bin","mime_type":"application/octet-stream",
            "byte_size":bytes.len(),"sha256":hash,"sensitive":false,
            "content_path":format!("blobs/{hash}.bin")
        });
        server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
        manifest.push_str(&format!("{artifact}\n"));
        sources.push(json!({"kind":"artifact","session_id":"11","artifact_id":id,"sha256":hash,"byte_length":bytes.len()}));
    }
    server.file("artifacts/manifest.jsonl", manifest.as_bytes());
    let side = |source: &Value| json!({"representation":"float32-le","channels":1,"frames":count,"source":source});
    let request = json!({"protocol_version":1,"input":side(&sources[0]),"reference":side(&sources[1]),
        "tolerances":{"absolute":0,"relative":0,"ulps":0},"detail":{"start":count - 3,"limit":3}});
    let bytes =
        assert_contract_response(server.action(ROUTE, request).await, "post", ROUTE, 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    let comparison = &result["comparison"];
    assert_eq!(result["protocol_version"], 2);
    assert_eq!(comparison["status"], "complete");
    assert_eq!(comparison["compared_pairs"], count);
    assert_eq!(comparison["bit_equal_pairs"], count - 1);
    assert_eq!(comparison["numeric_equal_pairs"], count - 2);
    assert_eq!(comparison["first_bit_mismatch"], changed);
    assert_eq!(comparison["maximum_ulp_distance"], 1);
    assert_eq!(comparison["raw_bytes_equal"], false);
    assert_eq!(result["input_summary"]["nan"], 1);
    assert_eq!(result["input"]["sha256"], sources[0]["sha256"]);
    let rows = result["detail"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1]["index"], changed);
    assert_eq!(rows[1]["difference"]["ulp_distance"], 1);
    assert!(result["detail"]["next_start"].is_null());

    // A request past the 2 MiB body once refused, through reb-api as well.
    let words = (0..300_000u32)
        .map(|n| format!("{:08x}", (n as f32).to_bits()))
        .collect::<Vec<_>>();
    let inline = json!({"protocol_version":1,"input":{"representation":"float32-le","channels":3,"frames":100_000,
        "source":{"kind":"bits","words":words}},"reference":null,
        "tolerances":{"absolute":0,"relative":0,"ulps":0},"detail":{"start":299_000,"limit":1000}});
    let body = inline.to_string();
    assert!(body.len() > 2 * 1024 * 1024);
    let http: Value = serde_json::from_slice(
        &assert_contract_response(server.action(ROUTE, inline).await, "post", ROUTE, 200).await,
    )
    .unwrap();
    assert_eq!(http["input"]["sample_count"], 300_000);
    assert_eq!(http["detail"]["returned"], 1000);
    assert_eq!(http["detail"]["rows"][999]["input"]["value"], 299_999.0);
    let path = server.root.path().join("float32-large.json");
    std::fs::write(&path, body).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "compare_float32",
            "--base-url",
            &server.url,
            "--body-file",
            path.to_str().unwrap(),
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
        http
    );
}

const EVIDENCE_COMPARISON_ROUTE: &str = "/api/evidence/packages/compare";
/// Package validation, export and comparison have no deadline, so a test of a
/// large case waits longer than the client's 30 seconds on a loaded machine.
const PACKAGE_WAIT: Duration = Duration::from_secs(600);
fn comparison_body(left: &Value, right: &Value) -> Value {
    json!({"left":left,"right":right,"normalization_profile":"reb-declared-metadata-v1","facets":["events","artifacts","coverage","gaps","relationships","provenance","selection"]})
}
async fn compare_package_http(server: &Server, bytes: &[u8], status: u16) -> Value {
    let response = server
        .client
        .post(format!("{}{}", server.url, EVIDENCE_COMPARISON_ROUTE))
        .header("content-type", "application/json")
        .body(bytes.to_vec())
        .timeout(PACKAGE_WAIT)
        .send()
        .await
        .unwrap();
    assert!(response.headers().get("etag").is_none());
    if response.status().as_u16() != status {
        let actual = response.status();
        let bytes = response.bytes().await.unwrap();
        panic!(
            "Evidence comparison expected {status}, got {actual}; bounded fixture response: {}",
            String::from_utf8_lossy(&bytes[..bytes.len().min(4096)])
        );
    }
    serde_json::from_slice(
        &assert_contract_response(response, "post", EVIDENCE_COMPARISON_ROUTE, status).await,
    )
    .unwrap()
}
#[tokio::test]
async fn evidence_comparison_http_cli_are_inert_and_schema_checked() {
    let server = Server::start_with_helper_canaries(true).await;
    for file in [
        "events.jsonl",
        "trace.jsonl",
        "signals.jsonl",
        "artifacts/manifest.jsonl",
        "artifacts/blobs/not-an-artifact.bin",
    ] {
        server.file(file, b"PRIVATE_COMPARISON_STORE_CANARY\n");
    }
    let package = golden_evidence_package();
    let mut right = package.clone();
    right["records"]["events"][0]["monotonic_time_ns"] = json!("999");
    right["package_id"] =
        json!(origin_trace_backend::evidence_package::package_id(&right).unwrap());
    let mut request = comparison_body(&package, &right);
    request["limit"] = json!(2);
    let bytes = serde_json::to_vec(&request).unwrap();
    server.file("comparison.json", &bytes);
    let before = snapshot(server.root.path());
    let result = compare_package_http(&server, &bytes, 200).await;
    assert_eq!(result["selected_metadata_equal"], false);
    assert_eq!(result["counts"]["changed_declared_metadata"], 1);
    assert_eq!(result["page"]["next_offset"], 2);
    assert_eq!(result["comparability"]["observer_regime"], "unknown");
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "compare_evidence_packages",
            "--read-only",
            "--endpoint-file",
        ])
        .arg(server.root.path().join("endpoint"))
        .arg("--body-file")
        .arg(server.root.path().join("comparison.json"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        result
    );
    request["offset"] = json!(2);
    let next = compare_package_http(&server, &serde_json::to_vec(&request).unwrap(), 200).await;
    assert_eq!(next["comparison_id"], result["comparison_id"]);
    assert_ne!(next["rows"][0]["row_id"], result["rows"][0]["row_id"]);
    assert_eq!(before, snapshot(server.root.path()));
    assert!(
        !server
            .root
            .path()
            .join("unexpected-helper.sh.invoked")
            .exists()
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("PRIVATE_COMPARISON_STORE_CANARY"));
}
#[tokio::test]
async fn evidence_comparison_rejects_original_duplicate_profile_and_private_fields() {
    let server = Server::start().await;
    let package = golden_evidence_package();
    let request = comparison_body(&package, &package);
    let raw = serde_json::to_string(&request).unwrap();
    let duplicate = raw.replacen(
        "\"process_id\":42",
        "\"process_id\":42,\"\\u0070rocess_id\":42",
        1,
    );
    for bytes in [
        duplicate.as_bytes(),
        b"{not json",
        b"[]",
        b"{\"left\":{},\"left\":{}}",
    ] {
        let response = compare_package_http(&server, bytes, 400).await;
        assert_eq!(response["code"], "invalid_request");
    }
    server.file("duplicate-comparison.json", duplicate.as_bytes());
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "compare_evidence_packages",
            "--base-url",
            "http://127.0.0.1:1",
            "--body-file",
        ])
        .arg(server.root.path().join("duplicate-comparison.json"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("duplicate JSON key"));
    for field in ["protocol_version", "redaction_profile", "semantics_profile"] {
        let mut altered = request.clone();
        altered["right"][field] = json!("UNSUPPORTED_PRIVATE_CANARY");
        let response =
            compare_package_http(&server, &serde_json::to_vec(&altered).unwrap(), 400).await;
        assert!(!response.to_string().contains("PRIVATE_CANARY"));
    }
    let mut altered = request.clone();
    altered["left"]["PRIVATE_KEY"] = json!("PRIVATE_CANARY");
    altered["left"]["package_id"] =
        json!(origin_trace_backend::evidence_package::package_id(&altered["left"]).unwrap());
    assert!(
        !compare_package_http(&server, &serde_json::to_vec(&altered).unwrap(), 400)
            .await
            .to_string()
            .contains("PRIVATE")
    );
    for (field, value) in [
        ("facets", json!(["events", "events"])),
        ("offset", json!(-1)),
        ("limit", json!(101)),
        ("limit", Value::Null),
        ("offset", Value::Null),
        ("normalization_profile", json!("heuristic-v1")),
    ] {
        let mut altered = request.clone();
        altered[field] = value;
        compare_package_http(&server, &serde_json::to_vec(&altered).unwrap(), 400).await;
    }
    let response = server
        .client
        .post(format!("{}{}", server.url, EVIDENCE_COMPARISON_ROUTE))
        .header("origin", "https://foreign.invalid")
        .body(raw)
        .send()
        .await
        .unwrap();
    assert_contract_response(response, "post", EVIDENCE_COMPARISON_ROUTE, 403).await;
}
#[test]
fn evidence_comparison_cli_offline_discovery_includes_closed_contract_and_effects() {
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["describe", "compare_evidence_packages"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let operation: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(operation["operationId"], "compare_evidence_packages");
    assert_eq!(operation["x-max-body-bytes"], 9007199254740991u64);
    assert_eq!(operation["x-reb-execution"]["effects"], json!(["analysis"]));
    assert!(operation["components"]["schemas"]["EvidenceComparisonResult"].is_object());
}

#[tokio::test]
async fn evidence_comparison_originals_of_any_size_compare_and_escapes_stay_strict() {
    let server = Server::start().await;
    let package = serde_json::to_vec(&golden_evidence_package()).unwrap();
    // Each original was refused past 4 MiB and the request past 8 MiB and
    // 4 KiB. Whitespace inside an original is part of its bytes.
    let padded = |size: usize| {
        let mut p = Vec::with_capacity(size);
        p.push(b'{');
        p.resize(size - package.len() + 1, b' ');
        p.extend_from_slice(&package[1..]);
        p
    };
    let mut bytes = b"{\"left\":".to_vec();
    bytes.extend(padded(5 << 20));
    bytes.extend_from_slice(b",\"right\":");
    bytes.extend(padded(5 << 20));
    bytes.extend_from_slice(
        b",\"normalization_profile\":\"reb-declared-metadata-v1\",\"facets\":[\"events\"]}",
    );
    assert_eq!(
        compare_package_http(&server, &bytes, 200).await["selected_metadata_equal"],
        true
    );
    let raw = serde_json::to_string(&comparison_body(
        &golden_evidence_package(),
        &golden_evidence_package(),
    ))
    .unwrap();
    // Escaped names still refer to the same schema fields and duplicate keys.
    let escaped = raw.replace("session_id", "\\u0073ession_id");
    assert_eq!(
        compare_package_http(&server, escaped.as_bytes(), 200).await["selected_metadata_equal"],
        true
    );
    let invalid = raw.replacen("configured_local_stores", "\\ud800", 1);
    compare_package_http(&server, invalid.as_bytes(), 400).await;
    let mut invalid = raw.as_bytes().to_vec();
    invalid[20] = 255;
    compare_package_http(&server, &invalid, 400).await;
}

#[tokio::test]
async fn evidence_comparison_body_deadline_and_interrupted_upload_leave_service_usable() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let server = Server::start_with_helper_canaries(true).await;
    server.file("events.jsonl", b"PRIVATE_COMPARISON_DEADLINE_CANARY");
    let before = snapshot(server.root.path());
    let address = server.url.strip_prefix("http://").unwrap();
    for interrupted in [false, true] {
        let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
        stream.write_all(format!("POST {EVIDENCE_COMPARISON_ROUTE} HTTP/1.1\r\nHost: {address}\r\nContent-Length: 100\r\nConnection: close\r\n\r\n{{").as_bytes()).await.unwrap();
        if interrupted {
            stream.shutdown().await.unwrap();
        }
        let mut raw = Vec::new();
        tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut raw))
            .await
            .unwrap()
            .unwrap();
        let response = String::from_utf8(raw).unwrap();
        assert!(response.starts_with(if interrupted {
            "HTTP/1.1 400 "
        } else {
            "HTTP/1.1 408 "
        }));
        let value: Value =
            serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(
            value["code"],
            if interrupted {
                "invalid_request"
            } else {
                "timeout"
            }
        );
        assert_eq!(
            value["details"],
            if interrupted {
                json!({})
            } else {
                json!({"phase":"request_body"})
            }
        );
        let package = golden_evidence_package();
        compare_package_http(
            &server,
            &serde_json::to_vec(&comparison_body(&package, &package)).unwrap(),
            200,
        )
        .await;
    }
    assert_eq!(before, snapshot(server.root.path()));
    assert!(
        !server
            .root
            .path()
            .join("unexpected-helper.sh.invoked")
            .exists()
    );
}

#[cfg(unix)]
fn workspace_change(kind: &str, generation: u64, writer: usize) -> Value {
    if kind == "analyst" {
        json!({"action":"replace_local_analyst_workspace","expected_generation":generation,
            "folders":[{"id":1,"name":"Analyst Workspace","parent_id":null}],
            "files":(0..16).map(|id|json!({"id":id+1,"folder_id":1,"name":format!("writer-{writer}-note-{id}"),
                "kind":"scratchpad","language":"text","content":"x".repeat(32768)})).collect::<Vec<_>>()})
    } else {
        json!({"action":"replace_api_collection","expected_generation":generation,
            "folders":[{"id":1,"name":"API Collection","parent_id":null,"variables":[]},
                {"id":2,"name":format!("writer-{writer}"),"parent_id":1,"variables":[]}],"requests":[]})
    }
}
#[cfg(unix)]
async fn workspace_peer(shared: &Path) -> Server {
    let root = tempfile::tempdir().unwrap();
    let endpoint = root.path().join("endpoint");
    let mut command = Command::new(env!("CARGO_BIN_EXE_origin-trace-backend"));
    command
        .args(["--port", "0", "--endpoint-file"])
        .arg(&endpoint)
        .arg("--api-collection")
        .arg(shared.join("collection.json"))
        .arg("--local-analyst")
        .arg(shared.join("analyst.json"));
    for (flag, name) in [
        ("--store", "events"),
        ("--trace-store", "trace"),
        ("--signal-store", "signals"),
        ("--artifacts", "artifacts"),
    ] {
        command.arg(flag).arg(root.path().join(name));
    }
    let mut child = command
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let url = loop {
        if let Ok(url) = std::fs::read_to_string(&endpoint) {
            break url.trim().to_owned();
        }
        assert!(child.try_wait().unwrap().is_none(), "Peer exited");
        assert!(Instant::now() < deadline, "Peer startup timed out");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    Server {
        child,
        root,
        url,
        client: reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap(),
    }
}
#[cfg(unix)]
#[tokio::test]
async fn workspace_http_processes_commit_one_winner_for_both_libraries() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let first = Server::start().await;
    let aliases = tempfile::tempdir().unwrap();
    let alias = aliases.path().join("same-parent");
    symlink(first.root.path(), &alias).unwrap();
    let second = workspace_peer(&alias).await;
    for (kind, route, filename) in [
        ("analyst", "/api/local-analyst", "analyst.json"),
        ("collection", "/api/api-collection", "collection.json"),
    ] {
        for trial in 0..5 {
            let current: Value = first.get(route).await.json().await.unwrap();
            let generation = current["generation"].as_u64().unwrap();
            let action = format!("{route}/actions");
            let (left, right) = tokio::join!(
                first.action(&action, workspace_change(kind, generation, trial * 2)),
                second.action(&action, workspace_change(kind, generation, trial * 2 + 1))
            );
            let responses = [left, right];
            let mut winner = None;
            for response in responses {
                let status = response.status();
                let body: Value = response.json().await.unwrap();
                if status == 200 {
                    assert!(winner.is_none(), "Two writers claimed one generation");
                    winner = Some(body);
                } else {
                    assert_eq!(status, 409);
                    assert!(
                        ["state_conflict", "stale_generation"]
                            .contains(&body["code"].as_str().unwrap())
                    );
                }
            }
            let winner = winner.expect("One writer must commit");
            assert_eq!(winner["generation"], generation + 1);
            let persisted: Value =
                serde_json::from_slice(&std::fs::read(first.root.path().join(filename)).unwrap())
                    .unwrap();
            assert_eq!(persisted, winner);
            let old = first
                .action(&action, workspace_change(kind, generation, 99))
                .await;
            assert_eq!(old.status(), 409);
            let old: Value = old.json().await.unwrap();
            assert_eq!(old["code"], "stale_generation");
        }
        for path in [
            filename.to_owned(),
            format!("{filename}.reb-workspace-lock-v1"),
        ] {
            assert_eq!(
                std::fs::metadata(first.root.path().join(path))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }
}
#[cfg(unix)]
#[tokio::test]
async fn workspace_http_held_lease_rejects_without_wait_or_changes() {
    use std::{
        fs::OpenOptions,
        os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    };
    let server = Server::start().await;
    for (kind, route, name) in [
        ("analyst", "/api/local-analyst", "analyst.json"),
        ("collection", "/api/api-collection", "collection.json"),
    ] {
        let action = format!("{route}/actions");
        assert_eq!(
            server
                .action(&action, workspace_change(kind, 0, 0))
                .await
                .status(),
            200
        );
        let before = std::fs::read(server.root.path().join(name)).unwrap();
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(
                server
                    .root
                    .path()
                    .join(format!("{name}.reb-workspace-lock-v1")),
            )
            .unwrap();
        assert_eq!(
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        let started = Instant::now();
        let response = server.action(&action, workspace_change(kind, 1, 1)).await;
        assert_eq!(response.status(), 409);
        assert!(started.elapsed() < Duration::from_secs(2));
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["code"], "state_conflict");
        assert!(body["error"].as_str().unwrap().contains("busy"));
        assert_eq!(
            std::fs::read(server.root.path().join(name)).unwrap(),
            before
        );
        assert_eq!(
            server.get(route).await.status(),
            200,
            "Atomic reads stay available"
        );
        // Another test's child can hold a copy of this descriptor until its
        // exec, so dropping alone may leave the lease held for the next change.
        assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_UN) }, 0);
        drop(lock);
        assert_eq!(
            server
                .action(&action, workspace_change(kind, 1, 1))
                .await
                .status(),
            200
        );
    }
}
#[cfg(unix)]
#[tokio::test]
#[ignore = "Requires compiled native workspace helper; invoked by macOS app-build"]
async fn workspace_native_lock_interoperability() {
    use std::{
        fs::OpenOptions,
        io::{BufRead, BufReader},
        os::fd::AsRawFd,
    };
    struct HelperChild(Child);
    impl Drop for HelperChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let helper = std::env::var("REB_WORKSPACE_LEASE_TEST_HELPER").expect("Native helper path");
    let server = Server::start().await;
    for (kind, route, name) in [
        ("analyst", "/api/local-analyst", "analyst.json"),
        ("collection", "/api/api-collection", "collection.json"),
    ] {
        let path = server.root.path().join(name);
        let action = format!("{route}/actions");
        let mut held = HelperChild(
            Command::new(&helper)
                .arg("--hold")
                .arg(&path)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let output = held.0.stdout.take().unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut ready = String::new();
            let result = BufReader::new(output).read_line(&mut ready).map(|_| ready);
            let _ = sent.send(result);
        });
        let ready = received
            .recv_timeout(Duration::from_secs(5))
            .expect("Native helper readiness deadline")
            .unwrap();
        assert_eq!(ready.trim(), "LOCKED");
        assert_eq!(
            server
                .action(&action, workspace_change(kind, 0, 1))
                .await
                .status(),
            409
        );
        assert!(!path.exists());
        held.0.kill().unwrap();
        held.0.wait().unwrap(); // A crashed holder must release its lease.
        assert_eq!(
            server
                .action(&action, workspace_change(kind, 0, 1))
                .await
                .status(),
            200
        );
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .open(
                server
                    .root
                    .path()
                    .join(format!("{name}.reb-workspace-lock-v1")),
            )
            .unwrap();
        assert_eq!(
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        let mut contender = HelperChild(
            Command::new(&helper)
                .arg("--expect-busy")
                .arg(&path)
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = contender.0.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Native contention helper deadline"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        drop(lock);
        assert_eq!(
            server
                .action(&action, workspace_change(kind, 0, 2))
                .await
                .status(),
            409
        );
    }
}

#[test]
fn cli_json_discovery_is_offline_and_preserves_legacy_list() {
    let cli = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty());
        output.stdout
    };
    let discovery: Value = serde_json::from_slice(&cli(&["list", "--json"])).unwrap();
    assert_eq!(discovery["format"], "reb-api-discovery-v1");
    assert_eq!(
        discovery["execution_policy"],
        specification()["x-reb-execution-policy"]
    );
    let rows = discovery["operations"].as_array().unwrap();
    let legacy = String::from_utf8(cli(&["list"])).unwrap();
    assert_eq!(legacy.lines().count(), rows.len());
    for (line, row) in legacy.lines().zip(rows) {
        assert_eq!(
            line,
            format!(
                "{}\t{}\t{}",
                row["operation_id"].as_str().unwrap(),
                row["method"].as_str().unwrap(),
                row["path"].as_str().unwrap()
            )
        );
        assert!(row["execution"].is_object());
        assert!(row["read_only_eligible"].is_boolean());
    }
    for (id, eligible) in [
        ("get_origin_trace", true),
        ("compare_evidence_packages", true),
        ("get_vm_analysis", false),
        ("get_native_console", false),
    ] {
        assert_eq!(
            rows.iter().find(|row| row["operation_id"] == id).unwrap()["read_only_eligible"],
            eligible
        );
    }
}

#[test]
fn cli_read_only_rejects_mutation_unknowns_and_effectful_gets_before_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let endpoint = root.path().join("endpoint");
    std::fs::write(&endpoint, &url).unwrap();
    let output_file = root.path().join("must-not-be-created.json");
    for operation in [
        "capture_action",
        "debugger_action",
        "analyst_action",
        "decoder_action",
        "native_console_action",
        "replace_api_collection",
        "get_native_console",
        "get_vm_analysis",
        "get_debugger_source",
        "get_deobfuscation",
        "get_source_facts",
        "list_source_fact_rows",
        "unknown_operation",
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args(["call", operation, "--read-only", "--endpoint-file"])
            .arg(&endpoint)
            .arg("--body-file")
            .arg(root.path().join("missing-input.json"))
            .arg("--output")
            .arg(&output_file)
            .args(["--timeout", "0.1"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{operation}: {output:?}");
        assert!(output.stdout.is_empty());
        let error = String::from_utf8(output.stderr).unwrap();
        if matches!(
            operation,
            "unknown_operation" | "debugger_action" | "get_debugger_source"
        ) {
            assert!(error.contains("Unknown operation"), "{error}");
        } else {
            assert!(error.contains("--read-only rejects operation"), "{error}");
            assert!(error.contains("No request was sent"), "{error}");
        }
        assert!(!output_file.exists());
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "Rejected operation must never reach the selected endpoint: {operation}"
        );
    }
    let missing_endpoint = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["call", "capture_action", "--read-only", "--endpoint-file"])
        .arg(root.path().join("missing-endpoint"))
        .arg("--body-file")
        .arg(root.path().join("missing-input.json"))
        .output()
        .unwrap();
    assert_eq!(missing_endpoint.status.code(), Some(2));
    assert!(missing_endpoint.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&missing_endpoint.stderr)
            .contains("--read-only rejects operation capture_action")
    );
}

#[tokio::test]
async fn cli_read_only_malformed_response_is_not_replayed_and_default_calls_still_work() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for (guard, response, redirect) in [
        (true, "<html>UNTRUSTED_FIXTURE</html>", false),
        (true, "{}", true),
        (false, "{\"fixture\":true}", false),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let root = tempfile::tempdir().unwrap();
        let body = root.path().join("action.json");
        std::fs::write(&body, br#"{"action":"clear"}"#).unwrap();
        let status_headers = if redirect {
            // This local GET can retire a native session. Following the redirect
            // would escape the operation whose metadata the CLI checked.
            format!("307 Temporary Redirect\r\nLocation: {url}/api/native-console")
        } else {
            "200 OK".to_owned()
        };
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut headers = Vec::new();
            while !headers.ends_with(b"\r\n\r\n") {
                headers.push(stream.read_u8().await.unwrap());
                assert!(headers.len() < 8192);
            }
            let request = String::from_utf8(headers).unwrap();
            let length = request
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|value| value.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            assert!(length < 1024);
            let mut body = vec![0; length];
            stream.read_exact(&mut body).await.unwrap();
            stream.write_all(format!("HTTP/1.1 {status_headers}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).as_bytes()).await.unwrap();
            stream.shutdown().await.unwrap();
            (listener, request, body)
        });
        let output = tokio::task::spawn_blocking(move || {
            let mut cli = Command::new(env!("CARGO_BIN_EXE_reb-api"));
            cli.args([
                "call",
                if guard {
                    "get_health"
                } else {
                    "capture_action"
                },
                "--base-url",
                &url,
                "--timeout",
                "1",
            ]);
            if guard {
                cli.arg("--read-only");
            } else {
                cli.arg("--body-file").arg(body);
            }
            cli.output().unwrap()
        })
        .await
        .unwrap();
        let (listener, request, body) = tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .expect("The synthetic server must finish even when CLI preflight fails")
            .unwrap();
        if guard {
            assert_eq!(
                output.status.code(),
                Some(if redirect { 1 } else { 2 }),
                "{output:?}"
            );
            assert!(output.stdout.is_empty());
            assert!(!String::from_utf8_lossy(&output.stderr).contains("UNTRUSTED_FIXTURE"));
            assert!(request.starts_with("GET /api/health HTTP/1.1"));
            assert!(body.is_empty());
        } else {
            assert!(output.status.success(), "{output:?}");
            assert_eq!(
                serde_json::from_slice::<Value>(&output.stdout).unwrap(),
                json!({"fixture":true})
            );
            assert!(request.starts_with("POST /api/capture/actions HTTP/1.1"));
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({"action":"clear"})
            );
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err(),
            "The CLI must never retry requests or follow redirects"
        );
    }
}

#[tokio::test]
async fn owned_vm_cached_reads_and_rejected_controls_never_launch_helper() {
    let server = Server::start_with_helper_canaries(true).await;
    let spec: Value =
        serde_json::from_str(include_str!("../../../../protocol/openapi.json")).unwrap();
    for _ in 0..3 {
        let response = server.get("/api/vm-debugger").await;
        assert_eq!(response.status(), 200);
        let view: Value = response.json().await.unwrap();
        assert_schema(
            &spec,
            &spec["components"]["schemas"]["OwnedVmDebuggerState"],
            &view,
            "owned cached state",
        );
        assert!(view["session"].is_null());
    }
    let body = r#"{"action":"create","command_id":"http-canary","fixture":"register"}"#;
    for media in [
        "text/plain",
        "application/json; charset=utf-16",
        "application/json; charset=utf-8; charset=utf-8",
    ] {
        let response = server
            .client
            .post(format!("{}/api/vm-debugger/actions", server.url))
            .header("content-type", media)
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 415, "{media}");
    }
    let response = server
        .client
        .post(format!("{}/api/vm-debugger/actions", server.url))
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 415);
    for body in [
        r#"{"action":"create","action":"create","command_id":"duplicate","fixture":"register"}"#,
        r#"{"action":"create","command_id":"arbitrary","fixture":"site-bytecode"}"#,
        r#"{"action":"create","command_id":"extra","fixture":"register","path":"/tmp/no"}"#,
    ] {
        let response = server
            .client
            .post(format!("{}/api/vm-debugger/actions", server.url))
            .header("content-type", "application/json; charset=utf-8")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 400);
    }
    let response = server
        .client
        .post(format!("{}/api/vm-debugger/actions", server.url))
        .header("sec-fetch-site", "cross-site")
        .header("content-type", "application/json")
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 403);
    let response = server.get("/api/vm-debugger/trace?backend_instance_id=old&session_id=old&run_id=old&run_generation=1").await;
    assert_eq!(response.status(), 409);
    assert!(
        server
            .get("/api/vm-debugger")
            .await
            .json::<Value>()
            .await
            .unwrap()["session"]
            .is_null()
    );
    assert!(
        !server
            .root
            .path()
            .join("unexpected-helper.sh.invoked")
            .exists()
    );
}

#[test]
fn owned_vm_all_control_variants_are_cli_read_only_rejected_before_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = root.path().join("endpoint");
    std::fs::write(
        &endpoint,
        format!("http://{}", listener.local_addr().unwrap()),
    )
    .unwrap();
    for action in ["create", "run", "pause", "step", "stop", "reset", "close"] {
        let body = root.path().join(format!("{action}.json"));
        std::fs::write(
            &body,
            serde_json::to_vec(&json!({"action":action})).unwrap(),
        )
        .unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args([
                "call",
                "vm_debugger_action",
                "--read-only",
                "--endpoint-file",
            ])
            .arg(&endpoint)
            .arg("--body-file")
            .arg(&body)
            .args(["--timeout", "0.1"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{action}: {output:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains("--read-only rejects operation"), "{error}");
        assert!(error.contains("No request was sent"), "{error}");
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

#[tokio::test]
async fn owned_opcode_experiment_reads_and_refusals_never_execute() {
    let server = Server::start_with_helper_canaries(true).await;
    let response = server.get("/api/analysis/vm/experiments").await;
    assert_eq!(response.status(), 200);
    let value: Value = response.json().await.unwrap();
    assert_eq!(value["schema"], "reb-owned-opcode-experiments-v1");
    assert_eq!(value["records"], json!([]));
    let response = server
        .client
        .post(format!("{}/api/analysis/vm/experiments", server.url))
        .header("content-type", "text/plain")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 415);
    let response = server
        .client
        .post(format!("{}/api/analysis/vm/experiments", server.url))
        .header("content-type", "application/json")
        .header("sec-fetch-site", "cross-site")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 403);
    assert!(
        !server
            .root
            .path()
            .join("unexpected-helper.sh.invoked")
            .exists()
    );
}

#[tokio::test]
#[ignore = "requires REB_OWNED_VM_TEST_HELPER"]
async fn owned_opcode_experiment_real_http_native_effect_binding() {
    let helper = std::env::var("REB_OWNED_VM_TEST_HELPER").unwrap();
    let server = Server::start_with_args(&["--owned-vm-fixture".into(), helper]).await;
    let source =
        include_str!("../../../../tools/fixtures/native-vm-dispatch/register-reference.js");
    let digest = hex::encode(Sha256::digest(source.as_bytes()));
    server.file(&format!("artifacts/blobs/{digest}.bin"), source.as_bytes());
    let artifact = json!({"protocol_version":1,"artifact_id":"107","session_id":"101","navigation_id":"102","frame_id":"103",
        "parent_artifact_id":"0","creator_event_id":"0","execution_context_id":"1","capture_origin":"dynamic_javascript","kind":"javascript",
        "url":"fixture://declared-native-reference/register.js","mime_type":"text/javascript","byte_size":source.len(),"sha256":digest,"sensitive":false,"content_path":format!("blobs/{digest}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file("events.jsonl", b"");
    let document: Value = server
        .get("/api/analysis/vm/opcodes")
        .await
        .json()
        .await
        .unwrap();
    let workspace = &document["workspaces"][0];
    assert_eq!(workspace["source_artifact_sha256"], digest, "{document}");
    let effect = &workspace["handlers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["opcode"] == 2)
        .unwrap()["effects"][0];
    let mut request = json!({"command_id":"http-add","fixture":"register","workspace_digest":document["document_digest"],"source_artifact_sha256":digest,
        "interpreter_artifact_id":"107","finding_id":workspace["finding_id"],"opcode":2,"effect_id":effect["effect_id"],"inputs":{"left":"7","right":"5"},
        "expected":{"operation":"add_modulo_2_64","value":"12","next_pc":"3","branch_taken":null}});
    let response = server
        .action("/api/analysis/vm/experiments", request.clone())
        .await;
    assert_eq!(response.status(), 200);
    let result: Value = response.json().await.unwrap();
    assert_eq!(result["status"], "confirmed", "{result}");
    request["command_id"] = json!("http-wrong");
    request["expected"]["value"] = json!("13");
    let result: Value = server
        .action("/api/analysis/vm/experiments", request)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(result["status"], "mismatch");
    let stored: Value = server
        .get("/api/analysis/vm/experiments")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(stored["records"].as_array().unwrap().len(), 2);
    assert!(
        server
            .get("/api/vm-debugger")
            .await
            .json::<Value>()
            .await
            .unwrap()["session"]
            .is_null()
    );
}

#[test]
fn owned_opcode_experiment_cli_read_only_rejects_before_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = root.path().join("endpoint");
    std::fs::write(
        &endpoint,
        format!("http://{}", listener.local_addr().unwrap()),
    )
    .unwrap();
    let body = root.path().join("request.json");
    std::fs::write(&body, b"{}").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "run_owned_opcode_experiment",
            "--read-only",
            "--endpoint-file",
        ])
        .arg(endpoint)
        .arg("--body-file")
        .arg(body)
        .args(["--timeout", "0.1"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("--read-only rejects operation"));
    assert!(error.contains("No request was sent"));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[tokio::test]
async fn event_window_retains_all_network_outcomes_independently() {
    let server = Server::start().await;
    let kinds = [
        "request_initiated",
        "request_started",
        "request_redirected",
        "response_started",
        "response_completed",
        "request_completed",
        "request_failed",
    ];
    let mut records: Vec<_> = kinds
        .iter()
        .enumerate()
        .map(|(index, kind)| window_event(index as u64 + 1, "network", kind, "GET fixture.local"))
        .collect();
    for sequence in 8..=5010 {
        records.push(window_event(sequence, "canvas", "api_call", "draw"));
    }
    server.file("events.jsonl", &jsonl(&records));
    let response = server.get("/api/events?limit=5000").await;
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["events"].as_array().unwrap().len(), 5000);
    let network = body["network_events"]
        .as_array()
        .expect("Traffic needs its independent lifecycle window");
    assert_eq!(network.len(), kinds.len());
    for (event, kind) in network.iter().zip(kinds) {
        assert_eq!(event["type"], kind);
    }
}

#[tokio::test]
async fn event_window_large_store_counts_only_the_declared_tail() {
    use std::io::Write;
    let server = Server::start().await;
    let path = server.root.path().join("events.jsonl");
    let mut file = std::fs::File::create(&path).unwrap();
    file.write_all(&jsonl(&[window_event(1, "canvas", "gap", "280")]))
        .unwrap();
    // Blank, bounded JSONL lines are valid separators. The old marker is over
    // 64 MiB behind the newest lifecycle outcome and must not affect totals.
    let mut block = vec![b' '; 4096];
    block[4095] = b'\n';
    for _ in 0..16_384 {
        file.write_all(&block).unwrap();
    }
    file.write_all(&jsonl(&[window_event(
        300,
        "network",
        "request_failed",
        "fixture.local",
    )]))
    .unwrap();
    drop(file);
    let response = server.get("/api/events?limit=1").await;
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["event_window"]["scope"], "bounded_tail");
    assert_ne!(body["event_window"]["scan_start"], "0");
    assert_eq!(body["event_window"]["events_limited"], false);
    assert_eq!(body["event_window"]["network_events_limited"], false);
    assert_eq!(body["events"][0]["sequence_number"], "300");
    assert_eq!(body["network_events"][0]["type"], "request_failed");
    assert_eq!(body["queue_drops"], "0");
    assert_eq!(body["sequence_gaps"], "0");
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

// The CDP Traffic ledger behind these reads is gone, and native network
// records keep no bodies to rebuild it. They are not routes or operations.
#[tokio::test]
async fn retired_network_catalog_and_request_routes_are_absent() {
    let server = Server::start_with_helper_canaries(true).await;
    let spec: Value =
        serde_json::from_str(include_str!("../../../../protocol/openapi.json")).unwrap();
    for (path, id) in [
        ("/api/network/catalog", "get_api_observation_catalog"),
        ("/api/network/request", "get_network_request"),
    ] {
        assert!(spec["paths"].get(path).is_none(), "{path}");
        assert!(!spec.to_string().contains(id), "{id}");
        assert_eq!(server.get(path).await.status(), 404, "{path}");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["list", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let listing = String::from_utf8(output.stdout).unwrap();
    assert!(!listing.contains("get_api_observation_catalog"));
    assert!(!listing.contains("get_network_request"));
    let deobfuscation = &spec["paths"]["/api/deobfuscation"]["get"];
    assert!(
        deobfuscation["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .all(|parameter| parameter["name"] != "script_id")
    );
    let response = server.get("/api/deobfuscation?script_id=1").await;
    assert_eq!(response.status(), 400, "live script input is gone");
}

#[tokio::test]
async fn retired_cdp_routes_are_gone_for_every_method_and_subpath() {
    let server = Server::start_with_helper_canaries(true).await;
    for path in [
        "/api/debugger",
        "/api/debugger/actions",
        "/api/debugger/source?script_id=1",
        "/api/debugger/unknown",
    ] {
        for method in [
            reqwest::Method::GET,
            reqwest::Method::POST,
            reqwest::Method::PUT,
        ] {
            let response = server
                .client
                .request(method, format!("{}{path}", server.url))
                .body("{\"action\":\"pause\"}")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 410);
            let value: Value = response.json().await.unwrap();
            assert_eq!(value["code"], "debugger_unavailable");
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
async fn compact_session_context_and_action_errors_are_bounded_and_explicit() {
    let server = Server::start_with_helper_canaries(true).await;
    let response = server.get("/api/session/context").await;
    let etag = response.headers()["etag"].to_str().unwrap().to_owned();
    let bytes = assert_contract_response(response, "get", "/api/session/context", 200).await;
    assert!(bytes.len() < 8192);
    let context: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(context["endpoint"], server.url);
    assert_eq!(context["capture_mode"], "idle");
    assert_eq!(context["live_admission"], "idle");
    assert_eq!(context["debugger_state"], "unavailable");
    assert_eq!(context["broker_connected"], false);
    assert_eq!(context["target"], Value::Null);
    assert_eq!(context["allow_effects"], Value::Null);
    assert_eq!(context["effects_admission"], "caller_specific_unknown");
    assert!(context["wasm_scripts"].as_array().unwrap().is_empty());
    assert!(
        context["wasm_artifacts"]["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let health: Value = server.get("/api/health").await.json().await.unwrap();
    assert_eq!(context["instance_id"], health["instance_id"]);
    assert_ne!(context["instance_id"], Value::Null);
    let response = server
        .client
        .get(format!("{}/api/session/context", server.url))
        .header("If-None-Match", &etag)
        .send()
        .await
        .unwrap();
    assert_contract_response(response, "get", "/api/session/context", 304).await;
    assert_contract_response(
        server.get("/api/session/context?unexpected=1").await,
        "get",
        "/api/session/context",
        400,
    )
    .await;
    for (path, valid) in [("/api/capture/actions", "stop")] {
        for body in [json!({}), json!({"action":"secret_canary"})] {
            let bytes =
                assert_contract_response(server.action(path, body).await, "post", path, 400).await;
            let error: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(error["code"], "invalid_request");
            assert!(
                error["details"]["allowed_actions"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(valid))
            );
            assert!(!String::from_utf8(bytes).unwrap().contains("secret_canary"));
        }
        let bytes = assert_contract_response(
            server.action(path, json!({"action":valid})).await,
            "post",
            path,
            409,
        )
        .await;
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap()["code"],
            "idle_backend"
        );
    }
    let missing: Value = server
        .action("/api/capture/actions", json!({"action":"clear"}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(missing["details"]["missing_fields"], json!(["confirm"]));
    assert!(
        !server
            .root
            .path()
            .join("unexpected-helper.sh.invoked")
            .exists()
    );
}

#[test]
fn retired_cdp_cli_options_are_rejected() {
    for flag in [
        "--devtools-active-port",
        "--debugger-transport",
        "--capture-network-content",
        "--capture-target-limit",
    ] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_origin-trace-backend"))
            .arg(flag)
            .arg("unused")
            .output()
            .unwrap();
        assert!(!output.status.success(), "{flag}");
    }
}

#[tokio::test]
async fn disconnected_capture_stop_is_not_reported_as_success() {
    let root = tempfile::tempdir().unwrap();
    let server = Server::start_with_args(&[
        "--socket".into(),
        root.path().join("missing.sock").display().to_string(),
        "--broker-pid".into(),
        std::process::id().to_string(),
    ])
    .await;
    let response = server
        .action("/api/capture/actions", json!({"action":"stop"}))
        .await;
    let bytes = assert_contract_response(response, "post", "/api/capture/actions", 409).await;
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["code"],
        "dependency_unavailable"
    );
    // The deliberately absent socket must prevent signaling even a valid PID.
    let context: Value = server
        .get("/api/session/context")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(context["broker_connected"], false);
    assert_eq!(context["capture_mode"], "live");
    assert_eq!(context["live_admission"], "native_capture_unavailable");
}

/// What the backend observes of a running native event broker: its
/// exclusive lifetime lock on the event store guard, and its socket.
#[cfg(unix)]
struct FakeBroker {
    socket: std::path::PathBuf,
    listener: Option<std::os::unix::net::UnixListener>,
    guard: Option<std::fs::File>,
}
#[cfg(unix)]
impl FakeBroker {
    fn start(store_root: &Path, socket: &Path) -> Self {
        use std::os::{fd::AsRawFd, unix::fs::PermissionsExt};
        let path = store_root.join("events.jsonl.reb-lock-v1");
        std::fs::write(&path, b"REB_EVIDENCE_GUARD_V1\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let guard = std::fs::File::open(&path).unwrap();
        assert_eq!(
            unsafe { libc::flock(guard.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        Self {
            socket: socket.to_owned(),
            listener: Some(std::os::unix::net::UnixListener::bind(socket).unwrap()),
            guard: Some(guard),
        }
    }
    /// The broker's own shutdown path unlinks its socket before it exits.
    fn exit(&mut self) {
        self.listener = None;
        let _ = std::fs::remove_file(&self.socket);
        self.release();
    }
    /// A killed broker releases its lock and leaves its socket behind.
    fn kill(&mut self) {
        self.release();
    }
    /// A broker's exit frees its lock at once. In this shared test process,
    /// another test's child can hold a copy of the descriptor until its exec,
    /// so dropping the file alone can keep the capture reading as running.
    fn release(&mut self) {
        use std::os::fd::AsRawFd;
        if let Some(guard) = self.guard.take() {
            assert_eq!(unsafe { libc::flock(guard.as_raw_fd(), libc::LOCK_UN) }, 0);
        }
    }
}

#[cfg(unix)]
async fn capture_fields(server: &Server) -> Value {
    let health: Value = server.get("/api/health").await.json().await.unwrap();
    let context: Value = server
        .get("/api/session/context")
        .await
        .json()
        .await
        .unwrap();
    let events = server.get("/api/events").await;
    let events: Value =
        serde_json::from_slice(&assert_contract_response(events, "get", "/api/events", 200).await)
            .unwrap();
    let summary: Value = server
        .get("/api/session/summary")
        .await
        .json()
        .await
        .unwrap();
    for document in [&health, &context, &summary] {
        assert_eq!(document["capture_state"], events["capture_state"]);
    }
    assert_eq!(context["broker_connected"], summary["broker_connected"]);
    assert_eq!(events["capture_stopped"], summary["capture_stopped"]);
    if health["capture_mode"] == "live" {
        assert_eq!(health["broker_connected"], context["broker_connected"]);
        assert_eq!(events["broker_connected"], context["broker_connected"]);
    }
    json!({
        "capture_state": events["capture_state"],
        "broker_connected": events["broker_connected"],
        "capture_stopped": events["capture_stopped"],
        "capture_controls_available": events["capture_controls_available"],
        "live_admission": context["live_admission"],
    })
}

#[cfg(unix)]
async fn capture_action(server: &Server, body: Value, status: u16) -> Value {
    let response = server.action("/api/capture/actions", body).await;
    serde_json::from_slice(
        &assert_contract_response(response, "post", "/api/capture/actions", status).await,
    )
    .unwrap()
}

/// A crashed broker leaves its socket file. That file is not a broker: the
/// capture reads as lost, its PID is never signaled, and clear is allowed.
#[cfg(unix)]
#[tokio::test]
async fn stale_broker_socket_is_lost_and_its_pid_is_never_signaled() {
    let root = tempfile::tempdir().unwrap();
    let socket = root.path().join("broker.sock");
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    assert!(socket.exists());
    // Stands in for whatever process holds the dead broker's PID now.
    let mut unrelated = Command::new("sleep").arg("60").spawn().unwrap();
    let server = Server::start_with_args(&[
        "--socket".into(),
        socket.display().to_string(),
        "--broker-pid".into(),
        unrelated.id().to_string(),
    ])
    .await;
    let mut broker = FakeBroker::start(server.root.path(), &root.path().join("unused.sock"));
    broker.kill();
    server.file("events.jsonl", &jsonl(&[metadata_event(1)]));
    assert_eq!(
        capture_fields(&server).await,
        json!({"capture_state":"lost","broker_connected":false,"capture_stopped":false,"capture_controls_available":true,"live_admission":"native_capture_unavailable"})
    );
    let refused = capture_action(&server, json!({"action":"stop"}), 409).await;
    assert_eq!(refused["code"], "dependency_unavailable");
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("stop was not dispatched")
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        unrelated.try_wait().unwrap().is_none(),
        "a PID behind a stale socket must never be signaled"
    );
    let cleared = capture_action(&server, json!({"action":"clear","confirm":true}), 200).await;
    assert_eq!(
        cleared,
        json!({"ok":true,"capture_state":"lost","capture_stopped":false,"broker_connected":false})
    );
    assert!(
        std::fs::read(server.root.path().join("events.jsonl"))
            .unwrap()
            .is_empty()
    );
    let _ = unrelated.kill();
    let _ = unrelated.wait();
}

/// Stop signals the broker, waits for it to exit, and reports stopped. A
/// broker that ends on its own reads as ended, not as stopped or lost.
#[cfg(unix)]
#[tokio::test]
async fn capture_stop_and_natural_end_follow_the_broker_lifecycle() {
    let root = tempfile::tempdir().unwrap();
    let socket = root.path().join("broker.sock");
    // SIGUSR1 ends `sleep` as it ends the real broker.
    let mut process = Command::new("sleep").arg("60").spawn().unwrap();
    let server = Server::start_with_args(&[
        "--socket".into(),
        socket.display().to_string(),
        "--broker-pid".into(),
        process.id().to_string(),
    ])
    .await;
    let mut broker = FakeBroker::start(server.root.path(), &socket);
    server.file("events.jsonl", &jsonl(&[metadata_event(1)]));
    assert_eq!(
        capture_fields(&server).await,
        json!({"capture_state":"running","broker_connected":true,"capture_stopped":false,"capture_controls_available":true,"live_admission":"ready"})
    );
    let busy = capture_action(&server, json!({"action":"clear","confirm":true}), 409).await;
    assert_eq!(busy["error"], "Stop native capture before clearing events");
    let exited = std::thread::spawn(move || {
        process.wait().unwrap();
        broker.exit();
    });
    let stopped = capture_action(&server, json!({"action":"stop"}), 200).await;
    exited.join().unwrap();
    assert_eq!(
        stopped,
        json!({"ok":true,"capture_state":"stopped","capture_stopped":true,"broker_connected":false})
    );
    assert_eq!(
        capture_fields(&server).await,
        json!({"capture_state":"stopped","broker_connected":false,"capture_stopped":true,"capture_controls_available":true,"live_admission":"native_capture_unavailable"})
    );
    // Stop is idempotent once stopped; clear now succeeds.
    assert_eq!(
        capture_action(&server, json!({"action":"stop"}), 200).await["capture_state"],
        "stopped"
    );
    capture_action(&server, json!({"action":"clear","confirm":true}), 200).await;

    let ended_root = tempfile::tempdir().unwrap();
    let ended_socket = ended_root.path().join("broker.sock");
    let mut process = Command::new("sleep").arg("60").spawn().unwrap();
    let ended = Server::start_with_args(&[
        "--socket".into(),
        ended_socket.display().to_string(),
        "--broker-pid".into(),
        process.id().to_string(),
    ])
    .await;
    let mut broker = FakeBroker::start(ended.root.path(), &ended_socket);
    assert_eq!(capture_fields(&ended).await["capture_state"], "running");
    broker.exit();
    assert_eq!(
        capture_fields(&ended).await,
        json!({"capture_state":"ended","broker_connected":false,"capture_stopped":false,"capture_controls_available":true,"live_admission":"native_capture_unavailable"})
    );
    let refused = capture_action(&ended, json!({"action":"stop"}), 409).await;
    assert_eq!(refused["code"], "dependency_unavailable");
    assert!(
        process.try_wait().unwrap().is_none(),
        "an ended capture's PID is never signaled"
    );
    let _ = process.kill();
    let _ = process.wait();
}

/// A stop that times out was still delivered. The capture stays
/// stop_requested, and the broker's later exit reads as stopped.
#[cfg(unix)]
#[tokio::test]
async fn timed_out_stop_stays_requested_until_the_broker_exits() {
    let root = tempfile::tempdir().unwrap();
    let socket = root.path().join("broker.sock");
    let mut process = Command::new("/bin/sh")
        .args(["-c", "trap '' USR1; exec sleep 60"])
        .spawn()
        .unwrap();
    let server = Server::start_with_args(&[
        "--socket".into(),
        socket.display().to_string(),
        "--broker-pid".into(),
        process.id().to_string(),
    ])
    .await;
    let mut broker = FakeBroker::start(server.root.path(), &socket);
    let late = capture_action(&server, json!({"action":"stop"}), 408).await;
    assert_eq!(late["code"], "timeout");
    assert_eq!(
        capture_fields(&server).await,
        json!({"capture_state":"stop_requested","broker_connected":true,"capture_stopped":false,"capture_controls_available":true,"live_admission":"ready"})
    );
    capture_action(&server, json!({"action":"clear","confirm":true}), 409).await;
    let _ = process.kill();
    let _ = process.wait();
    broker.exit();
    assert_eq!(
        capture_action(&server, json!({"action":"stop"}), 200).await,
        json!({"ok":true,"capture_state":"stopped","capture_stopped":true,"broker_connected":false})
    );
}

/// A PID that was not running when this backend started cannot be
/// confirmed as the broker, so stop is refused while the broker runs.
#[cfg(unix)]
#[tokio::test]
async fn unconfirmed_broker_pid_is_not_signaled() {
    let root = tempfile::tempdir().unwrap();
    let socket = root.path().join("broker.sock");
    let server = Server::start_with_args(&[
        "--socket".into(),
        socket.display().to_string(),
        "--broker-pid".into(),
        i32::MAX.to_string(),
    ])
    .await;
    let _broker = FakeBroker::start(server.root.path(), &socket);
    let refused = capture_action(&server, json!({"action":"stop"}), 409).await;
    assert_eq!(refused["code"], "dependency_unavailable");
    assert_eq!(capture_fields(&server).await["capture_state"], "running");
}

/// Capture mode has one meaning: contradictory flags fail at startup, and
/// a backend without a broker never offers capture controls.
#[tokio::test]
async fn capture_mode_rejects_contradictory_flags() {
    for arguments in [
        &["--socket", "/nonexistent/broker.sock", "--demo-evidence"][..],
        &["--broker-pid", "12345"][..],
    ] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_origin-trace-backend"))
            .args(arguments)
            .args(["--port", "0"])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{arguments:?}");
    }
    for (arguments, mode) in [(&[][..], "idle"), (&["--demo-evidence"][..], "demo")] {
        let server =
            Server::start_with_args(&arguments.iter().map(|a| a.to_string()).collect::<Vec<_>>())
                .await;
        let health: Value = server.get("/api/health").await.json().await.unwrap();
        assert_eq!(health["capture_mode"], mode);
        assert_eq!(health["capture_state"], "not_live");
        let events: Value = server.get("/api/events").await.json().await.unwrap();
        assert_eq!(events["capture_controls_available"], false);
        assert_eq!(events["capture_state"], "not_live");
        let refused: Value = server
            .action("/api/capture/actions", json!({"action":"stop"}))
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(refused["code"], "idle_backend");
    }
}

origin_trace_backend::javascript_worker_test_entry!();

/// Stands in for the analysis worker: it answers an index request with the
/// index the test writes, and notes each request in `index-requests`.
#[cfg(unix)]
fn invocation_site_worker(directory: &Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let worker = directory.join("invocation-site-worker");
    std::fs::write(
        &worker,
        format!(
            "#!/bin/sh\nrequest=$(/bin/cat)\ncase \"$request\" in *'\"operation\":\"invocation_site_index\"'*) ;; *) exit 2;; esac\nprintf x >> '{0}/index-requests'\nexec /bin/cat '{0}/index.json'\n",
            directory.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700)).unwrap();
    worker
}

/// What the worker indexes in `source`: a function whose `(` is at each
/// anchor, the first bound to `window.hsw`.
fn invocation_site_index(source: &str, anchors: &[usize]) -> Value {
    let functions = anchors
        .iter()
        .enumerate()
        .map(|(index, &anchor)| {
            let bindings = if index == 0 {
                json!([{"global":true,"segments":["hsw"],"text":"window.hsw"}])
            } else {
                json!([])
            };
            json!({"kind":"function","anchor_byte":anchor,"start":anchor - 8,"end":anchor + 3,
                "definition_start":anchor - 8,"unsupported":null,"bindings":bindings})
        })
        .collect::<Vec<_>>();
    json!({"schema":"reb-invocation-site-index-v1","ok":true,"error":null,
        "source_bytes":source.len(),
        "index":{"source_bytes":source.len(),"functions":functions,"initializers":[]}})
}

#[cfg(unix)]
#[tokio::test]
async fn js_invocation_site_routes_keep_the_saved_set_exact_bounded_and_private() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let worker = invocation_site_worker(directory.path());
    let store = directory.path().join("app/js-invocation-sites-v1.json");
    let server = Server::start_with_args(&[
        "--deobfuscator".into(),
        worker.display().to_string(),
        "--js-invocation-site-store".into(),
        store.display().to_string(),
    ])
    .await;
    // One function past the 256 one capture can arm.
    let source = (0..257)
        .map(|index| format!("f{index}=function(a){{return a}};"))
        .collect::<String>();
    put_source_facts_artifact(&server, source.as_bytes(), "javascript");
    let anchors = source
        .match_indices('(')
        .map(|(offset, _)| offset)
        .collect::<Vec<_>>();
    std::fs::write(
        directory.path().join("index.json"),
        invocation_site_index(&source, &anchors).to_string(),
    )
    .unwrap();
    let set = |bytes: Vec<u8>| serde_json::from_slice::<Value>(&bytes).unwrap();
    let list = set(assert_contract_response(
        server.get("/api/js-invocation-sites").await,
        "get",
        "/api/js-invocation-sites",
        200,
    )
    .await);
    assert_eq!(
        (list["count"].as_u64(), list["limit"].as_u64()),
        (Some(0), Some(48_806_446))
    );
    assert_eq!(list["session"]["state"], "not_armed");
    assert!(
        list["next_capture"]
            .as_str()
            .unwrap()
            .contains("not the open page")
    );
    assert_eq!(
        server.get("/api/js-invocation-sites?x=1").await.status(),
        400
    );

    // Resolving saves nothing.
    let resolved = set(assert_contract_response(
        server
            .get("/api/js-invocation-sites/resolve?session_id=11&artifact_id=7&name=window.hsw")
            .await,
        "get",
        "/api/js-invocation-sites/resolve",
        200,
    )
    .await);
    assert_eq!(resolved["status"], "resolved", "{resolved}");
    assert_eq!(resolved["site"]["anchor_offset"], anchors[0]);
    assert_eq!(resolved["site"]["artifact_id"], "7");
    assert!(!store.exists());
    for (query, status) in [
        ("session_id=11&artifact_id=7", 400),
        ("session_id=11&artifact_id=7&name=hsw&byte_offset=2", 400),
        ("session_id=11&artifact_id=7&name=1x", 400),
        ("session_id=12&artifact_id=7&name=hsw", 404),
        ("session_id=11&artifact_id=7&name=hsw&extra=1", 400),
    ] {
        let response = server
            .get(&format!("/api/js-invocation-sites/resolve?{query}"))
            .await;
        assert_contract_response(response, "get", "/api/js-invocation-sites/resolve", status).await;
    }

    let action = |body: Value| server.action("/api/js-invocation-sites/actions", body);
    let added = set(assert_contract_response(
        action(json!({"action":"add","session_id":"11","artifact_id":"7","name":"window.hsw"}))
            .await,
        "post",
        "/api/js-invocation-sites/actions",
        200,
    )
    .await);
    assert_eq!(added["added"], true);
    assert_eq!(added["set"]["count"], 1);
    let entry = &added["set"]["sites"][0];
    assert_eq!(entry["label"], "window.hsw");
    assert_eq!(entry["source_url"], "https://example.test/source.js");
    assert_eq!(entry["session_id"], "11");
    assert_eq!(entry["retained"]["state"], "matches");
    // The saved script is found behind any number of newer artifacts, and a
    // newer version at its URL is named beside it.
    let manifest = server.root.path().join("artifacts/manifest.jsonl");
    let blob = |bytes: &[u8]| {
        let hash = hex::encode(Sha256::digest(bytes));
        server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
        (hash, bytes.len())
    };
    let filler = blob(b"other();");
    let version = blob(b"f0=function(a){return a+1};");
    let mut appended = String::new();
    for id in 8..=6_008u64 {
        let (url, (hash, size)) = if id == 6_008 {
            ("https://example.test/source.js".to_owned(), &version)
        } else {
            (format!("https://cdn.example.test/{id}.js"), &filler)
        };
        appended.push_str(&format!("{}\n", json!({
            "protocol_version":1,"artifact_id":id.to_string(),"session_id":"11","navigation_id":"13",
            "frame_id":"17","parent_artifact_id":"0","creator_event_id":"19",
            "execution_context_id":"23","capture_origin":"dynamic_javascript",
            "kind":"javascript","url":url,"mime_type":"text/javascript",
            "byte_size":size,"sha256":hash,"sensitive":false,
            "content_path":format!("blobs/{hash}.bin")})));
    }
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&manifest)
        .unwrap();
    std::io::Write::write_all(&mut file, appended.as_bytes()).unwrap();
    drop(file);
    let listed = set(assert_contract_response(
        server.get("/api/js-invocation-sites").await,
        "get",
        "/api/js-invocation-sites",
        200,
    )
    .await);
    let retained = &listed["sites"][0]["retained"];
    assert_eq!(retained["state"], "matches", "{retained}");
    assert_eq!(retained["other_version_artifact_id"], "6008", "{retained}");
    // The file is the browser's exact format, user-only, in a private folder.
    let text = std::fs::read_to_string(&store).unwrap();
    assert_eq!(
        text,
        format!(r#"{{"sites":[{}],"version":1}}"#, entry["site"])
    );
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&store), 0o600);
    assert_eq!(
        mode(
            &directory
                .path()
                .join("app/js-invocation-sites-v1.labels.json")
        ),
        0o600
    );
    assert_eq!(mode(store.parent().unwrap()), 0o700);

    let duplicate = action(
        json!({"action":"add","session_id":"11","artifact_id":"7","byte_offset":anchors[0]}),
    )
    .await;
    let bytes =
        assert_contract_response(duplicate, "post", "/api/js-invocation-sites/actions", 409).await;
    assert!(String::from_utf8_lossy(&bytes).contains("already saved"));
    for &anchor in &anchors[1..256] {
        let response = action(json!({"action":"add","session_id":"11","artifact_id":"7","byte_offset":anchor,"label":format!("f at {anchor}")})).await;
        assert_eq!(
            set(assert_contract_response(
                response,
                "post",
                "/api/js-invocation-sites/actions",
                200
            )
            .await)["added"],
            true
        );
    }
    // Past the old one-byte slot range: the set has no fixed count.
    let past = action(
        json!({"action":"add","session_id":"11","artifact_id":"7","byte_offset":anchors[256]}),
    )
    .await;
    let past =
        set(assert_contract_response(past, "post", "/api/js-invocation-sites/actions", 200).await);
    assert_eq!(
        (past["added"].clone(), past["set"]["count"].clone()),
        (json!(true), json!(257))
    );
    // A refused resolution saves nothing and returns its reason.
    let refused = set(assert_contract_response(
        action(json!({"action":"add","session_id":"11","artifact_id":"7","byte_offset":1})).await,
        "post",
        "/api/js-invocation-sites/actions",
        200,
    )
    .await);
    assert_eq!(
        (
            refused["added"].as_bool(),
            refused["resolution"]["reason"].as_str()
        ),
        (Some(false), Some("no_function"))
    );
    assert_eq!(refused["set"]["count"], 257);
    // Every query above was answered from one index of these bytes.
    assert_eq!(
        std::fs::read_to_string(directory.path().join("index-requests")).unwrap(),
        "x"
    );

    let sha = entry["site"]["source_sha256"].clone();
    let removed =
        action(json!({"action":"remove","source_sha256":sha,"anchor_offset":anchors[0]})).await;
    assert_eq!(
        set(
            assert_contract_response(removed, "post", "/api/js-invocation-sites/actions", 200)
                .await
        )["set"]["count"],
        256
    );
    let missing =
        action(json!({"action":"remove","source_sha256":sha,"anchor_offset":anchors[0]})).await;
    assert_contract_response(missing, "post", "/api/js-invocation-sites/actions", 404).await;
    let unconfirmed = action(json!({"action":"clear"})).await;
    assert_contract_response(unconfirmed, "post", "/api/js-invocation-sites/actions", 400).await;
    let cleared = set(assert_contract_response(
        action(json!({"action":"clear","confirm":true})).await,
        "post",
        "/api/js-invocation-sites/actions",
        200,
    )
    .await);
    assert_eq!(
        (
            cleared["cleared"].as_u64(),
            cleared["set"]["count"].as_u64()
        ),
        (Some(256), Some(0))
    );
    assert!(!store.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn js_invocation_site_set_reports_the_session_and_stale_script_versions() {
    let directory = tempfile::tempdir().unwrap();
    let store = directory.path().join("js-invocation-sites-v1.json");
    let saved_source = "window.hsw=function(aGh){return aGh};";
    let anchor = saved_source.find("(aGh").unwrap();
    let site = |artifact: &str| {
        let raw = saved_source.as_bytes();
        let units = saved_source
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<u8>>();
        format!(
            r#"{{"anchor_offset":{anchor},"artifact_id":"{artifact}","artifact_sha256":"{}","byte_offset":{anchor},"shape":"function-entry","source_length":{},"source_sha256":"{}"}}"#,
            hex::encode(Sha256::digest(raw)),
            units.len() / 2,
            hex::encode(Sha256::digest(&units))
        )
    };
    let file = format!(r#"{{"sites":[{}],"version":1}}"#, site("3"));
    std::fs::write(&store, &file).unwrap();
    std::fs::write(
        directory.path().join("js-invocation-sites-v1.labels.json"),
        json!({"version":1,"sites":[{"anchor_offset":anchor,"label":"window.hsw",
            "session_id":"2","source_sha256":serde_json::from_str::<Value>(&site("3")).unwrap()["source_sha256"],
            "source_url":"https://example.test/source.js"}]})
        .to_string(),
    )
    .unwrap();
    let armed = directory.path().join("armed.json");
    std::fs::write(&armed, &file).unwrap();
    for (state, digests, expected, expected_digests) in [
        (None, true, "armed", true),
        (
            Some("browser_unsupported"),
            true,
            "browser_unsupported",
            false,
        ),
    ] {
        let mut args = vec![
            "--js-invocation-site-store".to_owned(),
            store.display().to_string(),
            "--js-invocation-session-sites".into(),
            armed.display().to_string(),
        ];
        if let Some(state) = state {
            args.extend(["--js-invocation-session-state".into(), state.into()]);
        }
        if digests {
            args.push("--js-invocation-session-digests".into());
        }
        let server = Server::start_with_args(&args).await;
        // This session retained a newer version of the saved script's URL.
        put_source_facts_artifact(
            &server,
            b"window.hsw=function(aGh,v2){return aGh};",
            "javascript",
        );
        let list: Value = serde_json::from_slice(
            &assert_contract_response(
                server.get("/api/js-invocation-sites").await,
                "get",
                "/api/js-invocation-sites",
                200,
            )
            .await,
        )
        .unwrap();
        assert_eq!(list["session"]["state"], expected);
        assert_eq!(list["session"]["digests"], expected_digests);
        assert_eq!(list["session"]["count"], 1);
        assert_eq!(list["session"]["sites"][0]["label"], "window.hsw");
        let retained = &list["sites"][0]["retained"];
        assert_eq!(retained["state"], "other_version", "{list}");
        assert_eq!(retained["other_version_artifact_id"], "7");
    }
    // A site file the browser would refuse is reported, not silently used.
    std::fs::write(&store, "{\"sites\":[],\"version\":1}").unwrap();
    let server = Server::start_with_args(&[
        "--js-invocation-site-store".into(),
        store.display().to_string(),
    ])
    .await;
    assert_contract_response(
        server.get("/api/js-invocation-sites").await,
        "get",
        "/api/js-invocation-sites",
        500,
    )
    .await;
}

#[tokio::test]
async fn js_invocation_live_session_follows_the_saved_set_in_a_stable_slot_table() {
    let directory = tempfile::tempdir().unwrap();
    let store = directory.path().join("js-invocation-sites-v1.json");
    let source = "window.a=function(x){};window.b=function(y){};window.c=function(z){};";
    let units = source
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<u8>>();
    let site = |name: &str| {
        let anchor = source.find(&format!("({name})")).unwrap();
        format!(
            r#"{{"anchor_offset":{anchor},"artifact_id":"3","artifact_sha256":"{}","byte_offset":{anchor},"shape":"function-entry","source_length":{},"source_sha256":"{}"}}"#,
            hex::encode(Sha256::digest(source.as_bytes())),
            units.len() / 2,
            hex::encode(Sha256::digest(&units))
        )
    };
    let slot = |name: &str, armed: bool| {
        let entry = site(name);
        let at = entry.find(r#""artifact_id""#).unwrap();
        format!(r#"{}"armed":{armed},{}"#, &entry[..at], &entry[at..])
    };
    let v1 = |names: &[&str]| {
        format!(
            r#"{{"sites":[{}],"version":1}}"#,
            names
                .iter()
                .map(|name| site(name))
                .collect::<Vec<_>>()
                .join(",")
        )
    };
    let v2 = |slots: &[(&str, bool)]| {
        format!(
            r#"{{"sites":[{}],"version":2}}"#,
            slots
                .iter()
                .map(|(name, armed)| slot(name, *armed))
                .collect::<Vec<_>>()
                .join(",")
        )
    };
    std::fs::write(&store, v1(&["x", "y"])).unwrap();
    // The launcher's private copy and the generation file Brave polls.
    let armed = directory.path().join("armed.json");
    let generation = directory.path().join("generation");
    std::fs::write(&armed, v1(&["x", "y"])).unwrap();
    std::fs::write(&generation, "0\n").unwrap();
    let server = Server::start_with_args(&[
        "--js-invocation-site-store".into(),
        store.display().to_string(),
        "--js-invocation-session-sites".into(),
        armed.display().to_string(),
        "--js-invocation-session-generation".into(),
        generation.display().to_string(),
    ])
    .await;
    let list = || async {
        serde_json::from_slice::<Value>(
            &assert_contract_response(
                server.get("/api/js-invocation-sites").await,
                "get",
                "/api/js-invocation-sites",
                200,
            )
            .await,
        )
        .unwrap()
    };
    let published = || {
        (
            std::fs::read_to_string(&armed).unwrap(),
            std::fs::read_to_string(&generation).unwrap(),
        )
    };
    let slots = |set: &Value| {
        set["session"]["sites"]
            .as_array()
            .unwrap()
            .iter()
            .map(|slot| slot["armed"].as_bool().unwrap())
            .collect::<Vec<_>>()
    };
    // The saved set equals the startup table, so nothing is published.
    let first = list().await;
    assert_eq!(first["session"]["live"], true);
    assert_eq!(first["session"]["count"], 2);
    assert_eq!(first["session"]["revision"], 0);
    assert!(
        first["next_capture"]
            .as_str()
            .unwrap()
            .starts_with("This capture arms")
    );
    assert_eq!(published(), (v1(&["x", "y"]), "0\n".into()));

    // Removing disarms its slot in place; slot 1 keeps its site.
    let source_sha256 = first["sites"][1]["site"]["source_sha256"].clone();
    let anchor_y = first["sites"][1]["site"]["anchor_offset"].clone();
    let removed = serde_json::from_slice::<Value>(
        &assert_contract_response(
            server
                .action(
                    "/api/js-invocation-sites/actions",
                    json!({"action":"remove","source_sha256":source_sha256,"anchor_offset":anchor_y}),
                )
                .await,
            "post",
            "/api/js-invocation-sites/actions",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(slots(&removed["set"]), [true, false]);
    assert_eq!(removed["set"]["session"]["count"], 1);
    assert_eq!(removed["set"]["sites"][0]["armed_in_capture"], true);
    assert_eq!(
        published(),
        (v2(&[("x", true), ("y", false)]), "1\n".into())
    );

    // Another writer's change reaches the capture at the next listing: a new
    // site takes the next slot and a returning one its old slot.
    std::fs::write(&store, v1(&["z", "y"])).unwrap();
    let revised = list().await;
    assert_eq!(slots(&revised), [false, true, true]);
    assert_eq!(revised["session"]["revision"], 2);
    assert_eq!(
        published(),
        (v2(&[("x", false), ("y", true), ("z", true)]), "2\n".into())
    );
    // An unchanged set publishes nothing.
    list().await;
    assert_eq!(published().1, "2\n");

    // Clearing disarms every slot and keeps them.
    let cleared = serde_json::from_slice::<Value>(
        &assert_contract_response(
            server
                .action(
                    "/api/js-invocation-sites/actions",
                    json!({"action":"clear","confirm":true}),
                )
                .await,
            "post",
            "/api/js-invocation-sites/actions",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(slots(&cleared["set"]), [false, false, false]);
    assert_eq!(cleared["set"]["session"]["count"], 0);
    assert_eq!(
        published(),
        (
            v2(&[("x", false), ("y", false), ("z", false)]),
            "3\n".into()
        )
    );

    // A table that cannot be published is reported, the capture keeps the
    // table it has, and the next listing retries.
    std::fs::remove_file(&generation).unwrap();
    std::fs::create_dir(&generation).unwrap();
    std::fs::write(&store, v1(&["x"])).unwrap();
    let failed = list().await;
    assert!(
        failed["session"]["revision_error"]
            .as_str()
            .unwrap()
            .contains("could not follow"),
        "{failed}"
    );
    assert_eq!(slots(&failed), [false, false, false]);
    assert_eq!(failed["sites"][0]["armed_in_capture"], false);
    std::fs::remove_dir(&generation).unwrap();
    let recovered = list().await;
    assert_eq!(recovered["session"]["revision_error"], Value::Null);
    assert_eq!(slots(&recovered), [true, false, false]);
    assert_eq!(
        published(),
        (v2(&[("x", true), ("y", false), ("z", false)]), "4\n".into())
    );
    drop(server);

    // Without a generation file the capture keeps its startup sites.
    std::fs::write(&armed, v1(&["x"])).unwrap();
    let fixed = Server::start_with_args(&[
        "--js-invocation-site-store".into(),
        store.display().to_string(),
        "--js-invocation-session-sites".into(),
        armed.display().to_string(),
    ])
    .await;
    std::fs::write(&store, v1(&["y"])).unwrap();
    let kept = serde_json::from_slice::<Value>(
        &assert_contract_response(
            fixed.get("/api/js-invocation-sites").await,
            "get",
            "/api/js-invocation-sites",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(kept["session"]["live"], false);
    assert_eq!(kept["sites"][0]["armed_in_capture"], false);
    assert!(
        kept["next_capture"]
            .as_str()
            .unwrap()
            .starts_with("Tracking starts with the next capture")
    );
    assert_eq!(std::fs::read_to_string(&armed).unwrap(), v1(&["x"]));
}

#[tokio::test]
#[ignore = "requires REB_SOURCE_FACTS_TEST_WORKER pointing to the built Rust worker"]
async fn js_invocation_sites_real_worker_resolves_names_and_positions() {
    let worker =
        std::env::var("REB_SOURCE_FACTS_TEST_WORKER").expect("Set the built Rust worker path");
    assert!(Path::new(&worker).is_file(), "Build the Rust worker first");
    let directory = tempfile::tempdir().unwrap();
    let store = directory.path().join("js-invocation-sites-v1.json");
    let server = Server::start_with_args(&[
        "--deobfuscator".into(),
        worker,
        "--js-invocation-site-store".into(),
        store.display().to_string(),
    ])
    .await;
    // Decoys in a string, a template and a comment never match the name.
    let source = "\u{feff}var s='window.hsw=function(a){}';`window.hsw=function(b){}`;/* window.hsw=function(c){} */\n\
                  (function(){window.hsw=function(aGh,jR,qN){if(0===aGh)return Mk().then(function(){return awb(jR)});return x=>x}})();\n\
                  o.dup=function(d){};if(z){o.dup=function(e){}}";
    let bytes = source.as_bytes();
    put_source_facts_artifact(&server, bytes, "javascript");
    let resolve = |query: String| {
        let server = &server;
        async move {
            let response = server
                .get(&format!(
                    "/api/js-invocation-sites/resolve?session_id=11&artifact_id=7&{query}"
                ))
                .await;
            serde_json::from_slice::<Value>(
                &assert_contract_response(response, "get", "/api/js-invocation-sites/resolve", 200)
                    .await,
            )
            .unwrap()
        }
    };
    let anchor = source.find("(aGh").unwrap();
    for name in ["window.hsw", "hsw", "self.hsw", "globalThis.hsw"] {
        let named = resolve(format!("name={name}")).await;
        assert_eq!(named["status"], "resolved", "{name}: {named}");
        assert_eq!(named["function"]["byte_offset"], anchor);
        assert_eq!(named["function"]["line"], 2);
    }
    let named = resolve("name=window.hsw".into()).await;
    // The site equals what the Python tool writes for the same bytes and `(`.
    let path = directory.path().join("glue.js");
    std::fs::write(&path, bytes).unwrap();
    let output = Command::new("python3")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/native-js-invocation-site.py"))
        .arg(format!("{}:7:{anchor}", path.display()))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!(r#"{{"sites":[{}],"version":1}}"#, named["site"])
    );
    let several = resolve("name=o.dup".into()).await;
    assert_eq!(
        (several["status"].as_str(), several["reason"].as_str()),
        (Some("refused"), Some("ambiguous"))
    );
    assert_eq!(several["candidate_count"], 2);
    assert!(
        several["candidates"][1]["context"]
            .as_str()
            .unwrap()
            .contains("o.dup=function(e)")
    );
    let none = resolve("name=window.dup".into()).await;
    assert_eq!(none["reason"], "no_match");
    assert_eq!(
        (
            none["candidate_relation"].as_str(),
            none["candidate_count"].as_u64()
        ),
        (Some("same_final_name"), Some(2))
    );
    let inner = resolve(format!("byte_offset={}", source.find("awb").unwrap())).await;
    assert_eq!(
        inner["function"]["byte_offset"],
        source.find("(){return awb").unwrap()
    );
    let head = resolve(format!(
        "byte_offset={}",
        source.find("window.hsw=function(aGh").unwrap()
    ))
    .await;
    assert_eq!(head["function"]["byte_offset"], anchor);
    let arrow = resolve(format!("byte_offset={}", source.find("x=>x").unwrap())).await;
    assert_eq!(arrow["reason"], "unsupported_function");
    assert!(
        arrow["message"]
            .as_str()
            .unwrap()
            .contains("bare parameter")
    );
    let top = resolve(format!("byte_offset={}", source.find("var s").unwrap())).await;
    assert_eq!(top["reason"], "no_function");
    let added: Value = serde_json::from_slice(
        &assert_contract_response(
            server
                .action(
                    "/api/js-invocation-sites/actions",
                    json!({"action":"add","session_id":"11","artifact_id":"7","name":"window.hsw"}),
                )
                .await,
            "post",
            "/api/js-invocation-sites/actions",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(added["added"], true);
    assert_eq!(
        std::fs::read_to_string(&store).unwrap(),
        format!(r#"{{"sites":[{}],"version":1}}"#, named["site"])
    );
}

/// Twenty thousand requests outnumber the 5,000-event network window four to
/// one. The request index still counts, filters, pages and locates each one,
/// and get_events reads any row's records from its first offset.
/// Capture keeps up to 256 frames per task segment; the contract must allow it.
#[test]
fn request_stack_contract_admits_a_full_256_frame_task_segment() {
    let spec: Value =
        serde_json::from_str(include_str!("../../../../protocol/openapi.json")).unwrap();
    let frame = json!({"index": 0, "kind": "javascript", "async": false, "script_id": 1, "position": 1,
        "resolution": {"status": "unresolved", "reason": "script_identity_missing"}});
    let stack = |frames: usize, recorded: usize| {
        json!({"status": "recorded", "request": {"process_id": 1, "request_id": "2"},
            "task_segments": [{"index": 0, "kind": "set_timeout", "state": "captured",
                "recorded": recorded, "bounded": true, "digest": null,
                "frames_retained": true, "frames": vec![frame.clone(); frames]}]})
    };
    let schema = json!({"$ref": "#/components/schemas/RequestStack"});
    assert_schema(&spec, &schema, &stack(256, 256), "256-frame segment");
    let validator = jsonschema::validator_for(&json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$ref": "#/checked",
        "checked": schema,
        "components": spec["components"],
    }))
    .unwrap();
    assert!(
        !validator.is_valid(&stack(257, 256)),
        "257 frames stays out of contract"
    );
    assert!(
        !validator.is_valid(&stack(256, 257)),
        "257 recorded stays out of contract"
    );
}

#[tokio::test]
async fn request_detail_routes_report_what_their_read_covered() {
    let server = Server::start().await;
    let spec = specification();
    let event = |sequence: u64, request: u64, kind: &str, parent: u64, payload: &[u8]| {
        json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "monotonic_time_ns":(1000 * sequence).to_string(),"navigation_id":"0","frame_id":"9","artifact_id":"0",
            "parent_event_id":parent.to_string(),"request_id":request.to_string(),"process_id":7,"thread_id":1,"tab_id":1,
            "category":"network","type":kind,"flags":0,"status_code":0,"error_code":0,"encoded_data_length":"0",
            "decoded_body_length":"0","resource_type":0,"initiator_process_id":0,"initiator_request_id":0,
            "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),"payload_truncated":false})
    };
    let mut headers = vec![0u8; 128];
    headers[0] = 1;
    headers[2] = 128;
    headers[4] = 2;
    headers[5] = 3;
    headers[48] = 1;
    let events = vec![
        event(1, 17, "request_started", 0, b""),
        event(2, 17, "request_headers", 1, &headers),
        event(3, 18, "request_started", 0, b""),
    ];
    let mut store = jsonl(&events);
    store.extend_from_slice(b"{\"protocol_version\":3,\"session\n");
    server.file("events.jsonl", &store);
    let read = async |path: &str, schema: &str| {
        let document: Value = server.get(path).await.json().await.unwrap();
        assert_schema(
            &spec,
            &json!({"$ref": format!("#/components/schemas/{schema}")}),
            &document,
            path,
        );
        document
    };

    // A read folds the request index for a bounded slice first. On a loaded
    // machine opening the index can spend that slice, and until the index
    // places this request the read scans the whole small store and says so.
    let mut answers = 0;
    let indexed = loop {
        let indexed = read(
            "/api/request-headers?session_id=1&request_id=17",
            "RequestHeaders",
        )
        .await;
        if indexed["coverage"]["scope"] == "request_range" {
            break indexed;
        }
        assert_eq!(indexed["coverage"]["scope"], "store", "{indexed}");
        assert_eq!(indexed["coverage"]["complete"], true, "{indexed}");
        assert_eq!(indexed["coverage"]["malformed_lines"], 1, "{indexed}");
        answers += 1;
        assert!(
            answers < 240,
            "the request index never placed request 17: {indexed}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    assert_eq!(indexed["coverage"]["complete"], true);
    assert_eq!(indexed["hops"][0]["request"][0]["state"], "empty");
    // A damaged line past the request's bytes is outside this read.
    assert_eq!(indexed["coverage"]["malformed_lines"], 0);

    // A filtered read keeps going past the damaged line and says it did, so
    // Traffic and the agent recipe still read this request's records.
    let filtered = read(
        "/api/events?session_id=1&request_id=17&category=network",
        "Events",
    )
    .await;
    assert_eq!(filtered["count"], 2, "{filtered}");
    assert_eq!(filtered["query"]["malformed_lines"], 1, "{filtered}");

    // No row names this request, and the whole small store was read.
    let unknown = read(
        "/api/request-cookies?session_id=1&request_id=99",
        "RequestCookies",
    )
    .await;
    assert_eq!(unknown["coverage"]["scope"], "store", "{unknown}");
    assert_eq!(unknown["coverage"]["complete"], true);
    assert_eq!(unknown["coverage"]["malformed_lines"], 1);

    let provenance = read(
        "/api/cookie-provenance?session_id=1&name=sid",
        "CookieProvenance",
    )
    .await;
    assert_eq!(provenance["coverage"]["scope"], "store", "{provenance}");

    let stack = read(
        "/api/request-stack?process_id=7&request_id=17",
        "RequestStack",
    )
    .await;
    assert_eq!(stack["status"], "not_recorded", "{stack}");
    assert_eq!(stack["coverage"]["scope"], "request_range");
}

/// The HAR export writes every hop of every selected row: a redirect keeps
/// its own entry pointing at the next hop, a failed request keeps an entry
/// with status 0, and header values come from the hop's verified block, with
/// credential values only when asked for.
#[tokio::test]
async fn request_har_exports_redirect_and_failed_hops_with_their_headers() {
    let server = Server::start().await;
    let event = |sequence: u64, request: u64, kind: &str, parent: u64, payload: &[u8]| {
        json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "monotonic_time_ns":(1_000_000 * sequence).to_string(),"navigation_id":"0","frame_id":"9","artifact_id":"0",
            "parent_event_id":parent.to_string(),"request_id":request.to_string(),"process_id":7,"thread_id":1,"tab_id":1,
            "category":"network","type":kind,"flags":0,"status_code":0,"error_code":0,"encoded_data_length":"0",
            "decoded_body_length":"0","resource_type":0,"initiator_process_id":0,"initiator_request_id":0,
            "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),"payload_truncated":false})
    };
    // A version 2 request_target: https, no port, the path and query whole.
    let target = |text: &[u8]| {
        let mut out = vec![0u8; 128];
        (out[0], out[2], out[8]) = (2, 128, 2);
        out[4..8].copy_from_slice(&(text.len() as u32).to_le_bytes());
        out[12..12 + text.len()].copy_from_slice(text);
        out
    };
    let block = b"Accept: */*\r\nAuthorization: Bearer har-SECRET\r\n";
    let mut headers = vec![0u8; 128];
    (headers[0], headers[2], headers[4], headers[5]) = (1, 128, 2, 1);
    headers[8..12].copy_from_slice(&2u32.to_le_bytes());
    headers[12..16].copy_from_slice(&(block.len() as u32).to_le_bytes());
    headers[48..80].copy_from_slice(&Sha256::digest(block));
    let mut sent = event(3, 17, "request_headers", 1, &headers);
    sent["artifact_id"] = json!("5");
    let mut redirected = event(4, 17, "request_redirected", 1, b"GET example.test");
    redirected["status_code"] = json!(302);
    let mut response = event(6, 17, "response_started", 4, b"GET example.test");
    response["status_code"] = json!(200);
    let mut failed = event(9, 18, "request_failed", 8, b"");
    failed["error_code"] = json!(-105);
    let events = vec![
        event(1, 17, "request_started", 0, b"GET example.test"),
        event(2, 17, "request_target", 1, &target(b"/start?x=1")),
        sent,
        redirected,
        event(5, 17, "request_target", 4, &target(b"/next")),
        response,
        event(7, 17, "request_completed", 6, b""),
        event(8, 18, "request_started", 0, b"POST unreachable.test"),
        failed,
    ];
    server.file("events.jsonl", &jsonl(&events));
    let hash = hex::encode(Sha256::digest(block));
    let artifact = json!({"protocol_version":1,"artifact_id":"5","session_id":"1","navigation_id":"0",
        "frame_id":"9","parent_artifact_id":"0","creator_event_id":"3","execution_context_id":"0",
        "capture_origin":"network_request","kind":"request_headers","url":"https://example.test/start",
        "mime_type":"text/plain","byte_size":block.len(),"sha256":hash,"sensitive":true,
        "content_path":format!("blobs/{hash}.bin")});
    server.file(&format!("artifacts/blobs/{hash}.bin"), block);
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    let route = "/api/requests/har";
    let read = async |query: &str| -> Value {
        let response = server.get(&format!("{route}?{query}")).await;
        assert_eq!(
            response.headers()["content-disposition"],
            "attachment; filename=\"origin-trace.har\""
        );
        let bytes = assert_contract_response(response, "get", route, 200).await;
        serde_json::from_slice(&bytes).unwrap()
    };
    // An export holds the rows the request index has folded, and a read folds
    // for a bounded slice first. On a loaded machine opening the index can
    // spend that slice, and the archive says its index is behind the store.
    let mut answers = 0;
    let har = loop {
        let har = read("").await;
        if har["log"]["_reb"]["index"]["complete"] == true {
            break har;
        }
        answers += 1;
        assert!(
            answers < 240,
            "the export never covered the store: {}",
            har["log"]["_reb"]
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    let log = &har["log"];
    assert_eq!(log["version"], "1.2");
    assert_eq!(log["_reb"]["complete"], true, "{log}");
    assert_eq!(log["_reb"]["rows"], 2);
    assert_eq!(log["_reb"]["entries"], 3);
    assert_eq!(
        log["_reb"]["outcomes"],
        json!({"redirect": 1, "complete": 1, "failed": 1})
    );
    let entries = log["entries"].as_array().unwrap();
    let (first, second, third) = (&entries[0], &entries[1], &entries[2]);
    assert_eq!(first["request"]["url"], "https://example.test/start?x=1");
    assert_eq!(
        first["request"]["queryString"],
        json!([{"name": "x", "value": "1"}])
    );
    assert_eq!(first["response"]["status"], 302);
    assert_eq!(
        first["response"]["redirectURL"],
        "https://example.test/next"
    );
    assert_eq!(first["_reb"]["outcome"], "redirect");
    assert_eq!(first["_reb"]["request_id"], "17");
    assert_eq!(first["_reb"]["url_complete"], true);
    assert_eq!(first["startedDateTime"], "1970-01-01T00:00:00.001Z");
    assert_eq!(first["time"], 3.0);
    assert_eq!(
        first["request"]["headers"],
        json!([{"name": "Accept", "value": "*/*"},
            {"name": "Authorization", "value": "", "_reb_withheld": true, "_reb_value_bytes": 17}])
    );
    assert_eq!(first["_reb"]["request_headers"]["source"], "network");
    assert_eq!(second["request"]["url"], "https://example.test/next");
    assert_eq!(second["response"]["status"], 200);
    assert_eq!(second["_reb"]["outcome"], "complete");
    assert_eq!(second["_reb"]["hop"], 1);
    assert_eq!(third["request"]["method"], "POST");
    assert_eq!(third["response"]["status"], 0);
    assert_eq!(third["_reb"]["outcome"], "failed");
    assert_eq!(third["_reb"]["error_code"], -105);
    assert_eq!(third["_reb"]["url_complete"], false);
    assert!(!har.to_string().contains("har-SECRET"));
    // Asked for, the same entry carries the captured credential value.
    let returned = read("credential_values=1").await;
    assert_eq!(
        returned["log"]["entries"][0]["request"]["headers"][1],
        json!({"name": "Authorization", "value": "Bearer har-SECRET"})
    );
    assert_eq!(returned["log"]["_reb"]["credential_values"], "returned");
    // The list's filters select the rows; a page is never one.
    let failed_only = read("failed=1").await;
    assert_eq!(failed_only["log"]["_reb"]["rows"], 1);
    assert_eq!(
        failed_only["log"]["entries"][0]["_reb"]["outcome"],
        "failed"
    );
    // Traffic's selection: the exact rows, in the order named.
    let ids = [&third, &first].map(|entry| entry["_reb"]["row_id"].as_str().unwrap().to_owned());
    let selected = read(&format!("rows={}", ids.join(","))).await;
    let selected = selected["log"]["entries"].as_array().unwrap();
    assert_eq!(selected.len(), 3);
    assert_eq!(selected[0]["_reb"]["outcome"], "failed");
    assert_eq!(selected[1]["_reb"]["hop"], 0);
    for (query, status) in [
        ("limit=1", 400),
        ("rows=nope", 404),
        ("rows=a&failed=1", 400),
    ] {
        assert_contract_response(
            server.get(&format!("{route}?{query}")).await,
            "get",
            route,
            status,
        )
        .await;
    }
}

/// The backend map reads every row through the HAR joins: a response block's
/// headers and remote address name Vercel, Next.js and Cloudflare, cookies
/// match by name, and no credential or whole header value comes back. A
/// second read of the unchanged session answers 304 to its tag.
#[tokio::test]
async fn backend_map_guesses_the_stack_from_headers_without_values() {
    let server = Server::start().await;
    let event = |sequence: u64, request: u64, kind: &str, parent: u64, payload: &[u8]| {
        json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "monotonic_time_ns":(1_000_000 * sequence).to_string(),"navigation_id":"0","frame_id":"9","artifact_id":"0",
            "parent_event_id":parent.to_string(),"request_id":request.to_string(),"process_id":7,"thread_id":1,"tab_id":1,
            "category":"network","type":kind,"flags":0,"status_code":0,"error_code":0,"encoded_data_length":"0",
            "decoded_body_length":"0","resource_type":0,"initiator_process_id":0,"initiator_request_id":0,
            "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),"payload_truncated":false})
    };
    let target = |text: &[u8]| {
        let mut out = vec![0u8; 128];
        (out[0], out[2], out[8]) = (2, 128, 2);
        out[4..8].copy_from_slice(&(text.len() as u32).to_le_bytes());
        out[12..12 + text.len()].copy_from_slice(text);
        out
    };
    let block: &[u8] = b"Server: Vercel\r\nX-Vercel-Id: iad1::sfo1::abcde-1732560000000-feedface\r\nX-Powered-By: Next.js\r\nCF-Ray: 8e1b2c3d4e5f6a7b-SJC\r\nSet-Cookie: __cf_bm=BM-SECRET; path=/\r\n";
    // A browser-source response block: status 200 from 104.16.1.1:443.
    let mut headers = vec![0u8; 128];
    (headers[0], headers[2], headers[4], headers[5], headers[7]) = (2, 128, 1, 1, 4);
    headers[8..12].copy_from_slice(&5u32.to_le_bytes());
    headers[12..16].copy_from_slice(&(block.len() as u32).to_le_bytes());
    headers[20..22].copy_from_slice(&200u16.to_le_bytes());
    headers[22..24].copy_from_slice(&443u16.to_le_bytes());
    headers[24..28].copy_from_slice(&[104, 16, 1, 1]);
    headers[48..80].copy_from_slice(&Sha256::digest(block));
    let mut received = event(4, 17, "response_headers", 1, &headers);
    received["artifact_id"] = json!("5");
    let mut response = event(3, 17, "response_started", 1, b"text/html; protocol=h2");
    response["status_code"] = json!(200);
    let mut api = event(
        7,
        18,
        "response_started",
        6,
        b"application/json; protocol=h2",
    );
    api["status_code"] = json!(200);
    let events = vec![
        event(1, 17, "request_started", 0, b"GET app.example.test"),
        event(2, 17, "request_target", 1, &target(b"/")),
        response,
        received,
        event(5, 17, "request_completed", 3, b""),
        event(6, 18, "request_started", 0, b"GET app.example.test"),
        event(
            8,
            18,
            "request_target",
            6,
            &target(b"/api/users/42?expand=1"),
        ),
        api,
        event(9, 18, "request_completed", 7, b""),
    ];
    server.file("events.jsonl", &jsonl(&events));
    let hash = hex::encode(Sha256::digest(block));
    let artifact = json!({"protocol_version":1,"artifact_id":"5","session_id":"1","navigation_id":"0",
        "frame_id":"9","parent_artifact_id":"0","creator_event_id":"4","execution_context_id":"0",
        "capture_origin":"network_request","kind":"response_headers","url":"https://app.example.test/",
        "mime_type":"text/plain","byte_size":block.len(),"sha256":hash,"sensitive":true,
        "content_path":format!("blobs/{hash}.bin")});
    server.file(&format!("artifacts/blobs/{hash}.bin"), block);
    // A script is kept as a source artifact, not a response body; the map
    // reads it once for bundle signals. One on an unmapped host is not read.
    let script: &[u8] = b"window.next={version:\"14.2.3\",appDir:!0};";
    let script_hash = hex::encode(Sha256::digest(script));
    let other: &[u8] = b"window.next={version:\"9.9.9\"};";
    let other_hash = hex::encode(Sha256::digest(other));
    let script_artifact = |id: &str, host: &str, hash: &str, bytes: &[u8]| {
        json!({"protocol_version":1,"artifact_id":id,
        "session_id":"1","navigation_id":"0","frame_id":"9","parent_artifact_id":"0","creator_event_id":"3",
        "execution_context_id":"0","capture_origin":"network_response","kind":"javascript",
        "url":format!("https://{host}/_next/static/chunks/main.js"),"mime_type":"application/javascript",
        "byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")})
    };
    server.file(&format!("artifacts/blobs/{script_hash}.bin"), script);
    server.file(&format!("artifacts/blobs/{other_hash}.bin"), other);
    server.file(
        "artifacts/manifest.jsonl",
        format!(
            "{artifact}\n{}\n{}\n",
            script_artifact("6", "app.example.test", &script_hash, script),
            script_artifact("7", "elsewhere.test", &other_hash, other)
        )
        .as_bytes(),
    );
    let route = "/api/backend-map";
    let mut answers = 0;
    let (map, tag) = loop {
        let response = server.get(route).await;
        if response.status() != 200 {
            panic!("{}: {}", response.status(), response.text().await.unwrap());
        }
        let tag = response.headers()["etag"].to_str().unwrap().to_owned();
        let bytes = assert_contract_response(response, "get", route, 200).await;
        let map: Value = serde_json::from_slice(&bytes).unwrap();
        if map["coverage"]["complete"] == true && map["coverage"]["rows"] == 2 {
            break (map, tag);
        }
        answers += 1;
        assert!(
            answers < 240,
            "the map never covered the store: {}",
            map["coverage"]
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    let text = map.to_string();
    assert!(!text.contains("BM-SECRET"), "{text}");
    assert!(!text.contains("1732560000000"), "{text}");
    assert_eq!(map["format"], "reb-backend-map-v1");
    assert_eq!(map["network_requests"], 0);
    let find = |id: &str| {
        map["technologies"]
            .as_array()
            .unwrap()
            .iter()
            .find(|technology| technology["id"] == id)
            .cloned()
            .unwrap_or_else(|| panic!("no {id}: {text}"))
    };
    let vercel = find("vercel");
    assert_eq!(vercel["confidence"], 100);
    assert_eq!(vercel["details"]["edge_region"][0]["value"], "iad1");
    let header = &vercel["signals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|signal| signal["signal_id"] == "vercel.x-vercel-id")
        .unwrap()["hosts"][0];
    assert_eq!(header["first"]["header"], "X-Vercel-Id");
    assert_eq!(header["party"], "first_party");
    assert_eq!(find("nextjs")["basis"], "direct");
    assert_eq!(
        find("nextjs")["details"]["version"],
        json!([{"value": "14.2.3", "count": 1}])
    );
    assert_eq!(map["coverage"]["scripts_read"], 1);
    assert_eq!(find("react")["basis"], "implied");
    let cloudflare = find("cloudflare");
    assert_eq!(cloudflare["details"]["pop"][0]["value"], "SJC");
    assert!(
        cloudflare["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|signal| signal["on"] == "remote_address")
    );
    assert!(
        cloudflare["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|signal| signal["on"] == "cookie")
    );
    let host = &map["hosts"][0];
    assert_eq!(host["host"], "app.example.test");
    assert_eq!(host["role"], "document");
    assert_eq!(
        host["addresses"][0],
        json!({"address": "104.16.1.1", "count": 1, "ranges": ["cloudflare"]})
    );
    let routes = host["routes"].as_array().unwrap();
    let users = routes
        .iter()
        .find(|route| route["template"] == "/api/users/{int}")
        .unwrap();
    assert_eq!(users["query_keys"], json!(["expand"]));
    assert_eq!(users["api_style"], "json");
    assert_eq!(map["coverage"]["entries_with_response_headers"], 1);
    assert_eq!(map["coverage"]["credential_values_dropped"], 1);

    let unchanged = server
        .client
        .get(format!("{}{route}", server.url))
        .header("if-none-match", &tag)
        .send()
        .await
        .unwrap();
    assert_eq!(unchanged.status(), 304);
    let refused = server.get(&format!("{route}?credential_values=1")).await;
    assert_contract_response(refused, "get", route, 400).await;
}

/// A cookie spans the session: the response that set it, a script write and
/// the request that sent it are all listed with 6,000 records between them,
/// found through the request index, and a write of another name stays out.
#[tokio::test]
async fn cookie_provenance_reads_every_list_and_script_call_of_the_session() {
    let server = Server::start().await;
    let spec = specification();
    let write = |name: &[u8], value: &[u8]| {
        let mut out = vec![0u8; 128];
        (out[0], out[2], out[4], out[8]) = (1, 128, 1, 1);
        out[12..16].copy_from_slice(&(name.len() as u32).to_le_bytes());
        out[16..20].copy_from_slice(&(value.len() as u32).to_le_bytes());
        out[20..24].copy_from_slice(&((name.len() + value.len() + 1) as u32).to_le_bytes());
        out[72..104].copy_from_slice(&Sha256::digest(value));
        out[104..104 + name.len()].copy_from_slice(name);
        out
    };
    // One included cookie, as protocol/native-network-v3.md lays a list out.
    let list = |sent: bool, name: &[u8], value: &[u8]| {
        let mut out = b"RBCK".to_vec();
        out.extend_from_slice(&[1, 0, if sent { 1 } else { 2 }, 0]);
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        let strings: [&[u8]; 6] = [name, value, b".a.test", b"/", b"", b""];
        let mut fixed = [0u8; 64];
        fixed[16..24].copy_from_slice(&1_700_000_000_000i64.to_le_bytes());
        (fixed[24], fixed[25], fixed[26], fixed[27], fixed[28]) = (1, 3, 2, 2, 2);
        fixed[32..36].copy_from_slice(&443i32.to_le_bytes());
        for (index, string) in strings.iter().enumerate() {
            fixed[36 + 4 * index..40 + 4 * index]
                .copy_from_slice(&(string.len() as u32).to_le_bytes());
        }
        out.extend_from_slice(&fixed);
        for string in strings {
            out.extend_from_slice(string);
        }
        out
    };
    let list_record = |sent: bool, bytes: &[u8]| {
        let mut out = vec![0u8; 128];
        (out[0], out[2], out[4], out[5]) = (1, 128, if sent { 1 } else { 2 }, 1);
        out[8..12].copy_from_slice(&1u32.to_le_bytes());
        out[16..20].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        out[32..64].copy_from_slice(&Sha256::digest(bytes));
        out
    };
    let artifacts = server.root.path().join("artifacts");
    std::fs::create_dir_all(artifacts.join("blobs")).unwrap();
    let mut events = Vec::new();
    let mut manifest = Vec::new();
    let push = |events: &mut Vec<Value>,
                kind: &str,
                request: u64,
                parent: u64,
                artifact: &str,
                payload: &[u8]| {
        let sequence = events.len() as u64 + 1;
        events.push(json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "monotonic_time_ns":(1000 * sequence).to_string(),"navigation_id":"0","frame_id":"9","artifact_id":artifact,
            "parent_event_id":parent.to_string(),"request_id":request.to_string(),"process_id":7,"thread_id":1,"tab_id":1,
            "category":"network","type":kind,"flags":0,"status_code":0,"error_code":0,"encoded_data_length":"0",
            "decoded_body_length":"0","resource_type":0,"initiator_process_id":0,"initiator_request_id":0,
            "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),"payload_truncated":false}));
        sequence
    };
    // A request that sets or sends sid=value-1, with its list as artifact `id`.
    let cookie_list = |events: &mut Vec<Value>,
                       manifest: &mut Vec<Value>,
                       request: u64,
                       id: &str,
                       sent: bool| {
        let start = push(events, "request_started", request, 0, "0", b"GET a.test");
        let bytes = list(sent, b"sid", b"value-1");
        let hash = hex::encode(Sha256::digest(&bytes));
        std::fs::write(artifacts.join(format!("blobs/{hash}.bin")), &bytes).unwrap();
        let creator = push(
            events,
            "cookie_list",
            request,
            start,
            id,
            &list_record(sent, &bytes),
        );
        manifest.push(json!({"protocol_version":1,"artifact_id":id,"session_id":"1","navigation_id":"0",
            "frame_id":"9","parent_artifact_id":"0","creator_event_id":creator.to_string(),
            "execution_context_id":"0","capture_origin":"network_request","kind":"cookie_list",
            "url":"https://a.test/","mime_type":"application/x-reb-cookie-list","byte_size":bytes.len(),
            "sha256":hash,"sensitive":true,"content_path":format!("blobs/{hash}.bin")}));
    };
    cookie_list(&mut events, &mut manifest, 1, "1", false);
    push(
        &mut events,
        "script_cookie",
        0,
        0,
        "0",
        &write(b"sid", b"1"),
    );
    push(
        &mut events,
        "script_cookie",
        0,
        0,
        "0",
        &write(b"other", b"2"),
    );
    for request in 2..=6_001u64 {
        push(
            &mut events,
            "request_started",
            request,
            0,
            "0",
            b"GET a.test",
        );
    }
    cookie_list(&mut events, &mut manifest, 6_002, "2", true);
    server.file("artifacts/manifest.jsonl", &jsonl(&manifest));
    server.file("events.jsonl", &jsonl(&events));
    // The request index folds a long store in steps; until it reaches the
    // end an answer says it covered a bounded range, not the store.
    let mut answers = 0;
    let document: Value = loop {
        let document: Value = server
            .get("/api/cookie-provenance?session_id=1&name=sid")
            .await
            .json()
            .await
            .unwrap();
        assert_schema(
            &spec,
            &json!({"$ref": "#/components/schemas/CookieProvenance"}),
            &document,
            "provenance",
        );
        if document["coverage"]["complete"] == true {
            break document;
        }
        assert_eq!(document["coverage"]["scope"], "bounded_range", "{document}");
        answers += 1;
        assert!(
            answers < 240,
            "provenance never covered the store: {document}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    assert_eq!(document["coverage"]["scope"], "store", "{document}");
    assert_eq!(document["coverage"]["complete"], true);
    assert_eq!(document["coverage"]["limited"], false);
    let set_by = document["set_by"].as_array().unwrap();
    assert_eq!(set_by.len(), 1, "{document}");
    assert_eq!(set_by[0]["request_id"], "1");
    assert_eq!(set_by[0]["sequence_number"], "2");
    assert_eq!(
        (&set_by[0]["value_withheld"], &set_by[0]["value_bytes"]),
        (&json!(true), &json!(7))
    );
    let sent_with = document["sent_with"].as_array().unwrap();
    assert_eq!(sent_with.len(), 1, "{document}");
    assert_eq!(sent_with[0]["request_id"], "6002");
    let script = document["script"].as_array().unwrap();
    assert_eq!(script.len(), 1, "{document}");
    assert_eq!(script[0]["api"], "document.cookie set");
    assert_eq!(script[0]["sequence_number"], "3");
    assert_eq!(
        (&document["lists_read"], &document["lists_unread"]),
        (&json!(2), &json!(0))
    );
    assert_eq!(
        document["script_coverage"],
        json!({"complete": true, "located_outside_window": 0, "unreadable": 0})
    );
    assert!(!document.to_string().contains("value-1"));
}

#[tokio::test]
async fn request_index_reaches_every_request_of_a_large_session() {
    let server = Server::start().await;
    let mut lines = String::new();
    let mut sequence = 0u64;
    let mut push = |request: u64, kind: &str, payload: &str, extra: Value| {
        sequence += 1;
        let mut event = json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "monotonic_time_ns":(1000 * sequence).to_string(),"navigation_id":"0","frame_id":"9","artifact_id":"0",
            "parent_event_id":"0","request_id":request.to_string(),"process_id":7,"thread_id":1,"tab_id":1 + request % 4,
            "category":"network","type":kind,"flags":0,"status_code":0,"error_code":0,"encoded_data_length":"0",
            "decoded_body_length":"0","resource_type":11,"initiator_process_id":0,"initiator_request_id":0,
            "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),"payload_truncated":false});
        for (key, value) in extra.as_object().unwrap() {
            event[key] = value.clone();
        }
        lines.push_str(&event.to_string());
        lines.push('\n');
    };
    for request in 1..=20_000u64 {
        push(
            request,
            "request_started",
            &format!("GET host{}.example.test", request % 10),
            json!({}),
        );
        push(
            request,
            "request_completed",
            "completed",
            json!({"status_code": if request % 100 == 0 { 500 } else { 200 }}),
        );
    }
    server.file("events.jsonl", lines.as_bytes());
    let window: Value = server
        .get("/api/events?limit=5000")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        window["network_events"].as_array().unwrap().len(),
        5000,
        "the polling window still holds 2,500 requests"
    );
    let first = server.get("/api/requests?limit=500").await;
    let etag = first.headers().get("etag").unwrap().clone();
    let first: Value = first.json().await.unwrap();
    assert_eq!(
        (first["total"].as_u64(), first["matching"].as_u64()),
        (Some(20_000), Some(20_000))
    );
    assert_eq!(first["index"]["complete"], true);
    assert_eq!(first["facets"]["tabs"].as_array().unwrap().len(), 4);
    assert!(
        server
            .root
            .path()
            .join("events.jsonl.requests-v2")
            .is_file(),
        "the index is kept beside the store"
    );
    let unchanged = server
        .client
        .get(format!("{}/api/requests?limit=500", server.url))
        .header("if-none-match", etag)
        .send()
        .await
        .unwrap();
    assert_eq!(unchanged.status(), 304);
    let last: Value = server
        .get("/api/requests?limit=500&offset=19500")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        (last["returned"].as_u64(), &last["next_offset"]),
        (Some(500), &Value::Null)
    );
    assert_eq!(last["requests"][499]["ordinal"], 19_999);
    let oldest = &first["requests"][0];
    let id = url::form_urlencoded::byte_serialize(oldest["id"].as_str().unwrap().as_bytes())
        .collect::<String>();
    let located: Value = server
        .get(&format!("/api/requests?order=desc&limit=1&locate={id}"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(located["located"][oldest["id"].as_str().unwrap()], 19_999);
    let failed: Value = server
        .get("/api/requests?q=500&tab_id=1&limit=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        failed["matching"],
        (1..=20_000u64)
            .filter(|r| r % 100 == 0 && r % 4 == 0)
            .count()
    );
    let member = &oldest["members"][0];
    let detail: Value = server
        .get(&format!(
            "/api/events?session_id=1&process_id=7&request_id={}&category=network&after={}&limit={}",
            member["request_id"].as_str().unwrap(),
            oldest["first_offset"].as_str().unwrap(),
            member["records"]
        ))
        .await
        .json()
        .await
        .unwrap();
    let types = detail["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["type"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        types,
        ["request_started", "request_completed"],
        "the oldest request is read from its own offset"
    );
}

/// A private backend started with `--owner-pid` stops, and retires its
/// endpoint, once the process that started it is gone.
#[cfg(unix)]
#[test]
fn owned_backend_stops_when_its_owner_exits() {
    let root = tempfile::tempdir().unwrap();
    let endpoint = root.path().join("endpoint");
    let output = Command::new("/bin/sh")
        .arg("-c")
        .arg(
            r#"backend="$1"; shift
"$backend" --owner-pid $$ "$@" >/dev/null 2>&1 &
pid=$!
i=0; while [ ! -s "$ENDPOINT" ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i + 1)); done
[ -s "$ENDPOINT" ] && echo "$pid""#,
        )
        .arg("sh")
        .arg(env!("CARGO_BIN_EXE_origin-trace-backend"))
        .args(["--port", "0", "--endpoint-file"])
        .arg(&endpoint)
        .arg("--store")
        .arg(root.path().join("events.jsonl"))
        .arg("--artifacts")
        .arg(root.path().join("artifacts"))
        .arg("--api-collection")
        .arg(root.path().join("collection.json"))
        .arg("--local-analyst")
        .arg(root.path().join("analyst.json"))
        .env("ENDPOINT", &endpoint)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "the owned backend published no endpoint"
    );
    let pid: i32 = String::from_utf8(output.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while unsafe { libc::kill(pid, 0) } == 0 {
        assert!(
            Instant::now() < deadline,
            "the owned backend outlived its owner"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!endpoint.exists(), "the endpoint is retired on the way out");
}
#[tokio::test]
async fn artifact_text_pages_search_and_wasm_row_windows_follow_the_contract() {
    let server = Server::start().await;
    // A script whose multi-byte characters straddle page boundaries, a body,
    // and a Wasm module, each verified against its manifest digest.
    let script = format!("{}é\nconst Token = 'token';\n// TOKEN\n", "a".repeat(9));
    let body = b"{\"token\":\"abc\"}\x01\x02".to_vec();
    let module = wat::parse_str(
        "(module (func (export \"f\") (result i32) i32.const 1 i32.const 2 i32.add))",
    )
    .unwrap();
    let mut manifest = String::new();
    for (id, kind, bytes) in [
        ("1", "javascript", script.as_bytes().to_vec()),
        ("2", "request_body", body.clone()),
        ("3", "wasm", module.clone()),
        // Header blocks hold credential values, withheld unless asked for.
        (
            "6",
            "request_headers",
            b"cookie: sid=token-SECRET-COOKIE\r\n".to_vec(),
        ),
    ] {
        let hash = hex::encode(Sha256::digest(&bytes));
        let record = json!({"protocol_version":1,"artifact_id":id,"session_id":"4","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":kind,"url":format!("https://example.test/{id}"),"mime_type":"text/plain","byte_size":bytes.len(),"sha256":hash,"sensitive":kind == "request_body" || kind == "request_headers","content_path":format!("blobs/{hash}.bin")});
        let mut record = record;
        if kind == "request_body" || kind == "request_headers" {
            // One browser network record creates a body (native-network-v2.md).
            record["capture_origin"] = json!("network_request");
            record["execution_context_id"] = json!("0");
            record["creator_event_id"] = json!("5");
        }
        manifest.push_str(&format!("{record}\n"));
        server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    }
    server.file("artifacts/manifest.jsonl", manifest.as_bytes());
    let text = |query: &'static str| {
        let server = &server;
        async move {
            let response = server.get(&format!("/api/artifacts/1/text?{query}")).await;
            assert_contract_response(response, "get", "/api/artifacts/{artifact_id}/text", 200)
                .await
        }
    };
    let whole: Value = serde_json::from_slice(&text("").await).unwrap();
    assert_eq!(whole["text"], script);
    assert_eq!(whole["complete"], true);
    assert!(whole["next_offset"].is_null());
    assert_eq!(whole["artifact"]["kind"], "javascript");
    // Ten bytes end inside "é": the page finishes the character, and the next
    // page starts after it, so no byte is shown twice or lost.
    let first: Value = serde_json::from_slice(&text("length=10").await).unwrap();
    assert_eq!(first["text"], format!("{}é", "a".repeat(9)));
    assert_eq!(first["next_offset"], 11);
    assert_eq!(first["complete"], false);
    let inside: Value = serde_json::from_slice(&text("offset=10&length=4").await).unwrap();
    assert_eq!(
        inside["offset"], 11,
        "a page that starts inside a character begins at the next"
    );
    assert_eq!(inside["text"], "\ncon");
    let hexed: Value = serde_json::from_slice(&text("encoding=hex&length=2").await).unwrap();
    assert_eq!(
        (hexed["text"].as_str(), hexed["length"].as_u64()),
        (Some("6161"), Some(2))
    );
    let encoded: Value = serde_json::from_slice(&text("encoding=base64&length=3").await).unwrap();
    assert_eq!(encoded["text"], "YWFh");
    let end: Value = serde_json::from_slice(&text("offset=36").await).unwrap();
    assert!(end["next_offset"].is_null());
    for query in [
        "encoding=utf16",
        "offset=999",
        "length=0",
        "unknown=1",
        "offset=1&offset=2",
    ] {
        assert_contract_response(
            server.get(&format!("/api/artifacts/1/text?{query}")).await,
            "get",
            "/api/artifacts/{artifact_id}/text",
            400,
        )
        .await;
    }
    assert_contract_response(
        server.get("/api/artifacts/9/text").await,
        "get",
        "/api/artifacts/{artifact_id}/text",
        404,
    )
    .await;
    let refused = server.get("/api/artifacts/6/text").await;
    let refused =
        assert_contract_response(refused, "get", "/api/artifacts/{artifact_id}/text", 400).await;
    let refused = String::from_utf8_lossy(&refused);
    assert!(
        refused.contains("get_request_headers") && !refused.contains("SECRET-COOKIE"),
        "{refused}"
    );
    // Asked for, as reb-api mcp asks only with --allow-content, it reads as text.
    let asked: Value = serde_json::from_slice(
        &assert_contract_response(
            server
                .get("/api/artifacts/6/text?credential_values=1")
                .await,
            "get",
            "/api/artifacts/{artifact_id}/text",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(asked["text"], "cookie: sid=token-SECRET-COOKIE\r\n");
    let binary: Value = serde_json::from_slice(
        &assert_contract_response(
            server.get("/api/artifacts/2/text").await,
            "get",
            "/api/artifacts/{artifact_id}/text",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(binary["text"], "{\"token\":\"abc\"}\u{1}\u{2}");

    let search = |query: &'static str| {
        let server = &server;
        async move {
            let response = server.get(&format!("/api/artifacts/search?{query}")).await;
            let bytes =
                assert_contract_response(response, "get", "/api/artifacts/search", 200).await;
            serde_json::from_slice::<Value>(&bytes).unwrap()
        }
    };
    let folded = search("q=token&kind=javascript").await;
    let found = folded["matches"].as_array().unwrap();
    assert_eq!(found.len(), 3, "case folds by default");
    assert_eq!(folded["format"], "reb-artifact-search-v2");
    assert_eq!(
        (
            folded["total_matches"].as_u64(),
            folded["files_with_matches"].as_u64()
        ),
        (Some(3), Some(1))
    );
    assert_eq!(
        folded["files"],
        json!([{"artifact_id":"1","matches":3,"first_match":0,"valid_utf8":true}])
    );
    assert_eq!(
        (
            found[0]["line"].as_u64(),
            found[0]["column"].as_u64(),
            found[0]["utf16_column"].as_u64(),
            found[0]["utf16_length"].as_u64(),
            found[0]["byte_offset"].as_u64(),
            found[0]["byte_length"].as_u64(),
        ),
        (Some(2), Some(7), Some(7), Some(5), Some(18), Some(5))
    );
    assert_eq!(found[0]["match"], "Token");
    assert_eq!(found[0]["before"], "const ");
    assert_eq!(found[0]["after"], " = 'token';");
    assert_eq!(found[0]["match_complete"], true);
    assert_eq!(folded["coverage"]["complete"], true);
    assert!(folded["next_offset"].is_null());
    // A regular expression runs in linear time; `^` is a line anchor.
    let expression = search("q=%5E%2F%2F%20t.k%5Cw%2B&regex=true&kind=javascript").await;
    assert_eq!(expression["total_matches"], 1);
    assert_eq!(expression["matches"][0]["match"], "// TOKEN");
    assert_eq!(expression["query"]["regex"], true);
    let literal = search("q=t.ken&kind=javascript").await;
    assert_eq!(literal["total_matches"], 0, "a literal's dot is text");
    let exact = search("q=token&match_case=true").await;
    let ids = exact["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["artifact_id"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        ["1", "2"],
        "case kept, every kind searched, oldest first"
    );
    let paged = search("q=token&limit=1&offset=1").await;
    assert_eq!(paged["matches"].as_array().unwrap().len(), 1);
    assert_eq!(paged["next_offset"], 2);
    assert_eq!(paged["matches"][0]["line"], 2);
    let cookies = search("q=SECRET-COOKIE").await;
    assert!(
        cookies["matches"].as_array().unwrap().is_empty(),
        "header blocks are searched only when credential values are asked for"
    );
    assert_eq!(cookies["coverage"]["artifacts_selected"], 3);
    let asked = search("q=SECRET-COOKIE&credential_values=1").await;
    assert_eq!(asked["matches"][0]["artifact_id"], "6");
    assert_eq!(asked["coverage"]["artifacts_selected"], 4);
    for query in [
        "q=",
        "q=a%0Ab",
        "q=a&match_case=yes",
        "q=a&credential_values=yes",
        "q=a&regex=yes",
        "q=(&regex=true",
        "q=a%E2%80%A8b",
        "q=a&after=1",
        "match_case=true",
    ] {
        assert_contract_response(
            server.get(&format!("/api/artifacts/search?{query}")).await,
            "get",
            "/api/artifacts/search",
            400,
        )
        .await;
    }

    let spec = specification();
    let all: Value = server
        .get("/api/wasm?artifact_id=3")
        .await
        .json()
        .await
        .unwrap();
    // A small module fits the first window, which says so.
    let total = all["rows"].as_array().unwrap().len();
    assert!(total > 3);
    assert_eq!(
        all["row_window"],
        json!({"offset":0,"rows":total,"total_rows":total,"next_offset":null})
    );
    let mut rows = Vec::new();
    let mut offset = 0;
    loop {
        let page: Value = server
            .get(&format!(
                "/api/wasm?artifact_id=3&row_offset={offset}&row_limit=2"
            ))
            .await
            .json()
            .await
            .unwrap();
        assert_schema(
            &spec,
            &spec["components"]["schemas"]["WasmInspection"],
            &page,
            "row window",
        );
        assert_eq!(page["row_window"]["total_rows"], total);
        rows.extend(page["rows"].as_array().unwrap().clone());
        match page["row_window"]["next_offset"].as_u64() {
            Some(next) => offset = next,
            None => break,
        }
    }
    assert_eq!(
        Value::Array(rows),
        all["rows"],
        "windows cover every row once"
    );
    for query in [
        "row_limit=0",
        "row_limit=2049",
        &format!("row_offset={}", total + 1),
    ] {
        assert_eq!(
            server
                .get(&format!("/api/wasm?artifact_id=3&{query}"))
                .await
                .status(),
            400,
            "{query}"
        );
    }
}
