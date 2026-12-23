//! The artifact manifest as the VM analysis reads it, the line reader it
//! shares with the event store, and the per-frame counts of request and
//! browser-signal records (`Runtime`), so correlating an artifact with its
//! frame is a lookup, and frame context is a count and a `get_events` filter
//! rather than a list copied into every artifact. Omissions are counted per
//! reason with the first line, so a damaged store costs one entry rather than
//! one per line.
use super::{
    capture_mode::Provenance,
    identity::{Place, id, place},
    progress::{Phase, Progress},
    runtime_rule,
};
use crate::{error::Result, evidence};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Take},
    path::Path,
    sync::LazyLock,
};

/// The longest manifest line the analysis reads, as the profile names it, so
/// a line too long to be a record costs one bounded read.
static MANIFEST_LINE_BYTES: LazyLock<usize> =
    LazyLock::new(|| super::CONFIG["MAX_MANIFEST_LINE_BYTES"].as_u64().unwrap() as usize);

/// Omissions counted by reason in the order each was first seen, with the
/// line it was first seen on when it has one.
#[derive(Default, Clone)]
pub(super) struct Omissions {
    reasons: Vec<(String, u64, Option<u64>)>,
}
impl Omissions {
    pub fn add(&mut self, reason: &str, line: Option<u64>) {
        self.add_count(reason, 1, line);
    }
    pub fn add_count(&mut self, reason: &str, count: u64, line: Option<u64>) {
        match self.reasons.iter_mut().find(|(known, ..)| known == reason) {
            Some((_, total, _)) => *total = total.saturating_add(count),
            None => self.reasons.push((reason.to_owned(), count, line)),
        }
    }
    pub fn extend(&mut self, other: Omissions) {
        for (reason, count, line) in other.reasons {
            self.add_count(&reason, count, line);
        }
    }
    pub fn is_empty(&self) -> bool {
        self.reasons.is_empty()
    }
    pub fn values(&self) -> Vec<Value> {
        self.reasons
            .iter()
            .map(|(reason, count, line)| {
                let mut value = json!({"reason": reason, "observed_records": count});
                if let Some(line) = line {
                    value["line"] = json!(line);
                }
                value
            })
            .collect()
    }
}

/// One line of a file: its 1-based number, where it ends, and its bytes
/// without the newline, or None when it is longer than the reader's limit.
pub(super) struct Line<'a> {
    pub number: u64,
    pub end: u64,
    pub bytes: Option<&'a [u8]>,
}

/// The end of the last whole line of a read, where a later one can go on.
#[derive(Clone, Default)]
pub(super) struct Cursor {
    pub offset: u64,
    number: u64,
    hash: Sha256,
}

/// Reads a file line by line up to a length. A line over the limit is passed
/// without its bytes and never held whole. A last line without its newline is
/// passed only when it parses as JSON, since otherwise it is a record still
/// being written.
pub(super) struct Lines {
    reader: BufReader<Take<File>>,
    limit: usize,
    line: Vec<u8>,
    at: Cursor,
    offset: u64,
    /// The digest of every byte read, when it is asked for.
    hash: Option<Sha256>,
    unfinished: bool,
}

impl Lines {
    pub(super) fn new(file: File, limit: usize, length: u64) -> Self {
        Self {
            reader: BufReader::with_capacity(1 << 20, file.take(length)),
            limit,
            line: Vec::new(),
            at: Cursor::default(),
            offset: 0,
            hash: None,
            unfinished: false,
        }
    }

    /// Goes on from `from` and digests every byte before and after it.
    pub(super) fn hashed(mut file: File, from: Cursor, limit: usize, length: u64) -> Result<Self> {
        file.seek(SeekFrom::Start(from.offset))?;
        let mut lines = Self::new(file, limit, length - from.offset);
        lines.offset = from.offset;
        lines.hash = Some(from.hash.clone());
        lines.at = from;
        Ok(lines)
    }

