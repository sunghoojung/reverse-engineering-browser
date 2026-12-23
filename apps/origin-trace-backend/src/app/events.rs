//! Event reads: the polled window, filtered and cursor pages, waits for new
//! records, and the stored record check the event readers share.

use super::response::tagged_json;
use super::{App, CaptureView, Query};
use crate::{
    config::CaptureMode,
    error::{Error, Result},
    event_query, event_window,
    request_index::{RequestIndex, SharedIndex},
    session_summary, validation,
};
use axum::{
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

/// How long an event poll folds appended records into the gap totals; the
/// background fold keeps the index within a second of the store.
const EVENT_TOTALS_FOLD: Duration = Duration::from_millis(100);

impl App {
    /// The newest events up to `end`, a record boundary, or the store's end.
    pub(super) async fn read_event_window(
        &self,
        limit: usize,
        end: Option<u64>,
    ) -> Result<event_window::EventWindow> {
        // Serialize cache owners before acquiring shared reader slots. Waiting
        // event polls cannot consume all four slots needed by other readers.
        let mut cache = self.events.clone().lock_owned().await;
        let path = self.options.store.clone();
        self.blocking(move || cache.read(&path, limit, validate_event, end))
            .await
    }
    /// The event store's gap totals, or None while its index catches up.
    async fn event_totals(&self) -> Option<crate::event_index::Totals> {
        let indexes = self.indexes.clone();
        self.blocking(move || {
            indexes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .event_totals(std::time::Instant::now() + EVENT_TOTALS_FOLD)
        })
        .await
        .ok()
        .flatten()
    }
    /// Refuses a type or category that no record can match. A name this
    /// version does not write is asked of the store. While the index is
    /// behind the answer to that is not known, which the refusal then says.
    async fn check_names(&self, filter: &event_query::EventFilter) -> Result<()> {
        if filter.all_known() {
            return Ok(());
        }
        let indexes = self.indexes.clone();
        let held = self
            .blocking(move || {
                indexes
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .event_names(std::time::Instant::now() + session_summary::FOLD)
            })
            .await?;
        filter.unknown(held).map_or(Ok(()), Err)
    }
    pub(super) async fn events_route(&self, q: Query, headers: &HeaderMap) -> Result<Response> {
        // An unknown or misspelled filter must fail rather than return
        // the unfiltered tail that a caller would read as filtered.
        q.only(&event_query::EVENT_QUERY_KEYS, &["limit"])?;
        let limit = q.limit(500, 5000)?;
        if q.any(&event_query::EVENT_QUERY_KEYS) {
            return self.filtered_events(&q, limit, headers).await;
        }
        let capture = self.capture_view();
        // Counts cover the whole store once its index has caught up,
        // and the window then ends where the index does, so both
        // describe the same bytes. Until then they are the scanned
        // tail's, and say so.
        let totals = self.event_totals().await;
        let mut window = self
            .read_event_window(limit, totals.as_ref().map(|totals| totals.indexed_to))
            .await?;
        if let Some(totals) = totals {
            window.sequence_gaps = totals.sequence_gaps;
            window.sequence_gaps_saturated = totals.sequence_gaps_saturated;
            window.queue_drops = totals.queue_drops;
            window.queue_drops_saturated = totals.queue_drops_saturated;
            window.named_gaps = totals.named_gaps;
            window.broker_refusals = totals.broker_refusals;
            window.coverage["scope"] = json!("store");
            window.coverage["scan_start"] = json!("0");
            window.coverage["malformed_lines"] = json!(totals.malformed_lines);
        }
        let mut result = json!({
            "count": window.events.len(),
            "sequence_gaps": window.sequence_gaps.to_string(),
            "sequence_gaps_saturated": window.sequence_gaps_saturated,
            "queue_drops": window.queue_drops.to_string(),
            "queue_drops_saturated": window.queue_drops_saturated,
            "named_gaps": window.named_gaps.iter().map(|gap| json!({
                "category": gap.category,
                "reason": gap.reason,
                "count": gap.count.to_string()
            })).collect::<Vec<_>>(),
            "broker_refusals": crate::broker_refusal::counts_json(&window.broker_refusals),
            "event_window": window.coverage
        });
        // json! serializes borrowed values; move the retained window instead
        // of allocating a second complete evidence tree on every refresh.
        let mut events = window.events;
        event_query::annotate_events(&mut events);
        result["events"] = Value::Array(events);
        result["network_events"] = Value::Array(window.network_events);
        self.event_state(&mut result, capture);
        if capture.mode == CaptureMode::Demo {
            result["canvas_render_captures"] =
                serde_json::from_str(include_str!("../../assets/demo-canvas.json"))
                    .expect("Demo canvas capture");
        }
        Ok(tagged_json(&result, headers, ""))
    }
    fn event_state(&self, document: &mut Value, capture: CaptureView) {
        document["broker_connected"] = json!(capture.source_connected());
        document["capture_mode"] = json!(capture.mode.as_str());
        document["capture_stopped"] = json!(capture.stopped());
        document["capture_state"] = json!(capture.state.as_str());
        document["capture_controls_available"] = json!(self.lifecycle.controls_available());
    }
    /// A filtered or cursor-paged event read. It bypasses the polling cache:
    /// the UI window stays exactly as it was for callers without filters.
    async fn filtered_events(
        &self,
        q: &Query,
        limit: usize,
        headers: &HeaderMap,
    ) -> Result<Response> {
        let filter = event_query::event_filter(q)?;
        self.check_names(&filter).await?;
        let cursor = event_query::cursor(q)?;
        let capture = self.capture_view();
        let may_hold_sites = filter.may_hold_sites();
        // What the page's sites depend on besides its records, taken before
        // the read: whatever lands during it makes the next tag differ.
        let sources = self.sites_tag(may_hold_sites);
        let (path, artifacts, requests, sites) = (
            self.options.store.clone(),
            self.options.artifacts.clone(),
            self.requests.clone(),
            self.observation_sites.clone(),
        );
        let newest_first = !matches!(cursor, event_query::Cursor::After(_));
        let mut document = self
            .blocking(move || {
                let mut tally = event_query::Tally::default();
                let page = event_query::read_page(
                    &path,
                    cursor,
                    limit,
                    event_query::SCAN_BYTES,
                    event_query::EVENT_RECORD_BYTES,
                    event_query::event_visitor(&filter, &mut tally),
                )?;
                let mut document =
                    event_query::events_document(&page, &tally, &filter, cursor, limit);
                observation_sites(
                    &path,
                    &artifacts,
                    &requests,
                    &sites,
                    &mut document,
                    newest_first,
                );
                Ok(document)
            })
            .await?;
        // The page is tagged by its own bytes and the sites' sources. A read
        // that resolved sites costs one more full answer. A page still holding
        // a deferred site gets a tag no later read matches, since reading it
        // again is its recourse.
        let deferred = document["events"].as_array().is_some_and(|events| {
            events.iter().any(|event| {
                event["debugger_observation"]["site"]["resolution"]["status"] == "deferred"
            })
        });
        self.event_state(&mut document, capture);
        let sources = if deferred {
            format!("{sources}:deferred-{}", unique_token())
        } else {
            sources
        };
        Ok(tagged_json(&document, headers, &sources))
    }
    /// What a page's sites depend on besides the store, for its tag: the
    /// artifacts retained, the script identities indexed and what was resolved
    /// since. The index's position is read without waiting or refreshing;
    /// while the index is busy the tag is one no client holds, so the page is
    /// read again rather than called unchanged.
    fn sites_tag(&self, may_hold_sites: bool) -> String {
        if !may_hold_sites {
            return String::new();
        }
        // The manifest's identity as well as its length: a replaced manifest
        // of the same length can name other artifacts for the same scripts.
        let manifest = crate::request_stack::manifest_tag(&self.options.artifacts);
        let generation = self
            .observation_sites
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .generation();
        let index = match self.requests.now(RequestIndex::position) {
            Some(position) => {
                position.map_or_else(|| "none".to_owned(), |(epoch, at)| format!("{epoch}-{at}"))
            }
            None => format!("busy-{}", unique_token()),
        };
        format!(":sites-{manifest}-{index}-{generation}")
    }
    /// A place among the reads that may wait at once.
    pub(super) fn waiting_slot(&self) -> Result<tokio::sync::OwnedSemaphorePermit> {
        self.waiters
            .clone()
            .try_acquire_owned()
            .map_err(|_| event_query::waiters_full())
    }
    /// Returns as soon as a record after the cursor matches, or when the
    /// timeout passes. Without `after`, only records written after the call
    /// count. No reader permit is held between polls.
    pub(super) async fn wait_for_events(&self, q: &Query) -> Result<Response> {
        let mut filter = event_query::event_filter(q)?;
        let timeout = event_query::wait_timeout(q)?;
        let limit = q.limit(100, 5000)?;
        self.check_names(&filter).await?;
        let start = match event_query::cursor(q)? {
            event_query::Cursor::Before(_) => {
                return Err(Error::bad("A wait reads forward; pass after, not before"));
            }
            event_query::Cursor::After(offset) => Some(offset),
            event_query::Cursor::Tail => None,
        };
        let waiter = self.waiting_slot()?;
        let began = tokio::time::Instant::now();
        let deadline = began + Duration::from_millis(timeout);
        let path = self.options.store.clone();
        let origin = match start {
            Some(offset) => offset,
            None => {
                let path = path.clone();
                self.blocking(move || event_query::current_boundary(&path))
                    .await?
            }
        };
        let mut cursor = origin;
        let mut tally = event_query::Tally::default();
        let mut seen_length = None;
        let mut last = None;
        loop {
            let length = tokio::fs::metadata(&path).await.map(|m| m.len()).ok();
            if length != seen_length {
                seen_length = length;
                let read_path = path.clone();
                let (page, counted, kept) = self
                    .blocking(move || {
                        let page = event_query::read_page(
                            &read_path,
                            event_query::Cursor::After(cursor),
                            limit,
                            event_query::SCAN_BYTES,
                            event_query::EVENT_RECORD_BYTES,
                            event_query::event_visitor(&filter, &mut tally),
                        )?;
                        Ok((page, tally, filter))
                    })
                    .await?;
                tally = counted;
                filter = kept;
                cursor = page.scan_end;
                if page.exhausted {
                    // Unread bytes remain; read them on the next poll even if
                    // the file length has not changed.
                    seen_length = None;
                }
                let found = !page.records.is_empty();
                last = Some(page);
                if found {
                    break;
                }
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                break;
            }
            tokio::time::sleep((deadline - now).min(Duration::from_millis(200))).await;
        }
        let last = last.unwrap_or_else(|| event_query::Page {
            records: Vec::new(),
            scan_start: origin,
            scan_end: origin,
            store_end: seen_length.unwrap_or(0),
            limited: false,
            exhausted: false,
        });
        let timed_out = last.records.is_empty();
        let page = event_query::Page {
            scan_start: origin,
            ..last
        };
        // How long the wait itself took, before any site of what it found is
        // resolved; the waiting slot is free from here on.
        let waited = began.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        drop(waiter);
        let cursor = event_query::Cursor::After(origin);
        let mut document = event_query::events_document(&page, &tally, &filter, cursor, limit);
        if !timed_out {
            let (store, artifacts, requests, sites) = (
                self.options.store.clone(),
                self.options.artifacts.clone(),
                self.requests.clone(),
                self.observation_sites.clone(),
            );
            document = self
                .blocking(move || {
                    observation_sites(&store, &artifacts, &requests, &sites, &mut document, false);
                    Ok(document)
                })
                .await?;
        }
        self.event_state(&mut document, self.capture_view());
        document["wait"] = json!({
            "timed_out": timed_out,
            "timeout_ms": timeout,
            "waited_ms": waited,
        });
        Ok(axum::Json(document).into_response())
    }
}

/// A token no earlier tag contains.
fn unique_token() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos())
}

