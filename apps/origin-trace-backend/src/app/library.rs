//! The researcher's own documents: the API Collection and the Analyst
//! library, read whole and tagged by generation and content.

use super::App;
use super::response::{etag_json, matches_etag, not_modified};
use crate::{
    durable,
    error::{Error, Result},
};
use axum::{http::HeaderMap, response::Response};
use sha2::Digest;

impl App {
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
            let (value, digest) = tokio::task::spawn_blocking(move || {
                store.load().map(|value| {
                    // A store replaced outside this backend can repeat a
                    // generation; its content still tells them apart.
                    let bytes = serde_json::to_vec(&value).unwrap_or_default();
                    let digest = hex::encode(&sha2::Sha256::digest(bytes)[..8]);
                    (value, digest)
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
            etag = Some(format!(
                "\"{}-{}-{digest}\"",
                if path.ends_with("api-collection") {
                    "api-collection"
                } else {
                    "local-analyst"
                },
                value["generation"]
            ));
            if let (Some(state), Some(tag)) = (before, etag.as_ref()) {
                *self.analyst_etag.lock().unwrap() = Some((state, tag.clone()));
            }
            value
        };
        etag_json(value, headers, etag)
    }
}
