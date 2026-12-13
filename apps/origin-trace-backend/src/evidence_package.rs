//! Metadata-only package identity, inert validation, and explicitly selected
//! cooperative stopped-store export. Validation has no source-store access.
use crate::error::{Error, Result};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

mod export;
mod parse;
mod validate;

use export::export_with_budget;
use parse::parse;
pub use parse::{ParseError, parse_bytes};
use validate::{initialized_validation_budget, validate};

/// A package, an export request and a source row are parsed recursively, one
/// native stack frame per level; the contract nests at most six levels, so
/// anything deeper is refused before it can exhaust the stack. No size, node,
/// string or record count is bounded: a package is as large as its selection.
pub const MAX_DEPTH: usize = 32;
pub const SERIALIZATION_PROFILE: &str = "reb-json-semantic-v1";
pub const REDACTION_PROFILE: &str = "reb-metadata-only-v1";
pub const SEMANTICS_PROFILE: &str = "reb-api-marker-v1";
const DOMAIN: &[u8] = b"REB\0evidence-package\0v1\0";
const ID_PREFIX: &str = "reb-package-v1:sha256:";
const BASE_LIMITATIONS: [&str; 4] = [
    "capture_configuration_unknown",
    "metadata_only",
    "origin_scope_unknown",
    "producer_build_unknown",
];
pub const EXCLUDED_SECTIONS: [&str; 6] = [
    "analysis_documents",
    "artifact_bytes",
    "debugger_network",
    "hook_values",
    "signal_profiles",
    "trace_edges",
];
// Source: chromium/0002-record-web-audio-function-calls.patch and
// patches/0004-observe-native-web-audio-readbacks.patch. Legacy producer builds
// are unknown: all entries mean marker observed, never successful completion.
pub const AUDIO_OPERATIONS: [&str; 12] = [
    "AnalyserNode.getFloatFrequencyData",
    "AnalyserNode.getByteFrequencyData",
    "AnalyserNode.getFloatTimeDomainData",
    "AnalyserNode.getByteTimeDomainData",
    "AudioBuffer.getChannelData",
    "AudioBuffer.copyFromChannel",
    "BaseAudioContext.createDynamicsCompressor",
    "BaseAudioContext.createAnalyser",
    "BaseAudioContext.createOscillator",
    "AudioNode.connect",
    "AudioScheduledSourceNode.start",
    "OfflineAudioContext.startRendering",
];

/// Stops a package operation whose request went away. There is no deadline,
/// so a package of any size is validated, exported or compared however long
/// the machine needs.
struct Budget {
    cancelled: Arc<AtomicBool>,
}
impl Budget {
    fn new() -> Self {
        Self::cancellable(Arc::default())
    }
    fn cancellable(cancelled: Arc<AtomicBool>) -> Self {
        Self { cancelled }
    }
    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
    fn check(&self) -> std::result::Result<(), ParseError> {
        if self.cancelled() {
            Err(ParseError::ResourceLimit)
        } else {
            Ok(())
        }
    }
}

fn unsigned(value: &Value, nonzero: bool) -> Option<u64> {
    let s = value.as_str()?;
    if s.is_empty() || (s.len() > 1 && s.starts_with('0')) || !s.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    s.parse::<u64>().ok().filter(|n| !nonzero || *n != 0)
}
fn signed(value: &Value) -> Option<i64> {
    let s = value.as_str()?;
    let n = s.parse::<i64>().ok()?;
    (n.to_string() == s).then_some(n)
}
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Key {
    Event(u64, u32, u64),
    Artifact(u64, u64),
}
fn key(kind: &str, value: &Value) -> Option<Key> {
    let session = unsigned(&value["session_id"], true)?;
    match kind {
        "event" => Some(Key::Event(
            session,
            u32::try_from(value["process_id"].as_u64()?)
                .ok()
                .filter(|v| *v != 0)?,
            unsigned(&value["sequence_number"], true)?,
        )),
        "artifact" => Some(Key::Artifact(
            session,
            unsigned(&value["artifact_id"], true)?,
        )),
        _ => None,
    }
}
fn array<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    value[name].as_array().map(Vec::as_slice).unwrap_or(&[])
}
fn records<'a>(package: &'a Value, section: &str) -> &'a [Value] {
    array(&package["records"], section)
}

