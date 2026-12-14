//! The session context and the lifetime of an owned backend.
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};
use std::{
    process::Command,
    time::{Duration, Instant},
};

#[tokio::test]
async fn compact_session_context_and_action_errors_are_bounded_and_explicit() {
    let server = Server::start_with_helper_canaries(true).await;
    let response = server.get("/api/session/context").await;
    let etag = response.headers()["etag"].to_str().unwrap().to_owned();
    let bytes = assert_contract_response(response, "get", "/api/session/context", 200).await;
    assert!(bytes.len() < 8192);
    let context: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(context["endpoint"], server.url);
    assert_eq!(context["capture_mode"], "idle");
    assert_eq!(context["live_admission"], "idle");
    assert_eq!(context["debugger_state"], "unavailable");
    assert_eq!(context["broker_connected"], false);
    assert_eq!(context["target"], Value::Null);
    assert_eq!(context["allow_effects"], Value::Null);
    assert_eq!(context["effects_admission"], "caller_specific_unknown");
    assert!(context["wasm_scripts"].as_array().unwrap().is_empty());
    assert!(
        context["wasm_artifacts"]["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let health: Value = server.get("/api/health").await.json().await.unwrap();
    assert_eq!(context["instance_id"], health["instance_id"]);
    assert_ne!(context["instance_id"], Value::Null);
    let response = server
        .client
        .get(format!("{}/api/session/context", server.url))
        .header("If-None-Match", &etag)
        .send()
        .await
        .unwrap();
    assert_contract_response(response, "get", "/api/session/context", 304).await;
    assert_contract_response(
        server.get("/api/session/context?unexpected=1").await,
        "get",
        "/api/session/context",
        400,
    )
    .await;
    for (path, valid) in [("/api/capture/actions", "stop")] {
        for body in [json!({}), json!({"action":"secret_canary"})] {
            let bytes =
                assert_contract_response(server.action(path, body).await, "post", path, 400).await;
            let error: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(error["code"], "invalid_request");
            assert!(
                error["details"]["allowed_actions"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(valid))
            );
            assert!(!String::from_utf8(bytes).unwrap().contains("secret_canary"));
        }
        let bytes = assert_contract_response(
            server.action(path, json!({"action":valid})).await,
            "post",
            path,
            409,
        )
        .await;
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap()["code"],
            "idle_backend"
        );
    }
    let missing: Value = server
        .action("/api/capture/actions", json!({"action":"clear"}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(missing["details"]["missing_fields"], json!(["confirm"]));
    assert!(
        !server
            .root
            .path()
            .join("unexpected-helper.sh.invoked")
            .exists()
    );
}

/// A private backend started with `--owner-pid` stops, and retires its
/// endpoint, once the process that started it is gone.
#[cfg(unix)]
#[test]
fn owned_backend_stops_when_its_owner_exits() {
    let root = tempfile::tempdir().unwrap();
    let endpoint = root.path().join("endpoint");
    let output = Command::new("/bin/sh")
        .arg("-c")
        .arg(
            r#"backend="$1"; shift
"$backend" --owner-pid $$ "$@" >/dev/null 2>&1 &
pid=$!
i=0; while [ ! -s "$ENDPOINT" ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i + 1)); done
[ -s "$ENDPOINT" ] && echo "$pid""#,
        )
        .arg("sh")
        .arg(env!("CARGO_BIN_EXE_origin-trace-backend"))
        .args(["--port", "0", "--endpoint-file"])
        .arg(&endpoint)
        .arg("--store")
        .arg(root.path().join("events.jsonl"))
        .arg("--artifacts")
        .arg(root.path().join("artifacts"))
        .arg("--api-collection")
        .arg(root.path().join("collection.json"))
        .arg("--local-analyst")
        .arg(root.path().join("analyst.json"))
        .env("ENDPOINT", &endpoint)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "the owned backend published no endpoint"
    );
    let pid: i32 = String::from_utf8(output.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while unsafe { libc::kill(pid, 0) } == 0 {
        assert!(
            Instant::now() < deadline,
            "the owned backend outlived its owner"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!endpoint.exists(), "the endpoint is retired on the way out");
}
