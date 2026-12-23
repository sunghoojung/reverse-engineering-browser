//! Source facts over HTTP and the CLI: exact identity and coverage, an
//! unavailable or invalid worker, and region requests.
//! The end-to-end run through the real worker is in `deobfuscator_worker.rs`.
use crate::support::source_facts::{
    put_source_facts_artifact, source_fact_rows, source_facts_document, source_facts_worker,
    uncached,
};
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};
use std::process::Command;

#[cfg(unix)]
#[tokio::test]
async fn source_facts_http_and_cli_preserve_exact_identity_and_coverage() {
    let directory = tempfile::tempdir().unwrap();
    let response_path = directory.path().join("response.json");
    let worker = source_facts_worker(
        directory.path(),
        &format!("/bin/cat '{}'", response_path.display()),
    );
    let server =
        Server::start_with_args(&["--deobfuscator".into(), worker.display().to_string()]).await;
    let source = "const café = 1; café;";
    let mut document = source_facts_document(source);
    document["bindings"] =
        json!([{"id":0,"scope_id":0,"name":"café","range":{"start":6,"end":11},"kind":"const"}]);
    document["operations"] = json!([{"id":0,"region_id":0,"order":0,"range":{"start":17,"end":22},"kind":"read","detail":{"target":{"kind":"binding","binding_ids":[0],"resolution":"lexical-only","name":"café"}}}]);
    let artifact = put_source_facts_artifact(&server, source.as_bytes(), "javascript");
    std::fs::write(&response_path, document.to_string()).unwrap();
    let path = "/api/source-facts?session_id=11&artifact_id=7";
    let bytes =
        assert_contract_response(server.get(path).await, "get", "/api/source-facts", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    let mut expected_identity = artifact.clone();
    expected_identity
        .as_object_mut()
        .unwrap()
        .remove("content_path");
    assert_eq!(result["source"], expected_identity);
    assert_eq!(result["source_bytes"], source.len());
    assert_eq!(result["cached"], false);
    assert_eq!(
        result["counts"],
        json!({"scopes":1,"bindings":1,"callables":0,"regions":1,"operations":1,"frontiers":0})
    );
    // Rows come in pages from the admitted report, which a second request
    // for the same bytes reuses.
    let bindings = source_fact_rows(&server, "&table=bindings", 200).await;
    assert_eq!(bindings["rows"], document["bindings"]);
    assert_eq!(bindings["total"], 1);
    assert_eq!(bindings["source"], expected_identity);
    let operations = source_fact_rows(&server, "&table=operations", 200).await;
    assert_eq!(operations["rows"], document["operations"]);
    assert_eq!(operations["bindings"], document["bindings"]);
    for (query, total) in [
        ("&table=operations&binding_id=0", 1),
        ("&table=operations&binding_id=0&kind=read", 1),
        ("&table=operations&binding_id=0&kind=write", 0),
        ("&table=operations&kind=read", 1),
        ("&table=operations&offset=1", 1),
        ("&table=bindings&name=CAF", 1),
        ("&table=bindings&name=zzz", 0),
        ("&table=frontiers", 0),
    ] {
        let page = source_fact_rows(&server, query, 200).await;
        assert_eq!(page["total"], total, "{query}");
    }
    assert!(
        source_fact_rows(&server, "&table=operations&offset=1", 200).await["rows"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    for query in [
        "",
        "&table=nope",
        "&table=operations&binding_id=9",
        "&table=operations&name=a",
        "&table=bindings&kind=read",
        "&table=operations&kind=reads",
        "&table=bindings&candidates_of=0",
        "&table=operations&limit=x",
        "&table=operations&offset=01",
        "&table=operations&extra=1",
    ] {
        source_fact_rows(&server, query, 400).await;
    }
    let again =
        assert_contract_response(server.get(path).await, "get", "/api/source-facts", 200).await;
    let again: Value = serde_json::from_slice(&again).unwrap();
    assert_eq!(again["cached"], true);
    assert_eq!(uncached(again), uncached(result.clone()));
    assert_eq!(
        std::fs::read(server.root.path().join(format!(
            "artifacts/blobs/{}.bin",
            artifact["sha256"].as_str().unwrap()
        )))
        .unwrap(),
        source.as_bytes()
    );

    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["list"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("get_source_facts")
    );
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["describe", "get_source_facts"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let description: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(description["components"]["schemas"]["JavaScriptSourceFacts"].is_object());
    assert_eq!(
        description["x-reb-execution"]["effects"],
        json!(["analysis", "process-launch"])
    );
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
        uncached(result.clone())
    );
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["describe", "list_source_fact_rows"])
        .output()
        .unwrap();
    assert!(output.status.success());

    // Each case has its own bytes: the same bytes would reuse the report.
    for (status, ok) in [("partial", true), ("unavailable", false)] {
        let variant = format!("{source}{}", " ".repeat(if ok { 1 } else { 2 }));
        put_source_facts_artifact(&server, variant.as_bytes(), "javascript");
        let mut partial = source_facts_document(&variant);
        partial["coverage"] = json!({"status":status,"diagnostics":["Synthetic coverage limit"],"frontiers":[{"range":{"start":0,"end":variant.len()},"reason":"unsupported-expression-effects"}],"analyzed_range":{"start":0,"end":variant.len()}});
        partial["ok"] = json!(ok);
        if status == "unavailable" {
            for table in ["scopes", "bindings", "callables", "regions", "operations"] {
                partial[table] = json!([]);
            }
        }
        std::fs::write(&response_path, partial.to_string()).unwrap();
        let bytes =
            assert_contract_response(server.get(path).await, "get", "/api/source-facts", 200).await;
        let result: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            result["coverage"],
            json!({"status":status,"diagnostics":["Synthetic coverage limit"],"analyzed_range":{"start":0,"end":variant.len()}})
        );
        assert_eq!(result["counts"]["frontiers"], 1);
        assert_eq!(result["ok"], ok);
        let frontiers = source_fact_rows(&server, "&table=frontiers", 200).await;
        assert_eq!(frontiers["rows"], partial["coverage"]["frontiers"]);
    }
    put_source_facts_artifact(&server, source.as_bytes(), "javascript");
    for query in [
        "",
        "?artifact_id=7",
        "?session_id=11",
        "?session_id=011&artifact_id=7",
        "?session_id=11&artifact_id=07",
        "?session_id=11&artifact_id=7&artifact_id=7",
        "?session_id=11&artifact_id=7&script_id=1",
        "?session_id=11&artifact_id=7&process_id=1",
    ] {
        assert_contract_response(
            server.get(&format!("/api/source-facts{query}")).await,
            "get",
            "/api/source-facts",
            400,
        )
        .await;
    }
    for query in [
        "?session_id=12&artifact_id=7",
        "?session_id=11&artifact_id=8",
    ] {
        assert_contract_response(
            server.get(&format!("/api/source-facts{query}")).await,
            "get",
            "/api/source-facts",
            404,
        )
        .await;
    }
    put_source_facts_artifact(&server, source.as_bytes(), "wasm");
    assert_eq!(server.get(path).await.status(), 400);
    put_source_facts_artifact(&server, b"const invalid=\xff;", "javascript");
    assert_eq!(server.get(path).await.status(), 400);
    // No size bound: a source past the old 4 MiB cap is analyzed.
    let large = " ".repeat(24 * 1024 * 1024 + 1);
    put_source_facts_artifact(&server, large.as_bytes(), "javascript");
    std::fs::write(&response_path, source_facts_document(&large).to_string()).unwrap();
    let bytes =
        assert_contract_response(server.get(path).await, "get", "/api/source-facts", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["source_bytes"], large.len());
    let artifact = put_source_facts_artifact(&server, source.as_bytes(), "javascript");
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n{artifact}\n").as_bytes(),
    );
    assert_eq!(server.get(path).await.status(), 500);
    put_source_facts_artifact(&server, source.as_bytes(), "javascript");
    server.file(
        &format!(
            "artifacts/blobs/{}.bin",
            artifact["sha256"].as_str().unwrap()
        ),
        &vec![b' '; source.len()],
    );
    assert_eq!(server.get(path).await.status(), 500);

    // Source mode accepts an empty verified program without substituting text.
    put_source_facts_artifact(&server, b"", "javascript");
    std::fs::write(&response_path, source_facts_document("").to_string()).unwrap();
    assert_contract_response(server.get(path).await, "get", "/api/source-facts", 200).await;
}

