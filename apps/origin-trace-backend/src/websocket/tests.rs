//! Every read against what the page and the server of the recorded fixture did
//! (tools/fixtures/native-websocket), and against logs made here for what a
//! fixture cannot hold.
use super::{
    log,
    read::{Item, Log, Message},
    records::DIRECTIONS,
    scan::{Filter, Scans},
    store,
};
use crate::request_index::{RequestIndex, Socket, SocketQuery};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

mod lost_starts;

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A copy of a recorded session, since a read keeps its indexes beside it.
pub(crate) struct Session {
    root: tempfile::TempDir,
    session: String,
    truth: Vec<Value>,
}
impl Session {
    pub(crate) fn open(kind: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/fixtures/native-websocket")
            .join(kind);
        copy(&fixture, root.path());
        let truth: Value =
            serde_json::from_slice(&std::fs::read(root.path().join("truth.json")).unwrap())
                .unwrap();
        Self {
            session: truth["session_id"].to_string().trim_matches('"').to_owned(),
            truth: truth["connections"].as_array().unwrap().clone(),
            root,
        }
    }
    fn index(&self) -> RequestIndex {
        let mut index = RequestIndex::new(&self.root.path().join("events.jsonl"));
        while !index.is_caught_up() {
            index.refresh(Duration::from_secs(5)).unwrap();
        }
        index
    }
    pub(crate) fn artifacts(&self) -> PathBuf {
        self.root.path().join("artifacts")
    }
    fn truth(&self, name: &str) -> &Value {
        self.truth.iter().find(|c| c["name"] == name).unwrap()
    }
    pub(crate) fn socket(&self, name: &str) -> Socket {
        let request = &self.truth(name)["request_id"];
        self.index()
            .websocket(&SocketQuery {
                session: self.session.clone(),
                request: request.to_string().trim_matches('"').to_owned(),
                process: None,
            })
            .unwrap()
    }
}

/// Every item of a log, read in pages of `limit`.
fn pages(log: &mut Log<'_>, limit: usize) -> Vec<Item> {
    let (mut items, mut offset) = (Vec::new(), 0);
    while offset < log.total() {
        let page = log.page(offset, limit, 4096).unwrap();
        assert!(!page.is_empty() && page.len() <= limit);
        for item in &page {
            let at = match item {
                Item::Message(message) => message.position,
                Item::Lost { position, .. } => *position,
            };
            assert_eq!(at, offset, "a page leaves no place out");
            offset = item.end();
        }
        items.extend(page);
    }
    items
}

fn told(message: &Message, truth: &Value, kept: bool) {
    assert_eq!(DIRECTIONS[message.direction], truth["direction"]);
    assert_eq!(
        ["", "text", "binary"][usize::from(message.opcode)],
        truth["type"]
    );
    assert_eq!(
        message.time_ns.to_string(),
        truth["time_ns"].as_str().unwrap()
    );
    assert_eq!(message.length, truth["length"].as_u64().unwrap());
    assert_eq!(message.wire, truth["wire_length"].as_u64(), "{truth}");
    assert!(message.finished && message.lost.is_none());
    assert_eq!(message.kept, kept);
    assert_eq!(message.stored, if kept { message.length } else { 0 });
}

#[test]
fn every_message_reads_as_the_two_sides_sent_it() {
    for (kind, kept) in [("content", true), ("metadata", false)] {
        let session = Session::open(kind);
        let mut read_back = 0;
        for connection in &session.truth {
            let name = connection["name"].as_str().unwrap();
            let socket = session.socket(name);
            let truth = connection["messages"].as_array().unwrap();
            let held = socket.connection.unwrap();
            assert_eq!(
                held.closed.as_ref().unwrap().closer_name(),
                connection["closer"],
                "{name}"
            );
            let (root, cancelled) = (session.artifacts(), AtomicBool::new(false));
            for limit in [1, 7, 1000] {
                let mut log = Log::new(&root, held.clone(), socket.parts.clone(), &cancelled);
                assert_eq!(log.total(), truth.len() as u64, "{name}");
                for item in pages(&mut log, limit) {
                    let Item::Message(message) = item else {
                        assert!(["lost-segment", "still-open"].contains(&name), "{name}");
                        continue;
                    };
                    let truth = &truth[message.position as usize];
                    told(&message, truth, kept);
                    if limit != 7 {
                        continue;
                    }
                    let again = log.message(message.direction, message.number).unwrap();
                    assert_eq!(again.unwrap().position, message.position);
                    // Whole, and in pieces that end anywhere.
                    let (whole, holes) = log.bytes(&message, 0, usize::MAX).unwrap();
                    if !kept {
                        assert!(whole.is_empty());
                        assert_eq!(holes.len(), usize::from(message.length > 0));
                        continue;
                    }
                    assert!(holes.is_empty());
                    assert_eq!(hex::encode(Sha256::digest(&whole)), truth["sha256"]);
                    let mut joined = Vec::new();
                    while joined.len() < whole.len() {
                        let (piece, _) = log.bytes(&message, joined.len() as u64, 99_991).unwrap();
                        joined.extend(piece);
                    }
                    assert_eq!(joined, whole);
                    assert_eq!(message.preview, whole[..whole.len().min(4096)]);
                    read_back += 1;
                }
            }
        }
        assert_eq!(read_back, if kept { 517 } else { 0 });
    }
}

