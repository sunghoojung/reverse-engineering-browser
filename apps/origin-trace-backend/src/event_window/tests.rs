use super::*;
use crate::app::validate_event;
use std::{fs, io::Write, time::Instant};

fn event(sequence: u64, category: &str, kind: &str, payload: &str) -> Value {
    json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
        "monotonic_time_ns":"1","navigation_id":"1","frame_id":"1","artifact_id":"0",
        "request_id":"1","process_id":7,"category":category,"type":kind,
        "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len()})
}
fn line(event: &Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(event).unwrap();
    bytes.push(b'\n');
    bytes
}
fn write(path: &Path, events: &[Value]) -> Vec<u8> {
    let bytes: Vec<u8> = events.iter().flat_map(line).collect();
    fs::write(path, &bytes).unwrap();
    bytes
}
fn poll(cache: &mut EventWindowCache, path: &Path, limit: usize) -> EventWindow {
    cache.read(path, limit, validate_event, None).unwrap()
}
fn ids(events: &[Value]) -> Vec<u64> {
    events
        .iter()
        .map(|event| unsigned(&event["sequence_number"]).unwrap())
        .collect()
}
fn cache_with_budget(maximum_bytes: usize) -> EventWindowCache {
    EventWindowCache {
        maximum_bytes,
        ..Default::default()
    }
}

#[test]
fn newest_independent_network_retention_and_gap_scope() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events");
    let mut events = vec![
        event(1, "network", "request_started", ""),
        event(2, "network", "request_failed", ""),
    ];
    events.extend((3..=6).map(|n| event(n, "webgl", "api_call", "")));
    events.push(event(7, "canvas", "api_call", ""));
    write(&path, &events);
    let mut cache = EventWindowCache::default();
    let window = poll(&mut cache, &path, 1);
    assert_eq!(ids(&window.events), vec![7]);
    assert_eq!(ids(&window.network_events), vec![2]);
    assert_eq!(window.coverage["network_events_limited"], true);
    // Gap rows cannot consume network capacity, even after a full general-window slide.
    events.extend((8..=30).map(|n| event(n, "canvas", "gap", "4")));
    write(&path, &events);
    let window = poll(&mut cache, &path, 2);
    assert_eq!(ids(&window.network_events), vec![1, 2]);
    assert_eq!(window.queue_drops, 23 * 4);
    assert_eq!(window.coverage["scope"], "store");
}

#[test]
fn request_target_and_body_records_share_the_network_window() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events");
    let mut events = vec![
        event(1, "network", "request_started", ""),
        event(2, "network", "request_target", ""),
        event(3, "network", "request_body", ""),
        event(4, "network", "response_body", ""),
    ];
    events.extend((5..=40).map(|n| event(n, "canvas", "api_call", "")));
    write(&path, &events);
    let window = poll(&mut EventWindowCache::default(), &path, 4);
    // Busy fingerprint traffic cannot evict a request's own child records.
    assert_eq!(ids(&window.network_events), vec![1, 2, 3, 4]);
}

#[test]
fn exact_record_boundaries_and_sliding_overlap_reuse() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events");
    let events: Vec<_> = (10..=19)
        .map(|n| event(n, "canvas", "api_call", ""))
        .collect();
    let bytes = write(&path, &events);
    let size = line(&events[0]).len();
    let mut cache = cache_with_budget(5 * size);
    let window = poll(&mut cache, &path, 10);
    assert_eq!(ids(&window.events), vec![15, 16, 17, 18, 19]);
    assert_eq!(cache.parsed_records, 5);
    assert_eq!(window.coverage["scan_start"], (5 * size).to_string());
    assert_eq!(window.coverage["scope"], "bounded_tail");
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(&line(&event(20, "canvas", "api_call", "")))
        .unwrap();
    let window = poll(&mut cache, &path, 10);
    assert_eq!(ids(&window.events), vec![16, 17, 18, 19, 20]);
    assert_eq!(
        cache.parsed_records, 1,
        "a full tail slide reuses overlap summaries, not JSON parsing"
    );
    // Move the cut one byte inside a record; only that partial record is omitted.
    let mut partial = super::EventWindowCache {
        maximum_bytes: 5 * size - 1,
        ..Default::default()
    };
    let window = poll(&mut partial, &path, 10);
    assert_eq!(ids(&window.events), vec![17, 18, 19, 20]);
    assert_eq!(window.coverage["scan_start"], (7 * size).to_string());
    assert_eq!(
        window.coverage["scan_end"],
        (bytes.len() + size).to_string()
    );
}

