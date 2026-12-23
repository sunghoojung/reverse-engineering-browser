//! The backend map of a selection of Traffic rows. The map of a long session
//! takes longer to make than one call may, so a request with `wait_ms` learns
//! how far it is while the map goes on without it, as the VM analysis does. A
//! request without one waits for the map, and stops it by leaving.

use super::recording::wait_of;
use super::requests::places_taken;
use super::response::{etag_json, matches_etag, not_modified};
use super::{App, Query};
use crate::{
    backend_map::{self, PART_ROWS},
    config::Options,
    error::{Error, Result},
    event_query, evidence,
    gap_tally::GapTally,
    progress::{Phases, Progress},
    request_har, request_headers, request_index, result_cache,
    validation::now_ms,
};
use axum::{
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::{
    sync::{Notify, OwnedSemaphorePermit, watch},
    time::Instant,
};

/// Rows whose records are looked for together: as many of them as run beside
/// each other in most sessions.
const WALK: usize = 1024;
/// Maps kept, and answers kept for a caller that has not come back.
const KEPT: usize = 4;

/// The parts of a map, in the order they are done.
#[derive(Clone, Copy)]
enum Part {
    /// The request index, read on to the end of the event store.
    RequestIndex,
    Requests,
    Scripts,
}

impl Phases for Part {
    const WORK: &'static str = "backend map";
    const ALL: &'static [(&'static str, &'static str)] = &[
        ("request_index", "bytes"),
        ("requests", "requests"),
        ("scripts", "scripts"),
    ];
    fn index(self) -> u8 {
        self as u8
    }
}

/// A map, the tag of its answer, and the tag of the stores and the time in Unix
/// milliseconds before they were read for it.
#[derive(Clone)]
struct Built {
    tag: String,
    stores: String,
    seen_ms: u64,
    map: Arc<Value>,
}

type Outcome = Result<Built>;

/// A map no request can stop.
#[derive(Clone)]
struct Running {
    selection: String,
    started: Instant,
    progress: Arc<Progress<Part>>,
    done: watch::Receiver<Option<Outcome>>,
}

/// How the last such map of a selection ended.
struct Ended {
    selection: String,
    outcome: Outcome,
    /// No request has been given it. The next one is, whatever the session has
    /// recorded since, and is told when it has: of a session that grows faster
    /// than it is mapped, no answer would ever be current.
    unread: bool,
}

#[derive(Default)]
struct State {
    /// At most as many as there are export permits.
    running: Vec<Running>,
    /// The last few, the latest at the end.
    ended: Vec<Ended>,
}

impl State {
    fn end(&mut self, selection: String, outcome: Outcome) {
        self.running.retain(|run| run.selection != selection);
        self.ended.retain(|ended| ended.selection != selection);
        self.ended.push(Ended {
            selection,
            outcome,
            unread: true,
        });
        if self.ended.len() > KEPT {
            drop(self.ended.remove(0));
        }
    }

    /// The last map of a selection, when it is of these stores or nobody has
    /// been given it.
    fn take(&mut self, selection: &str, stores: &str) -> Option<Outcome> {
        let last = self.ended.iter_mut().find(|e| e.selection == selection)?;
        let current = matches!(&last.outcome, Ok(built) if built.stores == stores);
        (std::mem::take(&mut last.unread) || current).then(|| last.outcome.clone())
    }
}

/// What is kept of one state of the evidence. A clear starts a new one, and a
/// map that still runs ends in the old one, which goes with it.
#[derive(Default, Clone)]
pub(super) struct BackendMaps {
    /// Recent maps of requests that waited for them, by tag, so a repeated
    /// read of an unchanged session does not walk every row again.
    kept: Arc<result_cache::Cache<String, Value>>,
    /// What recent maps were put together from, for the next one of a session
    /// that has grown.
    parts: Arc<backend_map::Parts>,
    state: Arc<Mutex<State>>,
    /// Says that a map has started, to the requests that wait for a place.
    started: Arc<Notify>,
}

