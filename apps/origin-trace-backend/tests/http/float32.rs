//! Float32 comparison: HTTP and CLI parity, verified artifacts and artifacts
//! of any size.
use crate::support::source_facts::put_source_facts_artifact;
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::process::Command;

fn float32_request() -> Value {
    json!({"protocol_version":1,"input":{"representation":"float32-le","channels":1,"frames":4,"source":{"kind":"bits","words":["3f800000","80000000","7fc00001","7f800000"]}},"reference":{"representation":"float32-le","channels":1,"frames":4,"source":{"kind":"bits","words":["3f800001","00000000","7fc00002","7f800000"]}},"tolerances":{"absolute":0,"relative":0,"ulps":1},"detail":{"start":0,"limit":256}})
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