#[test]
fn a_segment_that_is_not_stored_is_named_with_the_messages_it_held() {
    let session = Session::open("content");
    let (root, cancelled) = (session.artifacts(), AtomicBool::new(false));
    for (name, reason, position, ranges) in [
        ("lost-segment", "disk_reserve", 1, [(0, 1), (1, 1)]),
        (
            "still-open",
            "capture_ended_before_acknowledgment",
            1,
            [(0, 0), (1, 1)],
        ),
    ] {
        let socket = session.socket(name);
        let connection = socket.connection.unwrap();
        let loss = store::loss_of(&connection, &socket.parts, |_| false);
        assert_eq!(loss.messages, [ranges[0].1, ranges[1].1], "{name}");
        assert_eq!(loss.segments, 1);
        let mut log = Log::new(&root, connection, socket.parts, &cancelled);
        let lost: Vec<Item> = pages(&mut log, 1000)
            .into_iter()
            .filter(|item| matches!(item, Item::Lost { .. }))
            .collect();
        let [
            Item::Lost {
                position: at,
                ranges: found,
                reason: why,
            },
        ] = &lost[..]
        else {
            panic!("{name}: {lost:?}");
        };
        assert_eq!((*at, *found, why.as_str()), (position, ranges, reason));
        assert_eq!(log.message(1, 1).unwrap().unwrap_err(), reason);
        let error = log.message(1, 99).unwrap_err();
        assert_eq!(error.status, 404, "a number the connection never had");
    }
}

#[test]
fn a_connection_says_who_closed_it_and_why() {
    let session = Session::open("content");
    let (root, cancelled) = (session.artifacts(), AtomicBool::new(false));
    let endings = |name: &str| {
        let socket = session.socket(name);
        let mut log = Log::new(&root, socket.connection.unwrap(), socket.parts, &cancelled);
        let (endings, complete) = log.endings().unwrap();
        let kinds: Vec<&str> = endings.iter().map(|ending| ending.kind).collect();
        (kinds.join(" "), endings, complete)
    };
    let (kinds, chat, complete) = endings("chat");
    assert_eq!((kinds.as_str(), complete), ("page_close dropped", true));
    for ending in &chat {
        assert_eq!(ending.code, Some(1000));
        assert_eq!(ending.reason.as_deref().map(str::len), Some(4));
    }
    assert_eq!((chat[0].clean, chat[1].clean), (None, Some(true)));
    let (kinds, server, _) = endings("server-closes");
    assert_eq!(kinds, "server_close dropped");
    // The close frame says no code; what the page was told does.
    assert_eq!((server[0].code, server[1].code), (None, Some(1001)));
    let (kinds, refused, complete) = endings("refused");
    assert_eq!((kinds.as_str(), complete), ("failed", true));
    assert_eq!(refused[0].net_error, Some(-320));
    assert!(refused[0].reason.as_deref().unwrap().contains("403"));
    let (_, _, complete) = endings("still-open");
    assert!(!complete, "its last segment is not stored");
}

/// Ends the recorded fixture does not have, written into the record of the
/// connection the server refused: that one never opened either.
#[test]
fn a_connection_that_never_opened_says_who_ended_it() {
    for (closer, state, name) in [
        (1, "failed", "page"),
        (4, "failed", "page_gone"),
        (5, "failed", "browser"),
        (6, "connecting", "still_open"),
    ] {
        let session = Session::open("content");
        let path = session.root.path().join("events.jsonl");
        let request = session.truth("refused")["request_id"].clone();
        let mut changed = 0;
        let events: String = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|line| {
                let mut event: Value = serde_json::from_str(line).unwrap();
                if event["type"] == "websocket_closed" && event["request_id"] == request {
                    let mut payload = hex::decode(event["payload"].as_str().unwrap()).unwrap();
                    // No code, no error, no reason: nobody gave any.
                    payload[4..16].fill(0);
                    payload[4] = closer;
                    event["payload"] = hex::encode(payload).into();
                    changed += 1;
                }
                event.to_string() + "\n"
            })
            .collect();
        assert_eq!(changed, 1);
        std::fs::write(&path, events).unwrap();
        let socket = session.socket("refused").row["socket"].take();
        assert_eq!(socket["state"], state, "closer {closer}");
        assert_eq!(socket["closer"], name);
        assert!(socket["code"].is_null() && socket["net_error"].is_null());
    }
}

