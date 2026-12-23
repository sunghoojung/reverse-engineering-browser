//! HAR 1.2 entries of Traffic rows, for `export_requests_har`
//! (protocol/http-api.md, "Request HAR export"). Each hop of a row is one
//! entry: a redirect keeps its own entry, with its status and the next hop's
//! URL, and a request that failed, was interrupted or is still open keeps its
//! entry with status 0, labeled in `_reb`. Every value is what the capture
//! retained, joined only by exact lifecycle parents: targets from
//! `request_target` children, headers from the hop's header blocks
//! (`request_headers::build`, credential values only when asked), and bodies
//! from their verified artifacts (`bodies`). Nothing is inferred from a URL or
//! adjacency. What an entry does not carry is in its `_reb.missing`, counted in
//! `log._reb.missing`, and an archive that misses anything is not `complete`.
//!
//! Native capture keeps a monotonic clock only. `startedDateTime` is that
//! clock written as an offset from the Unix epoch, so order and spacing are
//! exact and the calendar date is not; `log.comment` says so.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};

use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

use crate::artifact_lookup;
use crate::error::{Error, Result};
use crate::event_query::{self, EventFilter, RecordRange};
use crate::gap_tally::GapTally;
use crate::list_page::ListPage;
use crate::request_headers::{self, Credentials, Drops};
use crate::request_index::{self, SharedIndex};

mod bodies;
mod stored;
#[cfg(test)]
mod tests;

use bodies::Gap;
use stored::{Entry, bytes_within};

const FORMAT: &str = "reb-request-har-v1";
/// Rows read from the index under one lock, so a long export never holds it.
const BATCH: usize = 64;
/// Bytes buffered before a chunk is handed to the response.
const CHUNK: usize = 256 * 1024;

pub const CLOCK_COMMENT: &str = "Origin Trace native capture records a monotonic clock only. \
startedDateTime is that clock written as an offset from the Unix epoch: the order and spacing \
of entries are exact, the calendar date is not. Each entry's _reb object names its Traffic row, \
hop and outcome.";

/// One hop's lifecycle record and the target child it names.
struct Hop<'a> {
    record: &'a Value,
    method: Option<String>,
    host: Option<String>,
    target: Option<&'a Value>,
}

