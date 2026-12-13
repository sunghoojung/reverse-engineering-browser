//! The fold moving forward: reused answers, a growing store, paging one
//! generation, late identities and artifacts, and cancellation.
use super::*;

#[test]
fn repeated_stacks_are_decoded_once_and_answers_are_reused() {
    let mut f = iframe_wasm_fixture();
    let stack = f
        .events
        .iter()
        .find(|e| e["type"] == "request_initiator_stack")
        .unwrap()
        .clone();
    for request in 100..400u64 {
        let mut copy = stack.clone();
        copy["request_id"] = json!(request.to_string());
        copy["sequence_number"] = json!((f.events.len() + 1).to_string());
        f.events.push(copy);
    }
    let (graphs, inputs, names) = (Graphs::default(), f.inputs(), no_names());
    let first = answer(&graphs, &inputs, 9, &names);
    assert_eq!(first["stacks"]["distinct"], 3);
    assert_eq!(first["stacks"]["occurrences"], 304);
    assert_eq!(edge(&first, "boot", "onMessage")["count"], 302);
    let again = answer(&graphs, &inputs, 9, &names);
    assert_eq!(
        again["generation"], first["generation"],
        "an unchanged store is the same graph"
    );
    assert_eq!(again["nodes"], first["nodes"]);
    // Another session in the same store is not this one.
    let other = answer(&graphs, &inputs, 8, &names);
    assert_eq!(other["nodes"], json!([]));
}

/// A store that grows is folded from where the last answer stopped, and
/// the graph it answers is the one a fresh build of the whole store gives.
#[test]
fn a_growing_store_is_folded_forward_to_the_graph_a_fresh_build_gives() {
    let mut f = iframe_wasm_fixture();
    let (graphs, names) = (Graphs::default(), no_names());
    let before = answer(&graphs, &f.inputs(), 9, &names);
    // More records of a known stack, and a new stack, arrive.
    let known = f
        .events
        .iter()
        .find(|e| e["type"] == "request_initiator_stack")
        .unwrap()
        .clone();
    for request in 200..210u64 {
        let mut copy = known.clone();
        copy["request_id"] = json!(request.to_string());
        copy["sequence_number"] = json!((f.events.len() + 1).to_string());
        f.events.push(copy);
    }
    let text = "function late() {\n  fetch('/late');\n}\n";
    f.artifact("javascript", "https://frame.test/late.js", text.as_bytes());
    f.event(
        "script_identity",
        41,
        0,
        7,
        &identity_bytes(1, 2, 60, (0, 0), 100, text.as_bytes()),
    );
    let late = frame(1, 0, 60, text.find("fetch").unwrap() as u32, 13);
    let stack = stack_artifact(2, std::slice::from_ref(&late), &[], &[]);
    let digest = hex::decode(f.artifact("stack", "reb-stack:late", &stack)).unwrap();
    f.text_event("request_initiated", 41, 300, "GET late.test");
    f.event(
        "request_initiator_stack",
        41,
        300,
        7,
        &request_record(&digest, &late, 1, 0, 0),
    );
    let inputs = f.inputs();
    let after = answer(&graphs, &inputs, 9, &names);
    assert_ne!(after["generation"], before["generation"]);
    assert_eq!(after["stacks"]["occurrences"], 15);
    assert_eq!(edge(&after, "boot", "onMessage")["count"], 12);
    assert_eq!(node(&after, "late")["line"], 1);
    let fresh = answer(&Graphs::default(), &inputs, 9, &names);
    assert_eq!(normalized(&after), normalized(&fresh));
}

