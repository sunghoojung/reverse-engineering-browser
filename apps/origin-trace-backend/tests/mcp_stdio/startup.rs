//! What `reb-api mcp` checks before and while it serves stdio: request
//! order, the endpoint it is given, its help, the session directory and the
//! live requirement.
use crate::support::{Mcp, Server, closed_loopback, publish, repo_path, specification};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::{ChildStdin, Command, Stdio},
    time::Duration,
};

#[test]
fn mcp_stdio_rejects_batches_and_requests_before_initialize() {
    let server = Server::start();
    let mut child = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["mcp", "--base-url", &server.url, "--timeout", "5"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let send = |stdin: &mut ChildStdin, message: &Value| {
        serde_json::to_writer(&mut *stdin, message).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
    };
    let read = |stdout: &mut BufReader<std::process::ChildStdout>| {
        let mut line = String::new();
        let count = stdout.read_line(&mut line).unwrap();
        assert!(count > 0, "MCP server closed stdout");
        serde_json::from_str::<Value>(line.trim()).unwrap()
    };
    send(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
    );
    let early = read(&mut stdout);
    assert_eq!(early["error"]["code"], -32600, "{early}");
    assert!(
        early["error"]["message"]
            .as_str()
            .unwrap()
            .contains("No request was sent")
    );
    send(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "id": "ping-1", "method": "ping"}),
    );
    let ping = read(&mut stdout);
    assert_eq!(ping["id"], "ping-1");
    assert!(ping.get("result").is_some(), "{ping}");
    send(
        &mut stdin,
        &json!([{"jsonrpc": "2.0", "id": 2, "method": "tools/list"}]),
    );
    let batch = read(&mut stdout);
    assert_eq!(batch["id"], Value::Null);
    assert_eq!(batch["error"]["code"], -32600, "{batch}");
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "initialize",
            "params": {"protocolVersion": "2025-06-18"}
        }),
    );
    let initialized = read(&mut stdout);
    assert_eq!(initialized["result"]["protocolVersion"], "2025-06-18");
    send(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    );
    send(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list"}),
    );
    let listed = read(&mut stdout);
    assert!(listed["result"]["tools"].as_array().unwrap().len() >= 10);
    send(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "id": 5, "method": "initialize"}),
    );
    let duplicate = read(&mut stdout);
    assert_eq!(duplicate["error"]["code"], -32600, "{duplicate}");
    drop(stdin);
    let _ = child.wait();
}

#[test]
fn mcp_rejects_a_non_loopback_root_before_stdio() {
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["mcp", "--base-url", "https://example.test:443"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty(), "stdio started before rejection");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("loopback"), "{stderr}");
    assert!(!stderr.contains("example.test"), "{stderr}");
}

fn mcp_output(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn assert_mcp_stopped(output: &std::process::Output, stderr_needle: &str) {
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        output.stdout.is_empty(),
        "stdout was not empty: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(stderr_needle), "{stderr}");
    assert!(
        stderr.contains("No tools were advertised")
            || stderr.contains("No other session")
            || stderr.contains("No tool request was sent"),
        "{stderr}"
    );
}

fn serve_http(status: &str, body: &[u8]) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let body = body.to_vec();
    let status = status.to_string();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut buf = [0_u8; 4096];
        let _ = stream.read(&mut buf);
        let header = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(&body);
    });
    format!("http://{address}")
}

