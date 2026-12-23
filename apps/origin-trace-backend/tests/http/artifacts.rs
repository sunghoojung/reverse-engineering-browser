//! Artifact reads: filters, verified ranges, cached content, the artifact
//! map, text pages, search and Wasm row windows.
use crate::support::source_facts::put_source_facts_artifact;
use crate::support::{Server, assert_contract_response, assert_schema, jsonl, specification};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;

#[tokio::test]
async fn filtered_artifacts_select_by_kind_frame_host_and_digest() {
    let server = Server::start().await;
    let hash = |n: u64| format!("{:064x}", n);
    let records: Vec<_> = (1..=6u64)
        .map(|id| {
            json!({"protocol_version":1,"artifact_id":id.to_string(),"session_id":"1","navigation_id":"1",
                "frame_id":(id % 2).to_string(),"parent_artifact_id":"0","creator_event_id":"0",
                "kind":if id % 3 == 0 {"wasm"} else {"javascript"},
                "url":if id % 3 == 0 {format!("wasm://wasm/{id:08x}")} else {format!("https://Challenge.Example/s{id}.js")},
                "mime_type":"application/octet-stream","byte_size":id,"sha256":hash(id),"sensitive":false,
                "content_path":format!("blobs/{}.bin", hash(id))})
        })
        .collect();
    server.file("artifacts/manifest.jsonl", &jsonl(&records));
    let server = &server;
    let read = |path: &'static str| async move {
        let response = server.get(path).await;
        let status = response.status().as_u16();
        let bytes = assert_contract_response(response, "get", "/api/artifacts", status).await;
        (status, serde_json::from_slice::<Value>(&bytes).unwrap())
    };
    let ids = |page: &Value| {
        page["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|artifact| artifact["artifact_id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let (_, wasm) = read("/api/artifacts?kind=wasm").await;
    assert_eq!(ids(&wasm), vec!["3", "6"]);
    assert!(wasm["artifacts"][0].get("content_path").is_none());
    assert_eq!(wasm["query"]["filters"], json!({"kind":["wasm"]}));
    let (_, host) = read("/api/artifacts?host=challenge.example&frame_id=1").await;
    assert_eq!(ids(&host), vec!["1", "5"]);
    let (_, digest) = read(
        "/api/artifacts?sha256=0000000000000000000000000000000000000000000000000000000000000004",
    )
    .await;
    assert_eq!(ids(&digest), vec!["4"]);
    let (_, page) = read("/api/artifacts?kind=javascript&limit=2").await;
    assert_eq!(ids(&page), vec!["4", "5"]);
    assert!(page["query"]["next_before"].is_string());
    for bad in [
        "/api/artifacts?kinds=wasm",
        "/api/artifacts?sha256=ABC",
        "/api/artifacts?host=a/b",
    ] {
        assert_eq!(read(bad).await.0, 400, "{bad}");
    }
    // The kinds are a closed list, so another name is a mistake.
    let (status, unknown) = read("/api/artifacts?kind=wasm,script").await;
    assert_eq!(status, 400);
    let text = unknown["error"].as_str().unwrap();
    assert!(text.contains("Unknown kind.") && text.contains("javascript, wasm, source_map"));
    // An unfiltered read is a cursor page as well.
    let (_, unfiltered) = read("/api/artifacts?limit=1").await;
    assert_eq!(ids(&unfiltered), vec!["6"]);
    assert_eq!(unfiltered["query"]["filters"], json!({}));
    assert!(unfiltered["query"]["next_before"].is_string());
}

#[tokio::test]
async fn verified_range_from_large_artifact_and_corruption_rejection() {
    let server = Server::start().await;
    let bytes = vec![b'x'; 20 * 1024 * 1024];
    let hash = hex::encode(Sha256::digest(&bytes));
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"javascript","url":"https://example.test/source.js","mime_type":"text/javascript","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    // Each read hashes all 20 MiB in an unoptimized build before it answers,
    // and takes many times longer on a loaded machine: 10 s a MiB ends only a
    // hung backend.
    let within = Duration::from_secs(10 * (bytes.len() as u64 >> 20));
    let get = |path: String| {
        let request = server.client.get(format!("{}{path}", server.url));
        async move { request.timeout(within).send().await.unwrap() }
    };
    let response = get("/api/artifacts/1/content?offset=16777216&limit=16".into()).await;
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["x-artifact-truncated"], "true");
    assert_eq!(
        response.headers()["content-disposition"],
        "attachment; filename=\"artifact-1.bin\""
    );
    assert_eq!(
        assert_contract_response(response, "get", "/api/artifacts/{artifact_id}/content", 200)
            .await,
        &bytes[..16]
    );
    // The whole 20 MiB artifact in one verified response.
    let response = get(format!("/api/artifacts/1/content?limit={}", bytes.len())).await;
    assert_eq!(response.headers()["x-artifact-truncated"], "false");
    assert_eq!(
        response.headers()["x-artifact-total-bytes"],
        bytes.len().to_string()
    );
    assert!(
        assert_contract_response(response, "get", "/api/artifacts/{artifact_id}/content", 200)
            .await
            == bytes
    );
    let response =
        get("/api/artifacts/1/content?offset=16777216&limit=9223372036854775807".into()).await;
    assert_eq!(
        assert_contract_response(response, "get", "/api/artifacts/{artifact_id}/content", 200)
            .await
            .len(),
        bytes.len() - 16777216
    );
    // Search reads the whole 20 MiB file and counts every match exactly; a
    // page near the end reads only that file again.
    let search = |query: String| {
        let get = &get;
        async move {
            let response = get(format!("/api/artifacts/search?{query}")).await;
            let bytes =
                assert_contract_response(response, "get", "/api/artifacts/search", 200).await;
            serde_json::from_slice::<Value>(&bytes).unwrap()
        }
    };
    let counted = search("q=xxxxxxxx&limit=1".into()).await;
    let total = bytes.len() as u64 / 8;
    assert_eq!(counted["total_matches"], total);
    assert_eq!(counted["next_offset"], 1);
    assert_eq!(counted["coverage"]["bytes_searched"], bytes.len());
    let last = search(format!("q=xxxxxxxx&offset={}", total - 1)).await;
    assert_eq!(last["matches"][0]["byte_offset"], bytes.len() - 8);
    assert_eq!(last["matches"][0]["utf16_column"], bytes.len() - 7);
    assert_eq!(last["matches"][0]["clipped_before"], true);
    assert!(last["next_offset"].is_null());
    let response = get(format!("/api/artifacts/1/content?offset={}", bytes.len())).await;
    assert_eq!(response.headers()["x-artifact-truncated"], "false");
    assert!(
        assert_contract_response(response, "get", "/api/artifacts/{artifact_id}/content", 200)
            .await
            .is_empty()
    );
    for query in [
        "offset=-1",
        "offset=oops",
        "offset=20971521",
        "offset=1&offset=2",
        "limit=oops",
    ] {
        assert_contract_response(
            get(format!("/api/artifacts/1/content?{query}")).await,
            "get",
            "/api/artifacts/{artifact_id}/content",
            400,
        )
        .await;
    }
    let mut corrupt = bytes;
    corrupt[0] = b'y';
    server.file(&format!("artifacts/blobs/{hash}.bin"), &corrupt);
    assert_contract_response(
        get("/api/artifacts/1/content?offset=16777216&limit=16".into()).await,
        "get",
        "/api/artifacts/{artifact_id}/content",
        500,
    )
    .await;
}

