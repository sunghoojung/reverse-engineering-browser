use super::*;
use crate::js_invocation::tests::{
    event as record, request_payload, settle_payload, start_payload,
};

fn network(kind: &str, seq: u64, process: u32, request: u64, initiator: (u32, u32)) -> Value {
    json!({"protocol_version":3,"session_id":"9","sequence_number":seq.to_string(),
        "monotonic_time_ns":seq.to_string(),"process_id":process,"thread_id":1,"tab_id":0,
        "navigation_id":"0","frame_id":"6","artifact_id":"0","parent_event_id":"0",
        "request_id":request.to_string(),"browser_context_id_high":"0","browser_context_id_low":"0",
        "encoded_data_length":"0","decoded_body_length":"0","status_code":0,"error_code":0,
        "resource_type":0,"flags":0,"initiator_request_id":initiator.1,
        "initiator_process_id":initiator.0,"category":"network","type":kind,"payload_size":4,
        "payload_encoding":"hex","payload_truncated":false,"payload":hex::encode("POST")})
}
fn edge(relation: &str, from: (u32, u64), to: (u32, u64)) -> Value {
    json!({"protocol_version":1,"session_id":"9","from_process_id":from.0,
        "from_sequence_number":from.1.to_string(),"to_process_id":to.0,
        "to_sequence_number":to.1.to_string(),"relation":relation,"confidence":"observed",
        "request_id":"0","artifact_id":"0"})
}
fn key(process: u32, seq: u64) -> Reference {
    ("9".to_owned(), process, seq.to_string())
}
fn renderer(seq: u64, kind: &str, payload: &[u8; 128], request: u64) -> Value {
    let mut event = record(kind, seq, request, payload);
    event["process_id"] = json!(42);
    event
}
/// Renderer 42 runs invocation 5 (start 1, settle 4) and starts request 9
/// (seq 6); browser 84 records it as request 900 (seq 1).
fn session(token: &[u8], other: &[u8]) -> (Vec<Value>, Vec<Value>) {
    let events = vec![
        renderer(1, "js_invocation_start", &start_payload(5, 0), 0),
        renderer(2, "js_invocation_start", &start_payload(6, 0), 0),
        renderer(
            3,
            "js_invocation_settle",
            &settle_payload(6, Some(other)),
            0,
        ),
        renderer(
            4,
            "js_invocation_settle",
            &settle_payload(5, Some(token)),
            0,
        ),
        network("request_initiated", 6, 42, 9, (0, 0)),
        network("request_started", 1, 84, 900, (42, 9)),
    ];
    let edges = vec![
        edge("request_initiator", (84, 1), (42, 6)),
        edge("invocation_settlement", (42, 3), (42, 2)),
        edge("invocation_settlement", (42, 4), (42, 1)),
    ];
    (events, edges)
}
fn trace(events: &[Value], edges: &[Value], bodies: &RequestBodies) -> Value {
    build_with_bodies(
        events,
        edges,
        &[],
        bodies,
        "900",
        Some("9"),
        Some(84),
        Some("1"),
        &AtomicBool::new(false),
    )
    .unwrap()
}
fn relations(document: &Value) -> Vec<&str> {
    document["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["relation"].as_str().unwrap())
        .collect()
}

#[test]
fn issued_during_invocation_is_an_observed_identity_step() {
    let (mut events, mut edges) = session(b"token-a", b"token-b");
    events.push(renderer(
        7,
        "js_invocation_request",
        &request_payload(2, 5),
        9,
    ));
    edges.push(edge("issued_during_invocation", (42, 6), (42, 1)));
    let document = trace(&events, &edges, &RequestBodies::new());
    assert_eq!(
        relations(&document),
        [
            "trace_target",
            "request_initiator",
            "issued_during_invocation"
        ]
    );
    assert_eq!(
        document["steps"][2]["value"],
        "invocation 5 started at site 0 with 2 argument(s)"
    );
    assert_eq!(document["coverage"]["observed_links"], 2);
    assert_eq!(document["coverage"]["correlated_links"], 0);
}

#[test]
fn value_flow_links_only_the_exact_returned_bytes() {
    let (events, edges) = session(b"P1_token-a", b"P1_token-b");
    // No body: identity ends at the renderer request, with no link.
    let document = trace(&events, &edges, &RequestBodies::new());
    assert_eq!(relations(&document), ["trace_target", "request_initiator"]);
    assert_eq!(document["coverage"]["correlated_links"], 0);

    let mut bodies = RequestBodies::new();
    bodies.insert(
        key(84, 1),
        RetainedBody::Read(b"v=1&n=P1_token-a&c=x".to_vec()),
    );
    let document = trace(&events, &edges, &bodies);
    assert_eq!(
        relations(&document),
        [
            "trace_target",
            "request_initiator",
            "invocation_value_flow",
            "invocation_settlement"
        ]
    );
    assert_eq!(document["steps"][2]["confidence"], "correlated");
    assert_eq!(
        document["steps"][2]["value"],
        "invocation 5 fulfilled: string, length 10, digest retained"
    );
    assert_eq!(document["steps"][3]["event"]["sequence_number"], "1");
    assert_eq!(document["coverage"]["correlated_links"], 1);
    assert_eq!(document["coverage"]["observed_links"], 2);

    // The interleaved call's value is a different invocation.
    bodies.insert(key(84, 1), RetainedBody::Read(b"n=P1_token-b".to_vec()));
    let document = trace(&events, &edges, &bodies);
    assert_eq!(document["steps"][3]["event"]["sequence_number"], "2");

    // Transformed, truncated or absent bytes never link.
    for body in [&b"n=P1%5Ftoken-a"[..], b"n=P1_token-", b"n=unrelated"] {
        bodies.insert(key(84, 1), RetainedBody::Read(body.to_vec()));
        let document = trace(&events, &edges, &bodies);
        assert_eq!(relations(&document), ["trace_target", "request_initiator"]);
        assert_eq!(document["gaps"][0]["reason"], "no_predecessor");
    }
}

#[test]
fn value_flow_refuses_ambiguity_later_values_and_other_processes() {
    let (mut events, edges) = session(b"same-token", b"same-token");
    let mut bodies = RequestBodies::new();
    bodies.insert(key(84, 1), RetainedBody::Read(b"n=same-token".to_vec()));
    let document = trace(&events, &edges, &bodies);
    assert_eq!(relations(&document), ["trace_target", "request_initiator"]);
    assert_eq!(document["gaps"][0]["reason"], "value_flow_ambiguous");
    assert_eq!(document["coverage"]["correlated_links"], 0);

    // A value settled after the request was started cannot be in it.
    let (mut later, edges) = session(b"late-token", b"other");
    later[3]["sequence_number"] = json!("8");
    later[3]["monotonic_time_ns"] = json!("8");
    bodies.insert(key(84, 1), RetainedBody::Read(b"n=late-token".to_vec()));
    assert_eq!(
        relations(&trace(&later, &edges, &bodies)),
        ["trace_target", "request_initiator"]
    );

    // Another renderer's equal value is not a candidate, so the one left
    // in the request's own process is no longer ambiguous.
    events[3]["process_id"] = json!(43);
    bodies.insert(key(84, 1), RetainedBody::Read(b"n=same-token".to_vec()));
    let document = trace(&events, &edges, &bodies);
    assert_eq!(document["steps"][2]["event"]["process_id"], 42);
    assert_eq!(document["steps"][2]["event"]["sequence_number"], "3");
}

/// The shared invocation cases produce their recorded rows and gaps;
/// `event_index` runs the same cases through the stores.
#[test]
fn shared_invocation_cases_trace_as_recorded() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../assets/origin-trace-invocation-cases.json"
    ))
    .unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let pick = |kind: &str| -> Vec<Value> {
            case[kind]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| fixture[kind][n.as_str().unwrap()].clone())
                .collect()
        };
        let mut bodies = RequestBodies::new();
        for name in case["bodies"].as_array().unwrap() {
            let body = &fixture["bodies"][name.as_str().unwrap()];
            let parts: Vec<&str> = body["event"].as_str().unwrap().split(':').collect();
            bodies.insert(
                (parts[0].into(), parts[1].parse().unwrap(), parts[2].into()),
                RetainedBody::Read(hex::decode(body["hex"].as_str().unwrap()).unwrap()),
            );
        }
        let query = &case["query"];
        let document = build_with_bodies(
            &pick("events"),
            &pick("edges"),
            &[],
            &bodies,
            query["request_id"].as_str().unwrap(),
            query["session_id"].as_str(),
            query["root_process_id"].as_u64().map(|n| n as u32),
            query["root_sequence_number"].as_str(),
            &AtomicBool::new(false),
        )
        .unwrap();
        let steps = document["steps"].as_array().unwrap();
        let column = |field: &str| -> Vec<Value> {
            steps
                .iter()
                .map(|s| match field {
                    "sequence_number" => s["event"]["sequence_number"].clone(),
                    _ => s[field].clone(),
                })
                .collect()
        };
        assert_eq!(
            json!(column("sequence_number")),
            case["step_sequences"],
            "{name}"
        );
        assert_eq!(json!(column("relation")), case["step_relations"], "{name}");
        assert_eq!(
            json!(column("confidence")),
            case["step_confidences"],
            "{name}"
        );
        let reasons: Vec<&Value> = document["gaps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| &g["reason"])
            .collect();
        assert_eq!(json!(reasons), case["gap_reasons"], "{name}");
        assert_eq!(document["coverage"], case["coverage"], "{name}");
        if let Some(values) = case["step_values"].as_array() {
            for (expected, step) in values.iter().zip(steps) {
                if !expected.is_null() {
                    assert_eq!(&step["value"], expected, "{name}");
                }
            }
        }
    }
}

