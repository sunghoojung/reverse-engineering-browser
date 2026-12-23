use super::detail::read_detail;
use super::names::{EVENT_CATEGORIES, EVENT_TYPES};
use super::*;
use crate::evidence::ARTIFACT_KINDS;
use std::fs;

fn event(sequence: u64, kind: &str, frame: u64) -> Value {
    json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
        "monotonic_time_ns":(sequence * 10).to_string(),"navigation_id":"1",
        "frame_id":frame.to_string(),"artifact_id":"0","request_id":"0","process_id":7,
        "tab_id":3,"category":"wasm","type":kind,"payload_encoding":"hex","payload":"",
        "payload_size":0})
}
fn store(events: &[Value]) -> (tempfile::TempDir, std::path::PathBuf, Vec<u64>) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut bytes = Vec::new();
    let mut ends = Vec::new();
    for event in events {
        serde_json::to_writer(&mut bytes, event).unwrap();
        bytes.push(b'\n');
        ends.push(bytes.len() as u64);
    }
    fs::write(&path, &bytes).unwrap();
    (root, path, ends)
}
fn sequences(page: &Page) -> Vec<u64> {
    page.records
        .iter()
        .map(|event| event_window::unsigned(&event["sequence_number"]).unwrap())
        .collect()
}
fn query(path: &Path, filter: &EventFilter, cursor: Cursor, limit: usize, budget: u64) -> Page {
    let mut tally = Tally::default();
    read_page(
        path,
        cursor,
        limit,
        budget,
        EVENT_RECORD_BYTES,
        event_visitor(filter, &mut tally),
    )
    .unwrap()
}

#[test]
fn pages_cover_every_match_once_in_both_directions() {
    let events: Vec<_> = (1..=20)
        .map(|n| {
            event(
                n,
                if n % 3 == 0 {
                    "module_compiled"
                } else {
                    "api_call"
                },
                n % 2,
            )
        })
        .collect();
    let (_root, path, ends) = store(&events);
    let filter = EventFilter {
        types: vec!["module_compiled".into()],
        ..Default::default()
    };
    let tail = query(&path, &filter, Cursor::Tail, 2, SCAN_BYTES);
    assert_eq!(sequences(&tail), vec![15, 18]);
    assert!(tail.limited);
    assert_eq!(tail.scan_end, *ends.last().unwrap());
    assert_eq!(tail.scan_start, ends[13]);
    let older = query(
        &path,
        &filter,
        Cursor::Before(tail.scan_start),
        2,
        SCAN_BYTES,
    );
    assert_eq!(sequences(&older), vec![9, 12]);
    let oldest = query(
        &path,
        &filter,
        Cursor::Before(older.scan_start),
        2,
        SCAN_BYTES,
    );
    assert_eq!(sequences(&oldest), vec![3, 6]);
    let none = query(
        &path,
        &filter,
        Cursor::Before(oldest.scan_start),
        2,
        SCAN_BYTES,
    );
    assert!(none.records.is_empty() && !none.limited);
    assert_eq!(none.scan_start, 0);
    let forward = query(&path, &filter, Cursor::After(0), 4, SCAN_BYTES);
    assert_eq!(sequences(&forward), vec![3, 6, 9, 12]);
    assert_eq!(forward.scan_end, ends[11]);
    let rest = query(
        &path,
        &filter,
        Cursor::After(forward.scan_end),
        4,
        SCAN_BYTES,
    );
    assert_eq!(sequences(&rest), vec![15, 18]);
    assert!(!rest.limited);
    assert_eq!(rest.scan_end, rest.store_end);
}

#[test]
fn identity_time_and_category_filters_select_exact_records() {
    let events: Vec<_> = (1..=10).map(|n| event(n, "api_call", n % 2)).collect();
    let (_root, path, _) = store(&events);
    let filter = EventFilter {
        categories: vec!["wasm".into()],
        ids: vec![("frame_id", 1), ("tab_id", 3)],
        since_ns: Some(30),
        until_ns: Some(80),
        ..Default::default()
    };
    assert_eq!(
        sequences(&query(&path, &filter, Cursor::Tail, 100, SCAN_BYTES)),
        vec![3, 5, 7]
    );
    let other = EventFilter {
        ids: vec![("process_id", 8)],
        ..Default::default()
    };
    assert!(
        query(&path, &other, Cursor::Tail, 100, SCAN_BYTES)
            .records
            .is_empty()
    );
}

