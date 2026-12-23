//! reb-api against the backend: error reasons, HTTP 200 application
//! failures, legacy and foreign responses, offline discovery and the
//! read-only mode.
use crate::support::{Server, assert_contract_response, specification};
use serde_json::{Value, json};
use std::{
    process::Command,
    time::{Duration, Instant},
};

#[tokio::test]
async fn error_reasons_preserve_http_text_targets_limits_and_cli_contracts() {
    let missing = tempfile::tempdir().unwrap();
    let server = Server::start_with_args(&[
        "--decoder".into(),
        missing.path().join("missing-helper").display().to_string(),
    ])
    .await;
    for (route, body, status, code, text) in [
        (
            "/api/decoder/actions",
            json!({"action":"jwt_inspect","protocol_version":1,"token":"synthetic_private_token"}),
            503,
            "dependency_unavailable",
            "The native decoder executable is unavailable",
        ),
        (
            "/api/decoder/actions",
            json!({"action":"jwt_verify","protocol_version":1,"token":"synthetic_private_token","secret":""}),
            400,
            "invalid_request",
            "JWT HMAC secret is empty, oversized, or contains controls",
        ),
        (
            "/api/native-console/actions",
            json!({"action":"targets","session_id":"1"}),
            409,
            "state_conflict",
            "Start a native console session first: send start with an authorized URL. No command was sent.",
        ),
    ] {
        let response = server.action(route, body).await;
        let bytes = assert_contract_response(response, "post", route, status).await;
        let result: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(result["code"], code);
        assert_eq!(result["error"], text);
        assert_eq!(result["details"], json!({}));
        assert!(!result.to_string().contains("synthetic_private"));
        assert!(result.get("retryable").is_none());
    }
    // Removed operations are not CLI-discoverable and never reach transport.
    for operation in ["debugger_action", "get_debugger", "get_debugger_source"] {
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args(["describe", operation])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("Unknown operation"));
    }
    let spec = specification();
    let validator = jsonschema::validator_for(
        &json!({"$ref":"#/components/schemas/Error", "components":spec["components"]}),
    )
    .unwrap();
    for patch in [
        json!({"credentials":"synthetic_private_token"}),
        json!({"phase":"invented"}),
        json!({"cause":"raw captured diagnostic"}),
    ] {
        assert!(
            validator
                .validate(&json!({"error":"failure","code":"unspecified","details":patch}))
                .is_err()
        );
    }
    assert!(
        validator
            .validate(&json!({"error":"failure","code":"invented","details":{}}))
            .is_err()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn http_200_application_failures_have_reasons_and_keep_cli_transport_exit_status() {
    use std::os::unix::fs::PermissionsExt;
    let helper_root = tempfile::tempdir().unwrap();
    let helper = helper_root.path().join("analyst-fixture");
    let failure = json!({"protocol_version":1,"run_id":1,"script_id":1,"library_generation":1,
        "ok":false,"outcome":"failed","result_type":"error","result_text":"","result_truncated":false,
        "logs":[],"logs_truncated":false,"duration_ms":1,"error":"Synthetic application failure"});
    std::fs::write(
        &helper,
        format!("#!/bin/sh\n/bin/cat >/dev/null\nprintf '%s\\n' '{failure}'\n"),
    )
    .unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let decoder = helper_root.path().join("decoder-fixture");
    let rejected_token = json!({"protocol_version":1,"ok":false,"algorithm":"","signature_status":"invalid","header_json":"","payload_json":"","token_bytes":12,"signature_bytes":0,"error":"Synthetic token failure"});
    std::fs::write(
        &decoder,
        format!("#!/bin/sh\n/bin/cat >/dev/null\nprintf '%s\\n' '{rejected_token}'\n"),
    )
    .unwrap();
    std::fs::set_permissions(&decoder, std::fs::Permissions::from_mode(0o700)).unwrap();
    let server = Server::start_with_args(&[
        "--analyst-runner".into(),
        helper.display().to_string(),
        "--decoder".into(),
        decoder.display().to_string(),
    ])
    .await;
    let response = server
        .action(
            "/api/decoder/actions",
            json!({"action":"jwt_inspect","protocol_version":1,"token":"private_fixture_token"}),
        )
        .await;
    let bytes = assert_contract_response(response, "post", "/api/decoder/actions", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["code"], "application_failed");
    assert_eq!(result["details"], json!({}));
    assert!(!result.to_string().contains("private_fixture_token"));
    for (key, value) in rejected_token.as_object().unwrap() {
        assert_eq!(&result[key], value);
    }

    let saved = server.action("/api/local-analyst/actions", json!({"action":"replace_local_analyst_workspace","expected_generation":0,
        "folders":[{"id":1,"name":"Analyst Workspace","parent_id":null}],"files":[{"id":1,"folder_id":1,"name":"Fixture","kind":"analyst-script","language":"javascript","content":"return 1;"}]})).await;
    assert_eq!(saved.status(), 200, "{}", saved.text().await.unwrap());
    let request = json!({"action":"run_local_analyst_script","protocol_version":2,"run_id":1,"script_id":1,"library_generation":1,"source":"return 1;",
        "variables":{},"evidence":{"events":[],"artifacts":[],"trace_edges":[],"signal_profiles":[],"vm_analysis":null,"selected_artifact":null,"summary":{}},"confirmed":true,"confirmed_sensitive":false});
    let response = server
        .action("/api/local-analyst/actions", request.clone())
        .await;
    let bytes = assert_contract_response(response, "post", "/api/local-analyst/actions", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["code"], "application_failed");
    assert_eq!(result["details"], json!({"phase":"worker"}));
    for (key, value) in failure.as_object().unwrap() {
        assert_eq!(&result[key], value);
    }

    let body = server.root.path().join("request.json");
    std::fs::write(&body, request.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "analyst_action",
            "--json-errors",
            "--base-url",
            &server.url,
            "--body-file",
        ])
        .arg(&body)
        .output()
        .unwrap();
    assert!(output.status.success());
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["ok"], false);
    assert_eq!(result["outcome"], "failed");
    assert_eq!(result["code"], "application_failed");

    // The synthetic helper consumes input but neither evaluates source nor
    // replies. A run has no deadline, so only cancellation ends it.
    std::fs::write(
        &helper,
        "#!/bin/sh\n/bin/cat >/dev/null\nexec /bin/sleep 60\n",
    )
    .unwrap();

    let client = server.client.clone();
    let url = format!("{}/api/local-analyst/actions", server.url);
    let pending =
        tokio::spawn(async move { client.post(url).json(&request).send().await.unwrap() });
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let state: Value = server
            .get("/api/local-analyst/runner")
            .await
            .json()
            .await
            .unwrap();
        if state["active_run_id"] == 1 {
            break;
        }
        assert!(Instant::now() < deadline, "Fixture run never became active");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        server
            .action(
                "/api/local-analyst/actions",
                json!({"action":"cancel_local_analyst_script","run_id":1})
            )
            .await
            .status(),
        200
    );
    let response = pending.await.unwrap();
    let bytes = assert_contract_response(response, "post", "/api/local-analyst/actions", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["ok"], false);
    assert_eq!(result["outcome"], "cancelled");
    assert_eq!(result["code"], "cancelled");
    assert_eq!(result["details"], json!({"phase":"worker"}));
}

