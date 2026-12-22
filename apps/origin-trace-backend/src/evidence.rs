use crate::{
    artifact_query::MANIFEST_RECORD_BYTES,
    error::{Code, Error, Result},
    validation,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{File, OpenOptions},
    io::Read,
    path::Path,
};

mod blobs;
mod identity;

pub use blobs::{Blobs, VerifiedReader, verified_range, verified_range_cancellable};
pub(crate) use identity::observed_identity;
pub use identity::resource_etag;

pub const PUBLIC_ARTIFACT_FIELDS: [&str; 15] = [
    "protocol_version",
    "artifact_id",
    "session_id",
    "navigation_id",
    "frame_id",
    "parent_artifact_id",
    "creator_event_id",
    "execution_context_id",
    "capture_origin",
    "kind",
    "url",
    "mime_type",
    "byte_size",
    "sha256",
    "sensitive",
];
pub fn canonical(value: &Value, bits: u32, nonzero: bool) -> bool {
    validation::canonical(value, bits, nonzero, "Identifier").is_ok()
}
pub fn public_artifact(artifact: &Value) -> Value {
    json!(
        artifact
            .as_object()
            .map(|object| object
                .iter()
                .filter(|(key, _)| PUBLIC_ARTIFACT_FIELDS.contains(&key.as_str()))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect::<serde_json::Map<_, _>>())
            .unwrap_or_default()
    )
}
/// The whole verified content of one artifact. Analysis reads use this: the
/// manifest's byte size is the only size, the read is sized to it up front,
/// and the bytes are hashed before any of them are interpreted.
pub fn read(root: &Path, artifact: &Value) -> Result<Vec<u8>> {
    content(root, artifact, usize::MAX)
}
/// Opens the stored file of an artifact, if it has the size its record says.
fn open_content(root: &Path, artifact: &Value) -> Result<(File, u64)> {
    let root = root.canonicalize()?;
    let path = root
        .join(
            artifact["content_path"]
                .as_str()
                .ok_or_else(|| Error::new(500, "Malformed artifact content path"))?,
        )
        .canonicalize()?;
    if !path.starts_with(&root) || !path.is_file() {
        return Err(Error::new(
            500,
            "Artifact content path escapes the artifact store",
        ));
    }
    let file = regular_file(&path)?;
    let size = file.metadata()?.len();
    if size != artifact["byte_size"].as_u64().unwrap_or(u64::MAX) {
        return Err(Error::new(500, "Artifact content byte size is invalid")
            .with_code(Code::ArtifactIntegrity));
    }
    Ok((file, size))
}
fn check_digest(digest: impl AsRef<[u8]>, artifact: &Value) -> Result<()> {
    if hex::encode(digest) != artifact["sha256"].as_str().unwrap_or("") {
        return Err(
            Error::new(500, "Artifact content hash is invalid").with_code(Code::ArtifactIntegrity)
        );
    }
    Ok(())
}
/// Opens an artifact once its bytes were checked as `read` checks them, holding
/// at most `piece` of them at a time. `visit` is called with each piece.
pub(crate) fn verified(
    root: &Path,
    artifact: &Value,
    piece: usize,
    visit: &mut dyn FnMut(&[u8]),
) -> Result<File> {
    let (file, _) = open_content(root, artifact)?;
    let mut digest = Sha256::new();
    let mut bytes = Vec::with_capacity(piece);
    while (&file).take(piece as u64).read_to_end(&mut bytes)? > 0 {
        digest.update(&bytes);
        visit(&bytes);
        bytes.clear();
    }
    check_digest(digest.finalize(), artifact)?;
    Ok(file)
}
pub fn content(root: &Path, artifact: &Value, maximum: usize) -> Result<Vec<u8>> {
    let (file, expected) = open_content(root, artifact)?;
    let mut bytes = Vec::with_capacity(usize::try_from(expected).unwrap_or(0).min(maximum));
    file.take((maximum as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > maximum {
        return Err(Error::bad("Artifact content exceeds its byte limit"));
    }
    check_digest(Sha256::digest(&bytes), artifact)?;
    Ok(bytes)
}

pub(crate) fn regular_file(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("Evidence must be a regular file"));
    }
    Ok(file)
}

