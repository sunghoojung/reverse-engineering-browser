//! What a row folds from raw event records: request targets and keys,
//! renderer and browser identities, memory cache reuse and response body
//! records.
use super::{BodyRecord, Target, js_space, number, payload_text, query::token_char, text};
use crate::{
    chromium_names::{self, NAMES},
    websocket::records::PAGE_REFUSALS,
};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

static HOST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:localhost|(?:[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?\.)+[A-Za-z]{2,63}|(?:[0-9]{1,3}\.){3}[0-9]{1,3})(?::[0-9]{1,5})?$",
    )
    .expect("host pattern")
});
/// A start payload that names only its method, as a hostless URL's does.
static METHOD_ONLY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([A-Z][A-Z0-9!#$%&'*+.^_`|~-]{0,31}) $").expect("method pattern")
});

pub(super) fn rank(kind: &str) -> Option<u8> {
    Some(match kind {
        "request_initiated" => 1,
        "request_started" => 2,
        "request_redirected" => 3,
        "response_started" => 4,
        "response_completed" | "request_completed" | "request_failed" | "memory_cache_reuse" => 5,
        _ => return None,
    })
}

/// Traffic's class of the Blink `ResourceType` a `memory_cache_reuse` record
/// holds.
pub(super) fn memory_cache_resource(kind: u8) -> &'static str {
    chromium_names::name(&NAMES.memory_cache_type_classes, i64::from(kind)).unwrap_or("other")
}
/// Stands for a scheme the capture did not record. No program opens it, so it
/// is never taken for `http`.
pub(crate) const UNKNOWN_SCHEME: &str = "unknown";
/// Scheme class names of protocol/native-network-v3.md.
pub(crate) fn scheme_name(class: u8) -> Option<&'static str> {
    Some(match class {
        1 => "http",
        2 => "https",
        3 => "ws",
        4 => "wss",
        5 => "data",
        6 => "blob",
        7 => "file",
        8 => "chrome-extension",
        15 => "other",
        16 => "chrome",
        17 => "chrome-untrusted",
        18 => "brave",
        19 => "devtools",
        20 => "chrome-search",
        _ => return None,
    })
}
/// A decoded `memory_cache_reuse` payload.
pub(super) struct Reuse {
    pub(super) blink_type: u8,
    pub(super) static_data: bool,
    pub(super) host: String,
    /// Version 2: the row of the renderer request whose response was reused.
    pub(super) source: Option<String>,
}
/// A `memory_cache_reuse` payload: Blink resource type, static data, host and
/// the source it names. Port of `decodeMemoryCacheReuse`; the C++ core and
/// Python share its rules.
pub(super) fn memory_cache(event: &Value) -> Option<Reuse> {
    // Every lifecycle record comes here; only a reuse pays for decoding.
    if event["type"] != "memory_cache_reuse" {
        return None;
    }
    let bytes = hex::decode(event["payload"].as_str()?).ok()?;
    let (kind, flags, length) = (*bytes.get(4)?, *bytes.get(5)?, usize::from(*bytes.get(6)?));
    let host = bytes.get(8..8 + length)?;
    let version = *bytes.first()?;
    let named = flags & 4 != 0;
    let (process, initiator, request) = (
        number(&event["process_id"]),
        number(&event["initiator_process_id"]),
        number(&event["initiator_request_id"]),
    );
    (event["protocol_version"] == 3
        && event["flags"] == 0
        && bytes.len() == 128
        && (version == 1 || version == 2)
        && bytes[1..4] == [0, 128, 0]
        && (1..=15).contains(&kind)
        && flags & !(if version == 2 { 7 } else { 3 }) == 0
        && !(named && flags & 1 != 0)
        && if named {
            initiator == process && request > 0
        } else {
            initiator == 0 && request == 0
        }
        && length <= 120
        && bytes[7] == 0
        && (flags & 2 == 0 || length == 120)
        && host.iter().all(|b| (0x21..=0x7e).contains(b))
        && bytes[8 + length..].iter().all(|b| *b == 0))
    .then(|| Reuse {
        blink_type: kind,
        static_data: flags & 1 != 0,
        host: String::from_utf8_lossy(host).into_owned(),
        source: named.then(|| correlated_identity(event)),
    })
}
type RowTarget = (Option<String>, String);
/// A reuse names its host, or its scheme for a URL with no web host; Blink
/// keeps only GET resources in the memory cache. Port of `memoryCacheTarget`;
/// the flag marks a scheme-only target.
pub(super) fn memory_cache_target(event: &Value, host: &str) -> (Option<RowTarget>, bool) {
    let class = event["scheme_class"].as_u64().unwrap_or(0) as u8;
    let Some(scheme) = scheme_name(class) else {
        return (None, false);
    };
    let (value, scheme_only) = match (class <= 4, host.is_empty()) {
        (true, _) => (host.to_owned(), false),
        (false, false) => (format!("{scheme}://{host}"), false),
        (false, true) => (format!("{scheme}:"), true),
    };
    (Some((Some("GET".into()), value)), scheme_only)
}
/// What a payload says before the host of a URL whose scheme no other field of
/// its record names: `ftp://` of `ftp://host`, or all of `myapp:`, which has no
/// host (protocol/native-network-v3.md, "Scheme class").
pub(crate) fn spelled_scheme(value: &str) -> Option<(&str, &str)> {
    value
        .split_once("://")
        .or_else(|| Some((value.strip_suffix(':')?, "")))
}
/// Hostless URLs (`data:`, `blob:`) and schemes other than the web's name their
/// scheme; port of `scopedNetworkTarget`.
pub(super) fn scoped_target(
    target: Option<RowTarget>,
    payload: &str,
    event: &Value,
) -> (Option<RowTarget>, bool) {
    let class = event["scheme_class"].as_u64().unwrap_or(0) as u8;
    // A redirect has no class. An earlier browser named neither the scheme nor
    // the host of a target that has no host.
    let redirect = event["type"] == "request_redirected";
    let start = event["type"] == "request_initiated" || event["type"] == "request_started";
    let scheme = match scheme_name(class) {
        _ if redirect => UNKNOWN_SCHEME,
        Some(scheme) if class > 4 && start => scheme,
        _ => return (target, false),
    };
    match target {
        Some((Some(method), value)) => {
            // `myapp:` is all there is, and `ftp://host` a host like any other.
            let spelled = spelled_scheme(&value).map(|_| !value.contains("://"));
            let value = match spelled {
                None if !redirect => format!("{scheme}://{value}"),
                _ => value,
            };
            (Some((Some(method), value)), spelled.unwrap_or(false))
        }
        Some(target) => (Some(target), false),
        None => match METHOD_ONLY.captures(payload) {
            Some(found) => (
                Some((Some(found[1].to_owned()), format!("{scheme}:"))),
                true,
            ),
            None => (None, false),
        },
    }
}
/// Traffic's class of a `blink::mojom::ResourceType`.
pub(super) fn resource(code: i64) -> &'static str {
    chromium_names::name(&NAMES.resource_type_classes, code).unwrap_or("other")
}
/// A resource type that says only "other" is classed by MIME; port of `mimeTypeFilter`.
pub(super) fn mime_class(mime: &str) -> &'static str {
    match mime {
        "text/css" => "css",
        "text/javascript"
        | "application/javascript"
        | "application/x-javascript"
        | "text/ecmascript"
        | "application/ecmascript" => "js",
        "text/html" | "application/xhtml+xml" => "doc",
        "application/vnd.ms-fontobject" => "font",
        _ if mime.starts_with("image/") => "img",
        _ if mime.starts_with("font/")
            || mime.starts_with("application/font-")
            || mime.starts_with("application/x-font-") =>
        {
            "font"
        }
        _ if mime.starts_with("audio/") || mime.starts_with("video/") => "media",
        _ => "other",
    }
}
/// Whether the browser keeps an answer of this type as a script or a module of
/// its own, with no `response_body` record, whoever asked for it: the types of
/// `Classify` in its `native_artifact_capture_sink.cc`, which
/// `request-index-check` holds this list and Traffic's to.
pub(super) fn source_mime(mime: &str) -> bool {
    matches!(
        mime,
        "application/wasm"
            | "application/ecmascript"
            | "application/javascript"
            | "application/x-ecmascript"
            | "application/x-javascript"
            | "text/ecmascript"
            | "text/javascript"
            | "text/javascript1.0"
            | "text/javascript1.1"
            | "text/javascript1.2"
            | "text/javascript1.3"
            | "text/javascript1.4"
            | "text/javascript1.5"
            | "text/jscript"
            | "text/livescript"
            | "text/x-ecmascript"
            | "text/x-javascript"
    )
}
/// What Shields did to a request: the proxy's refusal names them, as does the
/// response they answer with in the server's place.
pub(super) fn shields_outcome(
    kind: &str,
    version: u64,
    payload: &str,
    event: &Value,
) -> Option<&'static str> {
    match kind {
        "request_failed"
            if version >= 3
                && number(&event["error_code"]) == -20
                && payload == "blocked_by_shields" =>
        {
            Some("blocked")
        }
        "response_started" if payload.starts_with("synthetic_shields; ") => Some("replaced"),
        _ => None,
    }
}
/// Why Blink refused a request before any loader existed for it ("Requests
/// blocked before the network" in protocol/native-network-v3.md). A reason
/// this version does not know is `other`.
pub(super) fn blocked_reason(kind: &str, version: u64, payload: &str) -> Option<&'static str> {
    const REASONS: [&str; 13] = [
        "csp",
        "mixed_content",
        "same_origin_mode",
        "no_cors_redirect_mode",
        "unsupported_scheme",
        "integrity_policy",
        "subresource_filter",
        "inspector",
        "url_credentials",
        "svg_image",
        "svg_use_data_url",
        "too_many_sockets",
        "other",
    ];
    if kind != "request_failed" || version < 3 {
        return None;
    }
    // A WebSocket's refusal is the reason alone, with a name of its own for
    // the policy (protocol/native-websocket-v1.md).
    let reason = match payload {
        "content_security_policy" => "csp",
        socket if PAGE_REFUSALS.contains(&socket) => socket,
        _ => payload.strip_prefix("blocked_before_network; ")?,
    };
    REASONS
        .into_iter()
        .find(|known| *known == reason)
        .or(Some("other"))
}
/// `response_started` payload: `mime; protocol=alpn`, or `synthetic_shields; mime`.
pub(crate) fn response_metadata(payload: &str) -> (Option<String>, Option<String>) {
    let (text, synthetic) = match payload.strip_prefix("synthetic_shields; ") {
        Some(rest) => (rest, true),
        None => (payload, false),
    };
    let at = if synthetic {
        None
    } else {
        text.find("; protocol=")
    };
    let essence = at
        .map_or(text, |at| &text[..at])
        .split(';')
        .next()
        .unwrap_or("")
        .trim_matches(js_space);
    let mime = essence
        .split_once('/')
        .filter(|(kind, subtype)| {
            !kind.is_empty()
                && !subtype.is_empty()
                && kind.chars().all(token_char)
                && subtype.chars().all(token_char)
        })
        .map(|_| essence.to_ascii_lowercase());
    let protocol = at
        .map(|at| text[at + 11..].trim_matches(js_space))
        .filter(|p| (1..=32).contains(&p.len()) && p.bytes().all(|b| (0x21..=0x7e).contains(&b)))
        .map(str::to_owned);
    (mime, protocol)
}
pub(super) fn length(value: &Value) -> Option<i64> {
    value
        .as_str()
        .and_then(|text| text.parse::<i64>().ok())
        .filter(|length| *length >= 0)
}

