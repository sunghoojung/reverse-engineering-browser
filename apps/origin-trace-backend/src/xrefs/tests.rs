//! Cross-references over fixture stores: request, reuse, Wasm function and VM
//! handler selections, gaps, paging, malformed records and cancellation.
use super::row::operation;
use super::*;
use crate::app::Query;
use sha2::Digest;
use std::io::Write;
use wasmparser::{Parser, Payload};

struct Fixture {
    _dir: tempfile::TempDir,
    stores: Stores,
}

fn event(sequence: u64, fields: Value) -> Value {
    let mut event = json!({"protocol_version":3,"session_id":"7","process_id":42,
        "sequence_number":sequence.to_string(),"monotonic_time_ns":sequence.to_string(),
        "navigation_id":"1","frame_id":"2","artifact_id":"0","parent_event_id":"0",
        "request_id":"0","initiator_request_id":0,"initiator_process_id":0,
        "category":"network","type":"request_started","status_code":0,
        "payload_encoding":"hex","payload":""});
    for (key, value) in fields.as_object().unwrap() {
        event[key] = value.clone();
    }
    event
}

fn fixture(events: &[Value], manifest: &[Value]) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("events.jsonl");
    let mut file = std::fs::File::create(&store).unwrap();
    for event in events {
        writeln!(file, "{event}").unwrap();
    }
    let artifacts = dir.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let mut file = std::fs::File::create(artifacts.join("manifest.jsonl")).unwrap();
    for artifact in manifest {
        writeln!(file, "{artifact}").unwrap();
    }
    Fixture {
        stores: Stores {
            events: store,
            artifacts,
        },
        _dir: dir,
    }
}

fn query(raw: &str) -> XrefQuery {
    XrefQuery::parse(&Query::new(raw)).unwrap()
}

fn page(fixture: &Fixture, cursors: &Cursors, raw: &str) -> Value {
    run(
        &query(raw),
        &fixture.stores,
        cursors,
        None,
        &AtomicBool::new(false),
    )
    .unwrap()
}

#[test]
fn a_request_lists_its_initiator_and_lifecycle_and_names_a_missing_initiator() {
    let events = [
        event(
            1,
            json!({"process_id":9,"request_id":"5","type":"request_initiated"}),
        ),
        event(
            2,
            json!({"request_id":"5","initiator_process_id":9,"initiator_request_id":5}),
        ),
        event(
            3,
            json!({"request_id":"5","type":"response_completed","status_code":200}),
        ),
        event(
            4,
            json!({"parent_event_id":"3","category":"artifact","type":"artifact_captured","artifact_id":"11"}),
        ),
        event(8, json!({"request_id":"6"})),
    ];
    let fixture = fixture(&events, &[]);
    let cursors = Cursors::default();
    let document = page(
        &fixture,
        &cursors,
        "kind=request&session_id=7&process_id=42&sequence_number=2&request_id=5",
    );
    assert_eq!(document["selection"]["status"], "resolved");
    assert_eq!(document["counts"]["in"]["total"], 1);
    assert_eq!(
        document["pages"]["in"]["rows"][0]["kind"],
        "request_initiator"
    );
    assert_eq!(
        document["pages"]["in"]["rows"][0]["evidence"]["process_id"],
        9
    );
    assert_eq!(
        document["pages"]["in"]["rows"][0]["ids"]["sequence_number"],
        "1"
    );
    let out = document["pages"]["out"]["rows"].as_array().unwrap();
    assert_eq!(out.len(), 2);
    assert_eq!(out[0]["kind"], "request_event");
    assert_eq!(out[0]["detail"], "status 200");
    assert_eq!(out[1]["kind"], "response_artifact");
    assert_eq!(document["gaps"]["in"], json!([]));
    let orphan = page(
        &fixture,
        &Cursors::default(),
        "kind=request&session_id=7&process_id=42&sequence_number=8&request_id=6",
    );
    assert_eq!(orphan["counts"]["in"]["total"], 0);
    assert_eq!(orphan["gaps"]["in"][0]["reason"], "no-initiator-stack");
}

