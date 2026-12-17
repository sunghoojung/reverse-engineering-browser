//! `script_compiled` records (protocol/native-compiled-scripts-v3.md): one per
//! script V8 compiled, or tried to, with the SHA-256 of the text V8 saw and
//! what became of the text. Every rule here mirrors `IsValidScriptCompiled` in
//! src/capture/event.cpp, `valid_script_compiled` in the Python validator and
//! the overlay's encoder; a record any of them refuses is neither decoded nor
//! counted. Versions 1 and 2 are read as they were written: they have no
//! outcome, origin or world, which the decoded object says by omitting them.
use crate::event_window::unsigned;
use serde_json::{Value, json};

pub const TYPE: &str = "script_compiled";
const PAYLOAD_BYTES: usize = 128;
/// Version 1 hashed no source past this and named two retentions for it.
const VERSION_1_LIMIT: u64 = 16 * 1024 * 1024;
pub const NO_WORLD: u32 = 0xffff_ffff;

pub const KINDS: [&str; 5] = [
    "script",
    "module",
    "function",
    "eval",
    "function_constructor",
];
pub const OUTCOMES: [&str; 4] = ["compiled", "syntax_error", "blocked", "failed"];
pub const ORIGINS: [&str; 7] = [
    "unknown",
    "fetched",
    "inline",
    "scheduled_string",
    "handler_attribute",
    "javascript_url",
    "embedder",
];
const FLAGS: [(u32, &str); 6] = [
    (1 << 0, "lone_surrogates"),
    (1 << 1, "handler_element_scope"),
    (1 << 2, "handler_form_owner_scope"),
    (1 << 3, "handler_svg_event_alias"),
    (1 << 4, "handler_onerror_signature"),
    (1 << 5, "handler_name_truncated"),
];
const HANDLER_FLAGS: u32 = (1 << 6) - 1 - 1;
/// The kinds each origin can have, as the wire validator pairs them.
const ORIGIN_KINDS: [&[u8]; 7] = [
    &[1, 2, 3, 4, 5],
    &[1, 2],
    &[1, 2],
    &[1],
    &[3],
    &[1],
    &[1, 2, 3],
];

