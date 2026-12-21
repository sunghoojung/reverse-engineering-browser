//! `/api/wasm/annotations`: the module list, one module's pages, bulk writes,
//! joined comments, and carrying them to another build.
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const READ: &str = "/api/wasm/annotations";
const WRITE: &str = "/api/wasm/annotations/actions";

fn store(server: &Server, modules: &[&str]) -> Vec<(String, Vec<u8>)> {
    let mut manifest = String::new();
    let stored = modules
        .iter()
        .enumerate()
        .map(|(position, text)| {
            let bytes = wat::parse_str(text).unwrap();
            let sha = hex::encode(Sha256::digest(&bytes));
            let id = position + 1;
            let row = json!({"protocol_version":1,"artifact_id":id.to_string(),"session_id":"1",
                "navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0",
                "kind":"wasm","url":"https://example.test/module.wasm","mime_type":"application/wasm",
                "byte_size":bytes.len(),"sha256":sha,"sensitive":false,
                "content_path":format!("blobs/{sha}.bin")});
            manifest.push_str(&format!("{row}\n"));
            server.file(&format!("artifacts/blobs/{sha}.bin"), &bytes);
            (sha, bytes)
        })
        .collect();
    server.file("artifacts/manifest.jsonl", manifest.as_bytes());
    server.file("events.jsonl", b"");
    stored
}
async fn get(server: &Server, route: &str, path: &str, status: u16) -> Value {
    let body = assert_contract_response(server.get(route).await, "get", path, status).await;
    serde_json::from_slice(&body).unwrap()
}
async fn act(server: &Server, body: Value, status: u16) -> Value {
    let response = server.action(WRITE, body).await;
    let body = assert_contract_response(response, "post", WRITE, status).await;
    serde_json::from_slice(&body).unwrap()
}
/// Module offsets of each instruction of one defined function.
fn instructions(bytes: &[u8], defined: usize) -> Vec<u64> {
    wasmparser::Parser::new(0)
        .parse_all(bytes)
        .filter_map(|payload| match payload.unwrap() {
            wasmparser::Payload::CodeSectionEntry(body) => Some(body),
            _ => None,
        })
        .nth(defined)
        .unwrap()
        .get_operators_reader()
        .unwrap()
        .into_iter_with_offsets()
        .map(|row| row.unwrap().1 as u64)
        .collect()
}