/// The records of `row` that `build` reads: every record of its root
/// request. `artifacts` are the manifest records `artifacts_of` found.
fn entries(
    row: &Value,
    records: &[Value],
    drops: &Drops,
    artifacts: &[Value],
    root: &Path,
    credentials: Credentials,
    source_bodies: bool,
) -> Vec<Entry> {
    let Some((session, process, request)) = root_of(row) else {
        return vec![unlinked(row, &[], artifacts, root, source_bodies)];
    };
    let ours = |event: &Value| {
        event["session_id"] == session.as_str()
            && event["request_id"] == request.as_str()
            && event["category"] == "network"
            && event["process_id"].as_u64() == Some(process)
    };
    let mut lifecycle: Vec<&Value> = records
        .iter()
        .filter(|event| {
            ours(event)
                && matches!(
                    event["type"].as_str(),
                    Some("request_started" | "request_redirected")
                )
        })
        .collect();
    lifecycle.sort_by_key(|event| sequence(event));
    // A redirect chain starts at its one request_started record.
    if lifecycle
        .first()
        .is_some_and(|event| event["type"] != "request_started")
    {
        lifecycle.clear();
    }
    let hops: Vec<Hop> = lifecycle
        .iter()
        .map(|record| {
            let payload = request_index::payload_text(
                &hex::decode(record["payload"].as_str().unwrap_or("")).unwrap_or_default(),
            );
            let kind = record["type"].as_str().unwrap_or("");
            let (method, host) = request_index::network_target(&payload, kind)
                .map_or((None, None), |(method, host)| (method, Some(host)));
            let target = records.iter().find(|child| {
                child["type"] == "request_target"
                    && child["session_id"] == record["session_id"]
                    && child["process_id"] == record["process_id"]
                    && child["parent_event_id"] == record["sequence_number"]
            });
            Hop {
                record,
                method,
                host,
                target,
            }
        })
        .collect();
    if hops.is_empty() {
        let own: Vec<&Value> = records.iter().filter(|event| ours(event)).collect();
        return vec![unlinked(row, &own, artifacts, root, source_bodies)];
    }
    let headers = request_headers::build(
        records,
        drops,
        artifacts,
        root,
        &session,
        &request,
        credentials,
    );
    let blocks = |hop: usize| {
        headers["hops"]
            .as_array()
            .and_then(|hops| hops.iter().find(|entry| entry["hop"] == hop))
    };
    let mut unreadable = malformed_blocks(&headers, records, &hops);
    let urls: Vec<(String, Option<Gap>)> = hops
        .iter()
        .map(|hop| url_of(hop, artifacts, root))
        .collect();
    let last = hops.len() - 1;
    let end_ns = number(&row["last_time_ns"]);
    let method = row["method"].as_str().unwrap_or("GET").to_owned();
    hops.iter()
        .enumerate()
        .map(|(index, hop)| {
            let start = number(&hop.record["monotonic_time_ns"]);
            let next = hops.get(index + 1);
            let final_hop = index == last;
            let hop_blocks = blocks(index);
            let sent = hop_blocks.and_then(|entry| {
                let request = entry["request"].as_array()?;
                // What the network stack sent, else the browser's provisional block.
                request
                    .iter()
                    .rev()
                    .find(|block| block["source"] == "network" && block["headers"].is_array())
                    .or_else(|| {
                        request
                            .iter()
                            .rev()
                            .find(|block| block["headers"].is_array())
                    })
            });
            // An early_hints block is a 103's, never this response's.
            let received = hop_blocks.and_then(|entry| {
                let response = entry["response"].as_array()?;
                response
                    .iter()
                    .rev()
                    .find(|block| block["source"] == "network" && block["headers"].is_array())
                    .or_else(|| {
                        response.iter().rev().find(|block| {
                            block["source"] == "browser" && block["headers"].is_array()
                        })
                    })
            });
            let request_headers = har_headers(sent);
            let response_headers = har_headers(received);
            let status = if final_hop {
                row["status"].as_u64().unwrap_or(0)
            } else {
                // The redirect's status: the next hop's record carries it, else
                // the hop's response block.
                next.and_then(|next| next.record["status_code"].as_u64())
                    .filter(|status| *status > 0)
                    .or_else(|| received.and_then(|block| block["status_code"].as_u64()))
                    .unwrap_or(0)
            };
            let outcome = if !final_hop {
                "redirect"
            } else if row["failed"] == true {
                "failed"
            } else if row["status"] == "incomplete" {
                "incomplete"
            } else if row["status"] == "pending" {
                "pending"
            } else {
                "complete"
            };
            let finish = match next {
                Some(next) => number(&next.record["monotonic_time_ns"]),
                None => end_ns.max(start),
            };
            let response_at = if final_hop {
                row["response_time_ns"]
                    .as_str()
                    .and_then(|time| time.parse::<u64>().ok())
                    .filter(|time| *time >= start && *time <= finish)
            } else {
                None
            };
            let wait = milliseconds(response_at.unwrap_or(finish) - start);
            let receive = milliseconds(finish - response_at.unwrap_or(finish));
            let (url, url_gap) = urls[index].clone();
            let url_complete = url_gap.is_none();
            let hop_method = hop.method.clone().unwrap_or_else(|| method.clone());
            let mut gaps: Vec<Gap> = url_gap.into_iter().collect();
            gaps.append(&mut unreadable[index]);
            let absent = hop_blocks.and_then(|entry| entry["network_block_missing"].as_str());
            gaps.extend(bodies::header_gaps(
                "request_headers",
                &side(hop_blocks, "request"),
                absent,
            ));
            // The final hop of a request that never got a response has none.
            let answered = !row["response_body"]["response_started"].is_null();
            if !final_hop || answered {
                let blocks = side(hop_blocks, "response");
                gaps.extend(bodies::header_gaps(
                    "response_headers",
                    &blocks,
                    absent.or(Some("no_raw_response")),
                ));
            }
            for (part, headers) in [
                ("request_headers", &request_headers),
                ("response_headers", &response_headers),
            ] {
                gaps.extend(withheld(part, headers));
            }
            // A redirect's record names no protocol of its own.
            let protocol = final_hop.then(|| row["protocol"].as_str()).flatten();
            let version = http_version(protocol, &url, final_hop && answered);
            let mut har_request = json!({
                "method": hop_method,
                "url": url,
                "httpVersion": version,
                "cookies": cookies(&request_headers, "cookie"),
                "headers": request_headers,
                "queryString": query_string(&urls[index].0),
                "headersSize": -1,
                "bodySize": -1,
            });
            // The body is recorded once, at the request's start. A redirect that
            // keeps the method sends it again (Fetch, "HTTP-redirect fetch"),
            // and one that changed it to GET dropped it.
            let resent = index == 0 || !matches!(hop_method.as_str(), "GET" | "HEAD");
            let body = resent.then(|| {
                bodies::request_body(body_record(records, &hops[0]), &hop_method, artifacts, root)
            });
            let body_state = body.as_ref().map_or("no_body", |body| body.state);
            let body_artifact = body.as_ref().and_then(|body| body.artifact.clone());
            har_request["bodySize"] = body.as_ref().map_or(json!(0), |body| body.size.clone());
            let request_body = body.and_then(|body| {
                if let Some(data) = body.post_data {
                    har_request["postData"] = data;
                }
                gaps.extend(body.gaps);
                body.stored
            });
            let mut response_body = None;
            let (content, body_case, response_artifact) = if final_hop {
                let body = bodies::response_body(row, &hop_method, artifacts, root, source_bodies);
                let content = content(row, &body);
                gaps.extend(body.gaps);
                response_body = body.stored;
                (content, row["response_body"]["case"].clone(), body.artifact)
            } else {
                // The network stack discards a redirect's body unread.
                (
                    json!({"size": 0, "mimeType": ""}),
                    json!("redirected"),
                    None,
                )
            };
            let redirect_url = next.map(|_| urls[index + 1].0.clone()).unwrap_or_default();
            let mut entry = json!({
                "startedDateTime": iso_date(start),
                "time": wait + receive,
                "request": har_request,
                "response": {
                    "status": status,
                    "statusText": "",
                    "httpVersion": version,
                    "cookies": cookies(&response_headers, "set-cookie"),
                    "headers": response_headers,
                    "content": content,
                    "redirectURL": redirect_url,
                    "headersSize": -1,
                    "bodySize": -1,
                },
                "cache": {},
                "timings": {"send": 0, "wait": wait, "receive": receive},
                "_reb": {
                    "row_id": row["id"],
                    "session_id": session,
                    "process_id": process,
                    "request_id": request,
                    "hop": index,
                    "hops": hops.len(),
                    "outcome": outcome,
                    "error_code": if final_hop { row["error_code"].clone() } else { json!(0) },
                    "from_cache": final_hop && row["from_cache"] == true,
                    "from_service_worker": final_hop && row["from_service_worker"] == true,
                    "monotonic_time_ns": start.to_string(),
                    "protocol": protocol,
                    "url_complete": url_complete,
                    "request_headers": block_state(sent, hop_blocks, "request"),
                    "response_headers": block_state(received, hop_blocks, "response"),
                    "request_body": body_state,
                    "request_body_artifact_id": body_artifact,
                    "response_body": body_case,
                    "response_body_artifact_id": response_artifact,
                    "shields": if final_hop { row["shields"].clone() } else { Value::Null },
                    "credential_values": credentials.name(),
                    "missing": documents(&gaps),
                },
            });
            if index > 0 && resent {
                // Whose record this is: this hop has none of its own.
                entry["_reb"]["request_body_hop"] = json!(0);
            }
            if let Some(address) = received.and_then(|block| block["remote_address"].as_str()) {
                entry["serverIPAddress"] = json!(address);
            }
            Entry {
                document: entry,
                request_body,
                response_body,
            }
        })
        .collect()
}