    pub(super) fn next(&mut self) -> Result<Option<Line<'_>>> {
        self.line.clear();
        let mut oversized = false;
        loop {
            let buffer = self.reader.fill_buf()?;
            if buffer.is_empty() {
                break;
            }
            let (used, ended) = match buffer.iter().position(|byte| *byte == b'\n') {
                Some(at) => (at + 1, true),
                None => (buffer.len(), false),
            };
            if let Some(hash) = &mut self.hash {
                hash.update(&buffer[..used]);
            }
            let content = &buffer[..used - usize::from(ended)];
            if self.line.len() + content.len() > self.limit {
                oversized = true;
                self.line.clear();
            }
            if !oversized {
                self.line.extend_from_slice(content);
            }
            self.reader.consume(used);
            self.offset += used as u64;
            if ended {
                self.at.offset = self.offset;
                self.at.number += 1;
                if let Some(hash) = &self.hash {
                    self.at.hash.clone_from(hash);
                }
                return Ok(Some(Line {
                    number: self.at.number,
                    end: self.offset,
                    bytes: (!oversized).then_some(self.line.as_slice()),
                }));
            }
        }
        // A last record without its newline is complete when it parses.
        if self.unfinished
            || self.offset == self.at.offset
            || !(oversized || serde_json::from_slice::<serde::de::IgnoredAny>(&self.line).is_ok())
        {
            return Ok(None);
        }
        self.unfinished = true;
        Ok(Some(Line {
            number: self.at.number + 1,
            end: self.offset,
            bytes: (!oversized).then_some(self.line.as_slice()),
        }))
    }

    /// The digest of every byte read, the end of the last whole line, and
    /// whether a line after it was passed.
    pub(super) fn finish(self) -> (String, Cursor, bool) {
        let digest = hex::encode(self.hash.unwrap_or_default().finalize());
        (digest, self.at, self.unfinished)
    }
}

/// The digest a store that does not exist has.
pub(super) fn digest_of_nothing() -> String {
    hex::encode(Sha256::digest([]))
}

/// The records of one signal rule: how many, and the first of them.
#[derive(Default)]
pub(super) struct Rule {
    pub count: u64,
    pub first: Option<Value>,
}
impl Rule {
    fn add(&mut self, event: &Value) {
        self.count = self.count.saturating_add(1);
        self.first.get_or_insert_with(|| {
            json!({"session_id":event["session_id"],"process_id":event["process_id"],
                "sequence_number":event["sequence_number"],"category":event["category"],"type":event["type"]})
        });
    }
}

/// What one frame holds of the records an artifact is correlated with.
#[derive(Default)]
pub(super) struct FrameContext {
    /// `request_started` and `request_initiated` records with a request ID.
    pub requests: u64,
    /// Host events, as `vm_host_links` reads them.
    pub hosts: u64,
    pub rules: BTreeMap<&'static str, Rule>,
}

