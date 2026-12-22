//! Wasm function names joined into every Wasm read without replacing
//! captured names.
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[tokio::test]
async fn wasm_function_names_join_every_wasm_read_and_never_replace_captured_names() {
    let server = Server::start().await;
    let bytes = wat::parse_str(
        r#"(module (import "env" "log" (func (param i32)))
            (func $helper (result i32) i32.const 7)
            (func (export "run") (param f64) (result i32) call $helper))"#,
    )
    .unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    server.file("events.jsonl", b"");
    // Unnamed: every read says nothing is saved and joins nothing.
    let body = assert_contract_response(
        server.get("/api/wasm?artifact_id=1").await,
        "get",
        "/api/wasm",
        200,
    )
    .await;
    let report: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(report["analyst_names"]["status"], "none");
    assert!(
        report["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row.get("analyst_name").is_none())
    );
    let call = report["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["text"].as_str().is_some_and(|t| t.starts_with("call ")))
        .unwrap()
        .clone();
    assert_eq!(
        call["target_function_index"], 1,
        "A direct callee is structure"
    );
    // An unrelated Analyst file must survive the narrow write.
    let notes = json!({"action":"replace_local_analyst_workspace","expected_generation":0,
        "folders":[{"id":1,"name":"Analyst Workspace","parent_id":null}],
        "files":[{"id":4,"folder_id":1,"name":"notes.md","kind":"scratchpad","language":"markdown","content":"keep"}]});
    assert_eq!(
        server
            .action("/api/local-analyst/actions", notes)
            .await
            .status()
            .as_u16(),
        200
    );
    let set = |function: u32, name: &str, expected: Value| json!({"action":"set_wasm_function_name","sha256":hash,"function":function,"name":name,"expected_name":expected});
    let body = assert_contract_response(
        server
            .action(
                "/api/local-analyst/actions",
                set(1, "encode_payload", Value::Null),
            )
            .await,
        "post",
        "/api/local-analyst/actions",
        200,
    )
    .await;
    let result: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(result["key"], format!("wasm-function:{hash}:1"));
    assert_eq!(result["changed"], true);
    assert_contract_response(
        server
            .action(
                "/api/local-analyst/actions",
                set(0, "host_log", Value::Null),
            )
            .await,
        "post",
        "/api/local-analyst/actions",
        200,
    )
    .await;
    // A stale expectation writes nothing.
    assert_contract_response(
        server
            .action("/api/local-analyst/actions", set(1, "other", Value::Null))
            .await,
        "post",
        "/api/local-analyst/actions",
        409,
    )
    .await;
    for bad in [
        json!({"action":"set_wasm_function_name","sha256":"ABC","function":1,"name":"x"}),
        json!({"action":"set_wasm_function_name","sha256":hash,"function":-1,"name":"x"}),
        json!({"action":"set_wasm_function_name","sha256":hash,"function":1,"name":"a\u{202e}b"}),
        json!({"action":"set_wasm_function_name","sha256":hash,"function":1,"name":"x","extra":1}),
    ] {
        assert_contract_response(
            server.action("/api/local-analyst/actions", bad).await,
            "post",
            "/api/local-analyst/actions",
            400,
        )
        .await;
    }
    let library: Value = server.get("/api/local-analyst").await.json().await.unwrap();
    assert!(
        library["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| file["content"] == "keep")
    );
    // Inspect: headers by function_index, call rows by their target.
    let body = assert_contract_response(
        server.get("/api/wasm?artifact_id=1").await,
        "get",
        "/api/wasm",
        200,
    )
    .await;
    let report: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(report["analyst_names"]["status"], "ready");
    assert_eq!(
        report["analyst_names"]["functions"],
        json!([[0, "host_log"], [1, "encode_payload"]])
    );
    let rows = report["rows"].as_array().unwrap();
    let header = rows
        .iter()
        .find(|row| row["kind"] == "function" && row["function_index"] == 1)
        .unwrap();
    assert_eq!(header["analyst_name"], "encode_payload");
    // Each function has its own type, and its header sits at its own body,
    // so a name keyed on a wrong index (one that drops the imports) fails.
    assert_eq!(
        header["text"], "func 1 (type 1)",
        "Captured text is unchanged"
    );
    let bodies: Vec<usize> = wasmparser::Parser::new(0)
        .parse_all(&bytes)
        .filter_map(|payload| match payload.unwrap() {
            wasmparser::Payload::CodeSectionEntry(body) => Some(body.range().start),
            _ => None,
        })
        .collect();
    assert_eq!(header["byte_offset"], bodies[0], "func 1 is the first body");
    let run = rows
        .iter()
        .find(|row| row["kind"] == "function" && row["function_index"] == 2)
        .unwrap();
    assert_eq!(run["text"], "func 2 (type 2)");
    assert_eq!(run["byte_offset"], bodies[1]);
    assert!(run.get("analyst_name").is_none());
    let import = rows.iter().find(|row| row["kind"] == "import").unwrap();
    assert_eq!(import["analyst_name"], "host_log");
    let call = rows
        .iter()
        .find(|row| row["target_function_index"] == 1)
        .unwrap();
    assert_eq!(call["target_analyst_name"], "encode_payload");
    assert!(
        call.get("analyst_name").is_none(),
        "A body row is not its function's header"
    );
    let windowed: Value = server
        .get("/api/wasm?artifact_id=1&row_offset=0&row_limit=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        windowed["analyst_names"]["functions"]
            .as_array()
            .unwrap()
            .len(),
        2,
        "A row window keeps the module's names"
    );
    // The function list keeps captured names separate.
    let body = assert_contract_response(
        server.get("/api/wasm/functions?artifact_id=1").await,
        "get",
        "/api/wasm/functions",
        200,
    )
    .await;
    let index: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        index["names"],
        json!([[1, "helper"], [2, "run"]]),
        "The name section stays as decoded"
    );
    assert_eq!(
        index["analyst_names"]["functions"],
        json!([[0, "host_log"], [1, "encode_payload"]])
    );
    let body = assert_contract_response(
        server.get("/api/wasm/graph?artifact_id=1&function=1").await,
        "get",
        "/api/wasm/graph",
        200,
    )
    .await;
    let graph: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(graph["analyst_name"], "encode_payload");
    let body = assert_contract_response(
        server.get("/api/wasm/graph?artifact_id=1&function=2").await,
        "get",
        "/api/wasm/graph",
        200,
    )
    .await;
    let graph: Value = serde_json::from_slice(&body).unwrap();
    assert!(graph.get("analyst_name").is_none());
    assert_eq!(
        graph["analyst_names"]["functions"][1],
        json!([1, "encode_payload"])
    );
    // The readable view: the named function carries its name beside the
    // module's, and a caller's text keeps the module's name for the call.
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
    assert_eq!(lift["analyst_name"], "encode_payload");
    assert_eq!(lift["name"], "helper");
    assert_eq!(lift["analyst_names"]["status"], "ready");
    let body = assert_contract_response(
        server
            .get("/api/wasm/pseudocode?artifact_id=1&function=2")
            .await,
        "get",
        "/api/wasm/pseudocode",
        200,
    )
    .await;
    let lift: Value = serde_json::from_slice(&body).unwrap();
    assert!(lift.get("analyst_name").is_none());
    assert_eq!(
        lift["analyst_names"]["functions"][1],
        json!([1, "encode_payload"])
    );
    assert!(
        lift["text"].as_str().unwrap().contains("return helper()"),
        "{}",
        lift["text"]
    );
    assert_eq!(lift["callees"], json!([[1, "helper", "name_section"]]));
    // Cross-references: the selected function and the rows that name one.
    let helper_offset = index["functions"][0][1].as_u64().unwrap();
    let route =
        format!("/api/xrefs?kind=artifact&session_id=1&artifact_id=1&byte_offset={helper_offset}");
    let body = assert_contract_response(server.get(&route).await, "get", "/api/xrefs", 200).await;
    let xrefs: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(xrefs["selection"]["wasm_sha256"], hash);
    assert_eq!(xrefs["selection"]["function_index"], 1);
    assert_eq!(xrefs["selection"]["analyst_name"], "encode_payload");
    let caller = xrefs["pages"]["in"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["kind"] == "wasm_call")
        .unwrap();
    assert_eq!(caller["function_index"], 2);
    assert_eq!(
        caller["name"], "run",
        "The captured export name stays the row name"
    );
    assert!(caller.get("analyst_name").is_none());
    // Other bytes are another module: no name follows a different digest.
    let other = wat::parse_str(r#"(module (func) (func (export "x")))"#).unwrap();
    let other_hash = hex::encode(Sha256::digest(&other));
    let second = json!({"protocol_version":1,"artifact_id":"2","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":other.len(),"sha256":other_hash,"sensitive":false,"content_path":format!("blobs/{other_hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n{second}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{other_hash}.bin"), &other);
    let report: Value = server
        .get("/api/wasm?artifact_id=2")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(report["analyst_names"]["functions"], json!([]));
    // Clearing the last names leaves none.
    for (function, name) in [(1, "encode_payload"), (0, "host_log")] {
        assert_contract_response(
            server
                .action("/api/local-analyst/actions", set(function, "", json!(name)))
                .await,
            "post",
            "/api/local-analyst/actions",
            200,
        )
        .await;
    }
    let report: Value = server
        .get("/api/wasm?artifact_id=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(report["analyst_names"]["functions"], json!([]));
    // Names an older version saved in the Analyst library still join, and the
    // next write moves them into the store.
    let save = |library: &Value, content: String| {
        json!({"action":"replace_local_analyst_workspace",
        "expected_generation":library["generation"],"folders":library["folders"],
        "files":[{"id":4,"folder_id":1,"name":"notes.md","kind":"scratchpad","language":"markdown","content":"keep"},
            {"id":5,"folder_id":1,"name":"Evidence names.reb-names.json","kind":"scratchpad","language":"json","content":content}]})
    };
    let library = || async {
        let library: Value = server.get("/api/local-analyst").await.json().await.unwrap();
        library
    };
    let old = json!({"document_kind":"reb-evidence-names","contract_version":2,"scope":"local-analyst-library",
        "requests":[],"artifacts":[],"vm_programs":[],
        "wasm_modules":[{"sha256":hash,"functions":[{"function":2,"name":"from_before"}]}]});
    let replace = save(&library().await, old.to_string());
    let status = server.action("/api/local-analyst/actions", replace).await;
    assert_eq!(status.status().as_u16(), 200);
    let report = |status: &'static str| {
        let server = &server;
        async move {
            let body = assert_contract_response(
                server.get("/api/wasm?artifact_id=1").await,
                "get",
                "/api/wasm",
                200,
            )
            .await;
            let report: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(report["analyst_names"]["status"], status);
            report["analyst_names"].clone()
        }
    };
    assert_eq!(
        report("ready").await["functions"],
        json!([[2, "from_before"]])
    );
    assert_contract_response(
        server
            .action("/api/local-analyst/actions", set(1, "x", Value::Null))
            .await,
        "post",
        "/api/local-analyst/actions",
        200,
    )
    .await;
    let moved = library().await;
    assert!(!moved.to_string().contains("from_before"));
    assert!(moved.to_string().contains("keep"));
    assert_eq!(
        report("ready").await["functions"],
        json!([[1, "x"], [2, "from_before"]])
    );
    // A names document that cannot be read stops no write, and reads say so.
    let replace = save(
        &moved,
        "{\"document_kind\":\"reb-evidence-names\",\"contract_version\":9}".into(),
    );
    let status = server.action("/api/local-analyst/actions", replace).await;
    assert_eq!(status.status().as_u16(), 200);
    assert_eq!(report("ready").await["names_document"], "malformed");
    assert_contract_response(
        server
            .action("/api/local-analyst/actions", set(1, "y", json!("x")))
            .await,
        "post",
        "/api/local-analyst/actions",
        200,
    )
    .await;
}