/// The row's root request: (session, browser process, request).
fn root_of(row: &Value) -> Option<(String, u64, String)> {
    let root = &row["root"];
    Some((
        root["session_id"].as_str()?.to_owned(),
        root["process_id"].as_u64()?,
        root["request_id"].as_str()?.to_owned(),
    ))
}

/// The hop index of each malformed header record, as a gap of its side.
fn malformed_blocks(headers: &Value, records: &[Value], hops: &[Hop]) -> Vec<Vec<Gap>> {
    let mut gaps = vec![Vec::new(); hops.len()];
    for sequence in headers["malformed_records"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let Some(record) = records.iter().find(|record| {
            record["sequence_number"] == *sequence
                && record["process_id"] == hops[0].record["process_id"]
        }) else {
            continue;
        };
        // A response block names response_started, which is the final hop's.
        let hop = hops
            .iter()
            .position(|hop| hop.record["sequence_number"] == record["parent_event_id"])
            .unwrap_or(hops.len() - 1);
        let part = if record["type"] == "request_headers" {
            "request_headers"
        } else {
            "response_headers"
        };
        gaps[hop].push(Gap::new(part, "malformed"));
    }
    gaps
}

/// One side's blocks of a hop, in record order.
fn side<'a>(hop: Option<&'a Value>, side: &str) -> Vec<&'a Value> {
    hop.and_then(|hop| hop[side].as_array())
        .into_iter()
        .flatten()
        .collect()
}

