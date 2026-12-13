//! A temporary event and artifact store, the stack records written into it,
//! and readers that check every answer against the contract; the topic
//! modules below hold the tests.
mod fold;
mod scopes;
mod shape;
mod tasks;

use super::*;
use crate::request_stack::tests::{frame, identity_bytes, segment, stack_artifact};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io::Write, path::Path};

fn request_record(
    digest: &[u8],
    innermost: &[u8],
    recorded: u32,
    segments: u16,
    wasm: u32,
) -> Vec<u8> {
    let mut p = vec![2, 0, 128, 0, 1, 0];
    p.extend(segments.to_le_bytes());
    for value in [recorded, recorded, 0] {
        p.extend(value.to_le_bytes());
    }
    p.extend(0u16.to_le_bytes());
    p.extend(segments.to_le_bytes());
    p.extend(wasm.to_le_bytes());
    p.extend(1u32.to_le_bytes());
    p.extend(digest);
    p.extend(innermost);
    p.resize(128, 0);
    p
}

fn scheduling_record(kind: u8, recorded: u32, digest: &[u8], innermost: &[u8]) -> Vec<u8> {
    let mut p = vec![1, 0, 128, 0, kind, 0, 0, 0];
    p.extend(recorded.to_le_bytes());
    p.extend(0u32.to_le_bytes());
    p.extend(1u32.to_le_bytes());
    p.resize(32, 0);
    p.extend(digest);
    p.extend(innermost);
    p.resize(128, 0);
    p
}

/// An event store and artifact store in a temporary directory, written out
/// whole on each read: what was written before is a prefix of what is
/// written after, as a live capture appends.
struct Fixture {
    root: tempfile::TempDir,
    events: Vec<Value>,
    artifacts: Vec<Value>,
    indexes: Arc<Mutex<Indexes>>,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("artifacts/blobs")).unwrap();
        let indexes = Indexes::new(
            &root.path().join("events.jsonl"),
            &root.path().join("trace.jsonl"),
            &root.path().join("signals.jsonl"),
        );
        Self {
            root,
            events: Vec::new(),
            artifacts: Vec::new(),
            indexes: Arc::new(Mutex::new(indexes)),
        }
    }
    fn event(&mut self, kind: &str, process: u64, request: u64, frame: u64, payload: &[u8]) {
        let sequence = self.events.len() as u64 + 1;
        self.events.push(json!({"protocol_version":3,"session_id":"9","sequence_number":sequence.to_string(),
            "monotonic_time_ns":sequence.to_string(),"navigation_id":"0","frame_id":frame.to_string(),"artifact_id":"0",
            "parent_event_id":"0","request_id":request.to_string(),"process_id":process,"thread_id":1,"tab_id":5,
            "category":"network","type":kind,"flags":0,"payload_encoding":"hex","payload":hex::encode(payload),
            "payload_size":payload.len(),"payload_truncated":false}));
    }
    fn text_event(&mut self, kind: &str, process: u64, request: u64, text: &str) {
        self.event(kind, process, request, 1, text.as_bytes());
    }
    /// Writes the blob and returns its SHA-256; `record` adds its manifest
    /// record, which a test can hold back.
    fn blob(&mut self, bytes: &[u8]) -> String {
        let sha = hex::encode(Sha256::digest(bytes));
        std::fs::write(
            self.root.path().join(format!("artifacts/blobs/{sha}.bin")),
            bytes,
        )
        .unwrap();
        sha
    }
    fn record(&mut self, kind: &str, url: &str, bytes: &[u8]) {
        let sha = hex::encode(Sha256::digest(bytes));
        let id = self.artifacts.len() + 1;
        self.artifacts.push(json!({"protocol_version": 1, "artifact_id": id.to_string(), "session_id": "9",
            "navigation_id": "0", "frame_id": "0", "parent_artifact_id": "0", "creator_event_id": "1", "kind": kind,
            "execution_context_id": "99", "capture_origin": match kind {
                "stack" => "request_stack",
                "wasm" => "webassembly_module",
                _ => "stack_script",
            },
            "url": url, "mime_type": "application/octet-stream", "sensitive": false, "sha256": sha,
            "byte_size": bytes.len(), "content_path": format!("blobs/{sha}.bin")}));
    }
    fn artifact(&mut self, kind: &str, url: &str, bytes: &[u8]) -> String {
        let sha = self.blob(bytes);
        self.record(kind, url, bytes);
        sha
    }
    fn inputs(&self) -> Inputs {
        let store = self.root.path().join("events.jsonl");
        let mut file = std::fs::File::create(&store).unwrap();
        for event in &self.events {
            writeln!(file, "{event}").unwrap();
        }
        let mut manifest =
            std::fs::File::create(self.root.path().join("artifacts/manifest.jsonl")).unwrap();
        for artifact in &self.artifacts {
            writeln!(manifest, "{artifact}").unwrap();
        }
        Inputs {
            store,
            artifacts: self.root.path().join("artifacts"),
            indexes: self.indexes.clone(),
        }
    }
}

