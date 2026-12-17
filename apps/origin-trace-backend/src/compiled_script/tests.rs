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

/// A WebAssembly module's record: kind 6, one of the module origins 7 to 14,
/// and a script ID only when V8 made a module.
fn wasm(outcome: u8, origin: u8) -> [u8; 128] {
    let mut p = payload(9);
    p[4] = 6;
    p[6] = outcome;
    p[7] = origin;
    if outcome != 0 {
        p[8..12].fill(0);
    }
    p[80..88].fill(0);
    p
}

#[test]
fn a_wasm_module_record_names_how_v8_came_by_its_bytes_and_what_it_did() {
    let origins = [
        (7, "webassembly_compile"),
        (8, "webassembly_module"),
        (9, "webassembly_instantiate"),
        (10, "webassembly_streaming"),
        (11, "webassembly_embedder_compile"),
        (12, "webassembly_imported"),
        (13, "webassembly_deserialized"),
        (14, "webassembly_validate"),
    ];
    for (origin, name) in origins {
        let json = decode(&event(1, &wasm(0, origin))).unwrap().json();
        assert_eq!(json["kind"], "wasm_module");
        assert_eq!(json["origin"], name);
        assert_eq!(json["outcome"], "compiled");
        assert_eq!(json["script_id"], "7");
    }
    // Bytes V8 refused have no script, and name the refusal: for a module the
    // first outcome is "invalid", not a syntax error.
    for (outcome, name) in [
        (1, "invalid"),
        (2, "blocked"),
        (3, "failed"),
        (4, "validated"),
    ] {
        let decoded = decode(&event(1, &wasm(outcome, 7))).unwrap();
        let json = decoded.json();
        assert_eq!(json["outcome"], name);
        assert_eq!(json["script_id"], Value::Null);
        assert_eq!(json["sha256"], "09".repeat(32));
    }
    // An error text goes with a refusal that has one, and nothing else.
    let mut with_error = wasm(1, 10);
    with_error[88..92].copy_from_slice(&(1u32 << 6).to_le_bytes());
    let json = decode(&event(1, &with_error)).unwrap().json();
    assert_eq!(json["flags"], json!(["error_text"]));
    for outcome in [0, 4] {
        let mut p = wasm(outcome, 7);
        p[88..92].copy_from_slice(&(1u32 << 6).to_le_bytes());
        assert!(decode(&event(1, &p)).is_none());
    }
    let mut script_with_error = payload(9);
    script_with_error[88..92].copy_from_slice(&(1u32 << 6).to_le_bytes());
    assert!(decode(&event(1, &script_with_error)).is_none());
}

#[test]
fn a_module_origin_pairs_with_a_module_and_nothing_else() {
    // A script with a module's origin, and a module with a script's origin or
    // none, are all malformed.
    let mut script = payload(9);
    script[7] = 8;
    assert!(decode(&event(1, &script)).is_none());
    assert!(decode(&event(1, &wasm(0, 1))).is_none());
    assert!(decode(&event(1, &wasm(0, 0))).is_none());
    assert!(decode(&event(1, &wasm(0, 15))).is_none());
    // Only a module has the outcome "validated", and only a module has no
    // lone surrogates to flag.
    let mut validated_script = failure(1);
    validated_script[6] = 4;
    assert!(decode(&event(1, &validated_script)).is_none());
    let mut lone = wasm(0, 7);
    lone[88..92].copy_from_slice(&1u32.to_le_bytes());
    lone[92..96].copy_from_slice(&1u32.to_le_bytes());
    assert!(decode(&event(1, &lone)).is_none());
    // A module has no version 1 or 2 form.
    let mut old = wasm(0, 7);
    old[0] = 2;
    old[7] = 0;
    old[76..128].fill(0);
    assert!(decode(&event(1, &old)).is_none());
}

