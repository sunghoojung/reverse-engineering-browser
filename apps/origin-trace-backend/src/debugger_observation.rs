//! Debugger records: the observations of protocol/native-debugger-observation-v1.md
//! and what the pausing debugger did, protocol/native-debugger-pause-v1.md.

use std::{
    path::Path,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use crate::{
    error::Result,
    event_index::Indexes,
    event_query::{self, Cursor, EventFilter},
    index_db::{self, SqlResult},
    request_stack::{self, u16_at, u32_at},
};

/// The observations. The event index stores a record's place in this list, so
/// it only ever grows at its end.
pub const TYPES: [&str; 6] = [
    "request_watch_match",
    "listener_dispatch",
    "timer_observation",
    "csp_violation",
    "exception_observation",
    "dom_mutation",
];
/// What the pausing debugger did. Read by their own type only: no thread scope
/// or count of the observations includes them.
pub const PAUSE_TYPES: [&str; 4] = [
    "debugger_attached",
    "debugger_paused",
    "debugger_resumed",
    "debugger_breakpoint",
];
/// The record type of either list that `kind` names.
pub fn known(kind: &str) -> Option<&'static str> {
    TYPES
        .iter()
        .chain(&PAUSE_TYPES)
        .find(|known| **known == kind)
        .copied()
}
pub const RECENT: usize = 32;
/// The most records one filtered read returns.
pub const PAGE: usize = 256;
pub(crate) const BUDGET_REASON: &str = "debugger_observation_budget";

const TARGETS: [&str; 5] = ["element", "document", "window", "node", "other"];
const EXCEPTIONS: [&str; 3] = ["uncaught", "caught", "unhandled_rejection"];
const MUTATIONS: [&str; 3] = ["attribute", "subtree", "removal"];
// network::mojom::CSPDirectiveName at the Chromium pin.
const DIRECTIVES: [&str; 30] = [
    "unknown",
    "base-uri",
    "block-all-mixed-content",
    "child-src",
    "connect-src",
    "default-src",
    "fenced-frame-src",
    "font-src",
    "form-action",
    "frame-ancestors",
    "frame-src",
    "img-src",
    "manifest-src",
    "media-src",
    "object-src",
    "report-to",
    "report-uri",
    "require-trusted-types-for",
    "sandbox",
    "script-src",
    "script-src-v2",
    "script-src-attr",
    "script-src-elem",
    "style-src",
    "style-src-attr",
    "style-src-elem",
    "treat-as-public-address",
    "trusted-types",
    "upgrade-insecure-requests",
    "worker-src",
];

// Numbers 1 on, include/reb/debugger_pause.hpp.
const CLEARS: [&str; 5] = ["navigated", "released", "replaced", "peer_lost", "idle"];
const PAUSES: [&str; 6] = [
    "breakpoint",
    "exception",
    "step",
    "pause",
    "debugger_statement",
    "other",
];
const RESUMES: [&str; 7] = [
    "resume",
    "step",
    "release",
    "expired",
    "cleared",
    "other_document",
    "continued_elsewhere",
];
const BREAKPOINT_PHASES: [&str; 3] = ["set", "removed", "refused"];
const BREAKPOINT_KINDS: [&str; 3] = ["line", "conditional", "logpoint"];
/// The most frames and async frames one record counts.
const FRAMES: u16 = 1024;
const ASYNC_FRAMES: u16 = 32;

