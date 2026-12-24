//! The entry of a row with no hop of the browser's own records.
use std::path::Path;

use serde_json::{Value, json};

use super::address::{self, Address, http_version};
use super::bodies::{self, Gap};
use super::stored::Entry;
use super::{
    content, cookies, documents, har_headers, iso_date, milliseconds, number, query_string,
    withheld, worker_answer,
};

/// A row with no lifecycle start to join hops to, such as a memory-cache
/// reuse or an answer from a service worker: one entry from the row and the
/// root request's `own` records, labeled as such.
pub(super) fn unlinked(
    row: &Value,
    own: &[&Value],
    worker: &[Value],
    artifacts: &[Value],
    root: &Path,
    source_bodies: bool,
) -> Entry {
    let start = number(&row["first_time_ns"]);
    let method = row["method"].as_str().unwrap_or("GET");
    let of = |kind: &str| own.iter().find(|event| event["type"] == kind).copied();
    let Address {
        url,
        gap: url_gap,
        comment: url_comment,
    } = address::of_row(row, own, artifacts, root);
    let request = bodies::request_body(of("request_body"), method, artifacts, root);
    let case = &row["response_body"]["case"];
    let mut gaps: Vec<Gap> = url_gap.clone().into_iter().collect();
    let received = worker
        .iter()
        .rev()
        .find(|block| block["headers"].is_array());
    let response_headers = har_headers(received);
    let response = bodies::response_body(
        row,
        method,
        &response_headers,
        artifacts,
        root,
        source_bodies,
    );
    // Blink made no request for these, so there were no headers.
    let refused = !row["blocked_reason"].is_null();
    if row["memory_cache"] != true && row["static_data"] != true && !refused {
        let reason = |kind: &str| match of(kind) {
            Some(_) => "request_start_missing",
            None => "no_record",
        };
        gaps.push(Gap::new("request_headers", reason("request_headers")));
        if !matches!(
            case.as_str(),
            Some("pending" | "failed_before_response" | "cancelled_before_response")
        ) {
            if worker.is_empty() {
                gaps.push(Gap::new("response_headers", reason("response_headers")));
            } else {
                let blocks: Vec<&Value> = worker.iter().collect();
                gaps.extend(bodies::header_gaps("response_headers", &blocks, None));
                gaps.extend(withheld("response_headers", &response_headers));
            }
        }
    }
    // One it refused may have had a body, which the page tried to send.
    gaps.extend(request.gaps);
    gaps.extend(response.gaps.iter().cloned());
    // Only the whole duration is known, not where the response began.
    let time = row["duration_ns"]
        .as_str()
        .and_then(|duration| duration.parse::<u64>().ok())
        .map_or(0.0, milliseconds);
    let protocol = row["protocol"].as_str();
    let answered = !row["response_body"]["response_started"].is_null();
    let version = http_version(protocol, &url, answered);
    let mut har_request = json!({"method": row["method"], "url": url, "httpVersion": version, "cookies": [], "headers": [],
        "queryString": query_string(&url), "headersSize": -1, "bodySize": request.size});
    if let Some(comment) = url_comment {
        har_request["comment"] = json!(comment);
    }
    if let Some(data) = request.post_data {
        har_request["postData"] = data;
    }
    // Where a service worker sent the page, which did not go there.
    let unfollowed = !row["unfollowed_redirect"].is_null();
    let redirect_url = match unfollowed {
        true => address::of_location(&url, &response_headers),
        false => String::new(),
    };
    let mut document = json!({
        "startedDateTime": iso_date(start),
        "time": time,
        "request": har_request,
        "response": {"status": row["status"].as_u64().unwrap_or(0), "statusText": "", "httpVersion": version,
            "cookies": cookies(&response_headers, "set-cookie"), "headers": response_headers,
            "content": content(row, &response),
            "redirectURL": redirect_url, "headersSize": -1, "bodySize": -1},
        "cache": {},
        "timings": {"send": 0, "wait": time, "receive": 0},
        "_reb": {"row_id": row["id"], "hop": 0, "hops": 0, "outcome": "unlinked",
            "monotonic_time_ns": start.to_string(), "protocol": protocol, "url_complete": url_gap.is_none(),
            "memory_cache": row["memory_cache"], "blocked_reason": row["blocked_reason"],
            "from_service_worker": row["from_service_worker"] == true,
            "target_kind": row["target_kind"], "redirect_not_followed": unfollowed,
            "request_body": request.state, "request_body_artifact_id": request.artifact,
            "response_body": case, "response_body_artifact_id": response.artifact,
            "missing": documents(&gaps)},
    });
    if let Some(comment) = worker_answer::comment(row, &Value::Null) {
        document["comment"] = json!(comment);
    }
    Entry {
        document,
        request_body: request.stored,
        response_body: response.stored,
        messages: None,
    }
}
