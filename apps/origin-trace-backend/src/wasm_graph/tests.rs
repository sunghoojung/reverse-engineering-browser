//! Block graph, function index and control flow tests over small modules.
use super::*;
use super::{
    blocks::case_label,
    document::{Out, PIECE_BYTES},
};
use crate::list_page::ListPage;
use serde_json::json;

fn graph_for(wat: &str, function: u32) -> Value {
    let bytes = wat::parse_str(wat).expect("fixture");
    let (document, _) = graph_of(&bytes, function).unwrap();
    document
}
/// A store whose artifact 7 is the module `bytes`.
fn stored(bytes: &[u8]) -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(directory.path().join("blobs")).unwrap();
    let hash = sha2_hex(bytes);
    std::fs::write(directory.path().join(format!("blobs/{hash}.bin")), bytes).unwrap();
    let record = json!({"protocol_version":1,"artifact_id":"7","session_id":"1","navigation_id":"1","frame_id":"1",
        "parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm",
        "mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    std::fs::write(
        directory.path().join("manifest.jsonl"),
        format!("{record}\n"),
    )
    .unwrap();
    directory
}
fn graph_of(bytes: &[u8], function: u32) -> Result<(Value, usize)> {
    let directory = stored(bytes);
    let text = function_graph(directory.path(), "7", function)?;
    Ok((serde_json::from_str(&text).unwrap(), text.len()))
}
fn sha2_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}
fn kinds(document: &Value) -> Vec<(i64, Option<i64>, String, Option<String>)> {
    let names = document["edge_kinds"].as_array().unwrap().clone();
    document["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|edge| {
            (
                edge[0].as_i64().unwrap(),
                edge[1].as_i64(),
                names[edge[2].as_u64().unwrap() as usize]
                    .as_str()
                    .unwrap()
                    .to_owned(),
                edge[3].as_str().map(str::to_owned),
            )
        })
        .collect()
}

#[test]
fn if_else_forms_a_diamond_with_labeled_arms() {
    let document = graph_for(
        "(module (func (param i32) (result i32)
                local.get 0
                if (result i32) i32.const 1 else i32.const 2 end))",
        0,
    );
    assert_eq!(document["schema"], "wasm-block-graph-v1");
    assert_eq!(document["complete"], false);
    assert_eq!(document["evidence"], "declared_static");
    assert_eq!(document["block_count"], 4);
    assert_eq!(
        kinds(&document),
        vec![
            (0, Some(1), "taken".to_owned(), Some("true".to_owned())),
            (0, Some(2), "not_taken".to_owned(), Some("false".to_owned())),
            (1, Some(3), "branch".to_owned(), Some("end".to_owned())),
            (2, Some(3), "fallthrough".to_owned(), None),
        ]
    );
    assert_eq!(
        document["blocks"][3][5].as_u64().unwrap() & EXIT as u64,
        EXIT as u64
    );
}

#[test]
fn loop_back_edges_target_the_loop_header() {
    let document = graph_for(
        "(module (func (local i32)
                block loop local.get 0 br_if 1 br 0 end end))",
        0,
    );
    let edges = kinds(&document);
    // The back edge names the loop header's block, not an invented one.
    assert!(
        edges
            .iter()
            .any(|edge| edge.2 == "branch" && edge.1 == Some(1)),
        "{edges:?}"
    );
    assert!(edges.iter().any(|edge| edge.2 == "taken"), "{edges:?}");
}