#[test]
fn a_sequence_number_with_its_stream_names_one_record() {
    let mut events: Vec<_> = (1..=4).map(|n| event(n, "api_call", 1)).collect();
    // Another process counts from 1 as well, and a gap repeats the last number.
    events.push(event(3, "module_compiled", 1));
    events[4]["process_id"] = json!(8);
    events.push(event(4, "gap", 1));
    let (_root, path, ends) = store(&events);
    let read = |process: u64, sequence: u64| {
        let filter = event_filter(&Query::new(&format!(
            "session_id=1&process_id={process}&sequence_number={sequence}"
        )))
        .unwrap();
        query(&path, &filter, Cursor::After(0), 1, SCAN_BYTES)
    };
    let third = read(8, 3);
    assert_eq!(third.records[0]["type"], "module_compiled");
    // The page ends with its record, so a caller can read the range around it.
    assert_eq!(third.scan_end, ends[4]);
    assert_eq!(read(7, 3).records[0]["type"], "api_call");
    assert_eq!(read(7, 4).records[0]["type"], "api_call");
    assert!(read(7, 5).records.is_empty());
}

#[test]
fn budget_stops_at_a_boundary_and_the_next_page_continues() {
    let events: Vec<_> = (1..=6).map(|n| event(n, "api_call", 1)).collect();
    let (_root, path, ends) = store(&events);
    let size = ends[0];
    let all = EventFilter::default();
    let first = query(&path, &all, Cursor::After(0), 100, size * 2 + 1);
    assert_eq!(sequences(&first), vec![1, 2]);
    assert!(first.exhausted && !first.limited);
    let next = query(&path, &all, Cursor::After(first.scan_end), 100, SCAN_BYTES);
    assert_eq!(sequences(&next), vec![3, 4, 5, 6]);
    let tail = query(&path, &all, Cursor::Tail, 100, size * 2 + 1);
    assert_eq!(sequences(&tail), vec![5, 6]);
    assert!(tail.exhausted);
}

