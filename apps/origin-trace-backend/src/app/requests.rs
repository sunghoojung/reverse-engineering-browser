//! Request routes: the request index, HAR export, request stacks, the
//! backend map, header and cookie detail, cookie provenance and signal
//! profiles.

use super::response::{etag_json, matches_etag, not_modified};
use super::{App, CancelOnDrop, Query};
use crate::{
    backend_map,
    error::{Error, Result},
    event_query, evidence,
    list_page::ListPage,
    request_cookies, request_har, request_headers, request_index,
    request_stack::InitiatorFrames,
    validation,
};
use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

/// How long a signal profile lookup may spend bringing its index up to the
/// signal store before it answers that indexing is still under way.
const SIGNAL_PROFILE_FOLD: Duration = Duration::from_secs(2);

impl App {
    pub(super) async fn request_stack_route(&self, q: Query) -> Result<Value> {
        const NAMES: [&str; 3] = ["request_id", "navigation_sequence", "observation_sequence"];
        q.only(&["session_id", "process_id"], &NAMES)?;
        let session = match q.one("session_id")? {
            Some(_) => Some(q.number("session_id", None, 64, true)?),
            None => None,
        };
        let process = q.number("process_id", None, 32, true)?;
        let named: Vec<&str> = NAMES
            .into_iter()
            .filter(|name| q.0.contains_key(*name))
            .collect();
        let [name] = named[..] else {
            return Err(Error::bad(
                "Specify exactly one of request_id, navigation_sequence and observation_sequence",
            ));
        };
        let value = q.number(name, None, 64, true)?;
        let (store, artifacts, requests, events) = (
            self.options.store.clone(),
            self.options.artifacts.clone(),
            self.requests.clone(),
            self.indexes.clone(),
        );
        let names = self.names_reader();
        self.blocking(move || {
            let mut document = match name {
                "navigation_sequence" => crate::request_stack::navigation_document(
                    &store, &artifacts, &requests, &events, session, process, value,
                ),
                "observation_sequence" => crate::request_stack::observation_document(
                    &store, &artifacts, &requests, &events, session, process, value,
                ),
                _ => crate::request_stack::document(
                    &store, &artifacts, &requests, session, process, value,
                ),
            }?;
            crate::wasm_names::annotate_request_stack(&mut document, &names());
            Ok(document)
        })
        .await
    }
    /// The marker of the index state a following read starts from, for its
    /// tag and cache key. The index is brought up first, so the tag names what
    /// the answer is read from; one taken before that would not match the next
    /// read of the same data.
    async fn request_progress(&self) -> Result<String> {
        self.requests
            .run(|index| {
                index.read()?;
                Ok(index.progress_marker())
            })
            .await
    }
    /// Where the index has a request's records, and the marker of the state it
    /// says so from. Both come from one turn at the index, before the read
    /// takes a reader slot, so a header or cookie read holds no slot while it
    /// waits for the index.
    async fn locate_request(
        &self,
        session: &str,
        request: &str,
    ) -> Result<(Option<event_query::RecordRange>, String)> {
        let (session, request) = (session.to_owned(), request.to_owned());
        self.requests
            .run(move |index| {
                let range = index.member_range(Some(&session), None, &request)?;
                Ok((range, index.progress_marker()))
            })
            .await
    }
    /// Folds the request index until it has read the store up to its end as
    /// of this call, for at most `timeout_ms`, and says which of the two
    /// ended the wait (the answer's `index.wait`). It folds in slices and
    /// lets other reads take the index in between; a client that goes away
    /// stops it after the running slice.
    async fn wait_for_index(&self, timeout_ms: u64) -> Result<Value> {
        let _waiter = self
            .waiters
            .clone()
            .try_acquire_owned()
            .map_err(|_| event_query::waiters_full())?;
        let began = tokio::time::Instant::now();
        let deadline = began + Duration::from_millis(timeout_ms);
        let store = self.options.store.clone();
        let target = self
            .blocking(move || event_query::current_boundary(&store))
            .await?;
        let timed_out = loop {
            let folded = self
                .requests
                .run_by(deadline, move |index| {
                    let slice = deadline
                        .saturating_duration_since(tokio::time::Instant::now())
                        .min(request_index::FOLD_SLICE);
                    let (before, _) = index.extent();
                    index.refresh(slice)?;
                    let (indexed_to, store_end) = index.extent();
                    // A store shorter than the target was cleared or
                    // replaced; what was asked for is gone.
                    Ok((
                        indexed_to >= target || store_end < target,
                        indexed_to != before,
                    ))
                })
                .await?;
            let Some((reached, moved)) = folded else {
                break true;
            };
            let now = tokio::time::Instant::now();
            if reached || now >= deadline {
                break !reached;
            }
            if !moved {
                tokio::time::sleep((deadline - now).min(Duration::from_millis(50))).await;
            }
        };
        Ok(json!({
            "timed_out": timed_out,
            "timeout_ms": timeout_ms,
            "waited_ms": began.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
            "target_end": target.to_string(),
        }))
    }
    pub(super) async fn requests_route(
        &self,
        q: Query,
        raw_query: &str,
        headers: &HeaderMap,
    ) -> Result<Response> {
        let query = request_index::RequestQuery::parse(&q, raw_query)?;
        let wait_ms = q.number("wait_ms", Some("0"), 64, false)?;
        if wait_ms > event_query::MAX_WAIT_MS {
            return Err(Error::bad(format!(
                "wait_ms must be between 0 and {}",
                event_query::MAX_WAIT_MS
            )));
        }
        let wait = match wait_ms {
            0 => None,
            timeout => Some(self.wait_for_index(timeout).await?),
        };
        let timed_out = wait.as_ref().is_some_and(|wait| wait["timed_out"] == true);
        let tag = headers
            .get("if-none-match")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let answer = self
            .requests
            .run(move |index| {
                let mut answer = index.respond(&query, tag.as_deref())?;
                if let request_index::Answer::Document(document, _) = &mut answer {
                    mark_behind(document, wait);
                }
                Ok(answer)
            })
            .await?;
        match answer {
            request_index::Answer::Unchanged(tag) => Ok(not_modified(&tag)),
            request_index::Answer::Document(document, tag) => {
                let (document, settled) = self.initiator_frames(document).await?;
                let mut response = axum::Json(document).into_response();
                // Neither frames left for a later answer nor a wait that
                // ran out may be cached behind a 304.
                if settled && !timed_out {
                    response
                        .headers_mut()
                        .insert("etag", HeaderValue::from_str(&tag).unwrap());
                }
                Ok(response)
            }
        }
    }
    /// Resolves the rows' initiating frames, and says whether every one of them
    /// is settled. It can read sources for a second, so the request index is
    /// free again before it starts. Answers take turns before they take a reader
    /// slot: the next one finds what the last one read.
    async fn initiator_frames(&self, mut document: Value) -> Result<(Value, bool)> {
        if !InitiatorFrames::wanted(&document) {
            return Ok((document, true));
        }
        let mut frames = self.initiator_frames.clone().lock_owned().await;
        let root = self.options.artifacts.clone();
        self.blocking(move || {
            let settled = frames.resolve(&mut document, &root);
            Ok((document, settled))
        })
        .await
    }
    pub(super) async fn backend_map_route(
        &self,
        q: Query,
        raw_query: &str,
        headers: &HeaderMap,
    ) -> Result<Response> {
        let etag;
        let value = {
            let query = request_index::RequestQuery::parse_export(&q, raw_query, &[])?;
            let options = self.options.clone();
            let progress = self.request_progress().await?;
            let tag = evidence::resource_etag(
                &options.store,
                &format!(
                    "backend-map:{}:{}:{progress}:{raw_query}",
                    backend_map::FORMAT,
                    evidence::resource_etag(&options.artifacts.join("manifest.jsonl"), ""),
                ),
            );
            if matches_etag(headers, Some(&tag)) {
                return Ok(not_modified(&tag));
            }
            etag = Some(tag.clone());
            // A map walks every selected row, like an export, so it shares
            // the export permits rather than holding a reader slot.
            let permit = self.exports.clone().try_acquire_owned().map_err(|_| {
                Error::new(
                    429,
                    "Two request exports or backend maps are already running; retry when one ends",
                )
            })?;
            let (requests, gaps, cache) = (
                self.requests.clone(),
                self.gaps.clone(),
                self.backend_maps.clone(),
            );
            // A reader that goes away stops the walk and frees the permit;
            // a stopped walk is not cached.
            let cancelled = Arc::new(AtomicBool::new(false));
            let _cancel = CancelOnDrop(cancelled.clone());
            let document = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let stopped = || {
                    if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                        return Err(Error::cancelled("Backend map"));
                    }
                    Ok(())
                };
                crate::result_cache::kept(&cache, tag, 4, || {
                    let (rows, index) = requests.with(|index| index.export_rows(&query))?;
                    let mut map = backend_map::Map::default();
                    // Cookie names need the cookie headers themselves;
                    // backend_map drops every credential value before a
                    // rule reads the entry and never returns one.
                    request_har::visit_rows(
                        &rows,
                        &request_har::Export {
                            requests: &requests,
                            gaps: &gaps,
                            store: &options.store,
                            artifacts: &options.artifacts,
                            credentials: request_headers::Credentials::Returned,
                            page: None,
                            source_bodies: false,
                        },
                        |row, entries| {
                            map.add_row(row, entries);
                            Ok(!cancelled.load(std::sync::atomic::Ordering::Relaxed))
                        },
                    )?;
                    stopped()?;
                    // Scripts are kept as source artifacts rather than
                    // response bodies; each distinct one on a mapped host
                    // is read whole and verified once.
                    let hosts = map.hosts();
                    let mut seen = std::collections::BTreeSet::new();
                    // The whole manifest, without the bounded scan's deadline,
                    // so a long session's scripts are all read.
                    let (manifest, _) = evidence::manifest_from(&options.artifacts, 0)?;
                    let from_shields = backend_map::shields_texts(&manifest);
                    let scripts = manifest
                        .into_iter()
                        .filter(|artifact| artifact["kind"] == "javascript");
                    for artifact in scripts {
                        stopped()?;
                        let host = url::Url::parse(artifact["url"].as_str().unwrap_or(""))
                            .ok()
                            .and_then(|url| {
                                url.host_str().map(|host| match url.port() {
                                    Some(port) => format!("{host}:{port}"),
                                    None => host.to_owned(),
                                })
                            })
                            .map(|host| host.to_ascii_lowercase());
                        if !host.is_some_and(|host| hosts.contains(&host)) {
                            continue;
                        }
                        if backend_map::from_shields(&artifact, &from_shields) {
                            map.script_from_shields();
                            continue;
                        }
                        if !seen.insert(artifact["sha256"].as_str().unwrap_or("").to_owned()) {
                            continue;
                        }
                        match evidence::read(&options.artifacts, &artifact)
                            .ok()
                            .and_then(|bytes| String::from_utf8(bytes).ok())
                        {
                            Some(text) => map.add_script(&artifact, &text),
                            None => map.script_unreadable(),
                        }
                    }
                    Ok(map.document(index))
                })
            })
            .await
            .map_err(|_| Error::new(500, "The backend map stopped"))??;
            (*document).clone()
        };
        etag_json(value, headers, etag)
    }
    pub(super) async fn request_headers_route(
        &self,
        q: Query,
        headers: &HeaderMap,
    ) -> Result<Response> {
        let etag;
        let value = {
            q.only(&["session_id", "request_id", "credential_values"], &[])?;
            let session = q.required("session_id")?.to_owned();
            let request = q.required("request_id")?.to_owned();
            for key in ["session_id", "request_id"] {
                q.number(key, None, 64, true)?;
            }
            let credentials = q.credentials()?;
            let filter = event_query::event_filter(&q)?;
            let options = self.options.clone();
            // Coverage also depends on how far the index has read, with no store change.
            let (range, progress) = self.locate_request(&session, &request).await?;
            etag = Some(evidence::resource_etag(
                &options.store,
                &format!(
                    "{}:{session}:{request}:{progress}:{}",
                    evidence::resource_etag(&options.artifacts.join("manifest.jsonl"), ""),
                    credentials.name()
                ),
            ));
            if matches_etag(headers, etag.as_deref()) {
                return Ok(not_modified(etag.as_deref().unwrap()));
            }
            let gaps = self.gaps.clone();
            self.blocking(move || {
                // A located request is read whole; until the index names
                // it, the newest bytes of the store within the scan budget.
                let detail = match range {
                    Some(range) => event_query::read_request_range(&options.store, range, &filter)?,
                    None => event_query::read_request_records(
                        &options.store,
                        None,
                        usize::MAX,
                        &filter,
                    )?,
                };
                let artifacts =
                    evidence::artifacts_named(&options.artifacts, &detail.records, |_| false)?;
                let drops = gaps.drops(&options.store, &session)?;
                let mut document = request_headers::build(
                    &detail.records,
                    &drops,
                    &artifacts,
                    &options.artifacts,
                    &session,
                    &request,
                    credentials,
                );
                document["coverage"] = detail.coverage.to_json();
                Ok(document)
            })
            .await?
        };
        etag_json(value, headers, etag)
    }
    pub(super) async fn request_cookies_route(
        &self,
        q: Query,
        headers: &HeaderMap,
    ) -> Result<Response> {
        let etag;
        let value = {
            q.only(&["session_id", "request_id", "credential_values"], &[])?;
            let session = q.required("session_id")?.to_owned();
            let request = q.required("request_id")?.to_owned();
            for key in ["session_id", "request_id"] {
                q.number(key, None, 64, true)?;
            }
            let credentials = q.credentials()?;
            let filter = event_query::event_filter(&q)?;
            let options = self.options.clone();
            let (range, progress) = self.locate_request(&session, &request).await?;
            etag = Some(evidence::resource_etag(
                &options.store,
                &format!(
                    "cookies:{}:{session}:{request}:{progress}:{}",
                    evidence::resource_etag(&options.artifacts.join("manifest.jsonl"), ""),
                    credentials.name()
                ),
            ));
            if matches_etag(headers, etag.as_deref()) {
                return Ok(not_modified(etag.as_deref().unwrap()));
            }
            let gaps = self.gaps.clone();
            self.blocking(move || {
                // A located request is read whole; until the index names
                // it, the newest bytes of the store within the scan budget.
                let detail = match range {
                    Some(range) => event_query::read_request_range(&options.store, range, &filter)?,
                    None => event_query::read_request_records(
                        &options.store,
                        None,
                        usize::MAX,
                        &filter,
                    )?,
                };
                let artifacts =
                    evidence::artifacts_named(&options.artifacts, &detail.records, |_| false)?;
                let drops = gaps.drops(&options.store, &session)?;
                let mut document = request_cookies::build(
                    &detail.records,
                    &drops,
                    &artifacts,
                    &options.artifacts,
                    &session,
                    &request,
                    credentials,
                );
                document["coverage"] = detail.coverage.to_json();
                Ok(document)
            })
            .await?
        };
        etag_json(value, headers, etag)
    }
    pub(super) async fn cookie_provenance_route(
        &self,
        q: Query,
        headers: &HeaderMap,
    ) -> Result<Response> {
        let etag;
        let value = {
            q.only(
                &["session_id", "name", "credential_values"],
                &["offset", "limit"],
            )?;
            let page = q.page()?;
            let session = q.required("session_id")?.to_owned();
            q.number("session_id", None, 64, true)?;
            let credentials = q.credentials()?;
            let name = q.required("name")?.to_owned();
            if name.len() > 4096 {
                return Err(Error::bad("name is longer than 4096 bytes"));
            }
            // The session's script calls and cookie lists, wherever they sit.
            let filter = event_query::event_filter(&Query::new(&format!(
                "session_id={session}&category=network&type=cookie_list,script_cookie"
            )))?;
            let options = self.options.clone();
            let progress = self.request_progress().await?;
            etag = Some(evidence::resource_etag(
                &options.store,
                &format!(
                    "provenance:{}:{session}:{name}:{progress}:{}:{page:?}",
                    evidence::resource_etag(&options.artifacts.join("manifest.jsonl"), ""),
                    credentials.name()
                ),
            ));
            if matches_etag(headers, etag.as_deref()) {
                return Ok(not_modified(etag.as_deref().unwrap()));
            }
            let gaps = self.gaps.clone();
            let requests = self.requests.clone();
            self.blocking(move || {
                // A cookie spans the session, so no one request's bytes
                // bound it: the index locates every script call and
                // every list of an indexed request, read in store order.
                let (mut ranges, caught_up, (indexed_to, store_end)) = requests.with(|index| {
                    let (scripts, scripts_caught_up) = index.script_cookies(&session)?;
                    let (lists, lists_caught_up) = index.cookie_lists(&session)?;
                    let mut ranges = scripts;
                    ranges.extend(lists);
                    Ok::<_, Error>((ranges, scripts_caught_up && lists_caught_up, index.extent()))
                })?;
                ranges.sort_by_key(|range| range.first);
                let lookup = |ids: &[&str]| {
                    crate::artifact_lookup::find_many(
                        &options.artifacts,
                        ids,
                        std::time::Instant::now() + crate::artifact_lookup::LOOKUP_DEADLINE,
                    )
                    .map_err(|_| ())
                };
                let mut fold = request_cookies::Provenance::new(
                    &options.artifacts,
                    &session,
                    &name,
                    credentials,
                    &lookup,
                );
                let unreadable = event_query::visit_records_at(&options.store, &ranges, |event| {
                    if filter.matches(&event) {
                        fold.record(&event);
                    }
                })?;
                let identities = |process: u64| {
                    requests
                        .with(|index| index.identities(&session, process as u32))
                        .map_or((HashMap::new(), false), |(indexed, exhaustive)| {
                            (
                                crate::request_stack::decode_indexed_identities(
                                    process as u32,
                                    &indexed,
                                ),
                                exhaustive,
                            )
                        })
                };
                // Script writes resolve through this session's stacks and sources.
                let select = |wanted: &std::collections::BTreeSet<String>| {
                    evidence::select_artifacts(&options.artifacts, |a| {
                        a["session_id"].as_str() == Some(session.as_str())
                            && matches!(a["kind"].as_str(), Some("stack" | "javascript" | "wasm"))
                            && a["sha256"].as_str().is_some_and(|sha| wanted.contains(sha))
                    })
                    .ok()
                };
                let drops = gaps.drops(&options.store, &session)?;
                let mut document = fold.finish(&drops, &identities, &select);
                if let Some(page) = page {
                    page.cut(&mut document, &["set_by", "script", "sent_with"]);
                }
                document["coverage"] =
                    event_query::Coverage::located(indexed_to, store_end, caught_up, unreadable)
                        .to_json();
                document["script_coverage"] = json!({
                    "complete": caught_up && unreadable == 0,
                    "located_outside_window": 0,
                    "unreadable": unreadable,
                });
                Ok(document)
            })
            .await?
        };
        etag_json(value, headers, etag)
    }
    pub(super) async fn signal_profile_route(
        &self,
        q: Query,
        headers: &HeaderMap,
    ) -> Result<Response> {
        let etag;
        let value = {
            let session = q.required("session_id")?.to_owned();
            let request = q.required("request_id")?.to_owned();
            let sequence = q.required("root_sequence_number")?.to_owned();
            let process = q.number("root_process_id", None, 32, false)?;
            for key in ["session_id", "request_id", "root_sequence_number"] {
                q.number(key, None, 64, true)?;
            }
            etag = Some(evidence::resource_etag(
                &self.options.signal_store,
                &format!("{session}:{request}:{process}:{sequence}"),
            ));
            if matches_etag(headers, etag.as_deref()) {
                return Ok(not_modified(etag.as_deref().unwrap()));
            }
            let indexes = self.indexes.clone();
            self.blocking(move || {
                let key = crate::event_index::ProfileKey {
                    session: &session,
                    request: &request,
                    process,
                    sequence: &sequence,
                };
                let profile = indexes
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .signal_profile(&key, std::time::Instant::now() + SIGNAL_PROFILE_FOLD)?;
                if let Some(profile) = &profile {
                    validation::schema("SignalProfile", profile, 500)?;
                }
                profile.ok_or_else(|| {
                    Error::new(
                        404,
                        "No request signal profile matches the selected request",
                    )
                })
            })
            .await?
        };
        etag_json(value, headers, etag)
    }
    /// Streams the HAR of every row `query` selects (request_har.rs). The rows
    /// are fixed when the export starts; each batch is read as it is then, so
    /// memory holds one batch of rows and one row's records at a time.
    pub(super) async fn requests_har(
        &self,
        query: request_index::RequestQuery,
        credentials: request_headers::Credentials,
        page: Option<ListPage>,
    ) -> Result<Response> {
        let permit = self.exports.clone().try_acquire_owned().map_err(|_| {
            Error::new(
                429,
                "Two request exports are already running; retry when one ends",
            )
        })?;
        let (rows, index) = self
            .requests
            .run(move |index| index.export_rows(&query))
            .await?;
        let (sender, receiver) = tokio::sync::mpsc::channel(4);
        let (requests, gaps, options) = (
            self.requests.clone(),
            self.gaps.clone(),
            self.options.clone(),
        );
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut sink = request_har::Sink::new(sender);
            request_har::export(
                &mut sink,
                &rows,
                index,
                &request_har::Export {
                    requests: &requests,
                    gaps: &gaps,
                    store: &options.store,
                    artifacts: &options.artifacts,
                    credentials,
                    page,
                    source_bodies: true,
                },
            );
        });
        let mut response = Response::new(Body::from_stream(request_har::Chunks(receiver)));
        let headers = response.headers_mut();
        headers.insert("content-type", HeaderValue::from_static("application/json"));
        headers.insert("cache-control", HeaderValue::from_static("no-store"));
        headers.insert(
            "content-disposition",
            HeaderValue::from_static("attachment; filename=\"origin-trace.har\""),
        );
        Ok(response)
    }
}