/// Every answer must match the published contract.
fn assert_contract(value: &Value, schema: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol/openapi.json");
    let spec: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let document = json!({"$schema": "https://json-schema.org/draft/2020-12/schema",
        "$ref": format!("#/components/schemas/{schema}"), "components": spec["components"]});
    let validator = jsonschema::validator_for(&document).unwrap();
    if let Err(error) = validator.validate(value) {
        panic!("{schema} contract: {error}");
    }
}

fn no_names() -> Arc<Names> {
    Arc::new(crate::wasm_names::test_names(json!([])))
}

/// The answer once the indexes have caught up with the stores: each request
/// lets them catch up for a short slice, which a loaded machine can need a
/// few of.
fn page(
    graphs: &Graphs,
    inputs: &Inputs,
    session: u64,
    generation: Option<&str>,
    cursor: u32,
    limit: usize,
    names: &Arc<Names>,
) -> Result<Value> {
    let page = Page {
        generation,
        cursor,
        limit,
    };
    let pieces = super::graph(
        graphs,
        inputs,
        session,
        page,
        &AtomicBool::new(false),
        names,
    )?;
    let value: Value = serde_json::from_slice(&pieces.concat()).unwrap();
    assert_contract(&value, "FlowGraph");
    Ok(value)
}

/// Nodes and edges a test page holds, so every test reads its graph in
/// several pages.
const TEST_PAGE: usize = 3;

/// The whole graph once the fold is complete, read a page at a time from
/// one generation. Each page holds the nodes from its cursor on and every
/// edge whose later end is among them.
fn answer(graphs: &Graphs, inputs: &Inputs, session: u64, names: &Arc<Names>) -> Value {
    for _ in 0..600 {
        let first = page(graphs, inputs, session, None, 0, TEST_PAGE, names).unwrap();
        if first["complete"] != true {
            continue;
        }
        let generation = first["generation"].as_str().unwrap().to_owned();
        let mut whole = first.clone();
        let mut next = first["next_cursor"].clone();
        let mut pages = vec![first];
        while let Some(cursor) = next.as_u64() {
            let more = page(
                graphs,
                inputs,
                session,
                Some(&generation),
                cursor as u32,
                TEST_PAGE,
                names,
            )
            .unwrap();
            assert_eq!(more["contexts"], whole["contexts"]);
            assert_eq!(more["stacks"], whole["stacks"]);
            next = more["next_cursor"].clone();
            pages.push(more);
        }
        let (mut nodes, mut edges) = (Vec::new(), Vec::new());
        for page in &pages {
            let cursor = page["cursor"].as_u64().unwrap();
            let held = page["nodes"].as_array().unwrap();
            let end = cursor + held.len() as u64;
            assert!(!held.is_empty() || page["node_count"] == 0);
            for (offset, node) in held.iter().enumerate() {
                assert_eq!(node["id"], cursor + offset as u64, "a page is a run of IDs");
            }
            for edge in page["edges"].as_array().unwrap() {
                let later = edge["from"]
                    .as_u64()
                    .unwrap()
                    .max(edge["to"].as_u64().unwrap());
                assert!(
                    (cursor..end).contains(&later),
                    "an edge comes with its later end"
                );
            }
            if page["next_cursor"].is_u64() {
                assert_eq!(page["next_cursor"], end);
            }
            nodes.extend(held.iter().cloned());
            edges.extend(page["edges"].as_array().unwrap().iter().cloned());
        }
        assert_eq!(whole["node_count"], nodes.len());
        assert_eq!(whole["edge_count"], edges.len());
        for context in whole["contexts"].as_array().unwrap() {
            let first = context["first_node"].as_u64().unwrap() as usize;
            assert_eq!(nodes[first]["context"], context["id"]);
            assert!(first == 0 || nodes[first - 1]["context"] != context["id"]);
        }
        whole["nodes"] = json!(nodes);
        whole["edges"] = json!(edges);
        whole["next_cursor"] = Value::Null;
        return whole;
    }
    panic!("the indexes never caught up");
}

