//! JSON-RPC handling: initialize, refused calls that send no request, and stdio
//! framing.
use super::*;

#[tokio::test]
async fn hidden_effects_and_binary_bodies_do_not_send_requests() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let hidden = call_tool(
        &spec,
        &ops,
        test_connection(false),
        &json!({"name": "debugger_action", "arguments": {"body": {"action": "pause"}}}),
    )
    .await;
    assert_eq!(hidden["isError"], true);
    assert!(
        hidden["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("No request was sent")
    );
    let binary = call_tool(
        &spec,
        &ops,
        test_connection(false),
        &json!({"name": "get_artifact_content", "arguments": {"artifact_id": "1"}}),
    )
    .await;
    assert_eq!(binary["isError"], true);
    assert!(
        binary["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("does not inline binary responses")
    );
}

#[tokio::test]
async fn initialize_uses_the_openapi_server_identity() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let mut initialized = false;
    let early = dispatch(
        &spec,
        &ops,
        test_connection(false),
        &mut initialized,
        &json!({"jsonrpc": "2.0", "id": 7, "method": "tools/list"}),
    )
    .await;
    assert_eq!(early["error"]["code"], -32600);
    assert!(!initialized);
    let response = dispatch(
        &spec,
        &ops,
        test_connection(false),
        &mut initialized,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"protocolVersion": "2025-03-26"}
        }),
    )
    .await;
    assert!(initialized);
    assert_eq!(response["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(response["result"]["serverInfo"]["name"], "origin-trace");
    assert_eq!(
        response["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    let again = dispatch(
        &spec,
        &ops,
        test_connection(false),
        &mut initialized,
        &json!({"jsonrpc": "2.0", "id": 3, "method": "initialize"}),
    )
    .await;
    assert_eq!(again["error"]["code"], -32600);
    let tools = dispatch(
        &spec,
        &ops,
        test_connection(false),
        &mut initialized,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    )
    .await;
    assert!(tools["result"]["tools"].as_array().unwrap().len() >= 10);
    let hidden = dispatch(
        &spec,
        &ops,
        test_connection(false),
        &mut initialized,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {"name": "debugger_action", "arguments": {"body": {"action": "pause"}}}
        }),
    )
    .await;
    assert_eq!(hidden["error"]["code"], -32602);
    assert!(
        hidden["error"]["message"]
            .as_str()
            .unwrap()
            .contains("No request was sent")
    );
}

#[tokio::test]
async fn schema_mismatch_does_not_send_a_request() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let result = call_tool(
        &spec,
        &ops,
        test_connection(false),
        &json!({
            "name": "get_events",
            "arguments": {"limit": "SENTINEL_VALUE_9f3a", "extra": true}
        }),
    )
    .await;
    let text = result["content"][0]["text"].as_str().unwrap();
    assert_eq!(result["isError"], true, "{text}");
    assert!(text.contains("input schema"), "{text}");
    assert!(text.contains("No request was sent"), "{text}");
    assert!(text.contains("Unknown argument: extra."), "{text}");
    assert!(!text.contains("SENTINEL_VALUE_9f3a"), "{text}");
}

#[test]
fn stdio_frames_reject_oversize_lines_without_losing_the_next_message() {
    let mut reader = Cursor::new(&b"0123456789\n{\"a\":1}\n"[..]);
    assert!(matches!(
        read_frame(&mut reader, 8).unwrap(),
        Frame::Rejected(_)
    ));
    match read_frame(&mut reader, 8).unwrap() {
        Frame::Message(bytes) => assert_eq!(bytes, br#"{"a":1}"#),
        Frame::Eof | Frame::Empty | Frame::Rejected(_) => {
            panic!("expected the next message")
        }
    }
    assert!(matches!(read_frame(&mut reader, 8).unwrap(), Frame::Eof));
    let mut split = Cursor::new(&b"\n{\"ok\":true}\r\n"[..]);
    assert!(matches!(read_frame(&mut split, 32).unwrap(), Frame::Empty));
    match read_frame(&mut split, 32).unwrap() {
        Frame::Message(bytes) => assert_eq!(bytes, br#"{"ok":true}"#),
        Frame::Eof | Frame::Empty | Frame::Rejected(_) => {
            panic!("expected a CRLF message")
        }
    }
    assert!(decode_request(br#"{"jsonrpc":"2.0"}"#).is_ok());
    assert_eq!(
        decode_request(b"[{\"jsonrpc\":\"2.0\"}]").unwrap_err(),
        "JSON-RPC batches are not supported"
    );
    assert_eq!(decode_request(b"\xff").unwrap_err(), "Parse error");
}

#[tokio::test]
async fn a_tool_says_that_the_clients_own_timeout_ended_its_call() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    // Connects, and never answers.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let connection = Connection {
        base: &base,
        timeout: 0.5,
        ..test_connection(true)
    };
    let command = json!({"name": "native_console_action", "arguments": {"body": {
        "action": "evaluate", "session_id": "7", "target_id": "9", "source": "wait()"
    }}});
    let result = call_tool(&spec, &ops, connection, &command).await;
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("interrupt stops it"), "{text}");
    assert!(text.contains("native_debugger_action resume"), "{text}");
    let result = call_tool(&spec, &ops, connection, &json!({"name": "get_requests"})).await;
    let text = result["content"][0]["text"].as_str().unwrap();
    assert_eq!(result["isError"], true, "{text}");
    assert!(
        text.contains("reb-api stopped waiting after 0.5 s, its own --timeout."),
        "{text}"
    );
    assert!(text.contains("larger --timeout SECONDS"), "{text}");
    assert!(!text.contains("interrupt"), "{text}");
}
