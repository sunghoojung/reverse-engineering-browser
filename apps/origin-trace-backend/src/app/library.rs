//! The researcher's own documents: the API Collection and the Analyst
//! library, read whole and tagged by generation and content.

use super::App;
use super::response::{etag_json, matches_etag, not_modified};
use crate::{
    durable,
    error::{Error, Result},
};
use axum::{
    http::{HeaderMap, HeaderValue},
    response::{IntoResponse, Response},
};
use serde_json::Value;
use sha2::Digest;

/// The tag of one stored state. A store replaced outside this backend can
/// repeat a generation; its content still tells the two apart.
fn tag(analyst: bool, value: &Value) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    format!(
        "\"{}-{}-{}\"",
        if analyst {
            "local-analyst"
        } else {
            "api-collection"
        },
        value["generation"],
        hex::encode(&sha2::Sha256::digest(bytes)[..8])
    )
}

impl App {
    /// Replaces the Analyst library or the API Collection. The answer is the
    /// stored state with the tag the next read of it sends, so the page that
    /// saved it is not sent the same state again.
    pub(super) async fn library_save(&self, analyst: bool, request: Value) -> Result<Response> {
        let store = if analyst {
            self.workspace.clone()
        } else {
            self.collection.clone()
        };
        let (value, tag) = self
            .blocking(move || {
                store.replace(&request).map(|value| {
                    let tag = tag(analyst, &value);
                    (value, tag)
                })
            })
            .await?;
        let mut response = axum::Json(value).into_response();
        response
            .headers_mut()
            .insert("etag", HeaderValue::from_str(&tag).unwrap());
        Ok(response)
    }
    pub(super) async fn library_route(&self, path: &str, headers: &HeaderMap) -> Result<Response> {
        let etag;
        let value = {
            let analyst = path.ends_with("local-analyst");
            let store = if analyst {
                self.workspace.clone()
            } else {
                self.collection.clone()
            };
            // An unchanged library file answers its last ETag without a
            // read. The state is taken before the read below, so a write
            // racing that read leaves a stale state and the next poll reads.
            let before = analyst.then(|| crate::wasm_names::fingerprint(&store.path));
            if let Some(state) = before
                && let Some((cached, tag)) = self.analyst_etag.lock().unwrap().as_ref()
                && *cached == state
                && state.is_some()
                && matches_etag(headers, Some(tag))
            {
                return Ok(not_modified(tag));
            }
            // These are the researcher's own documents, read whole. Do not
            // wait behind VM analysis or Wasm inspection, which hold the
            // shared reader permits.
            let name = durable::short(&store.path);
            let (value, tag) = tokio::task::spawn_blocking(move || {
                store.load().map(|value| {
                    let tag = tag(analyst, &value);
                    (value, tag)
                })
            })
            .await
            .map_err(|e| Error::new(500, e.to_string()))?
            .map_err(|e| {
                Error::storage(format!(
                    "{}. {} is left as it is: give your user read access to it, put a good copy in its place, or move it aside to start with an empty one.",
                    e.message.trim_end_matches('.'),
                    name.display()
                ))
            })?;
            etag = Some(tag);
            if let (Some(state), Some(tag)) = (before, etag.as_ref()) {
                *self.analyst_etag.lock().unwrap() = Some((state, tag.clone()));
            }
            value
        };
        etag_json(value, headers, etag)
    }
}
