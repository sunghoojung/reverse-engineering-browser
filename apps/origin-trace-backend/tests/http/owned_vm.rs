//! The owned VM helper and opcode experiments: cached reads, refusals that
//! never launch or execute, and the real helper binding.
use crate::support::{Server, assert_schema};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::process::Command;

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