#[test]
fn cache_invalidates_predecessor_rewrite_rotation_truncation_and_bad_tail() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events");
    let events: Vec<_> = (10..=19)
        .map(|n| event(n, "canvas", "api_call", ""))
        .collect();
    let mut bytes = write(&path, &events);
    let size = line(&events[0]).len();
    let mut cache = cache_with_budget(5 * size);
    assert_eq!(poll(&mut cache, &path, 10).events.len(), 5);
    // Change only the byte preceding an otherwise identical cached suffix.
    bytes[5 * size - 1] = b' ';
    fs::write(&path, &bytes).unwrap();
    assert_eq!(
        ids(&poll(&mut cache, &path, 10).events),
        vec![16, 17, 18, 19]
    );
    assert_eq!(cache.parsed_records, 4);
    write(&path, &events);
    let _ = poll(&mut cache, &path, 10);
    let old_time = fs::metadata(&path).unwrap().modified().unwrap();
    let mut rewritten = events.clone();
    rewritten[6]["sequence_number"] = json!("99");
    write(&path, &rewritten);
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(old_time))
        .unwrap();
    assert_eq!(
        ids(&poll(&mut cache, &path, 10).events),
        vec![15, 99, 17, 18, 19]
    );
    assert_eq!(cache.parsed_records, 5);
    let replacement = root.path().join("rotated");
    write(&replacement, &events);
    fs::rename(replacement, &path).unwrap();
    let _ = poll(&mut cache, &path, 10);
    assert_eq!(cache.parsed_records, 5);
    write(&path, &events[..1]);
    assert_eq!(ids(&poll(&mut cache, &path, 10).events), vec![10]);
    // A torn tail still being written is omitted, and it is not damage.
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"{\"protocol_version\":")
        .unwrap();
    let window = poll(&mut cache, &path, 10);
    assert_eq!(ids(&window.events), vec![10]);
    assert_eq!(window.coverage["malformed_lines"], 0);
    write(&path, &events[..2]);
    assert_eq!(poll(&mut cache, &path, 10).events.len(), 2);
    assert_eq!(cache.parsed_records, 2);
}

#[test]
fn unreadable_lines_are_counted_and_skipped_across_polls() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events");
    let good = |n| line(&event(n, "canvas", "api_call", ""));
    let mut invalid = event(4, "canvas", "gap", "");
    invalid["payload"] = json!("not-hex");
    let mut bytes = good(1);
    bytes.extend_from_slice(b"{\"category\":\"network\",\"broken\":true\n");
    bytes.extend(good(2));
    bytes.extend_from_slice(b"not json\n");
    bytes.extend_from_slice(b"[]\n");
    bytes.extend(line(&invalid));
    bytes.extend(good(3));
    fs::write(&path, &bytes).unwrap();
    let mut cache = EventWindowCache::default();
    let window = poll(&mut cache, &path, 10);
    assert_eq!(ids(&window.events), vec![1, 2, 3]);
    assert_eq!(window.coverage["malformed_lines"], 4);
    // A slide past the first damaged line neither recounts nor forgets the rest.
    let broken = b"{\"category\":\"network\",\"broken\":true\n".len();
    cache.maximum_bytes = bytes.len() - broken;
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(&good(5))
        .unwrap();
    let window = poll(&mut cache, &path, 10);
    assert_eq!(ids(&window.events), vec![2, 3, 5]);
    assert_eq!(window.coverage["malformed_lines"], 3);
    assert_eq!(cache.parsed_records, 1);
    // An oversized line, then a whole store of nothing readable.
    cache.maximum_bytes = SCAN_BYTES;
    fs::write(&path, b"[]\n").unwrap();
    let window = poll(&mut cache, &path, 10);
    assert!(window.events.is_empty());
    assert_eq!(window.coverage["malformed_lines"], 1);
    let mut oversized = vec![b'x'; 4097];
    oversized.push(b'\n');
    oversized.extend(good(9));
    fs::write(&path, &oversized).unwrap();
    let window = poll(&mut cache, &path, 10);
    assert_eq!(ids(&window.events), vec![9]);
    assert_eq!(window.coverage["malformed_lines"], 1);
    // A partial record past any record size can never become one.
    fs::write(&path, vec![b'x'; 4097]).unwrap();
    let window = poll(&mut cache, &path, 10);
    assert!(window.events.is_empty());
    assert_eq!(window.coverage["malformed_lines"], 1);
}