#[tokio::test]
async fn comments_and_names_are_written_together_and_joined_into_reads() {
    let server = Server::start().await;
    let stored = store(
        &server,
        &[r#"(module (import "env" "log" (func (param i32)))
            (func $helper (result i32) i32.const 7)
            (func (export "run") (result i32) call $helper))"#],
    );
    let (sha, bytes) = &stored[0];
    let at = instructions(bytes, 0)[0];
    let list = get(&server, READ, READ, 200).await;
    assert_eq!(
        (&list["schema"], &list["total"]),
        (&json!("wasm-annotation-modules-v1"), &json!(0))
    );
    let long = "A finding.\nIt spans lines. ".repeat(20);
    let answer = act(
        &server,
        json!({"action":"set_wasm_annotations","sha256":sha,"entries":[
            {"function":1,"name":"constant_seven","comment":long,"expected_name":null},
            {"function":1,"offset":at,"comment":"the constant"},
            {"function":0,"comment":"host logger"}]}),
        200,
    )
    .await;
    assert_eq!(answer["saved"], 4);
    // The list says so, and answers its own tag until something changes.
    let response = server.get(READ).await;
    let tag = response.headers()["etag"].to_str().unwrap().to_owned();
    let conditional = || {
        server
            .client
            .get(format!("{}{READ}", server.url))
            .header("if-none-match", &tag)
            .send()
    };
    assert_eq!(conditional().await.unwrap().status().as_u16(), 304);
    let list = get(&server, READ, READ, 200).await;
    assert_eq!(
        list["modules"][0]["counts"],
        json!({"named":1,"commented":2,"instruction_comments":1})
    );
    // One module by digest or by artifact, which knows its functions.
    let page = get(&server, &format!("{READ}?sha256={sha}"), READ, 200).await;
    assert_eq!(page["rows"][1]["analyst_comment"], long.trim());
    assert!(page["rows"][1].get("module_name").is_none());
    let unnamed = get(
        &server,
        &format!("{READ}?artifact_id=1&filter=unnamed"),
        READ,
        200,
    )
    .await;
    assert_eq!(unnamed["total"], 1, "Imports are not work left to name");
    assert_eq!(unnamed["rows"][0]["module_name"], "run");
    let first = get(
        &server,
        &format!("{READ}?artifact_id=1&limit=1&comments=0"),
        READ,
        200,
    )
    .await;
    assert_eq!(first["next_after"], 0);
    assert!(first["rows"][0].get("analyst_comment").is_none());
    let next = get(
        &server,
        &format!("{READ}?artifact_id=1&limit=1&after=0"),
        READ,
        200,
    )
    .await;
    assert_eq!(
        (&next["rows"][0]["function"], &next["next_after"]),
        (&json!(1), &Value::Null)
    );
    // The joins.
    let report = get(&server, "/api/wasm?artifact_id=1", "/api/wasm", 200).await;
    let comments: Vec<(&Value, &Value)> = report["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row.get("analyst_comment").is_some())
        .map(|row| (&row["kind"], &row["analyst_comment"]))
        .collect();
    assert!(comments.contains(&(&json!("import"), &json!("host logger"))));
    assert!(comments.contains(&(&json!("function"), &json!(long.trim()))));
    assert!(comments.contains(&(&json!("instruction"), &json!("the constant"))));
    for path in ["/api/wasm/graph", "/api/wasm/pseudocode"] {
        let own = get(
            &server,
            &format!("{path}?artifact_id=1&function=1"),
            path,
            200,
        )
        .await;
        assert_eq!(
            own["analyst_comments"],
            json!({"analyst_comment":long.trim(),
            "instructions":[{"offset":at,"analyst_comment":"the constant"}],"omitted_instructions":0})
        );
        let other = get(
            &server,
            &format!("{path}?artifact_id=1&function=2"),
            path,
            200,
        )
        .await;
        assert!(other.get("analyst_comments").is_none());
    }
    // Refusals save nothing and say what is wrong.
    for query in [
        "?limit=1",
        "?artifact_id=1&sha256=a",
        "?sha256=ABC",
        "?artifact_id=1&limit=0",
        "?artifact_id=1&limit=1001",
        "?artifact_id=1&filter=x",
        "?artifact_id=1&comments=2",
        "?artifact_id=1&after=-1",
        "?artifact_id=1&other=1",
    ] {
        get(&server, &format!("{READ}{query}"), READ, 400).await;
    }
    get(
        &server,
        &format!("{READ}?sha256={sha}&filter=unnamed"),
        READ,
        400,
    )
    .await;
    for body in [
        json!({"action":"other"}),
        json!({"action":"set_wasm_annotations","sha256":sha,"entries":[]}),
        json!({"action":"set_wasm_annotations","sha256":sha,"entries":[
            {"function":2,"name":"fine"},{"function":2,"comment":"Cookie: sid=0123456789abcdef"}]}),
        json!({"action":"carry_wasm_annotations","artifact_id":"1","compare_artifact_id":"1"}),
    ] {
        act(&server, body, 400).await;
    }
    assert_eq!(conditional().await.unwrap().status().as_u16(), 304);
    // A damaged file joins nothing, is reported, and is never overwritten.
    let file = format!("analyst.json.wasm-annotations-v1/{sha}.json");
    server.file(&file, b"{}");
    let report = get(&server, "/api/wasm?artifact_id=1", "/api/wasm", 200).await;
    assert_eq!(report["analyst_names"]["status"], "malformed");
    act(
        &server,
        json!({"action":"set_wasm_annotations","sha256":sha,"entries":[{"function":1,"name":"x"}]}),
        409,
    )
    .await;
    assert_eq!(std::fs::read(server.root.path().join(file)).unwrap(), b"{}");
}

/// Two builds of one owned module. Build B has a new first function, so every
/// index and offset moves, and one body changed.
const BUILD_A: &str = r#"(module
    (func $mix (export "mix") (param i32 i32) (result i32)
        local.get 0 local.get 1 i32.xor i32.const 40503 i32.mul)
    (func $step (param i32) (result i32)
        local.get 0 i32.const 13 i32.shl local.get 0 i32.const 19 i32.shr_u i32.or)
    (func $final (export "final") (param i32) (result i32)
        local.get 0 call $step i32.const 1 call $mix)
    (func $twin_a (param i64) (result i64) local.get 0 i64.const 5 i64.add)
    (func $gone (param f64) (result f64)
        local.get 0 f64.sqrt f64.neg f64.abs f64.ceil f64.floor))"#;
