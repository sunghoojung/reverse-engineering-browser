//! Recording stream routes: the streams of a session with their verdicts, one
//! function's counts, the steps of an execution from any place, every run of
//! one site, the places that chose between many handlers, and where an event
//! stands in the flow.
//!
//! The recording is read where the session keeps it, beside the event store.
//! A result never carries source, bytecode, module bytes or values: functions
//! are named by module hash and function index, or by function number and
//! source range, so they join with `get_artifacts` (`sha256`), the Wasm tools
//! and the source tools, which keep those behind the content permission. A
//! request never waits for an index: it answers from what is indexed and
//! says how much that is, while one background worker goes on.

use super::{App, Query};
use crate::{
    error::{Code, Error, Result},
    recording_stream::{
        dispatch::{From, PageCursor},
        error::{Reason, StreamError},
        query::{Cursor, Detail, MAX_PAGE},
        reader::{Place, StreamReader},
        walk::FuncKey,
    },
};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc, time::Duration};

/// How long a walk may take when the request does not say.
const DEFAULT_BUDGET_MS: u64 = 2_000;
const MAX_BUDGET_MS: u64 = 10_000;
const EDGE_LIMIT: usize = 64;
/// Candidates one answer lists: each holds up to 128 handlers.
const MAX_DISPATCHERS: usize = 20;

/// A failure of the reader as the answer to a request. Damage in the recording
/// is the stored evidence's, not the request's, so it is not a 400.
fn failure(error: StreamError) -> Error {
    let (status, code) = match error.reason {
        Reason::Undefined => (404, Code::InvalidRequest),
        Reason::Io | Reason::Index => (500, Code::ApplicationFailed),
        Reason::Limit => (422, Code::ResourceLimit),
        Reason::Changed | Reason::StepsNotRecorded => (409, Code::StateConflict),
        _ => (422, Code::ProtocolError),
    };
    Error::new(status, error.to_string()).with_code(code)
}

impl App {
    /// The session folder the recording sits in: the event store's own.
    fn session_folder(&self) -> Result<PathBuf> {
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
        let (folder, service) = (self.session_folder()?, self.recordings.clone());
        let reader = self
            .blocking(move || {
                let recording = service.recording(&folder).map_err(failure)?;
                let Some(recording) = recording else {
                    return Err(Error::new(404, "This session has no recording"));
                };
                if !recording.stream_numbers().contains(&stream) {
                    // A recording that cannot be read is damage, not a wrong
                    // stream number.
                    return Err(match &recording.manifest_error {
                        Some(why) => failure(StreamError::new(
                            Reason::Container,
                            format!("the recording cannot be read: {why}"),
                        )),
                        None => Error::new(404, format!("The recording has no stream {stream}")),
                    });
                }
                let reader = service.reader(&folder, stream).map_err(failure)?;
                reader.recheck(&recording).map_err(failure)?;
                reader.expect_steps().map_err(failure)?;
                Ok(reader)
            })
            .await?;
        Ok((stream, reader))
    }

    pub(super) async fn recording_streams_route(&self, q: Query) -> Result<Value> {
        q.only(&[], &[])?;
        let (folder, service) = (self.session_folder()?, self.recordings.clone());
        let listed = self
            .blocking(move || service.list(&folder).map_err(failure))
            .await?;
        Ok(match listed {
            None => json!({"schema": "recording-streams-v1", "recorded": false, "streams": []}),
            Some(listing) => json!({
                "schema": "recording-streams-v1", "recorded": true,
                "recording": listing.recording, "streams": listing.streams,
            }),
        })
    }

