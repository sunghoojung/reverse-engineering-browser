//! Frame resolution: each frame of a decoded stack resolved only through
//! retained identities and sources, or kept raw with the reason it is not,
//! and the cache of resolved initiator frames rows share.
use super::{
    ASYNC_NOT_SHOWN, ASYNC_NOT_SHOWN_V1, ASYNC_NOT_SHOWN_V2, FRAME, Frame, LATER_LOADS_NOT_SHOWN,
    LATER_LOADS_STILL_NOT_SHOWN, MAX_ARTIFACT, Record, SYNC_LIMIT, Scope, ScriptScope,
    decode::{decode_artifact, decode_segment_artifact, header_record},
    identity::{
        Identity, IdentityKey, decode_identity, find_source, function_name, positions, wasm_names,
    },
};
use crate::{error::Result, evidence, lone_surrogates};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
    time::{Duration, Instant},
};

fn unresolved(reason: &str) -> Value {
    json!({"status": "unresolved", "reason": reason})
}

fn frame_kind(frame: &Frame) -> &'static str {
    match (frame.kind, frame.combinator) {
        (1, _) => "javascript",
        (2, _) => "wasm",
        (3, _) => "await",
        (_, 1) => "promise_all",
        (_, 2) => "promise_all_settled",
        _ => "promise_any",
    }
}

pub(super) struct Source {
    artifact_id: Value,
    url: Value,
    text: Option<String>,
    names: HashMap<u32, String>,
    positions: HashMap<u32, (usize, u64, u64)>,
}

/// The retained bytes a script identity's digest names, or why there are none.
/// The newest artifact of this session that matches.
pub(super) fn newest<'a>(
    artifacts: &'a [Value],
    session: &str,
    matches: impl Fn(&Value) -> bool,
) -> Option<&'a Value> {
    artifacts
        .iter()
        .rev()
        .find(|a| a["session_id"].as_str() == Some(session) && matches(a))
}

fn load_source(
    identity: Option<&Identity>,
    offsets: &BTreeSet<u32>,
    artifacts: &[Value],
    session: &str,
    read: &dyn Fn(&Value, usize) -> Result<Vec<u8>>,
) -> std::result::Result<Source, &'static str> {
    let (identity, artifact) = find_source(identity, |identity, sha| {
        let kind = if identity.wasm { "wasm" } else { "javascript" };
        let sha = hex::encode(sha);
        newest(artifacts, session, |a| {
            a["kind"] == kind && a["sha256"] == sha.as_str()
        })
    })?;
    let bytes = read(artifact, usize::MAX).map_err(|_| "source_artifact_unreadable")?;
    let mut source = Source {
        artifact_id: artifact["artifact_id"].clone(),
        url: artifact["url"].clone(),
        text: None,
        names: HashMap::new(),
        positions: HashMap::new(),
    };
    if identity.wasm {
        source.names = wasm_names(&bytes);
    } else {
        // U+FFFD for a lone surrogate keeps every byte offset and UTF-16 column.
        let text = lone_surrogates::text(&bytes)
            .map(|(text, _)| text.into_owned())
            .ok_or("source_not_utf8")?;
        source.positions = positions(&text, offsets);
        source.text = Some(text);
    }
    Ok(source)
}

fn state_name(state: u8) -> &'static str {
    match state {
        1 => "captured",
        2 => "no_script",
        3 => "unsupported_thread",
        4 => "not_retained_artifact_unavailable",
        5 => "not_retained_budget",
        _ => "not_walked_thread_limit",
    }
}

/// What asked for a request that started with no script. Null in every other state,
/// and for a record of an earlier browser, which did not say.
fn starter_name(record: &Record) -> Option<&'static str> {
    (record.version == 4 && record.state == 2).then_some(match record.starter {
        1 => "parser",
        2 => "style",
        3 => "module_import",
        4 => "script_not_held",
        _ => "not_known",
    })
}

