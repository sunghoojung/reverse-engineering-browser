use super::*;
use crate::origin_trace::{RequestBodies, Retained, RetainedBody, check_selectors, trace};
use serde_json::json;
use std::sync::atomic::AtomicBool;

fn write(path: &Path, rows: &[Value], terminated: bool) {
    let mut text = rows
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    if terminated && !rows.is_empty() {
        text.push('\n');
    }
    std::fs::write(path, text).unwrap();
}

fn far() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

type Query = (String, Option<String>, Option<u32>, Option<String>);

fn query(case: &Value) -> Query {
    let query = &case["query"];
    let text = |key: &str| {
        query.get(key).map(|value| {
            value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned)
        })
    };
    (
        text("request_id").unwrap(),
        text("session_id"),
        query
            .get("root_process_id")
            .and_then(Value::as_u64)
            .map(|n| n as u32),
        text("root_sequence_number"),
    )
}

fn run(
    evidence: Result<impl origin_trace::Evidence>,
    bodies: &RequestBodies,
    query: &Query,
) -> Result<Value> {
    let (request, session, process, sequence) = query;
    check_selectors(request, session.as_deref(), *process, sequence.as_deref())?;
    trace(
        &mut evidence?,
        bodies,
        request,
        session.as_deref(),
        *process,
        sequence.as_deref(),
        &AtomicBool::new(false),
    )
}

/// Every shared case traces the same through the indexed stores as through
/// slices, refusals included, with the last records terminated or not. Only a
/// malformed queue-drop marker differs: slices refuse it, and a store, which
/// may hold one bad line among millions, names it and traces the rest.
#[test]
fn shared_cases_trace_the_same_through_the_stores() {
    let root = tempfile::tempdir().unwrap();
    let (events_path, edges_path) = (
        root.path().join("events.jsonl"),
        root.path().join("trace.jsonl"),
    );
    let (mut cases, mut named) = (0, 0);
    for fixture in [
        include_str!("../../assets/origin-trace-gap-cases.json"),
        include_str!("../../assets/origin-trace-invocation-cases.json"),
    ] {
        let fixture: Value = serde_json::from_str(fixture).unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let pick = |kind: &str| -> Vec<Value> {
                case[kind]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|key| fixture[kind][key.as_str().unwrap()].clone())
                    .collect()
            };
            let (events, edges) = (pick("events"), pick("edges"));
            let mut bodies = RequestBodies::new();
            for body in case["bodies"].as_array().into_iter().flatten() {
                let body = &fixture["bodies"][body.as_str().unwrap()];
                let parts: Vec<&str> = body["event"].as_str().unwrap().split(':').collect();
                bodies.insert(
                    (parts[0].into(), parts[1].parse().unwrap(), parts[2].into()),
                    RetainedBody::Read(hex::decode(body["hex"].as_str().unwrap()).unwrap()),
                );
            }
            let query = query(case);
            let sliced = run(Retained::new(&events, &edges, &[]), &bodies, &query);
            for terminated in [true, false] {
                write(&events_path, &events, terminated);
                write(&edges_path, &edges, terminated);
                let mut indexes = Indexes::new(
                    &events_path,
                    &edges_path,
                    &root.path().join("signals.jsonl"),
                );
                let stored = run(indexes.trace(root.path(), far()), &bodies, &query);
                match (&stored, &sliced) {
                    (Ok(stored), Ok(sliced)) => assert_eq!(stored, sliced, "{name}"),
                    (Err(stored), Err(sliced)) => {
                        assert_eq!(
                            (stored.status, &stored.message),
                            (sliced.status, &sliced.message),
                            "{name}"
                        )
                    }
                    (Ok(stored), Err(sliced)) => {
                        assert_eq!(sliced.status, 400, "{name}: {sliced:?}");
                        assert_eq!(stored["gaps"][0]["reason"], "capture_gap", "{name}");
                        let detail = stored["gaps"][0]["detail"].as_str().unwrap();
                        assert!(
                            detail.starts_with("1 line of the event store cannot be read: bytes "),
                            "{name}: {detail}"
                        );
                        named += 1;
                    }
                    _ => panic!("{name}: stores {stored:?}, slices {sliced:?}"),
                }
                indexes.discard().unwrap();
            }
            cases += 1;
        }
    }
    assert!(cases > 50 && named > 10, "{cases} {named}");
}