fn matching(session: &Session, name: &str, filter: Filter) -> (Vec<u64>, u64) {
    let (root, cancelled) = (session.artifacts(), AtomicBool::new(false));
    let socket = session.socket(name);
    let mut log = Log::new(&root, socket.connection.unwrap(), socket.parts, &cancelled);
    let scans = Scans::default();
    // A deadline that has passed reads one segment a call, so the search is
    // taken up again as often as the log has segments.
    let mut calls = 0;
    loop {
        calls += 1;
        let found = scans
            .find("store", &mut log, &filter, Instant::now(), &cancelled)
            .unwrap();
        if found.complete {
            assert!(calls <= log.parts.len().max(1));
            let runs: Vec<(u64, u64)> = found.matches.from(0).collect();
            let items = log.at(runs.clone(), usize::MAX, 0).unwrap();
            assert_eq!(items.last().map(Item::end), runs.last().map(|run| run.1));
            assert_eq!(
                items.iter().map(Item::count).sum::<u64>(),
                found.matches.len()
            );
            let matches: Vec<u64> = runs.into_iter().flat_map(|(from, end)| from..end).collect();
            for skip in 0..=matches.len() {
                let rest = found
                    .matches
                    .from(skip as u64)
                    .flat_map(|(from, end)| from..end);
                assert!(rest.eq(matches[skip..].iter().copied()));
            }
            return (matches, found.unjudged);
        }
    }
}

#[test]
fn a_filter_finds_what_the_truth_holds() {
    let session = Session::open("content");
    let truth = session.truth("many-small")["messages"]
        .as_array()
        .unwrap()
        .clone();
    let wanted = |keep: &dyn Fn(&Value) -> bool| -> Vec<u64> {
        (0u64..)
            .zip(&truth)
            .filter(|(_, message)| keep(message))
            .map(|(at, _)| at)
            .collect()
    };
    let find = |filter: Filter| matching(&session, "many-small", filter);
    let sent = Filter {
        direction: Some(0),
        ..Filter::default()
    };
    assert_eq!(find(sent), (wanted(&|m| m["direction"] == "sent"), 0));
    let sized = Filter {
        min_size: Some(7),
        max_size: Some(8),
        ..Filter::default()
    };
    let in_size = |m: &Value| (7..=8).contains(&m["length"].as_u64().unwrap());
    assert_eq!(find(sized), (wanted(&in_size), 0));
    let time = |m: &Value| m["time_ns"].as_str().unwrap().parse::<u64>().unwrap();
    let (from, to) = (time(&truth[120]), time(&truth[430]));
    let between = Filter {
        from_ns: Some(from),
        to_ns: Some(to),
        ..Filter::default()
    };
    assert_eq!(find(between), ((120..=430).collect(), 0));
    // The text is matched in the bytes, so the truth is the hash of each.
    let one = &truth[250];
    let socket = session.socket("many-small");
    let (root, cancelled) = (session.artifacts(), AtomicBool::new(false));
    let mut log = Log::new(&root, socket.connection.unwrap(), socket.parts, &cancelled);
    let page = log.page(250, 1, 4096).unwrap();
    let [Item::Message(message)] = &page[..] else {
        panic!("one message");
    };
    assert_eq!(hex::encode(Sha256::digest(&message.preview)), one["sha256"]);
    let text = Filter {
        text: Some(String::from_utf8(message.preview.clone()).unwrap()),
        ..Filter::default()
    };
    let (found, unjudged) = find(text);
    assert!(found.contains(&250) && unjudged == 0);
    // Both ends of a message that spans two segments, and where they meet.
    let blob = session.socket("large");
    let mut log = Log::new(&root, blob.connection.unwrap(), blob.parts, &cancelled);
    let binary = Filter {
        opcode: Some(2),
        min_size: Some(300_000),
        ..Filter::default()
    };
    assert_eq!(matching(&session, "large", binary), (vec![0], 0));
    let long = log.message(0, 0).unwrap().unwrap();
    let (bytes, _) = log.bytes(&long, 69_980, 20).unwrap();
    let end = Filter {
        direction: Some(0),
        text: Some(String::from_utf8(bytes).unwrap()),
        ..Filter::default()
    };
    assert_eq!(matching(&session, "large", end).0, vec![1]);
    // What is not stored cannot be said to match, or not to.
    let absent = Filter {
        text: Some("no message holds this".into()),
        ..Filter::default()
    };
    assert_eq!(matching(&session, "lost-segment", absent), (vec![], 2));
}

