//! Request header coverage and request content refusals.
use super::*;

/// A `request_headers` (or `response_headers`) record of request 17 + n.
#[allow(clippy::too_many_arguments)] // one per field of the record under test
fn header(
    sequence: u64,
    parent: u64,
    request: u64,
    response: bool,
    source: u8,
    state: u8,
    hop: u32,
    unattributed: u32,
) -> Value {
    let mut payload = vec![0u8; 128];
    payload[0] = 1;
    payload[2] = 128;
    payload[4] = source;
    payload[5] = state;
    payload[6] = if !response && source == 1 { 4 } else { 0 };
    let (count, length): (u32, u32) = match state {
        3 => (0, 0),
        4 => (1, 400 * 1024),
        _ => (1, 10),
    };
    payload[8..12].copy_from_slice(&count.to_le_bytes());
    payload[12..16].copy_from_slice(&length.to_le_bytes());
    payload[16..20].copy_from_slice(&hop.to_le_bytes());
    if response {
        payload[20..22].copy_from_slice(&200u16.to_le_bytes());
    }
    payload[40..44].copy_from_slice(&unattributed.to_le_bytes());
    if state != 4 {
        payload[48..80].fill(0x5a);
    }
    let kind = if response {
        "response_headers"
    } else {
        "request_headers"
    };
    let mut event = lifecycle(sequence, kind, request);
    event["payload"] = json!(hex::encode(&payload));
    event["payload_size"] = json!(128);
    event["parent_event_id"] = json!(parent.to_string());
    event["artifact_id"] = json!("0");
    event["status_code"] = json!(0);
    event
}

/// A browser lifecycle record of `request`.
fn lifecycle(sequence: u64, kind: &str, request: u64) -> Value {
    let mut event = event(sequence, "network", kind, 3, "");
    event["request_id"] = json!(request.to_string());
    event["process_id"] = json!(1);
    event["navigation_id"] = json!("0");
    event["browser_context_id_high"] = json!("5");
    event["browser_context_id_low"] = json!("6");
    for key in [
        "parent_event_id",
        "encoded_data_length",
        "decoded_body_length",
    ] {
        event[key] = json!("0");
    }
    for key in ["status_code", "error_code", "resource_type", "flags"] {
        event[key] = json!(0);
    }
    event["payload_truncated"] = json!(false);
    event
}