#[test]
fn a_dispatcher_keeps_every_arm_and_merges_same_target_cases() {
    let arms = (0..300).map(|i| format!("(block ${i}")).collect::<String>();
    let table = (0..300).map(|i| format!("${i} ")).collect::<String>();
    let closes = (0..300)
        .map(|i| format!(") i32.const {i} return"))
        .collect::<Vec<_>>()
        .join(" ");
    let wat = format!(
        "(module (func (param i32) (result i32) {arms} local.get 0 br_table {table}$0 {closes} i32.const -1))"
    );
    let document = graph_for(&wat, 0);
    let edges = kinds(&document);
    let table_edges: Vec<_> = edges.iter().filter(|edge| edge.2 == "table").collect();
    assert_eq!(table_edges.len(), 300, "{}", edges.len());
    // Distinct arms keep distinct targets; nothing folds into one line.
    let targets: BTreeSet<_> = table_edges.iter().map(|edge| edge.1).collect();
    assert_eq!(targets.len(), 300);
    assert!(
        edges
            .iter()
            .any(|edge| edge.2 == "table_default" && edge.3.as_deref() == Some("default"))
    );
    assert!(document["instruction_count"].as_u64().unwrap() > 900);
}

use std::collections::BTreeSet;

#[test]
fn unresolved_transfers_stay_labeled() {
    let document = graph_for(
        "(module (type $t (func)) (table funcref (elem $f))
              (func $f return_call_indirect (type $t) (i32.const 0))
              (func (throw $e)) (tag $e))",
        0,
    );
    let edges = kinds(&document);
    assert_eq!(
        edges,
        vec![(
            0,
            None,
            "unresolved".to_owned(),
            Some("indirect tail call".to_owned())
        )]
    );
    let second = graph_for("(module (func) (func (throw $e)) (tag $e))", 1);
    let edges = kinds(&second);
    assert_eq!(
        edges,
        vec![(0, None, "unresolved".to_owned(), Some("throw".to_owned()))]
    );
}

#[test]
fn a_depth_past_the_frames_stays_unresolved() {
    // `wat` refuses this, so the fixture edits a well-formed body in place:
    // br 0 (0c 00) becomes br 9 (0c 09). The parser never validates depths.
    let mut bytes = wat::parse_str("(module (func br 0))").unwrap();
    let position = bytes
        .windows(2)
        .position(|window| window == [0x0c, 0x00])
        .unwrap();
    bytes[position + 1] = 9;
    let (document, _) = graph_of(&bytes, 0).unwrap();
    assert_eq!(
        kinds(&document),
        vec![(
            0,
            None,
            "unresolved".to_owned(),
            Some("label out of range".to_owned())
        )]
    );
}