#[test]
fn both_indexes_count_one_loss_and_the_same_connections() {
    for kind in ["content", "metadata"] {
        let session = Session::open(kind);
        let mut index = session.index();
        let request = SocketQuery {
            session: session.session.clone(),
            request: ((1u64 << 48) + 1).to_string(),
            process: None,
        };
        let facts = index.connection_facts().unwrap();
        assert_eq!((facts.connections, facts.refused_in_page), (13, 1));
        assert_eq!((facts.messages, facts.loss.messages), ([109, 411], [1, 2]));
        assert_eq!((facts.open, facts.loss.segments), (1, 2));
        let recorder = index.websocket(&request).unwrap().recorder.unwrap();
        assert_eq!(facts.recorder, Some(recorder));
        assert_eq!(recorder.payloads, kind == "content");
        assert!(recorder.logs && recorder.others && recorder.ended);
        // The page's own number names the same connection.
        let by_page = index
            .websocket(&SocketQuery {
                request: "1".into(),
                ..request
            })
            .unwrap();
        let root = ((1u64 << 48) + 1).to_string();
        assert_eq!(by_page.row["root"]["request_id"], root);
        let refused = index
            .websocket(&SocketQuery {
                session: session.session.clone(),
                request: "9".into(),
                process: Some(300),
            })
            .unwrap();
        assert_eq!(refused.row["type"], "socket");
        assert_eq!(refused.row["socket"]["refusal"], "content_security_policy");
    }
}

/// Adds records to a session: the connection, the type and the payload of each,
/// with 9001, 9002 and so on as their artifacts. The browser's request that
/// starts a connection comes first.
fn add_records(session: &Session, records: &[(u64, &str, [u8; 128])]) {
    let path = session.root.path().join("events.jsonl");
    let mut store = std::fs::read_to_string(&path).unwrap();
    let events: Vec<Value> = store
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let model = |kind: &str| {
        let of_browser = |event: &&Value| event["type"] == kind && event["process_id"] == 42;
        events.iter().find(of_browser).unwrap().clone()
    };
    let mut started = HashSet::new();
    for (at, (request, kind, payload)) in (1u64..).zip(records) {
        let page = request - (1 << 48);
        if started.insert(page) {
            let mut event = model("request_started");
            event["sequence_number"] = (200_000 + at).to_string().into();
            event["request_id"] = request.to_string().into();
            event["initiator_request_id"] = page.into();
            store.push_str(&format!("{event}\n"));
        }
        let mut event = model("websocket_messages");
        event["sequence_number"] = (100_000 + at).to_string().into();
        event["artifact_id"] = (9000 + at).to_string().into();
        event["request_id"] = request.to_string().into();
        event["initiator_request_id"] = page.into();
        event["type"] = (*kind).into();
        event["payload"] = hex::encode(payload).into();
        store.push_str(&format!("{event}\n"));
    }
    std::fs::write(path, store).unwrap();
}

/// A `websocket_messages` record of a stored segment that says it holds
/// `entries`, and of the messages sent `first` and `started`.
fn segment_record(index: u32, entries: u32, first: u64, started: u32) -> [u8; 128] {
    let mut bytes = [0u8; 128];
    bytes[..6].copy_from_slice(&[1, 0, 128, 0, 1, 1]);
    bytes[8..12].copy_from_slice(&index.to_le_bytes());
    bytes[12..16].copy_from_slice(&entries.to_le_bytes());
    bytes[16..24].copy_from_slice(&first.to_le_bytes());
    bytes[24..28].copy_from_slice(&started.to_le_bytes());
    bytes[28..32].copy_from_slice(&started.to_le_bytes());
    bytes[64..72].copy_from_slice(&(32 + 32 * u64::from(entries)).to_le_bytes());
    bytes[72] = 9;
    bytes[96] = 1;
    bytes
}

/// A `websocket_closed` record that says so many messages were sent.
fn closed_record(messages: u64) -> [u8; 128] {
    let mut bytes = [0u8; 128];
    bytes[..6].copy_from_slice(&[1, 0, 128, 0, 1, 1]);
    bytes[24..32].copy_from_slice(&messages.to_le_bytes());
    bytes
}