/// A gap for a side whose credential values the caller did not ask for.
fn withheld(part: &'static str, headers: &Value) -> Option<Gap> {
    headers
        .as_array()?
        .iter()
        .any(|header| header["_reb_withheld"] == true)
        .then(|| Gap::new(part, "credential_values_withheld"))
}

fn documents(gaps: &[Gap]) -> Vec<Value> {
    gaps.iter().map(Gap::document).collect()
}

/// HAR `content` of the row's final response, with an empty string where the
/// text of its stored body goes. With text its size is the text's own decoded
/// length: a stopped response has no recorded one.
fn content(row: &Value, body: &bodies::ResponseBody) -> Value {
    let mut content = json!({
        "size": row["resource_size"].as_i64().unwrap_or(0),
        "mimeType": row["mime_type"].as_str().unwrap_or(""),
    });
    if let Some(stored) = &body.stored {
        content["size"] = json!(stored.size);
        content["text"] = json!("");
        if stored.base64 {
            content["encoding"] = json!("base64");
        }
    }
    if let Some(comment) = &body.comment {
        content["comment"] = json!(comment);
    }
    content
}

/// The request's `request_body` record, the child of its start.
fn body_record<'a>(records: &'a [Value], start: &Hop) -> Option<&'a Value> {
    records.iter().find(|child| {
        child["type"] == "request_body"
            && child["session_id"] == start.record["session_id"]
            && child["process_id"] == start.record["process_id"]
            && child["parent_event_id"] == start.record["sequence_number"]
    })
}

/// A row with no lifecycle start to join hops to, such as a memory-cache
/// reuse or an answer from a service worker: one entry from the row and the
/// root request's `own` records, labeled as such.
fn unlinked(
    row: &Value,
    own: &[&Value],
    artifacts: &[Value],
    root: &Path,
    source_bodies: bool,
) -> Entry {
    let start = number(&row["first_time_ns"]);
    let method = row["method"].as_str().unwrap_or("GET");
    let of = |kind: &str| own.iter().find(|event| event["type"] == kind).copied();
    let (url, url_gap) = row_url(row, of("request_target"), artifacts, root);
    let request = bodies::request_body(of("request_body"), method, artifacts, root);
    let response = bodies::response_body(row, method, artifacts, root, source_bodies);
    let case = &row["response_body"]["case"];
    let mut gaps: Vec<Gap> = url_gap.clone().into_iter().collect();
    // Blink made no request for these, so there were no headers.
    if row["memory_cache"] != true && row["static_data"] != true {
        let reason = |kind: &str| match of(kind) {
            Some(_) => "request_start_missing",
            None => "no_record",
        };
        gaps.push(Gap::new("request_headers", reason("request_headers")));
        if !matches!(
            case.as_str(),
            Some("pending" | "failed_before_response" | "cancelled_before_response")
        ) {
            gaps.push(Gap::new("response_headers", reason("response_headers")));
        }
    }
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
    if let Some(data) = request.post_data {
        har_request["postData"] = data;
    }
    let document = json!({
        "startedDateTime": iso_date(start),
        "time": time,
        "request": har_request,
        "response": {"status": row["status"].as_u64().unwrap_or(0), "statusText": "", "httpVersion": version,
            "cookies": [], "headers": [], "content": content(row, &response),
            "redirectURL": "", "headersSize": -1, "bodySize": -1},
        "cache": {},
        "timings": {"send": 0, "wait": time, "receive": 0},
        "_reb": {"row_id": row["id"], "hop": 0, "hops": 0, "outcome": "unlinked",
            "monotonic_time_ns": start.to_string(), "protocol": protocol, "url_complete": url_gap.is_none(),
            "memory_cache": row["memory_cache"], "target_kind": row["target_kind"],
            "request_body": request.state, "request_body_artifact_id": request.artifact,
            "response_body": case, "response_body_artifact_id": response.artifact,
            "missing": documents(&gaps)},
    });
    Entry {
        document,
        request_body: request.stored,
        response_body: response.stored,
    }
}