fn coverage_observations(
    package: &Value,
    section: &str,
    kind: &str,
    budget: &Budget,
) -> std::result::Result<(BTreeSet<&'static str>, bool), ParseError> {
    let values = records(package, section);
    let mut limitations: BTreeSet<&str> = BASE_LIMITATIONS.into_iter().collect();
    for relation in array(package, "relationships") {
        budget.check()?;
        if relation["from_kind"] == kind {
            match relation["resolution"].as_str().unwrap() {
                "outside_selection" => {
                    limitations.insert("reference_outside_selection");
                }
                "missing_in_retained_source" => {
                    limitations.insert("reference_missing");
                }
                "not_inspected" => {
                    limitations.insert("reference_not_inspected");
                }
                "insufficient_identity" => {
                    limitations.insert("creator_identity_incomplete");
                }
                _ => (),
            }
        }
    }
    let mut partial = false;
    if kind == "event" {
        if values.iter().any(|v| {
            v["payload_truncated"] == true
                || v["flags"].as_u64().is_some_and(|flags| flags & 1 != 0)
        }) {
            limitations.insert("payload_was_truncated");
        }
        for gap in array(package, "gaps") {
            budget.check()?;
            match gap["kind"].as_str() {
                Some("queue_drop_marker") => {
                    limitations.insert("capture_gap");
                    partial = true;
                }
                Some("sequence_discontinuity") => {
                    limitations.insert("sequence_discontinuity");
                    partial = true;
                }
                _ => (),
            }
        }
    }
    Ok((limitations, partial))
}