fn callers_not_shown(version: u16, stack_event: &Value) -> Vec<&'static str> {
    let mut callers = match version {
        1 => ASYNC_NOT_SHOWN_V1.to_vec(),
        2 => ASYNC_NOT_SHOWN_V2.to_vec(),
        _ => ASYNC_NOT_SHOWN.to_vec(),
    };
    if stack_event["type"] == "request_initiator_stack" {
        callers.push(if version >= 4 {
            LATER_LOADS_STILL_NOT_SHOWN
        } else {
            LATER_LOADS_NOT_SHOWN
        });
    }
    callers
}

/// A record state with no walk, so no digest, frames or segments.
pub(super) fn unwalked_state(state: u8) -> bool {
    matches!(state, 2 | 3 | 6)
}

/// A record's summary without its frames: state, depth, digest and innermost frame.
pub fn summary(record: &Record) -> Value {
    let walked = !unwalked_state(record.state);
    let f = &record.innermost;
    json!({
        "state": state_name(record.state),
        "total_depth": record.total,
        "recorded": record.recorded,
        "async_frames": record.async_frames,
        "digest": walked.then(|| hex::encode(record.digest)),
        "innermost": walked.then(|| json!({"kind": f.kind, "script_id": f.script_id,
            "position": f.position, "detail": f.detail})),
    })
}

pub(crate) fn task_kind(kind: u8) -> &'static str {
    match kind {
        1 => "set_timeout",
        2 => "set_interval",
        3 => "request_animation_frame",
        4 => "request_idle_callback",
        5 => "post_message",
        6 => "xhr_send",
        7 => "post_task",
        8 => "event",
        9 => "microtask",
        10 => "message_port",
        11 => "broadcast_channel",
        _ => "worker_message",
    }
}

pub(crate) fn segment_state(state: u8) -> &'static str {
    match state {
        1 => "captured",
        4 => "not_retained_artifact_unavailable",
        5 => "not_retained_budget",
        7 => "no_script",
        8 => "origin_rejected",
        _ => "not_recorded",
    }
}

/// The call that registered a microtask's promise reaction, when recorded.
fn registration_name(registration: u8) -> Option<&'static str> {
    match registration {
        1 => Some("then"),
        2 => Some("catch"),
        3 => Some("finally"),
        4 => Some("await"),
        _ => None,
    }
}

type Sources = HashMap<IdentityKey, std::result::Result<Source, &'static str>>;

pub(super) fn identity_key(scope: ScriptScope, script: u32) -> IdentityKey {
    (scope.0, scope.1.isolate_key, script)
}

/// Each script's retained source, loaded once for every frame that names it.
pub(super) fn load_sources<'a>(
    frames: impl Iterator<Item = (ScriptScope, &'a Frame)>,
    identities: &HashMap<IdentityKey, Identity>,
    artifacts: &[Value],
    session: &str,
    read: &dyn Fn(&Value, usize) -> Result<Vec<u8>>,
) -> Sources {
    let mut by_script: BTreeMap<IdentityKey, BTreeSet<u32>> = BTreeMap::new();
    for (scope, frame) in frames.filter(|(_, f)| f.script_id != 0) {
        let offsets = by_script
            .entry(identity_key(scope, frame.script_id))
            .or_default();
        if matches!(frame.kind, 1 | 3) {
            offsets.insert(frame.position);
            offsets.insert(frame.detail);
        }
    }
    by_script
        .into_iter()
        .map(|(script, offsets)| {
            let source = load_source(identities.get(&script), &offsets, artifacts, session, read);
            (script, source)
        })
        .collect()
}