fn network(sequence: u64, request: u64, kind: &str) -> Value {
    json!({"protocol_version":3,"session_id":"7","sequence_number":sequence.to_string(),
        "monotonic_time_ns":(sequence * 10).to_string(),"process_id":42,"thread_id":0,"tab_id":0,
        "navigation_id":"0","frame_id":"0","artifact_id":"0","parent_event_id":"0",
        "request_id":request.to_string(),"payload_truncated":false,"category":"network",
        "type":kind,"payload_size":10,"payload_encoding":"hex","payload":hex::encode("GET a.test")})
}

fn parent(from: u64, to: u64, request: u64) -> Value {
    json!({"protocol_version":1,"session_id":"7","from_process_id":42,
        "from_sequence_number":from.to_string(),"to_process_id":42,
        "to_sequence_number":to.to_string(),"relation":"parent_event",
        "confidence":"observed","request_id":request.to_string(),"artifact_id":"0"})
}

fn traced(indexes: &mut Indexes, root: &Path, request: u64) -> Value {
    let mut evidence = indexes.trace(root, far()).unwrap();
    origin_trace::build(
        &mut evidence,
        &request.to_string(),
        None,
        None,
        None,
        root,
        &AtomicBool::new(false),
    )
    .unwrap()
}

fn steps(indexes: &mut Indexes, root: &Path, request: u64) -> Vec<String> {
    let document = traced(indexes, root, request);
    document["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| {
            step["event"]["sequence_number"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

/// The oldest request of a long store traces whole, appends are read on
/// the next trace, and a rewritten store is reindexed rather than misread.
#[test]
fn the_oldest_request_of_a_long_store_traces_and_the_index_follows_the_store() {
    let root = tempfile::tempdir().unwrap();
    let (events_path, edges_path) = (
        root.path().join("events.jsonl"),
        root.path().join("trace.jsonl"),
    );
    let mut events = vec![
        network(1, 0, "runtime_read"),
        network(2, 1, "request_started"),
    ];
    events[0]["category"] = json!("runtime");
    events.extend((3..40_003).map(|sequence| network(sequence, sequence, "request_started")));
    write(&events_path, &events, true);
    write(&edges_path, &[parent(2, 1, 1)], true);
    let mut indexes = Indexes::new(
        &events_path,
        &edges_path,
        &root.path().join("signals.jsonl"),
    );
    assert_eq!(steps(&mut indexes, root.path(), 1), ["2", "1"]);

    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&events_path)
        .unwrap();
    std::io::Write::write_all(
        &mut file,
        format!("{}\n", network(40_003, 50_000, "request_started")).as_bytes(),
    )
    .unwrap();
    assert_eq!(steps(&mut indexes, root.path(), 50_000), ["40003"]);

    write(&events_path, &[network(9, 1, "request_started")], true);
    assert_eq!(steps(&mut indexes, root.path(), 1), ["9"]);
    assert!(steps(&mut indexes, root.path(), 50_000).is_empty());

    indexes.discard().unwrap();
    for suffix in [EVENTS_SUFFIX, EDGES_SUFFIX] {
        assert!(!root.path().join(format!("events.jsonl{suffix}")).exists());
        assert!(!root.path().join(format!("trace.jsonl{suffix}")).exists());
    }
}

/// Past its deadline a trace refuses with how far indexing got and keeps
/// that progress. A line that is no record hides only itself: every trace,
/// also after a restart, names its bytes and reads the records around it.
#[test]
fn an_unindexed_store_is_refused_and_a_damaged_line_is_named() {
    let root = tempfile::tempdir().unwrap();
    let (events_path, edges_path) = (
        root.path().join("events.jsonl"),
        root.path().join("trace.jsonl"),
    );
    let events: Vec<Value> = (1..20_000)
        .map(|sequence| network(sequence, sequence, "request_started"))
        .collect();
    write(&events_path, &events, true);
    let mut indexes = Indexes::new(
        &events_path,
        &edges_path,
        &root.path().join("signals.jsonl"),
    );
    let refused = indexes.trace(root.path(), Instant::now()).err().unwrap();
    assert_eq!(refused.status, 503);
    assert_eq!(refused.reason.code, crate::error::Code::IndexUnavailable);
    assert!(
        refused.message.contains("still indexing"),
        "{}",
        refused.message
    );
    // Which names the store holds is not known yet either.
    let asked =
        crate::event_query::event_filter(&crate::app::Query::new("type=request_start")).unwrap();
    let refused = asked
        .unknown(indexes.event_names(Instant::now()).unwrap())
        .unwrap();
    assert_eq!(refused.status, 503);
    for said in [
        "still indexing",
        "Unknown type.",
        "request_started",
        "so far",
    ] {
        assert!(refused.message.contains(said), "{}", refused.message);
    }
    assert_eq!(steps(&mut indexes, root.path(), 7), ["7"]);
    let held = indexes.event_names(far()).unwrap();
    assert_eq!(
        held.names,
        [("network".to_owned(), "request_started".to_owned())]
    );
    assert_eq!(asked.unknown(held).unwrap().status, 400);

    let start = events_path.metadata().unwrap().len();
    let long = "x".repeat(RECORD_BYTES + 10);
    let mut file = std::fs::File::options()
        .append(true)
        .open(&events_path)
        .unwrap();
    let after = network(30_000, 30_000, "request_started");
    std::io::Write::write_all(
        &mut file,
        format!("{{not json\n{long}\n{after}\n{long}").as_bytes(),
    )
    .unwrap();
    let last = start + 10 + long.len() as u64 + 1 + after.to_string().len() as u64 + 1;
    let named = format!(
        "3 lines of the event store cannot be read: bytes {start} to {} (not a valid record), bytes {} to {} (longer than any record), bytes {last} to {} (longer than any record)",
        start + 10,
        start + 10,
        start + 11 + long.len() as u64,
        last + long.len() as u64,
    );
    for reopen in [false, false, true] {
        if reopen {
            indexes = Indexes::new(
                &events_path,
                &edges_path,
                &root.path().join("signals.jsonl"),
            );
        }
        for request in [1, 7, 19_999, 30_000] {
            let document = traced(&mut indexes, root.path(), request);
            assert_eq!(document["status"], "partial", "{document}");
            assert_eq!(document["steps"].as_array().unwrap().len(), 1);
            let detail = document["gaps"][0]["detail"].as_str().unwrap();
            assert!(detail.starts_with(&named), "{detail}");
        }
        let totals = indexes.event_totals(far()).unwrap().unwrap();
        assert_eq!(totals.malformed_lines, 3);
        assert_eq!(totals.lines, 20_002);
    }
}

/// The time a read gives an index is for folding the store. An open that has
/// to wait, for a lock here, does not leave it answering with nothing folded.
#[test]
fn a_slow_first_open_does_not_answer_with_nothing_folded() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    write(&store, &[network(1, 1, "request_started")], true);
    let indexes = || Indexes::new(&store, &root.path().join("t"), &root.path().join("s"));
    drop(indexes().event_totals(far()).unwrap());
    let index = root.path().join(format!("events.jsonl{EVENTS_SUFFIX}"));
    let held = rusqlite::Connection::open(index).unwrap();
    held.execute_batch("BEGIN IMMEDIATE").unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        held.execute_batch("ROLLBACK").unwrap();
    });
    write(
        &store,
        &[
            network(1, 1, "request_started"),
            network(2, 2, "request_started"),
        ],
        true,
    );
    let opened = Instant::now();
    let totals = indexes()
        .event_totals(opened + Duration::from_millis(100))
        .unwrap();
    assert!(opened.elapsed() > Duration::from_millis(100));
    assert_eq!(totals.expect("a folded store").lines, 2);
    release.join().unwrap();
}

