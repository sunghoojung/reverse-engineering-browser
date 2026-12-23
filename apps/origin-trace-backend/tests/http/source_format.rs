//! Source formatting of verified JavaScript and of JSON and JavaScript
//! bodies.
use crate::support::source_facts::put_source_facts_artifact;
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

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
    assert_eq!(
        result["window"],
        json!({"start_line": 2, "line_count": 1, "next_start_line": 3})
    );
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
