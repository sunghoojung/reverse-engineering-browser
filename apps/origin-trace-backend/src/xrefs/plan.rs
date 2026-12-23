//! What one selection resolves to before its events are read: the plan a
//! page's pass follows, with its byte prefilter, and the rows known without
//! reading events.
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Mutex,
};

use regex::bytes::Regex;
use serde_json::{Value, json};

use super::{
    Direction, Sink,
    query::{Selection, VmHandlerInput, XrefQuery},
    row::{
        ArtifactRef, Row, Target, artifact_ref, artifact_row, event_row, operation, pretty,
        text_id, unsigned,
    },
    wasm::{WasmModule, emit_wasm_static, inspect_module},
};
use crate::{
    error::{Error, Result},
    evidence,
    store_scan::{Reader, Stores, field_pattern, same_session},
};

const FINGERPRINT_CATEGORIES: [&str; 8] = [
    "canvas",
    "webgl",
    "web_audio",
    "navigator",
    "permissions",
    "storage",
    "webrtc",
    "runtime",
];

fn compile(alternatives: &[String]) -> Result<Regex> {
    Regex::new(&alternatives.join("|"))
        .map_err(|_| Error::new(500, "Cross-reference filter failed"))
}

pub(super) fn parse_event(record: &[u8]) -> Option<Value> {
    serde_json::from_slice::<Value>(record)
        .ok()
        .filter(Value::is_object)
}

/// Finds an event by exact identity. `process` of `None` matches any stream,
/// which only the artifact creator lookup uses when no capture event exists.
fn find_events(
    reader: &Reader<'_>,
    store: &Path,
    end: u64,
    session: u64,
    process: Option<u64>,
    sequence: u64,
) -> Result<Vec<Value>> {
    let needle = compile(&[field_pattern("sequence_number", sequence)])?;
    let mut found = Vec::new();
    reader.lines(store, 0, end, Some(&needle), &mut |_, record| {
        let event = parse_event(record)?;
        if same_session(&event, session)
            && unsigned(&event["sequence_number"]) == sequence
            && process.is_none_or(|process| unsigned(&event["process_id"]) == process)
            && event["type"] != "gap"
        {
            found.push(event);
        }
        Some(found.len() < 2)
    })?;
    Ok(found)
}

/// The state a page needs beyond the window: everything built once per selection.
/// One value exists per selection, behind an `Arc`, so variant size is irrelevant.
#[allow(clippy::large_enum_variant)]
pub(super) enum Plan {
    Unresolved {
        selection: Value,
    },
    Request {
        selection: Value,
        prefilter: Regex,
        root: Value,
        session: u64,
    },
    Api {
        selection: Value,
        prefilter: Regex,
        root: Value,
        session: u64,
        category: String,
        event_type: String,
        payload: Value,
        script_names: ScriptNames,
    },
    Artifact {
        selection: Value,
        prefilter: Regex,
        session: u64,
        session_text: String,
        artifact: u64,
        artifact_text: String,
        info: ArtifactRef,
        creator: Option<Value>,
        capture: Option<Value>,
        creator_id: u64,
        parent: Option<(String, ArtifactRef)>,
        children: Vec<(String, ArtifactRef)>,
        wasm: Option<WasmModule>,
        wasm_note: Option<String>,
        /// The manifest row, to reread module bytes for the static rows of a
        /// page. The bytes are not kept between requests.
        record: Value,
    },
    VmHandler {
        selection: Value,
        prefilter: Regex,
        session: u64,
        samples: Vec<Value>,
        parents: HashSet<(u64, u64)>,
        sample_count: u64,
        omissions: Vec<String>,
    },
}

const MODULE_UNAVAILABLE: &str = "The retained module bytes are unavailable.";

impl Plan {
    pub(super) fn resolved(&self) -> bool {
        !matches!(self, Self::Unresolved { .. })
    }
    /// False when the module bytes could not be read, which can be put right
    /// without a change of the manifest.
    pub(super) fn read_all(&self) -> bool {
        !matches!(self, Self::Artifact { wasm_note: Some(note), .. } if note == MODULE_UNAVAILABLE)
    }
    pub(super) fn selection(&self) -> &Value {
        match self {
            Self::Unresolved { selection }
            | Self::Request { selection, .. }
            | Self::Api { selection, .. }
            | Self::Artifact { selection, .. }
            | Self::VmHandler { selection, .. } => selection,
        }
    }
}

fn unresolved(kind: &str, reason: &str, detail: &str) -> Plan {
    Plan::Unresolved {
        selection: json!({"kind":kind,"status":"unavailable","label":null,"reason":reason,"detail":detail}),
    }
}