/// The index's totals are the polling window's counts over the same whole
/// store, folded in several passes: sequence gaps per stream (a marker's
/// fresh sequence counts once, a duplicate never), queue drops with named
/// weights, every named pair in first-seen order and unreadable lines.
#[test]
fn gap_totals_match_the_window_over_the_whole_store() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let event = |process: u64, sequence: u64, kind: &str, payload: &str| {
        json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "monotonic_time_ns":"1","navigation_id":"1","frame_id":"1","artifact_id":"0",
            "request_id":"1","process_id":process,"category":"vm","type":kind,
            "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len()})
    };
    let mut rows = vec![
        event(7, 1, "api_call", ""),
        event(7, 2, "api_call", ""),
        event(7, 2, "gap", "3"),
        event(7, 6, "api_call", ""),
        // A marker with a sequence of its own, and the record that repeats it.
        event(7, 9, "gap", "native_reason_a"),
        event(7, 9, "api_call", ""),
        event(8, 40, "api_call", ""),
        event(8, 40, "api_call", ""),
        event(8, 45, "gap", "native_reason_b"),
        event(8, 46, "gap", "native_reason_a"),
    ];
    rows.extend((0..300u64).map(|n| event(9, 2 * n + 1, "api_call", "")));
    let mut text = String::new();
    for (index, row) in rows.iter().enumerate() {
        text.push_str(&row.to_string());
        text.push('\n');
        if index == 3 {
            text.push_str("{\"not\":\"an event\"}\n");
        }
    }
    std::fs::write(&store, &text).unwrap();
    let mut indexes = Indexes::new(
        &store,
        &root.path().join("trace.jsonl"),
        &root.path().join("signals.jsonl"),
    );
    // A store the index has not folded yet has no totals.
    assert_eq!(indexes.event_totals(Instant::now()).unwrap(), None);
    let totals = indexes.event_totals(far()).unwrap().unwrap();
    let window = crate::event_window::EventWindowCache::default()
        .read(&store, 1, crate::app::validate_event, None)
        .unwrap();
    assert_eq!(window.coverage["scope"], "store");
    assert_eq!(
        (totals.sequence_gaps, totals.sequence_gaps_saturated),
        (window.sequence_gaps, window.sequence_gaps_saturated)
    );
    assert_eq!(totals.sequence_gaps, 3 + 1 + 5 + 299, "{totals:?}");
    assert_eq!(
        (totals.queue_drops, totals.queue_drops_saturated),
        (window.queue_drops, window.queue_drops_saturated)
    );
    assert_eq!(totals.queue_drops, 3);
    assert_eq!(totals.named_gaps, window.named_gaps);
    assert_eq!(totals.named_gaps[0].reason, "native_reason_a");
    assert_eq!(totals.named_gaps[0].count, 2);
    assert_eq!(totals.malformed_lines, 1);
    assert_eq!(totals.indexed_to, text.len() as u64);
    // Appended records fold into the same totals.
    let mut more = std::fs::OpenOptions::new()
        .append(true)
        .open(&store)
        .unwrap();
    use std::io::Write;
    writeln!(more, "{}", event(7, 12, "api_call", "")).unwrap();
    let grown = indexes.event_totals(far()).unwrap().unwrap();
    assert_eq!(grown.sequence_gaps, totals.sequence_gaps + 2);
    let window = crate::event_window::EventWindowCache::default()
        .read(&store, 1, crate::app::validate_event, None)
        .unwrap();
    assert_eq!(grown.sequence_gaps, window.sequence_gaps);
}

