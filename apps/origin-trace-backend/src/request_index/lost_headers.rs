//! Which header blocks and cookie lists of a request the capture did not
//! keep, by the rules of "Missing final blocks" in
//! protocol/native-network-v3.md, for the row itself and for the provenance
//! of a cookie.
use super::{Row, fold::CORS_PREFLIGHT_KIND, records::context_token, redirects, sql::collect};
use crate::{
    error::Result,
    index_db::SqlResult,
    request_cookies,
    request_headers::{self, HopRecords, Lifecycle, Part, STATES},
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The parts of a request, in the order a row lists them.
const PARTS: [&str; 4] = [
    "request_headers",
    "response_headers",
    "sent_cookies",
    "received_cookies",
];
/// No record of a part arrived, though the request reached the network.
const NO_RECORD: &str = "no_record";
/// The states of a record that says its part was not kept.
const REFUSED: std::ops::RangeInclusive<u8> = 4..=8;
/// Why a part was lost: `REFUSED`, then the two reasons of one with no record.
const REASONS: [&str; 7] = [
    STATES[4], STATES[5], STATES[6], STATES[7], STATES[8], NO_RECORD, "download",
];

/// The parts of a row that were lost, each with why, as one bit per pair:
/// what the row lists and what the total of the matching rows counts.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Lost(u32);

impl Lost {
    fn add(&mut self, part: usize, reason: usize) {
        self.0 |= 1 << (part * REASONS.len() + reason);
    }

    pub(super) const fn bits(self) -> u32 {
        self.0
    }

    pub(super) const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    /// Each part, in the order of `PARTS`, with each reason it has.
    pub(super) fn named(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        PARTS.into_iter().enumerate().flat_map(move |(part, name)| {
            REASONS
                .into_iter()
                .enumerate()
                .filter(move |(reason, _)| self.0 >> (part * REASONS.len() + reason) & 1 != 0)
                .map(move |(_, reason)| (name, reason))
        })
    }
}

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
            // A block the network service reported, not one the proxy saw.
            if block.response && block.source == 2 {
                redirects::answered(row, block.hop, u32::from(block.status));
            }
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
    if REFUSED.contains(&state) && !facts.refused.contains(&(part, state)) {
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

/// Why a part of a hop that reached the network has no record, as its place in
/// `REASONS`: a download, whose factory has no observer, or an absence without
/// a reason.
fn unreported(lifecycle: &Lifecycle, reason: Option<&'static str>) -> Option<usize> {
    match reason? {
        "not_reported" | "no_raw_response" => Some(5),
        "download" if lifecycle.ended => Some(6),
        _ => None,
    }
}

/// The parts of the row that the capture lost, each with why.
pub(super) fn lost(row: &Row) -> Lost {
    let mut lost = Lost::default();
    let Some(facts) = &row.headers else {
        return lost;
    };
    let lifecycle = Lifecycle::from_bits(row.lifecycle);
    for &(part, state) in &facts.refused {
        lost.add(usize::from(part), usize::from(state - REFUSED.start()));
    }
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
            if let Some(reason) = reason {
                lost.add(part, reason);
            }
        }
    }
    lost
}

/// How many of the selected rows lost headers or cookies, how many of them
/// lost cookies alone, and how many lost each part for each reason: what those
/// rows list, counted.
pub(super) fn total(db: &Connection) -> Result<Value> {
    let mut statement = db
        .prepare_cached(
            "SELECT r.lost, COUNT(*) FROM temp.selection s JOIN rows r ON r.ordinal = s.ordinal
             WHERE r.lost != 0 GROUP BY r.lost",
        )
        .sql()?;
    let counts = collect(statement.query_map([], |row| {
        Ok((Lost::from_bits(row.get(0)?), row.get::<_, i64>(1)?))
    }))?;
    let parts = Lost(u32::MAX)
        .named()
        .map(|pair| {
            let of = |(lost, _): &&(Lost, i64)| lost.named().any(|named| named == pair);
            (pair, counts.iter().filter(of).map(|(_, rows)| rows).sum())
        })
        .filter(|&(_, rows): &(_, i64)| rows > 0)
        .map(|((part, reason), rows)| json!({"part": part, "reason": reason, "requests": rows}))
        .collect::<Vec<_>>();
    let rows: i64 = counts.iter().map(|(_, rows)| rows).sum();
    let headers: i64 = counts
        .iter()
        .filter(|(lost, _)| lost.named().any(|(part, _)| part.ends_with("_headers")))
        .map(|(_, rows)| rows)
        .sum();
    Ok(json!({"requests": rows, "cookies_only": rows - headers, "parts": parts}))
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
            let without = lost(row).named().any(|(part, reason)| {
                matches!(part, "sent_cookies" | "received_cookies")
                    && matches!(reason, NO_RECORD | "download")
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
