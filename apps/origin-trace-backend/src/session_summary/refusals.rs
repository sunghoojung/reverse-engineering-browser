//! Capture refusals by their native reason, and the record states that
//! name one.
use super::clamp;
use crate::{error::Result, index_db::SqlResult, request_cookies, request_headers};
use rusqlite::{Transaction, params};
use serde_json::Value;
use std::collections::HashMap;

/// The bodies a record can say were kept, by the number `artifact_refs` stores.
pub(super) const KEPT_BODIES: [(i64, &str); 2] = [(1, "request_body"), (2, "response_body")];
pub(super) const DISK_RESERVE: &str = "not_captured_disk_reserve";
/// A URL that names no server, such as a page's inline `data:` image. Its row
/// keeps the length and the first 116 bytes on purpose, so it is an exclusion
/// and no loss.
pub(crate) const LONG_DATA_URL: &str = "not_retained_data_url";
/// A capture that ends names each transfer the receiver has not answered yet
/// with this reason (protocol/README.md). It does not say the artifact is
/// lost: the receiver may still store it, and then its manifest says so.
pub(super) const NO_ANSWER: &str = "capture_ended_before_acknowledgment";

fn payload(event: &Value) -> Option<Vec<u8>> {
    event["payload"]
        .as_str()
        .and_then(|text| hex::decode(text).ok())
}

/// The state a body record names when it kept less than the whole body, or
/// `None` when it says nothing was refused or is no body record.
fn body_state(event: &Value) -> Option<(&'static str, Option<&'static str>)> {
    if event["category"] != "network" {
        return None;
    }
    let bytes = payload(event).filter(|bytes| bytes.len() == 128)?;
    match event["type"].as_str()? {
        "request_body" => Some(("request_body", body_refusal(bytes[5]))),
        "response_body" if (1..=4).contains(&bytes[0]) => {
            Some(("response_body", response_refusal(bytes[4])))
        }
        _ => None,
    }
}

/// Which of `KEPT_BODIES` a record is when it says its artifact holds the
/// body, or 0. The receiver can still refuse that artifact, and only a later
/// artifact_capture_failed record says so.
pub(crate) fn kept_body(event: &Value) -> i64 {
    match body_state(event) {
        Some((kind, None)) => KEPT_BODIES
            .iter()
            .find(|(_, name)| *name == kind)
            .map_or(0, |(number, _)| *number),
        _ => 0,
    }
}

/// Whether an artifact_capture_failed record names the receiver's disk reserve.
pub(crate) fn names_disk_reserve(event: &Value) -> bool {
    payload(event).is_some_and(|bytes| bytes == b"disk_reserve")
}

/// Whether an artifact_capture_failed record says only that the receiver had
/// not answered when the capture ended.
pub(crate) fn names_no_answer(event: &Value) -> bool {
    payload(event).is_some_and(|bytes| bytes == NO_ANSWER.as_bytes())
}

