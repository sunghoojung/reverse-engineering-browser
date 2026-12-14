//! Header blocks and cookie lists no row shows, and the content-session
//! requests that ended without final headers.
use super::{bump, check, clamp, write_newest};
use crate::{
    error::Result,
    event_window,
    index_db::{self, SqlResult},
    request_cookies,
    request_headers::{self, DROP_REPORT_SLACK_NS, Lifecycle},
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use std::collections::HashMap;

/// One browser request's header blocks and how it ended.
#[derive(Default)]
struct RequestHeaderFacts {
    /// Hops (bit n for hop n) with a provisional or a `network` request block.
    provisional: u64,
    network: u64,
    lifecycle: Lifecycle,
    /// The first and last times of its records.
    span: Option<(u64, u64)>,
}

/// Header blocks and cookie lists no row shows, and the requests of content
/// sessions that ended without a `network` request block, with the reason
/// ("Missing final blocks" in protocol/native-network-v3.md). One fold's
/// facts are merged into each request's stored row in `write`.
#[derive(Default)]
pub(super) struct HeaderCoverage {
    /// The newest unattributed count per producer: each record carries its
    /// configuration's count so far.
    unattributed_blocks: HashMap<(u64, u64), u64>,
    unattributed_lists: HashMap<(u64, u64), u64>,
    requests: HashMap<(u64, u64, u64), RequestHeaderFacts>,
    /// Gap times of every category, by session: a dropped block makes an
    /// absent one unsure.
    drops: Vec<(u64, u64)>,
}
impl HeaderCoverage {
    pub(super) fn record(&mut self, event: &Value) {
        let number = |key: &str| event_window::unsigned(&event[key]).unwrap_or(0);
        if event_window::dropped_records(event) > 0 {
            self.drops
                .push((number("session_id"), number("monotonic_time_ns")));
        }
        let producer = (number("session_id"), number("process_id"));
        let key = (producer.0, producer.1, number("request_id"));
        let time = number("monotonic_time_ns");
        match event["type"].as_str() {
            Some("request_headers" | "response_headers") => {
                let Some(facts) = request_headers::block_facts(event) else {
                    return;
                };
                let newest = self.unattributed_blocks.entry(producer).or_default();
                *newest = (*newest).max(u64::from(facts.unattributed));
                if facts.response || facts.hop >= 64 {
                    return;
                }
                if let Some(request) = self.request(key) {
                    request.widen(time);
                    if facts.source == 1 {
                        request.provisional |= 1 << facts.hop;
                    } else {
                        request.network |= 1 << facts.hop;
                    }
                }
            }
            _ if event["category"] != "network" => {}
            Some("cookie_list") => {
                if let Some((_, unattributed)) = request_cookies::list_facts(event) {
                    let newest = self.unattributed_lists.entry(producer).or_default();
                    *newest = (*newest).max(u64::from(unattributed));
                }
            }
            // Browser lifecycle records; a renderer row has no header block.
            Some(
                "request_started" | "response_started" | "request_completed" | "response_completed"
                | "request_failed",
            ) if event["browser_context_id_high"].as_str().unwrap_or("0") != "0"
                || event["browser_context_id_low"].as_str().unwrap_or("0") != "0" =>
            {
                if let Some(request) = self.request(key) {
                    request.widen(time);
                    request.lifecycle.record(event);
                }
            }
            _ => {}
        }
    }
    fn request(&mut self, key: (u64, u64, u64)) -> Option<&mut RequestHeaderFacts> {
        (key.2 != 0).then(|| self.requests.entry(key).or_default())
    }

    pub(super) fn write(&mut self, transaction: &Transaction<'_>) -> Result<()> {
        for (kind, newest) in [
            (1, &mut self.unattributed_blocks),
            (2, &mut self.unattributed_lists),
        ] {
            for ((session, process), count) in newest.drain() {
                write_newest(transaction, kind, session, process, 0, count)?;
            }
        }
        for (session, time) in &self.drops {
            transaction
                .prepare_cached("INSERT INTO summary_drops(session, time) VALUES (?1, ?2)")
                .sql()?
                .execute(params![index_db::key(*session), clamp(*time)])
                .sql()?;
        }
        // Each request this fold saw, merged with its stored row; its reason
        // is decided with every drop so far, this fold's included.
        for ((session, process, request), facts) in self.requests.drain() {
            let key = params![
                index_db::key(session),
                index_db::key(process),
                index_db::key(request)
            ];
            let stored = transaction
                .prepare_cached(
                    "SELECT provisional, network, lifecycle, first_ns, last_ns, reason
                     FROM summary_headers WHERE session = ?1 AND process = ?2 AND request = ?3",
                )
                .sql()?
                .query_row(key, |row| {
                    Ok((
                        row.get::<_, i64>(0)? as u64,
                        row.get::<_, i64>(1)? as u64,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)? as u64,
                        row.get::<_, i64>(4)? as u64,
                        row.get::<_, Option<String>>(5)?,
                    ))
                })
                .optional()
                .sql()?;
            let (mut first, mut last) = facts.span.unwrap_or_default();
            let mut merged = facts;
            let mut before = None;
            if let Some((provisional, network, lifecycle, stored_first, stored_last, reason)) =
                stored
            {
                merged.provisional |= provisional;
                merged.network |= network;
                merged.lifecycle = lifecycle_of(lifecycle_bits(&merged.lifecycle) | lifecycle);
                first = first.min(stored_first);
                last = last.max(stored_last);
                before = reason;
            }
            let reason = missing_reason(transaction, session, &merged, first, last)?;
            if before.as_deref() != reason {
                if let Some(before) = &before {
                    bump(transaction, &format!("missing:{before}"), -1)?;
                }
                if let Some(reason) = reason {
                    bump(transaction, &format!("missing:{reason}"), 1)?;
                }
            }
            transaction
                .prepare_cached(
                    "INSERT OR REPLACE INTO summary_headers(session, process, request, provisional,
                        network, lifecycle, first_ns, last_ns, reason)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                )
                .sql()?
                .execute(params![
                    index_db::key(session),
                    index_db::key(process),
                    index_db::key(request),
                    merged.provisional as i64,
                    merged.network as i64,
                    lifecycle_bits(&merged.lifecycle),
                    clamp(first),
                    clamp(last),
                    reason
                ])
                .sql()?;
        }
        // A drop also makes unsure the ended requests written by earlier
        // folds that it overlaps.
        for (session, time) in self.drops.drain(..) {
            let unsure = transaction
                .prepare_cached(
                    "UPDATE summary_headers SET reason = 'record_dropped'
                     WHERE session = ?1 AND reason = 'not_reported' AND last_ns >= ?2 AND first_ns <= ?3",
                )
                .sql()?
                .execute(params![
                    index_db::key(session),
                    clamp(time.saturating_sub(DROP_REPORT_SLACK_NS)),
                    clamp(time)
                ])
                .sql()? as i64;
            bump(transaction, "missing:not_reported", -unsure)?;
            bump(transaction, "missing:record_dropped", unsure)?;
        }
        Ok(())
    }
}

