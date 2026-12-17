use super::*;

/// A payload as the overlay's encoder writes it, version 3, for a compile that
/// succeeded: a fetched script with retention queued.
pub(crate) fn payload(digest: u8) -> [u8; 128] {
    let mut p = [0u8; 128];
    p[0] = 3;
    p[2] = 128;
    p[4] = 1; // script
    p[5] = 1; // queued
    p[7] = 1; // fetched
    p[8..12].copy_from_slice(&7u32.to_le_bytes());
    p[12..16].copy_from_slice(&2u32.to_le_bytes());
    p[16..20].copy_from_slice(&5u32.to_le_bytes());
    p[24..32].copy_from_slice(&99u64.to_le_bytes());
    p[32..40].copy_from_slice(&40u64.to_le_bytes());
    p[40..72].fill(digest);
    p[76..80].copy_from_slice(&0u32.to_le_bytes());
    p[80..88].copy_from_slice(&1234u64.to_le_bytes());
    p
}

/// A stored `script_compiled` event around `payload`.
pub(crate) fn event(sequence: u64, payload: &[u8; 128]) -> Value {
    json!({"protocol_version":3,"session_id":"9","sequence_number":sequence.to_string(),
        "monotonic_time_ns":sequence.to_string(),"process_id":4,"thread_id":5,"tab_id":0,
        "navigation_id":"0","frame_id":"6","artifact_id":"0","parent_event_id":"0",
        "request_id":"0","browser_context_id_high":"0","browser_context_id_low":"0",
        "encoded_data_length":"0","decoded_body_length":"0","status_code":0,"error_code":0,
        "resource_type":0,"flags":0,"initiator_request_id":0,"initiator_process_id":0,
        "category":"artifact","type":TYPE,"payload_size":128,"payload_encoding":"hex",
        "payload_truncated":false,"payload":hex::encode(payload)})
}

/// A compile that produced no script: no ID, an outcome, and text that is
/// still hashed.
fn failure(outcome: u8) -> [u8; 128] {
    let mut p = payload(3);
    p[6] = outcome;
    p[8..12].fill(0);
    p[7] = 2; // inline
    p[80..88].fill(0);
    p
}

#[test]
fn a_compiled_script_names_its_origin_request_and_world() {
    let mut p = payload(0xab);
    p[76..80].copy_from_slice(&3u32.to_le_bytes());
    let decoded = decode(&event(1, &p)).unwrap();
    assert_eq!(decoded.version, 3);
    let json = decoded.json();
    assert_eq!(json["kind"], "script");
    assert_eq!(json["outcome"], "compiled");
    assert_eq!(json["origin"], "fetched");
    assert_eq!(json["retention"], "queued");
    assert_eq!(json["script_id"], "7");
    assert_eq!(json["world_id"], 3);
    assert_eq!(json["fetch_request_id"], "1234");
    assert_eq!(json["sha256"], "ab".repeat(32));
    assert_eq!(json["handler_attribute"], Value::Null);
    assert_eq!(json["creator_script_id"], Value::Null);
    assert!(decoded.text_claimed());
}

#[test]
fn a_failed_compile_has_no_script_and_keeps_its_text_digest() {
    for (outcome, name) in [(1, "syntax_error"), (2, "blocked"), (3, "failed")] {
        let decoded = decode(&event(1, &failure(outcome))).unwrap();
        let json = decoded.json();
        assert_eq!(json["outcome"], name);
        assert_eq!(json["script_id"], Value::Null);
        assert_eq!(json["origin"], "inline");
    }
    // A script ID with a failure, or none with a success, is not a record.
    let mut with_id = failure(1);
    with_id[8..12].copy_from_slice(&1u32.to_le_bytes());
    assert!(decode(&event(1, &with_id)).is_none());
    let mut without_id = payload(3);
    without_id[8..12].fill(0);
    assert!(decode(&event(1, &without_id)).is_none());
    // A refused eval of a non-string has no text: retention unavailable.
    let mut textless = failure(2);
    textless[4] = 4;
    textless[7] = 0;
    textless[5] = 7;
    textless[32..40].fill(0);
    textless[40..72].fill(0);
    let decoded = decode(&event(1, &textless)).unwrap();
    assert_eq!(decoded.json()["sha256"], Value::Null);
    assert!(!decoded.text_claimed());
}