    pub(super) async fn recording_functions_route(&self, q: Query) -> Result<Value> {
        q.only(
            &["stream", "kind", "id", "function", "cursor", "limit"],
            &[],
        )?;
        let (stream, reader) = self.recording_reader(&q).await?;
        let kind = optional_kind(&q)?;
        let id = optional_u32(&q, "id")?;
        let function = optional_u32(&q, "function")?;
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
        if let Some(key) = one {
            if q.one("cursor")?.is_some() {
                return Err(Error::bad("A function summary takes no cursor"));
            }
            return self
                .blocking(move || {
                    let summary = reader.function_summary(key, EDGE_LIMIT).map_err(failure)?;
                    let Some(summary) = summary else {
                        return Err(Error::new(
                            404,
                            "The stream does not show that function running",
                        ));
                    };
                    Ok(json!({
                        "schema": "recording-function-summary-v1",
                        "stream": stream,
                        "summary": summary,
                        "index": reader.progress().map_err(failure)?,
                    }))
                })
                .await;
        }
        let after = q.one("cursor")?.map(parse_function_cursor).transpose()?;
        self.blocking(move || {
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
                        function.function
                    )
                });
            let functions: Vec<Value> = found
                .into_iter()
                .map(|(function, entered, steps)| {
                    json!({"function": function, "entered": entered, "steps": steps})
                })
                .collect();
            Ok(json!({
                "schema": "recording-functions-v1",
                "stream": stream,
                "functions": functions,
                "next_cursor": next,
                "index": reader.progress().map_err(failure)?,
            }))
        })
        .await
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
            &[],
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
            Ok(json!({
                "schema": "recording-steps-v1",
                "stream": stream,
                "detail": match detail {
                    Detail::Call => "call",
                    Detail::Branch => "branch",
                    Detail::Instruction => "instruction",
                },
                "items": page.items,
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
            ],
            &[],
        )?;
        let (stream, reader) = self.recording_reader(&q).await?;
        let key = required_function(&q)?;
        let offset = q.number("offset", None, 32, false)? as u32;
        let after = optional_step(&q)?;
        let limit = q.limit(100, MAX_PAGE)?;
        let budget = budget_of(&q)?;
        self.blocking(move || {
            let page = reader
                .site(key, offset, after, limit, budget)
                .map_err(failure)?;
            Ok(json!({
                "schema": "recording-site-v1",
                "stream": stream,
                "site": page,
                "index": reader.progress().map_err(failure)?,
            }))
        })
        .await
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
            ],
            &[],
        )?;
        let (stream, reader) = self.recording_reader(&q).await?;
        if q.one("offset")?.is_none() {
            if q.any(&["kind", "id", "function", "after_step", "cursor"]) {
                return Err(Error::bad(
                    "kind, id, function, after_step and cursor need offset: they name one dispatcher",
                ));
            }
            let limit = q.limit(5, MAX_DISPATCHERS)?;
            let budget = budget_of(&q)?;
            return self
                .blocking(move || {
                    let ranking = reader.dispatchers(limit, budget).map_err(failure)?;
                    Ok(json!({
                        "schema": "recording-dispatchers-v1",
                        "stream": stream,
                        "dispatchers": ranking.dispatchers,
                        "candidate_functions": ranking.candidate_functions,
                        "examined_functions": ranking.examined_functions,
                        "budget_exhausted": ranking.budget_exhausted,
                        "complete": ranking.complete,
                        "index": ranking.progress,
                    }))
                })
                .await;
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
        let limit = q.limit(100, MAX_PAGE)?;
        let budget = budget_of(&q)?;
        self.blocking(move || {
            let sequence = reader
                .dispatch_sequence(key, offset, from, limit, budget)
                .map_err(failure)?;
            Ok(json!({
                "schema": "recording-dispatch-sequence-v1",
                "stream": stream,
                "sequence": sequence,
                "index": sequence.progress,
            }))
        })
        .await
    }

    pub(super) async fn recording_locate_route(&self, q: Query) -> Result<Value> {
        q.only(&["stream", "process_id", "sequence"], &[])?;
        let (stream, reader) = self.recording_reader(&q).await?;
        let process = q.number("process_id", None, 32, false)? as u32;
        let sequence = q.number("sequence", None, 64, false)?;
        self.blocking(move || {
            let located = reader.locate(process, sequence).map_err(failure)?;
            let Some(located) = located else {
                return Err(Error::new(
                    404,
                    "No copy of that event is in this stream, or the index has not reached it yet",
                ));
            };
            Ok(json!({
                "schema": "recording-locate-v1",
                "stream": stream,
                "located": located,
                "index": reader.progress().map_err(failure)?,
            }))
        })
        .await
    }
}

/// `kind=wasm` is true, `kind=js` is false, absent is none.
fn optional_kind(q: &Query) -> Result<Option<bool>> {
    match q.one("kind")? {
        None => Ok(None),
        Some("wasm") => Ok(Some(true)),
        Some("js") => Ok(Some(false)),
        Some(_) => Err(Error::bad("kind must be wasm or js")),
    }
}

fn optional_u32(q: &Query, key: &str) -> Result<Option<u32>> {
    q.one(key)?
        .map(|_| q.number(key, None, 32, false).map(|n| n as u32))
        .transpose()
}

/// The function a request about one place must name.
fn required_function(q: &Query) -> Result<FuncKey> {
    let wasm = optional_kind(q)?.ok_or_else(|| Error::bad("kind is required: wasm or js"))?;
    let id = q.number("id", None, 32, false)? as u32;
    let func = if wasm {
        q.number("function", None, 32, false)? as u32
    } else {
        if q.one("function")?.is_some() {
            return Err(Error::bad("A JavaScript function has no function index"));
        }
        0
    };
    Ok(FuncKey { wasm, id, func })
}

fn optional_step(q: &Query) -> Result<Option<u64>> {
    q.one("after_step")?
        .map(|_| q.number("after_step", None, 64, false))
        .transpose()
}

fn budget_of(q: &Query) -> Result<Duration> {
    let ms = q.number("budget_ms", Some("2000"), 32, false)?;
    if ms == 0 || ms > MAX_BUDGET_MS {
        return Err(Error::bad(format!(
            "budget_ms must be 1 to {MAX_BUDGET_MS} (default {DEFAULT_BUDGET_MS})"
        )));
    }
    Ok(Duration::from_millis(ms))
}

/// `<1 for Wasm, 0 for JavaScript>:<id>:<function>`, the last function a
/// listing returned.
fn parse_function_cursor(text: &str) -> Result<FuncKey> {
    let invalid = || Error::bad("cursor is not one this API returned");
    let mut parts = text.split(':');
    let (Some(kind), Some(id), Some(func), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(invalid());
    };
    Ok(FuncKey {
        wasm: match kind {
            "0" => false,
            "1" => true,
            _ => return Err(invalid()),
        },
        id: id.parse().map_err(|_| invalid())?,
        func: func.parse().map_err(|_| invalid())?,
    })
}