/// What became of the source text (`retention`). 5 and 6 are version 1's
/// source budget and size limit.
pub fn retention_name(retention: u8) -> Option<&'static str> {
    Some(match retention {
        1 => "queued",
        2 => "duplicate",
        3 => "network_fetched",
        4 => "not_permitted",
        5 => "source_budget",
        6 => "too_large",
        7 => "unavailable",
        8 => "transfer_backlog",
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub version: u8,
    pub kind: u8,
    pub retention: u8,
    pub outcome: u8,
    pub origin: u8,
    pub script_id: u32,
    pub start_line: u32,
    pub start_column: u32,
    pub creator_script_id: u32,
    pub creator_position: u32,
    pub execution_context_id: u64,
    pub source_length: u64,
    pub sha256: [u8; 32],
    pub world_id: u32,
    pub fetch_request_id: u64,
    pub flags: u32,
    pub lone_surrogate_count: u32,
    pub first_lone_surrogate_index: u32,
    pub handler_attribute: String,
}

impl Record {
    /// The retention class says a copy of the text exists to find: sent to the
    /// receiver (1), already sent for the same digest (2), or the network
    /// response body (3).
    pub fn text_claimed(&self) -> bool {
        matches!(self.retention, 1..=3)
    }
}

fn le(payload: &[u8], at: usize, size: usize) -> u64 {
    payload[at..at + size]
        .iter()
        .rev()
        .fold(0, |value, byte| (value << 8) | u64::from(*byte))
}

fn header(event: &Value, key: &str) -> Option<u64> {
    unsigned(&event[key])
}

/// The record of a valid `script_compiled` event, or none.
pub fn decode(event: &Value) -> Option<Record> {
    if event["type"] != TYPE
        || event["category"] != "artifact"
        || event["protocol_version"].as_u64() != Some(3)
        || event["payload_size"].as_u64() != Some(PAYLOAD_BYTES as u64)
        || event["payload_encoding"] != "hex"
        || event["payload_truncated"] != false
        || event["flags"].as_u64() != Some(0)
        || ["artifact_id", "request_id"]
            .iter()
            .any(|key| header(event, key) != Some(0))
        || ["session_id", "sequence_number", "monotonic_time_ns"]
            .iter()
            .any(|key| header(event, key).is_none_or(|value| value == 0))
        || ["process_id", "thread_id"]
            .iter()
            .any(|key| header(event, key).is_none_or(|value| !(1..=0xffff_ffff).contains(&value)))
    {
        return None;
    }
    let bytes = hex::decode(event["payload"].as_str()?).ok()?;
    let payload: [u8; PAYLOAD_BYTES] = bytes.try_into().ok()?;
    let field = |at, size| le(&payload, at, size);
    let version = field(0, 2);
    if !(1..=3).contains(&version) || field(2, 2) != PAYLOAD_BYTES as u64 {
        return None;
    }
    let (kind, retention, outcome, origin) = (payload[4], payload[5], payload[6], payload[7]);
    let script_id = field(8, 4) as u32;
    let creator = field(20, 4) as u32;
    let position = field(72, 4) as u32;
    let length = field(32, 8);
    let mut sha256 = [0u8; 32];
    sha256.copy_from_slice(&payload[40..72]);
    let digest_is_zero = sha256.iter().all(|byte| *byte == 0);
    let limited = version == 1;
    let known = if limited {
        (1..8).contains(&retention)
    } else {
        matches!(retention, 1..=4 | 7 | 8)
    };
    let source_valid = match retention {
        6 => length > VERSION_1_LIMIT && digest_is_zero,
        7 => digest_is_zero,
        _ => length != 0 && !digest_is_zero && (!limited || length <= VERSION_1_LIMIT),
    };
    if !((1..=5).contains(&kind)
        && known
        && source_valid
        && field(24, 8) != 0
        && (creator != 0 || position == 0)
        && header(event, "parent_event_id") == Some(0))
    {
        return None;
    }
    let tail = &payload[76..];
    if version < 3 {
        // Versions 1 and 2 recorded only compiles that succeeded, and only
        // eval and Function text had a creator.
        if outcome != 0
            || origin != 0
            || script_id == 0
            || (kind < 4 && (creator != 0 || position != 0))
            || tail.iter().any(|byte| *byte != 0)
        {
            return None;
        }
        return Some(Record {
            version: version as u8,
            kind,
            retention,
            outcome,
            origin,
            script_id,
            start_line: field(12, 4) as u32,
            start_column: field(16, 4) as u32,
            creator_script_id: creator,
            creator_position: position,
            execution_context_id: field(24, 8),
            source_length: length,
            sha256,
            world_id: NO_WORLD,
            fetch_request_id: 0,
            flags: 0,
            lone_surrogate_count: 0,
            first_lone_surrogate_index: 0,
            handler_attribute: String::new(),
        });
    }
    let flags = field(88, 4) as u32;
    let count = field(92, 4) as u32;
    let first = field(96, 4) as u32;
    let name = &payload[100..];
    let name_length = name
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(name.len());
    let handler = origin == 4;
    let flag_bits = FLAGS.iter().fold(0, |all, (bit, _)| all | bit);
    if outcome > 3
        || origin > 6
        || !ORIGIN_KINDS[origin as usize].contains(&kind)
        || (kind >= 4 && origin != 0)
        // Only a compile that produced a script has a V8 script ID.
        || (outcome == 0) != (script_id != 0)
        || (field(80, 8) != 0 && origin != 1)
        || flags & !flag_bits != 0
        // The surrogate count and the first index are the flag's evidence.
        || (flags & 1 != 0) != (count != 0)
        || (flags & 1 == 0 && first != 0)
        // The handler fields belong to a handler and to nothing else.
        || if handler {
            name_length == 0 || name[name_length..].iter().any(|byte| *byte != 0)
        } else {
            name_length != 0 || flags & HANDLER_FLAGS != 0
        }
    {
        return None;
    }
    Some(Record {
        version: 3,
        kind,
        retention,
        outcome,
        origin,
        script_id,
        start_line: field(12, 4) as u32,
        start_column: field(16, 4) as u32,
        creator_script_id: creator,
        creator_position: position,
        execution_context_id: field(24, 8),
        source_length: length,
        sha256,
        world_id: field(76, 4) as u32,
        fetch_request_id: field(80, 8),
        flags,
        lone_surrogate_count: count,
        first_lone_surrogate_index: first,
        handler_attribute: String::from_utf8_lossy(&name[..name_length]).into_owned(),
    })
}

impl Record {
    /// The decoded object an event page shows beside the payload.
    pub fn json(&self) -> Value {
        let known = self.version >= 3;
        json!({
            "version": self.version,
            "kind": KINDS[usize::from(self.kind) - 1],
            "retention": retention_name(self.retention),
            "outcome": known.then(|| OUTCOMES[usize::from(self.outcome)]),
            "origin": known.then(|| ORIGINS[usize::from(self.origin)]),
            "script_id": (self.script_id != 0).then(|| self.script_id.to_string()),
            "start_line": self.start_line,
            "start_column": self.start_column,
            "creator_script_id": (self.creator_script_id != 0)
                .then(|| self.creator_script_id.to_string()),
            "creator_position": (self.creator_script_id != 0).then_some(self.creator_position),
            "execution_context_id": self.execution_context_id.to_string(),
            "source_length": self.source_length.to_string(),
            "sha256": (self.sha256.iter().any(|byte| *byte != 0))
                .then(|| hex::encode(self.sha256)),
            "world_id": (known && self.world_id != NO_WORLD).then_some(self.world_id),
            "fetch_request_id": (self.fetch_request_id != 0)
                .then(|| self.fetch_request_id.to_string()),
            "flags": FLAGS.iter()
                .filter(|(bit, _)| self.flags & bit != 0)
                .map(|(_, name)| *name)
                .collect::<Vec<_>>(),
            "lone_surrogates": (self.flags & 1 != 0).then(|| json!({
                "count": self.lone_surrogate_count.to_string(),
                "first_index": self.first_lone_surrogate_index,
            })),
            "handler_attribute": (!self.handler_attribute.is_empty())
                .then_some(self.handler_attribute.as_str()),
        })
    }
}

/// Puts the decoded record beside each `script_compiled` payload.
pub(crate) fn annotate(events: &mut [Value]) {
    for event in events {
        if event["type"] != TYPE {
            continue;
        }
        if let Some(record) = decode(event)
            && let Some(object) = event.as_object_mut()
        {
            object.insert("compiled_script".to_owned(), record.json());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
