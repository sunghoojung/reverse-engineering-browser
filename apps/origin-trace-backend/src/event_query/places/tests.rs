use super::*;
use crate::event_query::{
    EventFilter, read_request_range,
    tests::{event, store},
};
use serde_json::json;
use std::{fs, path::PathBuf};

fn of(sequence: u64, request: u64) -> Value {
    let mut event = event(sequence, "request_started", 1);
    event["request_id"] = json!(request.to_string());
    event
}

fn sequences(records: &[Value]) -> Vec<u64> {
    let number = |event: &Value| event_window::unsigned(&event["sequence_number"]);
    records.iter().map(|event| number(event).unwrap()).collect()
}

/// What a read of the request's own bytes gives.
fn alone(store: &Path, of: RequestBytes) -> Vec<Value> {
    let ids = vec![("session_id", of.session), ("request_id", of.request)];
    let range = RecordRange {
        first: of.first,
        end: of.end,
        indexed: true,
    };
    let filter = EventFilter::exact(&[], ids);
    read_request_range(store, range, &filter).unwrap().records
}

struct Overlapping {
    _root: tempfile::TempDir,
    path: PathBuf,
    rows: [RequestBytes; 5],
}

/// Ten records of requests that run beside each other. Request 5 is used
/// twice, as a renderer and the browser each count their own; 9 is of no row.
/// A torn line of the first 5, and a line past the record bound that names 6,
/// are both inside the bytes of 6.
fn overlapping() -> Overlapping {
    let mut events: Vec<_> = [5, 6, 9, 5, 6, 7, 5, 8, 5, 6]
        .iter()
        .enumerate()
        .map(|(n, request)| of(n as u64 + 1, *request))
        .collect();
    events[3]["artifact_id"] = json!("41");
    events[9]["artifact_id"] = json!("42");
    let (root, path, ends) = store(&events);
    let mut bytes = fs::read(&path).unwrap();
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
    Overlapping {
        _root: root,
        path,
        rows: [
            row(5, 0, 3),
            row(5, 6, 8),
            row(6, 1, 9),
            row(7, 5, 5),
            row(8, 7, 7),
        ],
    }
}

#[test]
fn one_walk_finds_the_records_of_every_request() {
    let Overlapping { path, rows, .. } = &overlapping();
    let mut places = Places::of(rows[..4].iter().copied());
    let mut asked = 0;
    places
        .walk(path, rows[..4].iter().copied(), || {
            asked += 1;
            Ok(())
        })
        .unwrap();
    assert_eq!(asked, 1);
    let expected = [vec![1, 4], vec![7, 9], vec![2, 5, 10], vec![6], vec![8]];
    for (row, expected) in rows.iter().zip(expected) {
        // 8 was not looked for, and is found for itself.
        let records = places.records(path, *row).unwrap();
        assert_eq!(sequences(&records), expected, "{row:?}");
        assert_eq!(records, alone(path, *row), "{row:?}");
    }
    // The artifacts the records name; 0 is none.
    let artifacts = rows.map(|row| places.artifacts(row));
    assert_eq!(artifacts, [vec![41], vec![], vec![42], vec![], vec![]]);
    // The walk ends when nobody waits for it, and needs no store for no rows.
    let gone = Places::of([]).walk(path, *rows, || Err(Error::new(503, "gone")));
    assert_eq!(gone.unwrap_err().status, 503);
    let missing = path.with_file_name("missing");
    Places::of([]).walk(&missing, [], || Ok(())).unwrap();
}