impl BackendMaps {
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.kept.lock().unwrap().is_empty()
            && self.parts.is_empty()
            && self.state().ended.is_empty()
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What makes one map.
struct Job {
    query: request_index::RequestQuery,
    /// The request's own selection, as it was written.
    selection: String,
    options: Options,
    requests: Arc<request_index::SharedIndex>,
    gaps: Arc<GapTally>,
    maps: BackendMaps,
}

impl Job {
    /// What tells one state of the stores a map is made of from another.
    fn stores(&self) -> String {
        let manifest = self.options.artifacts.join("manifest.jsonl");
        evidence::resource_etag(&self.options.store, &evidence::resource_etag(&manifest, ""))
    }

    /// The tag of a map of these stores, as far as the index has read them.
    fn tag(&self, stores: &str, index: &str) -> String {
        evidence::resource_etag(
            &self.options.store,
            &format!(
                "backend-map:{}:{stores}:{index}:{}",
                backend_map::FORMAT,
                self.selection,
            ),
        )
    }

    /// Reads the request index on to where the store ended when this began.
    fn read_index(&self, progress: &Progress<Part>) -> Result<()> {
        let target = event_query::current_boundary(&self.options.store)?;
        let mut last = None;
        loop {
            let (read, end) = self.requests.with(|index| {
                index.refresh(request_index::FOLD_SLICE)?;
                Ok::<_, Error>(index.extent())
            })?;
            if last.is_none() {
                progress.start(Part::RequestIndex, target);
            }
            progress.reach(read)?;
            // A store shorter than the target was replaced, and a slice that
            // read nothing met a record that is not whole yet.
            if read >= target || end < target || last == Some(read) {
                return Ok(());
            }
            last = Some(read);
        }
    }

    fn walk(&self, progress: &Progress<Part>) -> Result<Value> {
        let (rows, index) = self.requests.with(|index| index.export_rows(&self.query))?;
        progress.start(Part::Requests, rows.len() as u64);
        self.maps.parts.begin();
        let epoch = index["epoch"].as_str().unwrap_or("").to_owned();
        let mut map = backend_map::Map::default();
        let mut drops = HashMap::new();
        let mut parts = rows.chunk_by(|a, b| a / PART_ROWS == b / PART_ROWS);
        loop {
            // Requests that run beside each other are looked for together.
            let (mut together, mut count) = (Vec::new(), 0);
            while count < WALK
                && let Some(rows) = parts.next()
            {
                count += rows.len();
                together.push(rows);
            }
            if together.is_empty() {
                break;
            }
            self.rows(&together, &epoch, &mut drops, &mut map, progress)?;
        }
        // Scripts are kept as source artifacts rather than response bodies;
        // each distinct one on a mapped host is read whole and verified once.
        progress.start(Part::Scripts, 0);
        let hosts = map.hosts();
        let mut seen = BTreeSet::new();
        // The whole manifest, without the bounded scan's deadline, so a long
        // session's scripts are all read.
        let (manifest, _) = evidence::manifest_from(&self.options.artifacts, 0)?;
        let from_shields = backend_map::shields_texts(&manifest);
        let scripts: Vec<Value> = manifest
            .into_iter()
            .filter(|artifact| artifact["kind"] == "javascript")
            .collect();
        progress.start(Part::Scripts, scripts.len() as u64);
        for artifact in scripts {
            progress.advance()?;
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
            map.append(&self.script(&artifact));
        }
        Ok(map.document(index))
    }