/// The `httpVersion` of an entry, in the form HAR 1.2 shows and Firefox writes,
/// which readers know where they drop or misread `h2`. A response names what TLS
/// or QUIC negotiated. Chromium speaks only HTTP/1.x without a negotiation, so a
/// response that names nothing, and any request to an `http:` URL, is
/// `HTTP/1.1`: the capture has no status line, so an HTTP/1.0 answer reads the
/// same, and `_reb.protocol` is null. It is empty, as browsers write it, when
/// nothing says which version was spoken.
fn http_version(protocol: Option<&str>, url: &str, answered: bool) -> String {
    let unnegotiated = match url.split_once("://") {
        Some(("http" | "ws", _)) => true,
        Some(("https" | "wss", _)) => answered,
        // A host without its scheme, from a session that kept no targets.
        None => answered && !url.starts_with("data:"),
        Some(_) => false,
    };
    match protocol {
        Some("http/1.0") => "HTTP/1.0",
        Some("http/1.1") => "HTTP/1.1",
        Some("h2") => "HTTP/2",
        Some("h3") => "HTTP/3",
        Some(name) => name,
        None if unnegotiated => "HTTP/1.1",
        None => "",
    }
    .to_owned()
}

/// The URL a row shows, with a target past 116 bytes read from the artifact
/// its `child` record names.
fn row_url(
    row: &Value,
    child: Option<&Value>,
    artifacts: &[Value],
    root: &Path,
) -> (String, Option<Gap>) {
    let path = row["path"].as_str().unwrap_or("").to_owned();
    let Some(prefix) = row["target"].as_str() else {
        let reason = if row["target_malformed"] == true {
            "malformed"
        } else {
            "host_only"
        };
        return (path, Some(Gap::new("url", reason)));
    };
    if row["url_truncated"] != true {
        return (path, None);
    }
    let whole = child
        .and_then(|child| Some((child, request_index::decode_target(child)?)))
        .map(|(child, target)| whole_target(child, &target, artifacts, root));
    match (whole, path.strip_suffix(prefix)) {
        (Some(Ok(text)), Some(origin)) => (format!("{origin}{text}"), None),
        (Some(Err(gap)), _) => (path, Some(gap)),
        _ => (path, Some(Gap::new("url", "target_cut"))),
    }
}

/// A target past 116 bytes, whole from its verified artifact.
fn whole_target(
    child: &Value,
    target: &request_index::Target,
    artifacts: &[Value],
    root: &Path,
) -> std::result::Result<String, Gap> {
    let artifact = named(artifacts, child, "request_target");
    if artifact.is_none() && child["artifact_id"] == "0" {
        return Err(Gap::new("url", "target_cut"));
    }
    bodies::retained(root, artifact, Some(u64::from(target.length)), None)
        .map(|bytes| request_index::payload_text(&bytes))
        .map_err(|reason| Gap {
            artifact: child["artifact_id"].as_str().map(str::to_owned),
            ..Gap::new("url", reason)
        })
}

/// The hop's URL, and why it is not the whole captured target. A target past
/// 116 bytes is read from its verified artifact; without one the prefix stands.
fn url_of(hop: &Hop, artifacts: &[Value], root: &Path) -> (String, Option<Gap>) {
    let host = hop.host.clone().unwrap_or_default();
    let Some(child) = hop.target else {
        // A metadata-only session names the host alone.
        return (host, Some(Gap::new("url", "host_only")));
    };
    let Some(target) = request_index::decode_target(child) else {
        return (host, Some(Gap::new("url", "malformed")));
    };
    let mut text = target.text.clone();
    let mut gap = None;
    if target.length > 116 {
        match whole_target(child, &target, artifacts, root) {
            Ok(whole) => text = whole,
            Err(error) => gap = Some(error),
        }
    }
    let port = if target.port != 0 {
        format!(":{}", target.port)
    } else {
        String::new()
    };
    // A target without a scheme is written as the row composes it.
    let url = match &target.scheme {
        Some(scheme) => format!("{scheme}://{host}{port}{text}"),
        None => format!("{host}{port}{text}"),
    };
    (url, gap)
}

/// The one manifest record of `kind` that `record` names.
fn named<'a>(artifacts: &'a [Value], record: &Value, kind: &str) -> Option<&'a Value> {
    let id = record["artifact_id"].as_str().filter(|id| *id != "0")?;
    artifacts.iter().find(|artifact| {
        artifact["artifact_id"] == id
            && artifact["session_id"] == record["session_id"]
            && artifact["kind"] == kind
    })
}

