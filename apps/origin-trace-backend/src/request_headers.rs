//! One request's header blocks per hop (protocol/native-network-v3.md), for
//! `get_request_headers`. Records are validated again here and joined only to
//! an exact lifecycle parent of the request. Values of headers named as
//! credentials are withheld unless the caller asks for them (`Credentials`).
//! Withholding goes by name: a value under any other name, such as a
//! `Location` query, is returned as captured.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::error::Code;
use crate::evidence;

mod lifecycle;
#[cfg(test)]
mod tests;

pub(crate) use lifecycle::{
    DROP_REPORT_SLACK_NS, Drops, Lifecycle, lifecycle_of, missing_meaning, provisional_hops,
    qualified, span_of,
};

/// Version 1's block limit. Version 2 retains a block of any length, so its
/// not_captured_block_limit is only a length past the 32-bit field.
const BLOCK_LIMIT_V1: u32 = 320 * 1024;
/// Version 2's not_captured_block_limit length, for header blocks and cookie
/// lists alike.
pub(crate) const LENGTH_UNREPRESENTABLE: u32 = u32::MAX;

/// Whether a header block or cookie list record of `version` is too long to
/// have been retained.
pub(crate) fn too_long(version: u64, length: u32, v1_limit: u32) -> bool {
    if version == 1 {
        length > v1_limit
    } else {
        length == LENGTH_UNREPRESENTABLE
    }
}
/// Substrings that mark a header name as a credential even inside a compound
/// such as `X-AuthToken`, `AccessToken` or `X-Amzn-Remapped-Set-Cookie`. Each is
/// long or distinctive enough that an ordinary name does not contain it.
const CREDENTIAL_ROOTS: [&str; 15] = [
    "token",
    "secret",
    "passw",
    "passphrase",
    "csrf",
    "xsrf",
    "cookie",
    "bearer",
    "credential",
    "sessionid",
    "sessid",
    "signature",
    "authoriz",
    "authentication",
    "oauth",
];
/// Words too short to match as substrings. Whole words only, so `:authority`
/// and `Author` stay readable. A word ending in `key` is matched separately.
const CREDENTIAL_WORDS: [&str; 6] = ["auth", "jwt", "otp", "pwd", "session", "wsse"];
/// Standard names that a credential rule would catch, whose values are not
/// credentials: a WebSocket nonce, a retry key, CORS's literal `true`, and pins.
const READABLE_NAMES: [&str; 5] = [
    "sec-websocket-key",
    "idempotency-key",
    "access-control-allow-credentials",
    "public-key-pins",
    "public-key-pins-report-only",
];
const SOURCES: [&str; 4] = ["", "browser", "network", "early_hints"];
pub(crate) const STATES: [&str; 9] = [
    "",
    "captured",
    "captured_shared",
    "empty",
    "not_captured_block_limit",
    "not_captured_artifact_unavailable",
    "not_captured_transfer_refused",
    "not_captured_session_budget",
    "not_captured_url",
];
// net::ReferrerPolicy + 1, as Fetch policy names.
const POLICIES: [&str; 9] = [
    "",
    "no-referrer-when-downgrade",
    "strict-origin-when-cross-origin",
    "origin-when-cross-origin",
    "unsafe-url",
    "origin",
    "same-origin",
    "strict-origin",
    "no-referrer",
];

struct Block {
    response: bool,
    source: u8,
    state: u8,
    policy: u8,
    family: u8,
    count: u32,
    length: u32,
    hop: u32,
    status: u16,
    port: u16,
    address: [u8; 16],
    unattributed: u32,
    digest: [u8; 32],
}

pub(crate) fn le(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .rev()
        .fold(0, |value, byte| (value << 8) | u64::from(*byte))
}

