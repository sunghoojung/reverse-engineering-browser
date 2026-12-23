//! Cookies ("Cookies" in protocol/native-network-v3.md): one request's sent
//! and received cookie lists per hop for `get_request_cookies`, and everything
//! that touched one cookie name for `get_cookie_provenance`. Records are
//! validated again here and lists are read only after a size and SHA-256
//! check. Values and received lines are withheld with their length and
//! SHA-256 unless the caller asks for them, like credential headers; a script
//! write links to a sent cookie by equal value digests either way.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::evidence;
use crate::request_headers::{
    Credentials, Drops, STATES, child_payload, le, lifecycle_of, provisional_hops, qualified,
    span_of, too_long,
};

mod provenance;
mod script;
#[cfg(test)]
mod tests;

pub use provenance::Provenance;
pub(crate) use script::decode_script;

/// Version 1's list limit; version 2 retains a list of any length.
const LIST_LIMIT_V1: u32 = 2 * 1024 * 1024;
const NAME_PREFIX: usize = 24;
const EXCLUSIONS: [&str; 30] = [
    "unknown_error",
    "http_only",
    "secure_only",
    "domain_mismatch",
    "not_on_path",
    "samesite_strict",
    "samesite_lax",
    "samesite_unspecified_treated_as_lax",
    "samesite_none_insecure",
    "user_preferences",
    "failure_to_store",
    "noncookieable_scheme",
    "overwrite_secure",
    "overwrite_http_only",
    "invalid_domain",
    "invalid_prefix",
    "invalid_partitioned",
    "name_value_pair_exceeds_max_size",
    "attribute_value_exceeds_max_size",
    "domain_non_ascii",
    "third_party_blocked_within_first_party_set",
    "port_mismatch",
    "scheme_mismatch",
    "shadowing_domain",
    "disallowed_character",
    "third_party_phaseout",
    "no_cookie_content",
    "anonymous_context",
    "invalid_path",
    "ambiguous_serialization",
];
const WARNINGS: [&str; 17] = [
    "samesite_unspecified_cross_site_context",
    "samesite_none_insecure",
    "samesite_unspecified_lax_allow_unsafe",
    "strict_lax_downgrade_strict_samesite",
    "strict_cross_downgrade_strict_samesite",
    "strict_cross_downgrade_lax_samesite",
    "lax_cross_downgrade_strict_samesite",
    "lax_cross_downgrade_lax_samesite",
    "secure_access_granted_non_cryptographic",
    "cross_site_redirect_downgrade_changes_inclusion",
    "attribute_value_exceeds_max_size",
    "domain_non_ascii",
    "port_mismatch",
    "scheme_mismatch",
    "tentatively_allowing_secure_source_scheme",
    "shadowing_domain",
    "third_party_phaseout",
];
const SAME_SITE: [&str; 5] = ["", "Unspecified", "None", "Lax", "Strict"];
const PRIORITY: [&str; 4] = ["", "Low", "Medium", "High"];
const EFFECTIVE: [&str; 6] = [
    "",
    "None",
    "Lax",
    "Strict",
    "Lax-allowing-unsafe",
    "Undefined",
];
pub(crate) const APIS: [&str; 7] = [
    "",
    "document.cookie set",
    "document.cookie get",
    "cookieStore.set",
    "cookieStore.get",
    "cookieStore.getAll",
    "cookieStore.delete",
];

struct List {
    sent: bool,
    state: u8,
    count: u32,
    blocked: u32,
    length: u32,
    hop: u32,
    unattributed: u32,
    digest: [u8; 32],
}

/// The C++ core's rules for the cookie_list record, envelope included.
fn decode_list(event: &Value) -> Option<List> {
    let bytes = child_payload(event, "cookie_list")?;
    let list = List {
        sent: bytes[4] == 1,
        state: bytes[5],
        count: le(&bytes[8..12]) as u32,
        blocked: le(&bytes[12..16]) as u32,
        length: le(&bytes[16..20]) as u32,
        hop: le(&bytes[20..24]) as u32,
        unattributed: le(&bytes[24..28]) as u32,
        digest: bytes[32..64].try_into().ok()?,
    };
    let zero = |slice: &[u8]| slice.iter().all(|byte| *byte == 0);
    let empty = list.state == 3;
    let limited = list.state == 4;
    let valid = matches!(bytes[4], 1 | 2)
        && (1..=8).contains(&list.state)
        && zero(&bytes[6..8])
        && zero(&bytes[28..32])
        && zero(&bytes[64..])
        && list.blocked <= list.count
        && (list.count == 0) == empty
        && (list.length == 0) == empty
        && (empty || u64::from(list.length) >= 16 + 64 * u64::from(list.count))
        && limited == too_long(le(&bytes[0..2]), list.length, LIST_LIMIT_V1)
        && zero(&list.digest) == limited
        && (event["artifact_id"] != "0") == matches!(list.state, 1 | 2);
    valid.then_some(list)
}

