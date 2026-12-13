//! The renderer's `script_cookie` record: one script's `document.cookie` or
//! `cookieStore` call with its name prefix, value digest, frame and stack,
//! checked by the C++ core's rules, and its `get_cookie_provenance` row.
use serde_json::{Value, json};

use super::{APIS, NAME_PREFIX};
use crate::request_headers::le;
use crate::request_stack;

pub(crate) struct Script {
    pub(crate) api: u8,
    pub(crate) flags: u8,
    pub(super) count: u32,
    pub(super) name_length: u32,
    value_length: u32,
    string_length: u32,
    pub(crate) frame: [u8; 16],
    pub(crate) stack: [u8; 32],
    value: [u8; 32],
    prefix: [u8; NAME_PREFIX],
    /// The isolate its frame and stack are read in: version 1 is the
    /// document's; version 2 names it. None when version 2 names no thread.
    pub(crate) scope: Option<request_stack::Scope>,
    /// A `document.cookie` read of the whole jar, with no name: every version
    /// 1 and 2 read, and a version 3 read record (flag bit 4).
    pub(super) read_record: bool,
    /// A version 3 read record's names that no name record counts.
    pub(super) unrecorded_names: u32,
}

/// The C++ core's rules for the renderer's script_cookie record.
pub(crate) fn decode_script(event: &Value) -> Option<Script> {
    if event["type"] != "script_cookie"
        || event["protocol_version"] != 3
        || event["category"] != "network"
        || event["flags"] != 0
        || event["payload_truncated"] != false
        || event["payload_size"] != 128
        || event["payload_encoding"] != "hex"
        || [
            "parent_event_id",
            "request_id",
            "artifact_id",
            "navigation_id",
            "encoded_data_length",
            "decoded_body_length",
        ]
        .iter()
        .any(|key| event[*key] != "0")
        || event["status_code"] != 0
        || event["error_code"] != 0
        || event["resource_type"] != 0
    {
        return None;
    }
    let bytes = hex::decode(event["payload"].as_str()?).ok()?;
    if bytes.len() != 128 || le(&bytes[2..4]) != 128 {
        return None;
    }
    let version = le(&bytes[0..2]);
    if !matches!(version, 1..=3) {
        return None;
    }
    let frame_id = event["frame_id"].as_str()?.parse::<u64>().ok()?;
    // Version 2 byte 6: 0 (no thread named) or a stack thread, 2 to 4 only
    // with the worker's context ID as frame_id.
    let thread = bytes[6];
    let scope = if version == 1 {
        Some(request_stack::Scope::DOCUMENT)
    } else {
        request_stack::Scope::of_cookie(thread, frame_id)
    };
    let scoped = if version == 1 {
        thread == 0
    } else {
        thread == 0 || scope.is_some()
    };
    // Version 3: a document.cookie read is a nameless read record (bit 4),
    // whose offset 16 counts unrecorded names, or one name it returned.
    let flagged_read = bytes[5] & 16 != 0;
    let script = Script {
        api: bytes[4],
        flags: bytes[5],
        count: le(&bytes[8..12]) as u32,
        name_length: le(&bytes[12..16]) as u32,
        value_length: if flagged_read {
            0
        } else {
            le(&bytes[16..20]) as u32
        },
        string_length: le(&bytes[20..24]) as u32,
        frame: bytes[24..40].try_into().ok()?,
        stack: bytes[40..72].try_into().ok()?,
        value: bytes[72..104].try_into().ok()?,
        prefix: bytes[104..128].try_into().ok()?,
        scope,
        read_record: bytes[4] == 2 && (version < 3 || flagged_read),
        unrecorded_names: if flagged_read {
            le(&bytes[16..20]) as u32
        } else {
            0
        },
    };
    let zero = |slice: &[u8]| slice.iter().all(|byte| *byte == 0);
    let write = matches!(script.api, 1 | 3 | 6);
    let truncated = script.name_length as usize > NAME_PREFIX;
    let frame = &script.frame;
    let framed = matches!(frame[0], 1 | 2)
        && le(&frame[4..8]) != 0
        && le(&frame[2..4]) == 0
        && frame[1] & !3 == 0;
    let recorded = script.flags & 2 != 0;
    let stacked = script.flags & 4 != 0;
    let flag_mask = if version == 3 { 0x1f } else { 0x0f };
    let reads_shaped = if flagged_read {
        script.api == 2 && script.name_length == 0
    } else {
        version < 3
            || script.api != 2
            || (script.flags & 8 == 0 && script.string_length >= script.name_length)
    };
    let valid = (1..=6).contains(&script.api)
        && script.flags & !flag_mask == 0
        && reads_shaped
        && scoped
        && bytes[7] == 0
        && (script.scope.is_some() || !recorded)
        && script.count != 0
        && truncated == (script.flags & 1 != 0)
        && (truncated || zero(&script.prefix[script.name_length as usize..]))
        && if write {
            script.count == 1 && !zero(&script.value) && script.flags & 8 == 0
        } else {
            script.value_length == 0 && zero(&script.value)
        }
        && match script.api {
            1 => {
                u64::from(script.string_length)
                    >= u64::from(script.name_length) + u64::from(script.value_length)
            }
            2 => true,
            _ => script.string_length == 0,
        }
        && if recorded { framed } else { zero(frame) }
        && stacked != zero(&script.stack)
        && (!stacked || recorded);
    valid.then_some(script)
}

pub(super) fn names_match(script: &Script, name: &[u8]) -> bool {
    script.name_length as usize == name.len()
        && script.prefix[..name.len().min(NAME_PREFIX)] == name[..name.len().min(NAME_PREFIX)]
}

pub(super) fn describe_script(event: &Value, script: &Script) -> Value {
    let frame = &script.frame;
    json!({
        "sequence_number": event["sequence_number"],
        "process_id": event["process_id"],
        "frame_id": event["frame_id"],
        "tab_id": event["tab_id"],
        "monotonic_time_ns": event["monotonic_time_ns"],
        "api": APIS[script.api as usize],
        "count": script.count,
        "name_prefix_only": script.flags & 1 != 0,
        "value_bytes": script.value_length,
        "value_sha256": if matches!(script.api, 1 | 3 | 6) { json!(hex::encode(script.value)) } else { Value::Null },
        "string_bytes": script.string_length,
        "table_full": script.flags & 8 != 0,
        "read_record": script.read_record,
        "unrecorded_names": script.unrecorded_names,
        "script_frame": if script.flags & 2 != 0 {
            json!({"kind": if frame[0] == 2 { "wasm" } else { "javascript" },
                "constructor": frame[1] & 1 != 0, "script_id": le(&frame[4..8]),
                "position": le(&frame[8..12])})
        } else {
            Value::Null
        },
        "stack_digest": if script.flags & 4 != 0 { json!(hex::encode(script.stack)) } else { Value::Null },
        "thread": script.scope.map(|scope| scope.name()),
        "stack": Value::Null,
    })
}