fn resolved(kind: &str, label: Option<String>) -> Value {
    json!({"kind":kind,"status":"resolved","label":label})
}

/// The manifest record of one artifact of `session`, from the index of the
/// whole manifest. None when it is not retained for that session; a manifest
/// that cannot be read is an error, never a missing artifact.
fn session_artifact(root: &Path, session: u64, artifact: &str) -> Result<Option<Value>> {
    match evidence::find_artifact(root, artifact) {
        Ok(record) => Ok(Some(record).filter(|record| same_session(record, session))),
        Err(error) if error.status == 404 => Ok(None),
        Err(error) => Err(error),
    }
}

/// Names of the scripts matching API calls ran in, looked up by artifact ID
/// as the rows that name them are read, so no manifest window bounds them. A
/// name is a label: one that cannot be read leaves the row its artifact ID.
pub(super) struct ScriptNames {
    root: PathBuf,
    session: u64,
    names: Mutex<HashMap<String, Option<String>>>,
}
impl ScriptNames {
    pub(super) fn get(&self, artifact: &str) -> Option<String> {
        self.names
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(artifact.to_owned())
            .or_insert_with(|| {
                session_artifact(&self.root, self.session, artifact)
                    .ok()
                    .flatten()
                    .map(|record| artifact_ref(&record).name)
            })
            .clone()
    }
}

pub(super) fn build_plan(
    query: &XrefQuery,
    stores: &Stores,
    reader: &Reader<'_>,
    end: u64,
    handler: Option<VmHandlerInput>,
) -> Result<Plan> {
    let store = &stores.events;
    Ok(match &query.selection {
        Selection::Request {
            session,
            process,
            sequence,
            request,
        } => {
            let found = find_events(reader, store, end, *session, Some(*process), *sequence)?;
            match found.as_slice() {
                [] => unresolved(
                    "request",
                    "not-retained",
                    "This exact request is no longer retained in the event store.",
                ),
                [root]
                    if root["category"] == "network"
                        && unsigned(&root["request_id"]) == *request =>
                {
                    // A captured response names only its parent lifecycle event,
                    // so every capture is a candidate.
                    let mut patterns = vec![
                        field_pattern("request_id", request),
                        field_pattern("parent_event_id", sequence),
                        r#""type":"artifact_captured""#.to_owned(),
                    ];
                    let initiator = unsigned(&root["initiator_request_id"]);
                    if unsigned(&root["initiator_process_id"]) != 0 && initiator != 0 {
                        patterns.push(field_pattern("request_id", initiator));
                    }
                    let parent = unsigned(&root["parent_event_id"]);
                    if parent != 0 {
                        patterns.push(field_pattern("sequence_number", parent));
                    }
                    Plan::Request {
                        selection: resolved("request", None),
                        prefilter: compile(&patterns)?,
                        root: root.clone(),
                        session: *session,
                    }
                }
                [_] => unresolved(
                    "request",
                    "identity-mismatch",
                    "The retained event at this identity is not this network request.",
                ),
                _ => unresolved(
                    "request",
                    "ambiguous",
                    "More than one retained event has this identity. Choose the evidence explicitly.",
                ),
            }
        }
        Selection::Api {
            session,
            process,
            sequence,
        } => {
            let found = find_events(reader, store, end, *session, Some(*process), *sequence)?;
            match found.as_slice() {
                [] => unresolved(
                    "api",
                    "not-retained",
                    "This exact event is no longer retained in the event store.",
                ),
                [root]
                    if FINGERPRINT_CATEGORIES
                        .contains(&root["category"].as_str().unwrap_or(""))
                        && matches!(root["type"].as_str(), Some("api_call" | "property_read")) =>
                {
                    let payload = root["payload"].clone();
                    let mut patterns = vec![
                        format!(
                            r#""payload":"{}""#,
                            regex::escape(payload.as_str().unwrap_or(""))
                        ),
                        field_pattern("parent_event_id", sequence),
                    ];
                    let parent = unsigned(&root["parent_event_id"]);
                    if parent != 0 {
                        patterns.push(field_pattern("sequence_number", parent));
                    }
                    Plan::Api {
                        selection: resolved("api", Some(operation(root))),
                        prefilter: compile(&patterns)?,
                        root: root.clone(),
                        session: *session,
                        category: root["category"].as_str().unwrap_or("").to_owned(),
                        event_type: root["type"].as_str().unwrap_or("").to_owned(),
                        payload,
                        script_names: ScriptNames {
                            root: stores.artifacts.clone(),
                            session: *session,
                            names: Default::default(),
                        },
                    }
                }
                [_] => unresolved(
                    "api",
                    "unsupported-event",
                    "The selected event is not a fingerprint API call or property read.",
                ),
                _ => unresolved(
                    "api",
                    "ambiguous",
                    "More than one retained event has this identity. Choose the evidence explicitly.",
                ),
            }
        }
        Selection::Artifact {
            session,
            artifact,
            byte_offset,
        } => artifact_plan(stores, reader, end, *session, *artifact, *byte_offset)?,
        Selection::VmHandler {
            session,
            instruction_pointer,
            ..
        } => vm_plan(handler.unwrap_or_default(), *session, *instruction_pointer)?,
    })
}