struct Cookie {
    exclusions: u64,
    warnings: u64,
    expiry: i64,
    flags: u8,
    same_site: u8,
    priority: u8,
    effective: u8,
    scheme: u8,
    port: i32,
    strings: [Vec<u8>; 6],
}

/// The list artifact, exactly: header, `count` cookies and nothing after.
fn parse_list(bytes: &[u8], sent: bool, count: u32) -> Option<Vec<Cookie>> {
    if bytes.len() < 16
        || &bytes[0..4] != b"RBCK"
        || le(&bytes[4..6]) != 1
        || bytes[6] != if sent { 1 } else { 2 }
        || bytes[7] != 0
        || le(&bytes[8..12]) != u64::from(count)
        || le(&bytes[12..16]) != 0
    {
        return None;
    }
    let mut offset = 16usize;
    let mut cookies = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let fixed = bytes.get(offset..offset + 64)?;
        if fixed[29..32].iter().any(|byte| *byte != 0) || le(&fixed[60..64]) != 0 {
            return None;
        }
        let mut text = offset + 64;
        let mut strings: [Vec<u8>; 6] = Default::default();
        for (index, string) in strings.iter_mut().enumerate() {
            let length = le(&fixed[36 + 4 * index..40 + 4 * index]) as usize;
            *string = bytes.get(text..text.checked_add(length)?)?.to_vec();
            text += length;
        }
        let cookie = Cookie {
            exclusions: le(&fixed[0..8]),
            warnings: le(&fixed[8..16]),
            expiry: le(&fixed[16..24]) as i64,
            flags: fixed[24],
            same_site: fixed[25],
            priority: fixed[26],
            effective: fixed[27],
            scheme: fixed[28],
            port: le(&fixed[32..36]) as u32 as i32,
            strings,
        };
        let parsed = cookie.flags & 1 != 0;
        let shape = if parsed {
            cookie.flags & !0x3f == 0
                && (1..=4).contains(&cookie.same_site)
                && (1..=3).contains(&cookie.priority)
                && (1..=5).contains(&cookie.effective)
                && cookie.scheme <= 2
        } else {
            !sent
                && cookie.flags == 0
                && cookie.same_site == 0
                && cookie.priority == 0
                && cookie.effective == 0
                && cookie.scheme == 0
                && cookie.port == 0
                && cookie.expiry == 0
                && cookie.strings[..5].iter().all(Vec::is_empty)
        };
        if !shape || (sent && !cookie.strings[5].is_empty()) {
            return None;
        }
        cookies.push(cookie);
        offset = text;
    }
    (offset == bytes.len()).then_some(cookies)
}

fn reasons(bits: u64, names: &[&str]) -> Vec<String> {
    (0..64)
        .filter(|bit| bits & (1u64 << bit) != 0)
        .map(|bit| {
            names
                .get(bit)
                .map_or_else(|| format!("bit_{bit}"), |name| (*name).to_owned())
        })
        .collect()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn describe_cookie(cookie: &Cookie, credentials: Credentials) -> Value {
    let [name, value, domain, path, partition, line] = &cookie.strings;
    let parsed = cookie.flags & 1 != 0;
    let returned = credentials == Credentials::Returned;
    let mut out = json!({
        "parsed": parsed,
        "blocked": cookie.exclusions != 0,
        "exclusion_reasons": reasons(cookie.exclusions, &EXCLUSIONS),
        "warning_reasons": reasons(cookie.warnings, &WARNINGS),
    });
    if !line.is_empty() {
        if returned {
            out["line"] = json!(text(line));
        } else {
            out["line_withheld"] = json!(true);
        }
        out["line_bytes"] = json!(line.len());
    }
    if !parsed {
        return out;
    }
    out["name"] = json!(text(name));
    if returned {
        out["value"] = json!(text(value));
    } else {
        out["value_withheld"] = json!(true);
    }
    out["value_bytes"] = json!(value.len());
    out["value_sha256"] = json!(hex::encode(Sha256::digest(value)));
    out["size"] = json!(name.len() + value.len());
    out["domain"] = json!(text(domain));
    out["path"] = json!(text(path));
    out["expires_ms"] = if cookie.expiry == 0 {
        Value::Null
    } else {
        json!(cookie.expiry)
    };
    out["http_only"] = json!(cookie.flags & 2 != 0);
    out["secure"] = json!(cookie.flags & 4 != 0);
    out["same_site"] = json!(SAME_SITE[cookie.same_site as usize]);
    out["effective_same_site"] = json!(EFFECTIVE[cookie.effective as usize]);
    out["priority"] = json!(PRIORITY[cookie.priority as usize]);
    out["partition_key"] = if cookie.flags & 8 != 0 {
        json!({"top_level_site": text(partition), "cross_site_ancestor": cookie.flags & 16 != 0})
    } else {
        Value::Null
    };
    out["domain_cookie"] = json!(cookie.flags & 32 != 0);
    out["source_scheme"] = json!(["unset", "non_secure", "secure"][cookie.scheme as usize]);
    out["source_port"] = json!(cookie.port);
    out
}

/// A valid cookie list record's direction, state, hop and unattributed count.
pub(crate) struct ListFacts {
    pub(crate) sent: bool,
    pub(crate) state: u8,
    pub(crate) hop: u32,
    pub(crate) unattributed: u32,
}

pub(crate) fn list_facts(event: &Value) -> Option<ListFacts> {
    decode_list(event).map(|list| ListFacts {
        sent: list.sent,
        state: list.state,
        hop: list.hop,
        unattributed: list.unattributed,
    })
}

/// The verified cookies of a retained list, or the reason none are shown.
fn read_list(
    event: &Value,
    list: &List,
    artifacts: &[Value],
    root: &Path,
) -> Result<Vec<Cookie>, &'static str> {
    let mut matching = artifacts
        .iter()
        .filter(|artifact| names_list(event, list, artifact));
    let artifact = match (matching.next(), matching.next()) {
        (Some(artifact), None) => artifact,
        _ => return Err("missing"),
    };
    match evidence::content(root, artifact, list.length as usize) {
        Ok(bytes) => verified_list(&bytes, list),
        Err(_) => Err("unreadable"),
    }
}