pub(super) fn frame_value(
    index: usize,
    frame: &Frame,
    is_async: bool,
    scope: ScriptScope,
    sources: &Sources,
    identities: &HashMap<IdentityKey, Identity>,
) -> Value {
    let key = identity_key(scope, frame.script_id);
    let mut value = json!({
        "index": index,
        "kind": frame_kind(frame),
        "async": is_async,
        "script_id": frame.script_id,
    });
    if frame.kind == 4 {
        value["promise_index"] = json!(frame.position);
        value["resolution"] = json!({"status": "builtin"});
        return value;
    }
    let source = sources.get(&key);
    if frame.kind == 2 {
        value["function_index"] = json!(frame.detail);
        value["module_offset"] = json!(frame.position);
        // The module digest is the function's identity across sessions;
        // researcher names join to it.
        if let Some(sha) = identities.get(&key).and_then(|identity| identity.sha256) {
            value["module_sha256"] = json!(hex::encode(sha));
        }
        value["resolution"] = match source {
            Some(Ok(source)) => json!({
                "status": "resolved",
                "artifact_id": source.artifact_id,
                "url": source.url,
                "function_name": source.names.get(&frame.detail),
            }),
            Some(Err(reason)) => unresolved(reason),
            None => unresolved("script_identity_missing"),
        };
        return value;
    }
    value["position"] = json!(frame.position);
    value["function_position"] = json!(frame.detail);
    value["constructor"] = json!(frame.flags & 1 != 0);
    value["top_level"] = json!(frame.flags & 2 != 0);
    let identity = identities.get(&key);
    value["eval"] = json!(identity.is_some_and(|i| i.eval));
    value["resolution"] = match source {
        Some(Ok(source)) => match (
            source.positions.get(&frame.position),
            source.text.as_deref(),
            identity,
        ) {
            (Some(&(_, line, column)), Some(text), Some(identity)) => {
                let name = (frame.flags & 2 == 0)
                    .then(|| source.positions.get(&frame.detail))
                    .flatten()
                    .and_then(|&(byte, _, _)| function_name(text, byte));
                let (document_line, document_column) = identity.document_position(line, column);
                json!({
                    "status": "resolved",
                    "artifact_id": source.artifact_id,
                    "url": source.url,
                    "artifact_line": line,
                    "artifact_column": column,
                    "line": document_line,
                    "column": document_column,
                    "function_name": name,
                })
            }
            _ => unresolved("position_outside_source"),
        },
        Some(Err(reason)) => unresolved(reason),
        None => unresolved("script_identity_missing"),
    };
    value
}