#[cfg(unix)]
#[tokio::test]
async fn source_facts_reject_unavailable_or_invalid_worker_without_fallback() {
    let directory = tempfile::tempdir().unwrap();
    let response_path = directory.path().join("response.json");
    let worker = source_facts_worker(
        directory.path(),
        &format!("/bin/cat '{}'", response_path.display()),
    );
    let server =
        Server::start_with_args(&["--deobfuscator".into(), worker.display().to_string()]).await;
    let source = "const café = 1; café;";
    put_source_facts_artifact(&server, source.as_bytes(), "javascript");
    let path = "/api/source-facts?session_id=11&artifact_id=7";
    let valid = source_facts_document(source);
    for invalid in [
        json!({}),
        {
            let mut v = valid.clone();
            v["scopes"][0]["parent_id"] = json!(0);
            v
        },
        {
            let mut v = valid.clone();
            v["regions"][0]["parent_id"] = json!(0);
            v
        },
        {
            let mut v = valid.clone();
            v["operations"] = json!([
            {"id":0,"region_id":0,"order":0,"range":{"start":0,"end":0},"kind":"literal","detail":{"identity":"original-bytes"}},
            {"id":1,"region_id":0,"order":0,"range":{"start":0,"end":0},"kind":"literal","detail":{"identity":"original-bytes"}}]);
            v
        },
        {
            let mut v = valid.clone();
            v["operations"] = json!([
            {"id":0,"region_id":0,"order":0,"range":{"start":0,"end":0},"kind":"invented","detail":{}}]);
            v
        },
        {
            let mut v = valid.clone();
            v["operations"] = json!([
            {"id":0,"region_id":0,"order":0,"range":{"start":0,"end":0},"kind":"literal","detail":{"identity":"original-bytes","unbounded":["not a fact"]}}]);
            v
        },
        {
            let mut v = valid.clone();
            v["operations"] = json!([
            {"id":0,"region_id":0,"order":0,"range":{"start":0,"end":0},"kind":"read","detail":{"target":{"kind":"binding","binding_ids":[],"resolution":"lexical-only","name":"café"}}}]);
            v
        },
        {
            let mut v = valid.clone();
            v["source_bytes"] = json!(0);
            v
        },
        {
            let mut v = valid.clone();
            v["offset_unit"] = json!("utf-16");
            v
        },
        {
            let mut v = valid.clone();
            v["scopes"][0]["range"]["end"] = json!(10);
            v
        },
        {
            let mut v = valid.clone();
            v["scopes"][0]["parent_id"] = json!(12);
            v
        },
        {
            let mut v = valid.clone();
            v["regions"][0]["callable_id"] = json!(12);
            v
        },
        {
            let mut v = valid.clone();
            v["scopes"] = json!([v["scopes"][0], v["scopes"][0]]);
            v
        },
        {
            let mut v = valid.clone();
            v["coverage"]["truncated"] = json!(true);
            v
        },
        {
            // An unscoped request must analyze the whole verified source.
            let mut v = valid.clone();
            v["coverage"]["analyzed_range"] = json!({"start":1,"end":source.len()});
            v["coverage"]["status"] = json!("partial");
            v
        },
        {
            let mut v = valid.clone();
            v["coverage"]["analyzed_range"] = json!({"start":0,"end":source.len() + 1});
            v
        },
        {
            let mut v = valid.clone();
            v["coverage"]
                .as_object_mut()
                .unwrap()
                .remove("analyzed_range");
            v
        },
        {
            let mut v = valid.clone();
            v["ok"] = json!(false);
            v
        },
        {
            let mut v = valid.clone();
            v["operations"] = json!([{"id":0,"region_id":0,"order":0,"range":{"start":0,"end":0},"kind":"read","detail":{"target":{"binding_ids":[99]}}}]);
            v
        },
    ] {
        std::fs::write(&response_path, invalid.to_string()).unwrap();
        let bytes =
            assert_contract_response(server.get(path).await, "get", "/api/source-facts", 502).await;
        assert!(!String::from_utf8_lossy(&bytes).contains("café"));
    }
    std::fs::write(&response_path, b"not json").unwrap();
    assert_eq!(server.get(path).await.status(), 502);
    source_facts_worker(directory.path(), "exit 1");
    assert_eq!(server.get(path).await.status(), 502);
    std::fs::remove_file(&worker).unwrap();
    assert_contract_response(server.get(path).await, "get", "/api/source-facts", 503).await;
}