/// Whether `artifact` is the list `event` names: a created list names this
/// record, a shared one an earlier record's.
fn names_list(event: &Value, list: &List, artifact: &Value) -> bool {
    artifact["artifact_id"] == event["artifact_id"]
        && artifact["session_id"] == event["session_id"]
        && artifact["kind"] == "cookie_list"
        && artifact["capture_origin"] == "network_request"
        && (list.state == 2 || artifact["creator_event_id"] == event["sequence_number"])
}

/// The cookies of a list's content, when it is the content its record describes.
fn verified_list(bytes: &[u8], list: &List) -> Result<Vec<Cookie>, &'static str> {
    if bytes.len() != list.length as usize || Sha256::digest(bytes).as_slice() != list.digest {
        return Err("mismatch");
    }
    parse_list(bytes, list.sent, list.count).ok_or("malformed")
}

/// The parsed cookies named `wanted` in each job's list, None when the list
/// could not be read. Jobs whose records name the same stored content read
/// it once, and distinct contents are read on parallel threads.
fn read_lists(
    root: &Path,
    jobs: &[(&List, Option<&Value>)],
    wanted: &[u8],
) -> Vec<Option<Vec<Cookie>>> {
    let mut contents = HashMap::<(&str, u64, &str), Vec<usize>>::new();
    for (index, (_, artifact)) in jobs.iter().enumerate() {
        if let Some(artifact) = artifact {
            let identity = (
                artifact["content_path"].as_str().unwrap_or(""),
                artifact["byte_size"].as_u64().unwrap_or(u64::MAX),
                artifact["sha256"].as_str().unwrap_or(""),
            );
            contents.entry(identity).or_default().push(index);
        }
    }
    let contents = contents.into_values().collect::<Vec<_>>();
    // Only hands out group indexes; joining the workers publishes their results.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let workers = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(contents.len());
    let mut read = (0..jobs.len()).map(|_| None).collect::<Vec<_>>();
    std::thread::scope(|scope| {
        let workers = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut out = Vec::new();
                    while let Some(group) =
                        contents.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                    {
                        let artifact = jobs[group[0]].1.expect("grouped jobs name an artifact");
                        // Each list is read whole, and checked against its own length.
                        let length = group.iter().map(|&index| jobs[index].0.length);
                        let length = length.max().unwrap_or(0) as usize;
                        let bytes = evidence::content(root, artifact, length);
                        for &index in group {
                            let cookies = bytes
                                .as_ref()
                                .ok()
                                .and_then(|bytes| verified_list(bytes, jobs[index].0).ok())
                                .map(|cookies| {
                                    cookies
                                        .into_iter()
                                        .filter(|cookie| {
                                            cookie.flags & 1 != 0
                                                && cookie.strings[0].as_slice() == wanted
                                        })
                                        .collect::<Vec<_>>()
                                });
                            out.push((index, cookies));
                        }
                    }
                    out
                })
            })
            .collect::<Vec<_>>();
        for worker in workers {
            let done = worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            for (index, cookies) in done {
                read[index] = cookies;
            }
        }
    });
    read
}

