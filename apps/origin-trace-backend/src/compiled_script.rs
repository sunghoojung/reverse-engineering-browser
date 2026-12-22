//! `script_compiled` records (protocol/native-compiled-scripts-v3.md): one per
//! script V8 compiled, or tried to, and one per WebAssembly module it loaded
//! or refused, with the SHA-256 of the text or bytes V8 saw and what became of
//! them. Every rule here mirrors `IsValidScriptCompiled` in
//! src/capture/event.cpp, `valid_script_compiled` in the Python validator and
//! the overlay's encoder; a record any of them refuses is neither decoded nor
//! counted. Versions 1 and 2 are read as they were written: they have no
//! outcome, origin or world, which the decoded object says by omitting them.
//! Version 4 is version 3 for a script Brave's Shields injected (flag bit 8).
use crate::event_window::unsigned;
use serde_json::{Value, json};

pub const TYPE: &str = "script_compiled";
const PAYLOAD_BYTES: usize = 128;
/// Version 1 hashed no source past this and named two retentions for it.
const VERSION_1_LIMIT: u64 = 16 * 1024 * 1024;
pub const NO_WORLD: u32 = 0xffff_ffff;

pub const KINDS: [&str; 6] = [
    "script",
    "module",
    "function",
    "eval",
    "function_constructor",
    "wasm_module",
];
pub(crate) const WASM_KIND: u8 = 6;
pub const OUTCOMES: [&str; 5] = ["compiled", "syntax_error", "blocked", "failed", "validated"];
/// What outcome 1 is called for a module: its bytes did not decode or validate.
const WASM_INVALID: &str = "invalid";
/// The outcome's name for a record of this kind.
pub fn outcome_name(kind: u8, outcome: u8) -> &'static str {
    if kind == WASM_KIND && outcome == 1 {
        WASM_INVALID
    } else {
        OUTCOMES[usize::from(outcome)]
    }
}
pub const ORIGINS: [&str; 15] = [
    "unknown",
    "fetched",
    "inline",
    "scheduled_string",
    "handler_attribute",
    "javascript_url",
    "embedder",
    "webassembly_compile",
    "webassembly_module",
    "webassembly_instantiate",
    "webassembly_streaming",
    "webassembly_embedder_compile",
    "webassembly_imported",
    "webassembly_deserialized",
    "webassembly_validate",
];
/// The largest world ID Blink assigns; a larger one is not a world.
const MAX_WORLD: u32 = 0x7fff_ffff;
/// Brave's Shields injected the script: a version 4 record, and only that one.
pub const SHIELDS_INJECTED: u32 = 1 << 8;
const FLAGS: [(u32, &str); 9] = [
    (1 << 0, "lone_surrogates"),
    (1 << 1, "handler_element_scope"),
    (1 << 2, "handler_form_owner_scope"),
    (1 << 3, "handler_svg_event_alias"),
    (1 << 4, "handler_onerror_signature"),
    (1 << 5, "handler_name_truncated"),
    (1 << 6, "error_text"),
    (1 << 7, "text_not_read"),
    (SHIELDS_INJECTED, "shields_injected"),
];
const HANDLER_FLAGS: u32 = (1 << 6) - 1 - 1;
const ERROR_TEXT: u32 = 1 << 6;
/// A script text nobody read: retention unavailable, no digest, the length in
/// UTF-16 units.
const TEXT_NOT_READ: u32 = 1 << 7;
/// The kinds each origin can have, as the wire validator pairs them: a module
/// has an origin of its own, and nothing else has one of those.
const ORIGIN_KINDS: [&[u8]; 15] = [
    &[1, 2, 3, 4, 5],
    &[1, 2],
    &[1, 2],
    &[1],
    &[3],
    &[1],
    &[1, 2, 3],
    &[6],
    &[6],
    &[6],
    &[6],
    &[6],
    &[6],
    &[6],
    &[6],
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
    if !(1..=4).contains(&version) || field(2, 2) != PAYLOAD_BYTES as u64 {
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
    if !((1..=WASM_KIND).contains(&kind)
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
        if kind == WASM_KIND
            || outcome != 0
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
    let wasm = kind == WASM_KIND;
    let world = field(76, 4) as u32;
    if outcome > if wasm { 4 } else { 3 }
        || origin > 14
        || !ORIGIN_KINDS[origin as usize].contains(&kind)
        || (matches!(kind, 4 | 5) && origin != 0)
        // A world is a small non-negative number or unknown.
        || (world != NO_WORLD && world > MAX_WORLD)
        // The lone surrogates are three bytes each, and they and the units
        // before the first fit inside the text. A module's bytes have none.
        || (flags & 1 != 0
            && (wasm || u64::from(first) + 3 * u64::from(count) > length))
        // An error text goes with a module outcome that has one.
        || (flags & ERROR_TEXT != 0 && !(wasm && (1..=3).contains(&outcome)))
        || (flags & SHIELDS_INJECTED != 0) != (version == 4)
        || (flags & SHIELDS_INJECTED != 0 && wasm)
        // An unread text is a script's, and nothing was kept or hashed.
        || (flags & TEXT_NOT_READ != 0 && (wasm || retention != 7))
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
        world_id: world,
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
            "outcome": known.then(|| outcome_name(self.kind, self.outcome)),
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