const BUILD_B: &str = r#"(module
    (func $fresh (param i64 i64) (result i64) local.get 0 local.get 1 i64.and)
    (func (export "mix") (param i32 i32) (result i32)
        local.get 0 local.get 1 i32.xor i32.const 40503 i32.mul)
    (func (param i32) (result i32)
        local.get 0 i32.const 13 i32.shl local.get 0 i32.const 19 i32.shr_u i32.or)
    (func (export "final") (param i32) (result i32)
        local.get 0 call 2 i32.const 1 call 1 i32.const 3 i32.add)
    (func (param i64) (result i64) local.get 0 i64.const 5 i64.add)
    (func (param i64) (result i64) local.get 0 i64.const 5 i64.add))"#;

#[tokio::test]
async fn annotations_carry_to_another_build_over_trusted_matches_only() {
    let server = Server::start().await;
    let stored = store(&server, &[BUILD_A, BUILD_B]);
    let (a, a_bytes) = &stored[0];
    let (b, b_bytes) = &stored[1];
    let (mix, last) = (instructions(a_bytes, 0), instructions(a_bytes, 2));
    act(
        &server,
        json!({"action":"set_wasm_annotations","sha256":a,"entries":[
            {"function":0,"name":"mix_words","comment":"xor then multiply"},
            {"function":0,"offset":mix[2],"comment":"the mixing step"},
            {"function":0,"offset":mix[2]+1_000_000,"comment":"nowhere"},
            {"function":1,"name":"rotate"},
            {"function":2,"name":"finish"},
            {"function":2,"offset":last[1],"comment":"calls rotate"},
            {"function":4,"name":"removed"}]}),
        200,
    )
    .await;
    act(
        &server,
        json!({"action":"set_wasm_annotations","sha256":b,"entries":[
            {"function":2,"name":"already_here"}]}),
        200,
    )
    .await;
    let carry = |dry: bool| {
        json!({"action":"carry_wasm_annotations","artifact_id":"1",
        "compare_artifact_id":"2","dry_run":dry})
    };
    let planned = act(&server, carry(true), 200).await;
    let before = get(&server, &format!("{READ}?sha256={b}"), READ, 200).await;
    assert_eq!(before["total"], 1, "A dry run writes nothing");
    let report = act(&server, carry(false), 200).await;
    assert_eq!(planned["copied"], report["copied"]);
    assert_eq!(planned["skipped"], report["skipped"]);
    assert_eq!(
        report["copied"],
        json!({"names":2,"comments":1,"instruction_comments":1}),
        "{report}"
    );
    assert_eq!(
        report["skipped"],
        json!({"already_named":1,"instructions_differ":1,"no_match":1,"not_an_instruction":1})
    );
    let after = get(&server, &format!("{READ}?artifact_id=2"), READ, 200).await;
    let rows = after["rows"].as_array().unwrap();
    assert_eq!(rows[0]["function"], 1);
    assert_eq!(rows[0]["analyst_name"], "mix_words");
    // The comment is on the same instruction, at its offset in this build.
    let moved = instructions(b_bytes, 1)[2];
    assert_ne!(moved, mix[2]);
    let step = &rows[0]["instructions"][0];
    assert_eq!(step["offset"], moved);
    assert_eq!(step["analyst_comment"], "the mixing step");
    // Each copied entry says which module it came from and is dated, and the
    // answer says what time it is now.
    let now = after["read_at_ms"].as_u64().unwrap();
    for (mark, prefix) in [(&rows[0], "name_"), (&rows[0], "comment_"), (step, "")] {
        assert_eq!(mark[format!("{prefix}carried_from")], a.as_str(), "{mark}");
        assert!(mark[format!("{prefix}updated_at_ms")].as_u64().unwrap() <= now);
    }
    // The clock is not part of the tag, so an unchanged store stays unchanged.
    let tagged = server.get(&format!("{READ}?artifact_id=2")).await;
    let tag = tagged.headers()["etag"].clone();
    tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    let again = server
        .client
        .get(format!("{}{READ}?artifact_id=2", server.url))
        .header("If-None-Match", tag)
        .send()
        .await
        .unwrap();
    assert_eq!(again.status(), 304);
    // What B wrote itself is not marked.
    assert!(rows[1].get("name_carried_from").is_none());
    assert!(rows[1]["name_updated_at_ms"].is_u64());
    assert_eq!(rows[1]["analyst_name"], "already_here");
    assert_eq!(rows[2]["analyst_name"], "finish");
    // Again: nothing is copied twice, and what is the same is not a clash.
    let again = act(&server, carry(false), 200).await;
    assert_eq!(
        again["copied"],
        json!({"names":0,"comments":0,"instruction_comments":0})
    );
    assert_eq!(again["already_the_same"], 4);
    assert_eq!(again["revision"], report["revision"]);
    // A weak match needs to be asked for by name.
    let strict = act(
        &server,
        json!({"action":"carry_wasm_annotations","artifact_id":"1","compare_artifact_id":"2",
            "methods":["identical"],"dry_run":true}),
        200,
    )
    .await;
    assert!(
        strict["skipped"]["weak_match"].as_u64().unwrap() >= 1,
        "{strict}"
    );
    for methods in [json!([]), json!(["identical", "identical"]), json!(["x"])] {
        act(
            &server,
            json!({"action":"carry_wasm_annotations","artifact_id":"1",
                "compare_artifact_id":"2","methods":methods}),
            400,
        )
        .await;
    }
    act(
        &server,
        json!({"action":"carry_wasm_annotations","artifact_id":"1","compare_artifact_id":"9"}),
        404,
    )
    .await;
}

