//! Observation sites resolved on an event page, and pending sites read again
//! only after the manifest or the request index moves.
use super::*;
use crate::request_stack::observation_sites::{PAGE_SOURCES, SiteWork};

#[test]
fn observation_sites_resolve_when_the_stack_holds_no_script() {
    use std::io::Write;
    let source = "let n = 0;\ndocument.body.onclick = function onTap(event) {\n  n += 1;\n};\n";
    let start = source.find("(event)").unwrap() as u32;
    let listener = |site: &[u8]| {
        let mut tail = vec![0, 1, 1, 0];
        tail.extend_from_slice(site);
        tail.push(5);
        tail.extend_from_slice(b"click");
        tail
    };
    let observation = |tail: &[u8]| {
        let mut payload = vec![1, 0, 128, 0, 2, 0x08, 0, 0];
        payload.resize(80, 0);
        payload.extend_from_slice(tail);
        payload.resize(128, 0);
        payload
    };
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let mut events = std::fs::File::create(&store).unwrap();
    for (sequence, category, kind, payload) in [
        (
            1,
            "network",
            "script_identity",
            identity_bytes(1, 0x10, 7, (0, 0), 99, source.as_bytes()),
        ),
        (
            2,
            "runtime",
            "listener_dispatch",
            observation(&listener(&frame(1, 0, 7, start, start))),
        ),
        (3, "network", "request_watch_match", observation(&[0, 1])),
        // A listener record whose event type is cut is refused.
        (
            4,
            "runtime",
            "listener_dispatch",
            observation(&[0, 1, 1, 0]),
        ),
    ] {
        let event = json!({"protocol_version":3,"session_id":"9",
            "sequence_number":sequence.to_string(),"monotonic_time_ns":sequence.to_string(),
            "navigation_id":"0","frame_id":"1","artifact_id":"0","parent_event_id":"0",
            "request_id":"0","process_id":42,"thread_id":1,"tab_id":0,
            "category":category,"type":kind,"flags":0,"payload_encoding":"hex",
            "payload":hex::encode(&payload),"payload_size":payload.len(),"payload_truncated":false});
        writeln!(events, "{event}").unwrap();
    }
    // Nine more scripts whose sources are digested but not retained.
    for script in 20..29u32 {
        let text = format!("// script {script}\n");
        let payload = identity_bytes(1, 0x10, script, (0, 0), 99, text.as_bytes());
        let event = json!({"protocol_version":3,"session_id":"9",
            "sequence_number":(script + 100).to_string(),"monotonic_time_ns":"1",
            "navigation_id":"0","frame_id":"1","artifact_id":"0","parent_event_id":"0",
            "request_id":"0","process_id":42,"thread_id":1,"tab_id":0,
            "category":"network","type":"script_identity","flags":0,"payload_encoding":"hex",
            "payload":hex::encode(&payload),"payload_size":payload.len(),"payload_truncated":false});
        writeln!(events, "{event}").unwrap();
    }
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(artifacts.join("blobs")).unwrap();
    let sha = hex::encode(Sha256::digest(source));
    std::fs::write(artifacts.join(format!("blobs/{sha}.bin")), source).unwrap();
    let entry = json!({"protocol_version":1,"artifact_id":"2","session_id":"9",
        "navigation_id":"0","frame_id":"1","parent_artifact_id":"0","creator_event_id":"1",
        "execution_context_id":"99","capture_origin":"compiled_script","kind":"javascript",
        "url":"https://app.example.test/app.js","mime_type":"text/javascript",
        "byte_size":source.len(),"sha256":sha,"sensitive":false,
        "content_path":format!("blobs/{sha}.bin")});
    std::fs::write(artifacts.join("manifest.jsonl"), format!("{entry}\n")).unwrap();
    let index = SharedIndex::new(&store);
    caught_up(&index);
    let events = event_indexes(&store);
    let read = |sequence| {
        observation_document(&store, &artifacts, &index, &events, Some(9), 42, sequence).unwrap()
    };

    let tap = read(2);
    assert_eq!(tap["status"], "recorded", "{tap}");
    assert_eq!(tap["state"], "no_script");
    assert_eq!(tap["frames"], json!([]));
    assert_eq!(tap["observation"]["type"], "listener_dispatch");
    assert_eq!(tap["observation"]["detail"]["event_type"], "click");
    let site = &tap["observation"]["site"]["resolution"];
    assert_eq!(site["status"], "resolved", "{tap}");
    assert_eq!(site["artifact_id"], "2");
    assert_eq!(site["artifact_line"], 2);
    assert_eq!(site["function_name"], "onTap");
    assert_eq!(tap["request"]["sequence_number"], "2");

    let matched = read(3);
    assert_eq!(matched["observation"]["type"], "request_watch_match");
    assert_eq!(matched["observation"]["site"], Value::Null);
    assert_eq!(read(4)["status"], "malformed");
    // A request stack is never answered as an observation.
    assert_eq!(read(1)["status"], "not_recorded");
    assert_eq!(read(9)["status"], "not_recorded");

    // The same records on an event page, as get_events and wait_for_events
    // return them: the object get_native_debugger lists, plus the site
    // resolved by the same frame resolution, and the stack's read.
    let raw: Vec<Value> = std::fs::read_to_string(&store)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let sites = std::sync::Mutex::new(ObservationSites::default());
    let annotate =
        |sites: &std::sync::Mutex<ObservationSites>, page: &mut [Value], newest: bool| {
            ObservationSites::annotate(sites, &store, &artifacts, &index, page, newest)
        };
    let fresh = || std::sync::Mutex::new(ObservationSites::default());
    let mut page = raw.clone();
    let work = annotate(&sites, &mut page, false);
    let decoded = &page[1]["debugger_observation"];
    let listed = crate::debugger_observation::decode(&page[1]).unwrap();
    for (key, value) in listed.as_object().unwrap() {
        assert_eq!(decoded[key], *value, "{key}");
    }
    assert_eq!(decoded["status"], "decoded");
    assert_eq!(
        decoded["site"], tap["observation"]["site"],
        "one resolver for both reads"
    );
    let site = &decoded["site"]["resolution"];
    assert_eq!(
        (&site["url"], &site["line"], &site["column"]),
        (
            &json!("https://app.example.test/app.js"),
            &json!(2),
            &json!(source.lines().nth(1).unwrap().find("(event)").unwrap() + 1)
        )
    );
    // stack_read is exactly the read's arguments; the operation is beside it.
    assert_eq!(
        decoded["stack_read"],
        json!({"session_id": "9", "process_id": 42, "observation_sequence": "2"})
    );
    assert_eq!(decoded["stack_read_operation"], "get_request_stack");
    assert_eq!(page[2]["debugger_observation"]["site"], Value::Null);
    assert_eq!(
        page[3]["debugger_observation"],
        json!({"status": "invalid"})
    );
    assert!(page[0].get("debugger_observation").is_none());
    for annotation in [&page[1], &page[2], &page[3]] {
        crate::validation::schema(
            "DebuggerObservationDecode",
            &annotation["debugger_observation"],
            500,
        )
        .unwrap();
    }
    assert_eq!(
        work,
        SiteWork {
            source_walks: 1,
            manifest_lines: 1,
            identity_reads: 1
        }
    );
    // A settled site is kept: the same page again reads nothing.
    let mut again = raw.clone();
    let work = annotate(&sites, &mut again, false);
    assert_eq!(
        work,
        SiteWork::default(),
        "a settled page reads no source, manifest or identity"
    );
    assert_eq!(
        again[1]["debugger_observation"],
        page[1]["debugger_observation"]
    );

    // Many sites in one script cost one walk over its source: the work is
    // per script, not per site. A position past the source keeps a reason.
    let record = |script: u32, position: u32, sequence: u32| {
        let mut event = raw[1].clone();
        let payload = observation(&listener(&frame(1, 0, script, position, position)));
        event["payload"] = json!(hex::encode(&payload));
        event["sequence_number"] = json!(sequence.to_string());
        event
    };
    let mut many: Vec<Value> = (0..200u32)
        .map(|n| record(7, start + n, 1000 + n))
        .collect();
    let work = annotate(&fresh(), &mut many, false);
    assert_eq!(work.source_walks, 1, "{work:?}");
    let status = |event: &Value| event["debugger_observation"]["site"]["resolution"].clone();
    assert_eq!(status(&many[0])["status"], "resolved");
    assert_eq!(
        status(&many[199]),
        json!({"status": "unresolved", "reason": "position_outside_source"})
    );
    assert!(
        many.iter()
            .all(|event| status(event)["status"] != "deferred"),
        "no site is left for a later read"
    );

    // A page whose sites name more scripts than one read loads keeps the
    // rest raw with source_limit, newest first on a backward page: the
    // oldest record's script is the one left.
    let mut scripts: Vec<Value> = (20..29u32)
        .map(|script| record(script, 1, 2000 + script))
        .collect();
    let work = annotate(&fresh(), &mut scripts, true);
    assert_eq!(work.source_walks, 0, "no source of these is retained");
    let left = PAGE_SOURCES..scripts.len();
    for (at, event) in scripts.iter().rev().enumerate() {
        let expected = if left.contains(&at) {
            json!({"status": "deferred", "reason": "source_limit"})
        } else {
            json!({"status": "unresolved", "reason": "source_not_retained"})
        };
        assert_eq!(status(event), expected, "newest first: {at}");
    }
    assert_eq!(scripts[0]["debugger_observation"]["site"]["script_id"], 20);
    crate::validation::schema(
        "DebuggerObservationDecode",
        &scripts[0]["debugger_observation"],
        500,
    )
    .unwrap();
    // Forward, the newest are left instead.
    let mut forward: Vec<Value> = (20..29u32)
        .map(|script| record(script, 1, 2000 + script))
        .collect();
    annotate(&fresh(), &mut forward, false);
    assert_eq!(status(&forward[0])["reason"], "source_not_retained");
    assert_eq!(status(&forward[8])["reason"], "source_limit");

    // An unreadable manifest leaves the records and names why; nothing
    // unsettled is kept, so the next read tries again.
    std::fs::remove_file(artifacts.join("manifest.jsonl")).unwrap();
    std::fs::create_dir(artifacts.join("manifest.jsonl")).unwrap();
    let mut failed = raw[..2].to_vec();
    let other = json!({"category": "network", "type": "request_started"});
    failed.push(other.clone());
    let failing = fresh();
    annotate(&failing, &mut failed, false);
    assert_eq!(failed[2], other, "an event of another kind stays as it was");
    assert_eq!(
        status(&failed[1]),
        json!({"status": "deferred", "reason": "site_read_failed"})
    );
    assert_eq!(
        failed[1]["debugger_observation"]["detail"]["event_type"],
        "click"
    );
    assert!(failing.lock().unwrap().kept.is_empty());
}