/// HAR headers from one header block. A withheld credential value is an
/// empty value named as withheld, never a guess.
fn har_headers(block: Option<&Value>) -> Value {
    let Some(headers) = block.and_then(|block| block["headers"].as_array()) else {
        return json!([]);
    };
    Value::Array(
        headers
            .iter()
            .map(|header| {
                let mut out = Map::new();
                out.insert("name".into(), header["name"].clone());
                match header["value"].as_str() {
                    Some(value) => {
                        out.insert("value".into(), json!(value));
                    }
                    None => {
                        out.insert("value".into(), json!(""));
                        out.insert("_reb_withheld".into(), json!(true));
                        out.insert("_reb_value_bytes".into(), header["value_bytes"].clone());
                    }
                }
                Value::Object(out)
            })
            .collect(),
    )
}

/// Request `Cookie` pairs, or the name and value of each `Set-Cookie`.
fn cookies(headers: &Value, name: &str) -> Value {
    let mut out = Vec::new();
    for header in headers.as_array().into_iter().flatten() {
        if !header["name"]
            .as_str()
            .is_some_and(|header| header.eq_ignore_ascii_case(name))
            || header["_reb_withheld"] == true
        {
            continue;
        }
        let value = header["value"].as_str().unwrap_or("");
        let pairs: Vec<&str> = if name == "cookie" {
            value.split(';').collect()
        } else {
            value.split(';').take(1).collect()
        };
        for pair in pairs {
            if let Some((key, value)) = pair.trim().split_once('=') {
                out.push(json!({"name": key.trim(), "value": value.trim()}));
            }
        }
    }
    Value::Array(out)
}

fn query_string(url: &str) -> Value {
    match url::Url::parse(url) {
        Ok(url) => Value::Array(
            url.query_pairs()
                .map(|(name, value)| json!({"name": name, "value": value}))
                .collect(),
        ),
        Err(_) => json!([]),
    }
}

/// Why a hop's chosen header block is what it is: the source written, or the
/// reason no block was (`network_block_missing`).
fn block_state(chosen: Option<&Value>, hop: Option<&Value>, side: &str) -> Value {
    match chosen {
        Some(block) => json!({"source": block["source"], "state": block["state"]}),
        None => json!({"source": null,
        "missing": hop.map_or(Value::Null, |hop| if side == "request" {
            hop["network_block_missing"].clone()
        } else {
            Value::Null
        })}),
    }
}

fn sequence(event: &Value) -> u64 {
    number(&event["sequence_number"])
}

fn number(value: &Value) -> u64 {
    value
        .as_str()
        .and_then(|text| text.parse().ok())
        .or_else(|| value.as_u64())
        .unwrap_or(0)
}

fn milliseconds(ns: u64) -> f64 {
    ns as f64 / 1_000_000.0
}

/// `ns` after the Unix epoch as ISO 8601 with milliseconds, UTC.
pub fn iso_date(ns: u64) -> String {
    let millis = ns / 1_000_000;
    let (seconds, millis) = (millis / 1000, millis % 1000);
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// The manifest records that `records` and the row's response body name, and
/// the script or module its final response created, each found in the artifact
/// lookup index rather than by a scan of the whole manifest.
pub fn artifacts_of(
    root: &Path,
    row: &Value,
    records: &[Value],
    source_bodies: bool,
) -> Result<Vec<Value>> {
    let ids: BTreeSet<&str> = records
        .iter()
        .chain([&row["response_body"]])
        .filter_map(|record| record["artifact_id"].as_str())
        .filter(|id| *id != "0")
        .collect();
    let ids: Vec<&str> = ids.into_iter().collect();
    let deadline = || std::time::Instant::now() + artifact_lookup::LOOKUP_DEADLINE;
    let mut found: Vec<Value> = if ids.is_empty() {
        Vec::new()
    } else {
        artifact_lookup::find_many(root, &ids, deadline())?
            .into_values()
            .collect()
    };
    let response = &row["response_body"]["response_started"];
    if source_bodies && row["response_body"]["case"] == "source_artifact" && !response.is_null() {
        found.extend(artifact_lookup::response_sources(
            root,
            number(&response["session_id"]),
            number(&response["sequence_number"]),
            deadline(),
        )?);
    }
    Ok(found)
}

/// The response body of a streamed export: chunks the export task writes.
pub struct Chunks(pub mpsc::Receiver<std::io::Result<Vec<u8>>>);
impl futures_core::Stream for Chunks {
    type Item = std::io::Result<Vec<u8>>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_recv(cx)
    }
}

