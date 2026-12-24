//! Cookie lists: hops, provenance and withheld values, and the lists and
//! scripts the core rejects, with the record and payload builders the script
//! tests share.
use super::provenance::IndexedIdentities;
use super::*;
use crate::request_stack;
use std::collections::BTreeSet;

mod scripts;

fn no_index(_process: u64) -> IndexedIdentities {
    (HashMap::new(), true)
}

/// The route's fold over `events`, with the index answering for their
/// script identities as it does once it has folded them, and for the
/// others as `indexed` says; artifacts come from `artifacts`.
#[allow(clippy::too_many_arguments)]
fn provenance(
    events: &[Value],
    drops: &Drops,
    artifacts: &[Value],
    root: &Path,
    session: &str,
    name: &str,
    indexed: &dyn Fn(u64) -> IndexedIdentities,
    credentials: Credentials,
) -> Value {
    let lookup = |ids: &[&str]| {
        Ok(artifacts
            .iter()
            .filter_map(|artifact| {
                let id = artifact["artifact_id"].as_str()?;
                ids.contains(&id).then(|| (id.to_owned(), artifact.clone()))
            })
            .collect())
    };
    let mut fold = Provenance::new(root, session, name, credentials, &lookup);
    for event in events {
        fold.record(event);
    }
    let identities = |process: u64| {
        let (mut table, exhaustive) = indexed(process);
        for event in events.iter().filter(|event| {
            event["type"] == "script_identity"
                && event["session_id"] == session
                && event["process_id"] == process
        }) {
            let payload = hex::decode(event["payload"].as_str().unwrap()).unwrap();
            if let Some((isolate, script, identity)) = request_stack::decode_identity(&payload) {
                table
                    .entry((process as u32, isolate, script))
                    .or_insert(identity);
            }
        }
        (table, exhaustive)
    };
    let select = |wanted: &BTreeSet<String>| {
        Some(
            artifacts
                .iter()
                .filter(|a| a["sha256"].as_str().is_some_and(|sha| wanted.contains(sha)))
                .cloned()
                .collect(),
        )
    };
    fold.finish(drops, RequestsWithoutLists::default(), &identities, &select)
}

fn record(kind: &str, sequence: u64, parent: u64, payload: &[u8], artifact: &str) -> Value {
    json!({"protocol_version":3,"session_id":"7","sequence_number":sequence.to_string(),
        "monotonic_time_ns":sequence.to_string(),"process_id":42,"thread_id":1,"tab_id":0,
        "navigation_id":"0","frame_id":"0","artifact_id":artifact,
        "parent_event_id":parent.to_string(),"request_id":if parent == 0 { "0" } else { "17" },
        "browser_context_id_high":"0","browser_context_id_low":"0","encoded_data_length":"0",
        "decoded_body_length":"0","status_code":0,"error_code":0,"resource_type":0,"flags":0,
        "initiator_request_id":0,"initiator_process_id":0,"payload_truncated":false,
        "category":"network","type":kind,"payload_size":128,"payload_encoding":"hex",
        "payload":hex::encode(payload)})
}

fn entry(out: &mut Vec<u8>, exclusions: u64, flags: u8, strings: [&[u8]; 6]) {
    let mut fixed = [0u8; 64];
    fixed[0..8].copy_from_slice(&exclusions.to_le_bytes());
    fixed[16..24].copy_from_slice(&1_700_000_000_000i64.to_le_bytes());
    fixed[24] = flags;
    if flags & 1 != 0 {
        fixed[25] = 3;
        fixed[26] = 2;
        fixed[27] = 2;
        fixed[28] = 2;
        fixed[32..36].copy_from_slice(&443i32.to_le_bytes());
    } else {
        fixed[16..24].fill(0);
    }
    for (index, string) in strings.iter().enumerate() {
        fixed[36 + 4 * index..40 + 4 * index].copy_from_slice(&(string.len() as u32).to_le_bytes());
    }
    out.extend_from_slice(&fixed);
    for string in strings {
        out.extend_from_slice(string);
    }
}