/// A page looks for the records of a few rows at a time, in any order, and
/// what it finds on the way to them is not read again.
#[test]
fn a_walk_goes_on_where_it_has_not_been() {
    let Overlapping { path, rows, .. } = &overlapping();
    for turn in 0..rows.len() {
        let mut places = Places::of(rows.iter().copied());
        let order: Vec<_> = (0..rows.len())
            .map(|at| rows[(turn + 2 * at) % rows.len()])
            .collect();
        for row in &order {
            let new = places.unwalked(row.first, row.end);
            let mut reads = 0;
            let counted = || {
                reads += 1;
                Ok(())
            };
            places.walk(path, [*row], counted).unwrap();
            assert_eq!(reads, new.len(), "{turn}: {row:?}");
            assert_eq!(places.records(path, *row).unwrap(), alone(path, *row));
        }
        // Every record is at one place, and the walked bytes are one range.
        assert_eq!(places.walked, BTreeMap::from([(0, rows[2].end)]), "{turn}");
        for row in rows {
            assert_eq!(places.records(path, *row).unwrap(), alone(path, *row));
        }
    }
    let mut places = Places::of([]);
    for (first, end) in [(10, 20), (40, 50), (20, 25)] {
        places.note(first, end);
    }
    assert_eq!(places.walked, BTreeMap::from([(10, 25), (40, 50)]));
    assert_eq!(places.unwalked(0, 60), [(0, 10), (25, 40), (50, 60)]);
    assert_eq!(places.unwalked(12, 45), [(25, 40)]);
    assert_eq!(places.unwalked(42, 50), []);
    assert_eq!(places.unwalked(30, 30), []);
    places.note(5, 45);
    assert_eq!(places.walked, BTreeMap::from([(5, 50)]));
}

/// While a session is captured a request gets records after it was looked for.
#[test]
fn a_request_that_got_more_records_has_the_new_ones_too() {
    let Overlapping { path, rows, .. } = &overlapping();
    let mut places = Places::of(*rows);
    places.walk(path, *rows, || Ok(())).unwrap();
    let old = fs::read(path).unwrap();
    let mut grown = old.clone();
    for (sequence, request) in [(11, 5), (12, 6), (13, 5)] {
        let mut event = of(sequence, request);
        event["artifact_id"] = json!((40 + sequence).to_string());
        serde_json::to_writer(&mut grown, &event).unwrap();
        grown.push(b'\n');
    }
    fs::write(path, &grown).unwrap();
    let row = RequestBytes {
        end: grown.len() as u64,
        ..rows[1]
    };
    // Without another walk they are read for this request alone.
    let expected = alone(path, row);
    assert_eq!(sequences(&expected), [7, 9, 11, 13]);
    assert_eq!(places.records(path, row).unwrap(), expected);
    // With one, only what is new of the store is read.
    let new = (old.len() as u64, grown.len() as u64);
    assert_eq!(places.unwalked(row.first, row.end), [new]);
    places.walk(path, [row], || Ok(())).unwrap();
    assert_eq!(places.records(path, row).unwrap(), expected);
    assert_eq!(places.artifacts(row), [51, 53]);
}

/// The bytes are those of the store the index read. A store that no longer
/// holds them is an error, before the walk and after it, and never a request
/// that has fewer records.
#[test]
fn a_store_that_no_longer_holds_the_records_is_an_error() {
    type Change<'a> = (&'a str, u16, &'a dyn Fn(&Path, Vec<u8>));
    let changes: [Change; 5] = [
        ("removed", 500, &|path, _| fs::remove_file(path).unwrap()),
        ("emptied", 409, &|path, _| fs::write(path, b"").unwrap()),
        ("cut at a record", 409, &|path, bytes| {
            let last = bytes[..bytes.len() - 1].iter().rposition(|b| *b == b'\n');
            fs::write(path, &bytes[..=last.unwrap()]).unwrap();
        }),
        ("other bytes", 409, &|path, bytes| {
            fs::write(path, vec![b'x'; bytes.len() + 9]).unwrap();
        }),
        ("other records", 409, &|path, bytes| {
            let text = String::from_utf8(bytes).unwrap();
            let text = text.replace("\"session_id\":\"1\"", "\"session_id\":\"2\"");
            fs::write(path, text).unwrap();
        }),
    ];
    for (name, status, change) in changes {
        let Overlapping { path, rows, .. } = &overlapping();
        // The one that reaches to the end of the store.
        let row = rows[2];
        let mut places = Places::of([row]);
        places.walk(path, [row], || Ok(())).unwrap();
        change(path, fs::read(path).unwrap());
        let error = places.records(path, row).unwrap_err();
        assert_eq!((error.status, name), (status, name), "{}", error.message);
        let mut later = Places::of([row]);
        let walked = later.walk(path, [row], || Ok(()));
        if name == "other records" {
            // These are records as good as any. The index says that they are of
            // another store, see `RequestIndex::still`.
            walked.unwrap();
            continue;
        }
        let error = walked.unwrap_err();
        assert_eq!((error.status, name), (status, name), "{}", error.message);
        let error = later.records(path, row).unwrap_err();
        assert_eq!((error.status, name), (status, name), "{}", error.message);
    }
}

