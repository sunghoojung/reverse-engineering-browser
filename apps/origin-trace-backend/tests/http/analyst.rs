//! The local analyst: library ETags, runs over whole artifacts, results,
//! logs, libraries and variables without shape limits.
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Instant;

// The UI polls the library every 2 s for names an agent saved. An unchanged
// file answers its last ETag from one stat: here the file is unreadable, so
// any read would fail with 500. A write answers 200 with the new generation.
#[cfg(unix)]
#[tokio::test]
async fn unchanged_analyst_library_answers_its_etag_without_a_read() {
    use std::os::unix::fs::PermissionsExt;
    let server = Server::start().await;
    let notes = json!({"action":"replace_local_analyst_workspace","expected_generation":0,
        "folders":[{"id":1,"name":"Analyst Workspace","parent_id":null}],
        "files":[{"id":4,"folder_id":1,"name":"notes.md","kind":"scratchpad","language":"markdown","content":"keep"}]});
    let saved = server.action("/api/local-analyst/actions", notes).await;
    assert_eq!(saved.status().as_u16(), 200);
    let saved_tag = saved.headers()["etag"].to_str().unwrap().to_owned();
    let first = server.get("/api/local-analyst").await;
    let tag = first.headers()["etag"].to_str().unwrap().to_owned();
    assert_eq!(
        saved_tag, tag,
        "A save answers with the tag of what it stored"
    );
    let conditional = |tag: String| {
        server
            .client
            .get(format!("{}/api/local-analyst", server.url))
            .header("if-none-match", tag)
            .send()
    };
    let path = server.root.path().join("analyst.json");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    let unchanged = conditional(tag.clone()).await.unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        unchanged.status().as_u16(),
        304,
        "An unchanged library is not read"
    );
    assert_eq!(unchanged.headers()["etag"].to_str().unwrap(), tag);
    let write = json!({"action":"replace_local_analyst_workspace","expected_generation":1,
        "folders":[{"id":1,"name":"Analyst Workspace","parent_id":null}],
        "files":[{"id":4,"folder_id":1,"name":"notes.md","kind":"scratchpad","language":"markdown","content":"kept"}]});
    assert_eq!(
        server
            .action("/api/local-analyst/actions", write)
            .await
            .status()
            .as_u16(),
        200
    );
    let changed = conditional(tag.clone()).await.unwrap();
    assert_eq!(
        changed.status().as_u16(),
        200,
        "A write is seen on the next poll"
    );
    assert_ne!(changed.headers()["etag"].to_str().unwrap(), tag);
    let library: Value = changed.json().await.unwrap();
    assert_eq!(library["generation"], 2);
}