#[test]
fn missing_and_imported_functions_are_visible_errors() {
    let bytes = wat::parse_str(r#"(module (import "env" "f" (func)) (func))"#).unwrap();
    let missing = graph_of(&bytes, 9).unwrap_err();
    assert_eq!(missing.status, 404);
    assert!(
        missing.message.contains("not defined"),
        "{}",
        missing.message
    );
    let imported = graph_of(&bytes, 0).unwrap_err();
    assert_eq!(imported.status, 404);
    assert!(
        imported.message.contains("imported"),
        "{}",
        imported.message
    );
    let (document, _) = graph_of(&bytes, 1).unwrap();
    assert_eq!(document["function_index"], 1);
}

#[test]
fn malformed_control_structure_is_refused() {
    // A body that ends without its `end` byte.
    let good = wat::parse_str("(module (func nop))").unwrap();
    let position = good
        .windows(2)
        .position(|window| window == [0x01, 0x0b])
        .unwrap();
    let mut bad = good.clone();
    bad[position + 1] = 0x01; // the closing end becomes another nop
    let error = graph_of(&bad, 0).unwrap_err();
    assert_eq!(error.status, 422, "{}", error.message);
}

#[test]
fn function_index_lists_ranges_names_and_exports() {
    let bytes = wat::parse_str(
        r#"(module (import "env" "g" (func)) (func $first) (func (export "second") nop))"#,
    )
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(directory.path().join("blobs")).unwrap();
    let hash = sha2_hex(&bytes);
    std::fs::write(directory.path().join(format!("blobs/{hash}.bin")), &bytes).unwrap();
    let record = json!({"protocol_version":1,"artifact_id":"7","session_id":"1","navigation_id":"1","frame_id":"1",
        "parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm",
        "mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    std::fs::write(
        directory.path().join("manifest.jsonl"),
        format!("{record}\n"),
    )
    .unwrap();
    let document: Value =
        serde_json::from_str(&function_index(directory.path(), "7").unwrap()).unwrap();
    assert_eq!(document["schema"], "wasm-function-index-v1");
    assert_eq!(document["defined_functions"], 2);
    assert_eq!(document["imported_functions"], 1);
    assert_eq!(document["functions"][0][0], 1);
    assert_eq!(document["functions"][1][0], 2);
    let names = document["names"].as_array().unwrap();
    assert!(
        names.iter().any(|row| row[0] == 1 && row[1] == "first"),
        "{names:?}"
    );
    assert!(
        names.iter().any(|row| row[0] == 2 && row[1] == "second"),
        "{names:?}"
    );
}

#[test]
fn case_labels_compress_and_name_every_case() {
    assert_eq!(case_label(&[0, 1, 2, 5, 9, 10]), "0-2,5,9-10");
    let many: Vec<u32> = (0..2000).step_by(2).collect();
    let label = case_label(&many);
    assert_eq!(label.split(',').count(), 1000, "{label}");
    assert!(label.ends_with(",1996,1998"), "{label}");
}

#[test]
fn long_float_constants_read_as_their_shortest_exponent_form() {
    let graph = graph_for(
        "(module (func (result f64) (f64.add (f64.const -2.2250738585072014e-308) (f64.const 1.5))) (func (result f32) (f32.const 3.4028235e38)))",
        0,
    );
    let rows = graph["rows"].as_str().unwrap();
    assert!(
        rows.contains("f64.const -2.2250738585072014e-308\n"),
        "{rows}"
    );
    assert!(rows.contains("f64.const 1.5\n"), "{rows}");
    let rows = graph_for(
        "(module (func (result f64) (f64.const 0)) (func (result f32) (f32.const 3.4028235e38)))",
        1,
    )["rows"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(rows.contains("f32.const 3.4028235e38\n"), "{rows}");
}

/// Edges out of the block whose rows hold `needle`.
fn edges_from(document: &Value, needle: &str) -> Vec<(Option<i64>, String, Option<String>)> {
    let rows: Vec<&str> = document["rows"].as_str().unwrap().lines().collect();
    let block = document["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .position(|block| {
            let first = block[2].as_u64().unwrap() as usize;
            let count = block[3].as_u64().unwrap() as usize;
            rows[first..first + count]
                .iter()
                .any(|row| row.contains(needle))
        })
        .unwrap_or_else(|| panic!("no block holds {needle}: {rows:?}"));
    kinds(document)
        .into_iter()
        .filter(|edge| edge.0 == block as i64)
        .map(|edge| (edge.1, edge.2, edge.3))
        .collect()
}
/// The first block whose rows hold `needle`.
fn block_at(document: &Value, needle: &str) -> i64 {
    let rows: Vec<&str> = document["rows"].as_str().unwrap().lines().collect();
    document["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .position(|block| {
            let first = block[2].as_u64().unwrap() as usize;
            let count = block[3].as_u64().unwrap() as usize;
            rows[first..first + count]
                .iter()
                .any(|row| row.contains(needle))
        })
        .unwrap_or_else(|| panic!("no block holds {needle}: {rows:?}")) as i64
}

#[test]
fn a_throw_reaches_its_try_table_handler_and_a_call_inside_may() {
    let document = graph_for(
        r#"(module (import "env" "g" (func $g)) (tag $e (param i32)) (tag $f)
              (func (result i32)
                (block $h (result i32)
                  (try_table (catch $e $h)
                    call $g
                    i32.const 7
                    throw $e)
                  unreachable)
                i32.const 1
                i32.add)
              (func
                (block $h
                  (try_table (catch $e $h) (throw $f))
                  unreachable)))"#,
        1,
    );
    let rows = document["rows"].as_str().unwrap();
    assert!(rows.contains(" try_table (catch 0 0) -> "), "{rows}");
    assert!(rows.contains(" throw 0\n"), "{rows}");
    assert!(
        !rows.contains("TryTable") && !rows.contains("tag_index"),
        "{rows}"
    );
    let handler = block_at(&document, "i32.const 1");
    // The throw is certainly caught, so nothing leaves the function, and
    // the call's possible exception is the same edge.
    assert_eq!(
        edges_from(&document, "throw 0"),
        vec![(
            Some(handler),
            "exception".to_owned(),
            Some("catch 0".to_owned())
        )]
    );
    let flags = document["blocks"][handler as usize][5].as_u64().unwrap();
    assert_eq!(flags & REACHABLE as u64, REACHABLE as u64);
    // A defined tag never matches another one: the throw leaves.
    let other = graph_for(
        r#"(module (tag $e (param i32)) (tag $f)
              (func (block $h (result i32) (try_table (catch $e $h) (throw $f)) unreachable) drop))"#,
        0,
    );
    assert_eq!(
        edges_from(&other, "throw 1"),
        vec![(None, "unresolved".to_owned(), Some("throw".to_owned()))]
    );
}

