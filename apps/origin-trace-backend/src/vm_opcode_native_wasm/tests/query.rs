//! Event-query decoding of native Wasm dispatch, call_indirect and overflow
//! payloads without a module, including malformed payload rejection.
use super::*;
use crate::vm_opcode::annotate_wasm_observations;

#[test]
fn query_overflow_decodes_identities_and_rejects_an_artifact_id() {
    let mut bytes = [0u8; 32];
    bytes[0] = 1;
    bytes[2] = 32;
    bytes[4] = 1;
    bytes[6] = 3;
    bytes[8..12].copy_from_slice(&9u32.to_le_bytes());
    bytes[12..16].copy_from_slice(&47u32.to_le_bytes());
    bytes[16..20].copy_from_slice(&1000u32.to_le_bytes());
    bytes[20..24].copy_from_slice(&2u32.to_le_bytes());
    let mut event = event(0);
    event["type"] = json!("wasm_dispatch_overflow");
    event["artifact_id"] = json!("0");
    event["payload_size"] = json!(32);
    event["payload"] = json!(hex::encode(bytes));
    assert_eq!(
        query_overflow(&event),
        Some(
            json!({"status":"decoded","kind":"identity","ring_index":3,"function_index":9,
            "module_byte_offset":47,"selector":1000,"arm_count":2})
        )
    );
    event["artifact_id"] = json!("1");
    assert!(query_overflow(&event).is_none());
    let mut events = vec![event];
    events[0]["artifact_id"] = json!("0");
    annotate_wasm_observations(&mut events);
    assert_eq!(events[0]["wasm_overflow"]["kind"], "identity");
    assert!(events[0].get("wasm_observation").is_none());
    events[0]["artifact_id"] = json!("1");
    annotate_wasm_observations(&mut events);
    assert_eq!(events[0]["wasm_overflow"], json!({"status":"invalid"}));
    let mut omitted = [0u8; 32];
    omitted[0] = 1;
    omitted[2] = 32;
    omitted[4] = 2;
    omitted[24..28].copy_from_slice(&4u32.to_le_bytes());
    events[0]["artifact_id"] = json!("0");
    events[0]["payload"] = json!(hex::encode(omitted));
    assert_eq!(
        query_overflow(&events[0]),
        Some(json!({"status":"decoded","kind":"omitted","omitted_count":4}))
    );
    let mut indirect = [0u8; 40];
    indirect[0] = 1;
    indirect[2] = 40;
    indirect[4] = 1;
    indirect[6] = 1;
    indirect[8..12].copy_from_slice(&4u32.to_le_bytes());
    indirect[12..16].copy_from_slice(&10u32.to_le_bytes());
    indirect[20..24].copy_from_slice(&5u32.to_le_bytes());
    indirect[24..28].copy_from_slice(&1u32.to_le_bytes());
    events[0]["type"] = json!("wasm_indirect_overflow");
    events[0]["payload_size"] = json!(40);
    events[0]["payload"] = json!(hex::encode(indirect));
    assert_eq!(
        query_overflow(&events[0]),
        Some(
            json!({"status":"decoded","kind":"identity","ring_index":1,"function_index":4,
            "module_byte_offset":10,"table_index":0,"slot":5,"resolution":"null"})
        )
    );
    // An identity's offset has a full observation's bound, V8's largest
    // module, not the 16 Mi of an index.
    let mut dispatch = events[0].clone();
    dispatch["type"] = json!("wasm_dispatch_overflow");
    dispatch["payload_size"] = json!(32);
    for (offset, valid) in [
        (7, false),
        (16_777_215, true),
        (16_777_216, true),
        (OFFSET_LIMIT - 1, true),
        (OFFSET_LIMIT, false),
    ] {
        indirect[12..16].copy_from_slice(&offset.to_le_bytes());
        events[0]["payload"] = json!(hex::encode(indirect));
        assert_eq!(query_overflow(&events[0]).is_some(), valid, "{offset}");
        bytes[12..16].copy_from_slice(&offset.to_le_bytes());
        dispatch["payload"] = json!(hex::encode(bytes));
        assert_eq!(query_overflow(&dispatch).is_some(), valid, "{offset}");
    }
    indirect[12..16].copy_from_slice(&10u32.to_le_bytes());
    events[0]["payload"] = json!(hex::encode(indirect));
    events[0]["parent_event_id"] = json!("9");
    assert!(query_overflow(&events[0]).is_none());
}
fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn versioned(version: u8, state_at: usize, state: u8, id: u32) -> [u8; 128] {
    let mut bytes = [0u8; 128];
    bytes[0] = version;
    bytes[2] = 128;
    bytes[state_at] = state;
    put_u32(&mut bytes, state_at + 4, id);
    bytes
}
fn dispatch_bytes(version: u8, state: u8, id: u32) -> [u8; 128] {
    let mut bytes = versioned(version, 24, state, id);
    put_u32(&mut bytes, 4, 7);
    put_u32(&mut bytes, 8, 40);
    put_u32(&mut bytes, 12, u32::MAX);
    put_u32(&mut bytes, 16, 3);
    put_u32(&mut bytes, 20, 4);
    bytes
}
fn indirect_bytes(resolution: u32, callee: u32, state: u8, id: u32) -> [u8; 128] {
    let mut bytes = versioned(2, 32, state, id);
    put_u32(&mut bytes, 4, 1);
    put_u32(&mut bytes, 8, 80);
    put_u32(&mut bytes, 12, 2);
    put_u32(&mut bytes, 16, 6);
    put_u32(&mut bytes, 20, callee);
    put_u32(&mut bytes, 24, resolution);
    put_u32(&mut bytes, 28, 2);
    bytes
}
fn payload_event(kind: &str, bytes: &[u8]) -> Value {
    let mut record = event(0);
    record["type"] = json!(kind);
    record["payload"] = json!(hex::encode(bytes));
    record["payload_size"] = json!(bytes.len());
    record
}
#[test]
fn query_observation_decodes_without_a_module_and_names_resolution() {
    // No Module::parse and no workspace: the payload is the only input.
    let row = query_observation(&payload_event(
        "wasm_dispatch_observation",
        &dispatch_bytes(2, 2, 11),
    ))
    .unwrap();
    assert_eq!(
        row,
        json!({"status":"decoded","function_index":7,"module_byte_offset":40,"selector":u32::MAX,
            "table_count":3,"sample_index":4,"js_invocation_state":2,"js_invocation_id":11})
    );
    let older = query_observation(&payload_event(
        "wasm_dispatch_observation",
        &dispatch_bytes(1, 0, 0),
    ))
    .unwrap();
    assert_eq!(older["js_invocation_state"], 0);
    assert_eq!(older["js_invocation_id"], 0);
    assert!(older.get("direct_caller").is_none());
    let walked = query_observation(&payload_event(
        "wasm_dispatch_observation",
        &dispatch_bytes(3, 0, 0),
    ))
    .unwrap();
    assert_eq!(
        walked["direct_caller"],
        json!({"kind":"unknown","function_index":null})
    );
    assert_eq!(walked["function_index"], 7);
    let mut named = dispatch_bytes(3, 0, 0);
    named[32] = 1;
    assert_eq!(
        query_observation(&payload_event("wasm_dispatch_observation", &named)).unwrap()["direct_caller"],
        json!({"kind":"same-instance","function_index":0})
    );
    let stored = event(5);
    let shared = query_observation(&stored).unwrap();
    let workspace = read(&artifact(&stored), &module(), std::slice::from_ref(&stored));
    for key in [
        "function_index",
        "module_byte_offset",
        "selector",
        "table_count",
        "sample_index",
    ] {
        assert_eq!(shared[key], workspace.rows[0][key], "{key}");
    }
    let names = ["resolved", "null", "out-of-bounds", "foreign", "unresolved"];
    for (value, name) in names.iter().enumerate() {
        let callee = u32::from(value == 0);
        let row = query_observation(&payload_event(
            "wasm_indirect_observation",
            &indirect_bytes(value as u32, callee, 1, 0),
        ))
        .unwrap();
        assert_eq!(row["resolution"], *name);
        assert!(row["resolution"].is_string(), "{name}");
        assert_eq!(row["callee_function_index"], callee);
        assert_eq!(row["table_index"], 2);
        assert_eq!(row["slot"], 6);
        assert_eq!(row["function_index"], 1);
        assert_eq!(row["module_byte_offset"], 80);
        assert_eq!(row["sample_index"], 2);
        assert_eq!(row["js_invocation_state"], 1);
        assert_eq!(row["js_invocation_id"], 0);
        assert!(row.get("selector").is_none());
    }
    let indirect = indirect_event(1, 2, 0);
    let named = query_observation(&indirect).unwrap();
    let rows = collect_indirect(
        &artifact(&indirect),
        Module::parse(&wat::parse_str(INDIRECT_MODULE).unwrap()).as_mut(),
        std::slice::from_ref(&indirect),
    );
    assert_eq!(named["resolution"], rows.rows[0]["resolution"]);
    assert_eq!(named["resolution"], "out-of-bounds");
    assert_eq!(named["slot"], rows.rows[0]["slot"]);
    assert_eq!(named["callee_function_index"], 0);
    // Legal extremes stay the stored integers. Nothing here is clamped
    // into a default arm, a guest sample, or a caller.
    let mut edge = dispatch_bytes(2, 1, 0);
    put_u32(&mut edge, 4, LIMIT - 1);
    put_u32(&mut edge, 8, 8);
    put_u32(&mut edge, 16, LIMIT - 1);
    put_u32(&mut edge, 20, LAST_SAMPLE_INDEX);
    let row = query_observation(&payload_event("wasm_dispatch_observation", &edge)).unwrap();
    assert_eq!(
        row,
        json!({"status":"decoded","function_index":LIMIT - 1,"module_byte_offset":8,
            "selector":u32::MAX,"table_count":LIMIT - 1,"sample_index":LAST_SAMPLE_INDEX,
            "js_invocation_state":1,"js_invocation_id":0})
    );
    // Wasm artifacts have no size limit, so an offset is valid up to
    // V8's largest module.
    let mut far = dispatch_bytes(2, 0, 0);
    put_u32(&mut far, 8, OFFSET_LIMIT - 1);
    assert_eq!(
        query_observation(&payload_event("wasm_dispatch_observation", &far)).unwrap()["module_byte_offset"],
        OFFSET_LIMIT - 1
    );
    let mut indirect_edge = indirect_bytes(0, LIMIT - 1, 0, 0);
    put_u32(&mut indirect_edge, 12, LIMIT - 1);
    put_u32(&mut indirect_edge, 16, u32::MAX);
    let row =
        query_observation(&payload_event("wasm_indirect_observation", &indirect_edge)).unwrap();
    assert_eq!(row["resolution"], "resolved");
    assert_eq!(row["table_index"], LIMIT - 1);
    assert_eq!(row["slot"], u32::MAX);
    assert_eq!(row["callee_function_index"], LIMIT - 1);
    assert!(row.get("instruction").is_none());
    // Callee 0 with resolution resolved is the stored function index 0.
    let row = query_observation(&payload_event(
        "wasm_indirect_observation",
        &indirect_bytes(0, 0, 0, 0),
    ))
    .unwrap();
    assert_eq!(row["resolution"], "resolved");
    assert_eq!(row["callee_function_index"], 0);
    let mut older_indirect = indirect_bytes(4, 0, 0, 0);
    older_indirect[0] = 1;
    let row =
        query_observation(&payload_event("wasm_indirect_observation", &older_indirect)).unwrap();
    assert_eq!(row["resolution"], "unresolved");
    assert_eq!(row["callee_function_index"], 0);
    assert_eq!(row["js_invocation_state"], 0);
    assert_eq!(row["js_invocation_id"], 0);
}
fn assert_rejected(kind: &str, bytes: &[u8]) {
    let mut events = vec![payload_event(kind, bytes)];
    let payload = events[0]["payload"].clone();
    assert!(
        query_observation(&events[0]).is_none(),
        "{kind} {}",
        hex::encode(bytes)
    );
    annotate_wasm_observations(&mut events);
    let observation = &events[0]["wasm_observation"];
    assert_eq!(observation, &json!({"status": "invalid"}), "{kind}");
    assert_eq!(observation.as_object().unwrap().len(), 1, "{kind}");
    assert_eq!(events[0]["payload"], payload);
}
/// A decoded observation past 16 MiB in its module matches the OpenAPI shape
/// get_events returns; 1 GiB, V8's largest module, is refused before decode.
#[test]
fn query_observation_offsets_past_16_mib_match_the_openapi_shape() {
    let spec: Value =
        serde_json::from_str(include_str!("../../../../../protocol/openapi.json")).unwrap();
    let validator = jsonschema::validator_for(
        &json!({"$ref":"#/components/schemas/WasmObservationDecode","components":spec["components"]}),
    )
    .unwrap();
    for (offset, valid) in [
        (16_777_215, true),
        (16_777_216, true),
        (OFFSET_LIMIT - 1, true),
        (OFFSET_LIMIT, false),
    ] {
        let mut dispatch = dispatch_bytes(2, 2, 11);
        put_u32(&mut dispatch, 8, offset);
        let mut indirect = indirect_bytes(0, 3, 1, 0);
        put_u32(&mut indirect, 8, offset);
        for event in [
            payload_event("wasm_dispatch_observation", &dispatch),
            payload_event("wasm_indirect_observation", &indirect),
        ] {
            let row = query_observation(&event);
            assert_eq!(row.is_some(), valid, "{offset}");
            if let Some(row) = row {
                assert_eq!(row["module_byte_offset"], offset);
                let errors = validator
                    .iter_errors(&row)
                    .map(|error| error.to_string())
                    .collect::<Vec<_>>();
                assert!(errors.is_empty(), "{offset}: {errors:?}");
            }
        }
    }
}
#[test]
fn query_observation_rejects_malformed_payloads_without_partial_fields() {
    let mut rejected: Vec<(&str, Vec<u8>)> = Vec::new();
    // Version 3 with kind 0 and index 0 is an observed unknown caller.
    // A guessed index, another kind, or a reserved byte is not that caller.
    let mut guessed = dispatch_bytes(3, 0, 0);
    put_u32(&mut guessed, 36, 9);
    rejected.push(("wasm_dispatch_observation", guessed.to_vec()));
    let mut other_kind = dispatch_bytes(3, 0, 0);
    other_kind[32] = 2;
    rejected.push(("wasm_dispatch_observation", other_kind.to_vec()));
    let mut caller_reserved = dispatch_bytes(3, 0, 0);
    caller_reserved[33] = 1;
    rejected.push(("wasm_dispatch_observation", caller_reserved.to_vec()));
    let mut huge_caller = dispatch_bytes(3, 0, 0);
    huge_caller[32] = 1;
    put_u32(&mut huge_caller, 36, LIMIT);
    rejected.push(("wasm_dispatch_observation", huge_caller.to_vec()));
    rejected.push((
        "wasm_dispatch_observation",
        dispatch_bytes(0, 0, 0).to_vec(),
    ));
    let mut high = dispatch_bytes(2, 0, 0);
    high[1] = 1;
    rejected.push(("wasm_dispatch_observation", high.to_vec()));
    rejected.push((
        "wasm_dispatch_observation",
        dispatch_bytes(1, 2, 9).to_vec(),
    ));
    let mut reserved = dispatch_bytes(2, 2, 11);
    reserved[32] = 1;
    rejected.push(("wasm_dispatch_observation", reserved.to_vec()));
    let mut padding = dispatch_bytes(2, 2, 11);
    padding[25] = 1;
    rejected.push(("wasm_dispatch_observation", padding.to_vec()));
    let mut offset = dispatch_bytes(2, 0, 0);
    put_u32(&mut offset, 8, 7);
    rejected.push(("wasm_dispatch_observation", offset.to_vec()));
    let mut far = dispatch_bytes(2, 0, 0);
    put_u32(&mut far, 8, OFFSET_LIMIT);
    rejected.push(("wasm_dispatch_observation", far.to_vec()));
    let mut function = dispatch_bytes(2, 0, 0);
    put_u32(&mut function, 4, LIMIT);
    rejected.push(("wasm_dispatch_observation", function.to_vec()));
    let mut count = dispatch_bytes(2, 0, 0);
    put_u32(&mut count, 16, LIMIT);
    rejected.push(("wasm_dispatch_observation", count.to_vec()));
    let mut sample = dispatch_bytes(2, 0, 0);
    put_u32(&mut sample, 20, u32::MAX);
    rejected.push(("wasm_dispatch_observation", sample.to_vec()));
    rejected.push((
        "wasm_dispatch_observation",
        dispatch_bytes(2, 2, 0).to_vec(),
    ));
    rejected.push((
        "wasm_dispatch_observation",
        dispatch_bytes(2, 3, 1).to_vec(),
    ));
    let mut indirect_v3 = indirect_bytes(0, 1, 0, 0);
    indirect_v3[0] = 3;
    rejected.push(("wasm_indirect_observation", indirect_v3.to_vec()));
    rejected.push((
        "wasm_indirect_observation",
        indirect_bytes(5, 0, 0, 0).to_vec(),
    ));
    rejected.push((
        "wasm_indirect_observation",
        indirect_bytes(1, 4, 0, 0).to_vec(),
    ));
    let mut table = indirect_bytes(0, 1, 0, 0);
    put_u32(&mut table, 12, LIMIT);
    rejected.push(("wasm_indirect_observation", table.to_vec()));
    let mut callee = indirect_bytes(0, 1, 0, 0);
    put_u32(&mut callee, 20, LIMIT);
    rejected.push(("wasm_indirect_observation", callee.to_vec()));
    let mut indirect_reserved = indirect_bytes(0, 1, 0, 0);
    indirect_reserved[40] = 1;
    rejected.push(("wasm_indirect_observation", indirect_reserved.to_vec()));
    let mut indirect_pad = indirect_bytes(0, 1, 2, 4);
    indirect_pad[33] = 1;
    rejected.push(("wasm_indirect_observation", indirect_pad.to_vec()));
    let mut version1_context = indirect_bytes(1, 0, 0, 0);
    version1_context[0] = 1;
    version1_context[32] = 1;
    rejected.push(("wasm_indirect_observation", version1_context.to_vec()));
    let mut size = indirect_bytes(0, 1, 0, 0);
    size[2] = 127;
    rejected.push(("wasm_indirect_observation", size.to_vec()));
    let mut size_high = indirect_bytes(0, 1, 0, 0);
    size_high[3] = 1;
    rejected.push(("wasm_indirect_observation", size_high.to_vec()));
    let mut short = dispatch_bytes(2, 0, 0).to_vec();
    short.pop();
    rejected.push(("wasm_dispatch_observation", short));
    for (kind, bytes) in &rejected {
        assert_rejected(kind, bytes);
    }
    let mut events = vec![payload_event("module_compiled", &reserved)];
    annotate_wasm_observations(&mut events);
    assert!(events[0].get("wasm_observation").is_none());
    let good = payload_event("wasm_dispatch_observation", &dispatch_bytes(2, 0, 0));
    for (field, value) in [
        ("protocol_version", json!(2)),
        ("category", json!("wasm")),
        ("flags", json!(1)),
        ("payload_encoding", json!("utf8")),
    ] {
        let mut event = good.clone();
        event[field] = value;
        let payload = event["payload"].clone();
        assert!(query_observation(&event).is_none(), "{field}");
        let mut events = vec![event];
        annotate_wasm_observations(&mut events);
        assert_eq!(
            events[0]["wasm_observation"],
            json!({"status": "invalid"}),
            "{field}"
        );
        assert_eq!(events[0]["wasm_observation"].as_object().unwrap().len(), 1);
        assert_eq!(events[0]["payload"], payload);
    }
    let mut truncated = good.clone();
    truncated["payload_truncated"] = json!(true);
    assert!(query_observation(&truncated).is_none());
    let mut events = vec![truncated];
    annotate_wasm_observations(&mut events);
    assert_eq!(events[0]["wasm_observation"], json!({"status": "invalid"}));
    assert_eq!(events[0]["wasm_observation"].as_object().unwrap().len(), 1);
}
