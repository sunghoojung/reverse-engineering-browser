//! The VM analysis documents: the streamed analysis and its findings, the
//! host links and the opcode workspace, each as the analysis worker published
//! it or, when a wait for it ran out, how far that analysis is.

use super::recording::wait_of;
use super::response::{bytes_response, matches_etag, not_modified};
use super::{App, Query};
use crate::{
    error::{Code, Error, Result},
    request_har,
    vm::{
        self,
        service::{Answer, DEFAULT_WAIT_MS, Published, Waiting},
    },
};
use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue},
    response::{IntoResponse, Response},
};
use serde_json::Value;
use std::{sync::Arc, time::Duration};

/// A read of a derived document whose analysis is still running.
fn still_running(waiting: &Waiting) -> Response {
    axum::Json(waiting.document()).into_response()
}

/// A derived document as its analysis holds it, sent without a copy, or 304
/// Not Modified.
fn document_response(document: &Value, headers: &HeaderMap) -> Result<Response> {
    let digest = document["document_digest"]
        .as_str()
        .ok_or_else(|| Error::new(500, "VM analysis document is malformed"))?;
    let etag = format!("\"{digest}\"");
    if matches_etag(headers, Some(&etag)) {
        return Ok(not_modified(&etag));
    }
    let mut response = bytes_response(serde_json::to_vec(document)?, "application/json");
    response
        .headers_mut()
        .insert("etag", HeaderValue::from_str(&etag).unwrap());
    Ok(response)
}

impl App {
    /// The analysis of the stores as they are now, waited for as long as the
    /// read's `wait_ms` says.
    async fn vm_documents(&self, q: &Query) -> Result<Answer> {
        let wait = wait_of(q, DEFAULT_WAIT_MS)?.unwrap_or_default();
        self.vm_analysis.documents(wait).await
    }
    /// The opcode workspace an owned experiment binds to. Without it nothing
    /// is run.
    pub(super) async fn experiment_workspace(&self, wait: Duration) -> Result<Arc<Published>> {
        match self.vm_analysis.documents(wait).await? {
            Answer::Ready(documents) => Ok(documents),
            Answer::Running(waiting) => Err(Error::new(
                503,
                format!(
                    "No experiment was run: it needs the opcode workspace. {} Try again.",
                    waiting.sentence()
                ),
            )
            .with_code(Code::DependencyUnavailable)),
        }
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
        let analysis = match self.vm_documents(&q).await? {
            Answer::Ready(documents) => documents.analysis.clone(),
            Answer::Running(waiting) => return Ok(still_running(&waiting)),
        };
        let etag = format!(
            "\"{}-{}-{}-{}-{}{}\"",
            analysis.digest(),
            request.unwrap_or("all"),
            session.unwrap_or("all"),
            process.unwrap_or("all"),
            sequence.unwrap_or("all"),
            if findings { "-findings" } else { "" }
        );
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
    /// `vm_documents` for a document derived from an analysis the caller has
    /// read: `analysis_digest` names it, and while it is the published one it
    /// answers, whatever was stored since. The documents of one analysis then
    /// come from one run, also while the session grows.
    async fn derived_documents(&self, q: &Query) -> Result<Answer> {
        if let Some(digest) = q.one("analysis_digest")? {
            if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(Error::bad("analysis_digest must be a SHA-256 in hex"));
            }
            if let Some(documents) = self.vm_analysis.latest()
                && documents.analysis.digest() == digest
            {
                return Ok(Answer::Ready(documents));
            }
        }
        self.vm_documents(q).await
    }
    pub(super) async fn host_links_route(&self, q: Query, headers: &HeaderMap) -> Result<Response> {
        match self.derived_documents(&q).await? {
            Answer::Ready(documents) => document_response(
                documents.host_links.as_ref().map_err(Clone::clone)?,
                headers,
            ),
            Answer::Running(waiting) => Ok(still_running(&waiting)),
        }
    }
    pub(super) async fn opcode_workspace_route(
        &self,
        q: Query,
        headers: &HeaderMap,
    ) -> Result<Response> {
        match self.derived_documents(&q).await? {
            Answer::Ready(documents) => document_response(
                documents.opcode_workspace.as_ref().map_err(|error| {
                    Error::new(
                        error.status,
                        format!("VM opcode workspace is unavailable: {}", error.message),
                    )
                })?,
                headers,
            ),
            Answer::Running(waiting) => Ok(still_running(&waiting)),
        }
    }
}
