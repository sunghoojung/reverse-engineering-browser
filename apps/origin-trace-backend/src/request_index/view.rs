//! How a folded row reads in Traffic: its outcome, name, initiator, site,
//! domain and response body case, ported from the Traffic model.
use super::{
    BodyChild, Row, TYPES, UNIDENTIFIED, View, clamp, js_space, records::source_mime,
    redirects::stopped, text,
};
use serde_json::{Value, json};

/// Chromium's `net::ERR_ABORTED`: someone or something stopped the request.
const ERR_ABORTED: i64 = -3;
/// `net::ERR_FAILED`, a failure without a reason.
const ERR_FAILED: i64 = -2;

/// What the page received: failed, interrupted, status code and error. A
/// renderer completion with from_service_worker decides over the browser's
/// records, which on such a row are a race network request; port of the
/// worker-answer pass in `requestsFromEvents`. A request whose redirect was not
/// followed has its answer. The browser ends one with ERR_ABORTED, or a
/// keepalive one with ERR_FAILED: only another error says that it was refused.
pub(super) fn outcome(row: &Row) -> (bool, bool, i64, i64) {
    let (failed, interrupted, code, error) = match &row.worker_answer {
        Some(answer) => {
            let code = if answer.code > 0 {
                answer.code
            } else {
                row.code
            };
            (answer.failed, false, code, answer.error)
        }
        None => (row.failed, row.interrupted, row.code, row.error),
    };
    let Some((code, target)) = stopped(row) else {
        return (failed, interrupted, code, error);
    };
    let left = error == ERR_ABORTED || (error == ERR_FAILED && target.is_some());
    (failed && !left, false, code, error)
}

/// Last path segment plus query; port of `trafficShortName`.
fn short_name(target: &str) -> String {
    let (path, query) = target
        .find('?')
        .map_or((target, ""), |at| (&target[..at], &target[at..]));
    let trimmed = path.strip_suffix('/').unwrap_or(path);
    let segment = if trimmed.is_empty() {
        ""
    } else {
        &path[trimmed.rfind('/').map_or(0, |at| at + 1)..]
    };
    format!("{segment}{query}")
}

pub(super) fn initiator(row: &Row) -> Option<&'static str> {
    if row.preflight_of.is_some() {
        Some("preflight")
    } else if row.worker_started {
        Some("worker")
    } else if row.renderer && row.stack_state == 2 && row.stack_starter == 4 {
        // Script of the page or of a worker asked, and its stack is gone.
        Some("script_not_held")
    } else if row.renderer && (2..=4).contains(&row.stack_thread) && row.stack_state != 3 {
        // A stack from a worker's isolate (protocol/native-network-v3.md).
        Some(match row.stack_state {
            2 => "worker_loader",
            6 => "worker_unwalked",
            _ => "worker_script",
        })
    } else if row.navigation_script || (row.renderer && matches!(row.stack_state, 1 | 4 | 5)) {
        // A walked request_initiator_stack (protocol/native-network-v3.md).
        Some("script")
    } else if row.renderer && row.stack_state == 2 {
        // No script ran. Only version 4 records say what asked.
        Some(match row.stack_starter {
            1 => "parser",
            2 => "style",
            3 => "module_import",
            _ => "not_known",
        })
    } else if row.renderer {
        Some("renderer")
    } else if row.loader {
        Some("browser")
    } else {
        None
    }
}
pub(super) fn initiator_label(row: &Row) -> Option<&'static str> {
    initiator(row).map(|kind| match kind {
        "preflight" => "Preflight",
        "worker" => "Service worker",
        "worker_script" => "Worker script",
        "worker_loader" => "Worker loader",
        "worker_unwalked" => "Worker, not walked",
        "script" => "Script",
        "script_not_held" => "Script, stack gone",
        "parser" => "Parser",
        "style" => "CSS",
        "module_import" => "Module import",
        "not_known" => "Not known",
        "renderer" => "Renderer",
        _ => "Browser",
    })
}
pub(super) fn host_of(domain: &str) -> &str {
    match domain.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => domain,
    }
}
/// Approximate site without a public suffix list; port of `trafficSite`.
pub(crate) fn site(domain: &str) -> Option<String> {
    let host = host_of(domain).to_lowercase();
    if host.is_empty() || host == "unknown" {
        return None;
    }
    if host.starts_with('[')
        || !host.contains('.')
        || host.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        return Some(host);
    }
    let labels = host.split('.').collect::<Vec<_>>();
    let count = labels.len();
    let keep = if count >= 3 && labels[count - 1].len() == 2 && labels[count - 2].len() <= 3 {
        3
    } else {
        2
    };
    Some(labels[count.saturating_sub(keep)..].join("."))
}

