//! Files of a session that are gone or are not what was written, as a client
//! meets them: every answer that would have read them names the file, and none
//! says "nothing was there".
use crate::recording::{whole_listing, write_recording};
use crate::session_completeness::{Session, cause, codes, completeness, end, events_except};
use crate::support::{Server, assert_contract_response, jsonl, window_event};
use serde_json::{Value, json};

async fn answer(server: &Server, path: &str, route: &str, status: u16) -> Value {
    let response = server.get(path).await;
    let bytes = assert_contract_response(response, "get", route, status).await;
    serde_json::from_slice(&bytes).unwrap()
}

async fn summary(server: &Server) -> Value {
    answer(server, "/api/session/summary", "/api/session/summary", 200).await
}

fn check<'a>(summary: &'a Value, code: &str) -> &'a Value {
    summary["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["code"] == code)
        .unwrap_or_else(|| panic!("{code} is no check of {:#}", summary["checks"]))
}

#[tokio::test]
async fn a_trace_or_signal_store_that_is_gone_is_named_by_every_answer_that_reads_it() {
    let server = Server::start().await;
    Session::honest()
        .with_broker(|broker| {
            broker["stores"]["origin_trace_lines"] = json!(1);
            broker["stores"]["request_signal_lines"] = json!(1);
        })
        .write(&server);
    server.file("trace.jsonl", b"{}\n");
    server.file("signals.jsonl", b"{}\n");
    assert_eq!(completeness(&server).await["verdict"], "complete");
    for name in ["trace.jsonl", "signals.jsonl"] {
        std::fs::remove_file(server.root.path().join(name)).unwrap();
    }
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
    assert_eq!(
        codes(&verdict),
        ["derived_store_missing", "derived_store_missing"]
    );
    let summary = summary(&server).await;
    let named = check(&summary, "derived_store_missing");
    assert_eq!(named["severity"], "warning");
    assert!(named["message"].as_str().unwrap().contains("trace.jsonl"));

    // A trace and a profile of a request that is there.
    let mut request = window_event(1, "network", "request_started", "");
    request["request_id"] = json!("5");
    server.file("events.jsonl", &jsonl(&[request]));
    let route = "/api/origin-trace";
    let query = "session_id=1&request_id=5&root_process_id=100&root_sequence_number=1";
    let trace = answer(&server, &format!("{route}?{query}"), route, 200).await;
    let gap = &trace["gaps"][0];
    assert_eq!(gap["reason"], "no_predecessor", "{trace:#}");
    let detail = gap["detail"].as_str().unwrap();
    assert!(
        detail.contains("(trace.jsonl) is not in this session"),
        "{detail}"
    );
    let route = "/api/request-signal-profile";
    let profile = answer(&server, &format!("{route}?{query}"), route, 500).await;
    let error = profile["error"].as_str().unwrap();
    assert!(
        error.contains("(signals.jsonl) is not in this session"),
        "{error}"
    );
}

#[tokio::test]
async fn an_event_store_that_is_gone_is_a_loss_and_never_an_invitation_to_open_a_page() {
    let server = Server::start().await;
    Session::honest().write(&server);
    assert_eq!(completeness(&server).await["verdict"], "complete");
    std::fs::remove_file(server.root.path().join("events.jsonl")).unwrap();
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    assert_eq!(cause(&verdict, "store_missing")["certainty"], "loss");
    let summary = summary(&server).await;
    assert_eq!(summary["completeness"]["verdict"], "incomplete");
    assert_eq!(check(&summary, "store_missing")["severity"], "error");
    let checks = summary["checks"].as_array().unwrap();
    assert!(checks.iter().all(|check| check["code"] != "no_events"));
}

/// A same-size change in the middle of the store, made while no backend ran
/// or while one does, is found although an index was built before it.
#[tokio::test]
async fn an_event_store_changed_in_place_is_read_again() {
    let server = Server::start().await;
    let mut events = events_except(1, 60, &[]);
    events.push(end(61, 100, 1, 1, 60, [0; 4]));
    Session::of(events).write(&server);
    let store = server.root.path().join("events.jsonl");
    // As a store that was closed some time ago.
    let closed = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    let set = || {
        std::fs::OpenOptions::new()
            .write(true)
            .open(&store)
            .unwrap()
    };
    set().set_modified(closed).unwrap();
    assert_eq!(completeness(&server).await["verdict"], "complete");
    let mut bytes = std::fs::read(&store).unwrap();
    assert!(bytes.len() > 9_000, "the change is far from both ends");
    let middle = bytes.len() / 2;
    let start = middle + bytes[middle..].iter().position(|b| *b == b'\n').unwrap() + 1;
    let end = start + bytes[start..].iter().position(|b| *b == b'\n').unwrap();
    bytes[start..end].fill(b'x');
    std::os::unix::fs::FileExt::write_all_at(&set(), &bytes, 0).unwrap();
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    assert_eq!(cause(&verdict, "malformed_records")["count"], "1");
    assert_eq!(cause(&verdict, "stream_records_missing")["count"], "1");
}

#[tokio::test]
async fn a_recording_file_that_is_gone_is_named_by_the_list_and_by_a_page_of_steps() {
    let server = Server::start().await;
    write_recording(&server);
    let whole = whole_listing(&server).await;
    assert_eq!(whole["recording"]["verdict"], "complete", "{whole:#}");
    let steps = "/api/recording/steps";
    let page = answer(&server, &format!("{steps}?stream=1"), steps, 200).await;
    assert_eq!(page["index"]["error"], Value::Null);
    std::fs::remove_file(server.root.path().join("recording/streams/1/0.rebr")).unwrap();
    let listing = whole_listing(&server).await;
    assert_eq!(listing["recording"]["verdict"], "not_complete");
    let failure = &listing["streams"][0]["verdict"]["first_failure"];
    assert_eq!(failure["condition"], 2, "{listing:#}");
    let page = answer(&server, &format!("{steps}?stream=1"), steps, 200).await;
    assert_eq!(page["index"]["error"]["reason"], "container", "{page:#}");
    // The whole folder, when the verifier's report says there was one.
    std::fs::remove_dir_all(server.root.path().join("recording")).unwrap();
    let route = "/api/recording/streams";
    assert_eq!(
        answer(&server, route, route, 200).await["recorded"],
        false,
        "nothing says there was a recording"
    );
    server.file(
        "recording-verification.json",
        json!({"schema": "reb-recording-verification-v1", "directory": "/session/recording",
            "browser_reasons": [], "manifest_readable": true, "closed": true, "session_id": "42",
            "words": 7, "incomplete": [], "unlisted_streams": [], "whole_streams": 0,
            "condition_5_checked": false, "complete": false, "streams": []})
        .to_string()
        .as_bytes(),
    );
    let listing = answer(&server, route, route, 200).await;
    assert_eq!(listing["recorded"], true, "{listing:#}");
    assert_eq!(listing["recording"]["verdict"], "not_complete");
    let refused = answer(&server, &format!("{steps}?stream=1"), steps, 422).await;
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("recording-verification.json"),
        "{refused:#}"
    );
}
