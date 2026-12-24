//! Evidence package fixtures shared by validation, export and comparison:
//! the golden package, the validate and compare routes and the export source.
use super::{Server, assert_contract_response};
use serde_json::{Value, json};
use std::time::Duration;

pub(crate) const EVIDENCE_PACKAGE_ROUTE: &str = "/api/evidence/packages/validate";

pub(crate) const GOLDEN_EVIDENCE_PACKAGE: &[u8] =
    include_bytes!("../../../assets/evidence-packages/golden-v1.json");

pub(crate) fn golden_evidence_package() -> Value {
    serde_json::from_slice(GOLDEN_EVIDENCE_PACKAGE).unwrap()
}

pub(crate) fn assert_untrusted_package_result(result: &Value, status: &str) {
    assert_eq!(result["status"], status);
    assert_eq!(result["origin"], "untrusted_input");
    assert_eq!(result["authenticity"], "not_established");
    assert_eq!(result["artifact_bytes"], "not_present_not_reverified");
    assert!(serde_json::to_vec(result).unwrap().len() <= 64 * 1024);
}

pub(crate) async fn validate_package_http(server: &Server, bytes: &[u8], status: u16) -> Value {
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

#[cfg(unix)]
pub(crate) const EXPORT_PACKAGE_ROUTE: &str = "/api/evidence/packages/export";

/// The guard files a stopped store has, without which nothing is exported.
#[cfg(unix)]
pub(crate) fn guard_stores(server: &Server) {
    use std::os::unix::fs::PermissionsExt;
    for name in ["events.jsonl.reb-lock-v1", "artifacts/evidence.reb-lock-v1"] {
        server.file(name, b"REB_EVIDENCE_GUARD_V1\n");
        let path = server.root.path().join(name);
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

#[cfg(unix)]
pub(crate) fn prepare_export_fixture(server: &Server) -> Value {
    server.file(
        "events.jsonl",
        include_bytes!("../../../assets/evidence-packages/source-v1/events.jsonl"),
    );
    let manifest = include_bytes!("../../../assets/evidence-packages/source-v1/manifest.jsonl");
    server.file("artifacts/manifest.jsonl", manifest);
    let rows: Vec<Value> = std::str::from_utf8(manifest)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for (row, blob) in rows.iter().zip([
        include_bytes!("../../../assets/evidence-packages/source-v1/javascript.bin").as_slice(),
        include_bytes!("../../../assets/evidence-packages/source-v1/wasm.bin").as_slice(),
    ]) {
        server.file(
            &format!("artifacts/{}", row["content_path"].as_str().unwrap()),
            blob,
        );
    }
    guard_stores(server);
    serde_json::from_slice(include_bytes!(
        "../../../assets/evidence-packages/source-v1/selection.json"
    ))
    .unwrap()
}

pub(crate) const EVIDENCE_COMPARISON_ROUTE: &str = "/api/evidence/packages/compare";

/// Package validation, export and comparison have no deadline, so a test of a
/// large case waits longer than the client's 30 seconds on a loaded machine.
pub(crate) const PACKAGE_WAIT: Duration = Duration::from_secs(600);

pub(crate) fn comparison_body(left: &Value, right: &Value) -> Value {
    json!({"left":left,"right":right,"normalization_profile":"reb-declared-metadata-v1","facets":["events","artifacts","coverage","gaps","relationships","provenance","selection"]})
}

pub(crate) async fn compare_package_http(server: &Server, bytes: &[u8], status: u16) -> Value {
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
