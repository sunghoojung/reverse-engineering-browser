//! Chains of redirects that stopped at a hop: the row is the request that was
//! made, with its own method and the status of its redirect.
use super::stopped::store;
use super::*;

const REDIRECT_REQUESTS: u64 = 1340;

fn header_block(hop: u32, status: u16) -> Vec<u8> {
    let mut bytes = vec![0; 128];
    (bytes[0], bytes[2], bytes[4], bytes[5]) = (2, 128, 2, 7);
    bytes[8..12].copy_from_slice(&3u32.to_le_bytes());
    bytes[12..16].copy_from_slice(&60u32.to_le_bytes());
    bytes[16..20].copy_from_slice(&hop.to_le_bytes());
    bytes[20..22].copy_from_slice(&status.to_le_bytes());
    bytes[48] = 1;
    bytes
}

struct Chain<'a> {
    store: &'a mut Store,
    request: u64,
}
impl Chain<'_> {
    fn push(&mut self, kind: &str, payload: &[u8], extra: Value) -> String {
        let set =
            json!({"tab_id": 18, "browser_context_id_high": "5", "browser_context_id_low": "6"});
        self.store
            .push(7, self.request, kind, payload, merge(set, extra))
    }
    /// A start or a redirect with its target child.
    fn hop(&mut self, kind: &str, payload: &[u8], path: &[u8], extra: Value) -> String {
        let parent = self.push(kind, payload, extra);
        let target = fixtures::target(1, 0, path, path.len() as u32);
        self.push(
            "request_target",
            &target,
            json!({"parent_event_id": parent}),
        );
        parent
    }
    /// What the network service reported of a hop's answer.
    fn answer(&mut self, parent: &str, hop: u32, status: u16) {
        let block = header_block(hop, status);
        self.push(
            "response_headers",
            &block,
            json!({"parent_event_id": parent}),
        );
    }
    fn fail(&mut self, payload: &[u8], error: i64) {
        self.push("request_failed", payload, json!({"error_code": error}));
    }
}

/// Each way a chain stops at a hop, in tab 18, and one that went on.
pub(super) fn redirects(store: &mut Store) {
    let fetch = json!({"resource_type": 13, "loader_kind": 3});
    let mut chain = |at: u64, method: &str, path: &str, more: &dyn Fn(&mut Chain)| {
        let mut chain = Chain {
            store,
            request: REDIRECT_REQUESTS + at,
        };
        let start = format!("{method} a.test");
        let start = chain.hop(
            "request_started",
            start.as_bytes(),
            path.as_bytes(),
            fetch.clone(),
        );
        chain.answer(&start, 0, 302);
        more(&mut chain);
    };
    let to = |chain: &mut Chain, path: &[u8], status: i64| {
        chain.hop(
            "request_redirected",
            b"GET b.test",
            path,
            json!({"status_code": status}),
        )
    };
    // `redirect: "manual"` of a POST, and the same from a browser before the mark.
    chain(0, "POST", "/manual", &|chain| {
        to(chain, b"/end", 302);
        chain.fail(b"failed; redirect_not_followed", -3);
    });
    chain(1, "POST", "/unmarked", &|chain| {
        to(chain, b"/end", 302);
        chain.fail(b"failed", -3);
    });
    // Two redirects followed, and the third not.
    chain(2, "PUT", "/first", &|chain| {
        to(chain, b"/second", 307);
        to(chain, b"/third", 301);
        chain.fail(b"proxy_destroyed; redirect_not_followed", -3);
    });
    // Shields refused the target, and the browser one of an unsafe scheme.
    chain(3, "GET", "/ad", &|chain| {
        to(chain, b"/tracker.js", 302);
        chain.fail(b"blocked_by_shields; redirect_not_followed", -20);
    });
    chain(4, "GET", "/settings", &|chain| {
        chain.push(
            "request_redirected",
            b"GET chrome://settings",
            json!({"status_code": 303}),
        );
        chain.fail(b"failed; redirect_not_followed", -311);
    });
    // The network service refused the second redirect itself: only its answer says so.
    chain(5, "GET", "/loop", &|chain| {
        let parent = to(chain, b"/again", 302);
        chain.answer(&parent, 1, 307);
        chain.fail(b"failed", -310);
    });
    // The target was asked for and gave no answer: that is its own failure.
    chain(6, "GET", "/away", &|chain| {
        to(chain, b"/down", 302);
        chain.fail(b"failed", -102);
    });
    // A loader handed its redirect over, and no other took it up.
    chain(7, "GET", "/handed", &|chain| {
        to(chain, b"/over", 302);
        chain.fail(b"redirect_handoff", -3);
    });
    // A keepalive request of the page ends with another error.
    chain(8, "GET", "/beacon", &|chain| {
        to(chain, b"/kept", 302);
        chain.fail(b"failed; redirect_not_followed", -2);
    });
    // A target without a host is its scheme, which an earlier browser left out.
    for (at, payload) in [(9, b"GET myapp:".as_slice()), (10, b"GET ")] {
        chain(at, "GET", "/hostless", &|chain| {
            let hop = json!({"status_code": 302});
            let parent = chain.push("request_redirected", payload, hop);
            let target = fixtures::target(0, 0, b"open?a=1", 8);
            chain.push(
                "request_target",
                &target,
                json!({"parent_event_id": parent}),
            );
            chain.fail(b"failed; redirect_not_followed", -3);
        });
    }
    // Another did, for the same request of a page.
    let page = json!({"initiator_process_id": 41, "initiator_request_id": 1360, "tab_id": 18,
        "browser_context_id_high": "5", "browser_context_id_low": "6"});
    let set = |extra: Value| merge(page.clone(), extra);
    let kind = json!({"loader_kind": 6});
    store.push(7, 1360, "request_started", b"GET a.test", set(kind.clone()));
    let status = json!({"status_code": 302});
    store.push(7, 1360, "request_redirected", b"GET c.test", set(status));
    store.push(
        7,
        1360,
        "request_failed",
        b"redirect_handoff",
        set(json!({"error_code": -3})),
    );
    store.push(7, 1361, "request_started", b"GET c.test", set(kind));
    // Starts of a scheme without a class of its own: a host, none, and one that
    // an earlier browser did not name.
    for (request, payload) in [
        (1362, b"GET ftp://files.test".as_slice()),
        (1363, b"GET myapp:"),
        (1364, b"GET "),
    ] {
        let extra = json!({"scheme_class": 15, "tab_id": 18});
        store.push(7, request, "request_started", payload, extra);
    }
}

