//! JavaScript invocation sites: resolving a name or offset in a retained
//! script, and the saved set with what this session retained and arms.

use super::{App, Query};
use crate::{
    error::{Error, Result},
    evidence, js_invocation_sites, validation,
};
use serde_json::{Value, json};

/// Script-text digests kept by content SHA-256 before the cache starts over:
/// a few MiB, so listing saved sites reads each script version once.
const TEXT_DIGESTS: usize = 65_536;

impl App {
    pub(super) async fn invocation_site_resolve_route(&self, q: Query) -> Result<Value> {
        q.only(&["session_id", "artifact_id", "name", "byte_offset"], &[])?;
        let target = js_invocation_sites::Target::from_fields(
            q.one("name")?.map(|name| json!(name)).as_ref(),
            match q.one("byte_offset")? {
                Some(_) => Some(json!(q.number("byte_offset", None, 32, false)?)),
                None => None,
            }
            .as_ref(),
        )?;
        Ok(self
            .resolve_invocation_site(
                q.required("session_id")?,
                q.required("artifact_id")?,
                &target,
                None,
            )
            .await?
            .0)
    }
    /// Resolves a name or byte offset in one exact retained artifact to one
    /// site, or to a refusal with its candidates. Identity is never inferred
    /// from a URL. Returns the document and the artifact record.
    pub(super) async fn resolve_invocation_site(
        &self,
        session: &str,
        id: &str,
        target: &js_invocation_sites::Target,
        label: Option<&str>,
    ) -> Result<(Value, Value)> {
        validation::canonical(&json!(session), 64, false, "session_id")?;
        validation::canonical(&json!(id), 64, false, "artifact_id")?;
        let artifact = self.find_artifact(id).await?;
        if artifact["session_id"] != session {
            return Err(Error::new(
                404,
                "Artifact not found in the requested session",
            ));
        }
        if artifact["kind"] != "javascript" {
            return Err(Error::bad("Artifact is not JavaScript"));
        }
        let root = self.options.artifacts.clone();
        let record = artifact.clone();
        let raw = self
            .blocking(move || evidence::read(&root, &record))
            .await?;
        // The verified bytes' SHA-256 keys the kept index, so a later query
        // over the same artifact is answered without parsing it again.
        let index = self
            .deobfuscator
            .invocation_index(
                artifact["sha256"].as_str().unwrap_or_default(),
                js_invocation_sites::indexed_text(&raw)?,
            )
            .await?;
        let response = js_invocation_sites::answer(&raw, target, &index)?;
        js_invocation_sites::validate_worker(&raw, target, &response)?;
        let store = self.invocation_sites.clone();
        let saved = tokio::task::spawn_blocking(move || store.load())
            .await
            .map_err(|e| Error::new(500, e.to_string()))??;
        let document = js_invocation_sites::resolution(
            &raw,
            &artifact,
            target,
            &response,
            label,
            &saved,
            self.invocation_session.applies(),
        )?;
        Ok((document, artifact))
    }
    /// The saved set, whether this session retained each saved version, and
    /// what this capture arms. A live capture follows the set it reads here,
    /// so every change through these routes, and any other writer's change
    /// at the next listing, reaches the running capture.
    pub(super) async fn invocation_site_set(&self) -> Result<Value> {
        let store = self.invocation_sites.clone();
        let session = self.invocation_session.clone();
        let saved = tokio::task::spawn_blocking(move || {
            let saved = store.load()?;
            session.follow(&saved);
            Ok::<_, Error>(saved)
        })
        .await
        .map_err(|e| Error::new(500, e.to_string()))??;
        let root = self.options.artifacts.clone();
        let digests = self.text_digests.clone();
        let listed = saved.clone();
        let _lookup = self.artifact_lookup.lock().await;
        let retained = self
            .blocking(move || {
                let deadline = std::time::Instant::now() + crate::artifact_lookup::LOOKUP_DEADLINE;
                listed
                    .iter()
                    .map(|saved| {
                        // Every retained version of the script, from the whole
                        // manifest: its exact bytes, or its URL.
                        let artifacts = crate::artifact_lookup::scripts(
                            &root,
                            &saved.site.artifact_sha256,
                            saved.source_url.as_deref(),
                            deadline,
                        )?;
                        Ok(js_invocation_sites::retained(
                            saved,
                            &artifacts,
                            |artifact| {
                                // Digests are cached by content SHA-256, which never changes.
                                let sha = artifact["sha256"].as_str()?.to_owned();
                                if let Some(known) = digests.lock().ok()?.get(&sha) {
                                    return Some(known.clone());
                                }
                                let raw = evidence::read(&root, artifact).ok()?;
                                let digest = js_invocation_sites::text_digest(&raw)?;
                                let mut cache = digests.lock().ok()?;
                                if cache.len() >= TEXT_DIGESTS {
                                    cache.clear();
                                }
                                cache.insert(sha, digest.clone());
                                Some(digest)
                            },
                        ))
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .await?;
        Ok(js_invocation_sites::set_document(
            &saved,
            retained,
            &self.invocation_session,
        ))
    }
}