/// The word a number from 1 on names.
fn word(words: &[&'static str], number: u8) -> Option<&'static str> {
    words.get(usize::from(number).checked_sub(1)?).copied()
}

/// A kind 1 frame, or null for an all-zero one.
fn frame(bytes: &[u8]) -> Option<Value> {
    if bytes.iter().all(|b| *b == 0) {
        return Some(Value::Null);
    }
    let script_id = u32_at(bytes, 4);
    (bytes[0] == 1 && script_id != 0 && u16_at(bytes, 2) == 0 && bytes[1] & !3 == 0).then(|| {
        json!({"script_id": script_id, "position": u32_at(bytes, 8),
            "function_start": u32_at(bytes, 12)})
    })
}

/// Printable ASCII of `length` bytes followed by zeros, as the core requires.
fn name(field: &[u8], length: u8, required: bool) -> Option<String> {
    let length = usize::from(length);
    let (text, rest) = field.split_at_checked(length)?;
    (!(required && text.is_empty())
        && text.iter().all(|b| (0x21..0x7f).contains(b))
        && rest.iter().all(|b| *b == 0))
    .then(|| String::from_utf8_lossy(text).into_owned())
}

fn detail(kind: &str, t: &[u8]) -> Option<Value> {
    let zero = |range: std::ops::Range<usize>| t[range].iter().all(|b| *b == 0);
    let id = |at: usize, size: usize| {
        let number = t[at..at + size]
            .iter()
            .rev()
            .fold(0u64, |number, byte| number << 8 | u64::from(*byte));
        (number != 0).then(|| number.to_string())
    };
    Some(match kind {
        "debugger_attached" if (1..=2).contains(&t[0]) && zero(2..4) && zero(8..48) => {
            let attach = t[0] == 1;
            if attach != (t[1] == 0) || attach && !zero(4..8) {
                return None;
            }
            json!({
                "phase": if attach { "attach" } else { "detach" },
                "clear": if attach { Value::Null } else { json!(word(&CLEARS, t[1])?) },
                "breakpoints_dropped": u32_at(t, 4),
            })
        }
        "debugger_paused"
            if t[1] & !1 == 0
                && u16_at(t, 2) <= FRAMES
                && u16_at(t, 4) <= ASYNC_FRAMES
                && zero(6..8)
                && (t[0] == 1 || zero(16..20))
                && zero(20..48) =>
        {
            json!({
                "reason": word(&PAUSES, t[0])?,
                "frames": u16_at(t, 2),
                "frames_truncated": t[1] == 1,
                "async_frames": u16_at(t, 4),
                "lease_id": id(8, 8)?,
                "breakpoint_id": id(16, 4),
            })
        }
        "debugger_resumed" if zero(1..4) && zero(16..48) => json!({
            "end": word(&RESUMES, t[0])?,
            "paused_ms": u32_at(t, 4),
            "lease_id": id(8, 8)?,
        }),
        "debugger_breakpoint" if zero(2..4) && zero(16..48) && (t[0] == 3) == zero(12..16) => {
            json!({
                "phase": word(&BREAKPOINT_PHASES, t[0])?,
                "kind": word(&BREAKPOINT_KINDS, t[1])?,
                "script_id": u32_at(t, 4),
                "line": u32_at(t, 8),
                "breakpoint_id": id(12, 4),
            })
        }
        "request_watch_match" if t[0] < 8 && t[1] & !1 == 0 && zero(2..48) => {
            json!({"rule": t[0], "method_matched": t[1] == 1})
        }
        "listener_dispatch" if t[0] < 16 && (1..=5).contains(&t[1]) => json!({
            "rule": t[0],
            "target": TARGETS[usize::from(t[1] - 1)],
            "node_type": u16_at(t, 2),
            "listener": frame(&t[4..20])?,
            "event_type": name(&t[21..48], t[20], true)?,
        }),
        "timer_observation"
            if (1..=2).contains(&t[0])
                && (1..=2).contains(&t[1])
                && t[2] & !1 == 0
                && t[3] == 0
                && zero(28..48) =>
        {
            json!({
                "phase": if t[0] == 1 { "scheduled" } else { "fired" },
                "kind": if t[1] == 1 { "timeout" } else { "interval" },
                "string_callback": t[2] == 1,
                "timer_id": u32_at(t, 4),
                "delay_ms": u32_at(t, 8),
                "callback": frame(&t[12..28])?,
            })
        }
        "csp_violation" if (1..=2).contains(&t[1]) => json!({
            "directive": DIRECTIVES.get(usize::from(t[0])).copied().unwrap_or("unknown"),
            "directive_value": t[0],
            "disposition": if t[1] == 1 { "enforce" } else { "report" },
            "blocked_host": name(&t[3..48], t[2], false)?,
        }),
        "exception_observation" if (1..=3).contains(&t[0]) && zero(1..4) && zero(20..48) => json!({
            "kind": EXCEPTIONS[usize::from(t[0] - 1)],
            "site": frame(&t[4..20])?,
        }),
        "dom_mutation" if (1..=3).contains(&t[0]) && t[1] < 4 && (t[0] == 1 || t[4] == 0) => {
            json!({
                "kind": MUTATIONS[usize::from(t[0] - 1)],
                "node_slot": t[1],
                "node_type": u16_at(t, 2),
                "attribute": name(&t[5..37], t[4], t[0] == 1).filter(|_| zero(37..48))?,
            })
        }
        _ => return None,
    })
}

/// One decoded record, or None for anything the core would refuse.
pub fn decode(event: &Value) -> Option<Value> {
    let kind = known(event["type"].as_str()?)?;
    if event["payload_truncated"] == true {
        return None;
    }
    let mut payload = hex::decode(event["payload"].as_str()?).ok()?;
    if payload.len() != 128 {
        return None;
    }
    let detail = detail(kind, &payload[80..])?;
    if payload[..2] != [1, 0] {
        return None;
    }
    payload[80..].fill(0);
    let stack = request_stack::decode_record(&payload)?;
    Some(json!({
        "type": kind,
        "session_id": event["session_id"],
        "process_id": event["process_id"],
        "frame_id": event["frame_id"],
        "sequence_number": event["sequence_number"],
        "parent_event_id": event["parent_event_id"],
        "request_id": event["request_id"],
        "monotonic_time_ns": event["monotonic_time_ns"],
        "stack": request_stack::summary(&stack),
        "detail": detail,
    }))
}

/// Puts `debugger_observation` beside the payload of each record of types 40
/// to 45 and 66 to 69 on a filtered or waiting event page: the object `get_native_debugger`
/// lists for it, its own frame as `site` (raw here, resolved by
/// `request_stack::ObservationSites`, which calls this), and the exact
/// arguments of the `get_request_stack` read of its stack as `stack_read`,
/// with that operation's name beside them. A record the core would refuse is
/// `{status: invalid}` with no fields.
pub(crate) fn annotate(events: &mut [Value]) {
    for event in events {
        if event["type"].as_str().and_then(known).is_none() {
            continue;
        }
        let annotation = match decode(event) {
            Some(mut decoded) => {
                let (site, stack_read) = request_stack::observation_reads(event);
                decoded["status"] = json!("decoded");
                decoded["site"] = site;
                decoded["stack_read_operation"] = json!("get_request_stack");
                decoded["stack_read"] = stack_read;
                decoded
            }
            None => json!({"status": "invalid"}),
        };
        if let Some(object) = event.as_object_mut() {
            object.insert("debugger_observation".to_owned(), annotation);
        }
    }
}

/// One native frame's records, matched exactly on all three identities.
#[derive(Clone, Copy)]
pub struct Thread {
    pub session: u64,
    pub process: u64,
    pub frame: u64,
}

/// Which records a read returns: one type or all six observations, one frame or every
/// frame, and the newest records ending at or before `before`.
pub struct Query {
    pub kind: Option<&'static str>,
    pub thread: Option<Thread>,
    pub before: Option<u64>,
    pub limit: usize,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            kind: None,
            thread: None,
            before: None,
            limit: RECENT,
        }
    }
}