fn graph(fixture: &Fixture) -> Value {
    answer(&Graphs::default(), &fixture.inputs(), 9, &no_names())
}

fn paths_of(graphs: &Graphs, inputs: &Inputs, generation: &Value, query: PathQuery) -> Value {
    let bytes = super::paths(
        graphs,
        inputs,
        9,
        Page {
            generation: generation.as_str(),
            cursor: 0,
            limit: PATHS_PAGE,
        },
        &query,
        &AtomicBool::new(false),
    )
    .unwrap();
    let value = serde_json::from_slice(&bytes).unwrap();
    assert_contract(&value, "FlowGraphPaths");
    value
}

fn node<'a>(graph: &'a Value, name: &str) -> &'a Value {
    graph["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["name"] == name)
        .unwrap_or_else(|| panic!("no node {name}"))
}

fn edge<'a>(graph: &'a Value, from: &str, to: &str) -> &'a Value {
    let (from, to) = (&node(graph, from)["id"], &node(graph, to)["id"]);
    graph["edges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|edge| edge["from"] == *from && edge["to"] == *to)
        .unwrap_or_else(|| panic!("no edge"))
}

fn edge_index(g: &Value, from: &str, to: &str) -> u64 {
    let wanted = edge(g, from, to);
    g["edges"]
        .as_array()
        .unwrap()
        .iter()
        .position(|e| e == wanted)
        .unwrap() as u64
}

/// The graph with IDs replaced by what they name, in a fixed order: two
/// builds that planned stacks in a different order describe the same graph
/// exactly when these are equal.
fn normalized(g: &Value) -> Value {
    let contexts = g["contexts"].as_array().unwrap();
    let context = |id: &Value| {
        let mut context = contexts[id.as_u64().unwrap() as usize].clone();
        context.as_object_mut().unwrap().remove("id");
        context
    };
    let nodes = g["nodes"].as_array().unwrap();
    let named = |id: &Value| {
        let mut node = nodes[id.as_u64().unwrap() as usize].clone();
        node["context"] = context(&node["context"]);
        node.as_object_mut().unwrap().remove("id");
        node
    };
    let mut all: Vec<String> = nodes
        .iter()
        .map(|node| named(&node["id"]).to_string())
        .collect();
    all.sort();
    let mut edges: Vec<String> = g["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|edge| {
            let mut edge = edge.clone();
            edge["from"] = named(&edge["from"]);
            edge["to"] = named(&edge["to"]);
            edge.to_string()
        })
        .collect();
    edges.sort();
    json!({"nodes": all, "edges": edges, "stacks": g["stacks"], "contexts": contexts.len()})
}

