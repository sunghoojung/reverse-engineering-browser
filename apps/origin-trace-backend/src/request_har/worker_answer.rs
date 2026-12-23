//! A request a service worker answered (protocol/native-network-v3.md, "What
//! a service worker answers"): the headers it gave, whose records have a
//! request ID of their own, a member of the row, and what the network said to
//! the attempt that raced it.
use std::path::Path;

use serde_json::{Value, json};

use super::bodies::{self, Gap};
use super::{har_headers, rows, sequence, side, withheld};
use crate::error::{Error, Result};
use crate::event_query::{Places, RequestBytes};
use crate::request_headers::{self, Credentials, Drops};
use crate::request_index;

/// The request ID and the session of the answer in `row`.
fn member(row: &Value) -> Option<(&str, &str)> {
    row["members"].as_array()?.iter().find_map(|member| {
        let request = member["request_id"].as_str()?;
        (request.parse::<u64>().ok()? > request_index::FIRST_WORKER_ANSWER)
            .then_some((member["session_id"].as_str()?, request))
    })
}

/// Whether the response of `row` is a service worker's. A race against the
/// network was the worker's to win only when a record holds its answer.
pub(crate) fn answered(row: &Value) -> bool {
    row["from_service_worker"] == true && (row["race_network"] != true || member(row).is_some())
}

/// What an entry says of itself when a service worker had a part in it, for a
/// reader that takes its response for a server's. `network` is what `network`
/// found.
pub(super) fn comment(row: &Value, network: &Value) -> Option<String> {
    let raced = row["race_network"] == true;
    if row["from_service_worker"] != true {
        return None;
    }
    Some(if !answered(row) {
        "This request asked a service worker and the server at once. The response here is what the server sent; no record says that the worker answered.".into()
    } else if !raced {
        "A service worker answered this request, not a server. What the worker fetched for it, if anything, has entries of its own.".into()
    } else {
        let status = match network["status"].as_u64() {
            Some(status) => {
                format!("The server's answer, with status {status}, is in _reb.network_answer.")
            }
            None => "No answer of the server arrived.".into(),
        };
        format!("A service worker answered this request, which also went to the server. {status}")
    })
}

/// What the network answered to a request whose response is a worker's: its
/// status, type, address and headers, with its body's artifact when one was
/// kept, and what of that is missing. Null when it gave no response. `own` are
/// the root request's records and `hop` the header blocks of its last hop.
pub(super) fn network<'a>(
    own: impl Iterator<Item = &'a Value> + Clone,
    hop: Option<&Value>,
) -> (Value, Vec<Gap>) {
    const PART: &str = "network_answer";
    let newest = |kind: &str| {
        own.clone()
            .filter(|event| event["type"] == kind)
            .max_by_key(|event| sequence(event))
    };
    let Some(response) = newest("response_started") else {
        return (Value::Null, Vec::new());
    };
    let payload = hex::decode(response["payload"].as_str().unwrap_or("")).unwrap_or_default();
    let (mime, protocol) = request_index::response_metadata(&request_index::payload_text(&payload));
    // An early_hints block is a 103's, never this response's.
    let blocks = side(hop, "response");
    let chosen = ["network", "browser"].into_iter().find_map(|source| {
        blocks
            .iter()
            .rev()
            .find(|block| block["source"] == source && block["headers"].is_array())
            .copied()
    });
    let headers = har_headers(chosen);
    let absent = hop.and_then(|hop| hop["network_block_missing"].as_str());
    let mut gaps = bodies::header_gaps(PART, &blocks, absent.or(Some("no_raw_response")));
    gaps.extend(withheld(PART, &headers));
    let body = newest("response_body")
        .filter(|body| body["parent_event_id"] == response["sequence_number"])
        .and_then(|body| body["artifact_id"].as_str())
        .filter(|id| *id != "0");
    let answer = json!({
        "status": response["status_code"],
        "mime_type": mime,
        "protocol": protocol,
        "remote_address": chosen.map(|block| &block["remote_address"]),
        "headers": headers,
        "response_started": response["sequence_number"],
        "response_body_artifact_id": body,
    });
    (answer, gaps)
}

/// The answer's request and the bytes its records are in, which are the row's.
pub(super) fn bytes_of(row: &Value) -> Result<Option<RequestBytes>> {
    let Some((root, (session, request))) = rows::bytes_of(row)?.zip(member(row)) else {
        return Ok(None);
    };
    let id = |text: &str| {
        text.parse::<u64>()
            .map_err(|_| Error::new(500, "A request row has a malformed member"))
    };
    Ok(Some(RequestBytes {
        session: id(session)?,
        request: id(request)?,
        ..root
    }))
}

/// The answer's own records, which the root request's do not include.
pub(super) fn records(store: &Path, places: &Places, row: &Value) -> Result<Vec<Value>> {
    let Some(answer) = bytes_of(row)? else {
        return Ok(Vec::new());
    };
    let mut records = places.records(store, answer)?;
    records
        .retain(|event| event["type"] == "response_started" || event["type"] == "response_headers");
    Ok(records)
}

/// The answer's response header blocks among `records`, in record order.
pub(super) fn blocks(
    row: &Value,
    records: &[Value],
    drops: &Drops,
    artifacts: &[Value],
    root: &Path,
    credentials: Credentials,
) -> Vec<Value> {
    let Some((session, request)) = member(row) else {
        return Vec::new();
    };
    let mut answer = request_headers::build(
        records,
        drops,
        artifacts,
        root,
        session,
        request,
        credentials,
    );
    match answer.pointer_mut("/hops/0/response").map(Value::take) {
        Some(Value::Array(blocks)) => blocks,
        _ => Vec::new(),
    }
}
