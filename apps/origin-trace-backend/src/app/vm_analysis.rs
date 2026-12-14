//! The VM analysis documents: the cached analysis of the stores, its
//! streamed document and findings, host links and the opcode workspace.

use super::response::{bytes_response, etag_json, matches_etag, not_modified};
use super::{App, Query, VmDocumentsCache};
use crate::{
    error::{Error, Result},
    evidence, request_har, vm,
};
use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue},
    response::Response,
};
use serde_json::Value;
use std::{path::Path, sync::Arc};

impl App {
    pub(super) async fn vm_documents(&self) -> Result<(Arc<vm::Analysis>, Result<Value>)> {
        let signature = format!(
            "{}:{}:{}",
            analysis_input_signature(&self.options.artifacts.join("manifest.jsonl")),
            analysis_input_signature(&self.options.store),
            analysis_input_signature(&self.options.artifacts.join(vm::capture_mode::FILE_NAME)),
        );
        let mut cache = self.analysis.lock().await;
        if !cfg!(unix)
            || cache
                .as_ref()
                .is_none_or(|cached| cached.signature != signature)
        {
            let root = self.options.artifacts.clone();
            let store = self.options.store.clone();
            let documents = self
                .blocking(move || vm::store_documents(&root, &store))
                .await?;
            *cache = Some(VmDocumentsCache {
                signature,
                analysis: Arc::new(documents.analysis),
                opcode_workspace: documents.opcode_workspace,
                host_links: documents.host_links,
            });
        }
        let cached = cache.as_ref().expect("VM analysis cache");
        Ok((cached.analysis.clone(), cached.opcode_workspace.clone()))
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
        let (analysis, _) = self.vm_documents().await?;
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
    pub(super) async fn host_links_route(&self, headers: &HeaderMap) -> Result<Response> {
        let etag;
        let value = {
            let _ = self.vm_documents().await?;
            let value = self
                .analysis
                .lock()
                .await
                .as_ref()
                .expect("VM analysis cache")
                .host_links
                .clone()?;
            etag = Some(format!(
                "\"{}\"",
                value["document_digest"].as_str().unwrap()
            ));
            value
        };
        etag_json(value, headers, etag)
    }
    pub(super) async fn opcode_workspace_route(&self, headers: &HeaderMap) -> Result<Response> {
        let etag;
        let value = {
            let (_, workspace) = self.vm_documents().await?;
            let value = workspace.map_err(|error| {
                Error::new(
                    error.status,
                    format!("VM opcode workspace is unavailable: {}", error.message),
                )
            })?;
            etag = Some(format!(
                "\"{}\"",
                value["document_digest"]
                    .as_str()
                    .ok_or_else(|| Error::new(500, "VM opcode workspace is malformed"))?
            ));
            value
        };
        etag_json(value, headers, etag)
    }
}

fn analysis_input_signature(path: &Path) -> String {
    // Evidence can be restored or atomically replaced with the same length and
    // mtime. Unix identity includes change time and a content hash so a
    // same-size rewrite still misses the cache when ctime does not advance.
    // The hash is not taken through a symlink. Other platforms recompute
    // analysis rather than relying on a weaker key.
    #[cfg(unix)]
    let identity = evidence::observed_identity(path, false);
    #[cfg(not(unix))]
    let identity = String::new();
    evidence::resource_etag(path, &identity)
}