pub struct Recent {
    pub records: Vec<Value>,
    pub malformed: usize,
    /// The query echoed with the read's byte scope, as `get_events` pages.
    pub query: Value,
}

fn echo(page: &event_query::Page, query: &Query, returned: usize) -> Value {
    let mut echo = page.paging("backward", query.limit);
    echo["returned"] = json!(returned);
    echo["scope"] = json!(page.scope());
    echo["type"] = json!(query.kind);
    echo["thread"] = query.thread.map_or(Value::Null, |thread| {
        json!({"session_id": thread.session.to_string(), "process_id": thread.process,
            "frame_id": thread.frame.to_string()})
    });
    echo
}

/// How long a debugger read folds appended records before it lists threads
/// from where the event index stands; the background indexer keeps the
/// index within a second of the store.
const THREADS_FOLD: Duration = Duration::from_millis(100);

/// The whole store's debugger threads from the event index, newest first:
/// the native frame of every valid observation record (the identity a thread
/// scope filters by), every worker that started a request (`request_initiated`
/// loader kinds 17 to 19, protocol/native-network-v3.md), every observation
/// budget gap, and what the index covered. Each observed frame counts its
/// records per kind, and `time_origins` holds the first record time of each
/// observed frame's session, so a reader can show times from its start: one
/// store can hold sessions from different boots, whose clocks never compare.
pub struct Threads {
    pub observed: Vec<Value>,
    pub workers: Vec<Value>,
    pub budget_gaps: Vec<Value>,
    pub coverage: Value,
    pub time_origins: Vec<Value>,
}