#[tokio::test]
async fn cli_json_errors_handle_legacy_foreign_and_incomplete_http_responses() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn call(body: Vec<u8>, extra_length: usize, structured: bool) -> std::process::Output {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            loop {
                request.push(stream.read_u8().await.unwrap());
                if request.ends_with(b"\r\n\r\n") {
                    break;
                }
                assert!(request.len() < 8192);
            }
            stream.write_all(format!("HTTP/1.1 409 Conflict\r\nContent-Type: application/json\r\nX-Secret: private_header\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()+extra_length).as_bytes()).await.unwrap();
            // An oversized response can be closed by the bounded CLI reader.
            let _ = stream.write_all(&body).await;
        });
        let output = tokio::task::spawn_blocking(move || {
            let mut cli = Command::new(env!("CARGO_BIN_EXE_reb-api"));
            cli.args(["call", "get_health", "--base-url", &url]);
            if structured {
                cli.arg("--json-errors");
            }
            cli.output().unwrap()
        })
        .await
        .unwrap();
        server.await.unwrap();
        output
    }
    let legacy = serde_json::to_vec(&json!({"error":"雪".repeat(700)})).unwrap();
    let output = call(legacy.clone(), 0, false).await;
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        format!(
            "HTTP 409: {}\n",
            String::from_utf8_lossy(&legacy)
                .chars()
                .take(500)
                .collect::<String>()
        )
    );
    let output = call(legacy, 0, true).await;
    assert_eq!(output.status.code(), Some(1));
    let value: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(value["error"].as_str().unwrap().len(), 2046);
    assert_eq!(value["error_truncated"], true);
    assert_eq!(value["code"], "unspecified");
    assert_eq!(value["http_status"], 409);

    for body in [b"<html>private_body</html>".to_vec(),b"{private_body".to_vec(),
        serde_json::to_vec(&json!({"error":{},"code":"foreign","details":{"raw":"private_body"}})).unwrap(),
        serde_json::to_vec(&json!({"error":"Known message","code":"state_conflict","details":{"raw":"private_body"}})).unwrap()] {
        let output = call(body,0,true).await;
        assert_eq!(output.status.code(),Some(1));
        assert!(output.stdout.is_empty());
        let value: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(value["http_status"],409);
        assert_eq!(value["details"],json!({}));
        assert!(!value.to_string().contains("private"));
        assert_eq!(value.as_object().unwrap().len(),5);
    }
    for (body, extra_length, message) in [
        (
            b"{private_body".to_vec(),
            100,
            "API error response could not be read",
        ),
        (
            vec![b'x'; 64 * 1024 * 1024 + 1],
            0,
            "API response exceeds 64 MiB",
        ),
    ] {
        let output = call(body, extra_length, true).await;
        assert_eq!(output.status.code(), Some(2));
        let value: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(
            value,
            json!({"http_status":409,"code":"unspecified","details":{},"error":message,"error_truncated":false})
        );
    }
}

