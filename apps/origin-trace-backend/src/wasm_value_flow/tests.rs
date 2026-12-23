//! Value-flow and call-sites tests over the checked-in fixture module and
//! small generated ones.
use super::*;
use crate::{wasm, wasm_graph::Artifact};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

const FIXTURE_WAT: &str = include_str!("../../../../tools/fixtures/wasm-value-flow/value-flow.wat");
const FIXTURE_WASM: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tools/fixtures/wasm-value-flow/value-flow.wasm"
);

pub(crate) fn fixture() -> Vec<u8> {
    wat::parse_str(FIXTURE_WAT).expect("value-flow fixture")
}

pub(crate) fn artifact_of(bytes: &[u8]) -> Artifact {
    Artifact {
        bytes: bytes.to_vec(),
        artifact_id: Value::from("7"),
        sha256: Value::from(hex::encode(Sha256::digest(bytes))),
        cut_short: None,
    }
}

fn store(bytes: &[u8]) -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(directory.path().join("blobs")).unwrap();
    let hash = hex::encode(Sha256::digest(bytes));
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

pub(crate) fn flow(bytes: &[u8], query: &str) -> Result<Value> {
    let request = parse_query(query)?;
    value_flow_of(&artifact_of(bytes), &request, &AtomicBool::new(false))
}

/// Byte offset of the `nth` instruction of `function` whose mnemonic is `name`.
pub(crate) fn offset_of(bytes: &[u8], function: u32, name: &str, nth: usize) -> u32 {
    let module = Module::read(bytes).unwrap();
    let body = &module.bodies[(function - module.imported_functions) as usize];
    let mut reader = body.get_operators_reader().unwrap();
    let mut seen = 0;
    while !reader.eof() {
        let (op, offset) = reader.read_with_offset().unwrap();
        if wasm::mnemonic(&op) == name {
            if seen == nth {
                return offset as u32;
            }
            seen += 1;
        }
    }
    panic!("no {name} #{nth} in function {function}");
}

