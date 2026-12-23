//! Rows that say which header blocks and cookie lists were not kept
//! (protocol/native-network-v3.md "Missing final blocks").
use super::*;
use std::collections::BTreeMap;

const DIGEST: [u8; 32] = [7; 32];

fn browser(extra: Value) -> Value {
    merge(
        json!({"tab_id": 21, "scheme_class": 2, "loader_kind": 3, "browser_context_id_high": "5",
            "browser_context_id_low": "6"}),
        extra,
    )
}

/// A child of `parent`: a header block with a `source`, or a cookie list.
#[derive(Clone, Copy)]
struct Child {
    kind: &'static str,
    source: u8,
    state: u8,
    hop: u32,
}

const fn child(kind: &'static str, source: u8, state: u8, hop: u32) -> Child {
    Child {
        kind,
        source,
        state,
        hop,
    }
}

fn push_child(store: &mut Store, request: u64, parent: &str, child: &Child) {
    let mut bytes = [0u8; 128];
    (bytes[0], bytes[2], bytes[4], bytes[5]) = (1, 128, child.source, child.state);
    let limited = child.state == 4;
    if child.kind == "cookie_list" {
        bytes[8] = 1;
        let length: u32 = if limited { 3 << 20 } else { 100 };
        bytes[16..20].copy_from_slice(&length.to_le_bytes());
        bytes[20..24].copy_from_slice(&child.hop.to_le_bytes());
        if !limited {
            bytes[32..64].copy_from_slice(&DIGEST);
        }
    } else {
        // A provisional request block carries the referrer policy.
        bytes[6] = u8::from(child.kind == "request_headers" && child.source == 1);
        bytes[8] = 1;
        let length: u32 = if limited { 400 * 1024 } else { 20 };
        bytes[12..16].copy_from_slice(&length.to_le_bytes());
        bytes[16..20].copy_from_slice(&child.hop.to_le_bytes());
        if child.kind == "response_headers" {
            bytes[20..22].copy_from_slice(&200u16.to_le_bytes());
        }
        if !limited {
            bytes[48..80].copy_from_slice(&DIGEST);
        }
    }
    let artifact = if child.state <= 2 { "900" } else { "0" };
    let set = json!({"parent_event_id": parent, "artifact_id": artifact});
    store.push(7, request, child.kind, &bytes, browser(set));
}

/// A request with `children` of its start, then a response and an end.
fn sent(store: &mut Store, request: u64, flags: u64, kind: u64, children: &[Child]) {
    let set = browser(json!({"resource_type": 13, "loader_kind": kind}));
    let start = store.push(7, request, "request_started", b"GET lost.test", set);
    for child in children {
        push_child(store, request, &start, child);
    }
    let set = browser(json!({"status_code": 200, "flags": flags}));
    store.push(7, request, "response_started", b"text/plain", set);
    store.push(
        7,
        request,
        "request_completed",
        b"completed",
        browser(json!({})),
    );
}

const PROVISIONAL: Child = child("request_headers", 1, 1, 0);
const NETWORK: Child = child("request_headers", 2, 1, 0);
const SENT: Child = child("cookie_list", 1, 1, 0);
const RECEIVED: Child = child("cookie_list", 2, 1, 0);

pub(super) fn lost_headers(store: &mut Store) {
    // Everything arrived.
    sent(store, 1290, 0, 3, &[PROVISIONAL, NETWORK, SENT, RECEIVED]);
    // The network service reported nothing of this one.
    sent(store, 1291, 0, 3, &[PROVISIONAL]);
    // The queue refused the headers and a list was over an old limit.
    let refused = child("request_headers", 2, 6, 0);
    let limited = child("cookie_list", 2, 4, 0);
    sent(store, 1292, 0, 3, &[PROVISIONAL, refused, SENT, limited]);
    // What was sent was reported, what the server set was not.
    sent(store, 1293, 0, 3, &[PROVISIONAL, NETWORK, SENT]);
    // Nothing went out: the HTTP cache answered, and a service worker did.
    sent(store, 1294, 2, 3, &[PROVISIONAL]);
    sent(store, 1295, 4, 3, &[PROVISIONAL]);
    // A download's factory reports none of its headers.
    sent(store, 1296, 0, 2, &[PROVISIONAL]);
    // The second hop's are missing, the first hop's are there.
    let second = child("request_headers", 1, 1, 1);
    let children = [PROVISIONAL, NETWORK, SENT, RECEIVED, second];
    sent(store, 1297, 0, 3, &children);
    // Still open, so what it sent may still be reported.
    let set = browser(json!({"resource_type": 13}));
    let start = store.push(7, 1298, "request_started", b"GET lost.test", set);
    push_child(store, 1298, &start, &PROVISIONAL);
    // A preflight sends no cookies, so it lacks none.
    sent(store, 1299, 0, 11, &[PROVISIONAL, NETWORK]);
    let network = child("request_headers", 2, 1, 1);
    let sent_next = child("cookie_list", 1, 1, 1);
    let received = child("cookie_list", 2, 1, 1);
    // What the redirect set was not reported, and all of the next hop was.
    let children = [
        PROVISIONAL,
        NETWORK,
        SENT,
        second,
        network,
        sent_next,
        received,
    ];
    sent(store, 1300, 0, 3, &children);
    // The last hop was sent, as its headers say, but its list is missing.
    let children = [
        PROVISIONAL,
        NETWORK,
        SENT,
        RECEIVED,
        second,
        network,
        received,
    ];
    sent(store, 1301, 0, 3, &children);
    // The list of what was received is no valid record.
    let malformed = child("cookie_list", 2, 9, 0);
    sent(store, 1302, 0, 3, &[PROVISIONAL, NETWORK, SENT, malformed]);
    // Nothing was sent for the first hop, an internal redirect.
    let children = [PROVISIONAL, second, network, sent_next, received];
    sent(store, 1303, 0, 3, &children);
    // Both lists of a first hop that was sent are missing.
    let children = [PROVISIONAL, NETWORK, second, network, sent_next, received];
    sent(store, 1304, 0, 3, &children);
}