pub(super) fn extension_link(event: &Value) -> Option<String> {
    let bytes = hex::decode(event["payload"].as_str()?).ok()?;
    let id = bytes.get(8..40)?;
    (bytes.len() == 40 && id.iter().all(|byte| (b'a'..=b'p').contains(byte)))
        .then(|| String::from_utf8_lossy(id).into_owned())
}

pub(super) fn tab_link(event: &Value) -> Option<(String, (u8, u32))> {
    let bytes = hex::decode(event["payload"].as_str()?).ok()?;
    if bytes.len() != 24 || !(1..=5).contains(&bytes[4]) {
        return None;
    }
    let set_id = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
    let count = u32::from_le_bytes(bytes[16..20].try_into().unwrap());
    Some((
        format!("{}:{set_id}", text(&event["session_id"])),
        (bytes[4], count),
    ))
}

/// Port of `networkTargetFromPayload`.
pub(crate) fn network_target(payload: &str, kind: &str) -> Option<(Option<String>, String)> {
    let source = payload.trim_matches(js_space);
    if source.is_empty() {
        return None;
    }
    let token =
        |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || "!#$%&'*+.^_`|~-".contains(c);
    if matches!(
        kind,
        "request_initiated" | "request_started" | "request_redirected"
    ) && source.starts_with(|c: char| c.is_ascii_uppercase())
    {
        let method_end = source.find(|c| !token(c)).unwrap_or(source.len());
        let rest = &source[method_end..];
        let value = rest.trim_start_matches(js_space);
        if method_end <= 32
            && value.len() < rest.len()
            && !value.is_empty()
            && !value.contains(js_space)
        {
            return Some((Some(source[..method_end].into()), value.into()));
        }
    }
    HOST.is_match(source).then(|| (None, source.into()))
}
pub(super) fn context_token(event: &Value) -> Option<String> {
    let (high, low) = (
        &event["browser_context_id_high"],
        &event["browser_context_id_low"],
    );
    if high.is_null() || low.is_null() || (high == "0" && low == "0") {
        return None;
    }
    Some(format!("{}:{}", text(high), text(low)))
}
pub(super) fn legacy_key(event: &Value) -> Option<String> {
    let (session, request) = (text(&event["session_id"]), text(&event["request_id"]));
    if request == "0" {
        return None;
    }
    // A reuse's initiator fields name its source row, not a loader of its own.
    let initiator = if event["type"] == "memory_cache_reuse" {
        0
    } else {
        number(&event["initiator_process_id"])
    };
    Some(if initiator > 0 {
        format!("S{session}:R{initiator}:B{request}")
    } else {
        format!(
            "S{session}:P{}:F{}:B{request}",
            number(&event["process_id"]),
            text(&event["frame_id"])
        )
    })
}
pub(super) fn browser_key(event: &Value) -> Option<String> {
    let (session, request) = (text(&event["session_id"]), text(&event["request_id"]));
    if request == "0" {
        return None;
    }
    match context_token(event) {
        Some(context) => Some(format!(
            "S{session}:P{}:C{context}:B{request}",
            number(&event["process_id"])
        )),
        None => legacy_key(event),
    }
}
/// Whether the record is the renderer's end of a request a service worker
/// handled. The browser's record of the worker's answer names that request, so
/// the two are one row even when the renderer's start was dropped.
pub(super) fn worker_end(event: &Value) -> bool {
    matches!(
        event["type"].as_str(),
        Some("request_completed" | "request_failed")
    ) && number(&event["flags"]) & 4 != 0
        && number(&event["initiator_process_id"]) == 0
        && text(&event["request_id"]) != "0"
        && context_token(event).is_none()
}
pub(super) fn renderer_identity(event: &Value) -> String {
    format!(
        "S{}:R{}:{}",
        text(&event["session_id"]),
        number(&event["process_id"]),
        text(&event["request_id"])
    )
}
pub(super) fn correlated_identity(event: &Value) -> String {
    format!(
        "S{}:R{}:{}",
        text(&event["session_id"]),
        number(&event["initiator_process_id"]),
        number(&event["initiator_request_id"])
    )
}
pub(super) fn canonical(value: &Value, nonzero: bool) -> Option<u64> {
    value
        .as_str()
        .and_then(|_| crate::validation::canonical(value, 64, nonzero, "").ok())
}
/// Port of `decodeRequestTargetRecord`.
/// Port of `decodeResponseBodyRecord`; the C++ core and the Python validator
/// share its rules (protocol/native-network-v3.md `response_body`).
pub(super) fn decode_response_body(event: &Value) -> Option<BodyRecord> {
    // Versions 1 and 2 kept at most this much of a body.
    const CAPTURE_BYTES: u64 = 16 * 1024 * 1024;
    let payload = event["payload"].as_str()?;
    let (sequence, parent) = (
        canonical(&event["sequence_number"], true)?,
        canonical(&event["parent_event_id"], true)?,
    );
    let process = event["process_id"].as_u64()?;
    let artifact = canonical(&event["artifact_id"], false)?;
    if event["protocol_version"] != 3
        || event["flags"] != 0
        || event["payload_truncated"] != false
        || event["payload_size"] != 128
        || payload.len() != 256
        || canonical(&event["session_id"], true).is_none()
        || parent >= sequence
        || !(1..=u64::from(u32::MAX)).contains(&process)
        || event["navigation_id"] != "0"
        || event["status_code"] != 0
        || event["error_code"] != 0
        || event["encoded_data_length"] != "0"
        || event["decoded_body_length"] != "0"
        || event["resource_type"] != 0
    {
        return None;
    }
    let bytes = hex::decode(payload).ok()?;
    let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let u64_at = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
    let (state, flags, type_length, coding_count) = (bytes[4], bytes[5], bytes[6], bytes[7]);
    let (body, captured, partial) = (u64_at(8), u64_at(16), u16_at(28));
    let digest = &bytes[32..64];
    let content_type = &bytes[64..64 + usize::from(type_length.min(64))];
    let token = |part: &[u8]| {
        !part.is_empty()
            && part.iter().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || b"!#$%&'*+.^_`|~-".contains(byte)
            })
    };
    let typed = flags & 0x40 != 0;
    let mut halves = content_type.splitn(2, |byte| *byte == b'/');
    let well_typed = !typed
        || matches!((halves.next(), halves.next()), (Some(kind), Some(sub)) if token(kind) && token(sub));
    // Version 2 adds bit 7, snapshots withheld by a byte bound. Version 3
    // keeps every body whole and every media type. Version 4 adds state 14, a
    // body Chromium's ORB kept from the page.
    let version = u16_at(0);
    let limited = version < 3;
    if !(1..=4).contains(&version)
        || u16_at(2) != 128
        || u16_at(30) != 0
        || !(1..=14).contains(&state)
        || flags & !(if version == 1 { 0x7f } else { 0xff }) != 0
        || type_length > 64
        || typed != (type_length != 0)
        || bytes[64 + usize::from(type_length.min(64))..]
            .iter()
            .any(|byte| *byte != 0)
        || !well_typed
        || coding_count > 4
        || (flags & 0x10 != 0 && coding_count != 4)
        || bytes[24..28].iter().enumerate().any(|(index, coding)| {
            if index < usize::from(coding_count) {
                !matches!(coding, 1..=7 | 15)
            } else {
                *coding != 0
            }
        })
    {
        return None;
    }
    let retained = captured != 0;
    let whole = if limited {
        body.min(CAPTURE_BYTES)
    } else {
        body
    };
    if captured > body
        || (artifact != 0) != retained
        || digest.iter().any(|byte| *byte != 0) != retained
        || (flags & 1 != 0 && !retained)
        || (partial != 0) != (state == 3)
        || (flags & 0x20 != 0 && !matches!(state, 1 | 2 | 6))
    {
        return None;
    }
    let valid = match state {
        1 => body != 0 && captured == body,
        2 => limited && body > CAPTURE_BYTES && captured == CAPTURE_BYTES,
        3 => body != 0 && captured == whole,
        4 | 5 => !retained || captured == whole,
        6..=8 => body == 0,
        9 => limited && body == 0,
        12 => limited && !retained,
        13 => !limited && !retained,
        14 => version >= 4 && !retained,
        _ => !retained,
    };
    valid.then(|| BodyRecord {
        state,
        flags,
        body_length: body,
        captured,
        partial_index: partial,
        artifact: artifact.to_string(),
        sha256: retained.then(|| hex::encode(digest)),
    })
}