/// Decodes the debugger observations of a filtered or waiting event page and
/// resolves their own frames (protocol/native-debugger-observation-v1.md),
/// newest first on a backward page. A page without one reads nothing more.
fn observation_sites(
    store: &Path,
    artifacts: &Path,
    requests: &SharedIndex,
    sites: &std::sync::Mutex<crate::request_stack::ObservationSites>,
    document: &mut Value,
    newest_first: bool,
) {
    let Some(events) = document["events"].as_array_mut() else {
        return;
    };
    let observed = events.iter().any(|event| {
        event["type"]
            .as_str()
            .is_some_and(|kind| crate::debugger_observation::TYPES.contains(&kind))
    });
    if observed {
        crate::request_stack::ObservationSites::annotate(
            sites,
            store,
            artifacts,
            requests,
            events,
            newest_first,
        );
    }
}

pub(crate) fn validate_event(value: &Value) -> Result<()> {
    for key in [
        "session_id",
        "sequence_number",
        "monotonic_time_ns",
        "navigation_id",
        "frame_id",
        "artifact_id",
        "request_id",
    ] {
        validation::canonical(&value[key], 64, false, key)
            .map_err(|e| Error::new(500, e.message))?;
    }
    if !matches!(value["protocol_version"].as_u64(), Some(2 | 3))
        || !value["category"].is_string()
        || !value["type"].is_string()
        || !value["process_id"]
            .as_u64()
            .is_some_and(|n| n <= u32::MAX as u64)
    {
        return Err(Error::new(
            500,
            "The evidence store contains a malformed event",
        ));
    }
    let payload = value["payload"]
        .as_str()
        .ok_or_else(|| Error::new(500, "Event payload is invalid"))?;
    if value["payload_encoding"] != "hex"
        || payload.len() > 256
        || hex::decode(payload)
            .ok()
            .is_none_or(|p| value["payload_size"] != p.len())
    {
        return Err(Error::new(500, "Event payload is invalid"));
    }
    Ok(())
}
