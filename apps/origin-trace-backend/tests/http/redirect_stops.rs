//! A redirect that is not followed: the list, the search, the headers and the
//! HAR archive all name the request that was made, never one for its target
//! (protocol/native-network-v3.md, "Redirects that are not followed").
use crate::request_har::{Store, archive, entries, reasons};
use crate::support::{Server, assert_contract_response};
use crate::worker_answers::{headers, proxy, target};
use serde_json::{Value, json};

const FROM: &str = "https://page.test/manual";
const TO: &str = "https://sign-in.test/form";

/// A lifecycle record of the browser proxy with its target.
fn hop(store: &mut Store, at: (u64, u64), kind: &str, asks: (&str, &str), status: u16) -> u64 {
    let (method, url) = asks;
    let rest = url.strip_prefix("https://").unwrap();
    let (host, path) = rest.split_at(rest.find('/').unwrap());
    let payload = format!("{method} {host}");
    let set = proxy(json!({"status_code": status, "scheme_class": 2}));
    let event = store.event(at.0, kind, at.1, payload.as_bytes(), set);
    target(store, at.0, event, path.as_bytes(), proxy(json!({})));
    event
}

/// A header block of hop `hop` from `source`: what was sent or, with a
/// `location`, the redirect.
fn block(store: &mut Store, at: (u64, u64), source: u8, hop: u32, location: Option<&str>) {
    let (kind, status, block) = match location {
        None => ("request_headers", 0, "accept: */*\r\n".to_owned()),
        Some(location) => (
            "response_headers",
            302,
            format!("location: {location}\r\nset-cookie: seen=1\r\n"),
        ),
    };
    let set = proxy(json!({"hop": hop, "status_code": status}));
    headers(store, at, kind, source, block.as_bytes(), set);
}

fn failed(store: &mut Store, at: (u64, u64), payload: &[u8], error: i64) {
    let set = proxy(json!({"error_code": error}));
    store.event(at.0, "request_failed", at.1, payload, set);
}

/// A request to `FROM` that was redirected to `TO` and ended with `end`.
fn redirected(store: &mut Store, id: u64, end: &[u8], error: i64) {
    let start = hop(store, (id, 0), "request_started", ("POST", FROM), 0);
    block(store, (id, start), 1, 0, None);
    block(store, (id, start), 2, 0, None);
    block(store, (id, start), 2, 0, Some(TO));
    let next = hop(store, (id, start), "request_redirected", ("GET", TO), 302);
    block(store, (id, next), 1, 0, Some(TO));
    failed(store, (id, next), end, error);
}

async fn read(server: &Server, query: &str) -> Value {
    let route = query.split('?').next().unwrap();
    let response = server.get(query).await;
    let bytes = assert_contract_response(response, "get", route, 200).await;
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn a_redirect_not_followed_is_no_request_to_its_target() {
    let mut store = Store::default();
    // 40: `redirect: "manual"`. 41: Shields refused the target.
    redirected(&mut store, 40, b"failed; redirect_not_followed", -3);
    let blocked = b"blocked_by_shields; redirect_not_followed";
    redirected(&mut store, 41, blocked, -20);
    // 42: the target was asked for and did not answer.
    redirected(&mut store, 42, b"failed", -102);
    // 43: the network service refused the second redirect. Only the answer it
    // reported says so.
    let start = hop(&mut store, (43, 0), "request_started", ("GET", FROM), 0);
    block(&mut store, (43, start), 2, 0, None);
    block(&mut store, (43, start), 2, 0, Some("/again"));
    let again = ("GET", "https://page.test/again");
    let next = hop(&mut store, (43, start), "request_redirected", again, 302);
    block(&mut store, (43, next), 2, 1, None);
    block(&mut store, (43, next), 2, 1, Some("/once-more"));
    failed(&mut store, (43, next), b"failed", -310);
    let server = Server::start().await;
    store.write(&server);

    let log = archive(&server, "").await;
    let rows = read(&server, "/api/requests").await;
    let row = |id: u64| {
        let wanted = json!(id.to_string());
        let rows = rows["requests"].as_array().unwrap().iter();
        rows.clone()
            .find(|row| row["members"][0]["request_id"] == wanted)
            .unwrap()
    };
    for (id, error, failed, outcome) in [(40, -3, false, "redirect"), (41, -20, true, "failed")] {
        let row = row(id);
        assert_eq!(row["method"], "POST", "{row}");
        assert_eq!(row["path"], FROM);
        assert_eq!(row["status"], 302);
        assert_eq!(row["failed"], failed);
        assert_eq!(row["error_code"], error);
        let place = json!({"path": TO, "url_truncated": false});
        assert_eq!(row["unfollowed_redirect"], place);
        assert_eq!(row["response_body"]["case"], "redirected");

        let found = entries(&log, id);
        assert_eq!(found.len(), 1, "only one request was made");
        let entry = found[0];
        assert_eq!(entry["request"]["method"], "POST");
        assert_eq!(entry["request"]["url"], FROM);
        assert_eq!(entry["response"]["status"], 302);
        assert_eq!(entry["response"]["redirectURL"], TO);
        assert_eq!(entry["_reb"]["outcome"], outcome);
        assert_eq!(entry["_reb"]["redirect_not_followed"], true);
        assert_eq!(reasons(entry, "response_body"), ["redirected"; 0]);
    }
    // A target that was asked for is a request, and its failure is its own.
    let made = row(42);
    assert_eq!([&made["method"], &made["path"]], ["GET", TO]);
    assert_eq!(made["status"], "failed");
    assert_eq!(made["unfollowed_redirect"], Value::Null);
    let found = entries(&log, 42);
    assert_eq!(found.len(), 2);
    assert_eq!(found[1]["request"]["url"], TO);
    assert_eq!(found[1]["_reb"]["redirect_not_followed"], false);

    let refused = row(43);
    assert_eq!(refused["path"], "https://page.test/again");
    assert_eq!([&refused["status"], &refused["error_code"]], [302, -310]);
    let nowhere = json!({"path": null, "url_truncated": false});
    assert_eq!(refused["unfollowed_redirect"], nowhere);
    let found = entries(&log, 43);
    assert_eq!(found.len(), 2);
    assert_eq!(found[1]["response"]["status"], 302);
    let once_more = "https://page.test/once-more";
    assert_eq!(found[1]["response"]["redirectURL"], once_more);

    // The search finds the request by what it was, and not by its target.
    for (query, ids) in [
        ("q=sign-in.test", vec!["42"]),
        ("q=status-code:302", vec!["40", "41", "43"]),
        ("q=method:post", vec!["40", "41"]),
        ("failed=1", vec!["41", "42", "43"]),
    ] {
        let found = read(&server, &format!("/api/requests?{query}")).await;
        let found: Vec<&str> = found["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["members"][0]["request_id"].as_str().unwrap())
            .collect();
        assert_eq!(found, ids, "{query}");
    }
}
