//! Request and navigation initiator stacks (protocol/native-network-v3.md).
//! Decodes the stack record, its frames artifact, the async task segments it
//! names and the script identities, and resolves each frame only through
//! retained bytes: an unresolved frame keeps its raw identity and a reason.
use crate::{
    error::Result,
    event_query::{self, EventFilter, RecordRange},
    evidence,
    request_index::SharedIndex,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
};

mod decode;
mod identity;
mod observation_sites;
mod resolution;
#[cfg(test)]
pub(crate) mod tests;

pub use decode::{decode_artifact, decode_record};
pub(crate) use decode::{decode_artifact_alone, decode_segment_artifact};
pub use identity::{Identity, IdentityKey, decode_identity};
pub(crate) use identity::{function_name, positions, wasm_names};
pub(crate) use observation_sites::observation_reads;
pub use observation_sites::{ObservationSites, manifest_tag};
pub use resolution::{InitiatorFrames, resolve_call, summary};
pub(crate) use resolution::{segment_state, task_kind};

use decode::{artifact_scope, segment_digests};
use resolution::{newest, resolve, unwalked_state};

const SYNC_LIMIT: u32 = 1024;
const ASYNC_LIMIT: u32 = 32;
const TASK_LIMIT: u32 = 32;
const TASK_FRAME_LIMIT: u32 = 256;
const REGISTRATION_FRAME_LIMIT: u32 = 32;
const HEADER: usize = 32;
/// A version 3 stack artifact appends the scope to the header.
const SCOPED_HEADER: usize = 48;
const FRAME: usize = 16;
const SEGMENT: usize = 48;
pub(crate) const MAX_ARTIFACT: usize =
    SCOPED_HEADER + FRAME * (SYNC_LIMIT + ASYNC_LIMIT) as usize + SEGMENT * TASK_LIMIT as usize;
pub(crate) const MAX_SOURCE: usize = 16 * 1024 * 1024;
/// `script_identity` versions 1 and 2 digest only a source of at most this
/// length; version 3 digests one of any length.
const IDENTITY_V2_SOURCE_LIMIT: u64 = 16 * 1024 * 1024;
const IDENTITY_SCAN: usize = 4096;
/// Version 1 records captured no task-attributed callers.
const ASYNC_NOT_SHOWN_V1: [&str; 4] = [
    "timers",
    "event listeners",
    "promise.then callbacks",
    "message handlers",
];
/// Version 2 records predate message origins.
const ASYNC_NOT_SHOWN_V2: [&str; 1] = ["MessagePort and worker messages"];
/// Versions 3 and 4: callers no record carries, stated with every such stack.
const ASYNC_NOT_SHOWN: [&str; 5] = [
    "ServiceWorker.postMessage and Client.postMessage",
    "window.postMessage to or from another process",
    "MessagePort.postMessage from a worklet",
    "what a promise callback in a worker follows from (recorded in documents only)",
    "callbacks that Promise.all, race, any, allSettled and other built-ins register",
];

/// Records before version 4 did not say who asked for a load that started later.
pub(crate) const LATER_LOADS_NOT_SHOWN: &str = "the script that asked for a load the browser started in a \
     later task (an image, an EventSource, a media element, or a request that waited its turn)";
/// The loads that still start with nothing to name their caller.
const LATER_LOADS_STILL_NOT_SHOWN: &str = "the script that asked for a lazy image, a media \
     element's next source after one failed, or a media element's later ranges";

/// The isolate a stack's script IDs belong to: script IDs are unique only
/// within one isolate. Version 1 and 2 stacks are the document main thread's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Scope {
    pub(crate) thread: u8,
    pub(crate) isolate_key: u64,
}