#[test]
fn legacy_try_resolves_throws_rethrows_and_calls() {
    let document = graph_for(
        r#"(module (import "env" "g" (func $g)) (tag $e (param i32))
              (func (param i32)
                try
                  local.get 0
                  if
                    i32.const 1
                    throw $e
                  end
                  call $g
                catch $e
                  drop
                  rethrow 0
                end))"#,
        1,
    );
    let rows = document["rows"].as_str().unwrap();
    assert!(
        rows.contains(" catch 0\n") && rows.contains(" rethrow 0\n"),
        "{rows}"
    );
    let handler = block_at(&document, "drop");
    assert_eq!(
        edges_from(&document, "throw 0"),
        vec![(
            Some(handler),
            "exception".to_owned(),
            Some("catch 0".to_owned())
        )]
    );
    // A call may throw any tag: it may reach the handler, and leaving the
    // function is what any call can do, so it adds no stub.
    let call = edges_from(&document, "call 0");
    assert!(
        call.contains(&(
            Some(handler),
            "exception".to_owned(),
            Some("call: catch 0".to_owned())
        )),
        "{call:?}"
    );
    assert!(call.iter().all(|edge| edge.1 != "unresolved"), "{call:?}");
    // A rethrow in a catch body starts outside its own try.
    assert_eq!(
        edges_from(&document, "rethrow 0"),
        vec![(None, "unresolved".to_owned(), Some("rethrow".to_owned()))]
    );
}

#[test]
fn an_exception_moves_outward_until_a_catch_all_and_may_escape_without_one() {
    let document = graph_for(
        r#"(module (tag $e) (tag $f)
              (func (param exnref)
                try
                  try
                    local.get 0
                    throw_ref
                  catch $e
                  end
                catch_all
                end)
              (func (param exnref)
                try
                  local.get 0
                  throw_ref
                catch $f
                end))"#,
        0,
    );
    // The inner catch may take it; the outer catch_all certainly does.
    let edges = edges_from(&document, "throw_ref");
    assert_eq!(edges.len(), 2, "{edges:?}");
    assert_ne!(edges[0].0, edges[1].0, "{edges:?}");
    assert!(
        edges
            .iter()
            .any(|edge| edge.2.as_deref() == Some("catch 0")),
        "{edges:?}"
    );
    assert!(
        edges
            .iter()
            .any(|edge| edge.2.as_deref() == Some("catch_all")),
        "{edges:?}"
    );
    assert!(edges.iter().all(|edge| edge.1 == "exception"), "{edges:?}");
    // With no catch_all an exception of an unknown tag may also leave.
    let single = graph_for(
        r#"(module (tag $f) (func (param exnref) try local.get 0 throw_ref catch $f end))"#,
        0,
    );
    let edges = edges_from(&single, "throw_ref");
    assert!(
        edges
            .iter()
            .any(|edge| edge.1 == "exception" && edge.2.as_deref() == Some("catch 0")),
        "{edges:?}"
    );
    assert!(
        edges.contains(&(
            None,
            "unresolved".to_owned(),
            Some("throw_ref: may escape".to_owned())
        )),
        "{edges:?}"
    );
}