/// The 128-byte payload of a `kind` child record of a lifecycle record, after
/// the C++ core's envelope rules (native-network-v2.md and v3).
pub(crate) fn child_payload(event: &Value, kind: &str) -> Option<Vec<u8>> {
    if event["type"] != kind
        || event["protocol_version"] != 3
        || event["category"] != "network"
        || event["flags"] != 0
        || event["payload_truncated"] != false
        || event["payload_size"] != 128
        || event["payload_encoding"] != "hex"
        || event["navigation_id"] != "0"
        || event["status_code"] != 0
        || event["error_code"] != 0
        || event["encoded_data_length"] != "0"
        || event["decoded_body_length"] != "0"
        || event["resource_type"] != 0
    {
        return None;
    }
    let sequence: u64 = event["sequence_number"].as_str()?.parse().ok()?;
    let parent: u64 = event["parent_event_id"].as_str()?.parse().ok()?;
    if parent == 0 || parent >= sequence {
        return None;
    }
    let bytes = hex::decode(event["payload"].as_str()?).ok()?;
    // Header blocks and cookie lists: version 2 retains one of any length.
    (bytes.len() == 128 && matches!(le(&bytes[0..2]), 1 | 2) && le(&bytes[2..4]) == 128)
        .then_some(bytes)
}

/// The C++ core's rules for the record, envelope included.
fn decode(event: &Value) -> Option<Block> {
    let response = event["type"] == "response_headers";
    let bytes = child_payload(
        event,
        if response {
            "response_headers"
        } else {
            "request_headers"
        },
    )?;
    let block = Block {
        response,
        source: bytes[4],
        state: bytes[5],
        policy: bytes[6],
        family: bytes[7],
        count: le(&bytes[8..12]) as u32,
        length: le(&bytes[12..16]) as u32,
        hop: le(&bytes[16..20]) as u32,
        status: le(&bytes[20..22]) as u16,
        port: le(&bytes[22..24]) as u16,
        address: bytes[24..40].try_into().ok()?,
        unattributed: le(&bytes[40..44]) as u32,
        digest: bytes[48..80].try_into().ok()?,
    };
    let zero = |slice: &[u8]| slice.iter().all(|byte| *byte == 0);
    let addressed = block.family != 0;
    let http_status = block.status <= 999 && (block.status == 0 || block.status >= 100);
    let shape = if response {
        block.policy == 0
            && match block.source {
                1 => http_status,
                2 => http_status && !addressed,
                _ => block.source == 3 && block.status == 103 && !addressed,
            }
    } else {
        block.status == 0
            && !addressed
            && if block.source == 1 {
                (1..=8).contains(&block.policy)
            } else {
                block.source == 2 && block.policy == 0
            }
    };
    let empty = block.state == 3;
    let limited = block.state == 4;
    let valid = shape
        && (1..=8).contains(&block.state)
        && zero(&bytes[44..48])
        && zero(&bytes[80..])
        && matches!(block.family, 0 | 4 | 6)
        && (addressed || (block.port == 0 && zero(&block.address)))
        && (block.family != 4 || zero(&block.address[4..]))
        && (block.count == 0) == empty
        && (block.length == 0) == empty
        && u64::from(block.length) >= 5 * u64::from(block.count)
        && limited == too_long(le(&bytes[0..2]), block.length, BLOCK_LIMIT_V1)
        && zero(&block.digest) == limited
        && (event["artifact_id"] != "0") == matches!(block.state, 1 | 2);
    valid.then_some(block)
}

/// A valid header record's direction, source, state, hop and unattributed
/// count, for counts that read no block.
pub(crate) struct BlockFacts {
    pub(crate) response: bool,
    pub(crate) source: u8,
    pub(crate) state: u8,
    pub(crate) hop: u32,
    pub(crate) unattributed: u32,
}

pub(crate) fn block_facts(event: &Value) -> Option<BlockFacts> {
    decode(event).map(|block| BlockFacts {
        response: block.response,
        source: block.source,
        state: block.state,
        hop: block.hop,
        unattributed: block.unattributed,
    })
}

