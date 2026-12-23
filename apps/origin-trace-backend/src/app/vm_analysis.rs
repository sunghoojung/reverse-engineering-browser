//! The VM analysis documents: the streamed analysis and its findings, the
//! host links and the opcode workspace, each as the analysis worker published
//! it. When the wait for it ran out, a read gets the last one published, marked
//! `store_changed`, or without one how far the first analysis is.

use super::recording::wait_of;
use super::response::{bytes_response, matches_etag, not_modified};
use super::{App, Query};
use crate::{
    error::{Code, Error, Result},
    request_har,
    vm::{
        document::{self, Mark},
        service::{Answer, DEFAULT_WAIT_MS, Published},
    },
};
use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::Value;
use std::{io::Read, sync::Arc, time::Duration};

/// The documents a read answers from.
struct Documents {
    published: Arc<Published>,
    /// Up to when they hold every record, when the stores have changed since.
    earlier: Option<u64>,
}

impl Documents {
    fn etag(&self, form: &str) -> String {
        let changed = self
            .earlier
            .map_or(String::new(), |up_to| format!("-changed-{up_to}"));
        format!("\"{form}{changed}\"")
    }

    fn mark(&self) -> Mark {
        self.earlier.map(Mark::earlier).unwrap_or_default()
    }

    /// A derived document as its analysis holds it, sent without a copy, or
    /// 304 Not Modified.
    fn derived(&self, document: &Value, headers: &HeaderMap) -> Result<Response> {
        let digest = document["document_digest"]
            .as_str()
            .ok_or_else(|| Error::new(500, "VM analysis document is malformed"))?;
        let etag = self.etag(digest);
        if matches_etag(headers, Some(&etag)) {
            return Ok(not_modified(&etag));
        }
        let bytes = marked_json(self.mark(), document)?;
        let mut response = bytes_response(bytes, "application/json");
        response
            .headers_mut()
            .insert("etag", HeaderValue::from_str(&etag).unwrap());
        Ok(response)
    }
}

fn marked_json(mark: Mark, document: &Value) -> Result<Vec<u8>> {
    let document = serde_json::to_vec(document)?;
    let mut bytes = Vec::with_capacity(document.len() + mark.added() as usize);
    mark.on(&*document).read_to_end(&mut bytes)?;
    Ok(bytes)
}

impl App {
    /// The analysis of the stores as they are now, waited for as long as the
    /// read's `wait_ms` says, or what answers the read when it was not done.
    async fn vm_documents(&self, q: &Query) -> Result<std::result::Result<Documents, Response>> {
        let wait = wait_of(q, DEFAULT_WAIT_MS)?.unwrap_or_default();
        Ok(match self.vm_analysis.documents(wait).await? {
            Answer::Ready(published) => Ok(Documents {
                published,
                earlier: None,
            }),
            Answer::Earlier(published, up_to_ms) => Ok(Documents {
                published,
                earlier: Some(up_to_ms),
            }),
            Answer::Running(waiting) => Err((
                StatusCode::ACCEPTED,
                [("cache-control", "no-store")],
                axum::Json(waiting.document()),
            )
                .into_response()),
        })
    }
    /// The opcode workspace an owned experiment binds to. Without the one of
    /// the stores as they are now nothing is run.
    pub(super) async fn experiment_workspace(&self, wait: Duration) -> Result<Arc<Published>> {
        match self.vm_analysis.documents(wait).await? {
            Answer::Ready(documents) => Ok(documents),
            Answer::Earlier(..) | Answer::Running(_) => Err(Error::new(
                503,
                "No experiment was run: it needs the opcode workspace of the session as it is now, which is still being analyzed. Try again.",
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
        let page = q.page()?;
        let documents = match self.vm_documents(&q).await? {
            Ok(documents) => documents,
            Err(running) => return Ok(running),
        };
        let mark = documents.mark();
        let analysis = documents.published.analysis.clone();
        let etag = documents.etag(&format!(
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
                        document::findings_of(&mut document);
                    }
                    if let Some(page) = page {
                        page.cut(&mut document, &["results"]);
                    }
                    marked_json(mark, &document)
                })
                .await?;
            bytes_response(bytes, "application/json")
        } else if let Some(page) = page {
            let bytes = self
                .blocking(move || marked_json(mark, &analysis.page(findings, page)?))
                .await?;
            bytes_response(bytes, "application/json")
        } else {
            let (sender, receiver) = tokio::sync::mpsc::channel(4);
            let length = if findings {
                analysis.findings_length()?
            } else {
                analysis.byte_length()
            } + mark.added();
            tokio::task::spawn_blocking(move || document::stream(analysis, findings, mark, sender));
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
    async fn derived_documents(
        &self,
        q: &Query,
    ) -> Result<std::result::Result<Documents, Response>> {
        if let Some(digest) = q.one("analysis_digest")? {
            if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(Error::bad("analysis_digest must be a SHA-256 in hex"));
            }
            if let Some(published) = self.vm_analysis.latest()
                && published.analysis.digest() == digest
            {
                return Ok(Ok(Documents {
                    published,
                    earlier: None,
                }));
            }
        }
        self.vm_documents(q).await
    }
    pub(super) async fn host_links_route(&self, q: Query, headers: &HeaderMap) -> Result<Response> {
        match self.derived_documents(&q).await? {
            Ok(documents) => documents.derived(
                documents
                    .published
                    .host_links
                    .as_ref()
                    .map_err(Clone::clone)?,
                headers,
            ),
            Err(running) => Ok(running),
        }
    }
    pub(super) async fn opcode_workspace_route(
        &self,
        q: Query,
        headers: &HeaderMap,
    ) -> Result<Response> {
        match self.derived_documents(&q).await? {
            Ok(documents) => documents.derived(
                documents
                    .published
                    .opcode_workspace
                    .as_ref()
                    .map_err(|error| {
                        Error::new(
                            error.status,
                            format!("VM opcode workspace is unavailable: {}", error.message),
                        )
                        .with_reason(error.reason.clone())
                    })?,
                headers,
            ),
            Err(running) => Ok(running),
        }
    }
}
