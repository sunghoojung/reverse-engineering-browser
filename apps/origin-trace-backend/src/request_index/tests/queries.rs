//! Filters, search, sort and pages over the whole index, refresh and reopen,
//! torn lines and unchanged pages.
use super::fixtures::fixture;
use super::*;

#[test]
fn filter_tokens_flags_time_range_and_totals() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    write(&path, &fixture());
    let mut index = RequestIndex::new(&path);
    let ordinals = |document: &Value| {
        document["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["ordinal"].as_u64().unwrap())
            .collect::<Vec<_>>()
    };
    for (raw, expected) in [
        ("q=domain:*.other.test", vec![11]),
        ("q=domain:api.example.test", vec![0]),
        ("q=method:post", vec![2]),
        ("q=status-code:304", vec![13]),
        ("q=larger-than:2k", vec![]),
        ("q=larger-than:1k", vec![0, 13]),
        ("q=mime-type:application/json", vec![0, 12]),
        ("q=-example%20-localhost%20-event", vec![10, 11]),
        (
            "q=-status-code:200%20-domain:*.test",
            vec![4, 5, 6, 8, 9, 10],
        ),
        ("q=example&invert=1", vec![4, 5, 6, 9, 10, 11]),
        ("invert=1", (0..15).collect()),
        ("failed=1", vec![2, 14]),
        ("third_party=1", vec![11]),
        ("q=larger-than:big", vec![]),
        ("from_ns=30000000&to_ns=33000000", vec![12, 13]),
    ] {
        assert_eq!(ordinals(&page(&mut index, raw)), expected, "{raw}");
    }
    let hidden = page(&mut index, "hide_internal=1");
    assert_eq!(
        (hidden["matching"].as_u64(), &hidden["hidden_internal"]),
        (Some(14), &json!(1))
    );
    let totals = page(&mut index, "q=example");
    assert_eq!(
        totals["sizes"],
        json!({"transferred": 1234 + 2048, "resources": 4567 + 12 + 20480,
            "transferred_unknown": 3, "resources_unknown": 2})
    );
    let timeline = &page(&mut index, "from_ns=30000000")["timeline"];
    assert_eq!(
        (&timeline["first_time_ns"], &timeline["last_time_ns"]),
        (&json!("1000000"), &json!("36000000"))
    );
    assert_eq!(
        timeline["buckets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_u64().unwrap())
            .sum::<u64>(),
        15
    );
    for bad in [
        "failed=yes",
        "from_ns=9&to_ns=1",
        "invert=1&invert=0",
        "to_ns=-1",
    ] {
        assert!(RequestQuery::parse(&Query::new(bad), bad).is_err(), "{bad}");
    }
}

#[test]
fn filters_search_sort_and_pages_cover_the_whole_index() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    for request in 1..=2500u64 {
        let host = format!("GET host{}.example.test", request % 7);
        store.push(7, request, "request_started", host.as_bytes(),
            json!({"resource_type": if request % 2 == 0 { 13 } else { 3 }, "tab_id": 1 + request % 3}));
        if request % 5 != 0 {
            store.push(
                7,
                request,
                "request_completed",
                b"completed",
                json!({"status_code": 200 + request % 3}),
            );
        }
    }
    write(&path, &store);
    let mut index = RequestIndex::new(&path);
    let all = page(&mut index, "limit=500&offset=2400");
    assert_eq!(
        (
            all["total"].as_u64(),
            all["matching"].as_u64(),
            all["returned"].as_u64()
        ),
        (Some(2500), Some(2500), Some(100))
    );
    assert_eq!(all["next_offset"], Value::Null);
    assert_eq!(
        page(&mut index, "order=desc&limit=1")["requests"][0]["ordinal"],
        2499
    );
    let scoped = page(&mut index, "type=xhr&tab_id=2&q=HOST3");
    let expected = (1..=2500u64)
        .filter(|r| r % 2 == 0 && 1 + r % 3 == 2 && r % 7 == 3)
        .count();
    assert_eq!(scoped["matching"].as_u64(), Some(expected as u64));
    let time = page(&mut index, "sort=time&order=desc&limit=500&offset=2000");
    assert!(
        time["requests"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["time"] == "pending"),
        "unfinished rows sort last"
    );
    assert_eq!(
        page(&mut index, "sort=status&order=desc&limit=1")["requests"][0]["status"],
        202
    );
    let id = all["requests"][0]["id"].as_str().unwrap().to_owned();
    let encoded = url::form_urlencoded::byte_serialize(id.as_bytes()).collect::<String>();
    assert_eq!(
        page(&mut index, &format!("locate={encoded}"))["located"][&id],
        2400
    );
    let filtered = page(&mut index, &format!("locate={encoded},missing&type=css"));
    assert_eq!(
        filtered["located"],
        json!({id.clone(): null, "missing": null})
    );
    assert_eq!(page(&mut index, "through=100&since=90")["added"], 10);
    assert_eq!(
        page(&mut index, "tab_id=1")["facets"]["domains"]
            .as_array()
            .unwrap()
            .len(),
        7
    );
    for bad in [
        "sort=bytes",
        "order=up",
        "type=fetch",
        "tab_id=0",
        "named=1:2",
        "limit=1&limit=2",
        "offset=-1",
        "q2=x",
    ] {
        assert!(RequestQuery::parse(&Query::new(bad), bad).is_err(), "{bad}");
    }
}