fn normalized(package: &Value, budget: &Budget) -> std::result::Result<Value, ParseError> {
    let mut value = package.clone();
    value
        .as_object_mut()
        .ok_or(ParseError::NonObject)?
        .remove("package_id");
    for (section, kind) in [("events", "event"), ("artifacts", "artifact")] {
        budget.check()?;
        for (container, is_record) in [("selection", false), ("records", true)] {
            let values = value[container][section]
                .as_array_mut()
                .ok_or(ParseError::Malformed)?;
            // Validate every sort key before sort; never use fallback identities.
            let mut keyed = Vec::with_capacity(values.len());
            for item in values.drain(..) {
                budget.check()?;
                let k = key(kind, if is_record { &item["key"] } else { &item })
                    .ok_or(ParseError::Malformed)?;
                keyed.push((k, item));
            }
            keyed.sort_by_key(|entry| entry.0);
            values.extend(keyed.into_iter().map(|entry| entry.1));
        }
        value["coverage"][section]["limitations"]
            .as_array_mut()
            .ok_or(ParseError::Malformed)?
            .sort_by(|a, b| a.as_str().cmp(&b.as_str()));
    }
    value["coverage"]["excluded_sections"]
        .as_array_mut()
        .ok_or(ParseError::Malformed)?
        .sort_by(|a, b| a.as_str().cmp(&b.as_str()));
    for section in ["relationships", "gaps"] {
        let values = value[section].as_array_mut().ok_or(ParseError::Malformed)?;
        let mut keyed = Vec::with_capacity(values.len());
        for item in values.drain(..) {
            budget.check()?;
            keyed.push((
                serde_json::to_vec(&item).map_err(|_| ParseError::Malformed)?,
                item,
            ));
        }
        keyed.sort_by(|a, b| a.0.cmp(&b.0));
        values.extend(keyed.into_iter().map(|entry| entry.1));
    }
    Ok(value)
}
/// Serializes a package, stopping once its request goes away.
struct CancellableWriter<'a> {
    bytes: Vec<u8>,
    budget: &'a Budget,
}
impl std::io::Write for CancellableWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.budget.check().is_err() {
            return Err(std::io::Error::other("Package operation cancelled"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn canonical(package: &Value, budget: &Budget) -> std::result::Result<Vec<u8>, ParseError> {
    let value = normalized(package, budget)?;
    let mut writer = CancellableWriter {
        bytes: Vec::new(),
        budget,
    };
    // serde_json without preserve_order uses a BTreeMap: UTF-8 byte-key order.
    // Its string encoder implements this named profile's escapes and scalars.
    serde_json::to_writer(&mut writer, &value).map_err(|_| ParseError::ResourceLimit)?;
    Ok(writer.bytes)
}
fn digest(bytes: &[u8], budget: &Budget) -> std::result::Result<String, ParseError> {
    let mut hash = Sha256::new();
    hash.update(DOMAIN);
    for chunk in bytes.chunks(64 * 1024) {
        budget.check()?;
        hash.update(chunk);
    }
    Ok(format!("{ID_PREFIX}{}", hex::encode(hash.finalize())))
}
/// Content addressing for a structurally valid package. It establishes no provenance.
/// D11 can build this closed metadata representation before assigning package_id.
pub fn package_id(package: &Value) -> std::result::Result<String, ParseError> {
    let budget = Budget::new();
    // Bound programmatically created values through the same parser before work.
    let mut writer = CancellableWriter {
        bytes: Vec::new(),
        budget: &budget,
    };
    serde_json::to_writer(&mut writer, package).map_err(|_| ParseError::ResourceLimit)?;
    let value = parse(&writer.bytes, &budget)?;
    digest(&canonical(&value, &budget)?, &budget)
}

/// Validate supplied bytes inertly. Success is internal consistency, not authenticity.
pub fn validate_bytes(raw: &[u8]) -> Result<Value> {
    validate_bytes_cancellable(raw, Arc::default())
}
/// `validate_bytes` for a request that can go away.
pub(crate) fn validate_bytes_cancellable(raw: &[u8], cancelled: Arc<AtomicBool>) -> Result<Value> {
    validate(raw, &initialized_validation_budget(cancelled))
}

/// Internal comparison boundary: validate the original bytes before normalizing.
/// Does not promote supplied provenance or omitted artifact-byte assertions.
pub(crate) fn validated_normalized_bytes(raw: &[u8], cancelled: Arc<AtomicBool>) -> Result<Value> {
    let budget = initialized_validation_budget(cancelled);
    let report = validate(raw, &budget)?;
    if report["status"] != "valid" {
        return Err(Error::bad(
            "A supplied metadata package failed strict validation",
        ));
    }
    let failure = |error: ParseError| {
        if budget.cancelled() {
            Error::cancelled("The evidence comparison")
        } else {
            Error::bad(error.to_string())
        }
    };
    let package = parse(raw, &budget).map_err(failure)?;
    let mut value = normalized(&package, &budget).map_err(failure)?;
    value["package_id"] = report["package_id"].clone();
    Ok(value)
}

/// Returns response bytes constructed under all requested shared store leases.
/// It never starts/stops capture, fetches content, or executes captured code.
pub fn export_bytes(
    raw: &[u8],
    events: &std::path::Path,
    artifacts: &std::path::Path,
) -> Result<Vec<u8>> {
    export_bytes_cancellable(raw, events, artifacts, Arc::default())
}
/// `export_bytes` for a request that can go away.
pub(crate) fn export_bytes_cancellable(
    raw: &[u8],
    events: &std::path::Path,
    artifacts: &std::path::Path,
    cancelled: Arc<AtomicBool>,
) -> Result<Vec<u8>> {
    export_with_budget(raw, events, artifacts, &Budget::cancellable(cancelled))
}
fn key_value(key: Key) -> Value {
    match key {
        Key::Event(session, process, sequence) => {
            json!({"session_id":session.to_string(),"process_id":process,"sequence_number":sequence.to_string()})
        }
        Key::Artifact(session, artifact) => {
            json!({"session_id":session.to_string(),"artifact_id":artifact.to_string()})
        }
    }
}

#[cfg(test)]
mod tests;