impl Scope {
    pub const DOCUMENT: Self = Self {
        thread: 1,
        isolate_key: 0,
    };
    /// A `script_cookie` record's isolate: version 2 byte 6 and, for a worker,
    /// the record's frame_id, which is the worker's context ID. None when the
    /// thread was not named, so no frame of it can be read.
    pub fn of_cookie(thread: u8, frame_id: u64) -> Option<Self> {
        match thread {
            1 => Some(Self::DOCUMENT),
            2..=4 if frame_id != 0 => Some(Self {
                thread,
                isolate_key: frame_id,
            }),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        self.thread_name()
    }
    /// A request index row's thread and isolate key; a pre-scope row is the document's.
    fn of_row(thread: u64, isolate_key: u64) -> Self {
        match u8::try_from(thread) {
            Ok(thread @ 2..=4) if isolate_key != 0 => Self {
                thread,
                isolate_key,
            },
            _ => Self::DOCUMENT,
        }
    }
    /// A 16-byte stack scope: thread 1 to 4, zero reserved, key zero only for 1.
    pub(crate) fn read(bytes: &[u8]) -> Option<Self> {
        let scope = Self {
            thread: bytes[0],
            isolate_key: u64_at(bytes, 8),
        };
        let valid = bytes[1..8].iter().all(|b| *b == 0)
            && if scope.thread == 1 {
                scope.isolate_key == 0
            } else {
                (2..=4).contains(&scope.thread) && scope.isolate_key != 0
            };
        valid.then_some(scope)
    }
    fn thread_name(self) -> &'static str {
        match self.thread {
            1 => "document",
            2 => "dedicated_worker",
            3 => "shared_worker",
            _ => "service_worker",
        }
    }
    fn to_json(self) -> Value {
        json!({"thread": self.thread_name(),
            "isolate_key": (self.isolate_key != 0).then(|| format!("{:016x}", self.isolate_key))})
    }
}

/// Where a frame's script ID is read: renderer OS process and isolate.
pub(crate) type ScriptScope = (u32, Scope);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub(crate) kind: u8,
    pub(crate) flags: u8,
    pub(crate) combinator: u16,
    pub(crate) script_id: u32,
    pub(crate) position: u32,
    pub(crate) detail: u32,
}

pub(crate) fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}
pub(crate) fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}
pub(crate) fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