pub fn threads(indexes: &Mutex<Indexes>) -> Result<Threads> {
    let mut indexes = indexes.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(index) = indexes.summary_index(Instant::now() + THREADS_FOLD)? else {
        return Ok(Threads {
            observed: Vec::new(),
            workers: Vec::new(),
            budget_gaps: Vec::new(),
            coverage: event_query::Coverage::located(0, 0, true, 0).to_json(),
            time_origins: Vec::new(),
        });
    };
    let text = |key: i64| (key as u64).to_string();
    let rows = |sql: &str, row: &dyn Fn(&rusqlite::Row<'_>) -> rusqlite::Result<Value>| {
        index
            .connection
            .prepare_cached(sql)
            .sql()?
            .query_map([], |found| row(found))
            .sql()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .sql()
    };
    // One row per frame and kind it recorded, so at most six per frame.
    let mut kinds =
        std::collections::HashMap::<(i64, i64, i64), serde_json::Map<String, Value>>::new();
    for found in rows(
        "SELECT session, process, frame, kind, records FROM observed_kinds",
        &|row| {
            Ok(json!([
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?
            ]))
        },
    )? {
        let [session, process, frame, kind, records] =
            [0, 1, 2, 3, 4].map(|at| found[at].as_i64().unwrap_or(0));
        if let Some(name) = usize::try_from(kind).ok().and_then(|kind| TYPES.get(kind)) {
            kinds
                .entry((session, process, frame))
                .or_default()
                .insert((*name).to_owned(), json!(records));
        }
    }
    let observed = rows(
        "SELECT session, process, frame, last_sequence, records FROM observed_frames
         ORDER BY last_start DESC",
        &|row| {
            let key = (
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            );
            Ok(json!({"session_id": text(key.0), "process_id": key.1,
                "frame_id": text(key.2), "last_sequence": text(row.get(3)?),
                "records": row.get::<_, i64>(4)?,
                "kinds": kinds.get(&key).cloned().unwrap_or_default()}))
        },
    )?;
    let workers = rows(
        "SELECT kind, session, process, context, last_sequence, requests FROM workers
         ORDER BY last_start DESC",
        &|row| {
            let kind = match row.get::<_, i64>(0)? {
                17 => "dedicated_worker",
                18 => "shared_worker",
                _ => "service_worker",
            };
            Ok(json!({"kind": kind, "session_id": text(row.get(1)?),
                "process_id": row.get::<_, i64>(2)?, "context_id": text(row.get(3)?),
                "last_sequence": text(row.get(4)?), "requests": row.get::<_, i64>(5)?}))
        },
    )?;
    let budget_gaps = rows(
        "SELECT session, process, frame, sequence FROM observation_budget_gaps
         ORDER BY start DESC",
        &|row| {
            Ok(
                json!({"session_id": text(row.get(0)?), "process_id": row.get::<_, i64>(1)?,
                "frame_id": text(row.get(2)?), "sequence_number": text(row.get(3)?)}),
            )
        },
    )?;
    let caught_up = index.stopped.is_none()
        && index
            .position
            .caught_up(crate::event_index::RECORD_BYTES as u64);
    let coverage = event_query::Coverage::located(
        index.position.indexed_to,
        index.position.file_end,
        caught_up,
        0,
    );
    // Every record lands in a summary frame of its session, so the smallest
    // first time among them is the session's first record.
    let sessions = observed
        .iter()
        .filter_map(|frame| frame["session_id"].as_str()?.parse::<u64>().ok())
        .collect::<std::collections::BTreeSet<_>>();
    let mut time_origins = Vec::with_capacity(sessions.len());
    for session in sessions {
        let first = index
            .connection
            .prepare_cached("SELECT min(first_ns) FROM summary_frames WHERE session = ?1")
            .sql()?
            .query_row([index_db::key(session)], |row| row.get::<_, Option<i64>>(0))
            .sql()?;
        if let Some(first) = first {
            time_origins.push(json!({"session_id": session.to_string(),
                "monotonic_time_ns": (first as u64).to_string()}));
        }
    }
    Ok(Threads {
        observed,
        workers,
        budget_gaps,
        coverage: coverage.to_json(),
        time_origins,
    })
}