#[test]
fn cli_json_discovery_is_offline_and_preserves_legacy_list() {
    let cli = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty());
        output.stdout
    };
    let discovery: Value = serde_json::from_slice(&cli(&["list", "--json"])).unwrap();
    assert_eq!(discovery["format"], "reb-api-discovery-v1");
    assert_eq!(
        discovery["execution_policy"],
        specification()["x-reb-execution-policy"]
    );
    let rows = discovery["operations"].as_array().unwrap();
    let legacy = String::from_utf8(cli(&["list"])).unwrap();
    assert_eq!(legacy.lines().count(), rows.len());
    for (line, row) in legacy.lines().zip(rows) {
        assert_eq!(
            line,
            format!(
                "{}\t{}\t{}",
                row["operation_id"].as_str().unwrap(),
                row["method"].as_str().unwrap(),
                row["path"].as_str().unwrap()
            )
        );
        assert!(row["execution"].is_object());
        assert!(row["read_only_eligible"].is_boolean());
    }
    for (id, eligible) in [
        ("get_origin_trace", true),
        ("compare_evidence_packages", true),
        ("get_vm_analysis", false),
        ("get_native_console", false),
    ] {
        assert_eq!(
            rows.iter().find(|row| row["operation_id"] == id).unwrap()["read_only_eligible"],
            eligible
        );
    }
}

#[test]
fn cli_read_only_rejects_mutation_unknowns_and_effectful_gets_before_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let endpoint = root.path().join("endpoint");
    std::fs::write(&endpoint, &url).unwrap();
    let output_file = root.path().join("must-not-be-created.json");
    for operation in [
        "capture_action",
        "debugger_action",
        "analyst_action",
        "decoder_action",
        "native_console_action",
        "replace_api_collection",
        "get_native_console",
        "get_vm_analysis",
        "get_debugger_source",
        "get_deobfuscation",
        "get_source_facts",
        "list_source_fact_rows",
        "unknown_operation",
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args(["call", operation, "--read-only", "--endpoint-file"])
            .arg(&endpoint)
            .arg("--body-file")
            .arg(root.path().join("missing-input.json"))
            .arg("--output")
            .arg(&output_file)
            .args(["--timeout", "0.1"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{operation}: {output:?}");
        assert!(output.stdout.is_empty());
        let error = String::from_utf8(output.stderr).unwrap();
        if matches!(
            operation,
            "unknown_operation" | "debugger_action" | "get_debugger_source"
        ) {
            assert!(error.contains("Unknown operation"), "{error}");
        } else {
            assert!(error.contains("--read-only rejects operation"), "{error}");
            assert!(error.contains("No request was sent"), "{error}");
        }
        assert!(!output_file.exists());
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "Rejected operation must never reach the selected endpoint: {operation}"
        );
    }
    let missing_endpoint = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["call", "capture_action", "--read-only", "--endpoint-file"])
        .arg(root.path().join("missing-endpoint"))
        .arg("--body-file")
        .arg(root.path().join("missing-input.json"))
        .output()
        .unwrap();
    assert_eq!(missing_endpoint.status.code(), Some(2));
    assert!(missing_endpoint.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&missing_endpoint.stderr)
            .contains("--read-only rejects operation capture_action")
    );
    // Without a session the answer says so, and how to get to one.
    let no_session = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["call", "get_health", "--endpoint-file"])
        .arg(root.path().join("missing-endpoint"))
        .output()
        .unwrap();
    assert!(!no_session.status.success());
    let error = String::from_utf8_lossy(&no_session.stderr);
    for part in [
        "has ended or never started",
        "reb-api session start",
        "No request was sent",
    ] {
        assert!(error.contains(part), "{part}: {error}");
    }
}