#[tokio::test]
async fn cached_artifact_content_revalidates_complete_manifest_and_selection() {
    let server = Server::start().await;
    let first = put_source_facts_artifact(&server, b"first", "javascript");
    for _ in 0..2 {
        let response = server.get("/api/artifacts/7/content").await;
        assert_eq!(response.status(), 200);
        assert_eq!(response.bytes().await.unwrap().as_ref(), b"first");
    }
    // A replacement manifest and blob must update the same selected public ID.
    let second = put_source_facts_artifact(&server, b"other", "javascript");
    let response = server.get("/api/artifacts/7/content").await;
    assert_eq!(response.status(), 200);
    assert_eq!(response.bytes().await.unwrap().as_ref(), b"other");
    // Damage elsewhere in the manifest, a repeated ID or a line cut off, does
    // not hide the selected row. A repeated ID alone is refused by name.
    let mut unrelated = first.clone();
    unrelated["artifact_id"] = json!("8");
    server.file(
        "artifacts/manifest.jsonl",
        format!("{second}\n{unrelated}\n{unrelated}\n").as_bytes(),
    );
    assert_eq!(server.get("/api/artifacts/7/content").await.status(), 200);
    let repeated = server.get("/api/artifacts/8/content").await;
    assert_eq!(repeated.status(), 500);
    let repeated: Value = repeated.json().await.unwrap();
    assert_eq!(repeated["code"], "artifact_integrity");
    assert!(repeated["error"].as_str().unwrap().contains("artifact 8"));
    server.file(
        "artifacts/manifest.jsonl",
        format!("{second}\n{{").as_bytes(),
    );
    assert_eq!(server.get("/api/artifacts/7/content").await.status(), 200);
    server.file("artifacts/manifest.jsonl", format!("{second}\n").as_bytes());
    assert_eq!(server.get("/api/artifacts/7/content").await.status(), 200);
}