/// A store can be cut at any moment of a read, also between two of its bytes.
#[test]
fn a_store_cut_while_it_is_read_is_named_as_that() {
    let Overlapping { path, .. } = &overlapping();
    let mut file = File::open(path).unwrap();
    let length = file.metadata().unwrap().len();
    let error = page::forward(&mut file, length + 1, 0, length + 1, 4096, &mut |_, _| {
        Ok(true)
    });
    assert_eq!(error.unwrap_err().message, store_changed().message);
    let end = 1 + fs::read(path)
        .unwrap()
        .iter()
        .position(|b| *b == b'\n')
        .unwrap() as u64;
    let line = RecordRange {
        first: 0,
        end,
        indexed: true,
    };
    let mut held = Vec::new();
    visit_lines_at(&mut file, &[line, line], |line| {
        held.push(line.is_some());
        fs::write(path, b"").unwrap();
        Ok(())
    })
    .unwrap();
    assert_eq!(held, [true, false]);
}

/// Two damaged lines, each past the record bound. One of 70 KB lies across the
/// pieces the store is read in, near the end of what a first walk is asked for:
/// what follows it must not be found twice by the walk that goes on from there.
#[test]
fn a_line_past_the_record_bound_changes_nothing_around_it() {
    let events: Vec<_> = (1..=12).map(|n| of(n, n)).collect();
    let (_root, path, ends) = store(&events);
    let mut bytes = fs::read(&path).unwrap();
    let long = format!("{{\"damaged\":\"{}\"}}\n", "a".repeat(70_000));
    bytes.splice(ends[6] as usize..ends[6] as usize, long.bytes());
    fs::write(&path, &bytes).unwrap();
    let added = long.len() as u64;
    let rows: Vec<RequestBytes> = (0..12)
        .map(|n| RequestBytes {
            session: 1,
            request: n as u64 + 1,
            first: if n == 0 {
                0
            } else {
                ends[n - 1] + if n > 7 { added } else { 0 }
            },
            end: ends[n] + if n > 6 { added } else { 0 },
        })
        .collect();
    let mut places = Places::of(rows.iter().copied());
    places
        .walk(&path, rows[..8].iter().copied(), || Ok(()))
        .unwrap();
    places
        .walk(&path, rows[8..].iter().copied(), || Ok(()))
        .unwrap();
    for row in &rows {
        let records = places.records(&path, *row).unwrap();
        assert_eq!(sequences(&records), [row.request], "{row:?}");
    }
}

/// A line that is a record but for its length, padded to one byte past the
/// bound, is damage as any other: it is left out, and the request is read.
#[test]
fn a_record_one_byte_past_the_bound_is_left_out() {
    let (_root, path, ends) = store(&[of(1, 5), of(2, 5), of(3, 5)]);
    let bytes = fs::read(&path).unwrap();
    let mut long = serde_json::to_vec(&of(9, 5)).unwrap();
    long.resize(EVENT_RECORD_BYTES + 1, b' ');
    long.push(b'\n');
    let at = ends[0] as usize;
    fs::write(&path, [&bytes[..at], &long, &bytes[at..]].concat()).unwrap();
    let row = RequestBytes {
        session: 1,
        request: 5,
        first: 0,
        end: (bytes.len() + long.len()) as u64,
    };
    let mut places = Places::of([row]);
    places.walk(&path, [row], || Ok(())).unwrap();
    assert_eq!(alone(&path, row).len(), 3);
    assert_eq!(places.records(&path, row).unwrap(), alone(&path, row));
}