/// The stack document for one decoded record. `read` returns verified
/// artifact bytes up to a limit.
pub fn resolve(
    stack_event: &Value,
    record: &Record,
    identities: &HashMap<IdentityKey, Identity>,
    artifacts: &[Value],
    read: &dyn Fn(&Value, usize) -> Result<Vec<u8>>,
) -> Value {
    let state = state_name(record.state);
    let session = stack_event["session_id"].as_str().unwrap_or("");
    let digest = hex::encode(record.digest);
    let tasks = record.version != 1;
    let process = stack_event["process_id"].as_u64().unwrap_or(0) as u32;
    let own: ScriptScope = (process, record.scope);
    let mut document = json!({
        "status": "recorded",
        "request": {
            "session_id": stack_event["session_id"],
            "process_id": stack_event["process_id"],
            "request_id": stack_event["request_id"],
            "frame_id": stack_event["frame_id"],
            "sequence_number": stack_event["sequence_number"],
            "parent_event_id": stack_event["parent_event_id"],
        },
        "state": state,
        "starter": starter_name(record),
        "asked_earlier": record.asked_earlier(),
        "total_depth": record.total,
        "recorded": record.recorded,
        "omitted": record.omitted,
        "omitted_after_index": (record.omitted != 0).then_some(SYNC_LIMIT / 2 - 1),
        "async_frames": record.async_frames,
        "async_segments": record.async_segments,
        "async_truncated": record.flags & 0x04 != 0,
        "task_chain_cut": tasks && record.flags & 0x08 != 0,
        "task_chain_truncated": record.flags & 0x10 != 0,
        "async_callers_not_shown": callers_not_shown(record.version, stack_event),
        "scope": (record.scope.thread != 0).then(|| record.scope.to_json()),
        "wasm_frames": record.wasm_frames,
        "digest": (!unwalked_state(record.state)).then_some(&digest),
        "frames_retained": false,
        "frames": [],
        "task_segments": [],
    });
    if unwalked_state(record.state) {
        return document;
    }
    let decoded = newest(artifacts, session, |a| {
        a["kind"] == "stack" && a["sha256"] == digest.as_str()
    })
    .and_then(|artifact| read(artifact, MAX_ARTIFACT).ok())
    .and_then(|content| decode_artifact(&content, record, process));
    let retained = decoded.is_some();
    document["frames_retained"] = json!(retained);
    let (frames, segments) = decoded.unwrap_or_else(|| (vec![record.innermost], Vec::new()));
    // A segment's frames are read where its own artifact says they were walked:
    // a message carries segments from another thread or process.
    let segment_frames: Vec<Option<(Vec<Frame>, ScriptScope)>> = segments
        .iter()
        .map(|segment| {
            let sha = hex::encode(segment.digest);
            segment
                .has_frames()
                .then(|| {
                    newest(artifacts, session, |a| {
                        a["kind"] == "stack" && a["sha256"] == sha.as_str()
                    })
                })
                .flatten()
                .and_then(|artifact| read(artifact, MAX_ARTIFACT).ok())
                .and_then(|content| decode_segment_artifact(&content, segment.recorded))
                .map(|(frames, scope)| (frames, scope.unwrap_or((process, Scope::DOCUMENT))))
        })
        .collect();
    let sources = load_sources(
        frames.iter().map(|frame| (own, frame)).chain(
            segment_frames
                .iter()
                .flatten()
                .flat_map(|(frames, scope)| frames.iter().map(move |frame| (*scope, frame))),
        ),
        identities,
        artifacts,
        session,
        read,
    );
    document["frames"] = frames
        .iter()
        .enumerate()
        .map(|(index, frame)| {
            frame_value(
                index,
                frame,
                // The one frame of an unretained stack is its innermost.
                retained && index >= record.recorded as usize,
                own,
                &sources,
                identities,
            )
        })
        .collect();
    document["task_segments"] = segments
        .iter()
        .zip(&segment_frames)
        .enumerate()
        .map(|(index, (segment, frames))| {
            let scope = frames.as_ref().map(|(_, scope)| *scope);
            json!({
                "index": index,
                "kind": task_kind(segment.kind),
                "state": segment_state(segment.state),
                "registration": registration_name(segment.registration),
                "recorded": segment.recorded,
                "bounded": segment.flags & 1 != 0,
                // A not_recorded microtask: whether promise stacks were on.
                "promise_stacks_on": (segment.kind == 9).then_some(segment.flags & 2 != 0),
                "digest": segment.has_frames().then(|| hex::encode(segment.digest)),
                "frames_retained": frames.is_some(),
                "scope": scope.map(|(segment_process, segment_scope)| {
                    let mut value = segment_scope.to_json();
                    value["process_id"] = json!(segment_process);
                    value["elsewhere"] = json!((segment_process, segment_scope) != own);
                    value["other_process"] = json!(segment_process != process);
                    value
                }),
                "frames": frames.as_ref().map(|(frames, scope)| frames.iter().enumerate()
                    .map(|(i, frame)| frame_value(i, frame, false, *scope, &sources, identities))
                    .collect::<Vec<_>>()).unwrap_or_default(),
            })
        })
        .collect();
    document
}

