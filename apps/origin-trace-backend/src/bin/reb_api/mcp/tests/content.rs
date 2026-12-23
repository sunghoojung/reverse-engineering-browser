//! Content reads and their gate: browser page text and screenshots, analyst
//! artifacts, source format bodies, image results and run values.
use super::*;

/// Page text and the screenshot reach the model only with content
/// admission: the projection adds page_text=1 itself, returns the image
/// as an image block, and below content sends no screenshot request.
#[tokio::test]
async fn browser_page_text_and_screenshots_need_allow_content() {
    use base64::Engine;
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let call = async |allow_content: bool, base: &str, request: serde_json::Value| {
        call_tool(
            &spec,
            &ops,
            Connection {
                base,
                admission: Admission::flags(true, true, allow_content),
                timeout: 2.0,
                expected_instance: None,
                kept: &KEPT,
            },
            &request,
        )
        .await
    };
    let page = json!({"ok": true, "snapshot_id": "1", "url": "https://demo.example/",
        "viewport": {"width": 800, "height": 600}, "page_text": false, "nodes": [],
        "offset": 0, "returned": 0, "total": 0, "next_offset": null,
        "text_nodes_withheld": 0, "truncated": false, "truncation": null});
    let snapshot = json!({"name": "get_browser_snapshot", "arguments": {"limit": 50}});
    for allow_content in [false, true] {
        let (base, request) = serve_once_recording(page.clone());
        let result = call(allow_content, &base, snapshot.clone()).await;
        assert_eq!(result["isError"], false, "{result}");
        let line = request.recv().unwrap();
        assert_eq!(line.contains("page_text=1"), allow_content, "{line}");
        assert!(line.contains("limit=50"), "{line}");
    }
    // A model cannot ask for page text itself.
    let asked = call(
        false,
        "http://127.0.0.1:1/",
        json!({"name": "get_browser_snapshot", "arguments": {"page_text": "1"}}),
    )
    .await;
    assert_eq!(asked["isError"], true);

    let jpeg = base64::engine::general_purpose::STANDARD.encode([0xff, 0xd8, 0xff, 0xdb, 0, 1]);
    let shot = json!({"ok": true, "action": "screenshot", "url": "https://demo.example/",
        "viewport": {"width": 800, "height": 600}, "scale": 1.0, "refs_drawn": 0,
        "snapshot_id": null, "image": {"media_type": "image/jpeg", "width": 800,
        "height": 600, "bytes": 6, "base64": jpeg}});
    let screenshot = json!({"name": "get_browser_screenshot", "arguments": {"refs": "1"}});
    let refused = call(false, "http://127.0.0.1:1/", screenshot.clone()).await;
    assert_eq!(refused["isError"], true);
    assert!(
        refused["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("No request was sent")
    );
    let (base, request) = serve_once_recording(shot);
    let image = call(true, &base, screenshot).await;
    assert_eq!(image["isError"], false, "{image}");
    assert_eq!(image["content"][0]["type"], "image");
    assert_eq!(image["content"][0]["mimeType"], "image/jpeg");
    assert_eq!(image["content"][0]["data"], jpeg);
    assert!(
        !image["content"][1]["text"]
            .as_str()
            .unwrap()
            .contains(&jpeg)
    );
    assert!(request.recv().unwrap().contains("refs=1"));
}

#[tokio::test]
async fn analyst_runs_that_read_an_artifact_need_allow_content() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let run = |selected: serde_json::Value| {
        json!({"name": "analyst_action", "arguments": {"body": {
            "action": "run_local_analyst_script", "protocol_version": 2, "run_id": 1,
            "script_id": 1, "library_generation": 1, "source": "return 1;", "variables": {},
            "evidence": {"events": [], "artifacts": [], "trace_edges": [], "signal_profiles": [],
                "vm_analysis": null, "selected_artifact": selected, "summary": {}},
            "confirmed": true, "confirmed_sensitive": false}}})
    };
    let call = async |allow_content: bool, base: &str, request: serde_json::Value| {
        call_tool(
            &spec,
            &ops,
            Connection {
                base,
                admission: Admission::flags(true, false, allow_content),
                timeout: 2.0,
                expected_instance: None,
                kept: &KEPT,
            },
            &request,
        )
        .await
    };
    let reference = json!({"artifact_id": "7", "sha256": "a".repeat(64)});
    // The host would read the stored bytes, so no port is ever contacted.
    let refused = call(false, "http://127.0.0.1:1/", run(reference.clone())).await;
    assert_eq!(refused["isError"], true);
    let text = refused["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("--allow-content") && text.contains("No request was sent"),
        "{text}"
    );
    let result = json!({"protocol_version": 1, "run_id": 1, "script_id": 1,
        "library_generation": 1, "ok": true, "outcome": "completed", "result_type": "number",
        "result_text": "1", "result_truncated": false, "logs": [], "logs_truncated": false,
        "duration_ms": 1, "error": ""});
    let ran = call(
        false,
        &serve_once(result.clone()),
        run(serde_json::Value::Null),
    )
    .await;
    assert_eq!(ran["isError"], false, "{ran}");
    let ran = call(true, &serve_once(result), run(reference)).await;
    assert_eq!(ran["isError"], false, "{ran}");
}