#[test]
fn more_damage_than_the_cache_remembers_stays_counted_and_is_not_cached() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events");
    let mut bytes = line(&event(1, "canvas", "api_call", ""));
    bytes.extend(b"x\n".repeat(MAX_REMEMBERED_DAMAGED + 3));
    fs::write(&path, &bytes).unwrap();
    let mut cache = EventWindowCache::default();
    let window = poll(&mut cache, &path, 10);
    assert_eq!(ids(&window.events), vec![1]);
    assert_eq!(
        window.coverage["malformed_lines"],
        MAX_REMEMBERED_DAMAGED as u64 + 3
    );
    assert!(cache.snapshot.is_none());
}

#[test]
fn complete_unterminated_record_is_reparsed_on_append_and_limits_are_honest() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events");
    let first = event(1, "webgl", "gap", "280");
    let second = event(2, "network", "request_failed", "");
    fs::write(&path, serde_json::to_vec(&first).unwrap()).unwrap();
    let mut cache = EventWindowCache::default();
    assert_eq!(poll(&mut cache, &path, 2).queue_drops, 280);
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(b"\n").unwrap();
    file.write_all(&line(&second)).unwrap();
    let window = poll(&mut cache, &path, 1);
    assert_eq!(window.queue_drops, 280);
    assert_eq!(cache.parsed_records, 2);
    assert_eq!(ids(&window.network_events), vec![2]);
    assert_eq!(window.coverage["scope"], "store");
    cache.maximum_bytes = line(&second).len();
    let window = poll(&mut cache, &path, 1);
    assert_eq!(window.queue_drops, 0);
    assert_eq!(window.coverage["scope"], "bounded_tail");
    assert_eq!(window.coverage["events_limited"], false);
}

#[test]
fn delayed_ack_ids_close_holes_without_resequencing() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events");
    for sequences in [vec![3, 1, 2], vec![1, 4, 2, 3], vec![3, 1, 2, 2]] {
        let events: Vec<_> = sequences
            .iter()
            .map(|&n| event(n, "canvas", "api_call", ""))
            .collect();
        write(&path, &events);
        let mut cache = EventWindowCache::default();
        let window = poll(&mut cache, &path, 10);
        assert_eq!(window.sequence_gaps, 0);
        assert_eq!(ids(&window.events), sequences);
    }
}

#[test]
fn summary_stream_order_drop_parsing_and_saturation() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events");
    let mut events: Vec<_> = [1, 3, 2, 5]
        .into_iter()
        .map(|n| event(n, "canvas", "api_call", ""))
        .collect();
    let mut other = event(900, "canvas", "api_call", "");
    other["process_id"] = json!(8);
    events.insert(2, other);
    events.push(event(6, "webgl", "gap", "18446744073709551615"));
    events.push(event(7, "webgl", "gap", "1"));
    write(&path, &events);
    let mut cache = EventWindowCache::default();
    let window = poll(&mut cache, &path, 1);
    assert_eq!(window.sequence_gaps, 1);
    assert_eq!(window.queue_drops, u64::MAX);
    assert!(window.queue_drops_saturated);
    for payload in [
        "",
        "0",
        "01",
        "-1",
        "+1",
        " 2",
        "2 ",
        "18446744073709551616",
    ] {
        write(&path, &[event(1, "webgl", "gap", payload)]);
        assert_eq!(poll(&mut cache, &path, 1).queue_drops, 1);
    }
    // A malformed old record is left out of the summary and counted, never trusted.
    events[0]["payload"] = json!("not-hex");
    write(&path, &events);
    let window = poll(&mut cache, &path, 1);
    assert_eq!(window.coverage["malformed_lines"], 1);
    assert_eq!(window.sequence_gaps, 1);
}