#[test]
fn a_redirect_not_followed_shows_the_request_that_was_made() {
    let (_root, mut index) = store(redirects);
    let answer = page(&mut index, "limit=50");
    let rows: Vec<Value> = answer["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            json!([
                row["method"],
                row["path"],
                row["status"],
                row["failed"],
                row["error_code"],
                row["response_body"]["case"],
                row["unfollowed_redirect"]["path"]
            ])
        })
        .collect();
    let expected = json!([
        [
            "POST",
            "http://a.test/manual",
            302,
            false,
            -3,
            "redirected",
            "http://b.test/end"
        ],
        [
            "GET",
            "http://b.test/end",
            "failed",
            true,
            -3,
            "cancelled_before_response",
            null
        ],
        [
            "GET",
            "http://b.test/second",
            301,
            false,
            -3,
            "redirected",
            "http://b.test/third"
        ],
        [
            "GET",
            "http://a.test/ad",
            302,
            true,
            -20,
            "redirected",
            "http://b.test/tracker.js"
        ],
        [
            "GET",
            "http://a.test/settings",
            303,
            true,
            -311,
            "redirected",
            "chrome://settings"
        ],
        [
            "GET",
            "http://b.test/again",
            307,
            true,
            -310,
            "redirected",
            null
        ],
        [
            "GET",
            "http://b.test/down",
            "failed",
            true,
            -102,
            "failed_before_response",
            null
        ],
        [
            "GET",
            "http://a.test/handed",
            302,
            false,
            -3,
            "redirected",
            "http://b.test/over"
        ],
        [
            "GET",
            "http://a.test/beacon",
            302,
            false,
            -2,
            "redirected",
            "http://b.test/kept"
        ],
        [
            "GET",
            "http://a.test/hostless",
            302,
            false,
            -3,
            "redirected",
            "myapp:open?a=1"
        ],
        [
            "GET",
            "http://a.test/hostless",
            302,
            false,
            -3,
            "redirected",
            "unknown:open?a=1"
        ],
        [
            "GET",
            "c.test",
            "incomplete",
            false,
            -3,
            "interrupted",
            null
        ],
        [
            "GET",
            "ftp://files.test",
            "pending",
            false,
            0,
            "pending",
            null
        ],
        ["GET", "myapp:", "pending", false, 0, "pending", null],
        ["GET", "other:", "pending", false, 0, "pending", null],
    ]);
    assert_eq!(json!(rows), expected);
    // Null says that the chain did not stop at a redirect; one the network
    // service refused has no target of its own.
    let refused = &answer["requests"][5]["unfollowed_redirect"];
    assert_eq!(*refused, json!({"path": null, "url_truncated": false}));
    assert_eq!(answer["requests"][6]["unfollowed_redirect"], Value::Null);
    assert_eq!(answer["requests"][3]["shields"], "blocked");
    // Search, the filters and the counts read the same row.
    let found = |index: &mut RequestIndex, query: &str| page(index, query)["matching"].clone();
    assert_eq!(found(&mut index, "q=a.test/manual"), 1);
    assert_eq!(found(&mut index, "q=b.test/end"), 1);
    assert_eq!(found(&mut index, "q=method:post"), 1);
    assert_eq!(found(&mut index, "q=ftp://files"), 1);
    assert_eq!(found(&mut index, "q=status-code:302"), 6);
    assert_eq!(found(&mut index, "failed=1"), 5);
}