#[test]
fn a_drop_while_a_request_ran_makes_its_missing_block_unsure() {
    let summarize = |with_gap: bool| {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("events.jsonl");
        let artifacts = root.path().join("artifacts");
        std::fs::create_dir_all(&artifacts).unwrap();
        let mut events = vec![
            lifecycle(1, "request_started", 1),
            header(2, 1, 1, false, 1, 3, 0, 0),
            lifecycle(4, "response_started", 1),
            lifecycle(5, "request_completed", 1),
        ];
        if with_gap {
            // A renderer's drop gap takes the category of its last record.
            let mut gap = event(3, "canvas", "gap", 3, "2");
            gap["process_id"] = json!(9);
            events.push(gap);
        }
        let lines: Vec<String> = events.iter().map(Value::to_string).collect();
        std::fs::write(&store, lines.join("\n") + "\n").unwrap();
        let state = CaptureState {
            instance_id: "1:2",
            capture_mode: "live",
            broker_connected: true,
            capture_stopped: false,
            artifact_receiver_configured: false,
            artifact_receiver_connected: false,
        };
        summarize(&store, &artifacts, &state)["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|check| check["code"] == "final_headers_missing")
            .map(|check| (check["reason"].clone(), check["severity"].clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        summarize(false),
        vec![(json!("not_reported"), json!("warning"))]
    );
    assert_eq!(
        summarize(true),
        vec![(json!("record_dropped"), json!("warning"))]
    );
}

#[test]
fn every_request_is_followed_across_folds_and_a_later_drop_reaches_earlier_ones() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let state = CaptureState {
        instance_id: "1:2",
        capture_mode: "live",
        broker_connected: true,
        capture_stopped: false,
        artifact_receiver_configured: false,
        artifact_receiver_connected: false,
    };
    let append = |events: &[Value]| {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&store)
            .unwrap();
        for event in events {
            std::io::Write::write_all(&mut file, format!("{event}\n").as_bytes()).unwrap();
        }
    };
    let missing = |summary: &Value| {
        summary["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|check| check["code"] == "final_headers_missing")
            .map(|check| {
                (
                    check["reason"].as_str().unwrap().to_owned(),
                    check["count"].as_str().unwrap().to_owned(),
                )
            })
            .collect::<Vec<_>>()
    };
    // A metadata-only session has no final block to miss, however long.
    let mut sequence = 0;
    let mut metadata = Vec::new();
    for request in 1..=40 {
        for kind in ["request_started", "response_started", "request_completed"] {
            sequence += 1;
            metadata.push(lifecycle(sequence, kind, request));
        }
    }
    append(&metadata);
    let summary = summarize(&store, &artifacts, &state);
    assert!(missing(&summary).is_empty());
    assert_eq!(summary["events"]["scope"], "store");
    assert_eq!(summary["protocol_version"], 2);
    // Every content request is followed; none is past a bound.
    let mut content = Vec::new();
    let mut starts = Vec::new();
    for request in 41..=80 {
        sequence += 1;
        let start = sequence;
        starts.push(start * 10);
        content.push(lifecycle(start, "request_started", request));
        sequence += 1;
        content.push(header(sequence, start, request, false, 1, 3, 0, 0));
        sequence += 1;
        content.push(lifecycle(sequence, "request_completed", request));
    }
    append(&content);
    let summary = summarize(&store, &artifacts, &state);
    assert_eq!(
        missing(&summary),
        vec![("not_reported".to_owned(), "40".to_owned())]
    );
    // A drop folded later, timed while the first twenty ran, makes their
    // absent blocks unsure; the rest started after it.
    let mut gap = event(sequence + 1, "canvas", "gap", 3, "2");
    gap["process_id"] = json!(9);
    gap["monotonic_time_ns"] = json!((starts[19] + 5).to_string());
    append(&[gap]);
    let summary = summarize(&store, &artifacts, &state);
    assert_eq!(
        missing(&summary),
        vec![
            ("not_reported".to_owned(), "20".to_owned()),
            ("record_dropped".to_owned(), "20".to_owned())
        ]
    );
    // The same store folded at once agrees.
    let whole = tempfile::tempdir().unwrap();
    let copy = whole.path().join("events.jsonl");
    std::fs::copy(&store, &copy).unwrap();
    assert_eq!(
        missing(&summarize(&copy, &artifacts, &state)),
        missing(&summary)
    );
}

#[test]
fn header_refusals_and_missing_final_blocks_are_counted_with_reasons() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let mut sequence = 0;
    let mut next = || {
        sequence += 1;
        sequence
    };
    let mut events = Vec::new();
    // One request per case: request 1 has its final block; 2 came from the
    // cache; 3 failed before sending; 4 is a download; 5 is still open; 6
    // was answered without a block nobody explains; 7 redirected, and only
    // its first hop has a network block.
    for request in 1..=7u64 {
        let start = next();
        let mut started = lifecycle(start, "request_started", request);
        if request == 4 {
            started["loader_kind"] = json!(2);
        }
        events.push(started);
        events.push(header(next(), start, request, false, 1, 3, 0, 0));
        if matches!(request, 1 | 7) {
            events.push(header(next(), start, request, false, 2, 3, 0, 0));
        }
        if request == 7 {
            let redirect = next();
            events.push(lifecycle(redirect, "request_redirected", request));
            events.push(header(next(), redirect, request, false, 1, 3, 1, 0));
        }
        if request == 3 {
            events.push(lifecycle(next(), "request_failed", request));
            continue;
        }
        if request == 5 {
            continue;
        }
        let mut response = lifecycle(next(), "response_started", request);
        if request == 2 {
            response["flags"] = json!(2);
        }
        events.push(response);
        events.push(lifecycle(next(), "request_completed", request));
    }
    // Blocks and lists not retained, with their reasons, and late blocks.
    let start = next();
    events.push(lifecycle(start, "request_started", 8));
    events.push(header(next(), start, 8, false, 1, 7, 0, 2));
    events.push(header(next(), start, 8, true, 1, 4, 0, 3));
    let mut list = vec![0u8; 128];
    list[0] = 1;
    list[2] = 128;
    list[4] = 1;
    list[5] = 6;
    list[8] = 1;
    list[16] = 80;
    list[24] = 4;
    list[32..64].fill(0x5a);
    let mut cookie = lifecycle(next(), "cookie_list", 8);
    cookie["payload"] = json!(hex::encode(&list));
    cookie["payload_size"] = json!(128);
    cookie["parent_event_id"] = json!(start.to_string());
    cookie["artifact_id"] = json!("0");
    events.push(cookie);
    let lines: Vec<String> = events.iter().map(Value::to_string).collect();
    std::fs::write(&store, lines.join("\n") + "\n").unwrap();
    let state = CaptureState {
        instance_id: "1:2",
        capture_mode: "live",
        broker_connected: true,
        capture_stopped: false,
        artifact_receiver_configured: false,
        artifact_receiver_connected: false,
    };
    let summary = summarize(&store, &artifacts, &state);
    let checks = summary["checks"].as_array().unwrap();
    let find = |code: &str| {
        checks
            .iter()
            .filter(|check| check["code"] == code)
            .map(|check| {
                (
                    check["reason"].as_str().unwrap_or("").to_owned(),
                    check.clone(),
                )
            })
            .collect::<BTreeMap<_, _>>()
    };
    let missing = find("final_headers_missing");
    assert_eq!(
        missing.keys().map(String::as_str).collect::<Vec<_>>(),
        vec!["download", "failed", "from_cache", "not_reported"]
    );
    for reason in ["download", "failed", "from_cache"] {
        assert_eq!(missing[reason]["count"], "1");
        assert_eq!(missing[reason]["severity"], "info");
    }
    // Request 6 and request 7's final hop: the gaps nobody explains.
    assert_eq!(missing["not_reported"]["count"], "2");
    assert_eq!(missing["not_reported"]["severity"], "warning");
    assert!(
        missing["from_cache"]["message"]
            .as_str()
            .unwrap()
            .contains("HTTP cache")
    );
    let refused = checks
        .iter()
        .filter(|check| check["code"] == "request_content_not_retained")
        .map(|check| {
            (
                check["category"].as_str().unwrap().to_owned(),
                check["reason"].as_str().unwrap().to_owned(),
                check["count"].as_str().unwrap().to_owned(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        refused,
        vec![
            (
                "cookie_list".into(),
                "not_captured_transfer_refused".into(),
                "1".into()
            ),
            (
                "request_headers".into(),
                "not_captured_session_budget".into(),
                "1".into()
            ),
            (
                "response_headers".into(),
                "not_captured_block_limit".into(),
                "1".into()
            ),
        ]
    );
    let late = &find("network_headers_unattributed")[""];
    assert_eq!(late["blocks"], "3");
    assert_eq!(late["lists"], "4");
}

/// A page's requests its service worker answered: one whose answer the browser
/// recorded, one without, one the worker refused and one still open.
#[test]
fn a_service_workers_answers_are_counted_when_no_record_holds_them() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let record = |sequence: u64, kind: &str, process: u64, request: u64, status: u64| {
        let mut event = lifecycle(sequence, kind, request);
        for (key, value) in [
            ("process_id", process),
            ("status_code", status),
            ("flags", 4),
        ] {
            event[key] = json!(value);
        }
        for key in ["browser_context_id_high", "browser_context_id_low"] {
            event[key] = json!("0");
        }
        event
    };
    let answer = |sequence: u64, asked: u64| {
        let mut event = record(sequence, "response_started", 1, 9000 + asked, 200);
        event["initiator_process_id"] = json!(9);
        event["initiator_request_id"] = json!(asked);
        event
    };
    let write = |events: Vec<Value>| {
        let lines: Vec<String> = events.iter().map(Value::to_string).collect();
        std::fs::write(&store, lines.join("\n") + "\n").unwrap();
        let summary = summarize(&store, &artifacts, &IDLE);
        ["losses", "unproven"]
            .iter()
            .flat_map(|list| summary["completeness"][*list].as_array().unwrap().clone())
            .filter_map(|code| code.as_str().map(str::to_owned))
            .filter(|code| code.starts_with("worker_"))
            .collect::<Vec<_>>()
    };
    let none: [&str; 0] = [];
    let recorded = vec![
        // The end may enter the store before the answer it belongs to.
        record(1, "request_completed", 9, 31, 200),
        answer(2, 31),
        answer(3, 32),
        record(4, "request_failed", 9, 33, 0),
    ];
    assert_eq!(write(recorded.clone()), none);
    let mut unrecorded = recorded;
    unrecorded.push(record(5, "request_completed", 9, 34, 200));
    assert_eq!(write(unrecorded), ["worker_answers_not_recorded"]);

    // The network answered this one too, so the page may have heard it from
    // there: no loss, and no more than undecided while nothing says that the
    // browser records the answers of workers.
    let mut network = answer(1, 35);
    network["flags"] = json!(0);
    network["browser_context_id_high"] = json!("5");
    let raced = vec![network, record(2, "request_completed", 9, 35, 200)];
    assert_eq!(write(raced.clone()), ["worker_race_undecided"]);
    // A browser that does, as its stacks or another answer show, recorded
    // none, so the network won.
    for shown in ["stack", "answer"] {
        let mut events = raced.clone();
        events.push(match shown {
            "answer" => answer(3, 36),
            _ => {
                let mut stack = record(3, "request_initiator_stack", 9, 0, 0);
                stack["flags"] = json!(0);
                stack["payload"] = json!(format!("04{}", "00".repeat(127)));
                stack
            }
        });
        assert_eq!(write(events), none, "{shown}");
    }
}

/// The receiver can refuse a body the browser has already read. Its record then
/// says `captured`, and only the later failure of its artifact names the reserve.
#[test]
fn a_body_refused_after_it_was_read_counts_with_the_refused_ones() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let body = |sequence: u64, kind: &str, artifact: u64, state: u8| {
        let mut payload = vec![0u8; 128];
        payload[0] = if kind == "request_body" { 2 } else { 3 };
        payload[if kind == "request_body" { 5 } else { 4 }] = state;
        let mut event = event(sequence, "network", kind, 5, "");
        event["artifact_id"] = json!(artifact.to_string());
        event["payload"] = json!(hex::encode(&payload));
        event["payload_size"] = json!(128);
        event.to_string()
    };
    let failure = |sequence: u64, artifact: u64, reason: &str| {
        let mut event = event(sequence, "artifact", "artifact_capture_failed", 5, reason);
        event["artifact_id"] = json!(artifact.to_string());
        event.to_string()
    };
    let lines = [
        body(1, "request_body", 21, 1),
        body(2, "request_body", 22, 1),
        body(3, "request_body", 23, 1),
        body(4, "response_body", 24, 1),
        // Refused in its own record and in a failure too: one body, not two.
        body(5, "response_body", 25, 13),
        // Kept.
        body(6, "response_body", 26, 1),
        failure(7, 21, "disk_reserve"),
        failure(8, 22, "disk_reserve"),
        failure(9, 23, "transfer_failed"),
        failure(10, 24, "disk_reserve"),
        failure(11, 25, "disk_reserve"),
        // A header block's or a script's failure is no body's.
        failure(12, 27, "disk_reserve"),
    ];
    let state = CaptureState {
        instance_id: "1:2",
        capture_mode: "live",
        broker_connected: true,
        capture_stopped: false,
        artifact_receiver_configured: true,
        artifact_receiver_connected: true,
    };
    let refused = |text: &str| {
        std::fs::write(&store, text).unwrap();
        summarize(&store, &artifacts, &state)["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|check| check["code"] == "request_content_not_retained")
            .map(|check| {
                ["category", "reason", "count"].map(|name| check[name].as_str().unwrap().to_owned())
            })
            .collect::<Vec<_>>()
    };
    let expected = [
        ["request_body", "not_captured_disk_reserve", "2"],
        ["response_body", "not_captured_disk_reserve", "2"],
    ];
    assert_eq!(refused(&(lines.join("\n") + "\n")), expected);
    // The index joins the two by the artifact, whichever it read first.
    let mut reversed = lines.to_vec();
    reversed.reverse();
    std::fs::remove_file(&store).unwrap();
    for entry in std::fs::read_dir(root.path()).unwrap() {
        let path = entry.unwrap().path();
        if path != artifacts {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_dir_all(&path);
        }
    }
    assert_eq!(refused(&(reversed.join("\n") + "\n")), expected);
}

#[test]
fn a_long_data_url_is_an_exclusion_and_a_long_http_url_is_not() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let target = |sequence: u64, scheme: u8, retention: u8| {
        let mut payload = vec![0u8; 128];
        payload[..3].copy_from_slice(&[2, 0, 128]);
        payload[4..8].copy_from_slice(&4096u32.to_le_bytes());
        (payload[8], payload[9]) = (scheme, retention);
        let mut event = event(sequence, "network", "request_target", 5, "");
        event["payload"] = json!(hex::encode(&payload));
        event["payload_size"] = json!(128);
        event.to_string()
    };
    let state = CaptureState {
        instance_id: "1:2",
        capture_mode: "live",
        broker_connected: true,
        capture_stopped: false,
        artifact_receiver_configured: true,
        artifact_receiver_connected: true,
    };
    // Two data: URLs, an https URL past the URL limit, one that was kept.
    let lines = [
        target(1, 0, 5),
        target(2, 0, 5),
        target(3, 2, 5),
        target(4, 2, 1),
    ];
    std::fs::write(&store, lines.join("\n") + "\n").unwrap();
    let summary = summarize(&store, &artifacts, &state);
    let find = |code: &str| {
        summary["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|check| check["code"] == code)
            .cloned()
            .collect::<Vec<_>>()
    };
    let [long] = &find("long_data_urls")[..] else {
        panic!("{}", summary["checks"]);
    };
    assert_eq!(
        (&long["severity"], &long["count"], &long["reason"]),
        (&json!("info"), &json!("2"), &json!("not_retained_data_url"))
    );
    let message = long["message"].as_str().unwrap();
    assert!(
        message.starts_with("2 long URLs with no server") && message.contains("not a loss"),
        "{message}"
    );
    let [lost] = &find("request_content_not_retained")[..] else {
        panic!("{}", summary["checks"]);
    };
    assert_eq!(
        (&lost["severity"], &lost["count"], &lost["reason"]),
        (&json!("warning"), &json!("1"), &json!("not_retained_url"))
    );
}

#[test]
fn older_limits_are_named_as_the_recording_browsers_and_the_reserve_as_its_own() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let child = |sequence: u64, kind: &str, set: &dyn Fn(&mut Vec<u8>)| {
        let mut payload = vec![0u8; 128];
        set(&mut payload);
        let mut event = event(sequence, "network", kind, 5, "");
        event["payload"] = json!(hex::encode(&payload));
        event["payload_size"] = json!(128);
        event.to_string()
    };
    let lines = [
        // Version 1 records of the budgets, the media exception and the
        // 16 MiB limit that current capture no longer has.
        child(1, "response_body", &|p| {
            p[0] = 1;
            p[4] = 12;
        }),
        child(2, "response_body", &|p| {
            p[0] = 2;
            p[4] = 9;
        }),
        child(3, "request_body", &|p| p[5] = 10),
        child(4, "request_target", &|p| {
            p[0] = 2;
            p[9] = 4;
        }),
        child(5, "request_body", &|p| p[5] = 5),
        header(6, 1, 0, false, 1, 7, 0, 0).to_string(),
        // Current records the disk reserve refused.
        child(7, "response_body", &|p| {
            p[0] = 3;
            p[4] = 13;
        }),
        child(8, "request_body", &|p| {
            p[0] = 2;
            p[5] = 13;
        }),
        event(9, "artifact", "artifact_capture_failed", 5, "disk_reserve").to_string(),
    ];
    std::fs::write(&store, lines.join("\n") + "\n").unwrap();
    let state = CaptureState {
        instance_id: "1:2",
        capture_mode: "live",
        broker_connected: true,
        capture_stopped: false,
        artifact_receiver_configured: true,
        artifact_receiver_connected: true,
    };
    let summary = summarize(&store, &artifacts, &state);
    let find = |category: &str, reason: &str| {
        summary["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|check| check["category"] == category && check["reason"] == reason)
            .cloned()
            .unwrap_or_else(|| panic!("{category} {reason}: {}", summary["checks"]))
    };
    // No remedy names a control or option that no longer exists.
    for (category, reason) in [
        ("response_body", "not_captured_session_budget"),
        ("response_body", "not_captured_type"),
        ("request_body", "not_captured_session_budget"),
        ("request_target", "not_retained_session_budget"),
        ("request_body", "captured_truncated"),
        ("request_headers", "not_captured_session_budget"),
    ] {
        let check = find(category, reason);
        assert_eq!(check["count"], "1", "{category} {reason}");
        assert!(check.get("budget_mib").is_none(), "{check}");
        let message = check["message"].as_str().unwrap();
        assert!(
            message.contains("the browser that recorded this session"),
            "{message}"
        );
        for removed in [
            "Raise",
            "start panel",
            "budget_mib",
            "response_media",
            "REB_",
        ] {
            assert!(!message.contains(removed), "{removed}: {message}");
        }
    }
    for category in ["response_body", "request_body"] {
        let reserve = find(category, "not_captured_disk_reserve");
        let message = reserve["message"].as_str().unwrap();
        assert!(message.contains("free disk"), "{message}");
        assert!(!message.contains("REB_"), "{message}");
    }
    let failed = summary["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["code"] == "artifact_capture_failed")
        .unwrap();
    assert_eq!(failed["reason"], "disk_reserve");
    assert!(
        failed["message"].as_str().unwrap().contains("free disk"),
        "{failed}"
    );
}
