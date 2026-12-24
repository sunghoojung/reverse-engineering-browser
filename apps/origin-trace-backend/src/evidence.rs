use crate::{
    artifact_query::MANIFEST_RECORD_BYTES,
    durable,
    error::{Code, Error, Result},
    validation,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read},
    path::Path,
};

mod blobs;
mod identity;

pub use blobs::{Blobs, VerifiedReader, verified_range, verified_range_cancellable};
pub(crate) use identity::observed_identity;
pub use identity::resource_etag;

pub const PUBLIC_ARTIFACT_FIELDS: [&str; 16] = [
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
    "completion",
];
/// How the answer that carried a script or module ended when not with its last
/// byte (artifact-transfer-channel.md). A record of whole content names none.
pub(crate) const ARTIFACT_COMPLETIONS: [&str; 3] = ["aborted", "cancelled", "unobserved"];

/// Puts the completion of a record on a shorter answer that names it, so that
/// half a program says so wherever it is found.
pub(crate) fn copy_completion(artifact: &Value, answer: &mut Value) {
    if let Some(completion) = artifact.get("completion") {
        answer["completion"] = completion.clone();
    }
}

/// That these bytes may be only the start of a script or module, in the words
/// of the UI, or nothing if they are whole as far as the record says.
pub(crate) fn cut_short(artifact: &Value) -> Option<&'static str> {
    Some(match artifact["completion"].as_str()? {
        "aborted" => "Cut short: the answer broke off, so this may be only the start of the file.",
        "cancelled" => {
            "Cut short: the load was stopped, so this may be only the start of the file."
        }
        _ => "May be cut short: the end of the answer was not seen.",
    })
}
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
/// The stored file of an artifact, if it has the size its record says.
pub(crate) fn open_sized(root: &Path, artifact: &Value) -> Result<(File, u64)> {
    let file = open_content(root, artifact)?;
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
    let (file, _) = open_sized(root, artifact)?;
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
    let (file, expected) = open_sized(root, artifact)?;
    let mut bytes = Vec::with_capacity(usize::try_from(expected).unwrap_or(0).min(maximum));
    file.take((maximum as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > maximum {
        return Err(Error::bad("Artifact content exceeds its byte limit"));
    }
    check_digest(Sha256::digest(&bytes), artifact)?;
    Ok(bytes)
}

/// The file of one artifact's bytes, which must be inside the store.
pub(crate) fn open_content(root: &Path, artifact: &Value) -> Result<File> {
    let relative = artifact["content_path"]
        .as_str()
        .ok_or_else(|| Error::new(500, "Malformed artifact content path"))?;
    let path = root.join(relative);
    let resolved = |path: &Path| path.canonicalize().map_err(|error| named(path, error));
    let (root, path) = (resolved(root)?, resolved(&path)?);
    if !path.starts_with(&root) {
        return Err(escapes());
    }
    Ok(regular_file(&path)?)
}

/// A link or a folder where the store keeps the bytes of an artifact.
fn escapes() -> Error {
    Error::new(
        500,
        "Artifact content path escapes the artifact store: a link or a folder is where a capture stores a file, and no read follows it. Restore the file from another copy of the session.",
    )
    .with_code(Code::EvidenceUnavailable)
}

/// `error` with the file it is about, what a researcher can do and the code
/// for both, which `Error::from` gives back. The kind stays, so a caller still
/// knows a store that does not exist.
pub(crate) fn named(path: &Path, error: std::io::Error) -> std::io::Error {
    use std::io::ErrorKind;
    let name = durable::short(path);
    let name = name.display();
    let message = match error.kind() {
        ErrorKind::NotFound => {
            format!("{name} is missing. Restore it from another copy of the session.")
        }
        ErrorKind::PermissionDenied => format!(
            "{name} cannot be read: permission denied. Give your user read access to the file and its folder."
        ),
        _ => format!(
            "{name} cannot be read: {error}. If it stays so, restore it from another copy of the session."
        ),
    };
    std::io::Error::new(
        error.kind(),
        Error::new(500, message).with_code(Code::EvidenceUnavailable),
    )
}

pub(crate) fn regular_file(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = options.open(path).map_err(|error| named(path, error))?;
    if !file.metadata()?.is_file() {
        return Err(named(
            path,
            std::io::Error::other("evidence must be a regular file"),
        ));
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

/// Every kind the artifact receiver writes (`ArtifactKindName`). A manifest
/// record of another one is malformed.
pub const ARTIFACT_KINDS: [&str; 15] = [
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
    "websocket_messages",
];
/// Every capture origin it writes (`ArtifactCaptureOriginName`).
pub(crate) const CAPTURE_ORIGINS: [&str; 21] = [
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
    "websocket",
];

/// Whether an artifact's kind, sensitivity, capture origin and the records it
/// names go together, as the receiver checks them. A manifest record and the
/// metadata an evidence package makes of it are held to this one rule, so a
/// package takes what the store takes. A record from before capture origins has
/// a null `execution_context_id` and no other origin than `unknown`.
pub(crate) fn consistent_provenance(artifact: &Value) -> bool {
    let kind = artifact["kind"].as_str().unwrap_or("");
    let origin = artifact["capture_origin"].as_str().unwrap_or("");
    let named = |field: &str| canonical(&artifact[field], 64, true);
    let context = named("execution_context_id");
    let network_request = is_network_request_artifact(artifact);
    // Only a script or module that the network sent can have been cut.
    if artifact.get("completion").is_some_and(|completion| {
        !(ARTIFACT_COMPLETIONS.contains(&completion.as_str().unwrap_or(""))
            && matches!(kind, "javascript" | "wasm")
            && origin == "network_response")
    }) {
        return false;
    }
    // A log of WebSocket messages is sensitive only in a content session.
    if kind != "websocket_messages"
        && artifact["sensitive"]
            != (network_request || matches!(kind, "response_body" | "canvas_data_url"))
    {
        return false;
    }
    if artifact["execution_context_id"].is_null() {
        return origin == "unknown"
            && !network_request
            && !matches!(
                kind,
                "wasm_guest_adapter" | "stack" | "wasm_error" | "websocket_messages"
            );
    }
    if !canonical(&artifact["execution_context_id"], 64, false)
        || !CAPTURE_ORIGINS.contains(&origin)
    {
        return false;
    }
    // Request content and header blocks are created by one browser network
    // record (native-network-v2.md and v3), request stack frames and the
    // sources a stack named by the stack's record (native-network-v3.md), and
    // the error text of a refused module belongs to its record.
    let own_origin = (kind == "stack") == (origin == "request_stack")
        && (kind == "websocket_messages") == (origin == "websocket")
        && network_request == (origin == "network_request")
        && (kind != "wasm_guest_adapter" || origin == "native_wasm_guest")
        && (kind != "wasm_error"
            || (origin.starts_with("webassembly_") && named("creator_event_id")));
    own_origin
        && match origin {
            "native_wasm_guest" => {
                matches!(kind, "bytecode_buffer" | "wasm_guest_adapter")
                    && context
                    && ["frame_id", "parent_artifact_id", "creator_event_id"]
                        .into_iter()
                        .all(named)
            }
            "stack_script" => kind == "javascript" && context && named("creator_event_id"),
            "dynamic_javascript"
            | "runtime_allocating_script"
            | "compiled_script"
            | "shields_injected" => kind == "javascript" && context,
            "request_stack" => context && named("creator_event_id"),
            "canvas_to_data_url" => kind == "canvas_data_url" && !context,
            "runtime_typed_array" => kind == "bytecode_buffer" && context,
            "network_request" | "websocket" => !context && named("creator_event_id"),
            _ if origin.starts_with("webassembly_") => {
                matches!(kind, "wasm" | "wasm_error") && context
            }
            _ => true,
        }
}

pub fn validate_artifact(artifact: &mut Value) -> Result<()> {
    let malformed = || Error::new(500, "The artifact manifest contains a malformed record");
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
        && ARTIFACT_KINDS.contains(&artifact["kind"].as_str().unwrap_or(""))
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
    {
        return Err(malformed());
    }
    let recorded = |field: &str| artifact.get(field).is_some();
    if !recorded("execution_context_id") && !recorded("capture_origin") {
        if is_network_request_artifact(artifact)
            || matches!(
                artifact["kind"].as_str(),
                Some("wasm_guest_adapter" | "stack" | "wasm_error" | "websocket_messages")
            )
        {
            return Err(Error::new(500, "Native artifact origin is missing"));
        }
        artifact["execution_context_id"] = json!("0");
        artifact["capture_origin"] = json!("unknown");
    }
    // A manifest record that names an origin names its context too.
    if artifact["execution_context_id"].is_null() || !consistent_provenance(artifact) {
        return Err(malformed());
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

/// The records of `id` from a complete scan, which the index must match.
#[cfg(test)]
pub(crate) fn scan_artifacts(root: &Path, id: &str) -> Vec<Value> {
    let mut found = Vec::new();
    if let Ok(file) = File::open(root.join("manifest.jsonl")) {
        manifest_records(&mut BufReader::new(file), None, |value, _| {
            if value["artifact_id"] == id {
                found.push(value);
            }
        })
        .unwrap();
    }
    found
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
/// Every validated manifest record `keep` selects, oldest first, from one
/// complete scan. A line that is no record and a second record of an artifact
/// ID are left out; the session summary names both.
pub fn select_artifacts(root: &Path, keep: impl Fn(&Value) -> bool) -> Result<Vec<Value>> {
    let file = match regular_file(&root.join("manifest.jsonl")) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut selected = Vec::new();
    let mut seen = BTreeSet::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    manifest_records(&mut BufReader::new(file), Some(deadline), |value, _| {
        let id = value["artifact_id"].as_str().unwrap_or("").to_owned();
        if seen.insert(id) && keep(&value) {
            selected.push(value);
        }
    })?;
    Ok(selected)
}
/// The validated manifest records after byte `offset`, a record boundary a
/// previous call returned, up to the last complete line, and the offset after
/// them. A line that is no record is left out. The manifest is append-only, so
/// a reader that keeps its offset parses each line once. A missing manifest has
/// no records; an offset past the end or inside a line is an error, since the
/// file was replaced or truncated.
pub fn manifest_from(root: &Path, offset: u64) -> Result<(Vec<Value>, u64)> {
    use std::io::{Seek, SeekFrom};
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
    let mut reader = BufReader::new(file);
    let mut records = Vec::new();
    let read = manifest_records(&mut reader, None, |value, terminated| {
        // A last line still being written is read next time.
        if terminated {
            records.push(value);
        }
    })?;
    Ok((records, offset + read))
}

/// Visits every validated record of the manifest lines `reader` has left, with
/// whether its newline is there, and returns the length of the complete lines.
/// A line that is too long, is not JSON or fails validation is left out alone.
fn manifest_records(
    reader: &mut impl BufRead,
    deadline: Option<std::time::Instant>,
    mut visit: impl FnMut(Value, bool),
) -> Result<u64> {
    let mut complete = 0u64;
    let mut bytes = Vec::new();
    loop {
        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            return Err(Error::new(
                408,
                "Artifact manifest read exceeded its deadline",
            ));
        }
        bytes.clear();
        let mut size = reader
            .by_ref()
            .take(MANIFEST_RECORD_BYTES as u64 + 1)
            .read_until(b'\n', &mut bytes)? as u64;
        if size == 0 {
            return Ok(complete);
        }
        let mut terminated = bytes.last() == Some(&b'\n');
        let too_long = size > MANIFEST_RECORD_BYTES as u64;
        if too_long && !terminated {
            let (rest, newline) = skip_line(reader)?;
            size += rest;
            terminated = newline;
        }
        if terminated {
            complete += size;
        }
        if too_long || bytes.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        if let Ok(mut value) = serde_json::from_slice::<Value>(&bytes)
            && validate_artifact(&mut value).is_ok()
        {
            visit(value, terminated);
        }
    }
}

/// Reads past the next newline: how many bytes, and whether there was one.
fn skip_line(reader: &mut impl BufRead) -> std::io::Result<(u64, bool)> {
    let mut skipped = 0;
    loop {
        let buffer = match reader.fill_buf() {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            buffer => buffer?,
        };
        let newline = buffer.iter().position(|byte| *byte == b'\n');
        let taken = newline.map_or(buffer.len(), |at| at + 1);
        reader.consume(taken);
        skipped += taken as u64;
        if newline.is_some() || taken == 0 {
            return Ok((skipped, newline.is_some()));
        }
    }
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
