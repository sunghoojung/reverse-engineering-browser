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
    request_cookies, request_har, request_headers, request_index, validation,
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
    pub(super) async fn requests_route(
        &self,
        q: Query,
        raw_query: &str,
        headers: &HeaderMap,
    ) -> Result<Response> {
        let query = request_index::RequestQuery::parse(&q, raw_query)?;
        let tag = headers
            .get("if-none-match")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let mut index = self.requests.clone().lock_owned().await;
        let (frames, root) = (
            self.initiator_frames.clone(),
            self.options.artifacts.clone(),
        );
        match self
            .blocking(move || {
                let mut answer = index.respond(&query, tag.as_deref())?;
                let mut settled = true;
                if let request_index::Answer::Document(document, _) = &mut answer {
                    settled = frames
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .resolve(document, &root);
                }
                Ok((answer, settled))
            })
            .await?
        {
            (request_index::Answer::Unchanged(tag), _) => Ok(not_modified(&tag)),
            (request_index::Answer::Document(document, tag), settled) => {
                let mut response = axum::Json(document).into_response();
                // Frames left for a later answer must not be cached behind a 304.
                if settled {
                    response
                        .headers_mut()
                        .insert("etag", HeaderValue::from_str(&tag).unwrap());
                }
                Ok(response)
            }
        }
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
            let progress = self.requests.lock().await.progress_marker();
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
                    let (rows, index) = requests.blocking_lock().export_rows(&query)?;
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
                        if !host.is_some_and(|host| hosts.contains(&host))
                            || !seen.insert(artifact["sha256"].as_str().unwrap_or("").to_owned())
                        {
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
            let progress = self.requests.lock().await.progress_marker();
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
            let requests = self.requests.clone();
            self.blocking(move || {
                let range =
                    requests
                        .blocking_lock()
                        .member_range(Some(&session), None, &request)?;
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
            let progress = self.requests.lock().await.progress_marker();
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
            let requests = self.requests.clone();
            self.blocking(move || {
                let range =
                    requests
                        .blocking_lock()
                        .member_range(Some(&session), None, &request)?;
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
            let progress = self.requests.lock().await.progress_marker();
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
                let (mut ranges, caught_up, (indexed_to, store_end)) = {
                    let mut index = requests.blocking_lock();
                    let (scripts, scripts_caught_up) = index.script_cookies(&session)?;
                    let (lists, lists_caught_up) = index.cookie_lists(&session)?;
                    let mut ranges = scripts;
                    ranges.extend(lists);
                    (ranges, scripts_caught_up && lists_caught_up, index.extent())
                };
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
                        .blocking_lock()
                        .identities(&session, process as u32)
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
        let requests = self.requests.clone();
        let (rows, index) = self
            .blocking(move || requests.blocking_lock().export_rows(&query))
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
