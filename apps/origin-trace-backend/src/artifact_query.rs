//! Filtered, cursor-paged reads of the artifact manifest, with the same
//! scanner and cursor rules as filtered event reads. Records are validated
//! exactly as `/api/artifacts` validates them and keep only public fields.
use crate::{
    app::Query,
    error::{Error, Result},
    event_query::{self, Cursor, Page},
    evidence::{self, ARTIFACT_KINDS},
};
use serde_json::{Map, Value, json};
use std::{collections::HashSet, path::Path};

/// The longest manifest record: its URL, at most url::kMaxURLChars (2 MiB,
/// include/reb/artifact.hpp kMaxArtifactUrlBytes), and its MIME type, at most
/// 255 bytes, each byte JSON-escaped to at most six, and the other fields.
pub const MANIFEST_RECORD_BYTES: usize = 6 * (2 * 1024 * 1024 + 255) + 1024;
const ID_FIELDS: [&str; 5] = [
    "artifact_id",
    "session_id",
    "navigation_id",
    "frame_id",
    "execution_context_id",
];
pub const ARTIFACT_QUERY_KEYS: [&str; 10] = [
    "kind",
    "artifact_id",
    "session_id",
    "navigation_id",
    "frame_id",
    "execution_context_id",
    "sha256",
    "host",
    "after",
    "before",
];

#[derive(Default)]
pub struct ArtifactFilter {
    kinds: Vec<String>,
    ids: Vec<(&'static str, u64)>,
    sha256: Option<String>,
    host: Option<String>,
}
impl ArtifactFilter {
    pub fn parse(q: &Query) -> Result<Self> {
        let mut filter = Self::default();
        if let Some(text) = q.one("kind")? {
            filter.kinds = event_query::names(text, "kind")?;
            if !(filter.kinds.iter()).all(|kind| ARTIFACT_KINDS.contains(&kind.as_str())) {
                return Err(event_query::no_such("kind", ARTIFACT_KINDS));
            }
        }
        for field in ID_FIELDS {
            if q.one(field)?.is_some() {
                filter.ids.push((field, q.number(field, None, 64, false)?));
            }
        }
        if let Some(text) = q.one("sha256")? {
            if text.len() != 64
                || !text
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            {
                return Err(Error::bad(
                    "sha256 must be 64 lowercase hexadecimal characters",
                ));
            }
            filter.sha256 = Some(text.to_owned());
        }
        if let Some(text) = q.one("host")? {
            let host = text.to_ascii_lowercase();
            if host.is_empty()
                || host.len() > 253
                || !host
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".-:[]_".contains(&byte))
            {
                return Err(Error::bad(
                    "host must be a URL host name such as example.com",
                ));
            }
            filter.host = Some(host);
        }
        Ok(filter)
    }
    pub(crate) fn matches(&self, artifact: &Value) -> bool {
        let host = || {
            artifact["url"]
                .as_str()
                .and_then(|url| url::Url::parse(url).ok())
                .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        };
        (self.kinds.is_empty()
            || artifact["kind"]
                .as_str()
                .is_some_and(|kind| self.kinds.iter().any(|k| k == kind)))
            && self.ids.iter().all(|(field, value)| {
                artifact[*field]
                    .as_str()
                    .and_then(|text| text.parse::<u64>().ok())
                    == Some(*value)
            })
            && self
                .sha256
                .as_ref()
                .is_none_or(|digest| artifact["sha256"] == digest.as_str())
            && self
                .host
                .as_ref()
                .is_none_or(|expected| host().as_deref() == Some(expected.as_str()))
    }
    pub fn echo(&self) -> Value {
        let mut object = Map::new();
        if !self.kinds.is_empty() {
            object.insert("kind".into(), json!(self.kinds));
        }
        for (field, value) in &self.ids {
            object.insert((*field).into(), json!(value.to_string()));
        }
        if let Some(digest) = &self.sha256 {
            object.insert("sha256".into(), json!(digest));
        }
        if let Some(host) = &self.host {
            object.insert("host".into(), json!(host));
        }
        Value::Object(object)
    }
}

/// Parses, validates and publicly projects one manifest record. A line that is
/// no record, or one that repeats an artifact ID inside the scanned scope, is
/// counted and left out, so it hides nothing else.
pub fn visitor<'a>(
    seen: &'a mut HashSet<String>,
    left_out: &'a mut u64,
    mut select: impl FnMut(&Value) -> bool + 'a,
) -> impl FnMut(&[u8]) -> Result<Option<Value>> + 'a {
    move |line| {
        let artifact = (line.len() <= MANIFEST_RECORD_BYTES)
            .then(|| serde_json::from_slice::<Value>(line).ok())
            .flatten()
            .and_then(|mut artifact| {
                evidence::validate_artifact(&mut artifact).ok()?;
                seen.insert(artifact["artifact_id"].as_str()?.to_owned())
                    .then_some(artifact)
            });
        let Some(artifact) = artifact else {
            *left_out += 1;
            return Ok(None);
        };
        let artifact = evidence::public_artifact(&artifact);
        Ok(select(&artifact).then_some(artifact))
    }
}

/// One page, and how many of its lines were left out.
pub fn read(
    root: &Path,
    filter: &ArtifactFilter,
    cursor: Cursor,
    limit: usize,
) -> Result<(Page, u64)> {
    let mut seen = HashSet::new();
    let mut left_out = 0;
    let page = event_query::read_page(
        &root.join("manifest.jsonl"),
        cursor,
        limit,
        event_query::SCAN_BYTES,
        MANIFEST_RECORD_BYTES,
        visitor(&mut seen, &mut left_out, |artifact| {
            filter.matches(artifact)
        }),
    )?;
    Ok((page, left_out))
}

pub fn query_document(
    page: &Page,
    left_out: u64,
    filter: &ArtifactFilter,
    cursor: Cursor,
    limit: usize,
) -> Value {
    let direction = if matches!(cursor, Cursor::After(_)) {
        "forward"
    } else {
        "backward"
    };
    let mut query = page.paging(direction, limit);
    query["filters"] = filter.echo();
    query["scope"] = json!(page.scope());
    query["scan_start"] = json!(page.scan_start.to_string());
    query["scan_end"] = json!(page.scan_end.to_string());
    query["malformed_lines"] = json!(left_out);
    query
}