#[test]
fn a_handler_names_its_attribute_and_scope() {
    let mut p = payload(5);
    p[4] = 3; // function
    p[7] = 4; // handler attribute
    p[80..88].fill(0);
    p[88..92].copy_from_slice(&0b01010u32.to_le_bytes());
    p[100..107].copy_from_slice(b"onclick");
    let json = decode(&event(1, &p)).unwrap().json();
    assert_eq!(json["handler_attribute"], "onclick");
    assert_eq!(
        json["flags"],
        json!(["handler_element_scope", "handler_svg_event_alias"])
    );
    // A name with no handler origin, a handler with no name, and handler
    // flags on a script are all malformed.
    let mut named_script = payload(5);
    named_script[100..103].copy_from_slice(b"onx");
    assert!(decode(&event(1, &named_script)).is_none());
    let mut unnamed = p;
    unnamed[100..128].fill(0);
    assert!(decode(&event(1, &unnamed)).is_none());
    let mut flagged = payload(5);
    flagged[88..92].copy_from_slice(&2u32.to_le_bytes());
    assert!(decode(&event(1, &flagged)).is_none());
    // A name followed by stray bytes is not NUL padded.
    let mut stray = p;
    stray[108] = b'x';
    assert!(decode(&event(1, &stray)).is_none());
}

#[test]
fn lone_surrogates_are_flagged_with_their_count_and_first_index() {
    let mut p = payload(6);
    p[88..92].copy_from_slice(&1u32.to_le_bytes());
    p[92..96].copy_from_slice(&2u32.to_le_bytes());
    p[96..100].copy_from_slice(&9u32.to_le_bytes());
    let json = decode(&event(1, &p)).unwrap().json();
    assert_eq!(json["flags"], json!(["lone_surrogates"]));
    assert_eq!(json["lone_surrogates"]["count"], "2");
    assert_eq!(json["lone_surrogates"]["first_index"], 9);
    // A count without the flag, and the flag without a count, disagree.
    let mut count_only = payload(6);
    count_only[92..96].copy_from_slice(&2u32.to_le_bytes());
    assert!(decode(&event(1, &count_only)).is_none());
    let mut flag_only = payload(6);
    flag_only[88..92].copy_from_slice(&1u32.to_le_bytes());
    assert!(decode(&event(1, &flag_only)).is_none());
}

#[test]
fn a_version_two_record_reads_without_outcome_or_origin() {
    let mut p = payload(7);
    p[0] = 2;
    p[7] = 0;
    p[76..128].fill(0);
    let decoded = decode(&event(1, &p)).unwrap();
    assert_eq!(decoded.version, 2);
    let json = decoded.json();
    assert_eq!(json["outcome"], Value::Null);
    assert_eq!(json["origin"], Value::Null);
    assert_eq!(json["world_id"], Value::Null);
    assert_eq!(json["fetch_request_id"], Value::Null);
    // Version 2 never had an outcome, an origin or the tail.
    let mut with_outcome = p;
    with_outcome[6] = 1;
    assert!(decode(&event(1, &with_outcome)).is_none());
    let mut with_tail = p;
    with_tail[80] = 1;
    assert!(decode(&event(1, &with_tail)).is_none());
    // Version 1 names a source budget and a size limit the later ones retired.
    let mut budget = p;
    budget[0] = 1;
    budget[5] = 5;
    assert_eq!(
        decode(&event(1, &budget)).unwrap().json()["retention"],
        "source_budget"
    );
    budget[0] = 3;
    assert!(decode(&event(1, &budget)).is_none());
}

#[test]
fn a_record_with_a_wrong_header_or_payload_is_refused() {
    let p = payload(8);
    let mut wrong_type = event(1, &p);
    wrong_type["type"] = json!("module_compiled");
    assert!(decode(&wrong_type).is_none());
    let mut parent = event(1, &p);
    parent["parent_event_id"] = json!("5");
    assert!(decode(&parent).is_none());
    let mut truncated = event(1, &p);
    truncated["payload_truncated"] = json!(true);
    assert!(decode(&truncated).is_none());
    let mut short = event(1, &p);
    short["payload"] = json!(hex::encode(&p[..100]));
    assert!(decode(&short).is_none());
    let mut digest_missing = payload(0);
    digest_missing[40..72].fill(0);
    assert!(decode(&event(1, &digest_missing)).is_none());
    let mut origin_kind = payload(8);
    origin_kind[7] = 5; // javascript: URL takes only scripts
    origin_kind[4] = 2;
    assert!(decode(&event(1, &origin_kind)).is_none());
    let mut request_without_fetch = payload(8);
    request_without_fetch[7] = 2;
    assert!(decode(&event(1, &request_without_fetch)).is_none());
}

#[test]
fn annotate_puts_the_decoded_record_beside_each_valid_payload() {
    let good = event(1, &payload(1));
    let mut bad = event(2, &payload(2));
    bad["payload"] = json!("zz");
    let other = json!({"type": "module_compiled", "category": "wasm"});
    let mut events = vec![good, bad, other];
    annotate(&mut events);
    assert_eq!(events[0]["compiled_script"]["origin"], "fetched");
    assert!(events[1].get("compiled_script").is_none());
    assert!(events[2].get("compiled_script").is_none());
}