#[test]
fn a_row_says_which_headers_and_cookies_were_lost() {
    let (_root, mut index) = stopped::store(lost_headers);
    let answer = page(&mut index, "sort=capture&order=asc");
    let rows: Vec<_> = answer["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            row["headers_lost"]
                .as_array()
                .unwrap()
                .iter()
                .map(|lost| {
                    format!(
                        "{} {}",
                        lost["part"].as_str().unwrap(),
                        lost["reason"].as_str().unwrap()
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect();
    let all = |reason: &str| {
        ["request_headers", "sent_cookies", "received_cookies"]
            .map(|part| format!("{part} {reason}"))
            .to_vec()
    };
    let none = Vec::<String>::new;
    assert_eq!(
        rows,
        [
            none(),
            all("no_record"),
            vec![
                "request_headers not_captured_transfer_refused".into(),
                "received_cookies not_captured_block_limit".into(),
            ],
            vec!["received_cookies no_record".into()],
            none(),
            none(),
            all("download"),
            all("no_record"),
            none(),
            none(),
            vec!["received_cookies no_record".into()],
            vec!["sent_cookies no_record".into()],
            vec!["received_cookies no_record".into()],
            none(),
            vec![
                "sent_cookies no_record".into(),
                "received_cookies no_record".into(),
            ],
        ]
    );
    // The total counts the rows that list a loss, and each part they list.
    let (mut marked, mut parts) = (0, BTreeMap::new());
    for row in &rows {
        marked += usize::from(!row.is_empty());
        for part in row {
            *parts.entry(part.clone()).or_insert(0) += 1;
        }
    }
    let total = |answer: &Value| {
        let lost = &answer["headers_lost"];
        let parts = lost["parts"].as_array().unwrap().iter().map(|part| {
            let name = |field: &str| part[field].as_str().unwrap().to_owned();
            (
                format!("{} {}", name("part"), name("reason")),
                part["requests"].as_u64().unwrap() as usize,
            )
        });
        (
            lost["requests"].as_u64().unwrap() as usize,
            parts.collect::<BTreeMap<_, _>>(),
        )
    };
    assert_eq!(total(&answer), (marked, parts));
    assert_eq!(
        (marked, &answer["headers_lost"]["cookies_only"]),
        (9, &json!(5))
    );
    // It counts what the query selects, however short the page.
    let answer = page(&mut index, "sort=capture&order=asc&limit=1&type=socket");
    assert_eq!(total(&answer), (0, BTreeMap::new()));
    // The requests whose lists have no record, and the open one, whose lists
    // may still come, for a cookie's provenance.
    let without = index.requests_without_lists("1").unwrap();
    assert_eq!((without.lost, without.open), (8, 1));
    let without = index.requests_without_lists("2").unwrap();
    assert_eq!((without.lost, without.open), (0, 0));
}

/// A session that keeps no headers has no lists at all: its rows lost
/// nothing, and no cookie's provenance is complete.
#[test]
fn a_metadata_session_has_no_lists_to_answer_from() {
    let (_root, mut index) = stopped::store(|store| sent(store, 1, 0, 3, &[]));
    let answer = page(&mut index, "limit=50");
    assert_eq!(answer["requests"][0]["headers_lost"], json!([]));
    let without = index.requests_without_lists("1").unwrap();
    assert_eq!((without.lost, without.open), (1, 0));
}