/// A listener record of renderer 42 naming `script` at `start`.
#[test]
fn an_observation_behind_more_than_a_scan_budget_is_found_by_identity() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let mut text = format!("{}\n", listener_record(1, 7, 0));
    let mut sequence = 1;
    while text.len() as u64 <= event_query::SCAN_BYTES + (1 << 20) {
        sequence += 1;
        let mut filler = store_event(sequence, "wasm", "api_call", &[]);
        filler["process_id"] = json!(1000);
        filler["pad"] = json!("x".repeat(3000));
        text.push_str(&format!("{filler}\n"));
    }
    std::fs::write(&store, text).unwrap();
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    std::fs::write(artifacts.join("manifest.jsonl"), "").unwrap();
    let index = SharedIndex::new(&store);
    caught_up(&index);
    let events = event_indexes(&store);
    let read = |sequence| {
        observation_document(&store, &artifacts, &index, &events, Some(9), 42, sequence).unwrap()
    };
    let found = read(1);
    assert_eq!(found["status"], "recorded", "{found}");
    assert_eq!(found["observation"]["type"], "listener_dispatch");
    assert_eq!(found["coverage"]["scope"], "store");
    // Without a session, the renderer's streams name it.
    let unscoped = observation_document(&store, &artifacts, &index, &events, None, 42, 1).unwrap();
    assert_eq!(unscoped["status"], "recorded", "{unscoped}");
    // Another renderer's record and an identity never written are absent
    // from the whole store, not outside a window.
    for sequence in [2, sequence + 1] {
        let absent = read(sequence);
        assert_eq!(absent["status"], "not_recorded", "{absent}");
        assert_eq!(absent["coverage"]["complete"], true);
        assert_eq!(absent["index_behind"], false);
    }
}