#[cfg(unix)]
#[tokio::test]
async fn source_facts_region_narrows_analysis_without_weakening_coverage() {
    let directory = tempfile::tempdir().unwrap();
    let response_path = directory.path().join("response.json");
    let request_path = directory.path().join("request.json");
    let worker = source_facts_worker(
        directory.path(),
        &format!(
            "printf '%s' \"$request\" > '{}'; /bin/cat '{}'",
            request_path.display(),
            response_path.display()
        ),
    );
    let server =
        Server::start_with_args(&["--deobfuscator".into(), worker.display().to_string()]).await;
    let source = "var o=1; function f(a){ return a+o; }";
    let declaration = source.find("function").unwrap();
    let body = source.find('{').unwrap();
    put_source_facts_artifact(&server, source.as_bytes(), "javascript");

    // One callable body: the enclosing structure is retained, the skipped
    // prefix is an explicit frontier, and `o` never resolves against the glue
    // scope this report did not analyze.
    let mut scoped = source_facts_document(source);
    scoped["coverage"] = json!({"status":"partial",
        "diagnostics":["analysis covered coverage.analyzed_range only; omitted syntax remains unknown"],
        "frontiers":[{"range":{"start":0,"end":declaration},"reason":"outside-analyzed-region"}],
        "analyzed_range":{"start":body,"end":source.len()}});
    scoped["scopes"] = json!([
        {"id":0,"parent_id":null,"range":{"start":0,"end":source.len()},"kind":"program"},
        {"id":1,"parent_id":0,"range":{"start":declaration,"end":source.len()},"kind":"function"}]);
    scoped["bindings"] = json!([
        {"id":0,"scope_id":1,"name":"a","range":{"start":body - 2,"end":body - 1},"kind":"parameter"}]);
    scoped["callables"] = json!([
        {"id":0,"scope_id":1,"range":{"start":declaration,"end":source.len()},
         "body_range":{"start":body,"end":source.len()},"kind":"function","async":false,"generator":false}]);
    scoped["regions"] = json!([
        {"id":0,"parent_id":null,"callable_id":null,"range":{"start":0,"end":source.len()},"kind":"program","entry_order":0},
        {"id":1,"parent_id":0,"callable_id":0,"range":{"start":body,"end":source.len()},"kind":"callable-body","entry_order":0}]);
    scoped["operations"] = json!([
        {"id":0,"region_id":1,"order":0,"range":{"start":body + 9,"end":body + 10},"kind":"read",
         "detail":{"target":{"kind":"binding","binding_ids":[0],"resolution":"lexical-only","name":"a"}}},
        {"id":1,"region_id":1,"order":1,"range":{"start":body + 11,"end":body + 12},"kind":"read",
         "detail":{"target":{"kind":"unresolved","binding_ids":[],"resolution":"outside-analyzed-region","name":"o"}}}]);
    std::fs::write(&response_path, scoped.to_string()).unwrap();
    let query = format!(
        "?session_id=11&artifact_id=7&region_start_byte={}&region_end_byte={}",
        body + 9,
        body + 10
    );
    let bytes = assert_contract_response(
        server.get(&format!("/api/source-facts{query}")).await,
        "get",
        "/api/source-facts",
        200,
    )
    .await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    let mut coverage = scoped["coverage"].clone();
    coverage.as_object_mut().unwrap().remove("frontiers");
    assert_eq!(result["coverage"], coverage);
    assert_eq!(result["counts"]["frontiers"], 1);
    assert_eq!(result["ok"], true);
    let region = format!(
        "&region_start_byte={}&region_end_byte={}",
        body + 9,
        body + 10
    );
    let operations = source_fact_rows(&server, &format!("{region}&table=operations"), 200).await;
    assert_eq!(operations["rows"], scoped["operations"]);
    assert_eq!(
        operations["analyzed_range"],
        json!({"start":body,"end":source.len()})
    );
    // The requested range reaches the worker unchanged and selects nothing else.
    let forwarded: Value = serde_json::from_slice(&std::fs::read(&request_path).unwrap()).unwrap();
    assert_eq!(
        forwarded["region"],
        json!({"start":body + 9,"end":body + 10})
    );
    assert_eq!(forwarded["source"], source);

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
            "--param",
            &format!("region_start_byte={}", body + 9),
            "--param",
            &format!("region_end_byte={}", body + 10),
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
        uncached(result)
    );

    // An unscoped request against the same worker response is refused: the
    // narrower coverage claim does not answer what was asked.
    assert_eq!(
        server
            .get("/api/source-facts?session_id=11&artifact_id=7")
            .await
            .status(),
        502
    );
    for (start, end) in [(0, source.len()), (declaration, body + 1)] {
        // A coverage claim must contain the requested range.
        assert_eq!(
            server
                .get(&format!(
                    "/api/source-facts?session_id=11&artifact_id=7&region_start_byte={start}&region_end_byte={end}"
                ))
                .await
                .status(),
            502
        );
    }
    let mut complete = scoped.clone();
    complete["coverage"]["status"] = json!("complete");
    complete["coverage"]["diagnostics"] = json!([]);
    complete["coverage"]["frontiers"] = json!([]);
    std::fs::write(&response_path, complete.to_string()).unwrap();
    // Another range in the same body, so the admitted report above is not reused.
    assert_eq!(
        server
            .get(&format!(
                "/api/source-facts?session_id=11&artifact_id=7&region_start_byte={}&region_end_byte={}",
                body + 11,
                body + 12
            ))
            .await
            .status(),
        502
    );

    // A region that no callable body contains legitimately analyzes everything.
    let mut whole = source_facts_document(source);
    whole["coverage"]["diagnostics"] = json!([]);
    std::fs::write(&response_path, whole.to_string()).unwrap();
    assert_contract_response(
        server
            .get("/api/source-facts?session_id=11&artifact_id=7&region_start_byte=0&region_end_byte=1")
            .await,
        "get",
        "/api/source-facts",
        200,
    )
    .await;

    let multibyte = "const café = 1; café;";
    put_source_facts_artifact(&server, multibyte.as_bytes(), "javascript");
    std::fs::write(&response_path, source_facts_document(multibyte).to_string()).unwrap();
    for query in [
        "&region_start_byte=0",
        "&region_end_byte=4",
        "&region_start_byte=00&region_end_byte=4",
        "&region_start_byte=4&region_end_byte=0",
        "&region_start_byte=0&region_end_byte=99",
        // A canonical 64-bit offset past the artifact is a range error too.
        "&region_start_byte=0&region_end_byte=4294967296",
        // Inside the two-byte é: not an original byte boundary.
        "&region_start_byte=10&region_end_byte=11",
        "&region_start_byte=0&region_end_byte=4&region_end_byte=5",
    ] {
        assert_contract_response(
            server
                .get(&format!(
                    "/api/source-facts?session_id=11&artifact_id=7{query}"
                ))
                .await,
            "get",
            "/api/source-facts",
            400,
        )
        .await;
    }
}
