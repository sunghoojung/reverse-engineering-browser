//! Capture refusals by their native reason, and the record states that
//! name one.
use super::clamp;
use crate::{error::Result, index_db::SqlResult, request_cookies, request_headers};
use rusqlite::{Transaction, params};
use serde_json::Value;
use std::collections::HashMap;

/// Every capture refusal by its native reason: artifact_capture_failed
/// payloads, and request content a content session did not retain.
#[derive(Default)]
pub(super) struct Refusals {
    failures: HashMap<String, u64>,
    content: HashMap<(&'static str, &'static str), u64>,
}
impl Refusals {
    pub(super) fn record(&mut self, event: &Value) {
        let payload = || {
            event["payload"]
                .as_str()
                .and_then(|text| hex::decode(text).ok())
        };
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
            (Some("network"), Some("request_body")) => {
                if let Some(reason) = payload()
                    .filter(|b| b.len() == 128)
                    .and_then(|b| body_refusal(b[5]))
                {
                    *self.content.entry(("request_body", reason)).or_default() += 1;
                }
            }
            (Some("network"), Some("request_target")) => {
                if let Some(reason) = payload()
                    .filter(|b| b.len() == 128 && b[0] == 2)
                    .and_then(|b| target_refusal(b[9]))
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
                    request_cookies::list_facts(event).and_then(|(state, _)| header_refusal(state))
                {
                    *self.content.entry(("cookie_list", reason)).or_default() += 1;
                }
            }
            (Some("network"), Some("response_body")) => {
                if let Some(reason) = payload()
                    .filter(|b| b.len() == 128 && (1..=3).contains(&b[0]))
                    .and_then(|b| response_refusal(b[4]))
                {
                    *self.content.entry(("response_body", reason)).or_default() += 1;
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
        13 => "not_captured_disk_reserve",
        _ => return None,
    })
}

/// Version 2 request_target retention states that did not retain the full
/// target. 4 appears only from a browser that had a session budget.
fn target_refusal(retention: u8) -> Option<&'static str> {
    Some(match retention {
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
        13 => "not_captured_disk_reserve",
        _ => return None,
    })
}