/// Review round 2, A: a site whose source has not landed is kept with
/// what it waits for. Read again while nothing moved, it costs nothing;
/// an appended manifest costs its new lines only.
#[test]
fn pending_sites_are_read_again_only_after_the_manifest_or_index_moves() {
    let root = tempfile::tempdir().unwrap();
    let (store, artifacts) = (
        root.path().join("events.jsonl"),
        root.path().join("artifacts"),
    );
    let source = "document.body.onclick = function onTap(event) {\n  return 1;\n};\n";
    let start = source.find("(event)").unwrap() as u32;
    write_store(
        &store,
        &[
            store_event(
                1,
                "network",
                "script_identity",
                &identity_bytes(1, 0x02, 7, (0, 0), 99, source.as_bytes()),
            ),
            listener_record(2, 7, start),
        ],
    );
    let manifest = artifacts.join("manifest.jsonl");
    for n in 0..50 {
        append(
            &manifest,
            &source_artifact(
                &artifacts,
                &format!("{}", 500 + n),
                "https://cdn.test/other.js",
                &format!("// other {n}\n"),
            ),
        );
    }
    let index = SharedIndex::new(&store);
    caught_up(&index);
    let sites = std::sync::Mutex::new(ObservationSites::default());
    let read = || {
        let mut page = vec![listener_record(2, 7, start)];
        let work = ObservationSites::annotate(&sites, &store, &artifacts, &index, &mut page, true);
        (
            work,
            page[0]["debugger_observation"]["site"]["resolution"].clone(),
        )
    };
    let (work, site) = read();
    assert_eq!(
        site,
        json!({"status": "unresolved", "reason": "source_artifact_missing"})
    );
    assert_eq!(
        work,
        SiteWork {
            source_walks: 0,
            manifest_lines: 50,
            identity_reads: 1
        }
    );
    for _ in 0..3 {
        let (work, again) = read();
        assert_eq!(
            work,
            SiteWork::default(),
            "nothing moved: no manifest parse, no identity read"
        );
        assert_eq!(again, site);
    }
    // Another artifact lands: only that line is parsed.
    append(
        &manifest,
        &source_artifact(&artifacts, "600", "https://cdn.test/late.js", "// late\n"),
    );
    let (work, still) = read();
    assert_eq!(
        work,
        SiteWork {
            source_walks: 0,
            manifest_lines: 1,
            identity_reads: 1
        }
    );
    assert_eq!(still, site);
    assert_eq!(read().0, SiteWork::default());
    // The source lands: its line, then its one walk, settles the site.
    append(
        &manifest,
        &source_artifact(&artifacts, "601", "https://app.test/app.js", source),
    );
    let (work, resolved) = read();
    assert_eq!(
        work,
        SiteWork {
            source_walks: 1,
            manifest_lines: 1,
            identity_reads: 1
        }
    );
    assert_eq!(
        (&resolved["status"], &resolved["function_name"]),
        (&json!("resolved"), &json!("onTap"))
    );
    assert_eq!(read().0, SiteWork::default(), "settled");
}