/// The newest matching records first; a record the core would refuse is
/// counted, not shown.
pub fn recent(store: &Path, query: &Query) -> Result<Recent> {
    let types = query.kind.map_or(TYPES.to_vec(), |kind| vec![kind]);
    let ids = query.thread.map_or_else(Vec::new, |thread| {
        vec![
            ("session_id", thread.session),
            ("process_id", thread.process),
            ("frame_id", thread.frame),
        ]
    });
    let filter = EventFilter::exact(&types, ids);
    let cursor = query.before.map_or(Cursor::Tail, Cursor::Before);
    let (page, damaged) =
        event_query::read_tolerant(store, cursor, query.limit, event_query::SCAN_BYTES, &filter)?;
    let decoded: Vec<Value> = page.records.iter().rev().filter_map(decode).collect();
    Ok(Recent {
        malformed: page.records.len() - decoded.len() + damaged as usize,
        records: decoded,
        query: echo(&page, query, page.records.len()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(kind: &str, tail: &[u8]) -> Value {
        let mut payload = vec![1, 0, 128, 0, 2, 0x08, 0, 0];
        payload.resize(80, 0);
        payload.extend_from_slice(tail);
        payload.resize(128, 0);
        json!({"type": kind, "category": "runtime", "session_id": "1", "process_id": 2,
            "frame_id": "9", "sequence_number": "5", "parent_event_id": "0",
            "request_id": 0, "payload": hex::encode(payload)})
    }

    #[test]
    fn each_type_decodes_and_malformed_tails_are_refused() {
        let mut listener = vec![
            0, 1, 1, 0, 1, 0, 0, 0, 10, 0, 0, 0, 40, 0, 0, 0, 40, 0, 0, 0, 5,
        ];
        listener.extend_from_slice(b"click");
        let decoded = decode(&record("listener_dispatch", &listener)).unwrap();
        assert_eq!(decoded["detail"]["event_type"], "click");
        assert_eq!(decoded["detail"]["listener"]["script_id"], 10);
        assert_eq!(decoded["stack"]["state"], "no_script");

        let mut csp = vec![19, 2, 16];
        csp.extend_from_slice(b"cdn.example.test");
        let csp = decode(&record("csp_violation", &csp)).unwrap();
        assert_eq!(csp["detail"]["directive"], "script-src");
        assert_eq!(csp["detail"]["disposition"], "report");
        assert_eq!(csp["detail"]["blocked_host"], "cdn.example.test");

        let timer = decode(&record("timer_observation", &[2, 2, 1, 0, 77])).unwrap();
        assert_eq!(timer["detail"]["phase"], "fired");
        assert_eq!(timer["detail"]["timer_id"], 77);
        assert_eq!(timer["detail"]["callback"], Value::Null);

        let thrown = decode(&record("exception_observation", &[3])).unwrap();
        assert_eq!(thrown["detail"]["kind"], "unhandled_rejection");

        let mut attribute = vec![1, 0, 1, 0, 5];
        attribute.extend_from_slice(b"class");
        let mutation = decode(&record("dom_mutation", &attribute)).unwrap();
        assert_eq!(mutation["detail"]["attribute"], "class");
        assert!(decode(&record("request_watch_match", &[1, 1])).is_some());

        for (kind, tail) in [
            ("listener_dispatch", vec![0, 1, 1, 0]),
            ("listener_dispatch", vec![16, 1]),
            ("timer_observation", vec![3, 1]),
            ("exception_observation", vec![4]),
            ("dom_mutation", vec![1, 0, 1, 0, 0]),
            ("dom_mutation", vec![2, 0, 1, 0, 1, b'x']),
            ("csp_violation", vec![19, 1, 1, b' ']),
            ("request_watch_match", vec![8]),
            ("request_initiated", vec![]),
        ] {
            assert!(decode(&record(kind, &tail)).is_none(), "{kind} {tail:?}");
        }
        assert_eq!(known("request_initiated"), None);
        let mut cut = record("exception_observation", &[1]);
        cut["payload_truncated"] = json!(true);
        assert!(decode(&cut).is_none());
    }

    #[test]
    fn each_pause_record_decodes_and_malformed_tails_are_refused() {
        let numbers = |head: [u8; 8], lease: u64, last: u32| {
            let mut tail = head.to_vec();
            tail.extend_from_slice(&lease.to_le_bytes());
            tail.extend_from_slice(&last.to_le_bytes());
            tail
        };
        let read = |kind: &str, tail: &[u8]| {
            decode(&record(kind, tail)).map(|decoded| decoded["detail"].clone())
        };
        assert_eq!(
            read("debugger_attached", &[1]).unwrap(),
            json!({"phase": "attach", "clear": null, "breakpoints_dropped": 0})
        );
        assert_eq!(
            read("debugger_attached", &[2, 4, 0, 0, 3]).unwrap(),
            json!({"phase": "detach", "clear": "peer_lost", "breakpoints_dropped": 3})
        );
        let paused = numbers([1, 1, 0, 4, 2, 0, 0, 0], u64::MAX, 7);
        assert_eq!(
            read("debugger_paused", &paused).unwrap(),
            json!({"reason": "breakpoint", "frames": 1024, "frames_truncated": true,
                "async_frames": 2, "lease_id": u64::MAX.to_string(), "breakpoint_id": "7"})
        );
        for (number, reason) in (1..).zip(PAUSES) {
            let tail = numbers([number, 0, 1, 0, 0, 0, 0, 0], 5, 0);
            assert_eq!(read("debugger_paused", &tail).unwrap()["reason"], reason);
        }
        for (number, end) in (1..).zip(RESUMES) {
            let tail = numbers([number, 0, 0, 0, 0xe8, 3, 0, 0], 5, 0);
            assert_eq!(
                read("debugger_resumed", &tail).unwrap(),
                json!({"end": end, "paused_ms": 1000, "lease_id": "5"})
            );
        }
        let mut set = vec![1, 2, 0, 0, 9, 0, 0, 0, 40, 0, 0, 0, 3];
        assert_eq!(
            read("debugger_breakpoint", &set).unwrap(),
            json!({"phase": "set", "kind": "conditional", "script_id": 9, "line": 40,
                "breakpoint_id": "3"})
        );
        (set[0], set[12]) = (3, 0);
        assert_eq!(
            read("debugger_breakpoint", &set).unwrap()["breakpoint_id"],
            Value::Null
        );
        // A pause record is no observation: the index and the default read
        // keep the six.
        assert!(PAUSE_TYPES.iter().all(|kind| !TYPES.contains(kind)));
        for (kind, tail) in [
            ("debugger_attached", vec![1, 1]),
            ("debugger_attached", vec![1, 0, 0, 0, 1]),
            ("debugger_attached", vec![2]),
            ("debugger_attached", vec![2, 6]),
            ("debugger_paused", numbers([0; 8], 5, 0)),
            ("debugger_paused", numbers([7, 0, 0, 0, 0, 0, 0, 0], 5, 0)),
            ("debugger_paused", numbers([1, 2, 0, 0, 0, 0, 0, 0], 5, 0)),
            ("debugger_paused", numbers([1, 0, 1, 4, 0, 0, 0, 0], 5, 0)),
            ("debugger_paused", numbers([1, 0, 0, 0, 33, 0, 0, 0], 5, 0)),
            ("debugger_paused", numbers([1, 0, 0, 0, 0, 0, 0, 0], 0, 0)),
            ("debugger_paused", numbers([4, 0, 0, 0, 0, 0, 0, 0], 5, 1)),
            ("debugger_resumed", numbers([8, 0, 0, 0, 0, 0, 0, 0], 5, 0)),
            ("debugger_resumed", numbers([1, 0, 0, 0, 0, 0, 0, 0], 0, 0)),
            ("debugger_resumed", numbers([1, 0, 0, 0, 0, 0, 0, 0], 5, 1)),
            ("debugger_breakpoint", vec![1, 1]),
            (
                "debugger_breakpoint",
                vec![1, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3],
            ),
            (
                "debugger_breakpoint",
                vec![3, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3],
            ),
        ] {
            assert!(read(kind, &tail).is_none(), "{kind} {tail:?}");
        }
    }
}