impl RequestHeaderFacts {
    fn widen(&mut self, time: u64) {
        self.span = Some(self.span.map_or((time, time), |(first, last)| {
            (first.min(time), last.max(time))
        }));
    }
}

/// Why a request ended without a `network` block on its final hop, or None
/// when it has one, has no header block, or is still open.
fn missing_reason(
    transaction: &Transaction<'_>,
    session: u64,
    request: &RequestHeaderFacts,
    first: u64,
    last: u64,
) -> Result<Option<&'static str>> {
    if request.provisional == 0 {
        return Ok(None);
    }
    let hop = 63 - request.provisional.leading_zeros();
    if request.network & (1 << hop) != 0 {
        return Ok(None);
    }
    let reason = request.lifecycle.missing_reason(true, false);
    if reason == "in_progress" {
        return Ok(None);
    }
    // Only a reason inferred from the block's absence can be made unsure,
    // and an ended request only by a drop reported within the slack.
    let dropped = request_headers::qualified(reason, true) != reason
        && transaction
            .prepare_cached(
                "SELECT 1 FROM summary_drops WHERE session = ?1 AND time >= ?2 AND time <= ?3",
            )
            .sql()?
            .exists(params![
                index_db::key(session),
                clamp(first),
                clamp(last.saturating_add(DROP_REPORT_SLACK_NS))
            ])
            .sql()?;
    Ok(Some(request_headers::qualified(reason, dropped)))
}

fn lifecycle_bits(lifecycle: &Lifecycle) -> i64 {
    [
        lifecycle.ended,
        lifecycle.failed,
        lifecycle.responded,
        lifecycle.from_cache,
        lifecycle.from_service_worker,
        lifecycle.download,
    ]
    .iter()
    .enumerate()
    .fold(0, |bits, (bit, set)| bits | (i64::from(*set) << bit))
}

fn lifecycle_of(bits: i64) -> Lifecycle {
    let set = |bit: u32| bits & (1 << bit) != 0;
    Lifecycle {
        ended: set(0),
        failed: set(1),
        responded: set(2),
        from_cache: set(3),
        from_service_worker: set(4),
        download: set(5),
    }
}

pub(super) fn missing_check(reason: &str, count: u64) -> Value {
    // A request that failed, or that the cache, a service worker or a
    // download answered, has no final headers by design; the rest are gaps.
    let severity = if matches!(reason, "not_reported" | "record_dropped") {
        "warning"
    } else {
        "info"
    };
    let mut item = check(
        "final_headers_missing",
        severity,
        format!(
            "{count} {} of a content session ended with only provisional headers and no cookie lists: {}.",
            if count == 1 { "request" } else { "requests" },
            request_headers::missing_meaning(reason)
        ),
    );
    item["reason"] = json!(reason);
    item["count"] = json!(count.to_string());
    item
}
