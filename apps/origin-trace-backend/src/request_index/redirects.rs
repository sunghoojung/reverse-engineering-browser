//! A chain of redirects that stopped at a hop. Nothing asked for where its last
//! answer redirected to, so the row is the request that got that answer
//! (protocol/native-network-v3.md, "Redirects that are not followed").
use super::{Row, view::place};
use crate::request_headers::REDIRECT_NOT_FOLLOWED;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The request of one hop, as its lifecycle record names it.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Hop {
    pub(super) path: String,
    method: String,
    scheme_only: bool,
    pub(super) event: Option<(String, u32, String)>,
}

/// Where a row stands in its chain of redirects.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Redirects {
    /// The hop its loader is at, counted as its header blocks count.
    at: u32,
    /// The request the newest redirect answered.
    from: Option<Hop>,
    /// Where that redirect went, once the end said that nothing asked for it.
    /// The row's own target is then the request before it.
    target: Option<Hop>,
    /// The newest redirect the network reported as an answer: its hop and
    /// status. One the network service refused itself has no other record.
    answer: Option<(u32, i64)>,
}

/// The payload of a record that ends a request, and whether it says that the
/// redirect before it was not followed.
pub(super) fn ending<'a>(kind: &str, payload: &'a str) -> (&'a str, bool) {
    match payload.strip_suffix(REDIRECT_NOT_FOLLOWED) {
        Some(rest) if kind == "request_failed" => (rest, true),
        _ => (payload, false),
    }
}

/// Puts `hop` in place of the row's own target and gives back what it was.
fn exchange(row: &mut Row, hop: Hop) -> Hop {
    Hop {
        path: std::mem::replace(&mut row.path, hop.path),
        method: std::mem::replace(&mut row.method, hop.method),
        scheme_only: std::mem::replace(&mut row.scheme_only, hop.scheme_only),
        event: std::mem::replace(&mut row.target_event, hop.event),
    }
}

/// Folds what a lifecycle record says of the chain, before its own target is.
/// A loader that starts after another handed over its redirect goes on with it.
pub(super) fn advance(row: &mut Row, kind: &str) {
    match kind {
        "request_started" => {
            if let Some(target) = row.redirects.take().and_then(|chain| chain.target) {
                exchange(row, target);
            }
        }
        "request_redirected" => {
            let from = Hop {
                path: row.path.clone(),
                method: row.method.clone(),
                scheme_only: row.scheme_only,
                event: row.target_event.clone(),
            };
            let chain = row.redirects.get_or_insert_default();
            chain.at += 1;
            chain.from = Some(from);
        }
        _ => {}
    }
}

/// The row's loader ended, and nothing had asked for its last redirect.
pub(super) fn stop(row: &mut Row) {
    if let Some(from) = row.redirects.as_mut().and_then(|chain| chain.from.take()) {
        let target = exchange(row, from);
        row.redirects.get_or_insert_default().target = Some(target);
    }
}

/// Folds an answer the network service reported for a hop.
pub(super) fn answered(row: &mut Row, hop: u32, status: u32) {
    if (300..400).contains(&status) && status != 304 {
        row.redirects.get_or_insert_default().answer = Some((hop, i64::from(status)));
    }
}

/// The status of the redirect a row's chain stopped at, and where that went.
/// The network service names no target for one it refused itself, and neither
/// does the end of a request a service worker redirected.
pub(super) fn stopped(row: &Row) -> Option<(i64, Option<&Hop>)> {
    if let Some(answer) = &row.worker_answer {
        return answer.redirected.then_some((answer.code, None));
    }
    let chain = row.redirects.as_ref()?;
    if row.response.is_some() {
        return None;
    }
    if let Some(target) = &chain.target {
        return Some((row.code, Some(target)));
    }
    let (hop, code) = chain.answer?;
    (row.failed && hop == chain.at).then_some((code, None))
}

/// The row's `unfollowed_redirect`: null, or where the redirect went as
/// `path` and `url_truncated` say it of the row itself.
pub(super) fn document(row: &Row) -> Value {
    stopped(row).map_or(Value::Null, |(_, target)| {
        let place = target.map(|hop| place(row, &hop.path, hop.event.as_ref(), hop.scheme_only));
        json!({
            "path": place.as_ref().map(|place| &place.path),
            "url_truncated": place.is_some_and(|place| place.url_truncated),
        })
    })
}
