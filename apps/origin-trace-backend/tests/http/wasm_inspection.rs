//! Wasm inspection: offsets, identity, limits and original bytes, and
//! section requests that reach late tables.
use crate::support::{Server, assert_contract_response, assert_schema, specification};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::process::Command;

#[tokio::test]
async fn wasm_inspection_preserves_offsets_identity_limits_and_original_bytes() {
    let server = Server::start().await;
    fn leb(mut n: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        loop {
            let byte = (n & 127) as u8;
            n >>= 7;
            bytes.push(byte | if n > 0 { 128 } else { 0 });
            if n == 0 {
                break;
            }
        }
        bytes
    }
    fn section(module: &mut Vec<u8>, id: u8, data: &[u8]) {
        module.push(id);
        module.extend(leb(data.len()));
        module.extend(data);
    }
    fn module(nops: usize) -> Vec<u8> {
        let mut bytes = b"\0asm\x01\0\0\0".to_vec();
        section(&mut bytes, 1, &[1, 0x60, 0, 1, 0x7f]);
        section(
            &mut bytes,
            2,
            &[1, 3, b'e', b'n', b'v', 4, b's', b'e', b'e', b'd', 0, 0],
        );
        section(&mut bytes, 3, &[1, 0]);
        section(&mut bytes, 7, &[1, 3, b'r', b'u', b'n', 0, 1]);
        let mut body = vec![0, 0x10, 0, 0x41, 7, 0x6a];
        body.extend(vec![1; nops]);
        body.push(0x0b);
        let mut code = vec![1];
        code.extend(leb(body.len()));
        code.extend(body);
        section(&mut bytes, 10, &code);
        bytes
    }
    let put = |bytes: &[u8], kind: &str| {
        let hash = hex::encode(Sha256::digest(bytes));
        let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":kind,"url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
        server.file(
            "artifacts/manifest.jsonl",
            format!("{artifact}\n").as_bytes(),
        );
        server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
        hash
    };
    let bytes = module(0);
    let hash = put(&bytes, "wasm");
    let response = server.get("/api/wasm?artifact_id=1").await;
    assert_eq!(response.status(), 200);
    let report: Value = response.json().await.unwrap();
    let spec = specification();
    let contract = |document: &Value, label: &str| {
        assert_schema(
            &spec,
            &spec["components"]["schemas"]["WasmInspection"],
            document,
            label,
        )
    };
    contract(&report, "whole module");
    assert_eq!(report["status"], "decoded");
    assert_eq!(report["sha256"], hash);
    assert_eq!(report["imported_functions"], 1);
    assert_eq!(report["defined_functions"], 1);
    let rows = report["rows"].as_array().unwrap();
    let op = rows
        .iter()
        .find(|r| {
            r["kind"] == "instruction" && r["text"].as_str().unwrap().starts_with("i32.const")
        })
        .unwrap();
    assert_eq!(op["function_index"], 1);
    let start = op["byte_offset"].as_u64().unwrap() as usize;
    let end = op["byte_end"].as_u64().unwrap() as usize;
    assert_eq!(&bytes[start..end], &[0x41, 7]);
    let repeated: Value = server
        .get("/api/wasm?artifact_id=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(repeated, report);
    assert_eq!(
        server
            .get("/api/artifacts/1/content")
            .await
            .bytes()
            .await
            .unwrap()
            .as_ref(),
        bytes
    );
    let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-wasm"))
        .arg("--artifacts")
        .arg(server.root.path().join("artifacts"))
        .args(["--artifact-id", "1"])
        .output()
        .unwrap();
    assert!(output.status.success());
    // The native helper has no Analyst library; only the loopback route joins
    // researcher names, so its status member is the one difference.
    let mut joined = report.clone();
    assert_eq!(joined["analyst_names"]["status"], "none");
    joined.as_object_mut().unwrap().remove("analyst_names");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        joined
    );
    // Names may contain newlines. They must not create additional display rows
    // and silently shift instruction links to unrelated original bytes.
    let mut multiline = bytes.clone();
    let name = multiline.windows(3).position(|w| w == b"env").unwrap();
    multiline[name..name + 3].copy_from_slice(b"\n\r\t");
    put(&multiline, "wasm");
    let escaped: Value = server
        .get("/api/wasm?artifact_id=1")
        .await
        .json()
        .await
        .unwrap();
    let escaped_rows = escaped["rows"].as_array().unwrap();
    assert!(escaped_rows.iter().all(|r| {
        !r["text"]
            .as_str()
            .unwrap()
            .contains(['\n', '\r', '\t', '\u{2028}', '\u{2029}'])
    }));
    assert!(
        escaped_rows
            .iter()
            .any(|r| r["kind"] == "import" && r["text"].as_str().unwrap().contains("\\n\\r\\t"))
    );
    assert_eq!(
        escaped_rows
            .iter()
            .find(|r| r["kind"] == "instruction"
                && r["text"].as_str().unwrap().starts_with("i32.const")),
        Some(op)
    );
    let mut unicode_name = bytes.clone();
    unicode_name[name..name + 3].copy_from_slice("\u{2028}".as_bytes());
    put(&unicode_name, "wasm");
    let escaped: Value = server
        .get("/api/wasm?artifact_id=1")
        .await
        .json()
        .await
        .unwrap();
    assert!(
        escaped["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "import" && r["text"].as_str().unwrap().contains("\\u{2028}"))
    );
    put(&bytes, "wasm");
    for query in [
        "",
        "?artifact_id=01",
        "?artifact_id=0",
        "?artifact_id=1&artifact_id=1",
    ] {
        assert_eq!(server.get(&format!("/api/wasm{query}")).await.status(), 400);
    }
    assert_eq!(server.get("/api/wasm?artifact_id=2").await.status(), 404);
    put(&bytes, "javascript");
    assert_eq!(server.get("/api/wasm?artifact_id=1").await.status(), 400);
    // Every row of a module is reachable one window at a time, in binary
    // order, where version 1 stopped at 8,192 rows.
    let large = module(10000);
    put(&large, "wasm");
    let read = |route: String| {
        let server = &server;
        async move {
            let response = server.get(&route).await;
            assert_eq!(response.status(), 200, "{route}");
            response.json::<Value>().await.unwrap()
        }
    };
    let first = read("/api/wasm?artifact_id=1".into()).await;
    contract(&first, "first window");
    assert_eq!(first["status"], "decoded");
    assert_eq!(first["omissions"], json!([]));
    let total = first["row_window"]["total_rows"].as_u64().unwrap();
    assert!(total > 10000);
    let shown = first["rows"].as_array().unwrap().len();
    assert!(shown > 0 && shown <= 2048);
    assert_eq!(first["row_window"]["next_offset"], shown);
    let mut every = Vec::new();
    let mut next = Some(0);
    while let Some(offset) = next {
        let window = read(format!("/api/wasm?artifact_id=1&row_offset={offset}")).await;
        contract(&window, "a later window");
        assert_eq!(window["row_window"]["offset"], offset);
        assert_eq!(window["defined_functions"], first["defined_functions"]);
        every.extend(window["rows"].as_array().unwrap().iter().cloned());
        next = window["row_window"]["next_offset"].as_u64();
    }
    assert_eq!(every.len() as u64, total);
    assert!(
        every
            .windows(2)
            .all(|pair| pair[0]["byte_offset"].as_u64() <= pair[1]["byte_offset"].as_u64())
    );
    assert_eq!(
        every.iter().filter(|row| row["text"] == "nop").count(),
        10000
    );
    assert_eq!(every.last().unwrap()["text"], "end");
    let rest = read(format!("/api/wasm?artifact_id=1&row_offset={total}")).await;
    assert_eq!(rest["rows"], json!([]));
    assert_eq!(rest["row_window"]["next_offset"], Value::Null);
    // A window starts at the row for an original byte: the row there, or the
    // last one that starts before it.
    let nop = every.iter().position(|row| row["text"] == "nop").unwrap() + 5000;
    let byte = every[nop]["byte_offset"].as_u64().unwrap();
    let located = read(format!(
        "/api/wasm?artifact_id=1&byte_offset={byte}&row_limit=3"
    ))
    .await;
    contract(&located, "located window");
    assert_eq!(located["row_window"]["offset"], nop);
    assert_eq!(located["rows"].as_array().unwrap()[..], every[nop..nop + 3]);
    let constant = every
        .iter()
        .position(|row| row["text"].as_str().unwrap().starts_with("i32.const"))
        .unwrap();
    let inside = every[constant]["byte_offset"].as_u64().unwrap() + 1;
    let within = read(format!(
        "/api/wasm?artifact_id=1&byte_offset={inside}&row_limit=1"
    ))
    .await;
    assert_eq!(within["row_window"]["offset"], constant);
    for query in [
        format!("&row_offset={}", total + 1),
        "&row_offset=0&byte_offset=20".into(),
        format!("&byte_offset={}", large.len()),
        "&byte_offset=0".into(),
        "&byte_offset=x".into(),
        "&row_offset=-1".into(),
        "&row_limit=0".into(),
        "&row_limit=2049".into(),
    ] {
        assert_contract_response(
            server.get(&format!("/api/wasm?artifact_id=1{query}")).await,
            "get",
            "/api/wasm",
            400,
        )
        .await;
    }
    // Find counts every match in every row on the backend and pages them.
    let search = |query: &str| format!("/api/wasm/search?artifact_id=1{query}");
    let found: Value = serde_json::from_slice(
        &assert_contract_response(
            server.get(&search("&q=NOP")).await,
            "get",
            "/api/wasm/search",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(found["schema"], "wasm-inspection-search-v1");
    assert_eq!(found["sha256"], first["sha256"]);
    assert_eq!(found["query"], "NOP");
    assert_eq!(found["total_matches"], 10000);
    assert_eq!(found["total_rows"], total);
    assert_eq!(found["matches"].as_array().unwrap().len(), 1000);
    assert_eq!(found["match_window"]["next_offset"], 1000);
    let first_nop = nop - 5000;
    assert_eq!(
        found["matches"][0],
        json!({"row":first_nop,"byte_offset":every[first_nop]["byte_offset"],"column":0,"length":3})
    );
    let last = read(search("&q=nop&match_offset=9999")).await;
    assert_eq!(last["matches"].as_array().unwrap().len(), 1);
    assert_eq!(last["matches"][0]["row"], first_nop + 9999);
    assert_eq!(last["match_window"]["next_offset"], Value::Null);
    assert_eq!(every[constant]["text"], "i32.const { value: 7 }");
    let constant_match = read(search("&q=CONST%20%7B%20value%3A%207&match_limit=5")).await;
    assert_eq!(constant_match["total_matches"], 1);
    assert_eq!(
        constant_match["matches"],
        json!([{"row":constant,"byte_offset":every[constant]["byte_offset"],"column":4,"length":16}])
    );
    let none = read(search("&q=unreachable")).await;
    assert_eq!(none["total_matches"], 0);
    assert_eq!(none["matches"], json!([]));
    let scoped = read(search("&q=nop&sections=export")).await;
    assert_eq!(scoped["total_matches"], 0);
    assert_eq!(scoped["requested_sections"], json!(["export"]));
    for query in [
        "",
        "&q=",
        "&q=a%0Ab",
        "&q=nop&match_limit=0",
        "&q=nop&match_limit=1001",
        "&q=nop&match_offset=10001",
        "&q=nop&q=nop",
        "&q=nop&row_offset=0",
    ] {
        assert_contract_response(
            server.get(&search(query)).await,
            "get",
            "/api/wasm/search",
            400,
        )
        .await;
    }
    assert_contract_response(
        server.get("/api/wasm/search?artifact_id=2&q=nop").await,
        "get",
        "/api/wasm/search",
        404,
    )
    .await;
    // No size refuses a module: one past version 1's 2 MiB limit decodes to
    // its last byte.
    let huge = module(2 * 1024 * 1024);
    put(&huge, "wasm");
    let tail = read(format!(
        "/api/wasm?artifact_id=1&byte_offset={}",
        huge.len() - 1
    ))
    .await;
    contract(&tail, "a window past 2 MiB");
    assert_eq!(tail["status"], "decoded");
    assert_eq!(tail["rows"][0]["text"], "end");
    assert_eq!(tail["rows"].as_array().unwrap().len(), 1);
    assert_eq!(tail["row_window"]["next_offset"], Value::Null);
    put(b"\0asm\x01\0\0\0", "wasm");
    let empty: Value = server
        .get("/api/wasm?artifact_id=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(empty["status"], "decoded");
    assert_eq!(empty["instructions"], 0);
    for malformed in [
        vec![],
        vec![0, 97, 115, 109],
        b"\0asm\x01\0\0\0\x0a\x02\x01\x7f".to_vec(),
    ] {
        put(&malformed, "wasm");
        assert_eq!(server.get("/api/wasm?artifact_id=1").await.status(), 422);
    }
    let mut missing_end = bytes.clone();
    missing_end.pop();
    let code = bytes.windows(4).position(|w| w == [0x0a, 9, 1, 7]).unwrap();
    missing_end[code + 1] -= 1;
    missing_end[code + 3] -= 1;
    put(&missing_end, "wasm");
    assert_eq!(server.get("/api/wasm?artifact_id=1").await.status(), 422);
    let mut trailing = bytes.clone();
    trailing.extend([0xff]);
    put(&trailing, "wasm");
    assert_eq!(server.get("/api/wasm?artifact_id=1").await.status(), 422);
    let hash = put(&bytes, "wasm");
    let mut corrupt = bytes.clone();
    corrupt[0] = 1;
    server.file(&format!("artifacts/blobs/{hash}.bin"), &corrupt);
    assert_eq!(server.get("/api/wasm?artifact_id=1").await.status(), 500);
}

#[tokio::test]
async fn wasm_section_requests_reach_late_tables_and_declare_what_they_left_out() {
    let server = Server::start().await;
    fn leb(mut n: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        loop {
            let byte = (n & 127) as u8;
            n >>= 7;
            bytes.push(byte | if n > 0 { 128 } else { 0 });
            if n == 0 {
                break;
            }
        }
        bytes
    }
    fn section(module: &mut Vec<u8>, id: u8, data: &[u8]) {
        module.push(id);
        module.extend(leb(data.len()));
        module.extend(data);
    }
    // A module shaped like a captured one: a few types, one import, many
    // declared functions, an export naming the last of them, bodies large
    // enough to exhaust the row budget, and data and custom sections that the
    // binary format places after the code section.
    fn module(functions: usize, nops: usize) -> Vec<u8> {
        assert!((1..128).contains(&functions), "single-byte LEB fixture");
        let mut bytes = b"\0asm\x01\0\0\0".to_vec();
        section(&mut bytes, 1, &[2, 0x60, 0, 0, 0x60, 0, 1, 0x7f]);
        section(
            &mut bytes,
            2,
            &[1, 3, b'e', b'n', b'v', 4, b's', b'e', b'e', b'd', 0, 0],
        );
        let mut declarations = vec![functions as u8];
        declarations.extend(std::iter::repeat_n(1u8, functions));
        section(&mut bytes, 3, &declarations);
        section(
            &mut bytes,
            7,
            &[1, 4, b'l', b'a', b's', b't', 0, functions as u8],
        );
        let mut body = vec![0];
        body.extend(std::iter::repeat_n(1u8, nops));
        body.push(0x0b);
        let mut code = vec![functions as u8];
        for _ in 0..functions {
            code.extend(leb(body.len()));
            code.extend(&body);
        }
        section(&mut bytes, 10, &code);
        section(&mut bytes, 11, &[1, 0, 0x41, 0, 0x0b, 3, 1, 2, 3]);
        section(&mut bytes, 0, &[4, b'n', b'a', b'm', b'e', 0xaa, 0xbb]);
        bytes
    }
    let put = |bytes: &[u8]| {
        let hash = hex::encode(Sha256::digest(bytes));
        let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
        server.file(
            "artifacts/manifest.jsonl",
            format!("{artifact}\n").as_bytes(),
        );
        server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
    };
    let spec = specification();
    let contract = |document: &Value, label: &str| {
        assert_schema(
            &spec,
            &spec["components"]["schemas"]["WasmInspection"],
            document,
            label,
        )
    };
    let inspect = async |query: &str| -> Value {
        let response = server.get(&format!("/api/wasm?artifact_id=1{query}")).await;
        assert_eq!(response.status(), 200, "{query}");
        response.json().await.unwrap()
    };
    let kinds = |document: &Value, kind: &str| -> Vec<Value> {
        document["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["kind"] == kind)
            .cloned()
            .collect()
    };

    // An unscoped request decodes the whole module, past the 8,192 rows where
    // version 1 stopped inside the code section, and pages reach the sections
    // the format places after it.
    put(&module(40, 250));
    let first = inspect("").await;
    contract(&first, "unscoped");
    assert_eq!(first["status"], "decoded");
    assert_eq!(
        first["coverage"],
        json!({"requested_sections":null,
            "analyzed_sections":["custom","type","import","function","export","code","data"],
            "excluded_sections":[],"truncated_sections":[],"section_map_complete":true})
    );
    let mut rows = Vec::new();
    let mut next = Some(0);
    while let Some(offset) = next {
        let window = inspect(&format!("&row_offset={offset}")).await;
        contract(&window, "unscoped window");
        rows.extend(window["rows"].as_array().unwrap().iter().cloned());
        next = window["row_window"]["next_offset"].as_u64();
    }
    assert!(rows.len() > 10_000);
    assert_eq!(
        rows.len() as u64,
        first["row_window"]["total_rows"].as_u64().unwrap()
    );
    let whole = json!({"rows": rows});
    assert_eq!(kinds(&whole, "data").len(), 1);
    assert_eq!(kinds(&whole, "custom").len(), 1);
    assert_eq!(kinds(&whole, "export").len(), 1);
    // Declarations are rows wherever the function section is selected.
    assert_eq!(kinds(&whole, "declaration").len(), 40);
    assert!(
        whole["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["text"].as_str().unwrap().starts_with("data section")),
        "The traversal names every section it reached"
    );

    // Scoping to the static tables resolves an export to its declared type
    // without decoding one function body.
    let tables = inspect("&sections=type,import,function,export").await;
    contract(&tables, "static tables");
    assert_eq!(tables["status"], "partial");
    assert_eq!(
        tables["coverage"],
        json!({"requested_sections":["type","import","function","export"],
            "analyzed_sections":["type","import","function","export"],
            "excluded_sections":["custom","code","data"],
            "truncated_sections":[],"section_map_complete":true})
    );
    assert!(
        tables["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value
                == "Only the requested sections were decoded: type, import, function, export.")
    );
    assert_eq!(tables["instructions"], 0);
    assert_eq!(tables["defined_functions"], 40);
    assert_eq!(tables["imported_functions"], 1);
    assert!(kinds(&tables, "instruction").is_empty() && kinds(&tables, "local").is_empty());
    assert!(tables["rows"].as_array().unwrap().len() < 128);
    let exported = kinds(&tables, "export")
        .into_iter()
        .find(|row| row["text"].as_str().unwrap().contains("\"last\""))
        .unwrap();
    let index = exported["text"]
        .as_str()
        .unwrap()
        .rsplit(' ')
        .next()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    assert_eq!(index, 40);
    let declaration = kinds(&tables, "declaration")
        .into_iter()
        .find(|row| row["function_index"] == json!(index))
        .expect("the exported function's declared type is reachable");
    assert_eq!(declaration["text"], "func 40 declares type 1");
    assert!(
        kinds(&tables, "type")
            .iter()
            .any(|row| row["text"] == "type 1: () -> (i32)")
    );

    // Sections the code section would otherwise hide are reachable on request.
    let late = inspect("&sections=data,custom").await;
    contract(&late, "late sections");
    assert_eq!(
        late["coverage"],
        json!({"requested_sections":["custom","data"],
            "analyzed_sections":["custom","data"],
            "excluded_sections":["type","import","function","export","code"],
            "truncated_sections":[],"section_map_complete":true})
    );
    assert_eq!(late["instructions"], 0);
    assert_eq!(kinds(&late, "data").len(), 1);
    assert!(
        kinds(&late, "custom")[0]["text"]
            .as_str()
            .unwrap()
            .contains("name")
    );
    assert_eq!(late["status"], "partial");

    // The CLI reads the same filter through the same provider.
    let cli = |args: &[&str]| -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-wasm"))
            .arg("--artifacts")
            .arg(server.root.path().join("artifacts"))
            .args(["--artifact-id", "1"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success());
        serde_json::from_slice(&output.stdout).unwrap()
    };
    // Only the loopback route joins researcher names.
    let mut joined = late.clone();
    joined.as_object_mut().unwrap().remove("analyst_names");
    assert_eq!(cli(&["--sections", "data,custom"]), joined);
    assert_eq!(
        cli(&["--sections", "exports"])["status"],
        400,
        "The CLI refuses an unknown section instead of inspecting the whole module"
    );

    // A complete unscoped traversal still claims the whole module.
    put(&module(2, 1));
    let small = inspect("").await;
    contract(&small, "complete");
    assert_eq!(small["status"], "decoded");
    assert_eq!(small["omissions"], json!([]));
    assert_eq!(
        small["coverage"],
        json!({"requested_sections":null,
            "analyzed_sections":["custom","type","import","function","export","code","data"],
            "excluded_sections":[],"truncated_sections":[],"section_map_complete":true})
    );
    // Requesting every section is still a request, so it cannot claim decoded.
    let every = inspect("&sections=custom,type,import,function,export,code,data").await;
    contract(&every, "every present section");
    assert_eq!(every["status"], "partial");
    assert_eq!(
        every["coverage"]["analyzed_sections"],
        small["coverage"]["analyzed_sections"]
    );
    assert_eq!(every["coverage"]["excluded_sections"], json!([]));

    // A filter that cannot be read as written is refused, never widened.
    for query in [
        "&sections=",
        "&sections=exports",
        "&sections=export,",
        "&sections=,export",
        "&sections=Export",
        "&sections=export%20",
        "&sections=unknown",
        "&sections=export&sections=type",
        "&section=export",
        "&sections=code&limit=1",
    ] {
        assert_eq!(
            server
                .get(&format!("/api/wasm?artifact_id=1{query}"))
                .await
                .status(),
            400,
            "{query}"
        );
    }
    let repeated = std::iter::repeat_n("export", 32)
        .collect::<Vec<_>>()
        .join(",");
    assert!(repeated.len() > 128);
    assert_eq!(
        server
            .get(&format!("/api/wasm?artifact_id=1&sections={repeated}"))
            .await
            .status(),
        400
    );
}
