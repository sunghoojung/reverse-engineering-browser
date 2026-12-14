//! The VM opcode workspace over HTTP: ETags, ranked candidates, full reads,
//! host links, capture mode and refreshes that agree with the CLI.
use crate::support::vm::{assert_vm_document, vm_artifact, vm_event};
use crate::support::{Server, assert_contract_response, assert_schema, jsonl, specification};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::process::Command;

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
