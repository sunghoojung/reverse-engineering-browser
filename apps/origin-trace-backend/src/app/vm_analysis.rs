//! The VM analysis routes: its streamed document, findings and pages, host
//! links and the opcode workspace.

use super::response::{bytes_response, etag_json, matches_etag, not_modified};
use super::vm_documents::{VmDocumentsCache, VmRead};
use super::{App, Query};
use crate::{
    error::{Error, Result},
    list_page::ListPage,
    request_har, vm,
};
use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

/// The longest `wait_ms`, as `wait_for_events` bounds its own.
const MAX_WAIT_MS: u64 = 60_000;

/// Documents a route answers from, and whether the stores have changed since
/// they were read, which only a request that bounds its wait is ever given.
struct Documents {
    documents: Arc<VmDocumentsCache>,
    store_changed: bool,
}

impl Documents {
    fn mark(store_changed: bool, value: &mut Value) {
        if store_changed {
            value["store_changed"] = json!(true);
        }
    }

    /// The ETag of a document with this digest and form.
    fn etag(&self, form: &str) -> String {
        let changed = if self.store_changed { "-changed" } else { "" };
        format!("\"{form}{changed}\"")
    }
}

impl App {
    /// The documents a route answers from, or its answer that they are still
    /// being computed: `wait_ms` bounds how long the request takes, and a
    /// request without it waits until they are done.
    async fn vm_read(&self, q: &Query) -> Result<std::result::Result<Documents, Response>> {
        let wait = match q.one("wait_ms")? {
            None => None,
            Some(_) => Some(Duration::from_millis(
                q.number("wait_ms", None, 32, false)?.min(MAX_WAIT_MS),
            )),
        };
        Ok(match self.vm_documents(wait).await? {
            VmRead::Ready {
                documents,
                store_changed,
            } => Ok(Documents {
                documents,
                store_changed,
            }),
            VmRead::Running(progress) => Err((
                StatusCode::ACCEPTED,
                [("cache-control", "no-store")],
                axum::Json(json!({
                    "status": "running",
                    "progress": progress,
                    "next_step": "The session is still being analyzed for the first time since it changed. The analysis goes on and its answer is kept: send the same request again to wait for it.",
                })),
            )
                .into_response()),
        })
    }
    pub(super) async fn vm_analysis_route(
        &self,
        q: Query,
        headers: &HeaderMap,
    ) -> Result<Response> {
        let request = q.one("request_id")?;
        let session = q.one("session_id")?;
        let process = q.one("root_process_id")?;
        let sequence = q.one("root_sequence_number")?;
        let selected = [request, session, process, sequence]
            .iter()
            .any(Option::is_some);
        let process_id = if selected {
            if [request, session, process, sequence]
                .iter()
                .any(Option::is_none)
            {
                return Err(Error::bad(
                    "Exact VM request selection requires request_id, session_id, root_process_id and root_sequence_number",
                ));
            }
            q.number("request_id", None, 64, true)?;
            q.number("session_id", None, 64, true)?;
            q.number("root_sequence_number", None, 64, true)?;
            q.number("root_process_id", None, 32, true)?
        } else {
            0
        };
        let findings = match q.one("view")? {
            None => false,
            Some("findings") => true,
            Some(_) => return Err(Error::bad("view must be findings")),
        };
        let page = q.page()?;
        let read = match self.vm_read(&q).await? {
            Ok(read) => read,
            Err(running) => return Ok(running),
        };
        let store_changed = read.store_changed;
        let analysis = read.documents.analysis.clone();
        let etag = read.etag(&format!(
            "{}-{}-{}-{}-{}{}{}",
            analysis.digest(),
            request.unwrap_or("all"),
            session.unwrap_or("all"),
            process.unwrap_or("all"),
            sequence.unwrap_or("all"),
            if findings { "-findings" } else { "" },
            page.map_or(String::new(), |page| format!(
                "-{}+{}",
                page.offset, page.limit
            ))
        ));
        // The published bytes cannot say that the stores have changed, so
        // then the document is written out as one page of every result.
        let page = page.or(store_changed.then_some(ListPage {
            offset: 0,
            limit: u32::MAX as usize,
        }));
        if matches_etag(headers, Some(&etag)) {
            return Ok(not_modified(&etag));
        }
        let selection =
            selected.then(|| [request, session, sequence].map(|value| value.unwrap().to_owned()));
        // The whole document and its findings view are streamed: every
        // failure is listed, so the view can be as long as the document.
        let mut response = if let Some([request, session, sequence]) = selection {
            let bytes = self
                .blocking(move || {
                    let mut document =
                        analysis.select(&request, &session, process_id, &sequence)?;
                    if findings {
                        vm::document::findings_of(&mut document);
                    }
                    if let Some(page) = page {
                        page.cut(&mut document, &["results"]);
                    }
                    Documents::mark(store_changed, &mut document);
                    Ok(serde_json::to_vec(&document)?)
                })
                .await?;
            bytes_response(bytes, "application/json")
        } else if let Some(page) = page {
            let bytes = self
                .blocking(move || {
                    let mut document = analysis.page(findings, page)?;
                    Documents::mark(store_changed, &mut document);
                    Ok(serde_json::to_vec(&document)?)
                })
                .await?;
            bytes_response(bytes, "application/json")
        } else {
            let (sender, receiver) = tokio::sync::mpsc::channel(4);
            let length = if findings {
                analysis.findings_length()?
            } else {
                analysis.byte_length()
            };
            tokio::task::spawn_blocking(move || vm::document::stream(analysis, findings, sender));
            let mut response = bytes_response(
                Body::from_stream(request_har::Chunks(receiver)),
                "application/json",
            );
            response
                .headers_mut()
                .insert("content-length", HeaderValue::from(length));
            response
        };
        response
            .headers_mut()
            .insert("etag", HeaderValue::from_str(&etag).unwrap());
        Ok(response)
    }
    pub(super) async fn host_links_route(&self, q: Query, headers: &HeaderMap) -> Result<Response> {
        let read = match self.vm_read(&q).await? {
            Ok(read) => read,
            Err(running) => return Ok(running),
        };
        let mut value = read.documents.host_links.clone()?;
        let etag = read.etag(value["document_digest"].as_str().unwrap());
        Documents::mark(read.store_changed, &mut value);
        etag_json(value, headers, Some(etag))
    }
    pub(super) async fn opcode_workspace_route(
        &self,
        q: Query,
        headers: &HeaderMap,
    ) -> Result<Response> {
        let read = match self.vm_read(&q).await? {
            Ok(read) => read,
            Err(running) => return Ok(running),
        };
        let mut value = read.documents.opcode_workspace.clone().map_err(|error| {
            Error::new(
                error.status,
                format!("VM opcode workspace is unavailable: {}", error.message),
            )
            .with_reason(error.reason)
        })?;
        let etag = read.etag(
            value["document_digest"]
                .as_str()
                .ok_or_else(|| Error::new(500, "VM opcode workspace is malformed"))?,
        );
        Documents::mark(read.store_changed, &mut value);
        etag_json(value, headers, Some(etag))
    }
}