/// Numbers no log can have are damage. They change no count, and no read fails
/// or runs out of memory because of them.
#[test]
fn a_record_with_numbers_no_log_can_have_changes_nothing() {
    use super::records::{Closed, MOST, Segment};
    assert!(Segment::decode(&segment_record(0, 2, 0, 2)).is_some());
    assert!(Segment::decode(&segment_record(0, 1, 0, 4_000_000_000)).is_none());
    assert!(Segment::decode(&segment_record(1, 1, MOST - 1, 1)).is_some());
    assert!(Segment::decode(&segment_record(1, 1, MOST, 1)).is_none());
    assert!(Segment::decode(&segment_record(1, 1, u64::MAX, 1)).is_none());
    assert!(Closed::decode(&closed_record(MOST)).is_some());
    assert!(Closed::decode(&closed_record(MOST + 1)).is_none());

    let session = Session::open("content");
    let before = session.index().connection_facts().unwrap();
    let other = (1u64 << 48) + 100;
    add_records(
        &session,
        &[
            (other, "websocket_closed", closed_record(u64::MAX / 2)),
            (other + 1, "websocket_closed", closed_record(u64::MAX / 2)),
            (
                other + 2,
                "websocket_messages",
                segment_record(0, 1, u64::MAX, 1),
            ),
        ],
    );
    let mut same = before.clone();
    (same.connections, same.open) = (before.connections + 3, before.open + 3);
    assert_eq!(session.index().connection_facts().unwrap(), same);
    // The largest a record can say, twice, is more than an answer counts.
    add_records(
        &session,
        &[
            (other, "websocket_closed", closed_record(MOST)),
            (other + 1, "websocket_closed", closed_record(MOST)),
        ],
    );
    let facts = session.index().connection_facts().unwrap();
    assert_eq!(
        (facts.connections, facts.open),
        (same.connections, before.open + 1)
    );
    assert_eq!(facts.messages, [MOST, before.messages[1]]);
}

