//! The request and response body of a HAR entry, and what an entry does not
//! carry. A body is written only from bytes that were retained whole and still
//! match the record that names them; anything else is a `Gap`, so an entry
//! never reads as a request without a body when the body was not captured.
use std::path::Path;

use serde_json::{Value, json};

use super::stored::Stored;
use crate::error::Code;
use crate::evidence;
use crate::request_headers;

/// One part of an entry the archive does not hold as it was on the wire:
/// `url`, `request_headers`, `request_body`, `response_headers`,
/// `response_body` or `network_answer`, why, and the artifact with what was
/// retained of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Gap {
    pub part: &'static str,
    pub reason: String,
    pub artifact: Option<String>,
}

impl Gap {
    pub fn new(part: &'static str, reason: impl Into<String>) -> Self {
        Self {
            part,
            reason: reason.into(),
            artifact: None,
        }
    }
    pub fn document(&self) -> Value {
        let mut value = json!({"part": self.part, "reason": self.reason});
        if let Some(artifact) = &self.artifact {
            value["artifact_id"] = json!(artifact);
        }
        value
    }
}

/// `request_body` record states by number, payload versions 1 and 2
/// (protocol/native-network-v2.md and v3).
const REQUEST_STATES: [&str; 14] = [
    "",
    "no_body",
    "empty",
    "metadata_only",
    "captured",
    "captured_truncated",
    "not_captured_body_kind",
    "not_captured_artifact_unavailable",
    "not_captured_transfer_refused",
    "not_captured_url",
    "not_captured_session_budget",
    "not_captured_credential_form",
    "not_captured_read_incomplete",
    "not_captured_disk_reserve",
];

/// The whole bytes of a retained body, or why they cannot be written.
pub(super) fn retained(
    root: &Path,
    artifact: Option<&Value>,
    size: Option<u64>,
    sha256: Option<&str>,
) -> Result<Vec<u8>, &'static str> {
    evidence::read(root, matching(artifact, size, sha256)?).map_err(unreadable)
}

/// Like `retained`, with the bytes left in their artifact.
fn stored(
    root: &Path,
    artifact: Option<&Value>,
    size: Option<u64>,
    sha256: Option<&str>,
) -> Result<Stored, &'static str> {
    Stored::open(root, matching(artifact, size, sha256)?).map_err(unreadable)
}

/// The artifact must be the size and digest its record says, not only the ones
/// in its manifest line.
fn matching<'a>(
    artifact: Option<&'a Value>,
    size: Option<u64>,
    sha256: Option<&str>,
) -> Result<&'a Value, &'static str> {
    let artifact = artifact.ok_or("artifact_missing")?;
    if size.is_some_and(|size| artifact["byte_size"].as_u64() != Some(size))
        || sha256.is_some_and(|sha256| artifact["sha256"] != sha256)
    {
        return Err("artifact_mismatch");
    }
    Ok(artifact)
}

fn unreadable(error: crate::error::Error) -> &'static str {
    match error.reason.code {
        Code::ArtifactIntegrity => "artifact_mismatch",
        _ => "artifact_unreadable",
    }
}

/// Says in the archive itself, for readers that skip `_reb`, why a body's
/// text is absent or stops early.
fn comment(gaps: &[Gap], written: bool) -> Option<String> {
    let reasons: Vec<&str> = gaps.iter().map(|gap| gap.reason.as_str()).collect();
    let artifact = gaps.iter().find_map(|gap| gap.artifact.as_deref());
    (!gaps.is_empty()).then(|| {
        let mut text = if written && reasons[0] == "unobserved" {
            "The end of this body was not seen (unobserved): this is what arrived.".to_owned()
        } else if written {
            format!("Body cut short ({}): this is what arrived.", reasons[0])
        } else {
            format!("Body not written: {}.", reasons.join(", "))
        };
        if let (false, Some(artifact)) = (written, artifact) {
            text.push_str(&format!(" See artifact {artifact}."));
        }
        text
    })
}

pub(super) struct RequestBody {
    /// The record's state, `no_record`, or `malformed` for a record no known
    /// payload version explains.
    pub state: &'static str,
    /// HAR `bodySize`: the body's length, or -1 when it was not observed.
    pub size: Value,
    /// HAR `postData`, with an empty string where the text of `stored` goes.
    pub post_data: Option<Value>,
    pub stored: Option<Stored>,
    pub artifact: Option<String>,
    pub gaps: Vec<Gap>,
}