#[test]
fn named_gap_reasons_are_listed_by_category_beside_unchanged_drop_weights() {
    const PAIRS: u64 = 200;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events");
    // The live Wasm budgets from one capture, plus a real numeric queue gap.
    let mut events = vec![
        event(1, "vm", "gap", "native_wasm_dispatch_budget_incomplete"),
        event(2, "vm", "gap", "native_wasm_indirect_budget_incomplete"),
        event(3, "canvas", "gap", "5"),
        event(4, "vm", "gap", "native_wasm_dispatch_budget_incomplete"),
        event(5, "vm", "gap", "native_wasm_dispatch_transport_unavailable"),
    ];
    write(&path, &events);
    let mut cache = EventWindowCache::default();
    let window = poll(&mut cache, &path, 1);
    // Every marker keeps its documented queue_drops weight.
    assert_eq!(window.queue_drops, 5 + 4);
    assert_eq!(window.sequence_gaps, 0);
    let named: Vec<_> = window
        .named_gaps
        .iter()
        .map(|gap| (gap.category.as_str(), gap.reason.as_str(), gap.count))
        .collect();
    assert_eq!(
        named,
        vec![
            ("vm", "native_wasm_dispatch_budget_incomplete", 2),
            ("vm", "native_wasm_indirect_budget_incomplete", 1),
            ("vm", "native_wasm_dispatch_transport_unavailable", 1),
        ]
    );
    // Counts, malformed counts and non-identifier text stay queue-drop markers.
    for payload in [
        "",
        "0",
        "01",
        "-1",
        "7",
        " 2",
        "Native_gap",
        "native-gap",
        "1native",
        "_native",
        "native gap",
        "<b>gap</b>",
    ] {
        write(&path, &[event(1, "vm", "gap", payload)]);
        let window = poll(&mut cache, &path, 1);
        assert!(window.named_gaps.is_empty(), "{payload:?}");
        assert_eq!(window.queue_drops, if payload == "7" { 7 } else { 1 });
    }
    let mut truncated = event(1, "vm", "gap", "native_wasm_dispatch_budget");
    truncated["payload_truncated"] = json!(true);
    let mut unnamed_category = event(2, "vm", "gap", "native_wasm_dispatch_budget_incomplete");
    unnamed_category["category"] = json!("VM");
    write(&path, &[truncated, unnamed_category]);
    let window = poll(&mut cache, &path, 1);
    assert!(window.named_gaps.is_empty());
    assert_eq!(window.queue_drops, 2);
    // Every distinct pair is listed, however many there are.
    events = (0..=PAIRS)
        .map(|n| event(n + 1, "vm", "gap", &format!("native_reason_{n}")))
        .collect();
    write(&path, &events);
    let window = poll(&mut cache, &path, 1);
    assert_eq!(window.named_gaps.len(), PAIRS as usize + 1);
    assert_eq!(window.named_gaps[0].reason, "native_reason_0");
    assert_eq!(window.queue_drops, PAIRS + 1);
    // Summaries follow the scanned scope: an older named marker leaves with it.
    let first = line(&events[0]).len();
    cache.maximum_bytes = fs::metadata(&path).unwrap().len() as usize - first;
    let window = poll(&mut cache, &path, 1);
    assert_eq!(window.coverage["scope"], "bounded_tail");
    assert_eq!(window.named_gaps[0].reason, "native_reason_1");
    assert_eq!(window.named_gaps.len(), PAIRS as usize);
}

