//! Wasm analysis routes: module diff, block graphs, identification, the
//! readable view and value flow.
use crate::support::{Server, assert_contract_response, assert_schema, specification};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::Path, process::Command};

#[tokio::test]
async fn wasm_module_diff_matches_two_builds_pages_and_refuses_bad_input() {
    let server = Server::start().await;
    // B renumbers every call by adding an import, moves its static data, and
    // changes one constant; A's twin stubs stay ambiguous.
    let a = wat::parse_str(
        r#"(module (memory 1) (data (i32.const 2048) "abcd")
            (func (param i32) (result i32) local.get 0 i32.const 3 i32.mul)
            (func (result i32) i32.const 2048 i32.load)
            (func (export "run") (param i32) (result i32) local.get 0 call 0 call 1 i32.add)
            (func (result i32) i32.const 42) (func (result i32) i32.const 42))"#,
    )
    .unwrap();
    let b = wat::parse_str(
        r#"(module (import "env" "log" (func (param i32))) (memory 1) (data (i32.const 8192) "abcd")
            (func (param i32) (result i32) local.get 0 i32.const 5 i32.mul)
            (func (result i32) i32.const 8192 i32.load)
            (func (export "run") (param i32) (result i32) local.get 0 call 1 call 2 i32.add)
            (func (result i32) i32.const 42) (func (result i32) i32.const 42))"#,
    )
    .unwrap();
    let mut manifest = String::new();
    for (id, session, bytes) in [("1", "1", &a), ("2", "2", &b)] {
        let hash = hex::encode(Sha256::digest(bytes));
        let artifact = json!({"protocol_version":1,"artifact_id":id,"session_id":session,"navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":format!("https://example.test/{id}.wasm"),"mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
        manifest.push_str(&format!("{artifact}\n"));
        server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
    }
    let script = json!({"protocol_version":1,"artifact_id":"3","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"javascript","url":"https://example.test/a.js","mime_type":"text/javascript","byte_size":1,"sha256":hex::encode(Sha256::digest(b";")),"sensitive":false,"content_path":format!("blobs/{}.bin", hex::encode(Sha256::digest(b";")))});
    manifest.push_str(&format!("{script}\n"));
    server.file(
        &format!("artifacts/blobs/{}.bin", hex::encode(Sha256::digest(b";"))),
        b";",
    );
    server.file("artifacts/manifest.jsonl", manifest.as_bytes());
    let route = "/api/wasm/diff?artifact_id=1&compare_artifact_id=2";
    let diff: Value = serde_json::from_slice(
        &assert_contract_response(server.get(route).await, "get", "/api/wasm/diff", 200).await,
    )
    .unwrap();
    assert_eq!(diff["schema"], "wasm-module-diff-v1");
    assert_eq!(diff["status"], "complete");
    assert_eq!(diff["a"]["session_id"], "1");
    assert_eq!(diff["b"]["session_id"], "2");
    let find = |a: u64, b: u64| {
        diff["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["a"]["function"] == a && row["b"]["function"] == b)
            .cloned()
            .unwrap_or_else(|| panic!("no row {a} -> {b}: {diff}"))
    };
    let run = find(2, 3);
    assert_eq!(
        (run["status"].as_str(), run["method"].as_str()),
        (Some("renumbered"), Some("normalized"))
    );
    let load = find(1, 2);
    assert_eq!(
        load["status"], "renumbered",
        "a data address move only renumbers"
    );
    let leaf = find(0, 1);
    assert_eq!(
        (leaf["status"].as_str(), leaf["method"].as_str()),
        (Some("changed"), Some("call_graph"))
    );
    assert!(leaf["a"]["byte_end"].as_u64().unwrap() > leaf["a"]["byte_offset"].as_u64().unwrap());
    // Each member of the stubs' tie is its own row, with the tie's size.
    let twins = diff["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["status"] == "ambiguous")
        .collect::<Vec<_>>();
    assert_eq!(twins.len(), 4);
    assert!(
        twins
            .iter()
            .all(|row| row["group"] == json!({"id": 0, "a": 2, "b": 2}))
    );
    assert_eq!(diff["summary"]["ambiguous_groups"], 1);
    assert_eq!(diff["summary"]["statuses"]["added"], 1, "the new import");
    // No instruction text or constant value is part of the document.
    let text = diff.to_string();
    assert!(!text.contains("i32.mul") && !text.contains("2048") && !text.contains("8192"));
    let page: Value = server
        .get(&format!("{route}&status=changed,added&row_limit=1"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(page["rows"].as_array().unwrap().len(), 1);
    assert_eq!(page["rows"][0]["status"], "changed");
    assert_eq!(page["row_window"]["total_rows"], 2);
    assert_eq!(page["row_window"]["next_offset"], 1);
    assert_eq!(page["summary"], diff["summary"]);
    for (path, expected) in [
        ("/api/wasm/diff?artifact_id=1", 400),
        ("/api/wasm/diff?artifact_id=1&compare_artifact_id=1", 400),
        (
            "/api/wasm/diff?artifact_id=1&compare_artifact_id=2&extra=1",
            400,
        ),
        (
            "/api/wasm/diff?artifact_id=1&compare_artifact_id=2&status=bogus",
            400,
        ),
        (
            "/api/wasm/diff?artifact_id=1&compare_artifact_id=2&row_limit=1001",
            400,
        ),
        (
            "/api/wasm/diff?artifact_id=1&compare_artifact_id=2&row_offset=99",
            400,
        ),
        ("/api/wasm/diff?artifact_id=1&compare_artifact_id=3", 400),
        ("/api/wasm/diff?artifact_id=1&compare_artifact_id=9", 404),
    ] {
        let response = server.get(path).await;
        let body: Value = serde_json::from_slice(
            &assert_contract_response(response, "get", "/api/wasm/diff", expected).await,
        )
        .unwrap();
        assert!(body["error"].is_string(), "{path}: {body}");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-wasm"))
        .arg("--artifacts")
        .arg(server.root.path().join("artifacts"))
        .args(["--artifact-id", "1", "--diff-with", "2"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let mut cli: Value = serde_json::from_slice(&output.stdout).unwrap();
    let mut http = diff.clone();
    cli["summary"]["elapsed_ms"] = json!(0);
    http["summary"]["elapsed_ms"] = json!(0);
    assert_eq!(cli, http);
    // A truncated module is a named decoding error, not a partial table.
    let mut bad = b.clone();
    bad.truncate(bad.len() - 3);
    let hash = hex::encode(Sha256::digest(&bad));
    let artifact = json!({"protocol_version":1,"artifact_id":"4","session_id":"2","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/bad.wasm","mime_type":"application/wasm","byte_size":bad.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    manifest.push_str(&format!("{artifact}\n"));
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bad);
    server.file("artifacts/manifest.jsonl", manifest.as_bytes());
    let response = server
        .get("/api/wasm/diff?artifact_id=1&compare_artifact_id=4")
        .await;
    assert_contract_response(response, "get", "/api/wasm/diff", 422).await;
}

#[tokio::test]
async fn wasm_graph_routes_are_bounded_read_only_and_refuse_bad_input() {
    let server = Server::start().await;
    let bytes = wat::parse_str(
        r#"(module (import "env" "f" (func)) (func (export "run") (param i32) (result i32)
            local.get 0 if (result i32) i32.const 1 else i32.const 2 end))"#,
    )
    .unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    let index: Value = server
        .get("/api/wasm/functions?artifact_id=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(index["schema"], "wasm-function-index-v1");
    assert_eq!(index["imported_functions"], 1);
    assert_eq!(index["functions"][0][0], 1);
    let graph: Value = server
        .get("/api/wasm/graph?artifact_id=1&function=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(graph["schema"], "wasm-block-graph-v1");
    assert_eq!(graph["complete"], false);
    assert_eq!(graph["evidence"], "declared_static");
    assert_eq!(graph["block_count"], 4);
    for (path, expected) in [
        ("/api/wasm/graph?artifact_id=1", 400),
        ("/api/wasm/graph?artifact_id=1&function=abc", 400),
        ("/api/wasm/graph?artifact_id=1&function=1&extra=1", 400),
        ("/api/wasm/functions?artifact_id=1&function=1", 400),
        ("/api/wasm/graph?artifact_id=1&function=0", 404),
        ("/api/wasm/graph?artifact_id=1&function=9", 404),
        ("/api/wasm/graph?artifact_id=2&function=1", 404),
    ] {
        let response = server.get(path).await;
        assert_eq!(response.status().as_u16(), expected, "{path}");
        let body: Value = response.json().await.unwrap();
        assert!(body["error"].is_string(), "{path}: {body}");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-wasm"))
        .arg("--artifacts")
        .arg(server.root.path().join("artifacts"))
        .args(["--artifact-id", "1", "--graph-function", "1"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let mut joined = graph.clone();
    joined.as_object_mut().unwrap().remove("analyst_names");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        joined
    );
    // A body whose final end became a nop is malformed, and the route says so.
    let mut bad = bytes.clone();
    let position = bad
        .windows(2)
        .position(|window| window == [0x0b, 0x0b])
        .unwrap();
    bad[position + 1] = 0x01;
    let hash = hex::encode(Sha256::digest(&bad));
    let artifact = json!({"protocol_version":1,"artifact_id":"3","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/bad.wasm","mime_type":"application/wasm","byte_size":bad.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bad);
    let response = server.get("/api/wasm/graph?artifact_id=3&function=1").await;
    assert_eq!(response.status().as_u16(), 422);
}

#[tokio::test]
async fn wasm_identification_route_matches_its_contract_and_the_cli() {
    let server = Server::start().await;
    let bytes = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/fixtures/wasm-identification/rust-wasm-bindgen.wasm"),
    )
    .unwrap();
    let store = |id: &str, kind: &str, bytes: &[u8]| {
        let hash = hex::encode(Sha256::digest(bytes));
        server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
        json!({"protocol_version":1,"artifact_id":id,"session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":kind,"url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")})
    };
    let mut malformed = bytes.clone();
    malformed.truncate(40);
    // Four producers sections of 16 values and four target_features sections
    // of 32 features: every list is capped across sections, as the schema says.
    let leb = |value: usize| {
        let mut out = Vec::new();
        let mut value = value;
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    };
    let name = |text: &str| [leb(text.len()), text.as_bytes().to_vec()].concat();
    let custom = |section: &str, payload: Vec<u8>| {
        let body = [name(section), payload].concat();
        [vec![0], leb(body.len()), body].concat()
    };
    let mut features = leb(32);
    for index in 0..32 {
        features.extend([vec![b'+'], name(&format!("f{index:02}"))].concat());
    }
    let mut values = leb(16);
    for index in 0..16 {
        values.extend([name(&format!("tool{index}")), name("1")].concat());
    }
    let producers = [leb(1), name("processed-by"), values].concat();
    let mut declared = b"\0asm\x01\0\0\0".to_vec();
    for _ in 0..4 {
        declared.extend(custom("target_features", features.clone()));
    }
    for _ in 0..4 {
        declared.extend(custom("producers", producers.clone()));
    }
    let manifest = [
        store("1", "wasm", &bytes),
        store("2", "javascript", b"let a = 1;"),
        store("3", "wasm", &malformed),
        store("4", "wasm", &declared),
    ];
    server.file(
        "artifacts/manifest.jsonl",
        manifest
            .iter()
            .map(|row| format!("{row}\n"))
            .collect::<String>()
            .as_bytes(),
    );
    let route = "/api/wasm/identification";
    let body = assert_contract_response(
        server.get(&format!("{route}?artifact_id=4")).await,
        "get",
        route,
        200,
    )
    .await;
    let capped: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        capped["toolchain"]["producers"].as_array().unwrap().len(),
        16
    );
    assert_eq!(
        capped["toolchain"]["target_features"]
            .as_array()
            .unwrap()
            .len(),
        32
    );
    assert_eq!(capped["status"], "partial", "{capped:#}");
    let body = assert_contract_response(
        server.get(&format!("{route}?artifact_id=1")).await,
        "get",
        route,
        200,
    )
    .await;
    let report: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(report["schema"], "wasm-identification-v1");
    assert_eq!(report["artifact_id"], "1");
    assert_eq!(report["status"], "complete");
    assert!(
        report["summary"]["toolchains"]
            .as_array()
            .unwrap()
            .contains(&json!("wasm-bindgen"))
    );
    assert_eq!(report["functions"]["suggestions"][0][1], "JS glue: fetch");
    let page: Value = server
        .get(&format!("{route}?artifact_id=1&row_offset=2&row_limit=1"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(page["functions"]["suggestion_window"]["rows"], 1);
    assert_eq!(page["functions"]["suggestion_window"]["next_offset"], 3);
    assert_eq!(page["constants"], report["constants"]);
    for (query, status) in [
        ("", 400),
        ("?artifact_id=1&function=1", 400),
        ("?artifact_id=1&row_limit=0", 400),
        ("?artifact_id=1&row_limit=1025", 400),
        ("?artifact_id=1&row_offset=999", 400),
        ("?artifact_id=2", 400),
        ("?artifact_id=9", 404),
        ("?artifact_id=3", 422),
    ] {
        let body = assert_contract_response(
            server.get(&format!("{route}{query}")).await,
            "get",
            route,
            status,
        )
        .await;
        let error: Value = serde_json::from_slice(&body).unwrap();
        assert!(error["error"].is_string(), "{query}: {error}");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-wasm"))
        .arg("--artifacts")
        .arg(server.root.path().join("artifacts"))
        .args(["--artifact-id", "1", "--identification"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        report
    );
}

#[tokio::test]
async fn wasm_pseudocode_route_lifts_one_function_in_windows_and_refuses_bad_input() {
    let server = Server::start().await;
    let bytes = wat::parse_str(
        r#"(module (import "env" "log" (func (param i32))) (memory 1)
            (func (export "run") (param i32) (result i32) (local i32)
              local.get 0 i32.load offset=8 i32.const 1 i32.add local.set 1
              local.get 1 call 0
              local.get 1))"#,
    )
    .unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    let body = assert_contract_response(
        server
            .get("/api/wasm/pseudocode?artifact_id=1&function=1")
            .await,
        "get",
        "/api/wasm/pseudocode",
        200,
    )
    .await;
    let lift: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(lift["schema"], "wasm-pseudocode-v1");
    assert_eq!(lift["sha256"], hash.as_str());
    assert_eq!(lift["status"], "complete");
    assert_eq!(lift["name"], "run");
    assert_eq!(lift["lifted_instructions"], lift["instruction_count"]);
    let text = lift["text"].as_str().unwrap();
    assert!(text.contains("l1 = i32.load(p0, offset 8) + 1"), "{text}");
    assert!(text.contains("env.log(l1)"), "{text}");
    assert_eq!(lift["callees"], json!([[0, "env.log", "import"]]));
    // A window pages the same lines.
    let page: Value = server
        .get("/api/wasm/pseudocode?artifact_id=1&function=1&line_offset=1&line_limit=2")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(page["window"]["lines"], 2);
    assert_eq!(page["window"]["next_line_offset"], 3);
    assert_eq!(page["lines"][0], lift["lines"][1]);
    // The text view is the same listing without what describes its lines.
    let read = async |query: String| -> Value {
        let response = server
            .get(&format!("/api/wasm/pseudocode?artifact_id=1&{query}"))
            .await;
        let route = "/api/wasm/pseudocode";
        serde_json::from_slice(&assert_contract_response(response, "get", route, 200).await)
            .unwrap()
    };
    let plain = read("function=1&view=text".into()).await;
    assert_eq!(plain["schema"], "wasm-pseudocode-text-v1");
    for field in ["text", "line_count", "status", "name", "window", "sha256"] {
        assert_eq!(plain[field], lift[field], "{field}");
    }
    assert!(plain.get("lines").is_none() && plain.get("callees").is_none());
    // Every byte a line covers finds that line of that function.
    let mut found = 0;
    for (line, row) in lift["lines"].as_array().unwrap().iter().enumerate() {
        for range in row[3].as_array().unwrap() {
            let (start, end) = (range[0].as_u64().unwrap(), range[1].as_u64().unwrap());
            for byte in [start, end - 1] {
                let at = read(format!("byte_offset={byte}&line_limit=1&view=text")).await;
                assert_eq!(at["function_index"], 1);
                assert_eq!(at["window"]["byte_line"], line, "byte {byte}");
                assert_eq!(at["window"]["line_offset"], line);
                let text = at["text"].as_str().unwrap().trim_end_matches('\n');
                assert_eq!(
                    text,
                    lift["text"].as_str().unwrap().lines().nth(line).unwrap()
                );
                found += 1;
            }
        }
    }
    assert!(found >= 6, "{found}");
    for (path, expected) in [
        ("/api/wasm/pseudocode?artifact_id=1&byte_offset=0", 404),
        ("/api/wasm/pseudocode?artifact_id=1&byte_offset=99999", 404),
        (
            "/api/wasm/pseudocode?artifact_id=1&function=1&byte_offset=60",
            400,
        ),
        (
            "/api/wasm/pseudocode?artifact_id=1&byte_offset=60&line_offset=1",
            400,
        ),
        (
            "/api/wasm/pseudocode?artifact_id=1&function=1&view=all",
            400,
        ),
        ("/api/wasm/pseudocode?artifact_id=1", 400),
        ("/api/wasm/pseudocode?artifact_id=1&function=abc", 400),
        ("/api/wasm/pseudocode?artifact_id=1&function=1&extra=1", 400),
        (
            "/api/wasm/pseudocode?artifact_id=1&function=1&line_limit=0",
            400,
        ),
        (
            "/api/wasm/pseudocode?artifact_id=1&function=1&line_limit=2001",
            400,
        ),
        (
            "/api/wasm/pseudocode?artifact_id=1&function=1&line_offset=999",
            400,
        ),
        ("/api/wasm/pseudocode?artifact_id=1&function=0", 404),
        ("/api/wasm/pseudocode?artifact_id=1&function=9", 404),
        ("/api/wasm/pseudocode?artifact_id=2&function=1", 404),
    ] {
        let response = server.get(path).await;
        assert_eq!(response.status().as_u16(), expected, "{path}");
        let body: Value = response.json().await.unwrap();
        assert!(body["error"].is_string(), "{path}: {body}");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-wasm"))
        .arg("--artifacts")
        .arg(server.root.path().join("artifacts"))
        .args(["--artifact-id", "1", "--pseudocode-function", "1"])
        .output()
        .unwrap();
    assert!(output.status.success());
    // Only the loopback route joins researcher names; the CLI is otherwise
    // the same document.
    let mut joined = lift.clone();
    assert_eq!(joined["analyst_names"]["status"], "none");
    joined.as_object_mut().unwrap().remove("analyst_names");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        joined
    );
    // A body whose final end became a nop is malformed, and the route says so.
    let mut bad = bytes.clone();
    let position = bad.iter().rposition(|byte| *byte == 0x0b).unwrap();
    bad[position] = 0x01;
    let hash = hex::encode(Sha256::digest(&bad));
    let artifact = json!({"protocol_version":1,"artifact_id":"3","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/bad.wasm","mime_type":"application/wasm","byte_size":bad.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bad);
    assert_contract_response(
        server
            .get("/api/wasm/pseudocode?artifact_id=3&function=1")
            .await,
        "get",
        "/api/wasm/pseudocode",
        422,
    )
    .await;
}

#[tokio::test]
async fn wasm_value_flow_route_matches_its_contract_and_the_native_helper() {
    let server = Server::start().await;
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/fixtures/wasm-value-flow/value-flow.wasm"
    ))
    .unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/value-flow.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    let response = server
        .get("/api/wasm/value-flow?artifact_id=1&function=2&local=0&interprocedural=true")
        .await;
    assert_eq!(response.status().as_u16(), 200);
    let flow: Value = response.json().await.unwrap();
    let spec = specification();
    assert_schema(
        &spec,
        &spec["components"]["schemas"]["WasmValueFlow"],
        &flow,
        "value flow",
    );
    assert_eq!(flow["schema"], "wasm-value-flow-v2");
    assert_eq!(flow["sha256"], hash);
    assert_eq!(flow["complete"], false);
    assert!(flow["node_count"].as_u64().unwrap() > 10);
    assert!(
        flow["callers"]["count"].as_u64().unwrap() >= 1,
        "{}",
        flow["callers"]
    );
    let sites = server
        .get("/api/wasm/call-sites?artifact_id=1&function=2")
        .await;
    assert_eq!(sites.status().as_u16(), 200);
    let sites: Value = sites.json().await.unwrap();
    assert_schema(
        &spec,
        &spec["components"]["schemas"]["WasmCallSites"],
        &sites,
        "call sites",
    );
    assert_eq!(sites["schema"], "wasm-call-sites-v1");
    assert_eq!(sites["count"], 1);
    let page = server
        .get("/api/wasm/value-flow?artifact_id=1&function=2&local=0&node_limit=2&source_limit=1&join_limit=1")
        .await;
    assert_eq!(page.status().as_u16(), 200);
    let page: Value = page.json().await.unwrap();
    assert_schema(
        &spec,
        &spec["components"]["schemas"]["WasmValueFlow"],
        &page,
        "value flow page",
    );
    assert_eq!(page["nodes"].as_array().unwrap().len(), 2);
    assert_eq!(page["node_count"], flow["node_count"]);
    let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-wasm"))
        .arg("--artifacts")
        .arg(server.root.path().join("artifacts"))
        .args([
            "--artifact-id",
            "1",
            "--value-flow",
            "function=2&local=0&interprocedural=true",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        flow
    );
    for (path, expected) in [
        ("/api/wasm/value-flow?function=2&local=0", 400),
        ("/api/wasm/value-flow?artifact_id=1&local=0", 400),
        ("/api/wasm/value-flow?artifact_id=1&function=2", 400),
        (
            "/api/wasm/value-flow?artifact_id=1&function=2&local=0&extra=1",
            400,
        ),
        (
            "/api/wasm/value-flow?artifact_id=1&function=2&offset=1",
            404,
        ),
        ("/api/wasm/value-flow?artifact_id=1&function=0&local=0", 404),
        ("/api/wasm/value-flow?artifact_id=2&function=2&local=0", 404),
        (
            "/api/wasm/value-flow?artifact_id=1&function=2&local=0&node_limit=0",
            400,
        ),
        ("/api/wasm/call-sites?artifact_id=1", 400),
        ("/api/wasm/call-sites?artifact_id=1&function=99", 404),
        ("/api/wasm/call-sites?artifact_id=1&function=2&extra=1", 400),
    ] {
        let response = server.get(path).await;
        assert_eq!(response.status().as_u16(), expected, "{path}");
        let body: Value = response.json().await.unwrap();
        assert!(body["error"].is_string(), "{path}: {body}");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-wasm"))
        .arg("--artifacts")
        .arg(server.root.path().join("artifacts"))
        .args([
            "--artifact-id",
            "1",
            "--value-flow",
            "artifact_id=1&function=2&local=0",
        ])
        .output()
        .unwrap();
    let refused: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(refused["status"], 400, "{refused}");
}