/// `name: value` CRLF lines, split at the first colon after the first byte.
fn parse(bytes: &[u8], count: u32) -> Option<Vec<(String, String)>> {
    let text = bytes.strip_suffix(b"\n")?;
    let mut lines = Vec::new();
    for line in text.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\r")?;
        let colon = line.iter().skip(1).position(|byte| *byte == b':')? + 1;
        if line.get(colon + 1) != Some(&b' ') {
            return None;
        }
        lines.push((
            String::from_utf8_lossy(&line[..colon]).into_owned(),
            String::from_utf8_lossy(&line[colon + 2..]).into_owned(),
        ));
    }
    (lines.len() == count as usize).then_some(lines)
}

/// Whether credential header values, cookie values and received cookie lines
/// are returned. A caller asks with `credential_values=1`, which `reb-api mcp`
/// passes only with `--allow-content` (`x-reb-mcp.credential_values`), so a
/// model below Full access never sees them; they stay in the binary artifact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Credentials {
    Withheld,
    Returned,
}

impl Credentials {
    pub fn name(self) -> &'static str {
        match self {
            Self::Withheld => "withheld",
            Self::Returned => "returned",
        }
    }
}

fn address(block: &Block) -> Value {
    match block.family {
        4 => json!(format!(
            "{}.{}.{}.{}",
            block.address[0], block.address[1], block.address[2], block.address[3]
        )),
        6 => json!(format!("[{}]", std::net::Ipv6Addr::from(block.address))),
        _ => Value::Null,
    }
}

/// Whether a header's value is a credential, withheld unless the caller asks.
/// Decided from the name alone. A false match only keeps a value out of JSON;
/// the binary artifact still has it.
pub(crate) fn credential_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    if READABLE_NAMES.contains(&name.as_str()) {
        return false;
    }
    CREDENTIAL_ROOTS.iter().any(|root| name.contains(root))
        || name
            .split(['-', '_', ':'])
            .filter(|word| !word.is_empty())
            .any(|word| CREDENTIAL_WORDS.contains(&word) || word.ends_with("key"))
}

fn headers(lines: Vec<(String, String)>, credentials: Credentials) -> Vec<Value> {
    lines
        .into_iter()
        .map(
            |(name, value)| match (credential_name(&name), credentials) {
                (false, _) => json!({"name": name, "value": value}),
                (true, Credentials::Returned) => {
                    json!({"name": name, "value": value, "credential": true})
                }
                (true, Credentials::Withheld) => {
                    json!({"name": name, "value_withheld": true, "value_bytes": value.len()})
                }
            },
        )
        .collect()
}

fn describe(
    event: &Value,
    block: &Block,
    artifacts: &[Value],
    root: &Path,
    credentials: Credentials,
) -> Value {
    let kind = if block.response {
        "response_headers"
    } else {
        "request_headers"
    };
    let digest = hex::encode(block.digest);
    let mut value = json!({
        "sequence_number": event["sequence_number"],
        "parent_event_id": event["parent_event_id"],
        "source": SOURCES[block.source as usize],
        "state": STATES[block.state as usize],
        "header_count": block.count,
        "block_bytes": block.length,
        "sha256": if block.state == 4 { Value::Null } else { json!(digest) },
        "artifact_id": event["artifact_id"],
        "unattributed_blocks": block.unattributed,
    });
    if block.response {
        value["status_code"] = json!(block.status);
        value["remote_address"] = address(block);
        value["remote_port"] = json!(block.port);
    } else {
        value["referrer_policy"] = if block.policy == 0 {
            Value::Null
        } else {
            json!(POLICIES[block.policy as usize])
        };
    }
    if !matches!(block.state, 1 | 2) {
        return value;
    }
    // A created block names this record; a shared one an earlier record's.
    let mut matching = artifacts.iter().filter(|artifact| {
        artifact["artifact_id"] == event["artifact_id"]
            && artifact["session_id"] == event["session_id"]
            && artifact["kind"] == kind
            && artifact["capture_origin"] == "network_request"
            && (block.state == 2 || artifact["creator_event_id"] == event["sequence_number"])
    });
    let artifact = match (matching.next(), matching.next()) {
        (Some(artifact), None) => artifact,
        _ => {
            value["artifact"] = json!("missing");
            return value;
        }
    };
    match evidence::content(root, artifact, block.length as usize) {
        Ok(bytes)
            if bytes.len() == block.length as usize
                && Sha256::digest(&bytes).as_slice() == block.digest =>
        {
            match parse(&bytes, block.count) {
                Some(lines) => {
                    value["artifact"] = json!("verified");
                    value["headers"] = json!(headers(lines, credentials));
                }
                None => value["artifact"] = json!("malformed"),
            }
        }
        Ok(_) => value["artifact"] = json!("mismatch"),
        Err(error) if error.reason.code == Code::ArtifactIntegrity => {
            value["artifact"] = json!("mismatch");
        }
        Err(_) => value["artifact"] = json!("unreadable"),
    }
    value
}