/// A client pages through the generation it was answered from while the
/// store grows; the fold moves on only for a request without one, and a page
/// of a generation that is gone is a conflict, never a page of another graph.
#[test]
fn a_client_pages_one_generation_while_the_store_grows() {
    let mut f = iframe_wasm_fixture();
    let (graphs, names) = (Graphs::default(), no_names());
    let inputs = f.inputs();
    let first = (0..600)
        .map(|_| page(&graphs, &inputs, 9, None, 0, 1, &names).unwrap())
        .find(|first| first["complete"] == true)
        .expect("the indexes never caught up");
    let generation = first["generation"].as_str().unwrap().to_owned();
    assert_eq!(first["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(first["next_cursor"], 1);
    let known = f
        .events
        .iter()
        .find(|e| e["type"] == "request_initiator_stack")
        .unwrap()
        .clone();
    for request in 200..210u64 {
        let mut copy = known.clone();
        copy["request_id"] = json!(request.to_string());
        copy["sequence_number"] = json!((f.events.len() + 1).to_string());
        f.events.push(copy);
    }
    let inputs = f.inputs();
    let second = page(&graphs, &inputs, 9, Some(&generation), 1, 1, &names).unwrap();
    assert_eq!(second["generation"], first["generation"]);
    assert_eq!(second["stacks"], first["stacks"], "a page does not fold");
    assert_eq!(second["cursor"], 1);
    let past = first["node_count"].as_u64().unwrap() as u32 + 1;
    let error = page(&graphs, &inputs, 9, Some(&generation), past, 1, &names).unwrap_err();
    assert_eq!(error.status, 400);
    let grown = answer(&graphs, &inputs, 9, &names);
    assert_ne!(grown["generation"], first["generation"]);
    assert_eq!(grown["stacks"]["occurrences"], 14);
    let error = page(&graphs, &inputs, 9, Some(&generation), 1, 1, &names).unwrap_err();
    assert_eq!(error.status, 409);
}

/// Identities and stack artifacts that arrive after the stacks naming them
/// are joined then: the walks that waited are planned again, nothing they
/// added before is counted twice, and the graph is a fresh build's.
#[test]
fn late_identities_and_artifacts_are_joined_when_they_arrive() {
    let full = iframe_wasm_fixture();
    // The same records, with the inner script's identity and the posted
    // request's stack artifact held back to the end.
    let held = |e: &Value| {
        e["type"] == "script_identity" && e["payload"].as_str().unwrap()[16..24] == *"14000000"
    };
    let identity = full.events.iter().find(|e| held(e)).unwrap().clone();
    let stack = full
        .artifacts
        .iter()
        .position(|a| a["url"] == "reb-stack:y")
        .unwrap();
    let mut f = Fixture::new();
    f.events = full.events.iter().filter(|e| !held(e)).cloned().collect();
    f.artifacts = full.artifacts.clone();
    let stack = f.artifacts.remove(stack);
    for entry in std::fs::read_dir(full.root.path().join("artifacts/blobs")).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(
            entry.path(),
            f.root
                .path()
                .join("artifacts/blobs")
                .join(entry.file_name()),
        )
        .unwrap();
    }
    for (at, event) in f.events.iter_mut().enumerate() {
        event["sequence_number"] = json!((at + 1).to_string());
    }
    let (graphs, names) = (Graphs::default(), no_names());
    let early = answer(&graphs, &f.inputs(), 9, &names);
    assert_eq!(early["stacks"]["unresolved"]["stack_artifact_missing"], 1);
    assert!(
        early["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["reason"] == "script_identity_missing"),
        "{}",
        early["nodes"]
    );
    let mut identity = identity;
    identity["sequence_number"] = json!((f.events.len() + 1).to_string());
    f.events.push(identity);
    f.artifacts.push(stack);
    let inputs = f.inputs();
    let late = answer(&graphs, &inputs, 9, &names);
    assert_eq!(late["stacks"]["unresolved"], json!({}));
    assert_eq!(edge(&late, "boot", "onMessage")["count"], 2);
    assert_eq!(node(&late, "onMessage")["hits"], 3);
    let fresh = answer(&Graphs::default(), &inputs, 9, &names);
    assert_eq!(normalized(&late), normalized(&fresh));
}

/// A cancelled build stops where it is; the next request goes on from
/// there to the whole graph.
#[test]
fn a_cancelled_build_keeps_a_consistent_fold() {
    let f = iframe_wasm_fixture();
    let (graphs, inputs, names) = (Graphs::default(), f.inputs(), no_names());
    let page = Page {
        generation: None,
        cursor: 0,
        limit: TEST_PAGE,
    };
    let error =
        super::super::graph(&graphs, &inputs, 9, page, &AtomicBool::new(true), &names).unwrap_err();
    assert_eq!(error.status, 499);
    let after = answer(&graphs, &inputs, 9, &names);
    let fresh = answer(&Graphs::default(), &inputs, 9, &names);
    assert_eq!(normalized(&after), normalized(&fresh));
}
