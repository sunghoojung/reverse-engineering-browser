//! Recording stream routes: the streams of a session with their verdicts, one
//! function's counts, the steps of an execution from any place, every run of
//! one site, the places that chose between many handlers, and where an event
//! stands in the flow.
//!
//! The recording is read where the session keeps it, beside the event store.
//! Only `recording_source_route` returns source text, and no result carries
//! bytecode, module bytes or values: functions are named by module hash and
//! function index, or by function number and source range, so they join with
//! `get_artifacts` (`sha256`), the Wasm tools and the source tools, which keep
//! those behind the content permission. A request answers from what is indexed
//! and says how much that is, while one background worker goes on; one with
//! `wait_ms` waits for that worker first.
//!
//! With `replay`, a route reads what a replay of the recording wrote in place of
//! the recording, and its answer carries `replay`, which says so.

mod parameters;
mod replay;
mod values;

use super::{App, Query};
use crate::{
    artifact_lookup::{self, Content},
    error::{Code, Error, Result},
    recording_stream::{
        dispatch::{Dispatcher, From, MAX_CHOICES, PageCursor, Sequence},
        error::{Reason, StreamError},
        query::{FnDesc, MAX_PAGE, NOT_RUN},
        reader::{Place, Progress, StreamReader},
        replays,
        script_text::SourceRange,
        service::{Listing, Service},
        source_read,
        steps::{Cursor, Detail, Item},
        walk::FuncKey,
    },
};
use hex::FromHex;
pub(super) use parameters::wait_of;
use parameters::{
    budget_of, optional_kind, optional_step, optional_u32, parse_function_cursor, required_function,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

const WAIT_POLL: Duration = Duration::from_millis(100);

/// How long a walk may take when the request does not say.
const DEFAULT_BUDGET_MS: u64 = 2_000;
pub(super) const MAX_BUDGET_MS: u64 = 10_000;
const EDGE_LIMIT: usize = 64;
/// Candidates one answer lists: each holds up to 128 handlers.
const MAX_DISPATCHERS: usize = 20;

/// A failure of the reader as the answer to a request. Damage in the recording
/// is the stored evidence's, not the request's, so it is not a 400.
fn failure(error: StreamError) -> Error {
    let (status, code) = match error.reason {
        Reason::Undefined => (404, Code::InvalidRequest),
        Reason::Io => (500, Code::ApplicationFailed),
        Reason::Index => (500, Code::IndexUnavailable),
        Reason::Limit => (422, Code::ResourceLimit),
        Reason::Changed | Reason::StepsNotRecorded => (409, Code::StateConflict),
        _ => (422, Code::ProtocolError),
    };
    // What the caller named is not there: the message says it, and the
    // reader's own word for it would only puzzle.
    let message = match error.reason {
        Reason::Undefined => error.message.clone(),
        _ => error.to_string(),
    };
    Error::new(status, message).with_code(code)
}

/// Where the stored artifacts of a session are, to name the one of a script.
struct Artifacts {
    recordings: Arc<Service>,
    folder: PathBuf,
    root: PathBuf,
}

impl Artifacts {
    /// Sets the stored artifact of each script a source range names, when the
    /// session holds one, or says why the manifest could not be asked.
    fn name(&self, ranges: Vec<&mut Option<SourceRange>>) -> Option<String> {
        let mut wanted: Vec<[u8; 32]> = ranges
            .iter()
            .filter_map(|r| <[u8; 32]>::from_hex(&r.as_ref()?.sha256).ok())
            .collect();
        wanted.sort_unstable();
        wanted.dedup();
        if wanted.is_empty() {
            return None;
        }
        let found = (|| -> Result<HashMap<String, String>> {
            let Some(session) = self
                .recordings
                .recording(&self.folder)
                .map_err(failure)?
                .and_then(|r| r.manifest)
                .and_then(|m| m.session_id.parse().ok())
            else {
                return Ok(HashMap::new());
            };
            let digests = artifact_lookup::by_digest(
                &self.root,
                session,
                Content::Source,
                &wanted,
                Instant::now() + artifact_lookup::LOOKUP_DEADLINE,
            )?;
            Ok(digests
                .found
                .into_iter()
                .filter_map(|(sha, record)| {
                    Some((
                        hex::encode(sha),
                        record["artifact_id"].as_str()?.to_string(),
                    ))
                })
                .collect())
        })();
        match found {
            Ok(found) => {
                for range in ranges.into_iter().flatten() {
                    range.artifact_id = found.get(&range.sha256).cloned();
                }
                None
            }
            Err(error) => Some(error.to_string()),
        }
    }
}

/// A stream to read, and what a request spent waiting for its index.
struct Waited {
    stream: u64,
    reader: Arc<StreamReader>,
    wait: Option<Duration>,
    began: Instant,
    /// Held until the answer is made, so that at most eight reads wait.
    _slot: Option<tokio::sync::OwnedSemaphorePermit>,
}

impl App {
    fn stored_artifacts(&self) -> Result<Artifacts> {
        Ok(Artifacts {
            recordings: self.recordings.clone(),
            folder: self.session_folder()?,
            root: self.options.artifacts.clone(),
        })
    }

    /// The session folder the recording sits in: the event store's own.
    pub(super) fn session_folder(&self) -> Result<PathBuf> {
        self.options
            .store
            .parent()
            .map(PathBuf::from)
            .ok_or_else(|| Error::new(404, "This backend has no session folder"))
    }

    /// The reader of the stream a request about steps names. A light stream is
    /// refused: every route that comes through here reads steps.
    async fn recording_reader(&self, q: &Query) -> Result<(u64, Arc<StreamReader>)> {
        let stream = q.number("stream", None, 64, false)?;
        let (folder, service) = (self.recording_folder(q).await?, self.recordings.clone());
        let session = self.session_folder()?;
        let replay = replay::number_of(q)?;
        let whose = if replay.is_some() {
            "This replay"
        } else {
            "This session"
        };
        let reader = self
            .blocking(move || {
                let recording = service.recording(&folder).map_err(failure)?;
                let Some(recording) = recording else {
                    return Err(Error::new(404, format!("{whose} has no recording")));
                };
                if !recording.stream_numbers().contains(&stream) {
                    // A recording that cannot be read is damage, not a wrong
                    // stream number.
                    return Err(match &recording.manifest_error {
                        Some(why) => failure(StreamError::new(
                            Reason::Container,
                            format!("the recording cannot be read: {why}"),
                        )),
                        None => Error::new(
                            404,
                            match replay {
                                None => format!("The recording has no stream {stream}"),
                                Some(number) => replay::other_stream(&session, number, stream)?,
                            },
                        ),
                    });
                }
                let reader = service.reader(&folder, stream).map_err(failure)?;
                reader.recheck(&recording).map_err(failure)?;
                service.ask(&reader);
                reader.expect_steps().map_err(failure)?;
                Ok(reader)
            })
            .await?;
        Ok((stream, reader))
    }

    pub(super) async fn recording_streams_route(&self, q: Query) -> Result<Value> {
        q.only(&["wait_ms", "replay"], &[])?;
        let wait = wait_of(&q, 0)?;
        let began = Instant::now();
        let mut slot = None;
        let folder = self.recording_folder(&q).await?;
        let listed = loop {
            let (folder, service) = (folder.clone(), self.recordings.clone());
            let listed = self
                .blocking(move || service.list(&folder).map_err(failure))
                .await?;
            let behind = listed.as_ref().is_some_and(|l| {
                l.streams
                    .iter()
                    .any(|s| s.progress.as_ref().is_some_and(|p| !p.complete))
            });
            if !behind || wait.is_none_or(|w| began.elapsed() >= w) {
                break listed;
            }
            self.keep_waiting(&mut slot).await?;
        };
        let mut answer = match listed {
            None => json!({"schema": "recording-streams-v1", "recorded": false, "streams": []}),
            Some(listing) => {
                let mut answer = json!({
                    "schema": "recording-streams-v1", "recorded": true,
                    "recording": listing.recording, "streams": listing.streams,
                    "index": index_summary(&listing),
                });
                wait_note(&mut answer, wait, began);
                answer
            }
        };
        // Those of the session: a replay has none of its own.
        if q.one("replay")?.is_none() {
            let replays = self
                .blocking(move || replays::list(&folder).map_err(failure))
                .await?;
            answer["replays"] = json!(replays);
        }
        Ok(answer)
    }

    /// One more pause of a read that waits for an index. The first takes the
    /// slot it shares with the event waits: an index that is there needs none.
    pub(super) async fn keep_waiting(
        &self,
        slot: &mut Option<tokio::sync::OwnedSemaphorePermit>,
    ) -> Result<()> {
        if slot.is_none() {
            *slot = Some(self.waiting_slot()?);
        }
        tokio::time::sleep(WAIT_POLL).await;
        Ok(())
    }

    /// The reader a request names, after `wait_ms` was spent on its index: until
    /// it covers every word the stream holds, or the time has gone by.
    async fn waited_reader(&self, q: &Query) -> Result<Waited> {
        let wait = wait_of(q, 0)?;
        let began = Instant::now();
        let mut slot = None;
        let (stream, reader) = self.recording_reader(q).await?;
        while let Some(wait) = wait {
            let asked = reader.clone();
            let progress = self
                .blocking(move || asked.progress().map_err(failure))
                .await?;
            if progress.complete || began.elapsed() >= wait {
                break;
            }
            self.recordings.ask(&reader);
            self.keep_waiting(&mut slot).await?;
        }
        Ok(Waited {
            stream,
            reader,
            wait,
            began,
            _slot: slot,
        })
    }

    pub(super) async fn recording_functions_route(&self, q: Query) -> Result<Value> {
        q.only(
            &[
                "stream", "kind", "id", "function", "cursor", "limit", "wait_ms",
            ],
            &["replay"],
        )?;
        let kind = optional_kind(&q)?;
        let id = optional_u32(&q, "id")?;
        // A JavaScript function has none, and 0 says nothing more.
        let function = optional_u32(&q, "function")?.filter(|f| *f != 0 || kind != Some(false));
        let limit = q.limit(100, MAX_PAGE)?;
        if function.is_some() && (kind != Some(true) || id.is_none()) {
            return Err(Error::bad(
                "function is a Wasm function index and needs kind=wasm and id",
            ));
        }
        // A Wasm function is named by module and index, a JavaScript function
        // by its number: either one asks for that function's summary.
        let one = match (kind, id, function) {
            (Some(true), Some(id), Some(func)) => Some(FuncKey {
                wasm: true,
                id,
                func,
            }),
            (Some(false), Some(id), None) => Some(FuncKey {
                wasm: false,
                id,
                func: 0,
            }),
            _ => None,
        };
        let artifacts = self.stored_artifacts()?;
        let after = q.one("cursor")?.map(parse_function_cursor).transpose()?;
        if one.is_some() && after.is_some() {
            return Err(Error::bad("A function summary takes no cursor"));
        }
        let asked = self.waited_reader(&q).await?;
        let (stream, reader) = (asked.stream, asked.reader.clone());
        if let Some(key) = one {
            let mut answer = self
                .blocking(move || {
                    // Asked first: what is missing after that can only be late.
                    let settled = reader.indexed().map_err(failure)?.settled();
                    let summary = reader.function_summary(key, EDGE_LIMIT).map_err(failure)?;
                    let not_yet = summary.is_none();
                    let (summary, lookup) = match summary {
                        Some(summary) => {
                            let mut summaries = [json!(summary)];
                            let lookup = add_source_ranges(&reader, &artifacts, &mut summaries)?;
                            let [summary] = summaries;
                            (summary, lookup)
                        }
                        None if settled => return Err(Error::new(404, NOT_RUN)),
                        None => (json!(reader.no_summary_yet(key).map_err(failure)?), None),
                    };
                    let progress = reader.progress().map_err(failure)?;
                    let mut answer = json!({
                        "schema": "recording-function-summary-v1",
                        "stream": stream,
                        "summary": summary,
                        "index": progress,
                    });
                    if let Some(error) = lookup {
                        answer["artifact_lookup_error"] = json!(error);
                    }
                    note_partial(&mut answer, &progress, not_yet.then_some("function"));
                    Ok(answer)
                })
                .await?;
            note_wait(&mut answer, &asked);
            return Ok(answer);
        }
        let mut answer = self
            .blocking(move || {
                let mut found = reader
                    .functions(kind, id, after, limit + 1)
                    .map_err(failure)?;
                let more = found.len() > limit;
                found.truncate(limit);
                let next = more
                    .then(|| found.last())
                    .flatten()
                    .map(|(function, _, _)| {
                        format!(
                            "{}:{}:{}",
                            if function.kind == "wasm" { 1 } else { 0 },
                            function.id,
                            function.function.unwrap_or(0)
                        )
                    });
                let mut functions: Vec<Value> = found
                .into_iter()
                .map(|(function, entered, steps)| {
                    json!({"function": function, "entered": entered, "steps": steps})
                })
                .collect();
                let lookup = add_source_ranges(&reader, &artifacts, &mut functions)?;
                let progress = reader.progress().map_err(failure)?;
                let mut answer = json!({
                    "schema": "recording-functions-v1",
                    "stream": stream,
                    "functions": functions,
                    "next_cursor": next,
                    "index": progress,
                });
                if let Some(error) = lookup {
                    answer["artifact_lookup_error"] = json!(error);
                }
                note_partial(&mut answer, &progress, None);
                Ok(answer)
            })
            .await?;
        note_wait(&mut answer, &asked);
        Ok(answer)
    }

    pub(super) async fn recording_steps_route(&self, q: Query) -> Result<Value> {
        q.only(
            &[
                "stream",
                "detail",
                "from_step",
                "from_word",
                "skip",
                "before_step",
                "before_skip",
                "limit",
                "budget_ms",
            ],
            &["replay"],
        )?;
        let (stream, reader) = self.recording_reader(&q).await?;
        let detail = match q.one("detail")? {
            None => Detail::Call,
            Some(text) => Detail::parse(text)
                .ok_or_else(|| Error::bad("detail must be call, branch or instruction"))?,
        };
        let limit = q.limit(100, MAX_PAGE)?;
        let budget = budget_of(&q)?;
        let backward = q.one("before_step")?.is_some();
        if backward && (q.any(&["from_step", "from_word", "skip"])) {
            return Err(Error::bad(
                "A backward read takes before_step and before_skip, not from_step, from_word or skip",
            ));
        }
        if !backward && q.one("before_skip")?.is_some() {
            return Err(Error::bad("before_skip needs before_step"));
        }
        if q.one("from_step")?.is_some() && q.one("from_word")?.is_some() {
            return Err(Error::bad("Specify from_step or from_word, not both"));
        }
        let place = if q.one("from_word")?.is_some() {
            Place::Word(q.number("from_word", None, 64, false)?)
        } else {
            Place::Step(q.number("from_step", Some("0"), 64, false)?)
        };
        let skip = q.number("skip", Some("0"), 32, false)? as usize;
        let before = Cursor {
            step: q.number("before_step", Some("0"), 64, false)?,
            skip: q.number("before_skip", Some("0"), 32, false)? as usize,
        };
        self.blocking(move || {
            let page = if backward {
                reader.steps_before(before, detail, limit, budget)
            } else {
                reader.steps(place, skip, detail, limit, budget)
            }
            .map_err(failure)?;
            let names = function_names(&reader, &page.items)?;
            Ok(json!({
                "schema": "recording-steps-v1",
                "stream": stream,
                "detail": match detail {
                    Detail::Call => "call",
                    Detail::Branch => "branch",
                    Detail::Instruction => "instruction",
                },
                "items": page.items,
                "function_names": names,
                "next": page.next,
                "previous": page.previous,
                "at_end": page.at_end,
                "budget_exhausted": page.budget_exhausted,
                "index": reader.progress().map_err(failure)?,
            }))
        })
        .await
    }

    pub(super) async fn recording_site_route(&self, q: Query) -> Result<Value> {
        q.only(
            &[
                "stream",
                "kind",
                "id",
                "function",
                "offset",
                "after_step",
                "limit",
                "budget_ms",
                "wait_ms",
            ],
            &["replay"],
        )?;
        let key = required_function(&q)?;
        let offset = q.number("offset", None, 32, false)? as u32;
        let after = optional_step(&q)?;
        let limit = q.limit(100, MAX_PAGE)?;
        let budget = budget_of(&q)?;
        let asked = self.waited_reader(&q).await?;
        let (stream, reader) = (asked.stream, asked.reader.clone());
        let mut answer = self
            .blocking(move || {
                let page = reader
                    .site(key, offset, after, limit, budget)
                    .map_err(failure)?;
                let mut answer = json!({
                    "schema": "recording-site-v1",
                    "stream": stream,
                    "site": page,
                    "index": page.progress,
                });
                note_partial(
                    &mut answer,
                    &page.progress,
                    page.not_yet.then_some("function"),
                );
                Ok(answer)
            })
            .await?;
        note_wait(&mut answer, &asked);
        Ok(answer)
    }

    /// Without `offset`, the places that chose between many handlers, the
    /// likeliest dispatcher first; with one, what that place chose each time.
    pub(super) async fn recording_dispatchers_route(&self, q: Query) -> Result<Value> {
        q.only(
            &[
                "stream",
                "kind",
                "id",
                "function",
                "offset",
                "after_step",
                "cursor",
                "limit",
                "budget_ms",
                "format",
                "wait_ms",
            ],
            &["replay"],
        )?;
        let compact = match q.one("format")? {
            None | Some("full") => false,
            Some("compact") => true,
            Some(_) => return Err(Error::bad("format must be full or compact")),
        };
        let asked = self.waited_reader(&q).await?;
        let (stream, reader) = (asked.stream, asked.reader.clone());
        if q.one("offset")?.is_none() {
            if compact || q.any(&["kind", "id", "function", "after_step", "cursor"]) {
                return Err(Error::bad(
                    "kind, id, function, after_step, cursor and format=compact need offset: they name one dispatcher",
                ));
            }
            let limit = q.limit(5, MAX_DISPATCHERS)?;
            let budget = budget_of(&q)?;
            let artifacts = self.stored_artifacts()?;
            let replay = replay::number_of(&q)?;
            let mut answer = self
                .blocking(move || {
                    let mut ranking = reader.dispatchers(limit, budget).map_err(failure)?;
                    let ranges = ranking
                        .dispatchers
                        .iter_mut()
                        .flat_map(|d| {
                            std::iter::once(&mut d.source_range)
                                .chain(d.handlers.iter_mut().map(|h| &mut h.source_range))
                        })
                        .collect();
                    let lookup = artifacts.name(ranges);
                    let rows = ranking
                        .dispatchers
                        .iter()
                        .map(|d| dispatcher_row(stream, replay, d))
                        .collect::<Result<Vec<_>>>()?;
                    let mut answer = json!({
                        "schema": "recording-dispatchers-v1",
                        "stream": stream,
                        "dispatchers": rows,
                        "candidate_functions": ranking.candidate_functions,
                        "examined_functions": ranking.examined_functions,
                        "budget_exhausted": ranking.budget_exhausted,
                        "complete": ranking.complete,
                        "index": ranking.progress,
                    });
                    if let Some(error) = lookup {
                        answer["artifact_lookup_error"] = json!(error);
                    }
                    if let Some(apart) = apart_note(&ranking.apart) {
                        answer["incomplete"] = json!(apart);
                    }
                    note_partial(&mut answer, &ranking.progress, None);
                    Ok(answer)
                })
                .await?;
            note_wait(&mut answer, &asked);
            return Ok(answer);
        }
        let key = required_function(&q)?;
        let offset = q.number("offset", None, 32, false)? as u32;
        let from = match (optional_step(&q)?, q.one("cursor")?) {
            (None, None) => From::Start,
            (Some(step), None) => From::Step(step),
            (None, Some(text)) => From::Page(
                PageCursor::parse(text)
                    .ok_or_else(|| Error::bad("cursor must be the next_cursor of a page"))?,
            ),
            (Some(_), Some(_)) => {
                return Err(Error::bad("Specify after_step or cursor, not both"));
            }
        };
        let limit = if compact {
            q.limit(MAX_PAGE, MAX_CHOICES)?
        } else {
            q.limit(100, MAX_PAGE)?
        };
        let budget = budget_of(&q)?;
        let mut answer = self
            .blocking(move || {
                let sequence = reader
                    .dispatch_sequence(key, offset, from, limit, budget)
                    .map_err(failure)?;
                let returned = sequence.choices.len();
                let mut answer = json!({
                    "schema": "recording-dispatch-sequence-v1",
                    "stream": stream,
                    "returned": returned,
                    "total_choices": sequence.total_choices,
                    "budget_exhausted": sequence.budget_exhausted,
                    "sequence": if compact { compact_sequence(&sequence) } else { json!(sequence) },
                    "index": sequence.progress,
                });
                if sequence.apart {
                    answer["incomplete"] = json!(PART);
                }
                let not_yet = sequence.form.is_none();
                if !sequence.exhausted && !not_yet {
                    answer["more"] = json!(rest_of_sequence(&sequence, compact, limit, budget));
                }
                note_partial(
                    &mut answer,
                    &sequence.progress,
                    not_yet.then_some("function"),
                );
                Ok(answer)
            })
            .await?;
        note_wait(&mut answer, &asked);
        Ok(answer)
    }

    /// The source text of one recorded JavaScript function, or of every
    /// handler of one dispatcher, in pages. Captured content.
    pub(super) async fn recording_source_route(&self, q: Query) -> Result<Value> {
        q.only(
            &[
                "stream", "kind", "id", "offset", "cursor", "limit", "wait_ms",
            ],
            &["replay"],
        )?;
        if optional_kind(&q)? == Some(true) {
            return Err(Error::bad(
                "A Wasm function has no source text: read it with get_wasm_pseudocode or inspect_wasm",
            ));
        }
        let key = required_function(&q)?;
        let offset = optional_u32(&q, "offset")?;
        let cursor = q
            .one("cursor")?
            .map(|text| {
                source_read::parse_cursor(text)
                    .ok_or_else(|| Error::bad("cursor must be the next_cursor of a page"))
            })
            .transpose()?;
        let limit = q.limit(source_read::DEFAULT_TEXT, source_read::MAX_TEXT)?;
        let artifacts = self.stored_artifacts()?;
        let asked = self.waited_reader(&q).await?;
        let (stream, reader) = (asked.stream, asked.reader.clone());
        let mut answer = self.blocking(move || {
            let mut page = reader
                .source_page(key, offset, cursor, limit)
                .map_err(failure)?;
            let ranges = page
                .functions
                .iter_mut()
                .map(|f| &mut f.source_range)
                .collect();
            let lookup = artifacts.name(ranges);
            let mut answer = json!({
                "schema": "recording-function-source-v1",
                "stream": stream,
                "functions": page.functions,
                "total_functions": page.total_functions,
                "next_cursor": page.next_cursor,
                "index": page.progress,
            });
            if page.wasm_handlers > 0 {
                answer["not_javascript"] = json!(format!(
                    "{} handlers are Wasm functions and have no source text: read them with get_wasm_pseudocode",
                    page.wasm_handlers
                ));
            }
            if let Some(error) = lookup {
                answer["artifact_lookup_error"] = json!(error);
            }
            note_partial(&mut answer, &page.progress, page.not_yet.then_some("function"));
            Ok(answer)
        })
        .await?;
        note_wait(&mut answer, &asked);
        Ok(answer)
    }

    pub(super) async fn recording_locate_route(&self, q: Query) -> Result<Value> {
        q.only(&["stream", "process_id", "sequence", "wait_ms"], &[])?;
        let process = q.number("process_id", None, 32, false)? as u32;
        let sequence = q.number("sequence", None, 64, false)?;
        let asked = self.waited_reader(&q).await?;
        let (stream, reader) = (asked.stream, asked.reader.clone());
        let mut answer = self
            .blocking(move || {
                // Asked first: what is missing after that can only be late.
                let settled = reader.indexed().map_err(failure)?.settled();
                let located = reader.locate(process, sequence).map_err(failure)?;
                if located.is_none() && settled {
                    return Err(Error::new(404, "No copy of that event is in this stream"));
                }
                let progress = reader.progress().map_err(failure)?;
                let mut answer = json!({
                    "schema": "recording-locate-v1",
                    "stream": stream,
                    "located": located,
                    "index": progress,
                });
                if located.is_none() {
                    note_partial(&mut answer, &progress, Some("event"));
                }
                Ok(answer)
            })
            .await?;
        note_wait(&mut answer, &asked);
        Ok(answer)
    }
}

/// Gives each row about a JavaScript function its `source_range`, or
/// `source_unavailable`, and returns why the artifact manifest could not be
/// asked, if it could not.
fn add_source_ranges(
    reader: &StreamReader,
    artifacts: &Artifacts,
    rows: &mut [Value],
) -> Result<Option<String>> {
    let number = |row: &Value| {
        (row["function"]["kind"] == "js")
            .then(|| row["function"]["id"].as_u64())
            .flatten()
            .and_then(|id| u32::try_from(id).ok())
    };
    let found = reader
        .source_ranges(rows.iter().filter_map(number))
        .map_err(failure)?;
    let mut ranges: HashMap<u32, Option<SourceRange>> = HashMap::new();
    let mut unavailable: HashMap<u32, &'static str> = HashMap::new();
    for (id, range) in found {
        match range {
            Ok(range) => drop(ranges.insert(id, Some(range))),
            Err(why) => drop(unavailable.insert(id, why)),
        }
    }
    let lookup = artifacts.name(ranges.values_mut().collect());
    for row in rows {
        let Some(id) = number(row) else { continue };
        if let Some(range) = ranges.get(&id) {
            row["source_range"] = json!(range);
        } else if let Some(why) = unavailable.get(&id) {
            row["source_unavailable"] = json!(why);
        }
    }
    Ok(lookup)
}

/// The name of each JavaScript function of a page of steps that the source
/// gives one, by `js:<function number>`: a step names a function by number,
/// and a page repeats few of them many times.
fn function_names(reader: &StreamReader, items: &[Item]) -> Result<BTreeMap<String, String>> {
    let numbers = items
        .iter()
        .flat_map(|item| std::iter::once(&item.function).chain(&item.callee))
        .filter(|function| function.kind == "js")
        .map(|function| function.id);
    Ok(reader
        .source_ranges(numbers)
        .map_err(failure)?
        .into_iter()
        .filter_map(|(id, range)| Some((format!("js:{id}"), range.ok()?.name?)))
        .collect())
}

/// A ranked dispatcher with the parameters of the calls that read it, from the
/// same replay when it was read from one.
fn dispatcher_row(stream: u64, replay: Option<u64>, dispatcher: &Dispatcher) -> Result<Value> {
    let function = &dispatcher.function;
    let mut call = json!({
        "stream": stream.to_string(),
        "kind": function.kind,
        "id": function.id.to_string(),
        "offset": dispatcher.offset.to_string(),
    });
    if let Some(number) = replay {
        call["replay"] = json!(number.to_string());
    }
    let mut row = json!(dispatcher);
    if let Some(index) = function.function {
        call["function"] = json!(index.to_string());
    } else {
        row["source_call"] = json!({"tool": "get_recording_function_source", "arguments": call});
    }
    row["sequence_call"] = json!({"tool": "get_recording_dispatchers", "arguments": call});
    if dispatcher.apart {
        row["incomplete"] = json!(PART);
    }
    Ok(row)
}

/// How to get the rest of a sequence, by what ended the page: a larger limit
/// does nothing for a page that ran out of time.
pub(super) fn rest_of_sequence(
    sequence: &Sequence,
    compact: bool,
    limit: usize,
    budget: Duration,
) -> String {
    let larger = if sequence.budget_exhausted {
        let ms = budget.as_millis() as u64;
        let or = if ms < MAX_BUDGET_MS {
            format!(", or budget_ms up to {MAX_BUDGET_MS}")
        } else {
            String::new()
        };
        format!("{or} (the page ended at budget_ms={ms}, not at its limit)")
    } else if !compact {
        format!(", or format=compact with limit up to {MAX_CHOICES}")
    } else if limit < MAX_CHOICES {
        format!(", or limit up to {MAX_CHOICES}")
    } else {
        String::new()
    };
    format!(
        "{} of {} choices on this page: pass cursor=sequence.next_cursor{larger}",
        sequence.choices.len(),
        sequence.total_choices
    )
}

/// A page of choices as columns, so that thousands fit in one answer.
fn compact_sequence(sequence: &Sequence) -> Value {
    let mut names: Vec<&str> = Vec::new();
    let mut indexes: HashMap<&str, usize> = HashMap::new();
    let choices: Vec<i64> = sequence
        .choices
        .iter()
        .map(|choice| match &choice.handler {
            None => -1,
            Some(name) => *indexes.entry(name).or_insert_with(|| {
                names.push(name);
                names.len() - 1
            }) as i64,
        })
        .collect();
    let mut previous = 0;
    let steps: Vec<u64> = sequence
        .choices
        .iter()
        .map(|choice| {
            let delta = choice.step - previous;
            previous = choice.step;
            delta
        })
        .collect();
    let first = sequence.choices.first().map(|c| c.depth);
    let depth = if sequence.choices.iter().all(|c| Some(c.depth) == first) {
        json!(first)
    } else {
        json!(sequence.choices.iter().map(|c| c.depth).collect::<Vec<_>>())
    };
    json!({
        "function": sequence.function,
        "offset": sequence.offset,
        "form": sequence.form,
        "handlers": names,
        "choices": choices,
        "step_deltas": steps,
        "depth": depth,
        "next_cursor": sequence.next_cursor,
        "exhausted": sequence.exhausted,
        "index_complete": sequence.index_complete,
    })
}

fn percent(indexed: u64, words: u64) -> u64 {
    if words == 0 {
        100
    } else {
        (u128::from(indexed) * 100 / u128::from(words)) as u64
    }
}

/// How far the index is over all streams.
fn index_summary(listing: &Listing) -> Value {
    let progress: Vec<&Progress> = listing
        .streams
        .iter()
        .filter_map(|s| s.progress.as_ref())
        .collect();
    let words: u64 = progress.iter().map(|p| p.words).sum();
    let indexed: u64 = progress.iter().map(|p| p.indexed_words.min(p.words)).sum();
    json!({
        "words": words,
        "indexed_words": indexed,
        "percent": percent(indexed, words),
        "complete": progress.iter().all(|p| p.complete),
    })
}

/// Marks an answer read from part of a stream, as an answer of the request
/// index is marked: `reb-api mcp` repeats the sentence as its own text block.
/// `not_yet` names what was asked about when it is not in that part.
pub(super) fn note_partial(answer: &mut Value, progress: &Progress, not_yet: Option<&str>) {
    let percent = percent(progress.indexed_words, progress.words);
    answer["incomplete"] = json!(match (progress.complete, not_yet) {
        (true, None) => return,
        (false, None) => format!(
            "{percent}% of the stream is indexed: counts and rankings will change. Ask again with wait_ms."
        ),
        (false, Some(what)) => format!(
            "That {what} is not in the {percent}% of the stream that is indexed so far. Ask again with wait_ms."
        ),
        (true, Some(what)) => format!(
            "That {what} is not in the stream yet, and the recording is still being written. Ask again later."
        ),
    });
}

/// What a row and a sequence of one part of such a `switch` say.
const PART: &str = "This is one part of a switch: the way from its other tests to these could not be read from the bytecode. It holds the steps that came to this part and no others. Read get_recording_dispatchers without offset for where the other parts stand.";

/// Each `switch` whose tests are not one place of a ranking: function number
/// and where its parts stand.
fn apart_note(apart: &[(FnDesc, Vec<u32>)]) -> Option<String> {
    const NAMED: usize = 5;
    let named: Vec<String> = apart
        .iter()
        .take(NAMED)
        .map(|(function, offsets)| {
            let offsets: Vec<String> = offsets.iter().map(u32::to_string).collect();
            format!("js:{} at offsets {}", function.id, offsets.join(", "))
        })
        .collect();
    let more = match apart.len() {
        0 => return None,
        n if n > NAMED => format!(" and {} more", n - NAMED),
        _ => String::new(),
    };
    Some(format!(
        "The way from one test of a switch to the next could not be read from the bytecode in {}{more}. Each part counts the steps that came to it, and one that went fewer than 3 ways is not listed.",
        named.join("; ")
    ))
}

/// Adds to the answer's `index` what waiting for it came to.
fn note_wait(answer: &mut Value, asked: &Waited) {
    wait_note(answer, asked.wait, asked.began);
}

fn wait_note(answer: &mut Value, wait: Option<Duration>, began: Instant) {
    if let Some(wait) = wait {
        answer["index"]["wait"] = json!({
            "timed_out": answer["index"]["complete"] != true,
            "timeout_ms": wait.as_millis() as u64,
            "waited_ms": began.elapsed().as_millis() as u64,
        });
    }
}