fn list(sent: bool, cookies: &[(u64, u8, [&[u8]; 6])]) -> Vec<u8> {
    let mut out = b"RBCK".to_vec();
    out.extend_from_slice(&[1, 0, if sent { 1 } else { 2 }, 0]);
    out.extend_from_slice(&(cookies.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    for (exclusions, flags, strings) in cookies {
        entry(&mut out, *exclusions, *flags, *strings);
    }
    out
}

fn list_payload(
    sent: bool,
    state: u8,
    bytes: &[u8],
    count: u32,
    blocked: u32,
    hop: u32,
) -> Vec<u8> {
    let mut out = vec![0u8; 128];
    out[0] = 1;
    out[2] = 128;
    out[4] = if sent { 1 } else { 2 };
    out[5] = state;
    out[8..12].copy_from_slice(&count.to_le_bytes());
    out[12..16].copy_from_slice(&blocked.to_le_bytes());
    out[16..20].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
    out[20..24].copy_from_slice(&hop.to_le_bytes());
    out[32..64].copy_from_slice(&Sha256::digest(bytes));
    out
}

fn script_payload(api: u8, name: &[u8], value: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; 128];
    out[0] = 1;
    out[2] = 128;
    out[4] = api;
    out[5] = 2;
    out[8] = 1;
    out[12..16].copy_from_slice(&(name.len() as u32).to_le_bytes());
    out[16..20].copy_from_slice(&(value.len() as u32).to_le_bytes());
    out[20..24].copy_from_slice(&((name.len() + value.len() + 1) as u32).to_le_bytes());
    out[24] = 1;
    out[28..32].copy_from_slice(&77u32.to_le_bytes());
    out[32..36].copy_from_slice(&1234u32.to_le_bytes());
    out[72..104].copy_from_slice(&Sha256::digest(value));
    out[104..104 + name.len()].copy_from_slice(name);
    out
}

#[test]
fn hops_provenance_and_withheld_values() {
    let root = std::env::temp_dir().join(format!("reb-request-cookies-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("blobs")).unwrap();
    let partition = b"https://top.test";
    let sent = list(
        true,
        &[
            (
                0,
                0x3f,
                [b"_abck", b"token-1", b".echo.test", b"/", partition, b""],
            ),
            (
                32,
                1,
                [b"pref", b"dark", b"echo.test", b"/settings", b"", b""],
            ),
        ],
    );
    let received = list(
        false,
        &[
            (
                256,
                0x07,
                [
                    b"_abck",
                    b"token-0",
                    b"echo.test",
                    b"/",
                    b"",
                    b"_abck=token-0; Secure",
                ],
            ),
            (1 << 23, 0, [b"", b"", b"", b"", b"", b"bad\x01=1"]),
        ],
    );
    let mut artifacts = Vec::new();
    for (id, creator, bytes) in [("8", "12", &sent), ("9", "13", &received)] {
        let hash = hex::encode(Sha256::digest(bytes));
        std::fs::write(root.join(format!("blobs/{hash}.bin")), bytes).unwrap();
        artifacts.push(
            json!({"artifact_id":id,"session_id":"7","kind":"cookie_list",
            "capture_origin":"network_request","creator_event_id":creator,"byte_size":bytes.len(),
            "sha256":hash,"content_path":format!("blobs/{hash}.bin")}),
        );
    }
    let start = json!({"session_id":"7","request_id":"17","category":"network",
        "type":"request_started","process_id":42,"sequence_number":"11","monotonic_time_ns":"11"});
    let mut events = vec![
        start,
        record(
            "script_cookie",
            5,
            0,
            &script_payload(1, b"_abck", b"token-1"),
            "0",
        ),
        record(
            "cookie_list",
            12,
            11,
            &list_payload(true, 1, &sent, 2, 1, 0),
            "8",
        ),
        record(
            "cookie_list",
            13,
            11,
            &list_payload(false, 1, &received, 2, 2, 0),
            "9",
        ),
        record(
            "cookie_list",
            14,
            9,
            &list_payload(true, 3, b"", 0, 0, 0),
            "0",
        ),
        record(
            "cookie_list",
            15,
            11,
            &list_payload(true, 1, &sent, 2, 3, 0),
            "8",
        ),
    ];
    events[1]["frame_id"] = json!("99");
    let result = build(
        &events,
        &Drops::default(),
        &artifacts,
        &root,
        "7",
        "17",
        Credentials::Withheld,
    );
    assert_eq!(result["unattached_records"], 1);
    assert_eq!(result["malformed_records"], json!(["15"]));
    let hop = &result["hops"][0];
    assert_eq!(hop["sent"][0]["artifact"], "verified");
    let first = &hop["sent"][0]["cookies"][0];
    assert_eq!(first["name"], "_abck");
    assert_eq!(first["value_withheld"], true);
    assert_eq!(first["value_bytes"], 7);
    assert_eq!(first["same_site"], "Lax");
    assert_eq!(first["partition_key"]["top_level_site"], "https://top.test");
    assert_eq!(first["partition_key"]["cross_site_ancestor"], true);
    assert_eq!(first["expires_ms"], 1_700_000_000_000i64);
    assert_eq!(
        hop["sent"][0]["cookies"][1]["exclusion_reasons"],
        json!(["samesite_strict"])
    );
    let unparsed = &hop["received"][0]["cookies"][1];
    assert_eq!(unparsed["parsed"], false);
    assert_eq!(
        unparsed["exclusion_reasons"],
        json!(["disallowed_character"])
    );
    assert_eq!(unparsed["line_bytes"], 6);
    assert!(!result.to_string().contains("token-"));
    assert_eq!(result["credential_values"], "withheld");
    // Asked for, values and received lines come back beside their digests.
    let returned = build(
        &events,
        &Drops::default(),
        &artifacts,
        &root,
        "7",
        "17",
        Credentials::Returned,
    );
    assert_eq!(returned["credential_values"], "returned");
    let shown = &returned["hops"][0]["sent"][0]["cookies"][0];
    assert_eq!(shown["value"], "token-1");
    assert_eq!(shown["value_withheld"], Value::Null);
    assert_eq!(shown["value_sha256"], first["value_sha256"]);
    let line = &returned["hops"][0]["received"][0]["cookies"][1];
    assert_eq!(line["line_bytes"], 6);
    assert_eq!(line["line"], "bad\u{1}=1");
    assert_eq!(line["line_withheld"], Value::Null);
    assert_eq!(hop["sent_missing"], Value::Null);
    assert_eq!(hop["received_missing"], Value::Null);
    // A content session's hop with only a provisional block has no list,
    // and says why; so does a sent list without a received one.
    let mut provisional = vec![0u8; 128];
    provisional[0] = 1;
    provisional[2] = 128;
    provisional[4] = 1;
    provisional[5] = 3;
    provisional[6] = 4;
    provisional[16] = 1;
    provisional[48..80].fill(0x5a);
    let mut hops = events.clone();
    hops.push(json!({"session_id":"7","request_id":"17","category":"network",
        "type":"request_redirected","process_id":42,"sequence_number":"20","monotonic_time_ns":"20"}));
    hops.push(record("request_headers", 21, 20, &provisional, "0"));
    provisional[16] = 0;
    hops.push(record("request_headers", 22, 11, &provisional, "0"));
    hops.push(json!({"session_id":"7","request_id":"17","category":"network",
        "type":"request_failed","process_id":42,"sequence_number":"23","monotonic_time_ns":"23","flags":0}));
    let missing = build(
        &hops,
        &Drops::default(),
        &artifacts,
        &root,
        "7",
        "17",
        Credentials::Withheld,
    );
    assert_eq!(missing["hops"][1]["hop"], 1);
    assert_eq!(missing["hops"][1]["sent_missing"], "failed");
    assert_eq!(missing["hops"][1]["received_missing"], Value::Null);
    assert_eq!(missing["hops"][0]["sent_missing"], Value::Null);
    // A sent list without a received one has its own reason, and a hop
    // before one with a sent list sent nothing.
    let mut sent_only: Vec<Value> = hops
        .iter()
        .filter(|event| event["sequence_number"] != "13")
        .cloned()
        .collect();
    sent_only.push(record(
        "cookie_list",
        24,
        20,
        &list_payload(true, 3, b"", 0, 0, 1),
        "0",
    ));
    let received = build(
        &sent_only,
        &Drops::default(),
        &artifacts,
        &root,
        "7",
        "17",
        Credentials::Withheld,
    );
    assert_eq!(received["hops"][0]["received_missing"], "no_raw_response");
    // A drop while it ran makes the absent response list unsure.
    let gap = json!({"session_id":"7","type":"gap","category":"canvas","process_id":42,
        "sequence_number":"40","monotonic_time_ns":"12","payload":hex::encode("1"),
        "payload_truncated":false});
    let lossy = build(
        &sent_only,
        &Drops::of(&[gap], "7"),
        &artifacts,
        &root,
        "7",
        "17",
        Credentials::Withheld,
    );
    assert_eq!(lossy["hops"][0]["received_missing"], "record_dropped");
    assert_eq!(lossy["hops"][1]["received_missing"], "failed");
    assert_eq!(received["hops"][1]["sent_missing"], Value::Null);
    assert_eq!(received["hops"][1]["received_missing"], "failed");

    let origin = provenance(
        &events,
        &Drops::default(),
        &artifacts,
        &root,
        "7",
        "_abck",
        &no_index,
        Credentials::Withheld,
    );
    assert_eq!(
        origin["set_by"][0]["exclusion_reasons"],
        json!(["samesite_none_insecure"])
    );
    assert_eq!(origin["script"][0]["api"], "document.cookie set");
    assert_eq!(origin["script"][0]["frame_id"], "99");
    assert_eq!(origin["script"][0]["script_frame"]["script_id"], 77);
    assert_eq!(origin["script"][0]["script_frame"]["position"], 1234);
    assert_eq!(origin["sent_with"][0]["request_id"], "17");
    assert_eq!(
        origin["sent_with"][0]["written_by_script"],
        json!([{"process_id": 42, "sequence_number": "5"}])
    );
    assert_eq!(origin["lists_read"], 2);
    assert!(!origin.to_string().contains("token-"));
    let none = provenance(
        &events,
        &Drops::default(),
        &artifacts,
        &root,
        "7",
        "pref",
        &no_index,
        Credentials::Withheld,
    );
    assert_eq!(none["sent_with"][0]["blocked"], true);
    assert_eq!(none["script"], json!([]));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn lists_and_scripts_reject_what_the_core_rejects() {
    let sent = list(true, &[(0, 1, [b"a", b"b", b"", b"", b"", b""])]);
    assert!(parse_list(&sent, true, 1).is_some());
    assert!(parse_list(&sent, false, 1).is_none());
    assert!(parse_list(&sent, true, 2).is_none());
    assert!(parse_list(&sent[..sent.len() - 1], true, 1).is_none());
    let line = list(true, &[(0, 1, [b"a", b"b", b"", b"", b"", b"a=b"])]);
    assert!(
        parse_list(&line, true, 1).is_none(),
        "sent cookies carry no line"
    );
    let mut payload = script_payload(2, b"sid", b"");
    payload[72..104].fill(0);
    assert!(decode_script(&record("script_cookie", 3, 0, &payload, "0")).is_some());
    payload[8] = 0;
    assert!(decode_script(&record("script_cookie", 3, 0, &payload, "0")).is_none());
    let write = script_payload(1, b"sid", b"v");
    assert!(decode_script(&record("script_cookie", 3, 0, &write, "0")).is_some());
    let mut parented = record("script_cookie", 3, 0, &write, "0");
    parented["parent_event_id"] = json!("2");
    assert!(decode_script(&parented).is_none());
}

/// Lists that were refused, came too late, are not in the manifest or were
/// dropped may all have named the cookie, so the answer says it is not whole.
#[test]
fn provenance_says_when_lists_were_lost() {
    let bytes = list(true, &[(0, 1, [b"sid", b"v", b"", b"", b"", b""])]);
    let kept = list_payload(true, 1, &bytes, 1, 0, 0);
    let mut late = kept.clone();
    late[24] = 2;
    let refused = list_payload(false, 6, &bytes, 1, 0, 0);
    let answer = |events: &[Value], drops: Drops, without: RequestsWithoutLists| {
        let lookup = |_: &[&str]| Ok(HashMap::new());
        let root = Path::new(".");
        let mut fold = Provenance::new(root, "7", "sid", Credentials::Withheld, &lookup);
        for event in events {
            fold.record(event);
        }
        let document = fold.finish(&drops, without, &no_index, &|_| Some(Vec::new()));
        document["list_coverage"].clone()
    };
    // One count is not zero, and the lists are not complete.
    let coverage = |lost: &str, count: u64| {
        let mut coverage = json!({"complete": lost.is_empty(), "requests_without_lists": 0,
            "requests_in_progress": 0, "lists_not_captured": 0, "lists_without_request": 0,
            "lists_malformed": 0, "lists_unreadable": 0});
        if count != 0 {
            coverage[lost] = json!(count);
        }
        coverage
    };
    let none = Drops::default;
    let all = RequestsWithoutLists::default;
    assert_eq!(answer(&[], none(), all()), coverage("", 0));
    let lost = RequestsWithoutLists { lost: 3, open: 0 };
    assert_eq!(
        answer(&[], none(), lost),
        coverage("requests_without_lists", 3)
    );
    // A list of a request that has not ended may still come.
    let open = RequestsWithoutLists { lost: 0, open: 2 };
    assert_eq!(
        answer(&[], none(), open),
        coverage("requests_in_progress", 2)
    );
    let dropped = Drops::new(vec![(5, 1)]);
    assert_eq!(answer(&[], dropped, all()), coverage("a drop", 0));
    let mut broken = record("cookie_list", 4, 3, &refused, "0");
    let refused = record("cookie_list", 4, 3, &refused, "0");
    assert_eq!(
        answer(&[refused], none(), all()),
        coverage("lists_not_captured", 1)
    );
    // A record that is no valid list may have held one that named the cookie.
    broken["artifact_id"] = json!("9");
    assert_eq!(
        answer(&[broken], none(), all()),
        coverage("lists_malformed", 1)
    );
    // The count so far of one process, not a sum over its records, and a
    // list whose artifact the manifest does not have.
    let late = [4, 5].map(|at| record("cookie_list", at, 3, &late, "9"));
    let mut expected = coverage("lists_without_request", 2);
    expected["lists_unreadable"] = json!(1);
    assert_eq!(answer(&late, none(), all()), expected);
}