/// Chromium's Opaque Response Blocking: a body the browser kept from the page.
const BLOCKED_BY_ORB: &str = "blocked_by_orb";
const ERR_BLOCKED_BY_ORB: i64 = -32;
const BODY_STATES: [&str; 14] = [
    "captured",
    "captured_truncated",
    "partial",
    "aborted",
    "cancelled",
    "empty",
    "not_modified",
    "redirected",
    "not_captured_type",
    "not_captured_artifact_unavailable",
    "not_captured_transfer_refused",
    "not_captured_session_budget",
    "not_captured_disk_reserve",
    BLOCKED_BY_ORB,
];
/// What a body record of the first or sixth state says of a body whose end the
/// browser did not see (flag bit 5): what arrived may be only its start.
const UNOBSERVED: &str = "unobserved";
/// Why a row's response body is or is not retained: its final response's
/// newest `response_body` record, else why there is none. Port of
/// `responseBodyCase` (protocol/native-network-v3.md "Bodies the proxy never
/// sees"); `request-index-check` holds the two equal.
pub(super) fn body_case(row: &Row) -> (&'static str, Option<&BodyChild>) {
    if row.resource == "socket" {
        return ("websocket", None);
    }
    let (failed, interrupted, _, error) = outcome(row);
    let body = row
        .response
        .as_ref()
        .and_then(|response| row.bodies.iter().find(|body| body.parent == *response));
    if let Some(body) = body {
        let case = body.record.as_ref().map_or("malformed", |record| {
            if matches!(record.state, 1 | 6) && record.flags & 0x20 != 0 {
                UNOBSERVED
            } else {
                BODY_STATES[usize::from(record.state) - 1]
            }
        });
        return (case, Some(body));
    }
    let case = if stopped(row).is_some() {
        "redirected"
    } else if row.response.is_some() {
        if row.preflight_of.is_some() {
            "preflight"
        } else if kept_as_source(row) {
            "source_artifact"
        } else {
            "no_record"
        }
    } else if row.memory_cache {
        "memory_cache"
    } else if row.worker_served && !failed && !interrupted && row.rank >= 5 {
        "service_worker"
    // A failure, an ended observation or an open request after a redirect is
    // that, not a redirect whose body was discarded.
    } else if failed {
        match error {
            -3 => "cancelled_before_response",
            // Anything but a fetch of the page gets a network error for it.
            ERR_BLOCKED_BY_ORB => BLOCKED_BY_ORB,
            _ => "failed_before_response",
        }
    } else if interrupted {
        "interrupted"
    } else if row.end_lost {
        "end_lost"
    } else if row.rank < 5 {
        "pending"
    } else if row.redirected {
        "redirected"
    } else if !row.browser {
        "renderer_answered"
    } else {
        "no_response"
    };
    (case, None)
}
/// Whether the browser stores the row's final response as a script or a module,
/// which has no body record: it was asked for as a script, or its type says so,
/// as one read with `fetch` does. Shields' own answer is not stored at all.
fn kept_as_source(row: &Row) -> bool {
    row.shields.as_deref() != Some("replaced")
        && (row.script || row.mime.as_deref().is_some_and(source_mime))
}
/// The row's transferred and resource bytes, as far as they are known. A request
/// stopped after its response began ends with both lengths zero whatever had
/// arrived: nothing then says what the network carried, and only the response's
/// body record how much was decoded. An answer Shields made itself is no such
/// response, and a WebSocket's end names what it received however it ended.
/// Port of `requestSizes`.
pub(super) fn sizes(row: &Row) -> (Option<i64>, Option<i64>) {
    // The browser reports zeros for a body it blocked, whatever the server sent.
    if body_case(row).0 == BLOCKED_BY_ORB {
        return (None, None);
    }
    let (failed, interrupted, _, _) = outcome(row);
    let stopped = (failed || interrupted)
        && row.response.is_some()
        && row.resource != "socket"
        && row.shields.is_none()
        && (row.transfer, row.decoded) == (Some(0), Some(0));
    if !stopped {
        return (row.transfer, row.decoded);
    }
    let arrived = body_case(row)
        .1
        .and_then(|body| body.record.as_ref())
        // A refused body (state 9 and up) of no length may not have been counted.
        .filter(|record| record.body_length > 0 || record.state < 9)
        .map(|record| clamp(record.body_length));
    // A cache or a service worker answers without the network.
    ((row.cache || row.worker_served).then_some(0), arrived)
}