/// Buffers the archive into chunks. A send fails once the client has gone,
/// which ends the export.
pub struct Sink {
    sender: mpsc::Sender<std::io::Result<Vec<u8>>>,
    buffer: Vec<u8>,
}
impl Sink {
    pub fn new(sender: mpsc::Sender<std::io::Result<Vec<u8>>>) -> Self {
        Self {
            sender,
            buffer: Vec::with_capacity(CHUNK),
        }
    }
    pub(crate) fn write(&mut self, bytes: &[u8]) -> bool {
        self.buffer.extend_from_slice(bytes);
        self.buffer.len() < CHUNK || self.flush()
    }
    pub(crate) fn flush(&mut self) -> bool {
        if self.buffer.is_empty() {
            return true;
        }
        let chunk = std::mem::replace(&mut self.buffer, Vec::with_capacity(CHUNK));
        self.sender.blocking_send(Ok(chunk)).is_ok()
    }
}
/// For serde_json, which writes a body's text piece by piece. Its only error is
/// a client that has gone.
struct Writer<'a>(&'a mut Sink);
impl std::io::Write for Writer<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.0.write(bytes) {
            Ok(bytes.len())
        } else {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// What one export reads: the index, the stores and the credential mode.
pub struct Export<'a> {
    pub requests: &'a SharedIndex,
    pub gaps: &'a GapTally,
    pub store: &'a Path,
    pub artifacts: &'a Path,
    pub credentials: Credentials,
    /// The rows an answer in pages holds; every row without one.
    pub page: Option<ListPage>,
    /// Whether a script or Wasm response is read from its source artifact. The
    /// backend map reads each distinct script itself, once.
    pub source_bodies: bool,
}

/// A page ends before the row that would take its entries past this, unless
/// that is its first row: rows differ by their bodies from hundreds of bytes
/// to megabytes, so a row count alone does not bound an answer.
const PAGE_BYTES: usize = 116 * 1024;

/// Writes the archive of `rows`, or of one page of them, in their order, with
/// one row's records and one piece of a body in memory at a time. The archive
/// is valid JSON however it ends: a failure after the first byte closes it with
/// `_reb.complete` false and the error, since the status line has already been
/// sent. `_reb.complete` is also false when an entry misses something, counted
/// by part and reason in `_reb.missing`, or when the index had not read the
/// whole store or found records in it that it could not read.
pub fn export(sink: &mut Sink, rows: &[i64], index: Value, export: &Export) {
    let total = rows.len();
    let rows = match export.page {
        Some(page) => &rows[page.range(total)],
        None => rows,
    };
    let header = json!({"name": "Origin Trace", "version": env!("CARGO_PKG_VERSION")});
    let opening = format!(
        "{{\"log\":{{\"version\":\"1.2\",\"creator\":{header},\"comment\":{},\"pages\":[],\"entries\":[",
        json!(CLOCK_COMMENT)
    );
    if !sink.write(opening.as_bytes()) {
        return;
    }
    let mut written = 0u64;
    let (mut taken, mut taken_bytes) = (0usize, 0usize);
    let mut outcomes: HashMap<&'static str, u64> = HashMap::new();
    let mut missing: BTreeMap<(String, String), u64> = BTreeMap::new();
    let mut incomplete = 0u64;
    let result = (|| -> Result<bool> {
        let mut drops: HashMap<String, Drops> = HashMap::new();
        for batch in rows.chunks(BATCH) {
            let documents = export
                .requests
                .with(|index| index.export_documents(batch))?;
            for row in &documents {
                let entries = row_entries(row, &mut drops, export)?;
                if export.page.is_some() {
                    match bytes_within(&entries, PAGE_BYTES - taken_bytes) {
                        Some(bytes) => taken_bytes += bytes,
                        None if taken > 0 => return Ok(true),
                        // The first row is written at any size and is alone.
                        None => taken_bytes = PAGE_BYTES,
                    }
                }
                for entry in entries {
                    let labels = &entry.document["_reb"];
                    let outcome = match labels["outcome"].as_str() {
                        Some("redirect") => "redirect",
                        Some("failed") => "failed",
                        Some("incomplete") => "incomplete",
                        Some("pending") => "pending",
                        Some("unlinked") => "unlinked",
                        _ => "complete",
                    };
                    *outcomes.entry(outcome).or_default() += 1;
                    let gaps: BTreeSet<(String, String)> = labels["missing"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|gap| {
                            ["part", "reason"]
                                .map(|key| gap[key].as_str().unwrap_or("").to_owned())
                                .into()
                        })
                        .collect();
                    incomplete += u64::from(!gaps.is_empty());
                    for gap in gaps {
                        *missing.entry(gap).or_default() += 1;
                    }
                    let separator: &[u8] = if written == 0 { b"" } else { b"," };
                    written += 1;
                    if !sink.write(separator)
                        || serde_json::to_writer(Writer(sink), &entry).is_err()
                    {
                        return Ok(false);
                    }
                    entry.check()?;
                }
                taken += 1;
            }
        }
        Ok(true)
    })();
    let error = match result {
        Ok(false) => return,
        Ok(true) => Value::Null,
        Err(error) => json!(error.message),
    };
    let read = index["complete"] == true && index["malformed_records"] == "0";
    let complete = error.is_null() && incomplete == 0 && read;
    let missing: Vec<Value> = missing
        .into_iter()
        .map(
            |((part, reason), entries)| json!({"part": part, "reason": reason, "entries": entries}),
        )
        .collect();
    let mut closing = json!({
        "format": FORMAT, "complete": complete, "error": error,
        "rows": if export.page.is_some() { taken } else { rows.len() },
        "entries": written, "outcomes": outcomes, "index": index,
        "incomplete_entries": incomplete, "missing": missing,
        "credential_values": export.credentials.name(),
    });
    if let Some(page) = export.page {
        // A row that failed is named by the error, so the next page is past it.
        // An archive that only misses parts is not complete either, and has no
        // error: all of its rows are here.
        let next = page.offset + taken + usize::from(closing["error"].is_string());
        closing["page"] = page.describe_to(next, &[("rows", total)]);
    }
    if sink.write(format!("],\"_reb\":{closing}}}}}").as_bytes()) {
        sink.flush();
    }
}