#[test]
fn mcp_help_names_explicit_endpoint_sources_and_effects_flag() {
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["mcp", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    for text in [
        "--session-dir",
        "--endpoint-file",
        "--base-url",
        "--allow-effects",
        "not authorization",
        "newer session",
    ] {
        assert!(stdout.contains(text), "{text}\n{stdout}");
    }
    // The --allow-content help names every content read the spec lists, and
    // the HTTP guide's ask row says which effectful operations it leaves out.
    // Both still named only the two text reads after the Wasm runs joined.
    let spec = specification();
    let flat = stdout.split_whitespace().collect::<Vec<_>>().join(" ");
    for operation in spec["x-reb-mcp"]["content_reads"]["operations"]
        .as_array()
        .unwrap()
    {
        let name = operation.as_str().unwrap();
        assert!(
            flat.contains(name),
            "--allow-content help omits {name}\n{stdout}"
        );
    }
    let guide = std::fs::read_to_string(repo_path("protocol/http-api.md")).unwrap();
    let ask = guide
        .lines()
        .find(|line| line.starts_with("| `ask` |"))
        .expect("the permission table has an ask row");
    assert!(ask.contains("run_wasm_function"), "{ask}");
}

#[test]
fn mcp_refuses_a_dead_or_unhealthy_endpoint_before_stdio() {
    let dead = mcp_output(&["mcp", "--base-url", &closed_loopback(), "--timeout", "2"]);
    assert_mcp_stopped(&dead, "/api/health");
    assert!(
        !String::from_utf8_lossy(&dead.stderr).contains("SECRET_EVIDENCE_PATH"),
        "{}",
        String::from_utf8_lossy(&dead.stderr)
    );

    let secret = br#"{"status":"degraded","store":"SECRET_EVIDENCE_PATH"}"#;
    let degraded = serve_http("200 OK", secret);
    let output = mcp_output(&["mcp", "--base-url", &degraded, "--timeout", "2"]);
    assert_mcp_stopped(&output, "did not report status ok");
    assert!(
        !output
            .stderr
            .windows(secret.len())
            .any(|window| window == secret)
    );

    let denied = serve_http("500 Internal Server Error", secret);
    let output = mcp_output(&["mcp", "--base-url", &denied, "--timeout", "2"]);
    assert_mcp_stopped(&output, "HTTP 500");
    assert!(
        !output
            .stderr
            .windows(secret.len())
            .any(|window| window == secret)
    );

    let mut oversized = br#"{"status":"ok","store":"SECRET_EVIDENCE_PATH","pad":""#.to_vec();
    oversized.extend(std::iter::repeat_n(b'x', 70_000));
    oversized.extend(br#""}"#);
    let huge = serve_http("200 OK", &oversized);
    let output = mcp_output(&["mcp", "--base-url", &huge, "--timeout", "2"]);
    assert_mcp_stopped(&output, "64 KiB");
    assert!(
        !String::from_utf8_lossy(&output.stderr).contains("SECRET_EVIDENCE_PATH"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let healthy = serve_http(
        "200 OK",
        br#"{"status":"ok","store":"SECRET_EVIDENCE_PATH"}"#,
    );
    let output = mcp_output(&["mcp", "--base-url", &healthy, "--timeout", "2"]);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "health body reached stdout");
    assert!(
        !String::from_utf8_lossy(&output.stderr).contains("SECRET_EVIDENCE_PATH"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn mcp_session_dir_uses_the_selected_directory_only() {
    let server = Server::start();
    let root = tempfile::tempdir().unwrap();
    let selected = root.path().join("42");
    let newer = root.path().join("100");
    std::fs::create_dir(&selected).unwrap();
    std::fs::create_dir(&newer).unwrap();
    let _selected = publish(&selected.join("research-ui.endpoint"), &server.url);
    let _newer = publish(&newer.join("research-ui.endpoint"), &closed_loopback());
    let mut mcp = Mcp::start_with(
        [
            "mcp".to_owned(),
            "--session-dir".to_owned(),
            selected.to_string_lossy().into_owned(),
            "--timeout".to_owned(),
            "15".to_owned(),
        ]
        .to_vec(),
    );
    let listed = mcp.request("tools/list", json!({}));
    let names = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(names.contains(&"get_health"));
    assert!(!names.contains(&"debugger_action"));
    let health = mcp.request("tools/call", json!({"name": "get_health", "arguments": {}}));
    assert_eq!(health["result"]["isError"], false, "{health}");
    assert_eq!(health["result"]["structuredContent"]["status"], "ok");

    let missing = root.path().join("7");
    std::fs::create_dir(&missing).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["mcp", "--session-dir"])
        .arg(&missing)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_mcp_stopped(&output, "research-ui.endpoint");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no newer session"), "{stderr}");

    let handshake = root.path().join("handshake");
    std::fs::write(&handshake, format!("{}/?native=1\n", server.url)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["mcp", "--endpoint-file"])
        .arg(&handshake)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("loopback"), "{stderr}");
    assert!(!stderr.contains("native=1"), "{stderr}");
}

#[test]
fn live_requirement_rejects_idle_unknown_and_disconnected_health_without_leaks() {
    // Live means a live-mode backend with its native event broker connected.
    for (capture, broker, accepted) in [
        ("live", json!(true), true),
        ("idle", json!(true), false),
        ("demo", json!(true), false),
        ("live", json!(false), false),
        ("live", json!("PRIVATE_STATE"), false),
        ("live", Value::Null, false),
        ("PRIVATE_MODE", json!(true), false),
    ] {
        let health = serde_json::to_vec(&json!({"status": "ok", "instance_id": "1:100", "capture_mode": capture, "broker_connected": broker, "debugger_state": "running", "store": "PRIVATE_PATH"})).unwrap();
        let url = serve_http("200 OK", &health);
        let output = mcp_output(&[
            "mcp",
            "--base-url",
            &url,
            "--require-live",
            "--timeout",
            "2",
        ]);
        assert_eq!(
            output.status.success(),
            accepted,
            "{capture} {broker}: {output:?}"
        );
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stderr.contains("PRIVATE_"), "{stderr}");
        if !accepted {
            assert!(stderr.contains(&url), "{stderr}");
            assert!(stderr.contains("capture_mode="), "{stderr}");
            assert!(stderr.contains("broker_connected="), "{stderr}");
            let code = if capture == "idle" {
                "code=idle_backend"
            } else if capture == "live" {
                "code=native_capture_unavailable"
            } else {
                "code=state_conflict"
            };
            assert!(stderr.contains(code), "{stderr}");
        }
    }
}

/// An agent team runs one of these servers per agent. Checking every tool's
/// schema against the JSON Schema meta-schema held 500 to 680 MB in each, from
/// the start or, below Full access, from the first call of a large tool.
#[test]
fn a_server_stays_small_before_and_after_calling_every_tool() {
    let server = Server::start();
    for level in ["read-only", "ask", "full"] {
        let mut mcp = Mcp::start_with(
            ["mcp", "--base-url", &server.url, "--permission", level]
                .map(str::to_owned)
                .to_vec(),
        );
        let listed = mcp.request("tools/list", json!({}));
        let idle = mcp.resident_megabytes();
        assert!(idle < 100, "{level} holds {idle} MB before its first call");
        for tool in listed["result"]["tools"].as_array().unwrap() {
            // Compiles the tool's schema and is refused by it, so nothing runs.
            let mut arguments = json!({"no_such_argument": true});
            let required = tool["inputSchema"]["required"].as_array();
            for name in required.into_iter().flatten() {
                let name = name.as_str().unwrap();
                arguments[name] = if name == "body" {
                    json!({})
                } else {
                    json!("1")
                };
            }
            let answer = mcp.request(
                "tools/call",
                json!({"name": tool["name"], "arguments": arguments}),
            );
            assert!(
                answer.get("error").is_some() || answer["result"]["isError"] == true,
                "{answer}"
            );
        }
        let used = mcp.resident_megabytes();
        assert!(
            used < 100,
            "{level} holds {used} MB after calling every tool"
        );
    }
}