#[tokio::test]
async fn artifact_map_route_is_read_only_versioned_and_covers_the_whole_artifact() {
    let server = Server::start().await;
    let spec = specification();
    let mut rows = String::new();
    let mut put = |id: &str, bytes: &[u8], kind: &str, hash_override: Option<String>| {
        let hash = hash_override.unwrap_or_else(|| hex::encode(Sha256::digest(bytes)));
        let artifact = format!(
            r#"{{"protocol_version":1,"artifact_id":"{id}","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"{kind}","url":"https://example.test/{id}","mime_type":"application/octet-stream","byte_size":{},"sha256":"{hash}","sensitive":false,"content_path":"blobs/{hash}.bin"}}"#,
            bytes.len()
        );
        rows.push_str(&artifact);
        rows.push('\n');
        server.file("artifacts/manifest.jsonl", rows.as_bytes());
        server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
    };
    let mut module = b"\0asm\x01\0\0\0".to_vec();
    module.extend([1, 4, 1, 0x60, 0, 0]);
    module.extend(vec![0u8; 8192 - module.len()]);
    put("1", &module, "wasm", None);
    put("2", &[0x41; 1024], "javascript", None);
    put("3", b"tampered bytes", "javascript", Some("0".repeat(64)));
    let response = server.get("/api/artifact-map?artifact_id=1").await;
    assert_eq!(response.status(), 200);
    let report: Value = response.json().await.unwrap();
    assert_schema(
        &spec,
        &spec["components"]["schemas"]["ArtifactMap"],
        &report,
        "artifact map",
    );
    assert_eq!(report["version"], 1);
    assert_eq!(report["integrity"], "verified");
    assert_eq!(report["byte_length"], 8192);
    assert_eq!(report["grid"]["order"], "hilbert");
    assert_eq!(report["grid"]["side"], 4);
    assert_eq!(report["facts"]["source"], "wasm_section_frames");
    for (query, status) in [
        ("?artifact_id=1&extra=1", 400),
        ("", 400),
        ("?artifact_id=0", 404),
        ("?artifact_id=99", 404),
        ("?artifact_id=3", 500),
    ] {
        let route = format!("/api/artifact-map{query}");
        assert_contract_response(server.get(&route).await, "get", "/api/artifact-map", status)
            .await;
    }
    let map: Value = server
        .get("/api/artifact-map?artifact_id=2")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(map["facts"]["source"], "javascript_lexer");
}

