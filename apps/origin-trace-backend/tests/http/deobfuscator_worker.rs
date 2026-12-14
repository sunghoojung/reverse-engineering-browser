//! The deobfuscator worker behind source facts: shared analysis of identical
//! bytes, queueing and cancellation, and the real worker.
use crate::support::source_facts::{
    put_source_facts_artifact, source_fact_rows, source_facts_worker, uncached,
};
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};
use std::{
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

#[cfg(unix)]
#[tokio::test]
async fn deobfuscation_reuses_the_analysis_of_identical_bytes() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let runs = directory.path().join("runs");
    let worker = directory.path().join("deobfuscation-worker");
    let source = "const value=1;";
    let reply = json!({
        "schema": "reb-deobfuscator-worker-v1",
        "ok": true,
        "parsed": true,
        "derived_source": source,
        "transformations": [],
        "transformations_truncated": false,
        "assumptions": [],
    });
    std::fs::write(
        &worker,
        format!(
            "#!/bin/sh\nIFS= read -r request\necho run >> '{}'\nprintf '%s\\n' '{reply}'\n",
            runs.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700)).unwrap();
    let server =
        Server::start_with_args(&["--deobfuscator".into(), worker.display().to_string()]).await;
    put_source_facts_artifact(&server, source.as_bytes(), "javascript");
    let get = |mode: &'static str| {
        let server = &server;
        async move {
            let path = format!("/api/deobfuscation?artifact_id=7&mode={mode}");
            let bytes =
                assert_contract_response(server.get(&path).await, "get", "/api/deobfuscation", 200)
                    .await;
            serde_json::from_slice::<Value>(&bytes).unwrap()
        }
    };
    let analysis = get("analysis").await;
    let derived = get("derived").await;
    let again = get("analysis").await;
    assert!(analysis.get("representation").is_none());
    assert_eq!(derived["representation"]["text"], source);
    assert_eq!(analysis, again);
    assert_eq!(analysis["analysis"], derived["analysis"]);
    assert_eq!(
        std::fs::read_to_string(&runs).unwrap(),
        "run\n",
        "identical bytes are analyzed once"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn source_facts_queue_behind_the_worker_and_stop_when_the_request_goes_away() {
    let directory = tempfile::tempdir().unwrap();
    let started = directory.path().join("started");
    let worker = source_facts_worker(
        directory.path(),
        &format!("printf $$ > '{}'; /bin/sleep 60", started.display()),
    );
    let server =
        Server::start_with_args(&["--deobfuscator".into(), worker.display().to_string()]).await;
    put_source_facts_artifact(&server, b"const value=1;", "javascript");
    let client = server.client.clone();
    let url = format!(
        "{}/api/source-facts?session_id=11&artifact_id=7",
        server.url
    );
    let facts = tokio::spawn(async move { client.get(url).send().await });
    let deadline = Instant::now() + Duration::from_secs(5);
    let pid = loop {
        if let Ok(pid) = std::fs::read_to_string(&started)
            && !pid.is_empty()
        {
            break pid;
        }
        assert!(
            Instant::now() < deadline,
            "Source facts worker did not start"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    // A second analysis waits for the worker instead of being refused.
    let client = server.client.clone();
    let url = format!("{}/api/deobfuscation?artifact_id=7", server.url);
    let queued = tokio::spawn(async move { client.get(url).send().await.unwrap() });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!queued.is_finished());
    // There is no deadline: the analysis runs until its request goes away,
    // which stops the worker and lets the queue move on.
    facts.abort();
    let alive = |pid: &str| {
        Command::new("/bin/kill")
            .args(["-0", pid.trim()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(&pid) {
        assert!(
            Instant::now() < deadline,
            "The abandoned facts worker kept running"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The fake worker answers nothing but facts, so the queued request ends.
    assert_eq!(queued.await.unwrap().status(), 502);
}

#[tokio::test]
#[ignore = "requires REB_SOURCE_FACTS_TEST_WORKER pointing to the built Rust/Oxc worker"]
async fn source_facts_real_worker_http_and_cli() {
    let worker =
        std::env::var("REB_SOURCE_FACTS_TEST_WORKER").expect("Set the built Rust/Oxc worker path");
    assert!(
        Path::new(&worker).is_file(),
        "Build the Rust/Oxc worker first"
    );
    let server = Server::start_with_args(&["--deobfuscator".into(), worker]).await;
    let source = "const café = 1; function f(value) { if (value) return café; return; } const g = () => f(café); g(); var dup; var dup; dup();";
    put_source_facts_artifact(&server, source.as_bytes(), "javascript");
    let path = "/api/source-facts?session_id=11&artifact_id=7";
    let bytes =
        assert_contract_response(server.get(path).await, "get", "/api/source-facts", 200).await;
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["counts"]["callables"], 2);
    let named = source_fact_rows(&server, "&table=bindings&name=CAFÉ", 200).await;
    assert_eq!(named["total"], 1);
    let café = named["rows"][0]["id"].as_u64().unwrap();
    let reads = source_fact_rows(
        &server,
        &format!("&table=operations&binding_id={café}&kind=read"),
        200,
    )
    .await;
    assert_eq!(reads["total"], 2);
    assert!(
        reads["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["name"] == "café")
    );
    // Duplicate declarations stay candidates: the call names both, and each
    // one's operations include it.
    let duplicates = source_fact_rows(&server, "&table=bindings&name=dup", 200).await;
    let ids: Vec<u64> = duplicates["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_u64().unwrap())
        .collect();
    assert_eq!(ids.len(), 2);
    let calls = source_fact_rows(&server, "&table=operations&kind=call&limit=1000", 200).await;
    let call = calls["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["detail"]["target"]["kind"] == "ambiguous")
        .expect("the duplicate call names its candidates")["id"]
        .as_u64()
        .unwrap();
    let candidates = source_fact_rows(
        &server,
        &format!("&table=bindings&candidates_of={call}"),
        200,
    )
    .await;
    let candidate_ids: Vec<u64> = candidates["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_u64().unwrap())
        .collect();
    assert_eq!(candidate_ids, ids);
    for id in ids {
        let uses = source_fact_rows(
            &server,
            &format!("&table=operations&binding_id={id}&kind=call"),
            200,
        )
        .await;
        assert_eq!(uses["total"], 1);
        assert_eq!(uses["rows"][0]["id"], call);
    }
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "get_source_facts",
            "--base-url",
            &server.url,
            "--param",
            "session_id=11",
            "--param",
            "artifact_id=7",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        uncached(serde_json::from_slice::<Value>(&output.stdout).unwrap()),
        uncached(value)
    );
    // The same verified bytes, scoped to the innermost callable body holding a
    // cursor. The worker selects the analysis unit; the adapter checks the claim.
    let cursor = source.find("return café").unwrap();
    let bytes = assert_contract_response(
        server
            .get(&format!(
                "{path}&region_start_byte={cursor}&region_end_byte={cursor}"
            ))
            .await,
        "get",
        "/api/source-facts",
        200,
    )
    .await;
    let scoped: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(scoped["ok"], true);
    assert_eq!(scoped["coverage"]["status"], "partial");
    let analyzed = &scoped["coverage"]["analyzed_range"];
    assert_eq!(
        &source[analyzed["start"].as_u64().unwrap() as usize
            ..analyzed["end"].as_u64().unwrap() as usize],
        "{ if (value) return café; return; }"
    );
    assert_eq!(scoped["counts"]["callables"], 1);
    let region = format!("&region_start_byte={cursor}&region_end_byte={cursor}");
    let bindings =
        source_fact_rows(&server, &format!("{region}&table=bindings&name=value"), 200).await;
    assert_eq!(bindings["total"], 1);
    let operations = source_fact_rows(
        &server,
        &format!("{region}&table=operations&limit=1000"),
        200,
    )
    .await;
    // The closed table of the selected body resolves its own parameter; the
    // outer declaration this report skipped stays an explicit unknown.
    let resolution = |name: &str| {
        operations["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|op| op["detail"]["target"]["name"] == name)
            .map(|op| op["detail"]["target"]["resolution"].clone())
            .collect::<Vec<_>>()
    };
    assert!(resolution("value").iter().all(|r| r == "lexical-only"));
    assert!(!resolution("value").is_empty());
    assert!(
        resolution("café")
            .iter()
            .all(|r| r == "outside-analyzed-region")
    );
    assert!(!resolution("café").is_empty());

    put_source_facts_artifact(&server, b"function broken(", "javascript");
    let bytes =
        assert_contract_response(server.get(path).await, "get", "/api/source-facts", 200).await;
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["ok"], false);
    assert_eq!(value["coverage"]["status"], "unavailable");
    for table in ["scopes", "bindings", "callables", "regions", "operations"] {
        assert_eq!(value["counts"][table], 0);
    }
}
