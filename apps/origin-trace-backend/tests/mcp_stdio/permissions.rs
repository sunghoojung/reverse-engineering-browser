//! Permission levels: the tools each level lists, and which captured
//! content and credential values reach the model.
use crate::support::{Mcp, Server, at_level, tool_names, tool_text};
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
};

/// A retained artifact of `kind` in the backend's store, with `body` as its
/// bytes. Every value is synthetic.
fn retained_artifact(server: &Server, id: &str, kind: &str, body: &[u8]) -> Value {
    use sha2::{Digest, Sha256};
    let hash = hex::encode(Sha256::digest(body));
    let (origin, context) = match kind {
        "response_body" => ("network_response", "0"),
        "canvas_data_url" => ("canvas_to_data_url", "0"),
        "bytecode_buffer" => ("runtime_typed_array", "1"),
        _ => ("network_request", "0"),
    };
    let sensitive = kind != "bytecode_buffer";
    let artifact = json!({
        "protocol_version": 1, "artifact_id": id, "session_id": "1", "navigation_id": "1",
        "frame_id": "1", "parent_artifact_id": "0", "creator_event_id": "1",
        "execution_context_id": context, "capture_origin": origin, "kind": kind,
        "url": "https://owned.test/fixture", "mime_type": "application/octet-stream",
        "byte_size": body.len(), "sha256": hash, "sensitive": sensitive,
        "content_path": format!("blobs/{hash}.bin"),
    });
    let artifacts = server._root.path().join("artifacts");
    std::fs::create_dir_all(artifacts.join("blobs")).unwrap();
    std::fs::write(artifacts.join(format!("blobs/{hash}.bin")), body).unwrap();
    let mut manifest = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(artifacts.join("manifest.jsonl"))
        .unwrap();
    writeln!(manifest, "{artifact}").unwrap();
    artifact
}

fn float32_artifact_request(artifact: &Value) -> Value {
    let frames = artifact["byte_size"].as_u64().unwrap() / 4;
    json!({"body": {"protocol_version": 1, "reference": null,
        "input": {"representation": "float32-be", "channels": 1, "frames": frames,
            "source": {"kind": "artifact", "session_id": "1", "artifact_id": artifact["artifact_id"],
                "sha256": artifact["sha256"], "byte_length": artifact["byte_size"]}},
        "tolerances": {"absolute": 0, "relative": 0, "ulps": 0},
        "detail": {"start": 0, "limit": 256}}})
}

/// The backend's own rule for sensitive artifacts holds even where content is
/// allowed. Below that content_boundary.rs shows no artifact is read at all.
#[test]
fn compare_float32_returns_no_bytes_of_a_sensitive_artifact_through_mcp() {
    let server = Server::start();
    let mut mcp = Mcp::start_with(vec![
        "mcp".into(),
        "--base-url".into(),
        server.url.clone(),
        "--allow-content".into(),
    ]);
    let secret = b"SYNTHETIC-SECRET-BYTES-0123456!!";
    assert_eq!(secret.len() % 4, 0);
    let words: Vec<String> = secret.chunks(4).map(hex::encode).collect();
    let readable = retained_artifact(&server, "1", "bytecode_buffer", secret);
    let answer = mcp.request(
        "tools/call",
        json!({"name": "compare_float32", "arguments": float32_artifact_request(&readable)}),
    );
    assert_eq!(answer["result"]["isError"], false, "{answer}");
    assert!(
        tool_text(&answer).contains(&words[0]),
        "the non-sensitive control must return its words: {answer}"
    );
    for (index, kind) in [
        "response_body",
        "request_body",
        "request_target",
        "request_headers",
        "response_headers",
        "cookie_list",
        "canvas_data_url",
    ]
    .into_iter()
    .enumerate()
    {
        // Each artifact has its own bytes, so every refusal is checked by content.
        let mut body = secret.to_vec();
        body[0] = b'A' + index as u8;
        let artifact = retained_artifact(&server, &(index + 2).to_string(), kind, &body);
        let answer = mcp.request(
            "tools/call",
            json!({"name": "compare_float32", "arguments": float32_artifact_request(&artifact)}),
        );
        assert_eq!(answer["result"]["isError"], true, "{kind}: {answer}");
        let text = tool_text(&answer);
        assert!(text.contains("sensitive artifacts"), "{kind}: {text}");
        for word in body.chunks(4).map(hex::encode) {
            assert!(!text.contains(&word), "{kind} returned {word}: {text}");
        }
        assert!(!text.contains("SYNTHETIC"), "{kind}: {text}");
    }
}

