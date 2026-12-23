//! The response headers of a request a service worker answered
//! (protocol/native-network-v3.md, "What a service worker answers"). The
//! answer's records have a request ID of their own, a member of the row.
use std::path::Path;

use serde_json::Value;

use crate::error::{Error, Result};
use crate::event_query::{self, EventFilter, RecordRange};
use crate::request_headers::{self, Credentials, Drops};

/// The browser numbers these answers from here up, far past every other
/// request ID and below 2^53.
const FIRST: u64 = 0b11 << 51;

/// The request ID and the session of the answer in `row`.
fn member(row: &Value) -> Option<(&str, &str)> {
    row["members"].as_array()?.iter().find_map(|member| {
        let request = member["request_id"].as_str()?;
        (request.parse::<u64>().ok()? > FIRST).then_some((member["session_id"].as_str()?, request))
    })
}

/// The answer's own records, which the root request's do not include.
pub(super) fn records(store: &Path, range: RecordRange, row: &Value) -> Result<Vec<Value>> {
    let Some((session, request)) = member(row) else {
        return Ok(Vec::new());
    };
    let id = |text: &str| {
        text.parse::<u64>()
            .map_err(|_| Error::new(500, "A request row has a malformed member"))
    };
    let filter = EventFilter::exact(
        &["response_started", "response_headers"],
        vec![("session_id", id(session)?), ("request_id", id(request)?)],
    );
    Ok(event_query::read_request_range(store, range, &filter)?.records)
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
