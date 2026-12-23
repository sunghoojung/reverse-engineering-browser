//! Wasm module routes: inspection, search, identification, function lists
//! and graphs, the readable view, module diffs, value flow, call sites and
//! offline runs.

use super::{
    App, CancelOnDrop, Query,
    response::{etag_json, tagged_json_read_at},
};
use crate::{
    error::{Error, Result},
    request_har, validation, wasm, wasm_annotations, wasm_diff, wasm_graph, wasm_identification,
    wasm_pseudocode, wasm_value_flow,
};
use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::sync::{Arc, atomic::AtomicBool};

impl App {
    /// The graph documents are built as text so one large function never holds
    /// a parsed JSON tree in this process. A block graph is decoded before its
    /// answer starts, so a malformed body is an ordinary error answer, and is
    /// then streamed: the rows of the largest legal body never sit in memory
    /// whole. A client that goes away stops the decode through the cancel
    /// flag, or the stream at its next piece.
    pub(super) async fn wasm_graph_route(&self, path: &str, raw_query: &str) -> Result<Response> {
        let q = Query::new(raw_query);
        q.only(&["artifact_id", "function"], &["offset", "limit"])?;
        let page = q.page()?;
        let id = q.required("artifact_id")?.to_owned();
        let root = self.options.artifacts.clone();
        let names = self.names_reader();
        if path == "/api/wasm/functions" {
            if q.one("function")?.is_some() {
                return Err(Error::bad(
                    "The WASM function list takes artifact_id, offset and limit",
                ));
            }
            let document = self
                .cancellable(move |cancelled| {
                    wasm_graph::function_index_named(&root, &id, Some(&names()), page, cancelled)
                })
                .await?;
            return Ok(([("content-type", "application/json")], document).into_response());
        }
        let function = q
            .required("function")?
            .parse::<u32>()
            .map_err(|_| Error::bad("A WASM function index is an unsigned 32-bit integer"))?;
        let permit = self
            .io
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| Error::new(503, "Evidence reader is unavailable"))?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let _cancel = CancelOnDrop(cancelled.clone());
        let (ready, answer) = tokio::sync::oneshot::channel::<Result<()>>();
        let (sender, receiver) = tokio::sync::mpsc::channel(4);
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut ready = Some(ready);
            let written = wasm_graph::function_graph_to(
                &root,
                &id,
                function,
                Some(&names()),
                page,
                &cancelled,
                || {
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(Ok(()));
                    }
                    request_har::Sink::new(sender)
                },
            );
            match written {
                Ok(mut sink) => {
                    sink.flush();
                }
                Err(error) => {
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(Err(error));
                    }
                }
            }
        });
        answer
            .await
            .map_err(|_| Error::new(500, "The WASM graph writer stopped before it answered"))??;
        let mut response = Response::new(Body::from_stream(request_har::Chunks(receiver)));
        response
            .headers_mut()
            .insert("content-type", HeaderValue::from_static("application/json"));
        Ok(response)
    }
    /// Reads the researcher Wasm annotations on a blocking thread: a folder
    /// listing and one `stat` per annotated module while nothing changed.
    pub(super) fn names_reader(
        &self,
    ) -> impl Fn() -> Arc<crate::wasm_annotations::Names> + Send + 'static {
        let store = self.annotations.clone();
        move || store.names()
    }
    /// Runs an annotation write. Writers of one module wait for each other, so
    /// the wait holds no reader permit: a queue of them never stops a read.
    pub(super) async fn annotate(
        &self,
        work: impl FnOnce(&crate::wasm_annotations::Store, &AtomicBool) -> Result<Value>
        + Send
        + 'static,
    ) -> Result<Value> {
        let store = self.annotations.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let _cancel = CancelOnDrop(cancelled.clone());
        tokio::task::spawn_blocking(move || work(&store, &cancelled))
            .await
            .map_err(|e| Error::new(500, e.to_string()))?
    }
    /// The annotated modules, or one module's names and comments in pages. The
    /// list answers its last ETag from the same state the names cache keeps.
    pub(super) async fn wasm_annotations_route(
        &self,
        raw_query: &str,
        headers: &HeaderMap,
    ) -> Result<Response> {
        let q = Query::new(raw_query);
        q.only(
            &[
                "artifact_id",
                "sha256",
                "filter",
                "after",
                "limit",
                "comments",
            ],
            &[],
        )?;
        let names = self.names_reader();
        let (artifact, sha) = (q.one("artifact_id")?, q.one("sha256")?);
        if artifact.is_some() && sha.is_some() {
            return Err(Error::bad("artifact_id and sha256 are exclusive"));
        }
        if artifact.is_none() && sha.is_none() {
            q.only(&[], &[])?;
            let (document, etag) = self
                .blocking(move || Ok(wasm_annotations::modules(&names())))
                .await?;
            return etag_json(document, headers, Some(etag));
        }
        let after = q
            .one("after")?
            .map(|text| {
                text.parse::<u32>()
                    .map_err(|_| Error::bad("after is a function index"))
            })
            .transpose()?;
        let limit = q.number(
            "limit",
            Some(&wasm_annotations::PAGE_DEFAULT.to_string()),
            32,
            true,
        )? as usize;
        let comments = match q.one("comments")? {
            None | Some("1") => true,
            Some("0") => false,
            Some(_) => return Err(Error::bad("comments is 0 or 1")),
        };
        let page = wasm_annotations::Query::new(q.one("filter")?, after, limit, comments)?;
        let (artifact, sha) = (artifact.map(str::to_owned), sha.map(str::to_owned));
        let root = self.options.artifacts.clone();
        let document = self
            .cancellable(move |cancelled| match (artifact, sha) {
                (Some(id), _) => {
                    let functions = wasm_graph::functions(&root, &id, cancelled)?;
                    let source = wasm_annotations::Source::Module(&functions, &id);
                    wasm_annotations::list(&names(), &source, &page)
                }
                (None, sha) => wasm_annotations::list(
                    &names(),
                    &wasm_annotations::Source::Digest(&sha.unwrap_or_default()),
                    &page,
                ),
            })
            .await?;
        Ok(tagged_json_read_at(document, headers))
    }
    /// The readable lift is built as text, like the graph documents, and
    /// recomputed per window so nothing retains a whole function's lines.
    pub(super) async fn wasm_pseudocode_route(&self, raw_query: &str) -> Result<Response> {
        let q = Query::new(raw_query);
        q.only(
            &["artifact_id", "function"],
            &["byte_offset", "line_offset", "line_limit", "view"],
        )?;
        let id = q.required("artifact_id")?.to_owned();
        let target = match (q.one("function")?, q.one("byte_offset")?) {
            (Some(function), None) => {
                wasm_pseudocode::Target::Function(function.parse::<u32>().map_err(|_| {
                    Error::bad("A WASM function index is an unsigned 32-bit integer")
                })?)
            }
            (None, Some(_)) => {
                if q.one("line_offset")?.is_some() {
                    return Err(Error::bad(
                        "byte_offset finds the first line itself. Page on with function and line_offset",
                    ));
                }
                wasm_pseudocode::Target::Byte(q.number("byte_offset", None, 32, false)? as usize)
            }
            _ => {
                return Err(Error::bad(
                    "The WASM readable view takes exactly one of function and byte_offset",
                ));
            }
        };
        let line_offset = match q.one("line_offset")? {
            None => None,
            Some(_) => Some(q.number("line_offset", None, 32, false)? as usize),
        };
        let default = wasm_pseudocode::DEFAULT_LINE_LIMIT.to_string();
        let window = wasm_pseudocode::Window {
            line_offset,
            line_limit: q.number("line_limit", Some(&default), 32, true)? as usize,
            text_only: match q.one("view")? {
                None => false,
                Some("text") => true,
                Some(_) => return Err(Error::bad("view must be text")),
            },
        };
        let root = self.options.artifacts.clone();
        let names = self.names_reader();
        let document = self
            .cancellable(move |cancelled| {
                wasm_pseudocode::pseudocode_named(
                    &root,
                    &id,
                    target,
                    window,
                    Some(&names()),
                    cancelled,
                )
            })
            .await?;
        Ok(([("content-type", "application/json")], document).into_response())
    }
    /// Two artifact IDs and an optional page. A misspelled parameter fails
    /// instead of returning an unfiltered table the caller reads as filtered.
    pub(super) async fn wasm_diff_route(&self, raw_query: &str) -> Result<Response> {
        let q = Query::new(raw_query);
        if q.0.keys().any(|key| {
            ![
                "artifact_id",
                "compare_artifact_id",
                "status",
                "row_offset",
                "row_limit",
            ]
            .contains(&key.as_str())
        }) {
            return Err(Error::bad(
                "The WASM module diff takes artifact_id and compare_artifact_id with optional status, row_offset and row_limit",
            ));
        }
        let a = q.required("artifact_id")?.to_owned();
        let b = q.required("compare_artifact_id")?.to_owned();
        let offset = q.number("row_offset", Some("0"), 32, false)? as usize;
        let default = wasm_diff::PAGE_DEFAULT_ROWS.to_string();
        let limit = q.number("row_limit", Some(&default), 32, true)? as usize;
        let page = wasm_diff::Page::new(offset, limit, q.one("status")?)?;
        let root = self.options.artifacts.clone();
        let document = self
            .cancellable(move |cancelled| wasm_diff::diff(&root, &a, &b, &page, cancelled))
            .await?;
        Ok(axum::Json(document).into_response())
    }
    pub(super) async fn wasm_runs_route(&self, raw_query: &str) -> Result<Response> {
        let q = Query::new(raw_query);
        q.only(&["artifact_id", "offset", "limit"], &[])?;
        let artifact = match q.one("artifact_id")? {
            Some(id) => {
                validation::canonical(&json!(id), 64, true, "Artifact ID")?;
                Some(id.to_owned())
            }
            None => None,
        };
        let limit = q.number("limit", Some("1"), 64, true)?;
        if limit > 64 {
            return Err(Error::bad("limit must be between 1 and 64"));
        }
        let offset = q.number("offset", Some("0"), 32, false)? as usize;
        let root = self.options.artifacts.clone();
        let value = self
            .blocking(move || {
                crate::wasm_run::list(&root, artifact.as_deref(), offset, limit as usize)
            })
            .await?;
        Ok(axum::Json(value).into_response())
    }
    pub(super) async fn wasm_run_memory_route(&self, raw_query: &str) -> Result<Response> {
        let q = Query::new(raw_query);
        q.only(&["run_id", "read", "start", "length"], &[])?;
        let run_id = q.required("run_id")?.to_owned();
        if run_id.len() > 128
            || !run_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(Error::bad("run_id is invalid"));
        }
        let read = q.number("read", None, 64, false)? as usize;
        let start = q.number("start", Some("0"), 64, false)?;
        let length = q.number("length", Some("32768"), 64, true)?;
        let root = self.options.artifacts.clone();
        let value = self
            .blocking(move || crate::wasm_run::memory(&root, &run_id, read, start, length))
            .await?;
        Ok(axum::Json(value).into_response())
    }
    pub(super) async fn wasm_value_flow_route(&self, raw_query: &str) -> Result<Response> {
        let request = wasm_value_flow::parse_query(raw_query)?;
        let id = request
            .artifact_id
            .clone()
            .ok_or_else(|| Error::bad("artifact_id is required"))?;
        let root = self.options.artifacts.clone();
        let document = self
            .cancellable(move |cancelled| {
                wasm_value_flow::value_flow(&root, &id, &request, cancelled)
            })
            .await?;
        Ok(axum::Json(document).into_response())
    }
    pub(super) async fn wasm_call_sites_route(&self, raw_query: &str) -> Result<Response> {
        let request = wasm_value_flow::parse_sites_query(raw_query)?;
        let id = request
            .artifact_id
            .clone()
            .ok_or_else(|| Error::bad("artifact_id is required"))?;
        let root = self.options.artifacts.clone();
        let document = self
            .cancellable(move |cancelled| {
                wasm_value_flow::call_sites(&root, &id, &request, cancelled)
            })
            .await?;
        Ok(axum::Json(document).into_response())
    }
    pub(super) async fn wasm_route(&self, q: Query) -> Result<Value> {
        // A misspelled filter must fail rather than return a
        // whole-module document the caller will read as scoped.
        if q.0.keys().any(|key| {
            ![
                "artifact_id",
                "sections",
                "row_offset",
                "row_limit",
                "byte_offset",
            ]
            .contains(&key.as_str())
        }) {
            return Err(Error::bad(
                "WASM inspection takes artifact_id with optional sections, row_offset or byte_offset, and row_limit",
            ));
        }
        let id = q.required("artifact_id")?.to_owned();
        let sections = q
            .one("sections")?
            .map(wasm::requested_sections)
            .transpose()?;
        let start = match (q.any(&["row_offset"]), q.any(&["byte_offset"])) {
            (true, true) => {
                return Err(Error::bad("row_offset and byte_offset are exclusive"));
            }
            (_, true) => wasm::Start::Byte(q.number("byte_offset", None, 64, false)? as usize),
            _ => wasm::Start::Row(q.number("row_offset", Some("0"), 64, false)?),
        };
        let default = wasm::WINDOW_MAX_ROWS.to_string();
        let limit = q.number("row_limit", Some(&default), 32, true)? as usize;
        if limit > wasm::WINDOW_MAX_ROWS {
            return Err(Error::bad("row_limit is at most 2048"));
        }
        let root = self.options.artifacts.clone();
        let names = self.names_reader();
        self.cancellable(move |cancelled| {
            let mut document = wasm::load(&root, &id, sections.as_ref(), start, limit, cancelled)?;
            crate::wasm_names::annotate_inspection(&mut document, &names());
            Ok(document)
        })
        .await
    }
    pub(super) async fn wasm_search_route(&self, q: Query) -> Result<Value> {
        q.only(
            &[
                "artifact_id",
                "q",
                "sections",
                "match_offset",
                "match_limit",
            ],
            &[],
        )?;
        let id = q.required("artifact_id")?.to_owned();
        let query = q
            .one("q")?
            .ok_or_else(|| Error::bad("q is required"))?
            .to_owned();
        let sections = q
            .one("sections")?
            .map(wasm::requested_sections)
            .transpose()?;
        let offset = q.number("match_offset", Some("0"), 64, false)?;
        let default = wasm::MATCH_PAGE.to_string();
        let limit = q.number("match_limit", Some(&default), 32, true)? as usize;
        if limit > wasm::MATCH_PAGE {
            return Err(Error::bad("match_limit is at most 1000"));
        }
        let root = self.options.artifacts.clone();
        self.cancellable(move |cancelled| {
            wasm::search(
                &root,
                &id,
                sections.as_ref(),
                &query,
                offset,
                limit,
                cancelled,
            )
        })
        .await
    }
    pub(super) async fn wasm_identification_route(&self, q: Query) -> Result<Value> {
        if q.0
            .keys()
            .any(|key| !["artifact_id", "row_offset", "row_limit"].contains(&key.as_str()))
        {
            return Err(Error::bad(
                "WASM identification takes artifact_id with optional row_offset and row_limit",
            ));
        }
        let id = q.required("artifact_id")?.to_owned();
        let offset = q.number("row_offset", Some("0"), 32, false)? as usize;
        let default = wasm_identification::SUGGESTION_PAGE.to_string();
        let limit = q.number("row_limit", Some(&default), 32, true)? as usize;
        if limit > wasm_identification::SUGGESTION_PAGE {
            return Err(Error::bad("row_limit is at most 1024"));
        }
        let root = self.options.artifacts.clone();
        self.cancellable(move |cancelled| {
            wasm_identification::load(&root, &id, offset, limit, cancelled)
        })
        .await
    }
}