/// `application/` types Chromium shows, beside `+json`; it saves the others.
/// `blink::IsSupportedMimeType`, its media types and the PDF viewer.
const SHOWN_APPLICATION: [&str; 13] = [
    "atom+xml",
    "ecmascript",
    "javascript",
    "json",
    "ogg",
    "pdf",
    "rss+xml",
    "vnd.apple.mpegurl",
    "x-ecmascript",
    "x-javascript",
    "x-mpegurl",
    "xhtml+xml",
    "xml",
];
/// `text/` types it saves: `kUnsupportedTextTypes` of its `mime_util.cc`.
const SAVED_TEXT: [&str; 23] = [
    "calendar",
    "comma-separated-values",
    "csv",
    "directory",
    "ldif",
    "ofx",
    "qif",
    "rtf",
    "tab-separated-values",
    "tsv",
    "vcalendar",
    "vcard",
    "vnd.sun.j2me.app-descriptor",
    "x-calendar",
    "x-csv",
    "x-ms-contact",
    "x-ms-iqy",
    "x-ms-odc",
    "x-ms-rqy",
    "x-qif",
    "x-vcalendar",
    "x-vcard",
    "x-vcf",
];
/// Whether a navigation to this type is saved to disk and leaves its tab on the
/// page it was on. An image, sound or video of a format Chromium cannot show
/// reads as shown.
fn saved_type(mime: &str) -> bool {
    match mime.split_once('/') {
        None | Some(("image" | "audio" | "video" | "multipart" | "message", _)) => false,
        Some(("text", name)) => SAVED_TEXT.contains(&name),
        Some(("application", name)) => {
            !name.ends_with("+json") && !SHOWN_APPLICATION.contains(&name)
        }
        Some(_) => true,
    }
}
/// Whether the row is a document its tab showed: a main-frame navigation that
/// did not leave the tab on the page it was on, as `shownPage` for `mainFrame`
/// of a `requestsFromEvents` row. A download, an answer without a page (204 No
/// Content, 205 Reset Content) and a navigation stopped before any answer, or
/// at a redirect, do.
/// Another failure shows an error page in the tab.
pub(super) fn main_frame(row: &Row) -> bool {
    let (_, _, code, error) = outcome(row);
    row.main_frame
        && !matches!(code, 204 | 205)
        && ((code != 0 && stopped(row).is_none()) || error != ERR_ABORTED)
        && !row.mime.as_deref().is_some_and(saved_type)
}

/// Why a reuse's named source row is not its load. A renderer request ID names
/// a row only within its process and session, so a process ID reused within
/// the session can name another renderer's request: the source must have the
/// reuse's web host (a 120-byte reuse host is a prefix) and have started first.
pub(super) fn source_mismatch(reuse: &Row, source: &Row) -> Option<&'static str> {
    if reuse_host_differs(reuse.scheme_class, &reuse.path, &source.path) {
        return Some("host_differs");
    }
    (source.first_ns > reuse.first_ns).then_some("started_after")
}
/// Whether a web reuse's host and its named source's host are known and
/// differ; a 120-byte reuse host is a prefix. `get_xrefs` applies the same rule.
pub(crate) fn reuse_host_differs(scheme_class: u8, reuse: &str, source: &str) -> bool {
    let (host, other) = (reuse.to_ascii_lowercase(), source.to_ascii_lowercase());
    let known = |name: &str| !name.is_empty() && name != UNIDENTIFIED.to_ascii_lowercase();
    (1..=4).contains(&scheme_class)
        && known(&host)
        && known(&other)
        && host != other
        && !(host.len() == 120 && other.starts_with(&host))
}

