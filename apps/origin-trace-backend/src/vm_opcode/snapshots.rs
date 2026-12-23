//! Runtime bytecode snapshots linked to an interpreter artifact, and the
//! captured module bytes of its dispatch instruction. Admission validates a
//! snapshot manifest record before it is read; the workspace lists every
//! linked snapshot with a bounded inline preview.
use crate::{
    error::{Error, Result},
    evidence,
    vm::identity::id,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
};

/// The inline window of each runtime snapshot. The snapshot artifact itself
/// is stored whole and Sources reads all of it.
const SNAPSHOT_PREVIEW_BYTES: usize = 4096;

/// The manifest's snapshot and adapter artifacts, found by their own ID and by
/// the artifact they name as parent.
#[derive(Default)]
pub(crate) struct SnapshotArtifacts {
    artifacts: Vec<Value>,
    /// None where two artifacts share the ID.
    by_id: HashMap<u64, Option<usize>>,
    by_parent: HashMap<u64, Vec<usize>>,
}

impl SnapshotArtifacts {
    pub(crate) fn new(artifacts: Vec<Value>) -> Self {
        let mut index = Self::default();
        for (at, artifact) in artifacts.iter().enumerate() {
            if let Some(id) = id(&artifact["artifact_id"]) {
                index
                    .by_id
                    .entry(id)
                    .and_modify(|known| *known = None)
                    .or_insert(Some(at));
            }
            if let Some(parent) = id(&artifact["parent_artifact_id"]) {
                index.by_parent.entry(parent).or_default().push(at);
            }
        }
        index.artifacts = artifacts;
        index
    }

    /// The artifact with this ID, when only one has it.
    pub(super) fn only(&self, id: u64) -> Option<&Value> {
        (*self.by_id.get(&id)?).map(|at| &self.artifacts[at])
    }

    fn children(&self, parent: u64) -> impl Iterator<Item = &Value> {
        self.by_parent
            .get(&parent)
            .into_iter()
            .flatten()
            .map(|at| &self.artifacts[*at])
    }
}

pub(crate) fn is_snapshot_candidate(value: &Value) -> bool {
    value["kind"] == "bytecode_buffer" || value["capture_origin"] == "runtime_typed_array"
}

pub(crate) fn validate_snapshot_artifact(value: &Value) -> Result<()> {
    if value["capture_origin"] == "native_wasm_guest" {
        return evidence::validate_artifact(&mut value.clone());
    }
    let identifiers = [
        "artifact_id",
        "session_id",
        "navigation_id",
        "frame_id",
        "parent_artifact_id",
        "creator_event_id",
        "execution_context_id",
    ];
    let hash = value["sha256"].as_str().unwrap_or("");
    let valid = value["protocol_version"] == 1
        && identifiers
            .iter()
            .all(|key| evidence::canonical(&value[*key], 64, false))
        && value["execution_context_id"] != "0"
        && value["kind"] == "bytecode_buffer"
        && value["capture_origin"] == "runtime_typed_array"
        && value["url"].as_str().is_some_and(|text| !text.is_empty())
        && value["mime_type"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
        && value["byte_size"].as_u64().is_some()
        && value["sensitive"] == false
        && hash.len() == 64
        && hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        && value["content_path"] == format!("blobs/{hash}.bin");
    if !valid {
        return Err(Error::new(
            500,
            "The VM snapshot manifest contains a malformed record",
        ));
    }
    Ok(())
}

pub(super) fn snapshots(
    root: &Path,
    interpreter: &Value,
    artifacts: &SnapshotArtifacts,
) -> (Vec<Value>, Vec<Value>) {
    let linked = id(&interpreter["artifact_id"])
        .into_iter()
        .flat_map(|parent| artifacts.children(parent))
        .filter(|artifact| {
            // `preview_hex` returns these bytes, and a manifest link alone must
            // not turn a body or header block into an interpreter snapshot.
            artifact["sensitive"] == false
                && artifact["kind"] != "wasm_guest_adapter"
                && artifact["parent_artifact_id"] != "0"
                && artifact["parent_artifact_id"] == interpreter["artifact_id"]
                && artifact["session_id"] == interpreter["session_id"]
                && artifact["navigation_id"] == interpreter["navigation_id"]
                && artifact["frame_id"] == interpreter["frame_id"]
        })
        .collect::<Vec<_>>();
    // Every linked snapshot is listed; producers before 2.21.0 kept 16.
    let snapshots = linked
        .into_iter()
        .map(
            |artifact| match evidence::verified_range(root, artifact, 0, SNAPSHOT_PREVIEW_BYTES) {
                Ok(bytes) => json!({
                    "artifact_id": artifact["artifact_id"],
                    "origin": if artifact["capture_origin"] == "native_wasm_guest" { "native-wasm-guest" } else { "runtime-typed-array" },
                    "sha256": artifact["sha256"],
                    "byte_count": artifact["byte_size"],
                    "preview_hex": hex::encode(&bytes),
                    "truncated": artifact["byte_size"].as_u64().unwrap_or(0) > bytes.len() as u64,
                    "unavailable_reason": null,
                }),
                Err(error) => {
                    let reason = bounded_text(
                        format!("Runtime snapshot bytes are unavailable: {}", error.message),
                        240,
                    );
                    json!({
                        "artifact_id": artifact["artifact_id"],
                        "origin": if artifact["capture_origin"] == "native_wasm_guest" { "native-wasm-guest" } else { "runtime-typed-array" },
                        "sha256": artifact["sha256"],
                        "byte_count": artifact["byte_size"],
                        "preview_hex": null,
                        "truncated": false,
                        "unavailable_reason": reason,
                    })
                }
            },
        )
        .collect();
    (snapshots, Vec::new())
}

/// At most `bytes` UTF-8 bytes of `text`, cut on a character boundary: the
/// bound the viewer checks.
fn bounded_text(mut text: String, bytes: usize) -> String {
    if text.len() > bytes {
        let mut end = bytes;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// Bytes of the dispatch instruction shared by the most handlers, whole since
/// producer 2.21.0 (earlier producers kept 4096). Preserve its module-relative
/// offset separately from runtime bytecode snapshots.
pub(super) fn captured_module_preview(
    artifact: &Value,
    bytes: &[u8],
    handlers: &[Value],
) -> Option<Value> {
    let mut counts = BTreeMap::<(u64, u64), usize>::new();
    for handler in handlers {
        let Some(offset) = handler["source"]["byte_offset"].as_u64() else {
            continue;
        };
        let Some(size) = handler["source"]["byte_size"].as_u64() else {
            continue;
        };
        if size == 0 {
            continue;
        }
        *counts.entry((offset, size)).or_default() += 1;
    }
    // Most handlers, then the lowest offset.
    let ((offset, size), _) = counts.iter().max_by_key(|((offset, size), count)| {
        (*count, std::cmp::Reverse(*offset), std::cmp::Reverse(*size))
    })?;
    let start = usize::try_from(*offset).ok()?;
    let full = usize::try_from(*size).ok()?;
    let end = start.checked_add(full)?;
    let slice = bytes.get(start..end)?;
    Some(json!({
        "artifact_id": artifact["artifact_id"],
        "byte_offset": offset,
        "byte_count": slice.len(),
        "preview_hex": hex::encode(slice),
        "truncated": false,
    }))
}