#[test]
fn surrogate_and_world_fields_have_to_fit_the_record() {
    // The surrogates are three bytes each: the first index plus three times
    // the count has to fit inside the text (40 bytes here).
    let lone = |count: u32, first: u32| {
        let mut p = payload(6);
        p[88..92].copy_from_slice(&1u32.to_le_bytes());
        p[92..96].copy_from_slice(&count.to_le_bytes());
        p[96..100].copy_from_slice(&first.to_le_bytes());
        decode(&event(1, &p))
    };
    assert!(lone(1, 37).is_some());
    assert!(lone(1, 38).is_none());
    assert!(lone(14, 0).is_none());
    assert!(lone(13, 0).is_some());
    assert!(lone(u32::MAX, 0).is_none());
    // A world is a small non-negative number, or unknown.
    let world = |id: u32| {
        let mut p = payload(6);
        p[76..80].copy_from_slice(&id.to_le_bytes());
        decode(&event(1, &p))
    };
    assert!(world(0x7fff_ffff).is_some());
    assert!(world(NO_WORLD).is_some());
    assert!(world(0x8000_0000).is_none());
    assert!(world(0xffff_fffe).is_none());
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

/// A record that says its text was hashed has a length and a digest, both or
/// neither: bytes of length 0 have no digest to name, and a digest names bytes.
#[test]
fn a_hashed_text_has_a_length_and_a_digest() {
    for retention in [1u8, 2, 3, 4, 8] {
        let mut zero_length = payload(7);
        zero_length[5] = retention;
        zero_length[32..40].fill(0);
        assert!(
            decode(&event(1, &zero_length)).is_none(),
            "retention {retention}: a digest of no bytes"
        );
        let mut no_digest = payload(7);
        no_digest[5] = retention;
        no_digest[40..72].fill(0);
        assert!(
            decode(&event(1, &no_digest)).is_none(),
            "retention {retention}: bytes with no digest"
        );
        assert!(decode(&event(1, &payload(7))).is_some());
    }
    // Unavailable is the one retention without a digest, and it keeps none.
    let mut unavailable = payload(7);
    unavailable[5] = 7;
    assert!(decode(&event(1, &unavailable)).is_none());
    unavailable[40..72].fill(0);
    assert!(decode(&event(1, &unavailable)).is_some());
}

/// Only a retention that sent the text, called it a duplicate of one sent, or
/// named the response that carries it says a copy exists to find.
#[test]
fn only_three_retentions_claim_a_copy_of_the_text() {
    for (retention, claims) in [
        (1u8, true),
        (2, true),
        (3, true),
        (4, false),
        (7, false),
        (8, false),
    ] {
        let mut p = payload(7);
        p[5] = retention;
        if retention == 7 {
            p[40..72].fill(0);
        }
        let decoded = decode(&event(1, &p)).unwrap();
        assert_eq!(decoded.text_claimed(), claims, "retention {retention}");
    }
}

/// A text nobody read goes with retention unavailable and no digest, on a
/// script, and nothing else.
#[test]
fn an_unread_text_is_unavailable_with_no_digest_and_belongs_to_a_script() {
    let mut p = payload(7);
    p[5] = 7;
    p[40..72].fill(0);
    p[88..92].copy_from_slice(&(1u32 << 7).to_le_bytes());
    let decoded = decode(&event(1, &p)).unwrap();
    assert_eq!(decoded.json()["flags"], json!(["text_not_read"]));
    assert!(!decoded.text_claimed());
    for retention in [1u8, 2, 3, 4, 8] {
        let mut other = p;
        other[5] = retention;
        other[40..72].fill(7);
        assert!(decode(&event(1, &other)).is_none(), "retention {retention}");
    }
    let mut module = wasm(0, 7);
    module[5] = 7;
    module[40..72].fill(0);
    module[88..92].copy_from_slice(&(1u32 << 7).to_le_bytes());
    assert!(decode(&event(1, &module)).is_none());
}