// A version 2 memory_cache_reuse names its source request in the initiator
// fields; it is the reused response, never the reuse's initiator.
#[test]
fn a_reuse_names_its_reused_request_not_an_initiator() {
    let reuse = |sequence: u64, source: u64| {
        event(
            sequence,
            json!({"process_id":61,"request_id":"21","type":"memory_cache_reuse",
                "initiator_process_id":61,"initiator_request_id":source}),
        )
    };
    let events = vec![
        event(
            1,
            json!({"process_id":61,"request_id":"20","type":"request_initiated"}),
        ),
        reuse(2, 20),
    ];
    let store = fixture(&events, &[]);
    let document = page(
        &store,
        &Cursors::default(),
        "kind=request&session_id=7&process_id=61&sequence_number=2&request_id=21",
    );
    let rows = document["pages"]["in"]["rows"].as_array().unwrap();
    assert!(
        rows.iter().all(|row| row["kind"] != "request_initiator"),
        "{rows:?}"
    );
    assert_eq!(rows[0]["kind"], "reused_response");
    assert_eq!(rows[0]["name"], "Reused response of");
    assert_eq!(rows[0]["ids"]["request_id"], "20");
    let reasons = |document: &Value| {
        document["gaps"]["in"]
            .as_array()
            .unwrap()
            .iter()
            .map(|gap| gap["reason"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(reasons(&document), ["no-initiator-stack"]);
    // A source that is not retained is named as that, never as a lost initiator.
    let missing = fixture(&[reuse(2, 30)], &[]);
    let document = page(
        &missing,
        &Cursors::default(),
        "kind=request&session_id=7&process_id=61&sequence_number=2&request_id=21",
    );
    assert_eq!(document["counts"]["in"]["total"], 0);
    assert_eq!(
        reasons(&document),
        ["no-initiator-stack", "reused-source-not-retained"]
    );
    // As in the request index, the source must have the reuse's host and
    // have started before it.
    let hosted = |sequence: u64, host: &[u8]| {
        let mut payload = vec![0u8; 128];
        payload[..8].copy_from_slice(&[2, 0, 128, 0, 2, 4, host.len() as u8, 0]);
        payload[8..8 + host.len()].copy_from_slice(host);
        let mut event = reuse(sequence, 20);
        event["flags"] = json!(0);
        event["scheme_class"] = json!(1);
        event["payload"] = json!(hex::encode(payload));
        event
    };
    let initiated = |sequence: u64, host: &str| {
        event(
            sequence,
            json!({"process_id":61,"request_id":"20","type":"request_initiated",
                "payload":hex::encode(format!("GET {host}"))}),
        )
    };
    let query = |sequence: u64| {
        format!("kind=request&session_id=7&process_id=61&sequence_number={sequence}&request_id=21")
    };
    let same = fixture(&[initiated(1, "a.test"), hosted(2, b"a.test")], &[]);
    let document = page(&same, &Cursors::default(), &query(2));
    assert_eq!(
        document["pages"]["in"]["rows"][0]["kind"],
        "reused_response"
    );
    for (events, sequence, words) in [
        (
            vec![initiated(1, "b.test"), hosted(2, b"a.test")],
            2,
            "was requested from another host",
        ),
        (
            vec![hosted(1, b"a.test"), initiated(2, "a.test")],
            1,
            "started after this reuse",
        ),
    ] {
        let store = fixture(&events, &[]);
        let document = page(&store, &Cursors::default(), &query(sequence));
        assert_eq!(document["counts"]["in"]["total"], 0, "{words}");
        assert_eq!(
            reasons(&document),
            ["no-initiator-stack", "reused-source-not-this-load"],
            "{words}"
        );
        assert!(
            document["gaps"]["in"][1]["detail"]
                .as_str()
                .unwrap()
                .contains(words),
            "{words}"
        );
    }
}

#[test]
fn unknown_and_mismatched_selections_are_states_not_errors() {
    let fixture = fixture(&[event(2, json!({"request_id":"5"}))], &[]);
    let cursors = Cursors::default();
    let missing = page(
        &fixture,
        &cursors,
        "kind=request&session_id=7&process_id=42&sequence_number=99&request_id=5",
    );
    assert_eq!(missing["selection"]["status"], "unavailable");
    assert_eq!(missing["selection"]["reason"], "not-retained");
    let wrong = page(
        &fixture,
        &cursors,
        "kind=request&session_id=7&process_id=42&sequence_number=2&request_id=6",
    );
    assert_eq!(wrong["selection"]["reason"], "identity-mismatch");
    assert!(XrefQuery::parse(&Query::new("kind=request&session_id=abc")).is_err());
    assert!(XrefQuery::parse(&Query::new("kind=unknown&session_id=1")).is_err());
    assert!(
        XrefQuery::parse(&Query::new(
            "kind=api&session_id=1&process_id=1&sequence_number=1&bogus=1"
        ))
        .is_err()
    );
}

#[test]
fn filtering_and_paging_over_a_large_selection_hold_only_one_window() {
    let payload = hex::encode("HTMLCanvasElement.toDataURL");
    // Sized for a debug test; the release proof runs at 100,000+ links.
    const LINKS: u64 = 12_000;
    let events: Vec<Value> = (1..=LINKS)
        .map(|sequence| {
            event(
                sequence,
                json!({"category":"canvas","type":"api_call","payload":payload,
                "frame_id": (sequence % 7).to_string()}),
            )
        })
        .collect();
    let fixture = fixture(&events, &[]);
    let cursors = Cursors::default();
    let raw = "kind=api&session_id=7&process_id=42&sequence_number=5";
    let first = page(&fixture, &cursors, &format!("{raw}&limit=64"));
    assert_eq!(first["counts"]["in"]["total"], LINKS);
    assert_eq!(first["pages"]["in"]["rows"].as_array().unwrap().len(), 64);
    assert_eq!(first["gaps"]["in"][0]["reason"], "no-dispatch-sample");
    let snapshot = first["snapshot"].as_str().unwrap().to_owned();
    let later = page(
        &fixture,
        &cursors,
        &format!("{raw}&direction=in&limit=64&offset=10000&snapshot={snapshot}"),
    );
    let rows = later["pages"]["in"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 64);
    assert_eq!(rows[0]["ids"]["sequence_number"], "10001");
    assert_eq!(later["pages"]["in"]["returned"], 64);
    assert_eq!(later["pages"]["in"]["next_offset"], 10_064);
    assert_eq!(later["counts"]["in"]["total"], LINKS);
    let filtered = page(
        &fixture,
        &Cursors::default(),
        &format!("{raw}&filter=FRAME%205"),
    );
    assert_eq!(filtered["counts"]["in"]["total"], LINKS);
    assert_eq!(filtered["counts"]["in"]["matching"], 1714);
    assert!(
        filtered["pages"]["in"]["rows"][0]["name"]
            .as_str()
            .unwrap()
            .contains("frame 5")
    );
}

/// A page that may read fewer than 1,024 records: the reader looks at the
/// cancel flag that often, so a longer read of a cancelled request fails.
fn short_page(fixture: &Fixture, cursors: &Cursors, raw: &str) -> Value {
    run(
        &query(raw),
        &fixture.stores,
        cursors,
        None,
        &AtomicBool::new(true),
    )
    .unwrap_or_else(|error| panic!("{raw}: {}", error.message))
}

/// One request among thousands of others: the renderer request that started
/// it, then its lifecycle and children, with other requests in between.
fn request_among_others(others: u64) -> (Vec<Value>, u64) {
    let other = |sequence: u64| {
        event(
            sequence,
            json!({"request_id": (900 + sequence).to_string()}),
        )
    };
    let mut events: Vec<Value> = (1..=others).map(other).collect();
    let mut next = others + 1;
    let mut add = |fields: Value| {
        events.push(event(next, fields));
        events.push(other(next + 1));
        next += 2;
        next - 2
    };
    add(json!({"process_id":9,"request_id":"5","type":"request_initiated"}));
    let root = add(json!({"request_id":"5","initiator_process_id":9,"initiator_request_id":5}));
    for _ in 0..6 {
        add(json!({"request_id":"5","type":"response_started","status_code":200}));
        add(json!({"category":"storage","type":"cookie_write","parent_event_id":root.to_string()}));
    }
    events.extend((next..next + others).map(other));
    (events, root)
}

/// Every page of a selection is a slice of its whole list, and says how many
/// rows it holds.
fn assert_pages_are_slices(fixture: &Fixture, raw: &str) {
    let whole = page(fixture, &Cursors::default(), &format!("{raw}&limit=512"));
    let list = |direction: &str| whole["pages"][direction]["rows"].as_array().unwrap();
    let longest = list("in").len().max(list("out").len());
    let cursors = Cursors::default();
    page(fixture, &cursors, &format!("{raw}&limit=1"));
    for limit in 1..=longest + 1 {
        for offset in 0..=longest + 1 {
            for direction in ["both", "in", "out"] {
                let raw = format!("{raw}&direction={direction}&limit={limit}&offset={offset}");
                let answer = page(fixture, &cursors, &raw);
                assert_eq!(answer["counts"], whole["counts"], "{raw}");
                for key in ["in", "out"] {
                    let answered = &answer["pages"][key];
                    if direction != "both" && direction != key {
                        assert!(answered.is_null(), "{raw}");
                        continue;
                    }
                    let expected: Vec<Value> =
                        list(key).iter().skip(offset).take(limit).cloned().collect();
                    assert_eq!(answered["returned"], expected.len(), "{raw} {key}");
                    let next = offset + expected.len();
                    let next = (next < list(key).len()).then_some(next);
                    assert_eq!(answered["next_offset"], json!(next), "{raw} {key}");
                    assert_eq!(answered["rows"], Value::Array(expected), "{raw} {key}");
                }
            }
        }
    }
}

#[test]
fn a_later_page_reads_only_to_its_last_row_in_both_directions() {
    let (events, root) = request_among_others(3000);
    let fixture = fixture(&events, &[]);
    let raw =
        format!("kind=request&session_id=7&process_id=42&sequence_number={root}&request_id=5");
    let cursors = Cursors::default();
    let first = page(&fixture, &cursors, &format!("{raw}&limit=4"));
    assert_eq!(first["counts"]["in"]["total"], 1);
    assert_eq!(first["counts"]["out"]["total"], 12);
    // The same page, the next one, a page with room left and one past the end:
    // none reads the thousands of records before or after the rows.
    let same = short_page(&fixture, &cursors, &format!("{raw}&limit=4"));
    assert_eq!(same, first);
    for (window, rows) in [
        ("limit=4&offset=4", (0, 4)),
        ("limit=128", (1, 12)),
        ("limit=128&direction=in", (1, 0)),
        ("limit=128&direction=out", (0, 12)),
        ("limit=4&offset=500", (0, 0)),
    ] {
        let page = short_page(&fixture, &cursors, &format!("{raw}&{window}"));
        for (direction, rows) in [("in", rows.0), ("out", rows.1)] {
            let returned = page["pages"][direction]["returned"].as_u64().unwrap_or(0);
            assert_eq!(returned, rows, "{window} {direction}");
        }
        assert_eq!(page["coverage"], first["coverage"]);
    }
    assert_pages_are_slices(&fixture, &raw);
}

#[test]
fn a_page_deep_in_a_long_list_starts_at_a_cursor_near_it() {
    let events: Vec<Value> = (1..=7_000)
        .map(|sequence| {
            event(
                sequence,
                json!({"category":"canvas","type":"api_call","payload":"41"}),
            )
        })
        .collect();
    let fixture = fixture(&events, &[]);
    let cursors = Cursors::default();
    let raw = "kind=api&session_id=7&process_id=42&sequence_number=5";
    page(&fixture, &cursors, raw);
    for offset in [0, ANCHOR_ROWS, ANCHOR_ROWS * 2 + 500, ANCHOR_ROWS * 3] {
        let page = short_page(
            &fixture,
            &cursors,
            &format!("{raw}&limit=64&offset={offset}"),
        );
        let rows = page["pages"]["in"]["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 64);
        assert_eq!(rows[0]["ids"]["sequence_number"], (offset + 1).to_string());
    }
}

#[test]
fn a_page_its_deadline_cut_short_says_so() {
    let mut events: Vec<Value> = (1..=5_000)
        .map(|sequence| event(sequence, json!({"request_id": "6"})))
        .collect();
    for sequence in [5, 4_900] {
        events[sequence as usize - 1] = event(sequence, json!({"request_id": "5"}));
    }
    events[0] = event(1, json!({"request_id": "5"}));
    let fixture = fixture(&events, &[]);
    let query = query("kind=request&session_id=7&process_id=42&sequence_number=1&request_id=5");
    let cursors = Cursors::default();
    let read = |deadline: Instant| {
        run_until(
            deadline,
            &query,
            &fixture.stores,
            &cursors,
            None,
            &AtomicBool::new(false),
        )
        .unwrap()
    };
    let whole = read(Instant::now() + SCAN_DEADLINE);
    assert_eq!(whole["pages"]["out"]["returned"], 2);
    assert_eq!(whole["coverage"]["status"], "complete");
    let cut = read(Instant::now());
    assert_eq!(cut["counts"], whole["counts"]);
    assert_eq!(cut["pages"]["out"]["returned"], 1);
    assert_eq!(cut["coverage"]["status"], "partial");
    assert_eq!(cut["coverage"]["reason"], "scan-deadline");
    // Its next page begins at the row it lacks.
    assert_eq!(whole["pages"]["out"]["next_offset"], Value::Null);
    assert_eq!(cut["pages"]["out"]["next_offset"], 1);
    // The next answer is not marked by the one that ran out of time.
    assert_eq!(read(Instant::now() + SCAN_DEADLINE), whole);
    // Nor is it held to the totals of a first page that did.
    cursors.clear();
    assert_ne!(read(Instant::now())["counts"], whole["counts"]);
    assert_eq!(read(Instant::now() + SCAN_DEADLINE), whole);
}

#[test]
fn a_list_its_deadline_left_uncounted_is_still_walked_to_its_end() {
    let mut events: Vec<Value> = (1..=5_000)
        .map(|sequence| event(sequence, json!({"request_id": "6"})))
        .collect();
    for sequence in [1, 5, 4_900] {
        events[sequence as usize - 1] = event(sequence, json!({"request_id": "5"}));
    }
    let fixture = fixture(&events, &[]);
    let cursors = Cursors::default();
    let mut deadline = Instant::now();
    let mut next = json!(0);
    let mut walked = Vec::new();
    while let Some(offset) = next.as_u64() {
        let query = query(&format!(
            "kind=request&session_id=7&process_id=42&sequence_number=1&request_id=5&limit=1&offset={offset}"
        ));
        let cancel = AtomicBool::new(false);
        let answer = run_until(deadline, &query, &fixture.stores, &cursors, None, &cancel).unwrap();
        assert_eq!(answer["counts"]["out"]["matching"], 1);
        let page = &answer["pages"]["out"];
        walked.extend(page["rows"].as_array().unwrap().clone());
        next = page["next_offset"].clone();
        deadline = Instant::now() + SCAN_DEADLINE;
    }
    let walked: Vec<_> = walked
        .iter()
        .map(|row| row["ids"]["sequence_number"].as_str().unwrap())
        .collect();
    assert_eq!(walked, ["5", "4900"]);
}

#[test]
fn totals_follow_a_store_that_grows_between_pages() {
    let (events, root) = request_among_others(10);
    let fixture = fixture(&events, &[]);
    let raw =
        format!("kind=request&session_id=7&process_id=42&sequence_number={root}&request_id=5");
    let cursors = Cursors::default();
    let first = page(&fixture, &cursors, &format!("{raw}&limit=4"));
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&fixture.stores.events)
        .unwrap();
    for sequence in [900, 901] {
        let end = event(
            sequence,
            json!({"request_id":"5","type":"request_completed","status_code":200}),
        );
        writeln!(file, "{end}").unwrap();
    }
    drop(file);
    // A page of the first list keeps its totals and rows.
    let old = first["snapshot"].as_str().unwrap();
    let pinned = page(
        &fixture,
        &cursors,
        &format!("{raw}&limit=4&offset=10&snapshot={old}"),
    );
    assert_eq!(pinned["snapshot"], first["snapshot"]);
    assert_eq!(pinned["counts"], first["counts"]);
    assert_eq!(pinned["pages"]["out"]["returned"], 2);
    // A page of the store as it is now counts what was added.
    let grown = page(&fixture, &cursors, &format!("{raw}&limit=4&offset=10"));
    assert_ne!(grown["snapshot"], first["snapshot"]);
    assert_eq!(grown["counts"]["out"]["total"], 14);
    let rows = grown["pages"]["out"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[3]["ids"]["sequence_number"], "901");
}

#[test]
fn a_malformed_record_is_counted_and_cancellation_stops_the_scan() {
    let mut events = vec![event(
        1,
        json!({"category":"canvas","type":"api_call","payload":"41"}),
    )];
    events.extend((2..2200u64).map(|sequence| {
        event(
            sequence,
            json!({"category":"canvas","type":"api_call","payload":"41"}),
        )
    }));
    let fixture = fixture(&events, &[]);
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&fixture.stores.events)
        .unwrap();
    writeln!(file, "{{\"payload\":\"41\" not json").unwrap();
    drop(file);
    let cursors = Cursors::default();
    let document = page(
        &fixture,
        &cursors,
        "kind=api&session_id=7&process_id=42&sequence_number=1",
    );
    assert_eq!(document["coverage"]["malformed_records"], 1);
    assert_eq!(document["counts"]["in"]["total"], 2199);
    let cancelled = AtomicBool::new(true);
    let result = run(
        &query("kind=api&session_id=7&process_id=42&sequence_number=1&filter=x"),
        &Stores {
            events: fixture.stores.events.clone(),
            artifacts: fixture.stores.artifacts.clone(),
        },
        &Cursors::default(),
        None,
        &cancelled,
    );
    assert_eq!(result.err().map(|error| error.status), Some(499));
}

fn dispatch_observation(sequence: u64, function: u32, caller: u32) -> Value {
    let mut payload = [0u8; 128];
    payload[0] = 3;
    payload[2] = 128;
    payload[4..8].copy_from_slice(&function.to_le_bytes());
    payload[8..12].copy_from_slice(&40u32.to_le_bytes());
    payload[12..16].copy_from_slice(&1u32.to_le_bytes());
    payload[16..20].copy_from_slice(&3u32.to_le_bytes());
    payload[32] = 1;
    payload[36..40].copy_from_slice(&caller.to_le_bytes());
    event(
        sequence,
        json!({"category":"vm","type":"wasm_dispatch_observation","artifact_id":"11","flags":0,
            "payload_size":128,"payload_truncated":false,"payload":hex::encode(payload)}),
    )
}

#[test]
fn a_wasm_function_lists_static_calls_exports_and_sampled_callers() {
    let bytes = wat::parse_str(
        r#"(module
              (import "env" "host" (func $host))
              (func $inner (export "inner") call $host)
              (func $outer (export "outer") call $inner call $host))"#,
    )
    .unwrap();
    let hash = hex::encode(sha2::Sha256::digest(&bytes));
    let manifest = json!({"protocol_version":1,"artifact_id":"11","session_id":"7","navigation_id":"1","frame_id":"2",
        "parent_artifact_id":"0","creator_event_id":"0","execution_context_id":"1","capture_origin":"unknown",
        "kind":"wasm","url":"https://synthetic.test/m.wasm","mime_type":"application/wasm",
        "byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    let events = [
        dispatch_observation(1, 1, 2),
        event(
            2,
            json!({"parent_event_id":"1","category":"canvas","type":"api_call","payload":hex::encode("fillText")}),
        ),
        dispatch_observation(3, 2, 1),
    ];
    let fixture = fixture(&events, &[manifest]);
    std::fs::create_dir_all(fixture.stores.artifacts.join("blobs")).unwrap();
    std::fs::write(
        fixture.stores.artifacts.join(format!("blobs/{hash}.bin")),
        &bytes,
    )
    .unwrap();
    let mut bodies = Vec::new();
    for payload in Parser::new(0).parse_all(&bytes) {
        if let Payload::CodeSectionEntry(body) = payload.unwrap() {
            bodies.push(body.range().start);
        }
    }
    let cursors = Cursors::default();
    let document = page(
        &fixture,
        &cursors,
        &format!(
            "kind=artifact&session_id=7&artifact_id=11&byte_offset={}",
            bodies[0]
        ),
    );
    assert_eq!(document["selection"]["label"], "inner");
    let incoming = document["pages"]["in"]["rows"].as_array().unwrap();
    let kinds: Vec<_> = incoming
        .iter()
        .map(|row| row["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["wasm_export", "wasm_call", "direct_caller"]);
    assert_eq!(incoming[1]["name"], "outer");
    assert_eq!(incoming[2]["name"], "outer");
    let outgoing = document["pages"]["out"]["rows"].as_array().unwrap();
    let kinds: Vec<_> = outgoing
        .iter()
        .map(|row| row["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["wasm_call", "host_link", "direct_caller"]);
    assert_eq!(outgoing[0]["name"], "env.host");
    assert_eq!(outgoing[1]["name"], "fillText");
    assert_eq!(document["gaps"]["in"][0]["reason"], "no-creator-event");
    // Rows known from the module come before those read from events.
    assert_pages_are_slices(
        &fixture,
        &format!(
            "kind=artifact&session_id=7&artifact_id=11&byte_offset={}",
            bodies[0]
        ),
    );
    let module_level = page(
        &fixture,
        &Cursors::default(),
        "kind=artifact&session_id=7&artifact_id=11",
    );
    let rows = module_level["pages"]["out"]["rows"].as_array().unwrap();
    assert_eq!(rows[0]["kind"], "wasm_import");
    assert_eq!(rows[0]["name"], "env.host");
    assert_eq!(module_level["counts"]["in"]["matching"], 2);
}

/// An artifact a renderer made names its creator record by the renderer's
/// process (the result event's initiator_process_id) and sequence. Another
/// process has a record with the same sequence number, and the lookup must not
/// take it for the creator.
#[test]
fn a_renderer_artifact_finds_its_creator_in_the_renderer_process() {
    let creator = event(
        5,
        json!({"process_id":31,"category":"artifact","type":"script_compiled"}),
    );
    let decoy = event(5, json!({"process_id":42,"category":"network"}));
    let capture = event(
        9,
        json!({"category":"artifact","type":"artifact_captured","artifact_id":"11",
            "parent_event_id":"5","initiator_process_id":31}),
    );
    let manifest = |origin: &str, creator: &str| {
        json!({"protocol_version":1,"artifact_id":"11","session_id":"7","navigation_id":"1","frame_id":"2",
            "parent_artifact_id":"0","creator_event_id":creator,"execution_context_id":"1","capture_origin":origin,
            "kind":"wasm","url":"https://synthetic.test/m.wasm","mime_type":"application/wasm",
            "byte_size":8,"sha256":"a".repeat(64),"sensitive":false,"content_path":format!("blobs/{}.bin","a".repeat(64))})
    };
    let creator_row = |origin: &str| {
        let fixture = fixture(
            &[decoy.clone(), creator.clone(), capture.clone()],
            &[manifest(origin, "5")],
        );
        let document = page(
            &fixture,
            &Cursors::default(),
            "kind=artifact&session_id=7&artifact_id=11",
        );
        document["pages"]["in"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["kind"] == "artifact_creator")
            .cloned()
    };
    let row = creator_row("webassembly_compile").expect("the renderer's record is the creator");
    assert_eq!(row["operation"], "script_compiled");
    // A browser creator shares the result event's process, and its
    // initiator_process_id names a renderer request, not the creator.
    let row = creator_row("network_response").expect("the browser's record is the creator");
    assert_eq!(row["operation"], "request_started");
}

fn indirect_observation(sequence: u64, function: u32, resolution: u32, callee: u32) -> Value {
    let mut payload = [0u8; 128];
    payload[..4].copy_from_slice(&[1, 0, 128, 0]);
    for (at, value) in [
        (4, function),
        (8, 40),
        (12, 0),
        (16, 3),
        (20, callee),
        (24, resolution),
    ] {
        payload[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    event(
        sequence,
        json!({"category":"vm","type":"wasm_indirect_observation","artifact_id":"11","flags":0,
            "payload_size":128,"payload_truncated":false,"payload":hex::encode(payload)}),
    )
}

// An indirect call names a callee only when its entry resolved in this
// instance. A foreign or null entry records index 0, which is not function
// 0 (the import here), so it is labeled by its resolution, never named.
#[test]
fn unresolved_indirect_calls_name_no_function() {
    let bytes = wat::parse_str(
        r#"(module
              (import "env" "host" (func $host))
              (func $inner (export "inner"))
              (func $outer (export "outer")))"#,
    )
    .unwrap();
    let hash = hex::encode(sha2::Sha256::digest(&bytes));
    let manifest = json!({"protocol_version":1,"artifact_id":"11","session_id":"7","navigation_id":"1","frame_id":"2",
        "parent_artifact_id":"0","creator_event_id":"0","execution_context_id":"1","capture_origin":"unknown",
        "kind":"wasm","url":"https://synthetic.test/m.wasm","mime_type":"application/wasm",
        "byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    // Resolutions: 0 resolved, 1 null, 3 foreign.
    let events = [
        indirect_observation(1, 1, 0, 2),
        indirect_observation(2, 1, 3, 0),
        indirect_observation(3, 1, 1, 0),
    ];
    let fixture = fixture(&events, &[manifest]);
    std::fs::create_dir_all(fixture.stores.artifacts.join("blobs")).unwrap();
    std::fs::write(
        fixture.stores.artifacts.join(format!("blobs/{hash}.bin")),
        &bytes,
    )
    .unwrap();
    let bodies: Vec<usize> = Parser::new(0)
        .parse_all(&bytes)
        .filter_map(|payload| match payload.unwrap() {
            Payload::CodeSectionEntry(body) => Some(body.range().start),
            _ => None,
        })
        .collect();
    let document = page(
        &fixture,
        &Cursors::default(),
        &format!(
            "kind=artifact&session_id=7&artifact_id=11&byte_offset={}",
            bodies[0]
        ),
    );
    let outgoing: Vec<&Value> = document["pages"]["out"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["kind"] == "indirect_call")
        .collect();
    assert_eq!(outgoing.len(), 3, "{outgoing:?}");
    assert_eq!(outgoing[0]["name"], "outer");
    assert_eq!(outgoing[0]["function_index"], 2);
    assert_eq!(outgoing[1]["name"], "foreign callee");
    assert_eq!(outgoing[2]["name"], "null callee");
    for row in &outgoing[1..] {
        assert!(row.get("function_index").is_none(), "{row}");
    }
    // Selecting the import (function 0) by its entry finds no indirect
    // caller at all: the foreign and null entries record index 0 too.
    let import_offset = Parser::new(0)
        .parse_all(&bytes)
        .find_map(|payload| match payload.unwrap() {
            Payload::ImportSection(reader) => reader
                .into_iter_with_offsets()
                .next()
                .map(|entry| entry.unwrap().0),
            _ => None,
        })
        .unwrap();
    let import = page(
        &fixture,
        &Cursors::default(),
        &format!("kind=artifact&session_id=7&artifact_id=11&byte_offset={import_offset}"),
    );
    assert_eq!(import["selection"]["function_index"], 0, "{import}");
    let callers: Vec<&Value> = import["pages"]["in"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["kind"] == "indirect_call")
        .collect();
    assert!(callers.is_empty(), "{callers:?}");
}

#[test]
fn a_module_without_samples_names_the_gap() {
    let bytes = wat::parse_str(r#"(module (func (export "f")))"#).unwrap();
    let hash = hex::encode(sha2::Sha256::digest(&bytes));
    let manifest = json!({"protocol_version":1,"artifact_id":"11","session_id":"7","navigation_id":"1","frame_id":"2",
        "parent_artifact_id":"0","creator_event_id":"0","execution_context_id":"1","capture_origin":"unknown",
        "kind":"wasm","url":"https://synthetic.test/m.wasm","mime_type":"application/wasm",
        "byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    let fixture = fixture(
        &[event(1, json!({"category":"canvas","type":"api_call"}))],
        &[manifest],
    );
    std::fs::create_dir_all(fixture.stores.artifacts.join("blobs")).unwrap();
    std::fs::write(
        fixture.stores.artifacts.join(format!("blobs/{hash}.bin")),
        &bytes,
    )
    .unwrap();
    let mut body = 0;
    for payload in Parser::new(0).parse_all(&bytes) {
        if let Payload::CodeSectionEntry(entry) = payload.unwrap() {
            body = entry.range().start;
        }
    }
    let document = page(
        &fixture,
        &Cursors::default(),
        &format!("kind=artifact&session_id=7&artifact_id=11&byte_offset={body}"),
    );
    let reasons: Vec<_> = document["gaps"]["in"]
        .as_array()
        .unwrap()
        .iter()
        .map(|gap| gap["reason"].as_str().unwrap())
        .collect();
    assert!(reasons.contains(&"no-dispatch-samples"));
    // Beside a complete recording's configuration the same gap says why.
    std::fs::write(
        fixture
            .stores
            .events
            .with_file_name("capture-configuration-v1.json"),
        json!({"complete_recording":true,
            "captures":{"wasm_dispatch":false,"wasm_call_indirect":false}})
        .to_string(),
    )
    .unwrap();
    let recorded = page(
        &fixture,
        &Cursors::default(),
        &format!("kind=artifact&session_id=7&artifact_id=11&byte_offset={body}"),
    );
    let detail = recorded["gaps"]["in"]
        .as_array()
        .unwrap()
        .iter()
        .find(|gap| gap["reason"] == "no-dispatch-samples")
        .unwrap()["detail"]
        .clone();
    assert_eq!(
        detail,
        crate::session_completeness::files::SAMPLES_LEFT_TO_RECORDING
    );
}

#[test]
fn a_vm_handler_links_only_children_of_its_retained_samples() {
    let events = [
        event(2, json!({"category":"vm","type":"wasm_guest_dispatch"})),
        event(
            3,
            json!({"parent_event_id":"2","category":"canvas","type":"api_call","payload":hex::encode("fillText")}),
        ),
        event(
            4,
            json!({"parent_event_id":"9","category":"canvas","type":"api_call","payload":hex::encode("fillRect")}),
        ),
    ];
    let fixture = fixture(&events, &[]);
    let workspace = json!({"workspaces":[{
        "interpreter_artifact_id":"33","source_artifact_sha256":"a".repeat(64),"sample_count":1,
        "handlers":[{"source":{"byte_offset":12,"byte_size":4},"opcode":1,"label":"push"}],
        "samples":[{"opcode":1,"event":{"session_id":"7","process_id":42,"sequence_number":"2"},"instruction_pointer":12,"instruction_pointer_units":"byte-offset"}]
    }]});
    let input = vm_handler_input(&workspace, "33", &"a".repeat(64), 12, 4);
    assert!(input.found);
    let raw = format!(
        "kind=vm_handler&session_id=7&artifact_id=33&sha256={}&byte_offset=12&byte_size=4",
        "a".repeat(64)
    );
    let document = run(
        &query(&raw),
        &fixture.stores,
        &Cursors::default(),
        Some(input),
        &AtomicBool::new(false),
    )
    .unwrap();
    let waiting = run(
        &query(&raw),
        &fixture.stores,
        &Cursors::default(),
        Some(VmHandlerInput::not_ready()),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(waiting["selection"]["reason"], "analysis-not-ready");
    assert_eq!(document["selection"]["label"], "push");
    assert_eq!(document["counts"]["in"]["total"], 1);
    assert_eq!(
        document["pages"]["in"]["rows"][0]["kind"],
        "dispatch_sample"
    );
    assert_eq!(document["counts"]["out"]["total"], 1);
    assert_eq!(document["pages"]["out"]["rows"][0]["kind"], "host_link");
    assert_eq!(document["pages"]["out"]["rows"][0]["name"], "fillText");
    assert_eq!(
        operation(&event(9, json!({"type":"api_call","payload":""}))),
        "api_call"
    );
}