/// The request-body capture contract's pairing: a `request_body` child
/// record of the request and its own sensitive artifact, verified bytes.
#[test]
fn an_unread_body_is_a_named_gap_not_a_silent_miss() {
    let (events, edges) = session(b"P1_token-a", b"P1_token-b");
    let mut bodies = RequestBodies::new();
    bodies.insert(
        key(84, 1),
        RetainedBody::Unread("Artifact content hash is invalid".into()),
    );
    let document = trace(&events, &edges, &bodies);
    let gaps = document["gaps"].as_array().unwrap();
    assert_eq!(gaps.len(), 1, "{document}");
    assert_eq!(gaps[0]["reason"], "value_flow_unsearched");
    assert!(
        gaps[0]["detail"]
            .as_str()
            .unwrap()
            .contains("hash is invalid"),
        "{}",
        gaps[0]["detail"]
    );
    assert!(
        document["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|step| step["relation"] != "invocation_value_flow")
    );
}

#[test]
fn retained_bodies_need_the_exact_record_and_verified_artifact() {
    use sha2::{Digest, Sha256};
    let root = tempfile::tempdir().unwrap();
    let body = b"n=P1_token-a".to_vec();
    let hash = hex::encode(Sha256::digest(&body));
    std::fs::create_dir_all(root.path().join("blobs")).unwrap();
    std::fs::write(root.path().join(format!("blobs/{hash}.bin")), &body).unwrap();
    let mut record = network("request_body", 2, 84, 900, (42, 9));
    record["artifact_id"] = json!("31");
    record["parent_event_id"] = json!("1");
    let artifact = json!({"artifact_id":"31","session_id":"9","kind":"request_body",
        "capture_origin":"network_request","creator_event_id":"2","byte_size":body.len(),
        "sha256":hash,"content_path":format!("blobs/{hash}.bin")});
    let bodies = retained_request_bodies(
        &[record.clone()],
        std::slice::from_ref(&artifact),
        "900",
        root.path(),
    );
    assert_eq!(
        bodies.get(&key(84, 1)),
        Some(&RetainedBody::Read(body.clone()))
    );
    assert!(
        retained_request_bodies(
            &[record.clone()],
            std::slice::from_ref(&artifact),
            "901",
            root.path()
        )
        .is_empty()
    );
    // A body whose bytes fail verification exists but cannot be searched:
    // it is kept as unread, and the trace reports the gap.
    let mut forged = artifact.clone();
    forged["sha256"] = json!("00".repeat(32));
    match retained_request_bodies(&[record.clone()], &[forged], "900", root.path()).get(&key(84, 1))
    {
        Some(RetainedBody::Unread(reason)) => assert!(reason.contains("hash"), "{reason}"),
        other => panic!("a forged body is unread: {other:?}"),
    }
    for (field, value) in [
        ("creator_event_id", json!("3")),
        ("kind", json!("response_body")),
        ("capture_origin", json!("unknown")),
    ] {
        let mut wrong = artifact.clone();
        wrong[field] = value;
        assert!(
            retained_request_bodies(&[record.clone()], &[wrong], "900", root.path()).is_empty(),
            "{field}"
        );
    }
    // Two artifacts claiming the same record are ambiguous: no body.
    assert!(
        retained_request_bodies(&[record], &[artifact.clone(), artifact], "900", root.path())
            .is_empty()
    );
}

#[test]
fn digest_free_settles_never_link() {
    let (mut events, edges) = session(b"token-a", b"token-b");
    events[3] = renderer(4, "js_invocation_settle", &settle_payload(5, None), 0);
    let mut bodies = RequestBodies::new();
    bodies.insert(key(84, 1), RetainedBody::Read(b"n=token-a".to_vec()));
    assert_eq!(
        relations(&trace(&events, &edges, &bodies)),
        ["trace_target", "request_initiator"]
    );
}

#[test]
fn wasm_overflow_identity_is_text_and_malformed_bytes_are_rejected() {
    let mut bytes = [0u8; 32];
    bytes[0] = 1;
    bytes[2] = 32;
    bytes[4] = 1;
    bytes[8..12].copy_from_slice(&9u32.to_le_bytes());
    bytes[12..16].copy_from_slice(&47u32.to_le_bytes());
    bytes[16..20].copy_from_slice(&1000u32.to_le_bytes());
    bytes[20..24].copy_from_slice(&2u32.to_le_bytes());
    let mut event = network("wasm_dispatch_overflow", 3, 7, 0, (0, 0));
    event["category"] = json!("vm");
    event["payload_size"] = json!(32);
    event["payload"] = json!(hex::encode(bytes));
    let built = step(&event, "request_lifecycle", "observed").unwrap();
    assert_eq!(
        built["value"],
        "Wasm br_table overflow identity: function 9, byte 47, selector 1000, arms 2, ring 0. Not a full observation."
    );
    bytes[6] = 31;
    event["payload"] = json!(hex::encode(bytes));
    assert!(
        step(&event, "request_lifecycle", "observed").unwrap()["value"]
            .as_str()
            .unwrap()
            .contains("ring 31")
    );
    bytes[6] = 32;
    event["payload"] = json!(hex::encode(bytes));
    assert!(step(&event, "request_lifecycle", "observed").is_err());
    bytes[6] = 0;
    // The offset bound is V8's largest module, as for a full observation,
    // not the 16 Mi of an index.
    for (offset, valid) in [
        (7, false),
        (16_777_215, true),
        (16_777_216, true),
        (WASM_MODULE_OFFSET_LIMIT - 1, true),
        (WASM_MODULE_OFFSET_LIMIT, false),
    ] {
        bytes[12..16].copy_from_slice(&offset.to_le_bytes());
        event["payload"] = json!(hex::encode(bytes));
        assert_eq!(
            step(&event, "request_lifecycle", "observed").is_ok(),
            valid,
            "offset {offset}"
        );
    }
    bytes[12..16].copy_from_slice(&47u32.to_le_bytes());
    event["payload"] = json!(hex::encode(bytes));
    event["artifact_id"] = json!("1");
    assert!(step(&event, "request_lifecycle", "observed").is_err());
    event["artifact_id"] = json!("0");
    event["parent_event_id"] = json!("4");
    assert!(step(&event, "request_lifecycle", "observed").is_err());
    event["parent_event_id"] = json!("0");
    bytes[4] = 9;
    event["payload"] = json!(hex::encode(bytes));
    assert!(step(&event, "request_lifecycle", "observed").is_err());
    let mut omitted = [0u8; 32];
    omitted[0] = 1;
    omitted[2] = 32;
    omitted[4] = 2;
    omitted[24..28].copy_from_slice(&3u32.to_le_bytes());
    event["payload"] = json!(hex::encode(omitted));
    assert_eq!(
        step(&event, "request_lifecycle", "observed").unwrap()["value"],
        "Wasm br_table overflow omitted 3 identities past the ring. Not a full observation."
    );
    omitted[8] = 1;
    event["payload"] = json!(hex::encode(omitted));
    assert!(step(&event, "request_lifecycle", "observed").is_err());
    let mut indirect = [0u8; 40];
    indirect[0] = 1;
    indirect[2] = 40;
    indirect[4] = 1;
    indirect[6] = 2;
    indirect[8..12].copy_from_slice(&4u32.to_le_bytes());
    indirect[12..16].copy_from_slice(&11u32.to_le_bytes());
    indirect[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
    indirect[24..28].copy_from_slice(&2u32.to_le_bytes());
    event["type"] = json!("wasm_indirect_overflow");
    event["payload_size"] = json!(40);
    event["payload"] = json!(hex::encode(indirect));
    assert_eq!(
        step(&event, "request_lifecycle", "observed").unwrap()["value"],
        "Wasm call_indirect overflow identity: caller 4, byte 11, table 0, slot 4294967295, resolution out-of-bounds, ring 2. Not a full observation."
    );
    for (offset, valid) in [
        (7, false),
        (16_777_215, true),
        (16_777_216, true),
        (WASM_MODULE_OFFSET_LIMIT - 1, true),
        (WASM_MODULE_OFFSET_LIMIT, false),
    ] {
        indirect[12..16].copy_from_slice(&offset.to_le_bytes());
        event["payload"] = json!(hex::encode(indirect));
        assert_eq!(
            step(&event, "request_lifecycle", "observed").is_ok(),
            valid,
            "offset {offset}"
        );
    }
    indirect[12..16].copy_from_slice(&11u32.to_le_bytes());
    indirect[24] = 5;
    event["payload"] = json!(hex::encode(indirect));
    assert!(step(&event, "request_lifecycle", "observed").is_err());
}
