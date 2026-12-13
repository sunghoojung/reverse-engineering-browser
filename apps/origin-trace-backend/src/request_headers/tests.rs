//! Header blocks: large version 2 blocks, hops joined by exact parents,
//! withheld credential names and values, and blocks that disagree with their
//! record.
use super::lifecycle::MISSING_REASONS;
use super::*;

fn record(kind: &str, sequence: u64, parent: u64, payload: [u8; 128], artifact: &str) -> Value {
    json!({"protocol_version":3,"session_id":"7","sequence_number":sequence.to_string(),
        "monotonic_time_ns":"1","process_id":42,"thread_id":1,"tab_id":0,"navigation_id":"0",
        "frame_id":"0","artifact_id":artifact,"parent_event_id":parent.to_string(),"request_id":"17",
        "browser_context_id_high":"0","browser_context_id_low":"0","encoded_data_length":"0",
        "decoded_body_length":"0","status_code":0,"error_code":0,"resource_type":0,"flags":0,
        "initiator_request_id":0,"initiator_process_id":0,"payload_truncated":false,
        "category":"network","type":kind,"payload_size":128,"payload_encoding":"hex",
        "payload":hex::encode(payload)})
}

fn payload(source: u8, state: u8, policy: u8, block: &[u8], hop: u32, status: u16) -> [u8; 128] {
    let mut out = [0u8; 128];
    out[0] = 1;
    out[2] = 128;
    out[4] = source;
    out[5] = state;
    out[6] = policy;
    out[8..12]
        .copy_from_slice(&(block.iter().filter(|b| **b == b'\n').count() as u32).to_le_bytes());
    out[12..16].copy_from_slice(&(block.len() as u32).to_le_bytes());
    out[16..20].copy_from_slice(&hop.to_le_bytes());
    out[20..22].copy_from_slice(&status.to_le_bytes());
    out[48..80].copy_from_slice(&Sha256::digest(block));
    out
}

// Version 2 retains a block of any length; version 1 limited it to 320 KiB.
#[test]
fn a_version_two_block_past_320_kib_is_captured() {
    let line = format!("X-Long: {}\r\n", "v".repeat(400 * 1024));
    let mut long = payload(1, 1, 4, line.as_bytes(), 1, 0);
    long[0] = 2;
    assert!(decode(&record("request_headers", 12, 11, long, "5")).is_some());
    long[0] = 1;
    assert!(decode(&record("request_headers", 12, 11, long, "5")).is_none());
    long[0] = 3;
    assert!(decode(&record("request_headers", 12, 11, long, "5")).is_none());
    // Only a length the field cannot hold is not_captured_block_limit.
    let mut limited = [0u8; 128];
    limited[..48].copy_from_slice(&long[..48]);
    limited[0] = 2;
    limited[5] = 4;
    limited[12..16].copy_from_slice(&LENGTH_UNREPRESENTABLE.to_le_bytes());
    assert!(decode(&record("request_headers", 12, 11, limited, "0")).is_some());
    limited[12..16].copy_from_slice(&(400u32 * 1024).to_le_bytes());
    assert!(decode(&record("request_headers", 12, 11, limited, "0")).is_none());
    limited[0] = 1;
    assert!(decode(&record("request_headers", 12, 11, limited, "0")).is_some());
}