/// The `response_body` answer of a row: its case and, for a record, what it names.
pub(super) fn body_document(row: &Row) -> Value {
    let (case, body) = body_case(row);
    let record = body.and_then(|body| body.record.as_ref().map(|record| (body, record)));
    json!({
        "case": case,
        "artifact_id": record.and_then(|(_, record)| (record.artifact != "0").then(|| record.artifact.clone())),
        "body_length": record.map(|(_, record)| record.body_length.to_string()),
        "captured_length": record.map(|(_, record)| record.captured.to_string()),
        "partial_index": record.map(|(_, record)| record.partial_index),
        "shared": record.is_some_and(|(_, record)| record.flags & 1 != 0),
        // Version 2 bit 7: a byte bound withheld a snapshot the spacing allowed.
        "snapshots_withheld": record.is_some_and(|(_, record)| record.flags & 0x80 != 0),
        "sha256": record.and_then(|(_, record)| record.sha256.clone()),
        "record_sequence": body.map(|body| body.sequence.to_string()),
        "record_time_ns": body.map(|body| body.time.to_string()),
        "response_started": row.response.as_ref().map(|(session, process, sequence)| json!({
            "session_id": session, "process_id": process, "sequence_number": sequence.to_string()})),
        // A refusal, or any newest record without bytes, does not hide a
        // snapshot of the same response the receiver still holds.
        "earlier_snapshot": body
            .filter(|body| body.record.as_ref().is_none_or(|record| record.artifact == "0"))
            .and_then(|body| body.snapshot.as_ref())
            .map(|(sequence, time, snapshot)| json!({
                "artifact_id": snapshot.artifact, "body_length": snapshot.body_length.to_string(),
                "captured_length": snapshot.captured.to_string(), "partial_index": snapshot.partial_index,
                "sha256": snapshot.sha256, "record_sequence": sequence.to_string(), "record_time_ns": time.to_string()})),
    })
}

/// Port of `trafficRequestDomain`.
fn domain(path: &str) -> String {
    let target = path.trim_matches(js_space);
    if target.is_empty() || target == UNIDENTIFIED {
        return "unknown".into();
    }
    match url::Url::parse(target) {
        Ok(url) => match url.host_str() {
            Some(host) if !host.is_empty() => match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.into(),
            },
            _ => "unknown".into(),
        },
        Err(_) => {
            let first = target
                .strip_prefix("//")
                .unwrap_or(target)
                .split('/')
                .next()
                .unwrap_or("");
            if first.is_empty() {
                "unknown".into()
            } else {
                first.into()
            }
        }
    }
}
/// A hop's target as far as its records name it: the host of its lifecycle
/// record and, in a content session, the rest from that record's
/// `request_target` child.
pub(super) struct Place {
    pub(super) path: String,
    kind: &'static str,
    host: Option<String>,
    target: Option<String>,
    pub(super) url_truncated: bool,
    length: Option<u32>,
    malformed: bool,
}

