//! Offline Wasm runs: confirmation, derived records, paged reads of any
//! size and an unreadable run store.
use crate::support::{Server, assert_contract_response, assert_schema, specification};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::Path, process::Command};

#[tokio::test]
async fn wasm_runs_need_confirmation_run_offline_and_store_derived_records() {
    let server = Server::start().await;
    let spec = specification();
    let source = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/fixtures/wasm-runs/imports.wat"),
    )
    .unwrap();
    let bytes = wat::parse_str(&source).unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    let manifest = std::fs::read(server.root.path().join("artifacts/manifest.jsonl")).unwrap();
    let run = json!({"artifact_id":"1","sha256":hash,"export":"mix",
        "args":[{"type":"i32","value":"3"}],
        "imports":[{"module":"env","field":"now","results":[{"type":"f64","value":"10"}]},
            {"module":"env","field":"random","results":[{"type":"i32","value":"4"}]}],
        "expect":{"results":[{"type":"i32","value":"17"}]}});
    // No confirmation, a false one, or a changed hash: refused, nothing stored.
    let mut unconfirmed = run.clone();
    let body = assert_contract_response(
        server.action("/api/wasm/runs", unconfirmed.clone()).await,
        "post",
        "/api/wasm/runs",
        400,
    )
    .await;
    assert!(String::from_utf8_lossy(&body).contains("confirm_offline_execution"));
    unconfirmed["confirm_offline_execution"] = json!(false);
    assert_eq!(
        server.action("/api/wasm/runs", unconfirmed).await.status(),
        400
    );
    let mut confirmed = run.clone();
    confirmed["confirm_offline_execution"] = json!(true);
    let mut stale = confirmed.clone();
    stale["sha256"] = json!("0".repeat(64));
    assert_contract_response(
        server.action("/api/wasm/runs", stale).await,
        "post",
        "/api/wasm/runs",
        409,
    )
    .await;
    let mut missing = confirmed.clone();
    missing["artifact_id"] = json!("9");
    assert_contract_response(
        server.action("/api/wasm/runs", missing).await,
        "post",
        "/api/wasm/runs",
        404,
    )
    .await;
    let empty: Value = server.get("/api/wasm/runs").await.json().await.unwrap();
    assert_eq!(empty["total"], 0);
    let record: Value = serde_json::from_slice(
        &assert_contract_response(
            server.action("/api/wasm/runs", confirmed.clone()).await,
            "post",
            "/api/wasm/runs",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(record["outcome"]["status"], "returned");
    assert_eq!(record["results"][0]["value"], "17");
    assert_eq!(record["expectation"]["all_match"], true);
    assert_eq!(record["record_class"], "derived_experiment");
    assert_eq!(record["provenance"]["module_sha256"], hash);
    assert_eq!(record["provenance"]["interpreter"]["name"], "wasmi");
    assert_eq!(record["provenance"]["interpreter"]["jit"], false);
    assert_eq!(record["import_calls_total"], 3);
    assert_eq!(record["stored"], true);
    assert!(record["request"].get("confirm_offline_execution").is_none());
    // The same inputs give the same digest; the captured evidence is untouched.
    let mut unstubbed = confirmed.clone();
    unstubbed["imports"] = json!([]);
    let trapped: Value = server
        .action("/api/wasm/runs", unstubbed)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(trapped["outcome"]["status"], "import_trap");
    assert_eq!(trapped["outcome"]["import"]["field"], "now");
    assert_ne!(
        trapped["provenance"]["inputs_digest"],
        record["provenance"]["inputs_digest"]
    );
    assert_eq!(
        std::fs::read(server.root.path().join("artifacts/manifest.jsonl")).unwrap(),
        manifest
    );
    assert_eq!(
        std::fs::read(
            server
                .root
                .path()
                .join(format!("artifacts/blobs/{hash}.bin"))
        )
        .unwrap(),
        bytes
    );
    let listed: Value = serde_json::from_slice(
        &assert_contract_response(
            server.get("/api/wasm/runs?artifact_id=1&limit=1").await,
            "get",
            "/api/wasm/runs",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(listed["total"], 2);
    assert_eq!(listed["runs"].as_array().unwrap().len(), 1);
    assert_eq!(listed["runs"][0]["run_id"], trapped["run_id"]);
    assert_schema(
        &spec,
        &spec["components"]["schemas"]["WasmRuns"],
        &listed,
        "wasm runs",
    );
    for route in [
        "/api/wasm/runs?limit=0",
        "/api/wasm/runs?limit=65",
        "/api/wasm/runs?artifact_id=01",
        "/api/wasm/runs?extra=1",
    ] {
        assert_contract_response(server.get(route).await, "get", "/api/wasm/runs", 400).await;
    }
    // A malformed module is a named 422, never a run.
    let bad = b"\0asm\x01\0\0\0\x01\x09".to_vec();
    let bad_hash = hex::encode(Sha256::digest(&bad));
    let artifact = json!({"protocol_version":1,"artifact_id":"2","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/bad.wasm","mime_type":"application/wasm","byte_size":bad.len(),"sha256":bad_hash,"sensitive":false,"content_path":format!("blobs/{bad_hash}.bin")});
    let mut manifest = manifest.clone();
    manifest.extend_from_slice(format!("{artifact}\n").as_bytes());
    server.file("artifacts/manifest.jsonl", &manifest);
    server.file(&format!("artifacts/blobs/{bad_hash}.bin"), &bad);
    let mut malformed = confirmed.clone();
    malformed["artifact_id"] = json!("2");
    malformed["sha256"] = json!(bad_hash);
    let body = assert_contract_response(
        server.action("/api/wasm/runs", malformed).await,
        "post",
        "/api/wasm/runs",
        422,
    )
    .await;
    assert!(String::from_utf8_lossy(&body).contains("malformed"));
    let after: Value = server.get("/api/wasm/runs").await.json().await.unwrap();
    assert_eq!(after["total"], 2);
}

#[tokio::test]
async fn wasm_run_reads_of_any_size_are_read_whole_in_pages() {
    // Reads were refused past 32 KiB in total and writes past 256 KiB, in a
    // request body of at most 1 MiB, so that a record fit what reb-api mcp
    // inlines. A second run while one was in progress got 409.
    let server = Server::start().await;
    let bytes = wat::parse_str(
        r#"(module (memory 64) (func (export "run")) (func (export "spin") (loop $l (br $l))))"#,
    )
    .unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    let mib = 1usize << 20;
    let pattern = (0..2 * mib)
        .map(|i| (i * 13 % 251) as u8)
        .collect::<Vec<_>>();
    let run = json!({"artifact_id":"1","sha256":hash,"export":"run","confirm_offline_execution":true,
        "memory_writes":[{"offset":0,"hex":hex::encode(&pattern)}],
        "memory_reads":[{"offset":0,"length":2 * mib},{"offset":0,"length":2 * mib},{"offset":mib,"length":3 * mib}],
        "expect":{"memory":[{"read":0,"hex":hex::encode(&pattern)}]}});
    let started = std::time::Instant::now();
    let record: Value = serde_json::from_slice(
        &assert_contract_response(
            server.action("/api/wasm/runs", run).await,
            "post",
            "/api/wasm/runs",
            200,
        )
        .await,
    )
    .unwrap();
    eprintln!(
        "a run with a 2 MiB write and 7 MiB of reads took {:?}",
        started.elapsed()
    );
    assert_eq!(record["stored"], true, "{}", record["store_error"]);
    assert_eq!(record["expectation"]["all_match"], true);
    assert_eq!(record["size_trimmed"], json!([]));
    // Three reads of 7 MiB in all cover the first 4 MiB once.
    assert_eq!(record["memory_snapshot"]["byte_size"], 4 * mib);
    assert!(
        record["memory_reads"]
            .as_array()
            .unwrap()
            .iter()
            .all(|read| read["status"] == "read" && read.get("hex").is_none())
    );
    let run_id = record["run_id"].as_str().unwrap().to_owned();
    let mut whole = Vec::new();
    let mut start = 0;
    let mut pages = 0;
    loop {
        let route = format!("/api/wasm/runs/memory?run_id={run_id}&read=0&start={start}");
        let page: Value = serde_json::from_slice(
            &assert_contract_response(
                server.get(&route).await,
                "get",
                "/api/wasm/runs/memory",
                200,
            )
            .await,
        )
        .unwrap();
        assert_eq!(page["total"], 2 * mib);
        whole.extend(hex::decode(page["hex"].as_str().unwrap()).unwrap());
        pages += 1;
        match page["next_start"].as_u64() {
            Some(next) => start = next,
            None => break,
        }
    }
    assert_eq!(pages, 64, "32 KiB pages by default");
    assert_eq!(whole, pattern);
    assert_eq!(
        hex::encode(Sha256::digest(&whole)),
        record["memory_reads"][0]["sha256"]
    );
    // The same bytes through reb-api, as one 3 MiB page.
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "get_wasm_run_memory",
            "--read-only",
            "--base-url",
            &server.url,
            "--param",
            &format!("run_id={run_id}"),
            "--param",
            "read=2",
            "--param",
            &format!("length={}", 3 * mib),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let page: Value = serde_json::from_slice(&output.stdout).unwrap();
    let shifted = hex::decode(page["hex"].as_str().unwrap()).unwrap();
    assert_eq!(page["next_start"], Value::Null);
    assert_eq!(&shifted[..mib], &pattern[mib..]);
    assert!(shifted[mib..].iter().all(|&byte| byte == 0));
    assert_eq!(
        hex::encode(Sha256::digest(&shifted)),
        record["memory_reads"][2]["sha256"]
    );
    for (route, status) in [
        (format!("/api/wasm/runs/memory?run_id={run_id}&read=3"), 404),
        (
            "/api/wasm/runs/memory?run_id=wr-1-00&read=0".to_owned(),
            404,
        ),
        (
            format!(
                "/api/wasm/runs/memory?run_id={run_id}&read=0&start={}",
                2 * mib + 1
            ),
            400,
        ),
        (
            format!("/api/wasm/runs/memory?run_id={run_id}&read=0&length=0"),
            400,
        ),
        (format!("/api/wasm/runs/memory?run_id={run_id}"), 400),
        ("/api/wasm/runs/memory?run_id=..%2Fx&read=0".to_owned(), 400),
    ] {
        assert_contract_response(
            server.get(&route).await,
            "get",
            "/api/wasm/runs/memory",
            status,
        )
        .await;
    }
    // Two runs at once: the second waits its turn instead of being refused.
    let spin = json!({"artifact_id":"1","sha256":hash,"export":"spin","confirm_offline_execution":true,
        "limits":{"deadline_ms":300,"fuel":10_000_000_000u64}});
    let (first, second) = tokio::join!(
        server.action("/api/wasm/runs", spin.clone()),
        server.action("/api/wasm/runs", spin)
    );
    for response in [first, second] {
        let record: Value = serde_json::from_slice(
            &assert_contract_response(response, "post", "/api/wasm/runs", 200).await,
        )
        .unwrap();
        assert_eq!(record["outcome"]["status"], "deadline_exceeded");
    }
}

#[tokio::test]
async fn an_unreadable_wasm_run_store_is_an_integrity_error_and_is_moved_aside() {
    // A corrupt store made every later run stored:false and the listing a 400
    // request error, with no way back short of finding the file.
    let server = Server::start().await;
    let bytes =
        wat::parse_str(r#"(module (func (export "run") (result i32) i32.const 7))"#).unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    server.file("artifacts/analysis/wasm-runs-v1.json", b"{not json");
    let body = assert_contract_response(
        server.get("/api/wasm/runs").await,
        "get",
        "/api/wasm/runs",
        500,
    )
    .await;
    let error: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(error["code"], "artifact_integrity", "{error}");
    assert!(
        error["error"].as_str().unwrap().contains("move it aside"),
        "{error}"
    );
    let run =
        json!({"artifact_id":"1","sha256":hash,"export":"run","confirm_offline_execution":true});
    let record: Value = serde_json::from_slice(
        &assert_contract_response(
            server.action("/api/wasm/runs", run).await,
            "post",
            "/api/wasm/runs",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(record["stored"], true, "{record}");
    let notice = record["store_notice"].as_str().unwrap();
    assert!(notice.contains("wasm-runs-v1.json.unreadable-"), "{notice}");
    let analysis = server.root.path().join("artifacts/analysis");
    let moved = std::fs::read_dir(&analysis)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().contains(".unreadable-"))
        .expect("the unreadable store was kept under a new name");
    assert_eq!(std::fs::read(moved).unwrap(), b"{not json");
    let listed: Value = server.get("/api/wasm/runs").await.json().await.unwrap();
    assert_eq!(listed["total"], 1, "{listed}");
}