/// A `script_cookie` call's walked stack by digest, else its innermost frame
/// alone, read in the given isolate.
pub fn resolve_call(
    event: &Value,
    scope: Scope,
    innermost: &[u8; FRAME],
    digest: Option<[u8; 32]>,
    identities: &HashMap<IdentityKey, Identity>,
    artifacts: &[Value],
    read: &dyn Fn(&Value, usize) -> Result<Vec<u8>>,
) -> Value {
    let mut record = Record {
        version: 1,
        scope,
        task_segments: 0,
        state: 1,
        flags: 0x08,
        total: 1,
        recorded: 1,
        omitted: 0,
        async_frames: 0,
        async_segments: 0,
        wasm_frames: 0,
        scripts: 0,
        digest: digest.unwrap_or_default(),
        innermost: Frame::read(innermost),
        starter: 0,
    };
    let session = event["session_id"].as_str().unwrap_or("");
    let header = digest
        .and_then(|digest| {
            let sha = hex::encode(digest);
            newest(artifacts, session, |a| {
                a["kind"] == "stack" && a["sha256"] == sha.as_str()
            })
        })
        .and_then(|artifact| read(artifact, MAX_ARTIFACT).ok())
        .and_then(|content| header_record(&content, record.innermost));
    if let Some(header) = header {
        record.flags |= header.flags & 0x06;
        record.total = header.total;
        record.recorded = header.recorded;
        record.omitted = header.omitted;
        record.async_frames = header.async_frames;
        record.async_segments = header.async_segments;
    }
    let mut document = resolve(event, &record, identities, artifacts, read);
    if digest.is_none() {
        document["digest"] = Value::Null;
    }
    document
}

/// Why a row's frame has no resolution yet: this answer ran out of time.
const NOT_RESOLVED_YET: &str = "not_resolved_yet";

/// The script one or more rows' innermost frames are in. Ordered by the digest
/// of its source first, so one source is read once for every script that has it.
type Script = (Option<String>, String, IdentityKey);

/// The rows whose innermost frame is in one script: the row's place in the
/// answer, the key its outcome is kept under, and the frame.
#[derive(Default)]
struct Waiting {
    identity: Option<Identity>,
    rows: Vec<(usize, String, Frame)>,
}

/// Resolves `get_requests` rows' innermost frames, keeping settled outcomes (protocol/request-index-v2.md).
#[derive(Default)]
pub struct InitiatorFrames(pub(super) HashMap<String, Value>);

impl InitiatorFrames {
    const KEPT: usize = 4096;
    /// How long one answer reads sources for its rows. A page can name hundreds
    /// of scripts, and the next answer waits for this one.
    const BUDGET: Duration = Duration::from_secs(1);