#[tokio::test]
async fn artifact_text_pages_search_and_wasm_row_windows_follow_the_contract() {
    let server = Server::start().await;
    // A script whose multi-byte characters straddle page boundaries, a body,
    // and a Wasm module, each verified against its manifest digest.
    let script = format!("{}é\nconst Token = 'token';\n// TOKEN\n", "a".repeat(9));
    let body = b"{\"token\":\"abc\"}\x01\x02".to_vec();
    let module = wat::parse_str(
        "(module (func (export \"f\") (result i32) i32.const 1 i32.const 2 i32.add))",
    )
    .unwrap();
    let mut manifest = String::new();
    for (id, kind, bytes) in [
        ("1", "javascript", script.as_bytes().to_vec()),
        ("2", "request_body", body.clone()),
        ("3", "wasm", module.clone()),
        // Header blocks hold credential values, withheld unless asked for.
        (
            "6",
            "request_headers",
            b"cookie: sid=token-SECRET-COOKIE\r\n".to_vec(),
        ),
    ] {
        let hash = hex::encode(Sha256::digest(&bytes));
        let record = json!({"protocol_version":1,"artifact_id":id,"session_id":"4","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":kind,"url":format!("https://example.test/{id}"),"mime_type":"text/plain","byte_size":bytes.len(),"sha256":hash,"sensitive":kind == "request_body" || kind == "request_headers","content_path":format!("blobs/{hash}.bin")});
        let mut record = record;
        if kind == "request_body" || kind == "request_headers" {
            // One browser network record creates a body (native-network-v2.md).
            record["capture_origin"] = json!("network_request");
            record["execution_context_id"] = json!("0");
            record["creator_event_id"] = json!("5");
        }
        manifest.push_str(&format!("{record}\n"));
        server.file(&format!("artifacts/blobs/{hash}.bin"), &bytes);
    }
    server.file("artifacts/manifest.jsonl", manifest.as_bytes());
    let text = |query: &'static str| {
        let server = &server;
        async move {
            let response = server.get(&format!("/api/artifacts/1/text?{query}")).await;
            assert_contract_response(response, "get", "/api/artifacts/{artifact_id}/text", 200)
                .await
        }
    };
    let whole: Value = serde_json::from_slice(&text("").await).unwrap();
    assert_eq!(whole["text"], script);
    assert_eq!(whole["complete"], true);
    assert!(whole["next_offset"].is_null());
    assert_eq!(whole["artifact"]["kind"], "javascript");
    // Ten bytes end inside "é": the page finishes the character, and the next
    // page starts after it, so no byte is shown twice or lost.
    let first: Value = serde_json::from_slice(&text("length=10").await).unwrap();
    assert_eq!(first["text"], format!("{}é", "a".repeat(9)));
    assert_eq!(first["next_offset"], 11);
    assert_eq!(first["complete"], false);
    let inside: Value = serde_json::from_slice(&text("offset=10&length=4").await).unwrap();
    assert_eq!(
        inside["offset"], 11,
        "a page that starts inside a character begins at the next"
    );
    assert_eq!(inside["text"], "\ncon");
    let hexed: Value = serde_json::from_slice(&text("encoding=hex&length=2").await).unwrap();
    assert_eq!(
        (hexed["text"].as_str(), hexed["length"].as_u64()),
        (Some("6161"), Some(2))
    );
    let encoded: Value = serde_json::from_slice(&text("encoding=base64&length=3").await).unwrap();
    assert_eq!(encoded["text"], "YWFh");
    let end: Value = serde_json::from_slice(&text("offset=36").await).unwrap();
    assert!(end["next_offset"].is_null());
    for query in [
        "encoding=utf16",
        "offset=999",
        "length=0",
        "unknown=1",
        "offset=1&offset=2",
    ] {
        assert_contract_response(
            server.get(&format!("/api/artifacts/1/text?{query}")).await,
            "get",
            "/api/artifacts/{artifact_id}/text",
            400,
        )
        .await;
    }
    assert_contract_response(
        server.get("/api/artifacts/9/text").await,
        "get",
        "/api/artifacts/{artifact_id}/text",
        404,
    )
    .await;
    let refused = server.get("/api/artifacts/6/text").await;
    let refused =
        assert_contract_response(refused, "get", "/api/artifacts/{artifact_id}/text", 400).await;
    let refused = String::from_utf8_lossy(&refused);
    assert!(
        refused.contains("get_request_headers") && !refused.contains("SECRET-COOKIE"),
        "{refused}"
    );
    // Asked for, as reb-api mcp asks only with --allow-content, it reads as text.
    let asked: Value = serde_json::from_slice(
        &assert_contract_response(
            server
                .get("/api/artifacts/6/text?credential_values=1")
                .await,
            "get",
            "/api/artifacts/{artifact_id}/text",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(asked["text"], "cookie: sid=token-SECRET-COOKIE\r\n");
    let binary: Value = serde_json::from_slice(
        &assert_contract_response(
            server.get("/api/artifacts/2/text").await,
            "get",
            "/api/artifacts/{artifact_id}/text",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(binary["text"], "{\"token\":\"abc\"}\u{1}\u{2}");

    let search = |query: &'static str| {
        let server = &server;
        async move {
            let response = server.get(&format!("/api/artifacts/search?{query}")).await;
            let bytes =
                assert_contract_response(response, "get", "/api/artifacts/search", 200).await;
            serde_json::from_slice::<Value>(&bytes).unwrap()
        }
    };
    let folded = search("q=token&kind=javascript").await;
    let found = folded["matches"].as_array().unwrap();
    assert_eq!(found.len(), 3, "case folds by default");
    assert_eq!(folded["format"], "reb-artifact-search-v2");
    assert_eq!(
        (
            folded["total_matches"].as_u64(),
            folded["files_with_matches"].as_u64()
        ),
        (Some(3), Some(1))
    );
    assert_eq!(
        folded["files"],
        json!([{"artifact_id":"1","matches":3,"first_match":0,"valid_utf8":true,"lone_surrogates":0}])
    );
    assert_eq!(
        (
            found[0]["line"].as_u64(),
            found[0]["column"].as_u64(),
            found[0]["utf16_column"].as_u64(),
            found[0]["utf16_length"].as_u64(),
            found[0]["byte_offset"].as_u64(),
            found[0]["byte_length"].as_u64(),
        ),
        (Some(2), Some(7), Some(7), Some(5), Some(18), Some(5))
    );
    assert_eq!(found[0]["match"], "Token");
    assert_eq!(found[0]["before"], "const ");
    assert_eq!(found[0]["after"], " = 'token';");
    assert_eq!(found[0]["match_complete"], true);
    assert_eq!(folded["coverage"]["complete"], true);
    assert!(folded["next_offset"].is_null());
    // A regular expression runs in linear time; `^` is a line anchor.
    let expression = search("q=%5E%2F%2F%20t.k%5Cw%2B&regex=true&kind=javascript").await;
    assert_eq!(expression["total_matches"], 1);
    assert_eq!(expression["matches"][0]["match"], "// TOKEN");
    assert_eq!(expression["query"]["regex"], true);
    let literal = search("q=t.ken&kind=javascript").await;
    assert_eq!(literal["total_matches"], 0, "a literal's dot is text");
    let exact = search("q=token&match_case=true").await;
    let ids = exact["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["artifact_id"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        ["1", "2"],
        "case kept, every kind searched, oldest first"
    );
    let paged = search("q=token&limit=1&offset=1").await;
    assert_eq!(paged["matches"].as_array().unwrap().len(), 1);
    assert_eq!(paged["next_offset"], 2);
    assert_eq!(paged["matches"][0]["line"], 2);
    let cookies = search("q=SECRET-COOKIE").await;
    assert!(
        cookies["matches"].as_array().unwrap().is_empty(),
        "header blocks are searched only when credential values are asked for"
    );
    assert_eq!(cookies["coverage"]["artifacts_selected"], 3);
    let asked = search("q=SECRET-COOKIE&credential_values=1").await;
    assert_eq!(asked["matches"][0]["artifact_id"], "6");
    assert_eq!(asked["coverage"]["artifacts_selected"], 4);
    for query in [
        "q=",
        "q=a%0Ab",
        "q=a&match_case=yes",
        "q=a&credential_values=yes",
        "q=a&regex=yes",
        "q=(&regex=true",
        "q=a%E2%80%A8b",
        "q=a&after=1",
        "match_case=true",
    ] {
        assert_contract_response(
            server.get(&format!("/api/artifacts/search?{query}")).await,
            "get",
            "/api/artifacts/search",
            400,
        )
        .await;
    }

    let spec = specification();
    let all: Value = server
        .get("/api/wasm?artifact_id=3")
        .await
        .json()
        .await
        .unwrap();
    // A small module fits the first window, which says so.
    let total = all["rows"].as_array().unwrap().len();
    assert!(total > 3);
    assert_eq!(
        all["row_window"],
        json!({"offset":0,"rows":total,"total_rows":total,"next_offset":null})
    );
    let mut rows = Vec::new();
    let mut offset = 0;
    loop {
        let page: Value = server
            .get(&format!(
                "/api/wasm?artifact_id=3&row_offset={offset}&row_limit=2"
            ))
            .await
            .json()
            .await
            .unwrap();
        assert_schema(
            &spec,
            &spec["components"]["schemas"]["WasmInspection"],
            &page,
            "row window",
        );
        assert_eq!(page["row_window"]["total_rows"], total);
        rows.extend(page["rows"].as_array().unwrap().clone());
        match page["row_window"]["next_offset"].as_u64() {
            Some(next) => offset = next,
            None => break,
        }
    }
    assert_eq!(
        Value::Array(rows),
        all["rows"],
        "windows cover every row once"
    );
    for query in [
        "row_limit=0",
        "row_limit=2049",
        &format!("row_offset={}", total + 1),
    ] {
        assert_eq!(
            server
                .get(&format!("/api/wasm?artifact_id=3&{query}"))
                .await
                .status(),
            400,
            "{query}"
        );
    }
}