/// The real Node runner, as `make e2e` and the browser development UI use it.
#[tokio::test]
async fn analyst_runs_read_whole_selected_artifacts_and_evidence_with_no_limits() {
    let server = Server::start().await;
    let runner: Value = server
        .get("/api/local-analyst/runner")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(runner["available"], true, "Node.js 22+ must be on PATH");
    // A 20 MiB text artifact, and a sensitive binary one that is not UTF-8.
    let mut text = vec![b'a'; 20 * 1024 * 1024];
    text.extend_from_slice(b"end");
    let binary: Vec<u8> = (0..3 * 1024 * 1024u32)
        .map(|i| 0x80 | (i % 128) as u8)
        .collect();
    let mut records = String::new();
    // A cookie list is never a script's input: Sources does not list it.
    let cookies = b"session=private".to_vec();
    for (id, bytes, kind) in [
        ("1", &text, "javascript"),
        ("2", &binary, "response_body"),
        ("3", &cookies, "cookie_list"),
    ] {
        let hash = hex::encode(Sha256::digest(bytes));
        records.push_str(&format!(
            "{}\n",
            json!({"protocol_version":1,"artifact_id":id,"session_id":"1",
            "navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0",
            "kind":kind,"url":format!("https://example.test/{id}"),
            "mime_type":"application/octet-stream","byte_size":bytes.len(),"sha256":hash,
            "sensitive":kind != "javascript","content_path":format!("blobs/{hash}.bin")})
        ));
        if kind == "cookie_list" {
            // One browser network record creates a request's cookie list.
            let mut record: Value = serde_json::from_str(records.lines().last().unwrap()).unwrap();
            record["creator_event_id"] = json!("5");
            record["execution_context_id"] = json!("0");
            record["capture_origin"] = json!("network_request");
            let kept = records.lines().count() - 1;
            records = records
                .lines()
                .take(kept)
                .map(|line| format!("{line}\n"))
                .collect();
            records.push_str(&format!("{record}\n"));
        }
        server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
    }
    server.file("artifacts/manifest.jsonl", records.as_bytes());
    let source = "const a = WB.Node.Evidence.selectedArtifact(); const b = WB.Node.Evidence.selectedArtifactBytes();\n\
        for (let i = 0; i < 100; i++) console.log('line', i, 'z'.repeat(2000));\n\
        return {events: WB.Node.Evidence.events().length, padding: 'p'.repeat(40000), artifact: a && {id: a.artifact_id,\n\
        size: a.byte_size, text: a.content === null ? null : a.content.length, tail: a.content === null ? null : a.content.slice(-3),\n\
        bytes: b.length, last: b[b.length - 1], sensitive: a.sensitive, path: a.content_path === undefined}};";
    let saved = server.action("/api/local-analyst/actions", json!({"action":"replace_local_analyst_workspace",
        "expected_generation":0,"folders":[{"id":1,"name":"Analyst Workspace","parent_id":null}],
        "files":[{"id":1,"folder_id":1,"name":"Whole","kind":"analyst-script","language":"javascript","content":source}]})).await;
    assert_eq!(saved.status(), 200, "{}", saved.text().await.unwrap());
    let sha = |bytes: &[u8]| hex::encode(Sha256::digest(bytes));
    // 5,000 events: well past the 768 KiB snapshot the runner used to keep.
    let events: Vec<_> = (0..5000)
        .map(|id| json!({"event_id":id,"detail":"e".repeat(200)}))
        .collect();
    let run = |id: u64, selected: Value, sensitive: bool| {
        json!({"action":"run_local_analyst_script","protocol_version":2,
        "run_id":id,"script_id":1,"library_generation":1,"source":source,"variables":{},
        "evidence":{"events":events,"artifacts":[],"trace_edges":[],"signal_profiles":[],"vm_analysis":null,
            "selected_artifact":selected,"summary":{}},"confirmed":true,"confirmed_sensitive":sensitive})
    };
    let started = Instant::now();
    let response = server
        .action(
            "/api/local-analyst/actions",
            run(1, json!({"artifact_id":"1","sha256":sha(&text)}), false),
        )
        .await;
    let bytes = assert_contract_response(response, "post", "/api/local-analyst/actions", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["outcome"], "completed", "{result}");
    let value: Value = serde_json::from_str(result["result_text"].as_str().unwrap()).unwrap();
    assert_eq!(value["events"], 5000);
    assert_eq!(
        value["padding"].as_str().unwrap().len(),
        40000,
        "results are kept whole"
    );
    assert_eq!(
        value["artifact"],
        json!({"id":"1","size":text.len(),"text":text.len(),"tail":"end",
        "bytes":text.len(),"last":b'd',"sensitive":false,"path":true})
    );
    assert_eq!(
        result["logs"].as_array().unwrap().len(),
        100,
        "every log is kept"
    );
    assert!(result["logs"][99]["text"].as_str().unwrap().len() > 2000);
    assert_eq!(result["result_truncated"], false);
    eprintln!("20 MiB text artifact run: {:?}", started.elapsed());

    // The binary artifact: sensitivity comes from the manifest, not the
    // request, and the refusal names the confirmation it needs.
    let reference = json!({"artifact_id":"2","sha256":sha(&binary)});
    let refused = server
        .action(
            "/api/local-analyst/actions",
            run(2, reference.clone(), false),
        )
        .await;
    let bytes = assert_contract_response(refused, "post", "/api/local-analyst/actions", 400).await;
    let refusal: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(refusal["code"], "confirmation_required");
    assert_eq!(
        refusal["details"],
        json!({"confirmation":"confirmed_sensitive"})
    );
    let response = server
        .action("/api/local-analyst/actions", run(3, reference, true))
        .await;
    let bytes = assert_contract_response(response, "post", "/api/local-analyst/actions", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    let value: Value = serde_json::from_str(result["result_text"].as_str().unwrap()).unwrap();
    assert_eq!(
        value["artifact"]["text"],
        Value::Null,
        "bytes that are not UTF-8 have no text"
    );
    assert_eq!(value["artifact"]["bytes"], binary.len());
    assert_eq!(value["artifact"]["last"], *binary.last().unwrap());
    assert_eq!(value["artifact"]["sensitive"], true);

    // A kind Sources never lists, even confirmed and with its true SHA-256.
    let cookie = server
        .action(
            "/api/local-analyst/actions",
            run(6, json!({"artifact_id":"3","sha256":sha(&cookies)}), true),
        )
        .await;
    let bytes = assert_contract_response(cookie, "post", "/api/local-analyst/actions", 400).await;
    assert!(!String::from_utf8_lossy(&bytes).contains("private"));

    // A reference whose stored SHA-256 differs, and protocol 1.
    let stale = server
        .action(
            "/api/local-analyst/actions",
            run(4, json!({"artifact_id":"1","sha256":sha(b"other")}), false),
        )
        .await;
    assert_contract_response(stale, "post", "/api/local-analyst/actions", 409).await;
    let mut old = run(5, Value::Null, false);
    old["protocol_version"] = json!(1);
    let response = server.action("/api/local-analyst/actions", old).await;
    assert_eq!(response.status(), 400);
    assert!(response.text().await.unwrap().contains("protocol 2"));
}

/// The real Node runner serializes a result and a log nested 100,000 and
/// 50,000 levels deep whole, past the 256 levels it once marked [MaxDepth].
#[tokio::test]
async fn analyst_results_and_logs_keep_every_nesting_level() {
    let server = Server::start().await;
    let source = "let deep = {leaf: 'bottom'}; for (let i = 0; i < 100000; i++) deep = {next: deep};\n\
        let list = []; for (let i = 0; i < 50000; i++) list = [list];\n\
        const loop = {name: 'loop'}; loop.self = loop;\n\
        console.log(list, loop); return deep;";
    let saved = server.action("/api/local-analyst/actions", json!({"action":"replace_local_analyst_workspace",
        "expected_generation":0,"folders":[{"id":1,"name":"Analyst Workspace","parent_id":null}],
        "files":[{"id":1,"folder_id":1,"name":"Deep","kind":"analyst-script","language":"javascript","content":source}]})).await;
    assert_eq!(saved.status(), 200, "{}", saved.text().await.unwrap());
    let response = server
        .action(
            "/api/local-analyst/actions",
            json!({"action":"run_local_analyst_script","protocol_version":2,
            "run_id":1,"script_id":1,"library_generation":1,"source":source,"variables":{},
            "evidence":{"events":[],"artifacts":[],"trace_edges":[],"signal_profiles":[],"vm_analysis":null,
                "selected_artifact":null,"summary":{}},"confirmed":true,"confirmed_sensitive":false}),
        )
        .await;
    let bytes = assert_contract_response(response, "post", "/api/local-analyst/actions", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["outcome"], "completed", "{result}");
    let text = result["result_text"].as_str().unwrap();
    let expected = format!(
        "{}{{\"leaf\":\"bottom\"}}{}",
        "{\"next\":".repeat(100_000),
        "}".repeat(100_000)
    );
    assert!(text == expected, "every level of the result is written");
    assert_eq!(result["result_truncated"], false);
    let log = result["logs"][0]["text"].as_str().unwrap();
    assert_eq!(
        log,
        format!(
            "{}{} {{\"name\":\"loop\",\"self\":\"[Circular]\"}}",
            "[".repeat(50_001),
            "]".repeat(50_001)
        )
    );
    assert_eq!(result["logs_truncated"], false);
    assert!(!log.contains("[MaxDepth]") && !text.contains("[MaxDepth]"));
}

/// The library, a run's variables and its error have no shape limits: 40
/// folders nested 39 deep, 100 files, 64 variables of 8 KiB each and a 4,000
/// character error all go through, where 32 folders, 4 levels, 64 files, 32
/// variables of 4 KiB in 16 KiB and a 512-character error were the limits.
#[tokio::test]
async fn analyst_libraries_variables_and_errors_have_no_shape_limits() {
    let server = Server::start().await;
    let runner: Value = server
        .get("/api/local-analyst/runner")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(runner["available"], true, "Node.js 22+ must be on PATH");
    assert_eq!(runner["limits"], json!({}));
    let mut folders = vec![json!({"id":1,"name":"Analyst Workspace","parent_id":null})];
    folders.extend(
        (2..=40).map(|id| json!({"id":id,"name":format!("Level {id}"),"parent_id":id - 1})),
    );
    let mut files: Vec<Value> = (1..=100)
        .map(|id| {
            json!({"id":id,"folder_id":1 + id % 40,"name":format!("Note {id}"),"kind":"scratchpad",
            "language":"text","content":"x"})
        })
        .collect();
    let sum = "let bytes = 0; for (let i = 0; i < 64; i++) bytes += Utils.getVar(`v${i}`).length; return bytes;";
    files.push(json!({"id":101,"folder_id":40,"name":"Sum","kind":"analyst-script","language":"javascript","content":sum}));
    let throws = "throw new Error('e'.repeat(4000));";
    files.push(json!({"id":102,"folder_id":40,"name":"Throws","kind":"analyst-script","language":"javascript","content":throws}));
    let saved = server
        .action(
            "/api/local-analyst/actions",
            json!({"action":"replace_local_analyst_workspace","expected_generation":0,"folders":folders,"files":files}),
        )
        .await;
    let bytes = assert_contract_response(saved, "post", "/api/local-analyst/actions", 200).await;
    let library: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(library["folders"].as_array().unwrap().len(), 40);
    assert_eq!(library["files"].as_array().unwrap().len(), 102);
    assert_eq!(library["limits"], json!({}));
    let loaded: Value = server.get("/api/local-analyst").await.json().await.unwrap();
    assert_eq!(loaded, library, "the library reads back whole");
    let mut cyclic = json!({"action":"replace_local_analyst_workspace","expected_generation":1,
        "folders":library["folders"],"files":[]});
    cyclic["folders"][1]["parent_id"] = json!(40);
    let refused = server.action("/api/local-analyst/actions", cyclic).await;
    assert_contract_response(refused, "post", "/api/local-analyst/actions", 400).await;

    let variables: serde_json::Map<String, Value> = (0..64)
        .map(|i| (format!("v{i}"), json!("a".repeat(8192))))
        .collect();
    let run = |id: u64, script: u64, source: &str| {
        json!({"action":"run_local_analyst_script","protocol_version":2,"run_id":id,"script_id":script,
        "library_generation":1,"source":source,"variables":variables,
        "evidence":{"events":[],"artifacts":[],"trace_edges":[],"signal_profiles":[],"vm_analysis":null,
            "selected_artifact":null,"summary":{}},"confirmed":true,"confirmed_sensitive":false})
    };
    let response = server
        .action("/api/local-analyst/actions", run(1, 101, sum))
        .await;
    let bytes = assert_contract_response(response, "post", "/api/local-analyst/actions", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["outcome"], "completed", "{result}");
    assert_eq!(result["result_text"], (64 * 8192).to_string());
    let response = server
        .action("/api/local-analyst/actions", run(2, 102, throws))
        .await;
    let bytes = assert_contract_response(response, "post", "/api/local-analyst/actions", 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["outcome"], "failed");
    assert_eq!(result["error"], "e".repeat(4000), "the error is kept whole");
}