pub(super) fn place(
    row: &Row,
    path: &str,
    event: Option<&(String, u32, String)>,
    scheme_only: bool,
) -> Place {
    let mut path = path.to_owned();
    let mut target_kind = if event.is_some() { "host" } else { "unknown" };
    let (mut host, mut target, mut url_truncated, mut target_length) = (None, None, false, None);
    let child = event.and_then(|parent| row.children.iter().find(|child| child.parent == *parent));
    let malformed = child.is_some_and(|child| child.target.is_none());
    if let (Some(found), "host") = (child.and_then(|child| child.target.as_ref()), target_kind) {
        let base = path.clone();
        let port = if found.port != 0 {
            format!(":{}", found.port)
        } else {
            String::new()
        };
        host = Some(format!("{base}{port}"));
        path = match &found.scheme {
            Some(scheme) => format!("{scheme}://{base}{port}{}", found.text),
            None => format!("{base}{}", found.text),
        };
        target_kind = if found.scheme.is_some() || scheme_only {
            "url"
        } else {
            "path"
        };
        target = Some(found.text.clone());
        url_truncated = found.length > 116;
        target_length = Some(found.length);
    }
    Place {
        path,
        kind: target_kind,
        host,
        target,
        url_truncated,
        length: target_length,
        malformed,
    }
}

pub(super) fn view(row: &Row) -> View {
    let Place {
        path,
        kind: target_kind,
        host,
        target,
        url_truncated,
        length: target_length,
        malformed: target_malformed,
    } = place(row, &row.path, row.target_event.as_ref(), row.scheme_only);
    let (failed, interrupted, code, _) = outcome(row);
    let status = if let Some((code, _)) = stopped(row) {
        json!(code)
    } else if failed {
        json!("failed")
    } else if interrupted || (row.end_lost && row.rank < 5) {
        json!("incomplete")
    } else if code > 0 {
        json!(code)
    } else if row.memory_cache {
        // A reuse is a finished load; an MHTML archive resource has no HTTP status.
        json!("finished")
    } else {
        json!("pending")
    };
    let trimmed = path.trim_matches(js_space);
    let more = if url_truncated { "…" } else { "" };
    // The root path names the request by its host.
    let named = |target: &str, host: &str| match short_name(target) {
        short if short.is_empty() => {
            format!("{}{more}", if host.is_empty() { target } else { host })
        }
        short => format!("{short}{more}"),
    };
    let name = if target_kind == "host" {
        if trimmed.is_empty() {
            "Unknown host".into()
        } else {
            trimmed.into()
        }
    } else if let Some(target) = &target {
        named(target, host.as_deref().unwrap_or(""))
    } else {
        match url::Url::parse(trimmed) {
            Ok(url) if ["http", "https", "ws", "wss"].contains(&url.scheme()) => named(
                &format!(
                    "{}{}",
                    url.path(),
                    url.query()
                        .filter(|q| !q.is_empty())
                        .map(|q| format!("?{q}"))
                        .unwrap_or_default()
                ),
                &match (url.host_str(), url.port()) {
                    (Some(host), Some(port)) => format!("{host}:{port}"),
                    (Some(host), None) => host.into(),
                    _ => String::new(),
                },
            ),
            _ if trimmed.is_empty() => "Unidentified request".into(),
            _ => trimmed.into(),
        }
    };
    // A recorded scheme class decides. Before scheme classes, WebUI loads
    // (chrome://resources, newtab) never reached the browser loader proxy.
    let internal = if row.scheme_class != 0 {
        (16..=20).contains(&row.scheme_class)
    } else {
        !row.loader
            && target_kind == "host"
            && !trimmed.is_empty()
            && trimmed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !trimmed.eq_ignore_ascii_case("localhost")
    };
    View {
        internal,
        haystack: format!("{} {path} {}", row.method, text(&status)).to_lowercase(),
        domain: domain(&path),
        name,
        method: row.method.clone(),
        path,
        target_kind,
        host,
        target,
        url_truncated,
        target_length,
        target_malformed,
        status,
    }
}
pub(super) fn duration(row: &Row) -> Option<u64> {
    (row.rank >= 5).then(|| row.last_ns.saturating_sub(row.first_ns))
}
pub(super) fn milliseconds(nanoseconds: u64) -> String {
    format!(
        "{}.{:03} ms",
        nanoseconds / 1_000_000,
        nanoseconds % 1_000_000 / 1000
    )
}
pub(super) fn type_label(kind: &str) -> &'static str {
    TYPES
        .iter()
        .find(|(id, _)| *id == kind)
        .map_or("Other", |t| t.1)
}
