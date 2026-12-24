//! Cut answers of calls with effects: kept whole, read on in parts, and never
//! asked for twice.
use super::super::kept::{Kept, Room, shortened};
use super::super::schema::reads_again;
use super::*;
use serde_json::Value;

const LIMIT: usize = 131_072;

fn full<'a>(base: &'a str, kept: &'a Kept) -> Connection<'a> {
    Connection {
        base,
        admission: Admission::flags(true, true, true),
        timeout: 5.0,
        expected_instance: None,
        kept,
    }
}

/// Every row of the list a cut answer names, read part by part.
async fn rows(connection: Connection<'_>, tool: &str, cut: &Value, list: &str) -> Vec<Value> {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let first = cut["document"].pointer(list).unwrap();
    let pointer = first["part"].as_str().unwrap().rsplit_once('@').unwrap().0;
    let mut part = json!(format!("{pointer}@0"));
    let mut rows = Vec::new();
    while part.is_string() {
        let mut arguments = cut["arguments"].clone();
        arguments["part"] = part;
        let call = json!({"name": tool, "arguments": arguments});
        let result = call_tool(&spec, &ops, connection, &call).await;
        assert_eq!(result["isError"], false, "{result}");
        let answer = &result["structuredContent"];
        rows.extend(answer["rows"].as_array().unwrap().iter().cloned());
        part = answer["next_part"].clone();
    }
    rows
}

/// A Console poll takes its messages out of the page. One over the limit used
/// to return 50 of them and to lose the rest.
#[tokio::test]
async fn every_message_of_a_large_poll_can_be_read() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let messages = (0..2_000)
        .map(|index| json!({"level": "log", "text": format!("{index} {}", "m".repeat(200))}))
        .collect::<Vec<_>>();
    let answer = json!({"contract_version": 2, "status": "ok",
        "runtime": {"status": "ok", "messages": messages, "more": false, "dropped": 0}});
    let (base, requests) = serve_recording(vec![answer]);
    let kept = Kept::new();
    let connection = full(&base, &kept);
    let source = json!({"operation": "poll"});
    let call = json!({"name": "native_console_action", "arguments": {"body": {
        "action": "runtime", "session_id": "7", "target_id": "9", "command": source}}});
    let result = call_tool(&spec, &ops, connection, &call).await;
    let cut = &result["structuredContent"];
    assert_eq!(cut["mcp_projection"], "structural_summary", "{cut}");
    let next = cut["next_step"].as_str().unwrap();
    assert!(next.contains("kept here as kept1"), "{next}");
    let read = rows(
        connection,
        "native_console_action",
        cut,
        "/runtime/messages",
    )
    .await;
    assert!(read == messages, "{} of {}", read.len(), messages.len());
    assert_eq!(requests.try_iter().count(), 1, "the poll is sent once");
}

/// A cancelled poll has taken its messages all the same. The next poll of that
/// document gives them, before its own.
#[tokio::test]
async fn the_messages_of_a_cancelled_poll_come_with_the_next_one() {
    use super::super::polled::Poll;
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let message = |text: &str| json!({"level": "log", "text": text});
    let answer = |list: &str, rows: &[Value], dropped: u64| json!({"runtime": {"status": "ok", list: rows, "more": false, "dropped": dropped}});
    let stale = json!({"status": "stale_target", "text": "gone"});
    let (base, _requests) = serve_recording(vec![
        answer("messages", &[message("a")], 2),
        answer("messages", &[message("b")], 0),
        answer("messages", &[message("other")], 0),
        answer("events", &[json!({"event_id": "1"})], 0),
        stale.clone(),
        answer("messages", &[message("c")], 3),
        answer("messages", &[], 0),
    ]);
    let kept = Kept::new();
    let connection = full(&base, &kept);
    // `written` is false for a call that was cancelled before its answer.
    let poll = async |target: &str, operation: &str, written: bool| {
        let body = json!({"action": "runtime", "session_id": "7", "target_id": target,
            "command": {"operation": operation}});
        let call = json!({"name": "native_console_action", "arguments": {"body": body}});
        let result = call_tool(&spec, &ops, connection, &call).await;
        let poll = Poll::of(&base, "native_console_action", &body).unwrap();
        kept.polled.landed(&poll, written);
        result["structuredContent"].clone()
    };
    poll("9", "poll", false).await;
    poll("9", "poll", false).await;
    // Another document and the other list are not mixed in.
    let other = poll("8", "poll", true).await;
    assert_eq!(other, answer("messages", &[message("other")], 0));
    let events = poll("9", "traffic", true).await;
    assert_eq!(events, answer("events", &[json!({"event_id": "1"})], 0));
    // An answer without messages takes none of them.
    assert_eq!(poll("9", "poll", true).await, stale);
    let every = [message("a"), message("b"), message("c")];
    assert_eq!(poll("9", "poll", true).await, answer("messages", &every, 5));
    assert_eq!(poll("9", "poll", true).await, answer("messages", &[], 0));
}