fn describe_list(
    event: &Value,
    list: &List,
    artifacts: &[Value],
    root: &Path,
    credentials: Credentials,
) -> Value {
    let mut value = json!({
        "sequence_number": event["sequence_number"],
        "parent_event_id": event["parent_event_id"],
        "state": STATES[list.state as usize],
        "cookie_count": list.count,
        "blocked_count": list.blocked,
        "list_bytes": list.length,
        "sha256": if list.state == 4 { Value::Null } else { json!(hex::encode(list.digest)) },
        "artifact_id": event["artifact_id"],
        "unattributed_lists": list.unattributed,
    });
    if matches!(list.state, 1 | 2) {
        match read_list(event, list, artifacts, root) {
            Ok(cookies) => {
                value["artifact"] = json!("verified");
                value["cookies"] = json!(
                    cookies
                        .iter()
                        .map(|cookie| describe_cookie(cookie, credentials))
                        .collect::<Vec<_>>()
                );
            }
            Err(reason) => value["artifact"] = json!(reason),
        }
    }
    value
}

fn sequence(event: &Value) -> u64 {
    event["sequence_number"]
        .as_str()
        .and_then(|text| text.parse().ok())
        .unwrap_or(0)
}

fn hop_starts(events: &[Value], session: &str) -> HashMap<(u64, String), String> {
    events
        .iter()
        .filter(|event| {
            event["session_id"] == session
                && event["category"] == "network"
                && matches!(
                    event["type"].as_str(),
                    Some("request_started" | "request_redirected")
                )
        })
        .filter_map(|event| {
            Some((
                (
                    event["process_id"].as_u64()?,
                    event["sequence_number"].as_str()?.to_owned(),
                ),
                event["request_id"].as_str()?.to_owned(),
            ))
        })
        .collect()
}

fn parent_key(event: &Value) -> (u64, String) {
    (
        event["process_id"].as_u64().unwrap_or(0),
        event["parent_event_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    )
}

/// Cookie lists of `request_id` in `session_id`, grouped by hop. `drops` are
/// the session's, which say whether a list may have been lost.
pub fn build(
    events: &[Value],
    drops: &Drops,
    artifacts: &[Value],
    root: &Path,
    session: &str,
    request: &str,
    credentials: Credentials,
) -> Value {
    let starts = hop_starts(events, session);
    let mut hops: BTreeMap<u32, (Vec<Value>, Vec<Value>)> = BTreeMap::new();
    let mut malformed = Vec::new();
    let mut unattached = 0usize;
    let mut records: Vec<&Value> = events
        .iter()
        .filter(|event| {
            event["session_id"] == session
                && event["request_id"] == request
                && event["category"] == "network"
                && event["type"] == "cookie_list"
        })
        .collect();
    records.sort_by_key(|event| sequence(event));
    for event in records {
        if starts.get(&parent_key(event)).map(String::as_str) != Some(request) {
            unattached += 1;
            continue;
        }
        let Some(list) = decode_list(event) else {
            malformed.push(event["sequence_number"].clone());
            continue;
        };
        let described = describe_list(event, &list, artifacts, root, credentials);
        let entry = hops.entry(list.hop).or_default();
        if list.sent {
            entry.0.push(described);
        } else {
            entry.1.push(described);
        }
    }
    // A content session records a provisional block for every hop; a hop
    // the network never reported has no list, and says why.
    let (provisional, process) = provisional_hops(events, session, request);
    let lifecycle = lifecycle_of(events, session, request, process);
    let dropped = span_of(events, session, request, process)
        .is_some_and(|(first, last)| drops.during(first, last, lifecycle.ended));
    let last = provisional.iter().next_back().copied();
    for hop in &provisional {
        hops.entry(*hop).or_default();
    }
    // A sent list comes with the raw request, so a later hop's list means the
    // factory observed and tracked the request.
    let sent_hops: BTreeSet<u32> = hops
        .iter()
        .filter(|(_, (sent, _))| !sent.is_empty())
        .map(|(hop, _)| *hop)
        .collect();
    let hops: Vec<Value> = hops
        .into_iter()
        .map(|(hop, (sent, received))| {
            let counted = provisional.contains(&hop);
            let later_reported = sent_hops.range(hop + 1..).next().is_some();
            let sent_missing = if counted && sent.is_empty() {
                json!(qualified(
                    lifecycle.missing_reason(Some(hop) == last, later_reported),
                    dropped
                ))
            } else {
                Value::Null
            };
            let received_missing = if counted && !sent.is_empty() && received.is_empty() {
                json!(qualified(
                    lifecycle.missing_received_reason(Some(hop) == last),
                    dropped
                ))
            } else {
                Value::Null
            };
            json!({"hop": hop, "sent": sent, "received": received,
                "sent_missing": sent_missing, "received_missing": received_missing})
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
