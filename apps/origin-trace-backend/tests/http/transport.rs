//! The HTTP boundary: loopback locality, the static file allowlist,
//! malformed actions and request body deadlines.
use crate::support::{Server, assert_schema, specification};
use serde_json::{Value, json};
use std::time::Duration;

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