#[test]
fn cached_and_fresh_windows_match_through_file_lifecycle_and_limit_changes() {
    fn compare(cache: &mut EventWindowCache, path: &Path, limit: usize) {
        let mut fresh = cache_with_budget(cache.maximum_bytes);
        assert_eq!(poll(cache, path, limit), poll(&mut fresh, path, limit));
    }
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events");
    let events: Vec<_> = (10_000..15_205)
        .map(|n| {
            if n % 10 == 0 {
                event(n, "network", "request_failed", "fixture.local")
            } else if n % 997 == 0 {
                event(n, "vm", "gap", "native_js_dispatch_budget_incomplete")
            } else {
                event(n, "canvas", "api_call", "draw")
            }
        })
        .collect();
    let mut bytes = write(&path, &events);
    let mut cache = cache_with_budget(bytes.len());
    for limit in [1, 5000, 7, 5000] {
        compare(&mut cache, &path, limit);
    }
    bytes.extend(serde_json::to_vec(&event(15_205, "network", "response_completed", "")).unwrap());
    fs::write(&path, &bytes).unwrap(); // Complete, unterminated tail and sliding start.
    compare(&mut cache, &path, 5000);
    bytes.push(b'\n');
    bytes.extend(line(&event(15_206, "network", "request_redirected", "")));
    fs::write(&path, &bytes).unwrap();
    for limit in [2, 5000, 100] {
        compare(&mut cache, &path, limit);
    }
    let saved = bytes.clone();
    bytes.extend_from_slice(b"{\"protocol_version\":");
    fs::write(&path, &bytes).unwrap();
    compare(&mut cache, &path, 5000); // A torn tail is omitted, cached or not.
    fs::write(&path, &saved).unwrap();
    compare(&mut cache, &path, 5000);
    // Same-size valid rewrite, atomic replacement, truncation, disappearance,
    // and recreation must all match a reader with no prior cache authority.
    let mut rewritten = events.clone();
    rewritten[150]["sequence_number"] = json!("99999");
    write(&path, &rewritten);
    compare(&mut cache, &path, 5000);
    let replacement = root.path().join("replacement");
    write(&replacement, &events);
    fs::rename(replacement, &path).unwrap();
    compare(&mut cache, &path, 5000);
    write(&path, &events[..3]);
    compare(&mut cache, &path, 2);
    fs::remove_file(&path).unwrap();
    compare(&mut cache, &path, 5000);
    write(&path, &events);
    compare(&mut cache, &path, 5000);
}

#[test]
#[ignore = "representative release-mode timing, run explicitly"]
fn benchmark_cold_warm_append_and_full_slide() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events");
    let record = line(&event(100_000, "canvas", "api_call", &"x".repeat(128)));
    let count = SCAN_BYTES / record.len() + 2;
    let mut bytes = Vec::with_capacity(count * record.len());
    for _ in 0..count {
        bytes.extend_from_slice(&record);
    }
    fs::write(
        &path,
        &bytes[..bytes.len() / 2 / record.len() * record.len()],
    )
    .unwrap();
    let mut cache = EventWindowCache::default();
    let _ = poll(&mut cache, &path, 5000);
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(&record)
        .unwrap();
    let begin = Instant::now();
    let _ = poll(&mut cache, &path, 5000);
    let append_time = begin.elapsed();
    assert_eq!(cache.parsed_records, 1);
    fs::write(&path, &bytes).unwrap();
    let mut cache = EventWindowCache::default();
    let begin = Instant::now();
    let cold = poll(&mut cache, &path, 5000);
    let cold_time = begin.elapsed();
    assert_eq!(cold.coverage["scope"], "bounded_tail");
    let begin = Instant::now();
    let warm = poll(&mut cache, &path, 5000);
    let warm_time = begin.elapsed();
    assert_eq!(cache.parsed_records, 0);
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(&record)
        .unwrap();
    let begin = Instant::now();
    let slide = poll(&mut cache, &path, 5000);
    let slide_time = begin.elapsed();
    assert_eq!(cache.parsed_records, 1);
    assert_eq!(cold.events, warm.events);
    assert_eq!(warm.events, slide.events);
    eprintln!(
        "64 MiB bounded event scan: cold={cold_time:?}, unchanged={warm_time:?}, 32 MiB warm append={append_time:?}, one-record full slide={slide_time:?}; records={count}"
    );
}