    /// Adds what the rows of these parts say. A row is the same as long as its
    /// document is: every record of its request moves the end of its bytes.
    fn rows(
        &self,
        parts: &[&[i64]],
        epoch: &str,
        drops: &mut HashMap<String, request_headers::Drops>,
        map: &mut backend_map::Map,
        progress: &Progress<Part>,
    ) -> Result<()> {
        let mut found = Vec::with_capacity(parts.len());
        let numbered = request_har::Rows {
            requests: &self.requests,
            epoch,
        };
        for rows in parts {
            let documents = numbered.documents(rows)?;
            let bytes: Vec<Vec<u8>> = documents
                .iter()
                .map(serde_json::to_vec)
                .collect::<std::result::Result<_, _>>()?;
            let of = std::iter::once(epoch.as_bytes()).chain(bytes.iter().map(Vec::as_slice));
            let key = backend_map::part_key("rows", of);
            found.push((key, documents, self.maps.parts.kept(&key)));
        }
        let new = found.iter().filter(|(_, _, kept)| kept.is_none());
        let new = request_har::requests_of(new.flat_map(|(_, documents, _)| documents))?;
        let mut places = event_query::Places::of(new.iter().copied());
        places.walk(&self.options.store, new, || progress.wanted())?;
        // Cookie names need the cookie headers themselves; backend_map drops
        // every credential value before a rule reads the entry and never
        // returns one.
        let export = request_har::Export {
            requests: &self.requests,
            gaps: &self.gaps,
            store: &self.options.store,
            artifacts: &self.options.artifacts,
            credentials: request_headers::Credentials::Returned,
            page: None,
            source_bodies: false,
            messages: false,
        };
        for (key, documents, kept) in found {
            if let Some(part) = kept {
                map.append(&part);
                for _ in documents {
                    progress.advance()?;
                }
                continue;
            }
            let (mut part, mut done) = (backend_map::Map::default(), true);
            request_har::visit_rows(&documents, &places, drops, &export, |row, entries| {
                part.add_row(row, entries);
                done &= !entries.iter().any(request_har::waits_for_artifact);
                progress.advance()
            })?;
            map.append(&self.maps.parts.keep(key, part, done));
        }
        Ok(())
    }

    /// What one script says.
    fn script(&self, artifact: &Value) -> Arc<backend_map::Map> {
        let of = ["artifact_id", "sha256", "url"]
            .map(|field| artifact[field].as_str().unwrap_or("").as_bytes());
        let key = backend_map::part_key("script", of);
        if let Some(part) = self.maps.parts.kept(&key) {
            return part;
        }
        let mut part = backend_map::Map::default();
        let text = evidence::read(&self.options.artifacts, artifact)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok());
        match &text {
            Some(text) => part.add_script(artifact, text),
            None => part.script_unreadable(),
        }
        self.maps.parts.keep(key, part, text.is_some())
    }

    /// The whole map of the store as it ends now, however long that takes.
    fn build(&self, progress: &Progress<Part>) -> Outcome {
        let (seen_ms, stores) = (now_ms(), self.stores());
        self.read_index(progress)?;
        let index = self.requests.with(|index| index.progress_marker());
        let tag = self.tag(&stores, &index);
        let map = result_cache::kept(&self.maps.kept, tag.clone(), KEPT, || self.walk(progress))?;
        Ok(Built {
            tag,
            stores,
            seen_ms,
            map,
        })
    }
}

