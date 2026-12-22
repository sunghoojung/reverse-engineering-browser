//! Several agents annotating one stored module at once, each through its own
//! `reb-api mcp` process, as an orchestrator runs them.
use crate::support::{Mcp, Server, at_level, tool_text};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, time::Instant};

const WRITERS: u32 = 8;
const FUNCTIONS: u32 = 5_000;
/// Every ninth function also gets a comment, and one on its first instruction.
const COMMENTED: u32 = 9;

fn call(mcp: &mut Mcp, tool: &str, arguments: Value) -> (bool, Value) {
    let answer = mcp.request("tools/call", json!({"name": tool, "arguments": arguments}));
    let text = tool_text(&answer);
    (
        answer["result"]["isError"] != true,
        serde_json::from_str(text).unwrap_or_else(|_| json!({"error": text})),
    )
}
fn read(mcp: &mut Mcp, tool: &str, arguments: Value) -> Value {
    let (ok, answer) = call(mcp, tool, arguments);
    assert!(ok, "{tool}: {answer}");
    assert!(
        answer.get("summary").is_none() && !answer.to_string().contains("structural_summary"),
        "{tool} returned a summary"
    );
    answer
}

/// Function 0 calls function 1; the others return their own index.
fn store_module(server: &Server) -> String {
    let mut wat = String::from("(module (func (export \"run\") (result i32) call 1)\n");
    for function in 1..FUNCTIONS {
        wat.push_str(&format!("(func (result i32) i32.const {function})\n"));
    }
    wat.push(')');
    let bytes = wat::parse_str(&wat).unwrap();
    let sha = hex::encode(Sha256::digest(&bytes));
    let artifacts = server._root.path().join("artifacts");
    std::fs::create_dir_all(artifacts.join("blobs")).unwrap();
    std::fs::write(artifacts.join(format!("blobs/{sha}.bin")), &bytes).unwrap();
    let row = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1",
        "frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm",
        "url":"https://example.test/module.wasm","mime_type":"application/wasm",
        "byte_size":bytes.len(),"sha256":sha,"sensitive":false,
        "content_path":format!("blobs/{sha}.bin")});
    std::fs::write(artifacts.join("manifest.jsonl"), format!("{row}\n")).unwrap();
    std::fs::write(server._root.path().join("events.jsonl"), b"").unwrap();
    sha
}
fn name(function: u32) -> String {
    format!("agent{}_f{function}", function % WRITERS)
}
fn comment(function: u32) -> String {
    format!("Finding about function {function}.\nSecond line.")
}