/// The host a valid `memory_cache_reuse` record names, else None.
pub(crate) fn reuse_host(event: &Value) -> Option<String> {
    memory_cache(event).map(|reuse| reuse.host)
}

pub(crate) fn decode_target(event: &Value) -> Option<Target> {
    let payload = event["payload"].as_str()?;
    let (sequence, parent) = (
        canonical(&event["sequence_number"], true)?,
        canonical(&event["parent_event_id"], true)?,
    );
    let process = event["process_id"].as_u64()?;
    if event["protocol_version"] != 3
        || event["flags"] != 0
        || event["payload_truncated"] != false
        || event["payload_size"] != 128
        || payload.len() != 256
        || canonical(&event["session_id"], true).is_none()
        || parent >= sequence
        || !(1..=u64::from(u32::MAX)).contains(&process)
        || event["navigation_id"] != "0"
        || event["status_code"] != 0
        || event["error_code"] != 0
        || event["encoded_data_length"] != "0"
        || event["decoded_body_length"] != "0"
        || event["resource_type"] != 0
    {
        return None;
    }
    let artifact = canonical(&event["artifact_id"], false)? != 0;
    let bytes = hex::decode(payload).ok()?;
    let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let length = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
    let prefix = 12 + (length as usize).min(116);
    // Version 2 byte 9 says where bytes past the prefix went; version 1 has none.
    let retention = bytes[9];
    let retention_valid = match u16_at(0) {
        1 => retention == 0 && !artifact,
        2 => retention <= 5 && (retention == 0) != (length > 116) && (retention == 1) == artifact,
        _ => false,
    };
    if !retention_valid
        || u16_at(2) != 128
        || bytes[8] > 4
        || bytes[12..prefix].contains(&0)
        || bytes[prefix..].iter().any(|byte| *byte != 0)
    {
        return None;
    }
    Some(Target {
        scheme: [None, Some("http"), Some("https"), Some("ws"), Some("wss")][bytes[8] as usize]
            .map(str::to_owned),
        port: u16_at(10),
        length,
        text: payload_text(&bytes[12..prefix]),
    })
}