/// Every capture refusal by its native reason: artifact_capture_failed
/// payloads, and request content a content session did not retain.
#[derive(Default)]
pub(super) struct Refusals {
    failures: HashMap<String, u64>,
    content: HashMap<(&'static str, &'static str), u64>,
}
impl Refusals {
    pub(super) fn record(&mut self, event: &Value) {
        let payload = || payload(event);
        match (event["category"].as_str(), event["type"].as_str()) {
            (_, Some("artifact_capture_failed")) => {
                let reason = payload()
                    .filter(|bytes| {
                        !bytes.is_empty()
                            && bytes.len() <= 64
                            && bytes
                                .iter()
                                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
                    })
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                    .unwrap_or_else(|| "unrecognized".into());
                *self.failures.entry(reason).or_default() += 1;
            }
            (Some("network"), Some("request_body" | "response_body")) => {
                if let Some((kind, Some(reason))) = body_state(event) {
                    *self.content.entry((kind, reason)).or_default() += 1;
                }
            }
            (Some("network"), Some("request_target")) => {
                if let Some(reason) = payload()
                    .filter(|b| b.len() == 128 && b[0] == 2)
                    .and_then(|b| target_refusal(b[8], b[9]))
                {
                    *self.content.entry(("request_target", reason)).or_default() += 1;
                }
            }
            (Some("network"), Some(kind @ ("request_headers" | "response_headers"))) => {
                if let Some(reason) = request_headers::block_facts(event)
                    .and_then(|facts| header_refusal(facts.state))
                {
                    let kind = if kind == "request_headers" {
                        "request_headers"
                    } else {
                        "response_headers"
                    };
                    *self.content.entry((kind, reason)).or_default() += 1;
                }
            }
            (Some("network"), Some("cookie_list")) => {
                if let Some(reason) =
                    request_cookies::list_facts(event).and_then(|list| header_refusal(list.state))
                {
                    *self.content.entry(("cookie_list", reason)).or_default() += 1;
                }
            }
            _ => {}
        }
    }
    pub(super) fn write(&mut self, transaction: &Transaction<'_>) -> Result<()> {
        let failures = self
            .failures
            .drain()
            .map(|(reason, count)| ("artifact", reason, count));
        let content = self
            .content
            .drain()
            .map(|((category, reason), count)| (category, reason.to_owned(), count));
        for (category, reason, count) in failures.chain(content) {
            transaction
                .prepare_cached(
                    "INSERT INTO summary_refusals(category, reason, count) VALUES (?1, ?2, ?3)
                     ON CONFLICT(category, reason) DO UPDATE SET count = count + excluded.count",
                )
                .sql()?
                .execute(params![category, reason, clamp(count)])
                .sql()?;
        }
        Ok(())
    }
}

/// Header block and cookie list states that retained no bytes (native-network-v3.md).
fn header_refusal(state: u8) -> Option<&'static str> {
    Some(match state {
        4 => "not_captured_block_limit",
        5 => "not_captured_artifact_unavailable",
        6 => "not_captured_transfer_refused",
        7 => "not_captured_session_budget",
        8 => "not_captured_url",
        _ => return None,
    })
}

/// request_body states that keep less than the whole body (native-network-v2.md,
/// native-network-v3.md). 5 and 10 appear only in version 1 records, from a
/// browser that had a size limit and a session budget.
fn body_refusal(state: u8) -> Option<&'static str> {
    Some(match state {
        5 => "captured_truncated",
        6 => "not_captured_body_kind",
        7 => "not_captured_artifact_unavailable",
        8 => "not_captured_transfer_refused",
        9 => "not_captured_url",
        10 => "not_captured_session_budget",
        11 => "not_captured_credential_form",
        12 => "not_captured_read_incomplete",
        13 => DISK_RESERVE,
        _ => return None,
    })
}

/// Version 2 request_target retention states that did not retain the full
/// target. 4 appears only from a browser that had a session budget. Scheme 0
/// is every scheme but HTTP(S) and WebSocket.
fn target_refusal(scheme: u8, retention: u8) -> Option<&'static str> {
    Some(match retention {
        5 if scheme == 0 => LONG_DATA_URL,
        2 => "not_retained_artifact_unavailable",
        3 => "not_retained_transfer_refused",
        4 => "not_retained_session_budget",
        5 => "not_retained_url",
        _ => return None,
    })
}

/// response_body states a capture limit or policy caused (native-network-v3.md).
/// 2, 9 and 12 appear only below version 3, from a browser that had a size
/// limit, a media exception and a session budget.
fn response_refusal(state: u8) -> Option<&'static str> {
    Some(match state {
        2 => "captured_truncated",
        9 => "not_captured_type",
        10 => "not_captured_artifact_unavailable",
        11 => "not_captured_transfer_refused",
        12 => "not_captured_session_budget",
        13 => DISK_RESERVE,
        _ => return None,
    })
}