#[test]
fn a_delegate_hands_exceptions_to_the_scope_it_names() {
    let document = graph_for(
        r#"(module (import "env" "g" (func $g)) (tag $e)
              (func
                try
                  try
                    call $g
                  delegate 0
                catch_all
                  nop
                end)
              (func
                try
                  throw $e
                delegate 0))"#,
        1,
    );
    let rows = document["rows"].as_str().unwrap();
    assert!(rows.contains(" delegate 0\n"), "{rows}");
    let handler = block_at(&document, "nop");
    // The try body's normal end goes past the catch_all to the end.
    assert_eq!(
        edges_from(&document, "call 0"),
        vec![
            (
                Some(handler + 1),
                "branch".to_owned(),
                Some("end".to_owned())
            ),
            (
                Some(handler),
                "exception".to_owned(),
                Some("call: catch_all".to_owned())
            )
        ]
    );
    // Delegating to the function's label hands the exception to the caller.
    let out = graph_for(r#"(module (tag $e) (func try throw $e delegate 0))"#, 0);
    assert_eq!(
        edges_from(&out, "throw 0"),
        vec![(None, "unresolved".to_owned(), Some("throw".to_owned()))]
    );
}

#[test]
fn imported_tags_may_be_one_tag() {
    let document = graph_for(
        r#"(module (import "env" "a" (tag $a)) (import "env" "b" (tag $b))
              (func (block $h (try_table (catch $a $h) (throw $b)))))"#,
        0,
    );
    let edges = edges_from(&document, "throw 1");
    assert!(
        edges
            .iter()
            .any(|edge| edge.1 == "exception" && edge.2.as_deref() == Some("catch 0")),
        "{edges:?}"
    );
    assert!(
        edges.contains(&(
            None,
            "unresolved".to_owned(),
            Some("throw: may escape".to_owned())
        )),
        "{edges:?}"
    );
}

fn fixtures() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/fixtures/wasm-block-graph")
}

/// Each block's exception and unresolved edges, by an instruction one of
/// its rows ends with (`throw 1`, never the end of `rethrow 1`).
fn raised_from(document: &Value, instruction: &str) -> Vec<Vec<(Option<i64>, String, String)>> {
    let rows: Vec<&str> = document["rows"].as_str().unwrap().lines().collect();
    let needle = format!(" {instruction}");
    let edges = kinds(document);
    document["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .filter(|(_, block)| {
            let first = block[2].as_u64().unwrap() as usize;
            let count = block[3].as_u64().unwrap() as usize;
            rows[first..first + count]
                .iter()
                .any(|row| row.ends_with(&needle))
        })
        .map(|(index, _)| {
            edges
                .iter()
                .filter(|edge| {
                    edge.0 == index as i64 && (edge.2 == "exception" || edge.2 == "unresolved")
                })
                .map(|edge| (edge.1, edge.2.clone(), edge.3.clone().unwrap_or_default()))
                .collect()
        })
        .collect()
}