impl Frame {
    pub(crate) fn read(bytes: &[u8]) -> Self {
        Self {
            kind: bytes[0],
            flags: bytes[1],
            combinator: u16_at(bytes, 2),
            script_id: u32_at(bytes, 4),
            position: u32_at(bytes, 8),
            detail: u32_at(bytes, 12),
        }
    }
    /// The frame rules of include/reb/request_stack.hpp.
    fn valid(&self, is_async: bool) -> bool {
        match self.kind {
            1 => !is_async && self.script_id != 0 && self.combinator == 0 && self.flags & !3 == 0,
            2 => !is_async && self.script_id != 0 && self.combinator == 0 && self.flags == 0,
            3 => is_async && self.script_id != 0 && self.combinator == 0 && self.flags & !2 == 0,
            4 => {
                is_async
                    && self.script_id == 0
                    && (1..=3).contains(&self.combinator)
                    && self.flags == 0
                    && self.detail == 0
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub(crate) kind: u8,
    pub(crate) state: u8,
    pub(crate) flags: u8,
    pub(crate) registration: u8,
    pub(crate) recorded: u32,
    pub(crate) digest: [u8; 32],
}

impl Segment {
    /// The task segment rules of include/reb/request_stack.hpp for a version
    /// 2 or 3 artifact.
    fn read(bytes: &[u8], version: u16) -> Option<Self> {
        let segment = Self {
            kind: bytes[0],
            state: bytes[1],
            flags: bytes[2],
            registration: bytes[3],
            recorded: u32_at(bytes, 4),
            digest: bytes[16..48].try_into().unwrap(),
        };
        let scoped = version == 3;
        // Bit 1: a version 3 not_recorded microtask recorded with promise stacks on.
        let known = if scoped && segment.kind == 9 { 3 } else { 1 };
        let reserved = bytes[8..16].iter().all(|b| *b == 0) && segment.flags & !known == 0;
        let empty =
            segment.flags == 0 && segment.recorded == 0 && segment.digest.iter().all(|b| *b == 0);
        let frames = |limit: u32| {
            matches!(segment.state, 1 | 4 | 5)
                && (1..=limit).contains(&segment.recorded)
                && (segment.flags & 1 == 0 || segment.recorded == limit)
                && segment.digest.iter().any(|b| *b != 0)
        };
        let shape = if segment.kind == 9 {
            if segment.state == 6 {
                segment.registration == 0
                    && segment.flags & !2 == 0
                    && segment.recorded == 0
                    && segment.digest.iter().all(|b| *b == 0)
            } else {
                scoped
                    && (1..=4).contains(&segment.registration)
                    && segment.flags & 2 == 0
                    && frames(REGISTRATION_FRAME_LIMIT)
            }
        } else if segment.registration != 0
            || !(1..=if scoped { 12 } else { 8 }).contains(&segment.kind)
        {
            false
        } else if segment.state == 7 {
            scoped && empty
        } else if segment.state == 8 {
            // A received message whose origin was rejected: kinds 10 to 12.
            scoped && empty && segment.kind >= 10
        } else {
            frames(TASK_FRAME_LIMIT)
        };
        (reserved && shape).then_some(segment)
    }
    fn has_frames(&self) -> bool {
        self.digest.iter().any(|b| *b != 0)
    }
    /// No script was running, or the message's origin was rejected: the chain ends here.
    pub(crate) fn ends_chain(&self) -> bool {
        matches!(self.state, 7 | 8)
    }
}

/// The decoded `request_initiator_stack` payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    version: u16,
    pub(crate) scope: Scope,
    task_segments: u32,
    pub(crate) state: u8,
    pub(crate) flags: u8,
    pub(crate) total: u32,
    pub(crate) recorded: u32,
    pub(crate) omitted: u32,
    async_frames: u32,
    async_segments: u32,
    wasm_frames: u32,
    scripts: u32,
    pub(crate) digest: [u8; 32],
    /// The walk's innermost frame, or the asking script's (`asked_earlier`).
    pub(crate) innermost: Frame,
    /// Version 4, no_script: what asked, 1 to 4, or 0 for not known.
    starter: u8,
}

impl Record {
    /// Version 4: no script ran at the start and none was walked. Script had
    /// asked for the request earlier, and its stack is the first task segment.
    pub(crate) fn asked_earlier(&self) -> bool {
        self.flags & 0x20 != 0
    }

    /// Whether a script asked for the request: it ran at the start or had
    /// asked earlier, whether or not its stack was kept.
    pub(crate) fn asked_by_script(&self) -> bool {
        matches!(self.state, 1 | 4 | 5) || (self.state == 2 && self.starter == 4)
    }
}

/// A stored record's payload bytes; stored payloads are hex.
pub(crate) fn payload(event: &Value) -> Option<Vec<u8>> {
    (event["payload_encoding"] == "hex")
        .then(|| hex::decode(event["payload"].as_str()?).ok())
        .flatten()
}

/// Bytes 80-127 of a `navigation_initiator_stack`: its kind and target frame.
pub(crate) fn decode_navigation(payload: &[u8]) -> Option<(Record, &'static str, u64)> {
    if payload.len() != 128
        || payload[0] != 2
        || !matches!(payload[4], 1 | 4 | 5)
        || payload[81..88].iter().any(|b| *b != 0)
        || payload[96..].iter().any(|b| *b != 0)
    {
        return None;
    }
    let kind = match payload[80] {
        1 => "location",
        2 => "form_submission",
        3 => "window_open",
        4 => "other_script",
        _ => return None,
    };
    let target = u64_at(payload, 88);
    let mut stack = payload.to_vec();
    stack[80..].fill(0);
    (target != 0)
        .then(|| decode_record(&stack))
        .flatten()
        .map(|record| (record, kind, target))
}

/// Decodes `RequestIndex::identities` payloads. A malformed one is left out,
/// like a malformed identity record in a store scan.
pub(crate) fn decode_indexed_identities(
    process: u32,
    payloads: &crate::request_index::IdentityPayloads,
) -> HashMap<IdentityKey, Identity> {
    payloads
        .values()
        .filter_map(|payload| {
            let (isolate, script, identity) = decode_identity(&hex::decode(payload).ok()?)?;
            Some(((process, isolate, script), identity))
        })
        .collect()
}

/// Every frame's script identity, and whether an identity absent from them is
/// absent from the store. The index keeps the whole session's identities, so
/// the store is scanned only while the index cannot answer for all of them.
fn stored_identities(
    store: &Path,
    requests: &SharedIndex,
    stack: &Value,
    process_id: u64,
) -> Result<(HashMap<IdentityKey, Identity>, bool)> {
    let session = stack["session_id"].as_str();
    let mut identities = HashMap::new();
    let mut known = false;
    if let Some(session) = session {
        let (indexed, exhaustive) =
            requests.with(|index| index.identities(session, process_id as u32))?;
        known = exhaustive;
        identities = decode_indexed_identities(process_id as u32, &indexed);
    }
    if !known {
        let mut ids = vec![("process_id", process_id)];
        if let Some(session) = session.and_then(|session| session.parse().ok()) {
            ids.push(("session_id", session));
        }
        let filter = EventFilter::exact(&["script_identity"], ids);
        let detail = event_query::read_request_records(store, None, IDENTITY_SCAN, &filter)?;
        known = detail.coverage.complete();
        for event in &detail.records {
            if let Some((isolate, script, identity)) =
                payload(event).as_deref().and_then(decode_identity)
            {
                identities.insert((process_id as u32, isolate, script), identity);
            }
        }
    }
    Ok((identities, known))
}

/// A frame whose identity was not found cannot claim that it was never
/// recorded when the identities were not all read.
pub(crate) fn mark_identities_outside_scan(document: &mut Value) {
    each_frame(document, |frame| {
        if frame["resolution"]["reason"] == "script_identity_missing" {
            frame["resolution"]["reason"] = json!("script_identity_outside_scan");
        }
    });
}

/// Calls `mark` with every frame of a stack document, of the stack itself and
/// of its task segments. A document without a stack has neither list, and gets
/// none: indexing a mutable value by a missing name adds the name with null.
pub(crate) fn each_frame(document: &mut Value, mut mark: impl FnMut(&mut Value)) {
    fn list<'a>(of: &'a mut Value, name: &str) -> impl Iterator<Item = &'a mut Value> {
        let list = of.get_mut(name).and_then(Value::as_array_mut);
        list.into_iter().flatten()
    }
    list(document, "frames").for_each(&mut mark);
    for segment in list(document, "task_segments") {
        list(segment, "frames").for_each(&mut mark);
    }
}