fn artifact_plan(
    stores: &Stores,
    reader: &Reader<'_>,
    end: u64,
    session: u64,
    artifact: u64,
    byte_offset: Option<u32>,
) -> Result<Plan> {
    let artifact_text = artifact.to_string();
    let Some(record) = &session_artifact(&stores.artifacts, session, &artifact_text)? else {
        return Ok(unresolved(
            "artifact",
            "not-retained",
            "This exact artifact is not in the retained manifest for this session.",
        ));
    };
    let info = artifact_ref(record);
    let creator_id = unsigned(&record["creator_event_id"]);
    let parent_id = text_id(&record["parent_artifact_id"]);
    let parent = match parent_id.as_str() {
        "0" => None,
        _ => session_artifact(&stores.artifacts, session, &parent_id)?
            .map(|parent| (parent_id.clone(), artifact_ref(&parent))),
    };
    let deadline = std::time::Instant::now() + crate::artifact_lookup::LOOKUP_DEADLINE;
    let mut children: Vec<_> =
        crate::artifact_lookup::children(&stores.artifacts, artifact, deadline)?
            .iter()
            .filter(|candidate| same_session(candidate, session))
            .map(|candidate| (text_id(&candidate["artifact_id"]), artifact_ref(candidate)))
            .collect();
    children.sort_by(|(a, _), (b, _)| {
        a.parse::<u64>()
            .unwrap_or(0)
            .cmp(&b.parse::<u64>().unwrap_or(0))
    });
    let mut capture = None;
    let capture_needle = compile(&[r#""type":"artifact_captured""#.to_owned()])?;
    reader.lines(
        &stores.events,
        0,
        end,
        Some(&capture_needle),
        &mut |_, record| {
            let event = parse_event(record)?;
            if same_session(&event, session) && unsigned(&event["artifact_id"]) == artifact {
                capture = Some(event);
                return Some(false);
            }
            Some(true)
        },
    )?;
    let creator = if creator_id == 0 {
        None
    } else if let Some(capture) = &capture {
        // A renderer's creator record is named by its own process, which the
        // browser's result event carries as initiator_process_id with the
        // record's sequence as parent_event_id. The browser's own creators
        // (a response body, request content) share the event's process, and
        // there initiator_process_id names the renderer that made the request.
        let renderer_creator = !matches!(
            record["capture_origin"].as_str(),
            None | Some("unknown" | "network_response" | "network_request")
        );
        let initiator = unsigned(&capture["initiator_process_id"]);
        let process = if renderer_creator && initiator != 0 {
            initiator
        } else {
            unsigned(&capture["process_id"])
        };
        find_events(
            reader,
            &stores.events,
            end,
            session,
            Some(process),
            creator_id,
        )?
        .into_iter()
        .next()
    } else {
        let found = find_events(reader, &stores.events, end, session, None, creator_id)?;
        if found.len() == 1 {
            found.into_iter().next()
        } else {
            None
        }
    };
    let (wasm, wasm_note) = if info.kind == "wasm" {
        match evidence::read(&stores.artifacts, record) {
            Ok(bytes) => match inspect_module(&bytes, byte_offset) {
                Some(module) => (Some(module), None),
                None => (
                    None,
                    Some("The retained module bytes could not be parsed.".to_owned()),
                ),
            },
            Err(_) => (None, Some(MODULE_UNAVAILABLE.to_owned())),
        }
    } else {
        (None, None)
    };
    let label = wasm
        .as_ref()
        .and_then(|module| module.target.map(|target| module.function_name(target)))
        .or_else(|| Some(info.name.clone()));
    let mut patterns = vec![field_pattern("artifact_id", artifact)];
    if wasm.as_ref().is_some_and(|module| module.target.is_some()) {
        patterns.push(r#""parent_event_id":"?[1-9]"#.to_owned());
        patterns.push(r#""type":"gap""#.to_owned());
    }
    let mut selection = resolved("artifact", label);
    // The module digest and selected function are the researcher-name key.
    if wasm.is_some() {
        selection["wasm_sha256"] = json!(info.sha256);
        if let Some(target) = wasm.as_ref().and_then(|module| module.target) {
            selection["function_index"] = json!(target);
        }
    }
    Ok(Plan::Artifact {
        selection,
        prefilter: compile(&patterns)?,
        session,
        session_text: session.to_string(),
        artifact,
        artifact_text,
        info,
        creator,
        capture,
        creator_id,
        parent,
        children,
        wasm,
        wasm_note,
        record: record.clone(),
    })
}

fn vm_plan(input: VmHandlerInput, session: u64, pc: Option<u64>) -> Result<Plan> {
    if input.not_ready {
        return Ok(unresolved(
            "vm_handler",
            "analysis-not-ready",
            "No VM analysis is loaded yet. Open VM to analyze this capture.",
        ));
    }
    if !input.found {
        return Ok(unresolved(
            "vm_handler",
            "not-retained",
            "This handler is not in the current VM analysis.",
        ));
    }
    let samples: Vec<_> = input
        .samples
        .into_iter()
        .filter(|sample| {
            same_session(&sample["event"], session)
                && pc.is_none_or(|pc| sample["instruction_pointer"].as_u64() == Some(pc))
        })
        .collect();
    let parents = samples
        .iter()
        .map(|sample| {
            (
                unsigned(&sample["event"]["process_id"]),
                unsigned(&sample["event"]["sequence_number"]),
            )
        })
        .collect();
    Ok(Plan::VmHandler {
        selection: resolved("vm_handler", input.label),
        prefilter: compile(&[r#""parent_event_id":"?[1-9]"#.to_owned()])?,
        session,
        samples,
        parents,
        sample_count: input.sample_count,
        omissions: input.omissions,
    })
}

/// Rows known without reading events. Replayed by every page that starts
/// inside them; their count is small next to the event rows.
pub(super) fn static_rows(plan: &Plan, stores: &Stores, sinks: &mut [Sink; 2], needle: &str) {
    let Plan::Artifact {
        session_text,
        artifact_text,
        info,
        creator,
        capture,
        creator_id,
        parent,
        children,
        wasm,
        record,
        ..
    } = plan
    else {
        if let Plan::VmHandler { samples, .. } = plan {
            for sample in samples {
                let reference = &sample["event"];
                let position = sample["instruction_pointer"]
                    .as_u64()
                    .map(|pc| {
                        format!(
                            "pc {pc} ({})",
                            sample["instruction_pointer_units"].as_str().unwrap_or("?")
                        )
                    })
                    .unwrap_or_else(|| format!("byte {}", sample["module_byte_offset"]));
                let row = Row {
                    kind: "dispatch_sample",
                    name: format!("Sample {}", text_id(&reference["sequence_number"])),
                    detail: position,
                    source: "vm".to_owned(),
                    operation: "dispatch_sample".to_owned(),
                    state: "observed",
                    target: Target::Sample(reference, sample.get("monotonic_time_ns")),
                    function: None,
                };
                sinks[0].push(&row, Direction::In, needle);
            }
        }
        return;
    };
    if let Some(event) = creator {
        let name = pretty(event["type"].as_str().unwrap_or("event"));
        let detail = format!(
            "created this artifact · {}",
            event["category"].as_str().unwrap_or("")
        );
        let row = event_row("artifact_creator", name, detail, event);
        sinks[0].push(&row, Direction::In, needle);
    }
    if let Some(event) = capture
        && unsigned(&event["sequence_number"]) != *creator_id
    {
        let row = event_row(
            "artifact_capture",
            "Artifact captured".to_owned(),
            format!(
                "capture event · {}",
                event["category"].as_str().unwrap_or("")
            ),
            event,
        );
        sinks[0].push(&row, Direction::In, needle);
    }
    if let Some((id, parent)) = parent {
        let row = artifact_row(
            "parent_artifact",
            parent.name.clone(),
            format!("parent artifact {id}"),
            session_text,
            id,
            parent,
            None,
        );
        sinks[0].push(&row, Direction::In, needle);
    }
    for (id, child) in children {
        let row = artifact_row(
            "child_artifact",
            child.name.clone(),
            format!("child artifact {id}"),
            session_text,
            id,
            child,
            None,
        );
        sinks[1].push(&row, Direction::Out, needle);
    }
    if let Some(module) = wasm
        && let Ok(bytes) = evidence::read(&stores.artifacts, record)
    {
        emit_wasm_static(
            module,
            &bytes,
            session_text,
            artifact_text,
            info,
            sinks,
            needle,
        );
    }
}