/// The checked-in module is exactly what the pinned assembler makes from
/// its source, and its graph draws the edges README.md lists. Run
/// `make wasm-block-graph-fixtures` after editing the `.wat`.
#[test]
fn the_exception_fixture_matches_its_source_and_draws_its_edges() {
    let built = wat::parse_file(fixtures().join("exceptions.wat")).unwrap();
    let bytes = std::fs::read(fixtures().join("exceptions.wasm")).unwrap();
    assert!(
        built == bytes,
        "exceptions.wasm drifted from its source; run make wasm-block-graph-fixtures"
    );
    let (document, _) = graph_of(&bytes, 1).unwrap();
    assert_eq!(document["status"], "decoded");
    let labels = |edges: &Vec<(Option<i64>, String, String)>| {
        let mut labels: Vec<String> = edges
            .iter()
            .map(|edge| format!("{}{}", if edge.0.is_some() { "" } else { "! " }, edge.2))
            .collect();
        labels.sort();
        labels
    };
    let calls = raised_from(&document, "call 0");
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(
        labels(&calls[0]),
        ["call: catch 2", "call: catch_all"],
        "a call reaches every clause"
    );
    assert_eq!(
        labels(&calls[1]),
        ["call: catch_all"],
        "a delegated call reaches the try around it"
    );
    assert_eq!(
        labels(&raised_from(&document, "throw 2")[0]),
        ["catch 2"],
        "a defined tag reaches only its clause"
    );
    assert_eq!(
        labels(&raised_from(&document, "throw 0")[0]),
        ["catch 1", "catch_all"],
        "an imported tag may be another"
    );
    assert_eq!(
        labels(&raised_from(&document, "rethrow 1")[0]),
        ["! rethrow"],
        "a catch body is not covered"
    );
    assert_eq!(
        labels(&raised_from(&document, "throw 1")[0]),
        ["! throw: may escape", "catch 0"]
    );
    let halts = raised_from(&document, "throw 3");
    assert_eq!(
        labels(&halts[0]),
        ["! throw"],
        "no handler: it leaves the function"
    );
    assert_eq!(labels(&halts[1]), ["catch_all_ref"]);
    assert_eq!(
        labels(&raised_from(&document, "throw_ref")[0]),
        ["! throw_ref"]
    );
    // Every handler edge lands on a block, never past the decoded range.
    assert!(
        kinds(&document)
            .iter()
            .all(|edge| edge.2 != "exception" || edge.1.is_some())
    );
}

#[test]
#[ignore = "writes the checked-in fixture; run make wasm-block-graph-fixtures"]
fn write_block_graph_fixtures() {
    let built = wat::parse_file(fixtures().join("exceptions.wat")).unwrap();
    std::fs::write(fixtures().join("exceptions.wasm"), built).unwrap();
}

#[test]
fn a_large_body_keeps_every_row_and_streams_the_same_document() {
    // 300,000 rows of text, past the 16 MiB row budget this replaces once
    // operands are long: every row and every block stays in the graph.
    let body = "(drop (i64.const -9223372036854775808)) (br_if 0 (i32.const 0)) ".repeat(60_000);
    let bytes = wat::parse_str(format!("(module (func {body}))")).unwrap();
    let (document, length) = graph_of(&bytes, 0).unwrap();
    assert_eq!(document["status"], "decoded");
    assert_eq!(document["omissions"], json!([]));
    assert_eq!(
        document["limits"],
        json!({"max_body_bytes": MAX_BODY_BYTES})
    );
    assert!(document["flag_bits"].get("rows_cut").is_none());
    let rows = document["rows"].as_str().unwrap();
    assert_eq!(
        rows.lines().count() as u64,
        document["row_count"].as_u64().unwrap()
    );
    assert_eq!(
        document["row_count"].as_u64().unwrap(),
        document["instruction_count"].as_u64().unwrap()
    );
    assert_eq!(document["block_count"].as_u64().unwrap(), 60_001);
    assert!(length > PIECE_BYTES * 4, "{length}");
    // The same writer into many small pieces yields the same bytes.
    struct Pieces(Vec<String>);
    impl Out for Pieces {
        fn put(&mut self, text: &str) -> bool {
            self.0.push(text.to_owned());
            true
        }
    }
    let directory = stored(&bytes);
    let pieces = function_graph_to(
        directory.path(),
        "7",
        0,
        None,
        None,
        &AtomicBool::new(false),
        || Pieces(Vec::new()),
    )
    .unwrap();
    assert!(pieces.0.len() > 4);
    let joined: String = pieces.0.concat();
    assert_eq!(serde_json::from_str::<Value>(&joined).unwrap(), document);
    // A reader that goes away stops the writer at its next piece.
    struct Gone(usize);
    impl Out for Gone {
        fn put(&mut self, _: &str) -> bool {
            self.0 += 1;
            false
        }
    }
    let gone = function_graph_to(
        directory.path(),
        "7",
        0,
        None,
        None,
        &AtomicBool::new(false),
        || Gone(0),
    )
    .unwrap();
    assert_eq!(gone.0, 1);
    // Cancelled before the answer starts, the graph is an error answer.
    let error = function_graph_to(
        directory.path(),
        "7",
        0,
        None,
        None,
        &AtomicBool::new(true),
        String::new,
    )
    .unwrap_err();
    assert_eq!(error.status, 499, "{}", error.message);
}