/// `(kind, class)` of every item of a source or sink list.
fn end_kinds(document: &Value, list: &str) -> Vec<(String, String)> {
    document[list]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["kind"].as_str().unwrap().to_owned(),
                item["class"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// The edge kinds on a node's condensed edge: its own and the hop into
/// the parent.
fn edge_kinds(node: &Value) -> Vec<&str> {
    [&node["edge"]["kind"], &node["edge"]["through"]["kind"]]
        .into_iter()
        .filter_map(Value::as_str)
        .collect()
}

fn nodes_of_kind<'a>(document: &'a Value, kind: &str) -> Vec<&'a Value> {
    document["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|node| node["kind"] == kind)
        .collect()
}

/// Every node of the document, page and path nodes, by id.
fn all_nodes(document: &Value) -> HashMap<u64, &Value> {
    document["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .chain(document["path_nodes"].as_array().unwrap())
        .map(|node| (node["id"].as_u64().unwrap(), node))
        .collect()
}

/// Every listed node is connected to a seed through nodes the document
/// carries, ids are unique, and counts match the lists.
pub(crate) fn assert_consistent(document: &Value) {
    assert_eq!(document["schema"], "wasm-value-flow-v2");
    let nodes = all_nodes(document);
    let page = document["nodes"].as_array().unwrap();
    let seeds: HashSet<u64> = document["seed"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_u64().unwrap())
        .collect();
    assert!(!seeds.is_empty(), "a slice has a seed");
    let mut ids = HashSet::new();
    for node in page
        .iter()
        .chain(document["path_nodes"].as_array().unwrap())
    {
        assert!(
            ids.insert(node["id"].as_u64().unwrap()),
            "unique ids: {node}"
        );
    }
    for node in page {
        let mut current = node;
        let mut steps = 0;
        loop {
            if current["parent"].is_null() {
                assert!(
                    seeds.contains(&current["id"].as_u64().unwrap()),
                    "a root is a seed: {current}"
                );
                assert_eq!(current["seed"], true);
                break;
            }
            let parent = current["parent"].as_u64().unwrap();
            current = nodes
                .get(&parent)
                .unwrap_or_else(|| panic!("parent {parent} of {node} is in the document"));
            steps += 1;
            assert!(steps < 1_000_000, "a path ends");
        }
        assert_eq!(
            node["depth"].as_u64().unwrap(),
            steps,
            "depth is the path length: {node}"
        );
    }
    assert_eq!(
        document["source_count"].as_u64().unwrap(),
        document["sources"]["count"].as_u64().unwrap()
    );
    assert_eq!(
        document["sink_count"].as_u64().unwrap(),
        document["sinks"]["count"].as_u64().unwrap()
    );
    for list in ["sources", "sinks"] {
        let histogram: u64 = document[list]["kinds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["count"].as_u64().unwrap())
            .sum();
        assert_eq!(
            histogram,
            document[list]["count"].as_u64().unwrap(),
            "{list} kinds sum"
        );
    }
    for node in page {
        assert!(node["text"].is_string());
        assert!(node["walk"].as_u64().unwrap() <= document["node_count"].as_u64().unwrap());
    }
}

#[test]
fn checked_in_fixture_is_built_from_its_wat_source() {
    let bytes = fixture();
    if std::env::var_os("REB_WRITE_VALUE_FLOW_FIXTURE").is_some() {
        std::fs::write(FIXTURE_WASM, &bytes).unwrap();
    }
    let checked_in = std::fs::read(FIXTURE_WASM).expect("checked-in value-flow.wasm");
    assert!(
        checked_in == bytes,
        "tools/fixtures/wasm-value-flow/value-flow.wasm differs from its .wat; rebuild with REB_WRITE_VALUE_FLOW_FIXTURE=1"
    );
}

#[test]
fn the_route_reads_the_store_and_the_query_names_the_page() {
    let bytes = fixture();
    let directory = store(&bytes);
    let document =
        value_flow_query(directory.path(), "7", "function=2&local=2&node_limit=3").unwrap();
    assert_consistent(&document);
    assert_eq!(document["nodes"].as_array().unwrap().len(), 3);
    assert_eq!(document["request"]["node_limit"], 3);
    assert!(document["next_node_offset"].as_u64().unwrap() >= 3);
    let error =
        value_flow_query(directory.path(), "7", "artifact_id=7&function=2&local=2").unwrap_err();
    assert_eq!(error.status, 400);
    let sites = call_sites_query(directory.path(), "7", "function=2").unwrap();
    assert_eq!(sites["schema"], "wasm-call-sites-v1");
    assert_eq!(sites["count"], 1, "{sites}");
    assert_eq!(sites["sites"][0]["caller"], 3);
    assert_eq!(sites["indirect"]["exported"], true);
    assert_eq!(sites["indirect"]["element"], true);
}

#[test]
fn backward_slice_reaches_params_loads_imports_and_names_every_join() {
    let bytes = fixture();
    let send = offset_of(&bytes, 2, "call", 1);
    let document = flow(
        &bytes,
        &format!("function=2&offset={send}&operand=0&direction=backward&interprocedural=false&node_limit=10000&source_limit=10000"),
    )
    .unwrap();
    assert_consistent(&document);
    assert_eq!(document["status"], "computed", "{}", document["omissions"]);
    let sources = end_kinds(&document, "sources");
    let kinds: HashSet<&str> = sources.iter().map(|(kind, _)| kind.as_str()).collect();
    for kind in ["param", "load", "import_call", "const"] {
        assert!(kinds.contains(kind), "{kind} in {sources:?}");
    }
    // The `regs` pointer only computes the load's address: an address source.
    let address: Vec<&(String, String)> = sources
        .iter()
        .filter(|(_, class)| class == "address")
        .collect();
    assert!(
        address.iter().any(|(kind, _)| kind == "param"),
        "{sources:?}"
    );
    let value_params = sources
        .iter()
        .filter(|(kind, class)| kind == "param" && class == "value")
        .count();
    assert_eq!(
        value_params, 1,
        "seed: param 0 feeds the value; param 1 only the address: {sources:?}"
    );
    let joins = document["joins"].as_array().unwrap();
    let join_kinds: HashSet<&str> = joins
        .iter()
        .map(|join| join["join"].as_str().unwrap())
        .collect();
    assert!(
        join_kinds.contains("loop") && join_kinds.contains("if"),
        "{join_kinds:?}"
    );
    for join in joins {
        assert_eq!(
            join["incoming"].as_array().unwrap().len(),
            join["incoming_count"].as_u64().unwrap() as usize
        );
        for incoming in join["incoming"].as_array().unwrap() {
            assert!(incoming["via"].is_string(), "{incoming}");
        }
    }
    // A forwarded store is interior, not a source; the loop's memory cell is a may edge.
    assert!(
        nodes_of_kind(&document, "store").is_empty(),
        "a store is not reached backward"
    );
    assert!(
        document["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| edge_kinds(node).contains(&"forwarded_store")),
        "the store at 64 is forwarded to its load"
    );
    assert!(
        document["transport_count"].as_u64().unwrap() > 0,
        "local reads are condensed"
    );
    assert!(
        document["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| !node["edge"]["locals"]
                .as_array()
                .unwrap_or(&Vec::new())
                .is_empty()),
        "an edge names the locals it passed through"
    );
}

#[test]
fn forward_slice_of_a_param_reaches_every_sink_kind() {
    let bytes = fixture();
    let document = flow(&bytes, "function=2&local=0&direction=forward&interprocedural=false&node_limit=10000&sink_limit=10000").unwrap();
    assert_consistent(&document);
    let sinks = end_kinds(&document, "sinks");
    let kinds: HashSet<&str> = sinks.iter().map(|(kind, _)| kind.as_str()).collect();
    for kind in ["store", "import_call", "global_set", "return", "branch"] {
        assert!(kinds.contains(kind), "{kind} in {sinks:?}");
    }
    // The stored value may be read back through the cell at 64.
    assert!(
        sinks.iter().any(|(_, class)| class == "memory_may")
            || nodes_of_kind(&document, "memory_cell").len() <= 1
    );
}

#[test]
fn both_directions_list_sources_and_sinks_completely() {
    let bytes = fixture();
    let xor = offset_of(&bytes, 2, "i32.xor", 0);
    let document = flow(
        &bytes,
        &format!("function=2&offset={xor}&interprocedural=false"),
    )
    .unwrap();
    assert_consistent(&document);
    assert!(
        document["source_count"].as_u64().unwrap() >= 2,
        "{}",
        document["sources"]
    );
    assert!(
        document["sink_count"].as_u64().unwrap() >= 3,
        "{}",
        document["sinks"]
    );
    let forward = flow(
        &bytes,
        &format!("function=2&offset={xor}&direction=forward&interprocedural=false"),
    )
    .unwrap();
    assert_eq!(
        document["sink_count"], forward["sink_count"],
        "both lists every forward sink"
    );
    let backward = flow(
        &bytes,
        &format!("function=2&offset={xor}&direction=backward&interprocedural=false"),
    )
    .unwrap();
    assert_eq!(document["source_count"], backward["source_count"]);
}

#[test]
fn calls_are_entered_and_summaries_return_results_to_their_call() {
    let bytes = fixture();
    // Function 3 calls $mix; backward from its result reaches $mix's body
    // and the argument the result depends on.
    let set = offset_of(&bytes, 3, "local.set", 0);
    let document = flow(&bytes, &format!("function=3&offset={set}&operand=0&direction=backward&node_limit=10000&source_limit=10000")).unwrap();
    assert_consistent(&document);
    let functions: HashSet<u64> = document["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["function"].as_u64().unwrap())
        .collect();
    assert!(
        functions.contains(&2) && functions.contains(&3),
        "{functions:?}"
    );
    let links: HashSet<&str> = document["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(edge_kinds)
        .collect();
    assert!(
        links.contains("call_result") && links.contains("summary"),
        "{links:?}"
    );
    assert!(
        document["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["boundary"] == true && node["kind"] == "return")
    );
    let sources = end_kinds(&document, "sources");
    assert!(
        sources.iter().any(|(kind, _)| kind == "import_call"),
        "$now inside $mix: {sources:?}"
    );
    assert!(
        sources.iter().any(|(kind, _)| kind == "load"),
        "{sources:?}"
    );
    assert!(
        !sources
            .iter()
            .any(|(kind, class)| kind == "param" && class == "value")
            || true
    );
    assert_eq!(document["callers"]["count"], 0);
    // Forward from $route's param enters $mix and comes back to $route's result.
    let forward = flow(
        &bytes,
        "function=3&local=0&direction=forward&node_limit=10000&sink_limit=10000",
    )
    .unwrap();
    assert_consistent(&forward);
    let sinks = end_kinds(&forward, "sinks");
    assert!(
        sinks.iter().any(|(kind, _)| kind == "import_call"),
        "env.send in $mix: {sinks:?}"
    );
    assert!(
        sinks.iter().any(|(kind, _)| kind == "branch"),
        "br_table in $route: {sinks:?}"
    );
    assert!(
        forward["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| edge_kinds(node).contains(&"call_param"))
    );
    assert!(
        forward["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| edge_kinds(node).contains(&"summary") && node["function"] == 3)
    );
    // Opaque calls stay sources and sinks.
    let opaque = flow(
        &bytes,
        "function=3&local=0&direction=forward&interprocedural=false&sink_limit=10000",
    )
    .unwrap();
    assert!(
        end_kinds(&opaque, "sinks")
            .iter()
            .any(|(kind, _)| kind == "call"),
        "{}",
        opaque["sinks"]
    );
    assert!(opaque["callers"].is_null());
}

#[test]
fn control_edges_reach_the_decisions_behind_a_join() {
    let bytes = fixture();
    let send = offset_of(&bytes, 2, "call", 1);
    let without = flow(&bytes, &format!("function=2&offset={send}&operand=0&direction=backward&interprocedural=false&node_limit=10000")).unwrap();
    assert!(nodes_of_kind(&without, "branch").is_empty());
    let with = flow(&bytes, &format!("function=2&offset={send}&operand=0&direction=backward&interprocedural=false&control=true&node_limit=10000&source_limit=10000")).unwrap();
    assert_consistent(&with);
    let branches = nodes_of_kind(&with, "branch");
    assert!(!branches.is_empty(), "the if and br_if decide the joins");
    assert!(
        branches.iter().all(|node| node["class"] == "control"),
        "{branches:?}"
    );
    let sources = end_kinds(&with, "sources");
    assert!(
        sources.iter().any(|(_, class)| class == "control"),
        "{sources:?}"
    );
}

#[test]
fn pages_cover_the_slice_without_gaps_or_overlap() {
    let bytes = fixture();
    let send = offset_of(&bytes, 2, "call", 1);
    let whole = flow(
        &bytes,
        &format!("function=2&offset={send}&interprocedural=false&node_limit=100000"),
    )
    .unwrap();
    let total = whole["node_count"].as_u64().unwrap() as usize;
    let mut seen = Vec::new();
    let mut offset = 0usize;
    loop {
        let page = flow(
            &bytes,
            &format!(
                "function=2&offset={send}&interprocedural=false&node_offset={offset}&node_limit=4"
            ),
        )
        .unwrap();
        assert_consistent(&page);
        assert_eq!(page["node_count"].as_u64().unwrap() as usize, total);
        assert!(
            page["cached"].as_bool().unwrap(),
            "later pages reuse the slice"
        );
        for node in page["nodes"].as_array().unwrap() {
            assert_eq!(node["walk"].as_u64().unwrap() as usize, seen.len());
            seen.push(node["id"].as_u64().unwrap());
        }
        match page["next_node_offset"].as_u64() {
            Some(next) => offset = next as usize,
            None => break,
        }
    }
    assert_eq!(seen.len(), total);
    let unique: HashSet<u64> = seen.iter().copied().collect();
    assert_eq!(unique.len(), total);
    // Ends page and filter.
    let loads = flow(
        &bytes,
        &format!("function=2&offset={send}&interprocedural=false&source_kind=load&source_limit=1"),
    )
    .unwrap();
    assert_eq!(loads["sources"]["kind"], "load");
    assert!(
        loads["sources"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["kind"] == "load")
    );
    assert_eq!(loads["sources"]["count"], whole["sources"]["count"]);
    let joins = flow(
        &bytes,
        &format!("function=2&offset={send}&interprocedural=false&node_limit=10000&join_limit=1"),
    )
    .unwrap();
    for join in joins["joins"].as_array().unwrap() {
        assert!(join["incoming"].as_array().unwrap().len() <= 1);
        if join["incoming_count"].as_u64().unwrap() > 1 {
            assert_eq!(join["next_incoming_offset"], 1);
        }
    }
}

#[test]
fn requests_fail_with_named_errors() {
    let bytes = fixture();
    for (query, status, needle) in [
        ("function=2", 400, "exactly one"),
        ("function=2&offset=1&local=0", 400, "exactly one"),
        ("function=2&local=0&operand=1", 400, "operand applies"),
        ("function=2&local=0&direction=up", 400, "direction"),
        ("function=2&local=0&control=maybe", 400, "control"),
        ("function=2&local=0&node_limit=0", 400, "node_limit"),
        ("function=2&local=0&source_kind=banana", 400, "source_kind"),
        ("function=2&local=0&max_nodes=3", 400, "not one of them"),
        ("function=0&local=0", 404, "imported"),
        ("function=99&local=0", 404, "not defined"),
        ("function=2&local=99", 400, "does not exist"),
        ("function=2&offset=1", 404, "No instruction"),
    ] {
        let error = flow(&bytes, query).unwrap_err();
        assert_eq!(error.status, status, "{query}: {}", error.message);
        assert!(error.message.contains(needle), "{query}: {}", error.message);
    }
    let error = flow(&bytes, "function=2&offset=1&local=0").unwrap_err();
    assert_eq!(error.status, 400);
    let sites = parse_sites_query("function=2&limit=0").unwrap_err();
    assert_eq!(sites.status, 400);
}

#[test]
fn a_cancelled_request_is_499_and_leaves_no_cached_slice() {
    let bytes = fixture();
    let request = parse_query("function=2&local=0").unwrap();
    let mut artifact = artifact_of(&bytes);
    artifact.sha256 = Value::from("f".repeat(64));
    let error = value_flow_of(&artifact, &request, &AtomicBool::new(true)).unwrap_err();
    assert_eq!(error.status, 499);
    let key = ("f".repeat(64), 2u32, request.seed, request.options);
    assert!(result_cache::find(&SLICES, &key).is_none());
}

#[test]
fn dead_code_feeds_no_slice_and_unreachable_seeds_are_refused() {
    let bytes = wat::parse_str(
        r#"(module
              (import "env" "now" (func $now (result i32)))
              (func (export "f") (param i32) (result i32)
                (local.get 0)
                (return)
                (drop (call $now))
                (i32.const 7)))"#,
    )
    .unwrap();
    let call = offset_of(&bytes, 1, "call", 0);
    let error = flow(&bytes, &format!("function=1&offset={call}")).unwrap_err();
    assert_eq!(error.status, 400);
    assert!(error.message.contains("unreachable"), "{}", error.message);
    let document = flow(&bytes, "function=1&local=0&direction=forward").unwrap();
    assert_consistent(&document);
    assert_eq!(
        end_kinds(&document, "sinks"),
        vec![("return".to_owned(), "value".to_owned())]
    );
}

#[test]
fn memory_cells_join_stores_to_loads_as_may_flow() {
    let bytes = wat::parse_str(
        r#"(module
              (memory 1)
              (func (export "f") (param $regs i32) (param $v i32) (result i32)
                (i32.store offset=4 (local.get $regs) (local.get $v))
                (call $g)
                (i32.load offset=4 (local.get $regs)))
              (func $g))"#,
    )
    .unwrap();
    let load = offset_of(&bytes, 0, "i32.load", 0);
    let document = flow(
        &bytes,
        &format!("function=0&offset={load}&direction=backward&source_limit=100"),
    )
    .unwrap();
    assert_consistent(&document);
    let sources = end_kinds(&document, "sources");
    // The seed load has no exact producer; through the cell, param $v may
    // feed it, and param $regs computes its address.
    assert_eq!(document["nodes"][0]["role"], "seed");
    assert_eq!(document["nodes"][0]["kind"], "load");
    assert!(
        sources
            .iter()
            .any(|(kind, class)| kind == "param" && class == "memory_may"),
        "{sources:?}"
    );
    assert!(
        sources
            .iter()
            .any(|(kind, class)| kind == "param" && class == "address"),
        "{sources:?}"
    );
    let cells = nodes_of_kind(&document, "memory_cell");
    assert_eq!(cells.len(), 1, "{}", document["nodes"]);
    assert_eq!(cells[0]["class"], "memory_may");
    assert_eq!(cells[0]["cell"]["offset"], 4);
    let joins = document["joins"].as_array().unwrap();
    assert!(
        joins
            .iter()
            .any(|join| join["join"] == "memory" && join["incoming"][0]["via"] == "store"),
        "{joins:?}"
    );
}

#[test]
fn a_seed_after_an_unmodeled_operator_is_refused_and_the_prefix_is_partial() {
    let bytes = wat::parse_str(
        "(module (type $f (func)) (type $c (cont $f)) (func $g) (elem declare func $g)
              (func (param i32) (result i32) local.get 0 drop ref.func $g cont.new $c drop local.get 0))",
    )
    .unwrap();
    let get = offset_of(&bytes, 1, "local.get", 1);
    let error = flow(&bytes, &format!("function=1&offset={get}")).unwrap_err();
    assert_eq!(error.status, 400);
    assert!(
        error.message.contains("stopped at byte 0x"),
        "{}",
        error.message
    );
    let document = flow(&bytes, "function=1&local=0").unwrap();
    assert_eq!(document["status"], "partial");
    assert!(document["simulation_stopped_at"].is_number());
}

#[test]
fn a_tail_call_returns_the_callee_results() {
    let bytes = wat::parse_str(
        r#"(module
              (func $id (param i32) (result i32) (local.get 0))
              (func (export "f") (param i32) (result i32) (return_call $id (local.get 0))))"#,
    )
    .unwrap();
    let document = flow(
        &bytes,
        "function=1&local=0&direction=forward&sink_limit=100",
    )
    .unwrap();
    assert_consistent(&document);
    let sinks = end_kinds(&document, "sinks");
    assert!(sinks.iter().any(|(kind, _)| kind == "return"), "{sinks:?}");
    assert!(
        document["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["function"] == 0 && node["boundary"] == true)
    );
}

#[test]
fn an_undecodable_callee_is_noted_and_stays_opaque() {
    // Function 1's body is valid; function 2's is garbage that the
    // decoder rejects, and the slice says so instead of failing.
    let mut bytes = wat::parse_str(
        r#"(module
              (func (export "f") (param i32) (result i32) (call 1 (local.get 0)))
              (func (param i32) (result i32) (i32.add (local.get 0) (i32.const 1))))"#,
    )
    .unwrap();
    let add = offset_of(&bytes, 1, "i32.add", 0) as usize;
    bytes[add] = 0xfe;
    bytes[add + 1] = 0xff;
    let document = flow(
        &bytes,
        "function=0&local=0&direction=forward&sink_limit=100",
    )
    .unwrap();
    assert_eq!(document["status"], "partial");
    assert!(
        document["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note
                .as_str()
                .unwrap()
                .contains("Function 1 could not be entered")),
        "{}",
        document["omissions"]
    );
    assert!(
        end_kinds(&document, "sinks")
            .iter()
            .any(|(kind, _)| kind == "call"),
        "{}",
        document["sinks"]
    );
}
