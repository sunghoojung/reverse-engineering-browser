//! Which header blocks and cookie lists of a request the capture did not
//! keep, by the rules of "Missing final blocks" in
//! protocol/native-network-v3.md, for the row itself and for the provenance
//! of a cookie.
use super::{Row, fold::CORS_PREFLIGHT_KIND, records::context_token};
use crate::{
    request_cookies,
    request_headers::{self, HopRecords, Lifecycle, Part, STATES},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The parts of a request, in the order a row lists them.
const PARTS: [&str; 4] = [
    "request_headers",
    "response_headers",
    "sent_cookies",
    "received_cookies",
];
/// No record of a part arrived, though the request reached the network.
const NO_RECORD: &str = "no_record";

/// What a content session's row has of its header blocks and cookie lists:
/// the hops each kind arrived for, and the parts a record says were not kept.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct HeaderFacts {
    arrived: HopRecords,
    /// Index into `PARTS` and state, each pair once.
    refused: Vec<(u8, u8)>,
}

/// Folds a header block or cookie list record into its row.
pub(super) fn fold_part(row: &mut Row, event: &Value, kind: &str) {
    let (part, state) = match kind {
        "request_headers" | "response_headers" => {
            let Some(block) = request_headers::block_facts(event) else {
                return;
            };
            (u8::from(block.response), block.state)
        }
        "cookie_list" => {
            let Some(list) = request_cookies::list_facts(event) else {
                return;
            };
            (if list.sent { 2 } else { 3 }, list.state)
        }
        _ => return,
    };
    let facts = row.headers.get_or_insert_default();
    facts.arrived.record(event);
    // States 4 to 8: a record of what was not kept.
    if state >= 4 && !facts.refused.contains(&(part, state)) {
        facts.refused.push((part, state));
    }
}

/// Folds what the browser recorded of how the request ended.
pub(super) fn fold_lifecycle(row: &mut Row, event: &Value) {
    if context_token(event).is_some() {
        let mut lifecycle = Lifecycle::from_bits(row.lifecycle);
        lifecycle.record(event);
        row.lifecycle = lifecycle.bits();
    }
}

/// Why a part of a hop that reached the network has no record: a download,
/// whose factory has no observer, or an absence without a reason.
fn unreported(lifecycle: &Lifecycle, reason: Option<&'static str>) -> Option<&'static str> {
    match reason? {
        "not_reported" | "no_raw_response" => Some(NO_RECORD),
        "download" if lifecycle.ended => Some("download"),
        _ => None,
    }
}

/// The parts of the row that the capture lost, each with why.
pub(super) fn lost(row: &Row) -> Vec<(&'static str, &'static str)> {
    let Some(facts) = &row.headers else {
        return Vec::new();
    };
    let lifecycle = Lifecycle::from_bits(row.lifecycle);
    let mut lost = facts
        .refused
        .iter()
        .map(|&(part, state)| (part, STATES[usize::from(state)]))
        .collect::<Vec<_>>();
    // A preflight sends no cookies and takes none.
    let cookies = row.browser_start != Some(CORS_PREFLIGHT_KIND);
    let last = facts.arrived.asked().next_back();
    for hop in facts.arrived.asked() {
        let missing = facts.arrived.missing(hop, &lifecycle);
        let sent = unreported(&lifecycle, missing.sent).filter(|_| cookies);
        // Every hop but the last was answered, by its redirect. A list of what
        // the server set is lost with the sent one, or alone.
        let answered = Some(hop) != last || lifecycle.responded;
        let received = sent
            .filter(|_| !facts.arrived.has(Part::ReceivedCookies, hop))
            .or(unreported(&lifecycle, missing.received).filter(|_| cookies))
            .filter(|_| answered);
        for (part, reason) in [
            (0, unreported(&lifecycle, missing.network)),
            (2, sent),
            (3, received),
        ] {
            lost.extend(reason.map(|reason| (part, reason)));
        }
    }
    lost.sort_by_key(|(part, _)| *part);
    lost.dedup();
    lost.into_iter()
        .map(|(part, reason)| (PARTS[usize::from(part)], reason))
        .collect()
}

/// What a row says about the cookie lists of a request the browser sent.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Lists {
    /// Every list has a record, or none was made.
    Recorded = 0,
    /// A list has no record. In a session that kept no headers that is so of
    /// every request.
    Missing = 1,
    /// The request has not ended, so a list may still come.
    Open = 2,
}

pub(super) fn lists(row: &Row) -> Lists {
    let lifecycle = Lifecycle::from_bits(row.lifecycle);
    match &row.headers {
        Some(facts) if facts.arrived.asked().next().is_some() => {
            let without = lost(row).iter().any(|(part, reason)| {
                matches!(*part, "sent_cookies" | "received_cookies")
                    && matches!(*reason, NO_RECORD | "download")
            });
            let open = facts.arrived.asked().any(|hop| {
                let missing = facts.arrived.missing(hop, &lifecycle);
                [missing.sent, missing.received].contains(&Some("in_progress"))
            });
            match (
                without,
                open && row.browser_start != Some(CORS_PREFLIGHT_KIND),
            ) {
                (true, _) => Lists::Missing,
                (false, true) => Lists::Open,
                (false, false) => Lists::Recorded,
            }
        }
        facts => {
            let sent = row.browser
                && row.scheme_class <= 4
                && !matches!(row.browser_start, None | Some(CORS_PREFLIGHT_KIND))
                && facts
                    .as_ref()
                    .is_none_or(|facts| !facts.arrived.has(Part::SentCookies, 0));
            match lifecycle.missing_reason(true, false) {
                "in_progress" if sent => Lists::Open,
                reason if sent && unreported(&lifecycle, Some(reason)).is_some() => Lists::Missing,
                _ => Lists::Recorded,
            }
        }
    }
}