#[test]
fn a_shared_request_number_chooses_the_browser_row() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    // A renderer's own number 5 for one request, then unrelated traffic.
    store.push(41, 5, "request_initiated", b"GET a.example.test", json!({}));
    store.push(
        41,
        77,
        "request_initiated",
        b"GET x.example.test",
        json!({}),
    );
    let renderer_end = store.bytes().len() as u64;
    // The browser's request 5, which is what its header records name.
    store.push(7, 5, "request_started", b"GET b.example.test", json!({}));
    store.push(
        7,
        5,
        "response_started",
        b"text/plain",
        json!({"status_code": 200}),
    );
    write(&path, &store);
    let mut index = RequestIndex::new(&path);
    catch_up(&mut index);
    let range = index.member_range(Some("1"), None, "5").unwrap().unwrap();
    assert!(
        range.first >= renderer_end,
        "the browser row's range starts past the renderer's: {range:?}"
    );
    // A process still selects its own row.
    let renderer = index
        .member_range(Some("1"), Some(41), "5")
        .unwrap()
        .unwrap();
    assert!(renderer.end <= renderer_end, "{renderer:?}");
    // A number no browser row uses still finds its row.
    let only = index.member_range(Some("1"), None, "77").unwrap().unwrap();
    assert!(only.end <= renderer_end, "{only:?}");
}

#[test]
fn incremental_refresh_persistence_reopen_and_store_replacement() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = fixture();
    write(&path, &store);
    let legacy = root.path().join("events.jsonl.requests-v1");
    fs::write(&legacy, b"{}").unwrap();
    let mut first = RequestIndex::new(&path);
    let epoch = page(&mut first, "")["index"]["epoch"].clone();
    let sidecar = root.path().join("events.jsonl.requests-v2");
    assert!(
        sidecar.is_file(),
        "rows commit with the position they describe"
    );
    assert!(!legacy.exists(), "the version 1 file is removed");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&sidecar).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    // A partial record waits for its newline; a malformed one is counted.
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    store.push(
        7,
        950,
        "request_started",
        b"GET late.example.test",
        json!({}),
    );
    let line = serde_json::to_vec(store.events.last().unwrap()).unwrap();
    file.write_all(&line[..20]).unwrap();
    assert_eq!(page(&mut first, "")["total"], 15);
    file.write_all(&line[20..]).unwrap();
    file.write_all(b"\n{\"category\":\"network\",broken\n")
        .unwrap();
    let grown = page(&mut first, "");
    assert_eq!(
        (&grown["total"], &grown["index"]["malformed_records"]),
        (&json!(16), &json!("1"))
    );
    assert_eq!(grown["index"]["epoch"], epoch);
    drop(first);
    let mut reopened = RequestIndex::new(&path);
    let document = page(&mut reopened, "");
    assert_eq!(
        (&document["total"], &document["index"]["reopened"]),
        (&json!(16), &json!(true))
    );
    assert_eq!(document["index"]["epoch"], epoch);
    // A same-length rewrite rebuilds under a new epoch.
    let mut bytes = fs::read(&path).unwrap();
    bytes[10] = b' ';
    fs::write(&path, &bytes).unwrap();
    let rebuilt = page(&mut reopened, "");
    assert_ne!(rebuilt["index"]["epoch"], epoch);
    assert_eq!(
        (&rebuilt["total"], &rebuilt["index"]["reopened"]),
        (&json!(16), &json!(false))
    );
    assert_eq!(rebuilt["index"]["malformed_records"], "2");
    reopened.discard().unwrap();
    assert!(!sidecar.exists(), "a clear removes the derived copy");
    fs::write(&path, b"").unwrap();
    assert_eq!(page(&mut reopened, "")["total"], 0);
}