/// Every writer names its own functions, one call per name, and comments on
/// some, so no two writes touch the same entry and none may be refused or
/// lost. Then the reads show all of it, and a stale write is a real conflict.
#[test]
fn eight_agents_name_five_thousand_functions_without_losing_a_write() {
    let server = Server::start();
    let sha = store_module(&server);
    // The body offsets each writer needs for its instruction comments, as
    // get_wasm_annotations lists them for the functions still to be named.
    let mut reader = at_level(&server, "auto");
    let mut offsets = BTreeMap::new();
    let mut after = Value::Null;
    loop {
        let mut query = json!({"artifact_id": "1", "filter": "unnamed", "limit": 1000});
        if !after.is_null() {
            query["after"] = after;
        }
        let page = read(&mut reader, "get_wasm_annotations", query);
        assert_eq!(page["total"], FUNCTIONS);
        for row in page["rows"].as_array().unwrap() {
            offsets.insert(
                row["function"].as_u64().unwrap() as u32,
                // One byte declares no locals; the first instruction follows.
                row["byte_offset"].as_u64().unwrap() + 1,
            );
        }
        after = page["next_after"].clone();
        if after.is_null() {
            break;
        }
    }
    assert_eq!(offsets.len(), FUNCTIONS as usize);

    let started = Instant::now();
    let refused: Vec<(u32, String)> = std::thread::scope(|scope| {
        let writers: Vec<_> = (0..WRITERS)
            .map(|writer| {
                let (server, sha, offsets) = (&server, &sha, &offsets);
                scope.spawn(move || {
                    let mut mcp = at_level(server, "auto");
                    let mut refused = Vec::new();
                    for function in (writer..FUNCTIONS).step_by(WRITERS as usize) {
                        let (ok, answer) = call(
                            &mut mcp,
                            "analyst_action",
                            json!({"body": {"action": "set_wasm_function_name", "sha256": sha,
                                "function": function, "name": name(function),
                                "expected_name": null}}),
                        );
                        if !ok {
                            refused.push((function, answer["error"].to_string()));
                        }
                    }
                    // The comments, as one report of this agent's findings.
                    let entries: Vec<Value> = (writer..FUNCTIONS)
                        .step_by(WRITERS as usize)
                        .filter(|function| function.is_multiple_of(COMMENTED))
                        .flat_map(|function| {
                            [
                                json!({"function": function, "comment": comment(function),
                                    "expected_comment": null}),
                                json!({"function": function, "offset": offsets[&function],
                                    "comment": "first instruction", "expected_comment": null}),
                            ]
                        })
                        .collect();
                    if !entries.is_empty() {
                        let count = entries.len();
                        let (ok, answer) = call(
                            &mut mcp,
                            "wasm_annotation_action",
                            json!({"body": {"action": "set_wasm_annotations", "sha256": sha,
                                "entries": entries}}),
                        );
                        if !ok || answer["saved"] != count {
                            refused.push((writer, answer.to_string()));
                        }
                    }
                    refused
                })
            })
            .collect();
        writers
            .into_iter()
            .flat_map(|writer| writer.join().unwrap())
            .collect()
    });
    let mut reasons = BTreeMap::<&str, usize>::new();
    for (_, reason) in &refused {
        *reasons.entry(reason).or_default() += 1;
    }
    println!(
        "{:?} for {FUNCTIONS} names and their comments",
        started.elapsed()
    );
    assert!(
        refused.is_empty(),
        "{} of {FUNCTIONS} writes were refused: {reasons:#?}",
        refused.len()
    );

    // Everything is there, read page by page with nothing omitted.
    let mut seen = 0;
    let mut after = Value::Null;
    loop {
        let mut query = json!({"artifact_id": "1", "limit": 1000});
        if !after.is_null() {
            query["after"] = after;
        }
        let page = read(&mut reader, "get_wasm_annotations", query);
        assert_eq!(page["counts"]["named"], FUNCTIONS);
        assert_eq!(page["counts"]["commented"], FUNCTIONS.div_ceil(COMMENTED));
        for row in page["rows"].as_array().unwrap() {
            let function = row["function"].as_u64().unwrap() as u32;
            assert_eq!(function, seen);
            seen += 1;
            assert_eq!(row["analyst_name"], name(function));
            if function.is_multiple_of(COMMENTED) {
                assert_eq!(row["analyst_comment"], comment(function));
                let step = &row["instructions"][0];
                assert_eq!(step["offset"], offsets[&function]);
                assert_eq!(step["analyst_comment"], "first instruction");
                assert!(step["updated_at_ms"].is_u64(), "{step}");
            } else {
                assert!(row.get("analyst_comment").is_none());
            }
        }
        after = page["next_after"].clone();
        if after.is_null() {
            break;
        }
    }
    assert_eq!(seen, FUNCTIONS);
    let left = read(
        &mut reader,
        "get_wasm_annotations",
        json!({"artifact_id": "1", "filter": "unnamed"}),
    );
    assert_eq!(left["total"], 0);

    // The joins.
    let last = (FUNCTIONS - 1) / COMMENTED * COMMENTED;
    for tool in ["get_wasm_pseudocode", "get_wasm_function_graph"] {
        let own = read(
            &mut reader,
            tool,
            json!({"artifact_id": "1", "function": last}),
        );
        assert_eq!(own["analyst_name"], name(last), "{tool}");
        assert_eq!(
            own["analyst_comments"]["analyst_comment"],
            comment(last),
            "{tool}"
        );
        assert_eq!(
            own["analyst_comments"]["instructions"][0]["offset"], offsets[&last],
            "{tool}"
        );
        assert_eq!(own["analyst_names"]["total"], FUNCTIONS, "{tool}");
    }
    let inspected = read(
        &mut reader,
        "inspect_wasm",
        json!({"artifact_id": "1", "byte_offset": offsets[&last], "row_limit": 1}),
    );
    assert_eq!(inspected["rows"][0]["analyst_comment"], "first instruction");
    let references = read(
        &mut reader,
        "get_xrefs",
        json!({"kind": "artifact", "session_id": "1", "artifact_id": "1",
            "byte_offset": offsets[&1]}),
    );
    assert_eq!(references["selection"]["analyst_name"], name(1));

    // Two agents that read the same entry: the later write is refused, with
    // the text that is there now, and its other entry is still saved.
    let mut other = at_level(&server, "auto");
    let write = |mcp: &mut Mcp, text: &str, extra: u32| {
        call(
            mcp,
            "wasm_annotation_action",
            json!({"body": {"action": "set_wasm_annotations", "sha256": sha, "entries": [
                {"function": 7, "name": text, "expected_name": name(7)},
                {"function": extra, "comment": text, "expected_comment": null}]}}),
        )
        .1
    };
    assert_eq!(write(&mut other, "decode_header", 11)["saved"], 2);
    let late = write(&mut reader, "parse_header", 12);
    assert_eq!([&late["saved"], &late["conflicts"]], [1, 1]);
    assert_eq!(late["not_saved"][0]["analyst_name"], "decode_header");
    let (ok, stale) = call(
        &mut reader,
        "analyst_action",
        json!({"body": {"action": "set_wasm_function_name", "sha256": sha, "function": 7,
            "name": "parse_header", "expected_name": name(7)}}),
    );
    assert!(!ok);
    assert!(stale.to_string().contains("decode_header"), "{stale}");
}