/// The stack document, and `site` resolved alone through the same
/// identities: a debugger observation's listener, callback or throw site,
/// which can name a script while the stack itself holds none.
fn resolve_stored(
    store: &Path,
    artifacts_root: &Path,
    requests: &SharedIndex,
    stack: &Value,
    record: &Record,
    process_id: u64,
    site: Option<&[u8; FRAME]>,
) -> Result<(Value, Option<Value>)> {
    let (mut identities, mut known) = if !unwalked_state(record.state) || site.is_some() {
        stored_identities(store, requests, stack, process_id)?
    } else {
        (HashMap::new(), true)
    };
    let mut wanted: BTreeSet<String> = identities
        .values()
        .filter_map(|identity| identity.sha256.map(hex::encode))
        .collect();
    let digest = hex::encode(record.digest);
    wanted.insert(digest.clone());
    let stack_session = stack["session_id"].as_str();
    let select = |wanted: &BTreeSet<String>| {
        evidence::select_artifacts(artifacts_root, |a| {
            a["session_id"].as_str() == stack_session
                && matches!(a["kind"].as_str(), Some("stack" | "javascript" | "wasm"))
                && a["sha256"].as_str().is_some_and(|sha| wanted.contains(sha))
        })
    };
    let mut artifacts = select(&wanted)?;
    let root = artifacts_root.to_path_buf();
    let read = move |artifact: &Value, limit: usize| evidence::content(&root, artifact, limit);
    // The task chain names its scheduling stacks by digest.
    if record.version != 1
        && record.task_segments != 0
        && let Some(content) = newest(&artifacts, stack_session.unwrap_or(""), |a| {
            a["kind"] == "stack" && a["sha256"] == digest.as_str()
        })
        .and_then(|artifact| read(artifact, MAX_ARTIFACT).ok())
    {
        let segments: BTreeSet<String> = segment_digests(&content)
            .into_iter()
            .filter(|sha| !wanted.contains(sha))
            .collect();
        if !segments.is_empty() {
            let selected = select(&segments)?;
            // A segment a message carried from another renderer reads its
            // script IDs in that renderer: load its identities and sources too.
            let others: BTreeSet<u32> = selected
                .iter()
                .filter_map(|artifact| read(artifact, MAX_ARTIFACT).ok())
                .filter(|content| content.len() >= SCOPED_HEADER && u16_at(content, 4) == 3)
                .filter_map(|content| artifact_scope(&content))
                .map(|(process, _)| process)
                .filter(|process| u64::from(*process) != process_id)
                .collect();
            artifacts.extend(selected);
            let mut sources = BTreeSet::new();
            for other in others {
                let (found, complete) = stored_identities(store, requests, stack, other.into())?;
                known &= complete;
                sources.extend(
                    found
                        .values()
                        .filter_map(|identity| identity.sha256.map(hex::encode))
                        .filter(|sha| !wanted.contains(sha)),
                );
                identities.extend(found);
            }
            if !sources.is_empty() {
                artifacts.extend(select(&sources)?);
            }
        }
    }
    let mut document = resolve(stack, record, &identities, &artifacts, &read);
    let site = site.map(|site| {
        let mut alone = resolve_call(
            stack,
            record.scope,
            site,
            None,
            &identities,
            &artifacts,
            &read,
        );
        if !known {
            mark_identities_outside_scan(&mut alone);
        }
        alone["frames"][0].take()
    });
    if !known {
        mark_identities_outside_scan(&mut document);
    }
    Ok((document, site))
}