/// Broker refusals count by category and reason in first-seen order, in
/// the index as in the window, and a refusal in the refused record's place
/// leaves no sequence hole. A refusal whose fields disagree counts nothing.
#[test]
fn broker_refusals_match_the_window_and_fill_their_place() {
    use crate::broker_refusal::tests::record;
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let call = |sequence: u64| {
        json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "monotonic_time_ns":"1","navigation_id":"0","frame_id":"0","artifact_id":"0",
            "request_id":"0","process_id":7,"category":"canvas","type":"api_call",
            "payload_encoding":"hex","payload":"","payload_size":0})
    };
    let mut invalid = record(6, 5, "canvas");
    invalid["thread_id"] = json!(9);
    let rows = [
        call(1),
        record(2, 5, "canvas"),
        call(3),
        record(4, 1, "canvas"),
        record(5, 6, "webgl"),
        invalid,
        call(7),
    ];
    let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
    std::fs::write(&store, &text).unwrap();
    let mut indexes = Indexes::new(
        &store,
        &root.path().join("trace.jsonl"),
        &root.path().join("signals.jsonl"),
    );
    let totals = indexes.event_totals(far()).unwrap().unwrap();
    let window = crate::event_window::EventWindowCache::default()
        .read(&store, 1, crate::app::validate_event, None)
        .unwrap();
    assert_eq!(totals.broker_refusals, window.broker_refusals);
    let counted: Vec<_> = totals
        .broker_refusals
        .iter()
        .map(|refusal| (refusal.category.as_str(), refusal.reason, refusal.count))
        .collect();
    assert_eq!(
        counted,
        [
            ("canvas", "reserved", 1),
            ("canvas", "protocol_version", 1),
            ("unknown", "category", 1)
        ]
    );
    // Process 7 holds 1 to 7 but 4, whose refusal took the broker's stream.
    assert_eq!((totals.sequence_gaps, window.sequence_gaps), (1, 1));
    let mut more = std::fs::OpenOptions::new()
        .append(true)
        .open(&store)
        .unwrap();
    use std::io::Write;
    writeln!(more, "{}", record(8, 5, "canvas")).unwrap();
    let grown = indexes.event_totals(far()).unwrap().unwrap();
    assert_eq!(grown.broker_refusals[0].count, 2);
    assert_eq!(grown.sequence_gaps, 1);
}