fn is_network_request_artifact(artifact: &Value) -> bool {
    matches!(
        artifact["kind"].as_str(),
        Some(
            "request_body"
                | "request_target"
                | "request_headers"
                | "response_headers"
                | "cookie_list"
        )
    )
}

pub fn validate_artifact(artifact: &mut Value) -> Result<()> {
    let valid = artifact["protocol_version"] == 1
        && [
            "artifact_id",
            "session_id",
            "navigation_id",
            "frame_id",
            "parent_artifact_id",
            "creator_event_id",
        ]
        .iter()
        .all(|k| canonical(&artifact[k], 64, false))
        && [
            "javascript",
            "wasm",
            "source_map",
            "response_body",
            "canvas_data_url",
            "bytecode_buffer",
            "wasm_guest_adapter",
            "request_body",
            "request_target",
            "request_headers",
            "response_headers",
            "cookie_list",
            "stack",
            "wasm_error",
        ]
        .contains(&artifact["kind"].as_str().unwrap_or(""))
        && artifact["url"].as_str().is_some_and(|s| !s.is_empty())
        && artifact["mime_type"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
        && artifact["byte_size"].as_u64().is_some()
        && artifact["sensitive"].as_bool().is_some();
    let hash = artifact["sha256"].as_str().unwrap_or("");
    if !valid
        || hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || artifact["content_path"] != format!("blobs/{hash}.bin")
        || artifact["sensitive"]
            != matches!(
                artifact["kind"].as_str(),
                Some(
                    "response_body"
                        | "canvas_data_url"
                        | "request_body"
                        | "request_target"
                        | "request_headers"
                        | "response_headers"
                        | "cookie_list"
                )
            )
    {
        return Err(Error::new(
            500,
            "The artifact manifest contains a malformed record",
        ));
    }
    if artifact.get("execution_context_id").is_some() || artifact.get("capture_origin").is_some() {
        let origin = artifact["capture_origin"].as_str().unwrap_or("");
        if !canonical(&artifact["execution_context_id"], 64, false)
            || ![
                "unknown",
                "network_response",
                "dynamic_javascript",
                "webassembly_compile",
                "webassembly_module",
                "webassembly_instantiate",
                "canvas_to_data_url",
                "runtime_typed_array",
                "runtime_allocating_script",
                "native_wasm_guest",
                "network_request",
                "request_stack",
                "stack_script",
                "compiled_script",
                "webassembly_streaming",
                "webassembly_embedder_compile",
                "webassembly_imported",
                "webassembly_deserialized",
                "webassembly_validate",
                "shields_injected",
            ]
            .contains(&origin)
            || (artifact["kind"] == "wasm_guest_adapter" && origin != "native_wasm_guest")
            || (origin == "native_wasm_guest"
                && (!matches!(
                    artifact["kind"].as_str(),
                    Some("bytecode_buffer" | "wasm_guest_adapter")
                ) || [
                    "frame_id",
                    "parent_artifact_id",
                    "creator_event_id",
                    "execution_context_id",
                ]
                .iter()
                .any(|k| !canonical(&artifact[*k], 64, true))))
            || (matches!(
                origin,
                "dynamic_javascript"
                    | "runtime_allocating_script"
                    | "stack_script"
                    | "compiled_script"
                    | "shields_injected"
            ) && (artifact["kind"] != "javascript" || artifact["execution_context_id"] == "0"))
            // Request stack frames and the sources a stack named, native-network-v3.md.
            || ((artifact["kind"] == "stack") != (origin == "request_stack"))
            || (matches!(origin, "request_stack" | "stack_script")
                && (artifact["execution_context_id"] == "0"
                    || artifact["creator_event_id"] == "0"))
            || (origin.starts_with("webassembly_")
                && (!matches!(artifact["kind"].as_str(), Some("wasm" | "wasm_error"))
                    || artifact["execution_context_id"] == "0"))
            // The error text of a refused module belongs to its record.
            || (artifact["kind"] == "wasm_error"
                && (!origin.starts_with("webassembly_") || artifact["creator_event_id"] == "0"))
            || (origin == "canvas_to_data_url"
                && (artifact["kind"] != "canvas_data_url"
                    || artifact["execution_context_id"] != "0"))
            || (origin == "runtime_typed_array"
                && (artifact["kind"] != "bytecode_buffer"
                    || artifact["execution_context_id"] == "0"))
            // Request content and header blocks are created by one browser
            // network record (native-network-v2.md and v3).
            || (is_network_request_artifact(artifact) != (origin == "network_request"))
            || (origin == "network_request"
                && (artifact["execution_context_id"] != "0"
                    || artifact["creator_event_id"] == "0"))
        {
            return Err(Error::new(
                500,
                "The artifact manifest contains a malformed record",
            ));
        }
    } else {
        if artifact["kind"] == "wasm_guest_adapter"
            || is_network_request_artifact(artifact)
            || artifact["kind"] == "stack"
            || artifact["kind"] == "wasm_error"
        {
            return Err(Error::new(500, "Native artifact origin is missing"));
        }
        artifact["execution_context_id"] = json!("0");
        artifact["capture_origin"] = json!("unknown");
    }
    Ok(())
}

/// The validated manifest record of `id`, from the index of the whole
/// manifest (`artifact_lookup`), so a record of any age is found.
pub fn find_artifact(root: &Path, id: &str) -> Result<Value> {
    crate::artifact_lookup::find(
        root,
        id,
        std::time::Instant::now() + crate::artifact_lookup::LOOKUP_DEADLINE,
    )
}
/// The same answer from a complete scan, which the index must match.
#[cfg(test)]
pub(crate) fn scan_find_artifact(root: &Path, id: &str) -> Result<Value> {
    let mut selected = None;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    scan_manifest(root, usize::MAX, u64::MAX, deadline, |value| {
        if value["artifact_id"] == id {
            selected = Some(value);
        }
    })?;
    selected.ok_or_else(|| Error::new(404, "Artifact not found"))
}
/// The manifest records these events name by artifact ID, and any `also` selects.
pub fn artifacts_named(
    root: &Path,
    events: &[Value],
    also: impl Fn(&Value) -> bool,
) -> Result<Vec<Value>> {
    let named: BTreeSet<&str> = events
        .iter()
        .filter_map(|event| event["artifact_id"].as_str())
        .filter(|id| *id != "0")
        .collect();
    select_artifacts(root, |artifact| {
        artifact["artifact_id"]
            .as_str()
            .is_some_and(|id| named.contains(id))
            || also(artifact)
    })
}
/// Every validated manifest record `keep` selects, oldest first, from one complete scan.
pub fn select_artifacts(root: &Path, keep: impl Fn(&Value) -> bool) -> Result<Vec<Value>> {
    let mut selected = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    scan_manifest(root, usize::MAX, u64::MAX, deadline, |value| {
        if keep(&value) {
            selected.push(value);
        }
    })?;
    Ok(selected)
}
/// The validated manifest records after byte `offset`, a record boundary a
/// previous call returned, up to the last complete line, and the offset after
/// them. The manifest is append-only, so a reader that keeps its offset parses
/// each line once. A missing manifest has no records; an offset past the end
/// or inside a line is an error, since the file was replaced or truncated.
pub fn manifest_from(root: &Path, offset: u64) -> Result<(Vec<Value>, u64)> {
    use std::io::{BufRead, Seek, SeekFrom};
    let path = root.join("manifest.jsonl");
    let mut file = match regular_file(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && offset == 0 => {
            return Ok((Vec::new(), 0));
        }
        Err(e) => return Err(e.into()),
    };
    let length = file.metadata()?.len();
    let manifest_moved = || Error::new(409, "The artifact manifest was replaced or truncated");
    if offset > length {
        return Err(manifest_moved());
    }
    if offset > 0 {
        let mut before = [0u8; 1];
        file.seek(SeekFrom::Start(offset - 1))?;
        std::io::Read::read_exact(&mut file, &mut before)?;
        if before[0] != b'\n' {
            return Err(manifest_moved());
        }
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut reader = std::io::BufReader::new(file);
    let (mut records, mut at) = (Vec::new(), offset);
    loop {
        let mut bytes = Vec::new();
        let size = reader
            .by_ref()
            .take(MANIFEST_RECORD_BYTES as u64 + 1)
            .read_until(b'\n', &mut bytes)?;
        if size == 0 || bytes.last() != Some(&b'\n') {
            // The end, or a line still being written: read it next time.
            break;
        }
        if size > MANIFEST_RECORD_BYTES {
            return Err(Error::new(
                500,
                "The artifact manifest contains an oversized record",
            ));
        }
        at += size as u64;
        if bytes.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let mut value: Value = serde_json::from_slice(&bytes)
            .map_err(|_| Error::new(500, "The artifact manifest contains malformed JSON"))?;
        validate_artifact(&mut value)?;
        records.push(value);
    }
    Ok((records, at))
}

/// Validates every manifest record and visits each; a missing manifest has none.
fn scan_manifest(
    root: &Path,
    max_records: usize,
    max_bytes: u64,
    deadline: std::time::Instant,
    mut visit: impl FnMut(Value),
) -> Result<()> {
    use std::io::BufRead;
    let path = root.join("manifest.jsonl");
    let file = match regular_file(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let mut reader = std::io::BufReader::new(file);
    let mut seen = BTreeSet::new();
    let mut scanned = 0u64;
    let mut records = 0usize;
    loop {
        if std::time::Instant::now() >= deadline {
            return Err(Error::new(
                408,
                "Artifact manifest read exceeded its deadline",
            ));
        }
        let mut bytes = Vec::new();
        let size = reader
            .by_ref()
            .take(MANIFEST_RECORD_BYTES as u64 + 1)
            .read_until(b'\n', &mut bytes)?;
        scanned = scanned.saturating_add(size as u64);
        if size > 0 {
            records = records.saturating_add(1);
        }
        if scanned > max_bytes || records > max_records {
            return Err(
                Error::new(413, "Artifact manifest scan exceeds its resource limit")
                    .with_code(crate::error::Code::ResourceLimit),
            );
        }
        if size == 0 {
            break;
        }
        if size > MANIFEST_RECORD_BYTES {
            return Err(Error::new(
                500,
                "The artifact manifest contains an oversized record",
            ));
        }
        if bytes.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let mut value: Value = serde_json::from_slice(&bytes)
            .map_err(|_| Error::new(500, "The artifact manifest contains malformed JSON"))?;
        validate_artifact(&mut value)?;
        let identifier = value["artifact_id"].as_str().unwrap().to_owned();
        if !seen.insert(identifier) {
            return Err(Error::new(
                500,
                "The artifact manifest contains a duplicate artifact ID",
            ));
        }
        visit(value);
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) mod frozen;

/// Event clear participates in the same lifetime lease as both export and the
/// broker. Sidecars remain under that ownership until all truncations finish.
/// The first path is the event store; the rest are sidecars derived from it.
pub fn clear_stores(paths: &[std::path::PathBuf]) -> Result<()> {
    #[cfg(unix)]
    {
        let first = paths.first().ok_or_else(frozen::unavailable)?;
        let mut stores = Vec::new();
        for path in paths {
            if path == first || path.exists() {
                stores.push(frozen::Store::event(path, true)?);
            }
        }
        // Match every broker output guard, acquiring all before any truncation.
        let mut files = Vec::new();
        for (store, basename) in &stores {
            files.push(store.root.file(basename, true)?);
        }
        for (store, _) in &stores {
            store.verify()?;
        }
        for file in &files {
            file.verify()?;
        }
        // Derived sidecars go first. An interrupted clear then leaves events
        // with fewer derived records, never sidecars naming cleared events,
        // and clearing again finishes it.
        let sidecars = files.len() - 1;
        for (cleared, file) in files.iter().rev().enumerate() {
            file.truncate().map_err(|mut error| {
                if cleared > 0 {
                    error.message = format!(
                        "Clear stopped after emptying {cleared} of {sidecars} derived trace and signal stores: {}. Events were kept; clear again to finish.",
                        error.message.trim_end_matches('.')
                    );
                }
                error
            })?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = paths;
        Err(
            Error::new(503, "Safe evidence clear is unsupported on this platform")
                .with_code(crate::error::Code::DependencyUnavailable),
        )
    }
}

#[cfg(all(test, unix))]
mod frozen_tests;

#[cfg(test)]
mod tests;