/// The body of a request with `method`, from its `request_body` record.
pub(super) fn request_body(
    record: Option<&Value>,
    method: &str,
    artifacts: &[Value],
    root: &Path,
) -> RequestBody {
    let mut body = RequestBody {
        state: "no_record",
        size: json!(-1),
        post_data: None,
        stored: None,
        artifact: None,
        gaps: Vec::new(),
    };
    let Some(record) = record else {
        // Fetch refuses a body on these, so only the others may have had one.
        if !matches!(method, "GET" | "HEAD") {
            body.gaps.push(Gap::new("request_body", body.state));
        }
        return body;
    };
    let decoded = request_headers::child_payload(record, "request_body").and_then(|bytes| {
        let state = *REQUEST_STATES
            .get(bytes[5] as usize)
            .filter(|s| !s.is_empty())?;
        Some((bytes, state))
    });
    let Some((bytes, state)) = decoded else {
        body.state = "malformed";
        body.gaps.push(Gap::new("request_body", body.state));
        return body;
    };
    let number = |at: usize| request_headers::le(&bytes[at..at + 8]);
    let (length, captured) = (number(8), number(16));
    body.state = state;
    body.artifact = record["artifact_id"]
        .as_str()
        .filter(|id| *id != "0")
        .map(str::to_owned);
    // Bit 3: the length counts only the parts held in memory. A read that was
    // refused or cut counts what it had read.
    let whole = bytes[6] & 8 == 0 && !matches!(bytes[5], 8 | 12 | 13);
    if whole || matches!(state, "empty" | "captured") {
        body.size = json!(length);
    }
    if state == "no_body" {
        return body;
    }
    let mime = String::from_utf8_lossy(&bytes[64..64 + (bytes[7] as usize).min(64)]);
    let mut data = json!({"mimeType": mime, "text": "", "_reb_state": state});
    match state {
        "empty" => {}
        "captured" => {
            let artifact = super::named(artifacts, record, "request_body");
            let digest = hex::encode(&bytes[32..64]);
            match stored(root, artifact, Some(captured), Some(&digest)) {
                Ok(stored) => {
                    if stored.base64 {
                        data["comment"] = json!("Binary body: its bytes are in _reb_base64.");
                        data["_reb_base64"] = json!("");
                    }
                    body.stored = Some(stored);
                }
                Err(reason) => body.gaps.push(Gap::new("request_body", reason)),
            }
        }
        _ => body.gaps.push(Gap::new("request_body", state)),
    }
    for gap in &mut body.gaps {
        gap.artifact.clone_from(&body.artifact);
    }
    if let Some(comment) = comment(&body.gaps, false) {
        data["comment"] = json!(comment);
    }
    body.post_data = Some(data);
    body
}

#[derive(Default)]
pub(super) struct ResponseBody {
    /// The bytes of HAR `content.text`.
    pub stored: Option<Stored>,
    pub artifact: Option<String>,
    pub comment: Option<String>,
    pub gaps: Vec<Gap>,
}

/// The final response's body by the row's body case (protocol/
/// native-network-v3.md, "Bodies the proxy never sees"). `sources` says
/// whether a script or Wasm response is read from its source artifact; without
/// it such a body is left out with nothing said. `headers` are the response's,
/// as the entry has them.
pub(super) fn response_body(
    row: &Value,
    method: &str,
    headers: &Value,
    artifacts: &[Value],
    root: &Path,
    sources: bool,
) -> ResponseBody {
    let record = &row["response_body"];
    let case = record["case"].as_str().unwrap_or("no_record");
    let mut body = ResponseBody::default();
    let mut gap = |reason: &str| body.gaps.push(Gap::new("response_body", reason));
    // HTTP gives these no body, whatever the content type says.
    let bodiless = method == "HEAD" || matches!(row["status"].as_u64(), Some(204 | 205 | 304));
    let found = match case {
        "empty"
        | "not_modified"
        | "redirected"
        | "websocket"
        | "failed_before_response"
        | "cancelled_before_response" => None,
        "source_artifact" if !sources || bodiless => None,
        "no_record" | "preflight" if bodiless => None,
        // The network service drops a preflight's body unread; one the server
        // announced as empty is none to miss.
        "preflight" if announced_empty(headers) => None,
        "source_artifact" => {
            let mut created = artifacts.iter().filter(|artifact| is_source(row, artifact));
            match (created.next(), created.next()) {
                (Some(artifact), None) => {
                    if let Some(reason) = source_stopped(row, artifact) {
                        gap(reason);
                    }
                    Some((Some(artifact), None, None))
                }
                (None, _) => {
                    // A finished response of no bytes leaves nothing to retain.
                    if row["resource_size"] != 0 || row["failed"] == true {
                        gap("source_artifact_missing");
                    }
                    None
                }
                _ => {
                    gap("source_artifact_ambiguous");
                    None
                }
            }
        }
        "captured" | "unobserved" | "partial" | "aborted" | "cancelled" => {
            // All but the first may be only the start of the response.
            if case != "captured" {
                gap(case);
            }
            record["artifact_id"].as_str().map(|id| {
                let artifact = artifacts.iter().find(|artifact| {
                    artifact["artifact_id"] == id && artifact["kind"] == "response_body"
                });
                let captured = record["captured_length"]
                    .as_str()
                    .and_then(|text| text.parse().ok());
                (artifact, captured, record["sha256"].as_str())
            })
        }
        _ => {
            gap(case);
            None
        }
    };
    body.artifact = record["artifact_id"].as_str().map(str::to_owned);
    if let Some((artifact, size, sha256)) = found {
        if let Some(id) = artifact.and_then(|artifact| artifact["artifact_id"].as_str()) {
            body.artifact = Some(id.to_owned());
        }
        match stored(root, artifact, size, sha256) {
            Ok(stored) => body.stored = Some(stored),
            Err(reason) => body.gaps.push(Gap::new("response_body", reason)),
        }
    }
    // A record without bytes can still have an earlier snapshot of the body.
    let kept = body.artifact.clone().or_else(|| {
        record["earlier_snapshot"]["artifact_id"]
            .as_str()
            .map(str::to_owned)
    });
    for gap in &mut body.gaps {
        gap.artifact.clone_from(&kept);
    }
    body.comment = comment(&body.gaps, body.stored.is_some());
    body
}