/// Review round 2, A: among more identities than version 1 of the index
/// held, a site whose identity the store does not hold is answered from
/// the index alone as missing, never by a store scan per read, and kept
/// until the index moves.
#[test]
fn an_identity_missing_from_a_long_index_costs_no_store_scan() {
    let root = tempfile::tempdir().unwrap();
    let (store, artifacts) = (
        root.path().join("events.jsonl"),
        root.path().join("artifacts"),
    );
    let mut events: Vec<Value> = (0..16_400u32)
        .map(|n| {
            let mut payload = vec![1, 0, 128, 0, 1, 0x08, 0, 0];
            for value in [1000 + n, 0, 0, 0] {
                payload.extend(value.to_le_bytes());
            }
            payload.extend(99u64.to_le_bytes());
            payload.resize(128, 0);
            store_event(u64::from(n) + 1, "network", "script_identity", &payload)
        })
        .collect();
    events.push(listener_record(20_000, 7, 100));
    write_store(&store, &events);
    std::fs::create_dir_all(&artifacts).unwrap();
    let index = SharedIndex::new(&store);
    caught_up(&index);
    let sites = std::sync::Mutex::new(ObservationSites::default());
    let read = || {
        let mut page = vec![listener_record(20_000, 7, 100)];
        let work = ObservationSites::annotate(&sites, &store, &artifacts, &index, &mut page, true);
        (
            work,
            page[0]["debugger_observation"]["site"]["resolution"].clone(),
        )
    };
    let started = std::time::Instant::now();
    let (work, site) = read();
    assert_eq!(
        site,
        json!({"status": "unresolved", "reason": "script_identity_missing"})
    );
    assert_eq!(
        work,
        SiteWork {
            source_walks: 0,
            manifest_lines: 0,
            identity_reads: 1
        }
    );
    assert_eq!(
        read().0,
        SiteWork::default(),
        "kept while the index has not moved"
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(60));
}

