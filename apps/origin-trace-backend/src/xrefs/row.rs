//! One cross-reference row before it is known to be inside the requested
//! window, the names it shows, and the evidence and identifiers its JSON
//! carries.
use serde_json::{Value, json};

use super::Direction;
use crate::event_window;

const NAME_CHARS: usize = 256;

#[derive(Clone)]
pub(super) struct ArtifactRef {
    pub(super) name: String,
    pub(super) sha256: String,
    byte_size: u64,
    pub(super) kind: String,
}

pub(super) fn artifact_ref(record: &Value) -> ArtifactRef {
    let url = record["url"].as_str().unwrap_or("");
    let path = url.split(['?', '#']).next().unwrap_or("");
    let tail = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let kind = record["kind"].as_str().unwrap_or("artifact").to_owned();
    let name = if tail.is_empty() || tail.contains(':') {
        format!("{kind} {}", record["artifact_id"].as_str().unwrap_or("?"))
    } else {
        truncated(tail)
    };
    ArtifactRef {
        name,
        sha256: record["sha256"].as_str().unwrap_or("").to_owned(),
        byte_size: record["byte_size"].as_u64().unwrap_or(0),
        kind,
    }
}

fn truncated(text: &str) -> String {
    if text.chars().count() <= NAME_CHARS {
        return text.to_owned();
    }
    text.chars().take(NAME_CHARS).collect()
}

pub(super) fn text_id(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => "0".to_owned(),
    }
}

pub(super) fn unsigned(value: &Value) -> u64 {
    event_window::unsigned(value).unwrap_or(0)
}

/// The captured operation text of a marker event, or the event type.
pub(super) fn operation(event: &Value) -> String {
    if event["payload_encoding"] == "hex"
        && matches!(event["type"].as_str(), Some("api_call" | "property_read"))
        && let Some(text) = event["payload"]
            .as_str()
            .and_then(|hex_text| hex::decode(hex_text).ok())
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .filter(|text| !text.trim().is_empty())
    {
        return truncated(&text);
    }
    event["type"].as_str().unwrap_or("event").to_owned()
}

pub(super) fn pretty(kind: &str) -> String {
    kind.replace('_', " ")
}

/// One row before it is known to be inside the requested window. Identifiers
/// are copied out only for rows that are actually returned.
pub(super) struct Row<'a> {
    pub(super) kind: &'static str,
    pub(super) name: String,
    pub(super) detail: String,
    pub(super) source: String,
    pub(super) operation: String,
    pub(super) state: &'static str,
    pub(super) target: Target<'a>,
    /// The Wasm function this row names, in the module's full index space.
    pub(super) function: Option<u32>,
}

pub(super) enum Target<'a> {
    Event(&'a Value),
    Artifact {
        session: &'a str,
        id: &'a str,
        info: &'a ArtifactRef,
        byte_offset: Option<u32>,
    },
    Sample(&'a Value, Option<&'a Value>),
}

impl Row<'_> {
    pub(super) fn matches(&self, needle: &str) -> bool {
        if needle.is_empty() {
            return true;
        }
        [
            self.name.as_str(),
            self.detail.as_str(),
            self.kind,
            self.source.as_str(),
            self.operation.as_str(),
        ]
        .iter()
        .any(|field| field.to_lowercase().contains(needle))
    }

    pub(super) fn json(&self, direction: Direction) -> Value {
        let (evidence, ids, time) = match &self.target {
            Target::Event(event) => event_identity(event),
            Target::Artifact {
                session,
                id,
                info,
                byte_offset,
            } => {
                let mut evidence = json!({"type":"artifact","session_id":session,"artifact_id":id,
                    "sha256":info.sha256,"byte_size":info.byte_size,"kind":info.kind});
                if let Some(offset) = byte_offset {
                    evidence["byte_offset"] = json!(offset);
                }
                (
                    evidence,
                    json!({"session_id":session,"artifact_id":id}),
                    Value::Null,
                )
            }
            Target::Sample(reference, time) => {
                let ids = json!({"session_id":reference["session_id"],
                    "process_id":reference["process_id"],
                    "sequence_number":reference["sequence_number"]});
                let mut evidence = ids.clone();
                evidence["type"] = json!("event");
                (evidence, ids, time.cloned().unwrap_or(Value::Null))
            }
        };
        let mut row = json!({
            "direction": direction.key(),
            "kind": self.kind,
            "name": self.name,
            "detail": self.detail,
            "source": self.source,
            "operation": self.operation,
            "state": self.state,
            "evidence": evidence,
            "ids": ids,
            "time_ns": time,
        });
        if let Some(function) = self.function {
            row["function_index"] = json!(function);
        }
        row
    }
}

fn event_identity(event: &Value) -> (Value, Value, Value) {
    let ids = json!({
        "session_id": event["session_id"],
        "process_id": event["process_id"],
        "sequence_number": event["sequence_number"],
        "navigation_id": event["navigation_id"],
        "frame_id": event["frame_id"],
        "artifact_id": event["artifact_id"],
        "request_id": event["request_id"],
        "parent_event_id": event["parent_event_id"],
    });
    let evidence = json!({
        "type": "event",
        "session_id": event["session_id"],
        "process_id": event["process_id"],
        "sequence_number": event["sequence_number"],
        "category": event["category"],
        "event_type": event["type"],
        "request_id": event["request_id"],
    });
    (evidence, ids, event["monotonic_time_ns"].clone())
}

pub(super) fn event_row<'a>(
    kind: &'static str,
    name: String,
    detail: String,
    event: &'a Value,
) -> Row<'a> {
    Row {
        kind,
        name,
        detail,
        source: event["category"].as_str().unwrap_or("event").to_owned(),
        operation: event["type"].as_str().unwrap_or("event").to_owned(),
        state: "observed",
        target: Target::Event(event),
        function: None,
    }
}

pub(super) fn gap(reason: &str, name: &str, detail: String) -> Value {
    json!({"reason":reason,"name":name,"detail":detail})
}

pub(super) fn artifact_row<'a>(
    kind: &'static str,
    name: String,
    detail: String,
    session: &'a str,
    id: &'a str,
    info: &'a ArtifactRef,
    byte_offset: Option<u32>,
) -> Row<'a> {
    Row {
        kind,
        name,
        detail,
        source: "artifact".to_owned(),
        operation: info.kind.clone(),
        // Import, export and call rows are decoded from retained module bytes.
        state: if kind.starts_with("wasm_") {
            "static"
        } else {
            "observed"
        },
        target: Target::Artifact {
            session,
            id,
            info,
            byte_offset,
        },
        function: None,
    }
}