/// Header blocks of `request_id` in `session_id`, grouped by hop. `drops` are
/// the session's, which say whether a block may have been lost.
pub fn build(
    events: &[Value],
    drops: &Drops,
    artifacts: &[Value],
    root: &Path,
    session: &str,
    request: &str,
    credentials: Credentials,
) -> Value {
    let ours = |event: &Value| {
        event["session_id"] == session
            && event["request_id"] == request
            && event["category"] == "network"
    };
    let parents: BTreeSet<(u64, String)> = events
        .iter()
        .filter(|event| {
            ours(event)
                && matches!(
                    event["type"].as_str(),
                    Some("request_started" | "request_redirected" | "response_started")
                )
        })
        .filter_map(|event| {
            Some((
                event["process_id"].as_u64()?,
                event["sequence_number"].as_str()?.to_owned(),
            ))
        })
        .collect();
    let mut hops: BTreeMap<u32, (Vec<Value>, Vec<Value>)> = BTreeMap::new();
    let mut malformed = Vec::new();
    let mut unattached = 0usize;
    let mut sources: BTreeMap<u32, (bool, bool)> = BTreeMap::new();
    let mut browser_process = None;
    let mut records: Vec<&Value> = events
        .iter()
        .filter(|event| {
            ours(event)
                && matches!(
                    event["type"].as_str(),
                    Some("request_headers" | "response_headers")
                )
        })
        .collect();
    records.sort_by_key(|event| {
        event["sequence_number"]
            .as_str()
            .and_then(|text| text.parse::<u64>().ok())
    });
    for event in records {
        let parent = (
            event["process_id"].as_u64().unwrap_or(0),
            event["parent_event_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        );
        if !parents.contains(&parent) {
            unattached += 1;
            continue;
        }
        let Some(block) = decode(event) else {
            malformed.push(event["sequence_number"].clone());
            continue;
        };
        let described = describe(event, &block, artifacts, root, credentials);
        let entry = hops.entry(block.hop).or_default();
        if block.response {
            entry.1.push(described);
        } else {
            let seen = sources.entry(block.hop).or_default();
            if block.source == 1 {
                seen.0 = true;
                browser_process.get_or_insert(parent.0);
            } else {
                seen.1 = true;
            }
            entry.0.push(described);
        }
    }
    let lifecycle = lifecycle_of(events, session, request, browser_process);
    let dropped = span_of(events, session, request, browser_process)
        .is_some_and(|(first, last)| drops.during(first, last, lifecycle.ended));
    let last = sources.keys().next_back().copied();
    let hops: Vec<Value> = hops
        .into_iter()
        .map(|(hop, (request, response))| {
            let provisional =
                !request.is_empty() && request.iter().all(|block| block["source"] == "browser");
            // A content session's hop that the network never reported.
            let later_reported = sources.range(hop + 1..).any(|(_, seen)| seen.1);
            let missing = match sources.get(&hop) {
                Some((true, false)) => json!(qualified(
                    lifecycle.missing_reason(Some(hop) == last, later_reported),
                    dropped
                )),
                _ => Value::Null,
            };
            json!({"hop": hop, "provisional": provisional, "network_block_missing": missing,
                "request": request, "response": response})
        })
        .collect();
    json!({
        "session_id": session,
        "request_id": request,
        "hops": hops,
        "malformed_records": malformed,
        "unattached_records": unattached,
        "credential_values": credentials.name(),
    })
}