/// Per-frame counts of request, host and signal records, and per artifact
/// the signal and host records that name it.
#[derive(Default)]
pub(crate) struct Runtime {
    frames: HashMap<Place, FrameContext>,
    attributed: HashMap<(Place, u64), BTreeMap<&'static str, Rule>>,
    attributed_hosts: HashMap<(Place, u64), u64>,
}
impl Runtime {
    /// The context of `events`, each folded once as given.
    #[cfg(test)]
    pub(crate) fn of(events: &[Value]) -> Self {
        let mut runtime = Self::default();
        for event in events {
            runtime.fold(event);
        }
        runtime
    }
    /// Whether the runtime context reads `event`.
    pub(super) fn reads(event: &Value) -> bool {
        runtime_rule(event).is_some() || request(event) || crate::vm_host_links::host_event(event)
    }
    pub(super) fn fold(&mut self, event: &Value) {
        let rule = runtime_rule(event);
        let request = request(event);
        let host = crate::vm_host_links::host_event(event);
        if rule.is_none() && !request && !host {
            return;
        }
        let Some(frame) = place(event) else {
            return;
        };
        let context = self.frames.entry(frame).or_default();
        context.requests += u64::from(request);
        context.hosts += u64::from(host);
        let artifact = id(&event["artifact_id"]).filter(|id| *id != 0);
        if host && let Some(artifact) = artifact {
            *self.attributed_hosts.entry((frame, artifact)).or_default() += 1;
        }
        if let Some(rule) = rule {
            context.rules.entry(rule).or_default().add(event);
            if let Some(artifact) = artifact {
                self.attributed
                    .entry((frame, artifact))
                    .or_default()
                    .entry(rule)
                    .or_default()
                    .add(event);
            }
        }
    }
    pub(super) fn frame(&self, frame: Place) -> Option<&FrameContext> {
        self.frames.get(&frame)
    }
    pub(super) fn attributed(
        &self,
        frame: Place,
        artifact: u64,
    ) -> Option<&BTreeMap<&'static str, Rule>> {
        self.attributed.get(&(frame, artifact))
    }
    /// Host events in the artifact's frame, and those of them naming it.
    pub(crate) fn hosts(&self, artifact: &Value) -> (u64, u64) {
        let Some((frame, id)) = place(artifact).zip(id(&artifact["artifact_id"])) else {
            return (0, 0);
        };
        let frame_hosts = self.frames.get(&frame).map_or(0, |context| context.hosts);
        let named = self.attributed_hosts.get(&(frame, id));
        (frame_hosts, named.copied().unwrap_or(0))
    }
}

fn request(event: &Value) -> bool {
    event["category"] == "network"
        && matches!(
            event["type"].as_str(),
            Some("request_started" | "request_initiated")
        )
        && event["request_id"].as_str().is_some_and(|id| id != "0")
}

/// The manifest's first pass: its failures, the snapshot artifacts every
/// workspace reads, and the IDs no exact link may name.
pub(super) struct Manifest {
    pub failures: Vec<Value>,
    pub snapshot_artifacts: Vec<Value>,
    pub invalid_ids: HashSet<String>,
    /// How many records the second pass gives.
    pub analyzed: u64,
    pub omissions: Omissions,
    pub modes: BTreeSet<&'static str>,
    pub digest: String,
    pub length: u64,
}

/// One validated manifest record and what it is to the analysis.
pub(super) enum Record {
    Invalid(Value, String),
    Snapshot(Value),
    Analyzed(Value),
}

fn manifest_record(mut artifact: Value) -> Record {
    let snapshot = crate::vm_opcode::is_snapshot_candidate(&artifact);
    let checked = if snapshot {
        crate::vm_opcode::validate_snapshot_artifact(&artifact)
    } else {
        evidence::validate_artifact(&mut artifact)
    };
    match checked {
        Err(error) => Record::Invalid(artifact, error.message),
        Ok(()) if snapshot || artifact["kind"] == "wasm_guest_adapter" => {
            Record::Snapshot(artifact)
        }
        Ok(()) => Record::Analyzed(artifact),
    }
}