/// An answer that says work goes on is as final as any other of a call with
/// effects.
#[tokio::test]
async fn a_large_202_of_an_effect_is_kept_too() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let list = (0..40_000).collect::<Vec<_>>();
    let (base, _requests) = serve_answers(vec![(202, json!({"list": list}))]);
    let kept = Kept::new();
    let connection = full(&base, &kept);
    let call = json!({"name": "native_console_action", "arguments": {"body": {
        "action": "evaluate", "session_id": "7", "target_id": "9", "source": "1"}}});
    let result = call_tool(&spec, &ops, connection, &call).await;
    let cut = &result["structuredContent"];
    let read = rows(connection, "native_console_action", cut, "/list").await;
    assert!(json!(read) == json!(list), "{} rows", read.len());
}

/// Of every tool whose call has effects: its cut answer names parts, the
/// parts hold the answer, and a part never sends the call.
#[tokio::test]
async fn no_call_with_effects_is_sent_again_for_a_part() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let kept = Kept::new();
    // Nothing listens here, so a call that was sent would fail differently.
    let connection = full("http://127.0.0.1:1/", &kept);
    let room = Room {
        answers: 1_000,
        bytes: 1 << 30,
    };
    let mut effects = 0;
    for (name, (_, _, definition)) in &ops {
        if reads_again(&spec, definition) || super::super::listing::binary_response(definition) {
            continue;
        }
        effects += 1;
        let schema = super::super::schema::input_schema(&spec, definition).unwrap();
        assert_eq!(schema["properties"]["part"]["type"], "string", "{name}");
        let answer = json!({"list": (0..40_000).collect::<Vec<_>>()});
        let (id, dropped) = kept.keep(name, &answer, room);
        assert_eq!((id, dropped.len()), (format!("kept{effects}"), 0));
        let cut = json!({"arguments": {}, "document": {"list": {
            "part": format!("kept{effects}:/list@50")}}});
        let read = rows(connection, name, &cut, "/list").await;
        assert!(json!(read) == answer["list"], "{name}");
        for part in ["kept999:/list@0", "/list@0", "", "kept1:/none@0"] {
            let call = json!({"name": name, "arguments": {"body": {}, "part": part}});
            let refused = call_tool(&spec, &ops, connection, &call).await;
            let text = refused["content"][0]["text"].as_str().unwrap();
            assert_eq!(refused["isError"], true, "{name} {part}");
            assert!(
                text.ends_with("No request was sent"),
                "{name} {part}: {text}"
            );
        }
    }
    assert!(effects >= 10, "{effects}");
}

#[test]
fn an_older_answer_makes_room_and_is_named() {
    let kept = Kept::new();
    let room = Room {
        answers: 2,
        bytes: 1_000,
    };
    let answer = |size: usize| json!({"result": "r".repeat(size)});
    assert_eq!(kept.keep("a", &answer(10), room).1, Vec::<String>::new());
    assert_eq!(kept.keep("a", &answer(10), room).1, Vec::<String>::new());
    assert_eq!(
        kept.keep("a", &answer(10), room),
        ("kept3".into(), vec!["kept1".into()])
    );
    // The newest is kept whatever its size.
    let (name, dropped) = kept.keep("b", &answer(5_000), room);
    assert_eq!(dropped, ["kept2", "kept3"]);
    let (part, whole) = kept.part("b", &format!("{name}:/result@0"), LIMIT).unwrap();
    assert_eq!(part["text"], whole["result"]);
    assert_eq!(part["part"], "kept4:/result@0");
    // One tool does not read the answer of another.
    let refusal = kept.part("a", "kept4:/result@0", LIMIT).unwrap_err();
    assert!(refusal.contains("keeps kept4"), "{refusal}");
    // Said in the answer that took the place of others.
    let arguments = serde_json::Map::new();
    let result = project_document(
        answer(5_000),
        2_048,
        &CutCall {
            arguments: Some(&arguments),
            kept: Some(super::super::summary::KeptAs { name, dropped }),
            narrow: String::new(),
            page: None,
        },
    );
    let next = result["structuredContent"]["next_step"].as_str().unwrap();
    assert!(next.contains("took the place of kept2, kept3"), "{next}");
}

/// The arguments that read on do not repeat a long expression.
#[test]
fn the_arguments_of_a_kept_answer_are_short() {
    let body = json!({"body": {"action": "evaluate", "source": "é".repeat(5_000), "list": [1]}});
    let short = shortened(&body, 160);
    assert_eq!(short["body"]["source"], "é".repeat(160));
    assert_eq!(short["body"]["action"], "evaluate");
    assert_eq!(short["body"]["list"], json!([1]));
}