/// A top page posts a message into a same-process iframe, whose handler
/// calls an eval'd helper and a Wasm export, and the Wasm import fetches.
fn iframe_wasm_fixture() -> Fixture {
    let mut f = Fixture::new();
    let top = "function boot() {\n  frames[0].postMessage('go', '*');\n}\nboot();\n";
    let inner = "function onMessage() {\n  helper();\n  exports.run();\n}\nfunction send() {\n  fetch('/beacon', {method: 'POST'});\n}\n";
    let dynamic = "function helper() { return 1; }";
    f.artifact("javascript", "https://top.test/app.js", top.as_bytes());
    f.artifact(
        "javascript",
        "https://frame.test/inner.js",
        inner.as_bytes(),
    );
    f.artifact("javascript", "https://frame.test/", dynamic.as_bytes());
    f.artifact("wasm", "https://frame.test/m.wasm", &module());
    let at = |text: &str, needle: &str| text.find(needle).unwrap() as u32;
    // Scheduling stack in the top realm: boot -> postMessage, from top level.
    let scheduling = [
        frame(1, 0, 10, at(top, "frames[0]"), at(top, "() {")),
        frame(1, 2, 10, at(top, "boot();"), 0),
    ];
    let scheduling_artifact = stack_artifact(1, &scheduling, &[], &[]);
    let scheduling_sha = f.artifact("stack", "reb-stack:x", &scheduling_artifact);
    let scheduling_digest = hex::decode(&scheduling_sha).unwrap();
    // The request stack in the iframe realm, innermost first:
    // send <- wasm run <- onMessage (the posted task).
    let request = [
        frame(1, 0, 20, at(inner, "fetch"), at(inner, "() {\n  fetch")),
        frame(2, 0, 30, 0x2c, 1),
        frame(
            1,
            0,
            20,
            at(inner, "exports.run"),
            at(inner, "() {\n  helper"),
        ),
    ];
    let request_artifact =
        stack_artifact(2, &request, &[], &[segment(5, 1, 2, &scheduling_digest)]);
    let request_sha = f.artifact("stack", "reb-stack:y", &request_artifact);
    let request_digest = hex::decode(&request_sha).unwrap();
    // A second, cookie-free request through the eval'd helper.
    let helper = [
        frame(1, 0, 40, 9, 15),
        frame(
            1,
            0,
            20,
            at(inner, "helper();"),
            at(inner, "() {\n  helper"),
        ),
    ];
    let helper_artifact = stack_artifact(2, &helper, &[], &[]);
    let helper_sha = f.artifact("stack", "reb-stack:z", &helper_artifact);
    let helper_digest = hex::decode(&helper_sha).unwrap();
    for (script, realm, kind, flags, bytes) in [
        (10u32, 99u64, 1u8, 2u8, top.as_bytes().to_vec()),
        (20, 100, 1, 2, inner.as_bytes().to_vec()),
        (40, 100, 1, 3, dynamic.as_bytes().to_vec()),
        (30, 100, 2, 0, module()),
    ] {
        f.event(
            "script_identity",
            41,
            0,
            7,
            &identity_bytes(kind, flags, script, (0, 0), realm, &bytes),
        );
    }
    f.event(
        "async_task_stack",
        41,
        0,
        6,
        &scheduling_record(5, 2, &scheduling_digest, &scheduling[0]),
    );
    for request_id in [70, 71] {
        f.text_event("request_initiated", 41, request_id, "POST frame.test");
        f.event(
            "request_initiator_stack",
            41,
            request_id,
            7,
            &request_record(&request_digest, &request[0], 3, 1, 1),
        );
    }
    f.text_event("request_initiated", 41, 72, "GET frame.test");
    f.event(
        "request_initiator_stack",
        41,
        72,
        7,
        &request_record(&helper_digest, &helper[0], 2, 0, 0),
    );
    f
}

fn module() -> Vec<u8> {
    wat::parse_str(
        r#"(module (import "env" "send" (func $send)) (func $run (export "run") call $send))"#,
    )
    .unwrap()
}