/// A gap in the numbers and a segment that names messages again leave one place
/// for each message, and a run of missing ones costs what one costs.
#[test]
fn a_gap_of_a_trillion_messages_is_one_item() {
    let session = Session::open("content");
    let other = (1u64 << 48) + 100;
    let far = 1u64 << 40;
    add_records(
        &session,
        &[
            (other, "websocket_messages", segment_record(0, 3, 0, 3)),
            (other, "websocket_messages", segment_record(1, 4, far, 4)),
            (
                other,
                "websocket_messages",
                segment_record(2, 4, far + 2, 4),
            ),
        ],
    );
    let socket = session
        .index()
        .websocket(&SocketQuery {
            session: session.session.clone(),
            request: other.to_string(),
            process: None,
        })
        .unwrap();
    let ranges: Vec<_> = socket.parts.iter().map(|part| part.ranges[0]).collect();
    assert_eq!(
        ranges
            .iter()
            .map(|r| (r.first, r.started))
            .collect::<Vec<_>>(),
        [(0, 3), (3, far - 3), (far, 4), (far + 4, 2)]
    );
    let (root, cancelled) = (session.artifacts(), AtomicBool::new(false));
    let mut log = Log::new(&root, socket.connection.unwrap(), socket.parts, &cancelled);
    assert_eq!(log.total(), far + 6);
    let listed = |items: &[Item]| -> Vec<(u64, String)> {
        items
            .iter()
            .map(|item| match item {
                Item::Lost { reason, .. } => (item.count(), reason.clone()),
                Item::Message(_) => panic!("nothing of it is stored"),
            })
            .collect()
    };
    let missing = [
        (3, "not_in_store".into()),
        (far - 3, "record_missing".into()),
        (4, "not_in_store".into()),
        (2, "not_in_store".into()),
    ];
    assert_eq!(listed(&pages(&mut log, 1)), missing);
    let sent = Filter {
        direction: Some(0),
        ..Filter::default()
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    let found = Scans::default()
        .find("store", &mut log, &sent, deadline, &cancelled)
        .unwrap();
    assert!(found.complete && found.matches.len() == far + 6);
    assert_eq!(
        listed(&log.at(found.matches.from(0), 10, 0).unwrap()),
        missing
    );
    assert_eq!(
        listed(&log.at(found.matches.from(far), 1, 0).unwrap()),
        [(4, "not_in_store".into())]
    );
}

/// A segment the store does not have, or not yet, ends no search and starts none
/// over: each call goes on, and what comes later is searched when it is there.
#[test]
fn a_search_goes_on_past_a_segment_that_is_not_there_yet() {
    let session = Session::open("content");
    let sent = Filter {
        direction: Some(0),
        min_size: Some(1),
        ..Filter::default()
    };
    let whole = matching(&session, "many-small", sent.clone());
    let socket = session.socket("many-small");
    let late = socket.parts[0].artifact.to_string();
    let manifest = session.artifacts().join("manifest.jsonl");
    let all = std::fs::read_to_string(&manifest).unwrap();
    let without: String = all
        .split_inclusive('\n')
        .filter(|line| serde_json::from_str::<Value>(line).unwrap()["artifact_id"] != late)
        .collect();
    std::fs::write(&manifest, &without).unwrap();
    for closed in [true, false] {
        let mut connection = socket.connection.clone().unwrap();
        connection.closed = connection.closed.filter(|_| closed);
        let (root, cancelled) = (session.artifacts(), AtomicBool::new(false));
        let mut log = Log::new(&root, connection, socket.parts.clone(), &cancelled);
        let scans = Scans::default();
        // Each call has the time for one segment.
        let mut call = || {
            scans
                .find("store", &mut log, &sent, Instant::now(), &cancelled)
                .unwrap()
        };
        for read in 1..=socket.parts.len() {
            let found = call();
            assert_eq!(found.segments, read, "every call goes on");
            assert_eq!(found.complete, read == socket.parts.len());
            assert_eq!(found.unjudged, socket.parts[0].started());
        }
        std::fs::write(&manifest, &all).unwrap();
        let found = (1..=socket.parts.len()).map(|_| call()).last().unwrap();
        let matches: Vec<u64> = found
            .matches
            .from(0)
            .flat_map(|(from, end)| from..end)
            .collect();
        assert!(found.complete);
        assert_eq!((matches, found.unjudged), whole);
        std::fs::write(&manifest, &without).unwrap();
    }
}

/// A segment as the browser writes it, for logs a fixture cannot hold.
struct Writer {
    bytes: Vec<u8>,
    time_ns: u64,
}
impl Writer {
    fn new(index: u32, first: [u64; 2]) -> Self {
        let mut bytes = b"REBWSLOG".to_vec();
        bytes.extend([1, 0, 32, 0]);
        bytes.extend(index.to_le_bytes());
        bytes.extend(first[0].to_le_bytes());
        bytes.extend(first[1].to_le_bytes());
        Self { bytes, time_ns: 7 }
    }
    fn entry(&mut self, kind: u8, direction: u8, flags: u8, number: u64, held: &[u8]) {
        self.bytes.extend([kind, direction, 1, flags, 0, 0, 0, 0]);
        self.bytes.extend(number.to_le_bytes());
        self.bytes.extend(self.time_ns.to_le_bytes());
        self.bytes.extend((held.len() as u64).to_le_bytes());
        self.bytes.extend(held);
    }
}

#[test]
fn a_damaged_or_newer_segment_is_read_as_far_as_it_says() {
    let mut segment = Writer::new(3, [1, 2]);
    segment.entry(log::MESSAGE, 1, 7, 1, b"abc");
    segment.entry(99, 0, 1, 0, b"a kind of a later version");
    segment.entry(log::MESSAGE, 2, 7, 2, b"defgh");
    assert_eq!(log::header(&segment.bytes), Some((3, [1, 2])));
    let read = |bytes: &[u8]| {
        let mut entries = log::Entries::new(bytes);
        let held: Vec<(u8, usize)> = entries.by_ref().map(|e| (e.kind, e.held)).collect();
        (held, entries.whole())
    };
    let all = vec![(1, 3), (99, 25), (1, 5)];
    assert_eq!(read(&segment.bytes), (all.clone(), true));
    // Cut inside the bytes of the last entry, then inside its head.
    let end = segment.bytes.len();
    let mut short = all.clone();
    short[2].1 = 2;
    assert_eq!(read(&segment.bytes[..end - 3]), (short, false));
    assert_eq!(read(&segment.bytes[..end - 20]), (all[..2].to_vec(), false));
    // A length no segment can have ends the walk where it stands.
    segment.bytes[end - 5 - 8..end - 5].copy_from_slice(&u64::MAX.to_le_bytes());
    assert_eq!(read(&segment.bytes).0.last(), Some(&(1, 5)));
    assert_eq!(log::header(b"REBWSLOG"), None);
}

enum Made<'a> {
    /// The received message of this number.
    Text(u64),
    /// The sizes of the received messages from this number on.
    Sizes(u64, &'a [u64]),
}
use Made::{Sizes, Text};

/// A log made of `segments`: when each begins, in seconds, and its entries.
fn made(segments: &[(u64, &[Made<'_>])]) -> (Session, store::Connection, Vec<store::Part>) {
    let session = Session::open("content");
    let socket = session.socket("chat");
    let manifest = session.artifacts().join("manifest.jsonl");
    let mut lines = std::fs::read_to_string(&manifest).unwrap();
    let (model, mut started) = (socket.parts[0].clone(), 0);
    let id = model.artifact.to_string();
    let named = lines
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|artifact| artifact["artifact_id"] == id)
        .unwrap();
    let mut parts = Vec::new();
    for (index, (seconds, entries)) in segments.iter().enumerate() {
        let mut writer = Writer::new(index as u32, [0, started]);
        writer.time_ns = seconds * 1_000_000_000;
        let first = started;
        for entry in *entries {
            match entry {
                Text(number) => {
                    assert_eq!(*number, started);
                    writer.entry(log::MESSAGE, 2, 7, started, b"text");
                    started += 1;
                }
                Sizes(number, sizes) => {
                    let sizes: Vec<u8> = sizes.iter().flat_map(|size| size.to_le_bytes()).collect();
                    writer.entry(log::WIRE_SIZES, 2, 1, *number, &sizes);
                }
            }
        }
        let digest = Sha256::digest(&writer.bytes);
        let path = format!("blobs/{}.bin", hex::encode(digest));
        std::fs::write(session.artifacts().join(&path), &writer.bytes).unwrap();
        let mut artifact = named.clone();
        artifact["artifact_id"] = (9000 + index).to_string().into();
        artifact["byte_size"] = writer.bytes.len().into();
        artifact["sha256"] = hex::encode(digest).into();
        artifact["content_path"] = path.into();
        lines.push_str(&format!("{artifact}\n"));
        let mut part = model.clone();
        (part.index, part.artifact) = (index as u64, 9000 + index as u64);
        (part.sha256, part.first_ns) = (digest.into(), Some(writer.time_ns));
        part.ranges = Default::default();
        part.ranges[1].first = first;
        part.ranges[1].started = started - first;
        part.ranges[1].finished = started - first;
        part.ranges[1].bytes = 4 * (started - first);
        parts.push(part);
    }
    std::fs::write(manifest, lines).unwrap();
    (session, socket.connection.unwrap(), parts)
}

/// Two calls that search for the same at once, as the count of a list and its
/// rows do, each go on from call to call: neither puts the search back.
#[test]
fn searches_that_overlap_never_go_back() {
    let entries: Vec<[Made<'_>; 1]> = (0..60).map(|number| [Text(number)]).collect();
    let segments: Vec<(u64, &[Made<'_>])> = entries.iter().map(|one| (1, &one[..])).collect();
    let (session, connection, parts) = made(&segments);
    let (root, scans) = (session.artifacts(), Scans::default());
    let filter = Filter {
        text: Some("TEXT".into()),
        ..Filter::default()
    };
    let search = || {
        let cancelled = AtomicBool::new(false);
        let mut log = Log::new(&root, connection.clone(), parts.clone(), &cancelled);
        let mut reached = 0;
        loop {
            let found = scans
                .find("store", &mut log, &filter, Instant::now(), &cancelled)
                .unwrap();
            assert!(found.segments > reached || found.complete);
            reached = found.segments;
            assert_eq!(found.matches.len(), reached as u64);
            if found.complete {
                return;
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(search);
        }
    });
}

/// A record that counts fewer messages than its segment holds gives no place to
/// two messages: the one it leaves out is missing, and the next has its own.
#[test]
fn a_message_its_record_leaves_out_takes_no_place() {
    let (session, connection, mut parts) = made(&[(1, &[Text(0), Text(1)]), (2, &[Text(2)])]);
    (parts[0].ranges[1].started, parts[0].ranges[1].finished) = (1, 1);
    let mut gap = parts[0].clone();
    (gap.ranges[1].first, gap.lost) = (1, Some(store::RECORD_MISSING.into()));
    parts.insert(1, gap);
    let (root, cancelled) = (session.artifacts(), AtomicBool::new(false));
    let mut log = Log::new(&root, connection, parts, &cancelled);
    let filter = Filter {
        text: Some("text".into()),
        ..Filter::default()
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    let found = Scans::default()
        .find("store", &mut log, &filter, deadline, &cancelled)
        .unwrap();
    let places: Vec<_> = found.matches.from(0).collect();
    assert_eq!((places, found.unjudged), (vec![(0, 1), (2, 3)], 1));
    assert_eq!(log.message(1, 2).unwrap().unwrap().position, 2);
    assert_eq!(log.message(1, 1).unwrap().unwrap_err(), "record_missing");
    let items = pages(&mut log, 10);
    let [
        Item::Message(first),
        Item::Lost { reason, .. },
        Item::Message(last),
    ] = &items[..]
    else {
        panic!("a message, a hole and a message");
    };
    assert_eq!((first.number, last.number), (0, 2));
    assert_eq!(reason, "record_missing");
}

/// The sizes on the wire of the messages of a log made of `segments`.
fn wire_sizes(segments: &[(u64, &[Made<'_>])]) -> Vec<Option<u64>> {
    let (session, connection, parts) = made(segments);
    let (root, cancelled) = (session.artifacts(), AtomicBool::new(false));
    let mut log = Log::new(&root, connection.clone(), parts.clone(), &cancelled);
    let wire = |item: &Item| match item {
        Item::Message(message) => message.wire,
        Item::Lost { reason, .. } => panic!("{reason}"),
    };
    let sizes: Vec<_> = pages(&mut log, 1000).iter().map(wire).collect();
    // A message on its own has the size it has in a page of all.
    let mut alone = Log::new(&root, connection, parts, &cancelled);
    assert_eq!(
        pages(&mut alone, 1).iter().map(wire).collect::<Vec<_>>(),
        sizes
    );
    sizes
}

/// Sizes come over another pipe than the messages, so an entry can stand before
/// the message it is about, on the other side of a segment's end.
#[test]
fn a_size_one_segment_before_its_message_is_found() {
    let sizes = wire_sizes(&[
        (1, &[Text(0), Sizes(0, &[10, 11, 12])]),
        (2, &[Text(1)]),
        (3, &[Text(2), Text(3), Sizes(3, &[13])]),
    ]);
    assert_eq!(sizes, [Some(10), Some(11), Some(12), Some(13)]);
}

/// A fast connection fills many segments before the sizes of the first come.
#[test]
fn a_size_many_segments_after_its_message_is_found() {
    let sizes = wire_sizes(&[
        (1, &[Text(0)]),
        (1, &[Text(1)]),
        (1, &[Text(2)]),
        (1, &[Text(3)]),
        (1, &[Text(4)]),
        (1, &[Text(5)]),
        (1, &[Text(6), Sizes(0, &[10, 11, 12, 13])]),
        (2, &[Sizes(4, &[14, 15, 16])]),
    ]);
    assert_eq!(sizes, [10, 11, 12, 13, 14, 15, 16].map(Some));
}

/// The entries of a direction leave no message out, so the search ends where
/// they pass it, and where they are long gone by.
#[test]
fn a_size_that_is_not_there_is_null() {
    // The sizes of 1 and 2 are left out, and those of 4 and 5 come too late.
    let sizes = wire_sizes(&[
        (1, &[Text(0), Sizes(0, &[10])]),
        (2, &[Text(1), Text(2)]),
        (3, &[Text(3), Sizes(3, &[13])]),
        (4, &[Text(4)]),
        (9, &[Text(5)]),
        (20, &[]),
        (30, &[Sizes(4, &[14, 15])]),
    ]);
    assert_eq!(sizes, [Some(10), None, None, Some(13), None, None]);
}

/// Damage under the reader's feet is one named hole, not a wrong message.
#[test]
fn a_changed_file_is_named_and_the_rest_still_reads() {
    let session = Session::open("content");
    let socket = session.socket("many-small");
    let part = &socket.parts[1];
    let path = session
        .artifacts()
        .join("blobs")
        .join(format!("{}.bin", hex::encode(part.sha256)));
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(&path, bytes).unwrap();
    let (root, cancelled) = (session.artifacts(), AtomicBool::new(false));
    let mut log = Log::new(
        &root,
        socket.connection.unwrap(),
        socket.parts.clone(),
        &cancelled,
    );
    let items = pages(&mut log, 50);
    let lost: HashSet<&str> = items
        .iter()
        .filter_map(|item| match item {
            Item::Lost { reason, .. } => Some(reason.as_str()),
            Item::Message(_) => None,
        })
        .collect();
    assert_eq!(lost, HashSet::from(["file_damaged"]));
    let held = items
        .iter()
        .filter(|i| matches!(i, Item::Message(_)))
        .count() as u64;
    assert_eq!(held + part.started(), log.total());
}

/// A search reads each message on its own: a match says which message holds it
/// and where, and no text spans the head between two of them.
#[test]
fn a_search_reads_each_message_of_a_segment_on_its_own() {
    let session = Session::open("content");
    let artifacts = session.artifacts();
    let manifest = std::fs::read_to_string(artifacts.join("manifest.jsonl")).unwrap();
    let mut joined = [Vec::new(), Vec::new()];
    let mut texts = 0;
    for part in session.socket("large").parts {
        let id = part.artifact.to_string();
        let line = manifest
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap());
        let artifact = line.into_iter().find(|a| a["artifact_id"] == id).unwrap();
        let blob = artifacts.join(artifact["content_path"].as_str().unwrap());
        let segment = std::fs::read(blob).unwrap();
        for text in super::text::texts(&segment).unwrap() {
            let named = text.named(0);
            if named["entry"] != "message" {
                continue;
            }
            for at in [0, text.bytes.len() - 1] {
                assert_eq!(segment[text.place(at)], text.bytes[at]);
            }
            let side = usize::from(named["direction"] == "received");
            assert_eq!(named["offset"].is_null(), !joined[side].is_empty());
            joined[side].extend_from_slice(&text.bytes);
            texts += 1;
        }
    }
    assert_eq!(texts, 3, "one of the two messages is in two segments");
    for message in session.truth("large")["messages"].as_array().unwrap() {
        let side = usize::from(message["direction"] == "received");
        assert_eq!(
            message["sha256"],
            hex::encode(Sha256::digest(&joined[side]))
        );
    }
}