/// Calls `visit` with each row of `rows` and its entries, in order, reading
/// one batch of rows and one row's records at a time, as `export` does. A
/// `false` from `visit` stops the walk. Returns the rows visited.
pub(crate) fn visit_rows(
    rows: &[i64],
    export: &Export,
    mut visit: impl FnMut(&Value, &[Value]) -> Result<bool>,
) -> Result<usize> {
    let mut drops: HashMap<String, Drops> = HashMap::new();
    let mut visited = 0;
    for batch in rows.chunks(BATCH) {
        let documents = export
            .requests
            .with(|index| index.export_documents(batch))?;
        for row in &documents {
            let entries = row_entries(row, &mut drops, export)?
                .into_iter()
                .map(Entry::whole)
                .collect::<Result<Vec<_>>>()?;
            visited += 1;
            if !visit(row, &entries)? {
                return Ok(visited);
            }
        }
    }
    Ok(visited)
}

/// One row's entries from every record of its root request.
fn row_entries(
    row: &Value,
    drops: &mut HashMap<String, Drops>,
    export: &Export,
) -> Result<Vec<Entry>> {
    let Some((session, _, request)) = root_of(row) else {
        return Ok(entries(
            row,
            &[],
            &Drops::default(),
            &artifacts_of(export.artifacts, row, &[], export.source_bodies)?,
            export.artifacts,
            export.credentials,
            export.source_bodies,
        ));
    };
    let offset = |key: &str| {
        row[key]
            .as_str()
            .and_then(|text| text.parse::<u64>().ok())
            .ok_or_else(|| Error::new(500, "A request row has no byte range"))
    };
    let range = RecordRange {
        first: offset("first_offset")?,
        end: offset("end_offset")?,
        indexed: true,
    };
    let ids = |text: &str| {
        text.parse::<u64>()
            .map_err(|_| Error::new(500, "A request row has a malformed root"))
    };
    let filter = EventFilter::exact(
        &[],
        vec![
            ("session_id", ids(&session)?),
            ("request_id", ids(&request)?),
        ],
    );
    let records = event_query::read_request_range(export.store, range, &filter)?.records;
    if !drops.contains_key(&session) {
        let tally = export.gaps.drops(export.store, &session)?;
        drops.insert(session.clone(), tally);
    }
    let artifacts = artifacts_of(export.artifacts, row, &records, export.source_bodies)?;
    Ok(entries(
        row,
        &records,
        &drops[&session],
        &artifacts,
        export.artifacts,
        export.credentials,
        export.source_bodies,
    ))
}
