//! How evidence connects: Origin Trace walks, the flow graph and its paths,
//! and cross-references.

use super::response::{bytes_response, etag_json, matches_etag, not_modified, pieces_response};
use super::{App, CancelOnDrop, Query};
use crate::{
    error::{Error, Result},
    evidence, origin_trace,
};
use axum::{http::HeaderMap, response::Response};
use serde_json::Value;
use std::sync::Arc;

impl App {
    /// The stores and index a flow graph fold reads.
    fn flow_inputs(&self) -> crate::flow_graph::Inputs {
        crate::flow_graph::Inputs {
            store: self.options.store.clone(),
            artifacts: self.options.artifacts.clone(),
            indexes: self.indexes.clone(),
        }
    }
    pub(super) async fn origin_trace_route(
        &self,
        q: Query,
        headers: &HeaderMap,
    ) -> Result<Response> {
        let etag;
        let value = {
            let request = q.required("request_id")?.to_owned();
            q.number("request_id", None, 64, false)?;
            let session = q.one("session_id")?.map(str::to_owned);
            if session.is_some() {
                q.number("session_id", None, 64, true)?;
            }
            let process = q.one("root_process_id")?;
            let sequence = q.one("root_sequence_number")?;
            if process.is_some() != sequence.is_some() {
                return Err(Error::bad(
                    "Root process ID and sequence number must be supplied together",
                ));
            }
            let process = process
                .map(|_| {
                    q.number("root_process_id", None, 32, false)
                        .map(|n| n as u32)
                })
                .transpose()?;
            let sequence = sequence.map(str::to_owned);
            if sequence.is_some() {
                q.number("root_sequence_number", None, 64, false)?;
            }
            let options = self.options.clone();
            etag = Some(evidence::resource_etag(
                &options.store,
                &format!(
                    "{}:{}:{request}:{session:?}:{process:?}:{sequence:?}",
                    evidence::resource_etag(&options.trace_store, ""),
                    evidence::resource_etag(&options.artifacts.join("manifest.jsonl"), "")
                ),
            ));
            if matches_etag(headers, etag.as_deref()) {
                return Ok(not_modified(etag.as_deref().unwrap()));
            }
            let indexes = self.indexes.clone();
            self.cancellable(move |cancelled| {
                let mut indexes = indexes
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let deadline = std::time::Instant::now() + crate::event_index::TRACE_DEADLINE;
                origin_trace::build(
                    &mut indexes.trace(&options.artifacts, deadline)?,
                    &request,
                    session.as_deref(),
                    process,
                    sequence.as_deref(),
                    &options.artifacts,
                    cancelled,
                )
            })
            .await?
        };
        etag_json(value, headers, etag)
    }
    pub(super) async fn flow_graph_route(&self, q: Query) -> Result<Response> {
        q.only(&["session_id", "generation", "cursor", "limit"], &[])?;
        let session = q.number("session_id", None, 64, true)?;
        let generation = q.one("generation")?.map(str::to_owned);
        let cursor = q.number("cursor", Some("0"), 32, false)? as u32;
        let limit = q.limit(crate::flow_graph::GRAPH_PAGE, u32::MAX as usize)?;
        let (graphs, inputs) = (self.flow_graph.clone(), self.flow_inputs());
        // A client that moved on stops the build where it is; the
        // next request goes on from there.
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let _cancel_on_drop = CancelOnDrop(cancel.clone());
        let names = self.names_reader();
        let page = self
            .blocking(move || {
                let page = crate::flow_graph::Page {
                    generation: generation.as_deref(),
                    cursor,
                    limit,
                };
                crate::flow_graph::graph(&graphs, &inputs, session, page, &cancel, &names())
            })
            .await?;
        Ok(pieces_response(page, "application/json"))
    }
    pub(super) async fn flow_paths_route(&self, q: Query) -> Result<Response> {
        use crate::flow_graph::PathQuery;
        q.only(
            &[
                "session_id",
                "generation",
                "node",
                "process_id",
                "request_id",
                "digest",
                "cursor",
                "limit",
            ],
            &[],
        )?;
        let session = q.number("session_id", None, 64, true)?;
        let generation = q.one("generation")?.map(str::to_owned);
        let process = match q.one("process_id")? {
            Some(_) => Some(q.number("process_id", None, 32, true)? as u32),
            None => None,
        };
        let query = match (q.any(&["node"]), q.any(&["request_id"]), q.one("digest")?) {
            (true, false, None) if process.is_none() => {
                PathQuery::Node(q.number("node", None, 32, false)? as u32)
            }
            (false, true, None) => PathQuery::Request {
                process: process
                    .ok_or_else(|| Error::bad("process_id is required with request_id"))?,
                request: q.number("request_id", None, 64, true)?,
            },
            (false, false, Some(digest)) => PathQuery::Digest {
                digest: crate::flow_graph::digest(digest)?,
                process,
            },
            _ => {
                return Err(Error::bad(
                    "Specify one of node, request_id with process_id, or digest",
                ));
            }
        };
        let cursor = q.number("cursor", Some("0"), 32, false)? as u32;
        let limit = q.limit(
            crate::flow_graph::PATHS_PAGE,
            crate::flow_graph::PATHS_PAGE_MAX,
        )?;
        let (graphs, inputs) = (self.flow_graph.clone(), self.flow_inputs());
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let _cancel_on_drop = CancelOnDrop(cancel.clone());
        let answer = self
            .blocking(move || {
                let page = crate::flow_graph::Page {
                    generation: generation.as_deref(),
                    cursor,
                    limit,
                };
                crate::flow_graph::paths(&graphs, &inputs, session, page, &query, &cancel)
            })
            .await?;
        Ok(bytes_response(answer, "application/json"))
    }
    pub(super) async fn xrefs_route(&self, q: Query) -> Result<Value> {
        let query = crate::xrefs::XrefQuery::parse(&q)?;
        // Only the analysis already cached: this route never computes
        // or publishes one.
        let handler = match query.vm_target() {
            Some((artifact, sha256, byte_offset, byte_size)) => {
                let cache = self.analysis.lock().await;
                Some(match cache.as_ref().map(|c| c.opcode_workspace.as_ref()) {
                    Some(Ok(document)) => crate::xrefs::vm_handler_input(
                        document,
                        &artifact,
                        &sha256,
                        byte_offset,
                        byte_size,
                    ),
                    _ => crate::xrefs::VmHandlerInput::not_ready(),
                })
            }
            None => None,
        };
        let stores = crate::store_scan::Stores {
            events: self.options.store.clone(),
            artifacts: self.options.artifacts.clone(),
        };
        let cursors = self.xrefs.clone();
        // A dropped request abandons its scan; a client that moved on
        // leaves no read running.
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let _cancel_on_drop = CancelOnDrop(cancel.clone());
        let names = self.names_reader();
        self.blocking(move || {
            let mut document = crate::xrefs::run(&query, &stores, &cursors, handler, &cancel)?;
            crate::wasm_names::annotate_xrefs(&mut document, &names());
            Ok(document)
        })
        .await
    }
}
