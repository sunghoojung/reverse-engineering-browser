//! Artifact routes: the manifest page, text search and pages, verified
//! content ranges, and the artifact map.

use super::response::{bytes_response, etag_json, matches_etag, not_modified};
use super::{App, CancelOnDrop, Query};
use crate::{
    artifact_map, artifact_query, artifact_text,
    error::{Error, Result},
    event_query, evidence,
};
use axum::{
    http::{HeaderMap, HeaderValue},
    response::Response,
};
use serde_json::{Value, json};
use std::sync::{Arc, atomic::AtomicBool};

impl App {
    pub(super) async fn artifact_map_route(&self, q: Query) -> Result<Value> {
        if q.0.keys().any(|key| key != "artifact_id") {
            return Err(Error::bad("Artifact map takes only artifact_id"));
        }
        let id = q.required("artifact_id")?.to_owned();
        let artifact = self.find_artifact(&id).await?;
        let root = self.options.artifacts.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        // Dropped when the client abandons the request, so a stale map
        // stops reading instead of holding a shared reader permit.
        let _stale = CancelOnDrop(cancelled.clone());
        // Of a store that is read-only the analysis is in memory.
        let analysis = self.vm_analysis.latest().filter(|held| held.unwritten);
        self.blocking(move || {
            let workspace = analysis
                .as_ref()
                .and_then(|held| held.opcode_workspace.as_ref().ok());
            artifact_map::build(&root, &artifact, workspace, &cancelled)
        })
        .await
    }
    pub(super) async fn artifacts_route(
        &self,
        q: Query,
        raw_query: &str,
        headers: &HeaderMap,
    ) -> Result<Response> {
        let etag;
        let value = {
            q.only(&artifact_query::ARTIFACT_QUERY_KEYS, &["limit"])?;
            let limit = q.limit(500, 5000)?;
            let configured = self.options.artifact_socket.is_some();
            let connected = self.receiver_connected().await;
            let filtered = q.any(&artifact_query::ARTIFACT_QUERY_KEYS);
            etag = Some(evidence::resource_etag(
                &self.options.artifacts.join("manifest.jsonl"),
                &format!(
                    "{limit}-{}-{}{}",
                    u8::from(configured),
                    u8::from(connected),
                    if filtered {
                        format!("-query:{raw_query}")
                    } else {
                        String::new()
                    }
                ),
            ));
            if matches_etag(headers, etag.as_deref()) {
                return Ok(not_modified(etag.as_deref().unwrap()));
            }
            // Every read, filtered or not, is one cursor page of the
            // manifest, so the newest records lead to older ones through
            // query.next_before. Earlier revisions answered an unfiltered
            // read with the newest 500 (at most 5,000) and no cursor.
            let filter = artifact_query::ArtifactFilter::parse(&q)?;
            let cursor = event_query::cursor(&q)?;
            let root = self.options.artifacts.clone();
            let ((page, left_out), filter) = self
                .blocking(move || {
                    artifact_query::read(&root, &filter, cursor, limit).map(|read| (read, filter))
                })
                .await?;
            let mut result = json!({"count":page.records.len(),"artifact_receiver_configured":configured,"artifact_receiver_connected":connected});
            result["query"] =
                artifact_query::query_document(&page, left_out, &filter, cursor, limit);
            result["artifacts"] = Value::Array(page.records);
            result
        };
        etag_json(value, headers, etag)
    }
    pub(super) async fn artifact_search_route(&self, q: Query) -> Result<Value> {
        q.only(
            &artifact_query::ARTIFACT_QUERY_KEYS[..8],
            &[
                "q",
                "regex",
                "match_case",
                "offset",
                "limit",
                "credential_values",
            ],
        )?;
        let text = artifact_text::SearchRequest::query(q.required("q")?)?;
        let flag = |name: &str| match q.one(name)? {
            None | Some("false") => Ok(false),
            Some("true") => Ok(true),
            Some(_) => Err(Error::bad(format!("{name} must be true or false"))),
        };
        let request = artifact_text::SearchRequest {
            text,
            regex: flag("regex")?,
            match_case: flag("match_case")?,
            filter: artifact_query::ArtifactFilter::parse(&q)?,
            offset: q.number("offset", Some("0"), 64, false)?,
            limit: q.limit(50, artifact_text::SEARCH_MAX_LIMIT)?,
            credentials: q.credentials()?,
        };
        let root = self.options.artifacts.clone();
        let mut answer = self
            .cancellable(move |cancelled| artifact_text::search(&root, &request, cancelled))
            .await?;
        let in_messages = |found: &Value| found["websocket"].is_object();
        if let Some(matches) = answer["matches"].as_array_mut()
            && matches.iter().any(in_messages)
        {
            let mut named = std::mem::take(matches);
            answer["matches"] = self
                .requests
                .run(move |index| index.name_connections(&mut named).map(|()| named))
                .await?
                .into();
        }
        Ok(answer)
    }
    pub(super) async fn artifact_text_route(&self, path: &str, q: Query) -> Result<Value> {
        q.only(&["offset", "length", "encoding", "credential_values"], &[])?;
        let id = &path["/api/artifacts/".len()..path.len() - "/text".len()];
        let credentials = q.credentials()?;
        let artifact = self.find_artifact(id).await?;
        let encoding = artifact_text::Encoding::parse(q.one("encoding")?)?;
        let offset = q.number("offset", Some("0"), 64, false)? as usize;
        let default = encoding.page_bytes().to_string();
        let length = q.number("length", Some(&default), 32, true)? as usize;
        let root = self.options.artifacts.clone();
        self.blocking(move || {
            artifact_text::page(&root, &artifact, offset, length, encoding, credentials)
        })
        .await
    }
    pub(super) async fn artifact_content_route(&self, path: &str, q: Query) -> Result<Response> {
        let id = &path["/api/artifacts/".len()..path.len() - "/content".len()];
        let artifact = self.find_artifact(id).await?;
        let offset = q.number("offset", Some("0"), 64, false)? as usize;
        let total = artifact["byte_size"].as_u64().unwrap_or(0) as usize;
        if offset > total {
            return Err(Error::bad("Artifact content offset exceeds byte size"));
        }
        // Any range in one response: the file is hashed whole for
        // every range, so a reader of the whole artifact asks once.
        let limit = q.limit(2097152, i64::MAX as usize)?;
        let root = self.options.artifacts.clone();
        let bytes = self
            .cancellable(move |cancelled| {
                evidence::verified_range_cancellable(&root, &artifact, offset, limit, cancelled)
            })
            .await?;
        let end = offset.saturating_add(bytes.len());
        let mut response = bytes_response(bytes, "application/octet-stream");
        let h = response.headers_mut();
        h.insert(
            "content-security-policy",
            HeaderValue::from_static("sandbox"),
        );
        h.insert(
            "content-disposition",
            HeaderValue::from_str(&format!("attachment; filename=\"artifact-{id}.bin\""))
                .map_err(|_| Error::bad("Artifact ID is invalid"))?,
        );
        for (key, value) in [
            ("x-artifact-total-bytes", total.to_string()),
            ("x-artifact-offset", offset.to_string()),
            (
                "x-artifact-truncated",
                if end < total { "true" } else { "false" }.into(),
            ),
        ] {
            h.insert(key, HeaderValue::from_str(&value).unwrap());
        }
        Ok(response)
    }
}
