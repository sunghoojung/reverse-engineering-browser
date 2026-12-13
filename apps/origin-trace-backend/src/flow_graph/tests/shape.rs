//! The graph one session's stacks fold into: realms, languages, dynamic code,
//! paths, and what stays visible when bytes or records are missing.
use super::*;

#[test]
fn one_graph_crosses_realms_languages_and_dynamic_code() {
    let f = iframe_wasm_fixture();
    let (graphs, inputs) = (Graphs::default(), f.inputs());
    let g = answer(&graphs, &inputs, 9, &no_names());
    assert_eq!(g["schema"], SCHEMA);
    assert_eq!(g["complete"], true, "{}", g["coverage"]);
    assert_eq!(g["stacks"]["distinct"], 3);
    assert_eq!(g["stacks"]["occurrences"], 4);
    let contexts = g["contexts"].as_array().unwrap();
    assert_eq!(contexts.len(), 2, "one lane per realm");
    let lane = |name: &str| &contexts[node(&g, name)["context"].as_u64().unwrap() as usize];
    assert_eq!(lane("boot")["origin"], "https://top.test");
    assert_eq!(lane("onMessage")["origin"], "https://frame.test");
    assert_eq!(lane("onMessage")["frame_ids"][0]["frame_id"], "7");
    assert_eq!(lane("onMessage")["frame_ids"][0]["records"], 3);
    assert_eq!(lane("onMessage")["tab_ids"], json!([5]));
    assert_eq!(node(&g, "run")["kind"], "wasm");
    assert_eq!(node(&g, "helper")["kind"], "eval");
    assert_eq!(node(&g, "onMessage")["line"], 1);
    assert_eq!(node(&g, "send")["line"], 5);
    assert_eq!(
        (
            node(&g, "send")["artifact_line"].as_u64(),
            node(&g, "send")["artifact_column"].as_u64()
        ),
        (Some(5), Some(14))
    );

    // postMessage from the top realm into the iframe is one task edge.
    let task = edge(&g, "boot", "onMessage");
    assert_eq!(
        (task["kind"].as_str(), task["task"].as_str()),
        (Some("task"), Some("post_message"))
    );
    assert_eq!(task["crosses"], json!(["frame"]));
    assert_eq!(task["count"], 2, "two requests rode the same posted task");
    assert_eq!(edge(&g, "onMessage", "run")["crosses"], json!(["language"]));
    assert_eq!(edge(&g, "run", "send")["crosses"], json!(["language"]));
    assert_eq!(edge(&g, "run", "send")["sites"][0]["module_offset"], 0x2c);
    assert_eq!(
        edge(&g, "onMessage", "helper")["crosses"],
        json!(["dynamic"])
    );
    assert_eq!(edge(&g, "onMessage", "run")["sites"][0]["line"], 3);
    // The top-level frame scheduled boot's call; its source still names it.
    let top = g["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["top_level"] == true)
        .unwrap();
    assert_eq!(top["context"], node(&g, "boot")["context"]);
    assert_eq!(
        (top["status"].as_str(), top["url"].as_str()),
        (Some("resolved"), Some("https://top.test/app.js"))
    );

    let sink = node(&g, "POST frame.test");
    assert_eq!(
        (sink["kind"].as_str(), sink["hits"].as_u64()),
        (Some("request"), Some(2))
    );
    assert_eq!(edge(&g, "send", "POST frame.test")["count"], 2);
    assert_eq!(
        node(&g, "onMessage")["hits"],
        3,
        "each stack counts a node once"
    );
    assert_eq!(node(&g, "onMessage")["stacks"], 2);
    assert_eq!(node(&g, "onMessage")["schedules"], Value::Null);
    assert_eq!(node(&g, "boot")["schedules"]["post_message"], 1);

    // A request's path names exactly the edges its stack walked.
    let paths = paths_of(
        &graphs,
        &inputs,
        &g["generation"],
        PathQuery::Request {
            process: 41,
            request: 71,
        },
    );
    assert_eq!(
        (paths["total"].as_u64(), paths["occurrences"].as_u64()),
        (Some(1), Some(2))
    );
    let path = &paths["paths"][0];
    assert_eq!(path["requests"], 2);
    let path_edges: BTreeSet<u64> = path["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_u64().unwrap())
        .collect();
    assert!(path_edges.contains(&edge_index(&g, "boot", "onMessage")));
    assert!(path_edges.contains(&edge_index(&g, "send", "POST frame.test")));
    assert!(!path_edges.contains(&edge_index(&g, "onMessage", "helper")));
    assert_eq!(paths["edges"], path["edges"]);
}

#[test]
fn paths_are_served_by_node_request_and_digest_a_page_at_a_time() {
    let f = iframe_wasm_fixture();
    let (graphs, inputs) = (Graphs::default(), f.inputs());
    let g = answer(&graphs, &inputs, 9, &no_names());
    let id = node(&g, "onMessage")["id"].as_u64().unwrap() as u32;
    let through = paths_of(&graphs, &inputs, &g["generation"], PathQuery::Node(id));
    assert_eq!(
        (through["total"].as_u64(), through["occurrences"].as_u64()),
        (Some(2), Some(3)),
        "the posted request's stack and the helper's"
    );
    // The union lights both stacks; one page holds one of them.
    let page = |cursor: u32| {
        let bytes = super::super::paths(
            &graphs,
            &inputs,
            9,
            Page {
                generation: g["generation"].as_str(),
                cursor,
                limit: 1,
            },
            &PathQuery::Node(id),
            &AtomicBool::new(false),
        )
        .unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };
    let (first, second) = (page(0), page(1));
    assert_eq!(first["paths"].as_array().unwrap().len(), 1);
    assert_eq!(first["next_cursor"], 1);
    assert_eq!(second["next_cursor"], Value::Null);
    assert_eq!(first["nodes"], through["nodes"]);
    assert_ne!(first["paths"][0]["digest"], second["paths"][0]["digest"]);
    let digest = first["paths"][0]["digest"].as_str().unwrap();
    let by_digest = paths_of(
        &graphs,
        &inputs,
        &g["generation"],
        PathQuery::Digest {
            digest: super::super::digest(digest).unwrap(),
            process: Some(41),
        },
    );
    assert_eq!(by_digest["paths"][0], first["paths"][0]);
    let none = paths_of(
        &graphs,
        &inputs,
        &g["generation"],
        PathQuery::Digest {
            digest: super::super::digest(digest).unwrap(),
            process: Some(42),
        },
    );
    assert_eq!(none["total"], 0);
    // IDs of another generation are refused, never read against this graph.
    let stale = super::super::paths(
        &graphs,
        &inputs,
        9,
        Page {
            generation: Some("0-0"),
            cursor: 0,
            limit: PATHS_PAGE,
        },
        &PathQuery::Node(id),
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(stale.status, 409);
    let missing = super::super::paths(
        &graphs,
        &inputs,
        9,
        Page {
            generation: None,
            cursor: 0,
            limit: PATHS_PAGE,
        },
        &PathQuery::Node(10_000),
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(missing.status, 400);
    assert!(super::super::digest(&digest.to_uppercase()).is_err());
}

#[test]
fn missing_bytes_stay_visible_and_never_bridge() {
    let mut f = iframe_wasm_fixture();
    // Drop the scheduling stack and the inner script: the task edge goes,
    // inner frames keep their identity and a reason.
    f.artifacts
        .retain(|a| a["url"] != "reb-stack:x" && a["url"] != "https://frame.test/inner.js");
    let g = graph(&f);
    assert_eq!(g["stacks"]["unresolved"]["stack_artifact_missing"], 1);
    assert_eq!(
        g["stacks"]["unresolved"]["segment_not_retained"], 1,
        "two requests share one decoded stack"
    );
    let unresolved: Vec<&Value> = g["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["reason"] == "source_artifact_missing")
        .collect();
    assert_eq!(
        unresolved.len(),
        2,
        "onMessage and send keep their identities"
    );
    assert!(
        g["edges"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["kind"] != "task")
    );
    let entry = unresolved
        .iter()
        .find(|n| n["chain_cut"] == true)
        .expect("the cut task entry is marked");
    assert_eq!(entry["kind"], "javascript");
}

#[test]
fn malformed_and_unwalked_records_are_counted() {
    let mut f = iframe_wasm_fixture();
    f.event("request_initiator_stack", 41, 80, 7, &[0; 128]);
    f.event("script_cookie", 41, 0, 7, &[0; 128]);
    let mut no_script = vec![2, 0, 128, 0, 2, 0, 0, 0];
    no_script.resize(128, 0);
    f.event("request_initiator_stack", 41, 81, 7, &no_script);
    // A line no index row can stand for: the index's damage says so.
    f.events.push(json!({"session_id": "9", "type": "async_task_stack", "payload_encoding": "hex", "payload": "zz"}));
    let g = graph(&f);
    assert_eq!(g["coverage"]["malformed_records"], 2);
    assert!(
        g["coverage"]["index_damage"].is_string(),
        "{}",
        g["coverage"]
    );
    assert_eq!(g["stacks"]["not_walked"]["no_script"], 1);
    assert_eq!(g["stacks"]["distinct"], 3);
}

#[test]
fn an_empty_store_is_an_empty_complete_graph() {
    let f = Fixture::new();
    let g = graph(&f);
    assert_eq!(
        (
            g["nodes"].as_array().unwrap().len(),
            g["complete"].as_bool()
        ),
        (0, Some(true))
    );
}

/// Researcher names join Wasm nodes as the answer is written, and a new
/// names document writes the members again without a new graph.
#[test]
fn analyst_names_join_wasm_nodes_as_the_answer_is_written() {
    let f = iframe_wasm_fixture();
    let (graphs, inputs) = (Graphs::default(), f.inputs());
    let plain = answer(&graphs, &inputs, 9, &no_names());
    assert_eq!(node(&plain, "run").get("analyst_name"), None);
    assert_eq!(plain["analyst_names"]["joined"], 0);
    let sha = hex::encode(Sha256::digest(module()));
    let names = Arc::new(crate::wasm_names::test_names(
        json!([{"sha256": sha, "functions": [{"function": 1, "name": "encode_payload"}]}]),
    ));
    let named = answer(&graphs, &inputs, 9, &names);
    assert_eq!(named["generation"], plain["generation"]);
    assert_eq!(node(&named, "run")["analyst_name"], "encode_payload");
    assert_eq!(node(&named, "run")["sha256"], sha);
    assert_eq!(named["analyst_names"]["joined"], 1);
}