/// Nothing to copy and nothing that could be read are different answers.
#[tokio::test]
async fn a_carry_says_when_it_could_not_read_the_source() {
    let server = Server::start().await;
    let stored = store(&server, &[BUILD_A, BUILD_B]);
    let sha = &stored[0].0;
    let carry = |dry: bool| {
        json!({"action":"carry_wasm_annotations","artifact_id":"1",
        "compare_artifact_id":"2","dry_run":dry})
    };
    let empty = act(&server, carry(true), 200).await;
    assert_eq!(empty["annotated_functions"], 0);
    assert!(empty.get("names_document").is_none());
    act(
        &server,
        json!({"action":"set_wasm_annotations","sha256":sha,"entries":[{"function":0,"name":"mix"}]}),
        200,
    )
    .await;
    let file = server
        .root
        .path()
        .join(format!("analyst.json.wasm-annotations-v1/{sha}.json"));
    let good = std::fs::read(&file).unwrap();
    std::fs::write(&file, "{}").unwrap();
    for dry in [true, false] {
        let error = act(&server, carry(dry), 409).await;
        assert!(error["error"].as_str().unwrap().contains(sha.as_str()));
    }
    std::fs::write(&file, good).unwrap();
    // Names an earlier version saved may be missing from the copy.
    let library = json!({"action":"replace_local_analyst_workspace","expected_generation":0,
        "folders":[{"id":1,"name":"Analyst Workspace","parent_id":null}],
        "files":[{"id":5,"folder_id":1,"name":"Evidence names.reb-names.json","kind":"scratchpad",
            "language":"json","content":"{}"}]});
    let saved = server.action("/api/local-analyst/actions", library).await;
    assert_eq!(saved.status().as_u16(), 200);
    let report = act(&server, carry(false), 200).await;
    assert_eq!(report["copied"]["names"], 1);
    assert_eq!(report["names_document"], "malformed");
}