    /// Whether any row of `document` has a frame to resolve.
    pub fn wanted(document: &Value) -> bool {
        document["requests"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| !row["initiator_frame"].is_null()))
    }

    /// False when rows were left for a later answer. Each of them says so.
    pub fn resolve(&mut self, document: &mut Value, artifacts_root: &Path) -> bool {
        self.resolve_with(document, artifacts_root, Self::BUDGET, |wanted| {
            evidence::select_artifacts(artifacts_root, |a| {
                matches!(a["kind"].as_str(), Some("javascript" | "wasm"))
                    && a["sha256"].as_str().is_some_and(|sha| wanted.contains(sha))
            })
            .unwrap_or_default()
        })
    }

    /// Script by script, so an answer has at least one more script resolved
    /// than the last one had, whatever `budget` is.
    pub(super) fn resolve_with(
        &mut self,
        document: &mut Value,
        artifacts_root: &Path,
        budget: Duration,
        manifest: impl FnOnce(&BTreeSet<String>) -> Vec<Value>,
    ) -> bool {
        let Some(rows) = document["requests"].as_array_mut() else {
            return true;
        };
        let mut scripts: BTreeMap<Script, Waiting> = BTreeMap::new();
        for (at, row) in rows.iter_mut().enumerate() {
            let raw = row["initiator_frame"].take();
            let (Some(frame), Some(session)) = (
                raw["frame"]
                    .as_str()
                    .and_then(|hex| hex::decode(hex).ok())
                    .and_then(|bytes| <[u8; FRAME]>::try_from(bytes).ok()),
                raw["session_id"].as_str(),
            ) else {
                continue;
            };
            let key = format!(
                "{session}:{}:{}:{}",
                raw["process_id"], raw["isolate_key"], raw["frame"]
            );
            if let Some(kept) = self.0.get(&key) {
                row["initiator_frame"] = kept.clone();
                continue;
            }
            let frame = Frame::read(&frame);
            let isolate = Scope::of_row(
                raw["thread"].as_u64().unwrap_or(0),
                raw["isolate_key"]
                    .as_str()
                    .and_then(|key| key.parse().ok())
                    .unwrap_or(0),
            )
            .isolate_key;
            let process = raw["process_id"].as_u64().unwrap_or(0) as u32;
            let identity = raw["identity"]
                .as_str()
                .and_then(|hex| hex::decode(hex).ok())
                .and_then(|bytes| decode_identity(&bytes))
                .filter(|(key, script, _)| (*key, *script) == (isolate, frame.script_id))
                .map(|(_, _, identity)| identity);
            let sha256 = identity.as_ref().and_then(|i| i.sha256).map(hex::encode);
            let script = (process, isolate, frame.script_id);
            let waiting = scripts
                .entry((sha256, session.to_owned(), script))
                .or_default();
            waiting.identity = identity;
            waiting.rows.push((at, key, frame));
        }
        if scripts.is_empty() {
            return true;
        }
        let wanted: BTreeSet<String> = scripts.keys().filter_map(|key| key.0.clone()).collect();
        let artifacts = manifest(&wanted);
        let last = std::cell::RefCell::new((Value::Null, Vec::new()));
        let read = |artifact: &Value, limit: usize| -> Result<Vec<u8>> {
            let mut last = last.borrow_mut();
            if last.0 != artifact["sha256"] {
                let bytes = evidence::content(artifacts_root, artifact, limit)?;
                *last = (artifact["sha256"].clone(), bytes);
            }
            Ok(last.1.clone())
        };
        let deadline = Instant::now() + budget;
        let (mut sources_read, mut all) = (0, true);
        for ((sha256, session, script), waiting) in scripts {
            if sha256.is_some() {
                sources_read += 1;
                if sources_read > 1 && Instant::now() >= deadline {
                    all = false;
                    for (at, _, _) in waiting.rows {
                        rows[at]["initiator_frame"] = unresolved(NOT_RESOLVED_YET);
                    }
                    continue;
                }
            }
            self.settle(rows, script, waiting, &artifacts, &session, &read);
        }
        all
    }

    /// Resolves the rows of one script and keeps what will not change.
    fn settle(
        &mut self,
        rows: &mut [Value],
        script: IdentityKey,
        waiting: Waiting,
        artifacts: &[Value],
        session: &str,
        read: &dyn Fn(&Value, usize) -> Result<Vec<u8>>,
    ) {
        let (process, isolate_key, _) = script;
        // Only the isolate tells a script apart; the thread is for display.
        let scope: ScriptScope = (
            process,
            Scope {
                isolate_key,
                ..Scope::DOCUMENT
            },
        );
        let identities: HashMap<_, _> = waiting
            .identity
            .into_iter()
            .map(|identity| (script, identity))
            .collect();
        let frames = waiting.rows.iter().map(|(_, _, frame)| (scope, frame));
        let sources = load_sources(frames, &identities, artifacts, session, read);
        for (at, key, frame) in &waiting.rows {
            let mut value = frame_value(0, frame, false, scope, &sources, &identities);
            let resolution = value["resolution"].take();
            let pending = matches!(
                resolution["reason"].as_str(),
                Some("script_identity_missing" | "source_artifact_missing")
            );
            if !pending {
                if self.0.len() == Self::KEPT {
                    self.0.clear();
                }
                self.0.insert(key.clone(), resolution.clone());
            }
            rows[*at]["initiator_frame"] = resolution;
        }
    }
}