/// The totals a verdict compares with the broker's stop record: every
/// non-blank line, the records whose identity an earlier one held, the artifact
/// ids the events name (and which of them a failure event names), and the
/// exclusion records with the stream that carries each.
#[test]
fn lines_duplicates_named_artifacts_and_exclusion_carriers_are_kept() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let event = |process: u64, sequence: u64, category: &str, kind: &str, artifact: u64| {
        json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "monotonic_time_ns":"1","navigation_id":"1","frame_id":"1",
            "artifact_id":artifact.to_string(),"request_id":"1","process_id":process,
            "category":category,"type":kind,"payload_encoding":"hex","payload":"",
            "payload_size":0})
    };
    let exclusion = |carrier: u64, sequence: u64, initiator: u64, class: u8, count: u64| {
        let mut payload = vec![1, 0, 16, 0, class, 0, 0, 0];
        payload.extend_from_slice(&count.to_le_bytes());
        let mut row = event(carrier, sequence, "network", "capture_exclusion", 0);
        row["payload"] = json!(hex::encode(&payload));
        row["payload_size"] = json!(16);
        row["initiator_process_id"] = json!(initiator);
        row
    };
    let rows = [
        event(7, 1, "canvas", "api_call", 0),
        event(7, 2, "canvas", "api_call", 41),
        event(7, 3, "artifact", "artifact_captured", 41),
        // Named only by its failure: the browser says it is not stored.
        event(7, 4, "artifact", "artifact_capture_failed", 42),
        // Named by a record and by its failure.
        event(7, 5, "canvas", "api_call", 43),
        event(7, 6, "artifact", "artifact_capture_failed", 43),
        // The same identity twice.
        event(7, 2, "canvas", "api_call", 44),
        exclusion(1, 1, 7, 65, 3),
        exclusion(1, 2, 7, 65, 9),
        exclusion(7, 7, 7, 65, 5),
    ];
    let mut text = String::new();
    for (index, row) in rows.iter().enumerate() {
        text.push_str(&row.to_string());
        text.push('\n');
        if index == 1 {
            text.push_str("   \n\n");
            text.push_str("{\"not\":\"an event\"}\n");
        }
    }
    std::fs::write(&store, &text).unwrap();
    let mut indexes = Indexes::new(
        &store,
        &root.path().join("trace.jsonl"),
        &root.path().join("signals.jsonl"),
    );
    let totals = indexes.event_totals(far()).unwrap().unwrap();
    // Ten records and one that is not an event; the blank lines are no line.
    assert_eq!(totals.lines, 11, "{totals:?}");
    assert_eq!(totals.duplicate_identities, 1);
    assert_eq!(totals.malformed_lines, 1);
    let index = indexes.summary_index(far()).unwrap().unwrap();
    let refs: Vec<(i64, i64)> = index
        .connection
        .prepare("SELECT artifact, failed FROM artifact_refs ORDER BY artifact")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    // The duplicate's own artifact is named too: it is a record the store holds.
    assert_eq!(refs, [(41, 0), (42, 1), (43, 1), (44, 0)]);
    let carriers: Vec<(i64, i64, i64, i64)> = index
        .connection
        .prepare("SELECT session, carrier, process, count FROM exclusion_records ORDER BY carrier")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    // The newest count of the browser's stream, and the page's own record
    // apart from it.
    assert_eq!(carriers, [(1, 1, 7, 9), (1, 7, 7, 5)]);
}