#[test]
fn cursors_must_name_record_boundaries_and_partial_tails_wait() {
    let events: Vec<_> = (1..=3).map(|n| event(n, "api_call", 1)).collect();
    let (_root, path, ends) = store(&events);
    let mut tally = Tally::default();
    let filter = EventFilter::default();
    for cursor in [
        Cursor::After(1),
        Cursor::Before(ends[0] + 1),
        Cursor::After(ends[2] + 1),
    ] {
        let error = read_page(
            &path,
            cursor,
            10,
            SCAN_BYTES,
            EVENT_RECORD_BYTES,
            event_visitor(&filter, &mut tally),
        )
        .err()
        .unwrap();
        assert_eq!(error.status, 400, "{cursor:?}");
    }
    let mut partial = fs::read(&path).unwrap();
    partial.extend_from_slice(br#"{"protocol_version":3,"session"#);
    fs::write(&path, &partial).unwrap();
    let tail = query(&path, &filter, Cursor::Tail, 10, SCAN_BYTES);
    assert_eq!(sequences(&tail), vec![1, 2, 3]);
    assert_eq!(tail.scan_end, ends[2]);
    let forward = query(&path, &filter, Cursor::After(ends[1]), 10, SCAN_BYTES);
    assert_eq!(sequences(&forward), vec![3]);
    assert_eq!(forward.scan_end, ends[2]);
    assert!(!forward.exhausted);
    assert_eq!(current_boundary(&path).unwrap(), ends[2]);
}

#[test]
fn a_damaged_line_is_counted_and_read_past() {
    let events: Vec<_> = (1..=3).map(|n| event(n, "api_call", 1)).collect();
    let (_root, path, ends) = store(&events);
    let mut bytes = fs::read(&path).unwrap();
    // A torn line inside the store, then the rest of the capture after it.
    bytes.splice(
        ends[0] as usize..ends[0] as usize,
        *b"{\"protocol_version\":3,\"sess\n",
    );
    fs::write(&path, &bytes).unwrap();
    let filter = EventFilter::default();
    let mut tally = Tally::default();
    let page = read_page(
        &path,
        Cursor::After(0),
        10,
        SCAN_BYTES,
        EVENT_RECORD_BYTES,
        event_visitor(&filter, &mut tally),
    )
    .unwrap();
    assert_eq!(sequences(&page), vec![1, 2, 3]);
    assert_eq!(tally.malformed_lines(), 1);
    let document = events_document(&page, &tally, &filter, Cursor::After(0), 10);
    assert_eq!(document["query"]["malformed_lines"], 1);
}

/// Requests that run beside each other are found in one walk, and each one has
/// the records that a read of its own bytes gives it.
#[test]
fn one_walk_finds_the_records_of_every_request() {
    let of = |sequence: u64, request: u64| {
        let mut event = event(sequence, "request_started", 1);
        event["request_id"] = json!(request.to_string());
        event
    };
    // Request 5 is used twice, as a renderer and the browser each count their
    // own; 9 is of no row. Numbers are stored as text and as numbers.
    let mut events: Vec<_> = [5, 6, 9, 5, 6, 7, 5, 8, 5, 6]
        .iter()
        .enumerate()
        .map(|(n, request)| of(n as u64 + 1, *request))
        .collect();
    events[3]["request_id"] = json!(5);
    events[3]["session_id"] = json!(1);
    events[3]["artifact_id"] = json!("41");
    events[9]["artifact_id"] = json!(42);
    let (_root, path, ends) = store(&events);
    let mut bytes = fs::read(&path).unwrap();
    // A torn line after the last record of the first 5, and a line past the
    // record bound that names request 6, both inside the bytes of 6.
    let torn = b"{\"session_id\":\"1\",\"request_id\":\"5\",\"sess\n".to_vec();
    let mut long = of(99, 6);
    long["payload"] = json!("a".repeat(EVENT_RECORD_BYTES));
    let mut long = serde_json::to_vec(&long).unwrap();
    long.push(b'\n');
    let added = torn.len() as u64 + long.len() as u64;
    let at = ends[4] as usize;
    bytes.splice(at..at, [torn, long].concat());
    fs::write(&path, &bytes).unwrap();
    let row = |request, first: usize, last: usize| {
        let end = |n: usize| ends[n] + if n > 4 { added } else { 0 };
        RequestBytes {
            session: 1,
            request,
            first: if first == 0 { 0 } else { end(first - 1) },
            end: end(last),
        }
    };
    let rows = [
        row(5, 0, 3),
        row(5, 6, 8),
        row(6, 1, 9),
        row(7, 5, 5),
        row(8, 7, 7),
    ];
    let mut asked = 0;
    let places = Places::find(&path, rows[..4].iter().copied(), || {
        asked += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(asked, 1);
    let sequences = |records: &[Value]| -> Vec<u64> {
        let number = |event: &Value| event_window::unsigned(&event["sequence_number"]);
        records.iter().map(|event| number(event).unwrap()).collect()
    };
    let expected = [vec![1, 4], vec![7, 9], vec![2, 5, 10], vec![6], vec![8]];
    for (row, expected) in rows.iter().zip(expected) {
        // 8 was not looked for, and is read from its own bytes.
        let records = places.records(&path, *row).unwrap();
        assert_eq!(sequences(&records), expected, "{row:?}");
        let ids = vec![("session_id", 1), ("request_id", row.request)];
        let range = RecordRange {
            first: row.first,
            end: row.end,
            indexed: true,
        };
        let alone = read_request_range(&path, range, &EventFilter::exact(&[], ids)).unwrap();
        assert_eq!(records, alone.records, "{row:?}");
    }
    // The artifacts the records name; 0 is none.
    assert_eq!(
        rows.map(|row| places.artifacts(row)),
        [&[41][..], &[], &[42], &[], &[]]
    );
    // The walk ends when nobody waits for it, and needs no store for no rows.
    let gone = Places::find(&path, rows, || Err(Error::new(503, "gone")));
    assert_eq!(gone.err().unwrap().status, 503);
    let missing = path.with_file_name("missing");
    assert!(Places::find(&missing, [], || Ok(())).is_ok());
}

/// A line of any length past the record bound, anywhere in the store, is
/// counted once in both directions, and paging with cursors reads every other
/// line once, however the budget divides them.
#[test]
fn a_line_past_the_record_bound_hides_only_itself() {
    const MAXIMUM: usize = 100;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let sizes = [
        vec![5, 101, 7],
        vec![101, 5, 100],
        vec![5, 6, 200_000],
        vec![5, 70_000, 200_000, 6, 7],
        vec![65_535, 5, 65_536, 65_537, 9],
        vec![3 * 65_536],
        vec![0, 5, 0, 300, 0],
    ];
    for sizes in &sizes {
        for unterminated in [0, 5, 150_000] {
            let mut bytes = Vec::new();
            let mut ends = vec![0];
            for size in sizes {
                bytes.extend(vec![b'x'; *size]);
                bytes.push(b'\n');
                ends.push(bytes.len() as u64);
            }
            bytes.extend(vec![b'y'; unterminated]);
            fs::write(&path, &bytes).unwrap();
            // What a visitor sees of each line that is not blank.
            let expected: Vec<usize> = sizes
                .iter()
                .filter(|size| **size > 0)
                .map(|size| (*size).min(MAXIMUM + 1))
                .collect();
            for budget in [102, 1_000, 70_000, 66_000, u64::MAX] {
                let read = |cursor, seen: &mut Vec<usize>| {
                    let name = format!("{sizes:?} {unterminated} {budget} {cursor:?}");
                    let page = read_page(&path, cursor, usize::MAX, budget, MAXIMUM, |line| {
                        seen.push(line.len());
                        Ok(None)
                    })
                    .unwrap();
                    assert!(ends.contains(&page.scan_start), "{name}");
                    assert!(ends.contains(&page.scan_end), "{name}");
                    (page, name)
                };
                let (mut forward, mut at) = (Vec::new(), 0);
                while at < *ends.last().unwrap() {
                    let (page, name) = read(Cursor::After(at), &mut forward);
                    assert!(page.scan_end > at, "{name}");
                    at = page.scan_end;
                }
                assert_eq!(forward, expected, "{sizes:?} {unterminated} {budget}");
                let (mut backward, mut cursor) = (Vec::new(), Cursor::Tail);
                loop {
                    let (page, name) = read(cursor, &mut backward);
                    assert!(page.scan_start < page.scan_end, "{name}");
                    if page.scan_start == 0 {
                        break;
                    }
                    cursor = Cursor::Before(page.scan_start);
                }
                backward.reverse();
                assert_eq!(backward, expected, "{sizes:?} {unterminated} {budget}");
            }
        }
    }
}

#[test]
fn tally_counts_named_gaps_drops_and_sequence_holes_in_scope() {
    let mut events: Vec<_> = [1, 2, 5].iter().map(|n| event(*n, "api_call", 1)).collect();
    let mut gap = event(6, "gap", 1);
    gap["category"] = json!("vm");
    gap["payload"] = json!(hex::encode("native_guest_sample_limit"));
    gap["payload_size"] = json!(25);
    events.push(gap);
    let (_root, path, _) = store(&events);
    let mut tally = Tally::default();
    let filter = EventFilter {
        types: vec!["module_compiled".into()],
        ..Default::default()
    };
    let page = read_page(
        &path,
        Cursor::Tail,
        10,
        SCAN_BYTES,
        EVENT_RECORD_BYTES,
        event_visitor(&filter, &mut tally),
    )
    .unwrap();
    assert!(page.records.is_empty());
    assert_eq!(tally.sequence_gaps(), (2, false));
    assert_eq!(tally.queue_drops(), (0, false));
    assert_eq!(tally.named_gaps()[0].reason, "native_guest_sample_limit");
}

#[test]
fn detail_reads_report_what_they_covered() {
    let events: Vec<_> = (1..=6).map(|n| event(n, "api_call", 1)).collect();
    let (_root, path, ends) = store(&events);
    let filter = EventFilter {
        ids: vec![("session_id", 1)],
        ..Default::default()
    };
    let range = RecordRange {
        first: ends[1],
        end: ends[3],
        indexed: true,
    };
    let budget = SCAN_BYTES;
    let read = |range, limit, budget, newest| {
        read_detail(&path, range, limit, &filter, budget, newest).unwrap()
    };

    let inside = read(Some(range), 100, budget, false);
    assert_eq!(inside.records.len(), 2);
    assert_eq!(inside.coverage.scope, "request_range");
    assert!(inside.coverage.complete);
    assert!(!inside.coverage.limited && !inside.coverage.budget_exhausted);
    assert_eq!(inside.coverage.scan_start, ends[1]);
    assert_eq!(inside.coverage.scan_end, ends[3]);

    // The byte budget ends the read inside the range.
    let short = read(Some(range), 100, ends[0], false);
    assert_eq!(short.coverage.scope, "bounded_range");
    assert!(!short.coverage.complete && short.coverage.budget_exhausted);

    // The record limit ends the read inside the range.
    let limited = read(Some(range), 1, budget, false);
    assert_eq!(limited.coverage.scope, "bounded_range");
    assert!(!limited.coverage.complete && limited.coverage.limited);

    // An index still catching up cannot prove the range ended.
    let lagging = RecordRange {
        indexed: false,
        ..range
    };
    let behind = read(Some(lagging), 100, budget, false);
    assert_eq!(behind.coverage.scope, "bounded_range");
    assert!(!behind.coverage.complete);

    let whole = read(None, 100, budget, false);
    assert_eq!(whole.coverage.scope, "store");
    assert!(whole.coverage.complete);
    let tail = read(None, 100, ends[0] * 2 + 1, false);
    assert_eq!(tail.records.len(), 2);
    assert_eq!(tail.coverage.scope, "bounded_range");
    assert!(tail.coverage.budget_exhausted && !tail.coverage.complete);

    // Newest reads stop on a match, and only then is the stop the answer.
    let newest = read(Some(range), 1, budget, true);
    assert_eq!(sequences_of(&newest.records), vec![4]);
    assert!(newest.coverage.complete && !newest.coverage.limited);
    let none_filter = EventFilter {
        ids: vec![("session_id", 2)],
        ..Default::default()
    };
    let empty = read_detail(&path, Some(range), 1, &none_filter, budget, true).unwrap();
    assert!(empty.records.is_empty());
    assert_eq!(empty.coverage.scope, "request_range");
    assert!(empty.coverage.complete);
    let missed = read_detail(&path, None, 1, &none_filter, ends[0], true).unwrap();
    assert_eq!(missed.coverage.scope, "bounded_range");
    assert!(!missed.coverage.complete && missed.coverage.budget_exhausted);

    // A range longer than the budget is read from its start, so the record
    // a long-lived request wrote first is found, without reading the rest.
    let long_range = RecordRange {
        first: 0,
        end: ends[5],
        indexed: true,
    };
    let first_record = read(Some(long_range), 1, ends[0], true);
    assert_eq!(sequences_of(&first_record.records), vec![1]);
    assert!(first_record.coverage.complete);
    assert_eq!(first_record.coverage.scan_start, 0);
    assert_eq!(first_record.coverage.scan_end, ends[0]);
    let beyond_budget =
        read_detail(&path, Some(long_range), 1, &none_filter, ends[0], true).unwrap();
    assert!(beyond_budget.records.is_empty());
    assert_eq!(beyond_budget.coverage.scope, "bounded_range");
    assert!(!beyond_budget.coverage.complete && beyond_budget.coverage.budget_exhausted);
}

fn sequences_of(records: &[Value]) -> Vec<u64> {
    records
        .iter()
        .map(|event| event_window::unsigned(&event["sequence_number"]).unwrap())
        .collect()
}

#[test]
fn detail_reads_count_damaged_lines_and_keep_going() {
    let mut bytes = Vec::new();
    for (index, line) in [
        serde_json::to_vec(&event(1, "api_call", 1)).unwrap(),
        b"{\"protocol_version\":3,\"session".to_vec(),
        b"{\"protocol_version\":99}".to_vec(),
        vec![b'x'; EVENT_RECORD_BYTES + 1],
        serde_json::to_vec(&event(2, "api_call", 1)).unwrap(),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(index < 5);
        bytes.extend(line);
        bytes.push(b'\n');
    }
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    fs::write(&path, &bytes).unwrap();
    let filter = EventFilter::default();
    let read = read_request_records(&path, None, 100, &filter).unwrap();
    assert_eq!(sequences_of(&read.records), vec![1, 2]);
    assert_eq!(read.coverage.malformed_lines, 3);
    assert_eq!(read.coverage.scope, "store");
    assert!(read.coverage.complete);
    assert_eq!(read.coverage.to_json()["malformed_lines"], 3);
}

#[test]
fn an_unterminated_final_line_does_not_make_a_whole_read_partial() {
    let events: Vec<_> = (1..=3).map(|n| event(n, "api_call", 1)).collect();
    let (_root, path, ends) = store(&events);
    let mut bytes = fs::read(&path).unwrap();
    bytes.extend_from_slice(br#"{"protocol_version":3,"session"#);
    fs::write(&path, &bytes).unwrap();
    let filter = EventFilter::default();
    let read = read_detail(&path, None, 100, &filter, SCAN_BYTES, false).unwrap();
    assert_eq!(read.records.len(), 3);
    assert!(read.coverage.complete(), "{:?}", read.coverage);
    assert_eq!(read.coverage.scope, "store");
    assert_eq!(read.coverage.scan_end, ends[2]);
    let document = read.coverage.to_json();
    assert_eq!(
        document["unterminated_tail_bytes"],
        (bytes.len() as u64 - ends[2]).to_string()
    );
}

/// Review round 2, C: only a read that can hold a site depends on the
/// manifest and the request index; Traffic's network and request reads
/// never wait on the index for their tag.
#[test]
fn only_reads_that_can_hold_a_site_depend_on_the_manifest_and_index() {
    let filter = |raw: &str| event_filter(&Query::new(raw)).unwrap();
    for raw in [
        "type=listener_dispatch",
        "type=timer_observation,csp_violation",
        "category=runtime",
        "session_id=1",
        "request_id=0",
    ] {
        assert!(filter(raw).may_hold_sites(), "{raw}");
    }
    for raw in [
        "request_id=5",
        "category=network&request_id=5&session_id=1&process_id=7",
        "category=network",
        "type=csp_violation,request_watch_match",
        "type=listener_dispatch&category=network",
    ] {
        assert!(!filter(raw).may_hold_sites(), "{raw}");
    }
}

#[test]
fn names_reject_empty_uppercase_and_oversized_lists() {
    assert_eq!(
        names("gap,api_call", "type").unwrap(),
        vec!["gap", "api_call"]
    );
    let long = vec!["a"; 17].join(",");
    for bad in ["", "Gap", "gap,", "1gap", "gap-call", long.as_str()] {
        assert!(names(bad, "type").is_err(), "{bad}");
    }
}

/// The names `name_function` of `src/capture/event.cpp` can return.
fn browser_names(name_function: &str) -> Vec<String> {
    let source = include_str!("../../../../src/capture/event.cpp");
    let body = source.split_once(name_function).unwrap().1;
    let body = body.split_once("\n}").unwrap().0;
    let mut names = body
        .split("return \"")
        .skip(1)
        .map(|rest| rest.split_once('"').unwrap().0.to_owned())
        .filter(|name| name != "unknown")
        .collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    names
}

fn sorted(names: &[&str]) -> Vec<String> {
    let mut names = names
        .iter()
        .map(|name| (*name).to_owned())
        .collect::<Vec<_>>();
    names.sort_unstable();
    names
}

/// A name the browser writes and this list lacks would be refused although
/// the store can hold it.
#[test]
fn the_known_names_are_the_ones_the_browser_writes() {
    let types = browser_names("std::string_view EventTypeName(");
    assert_eq!(sorted(&EVENT_TYPES), types);
    let categories = browser_names("std::string_view EventCategoryName(");
    assert_eq!(sorted(&EVENT_CATEGORIES), categories);
}

/// The contract names every value a list filter takes, and no other.
#[test]
fn the_contract_names_every_value_of_a_list_filter() {
    let spec: Value =
        serde_json::from_str(include_str!("../../../../protocol/openapi.json")).unwrap();
    let parameter = |path: &str, name: &str| {
        let parameters = spec["paths"][path]["get"]["parameters"].as_array().unwrap();
        parameters
            .iter()
            .find(|parameter| parameter["name"] == name)
            .unwrap()
    };
    let named = |path: &str, name: &str| {
        let text = parameter(path, name)["description"].as_str().unwrap();
        let list = text.split_once(": ").unwrap().1;
        let list = list.split_once('.').unwrap().0;
        sorted(&list.split(", ").collect::<Vec<_>>())
    };
    for path in ["/api/events", "/api/events/wait"] {
        assert_eq!(named(path, "type"), sorted(&EVENT_TYPES), "{path}");
        assert_eq!(named(path, "category"), sorted(&EVENT_CATEGORIES), "{path}");
    }
    for path in ["/api/artifacts", "/api/artifacts/search"] {
        assert_eq!(named(path, "kind"), sorted(&ARTIFACT_KINDS), "{path}");
    }
    assert_eq!(
        parameter("/api/source-facts/rows", "kind")["schema"]["enum"],
        json!(crate::source_facts::OPERATION_KINDS)
    );
}