fn absent_status(coverage: event_query::Coverage) -> &'static str {
    if coverage.complete() {
        "not_recorded"
    } else {
        "outside_scan"
    }
}

/// Reads the newest stack record of one renderer request and resolves it. The
/// index names the request's bytes, so newer traffic does not hide its stack.
pub fn document(
    store: &Path,
    artifacts_root: &Path,
    requests: &SharedIndex,
    session_id: Option<u64>,
    process_id: u64,
    request_id: u64,
) -> Result<Value> {
    let session = session_id.map(|session| session.to_string());
    let range = requests.with(|index| {
        index.member_range(
            session.as_deref(),
            Some(process_id as u32),
            &request_id.to_string(),
        )
    })?;
    let mut ids = vec![("process_id", process_id), ("request_id", request_id)];
    if let Some(session) = session_id {
        ids.push(("session_id", session));
    }
    let filter = EventFilter::exact(&["request_initiator_stack"], ids);
    let detail = event_query::read_newest_record(store, range, &filter)?;
    let coverage = detail.coverage;
    let Some(stack) = detail.records.into_iter().next_back() else {
        // Only an index that has not reached the end can later name these bytes;
        // otherwise another read would scan the same range to the same answer.
        let index_behind = match range {
            Some(range) => !range.indexed,
            None => !requests.with(|index| index.is_caught_up()),
        };
        return Ok(json!({
            "status": absent_status(coverage),
            "request": {"process_id": process_id, "request_id": request_id.to_string()},
            "coverage": coverage.to_json(),
            "index_behind": index_behind,
        }));
    };
    let Some(record) = payload(&stack).as_deref().and_then(decode_record) else {
        return Ok(json!({"status": "malformed", "request": {
            "session_id": stack["session_id"], "process_id": stack["process_id"],
            "request_id": stack["request_id"], "sequence_number": stack["sequence_number"]},
            "coverage": coverage.to_json()}));
    };
    let (mut document, _) = resolve_stored(
        store,
        artifacts_root,
        requests,
        &stack,
        &record,
        process_id,
        None,
    )?;
    document["coverage"] = coverage.to_json();
    Ok(document)
}

/// The record `(session, process, sequence)` of one of `types`, wherever it
/// sits in the store: the event index locates it by identity. None with
/// complete coverage when the index has caught up and holds no such record,
/// and whether the index was still behind the store.
fn located_record(
    store: &Path,
    events: &std::sync::Mutex<crate::event_index::Indexes>,
    session_id: Option<u64>,
    process_id: u64,
    sequence: u64,
    types: &[&str],
) -> Result<(Option<Value>, event_query::Coverage, bool)> {
    let located = events
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .locate(
            session_id,
            process_id as u32,
            sequence,
            std::time::Instant::now() + crate::event_index::LOCATE_DEADLINE,
        )?;
    let Some(located) = located else {
        return Ok((None, event_query::Coverage::located(0, 0, true, 0), false));
    };
    let mut ids = vec![("process_id", process_id), ("sequence_number", sequence)];
    if let Some(session) = session_id {
        ids.push(("session_id", session));
    }
    let filter = EventFilter::exact(types, ids);
    let mut found = None;
    let malformed = match located.range {
        Some((first, end)) => event_query::visit_records_at(
            store,
            &[RecordRange {
                first,
                end,
                indexed: true,
            }],
            |event| {
                if filter.matches(&event) {
                    found = Some(event);
                }
            },
        )?,
        None => located.unreadable,
    };
    let coverage = event_query::Coverage::located(
        located.indexed_to,
        located.store_end,
        located.caught_up,
        malformed,
    );
    Ok((found, coverage, !located.caught_up))
}

