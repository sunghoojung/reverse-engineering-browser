//! Scripts and Wasm modules by the network response that created them. Such a
//! response has no `response_body` record: the source artifact is its body
//! (protocol/native-network-v3.md, "Bodies the proxy never sees").
use rusqlite::params;
use serde_json::Value;
use std::{path::Path, time::Instant};

use super::{ArtifactIndex, index, lock};
use crate::{
    error::Result,
    index_db::{self, SqlResult},
};

/// The validated script and module records that the `response_started` record
/// `creator` of `session` created: the body of that response, which has no
/// `response_body` record of its own.
pub fn response_sources(
    root: &Path,
    session: u64,
    creator: u64,
    deadline: Instant,
) -> Result<Vec<Value>> {
    let index = index(root);
    let mut index = lock(&index);
    index.response_sources(session, creator, deadline)
}

/// The session and creating event of a script or module record that a network
/// response created.
fn response_source(value: &Value) -> Option<(u64, u64)> {
    (matches!(value["kind"].as_str(), Some("javascript" | "wasm"))
        && value["capture_origin"] == "network_response")
        .then(|| {
            let id = |key: &str| value[key].as_str().and_then(|text| text.parse().ok());
            Some((id("session_id")?, id("creator_event_id")?))
        })
        .flatten()
        .filter(|(_, creator)| *creator != 0)
}

/// Keeps a script or module record a network response created.
pub(super) fn fold(
    transaction: &rusqlite::Transaction<'_>,
    value: &Value,
    start: u64,
    end: u64,
) -> Result<()> {
    let Some((session, creator)) = response_source(value) else {
        return Ok(());
    };
    transaction
        .prepare_cached(
            "INSERT INTO responses(session, creator, start, end) VALUES (?1, ?2, ?3, ?4)",
        )
        .sql()?
        .execute(params![
            index_db::key(session),
            index_db::key(creator),
            start as i64,
            end as i64
        ])
        .sql()?;
    Ok(())
}

impl ArtifactIndex {
    fn response_sources(
        &mut self,
        session: u64,
        creator: u64,
        deadline: Instant,
    ) -> Result<Vec<Value>> {
        let Some(mut ready) = self.ready(deadline)? else {
            return Ok(Vec::new());
        };
        let ranges: Vec<(i64, i64)> = self
            .index
            .sidecar()
            .connection()
            .prepare_cached(
                "SELECT start, end FROM responses WHERE session = ?1 AND creator = ?2 ORDER BY start",
            )
            .sql()?
            .query_map(
                params![index_db::key(session), index_db::key(creator)],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .sql()?
            .collect::<rusqlite::Result<_>>()
            .sql()?;
        let mut sources = ranges
            .into_iter()
            .map(|(start, end)| self.row(&mut ready.file, start, end))
            .collect::<Result<Vec<_>>>()?;
        sources.extend(ready.unterminated);
        // The unterminated record is no row yet, and a row must still say so.
        sources.retain(|value| response_source(value) == Some((session, creator)));
        Ok(sources)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifact_lookup::LOOKUP_DEADLINE;
    use serde_json::json;
    use std::fs;

    #[test]
    fn a_response_finds_the_scripts_and_modules_it_created() {
        let root = tempfile::tempdir().unwrap();
        let line = |id: u64, session: &str, creator: &str, kind: &str, origin: &str| {
            let hash = "a".repeat(64);
            let context = if origin == "network_response" {
                "0"
            } else {
                "1"
            };
            json!({"protocol_version":1,"artifact_id":id.to_string(),"session_id":session,
                "navigation_id":"1","frame_id":"1","parent_artifact_id":"0",
                "creator_event_id":creator,"execution_context_id":context,"capture_origin":origin,
                "kind":kind,"url":"https://synthetic.invalid/source","mime_type":"text/plain",
                "byte_size":1,"sha256":hash,"sensitive":false,
                "content_path":format!("blobs/{hash}.bin")})
            .to_string()
        };
        // The last record still lacks its newline, as while a session runs.
        fs::write(
            root.path().join("manifest.jsonl"),
            [
                line(1, "7", "40", "javascript", "network_response"),
                line(2, "7", "41", "wasm", "network_response"),
                // Another session's response, and a script no response created.
                line(3, "8", "40", "javascript", "network_response"),
                line(4, "7", "40", "javascript", "dynamic_javascript"),
                line(5, "7", "42", "javascript", "network_response"),
            ]
            .join("\n"),
        )
        .unwrap();
        let ids = |session: u64, creator: u64| -> Vec<String> {
            let deadline = Instant::now() + LOOKUP_DEADLINE;
            response_sources(root.path(), session, creator, deadline)
                .unwrap()
                .iter()
                .map(|value| value["artifact_id"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(ids(7, 40), ["1"]);
        assert_eq!(ids(7, 41), ["2"]);
        assert_eq!(ids(8, 40), ["3"]);
        assert_eq!(ids(7, 42), ["5"]);
        assert!(ids(8, 41).is_empty());
    }
}