/// Adds what a wait did to a request index answer, and a top-level sentence
/// when the answer misses records the caller could have had: `index.complete`
/// alone is easy to read past. It is shorter than the MCP projection's string
/// limit, so no level of it drops the sentence. A wait that reached its target
/// says nothing even while capture has since written more.
fn mark_behind(document: &mut Value, wait: Option<Value>) {
    let behind = document["index"]["complete"] == false;
    let sentence = match &wait {
        None => {
            "Index behind the store: requests and counts miss records. Ask again with wait_ms=10000."
        }
        Some(wait) if wait["timed_out"] == true => {
            "The wait ran out: requests and counts still miss records. Ask again with wait_ms."
        }
        Some(_) => "",
    };
    if let Some(wait) = wait {
        document["index"]["wait"] = wait;
    }
    if behind && !sentence.is_empty() {
        document["incomplete"] = json!(sentence);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(complete: bool, timed_out: Option<bool>) -> Value {
        let mut document = json!({"index": {"complete": complete}});
        let wait = timed_out.map(|timed_out| json!({"timed_out": timed_out}));
        mark_behind(&mut document, wait);
        document
    }

    #[test]
    fn an_answer_behind_its_store_says_so() {
        for document in [marked(false, None), marked(false, Some(true))] {
            let sentence = document["incomplete"].as_str().unwrap();
            // Longer strings are omitted from MCP projections
            // (x-reb-mcp.summary_string_chars).
            assert!(sentence.len() <= 160, "{sentence}");
            assert!(sentence.contains("wait_ms"), "{sentence}");
        }
        // Complete, or everything stored at the call was waited for.
        for document in [
            marked(true, None),
            marked(true, Some(true)),
            marked(false, Some(false)),
        ] {
            assert!(document.get("incomplete").is_none(), "{document}");
        }
    }
}
