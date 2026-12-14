//! The live endpoint: the wrapper's session selection, the canonical
//! alias, reconnecting without retargeting, and the backend instance
//! precondition.
use crate::support::{Mcp, Server, closed_loopback, publish, repo_path, tool_text};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    process::{Command, Stdio},
    time::Duration,
};

#[test]
fn reb_api_mcp_wrapper_selects_one_session_and_can_pass_effects() {
    let check = repo_path("tools/check-reb-api-mcp.sh");
    let output = Command::new(&check).output().expect("wrapper check");
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let server = Server::start();
    let root = tempfile::tempdir().unwrap();
    let endpoint = root.path().join("research-ui.endpoint");
    let _published = publish(&endpoint, &server.url);
    let mut command = Command::new(repo_path("scripts/reb-api-mcp.sh"));
    command
        .args(["--endpoint-file"])
        .arg(&endpoint)
        .args(["--timeout", "15"])
        .env("REB_API", env!("CARGO_BIN_EXE_reb-api"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut mcp = Mcp::from_command(&mut command);
    let listed = mcp.request("tools/list", json!({}));
    let names = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(names.contains(&"get_health"), "{names:?}");
    assert!(!names.contains(&"debugger_action"), "{names:?}");
    drop(mcp);

    let dead = root.path().join("dead.endpoint");
    let _dead = publish(&dead, &closed_loopback());
    let run = |endpoint: &std::path::Path| {
        Command::new(repo_path("scripts/reb-api-mcp.sh"))
            .args(["--endpoint-file"])
            .arg(endpoint)
            .args(["--timeout", "2"])
            .env("REB_API", env!("CARGO_BIN_EXE_reb-api"))
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let output = run(&dead);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("No tool request was sent"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // A killed backend's file still names a port that may now be another
    // backend's. Without its publisher it is refused before any request.
    let stale = root.path().join("stale.endpoint");
    std::fs::write(&stale, format!("{}\n", server.url)).unwrap();
    let output = run(&stale);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("is stale"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

struct LiveApi {
    url: String,
    addr: std::net::SocketAddr,
    health: std::sync::Arc<std::sync::Mutex<Value>>,
    paths: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl LiveApi {
    fn start() -> Self {
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        };
        // Blocking accept. A nonblocking listener made accepted sockets inherit
        // O_NONBLOCK on macOS, and a read timeout then surfaced as WouldBlock.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(false).unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}");
        let health = Arc::new(Mutex::new(json!({
            "status": "ok", "instance_id": "1:100", "capture_mode": "live", "broker_connected": true
        })));
        let paths = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (worker_health, worker_paths, worker_stop) =
            (health.clone(), paths.clone(), stop.clone());
        let worker = std::thread::spawn(move || {
            while !worker_stop.load(Ordering::SeqCst) {
                let (mut stream, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                if worker_stop.load(Ordering::SeqCst) {
                    break;
                }
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                if serve_live_request(&mut stream, &worker_health, &worker_paths).is_err() {
                    continue;
                }
            }
        });
        Self {
            url,
            addr,
            health,
            paths,
            stop,
            worker: Some(worker),
        }
    }
}

fn serve_live_request(
    stream: &mut std::net::TcpStream,
    health: &std::sync::Mutex<Value>,
    paths: &std::sync::Mutex<Vec<String>>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(());
    }
    let Some(path) = line
        .split_whitespace()
        .nth(1)
        .map(|path| path.split('?').next().unwrap_or(path).to_owned())
    else {
        return Ok(());
    };
    loop {
        line.clear();
        let read = reader.read_line(&mut line)?;
        if read == 0 || line == "\r\n" || line == "\n" {
            break;
        }
    }
    paths.lock().unwrap().push(path.clone());
    let body = if path == "/api/health" {
        health.lock().unwrap().clone()
    } else if path == "/api/session/context" {
        fixture_session_context(&health.lock().unwrap())
    } else {
        json!({"events": []})
    };
    let bytes = serde_json::to_vec(&body).unwrap();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    )?;
    stream.write_all(&bytes)
}

fn fixture_session_context(health: &Value) -> Value {
    let capture = health["capture_mode"].as_str().unwrap_or("unknown");
    let broker = health["broker_connected"].as_bool() == Some(true);
    let admission = if capture == "live" && broker {
        "ready"
    } else if capture == "live" {
        "native_capture_unavailable"
    } else if capture == "idle" {
        "idle"
    } else {
        "not_live_capture"
    };
    json!({
        "protocol_version": 1,
        "instance_id": health["instance_id"],
        "endpoint": "http://127.0.0.1:9",
        "capture_mode": capture,
        "debugger_state": "unavailable",
        "broker_connected": broker,
        "live_admission": admission,
        "generation": 0,
        "debugger_protocol_version": 1,
        "target_document_epoch": 0,
        "capture_epoch": 0,
        "target": null,
        "wasm_scripts": [],
        "wasm_scripts_omitted": 0,
        "wasm_artifacts": {"items": [], "window_truncated": false, "items_omitted": 0,
            "scope": "store", "scan_end": "0", "store_end": "0"},
        "debugger_etag": "\"debugger-0\"",
        "allow_effects": null,
        "effects_admission": "caller_specific_unknown",
        "limits": {
            "items_per_inventory": 16,
            "url_policy": "origin_or_wasm_label",
            "title_policy": "omitted",
            "artifact_linkage": "not_inferred"
        },
        "consistency": "independent_debugger_snapshot_and_manifest_tail"
    })
}

impl Drop for LiveApi {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        // Unblock a blocking accept without inheriting nonblocking mode.
        let _ = std::net::TcpStream::connect_timeout(&self.addr, Duration::from_secs(2));
        let result = self.worker.take().unwrap().join();
        // Keep a worker failure visible, but never abort while reporting the
        // original test assertion through an additional destructor panic.
        if !std::thread::panicking() {
            result.expect("live API fixture worker panicked");
        }
    }
}

#[test]
fn canonical_wrapper_reconnects_without_retargeting_pending_tools() {
    let first = LiveApi::start();
    let second = LiveApi::start();
    let home = tempfile::tempdir().unwrap();
    let canonical = home.path().join(".config/origin-trace/reb-api.endpoint");
    let mut _published = publish(&canonical, &first.url);
    let start = || {
        let mut command = Command::new(repo_path("scripts/reb-api-mcp.sh"));
        command
            .args(["--allow-effects", "--timeout", "2"])
            .env("HOME", home.path())
            .env("REB_API", env!("CARGO_BIN_EXE_reb-api"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Mcp::from_command(&mut command)
    };
    let mut mcp = start();
    assert_eq!(first.paths.lock().unwrap().as_slice(), ["/api/health"]);
    let override_attempt = mcp.request(
        "tools/call",
        json!({"name": "get_health", "arguments": {"x-reb-expected-instance": "0:0"}}),
    );
    assert_eq!(override_attempt["result"]["isError"], true);
    assert_eq!(
        first.paths.lock().unwrap().as_slice(),
        ["/api/health"],
        "tool arguments overrode the transport precondition"
    );
    _published = publish(&canonical, &second.url);
    let changed = mcp.request(
        "tools/call",
        json!({"name": "capture_action", "arguments": {"body": {"action": "stop"}}}),
    );
    assert_eq!(changed["result"]["isError"], true, "{changed}");
    assert!(tool_text(&changed).contains("Reconnect"), "{changed}");
    assert!(second.paths.lock().unwrap().is_empty());
    // A retired connection exits after its refusal, so the client sees the
    // disconnect instead of a live server that refuses every call.
    assert_eq!(mcp.exit_code(), Some(3), "retired connection kept serving");
    drop(mcp);
    assert_eq!(
        first.paths.lock().unwrap().len(),
        1,
        "old backend received an action"
    );
    // A non-tool request is refused as a JSON-RPC error before the exit.
    for method in ["tools/list", "initialize"] {
        _published = publish(&canonical, &first.url);
        let mut listing = start();
        _published = publish(&canonical, &second.url);
        let rejected = listing.request(method, json!({}));
        assert_eq!(rejected["error"]["code"], -32000, "{rejected}");
        assert!(rejected.get("result").is_none(), "{rejected}");
        assert_eq!(listing.exit_code(), Some(3), "{method}");
    }
    assert!(second.paths.lock().unwrap().is_empty());
    assert!(
        first
            .paths
            .lock()
            .unwrap()
            .iter()
            .all(|path| path == "/api/health"),
        "old backend received an action"
    );
    _published = publish(&canonical, &second.url);
    let mut reconnected = start();
    let healthy = reconnected.request("tools/call", json!({"name": "get_health"}));
    assert_eq!(healthy["result"]["isError"], false, "{healthy}");
    assert_eq!(
        second.paths.lock().unwrap().len(),
        3,
        "reconnect, preflight and call use new endpoint"
    );
    *second.health.lock().unwrap() = json!({"status": "ok", "instance_id": "1:100", "capture_mode": "idle", "broker_connected": true, "store": "PRIVATE_PATH"});
    let idle = reconnected.request("tools/call", json!({"name": "get_events"}));
    assert_eq!(idle["result"]["isError"], true, "{idle}");
    assert_eq!(idle["result"]["structuredContent"]["code"], "idle_backend");
    for expected in [
        &second.url,
        "code=idle_backend",
        "capture_mode=idle",
        "broker_connected=true",
    ] {
        assert!(tool_text(&idle).contains(expected), "{idle}");
    }
    assert!(!tool_text(&idle).contains("PRIVATE_PATH"));
    assert!(
        second
            .paths
            .lock()
            .unwrap()
            .iter()
            .all(|path| path == "/api/health")
    );
    let context = reconnected.request("tools/call", json!({"name": "get_session_context"}));
    assert_eq!(context["result"]["isError"], false, "{context}");
    assert_eq!(
        context["result"]["structuredContent"]["live_admission"],
        "idle"
    );
    assert_eq!(
        context["result"]["structuredContent"]["capture_mode"],
        "idle"
    );
    assert_eq!(
        context["result"]["structuredContent"]["endpoint"],
        second.url
    );
    assert!(
        context["result"]["structuredContent"]["wasm_scripts"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        context["result"]["structuredContent"]["wasm_artifacts"]["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        second
            .paths
            .lock()
            .unwrap()
            .iter()
            .filter(|path| path.as_str() == "/api/session/context")
            .count(),
        1
    );
    *second.health.lock().unwrap() = json!({"status": "ok", "instance_id": "1:100", "capture_mode": "live", "broker_connected": false});
    let unattached = reconnected.request("tools/call", json!({"name": "get_events"}));
    assert_eq!(
        unattached["result"]["structuredContent"]["code"], "native_capture_unavailable",
        "{unattached}"
    );
    assert!(tool_text(&unattached).contains("broker_connected=false"));
    let before_replacement = second.paths.lock().unwrap().len();
    *second.health.lock().unwrap() = json!({"status": "ok", "capture_mode": "live", "broker_connected": true, "instance_id": "2:200"});
    let replacement = reconnected.request("tools/call", json!({"name": "get_events"}));
    assert_eq!(replacement["result"]["isError"], true, "{replacement}");
    assert!(tool_text(&replacement).contains("backend instance changed"));
    assert_eq!(
        second.paths.lock().unwrap().len(),
        before_replacement + 1,
        "instance mismatch retired the connection before dispatch"
    );
    assert_eq!(
        second.paths.lock().unwrap().last().map(String::as_str),
        Some("/api/health")
    );
    assert_eq!(
        reconnected.exit_code(),
        Some(3),
        "replaced instance kept serving"
    );
    assert_eq!(second.paths.lock().unwrap().len(), before_replacement + 1);
    let mut invalidated = start();
    drop(_published);
    std::fs::write(&canonical, "https://example.test/secret").unwrap();
    let invalid = invalidated.request("tools/call", json!({"name": "get_health"}));
    assert_eq!(invalid["result"]["isError"], true);
    assert!(!tool_text(&invalid).contains("example.test"));
    assert_eq!(invalidated.exit_code(), Some(3));
}

#[test]
fn idle_backend_cannot_publish_the_active_live_endpoint() {
    let root = tempfile::tempdir().unwrap();
    let endpoint = root.path().join("active.endpoint");
    let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-backend"))
        .arg("--active-endpoint-file")
        .arg(&endpoint)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(!endpoint.exists());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--socket"));
}

#[test]
fn backend_replacement_after_health_cannot_receive_an_old_instances_action() {
    // Exercise the actual backend, not a model of the precondition: its port is
    // reused after MCP health succeeds and before the client dispatches a tool.
    let first = Server::start();
    let url = first.url.clone();
    let port = url::Url::parse(&url).unwrap().port().unwrap();
    let mut mcp = Mcp::start(&url, true);
    drop(first);
    let second = Server::start_on(port);
    assert_eq!(second.url, url);
    let rejected = mcp.request(
        "tools/call",
        json!({
            "name": "capture_action", "arguments": {"body": {"action": "stop"}}
        }),
    );
    assert_eq!(rejected["result"]["isError"], true, "{rejected}");
    let error: Value = serde_json::from_str(tool_text(&rejected)).unwrap();
    assert_eq!(error["http_status"], 409, "{error}");
    assert_eq!(error["code"], "state_conflict", "{error}");
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("No operation was dispatched")
    );
    let mut reconnected = Mcp::start(&url, true);
    let health = reconnected.request("tools/call", json!({"name": "get_health"}));
    assert_eq!(health["result"]["isError"], false, "{health}");
}

#[tokio::test]
async fn instance_precondition_rejects_duplicate_headers_before_body_dispatch() {
    let server = Server::start();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let health: Value = client
        .get(format!("{}/api/health", server.url))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = health["instance_id"].as_str().unwrap();
    for headers in [vec![id, id], vec![id, "0:0"], vec!["not-an-instance"]] {
        let mut request = client.post(format!("{}/api/capture/actions", server.url));
        for value in headers {
            request = request.header("x-reb-expected-instance", value);
        }
        let response = request.body("not json").send().await.unwrap();
        assert_eq!(response.status().as_u16(), 409);
        let error: Value = response.json().await.unwrap();
        assert_eq!(error["code"], "state_conflict");
    }
}

#[test]
fn live_backend_publishes_the_canonical_alias_without_idle_takeover() {
    let root = tempfile::tempdir().unwrap();
    let canonical = root.path().join("canonical.endpoint");
    let live = Server::start_config(0, Some(&canonical), None);
    assert_eq!(
        std::fs::read_to_string(&canonical).unwrap().trim(),
        live.url
    );
    let _idle = Server::start();
    assert_eq!(
        std::fs::read_to_string(&canonical).unwrap().trim(),
        live.url
    );
}