/// The `navigation_initiator_stack` a browser `navigation_initiator_link` names.
pub fn navigation_document(
    store: &Path,
    artifacts_root: &Path,
    requests: &SharedIndex,
    events: &std::sync::Mutex<crate::event_index::Indexes>,
    session_id: Option<u64>,
    process_id: u64,
    sequence: u64,
) -> Result<Value> {
    let (stack, coverage, index_behind) = located_record(
        store,
        events,
        session_id,
        process_id,
        sequence,
        &["navigation_initiator_stack"],
    )?;
    let Some(stack) = stack else {
        return Ok(json!({
            "status": absent_status(coverage),
            "request": {"process_id": process_id, "sequence_number": sequence.to_string()},
            "coverage": coverage.to_json(),
            "index_behind": index_behind,
        }));
    };
    let Some((record, kind, target)) = payload(&stack).as_deref().and_then(decode_navigation)
    else {
        return Ok(json!({"status": "malformed", "request": {
            "session_id": stack["session_id"], "process_id": stack["process_id"],
            "sequence_number": stack["sequence_number"]},
            "coverage": coverage.to_json()}));
    };
    let (mut document, _) = resolve_stored(
        store,
        artifacts_root,
        requests,
        &stack,
        &record,
        process_id,
        None,
    )?;
    document["navigation"] = json!({"kind": kind, "target_frame_id": target.to_string()});
    document["coverage"] = coverage.to_json();
    Ok(document)
}

/// Payload bytes of a debugger observation's own frame: the listener, the
/// timer callback or the throw site (protocol/native-debugger-observation-v1.md).
fn observation_site(kind: &str, payload: &[u8]) -> Option<[u8; FRAME]> {
    let at = match kind {
        "listener_dispatch" | "exception_observation" => 84,
        "timer_observation" => 92,
        _ => return None,
    };
    let site: [u8; FRAME] = payload[at..at + FRAME].try_into().ok()?;
    site.iter().any(|b| *b != 0).then_some(site)
}

/// One debugger record (types 40 to 45 and 66 to 69) of a renderer: its stack
/// resolved like a request's and its own frame resolved alone.
pub fn observation_document(
    store: &Path,
    artifacts_root: &Path,
    requests: &SharedIndex,
    events: &std::sync::Mutex<crate::event_index::Indexes>,
    session_id: Option<u64>,
    process_id: u64,
    sequence: u64,
) -> Result<Value> {
    let types: Vec<&str> = crate::debugger_observation::TYPES
        .into_iter()
        .chain(crate::debugger_observation::PAUSE_TYPES)
        .collect();
    let (event, coverage, index_behind) =
        located_record(store, events, session_id, process_id, sequence, &types)?;
    let Some(event) = event else {
        return Ok(json!({
            "status": absent_status(coverage),
            "request": {"process_id": process_id, "sequence_number": sequence.to_string()},
            "coverage": coverage.to_json(),
            "index_behind": index_behind,
        }));
    };
    let decoded = crate::debugger_observation::decode(&event);
    let mut stack = payload(&event).unwrap_or_default();
    let site = decoded
        .as_ref()
        .and_then(|_| observation_site(event["type"].as_str().unwrap_or(""), &stack));
    let record = decoded.as_ref().and_then(|_| {
        stack[80..].fill(0);
        decode_record(&stack)
    });
    let (Some(observation), Some(record)) = (decoded, record) else {
        return Ok(json!({"status": "malformed", "request": {
            "session_id": event["session_id"], "process_id": event["process_id"],
            "sequence_number": event["sequence_number"]},
            "coverage": coverage.to_json()}));
    };
    let (mut document, site) = resolve_stored(
        store,
        artifacts_root,
        requests,
        &event,
        &record,
        process_id,
        site.as_ref(),
    )?;
    document["observation"] = json!({"type": observation["type"], "detail": observation["detail"],
        "site": site});
    document["coverage"] = coverage.to_json();
    Ok(document)
}
