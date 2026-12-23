use super::*;
use serde_json::json;
use std::io::Write;

fn record(session: u64, request: u64, sequence: u64) -> String {
    let event = json!({"protocol_version": 3, "session_id": session.to_string(),
        "sequence_number": sequence.to_string(), "monotonic_time_ns": (sequence * 10).to_string(),
        "navigation_id": "1", "frame_id": "1", "artifact_id": "0",
        "request_id": request.to_string(), "process_id": 7, "tab_id": 3, "category": "network",
        "type": "request_started", "payload_encoding": "hex", "payload": "", "payload_size": 0});
    format!("{event}\n")
}

fn whole(store: &Path, key: RequestKey, range: RecordRange) -> Vec<Value> {
    let ids = vec![("session_id", key.0), ("request_id", key.1)];
    read_request_range(store, range, &EventFilter::exact(&[], ids))
        .unwrap()
        .records
}

/// Forty requests that all run at the same time, each with five records spread
/// over the store, between lines that are damaged, too long or of nobody.
fn overlapping() -> (tempfile::NamedTempFile, Vec<(RequestKey, RecordRange)>) {
    let mut store = tempfile::NamedTempFile::new().unwrap();
    let mut at = 0;
    let mut ranges: HashMap<RequestKey, RecordRange> = HashMap::new();
    let mut sequence = 0;
    for turn in 0..5 {
        for request in 1..=40 {
            sequence += 1;
            // The same number in another session is another request.
            let key = (1 + request % 2, request / 2 + 1);
            let line = record(key.0, key.1, sequence);
            store.write_all(line.as_bytes()).unwrap();
            let end = at + line.len() as u64;
            let range = ranges.entry(key).or_insert(RecordRange {
                first: at,
                end,
                indexed: true,
            });
            range.end = end;
            at = end;
        }
        let mut between = vec!["{\"session_id\":\"1\",\n".to_owned(), "\n".to_owned()];
        between.push(format!("{}\n", "x".repeat(EVENT_RECORD_BYTES * (turn + 1))));
        // The last of two names counts, as it does for a whole read.
        between.push(record(9, 9, 1000).replace("{", "{\"request_id\":\"3\","));
        for line in between {
            store.write_all(line.as_bytes()).unwrap();
            at += line.len() as u64;
        }
    }
    store.flush().unwrap();
    (store, ranges.into_iter().collect())
}

#[test]
fn requests_that_overlap_are_found_in_one_walk_with_every_record() {
    let (store, ranges) = overlapping();
    assert_eq!(ranges.len(), 40);
    let found = RequestRecords::find(store.path(), &ranges).unwrap();
    for (key, range) in &ranges {
        let records = found.read(store.path(), *key, *range).unwrap();
        assert_eq!(records.len(), 5, "{key:?}");
        assert_eq!(records, whole(store.path(), *key, *range), "{key:?}");
        // A row that begins later or ends earlier has only its own records.
        let part = RecordRange {
            first: found.0[key].records[1].first,
            end: found.0[key].records[3].end,
            indexed: true,
        };
        let records = found.read(store.path(), *key, part).unwrap();
        assert_eq!(records, whole(store.path(), *key, part), "{key:?}");
        assert_eq!(records.len(), 3);
    }

    // The ranges add up to many times the store, and the walk to one time.
    let length = store.path().metadata().unwrap().len();
    let sum = |ranges: &[RecordRange]| ranges.iter().map(|r| r.end - r.first).sum::<u64>();
    let asked: Vec<_> = ranges.iter().map(|(_, range)| *range).collect();
    assert!(sum(&asked) > 20 * length);
    assert!(sum(&merged(asked.into_iter())) <= length);
}

#[test]
fn ranges_are_walked_in_order_and_each_byte_once() {
    let range = |first, end| RecordRange {
        first,
        end,
        indexed: true,
    };
    let ranges = [
        range(50, 60),
        range(0, 10),
        range(5, 20),
        range(6, 7),
        range(20, 30),
        range(40, 40),
    ];
    assert_eq!(merged(ranges.into_iter()), [range(0, 30), range(50, 60)]);
}

/// While a session is captured a request can get records after it was looked for.
#[test]
fn a_request_that_grew_and_one_that_was_not_looked_for_are_read_whole() {
    let (mut store, ranges) = overlapping();
    let (key, range) = ranges[0];
    let found = RequestRecords::find(store.path(), &ranges[..1]).unwrap();
    let line = record(key.0, key.1, 999);
    store.write_all(line.as_bytes()).unwrap();
    store.flush().unwrap();
    let grown = RecordRange {
        end: store.path().metadata().unwrap().len(),
        ..range
    };
    let records = found.read(store.path(), key, grown).unwrap();
    assert_eq!(records.len(), 6);
    assert_eq!(records, whole(store.path(), key, grown));
    let (other, range) = ranges[1];
    let records = found.read(store.path(), other, range).unwrap();
    assert_eq!(records, whole(store.path(), other, range));
}

/// The offsets are of the store the index read. Another store in its place is
/// an error and not an empty answer.
#[test]
fn a_store_that_was_replaced_is_refused() {
    let (store, ranges) = overlapping();
    let (key, range) = ranges[0];
    let mut other = tempfile::NamedTempFile::new().unwrap();
    other
        .write_all(&vec![b'x'; range.end as usize + 9])
        .unwrap();
    let inside = RecordRange { first: 3, ..range };
    assert!(RequestRecords::find(other.path(), &[(key, inside)]).is_err());
    std::fs::write(other.path(), b"").unwrap();
    assert!(RequestRecords::find(other.path(), &[(key, inside)]).is_err());
    let missing = store.path().with_extension("gone");
    let found = RequestRecords::find(&missing, &ranges).unwrap();
    assert!(found.read(&missing, key, inside).is_err());
}