#[tokio::test]
async fn source_format_returns_javascript_and_refuses_bodies() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let call = async |allow_content: bool, base: &str, arguments: serde_json::Value| {
        call_tool(
            &spec,
            &ops,
            Connection {
                base,
                admission: Admission::flags(true, false, allow_content),
                timeout: 2.0,
                expected_instance: None,
                kept: &KEPT,
            },
            &json!({"name": "get_source_format", "arguments": arguments}),
        )
        .await
    };
    let identity = json!({"session_id": "11", "artifact_id": "7"});
    for kind in ["request_body", "response_body", "stack"] {
        let base = serve_once(json!({
            "schema": "source-format-v2", "status": "formatted",
            "source": {"kind": kind}, "text": "{ \"access_token\": \"SECRET\" }"
        }));
        let refused = call(false, &base, identity.clone()).await;
        assert_eq!(refused["isError"], true, "{kind}");
        let text = refused.to_string();
        assert!(!text.contains("SECRET"), "{kind}: {text}");
        assert!(text.contains("JavaScript artifacts only"), "{kind}: {text}");
        assert!(refused.get("structuredContent").is_none(), "{kind}");
    }
    // A document that names no kind cannot prove it is not a body.
    let refused = call(
        false,
        &serve_once(json!({"text": "SECRET"})),
        identity.clone(),
    )
    .await;
    assert_eq!(refused["isError"], true);
    assert!(!refused.to_string().contains("SECRET"));

    // JavaScript is laid out at every level, its text only with content.
    for allow_content in [false, true] {
        let base = serve_once(json!({
            "schema": "source-format-v2", "status": "formatted",
            "source": {"kind": "javascript"}, "text": "var a = 1;\n", "line_count": 1
        }));
        let laid = call(allow_content, &base, identity.clone()).await;
        assert_eq!(laid["isError"], false, "{laid}");
        assert_eq!(laid["structuredContent"]["line_count"], 1);
        let text = &laid["structuredContent"]["text"];
        if allow_content {
            assert_eq!(text, "var a = 1;\n");
        } else {
            assert_eq!(text, &json!({"omitted": "content"}));
        }
    }

    // Asking for a JSON layout names a body, so no port is ever contacted.
    let mut json_layout = identity.clone();
    json_layout["language"] = json!("json");
    let refused = call(false, "http://127.0.0.1:1/", json_layout).await;
    assert_eq!(refused["isError"], true);
    assert!(
        refused["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("No request was sent")
    );
}

/// A screenshot is passed on as an image only when it is exactly what
/// the contract declares; any other shape is refused, never inlined.
#[test]
fn image_results_are_checked_before_they_become_image_blocks() {
    use base64::Engine;
    let spec = specification().unwrap();
    let policy = super::image_policy(&spec, "get_browser_screenshot").unwrap();
    assert!(super::image_policy(&spec, "get_artifact_content").is_none());
    let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let result = |media_type: &str, data: String| {
        json!({"ok": true, "action": "screenshot", "url": "https://demo.example/",
            "image": {"media_type": media_type, "width": 2, "height": 1, "bytes": 4, "base64": data}})
    };
    let jpeg = encode(&[0xff, 0xd8, 0xff, 0xe0, 1, 2]);
    let projected = super::project_image(result("image/jpeg", jpeg.clone()), &policy, 131_072);
    assert_eq!(projected["isError"], false);
    assert_eq!(
        projected["content"][0],
        json!({"type": "image", "data": jpeg, "mimeType": "image/jpeg"})
    );
    let text = projected["content"][1]["text"].as_str().unwrap();
    assert!(text.contains("https://demo.example/") && !text.contains(&jpeg));
    assert!(
        projected["structuredContent"]["image"]
            .get("base64")
            .is_none()
    );
    let png = encode(b"\x89PNG\r\n\x1a\n....");
    assert_eq!(
        super::project_image(result("image/png", png), &policy, 131_072)["isError"],
        false
    );
    let oversized = encode(&[0xff; 1024 * 1024 + 1]);
    for refused in [
        result("image/gif", encode(b"GIF89a")),
        result("image/png", jpeg.clone()),
        result("image/jpeg", "not base64!".into()),
        result("image/jpeg", String::new()),
        result("image/jpeg", oversized),
        json!("not an object"),
        json!({"ok": true}),
    ] {
        let projected = super::project_image(refused, &policy, 131_072);
        assert_eq!(projected["isError"], true, "{projected}");
        assert_eq!(projected["content"].as_array().unwrap().len(), 1);
        assert_eq!(projected["content"][0]["type"], "text");
    }
}

#[test]
fn run_values_drop_digests_and_lengths_below_content_admission() {
    // A 1-byte read's sha256, or the length of a short result, recovers the
    // value, so below --allow-content these keys keep no trace at all.
    let record = json!({
        "outcome": {"status": "returned"},
        "results": [{"type": "i32", "value": "1234567"}],
        "memory_reads": [{"offset": 0, "length": 1, "status": "read",
            "sha256": "5a".repeat(32), "hex": "5a"}],
        "expectation": {"all_match": true},
        "provenance": {"module_sha256": "cd".repeat(32)}
    });
    let dropped = withheld("run_wasm_function", &record);
    assert_eq!(
        dropped["results"][0]["value"],
        json!({"omitted": "content"})
    );
    assert_eq!(
        dropped["memory_reads"][0]["sha256"],
        json!({"omitted": "content"})
    );
    assert_eq!(
        dropped["memory_reads"][0]["hex"],
        json!({"omitted": "content"})
    );
    assert_eq!(dropped["memory_reads"][0]["length"], 1);
    assert_eq!(dropped["outcome"]["status"], "returned");
    assert_eq!(dropped["expectation"]["all_match"], true);
    assert_eq!(dropped["provenance"]["module_sha256"], "cd".repeat(32));
    let text = dropped.to_string();
    assert!(
        !text.contains("chars")
            && !text.contains("bytes")
            && !text.contains("1234567")
            && !text.contains("5a5a"),
        "{text}"
    );
    // The same answer in a page of stored runs is held to the same keys.
    let page = withheld("get_wasm_runs", &json!({"runs": [record]}));
    assert_eq!(page["runs"][0], dropped);
}