/// The pages of a graph hold every block, edge and row once, with exact
/// totals. A page still starts past thousands of rows it does not show, also
/// once the route's own request is over, which is when the body streams.
#[test]
fn graph_pages_hold_every_block_edge_and_row_once() {
    let arms = "(block local.get 0 br_if 0 i32.const 1 drop)".repeat(4_000);
    let bytes = wat::parse_str(format!("(module (func (param i32) {arms}))")).unwrap();
    let (whole, _) = graph_of(&bytes, 0).unwrap();
    assert!(whole["row_count"].as_u64().unwrap() > 3 * 4_096);
    let directory = stored(&bytes);
    let lists = ["blocks", "edges"];
    let mut walked = [Vec::new(), Vec::new()];
    let mut rows = String::new();
    let mut offset = Some(0);
    let mut pages = 0;
    while let Some(at) = offset {
        let page = ListPage {
            offset: at as usize,
            limit: 3_000,
        };
        let cancelled = AtomicBool::new(false);
        let text = function_graph_to(
            directory.path(),
            "7",
            0,
            None,
            Some(page),
            &cancelled,
            || {
                cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
                String::new()
            },
        )
        .unwrap();
        let document: Value = serde_json::from_str(&text).unwrap();
        for (list, walked) in lists.iter().zip(&mut walked) {
            walked.extend(document[*list].as_array().unwrap().clone());
            let total = whole[*list].as_array().unwrap().len();
            assert_eq!(document["page"]["totals"][*list], total);
        }
        assert_eq!(document["page"]["totals"]["rows"], whole["row_count"]);
        for field in ["block_count", "edge_count", "row_count", "status"] {
            assert_eq!(document[field], whole[field], "{field}");
        }
        rows.push_str(document["rows"].as_str().unwrap());
        offset = document["page"]["next_offset"].as_u64();
        pages += 1;
    }
    assert!(pages > 4, "{pages}");
    for (list, walked) in lists.iter().zip(walked) {
        assert_eq!(json!(walked), whole[*list], "{list}");
    }
    assert_eq!(rows, whole["rows"]);
}

/// Pages of the function list hold every function once, each with its own
/// name, and the names of functions without a row exactly once.
#[test]
fn function_pages_hold_every_function_and_name_once() {
    let mut wat = String::from("(module (import \"env\" \"tick\" (func $tick))");
    for index in 0..25 {
        wat.push_str(&format!("(func $f{index} call $tick)"));
    }
    wat.push(')');
    let directory = stored(&wat::parse_str(&wat).unwrap());
    let read = |page| -> Value {
        let never = AtomicBool::new(false);
        let text = function_index_named(directory.path(), "7", None, page, &never).unwrap();
        serde_json::from_str(&text).unwrap()
    };
    let whole = read(None);
    assert!(whole.get("page").is_none());
    let mut functions = Vec::new();
    let mut names = Vec::new();
    for offset in [0, 10, 20] {
        let page = read(Some(ListPage { offset, limit: 10 }));
        functions.extend(page["functions"].as_array().unwrap().clone());
        names.extend(page["names"].as_array().unwrap().clone());
        assert_eq!(page["page"]["totals"]["functions"], 25);
        let next = page["page"]["next_offset"].as_u64();
        assert_eq!(next, (offset < 20).then_some(offset as u64 + 10));
    }
    assert_eq!(json!(functions), whole["functions"]);
    assert_eq!(names.len(), 26);
    assert_eq!(json!(names), whole["names"]);
    // A page past the end is empty and ends the walk.
    let past = read(Some(ListPage {
        offset: 40,
        limit: 10,
    }));
    assert_eq!(past["functions"], json!([]));
    assert_eq!(past["page"]["next_offset"], Value::Null);
}