/// Long comments make a page of `inspect_wasm` shorter, never a summary, and
/// the pages together still hold every row and every comment.
#[test]
fn long_comments_leave_inspect_wasm_paged_and_whole() {
    const COMMENTS: u32 = 60;
    let server = Server::start();
    let sha = store_module(&server);
    let mut mcp = at_level(&server, "auto");
    // Quotes take two bytes in JSON, so this is the longest a comment gets.
    let long = |function: u32| format!("{function} {}", "\"note\" ".repeat(580));
    let entries: Vec<Value> = (1..=COMMENTS)
        .map(|function| json!({"function": function, "comment": long(function)}))
        .collect();
    let (ok, answer) = call(
        &mut mcp,
        "wasm_annotation_action",
        json!({"body": {"action": "set_wasm_annotations", "sha256": sha, "entries": entries}}),
    );
    assert!(ok, "{answer}");
    let mut offset = 0;
    let mut rows = 0;
    let mut comments = Vec::new();
    loop {
        let page = read(
            &mut mcp,
            "inspect_wasm",
            json!({"artifact_id": "1", "sections": "function", "row_offset": offset}),
        );
        assert_eq!(page["row_window"]["offset"], offset);
        for row in page["rows"].as_array().unwrap() {
            rows += 1;
            if let Some(comment) = row.get("analyst_comment") {
                comments.push(comment.as_str().unwrap().to_owned());
            }
        }
        let Some(next) = page["row_window"]["next_offset"].as_u64() else {
            assert_eq!(page["row_window"]["total_rows"], rows);
            break;
        };
        assert!(next > offset);
        offset = next;
    }
    let expected: Vec<String> = (1..=COMMENTS)
        .map(|function| long(function).trim().to_owned())
        .collect();
    assert_eq!(comments, expected);
}
