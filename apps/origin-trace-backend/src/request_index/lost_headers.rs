//! Which header blocks and cookie lists of a request the capture did not
//! keep, by the rules of "Missing final blocks" in
//! protocol/native-network-v3.md, for the row itself and for the provenance
//! of a cookie.
use super::{Row, fold::CORS_PREFLIGHT_KIND, records::context_token};
use crate::{
    request_cookies,
    request_headers::{self, Lifecycle, STATES},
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
/// the last hop each kind was reported for, and the parts a record says were
/// not kept.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct HeaderFacts {
    /// `browser` request blocks, which every hop has, and `network` ones.
    provisional: Option<u32>,
    network: Option<u32>,
    sent: Option<u32>,
    received: Option<u32>,
    /// Index into `PARTS` and state, each pair once.
    refused: Vec<(u8, u8)>,
}

/// Folds a header block or cookie list record into its row.
pub(super) fn fold_part(row: &mut Row, event: &Value, kind: &str) {
    let (part, state, hop) = match kind {
        "request_headers" | "response_headers" => {
            let Some(block) = request_headers::block_facts(event) else {
                return;
            };
            let facts = row.headers.get_or_insert_default();
            if !block.response {
                let held = if block.source == 1 {
                    &mut facts.provisional
                } else {
                    &mut facts.network
                };
                *held = (*held).max(Some(block.hop));
            }
            (u8::from(block.response), block.state, None)
        }
        "cookie_list" => {
            let Some(list) = request_cookies::list_facts(event) else {
                return;
            };
            (if list.sent { 2 } else { 3 }, list.state, Some(list.hop))
        }
        _ => return,
    };
    let facts = row.headers.get_or_insert_default();
    if hop.is_some() {
        let held = if part == 2 {
            &mut facts.sent
        } else {
            &mut facts.received
        };
        *held = (*held).max(hop);
    }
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

/// Why nothing reported what a request sent, when it did reach the network:
/// a download, whose factory has no observer, or an absence without a reason.
fn unreported(lifecycle: &Lifecycle) -> Option<&'static str> {
    match lifecycle.missing_reason(true, false) {
        "not_reported" => Some(NO_RECORD),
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
    // The final hop has a provisional block and nothing from the network.
    let unreported = unreported(&lifecycle)
        .filter(|_| facts.provisional.is_some() && facts.network < facts.provisional);
    // A preflight sends no cookies and takes none.
    let cookies = row.browser_start != Some(CORS_PREFLIGHT_KIND);
    if let Some(reason) = unreported {
        lost.push((0, reason));
        if cookies && facts.sent < facts.provisional {
            lost.push((2, reason));
        }
    }
    if cookies
        && lifecycle.responded
        && facts.received < facts.provisional.max(facts.sent)
        && (unreported.is_some()
            || facts.sent.is_some()
                && facts.sent >= facts.provisional
                && !lifecycle.from_cache
                && !lifecycle.from_service_worker
                && lifecycle.missing_received_reason(true) == "no_raw_response")
    {
        lost.push((3, unreported.unwrap_or(NO_RECORD)));
    }
    lost.sort_by_key(|(part, _)| *part);
    lost.into_iter()
        .map(|(part, reason)| (PARTS[usize::from(part)], reason))
        .collect()
}

/// Whether the browser sent the request and a cookie list of it has no
/// record. In a session that kept no headers that is every request.
pub(super) fn lists_missing(row: &Row) -> bool {
    match &row.headers {
        Some(facts) if facts.provisional.is_some() => lost(row).iter().any(|(part, reason)| {
            matches!(*part, "sent_cookies" | "received_cookies")
                && matches!(*reason, NO_RECORD | "download")
        }),
        facts => {
            row.browser
                && row.scheme_class <= 4
                && !matches!(row.browser_start, None | Some(CORS_PREFLIGHT_KIND))
                && facts.as_ref().is_none_or(|facts| facts.sent.is_none())
                && unreported(&Lifecycle::from_bits(row.lifecycle)).is_some()
        }
    }
}