#[test]
fn a_line_torn_before_its_category_is_counted() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    store.push(42, 5, "request_initiated", b"", json!({}));
    let mut bytes = store.bytes();
    bytes.extend_from_slice(b"{\"protocol_version\":3,\"session\n");
    // A complete object of another category stays uncounted and unread.
    bytes.extend_from_slice(b"{\"category\":\"wasm\"}\n");
    fs::write(&path, bytes).unwrap();
    let mut index = RequestIndex::new(&path);
    assert_eq!(page(&mut index, "")["index"]["malformed_records"], "1");
}

#[test]
fn a_watch_match_counts_toward_its_renderer_member() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    store.push(42, 5, "request_initiated", b"", json!({}));
    store.push(42, 5, "request_watch_match", &[0; 80], json!({}));
    // A whole match: a no_script stack summary, rule 2, method matched.
    let mut matched = vec![1, 0, 128, 0, 2, 0x08];
    matched.resize(80, 0);
    matched.extend([2, 1]);
    matched.resize(128, 0);
    store.push(42, 6, "request_initiated", b"", json!({}));
    let sequence = store.push(42, 6, "request_watch_match", &matched, json!({}));
    store.push(42, 6, "request_watch_match", &matched, json!({}));
    store.push(42, 7, "request_initiated", b"", json!({}));
    fs::write(&path, store.bytes()).unwrap();
    let mut index = RequestIndex::new(&path);
    let rows = page(&mut index, "sort=capture&order=asc")["requests"].clone();
    let row = &rows[0];
    assert_eq!(row["records"], 2, "{row}");
    assert_eq!(row["members"][0]["records"], 2);
    // A match the core refuses still marks its row, with no rule.
    assert_eq!(row["watch"]["rule"], Value::Null, "{row}");
    assert_eq!(row["watch"]["sequence_number"], "2");
    // The first match names the rule; the row counts every match.
    assert_eq!(
        rows[1]["watch"],
        json!({"session_id": "1", "process_id": 42, "sequence_number": sequence,
            "frame_id": "9", "rule": 2, "method_matched": true})
    );
    assert_eq!(rows[1]["records"], 3);
    assert_eq!(rows[2]["watch"], Value::Null);
}

#[test]
fn unchanged_pages_are_not_modified_until_the_store_grows() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    write(&path, &fixture());
    let mut index = RequestIndex::new(&path);
    catch_up(&mut index);
    let query = RequestQuery::parse(&Query::new(""), "").unwrap();
    let Answer::Document(_, tag) = index.respond(&query, None).unwrap() else {
        panic!("document")
    };
    assert!(matches!(
        index.respond(&query, Some(&tag)).unwrap(),
        Answer::Unchanged(_)
    ));
    let other = RequestQuery::parse(&Query::new("limit=1"), "limit=1").unwrap();
    assert!(matches!(
        index.respond(&other, Some(&tag)).unwrap(),
        Answer::Document(..)
    ));
    let mut late = Store {
        events: Vec::new(),
        sequence: 900,
    };
    late.push(
        7,
        999,
        "request_started",
        b"GET late.example.test",
        json!({}),
    );
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(&late.bytes())
        .unwrap();
    catch_up(&mut index);
    let Answer::Document(document, _) = index.respond(&query, Some(&tag)).unwrap() else {
        panic!("a grown store answers again")
    };
    assert_eq!(document["total"], 16);
}

/// A cached answer is tagged by the marker read before it. An index caught up
/// with a missing store and the same index caught up with the store written
/// since must differ, or an answer read between the two, with nothing folded,
/// is served for as long as the store stays the same.
#[test]
fn a_progress_marker_never_returns_after_the_store_grew() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut index = RequestIndex::new(&path);
    index.refresh(Duration::ZERO).unwrap();
    let empty = index.progress_marker();
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    store.push(7, 1, "request_started", b"GET a.example.test", json!({}));
    write(&path, &store);
    index.refresh(Duration::ZERO).unwrap();
    assert!(!index.is_caught_up());
    let behind = index.progress_marker();
    catch_up(&mut index);
    let caught_up = index.progress_marker();
    assert_ne!(empty, caught_up);
    assert_ne!(behind, caught_up);
}