/// Stops a map when the request that alone waits for it goes away.
struct StopOnDrop(Arc<Progress<Part>>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// What a request that bounds its wait found.
enum Found {
    Ready {
        built: Built,
        /// The stores have changed since this map was made of them.
        store_changed: bool,
    },
    Running(Value),
}

impl App {
    pub(super) async fn backend_map_route(
        &self,
        q: Query,
        raw_query: &str,
        headers: &HeaderMap,
    ) -> Result<Response> {
        let job = Arc::new(Job {
            query: request_index::RequestQuery::parse_export(&q, raw_query, &["wait_ms"])?,
            selection: raw_query
                .split('&')
                .filter(|part| !part.starts_with("wait_ms="))
                .collect::<Vec<_>>()
                .join("&"),
            options: self.options.clone(),
            requests: self.requests.clone(),
            gaps: self.gaps.clone(),
            maps: self.backend_maps(),
        });
        if q.one("wait_ms")?.is_none() {
            let tag = job.tag(&job.stores(), &self.request_progress().await?);
            if matches_etag(headers, Some(&tag)) {
                return Ok(not_modified(&tag));
            }
            let map = self.whole_backend_map(job, tag.clone()).await?;
            return etag_json((*map).clone(), headers, Some(tag));
        }
        let wait = wait_of(&q, 0)?.unwrap_or_default();
        match self.bounded_backend_map(job, wait).await? {
            Found::Ready {
                built,
                store_changed: false,
            } => etag_json((*built.map).clone(), headers, Some(built.tag)),
            Found::Ready { built, .. } => {
                let mut map = (*built.map).clone();
                map["store_changed"] = json!(true);
                map["analyzed_up_to_ms"] = json!(built.seen_ms);
                let tag = format!("{}-changed\"", built.tag.trim_end_matches('"'));
                etag_json(map, headers, Some(tag))
            }
            Found::Running(progress) => Ok((
                StatusCode::ACCEPTED,
                [("cache-control", "no-store")],
                axum::Json(json!({
                    "status": "running",
                    "progress": progress,
                    "next_step": "The backend map is being made. It goes on without this request and is kept: send the same request again to wait for it.",
                })),
            )
                .into_response()),
        }
    }

    pub(super) fn backend_maps(&self) -> BackendMaps {
        let maps = self.backend_maps.lock();
        maps.unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub(super) fn clear_backend_maps(&self) {
        let maps = self.backend_maps.lock();
        *maps.unwrap_or_else(PoisonError::into_inner) = BackendMaps::default();
    }

    /// The map of what the index has read. A reader that goes away stops the
    /// walk and frees the permit; a stopped walk is not kept. A map walks every
    /// selected row, like an export, so it shares the export permits rather
    /// than holding a reader slot.
    async fn whole_backend_map(&self, job: Arc<Job>, tag: String) -> Result<Arc<Value>> {
        if let Some(map) = result_cache::find(&job.maps.kept, &tag) {
            return Ok(map);
        }
        let permit = self.export_place_now()?;
        let progress = Arc::new(Progress::default());
        let _stop = StopOnDrop(progress.clone());
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            result_cache::kept(&job.maps.kept, tag, KEPT, || job.walk(&progress))
        })
        .await
        .map_err(|_| Error::new(500, "The backend map stopped"))?
    }

    async fn bounded_backend_map(&self, job: Arc<Job>, wait: Duration) -> Result<Found> {
        let asked = Instant::now();
        let maps = &job.maps;
        let ready = |built: Built, current: bool| Found::Ready {
            store_changed: !current && built.stores != job.stores(),
            built,
        };
        // The turn for a place is kept while other requests start their maps.
        let turn = self.exports.clone().acquire_owned();
        tokio::pin!(turn);
        let mut place = None;
        let mut running = loop {
            let started = maps.started.notified();
            tokio::pin!(started);
            started.as_mut().enable();
            {
                let mut state = maps.state();
                if let Some(outcome) = state.take(&job.selection, &job.stores()) {
                    return Ok(ready(outcome?, false));
                }
                let found = state
                    .running
                    .iter()
                    .find(|run| run.selection == job.selection);
                if let Some(running) = found {
                    break running.clone();
                }
                if let Some(place) = place.take() {
                    let running = Self::start_backend_map(job.clone(), place);
                    state.running.push(running.clone());
                    maps.started.notify_waiters();
                    break running;
                }
            }
            tokio::select! {
                biased;
                permit = &mut turn => place = Some(permit.map_err(|_| places_taken())?),
                () = started => {}
                () = tokio::time::sleep_until(asked + wait) => return Err(places_taken()),
            }
        };
        let ended = running.done.wait_for(Option::is_some);
        let Ok(outcome) = tokio::time::timeout_at(asked + wait, ended).await else {
            let mut progress = running.progress.value();
            progress["elapsed_ms"] = json!(running.started.elapsed().as_millis() as u64);
            return Ok(Found::Running(progress));
        };
        let outcome = outcome
            .map_err(|_| Error::new(500, "The backend map stopped"))?
            .clone()
            .expect("an ended map");
        // Given to this request, so the next one is not owed it.
        maps.state().take(&job.selection, "");
        // One that another request started can have read the stores before this
        // request was sent.
        Ok(ready(outcome?, running.started >= asked))
    }

    /// Starts a map no request can stop.
    fn start_backend_map(job: Arc<Job>, permit: OwnedSemaphorePermit) -> Running {
        let progress = Arc::new(Progress::default());
        let (sender, done) = watch::channel(None);
        let running = Running {
            selection: job.selection.clone(),
            started: Instant::now(),
            progress: progress.clone(),
            done,
        };
        let (maps, selection) = (job.maps.clone(), job.selection.clone());
        tokio::spawn(async move {
            let outcome = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                job.build(&progress)
            })
            .await
            .unwrap_or_else(|_| Err(Error::new(500, "The backend map stopped")));
            maps.state().end(selection, outcome.clone());
            sender.send_replace(Some(outcome));
        });
        running
    }
}