/// `--permission` is one ordered setting over the individual flags. Each level
/// lists exactly what x-reb-mcp.permission names, reports itself in the
/// session context, and only full returns captured content.
#[test]
fn permission_levels_list_their_tools_and_gate_content() {
    let server = Server::start();
    retained_artifact(&server, "5", "request_body", b"token=SECRET_BODY_VALUE");
    for (level, effects, content, session) in [
        ("read-only", false, false, false),
        ("ask", true, false, false),
        ("auto", true, false, false),
        ("full", true, true, true),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_reb-api"));
        command
            .args([
                "mcp",
                "--base-url",
                &server.url,
                "--permission",
                level,
                "--timeout",
                "15",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut mcp = Mcp::from_command(&mut command);
        let names = tool_names(&mcp.request("tools/list", json!({})));
        let has = |name: &str| names.iter().any(|listed| listed == name);
        assert_eq!(has("capture_action"), effects, "{level}");
        assert_eq!(has("get_artifact_text"), content, "{level}");
        assert_eq!(has("search_artifact_text"), content, "{level}");
        assert_eq!(has("start_live_session"), session, "{level}");
        assert_eq!(has("session_action"), session, "{level}");
        for browser in ["get_browser_tabs", "get_browser_snapshot", "browser_action"] {
            assert_eq!(has(browser), session, "{level} {browser}");
        }
        assert_eq!(has("get_browser_screenshot"), content && session, "{level}");
        assert!(has("get_artifacts") && has("inspect_wasm"), "{level}");
        let context = mcp.request("tools/call", json!({"name":"get_session_context"}));
        let admission = &context["result"]["structuredContent"]["mcp_admission"];
        assert_eq!(admission["permission"], level);
        assert_eq!(admission["effects"], effects);
        assert_eq!(admission["content_reads"], content);
        assert_eq!(admission["content_omitted"], !content);
        assert!(admission.get("sensitive_capture").is_none(), "{level}");
        let read = mcp.request(
            "tools/call",
            json!({"name":"get_artifact_text","arguments":{"artifact_id":"5"}}),
        );
        let search = mcp.request(
            "tools/call",
            json!({"name":"search_artifact_text","arguments":{"q":"secret_body"}}),
        );
        if content {
            assert!(tool_text(&read).contains("SECRET_BODY_VALUE"), "{read}");
            assert_eq!(
                search["result"]["structuredContent"]["matches"][0]["artifact_id"],
                "5"
            );
        } else {
            for refused in [&read, &search] {
                assert_eq!(refused["error"]["code"], -32602, "{level}: {refused}");
                assert!(!refused.to_string().contains("SECRET_BODY_VALUE"));
            }
        }
    }
    // The individual flags keep working, and content reads have their own flag.
    let mut legacy = Mcp::start(&server.url, true);
    let names = tool_names(&legacy.request("tools/list", json!({})));
    assert!(names.iter().any(|name| name == "capture_action"));
    assert!(!names.iter().any(|name| name == "get_artifact_text"));
    let context = legacy.request("tools/call", json!({"name":"get_session_context"}));
    assert!(context["result"]["structuredContent"]["mcp_admission"]["permission"].is_null());
    let mut content = Mcp::start_with(vec![
        "mcp".into(),
        "--base-url".into(),
        server.url.clone(),
        "--allow-content".into(),
    ]);
    let names = tool_names(&content.request("tools/list", json!({})));
    assert!(names.iter().any(|name| name == "get_artifact_text"));
    assert!(!names.iter().any(|name| name == "capture_action"));
    for (args, needle) in [
        (
            vec!["--permission", "ask", "--allow-effects"],
            "cannot be used with",
        ),
        (
            vec!["--permission", "full", "--omit-content"],
            "cannot be used with",
        ),
        (
            vec!["--allow-content", "--omit-content"],
            "cannot be used with",
        ),
        (vec!["--permission", "everything"], "possible values"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args(["mcp", "--base-url", &server.url])
            .args(&args)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{args:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(needle), "{args:?}: {stderr}");
    }
    let unbound = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["mcp", "--permission", "ask"])
        .output()
        .unwrap();
    assert!(!unbound.status.success());
    assert!(String::from_utf8_lossy(&unbound.stderr).contains("only --permission full"));
}

/// Credential header values reach the model only at Full access: below it the
/// projection never asks for them, and no tool schema lets a model ask.
#[test]
fn credential_values_reach_the_model_only_at_full_access() {
    use sha2::{Digest, Sha256};
    let server = Server::start();
    let block = b"Accept: */*\r\nAuthorization: Bearer SYNTHETIC-CREDENTIAL\r\n";
    let hash = hex::encode(Sha256::digest(block));
    let artifacts = server._root.path().join("artifacts");
    std::fs::create_dir_all(artifacts.join("blobs")).unwrap();
    std::fs::write(artifacts.join(format!("blobs/{hash}.bin")), block).unwrap();
    let artifact = json!({"protocol_version": 1, "artifact_id": "6", "session_id": "1",
        "navigation_id": "0", "frame_id": "9", "parent_artifact_id": "0", "creator_event_id": "2",
        "execution_context_id": "0", "capture_origin": "network_request", "kind": "request_headers",
        "url": "https://owned.test/", "mime_type": "text/plain", "byte_size": block.len(),
        "sha256": hash, "sensitive": true, "content_path": format!("blobs/{hash}.bin")});
    std::fs::write(artifacts.join("manifest.jsonl"), format!("{artifact}\n")).unwrap();
    // A captured network block (native-network-v3.md): 2 lines, hop 0.
    let mut payload = [0u8; 128];
    (payload[0], payload[2], payload[4], payload[5]) = (1, 128, 2, 1);
    payload[8..12].copy_from_slice(&2u32.to_le_bytes());
    payload[12..16].copy_from_slice(&(block.len() as u32).to_le_bytes());
    payload[48..80].copy_from_slice(&Sha256::digest(block));
    let event = |sequence: u64, kind: &str, parent: u64, artifact: &str, payload: &[u8]| {
        json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "monotonic_time_ns":(1000 * sequence).to_string(),"navigation_id":"0","frame_id":"9",
            "artifact_id":artifact,"parent_event_id":parent.to_string(),"request_id":"17",
            "process_id":7,"thread_id":1,"tab_id":1,"category":"network","type":kind,"flags":0,
            "status_code":0,"error_code":0,"encoded_data_length":"0","decoded_body_length":"0",
            "resource_type":0,"initiator_process_id":0,"initiator_request_id":0,
            "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),
            "payload_truncated":false})
    };
    std::fs::write(
        server._root.path().join("events.jsonl"),
        format!(
            "{}\n{}\n",
            event(1, "request_started", 0, "0", b""),
            event(2, "request_headers", 1, "6", &payload)
        ),
    )
    .unwrap();
    let reads = [
        "get_request_headers",
        "get_request_cookies",
        "get_cookie_provenance",
        "get_artifact_text",
        "search_artifact_text",
    ];
    for (level, returned) in [("read-only", false), ("auto", false), ("full", true)] {
        let mut mcp = at_level(&server, level);
        let tools = mcp.request("tools/list", json!({}));
        for tool in tools["result"]["tools"].as_array().unwrap() {
            if reads.iter().any(|name| tool["name"] == *name) {
                assert!(
                    tool["inputSchema"]["properties"]["credential_values"].is_null(),
                    "{level}: {tool}"
                );
            }
        }
        let arguments = json!({"session_id": "1", "request_id": "17"});
        let headers = mcp.request(
            "tools/call",
            json!({"name": "get_request_headers", "arguments": arguments}),
        );
        let document = &headers["result"]["structuredContent"];
        assert_eq!(
            document["credential_values"],
            if returned { "returned" } else { "withheld" },
            "{level}: {headers}"
        );
        let shown = &document["hops"][0]["request"][0]["headers"];
        assert_eq!(
            headers.to_string().contains("SYNTHETIC-CREDENTIAL"),
            returned,
            "{level}: {headers}"
        );
        if returned {
            assert_eq!(shown[0], json!({"name": "Accept", "value": "*/*"}));
            assert_eq!(
                shown[1],
                json!({"name": "Authorization", "value": "Bearer SYNTHETIC-CREDENTIAL", "credential": true})
            );
        } else {
            // Below Full every other value is omitted as content too.
            assert_eq!(shown[1]["value_withheld"], true, "{level}");
        }
        // A model that asks for the values is refused before any request.
        let mut asked = arguments.clone();
        asked["credential_values"] = json!("1");
        let refused = mcp.request(
            "tools/call",
            json!({"name": "get_request_headers", "arguments": asked}),
        );
        assert_eq!(refused["result"]["isError"], true, "{level}: {refused}");
        assert!(!refused.to_string().contains("SYNTHETIC-CREDENTIAL"));
        // At Full the block itself is read in pages and searched.
        if returned {
            let text = mcp.request(
                "tools/call",
                json!({"name": "get_artifact_text", "arguments": {"artifact_id": "6"}}),
            );
            assert!(
                tool_text(&text).contains("Bearer SYNTHETIC-CREDENTIAL"),
                "{text}"
            );
            let search = mcp.request(
                "tools/call",
                json!({"name": "search_artifact_text", "arguments": {"q": "SYNTHETIC-CREDENTIAL"}}),
            );
            assert_eq!(
                search["result"]["structuredContent"]["matches"][0]["artifact_id"], "6",
                "{search}"
            );
        }
    }
}