/// Whether the response says that its body has no bytes.
fn announced_empty(headers: &Value) -> bool {
    headers.as_array().into_iter().flatten().any(|header| {
        header["name"]
            .as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case("content-length"))
            && header["value"].as_str().map(str::trim) == Some("0")
    })
}

/// Whether `artifact` is the script or module the row's final response
/// created, as Traffic's `trafficResponseArtifact` decides it.
fn is_source(row: &Value, artifact: &Value) -> bool {
    let response = &row["response_body"]["response_started"];
    response["sequence_number"].is_string()
        && matches!(artifact["kind"].as_str(), Some("javascript" | "wasm"))
        && artifact["capture_origin"] == "network_response"
        && artifact["session_id"] == response["session_id"]
        && artifact["creator_event_id"] == response["sequence_number"]
}

/// Why the script or module of a response may be only its start: what its record
/// says or, for a browser that did not mark one, how the request ended.
fn source_stopped(row: &Value, artifact: &Value) -> Option<&'static str> {
    let marked = artifact["completion"].as_str();
    evidence::ARTIFACT_COMPLETIONS
        .into_iter()
        .find(|completion| marked == Some(completion))
        .or_else(|| match (&row["failed"], &row["error_code"]) {
            (Value::Bool(true), code) if *code == -3 => Some("cancelled"),
            (Value::Bool(true), _) => Some("aborted"),
            _ if row["interrupted"] == true || row["duration_ns"].is_null() => Some("unobserved"),
            _ => None,
        })
}

/// Why the header block written for one side of a hop is not what was sent or
/// received. `blocks` are the side's blocks (`request_headers::build`) and
/// `absent` why the network service reported none. Empty when the block is the
/// network's, or when nothing passed the network so the browser's is all there
/// is.
pub(super) fn header_gaps(part: &'static str, blocks: &[&Value], absent: Option<&str>) -> Vec<Gap> {
    let unwritten = |block: &Value| {
        (!block["headers"].is_array() && block["state"] != "empty").then(|| {
            let reason = match block["artifact"].as_str() {
                Some(status) => format!("artifact_{status}"),
                None => block["state"].as_str().unwrap_or("malformed").to_owned(),
            };
            Gap {
                part,
                reason,
                artifact: block["artifact_id"]
                    .as_str()
                    .filter(|id| *id != "0")
                    .map(str::to_owned),
            }
        })
    };
    let last = |source: &str| {
        blocks
            .iter()
            .rev()
            .find(|block| block["source"] == source)
            .copied()
    };
    if let Some(block) = last("network") {
        return unwritten(block).into_iter().collect();
    }
    let Some(block) = last("browser") else {
        return vec![Gap::new(part, "no_record")];
    };
    let absent = absent
        .filter(|reason| {
            !matches!(
                *reason,
                "redirect_not_sent" | "service_worker" | "from_cache"
            )
        })
        .map(|reason| Gap::new(part, format!("network_block_{reason}")));
    absent.into_iter().chain(unwritten(block)).collect()
}