pub(super) fn manifest(
    path: &Path,
    provenance: &Provenance,
    progress: &Progress,
) -> Result<Manifest> {
    let mut manifest = Manifest {
        failures: Vec::new(),
        snapshot_artifacts: Vec::new(),
        invalid_ids: HashSet::new(),
        analyzed: 0,
        omissions: Omissions::default(),
        modes: BTreeSet::new(),
        digest: digest_of_nothing(),
        length: 0,
    };
    let mut seen = HashSet::new();
    let Some((file, length)) = opened(path)? else {
        return Ok(manifest);
    };
    progress.start(Phase::ArtifactManifest, length);
    let mut lines = Lines::hashed(file, Cursor::default(), *MANIFEST_LINE_BYTES, length)?;
    while let Some(line) = lines.next()? {
        progress.reach(line.end)?;
        let Some(bytes) = line.bytes else {
            manifest
                .omissions
                .add("artifact-manifest-line-byte-limit", Some(line.number));
            continue;
        };
        if bytes.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
            manifest
                .omissions
                .add("malformed-artifact-manifest", Some(line.number));
            continue;
        };
        manifest.modes.insert(provenance.mode(&value["session_id"]));
        let (artifact, reason) = match manifest_record(value) {
            Record::Invalid(artifact, reason) => (artifact, reason),
            Record::Snapshot(artifact) | Record::Analyzed(artifact)
                if !seen.insert(artifact["artifact_id"].as_str().unwrap_or("").to_owned()) =>
            {
                (artifact, "duplicate artifact ID".to_owned())
            }
            Record::Snapshot(artifact) => {
                manifest.snapshot_artifacts.push(artifact);
                continue;
            }
            Record::Analyzed(_) => {
                manifest.analyzed += 1;
                continue;
            }
        };
        manifest
            .failures
            .push(failure(&artifact, line.number, &reason));
        manifest
            .omissions
            .add("invalid-artifact-manifest", Some(line.number));
        if let Some(id) = manifest.failures.last().unwrap()["artifact_id"].as_str() {
            manifest.invalid_ids.insert(id.to_owned());
        }
    }
    (manifest.digest, ..) = lines.finish();
    manifest.length = length;
    let invalid = &manifest.invalid_ids;
    manifest.snapshot_artifacts.retain(|a| {
        a["capture_origin"] != "native_wasm_guest"
            || !invalid.contains(a["artifact_id"].as_str().unwrap_or(""))
    });
    Ok(manifest)
}

/// The file at `path` and its length now, or None when there is none.
fn opened(path: &Path) -> Result<Option<(File, u64)>> {
    match evidence::regular_file(path) {
        Ok(file) => {
            let length = file.metadata()?.len();
            Ok(Some((file, length)))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn failure(artifact: &Value, line: u64, reason: &str) -> Value {
    let omission = json!({"reason":"invalid-artifact-manifest","line":line});
    let id = if evidence::canonical(&artifact["artifact_id"], 64, false) {
        artifact["artifact_id"].clone()
    } else {
        json!("0")
    };
    let hash = artifact["sha256"]
        .as_str()
        .filter(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .unwrap_or("0000000000000000000000000000000000000000000000000000000000000000");
    json!({"artifact_id":id,"artifact_sha256":hash,"runtime":match artifact["kind"].as_str() {Some("javascript")=>"javascript",Some("wasm")=>"webassembly",_=>"unknown"},"status":"failed","error":{"code":"invalid-artifact-manifest","message":format!("Artifact manifest line {line}: {reason}")},"coverage":{"complete":false,"omissions":[omission]}})
}

/// The manifest's second pass: each valid JavaScript or Wasm record, the
/// first with its ID, in manifest order, up to the first pass's length.
pub(super) fn analyzed_artifacts(
    path: &Path,
    length: u64,
    mut each: impl FnMut(Value) -> Result<()>,
) -> Result<()> {
    let mut seen = HashSet::new();
    let Some((file, _)) = opened(path)? else {
        return Ok(());
    };
    let mut lines = Lines::new(file, *MANIFEST_LINE_BYTES, length);
    while let Some(line) = lines.next()? {
        let Some(value) = line
            .bytes
            .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
        else {
            continue;
        };
        let (artifact, analyzed) = match manifest_record(value) {
            Record::Analyzed(artifact) => (artifact, true),
            Record::Snapshot(artifact) => (artifact, false),
            Record::Invalid(..) => continue,
        };
        let first = seen.insert(artifact["artifact_id"].as_str().unwrap_or("").to_owned());
        if first && analyzed {
            each(artifact)?;
        }
    }
    Ok(())
}
