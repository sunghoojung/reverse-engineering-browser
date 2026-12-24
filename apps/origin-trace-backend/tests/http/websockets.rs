//! WebSockets over HTTP, read from the two sessions of
//! `tools/fixtures/native-websocket` and judged by what each `truth.json` says
//! the page and the server did.
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

fn fixture(variant: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/fixtures/native-websocket")
        .join(variant)
}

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

/// The session with content, where the browser's failure mark names every
/// segment the store has, as it does for those the receiver had not answered
/// when the capture ended. The list of stored artifacts has the last word, so
/// every answer is that of the session without the marks.
const MARKED: &str = "marked";
/// The session with content, where the one segment the receiver had not answered
/// for when the capture ended never came to it.
const GONE: &str = "gone";
/// The session with content as it was when only the first segment of the
/// connection "large" was recorded. `REST` holds the records that followed.
const GROWING: &str = "growing";
const REST: &str = "rest.jsonl";
/// The session with content, where the last part of the one message of the
/// connection "lost" never came.
const CUT: &str = "cut";
/// The same where no reader takes the entry of that message.
const DAMAGED: &str = "damaged";

fn rows(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// Takes the segment whose mark says it had no answer out of the list.
fn lose_unanswered(root: &Path) {
    let events = rows(&root.join("events.jsonl"));
    let mut marks = events
        .iter()
        .filter(|event| event["type"] == "artifact_capture_failed");
    let (mark, None) = (marks.next().unwrap(), marks.next()) else {
        panic!("one mark");
    };
    let path = root.join("artifacts/manifest.jsonl");
    let stored = rows(&path);
    let kept: Vec<String> = stored
        .iter()
        .filter(|artifact| artifact["artifact_id"] != mark["artifact_id"])
        .map(|artifact| format!("{artifact}\n"))
        .collect();
    assert_eq!(kept.len() + 1, stored.len());
    std::fs::write(path, kept.concat()).unwrap();
}

/// Adds the marks: one that only says no answer had come, and one that names
/// another failure, by turns.
fn mark_stored(root: &Path) {
    let events = rows(&root.join("events.jsonl"));
    let stored = rows(&root.join("artifacts/manifest.jsonl"));
    let model = events
        .iter()
        .find(|event| event["type"] == "artifact_capture_failed")
        .unwrap();
    let mut marks = String::new();
    let mut count = 0;
    for segment in events.iter().filter(|event| {
        event["type"] == "websocket_messages"
            && stored
                .iter()
                .any(|artifact| artifact["artifact_id"] == event["artifact_id"])
    }) {
        let mut mark = model.clone();
        if count % 2 == 1 {
            mark["payload"] = hex::encode("completion_unobserved").into();
            mark["payload_size"] = "completion_unobserved".len().into();
        }
        for name in ["artifact_id", "request_id", "parent_event_id"] {
            mark[name] = segment[name].clone();
        }
        mark["sequence_number"] = (1_000 + count).to_string().into();
        marks.push_str(&format!("{mark}\n"));
        count += 1;
    }
    assert_eq!(count, 17);
    let path = root.join("events.jsonl");
    let events = std::fs::read_to_string(&path).unwrap();
    std::fs::write(path, events + &marks).unwrap();
}

/// Puts what was recorded after the first segment of "large" into `REST`.
fn hold_back(root: &Path, fixture: &Path) {
    let truth = std::fs::read(fixture.join("truth.json")).unwrap();
    let truth: Value = serde_json::from_slice(&truth).unwrap();
    let connections = truth["connections"].as_array().unwrap();
    let large = connections.iter().find(|c| c["name"] == "large").unwrap();
    let path = root.join("events.jsonl");
    let events = std::fs::read_to_string(&path).unwrap();
    let mut read = 0;
    for line in events.split_inclusive('\n') {
        read += line.len();
        let event: Value = serde_json::from_str(line).unwrap();
        if event["type"] == "websocket_messages" && event["request_id"] == large["request_id"] {
            break;
        }
    }
    std::fs::write(root.join(REST), &events[read..]).unwrap();
    std::fs::write(path, &events[..read]).unwrap();
}

/// Changes the entry of the one message of the connection "lost" and the record of
/// its segment, and what names the bytes.
fn change_message(root: &Path, fixture: &Path, change: impl Fn(&mut [u8], &mut [u8])) {
    let truth = std::fs::read(fixture.join("truth.json")).unwrap();
    let truth: Value = serde_json::from_slice(&truth).unwrap();
    let connections = truth["connections"].as_array().unwrap();
    let lost = connections.iter().find(|c| c["name"] == "lost").unwrap();
    let artifacts = root.join("artifacts");
    let (events, manifest) = (root.join("events.jsonl"), artifacts.join("manifest.jsonl"));
    let (mut records, mut stored) = (rows(&events), rows(&manifest));
    let segment = records
        .iter_mut()
        .find(|event| {
            event["type"] == "websocket_messages" && event["request_id"] == lost["request_id"]
        })
        .unwrap();
    let artifact = stored
        .iter_mut()
        .find(|artifact| artifact["artifact_id"] == segment["artifact_id"])
        .unwrap();
    let held = artifact["content_path"].as_str().unwrap();
    let mut bytes = std::fs::read(artifacts.join(held)).unwrap();
    let mut record = hex::decode(segment["payload"].as_str().unwrap()).unwrap();
    change(&mut bytes[32..], &mut record);
    let digest = Sha256::digest(&bytes);
    record[96..].copy_from_slice(&digest);
    let path = format!("blobs/{}.bin", hex::encode(digest));
    std::fs::write(artifacts.join(&path), &bytes).unwrap();
    segment["payload"] = hex::encode(record).into();
    artifact["sha256"] = hex::encode(digest).into();
    artifact["content_path"] = path.into();
    for (path, rows) in [(events, records), (manifest, stored)] {
        let lines: String = rows.iter().map(|row| format!("{row}\n")).collect();
        std::fs::write(path, lines).unwrap();
    }
}

struct Session {
    server: Server,
    truth: Value,
}

impl Session {
    /// The backend on a copy of one stored session of the fixture.
    async fn start(variant: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = fixture(match variant {
            MARKED | GONE | GROWING | CUT | DAMAGED => "content",
            _ => variant,
        });
        for (stored, named) in [
            ("events.jsonl", "events.jsonl"),
            ("origin-trace.jsonl", "trace.jsonl"),
            ("request-signals.jsonl", "signals.jsonl"),
        ] {
            std::fs::copy(fixture.join(stored), root.path().join(named)).unwrap();
        }
        copy(&fixture.join("artifacts"), &root.path().join("artifacts"));
        match variant {
            MARKED => mark_stored(root.path()),
            GONE => lose_unanswered(root.path()),
            GROWING => hold_back(root.path(), &fixture),
            CUT => change_message(root.path(), &fixture, |entry, record| {
                entry[3] &= !4;
                // Of the messages received: how many ended.
                record[52] = 0;
            }),
            DAMAGED => change_message(root.path(), &fixture, |entry, _| entry[2] = 9),
            _ => {}
        }
        let truth = std::fs::read(fixture.join("truth.json")).unwrap();
        let server = Server::start_in(root, &[]).await;
        server.wait_for_index().await;
        Self {
            server,
            truth: serde_json::from_slice(&truth).unwrap(),
        }
    }

    /// A read of the contract, checked against its schema.
    async fn read(&self, route: &str, query: &str) -> Value {
        let answer = self.server.get(&format!("{route}?{query}")).await;
        let bytes = assert_contract_response(answer, "get", route, 200).await;
        serde_json::from_slice(&bytes).unwrap()
    }

    fn connection(&self, name: &str) -> &Value {
        let connections = self.truth["connections"].as_array().unwrap();
        connections.iter().find(|c| c["name"] == name).unwrap()
    }

    fn place(&self, connection: &Value) -> String {
        format!(
            "session_id={}&request_id={}",
            self.truth["session_id"].as_str().unwrap(),
            connection["request_id"].as_str().unwrap()
        )
    }

    /// Every item of a connection's list, `limit` at a time.
    async fn messages(&self, place: &str, limit: usize, more: &str) -> Vec<Value> {
        let mut items = Vec::new();
        let mut offset = 0;
        loop {
            let page = self
                .read(
                    "/api/websocket/messages",
                    &format!("{place}&limit={limit}&offset={offset}{more}"),
                )
                .await;
            let returned = page["messages"].as_array().unwrap();
            assert_eq!(page["returned"], returned.len());
            assert!(returned.len() <= limit);
            items.extend(returned.iter().cloned());
            match page["next_offset"].as_u64() {
                Some(next) => {
                    assert!(next > offset || page["search"]["complete"] == false);
                    offset = next;
                }
                None => return items,
            }
        }
    }
}

/// Every message of every connection is listed in the order the page and the
/// server sent them, and reads back whole as the bytes they sent. Without
/// content the same list says so and gives none.
#[tokio::test]
async fn every_message_of_a_session_is_listed_in_order_and_reads_back_whole() {
    for (variant, kept) in [("content", true), (MARKED, true), ("metadata", false)] {
        let session = Session::start(variant).await;
        for connection in session.truth["connections"].as_array().unwrap() {
            let name = connection["name"].as_str().unwrap();
            let place = session.place(connection);
            let expected = connection["messages"].as_array().unwrap();
            let listed = session.messages(&place, 60, "").await;
            let mut held = listed.iter().filter(|item| item["not_stored"].is_null());
            let mut numbers = [0u64; 2];
            for message in expected {
                let side = usize::from(message["direction"] == "received");
                let number = numbers[side];
                numbers[side] += 1;
                let missing = listed.iter().find(|item| {
                    let range = &item["not_stored"][message["direction"].as_str().unwrap()];
                    let first = range["first"].as_u64().unwrap_or(u64::MAX);
                    number >= first && number - first < range["count"].as_u64().unwrap()
                });
                if let Some(missing) = missing {
                    assert_ne!(missing["missing"], Value::Null, "{name}");
                    assert_eq!(name, "lost-segment");
                    continue;
                }
                let found = held.next().unwrap_or_else(|| panic!("{name}: too few"));
                for (field, value) in [
                    ("direction", &message["direction"]),
                    ("number", &json!(number)),
                    ("opcode", &message["type"]),
                    ("time_ns", &message["time_ns"]),
                    ("length", &message["length"]),
                    ("wire_length", &message["wire_length"]),
                ] {
                    assert_eq!(&found[field], value, "{variant} {name} {number} {field}");
                }
                let query = format!(
                    "{place}&direction={}&number={number}",
                    message["direction"].as_str().unwrap()
                );
                let answer = session
                    .server
                    .get(&format!("/api/websocket/message/content?{query}"))
                    .await;
                // An empty message is whole without any content.
                let whole = kept || message["length"] == 0;
                assert_eq!(answer.headers()["x-message-whole"], whole.to_string());
                // Reading the contract takes longer than reading a message.
                let bytes = if number == 0 {
                    let route = "/api/websocket/message/content";
                    assert_contract_response(answer, "get", route, 200).await
                } else {
                    answer.bytes().await.unwrap().to_vec()
                };
                if kept {
                    let digest = hex::encode(Sha256::digest(&bytes));
                    assert_eq!(message["sha256"], digest, "{name} {number}");
                } else {
                    assert!(bytes.is_empty(), "{name} {number}");
                    assert_eq!(found["preview"], Value::Null);
                    assert_eq!(found["complete"], whole);
                    let missing = if whole {
                        Value::Null
                    } else {
                        json!("not_kept")
                    };
                    assert_eq!(found["missing"], missing);
                }
            }
            assert_eq!(held.next(), None, "{variant} {name}: too many");
        }
    }
}

/// A large message is read in pages that join to what the server sent, and a
/// page says how to go on.
#[tokio::test]
async fn a_message_over_several_segments_reads_in_pages() {
    let session = Session::start("content").await;
    let connection = session.connection("large");
    let place = session.place(connection);
    let expected = connection["messages"].as_array().unwrap();
    let message = expected
        .iter()
        .max_by_key(|m| m["length"].as_u64())
        .unwrap();
    let direction = message["direction"].as_str().unwrap();
    let mut joined = Vec::new();
    let mut offset = 0;
    loop {
        let page = session
            .read(
                "/api/websocket/message",
                &format!("{place}&direction={direction}&number=0&encoding=base64&offset={offset}"),
            )
            .await;
        assert_eq!(page["offset"], offset);
        let text = page["text"].as_str().unwrap();
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(text)
            .unwrap();
        assert_eq!(page["length"], bytes.len());
        joined.extend(bytes);
        assert_eq!(page["holes"], json!([]));
        match page["next_offset"].as_u64() {
            Some(next) => offset = next,
            None => break,
        }
    }
    assert_eq!(message["length"], joined.len());
    assert_eq!(message["sha256"], hex::encode(Sha256::digest(&joined)));
    let past = format!(
        "{place}&direction={direction}&number=0&offset={}",
        joined.len() + 1
    );
    let answer = session
        .server
        .get(&format!("/api/websocket/message?{past}"))
        .await;
    assert_contract_response(answer, "get", "/api/websocket/message", 400).await;
    let none = format!("{place}&direction={direction}&number=99");
    let answer = session
        .server
        .get(&format!("/api/websocket/message?{none}"))
        .await;
    assert_contract_response(answer, "get", "/api/websocket/message", 404).await;
}

/// Whoever goes on reading a connection from where the last answer says gets the
/// message that was half there whole, and is told of its end.
#[tokio::test]
async fn a_message_that_is_half_there_is_whole_when_read_on() {
    let session = Session::start(GROWING).await;
    let connection = session.connection("large");
    let place = session.place(connection);
    let messages = connection["messages"].as_array().unwrap();
    let route = "/api/websocket/messages";
    for more in ["", "&min_size=1"] {
        let page = session.read(route, &format!("{place}{more}")).await;
        let half = &page["messages"][0];
        assert_eq!(page["returned"], 1);
        assert_eq!(
            (&half["complete"], &half["missing"]),
            (&json!(false), &Value::Null)
        );
        assert!(half["length"].as_u64() < messages[0]["length"].as_u64());
        assert_eq!(page["next_offset"], Value::Null);
        assert_eq!(page["resume_offset"], 0, "{more}");
    }
    let root = session.server.root.path();
    let rest = std::fs::read_to_string(root.join(REST)).unwrap();
    let store = root.join("events.jsonl");
    let first = std::fs::read_to_string(&store).unwrap();
    std::fs::write(store, first + &rest).unwrap();
    session.server.wait_for_index().await;
    for more in ["", "&min_size=1"] {
        let page = session
            .read(route, &format!("{place}&offset=0{more}"))
            .await;
        let listed = page["messages"].as_array().unwrap();
        assert_eq!(listed.len(), messages.len());
        for (listed, message) in listed.iter().zip(messages) {
            assert_eq!(listed["complete"], true);
            assert_eq!(listed["length"], message["length"]);
        }
        let ends = (&page["next_offset"], &page["resume_offset"]);
        assert_eq!(ends, (&Value::Null, &Value::Null), "{more}");
    }
}

/// The filters answer what a walk over the truth finds, and the count beside
/// them is exact.
#[tokio::test]
async fn messages_are_filtered_by_direction_kind_size_time_and_text() {
    let session = Session::start("content").await;
    let connection = session.connection("many-small");
    let place = session.place(connection);
    let expected = connection["messages"].as_array().unwrap();
    let middle = expected[expected.len() / 2]["time_ns"].as_str().unwrap();
    let time = |m: &Value| m["time_ns"].as_str().unwrap().parse::<u64>().unwrap();
    let middle_ns: u64 = middle.parse().unwrap();
    let size = |m: &Value| m["length"].as_u64().unwrap();
    let typical = size(&expected[10]);
    type Kept<'a> = Box<dyn Fn(&Value) -> bool + 'a>;
    let cases: [(String, Kept); 6] = [
        (
            "&direction=sent".into(),
            Box::new(|m| m["direction"] == "sent"),
        ),
        (
            "&direction=received".into(),
            Box::new(|m| m["direction"] == "received"),
        ),
        ("&opcode=binary".into(), Box::new(|m| m["type"] == "binary")),
        (
            format!("&min_size={typical}&max_size={typical}"),
            Box::new(|m| size(m) == typical),
        ),
        (
            format!("&from_ns={middle}"),
            Box::new(|m| time(m) >= middle_ns),
        ),
        (
            format!("&to_ns={middle}&direction=received"),
            Box::new(|m| time(m) <= middle_ns && m["direction"] == "received"),
        ),
    ];
    for (query, kept) in cases {
        let found = session.messages(&place, 1000, &query).await;
        let wanted = expected.iter().filter(|m| kept(m)).collect::<Vec<_>>();
        assert_eq!(found.len(), wanted.len(), "{query}");
        for (found, wanted) in found.iter().zip(wanted) {
            assert_eq!(found["time_ns"], wanted["time_ns"], "{query}");
            assert_eq!(found["direction"], wanted["direction"], "{query}");
        }
    }
    // The text of one message finds it and not the ones around it.
    let chat = session.place(session.connection("chat"));
    let all = session.messages(&chat, 1000, "").await;
    let whole = all.iter().find(|m| m["opcode"] == "text").unwrap();
    let text = whole["preview"]["text"].as_str().unwrap();
    let query = format!("{chat}&q={}", urlencoding(&text.to_uppercase()));
    let found = session.read("/api/websocket/messages", &query).await;
    assert_eq!(found["search"]["complete"], true);
    assert_eq!(found["messages"][0]["number"], whole["number"]);
    assert_eq!(found["total"], all.len());
    let nothing = session
        .read("/api/websocket/messages", &format!("{chat}&q=not-said"))
        .await;
    assert_eq!(nothing["matching"], 0);
    assert_eq!(nothing["messages"], json!([]));
}

fn urlencoding(text: &str) -> String {
    text.bytes().map(|byte| format!("%{byte:02X}")).collect()
}

/// The search over stored files finds a text inside a message and names the
/// connection and message, which the message read then gives.
#[tokio::test]
async fn the_search_over_stored_files_names_the_message_that_holds_a_text() {
    let session = Session::start("content").await;
    let connection = session.connection("chat");
    let listed = session.messages(&session.place(connection), 100, "").await;
    let message = listed.iter().rfind(|m| m["opcode"] == "text").unwrap();
    let text = message["preview"]["text"].as_str().unwrap();
    let query = format!("kind=websocket_messages&q={}", urlencoding(&text[2..]));
    let found = session.read("/api/artifacts/search", &query).await;
    assert_eq!(found["total_matches"], 1, "{found}");
    let named = &found["matches"][0]["websocket"];
    assert_eq!(named["request_id"], connection["request_id"]);
    assert_eq!(named["direction"], message["direction"]);
    assert_eq!(named["number"], message["number"]);
    assert_eq!(named["offset"], 2);
    let place = format!(
        "{}&process_id={}&direction={}&number={}",
        session.place(connection),
        named["process_id"],
        named["direction"].as_str().unwrap(),
        named["number"]
    );
    let whole = session.read("/api/websocket/message", &place).await;
    assert_eq!(whole["text"], text);
}

/// Each way a connection ends is told apart: who closed it, why, and with
/// what code. A connection is one row of the request list like any other.
#[tokio::test]
async fn each_connection_is_a_row_that_says_how_it_ended() {
    let session = Session::start("content").await;
    let rows = session.read("/api/requests", "type=socket&limit=100").await;
    assert_eq!(
        rows["connections"],
        json!({"recorded": true, "contents": "kept", "others_counted": true})
    );
    let rows = rows["requests"].as_array().unwrap();
    let connections = session.truth["connections"].as_array().unwrap();
    // The one the page's own policy refused never reached the browser.
    assert_eq!(rows.len(), connections.len() + 1);
    let refused = rows
        .iter()
        .find(|row| row["socket"]["state"] == "refused")
        .unwrap();
    assert_eq!(refused["socket"]["closer"], "page_policy");
    assert_eq!(refused["socket"]["refusal"], "content_security_policy");
    assert_eq!(refused["blocked_reason"], "csp", "{refused}");
    let others = rows.iter().filter(|row| !row["blocked_reason"].is_null());
    assert_eq!(
        others.count(),
        1,
        "no other connection was refused in the page"
    );
    let states = [
        ("chat", "closed", "page"),
        ("server-closes", "closed", "server"),
        ("refused", "failed", "network"),
        ("blocked", "failed", "browser"),
        ("lost", "closed", "network"),
        ("page-gone", "closed", "page_gone"),
        ("still-open", "still_open", "still_open"),
    ];
    for (name, state, closer) in states {
        let connection = session.connection(name);
        let detail = session
            .read("/api/websocket", &session.place(connection))
            .await;
        let socket = &detail["request"]["socket"];
        assert_eq!(socket["state"], state, "{name}");
        assert_eq!(socket["closer"], closer, "{name}");
        assert_eq!(connection["closer"], closer, "{name}");
        let row = rows
            .iter()
            .find(|row| row["root"]["request_id"] == connection["request_id"])
            .unwrap();
        assert_eq!(row["type"], "socket", "{name}");
        assert_eq!(&row["socket"]["state"], &socket["state"], "{name}");
    }
}

/// A segment that is not stored takes its messages with it, and every answer
/// that counts messages says so.
#[tokio::test]
async fn messages_that_are_not_stored_are_named_everywhere() {
    for (variant, lost_messages, lost_segments) in
        [("content", "2", "1"), (MARKED, "2", "1"), (GONE, "3", "2")]
    {
        let session = Session::start(variant).await;
        let place = session.place(session.connection("lost-segment"));
        let items = session.messages(&place, 1, "").await;
        let lost = items
            .iter()
            .filter(|item| !item["not_stored"].is_null())
            .collect::<Vec<_>>();
        assert_eq!(lost.len(), 1, "{variant}: {items:?}");
        assert_eq!(lost[0]["missing"], "disk_reserve");
        assert_eq!(lost[0]["not_stored"]["sent"]["count"], 1);
        assert_eq!(lost[0]["not_stored"]["received"]["count"], 1);
        let rows = session.read("/api/requests", "type=socket&limit=100").await;
        for connection in session.truth["connections"].as_array().unwrap() {
            let name = connection["name"].as_str().unwrap();
            let (segments, messages) = match name {
                "lost-segment" => (1, [1, 1]),
                "still-open" if variant == GONE => (1, [0, 1]),
                _ => (0, [0, 0]),
            };
            let detail = session
                .read("/api/websocket", &session.place(connection))
                .await;
            assert_eq!(
                detail["connection"]["log"]["missing_count"], segments,
                "{variant} {name}"
            );
            let row = rows["requests"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["root"]["request_id"] == connection["request_id"])
                .unwrap();
            for socket in [&row["socket"], &detail["request"]["socket"]] {
                assert_eq!(socket["segments_not_stored"], segments, "{variant} {name}");
                assert_eq!(
                    [&socket["sent"]["lost"], &socket["received"]["lost"]],
                    messages,
                    "{variant} {name}"
                );
            }
        }

        session.server.wait_for_summary().await;
        let summary = session.read("/api/session/summary", "").await;
        let connections = &summary["connections"];
        assert_eq!(connections["recorded"], true);
        assert_eq!(connections["websockets"], "13");
        assert_eq!(connections["messages_lost"], lost_messages, "{variant}");
        assert_eq!(
            connections["segments_not_stored"], lost_segments,
            "{variant}"
        );
        let check = |code: &str| {
            summary["checks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["code"] == code)
                .cloned()
        };
        assert!(
            check("websocket_messages_lost").is_some(),
            "{}",
            summary["checks"]
        );
        assert!(
            check("connections_not_recorded").is_none(),
            "{}",
            summary["checks"]
        );
        let completeness = session.read("/api/session/completeness", "").await;
        let causes = completeness["causes"].as_array().unwrap();
        let cause = causes
            .iter()
            .find(|c| c["code"] == "websocket_messages_lost")
            .unwrap();
        assert_eq!(cause["certainty"], "loss");
        assert_eq!(cause["count"], lost_messages, "{variant}");
    }
}

/// A session of a browser that did not look for WebSockets is never read as
/// one that had none.
#[tokio::test]
async fn a_session_that_did_not_look_never_says_there_were_none() {
    let root = tempfile::tempdir().unwrap();
    let mut start = crate::support::metadata_event(1);
    start["resource_type"] = json!(0);
    std::fs::write(
        root.path().join("events.jsonl"),
        crate::support::jsonl(&[start]),
    )
    .unwrap();
    std::fs::create_dir(root.path().join("artifacts")).unwrap();
    std::fs::write(root.path().join("artifacts/manifest.jsonl"), "").unwrap();
    let server = Server::start_in(root, &[]).await;
    server.wait_for_summary().await;
    let session = Session {
        server,
        truth: Value::Null,
    };
    let rows = session.read("/api/requests", "type=socket").await;
    assert_eq!(rows["total"], 1);
    assert_eq!(rows["matching"], 0);
    assert_eq!(rows["connections"]["recorded"], false);
    let sentence = rows["incomplete"].as_str().unwrap();
    assert!(sentence.contains("WebSocket"), "{sentence}");
    let summary = session.read("/api/session/summary", "").await;
    assert_eq!(summary["connections"]["recorded"], false);
    assert_eq!(summary["connections"]["websockets"], Value::Null);
    let codes = |document: &Value, list: &str| {
        document[list]
            .as_array()
            .unwrap()
            .iter()
            .map(|one| one["code"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert!(codes(&summary, "checks").contains(&"connections_not_recorded".to_owned()));
    let completeness = session.read("/api/session/completeness", "").await;
    assert!(codes(&completeness, "causes").contains(&"connections_not_recorded".to_owned()));
    let answer = session
        .server
        .get("/api/websocket?session_id=1&request_id=1")
        .await;
    assert_contract_response(answer, "get", "/api/websocket", 400).await;
}

/// The archive of a session holds what each WebSocket said in the form
/// Chrome's export uses, message by message, and names what it lacks.
#[tokio::test]
async fn a_har_holds_what_every_websocket_said() {
    use base64::Engine;
    for (variant, kept) in [("content", true), (MARKED, true), ("metadata", false)] {
        let session = Session::start(variant).await;
        let har = session.read("/api/requests/har", "").await;
        assert_eq!(har["log"]["_reb"]["index"]["websockets_recorded"], true);
        assert_eq!(har["log"]["_reb"]["error"], Value::Null);
        let entries = har["log"]["entries"].as_array().unwrap();
        for connection in session.truth["connections"].as_array().unwrap() {
            let name = connection["name"].as_str().unwrap();
            let entry = entries
                .iter()
                .find(|entry| entry["_reb"]["request_id"] == connection["request_id"])
                .unwrap();
            assert_eq!(entry["_resourceType"], "websocket");
            assert_eq!(entry["_reb"]["response_body"], "websocket");
            let written = entry["_webSocketMessages"].as_array().unwrap();
            let mut written = written.iter().peekable();
            let (mut numbers, mut absent, mut said) = ([0u64; 2], 0, false);
            for message in connection["messages"].as_array().unwrap() {
                let side = usize::from(message["direction"] == "received");
                let number = numbers[side];
                numbers[side] += 1;
                let kind = ["send", "receive"][side];
                let Some(found) = written
                    .next_if(|found| found["type"] == kind && found["_reb_number"] == number)
                else {
                    absent += 1;
                    continue;
                };
                said = true;
                let text = message["type"] == "text";
                assert_eq!(found["opcode"], if text { 1 } else { 2 });
                let time = (found["time"].as_f64().unwrap() * 1e9).round() as u64;
                assert_eq!(message["time_ns"], time.to_string(), "{name} {number}");
                let data = found["data"].as_str().unwrap();
                if !kept {
                    assert_eq!(data, "");
                    assert_eq!(found["_reb_missing"], "not_kept");
                    assert_eq!(found["_reb_length"], message["length"]);
                    continue;
                }
                assert_eq!(found["_reb_missing"], Value::Null);
                let bytes = if text {
                    data.as_bytes().to_vec()
                } else {
                    base64::engine::general_purpose::STANDARD
                        .decode(data)
                        .unwrap()
                };
                let digest = hex::encode(Sha256::digest(&bytes));
                assert_eq!(message["sha256"], digest, "{name} {number}");
            }
            assert_eq!(written.next(), None, "{variant} {name}: too many");
            let lost = if name == "lost-segment" { 2 } else { 0 };
            assert_eq!(absent, lost, "{variant} {name}");
            let missing = entry["_reb"]["missing"].as_array().unwrap();
            let reasons: Vec<&Value> = missing
                .iter()
                .filter(|gap| gap["part"] == "websocket_messages")
                .map(|gap| &gap["reason"])
                .collect();
            assert_eq!(
                reasons.len(),
                usize::from(lost > 0) + usize::from(said && !kept),
                "{variant} {name}: {reasons:?}"
            );
        }
    }
}

/// The archive of the connection "lost" alone, with every value.
async fn archive_of_lost(session: &Session) -> Value {
    let request = &session.connection("lost")["request_id"];
    let rows = session.read("/api/requests", "type=socket").await;
    let row = rows["requests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["root"]["request_id"] == *request)
        .unwrap();
    let query = format!("credential_values=1&rows={}", row["id"].as_str().unwrap());
    session.read("/api/requests/har", &query).await
}

/// A message that ended before its end, and one that cannot be read in a segment
/// that is stored, are named wherever they are: in the list and alone, in the
/// entry of the archive and in the archive itself, which is whole without them.
#[tokio::test]
async fn a_message_that_is_not_whole_is_named_in_every_answer() {
    let session = Session::start("content").await;
    let whole = archive_of_lost(&session).await;
    assert_eq!(whole["log"]["_reb"]["complete"], true);
    let length = session.connection("lost")["messages"][0]["length"].clone();
    for (variant, reason) in [(CUT, "unfinished"), (DAMAGED, "log_damaged")] {
        let session = Session::start(variant).await;
        let har = archive_of_lost(&session).await;
        let (archive, entry) = (&har["log"]["_reb"], &har["log"]["entries"][0]);
        assert_eq!(archive["complete"], false, "{variant}");
        assert_eq!(archive["incomplete_entries"], 1);
        for missing in [&archive["missing"][0], &entry["_reb"]["missing"][0]] {
            assert_eq!(missing["part"], "websocket_messages");
            assert_eq!(missing["reason"], reason);
        }

        let place = session.place(session.connection("lost"));
        let list = session.read("/api/websocket/messages", &place).await;
        assert_eq!(list["resume_offset"], Value::Null);
        assert_eq!(list["returned"], 1);
        let message = &list["messages"][0];
        assert_eq!(message["missing"], reason);
        let written = &entry["_webSocketMessages"];
        if variant == DAMAGED {
            assert_eq!(message["not_stored"]["received"]["count"], 1);
            assert_eq!(*written, json!([]));
            continue;
        }
        assert_eq!(message["complete"], false);
        for field in ["length", "stored_length"] {
            assert_eq!(message[field], length);
        }
        assert_eq!(written[0]["_reb_missing"], reason);
        assert_eq!(written[0]["_reb_length"], length);
        let query = format!("{place}&direction=received&number=0");
        let alone = session.read("/api/websocket/message", &query).await;
        assert_eq!(alone["message"]["missing"], reason);
        assert_eq!(alone["complete"], false);
        assert_eq!(alone["length"], length);
        assert_eq!(alone["text"], written[0]["data"]);
        let content = format!("/api/websocket/message/content?{query}");
        let answer = session.server.get(&content).await;
        assert_eq!(answer.headers()["x-message-whole"], "false");
        assert_eq!(answer.headers()["x-message-bytes"], length.to_string());
    }
}

/// A package of a whole session names its WebSocket records and logs, and
/// holds nothing they said.
#[cfg(unix)]
#[tokio::test]
async fn an_evidence_package_takes_a_whole_session_with_websockets() {
    use crate::support::evidence_packages::{
        EVIDENCE_PACKAGE_ROUTE, EXPORT_PACKAGE_ROUTE, assert_untrusted_package_result,
    };
    use std::os::unix::fs::PermissionsExt;
    let session = Session::start("content").await;
    let root = session.server.root.path();
    for name in ["events.jsonl.reb-lock-v1", "artifacts/evidence.reb-lock-v1"] {
        session.server.file(name, b"REB_EVIDENCE_GUARD_V1\n");
        std::fs::set_permissions(root.join(name), std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let keys = |file: &str, names: &[&str]| -> Vec<Value> {
        std::fs::read_to_string(root.join(file))
            .unwrap()
            .lines()
            .map(|line| {
                let row: Value = serde_json::from_str(line).unwrap();
                names
                    .iter()
                    .map(|name| ((*name).to_owned(), row[*name].clone()))
                    .collect()
            })
            .collect()
    };
    let events = keys(
        "events.jsonl",
        &["session_id", "process_id", "sequence_number"],
    );
    let artifacts = keys("artifacts/manifest.jsonl", &["session_id", "artifact_id"]);
    let selection = json!({"protocol_version": 1,
        "selection": {"events": events, "artifacts": artifacts}});
    let answer = session.server.action(EXPORT_PACKAGE_ROUTE, selection).await;
    let bytes = assert_contract_response(answer, "post", EXPORT_PACKAGE_ROUTE, 200).await;
    let package: Value = serde_json::from_slice(&bytes).unwrap();
    let of = |section: &str, field: &str, name: &str| {
        package["records"][section]
            .as_array()
            .unwrap()
            .iter()
            .filter(|record| record[field] == name)
            .count()
    };
    assert_eq!(
        package["records"]["events"].as_array().unwrap().len(),
        events.len()
    );
    assert_eq!(of("events", "type", "websocket_closed"), 12);
    assert_eq!(
        of("artifacts", "kind", "websocket_messages"),
        of("artifacts", "capture_origin", "websocket")
    );
    assert!(of("artifacts", "kind", "websocket_messages") > 10);
    let answer = session.server.action(EVIDENCE_PACKAGE_ROUTE, package).await;
    let checked = answer.json::<Value>().await.unwrap();
    assert_untrusted_package_result(&checked, "valid");
}