#[test]
fn hops_join_exact_parents_and_withhold_credentials() {
    let root = std::env::temp_dir().join(format!("reb-request-headers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("blobs")).unwrap();
    let sent = b"Accept: */*\r\nCookie: sid=secret\r\n";
    let got = b"Set-Cookie: a=b\r\nLocation: /next\r\n";
    let mut artifacts = Vec::new();
    for (id, creator, kind, bytes) in [
        ("5", "12", "request_headers", &sent[..]),
        ("6", "21", "response_headers", &got[..]),
    ] {
        let hash = hex::encode(Sha256::digest(bytes));
        std::fs::write(root.join(format!("blobs/{hash}.bin")), bytes).unwrap();
        artifacts.push(json!({"artifact_id":id,"session_id":"7","kind":kind,
            "capture_origin":"network_request","creator_event_id":creator,"byte_size":bytes.len(),
            "sha256":hash,"content_path":format!("blobs/{hash}.bin")}));
    }
    let start = json!({"session_id":"7","request_id":"17","category":"network",
        "type":"request_started","process_id":42,"sequence_number":"11"});
    let redirect = json!({"session_id":"7","request_id":"17","category":"network",
        "type":"request_redirected","process_id":42,"sequence_number":"20"});
    let events = vec![
        start,
        record("request_headers", 12, 11, payload(1, 1, 4, sent, 0, 0), "5"),
        redirect,
        record(
            "response_headers",
            21,
            20,
            payload(1, 1, 0, got, 0, 302),
            "6",
        ),
        record("request_headers", 22, 20, payload(1, 2, 4, sent, 1, 0), "5"),
        record("request_headers", 23, 9, payload(2, 3, 0, b"", 0, 0), "0"),
        record("request_headers", 24, 20, payload(1, 1, 0, sent, 1, 0), "5"),
        // What the network stack received for hop 0, a child of its start.
        record(
            "response_headers",
            25,
            11,
            payload(2, 2, 0, got, 0, 302),
            "6",
        ),
        record(
            "response_headers",
            26,
            11,
            payload(2, 2, 0, got, 0, 42),
            "6",
        ),
    ];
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
    assert_eq!(result["malformed_records"], json!(["24", "26"]));
    let hop0 = &result["hops"][0];
    assert_eq!(hop0["provisional"], true);
    assert_eq!(hop0["request"][0]["referrer_policy"], "unsafe-url");
    assert_eq!(hop0["request"][0]["artifact"], "verified");
    assert_eq!(
        hop0["request"][0]["headers"],
        json!([{"name":"Accept","value":"*/*"},
            {"name":"Cookie","value_withheld":true,"value_bytes":10}])
    );
    assert_eq!(hop0["response"][0]["status_code"], 302);
    assert_eq!(hop0["response"][0]["headers"][0]["value_withheld"], true);
    assert_eq!(hop0["response"][0]["headers"][1]["value"], "/next");
    assert_eq!(hop0["response"][1]["source"], "network");
    assert_eq!(hop0["response"][1]["status_code"], 302);
    assert_eq!(hop0["response"][1]["artifact"], "verified");
    let hop1 = &result["hops"][1];
    assert_eq!(hop1["request"][0]["state"], "captured_shared");
    assert_eq!(hop1["request"][0]["artifact"], "verified");
    assert!(!result.to_string().contains("secret"));
    assert_eq!(result["credential_values"], "withheld");
    // Asked for, the same blocks carry every captured value.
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
    assert_eq!(
        returned["hops"][0]["request"][0]["headers"][1],
        json!({"name":"Cookie","value":"sid=secret","credential":true})
    );
    assert_eq!(
        returned["hops"][0]["response"][0]["headers"][0],
        json!({"name":"Set-Cookie","value":"a=b","credential":true})
    );
    // Hops the network never reported say why, from the request's records.
    assert_eq!(hop0["network_block_missing"], "not_reported");
    assert_eq!(hop1["network_block_missing"], "in_progress");
    let mut ended = events.clone();
    ended.push(
        json!({"session_id":"7","request_id":"17","category":"network",
        "type":"response_started","process_id":42,"sequence_number":"30","flags":2}),
    );
    ended.push(
        json!({"session_id":"7","request_id":"17","category":"network",
        "type":"request_completed","process_id":42,"sequence_number":"31","flags":0}),
    );
    // Another process's records of the same ID are not this request's.
    ended.push(
        json!({"session_id":"7","request_id":"17","category":"network",
        "type":"request_failed","process_id":43,"sequence_number":"32","flags":0}),
    );
    let cached = build(
        &ended,
        &Drops::default(),
        &artifacts,
        &root,
        "7",
        "17",
        Credentials::Withheld,
    );
    assert_eq!(cached["hops"][1]["network_block_missing"], "from_cache");
    assert_eq!(cached["hops"][0]["network_block_missing"], "not_reported");
    let lifecycle = |kinds: &[(&str, u64)], loader: u64| {
        let mut life = Lifecycle::default();
        life.record(&json!({"type":"request_started","loader_kind":loader,"flags":0}));
        for (kind, flags) in kinds {
            life.record(&json!({"type":kind,"flags":flags}));
        }
        life
    };
    assert_eq!(
        lifecycle(&[("request_failed", 0)], 3).missing_reason(true, false),
        "failed"
    );
    assert_eq!(
        lifecycle(&[("response_started", 0), ("request_failed", 0)], 3).missing_reason(true, false),
        "not_reported"
    );
    assert_eq!(
        lifecycle(&[("response_started", 4), ("request_completed", 0)], 3)
            .missing_reason(true, false),
        "service_worker"
    );
    assert_eq!(
        lifecycle(&[("request_completed", 0)], 2).missing_reason(true, false),
        "download"
    );
    // A service worker answered from its cache: no request reached the network.
    assert_eq!(
        lifecycle(&[("response_started", 6), ("request_completed", 0)], 3)
            .missing_reason(true, false),
        "service_worker"
    );
    // An earlier hop of a request whose later hop was reported sent nothing.
    let finished = lifecycle(&[("response_started", 0), ("request_completed", 0)], 3);
    assert_eq!(finished.missing_reason(false, true), "redirect_not_sent");
    assert_eq!(finished.missing_reason(false, false), "not_reported");
    assert_eq!(finished.missing_received_reason(true), "no_raw_response");
    let mut redirected = events.clone();
    redirected.push(record(
        "request_headers",
        25,
        20,
        payload(2, 3, 0, b"", 1, 0),
        "0",
    ));
    let reported = build(
        &redirected,
        &Drops::default(),
        &artifacts,
        &root,
        "7",
        "17",
        Credentials::Withheld,
    );
    assert_eq!(
        reported["hops"][0]["network_block_missing"],
        "redirect_not_sent"
    );
    assert_eq!(reported["hops"][1]["network_block_missing"], Value::Null);
    // A full queue dropping records while the request ran, in a gap of any
    // category, makes a reason drawn from an absence unsure; a reason from
    // a record that is there stands. An ended request ignores drops past
    // the report slack.
    let gap = |time: u64, category: &str| {
        json!({"session_id":"7","type":"gap","category":category,"process_id":42,
            "sequence_number":"40","monotonic_time_ns":time.to_string(),
            "payload":hex::encode("3"),"payload_truncated":false})
    };
    let lossy = build(
        &redirected,
        &Drops::of(&[gap(1, "canvas")], "7"),
        &artifacts,
        &root,
        "7",
        "17",
        Credentials::Withheld,
    );
    assert_eq!(lossy["hops"][0]["network_block_missing"], "record_dropped");
    let cached_lossy = build(
        &ended,
        &Drops::of(&[gap(500_000_001, "network")], "7"),
        &artifacts,
        &root,
        "7",
        "17",
        Credentials::Withheld,
    );
    assert_eq!(
        cached_lossy["hops"][0]["network_block_missing"],
        "record_dropped"
    );
    assert_eq!(
        cached_lossy["hops"][1]["network_block_missing"],
        "from_cache"
    );
    let late = build(
        &ended,
        &Drops::of(&[gap(2_000_000_001, "network")], "7"),
        &artifacts,
        &root,
        "7",
        "17",
        Credentials::Withheld,
    );
    assert_eq!(late["hops"][0]["network_block_missing"], "not_reported");
    assert!(
        MISSING_REASONS
            .iter()
            .all(|(code, _)| !missing_meaning(code).is_empty())
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn credential_names_are_withheld_and_ordinary_names_stay_readable() {
    for name in [
        "Authorization",
        "Proxy-Authorization",
        "Cookie",
        "Set-Cookie",
        "X-Api-Key",
        "api-key",
        "apikey",
        "X-Goog-Api-Key",
        "X-Auth-Token",
        "X-Access-Token",
        "X-Amz-Security-Token",
        "X-CSRF-Token",
        "X-XSRF-TOKEN",
        "X-CSRFToken",
        "RequestVerificationToken",
        "Authentication",
        "X-Session-Id",
        "X-Client-Secret",
        "Ocp-Apim-Subscription-Key",
        "X-Functions-Key",
        "X-RapidAPI-Key",
        "X-AuthToken",
        "X-AccessToken",
        "AccessToken",
        "IdToken",
        "X-SessionToken",
        "X-ApiToken",
        "X-App-Key",
        "X-Access-Key",
        "X-Client-Key",
        "X-Subscription-Key",
        "X-AppKey",
        "X-Cookie",
        "X-Original-Cookie",
        "X-Amzn-Remapped-Set-Cookie",
        "X-Signature",
        "X-WSSE",
    ] {
        assert!(credential_name(name), "{name}");
    }
    for name in [
        ":authority",
        ":path",
        "Accept",
        "User-Agent",
        "Location",
        "Referer",
        "WWW-Authenticate",
        "Sec-WebSocket-Key",
        "Idempotency-Key",
        "X-Frame-Options",
        "Content-Security-Policy",
        "Authority",
        "Author",
        "Keep-Alive",
        "X-Request-Id",
        "X-Forwarded-For",
        "Sec-Fetch-Mode",
        "Sec-CH-UA",
        "Accept-Language",
        "Access-Control-Allow-Credentials",
        "Public-Key-Pins",
    ] {
        assert!(!credential_name(name), "{name}");
    }
    let lines = || {
        vec![
            ("X-Api-Key".into(), "secret-value".into()),
            ("Accept".into(), "*/*".into()),
        ]
    };
    assert_eq!(
        headers(lines(), Credentials::Withheld),
        vec![
            json!({"name": "X-Api-Key", "value_withheld": true, "value_bytes": 12}),
            json!({"name": "Accept", "value": "*/*"})
        ]
    );
    // Asked for, a credential keeps its mark beside the captured value.
    assert_eq!(
        headers(lines(), Credentials::Returned),
        vec![
            json!({"name": "X-Api-Key", "value": "secret-value", "credential": true}),
            json!({"name": "Accept", "value": "*/*"})
        ]
    );
}

#[test]
fn parse_rejects_blocks_that_disagree_with_their_record() {
    assert_eq!(
        parse(b":path: /a?b=c\r\nx: y: z\r\n", 2),
        Some(vec![
            (":path".into(), "/a?b=c".into()),
            ("x".into(), "y: z".into())
        ])
    );
    assert!(parse(b"a: b\r\n", 2).is_none());
    assert!(parse(b"a: b", 1).is_none());
    assert!(parse(b"a:b\r\n", 1).is_none());
}