/// A pause record carries the stack the page stopped at, so its read resolves
/// that stack, as a request's does.
#[test]
fn a_pause_record_is_decoded_and_its_stack_resolves() {
    let source = "function outer() {\n  debugger;\n}\nouter();\n";
    let position = source.find("debugger").unwrap() as u32;
    let start = source.find("()").unwrap() as u32;
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let top = frame(1, 0, 7, position, start);
    let frames = stack_artifact(1, std::slice::from_ref(&top), &[], &[]);
    let mut paused = record_bytes(1, 1, 1, 0, Sha256::digest(&frames).into());
    paused[64..80].copy_from_slice(&top);
    paused[80] = 5;
    paused[82] = 1;
    paused[88] = 4;
    let mut resumed = vec![1, 0, 128, 0, 2, 0x08, 0, 0];
    resumed.resize(128, 0);
    (resumed[80], resumed[84], resumed[88]) = (1, 250, 4);
    let mut refused = resumed.clone();
    refused[80] = 9;
    write_store(
        &store,
        &[
            store_event(
                1,
                "network",
                "script_identity",
                &identity_bytes(1, 0x10, 7, (0, 0), 99, source.as_bytes()),
            ),
            store_event(2, "runtime", "debugger_paused", &paused),
            store_event(3, "runtime", "debugger_resumed", &resumed),
            store_event(4, "runtime", "debugger_resumed", &refused),
        ],
    );
    let artifacts = root.path().join("artifacts");
    let script = source_artifact(&artifacts, "2", "https://app.example.test/app.js", source);
    let sha = hex::encode(Sha256::digest(&frames));
    std::fs::write(artifacts.join(format!("blobs/{sha}.bin")), &frames).unwrap();
    let mut stack: Value = serde_json::from_str(&script).unwrap();
    for (key, value) in [
        ("artifact_id", json!("3")),
        ("kind", json!("stack")),
        ("byte_size", json!(frames.len())),
        ("sha256", json!(sha)),
        ("content_path", json!(format!("blobs/{sha}.bin"))),
    ] {
        stack[key] = value;
    }
    std::fs::write(
        artifacts.join("manifest.jsonl"),
        format!("{script}{stack}\n"),
    )
    .unwrap();
    let index = SharedIndex::new(&store);
    caught_up(&index);
    let events = event_indexes(&store);
    let read = |sequence| {
        observation_document(&store, &artifacts, &index, &events, Some(9), 42, sequence).unwrap()
    };
    let stopped = read(2);
    assert_eq!(stopped["status"], "recorded", "{stopped}");
    assert_eq!(stopped["observation"]["type"], "debugger_paused");
    assert_eq!(
        stopped["observation"]["detail"],
        json!({"reason": "debugger_statement", "frames": 1, "frames_truncated": false,
            "async_frames": 0, "lease_id": "4", "breakpoint_id": null})
    );
    let top = &stopped["frames"][0]["resolution"];
    assert_eq!(top["status"], "resolved", "{stopped}");
    assert_eq!(
        (&top["line"], &top["function_name"]),
        (&json!(2), &json!("outer"))
    );
    let ended = read(3);
    assert_eq!(ended["state"], "no_script", "{ended}");
    assert_eq!(ended["observation"]["detail"]["end"], "resume");
    assert_eq!(ended["observation"]["detail"]["paused_ms"], 250);
    assert_eq!(read(4)["status"], "malformed");

    let mut page: Vec<Value> = std::fs::read_to_string(&store)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let sites = std::sync::Mutex::new(ObservationSites::default());
    ObservationSites::annotate(&sites, &store, &artifacts, &index, &mut page, true);
    let shown = &page[1]["debugger_observation"];
    assert_eq!(shown["detail"], stopped["observation"]["detail"]);
    assert_eq!(shown["site"], Value::Null);
    assert_eq!(
        shown["stack_read"],
        json!({"session_id": "9", "process_id": 42, "observation_sequence": "2"})
    );
    assert_eq!(
        page[3]["debugger_observation"],
        json!({"status": "invalid"})
    );
    for event in &page[1..] {
        crate::validation::schema(
            "DebuggerObservationDecode",
            &event["debugger_observation"],
            500,
        )
        .unwrap();
    }
    // By their own type the state's read lists them; the default one does not.
    let recent = |kind| {
        crate::debugger_observation::recent(
            &store,
            &crate::debugger_observation::Query {
                kind,
                ..Default::default()
            },
        )
        .unwrap()
        .records
        .len()
    };
    assert_eq!(recent(Some("debugger_paused")), 1);
    assert_eq!(recent(None), 0);
}