#[tokio::test]
async fn cli_read_only_malformed_response_is_not_replayed_and_default_calls_still_work() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for (guard, response, redirect) in [
        (true, "<html>UNTRUSTED_FIXTURE</html>", false),
        (true, "{}", true),
        (false, "{\"fixture\":true}", false),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let root = tempfile::tempdir().unwrap();
        let body = root.path().join("action.json");
        std::fs::write(&body, br#"{"action":"clear"}"#).unwrap();
        let status_headers = if redirect {
            // This local GET can retire a native session. Following the redirect
            // would escape the operation whose metadata the CLI checked.
            format!("307 Temporary Redirect\r\nLocation: {url}/api/native-console")
        } else {
            "200 OK".to_owned()
        };
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut headers = Vec::new();
            while !headers.ends_with(b"\r\n\r\n") {
                headers.push(stream.read_u8().await.unwrap());
                assert!(headers.len() < 8192);
            }
            let request = String::from_utf8(headers).unwrap();
            let length = request
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|value| value.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            assert!(length < 1024);
            let mut body = vec![0; length];
            stream.read_exact(&mut body).await.unwrap();
            stream.write_all(format!("HTTP/1.1 {status_headers}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).as_bytes()).await.unwrap();
            stream.shutdown().await.unwrap();
            (listener, request, body)
        });
        let output = tokio::task::spawn_blocking(move || {
            let mut cli = Command::new(env!("CARGO_BIN_EXE_reb-api"));
            cli.args([
                "call",
                if guard {
                    "get_health"
                } else {
                    "capture_action"
                },
                "--base-url",
                &url,
                "--timeout",
                "1",
            ]);
            if guard {
                cli.arg("--read-only");
            } else {
                cli.arg("--body-file").arg(body);
            }
            cli.output().unwrap()
        })
        .await
        .unwrap();
        let (listener, request, body) = tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .expect("The synthetic server must finish even when CLI preflight fails")
            .unwrap();
        if guard {
            assert_eq!(
                output.status.code(),
                Some(if redirect { 1 } else { 2 }),
                "{output:?}"
            );
            assert!(output.stdout.is_empty());
            assert!(!String::from_utf8_lossy(&output.stderr).contains("UNTRUSTED_FIXTURE"));
            assert!(request.starts_with("GET /api/health HTTP/1.1"));
            assert!(body.is_empty());
        } else {
            assert!(output.status.success(), "{output:?}");
            assert_eq!(
                serde_json::from_slice::<Value>(&output.stdout).unwrap(),
                json!({"fixture":true})
            );
            assert!(request.starts_with("POST /api/capture/actions HTTP/1.1"));
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({"action":"clear"})
            );
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err(),
            "The CLI must never retry requests or follow redirects"
        );
    }
}

/// A backend that never answers, or stops in the middle of its answer, ends
/// with this client's own timeout. The message has to say so: "error sending
/// request" reads as if the backend had failed.
#[tokio::test]
async fn cli_names_its_own_timeout() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn call(started: &'static str, args: &'static [&'static str]) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
            }
            stream.write_all(started.as_bytes()).await.unwrap();
            std::future::pending::<()>().await;
        });
        let output = tokio::task::spawn_blocking(move || {
            Command::new(env!("CARGO_BIN_EXE_reb-api"))
                .arg("call")
                .args(args)
                .args(["--base-url", &url, "--timeout", "0.5"])
                .output()
                .unwrap()
        })
        .await
        .unwrap();
        server.abort();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        String::from_utf8(output.stderr).unwrap()
    }
    for (started, args) in [
        ("", &["get_requests"][..]),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n{",
            &["get_requests"],
        ),
        (
            "HTTP/1.1 409 Conflict\r\nContent-Length: 9\r\n\r\n{",
            &["get_requests", "--json-errors"],
        ),
    ] {
        let said = call(started, args).await;
        assert!(
            said.contains("reb-api stopped waiting after 0.5 s, its own --timeout."),
            "{said}"
        );
        assert!(said.contains("larger --timeout SECONDS"), "{said}");
        assert!(said.contains("get_health"), "{said}");
        assert!(!said.contains("error sending request"), "{said}");
    }
    // A wait the call asks for is added to the timeout, and named beside it.
    let said = call("", &["wait_for_events", "--param", "timeout_ms=250"]).await;
    assert!(
        said.contains(
            "after 0.75 s: its own --timeout of 0.5 s plus the 0.25 s this call asked to wait."
        ),
        "{said}"
    );
}
